//! # 🧠 CPU Models
//!
//! Data structures for CPU usage metrics — global and per-core.
//! Includes user/system/idle/iowait/steal breakdowns parsed from `/proc/stat`.

use serde::{Deserialize, Serialize};

// ─── CPU Topology ─────────────────────────────────────────────────────

/// Type of CPU core in hybrid architectures (Intel Alder Lake+, AMD Zen 5/5c).
///
/// On homogeneous CPUs (most AMD Ryzen, older Intel) all cores are [`CoreType::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum CoreType {
    /// High-performance core (Intel P-Core, AMD Zen 5 full core).
    Performance,
    /// Power-efficient core (Intel E-Core, AMD Zen 5c compact core).
    Efficiency,
    /// Homogeneous architecture or type not determinable — no P/E labels.
    Unknown,
}

/// Topology metadata for a single logical CPU (thread).
///
/// Parsed once at startup from `/sys/devices/system/cpu/cpuN/topology/`
/// and `/sys/devices/system/cpu/cpuN/cache/`. Does not change at runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreTopology {
    /// Logical CPU number (the `N` of `cpuN`). With CPUs offline the
    /// numbers have gaps, so look the core up with [`CpuSnapshot::core`]
    /// rather than indexing [`CpuSnapshot::cores`] with it.
    pub logical_id: usize,
    /// Physical core ID from `topology/core_id`.
    pub physical_core_id: u32,
    /// Socket / package ID from `topology/physical_package_id`.
    pub package_id: u32,
    /// Core type: Performance, Efficiency, or Unknown.
    pub core_type: CoreType,
    /// Logical CPU IDs sharing the same physical core (SMT/HT siblings).
    pub smt_siblings: Vec<usize>,
    /// Whether this is the first (primary) thread of its physical core.
    pub is_smt_primary: bool,
    /// L2 cache size in KiB for this core.
    pub l2_size_kb: u32,
    /// L3 cache size in KiB for this core.
    pub l3_size_kb: u32,
}

/// Complete CPU topology of the system.
///
/// Collected once at startup. When topology cannot be determined reliably
/// (e.g. on non-Linux or in containers without sysfs access), `None` is
/// used at the call-site instead of providing a partially-filled struct.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CpuTopology {
    /// Per-logical-CPU topology info, indexed by logical CPU ID.
    pub cores: Vec<CoreTopology>,
    /// `true` when the CPU has a mix of Performance and Efficiency cores.
    pub is_hybrid: bool,
    /// Number of distinct physical Performance cores.
    pub p_core_count: usize,
    /// Number of distinct physical Efficiency cores.
    pub e_core_count: usize,
    /// Largest shared L3 cache size in KiB (typically one value for the whole CPU).
    pub total_l3_kb: u32,
    /// Logical CPU indices sorted by topology: P-cores first (SMT pairs together),
    /// then E-cores. Within each group, sorted by physical core ID.
    pub sorted_indices: Vec<usize>,
}

// ─── Thermal Throttling ───────────────────────────────────────────────

/// Thermal throttling snapshot from `/sys/devices/system/cpu/cpu0/thermal_throttle/`.
///
/// Tracks both current throttling state (by comparing event counts between
/// ticks) and cumulative statistics since boot.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ThrottleSnapshot {
    /// `true` when throttling is currently happening (event count increased since last tick).
    pub is_active: bool,

    /// Cumulative package-level thermal throttle event count since boot.
    pub package_throttle_count: u64,

    /// Cumulative core-level thermal throttle event count since boot.
    pub core_throttle_count: u64,

    /// Cumulative package-level throttle duration in milliseconds since boot.
    pub package_throttle_total_time_ms: u64,

    /// Cumulative core-level throttle duration in milliseconds since boot.
    pub core_throttle_total_time_ms: u64,

    /// `true` when the sysfs throttle interface is available.
    pub available: bool,
}

// ─── CPU Snapshots ────────────────────────────────────────────────────

