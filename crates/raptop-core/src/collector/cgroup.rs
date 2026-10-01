//! # 🧺 Cgroup Accounting
//!
//! Where a process sits in the cgroup hierarchies (`/proc/<pid>/cgroup`),
//! and what a cgroup's limits and usage counters say — for the unified
//! (v2) hierarchy as well as the legacy (v1) controllers. Also the network
//! counters of a process's network namespace, which cgroups do not keep.

use std::path::Path;

/// Where a process sits in the cgroup hierarchies, from `/proc/<pid>/cgroup`.
///
/// Paths are relative to the hierarchy's mount point and start with `/`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct CgroupPaths {
    /// Path in the unified (v2) hierarchy — the `0::` line.
    pub(super) unified: Option<String>,
    /// Path in the v1 `memory` hierarchy.
    pub(super) memory_v1: Option<String>,
    /// Path in the v1 `pids` hierarchy.
    pub(super) pids_v1: Option<String>,
    /// Path in the v1 `cpu` hierarchy.
    pub(super) cpu_v1: Option<String>,
    /// Path in the v1 `blkio` hierarchy.
    pub(super) blkio_v1: Option<String>,
}

impl CgroupPaths {
    /// Parse the body of a `/proc/<pid>/cgroup` file.
    pub(super) fn parse(content: &str) -> Self {
        let mut paths = Self::default();
        for line in content.lines() {
            let Some((hierarchy, rest)) = line.split_once(':') else {
                continue;
            };
            let Some((controllers, path)) = rest.split_once(':') else {
                continue;
            };
            if hierarchy == "0" && controllers.is_empty() {
                paths.unified = Some(path.to_string());
                continue;
            }
            for controller in controllers.split(',') {
                let slot = match controller {
                    "memory" => &mut paths.memory_v1,
                    "pids" => &mut paths.pids_v1,
                    "cpu" => &mut paths.cpu_v1,
                    "blkio" => &mut paths.blkio_v1,
                    _ => continue,
                };
                *slot = Some(path.to_string());
            }
        }
        paths
    }

    /// The path worth showing: the unified one, else the v1 memory one.
    pub(super) fn display_path(&self) -> Option<&str> {
        self.unified.as_deref().or(self.memory_v1.as_deref())
    }
}

/// Limits and usage of one cgroup. `None` where the value is unknown —
/// or, for limits, where there is no limit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct CgroupStats {
    /// Memory limit in bytes (`memory.max` / `memory.limit_in_bytes`).
    pub(super) memory_limit: Option<u64>,
    /// Memory charged to the cgroup in bytes, page cache included.
    pub(super) memory_current: Option<u64>,
    /// Maximum number of tasks (`pids.max`).
    pub(super) pids_limit: Option<u64>,
    /// Current number of tasks (`pids.current`).
    pub(super) pids_current: Option<u64>,
    /// CPU bandwidth limit as `<quota> <period>` in µs, `max` for none.
    pub(super) cpu_max: Option<String>,
    /// Bytes read from block devices.
    pub(super) io_read_bytes: Option<u64>,
    /// Bytes written to block devices.
    pub(super) io_write_bytes: Option<u64>,
}

/// Read the limits and usage of the cgroup at `paths`, with the cgroup
/// file systems mounted under `cgroup_root` (normally `/sys/fs/cgroup`).
///
/// A pure v2 system has `cgroup.controllers` right in `cgroup_root`; on a
/// v1 or hybrid system the controllers live in `cgroup_root/<controller>`.
pub(super) fn read_stats(cgroup_root: &Path, paths: &CgroupPaths) -> CgroupStats {
    let unified = paths
        .unified
        .as_deref()
        .filter(|_| cgroup_root.join("cgroup.controllers").exists());
    match unified {
        Some(path) => read_v2_stats(&join(cgroup_root, path)),
        None => read_v1_stats(cgroup_root, paths),
    }
}

