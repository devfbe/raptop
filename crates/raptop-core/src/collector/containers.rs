//! # 🐳 Container Detection
//!
//! Finds the processes that run inside Docker and Podman containers by their
//! cgroup path, adds up their resource usage per container, and asks the
//! container runtime's API socket for names and images.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::models::{
    Container, ContainerDetail, ContainerProcess, ContainerRuntime, ContainerState, ProcessSnapshot,
};
use crate::sanitize::{sanitize_display, sanitize_string};

use super::cgroup::{self, CgroupPaths};

/// How long container metadata is trusted before the sockets are asked
/// again — names stay, but state and status move on.
const METADATA_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(30);

/// Container metadata from the runtimes' API sockets, by full container ID.
///
/// The sockets are asked when a container shows up that they have not been
/// asked about yet, and otherwise only once the last answer is older than
/// [`METADATA_MAX_AGE`] — a container no socket knows (a runtime without an
/// API, a socket without permission) must not cost a request every tick.
#[derive(Debug, Default)]
struct MetadataCache {
    entries: HashMap<String, ContainerMeta>,
    /// Containers the sockets were asked about and did not know.
    unknown: std::collections::HashSet<String>,
    /// When the sockets were last asked.
    last_query: Option<std::time::Instant>,
}

impl MetadataCache {
    /// Make sure there is metadata for the running containers `ids`, calling
    /// `query` (which asks the sockets) if needed. `now` is the current time.
    /// Containers not in `ids` any more are forgotten.
    fn update<'a>(
        &mut self,
        ids: impl Iterator<Item = &'a String> + Clone,
        now: std::time::Instant,
        query: impl FnOnce() -> HashMap<String, ContainerMeta>,
    ) {
        let running: std::collections::HashSet<&String> = ids.collect();
        self.entries.retain(|id, _| running.contains(id));
        self.unknown.retain(|id| running.contains(id));

        let never_asked = running
            .iter()
            .any(|id| !self.entries.contains_key(*id) && !self.unknown.contains(*id));
        let stale = self
            .last_query
            .is_none_or(|last| now.saturating_duration_since(last) >= METADATA_MAX_AGE);
        if running.is_empty() || !(never_asked || stale) {
            return;
        }

        let mut fresh = query();
        self.last_query = Some(now);
        self.entries.clear();
        self.unknown.clear();
        for id in running {
            match fresh.remove(id) {
                Some(meta) => {
                    self.entries.insert(id.clone(), meta);
                }
                None => {
                    self.unknown.insert(id.clone());
                }
            }
        }
    }

    /// The metadata of container `id`, if a socket knew it.
    fn get(&self, id: &str) -> Option<&ContainerMeta> {
        self.entries.get(id)
    }

    /// Forget everything, e.g. because the socket changed.
    fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Where the cgroup file systems are mounted.
const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// Keeps what container detection learns across refreshes.
pub(super) struct ContainerTracker {
    /// Docker API socket, tried before the Podman sockets.
    docker_socket: PathBuf,
    /// Container names and images from the runtimes' API sockets.
    meta_cache: MetadataCache,
    /// The container (if any) of each process, by PID, as last read from
    /// `/proc/<pid>/cgroup` — processes rarely change cgroups.
    memberships: HashMap<u32, CachedMembership>,
    /// Refreshes so far, to age the cached memberships.
    tick: u64,
    /// Where procfs is mounted (`/proc`).
    proc_root: PathBuf,
    /// Where the cgroup file systems are mounted (`/sys/fs/cgroup`).
    cgroup_root: PathBuf,
}

/// Cached metadata for a container obtained from the Docker/Podman socket API.
#[derive(Debug, Clone, Default)]
struct ContainerMeta {
    name: String,
    image: String,
    /// `State`, e.g. `running` or `paused`.
    state: String,
    /// `Status`, e.g. `Up 3 hours`.
    status: String,
    /// `Created`, as a Unix timestamp.
    created: Option<i64>,
}

impl ContainerMeta {
    /// Fill in what the API knows about `container`.
    fn apply_to(&self, container: &mut Container) {
        if !self.name.is_empty() {
            container.name.clone_from(&self.name);
        }
        if !self.image.is_empty() {
            container.image.clone_from(&self.image);
        }
        if !self.state.is_empty() {
            container.state = ContainerState::from_docker_status(&self.state);
        }
        if !self.status.is_empty() {
            container.status.clone_from(&self.status);
        }
        container.created = self
            .created
            .and_then(|secs| chrono::DateTime::from_timestamp(secs, 0));
    }
}

impl ContainerTracker {
    /// A tracker that asks [`DEFAULT_DOCKER_SOCKET`] for metadata.
    pub(super) fn new() -> Self {
        Self::with_roots(PathBuf::from("/proc"), PathBuf::from(CGROUP_ROOT))
    }

