//! # 🐳 Container Models
//!
//! Data structures for container monitoring. Containers are detected by the
//! cgroup path of their processes (Docker, Podman, containerd and CRI-O),
//! which also tells the runtime apart.

use serde::{Deserialize, Serialize};

/// 🏭 Container runtime that manages this container.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContainerRuntime {
    /// 🐳 Docker Engine.
    Docker,
    /// 🦭 Podman (rootful or rootless).
    Podman,
    /// 📦 containerd's CRI plugin (Kubernetes).
    Containerd,
    /// 📦 CRI-O (Kubernetes).
    CriO,
    /// ❓ Unknown or unrecognized runtime.
    #[default]
    Unknown,
}

impl std::fmt::Display for ContainerRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Docker => write!(f, "Docker"),
            Self::Podman => write!(f, "Podman"),
            Self::Containerd => write!(f, "containerd"),
            Self::CriO => write!(f, "CRI-O"),
            Self::Unknown => write!(f, "Unknown"),
        }
    }
}

impl ContainerRuntime {
    /// Emoji icon for the container runtime.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Docker => "🐳",
            Self::Podman => "🦭",
            Self::Containerd | Self::CriO | Self::Unknown => "📦",
        }
    }
}

/// 📦 Snapshot of a single container (Docker or Podman).
///
/// # Examples
///
/// ```
/// use raptop_core::models::{Container, ContainerState, ContainerRuntime};
///
/// let container = Container::default();
/// assert!(container.id.is_empty());
/// assert_eq!(container.state, ContainerState::Unknown);
/// assert_eq!(container.runtime, ContainerRuntime::Unknown);
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Container {
    /// Full container ID (64 hex chars).
    pub id: String,
    /// Short container ID (first 12 chars).
    pub short_id: String,
    /// Container name (without leading /).
    pub name: String,
    /// Image name and tag (e.g., "nginx:latest").
    pub image: String,
    /// Container runtime state.
    pub state: ContainerState,
    /// Container status string (e.g., "Up 3 hours", "Exited (0) 5 minutes ago").
    pub status: String,
    /// When the container was created, as reported by the runtime's API.
    #[serde(default)]
    pub created: Option<chrono::DateTime<chrono::Utc>>,
    /// Container runtime (Docker, Podman, Unknown).
    pub runtime: ContainerRuntime,

    // — Resource usage —
    /// CPU usage percentage.
    pub cpu_percent: f32,
    /// Memory usage in bytes.
    pub memory_bytes: u64,
    /// Memory limit of the container's cgroup in bytes (`None` = no limit,
    /// or not readable).
    pub memory_limit_bytes: Option<u64>,
    /// Bytes received on the container's own network namespace (`None` when
    /// unknown, or when the container uses the host network).
    pub net_rx_bytes: Option<u64>,
    /// Bytes sent on the container's own network namespace.
    pub net_tx_bytes: Option<u64>,
    /// Bytes the container's cgroup read from block devices (`None` = unknown).
    pub block_read_bytes: Option<u64>,
    /// Bytes the container's cgroup wrote to block devices.
    pub block_write_bytes: Option<u64>,
    /// Number of PIDs inside the container.
    pub pids: u32,

    /// List of process PIDs that belong to this container.
    pub process_pids: Vec<u32>,
}

/// Backward-compatible type alias for existing code.
pub type DockerContainer = Container;

impl Container {
    /// Memory usage in percent of the limit, `None` without a limit.
    ///
    /// # Examples
    ///
    /// ```
    /// use raptop_core::models::Container;
    ///
    /// let limited = Container {
    ///     memory_bytes: 256,
    ///     memory_limit_bytes: Some(1024),
    ///     ..Default::default()
    /// };
    /// assert_eq!(limited.memory_percent(), Some(25.0));
    /// assert_eq!(Container::default().memory_percent(), None);
    /// ```
    pub fn memory_percent(&self) -> Option<f32> {
        memory_percent(self.memory_bytes, self.memory_limit_bytes)
    }
}

/// `used` in percent of `limit`, `None` without a (non-zero) limit.
pub(crate) fn memory_percent(used: u64, limit: Option<u64>) -> Option<f32> {
    let limit = limit.filter(|&limit| limit > 0)?;
    Some((used as f64 / limit as f64 * 100.0) as f32)
}

/// 🏃 Container runtime state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContainerState {
    /// Container is running.
    Running,
    /// Container is created but not started.
    Created,
    /// Container is restarting.
    Restarting,
    /// Container has exited.
    Exited,
    /// Container is paused.
    Paused,
    /// Container is being removed.
    Removing,
    /// Container is dead (unrecoverable error).
    Dead,
    /// Unknown state.
    #[default]
    Unknown,
}