/// `root` joined with a cgroup path that starts with `/`.
fn join(root: &Path, cgroup_path: &str) -> std::path::PathBuf {
    root.join(cgroup_path.trim_start_matches('/'))
}

fn read_v2_stats(dir: &Path) -> CgroupStats {
    let (io_read_bytes, io_write_bytes) = match read_text(&dir.join("io.stat")) {
        Some(content) => {
            let (read, written) = parse_io_stat(&content);
            (Some(read), Some(written))
        }
        None => (None, None),
    };
    CgroupStats {
        memory_limit: read_text(&dir.join("memory.max")).and_then(|s| parse_limit(&s)),
        memory_current: read_u64(&dir.join("memory.current")),
        pids_limit: read_text(&dir.join("pids.max")).and_then(|s| parse_limit(&s)),
        pids_current: read_u64(&dir.join("pids.current")),
        cpu_max: read_text(&dir.join("cpu.max")),
        io_read_bytes,
        io_write_bytes,
    }
}

fn read_v1_stats(cgroup_root: &Path, paths: &CgroupPaths) -> CgroupStats {
    let dir = |controller: &str, path: &Option<String>| {
        path.as_deref()
            .map(|path| join(&cgroup_root.join(controller), path))
    };
    let memory = dir("memory", &paths.memory_v1);
    let pids = dir("pids", &paths.pids_v1);
    let cpu = dir("cpu", &paths.cpu_v1);
    let blkio = dir("blkio", &paths.blkio_v1);

    let (io_read_bytes, io_write_bytes) =
        match blkio.and_then(|dir| read_text(&dir.join("blkio.throttle.io_service_bytes"))) {
            Some(content) => {
                let (read, written) = parse_blkio_service_bytes(&content);
                (Some(read), Some(written))
            }
            None => (None, None),
        };
    let cpu_max = cpu.and_then(|dir| {
        let quota = read_text(&dir.join("cpu.cfs_quota_us"))?;
        let period = read_text(&dir.join("cpu.cfs_period_us"))?;
        // -1 is v1's "no quota"; say it the way v2 does.
        let quota = if quota == "-1" {
            "max".to_string()
        } else {
            quota
        };
        Some(format!("{quota} {period}"))
    });

    CgroupStats {
        memory_limit: memory
            .as_ref()
            .and_then(|dir| read_text(&dir.join("memory.limit_in_bytes")))
            .and_then(|s| parse_limit(&s)),
        memory_current: memory
            .as_ref()
            .and_then(|dir| read_u64(&dir.join("memory.usage_in_bytes"))),
        pids_limit: pids
            .as_ref()
            .and_then(|dir| read_text(&dir.join("pids.max")))
            .and_then(|s| parse_limit(&s)),
        pids_current: pids
            .as_ref()
            .and_then(|dir| read_u64(&dir.join("pids.current"))),
        cpu_max,
        io_read_bytes,
        io_write_bytes,
    }
}

/// v1 reports "no memory limit" as the largest page-aligned `i64`.
const V1_UNLIMITED: u64 = 1 << 62;

/// A limit file's value: `None` for `max` (v2) or v1's "unlimited", and
/// for anything unparsable.
fn parse_limit(text: &str) -> Option<u64> {
    let text = text.trim();
    if text == "max" {
        return None;
    }
    text.parse::<u64>()
        .ok()
        .filter(|&limit| limit < V1_UNLIMITED)
}

/// Sum `rbytes` and `wbytes` over all devices in a v2 `io.stat`.
fn parse_io_stat(content: &str) -> (u64, u64) {
    let mut read: u64 = 0;
    let mut written: u64 = 0;
    for field in content.split_whitespace() {
        if let Some(bytes) = field.strip_prefix("rbytes=") {
            read = read.saturating_add(bytes.parse().unwrap_or(0));
        } else if let Some(bytes) = field.strip_prefix("wbytes=") {
            written = written.saturating_add(bytes.parse().unwrap_or(0));
        }
    }
    (read, written)
}