/// 🧠 Complete CPU snapshot with global metrics and per-core breakdown.
///
/// # Examples
///
/// ```
/// use raptop_core::models::CpuSnapshot;
///
/// let cpu = CpuSnapshot::default();
/// assert_eq!(cpu.global_usage_percent, 0.0);
/// assert!(cpu.cores.is_empty());
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CpuSnapshot {
    /// Global CPU usage as a percentage (0.0 — 100.0).
    pub global_usage_percent: f32,

    /// Global user-space CPU usage (user + nice) as percentage.
    pub global_usr_percent: f32,

    /// Global system/kernel CPU usage (system + irq + softirq) as percentage.
    pub global_sys_percent: f32,

    /// Global idle CPU percentage (pure idle, excludes iowait).
    pub global_idle_percent: f32,

    /// Global I/O wait percentage (time spent waiting for I/O).
    pub global_iowait_percent: f32,

    /// Global steal percentage (time stolen by hypervisor from this VM).
    pub global_steal_percent: f32,

    /// Per-core metrics of the online CPUs, in ascending CPU order. The
    /// position is not the CPU number once a CPU is offline — use
    /// [`CpuSnapshot::core`] to find a core by its logical ID.
    pub cores: Vec<CpuCoreSnapshot>,

    /// Average CPU frequency across all cores in MHz.
    pub avg_frequency_mhz: u64,

    /// Thermal throttling state and cumulative statistics.
    pub throttle: ThrottleSnapshot,
}

/// 🔲 Metrics for a single CPU core.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CpuCoreSnapshot {
    /// Core identifier (e.g., "cpu0").
    pub name: String,

    /// Total usage percentage for this core (0.0 — 100.0).
    pub usage_percent: f32,

    /// User-space CPU usage (user + nice) as percentage (0.0 — 100.0).
    pub usr_percent: f32,

    /// System/kernel CPU usage (system + irq + softirq) as percentage (0.0 — 100.0).
    pub sys_percent: f32,

    /// Pure idle percentage (excludes iowait) (0.0 — 100.0).
    pub idle_percent: f32,

    /// I/O wait percentage for this core (0.0 — 100.0).
    pub iowait_percent: f32,

    /// Steal percentage for this core (0.0 — 100.0).
    pub steal_percent: f32,

    /// Current frequency in MHz.
    pub frequency_mhz: u64,
}

impl CpuSnapshot {
    /// The core whose logical CPU number is `logical_id` (`cpuN`).
    ///
    /// # Examples
    ///
    /// ```
    /// use raptop_core::models::{CpuCoreSnapshot, CpuSnapshot};
    ///
    /// // cpu2 is offline, so cpu3 is the third entry.
    /// let cpu = CpuSnapshot {
    ///     cores: ["cpu0", "cpu1", "cpu3"]
    ///         .map(|name| CpuCoreSnapshot { name: name.into(), ..Default::default() })
    ///         .into(),
    ///     ..Default::default()
    /// };
    /// assert_eq!(cpu.core(3).map(|core| core.name.as_str()), Some("cpu3"));
    /// assert!(cpu.core(2).is_none());
    /// ```
    pub fn core(&self, logical_id: usize) -> Option<&CpuCoreSnapshot> {
        // Usually nothing is offline and the position is the number.
        self.cores
            .get(logical_id)
            .filter(|core| core.logical_id() == Some(logical_id))
            .or_else(|| {
                self.cores
                    .iter()
                    .find(|core| core.logical_id() == Some(logical_id))
            })
    }
}

impl CpuCoreSnapshot {
    /// The logical CPU number taken from [`name`](Self::name) (`cpu3` → 3).
    pub fn logical_id(&self) -> Option<usize> {
        self.name.strip_prefix("cpu")?.parse().ok()
    }
}

/// 📊 Raw CPU time counters from `/proc/stat`.
///
/// The collector keeps the previous reading to compute delta-based
/// percentages between two consecutive readings.
#[derive(Debug, Clone, Default)]
pub(crate) struct CpuTimes {
    /// user + nice ticks.
    pub(crate) user: u64,
    /// system + irq + softirq ticks (steal tracked separately).
    pub(crate) system: u64,
    /// Pure idle ticks (iowait tracked separately).
    pub(crate) idle: u64,
    /// iowait ticks — a counter of its own in `/proc/stat`, not part of idle.
    pub(crate) iowait: u64,
    /// steal ticks — a counter of its own in `/proc/stat`, not part of system.
    pub(crate) steal: u64,
    /// Total ticks (sum of all fields).
    pub(crate) total: u64,
}