    /// A tracker reading procfs at `proc_root` and the cgroup file systems
    /// at `cgroup_root` (for tests).
    fn with_roots(proc_root: PathBuf, cgroup_root: PathBuf) -> Self {
        Self {
            docker_socket: PathBuf::from(DEFAULT_DOCKER_SOCKET),
            meta_cache: MetadataCache::default(),
            memberships: HashMap::new(),
            tick: 0,
            proc_root,
            cgroup_root,
        }
    }

    /// The Docker API socket queried for container names and images.
    pub(super) fn docker_socket(&self) -> &Path {
        &self.docker_socket
    }

    /// Query container metadata from `path` from now on.
    pub(super) fn set_docker_socket(&mut self, path: PathBuf) {
        if path != self.docker_socket {
            self.docker_socket = path;
            // Names and images came from the old socket; ask the new one.
            self.meta_cache.clear();
        }
    }

    /// The containers `processes` run in, with their usage added up, their
    /// cgroup's limits and I/O, and what the runtimes' API sockets say.
    pub(super) fn collect(&mut self, processes: &[ProcessSnapshot]) -> Vec<Container> {
        self.tick += 1;
        let (proc_root, tick) = (&self.proc_root, self.tick);
        let memberships = &mut self.memberships;
        let mut container_map = aggregate_usage(processes, |proc| {
            let cached = memberships
                .get(&proc.pid)
                .filter(|cached| cached.is_current(proc.start_time_secs, tick));
            if let Some(cached) = cached {
                return cached.membership.clone();
            }
            let membership =
                std::fs::read_to_string(proc_root.join(format!("{}/cgroup", proc.pid)))
                    .ok()
                    .and_then(|content| Membership::of_cgroup_file(&content));
            memberships.insert(
                proc.pid,
                CachedMembership {
                    start_time_secs: proc.start_time_secs,
                    read_at: tick,
                    membership: membership.clone(),
                },
            );
            membership
        });
        // Forget processes that are gone.
        let alive: std::collections::HashSet<u32> = processes.iter().map(|p| p.pid).collect();
        self.memberships.retain(|pid, _| alive.contains(pid));

        for (container, cgroups) in container_map.values_mut() {
            let stats = cgroup::read_stats(&self.cgroup_root, cgroups);
            container.memory_limit_bytes = stats.memory_limit;
            container.block_read_bytes = stats.io_read_bytes;
            container.block_write_bytes = stats.io_write_bytes;
            let net = container
                .process_pids
                .first()
                .and_then(|&pid| cgroup::read_net_totals(&self.proc_root, pid));
            container.net_rx_bytes = net.map(|(rx, _)| rx);
            container.net_tx_bytes = net.map(|(_, tx)| tx);
        }

        // Enrich with metadata from Docker/Podman socket API.
        if !container_map.is_empty() {
            let docker_socket = &self.docker_socket;
            self.meta_cache
                .update(container_map.keys(), std::time::Instant::now(), || {
                    let sockets = container_socket_candidates(
                        docker_socket,
                        std::env::var_os("DOCKER_HOST").as_deref(),
                        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
                    );
                    query_container_metadata_from_socket(&sockets)
                });

            for (container, _) in container_map.values_mut() {
                if let Some(meta) = self.meta_cache.get(&container.id) {
                    meta.apply_to(container);
                }
            }
        }

        let mut containers: Vec<Container> = container_map
            .into_values()
            .map(|(container, _)| container)
            .collect();
        containers.sort_by(|a, b| a.name.cmp(&b.name));
        containers
    }
}

/// How many refreshes a process's cgroup is trusted before it is read
/// again, in case the process was moved (e.g. by systemd or `runc exec`).
const MEMBERSHIP_MAX_AGE: u64 = 30;

/// A process's [`Membership`] (or none) as read at refresh `read_at`.
#[derive(Debug, Clone)]
struct CachedMembership {
    /// Start time of the process read, to notice a reused PID.
    start_time_secs: u64,
    read_at: u64,
    membership: Option<Membership>,
}

impl CachedMembership {
    /// Whether this still describes the process started at
    /// `start_time_secs`, at refresh `tick`.
    fn is_current(&self, start_time_secs: u64, tick: u64) -> bool {
        self.start_time_secs == start_time_secs
            && tick.saturating_sub(self.read_at) < MEMBERSHIP_MAX_AGE
    }
}

/// The container a process runs in, and where its cgroup is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Membership {
    id: String,
    runtime: ContainerRuntime,
    cgroups: CgroupPaths,
}

impl Membership {
    /// The container a `/proc/<pid>/cgroup` file places its process in: the
    /// first cgroup line whose path names one.
    fn of_cgroup_file(content: &str) -> Option<Self> {
        let (id, runtime) = content.lines().find_map(|line| {
            let (_, path) = line.split_once(':')?.1.split_once(':')?;
            extract_container_id(path)
        })?;
        Some(Self {
            id,
            runtime,
            cgroups: CgroupPaths::parse(content),
        })
    }
}

