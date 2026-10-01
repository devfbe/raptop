//! # 🐳 Container Detail Models
//!
//! Deep-dive data structures for a single container, gathered from
//! cgroup v2 pseudo-files and process metadata. Includes resource
//! limits, per-process breakdown, cgroup path, and aggregated I/O.
//!
//! These structures are intentionally separate from [`Container`](super::Container)
//! because collecting them is expensive (multiple cgroup + `/proc`
//! reads) and only needed when the user drills into a specific
//! container.

use serde::{Deserialize, Serialize};

use super::{ContainerRuntime, ContainerState};

/// 🐳 Full detail view for a single container.
///
/// Populated by [`SystemCollector::collect_container_detail`](crate::collector::SystemCollector::collect_container_detail) from the
/// container's cgroup v2 hierarchy and per-process `/proc` data.
/// Fields that require elevated privileges and fail with EPERM are
/// set to sensible defaults (0 or empty).
///
/// # Examples
///
/// ```
/// use raptop_core::models::ContainerDetail;
///
/// let detail = ContainerDetail::default();
/// assert!(detail.id.is_empty());
/// assert!(detail.processes.is_empty());
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContainerDetail {
    // ─── Identity ────────────────────────────────────────────────
    /// Full container ID (64 hex chars).
    pub id: String,

    /// Short container ID (first 12 chars).
    pub short_id: String,

    /// Container name.
    pub name: String,

    /// Image name and tag (e.g., "nginx:latest").
    pub image: String,

    /// Container runtime state.
    pub state: ContainerState,

    /// Container status string (e.g., "Up 3 hours").
    pub status: String,

    /// Container runtime (Docker, Podman).
    pub runtime: ContainerRuntime,

    // ─── Aggregated resource usage ───────────────────────────────
    /// Total CPU usage percentage (sum of all container processes).
    pub cpu_percent: f32,

    /// Total memory usage in bytes (sum of all container processes).
    pub memory_bytes: u64,

    /// Memory limit in bytes (from cgroup `memory.max`, `None` = no limit).
    pub memory_limit_bytes: Option<u64>,

    /// Memory usage in percent of the limit, `None` without a limit.
    pub memory_percent: Option<f32>,

    /// Number of PIDs inside the container.
    pub pids: u32,

    // ─── Cgroup v2 resource limits ───────────────────────────────
    /// Cgroup memory limit in bytes (`memory.max`; `None` = no limit or
    /// not readable).
    pub cgroup_memory_max: Option<u64>,

    /// Memory charged to the cgroup in bytes (`memory.current`), if readable.
    pub cgroup_memory_current: Option<u64>,

    /// Cgroup CPU bandwidth limit as `<quota> <period>` (e.g. "100000 100000"
    /// or "max 100000"), if readable.
    pub cgroup_cpu_max: Option<String>,

    /// Cgroup task limit (`pids.max`; `None` = no limit or not readable).
    pub cgroup_pids_max: Option<u64>,

    /// Tasks in the cgroup (`pids.current`), if readable.
    pub cgroup_pids_current: Option<u64>,

    /// The container's cgroup path, empty if it could not be found.
    pub cgroup_path: String,

    // ─── Network I/O ─────────────────────────────────────────────
    /// Bytes received on the container's network namespace (`None` when
    /// unknown or on the host network).
    pub net_rx_bytes: Option<u64>,

    /// Bytes sent on the container's network namespace.
    pub net_tx_bytes: Option<u64>,

    // ─── Block I/O ───────────────────────────────────────────────
    /// Bytes the container's cgroup read from block devices, if known.
    pub block_read_bytes: Option<u64>,

    /// Bytes the container's cgroup wrote to block devices, if known.
    pub block_write_bytes: Option<u64>,

    // ─── Per-process breakdown ───────────────────────────────────
    /// Individual processes running inside this container.
    pub processes: Vec<ContainerProcess>,
}