/// Sum the `Read` and `Write` lines of a v1 `blkio.throttle.io_service_bytes`.
fn parse_blkio_service_bytes(content: &str) -> (u64, u64) {
    let mut read: u64 = 0;
    let mut written: u64 = 0;
    for line in content.lines() {
        let mut fields = line.split_whitespace();
        let (Some(_device), Some(op), Some(bytes)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let bytes: u64 = bytes.parse().unwrap_or(0);
        match op {
            "Read" => read = read.saturating_add(bytes),
            "Write" => written = written.saturating_add(bytes),
            _ => {}
        }
    }
    (read, written)
}

/// Total bytes received and sent on the network namespace of process `pid`,
/// loopback left out, read under `proc_root` (normally `/proc`).
///
/// `None` when the process shares our network namespace — a container on
/// the host network would otherwise be credited with the host's traffic —
/// or when the namespace cannot be inspected.
pub(super) fn read_net_totals(proc_root: &Path, pid: u32) -> Option<(u64, u64)> {
    let process_dir = proc_root.join(pid.to_string());
    let namespace = std::fs::read_link(process_dir.join("ns/net")).ok()?;
    let ours = std::fs::read_link(proc_root.join("self/ns/net")).ok()?;
    if namespace == ours {
        return None;
    }
    let content = read_text(&process_dir.join("net/dev"))?;
    Some(parse_net_dev_totals(&content))
}

/// Sum received and transmitted bytes of all interfaces but `lo` in a
/// `/proc/<pid>/net/dev` body.
fn parse_net_dev_totals(content: &str) -> (u64, u64) {
    let mut received: u64 = 0;
    let mut sent: u64 = 0;
    for line in content.lines().skip(2) {
        let Some((interface, counters)) = line.split_once(':') else {
            continue;
        };
        if interface.trim() == "lo" {
            continue;
        }
        let counters: Vec<u64> = counters
            .split_whitespace()
            .map(|value| value.parse().unwrap_or(0))
            .collect();
        if let (Some(rx), Some(tx)) = (counters.first(), counters.get(8)) {
            received = received.saturating_add(*rx);
            sent = sent.saturating_add(*tx);
        }
    }
    (received, sent)
}

/// A file's trimmed contents, `None` if it cannot be read.
fn read_text(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_text(path)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().expect("has a parent")).expect("create dirs");
        std::fs::write(path, content).expect("write fixture");
    }

    #[test]
    fn test_cgroup_paths_parse_unified_and_v1_lines() {
        let paths = CgroupPaths::parse(
            "12:pids:/docker/abc\n4:cpu,cpuacct:/docker/abc\n3:memory:/docker/abc\n0::/system.slice/x.scope\n",
        );
        assert_eq!(paths.unified.as_deref(), Some("/system.slice/x.scope"));
        assert_eq!(paths.memory_v1.as_deref(), Some("/docker/abc"));
        assert_eq!(paths.pids_v1.as_deref(), Some("/docker/abc"));
        assert_eq!(paths.cpu_v1.as_deref(), Some("/docker/abc"));
        assert_eq!(paths.blkio_v1, None);
        assert_eq!(paths.display_path(), Some("/system.slice/x.scope"));
    }

    #[test]
    fn test_read_stats_v2() {
        let root = tempfile::tempdir().expect("tempdir");
        write(
            &root.path().join("cgroup.controllers"),
            "cpu memory pids io\n",
        );
        let dir = root.path().join("system.slice/docker-1.scope");
        write(&dir.join("memory.max"), "536870912\n");
        write(&dir.join("memory.current"), "1048576\n");
        write(&dir.join("pids.max"), "max\n");
        write(&dir.join("pids.current"), "7\n");
        write(&dir.join("cpu.max"), "50000 100000\n");
        write(
            &dir.join("io.stat"),
            "259:0 rbytes=1000 wbytes=2000 rios=1 wios=2 dbytes=0 dios=0\n8:0 rbytes=24 wbytes=48\n",
        );

        let paths = CgroupPaths::parse("0::/system.slice/docker-1.scope\n");
        let stats = read_stats(root.path(), &paths);
        assert_eq!(
            stats,
            CgroupStats {
                memory_limit: Some(536_870_912),
                memory_current: Some(1_048_576),
                pids_limit: None,
                pids_current: Some(7),
                cpu_max: Some("50000 100000".to_string()),
                io_read_bytes: Some(1024),
                io_write_bytes: Some(2048),
            }
        );
    }

    #[test]
    fn test_read_stats_v1() {
        let root = tempfile::tempdir().expect("tempdir");
        let memory = root.path().join("memory/docker/abc");
        write(
            &memory.join("memory.limit_in_bytes"),
            "9223372036854771712\n",
        );
        write(&memory.join("memory.usage_in_bytes"), "4096\n");
        let pids = root.path().join("pids/docker/abc");
        write(&pids.join("pids.max"), "100\n");
        write(&pids.join("pids.current"), "3\n");
        let cpu = root.path().join("cpu/docker/abc");
        write(&cpu.join("cpu.cfs_quota_us"), "-1\n");
        write(&cpu.join("cpu.cfs_period_us"), "100000\n");
        write(
            &root
                .path()
                .join("blkio/docker/abc/blkio.throttle.io_service_bytes"),
            "8:0 Read 512\n8:0 Write 1024\n8:0 Total 1536\nTotal 1536\n",
        );

        let paths = CgroupPaths::parse(
            "9:blkio:/docker/abc\n5:pids:/docker/abc\n4:cpu,cpuacct:/docker/abc\n3:memory:/docker/abc\n0::/\n",
        );
        let stats = read_stats(root.path(), &paths);
        assert_eq!(stats.memory_limit, None, "v1's huge value means unlimited");
        assert_eq!(stats.memory_current, Some(4096));
        assert_eq!(stats.pids_limit, Some(100));
        assert_eq!(stats.pids_current, Some(3));
        assert_eq!(stats.cpu_max.as_deref(), Some("max 100000"));
        assert_eq!(stats.io_read_bytes, Some(512));
        assert_eq!(stats.io_write_bytes, Some(1024));
    }

    #[test]
    fn test_read_stats_of_a_missing_cgroup_is_all_unknown() {
        let root = tempfile::tempdir().expect("tempdir");
        let stats = read_stats(root.path(), &CgroupPaths::parse("0::/gone.scope\n"));
        assert_eq!(stats, CgroupStats::default());
    }

    const NET_DEV: &str = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 5000 50 0 0 0 0 0 0 5000 50 0 0 0 0 0 0
  eth0: 1200 10 0 0 0 0 0 0 3400 20 0 0 0 0 0 0
";

    #[test]
    fn test_read_net_totals_of_a_container_namespace() {
        let proc_root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(proc_root.path().join("self/ns")).expect("mkdir");
        std::os::unix::fs::symlink("net:[4026531840]", proc_root.path().join("self/ns/net"))
            .expect("symlink");
        std::fs::create_dir_all(proc_root.path().join("42/ns")).expect("mkdir");
        std::os::unix::fs::symlink("net:[4026532999]", proc_root.path().join("42/ns/net"))
            .expect("symlink");
        write(&proc_root.path().join("42/net/dev"), NET_DEV);
        std::fs::create_dir_all(proc_root.path().join("43/ns")).expect("mkdir");
        std::os::unix::fs::symlink("net:[4026531840]", proc_root.path().join("43/ns/net"))
            .expect("symlink");
        write(&proc_root.path().join("43/net/dev"), NET_DEV);

        assert_eq!(read_net_totals(proc_root.path(), 42), Some((1200, 3400)));
        // On the host network the counters are the host's, not the container's.
        assert_eq!(read_net_totals(proc_root.path(), 43), None);
        assert_eq!(read_net_totals(proc_root.path(), 44), None);
    }
}