/// Add up the usage of `processes` per container, keyed by container ID.
/// `container_of` tells which container a process runs in, if any; each
/// container keeps the cgroup paths of its first process.
fn aggregate_usage(
    processes: &[ProcessSnapshot],
    mut container_of: impl FnMut(&ProcessSnapshot) -> Option<Membership>,
) -> HashMap<String, (Container, CgroupPaths)> {
    let mut container_map: HashMap<String, (Container, CgroupPaths)> = HashMap::new();

    for proc in processes {
        // /proc lists every thread like a process, each with the whole
        // process's memory; counting them would multiply the container's
        // memory and PID count by its thread count.
        if proc.is_kernel_thread || proc.is_thread() {
            continue;
        }
        let Some(Membership {
            id,
            runtime,
            cgroups,
        }) = container_of(proc)
        else {
            continue;
        };

        let (entry, _) = container_map.entry(id.clone()).or_insert_with(|| {
            let short_id = id.get(..12).unwrap_or(&id).to_string();
            let container = Container {
                id: id.clone(),
                short_id: short_id.clone(),
                name: short_id,
                image: String::new(),
                state: ContainerState::Running,
                status: "Running".to_string(),
                runtime,
                ..Default::default()
            };
            (container, cgroups)
        });

        entry.cpu_percent += proc.cpu_percent;
        entry.memory_bytes += proc.memory_bytes;
        entry.pids += 1;
        entry.process_pids.push(proc.pid);
    }

    container_map
}

/// Prefixes container runtimes give the cgroup of a container, as
/// `<prefix><64-hex-id>[.scope]`, under the systemd cgroup driver.
const SCOPE_PREFIXES: [(&str, ContainerRuntime); 4] = [
    ("docker-", ContainerRuntime::Docker),
    ("libpod-", ContainerRuntime::Podman),
    ("cri-containerd-", ContainerRuntime::Containerd),
    ("crio-", ContainerRuntime::CriO),
];

/// Extract a container ID and runtime from a cgroup path.
///
/// Every path segment is checked, outermost first, so neither a slice that
/// merely starts like a container scope (`docker-compose-web.slice`) nor a
/// nested layout hides the container. Recognised are the systemd driver's
/// `docker-<id>.scope`, `libpod-<id>.scope`, `cri-containerd-<id>.scope`
/// and `crio-<id>.scope`, and the cgroupfs driver's bare `<id>` directory
/// (`/docker/<id>`, `/libpod_parent/<id>`, `/kubepods/…/<id>`).
pub(super) fn extract_container_id(path: &str) -> Option<(String, ContainerRuntime)> {
    let mut parent = "";
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        let name = segment.strip_suffix(".scope").unwrap_or(segment);
        for (prefix, runtime) in SCOPE_PREFIXES {
            if let Some(id) = name.strip_prefix(prefix).filter(|id| is_container_id(id)) {
                return Some((id.to_string(), runtime));
            }
        }
        if is_container_id(name) {
            let runtime = match parent {
                "docker" => ContainerRuntime::Docker,
                "libpod_parent" => ContainerRuntime::Podman,
                _ => ContainerRuntime::Unknown,
            };
            return Some((name.to_string(), runtime));
        }
        parent = segment;
    }
    None
}

/// Whether `id` looks like a full container ID: 64 hex digits.
fn is_container_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Collect detailed information for a single container.
///
/// Looks up the container by ID in `containers`, reads its cgroup's
/// limits and counters (memory, CPU, PIDs, block I/O — v2 or v1) and lists
/// its processes. Whatever cannot be read is left `None`.
pub(super) fn collect_container_detail(
    container_id: &str,
    containers: &[Container],
    processes: &[ProcessSnapshot],
) -> ContainerDetail {
    container_detail_at(
        Path::new("/proc"),
        Path::new(CGROUP_ROOT),
        container_id,
        containers,
        processes,
    )
}

