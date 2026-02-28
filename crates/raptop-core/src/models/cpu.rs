//! # 🧠 CPU Models
//!
//! Data structures for CPU usage metrics — global and per-core.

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

    /// Usage percentage for this core (0.0 — 100.0).
    pub usage_percent: f32,

    /// Current frequency in MHz.
    pub frequency_mhz: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cpu_snapshot_default() {
        let cpu = CpuSnapshot::default();
        assert_eq!(cpu.global_usage_percent, 0.0);
        assert!(cpu.cores.is_empty());
        assert_eq!(cpu.avg_frequency_mhz, 0);
    }

    #[test]
    fn test_cpu_core_snapshot() {
        let core = CpuCoreSnapshot {
            name: "cpu0".to_string(),
            usage_percent: 42.5,
            frequency_mhz: 3600,
        };
        assert_eq!(core.usage_percent, 42.5);
        assert_eq!(core.frequency_mhz, 3600);
    }

    #[test]
    fn test_cpu_snapshot_with_cores() {
        let cpu = CpuSnapshot {
            global_usage_percent: 55.0,
            avg_frequency_mhz: 3800,
            cores: vec![
                CpuCoreSnapshot {
                    name: "cpu0".into(),
                    usage_percent: 80.0,
                    frequency_mhz: 4000,
                },
                CpuCoreSnapshot {
                    name: "cpu1".into(),
                    usage_percent: 30.0,
                    frequency_mhz: 3600,
                },
            ],
        };
        assert_eq!(cpu.cores.len(), 2);
        assert_eq!(cpu.cores[0].usage_percent, 80.0);
    }
}