/// 🔧 A single process inside a container.
///
/// Lightweight summary of a process for the container detail view.
///
/// # Examples
///
/// ```
/// use raptop_core::models::ContainerProcess;
///
/// let proc = ContainerProcess::default();
/// assert_eq!(proc.pid, 0);
/// assert!(proc.name.is_empty());
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContainerProcess {
    /// Process ID.
    pub pid: u32,

    /// Process name (from `/proc/PID/comm`).
    pub name: String,

    /// CPU usage percentage.
    pub cpu_percent: f32,

    /// Memory usage in bytes.
    pub memory_bytes: u64,

    /// Process state (e.g., "Running", "Sleeping").
    pub state: String,

    /// Full command line.
    pub command: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_container_detail_default() {
        let detail = ContainerDetail::default();
        assert!(detail.id.is_empty());
        assert!(detail.name.is_empty());
        assert!(detail.processes.is_empty());
        assert_eq!(detail.cpu_percent, 0.0);
        assert_eq!(detail.memory_bytes, 0);
        assert_eq!(detail.pids, 0);
        assert!(detail.cgroup_path.is_empty());
        assert_eq!(detail.state, ContainerState::Unknown);
        assert_eq!(detail.runtime, ContainerRuntime::Unknown);
    }

    #[test]
    fn test_container_process_default() {
        let proc = ContainerProcess::default();
        assert_eq!(proc.pid, 0);
        assert!(proc.name.is_empty());
        assert_eq!(proc.cpu_percent, 0.0);
        assert_eq!(proc.memory_bytes, 0);
    }

    #[test]
    fn test_container_detail_serialization() {
        let detail = ContainerDetail {
            id: "abc123def456789012345678901234567890123456789012345678901234abcd".to_string(),
            short_id: "abc123def456".to_string(),
            name: "my-nginx".to_string(),
            image: "nginx:latest".to_string(),
            state: ContainerState::Running,
            status: "Up 3 hours".to_string(),
            runtime: ContainerRuntime::Docker,
            cpu_percent: 5.2,
            memory_bytes: 256_000_000,
            memory_limit_bytes: Some(512_000_000),
            memory_percent: Some(50.0),
            pids: 4,
            cgroup_memory_max: Some(512_000_000),
            cgroup_memory_current: Some(256_000_000),
            cgroup_cpu_max: Some("100000 100000".to_string()),
            cgroup_pids_max: Some(4096),
            cgroup_pids_current: Some(4),
            cgroup_path: "/system.slice/docker-abc123.scope".to_string(),
            net_rx_bytes: Some(1_000_000),
            net_tx_bytes: Some(500_000),
            block_read_bytes: Some(2_000_000),
            block_write_bytes: Some(1_000_000),
            processes: vec![
                ContainerProcess {
                    pid: 1234,
                    name: "nginx".to_string(),
                    cpu_percent: 3.0,
                    memory_bytes: 128_000_000,
                    state: "Running".to_string(),
                    command: "nginx: master process".to_string(),
                },
                ContainerProcess {
                    pid: 1235,
                    name: "nginx".to_string(),
                    cpu_percent: 2.2,
                    memory_bytes: 128_000_000,
                    state: "Sleeping".to_string(),
                    command: "nginx: worker process".to_string(),
                },
            ],
        };

        let json = serde_json::to_string(&detail).expect("should serialize");
        assert!(json.contains("my-nginx"));
        assert!(json.contains("nginx:latest"));
        assert!(json.contains("Docker"));
        assert!(json.contains("1234"));
        assert!(json.contains("master process"));

        // Roundtrip
        let deserialized: ContainerDetail =
            serde_json::from_str(&json).expect("should deserialize");
        assert_eq!(deserialized.name, "my-nginx");
        assert_eq!(deserialized.processes.len(), 2);
        assert_eq!(deserialized.pids, 4);
        assert!((deserialized.cpu_percent - 5.2).abs() < 0.01);
    }

    #[test]
    fn test_container_process_serialization_roundtrip() {
        let proc = ContainerProcess {
            pid: 42,
            name: "redis-server".to_string(),
            cpu_percent: 1.5,
            memory_bytes: 64_000_000,
            state: "Running".to_string(),
            command: "redis-server *:6379".to_string(),
        };
        let json = serde_json::to_string(&proc).unwrap();
        let back: ContainerProcess = serde_json::from_str(&json).unwrap();
        assert_eq!(back.pid, 42);
        assert_eq!(back.name, "redis-server");
        assert!((back.cpu_percent - 1.5).abs() < 0.01);
    }
}