impl CpuTimes {
    /// Compute percentage breakdowns relative to a previous reading.
    ///
    /// Returns `(usr_percent, sys_percent, idle_percent, iowait_percent, steal_percent)`.
    pub(crate) fn delta_percents(&self, prev: &CpuTimes) -> (f32, f32, f32, f32, f32) {
        let total_delta = self.total.saturating_sub(prev.total);
        if total_delta == 0 {
            return (0.0, 0.0, 100.0, 0.0, 0.0);
        }
        let user_delta = self.user.saturating_sub(prev.user);
        let sys_delta = self.system.saturating_sub(prev.system);
        let idle_delta = self.idle.saturating_sub(prev.idle);
        let iowait_delta = self.iowait.saturating_sub(prev.iowait);
        let steal_delta = self.steal.saturating_sub(prev.steal);
        let td = total_delta as f32;
        (
            (user_delta as f32 / td) * 100.0,
            (sys_delta as f32 / td) * 100.0,
            (idle_delta as f32 / td) * 100.0,
            (iowait_delta as f32 / td) * 100.0,
            (steal_delta as f32 / td) * 100.0,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cpu_snapshot_default() {
        let cpu = CpuSnapshot::default();
        assert_eq!(cpu.global_usage_percent, 0.0);
        assert_eq!(cpu.global_usr_percent, 0.0);
        assert_eq!(cpu.global_sys_percent, 0.0);
        assert_eq!(cpu.global_idle_percent, 0.0);
        assert!(cpu.cores.is_empty());
        assert_eq!(cpu.avg_frequency_mhz, 0);
    }

    #[test]
    fn test_cpu_core_snapshot() {
        let core = CpuCoreSnapshot {
            name: "cpu0".to_string(),
            usage_percent: 42.5,
            usr_percent: 30.0,
            sys_percent: 12.5,
            idle_percent: 57.5,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 3600,
        };
        assert_eq!(core.usage_percent, 42.5);
        assert_eq!(core.usr_percent, 30.0);
        assert_eq!(core.sys_percent, 12.5);
        assert_eq!(core.frequency_mhz, 3600);
    }

    #[test]
    fn test_cpu_snapshot_with_cores() {
        let cpu = CpuSnapshot {
            global_usage_percent: 55.0,
            global_usr_percent: 35.0,
            global_sys_percent: 20.0,
            global_idle_percent: 45.0,
            global_iowait_percent: 0.0,
            global_steal_percent: 0.0,
            avg_frequency_mhz: 3800,
            cores: vec![
                CpuCoreSnapshot {
                    name: "cpu0".into(),
                    usage_percent: 80.0,
                    usr_percent: 60.0,
                    sys_percent: 20.0,
                    idle_percent: 20.0,
                    iowait_percent: 0.0,
                    steal_percent: 0.0,
                    frequency_mhz: 4000,
                },
                CpuCoreSnapshot {
                    name: "cpu1".into(),
                    usage_percent: 30.0,
                    usr_percent: 20.0,
                    sys_percent: 10.0,
                    idle_percent: 70.0,
                    iowait_percent: 0.0,
                    steal_percent: 0.0,
                    frequency_mhz: 3600,
                },
            ],
            ..Default::default()
        };
        assert_eq!(cpu.cores.len(), 2);
        assert_eq!(cpu.cores[0].usage_percent, 80.0);
        assert_eq!(cpu.cores[0].usr_percent, 60.0);
    }

    #[test]
    fn test_cpu_times_delta_percents() {
        let prev = CpuTimes {
            user: 100,
            system: 50,
            idle: 850,
            iowait: 0,
            steal: 0,
            total: 1000,
        };
        let curr = CpuTimes {
            user: 200,
            system: 80,
            idle: 920,
            iowait: 0,
            steal: 0,
            total: 1200,
        };
        let (usr, sys, idle, _iowait, _steal) = curr.delta_percents(&prev);
        // delta total = 200, user_delta = 100, sys_delta = 30, idle_delta = 70
        assert!((usr - 50.0).abs() < 0.1);
        assert!((sys - 15.0).abs() < 0.1);
        assert!((idle - 35.0).abs() < 0.1);
    }

    #[test]
    fn test_cpu_times_delta_percents_zero_delta() {
        let times = CpuTimes {
            user: 100,
            system: 50,
            idle: 850,
            iowait: 0,
            steal: 0,
            total: 1000,
        };
        let (usr, sys, idle, iowait, steal) = times.delta_percents(&times);
        assert_eq!(usr, 0.0);
        assert_eq!(sys, 0.0);
        assert_eq!(idle, 100.0);
        assert_eq!(iowait, 0.0);
        assert_eq!(steal, 0.0);
    }
}