impl ContainerState {
    /// Parse from Docker API status string.
    pub fn from_docker_status(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "running" => Self::Running,
            "created" => Self::Created,
            "restarting" => Self::Restarting,
            "exited" => Self::Exited,
            "paused" => Self::Paused,
            "removing" => Self::Removing,
            "dead" => Self::Dead,
            _ => Self::Unknown,
        }
    }

    /// Emoji indicator for the container state.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Running => "🟢",
            Self::Created => "🔵",
            Self::Restarting => "🔄",
            Self::Exited => "🔴",
            Self::Paused => "⏸️",
            Self::Removing => "🗑️",
            Self::Dead => "💀",
            Self::Unknown => "❓",
        }
    }
}

impl std::fmt::Display for ContainerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Running => write!(f, "Running"),
            Self::Created => write!(f, "Created"),
            Self::Restarting => write!(f, "Restarting"),
            Self::Exited => write!(f, "Exited"),
            Self::Paused => write!(f, "Paused"),
            Self::Removing => write!(f, "Removing"),
            Self::Dead => write!(f, "Dead"),
            Self::Unknown => write!(f, "Unknown"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_container_default() {
        let c = Container::default();
        assert!(c.id.is_empty());
        assert!(c.name.is_empty());
        assert_eq!(c.state, ContainerState::Unknown);
        assert_eq!(c.runtime, ContainerRuntime::Unknown);
        assert_eq!(c.cpu_percent, 0.0);
    }

    #[test]
    fn test_container_memory_percent() {
        let c = Container {
            memory_bytes: 500_000_000,
            memory_limit_bytes: Some(1_000_000_000),
            ..Default::default()
        };
        assert!((c.memory_percent().expect("has a limit") - 50.0).abs() < 0.1);
    }

    #[test]
    fn test_container_memory_percent_no_limit() {
        let c = Container {
            memory_bytes: 500_000_000,
            memory_limit_bytes: None,
            ..Default::default()
        };
        assert_eq!(c.memory_percent(), None);
    }

    #[test]
    fn test_container_state_from_docker() {
        assert_eq!(
            ContainerState::from_docker_status("running"),
            ContainerState::Running
        );
        assert_eq!(
            ContainerState::from_docker_status("Running"),
            ContainerState::Running
        );
        assert_eq!(
            ContainerState::from_docker_status("exited"),
            ContainerState::Exited
        );
        assert_eq!(
            ContainerState::from_docker_status("whatever"),
            ContainerState::Unknown
        );
    }

    #[test]
    fn test_container_state_display() {
        assert_eq!(ContainerState::Running.to_string(), "Running");
        assert_eq!(ContainerState::Exited.to_string(), "Exited");
        assert_eq!(ContainerState::Dead.to_string(), "Dead");
    }

    #[test]
    fn test_container_state_icon() {
        assert_eq!(ContainerState::Running.icon(), "🟢");
        assert_eq!(ContainerState::Exited.icon(), "🔴");
        assert_eq!(ContainerState::Dead.icon(), "💀");
    }

    #[test]
    fn test_container_runtime_display() {
        assert_eq!(ContainerRuntime::Docker.to_string(), "Docker");
        assert_eq!(ContainerRuntime::Podman.to_string(), "Podman");
        assert_eq!(ContainerRuntime::Unknown.to_string(), "Unknown");
    }

    #[test]
    fn test_container_runtime_icon() {
        assert_eq!(ContainerRuntime::Docker.icon(), "🐳");
        assert_eq!(ContainerRuntime::Podman.icon(), "🦭");
        assert_eq!(ContainerRuntime::Unknown.icon(), "📦");
    }

    #[test]
    fn test_container_serialization() {
        let c = Container {
            id: "abc123def456".to_string(),
            short_id: "abc123def456".to_string(),
            name: "my-nginx".to_string(),
            image: "nginx:latest".to_string(),
            state: ContainerState::Running,
            status: "Up 3 hours".to_string(),
            runtime: ContainerRuntime::Docker,
            cpu_percent: 2.5,
            memory_bytes: 128_000_000,
            memory_limit_bytes: Some(512_000_000),
            pids: 4,
            ..Default::default()
        };
        let json = serde_json::to_string(&c).expect("should serialize");
        assert!(json.contains("my-nginx"));
        assert!(json.contains("nginx:latest"));
        assert!(json.contains("Running"));
        assert!(json.contains("Docker"));
    }

    #[test]
    fn test_docker_type_alias_compat() {
        // DockerContainer is a type alias for Container — ensure backward compat
        let c: DockerContainer = Container::default();
        assert_eq!(c.runtime, ContainerRuntime::Unknown);
    }
}
