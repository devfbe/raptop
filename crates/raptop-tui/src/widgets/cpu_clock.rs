//! # ⏱️ CPU Clock Lookup for Temperature Sensors
//!
//! Maps a hwmon sensor label onto the CPU clock that belongs to it, so the
//! sensor tables can show "how fast is this thing running" next to "how hot is
//! it". Shared by the dashboard [`crate::widgets::sensor`] panel and the
//! full-screen [`crate::widgets::health`] panel.

use raptop_core::models::{CpuSnapshot, CpuTopology};

/// Extract the physical core index from a sensor label such as `coretemp Core 3`.
///
/// Returns `None` when the label carries no core number — note that the
/// `coretemp` device prefix itself must not be mistaken for a core label.
///
/// # Examples
///
/// ```ignore
/// assert_eq!(parse_core_index("coretemp core 3"), Some(3));
/// assert_eq!(parse_core_index("coretemp package id 0"), None);
/// ```
pub(crate) fn parse_core_index(lower_label: &str) -> Option<usize> {
    lower_label.match_indices("core").find_map(|(pos, _)| {
        let rest = lower_label[pos + "core".len()..].trim_start();
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse().ok()
    })
}

/// Resolve the CPU clock (in MHz) that belongs to a temperature sensor.
///
/// Per-core sensors (`Core 0`, `Core 3`, …) are mapped to their physical core
/// through [`CpuTopology`] — with SMT the fastest sibling thread wins. Package
/// wide sensors (`Package id 0`, `Tctl`, `Tdie`, `cpu_thermal`) fall back to the
/// average frequency. Sensors unrelated to the CPU return `None`.
pub(crate) fn sensor_clock_mhz(
    label: &str,
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
) -> Option<u64> {
    let lower = label.to_lowercase();

    if let Some(core_index) = parse_core_index(&lower) {
        let from_topology = topology.and_then(|topo| {
            topo.cores
                .iter()
                .filter(|core| core.physical_core_id as usize == core_index)
                .filter_map(|core| cpu.cores.get(core.logical_id))
                .map(|core| core.frequency_mhz)
                .max()
        });

        return from_topology
            .or_else(|| cpu.cores.get(core_index).map(|core| core.frequency_mhz))
            .filter(|mhz| *mhz > 0);
    }

    let is_cpu_wide = ["package", "tctl", "tdie", "tccd", "cpu"]
        .iter()
        .any(|needle| lower.contains(needle));

    (is_cpu_wide && cpu.avg_frequency_mhz > 0).then_some(cpu.avg_frequency_mhz)
}

#[cfg(test)]
mod tests {
    use super::*;
    use raptop_core::models::{CoreTopology, CoreType, CpuCoreSnapshot};

    #[test]
    fn test_parse_core_index_ignores_device_prefix() {
        assert_eq!(parse_core_index("coretemp core 0"), Some(0));
        assert_eq!(parse_core_index("coretemp core 11"), Some(11));
        assert_eq!(parse_core_index("cpu core 3"), Some(3));
        assert_eq!(parse_core_index("coretemp package id 0"), None);
        assert_eq!(parse_core_index("nvme composite"), None);
    }

    #[test]
    fn test_sensor_clock_core_uses_per_core_frequency() {
        let cpu = CpuSnapshot {
            cores: vec![
                CpuCoreSnapshot {
                    frequency_mhz: 4200,
                    ..Default::default()
                },
                CpuCoreSnapshot {
                    frequency_mhz: 3100,
                    ..Default::default()
                },
            ],
            avg_frequency_mhz: 3650,
            ..Default::default()
        };
        assert_eq!(sensor_clock_mhz("coretemp Core 1", &cpu, None), Some(3100));
    }

    #[test]
    fn test_sensor_clock_package_uses_average_frequency() {
        let cpu = CpuSnapshot {
            avg_frequency_mhz: 3650,
            ..Default::default()
        };
        assert_eq!(
            sensor_clock_mhz("coretemp Package id 0", &cpu, None),
            Some(3650)
        );
        assert_eq!(sensor_clock_mhz("k10temp Tctl", &cpu, None), Some(3650));
    }

    #[test]
    fn test_sensor_clock_non_cpu_sensor_is_none() {
        let cpu = CpuSnapshot {
            avg_frequency_mhz: 3650,
            ..Default::default()
        };
        assert_eq!(sensor_clock_mhz("nvme Composite", &cpu, None), None);
        assert_eq!(sensor_clock_mhz("iwlwifi_1 temp1", &cpu, None), None);
    }

    #[test]
    fn test_sensor_clock_topology_maps_smt_siblings() {
        let cpu = CpuSnapshot {
            cores: vec![
                CpuCoreSnapshot {
                    frequency_mhz: 3000,
                    ..Default::default()
                },
                CpuCoreSnapshot {
                    frequency_mhz: 2000,
                    ..Default::default()
                },
                CpuCoreSnapshot {
                    frequency_mhz: 4800,
                    ..Default::default()
                },
                CpuCoreSnapshot {
                    frequency_mhz: 4400,
                    ..Default::default()
                },
            ],
            avg_frequency_mhz: 3550,
            ..Default::default()
        };
        let core = |logical_id: usize, physical_core_id: u32, siblings: Vec<usize>| CoreTopology {
            logical_id,
            physical_core_id,
            package_id: 0,
            core_type: CoreType::Unknown,
            is_smt_primary: siblings.first() == Some(&logical_id),
            smt_siblings: siblings,
            l2_size_kb: 0,
            l3_size_kb: 0,
        };
        let topology = CpuTopology {
            cores: vec![
                core(0, 0, vec![0, 1]),
                core(1, 0, vec![0, 1]),
                core(2, 1, vec![2, 3]),
                core(3, 1, vec![2, 3]),
            ],
            is_hybrid: false,
            p_core_count: 2,
            e_core_count: 0,
            total_l3_kb: 0,
            sorted_indices: vec![0, 1, 2, 3],
        };
        // Physical core 1 owns logical CPUs 2 + 3 — the faster sibling wins.
        assert_eq!(
            sensor_clock_mhz("coretemp Core 1", &cpu, Some(&topology)),
            Some(4800)
        );
    }
}
