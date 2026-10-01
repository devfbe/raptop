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

/// Keeps what container detection learns across refreshes.
pub(super) struct ContainerTracker {
    /// Docker API socket, tried before the Podman sockets.
    docker_socket: PathBuf,
    /// Cached container metadata (image, name) from Docker/Podman socket API.
    /// Key is the full 64-char container ID.
    meta_cache: HashMap<String, ContainerMeta>,
}

/// Cached metadata for a container obtained from the Docker/Podman socket API.
#[derive(Debug, Clone)]
struct ContainerMeta {
    name: String,
    image: String,
}

impl ContainerTracker {
    /// A tracker that asks [`DEFAULT_DOCKER_SOCKET`] for metadata.
    pub(super) fn new() -> Self {
        Self {
            docker_socket: PathBuf::from(DEFAULT_DOCKER_SOCKET),
            meta_cache: HashMap::new(),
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

    pub(super) fn collect(&mut self, processes: &[ProcessSnapshot]) -> Vec<Container> {
        let mut container_map = aggregate_usage(processes, |proc| {
            let content = std::fs::read_to_string(format!("/proc/{}/cgroup", proc.pid)).ok()?;
            container_of_cgroup_file(&content)
        });

        // Enrich with metadata from Docker/Podman socket API.
        // Only query the socket if we have containers that are missing from the cache.
        if !container_map.is_empty() {
            let needs_refresh = container_map
                .keys()
                .any(|id| !self.meta_cache.contains_key(id));
            if needs_refresh {
                let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
                let sockets =
                    container_socket_candidates(&self.docker_socket, runtime_dir.as_deref());
                let fresh = query_container_metadata_from_socket(&sockets);
                self.meta_cache.extend(fresh);
            }

            for container in container_map.values_mut() {
                if let Some(meta) = self.meta_cache.get(&container.id) {
                    if !meta.name.is_empty() {
                        container.name.clone_from(&meta.name);
                    }
                    if !meta.image.is_empty() {
                        container.image.clone_from(&meta.image);
                    }
                }
            }
        }

        let mut containers: Vec<Container> = container_map.into_values().collect();
        containers.sort_by(|a, b| a.name.cmp(&b.name));
        containers
    }
}

/// Add up the usage of `processes` per container. `container_of` tells which
/// container (ID and runtime) a process runs in, if any.
fn aggregate_usage(
    processes: &[ProcessSnapshot],
    mut container_of: impl FnMut(&ProcessSnapshot) -> Option<(String, ContainerRuntime)>,
) -> HashMap<String, Container> {
    let mut container_map: HashMap<String, Container> = HashMap::new();

    for proc in processes {
        // /proc lists every thread like a process, each with the whole
        // process's memory; counting them would multiply the container's
        // memory and PID count by its thread count.
        if proc.is_kernel_thread || proc.is_thread() {
            continue;
        }
        let Some((id, runtime)) = container_of(proc) else {
            continue;
        };

        let entry = container_map.entry(id.clone()).or_insert_with(|| {
            let short_id = id.get(..12).unwrap_or(&id).to_string();

            Container {
                id: id.clone(),
                short_id: short_id.clone(),
                name: short_id,
                image: String::new(),
                state: ContainerState::Running,
                status: "Running".to_string(),
                runtime,
                ..Default::default()
            }
        });

        entry.cpu_percent += proc.cpu_percent;
        entry.memory_bytes += proc.memory_bytes;
        entry.pids += 1;
        entry.process_pids.push(proc.pid);
    }

    container_map
}

/// The container a `/proc/<pid>/cgroup` file places its process in: the
/// first cgroup line whose path names one.
fn container_of_cgroup_file(content: &str) -> Option<(String, ContainerRuntime)> {
    content.lines().find_map(|line| {
        let (_, path) = line.split_once(':')?.1.split_once(':')?;
        extract_container_id(path)
    })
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
/// Looks up the container by ID in the current snapshot, then reads
/// cgroup v2 resource controllers (memory.max, memory.current,
/// cpu.max, pids.max, pids.current) and gathers per-process
/// breakdowns for all PIDs in the container.
///
/// Falls back gracefully with default/zero values when cgroup files
/// are unavailable.
pub(super) fn collect_container_detail(
    container_id: &str,
    containers: &[Container],
    processes: &[ProcessSnapshot],
) -> ContainerDetail {
    // Find the container in the current snapshot
    let container = containers.iter().find(|c| c.id == container_id);
    let Some(container) = container else {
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

    // ─── Discover the cgroup path for this container ────────
    let cgroup_path = find_container_cgroup_path(container_id, &container.process_pids);

    // ─── Read cgroup v2 resource limits ─────────────────────
    let (cgroup_memory_max, cgroup_memory_current) = read_cgroup_memory(&cgroup_path);
    let cgroup_cpu_max = read_cgroup_cpu_max(&cgroup_path);
    let (cgroup_pids_max, cgroup_pids_current) = read_cgroup_pids(&cgroup_path);

    // ─── Build per-process list ─────────────────────────────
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

    let mem_pct = if container.memory_limit_bytes > 0 {
        container.memory_bytes as f64 / container.memory_limit_bytes as f64 * 100.0
    } else {
        0.0
    };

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
        memory_percent: mem_pct as f32,
        pids: container.pids,
        cgroup_memory_max,
        cgroup_memory_current,
        cgroup_cpu_max,
        cgroup_pids_max,
        cgroup_pids_current,
        cgroup_path: sanitize_string(cgroup_path),
        net_rx_bytes: container.net_rx_bytes,
        net_tx_bytes: container.net_tx_bytes,
        block_read_bytes: container.block_read_bytes,
        block_write_bytes: container.block_write_bytes,
        processes: container_processes,
    }
}

/// Find the cgroup path for a container by scanning its processes.
///
/// Reads `/proc/PID/cgroup` for the first available PID and extracts
/// the cgroup v2 unified path (hierarchy 0).
fn find_container_cgroup_path(container_id: &str, pids: &[u32]) -> String {
    for &pid in pids {
        let cgroup_file = format!("/proc/{pid}/cgroup");
        let Ok(content) = std::fs::read_to_string(&cgroup_file) else {
            continue;
        };
        for line in content.lines() {
            let parts: Vec<&str> = line.splitn(3, ':').collect();
            if parts.len() == 3 && parts[0] == "0" {
                // cgroup v2 unified hierarchy
                return parts[2].to_string();
            }
        }
    }
    // Fallback: construct a plausible path
    format!("/system.slice/docker-{container_id}.scope")
}

/// Read cgroup v2 memory limits and current usage.
///
/// Returns `(memory_max_bytes, memory_current_bytes)`.
/// `memory_max` is `u64::MAX` when set to "max" (unlimited).
fn read_cgroup_memory(cgroup_path: &str) -> (u64, u64) {
    let base = format!("/sys/fs/cgroup{cgroup_path}");

    let memory_max = std::fs::read_to_string(format!("{base}/memory.max"))
        .map(|s| {
            let trimmed = s.trim();
            if trimmed == "max" {
                u64::MAX
            } else {
                trimmed.parse::<u64>().unwrap_or(0)
            }
        })
        .unwrap_or(0);

    let memory_current = std::fs::read_to_string(format!("{base}/memory.current"))
        .map(|s| s.trim().parse::<u64>().unwrap_or(0))
        .unwrap_or(0);

    (memory_max, memory_current)
}

/// Read cgroup v2 CPU max quota.
///
/// Returns the raw content of `cpu.max` (e.g., "100000 100000" or "max 100000").
fn read_cgroup_cpu_max(cgroup_path: &str) -> String {
    let base = format!("/sys/fs/cgroup{cgroup_path}");
    std::fs::read_to_string(format!("{base}/cpu.max"))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "N/A".to_string())
}

/// Read cgroup v2 PIDs limit and current count.
///
/// Returns `(pids_max, pids_current)`.
/// `pids_max` is `u64::MAX` when set to "max" (unlimited).
fn read_cgroup_pids(cgroup_path: &str) -> (u64, u64) {
    let base = format!("/sys/fs/cgroup{cgroup_path}");

    let pids_max = std::fs::read_to_string(format!("{base}/pids.max"))
        .map(|s| {
            let trimmed = s.trim();
            if trimmed == "max" {
                u64::MAX
            } else {
                trimmed.parse::<u64>().unwrap_or(0)
            }
        })
        .unwrap_or(0);

    let pids_current = std::fs::read_to_string(format!("{base}/pids.current"))
        .map(|s| s.trim().parse::<u64>().unwrap_or(0))
        .unwrap_or(0);

    (pids_max, pids_current)
}

/// Docker API socket used unless the config names another one.
pub const DEFAULT_DOCKER_SOCKET: &str = "/var/run/docker.sock";

/// Sockets to ask for container metadata, in order: the Docker socket,
/// then rootless Podman (`$XDG_RUNTIME_DIR/podman/podman.sock`, only when
/// `XDG_RUNTIME_DIR` is set), then root Podman.
fn container_socket_candidates(
    docker_socket: &Path,
    xdg_runtime_dir: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let mut sockets = vec![docker_socket.to_path_buf()];
    if let Some(dir) = xdg_runtime_dir.filter(|dir| !dir.is_empty()) {
        sockets.push(Path::new(dir).join("podman/podman.sock"));
    }
    sockets.push(PathBuf::from("/run/podman/podman.sock"));
    sockets
}

/// Query the Docker or Podman socket API for container metadata.
///
/// Tries `sockets` in order and returns the first non-empty map of full
/// container ID → metadata.
fn query_container_metadata_from_socket(sockets: &[PathBuf]) -> HashMap<String, ContainerMeta> {
    for sock_path in sockets {
        if !sock_path.exists() {
            continue;
        }
        if let Ok(result) = query_containers_via_socket(sock_path) {
            if !result.is_empty() {
                return result;
            }
        }
    }
    HashMap::new()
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

        map.insert(
            id,
            ContainerMeta {
                name: sanitize_display(name).into_owned(),
                image: sanitize_display(image).into_owned(),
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
        let containers =
            aggregate_usage(&processes, |_| Some((id.clone(), ContainerRuntime::Docker)));

        let container = &containers[&id];
        assert_eq!(container.memory_bytes, 1_000_000);
        assert_eq!(container.pids, 1);
        assert_eq!(container.process_pids, vec![100]);
    }

    #[test]
    fn test_container_of_cgroup_file_reads_the_unified_line() {
        let id = "b".repeat(64);
        let content = format!("0::/system.slice/docker-{id}.scope\n");
        assert_eq!(
            container_of_cgroup_file(&content),
            Some((id, ContainerRuntime::Docker))
        );
        assert_eq!(container_of_cgroup_file("0::/user.slice\n"), None);
    }

    #[test]
    fn test_container_sockets_try_configured_docker_socket_first() {
        let sockets = container_socket_candidates(
            Path::new("/srv/docker.sock"),
            Some(std::ffi::OsStr::new("/run/user/1000")),
        );
        assert_eq!(
            sockets,
            vec![
                PathBuf::from("/srv/docker.sock"),
                PathBuf::from("/run/user/1000/podman/podman.sock"),
                PathBuf::from("/run/podman/podman.sock"),
            ]
        );
    }

    #[test]
    fn test_container_sockets_skip_rootless_podman_without_runtime_dir() {
        let sockets = container_socket_candidates(Path::new("/var/run/docker.sock"), None);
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