/// [`collect_container_detail`] with procfs at `proc_root` and the cgroup
/// file systems at `cgroup_root`.
fn container_detail_at(
    proc_root: &Path,
    cgroup_root: &Path,
    container_id: &str,
    containers: &[Container],
    processes: &[ProcessSnapshot],
) -> ContainerDetail {
    let Some(container) = containers.iter().find(|c| c.id == container_id) else {
        return ContainerDetail {
            id: container_id.to_string(),
            // `get` instead of indexing: the ID comes from the caller
            // and need not be ASCII hex.
            short_id: container_id.get(..12).unwrap_or(container_id).to_string(),
            name: "unknown".to_string(),
            status: "not found".to_string(),
            ..Default::default()
        };
    };

    // The cgroup of the first process that can still be looked at.
    let cgroups = container.process_pids.iter().find_map(|pid| {
        let content = std::fs::read_to_string(proc_root.join(format!("{pid}/cgroup"))).ok()?;
        Some(CgroupPaths::parse(&content))
    });
    let stats = cgroups
        .as_ref()
        .map(|cgroups| cgroup::read_stats(cgroup_root, cgroups))
        .unwrap_or_default();
    let cgroup_path = cgroups
        .as_ref()
        .and_then(CgroupPaths::display_path)
        .map(|path| sanitize_display(path).into_owned())
        .unwrap_or_default();

    let container_processes: Vec<ContainerProcess> = container
        .process_pids
        .iter()
        .filter_map(|&pid| {
            processes
                .iter()
                .find(|p| p.pid == pid)
                .map(|p| ContainerProcess {
                    pid: p.pid,
                    name: p.name.clone(),
                    cpu_percent: p.cpu_percent,
                    memory_bytes: p.memory_bytes,
                    state: format!("{}", p.state),
                    command: p.command.clone(),
                })
        })
        .collect();

    ContainerDetail {
        id: container.id.clone(),
        short_id: container.short_id.clone(),
        name: container.name.clone(),
        image: container.image.clone(),
        state: container.state,
        status: container.status.clone(),
        runtime: container.runtime,
        cpu_percent: container.cpu_percent,
        memory_bytes: container.memory_bytes,
        memory_limit_bytes: container.memory_limit_bytes,
        memory_percent: container.memory_percent(),
        pids: container.pids,
        cgroup_memory_max: stats.memory_limit,
        cgroup_memory_current: stats.memory_current,
        cgroup_cpu_max: stats.cpu_max.map(sanitize_string),
        cgroup_pids_max: stats.pids_limit,
        cgroup_pids_current: stats.pids_current,
        cgroup_path,
        net_rx_bytes: container.net_rx_bytes,
        net_tx_bytes: container.net_tx_bytes,
        block_read_bytes: container.block_read_bytes,
        block_write_bytes: container.block_write_bytes,
        processes: container_processes,
    }
}

/// Docker API socket used unless the config names another one.
pub const DEFAULT_DOCKER_SOCKET: &str = "/var/run/docker.sock";

/// Sockets to ask for container metadata, in order: the configured Docker
/// socket, `$DOCKER_HOST` if it names a Unix socket, rootless Docker and
/// rootless Podman under `$XDG_RUNTIME_DIR`, then root Podman. Each socket
/// is listed once.
fn container_socket_candidates(
    docker_socket: &Path,
    docker_host: Option<&std::ffi::OsStr>,
    xdg_runtime_dir: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let mut sockets = vec![docker_socket.to_path_buf()];
    if let Some(path) = docker_host
        .and_then(|host| host.to_str())
        .and_then(|host| host.strip_prefix("unix://"))
        .filter(|path| !path.is_empty())
    {
        sockets.push(PathBuf::from(path));
    }
    if let Some(dir) = xdg_runtime_dir.filter(|dir| !dir.is_empty()) {
        sockets.push(Path::new(dir).join("docker.sock"));
        sockets.push(Path::new(dir).join("podman/podman.sock"));
    }
    sockets.push(PathBuf::from("/run/podman/podman.sock"));

    // `/var/run` is a link to `/run` almost everywhere; compare both spellings.
    let canonical = |path: &Path| {
        path.strip_prefix("/var/run")
            .map(|rest| Path::new("/run").join(rest))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut seen = std::collections::HashSet::new();
    sockets.retain(|socket| seen.insert(canonical(socket)));
    sockets
}

/// Ask every socket in `sockets` for its containers and merge the answers
/// into one map of full container ID → metadata. Docker and Podman can run
/// side by side, each knowing only its own containers.
fn query_container_metadata_from_socket(sockets: &[PathBuf]) -> HashMap<String, ContainerMeta> {
    let mut metadata = HashMap::new();
    for sock_path in sockets {
        if !sock_path.exists() {
            continue;
        }
        match query_containers_via_socket(sock_path) {
            Ok(result) => metadata.extend(result),
            Err(error) => {
                tracing::debug!("container API {}: {error}", sock_path.display());
            }
        }
    }
    metadata
}

/// Perform a raw HTTP GET over a Unix socket and parse the JSON response.
fn query_containers_via_socket(
    sock_path: &Path,
) -> std::io::Result<HashMap<String, ContainerMeta>> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(sock_path)?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(2)))?;

    // Send a minimal HTTP/1.0 request (HTTP/1.0 avoids chunked encoding).
    let request = "GET /containers/json?all=true HTTP/1.0\r\nHost: localhost\r\n\r\n";
    stream.write_all(request.as_bytes())?;

    let mut reader = BufReader::new(&stream);

    // Read status line
    let mut status_line = String::new();
    reader.read_line(&mut status_line)?;
    if !status_line.contains("200") {
        return Ok(HashMap::new());
    }

    // Skip headers until empty line
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line.trim().is_empty() {
            break;
        }
    }

    // Read body
    let mut body = String::new();
    reader.read_to_string(&mut body)?;

    parse_container_json(&body)
}

