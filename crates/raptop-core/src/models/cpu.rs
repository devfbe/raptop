//! # 🧠 CPU Models
//!
//! Data structures for CPU usage metrics — global and per-core.
//! Includes user/system/idle breakdowns parsed from `/proc/stat`.

use serde::{Deserialize, Serialize};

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

    /// Global system/kernel CPU usage (system + irq + softirq + steal) as percentage.
    pub global_sys_percent: f32,

    /// Global idle CPU percentage (idle + iowait).
    pub global_idle_percent: f32,

    /// Per-core metrics. Index corresponds to core ID.
    pub cores: Vec<CpuCoreSnapshot>,

    /// Average CPU frequency across all cores in MHz.
    pub avg_frequency_mhz: u64,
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

    /// System/kernel CPU usage (system + irq + softirq + steal) as percentage (0.0 — 100.0).
    pub sys_percent: f32,

    /// Idle percentage (idle + iowait) (0.0 — 100.0).
    pub idle_percent: f32,

    /// Current frequency in MHz.
    pub frequency_mhz: u64,
}

/// 📊 Raw CPU time counters from `/proc/stat`.
///
/// Used internally by the collector to compute delta-based percentages
/// between two consecutive readings.
#[derive(Debug, Clone, Default)]
pub struct CpuTimes {
    /// user + nice ticks.
    pub user: u64,
    /// system + irq + softirq + steal ticks.
    pub system: u64,
    /// idle + iowait ticks.
    pub idle: u64,
    /// Total ticks (sum of all fields).
    pub total: u64,
}

impl CpuTimes {
    /// Compute percentage breakdowns relative to a previous reading.
    ///
    /// Returns `(usr_percent, sys_percent, idle_percent)`.
    pub fn delta_percents(&self, prev: &CpuTimes) -> (f32, f32, f32) {
        let total_delta = self.total.saturating_sub(prev.total);
        if total_delta == 0 {
            return (0.0, 0.0, 100.0);
        }
        let user_delta = self.user.saturating_sub(prev.user);
        let sys_delta = self.system.saturating_sub(prev.system);
        let idle_delta = self.idle.saturating_sub(prev.idle);
        let td = total_delta as f32;
        (
            (user_delta as f32 / td) * 100.0,
            (sys_delta as f32 / td) * 100.0,
            (idle_delta as f32 / td) * 100.0,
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
            avg_frequency_mhz: 3800,
            cores: vec![
                CpuCoreSnapshot {
                    name: "cpu0".into(),
                    usage_percent: 80.0,
                    usr_percent: 60.0,
                    sys_percent: 20.0,
                    idle_percent: 20.0,
                    frequency_mhz: 4000,
                },
                CpuCoreSnapshot {
                    name: "cpu1".into(),
                    usage_percent: 30.0,
                    usr_percent: 20.0,
                    sys_percent: 10.0,
                    idle_percent: 70.0,
                    frequency_mhz: 3600,
                },
            ],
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
            total: 1000,
        };
        let curr = CpuTimes {
            user: 200,
            system: 80,
            idle: 920,
            total: 1200,
        };
        let (usr, sys, idle) = curr.delta_percents(&prev);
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
            total: 1000,
        };
        let (usr, sys, idle) = times.delta_percents(&times);
        assert_eq!(usr, 0.0);
        assert_eq!(sys, 0.0);
        assert_eq!(idle, 100.0);
    }
}
