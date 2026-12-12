//! # 📊 Data Models
//!
//! Serializable data structures describing the system state, plus the
//! config file, signal and process-identity types frontends work with.
//!
//! These models are the **contract** between the collector and any
//! frontend: they hold data, not UI logic.
//!
//! ## 🎯 Conventions
//!
//! - Snapshot types derive `Debug`, `Clone`, `Serialize` and `Deserialize`,
//!   so a [`SystemSnapshot`] can be exported as JSON
//! - Sizes are in **bytes** (`u64`) unless the field name says otherwise
//!   (`l2_size_kb`, `frequency_mhz`) — formatting is the frontend's job
//! - Percentages are `f32`, `0.0..=100.0`; a process's CPU percentage is per
//!   core and can exceed 100 on multi-core systems
//! - `Option` marks a value that can be absent, such as a container without
//!   a memory limit
//! - Graph history is not part of a snapshot; see [`crate::history`]

mod battery;
mod config;
mod connection;
mod container;
mod container_detail;
mod cpu;
mod disk;
mod gpu;
mod memory;
mod network;
mod pressure;
mod process;
mod process_detail;
mod sensor;
mod signal;
mod system;

pub use battery::{BatterySnapshot, BatteryState};
pub use config::{
    AppConfig, ConfigError, ConfigLocation, ExportFormat, REFRESH_MS_MAX, REFRESH_MS_MIN,
    backup_config_file, clamp_refresh_ms,
};
pub use connection::{NetConnection, NetProtocol, NetState};
pub use container::{Container, ContainerRuntime, ContainerState};
pub use container_detail::{ContainerDetail, ContainerProcess};
pub(crate) use cpu::CpuTimes;
pub use cpu::{
    CoreTopology, CoreType, CpuCoreSnapshot, CpuSnapshot, CpuTopology, ThrottleSnapshot,
};
pub use disk::{DiskKind, DiskSnapshot};
pub use gpu::{
    GpuPcieLink, GpuPowerState, GpuProcess, GpuProcessKind, GpuSnapshot, GpuTemperature,
    GpuTemperatureSource, GpuThrottle, GpuThrottleReason, GpuVendor,
};
pub use memory::MemorySnapshot;
pub use network::NetworkSnapshot;
pub use pressure::{PsiLine, PsiResource, PsiSnapshot};
pub use process::{ProcessSnapshot, ProcessSortField, ProcessState, SortDirection, sort_processes};
pub use process_detail::{
    CgroupEntry, MemoryMapEntry, MemoryRegion, NamespaceEntry, ProcessDetail, SharedLibrary,
};
pub use sensor::{FanSnapshot, SensorSnapshot};
pub use signal::{ProcessIdentity, ProcessSignal, SignalError, SignalResult, send_signal_to};
pub use system::SystemInfo;

use serde::{Deserialize, Serialize};

/// 📸 A complete snapshot of the system state at a single point in time.
///
/// This is the primary data structure that frontends consume. It contains
/// everything needed to render a full system monitoring dashboard.
///
/// # Examples
///
/// ```
/// use raptop_core::models::SystemSnapshot;
///
/// let snapshot = SystemSnapshot::default();
/// assert!(snapshot.cpu.cores.is_empty());
/// assert_eq!(snapshot.memory.total_bytes, 0);
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemSnapshot {
    /// ⏰ Timestamp when this snapshot was taken (UTC).
    pub timestamp: chrono::DateTime<chrono::Utc>,

    /// 🖥️ Static system information (hostname, OS, kernel, etc.).
    pub system_info: SystemInfo,

    /// 🧠 CPU metrics — global usage, per-core breakdown, frequency.
    pub cpu: CpuSnapshot,

    /// 🧮 Memory and swap usage.
    pub memory: MemorySnapshot,

    /// 💾 Disk usage and I/O statistics.
    pub disks: Vec<DiskSnapshot>,

    /// 🌐 Network interface statistics.
    pub networks: Vec<NetworkSnapshot>,

    /// 📋 Process list with per-process metrics.
    pub processes: Vec<ProcessSnapshot>,

    /// 🌡️ Temperature sensors and hardware components.
    pub sensors: Vec<SensorSnapshot>,

    /// 🌀 Fan speed readings (from /sys/class/hwmon/).
    pub fans: Vec<FanSnapshot>,

    /// 🔌 Active network connections (TCP/UDP sockets).
    pub connections: Vec<NetConnection>,

    /// 🔋 Battery / power supply snapshots (empty on desktops).
    pub batteries: Vec<BatterySnapshot>,

    /// 🎮 Intel GPUs (`i915` / `xe`); empty without one.
    #[serde(default)]
    pub gpus: Vec<GpuSnapshot>,

    /// 🐳 Containers detected on the system (Docker + Podman).
    pub containers: Vec<Container>,

    /// ⚖️ System load averages (1, 5, 15 minutes).
    pub load_average: LoadAverage,

    /// ⏱️ System uptime in seconds.
    pub uptime_secs: u64,

    /// ⏱️ Pressure Stall Information (PSI) for CPU, memory, and I/O.
    pub pressure: PsiSnapshot,

    /// 🎲 Kernel entropy pool — available bits and pool size.
    pub entropy_avail: u32,
    /// 🎲 Kernel entropy pool capacity in bits.
    pub entropy_pool_size: u32,
}

impl Default for SystemSnapshot {
    fn default() -> Self {
        Self {
            timestamp: chrono::Utc::now(),
            system_info: SystemInfo::default(),
            cpu: CpuSnapshot::default(),
            memory: MemorySnapshot::default(),
            disks: Vec::new(),
            networks: Vec::new(),
            processes: Vec::new(),
            sensors: Vec::new(),
            fans: Vec::new(),
            connections: Vec::new(),
            batteries: Vec::new(),
            gpus: Vec::new(),
            containers: Vec::new(),
            load_average: LoadAverage::default(),
            uptime_secs: 0,
            pressure: PsiSnapshot::default(),
            entropy_avail: 0,
            entropy_pool_size: 0,
        }
    }
}

/// ⚖️ System load averages.
///
/// Represents the average number of processes in the run queue over
/// the last 1, 5, and 15 minutes.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct LoadAverage {
    /// Load average over the last 1 minute.
    pub one: f64,
    /// Load average over the last 5 minutes.
    pub five: f64,
    /// Load average over the last 15 minutes.
    pub fifteen: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_system_snapshot_default_is_valid() {
        let snap = SystemSnapshot::default();
        assert!(snap.processes.is_empty());
        assert!(snap.disks.is_empty());
        assert!(snap.networks.is_empty());
        assert!(snap.sensors.is_empty());
        assert!(snap.connections.is_empty());
        assert!(snap.batteries.is_empty());
        assert!(snap.containers.is_empty());
        assert_eq!(snap.uptime_secs, 0);
        assert_eq!(snap.load_average.one, 0.0);
    }

    #[test]
    fn test_system_snapshot_is_serializable() {
        let snap = SystemSnapshot::default();
        let json = serde_json::to_string(&snap).expect("should serialize");
        assert!(json.contains("timestamp"));
        assert!(json.contains("cpu"));
        assert!(json.contains("memory"));
    }

    #[test]
    fn test_system_snapshot_roundtrip() {
        let snap = SystemSnapshot::default();
        let json = serde_json::to_string(&snap).expect("serialize");
        let deserialized: SystemSnapshot = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(deserialized.uptime_secs, snap.uptime_secs);
    }
}