/// Parse the JSON array from `/containers/json` into a metadata map.
///
/// Expected JSON structure (both Docker and Podman):
/// ```json
/// [{"Id": "abc123...", "Image": "nginx:latest", "Names": ["/mycontainer"]}]
/// ```
fn parse_container_json(body: &str) -> std::io::Result<HashMap<String, ContainerMeta>> {
    let mut map = HashMap::new();

    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(body) else {
        return Ok(map);
    };

    let Some(containers) = parsed.as_array() else {
        return Ok(map);
    };

    for container in containers {
        let id = container
            .get("Id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        if id.is_empty() {
            continue;
        }

        let image = container
            .get("Image")
            .and_then(|v| v.as_str())
            .unwrap_or_default();

        // Names is an array; Docker prefixes with "/", Podman does not.
        let name = container
            .get("Names")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim_start_matches('/');

        let text = |key: &str| {
            let value = container
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            sanitize_display(value).into_owned()
        };
        map.insert(
            id,
            ContainerMeta {
                name: sanitize_display(name).into_owned(),
                image: sanitize_display(image).into_owned(),
                state: text("State"),
                status: text("Status"),
                // Docker sends seconds; Podman's compat API does too.
                created: container.get("Created").and_then(|v| v.as_i64()),
            },
        );
    }

    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, tgid: u32, memory_bytes: u64) -> ProcessSnapshot {
        ProcessSnapshot {
            pid,
            tgid,
            memory_bytes,
            cpu_percent: 1.0,
            ..Default::default()
        }
    }

    #[test]
    fn test_aggregate_usage_counts_a_process_once_not_per_thread() {
        // A JVM with two worker threads: /proc lists every thread with the
        // whole process's RSS and its CPU share.
        let id = "a".repeat(64);
        let processes = [
            process(100, 100, 1_000_000),
            process(101, 100, 1_000_000),
            process(102, 100, 1_000_000),
        ];
        let containers = aggregate_usage(&processes, |_| {
            Some(Membership {
                id: id.clone(),
                runtime: ContainerRuntime::Docker,
                cgroups: CgroupPaths::default(),
            })
        });

        let (container, _) = &containers[&id];
        assert_eq!(container.memory_bytes, 1_000_000);
        assert_eq!(container.pids, 1);
        assert_eq!(container.process_pids, vec![100]);
    }

    #[test]
    fn test_collect_reads_a_process_cgroup_once_not_every_tick() {
        let id = "e".repeat(64);
        let proc_root = tempfile::tempdir().unwrap();
        let cgroup_root = tempfile::tempdir().unwrap();
        let cgroup_file = proc_root.path().join("42/cgroup");
        std::fs::create_dir_all(cgroup_file.parent().unwrap()).unwrap();
        std::fs::write(
            &cgroup_file,
            format!("0::/system.slice/docker-{id}.scope\n"),
        )
        .unwrap();

        let mut tracker = ContainerTracker::with_roots(
            proc_root.path().to_path_buf(),
            cgroup_root.path().to_path_buf(),
        );
        tracker.meta_cache.last_query = Some(std::time::Instant::now());
        tracker.meta_cache.unknown.insert(id.clone());
        let started = |start_time_secs| ProcessSnapshot {
            start_time_secs,
            ..process(42, 42, 1)
        };
        assert_eq!(tracker.collect(&[started(100)]).len(), 1);

        // Unchanged process: the cached cgroup is used, the file not read.
        std::fs::remove_file(&cgroup_file).unwrap();
        assert_eq!(tracker.collect(&[started(100)]).len(), 1);

        // Same PID, new process: its cgroup is read afresh.
        assert!(tracker.collect(&[started(200)]).is_empty());
    }

    #[test]
    fn test_collect_fills_limits_and_io_from_the_cgroup() {
        let id = "c".repeat(64);
        let proc_root = tempfile::tempdir().unwrap();
        let cgroup_root = tempfile::tempdir().unwrap();
        let scope = format!("system.slice/docker-{id}.scope");
        let write = |path: std::path::PathBuf, content: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        };
        write(
            proc_root.path().join("42/cgroup"),
            &format!("0::/{scope}\n"),
        );
        write(
            proc_root.path().join("42/net/dev"),
            "h1\nh2\n  eth0: 100 1 0 0 0 0 0 0 200 2 0 0 0 0 0 0\n",
        );
        std::fs::create_dir_all(proc_root.path().join("42/ns")).unwrap();
        std::os::unix::fs::symlink("net:[2]", proc_root.path().join("42/ns/net")).unwrap();
        std::fs::create_dir_all(proc_root.path().join("self/ns")).unwrap();
        std::os::unix::fs::symlink("net:[1]", proc_root.path().join("self/ns/net")).unwrap();
        write(cgroup_root.path().join("cgroup.controllers"), "memory io\n");
        write(
            cgroup_root.path().join(&scope).join("memory.max"),
            "1000000\n",
        );
        write(
            cgroup_root.path().join(&scope).join("io.stat"),
            "8:0 rbytes=5 wbytes=7\n",
        );

        let mut tracker = ContainerTracker::with_roots(
            proc_root.path().to_path_buf(),
            cgroup_root.path().to_path_buf(),
        );
        // No API socket in the test: do not ask the real ones.
        tracker.set_docker_socket(proc_root.path().join("no.sock"));
        tracker.meta_cache.last_query = Some(std::time::Instant::now());
        tracker.meta_cache.unknown.insert(id.clone());
        let containers = tracker.collect(&[process(42, 42, 250_000)]);

        let container = &containers[0];
        assert_eq!(container.memory_limit_bytes, Some(1_000_000));
        assert_eq!(container.memory_percent(), Some(25.0));
        assert_eq!(container.block_read_bytes, Some(5));
        assert_eq!(container.block_write_bytes, Some(7));
        assert_eq!(container.net_rx_bytes, Some(100));
        assert_eq!(container.net_tx_bytes, Some(200));

        let detail = container_detail_at(
            proc_root.path(),
            cgroup_root.path(),
            &id,
            &containers,
            &[process(42, 42, 250_000)],
        );
        assert_eq!(detail.memory_percent, Some(25.0));
        assert_eq!(detail.cgroup_memory_max, Some(1_000_000));
        assert_eq!(detail.cgroup_pids_max, None);
        assert_eq!(detail.cgroup_path, format!("/{scope}"));
        assert_eq!(detail.net_rx_bytes, Some(100));
    }

    #[test]
    fn test_container_detail_without_a_readable_cgroup_has_no_path() {
        let id = "d".repeat(64);
        let empty = tempfile::tempdir().unwrap();
        let containers = [Container {
            id: id.clone(),
            process_pids: vec![42],
            ..Default::default()
        }];
        let detail = container_detail_at(empty.path(), empty.path(), &id, &containers, &[]);
        // No guessed docker scope path for a container we could not look at.
        assert!(detail.cgroup_path.is_empty());
        assert_eq!(detail.cgroup_memory_max, None);
    }

    #[test]
    fn test_container_of_cgroup_file_reads_the_unified_line() {
        let id = "b".repeat(64);
        let content = format!("0::/system.slice/docker-{id}.scope\n");
        let membership = Membership::of_cgroup_file(&content).expect("in a container");
        assert_eq!(membership.id, id);
        assert_eq!(membership.runtime, ContainerRuntime::Docker);
        assert_eq!(
            membership.cgroups.unified,
            Some(format!("/system.slice/docker-{id}.scope"))
        );
        assert_eq!(Membership::of_cgroup_file("0::/user.slice\n"), None);
    }

    #[test]
    fn test_container_sockets_try_configured_docker_socket_first() {
        let sockets = container_socket_candidates(
            Path::new("/srv/docker.sock"),
            None,
            Some(std::ffi::OsStr::new("/run/user/1000")),
        );
        assert_eq!(
            sockets,
            vec![
                PathBuf::from("/srv/docker.sock"),
                PathBuf::from("/run/user/1000/docker.sock"),
                PathBuf::from("/run/user/1000/podman/podman.sock"),
                PathBuf::from("/run/podman/podman.sock"),
            ]
        );
    }

    #[test]
    fn test_container_sockets_include_docker_host() {
        let sockets = container_socket_candidates(
            Path::new(DEFAULT_DOCKER_SOCKET),
            Some(std::ffi::OsStr::new(
                "unix:///home/me/.docker/run/docker.sock",
            )),
            None,
        );
        assert_eq!(
            sockets[1],
            PathBuf::from("/home/me/.docker/run/docker.sock")
        );

        // A TCP DOCKER_HOST is no socket; a repeated socket is asked once.
        let sockets = container_socket_candidates(
            Path::new(DEFAULT_DOCKER_SOCKET),
            Some(std::ffi::OsStr::new("tcp://10.0.0.1:2375")),
            None,
        );
        assert_eq!(sockets.len(), 2);
        let sockets = container_socket_candidates(
            Path::new(DEFAULT_DOCKER_SOCKET),
            Some(std::ffi::OsStr::new("unix:///var/run/docker.sock")),
            None,
        );
        assert_eq!(sockets.len(), 2);
    }

    /// Answer one API request on a new socket `name` in `dir` with `body`.
    fn serve_once(
        dir: &Path,
        name: &str,
        body: &'static str,
    ) -> (PathBuf, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let path = dir.join(name);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        // Give up after a while, so a socket nobody asks fails the test
        // instead of hanging it.
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let handle = std::thread::spawn(move || {
            let accepted = loop {
                match listener.accept() {
                    Ok((stream, _)) => break Some(stream),
                    Err(_) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break None,
                }
            };
            if let Some(mut stream) = accepted {
                stream.set_nonblocking(false).unwrap();
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request);
                let response =
                    format!("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{body}");
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (path, handle)
    }

    #[test]
    fn test_query_container_metadata_asks_every_socket() {
        // Docker and Podman side by side: each knows only its own containers.
        let dir = tempfile::tempdir().unwrap();
        let (docker, docker_server) = serve_once(
            dir.path(),
            "docker.sock",
            r#"[{"Id": "aaaa", "Image": "nginx", "Names": ["/web"]}]"#,
        );
        let (podman, podman_server) = serve_once(
            dir.path(),
            "podman.sock",
            r#"[{"Id": "bbbb", "Image": "redis", "Names": ["cache"]}]"#,
        );

        let metadata = query_container_metadata_from_socket(&[
            docker,
            dir.path().join("missing.sock"),
            podman,
        ]);
        docker_server.join().unwrap();
        podman_server.join().unwrap();

        assert_eq!(metadata["aaaa"].name, "web");
        assert_eq!(metadata["bbbb"].name, "cache");
    }

    fn meta(name: &str) -> ContainerMeta {
        ContainerMeta {
            name: name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_metadata_cache_does_not_ask_again_for_an_unknown_container() {
        let mut cache = MetadataCache::default();
        let ids = ["a".repeat(64)];
        let start = std::time::Instant::now();
        let mut queries = 0;
        for tick in 0..5 {
            let now = start + std::time::Duration::from_secs(tick);
            cache.update(ids.iter(), now, || {
                queries += 1;
                HashMap::new()
            });
        }
        assert_eq!(
            queries, 1,
            "a container no socket knows must not cost a query every tick"
        );

        // …but it is asked about again once the answer is old.
        cache.update(ids.iter(), start + METADATA_MAX_AGE, || {
            queries += 1;
            HashMap::new()
        });
        assert_eq!(queries, 2);
    }

    #[test]
    fn test_metadata_cache_asks_about_a_new_container_and_forgets_gone_ones() {
        let mut cache = MetadataCache::default();
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let now = std::time::Instant::now();
        cache.update([a.clone()].iter(), now, || {
            HashMap::from([(a.clone(), meta("one"))])
        });
        assert_eq!(cache.get(&a).map(|m| m.name.as_str()), Some("one"));

        let mut asked = false;
        cache.update([b.clone()].iter(), now, || {
            asked = true;
            HashMap::from([(b.clone(), meta("two"))])
        });
        assert!(
            asked,
            "a container not seen before is asked about right away"
        );
        assert!(
            cache.get(&a).is_none(),
            "a container that is gone is forgotten"
        );
        assert_eq!(cache.get(&b).map(|m| m.name.as_str()), Some("two"));
    }

    #[test]
    fn test_container_sockets_skip_rootless_podman_without_runtime_dir() {
        let sockets = container_socket_candidates(Path::new("/var/run/docker.sock"), None, None);
        assert!(!sockets.iter().any(|p| p.as_os_str().is_empty()));
        assert_eq!(sockets.len(), 2);
    }

    #[test]
    fn test_extract_container_id_docker_direct() {
        let id = "a".repeat(64);
        let path = format!("/docker/{id}");
        let result = extract_container_id(&path);
        assert_eq!(result, Some((id, ContainerRuntime::Docker)));
    }

    #[test]
    fn test_extract_container_id_docker_systemd_scope() {
        let id = "b".repeat(64);
        let path = format!("/system.slice/docker-{id}.scope");
        let result = extract_container_id(&path);
        assert_eq!(result, Some((id, ContainerRuntime::Docker)));
    }

    #[test]
    fn test_extract_container_id_podman_libpod() {
        let id = "c".repeat(64);
        let path = format!("/machine.slice/libpod-{id}.scope");
        let result = extract_container_id(&path);
        assert_eq!(result, Some((id, ContainerRuntime::Podman)));
    }

    #[test]
    fn test_extract_container_id_podman_user_slice() {
        let id = "d".repeat(64);
        let path =
            format!("/user.slice/user-1000.slice/user@1000.service/app.slice/libpod-{id}.scope");
        let result = extract_container_id(&path);
        assert_eq!(result, Some((id, ContainerRuntime::Podman)));
    }

    #[test]
    fn test_extract_container_id_podman_libpod_parent() {
        let id = "e".repeat(64);
        let path = format!("/libpod_parent/{id}");
        let result = extract_container_id(&path);
        assert_eq!(result, Some((id, ContainerRuntime::Podman)));
    }

    #[test]
    fn test_extract_container_id_docker_inside_a_compose_slice() {
        // The "docker-" of the slice name comes first and is no container ID.
        let id = "1".repeat(64);
        let path = format!("/system.slice/docker-compose-web.slice/docker-{id}.scope");
        assert_eq!(
            extract_container_id(&path),
            Some((id, ContainerRuntime::Docker))
        );
    }

    #[test]
    fn test_extract_container_id_containerd() {
        let id = "2".repeat(64);
        let path = format!(
            "/kubepods.slice/kubepods-besteffort.slice/kubepods-besteffort-pod1234.slice/cri-containerd-{id}.scope"
        );
        assert_eq!(
            extract_container_id(&path),
            Some((id, ContainerRuntime::Containerd))
        );
    }

    #[test]
    fn test_extract_container_id_cri_o() {
        let id = "3".repeat(64);
        let path = format!("/kubepods.slice/kubepods-pod1234.slice/crio-{id}.scope");
        assert_eq!(
            extract_container_id(&path),
            Some((id, ContainerRuntime::CriO))
        );
        // conmon, CRI-O's monitor process, runs next to the container.
        let conmon = format!(
            "/kubepods.slice/kubepods-pod1234.slice/crio-conmon-{}.scope",
            "3".repeat(64)
        );
        assert_eq!(extract_container_id(&conmon), None);
    }

    #[test]
    fn test_extract_container_id_kubepods_cgroupfs_driver() {
        let id = "4".repeat(64);
        let path = format!("/kubepods/besteffort/pod0c4f6f2e-8a51-4b8d-9f3b-1b2c3d4e5f60/{id}");
        assert_eq!(
            extract_container_id(&path),
            Some((id, ContainerRuntime::Unknown))
        );
    }

    #[test]
    fn test_extract_container_id_rejects_ids_of_the_wrong_length() {
        let long = "5".repeat(65);
        assert_eq!(
            extract_container_id(&format!("/system.slice/docker-{long}.scope")),
            None
        );
        assert_eq!(extract_container_id(&format!("/docker/{long}")), None);
    }

    #[test]
    fn test_extract_container_id_no_match() {
        assert!(extract_container_id("/system.slice/sshd.service").is_none());
        assert!(extract_container_id("/user.slice/user-1000.slice").is_none());
        assert!(extract_container_id("/").is_none());
        assert!(extract_container_id("").is_none());
    }

    #[test]
    fn test_extract_container_id_short_hex_no_match() {
        // 32 chars is not long enough (need 64)
        let short_id = "a".repeat(32);
        let path = format!("/docker/{short_id}");
        assert!(extract_container_id(&path).is_none());
    }

    #[test]
    fn test_parse_container_json_docker() {
        let body = r#"[
            {"Id": "abc123def456abc123def456abc123def456abc123def456abc123def456abcd", "Image": "nginx:latest", "Names": ["/my-nginx"]},
            {"Id": "999888777666555444333222111000aaabbbcccdddeeefffaaabbbcccdddeee", "Image": "redis:7", "Names": ["/cache"]}
        ]"#;
        let map = parse_container_json(body).unwrap();
        assert_eq!(map.len(), 2);
        let nginx = map
            .get("abc123def456abc123def456abc123def456abc123def456abc123def456abcd")
            .unwrap();
        assert_eq!(nginx.name, "my-nginx"); // Leading / stripped
        assert_eq!(nginx.image, "nginx:latest");
    }

    #[test]
    fn test_container_meta_fills_state_status_and_created() {
        let body = r#"[{"Id": "aa", "Image": "nginx", "Names": ["/web"], "State": "paused", "Status": "Up 3 hours (Paused)", "Created": 1700000000}]"#;
        let map = parse_container_json(body).unwrap();
        let mut container = Container::default();
        map["aa"].apply_to(&mut container);
        assert_eq!(container.state, ContainerState::Paused);
        assert_eq!(container.status, "Up 3 hours (Paused)");
        assert_eq!(
            container.created.map(|created| created.timestamp()),
            Some(1_700_000_000)
        );
    }

    #[test]
    fn test_parse_container_json_podman_no_slash() {
        let body = r#"[{"Id": "aabbccdd11223344aabbccdd11223344aabbccdd11223344aabbccdd11223344", "Image": "alpine:3.19", "Names": ["my-alpine"]}]"#;
        let map = parse_container_json(body).unwrap();
        let c = map
            .get("aabbccdd11223344aabbccdd11223344aabbccdd11223344aabbccdd11223344")
            .unwrap();
        assert_eq!(c.name, "my-alpine");
        assert_eq!(c.image, "alpine:3.19");
    }

    #[test]
    fn test_parse_container_json_empty() {
        let map = parse_container_json("[]").unwrap();
        assert!(map.is_empty());
    }

    #[test]
    fn test_parse_container_json_invalid() {
        let map = parse_container_json("not json").unwrap();
        assert!(map.is_empty());
    }

    #[test]
    fn test_collect_container_detail_unknown_multibyte_id_does_not_panic() {
        let detail = collect_container_detail("xäääääääääääää", &[], &[]);
        assert_eq!(detail.status, "not found");
    }

    #[test]
    fn test_parse_container_json_sanitizes_name_and_image() {
        let body = r#"[{"Id": "aabbccdd11223344aabbccdd11223344aabbccdd11223344aabbccdd11223344", "Image": "evil\u001b]0;x\u0007:latest", "Names": ["/n\u001b[2Jame"]}]"#;
        let map = parse_container_json(body).unwrap();
        let c = map
            .get("aabbccdd11223344aabbccdd11223344aabbccdd11223344aabbccdd11223344")
            .unwrap();
        assert_eq!(c.name, "n?[2Jame");
        assert_eq!(c.image, "evil?]0;x?:latest");
    }

    #[test]
    fn test_parse_container_json_missing_fields() {
        let body = r#"[{"Id": "", "Image": "test", "Names": []}]"#;
        let map = parse_container_json(body).unwrap();
        assert!(map.is_empty()); // Empty ID should be skipped
    }
}
