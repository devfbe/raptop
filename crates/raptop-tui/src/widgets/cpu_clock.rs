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

/// Extract the package (socket) number from a label such as
/// `coretemp Package id 1`.
fn parse_package_index(lower_label: &str) -> Option<u32> {
    let rest = &lower_label[lower_label.find("package id")? + "package id".len()..];
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// Resolve the CPU clock (in MHz) that belongs to a temperature sensor.
///
/// Per-core sensors (`Core 0`, `Core 3`, …) are mapped to their physical core
/// through [`CpuTopology`] — with SMT the fastest sibling thread wins. Every
/// socket numbers its cores from 0, so on a multi-socket machine the core is
/// looked up in the sensor's `package`; when that is not known the clock is
/// left out rather than taken from whichever socket happens to be faster.
/// `Package id N` sensors get the average of that package's cores, other
/// package-wide sensors (`Tctl`, `Tdie`, `cpu_thermal`) the overall average.
/// Sensors unrelated to the CPU return `None`.
pub(crate) fn sensor_clock_mhz(
    label: &str,
    package: Option<u32>,
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
) -> Option<u64> {
    let lower = label.to_lowercase();
    let frequency = |logical_id: usize| cpu.core(logical_id).map(|c| c.frequency_mhz);

    if let Some(core_index) = parse_core_index(&lower) {
        let Some(topo) = topology.filter(|topo| !topo.cores.is_empty()) else {
            return frequency(core_index).filter(|mhz| *mhz > 0);
        };
        let same_core: Vec<_> = topo
            .cores
            .iter()
            .filter(|core| core.physical_core_id as usize == core_index)
            .filter(|core| package.is_none_or(|p| core.package_id == p))
            .collect();
        let ambiguous = package.is_none()
            && same_core
                .iter()
                .any(|core| core.package_id != same_core[0].package_id);
        if ambiguous {
            return None;
        }
        return same_core
            .iter()
            .filter_map(|core| frequency(core.logical_id))
            .max()
            .filter(|mhz| *mhz > 0);
    }

    if let (Some(index), Some(topo)) = (parse_package_index(&lower), topology) {
        let clocks: Vec<u64> = topo
            .cores
            .iter()
            .filter(|core| core.package_id == index)
            .filter_map(|core| frequency(core.logical_id))
            .filter(|mhz| *mhz > 0)
            .collect();
        if !clocks.is_empty() {
            return Some(clocks.iter().sum::<u64>() / clocks.len() as u64);
        }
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
                    name: "cpu0".into(),
                    frequency_mhz: 4200,
                    ..Default::default()
                },
                CpuCoreSnapshot {
                    name: "cpu1".into(),
                    frequency_mhz: 3100,
                    ..Default::default()
                },
            ],
            avg_frequency_mhz: 3650,
            ..Default::default()
        };
        assert_eq!(
            sensor_clock_mhz("coretemp Core 1", None, &cpu, None),
            Some(3100)
        );
    }

    #[test]
    fn test_sensor_clock_package_uses_average_frequency() {
        let cpu = CpuSnapshot {
            avg_frequency_mhz: 3650,
            ..Default::default()
        };
        assert_eq!(
            sensor_clock_mhz("coretemp Package id 0", None, &cpu, None),
            Some(3650)
        );
        assert_eq!(
            sensor_clock_mhz("k10temp Tctl", None, &cpu, None),
            Some(3650)
        );
    }

    #[test]
    fn test_sensor_clock_non_cpu_sensor_is_none() {
        let cpu = CpuSnapshot {
            avg_frequency_mhz: 3650,
            ..Default::default()
        };
        assert_eq!(sensor_clock_mhz("nvme Composite", None, &cpu, None), None);
        assert_eq!(sensor_clock_mhz("iwlwifi_1 temp1", None, &cpu, None), None);
    }

    /// Two sockets with two cores each, no SMT: logical CPUs 0-1 sit on
    /// package 0, 2-3 on package 1, and both packages number their cores 0, 1.
    fn two_sockets() -> (CpuSnapshot, CpuTopology) {
        let mhz = [1000, 2000, 3000, 4000];
        let cpu = CpuSnapshot {
            cores: mhz
                .iter()
                .enumerate()
                .map(|(id, &frequency_mhz)| CpuCoreSnapshot {
                    name: format!("cpu{id}"),
                    frequency_mhz,
                    ..Default::default()
                })
                .collect(),
            avg_frequency_mhz: 2500,
            ..Default::default()
        };
        let core = |logical_id: usize, physical_core_id: u32, package_id: u32| CoreTopology {
            logical_id,
            physical_core_id,
            package_id,
            core_type: CoreType::Unknown,
            is_smt_primary: true,
            smt_siblings: vec![logical_id],
            l2_size_kb: 0,
            l3_size_kb: 0,
        };
        let topology = CpuTopology {
            cores: vec![core(0, 0, 0), core(1, 1, 0), core(2, 0, 1), core(3, 1, 1)],
            is_hybrid: false,
            p_core_count: 4,
            e_core_count: 0,
            total_l3_kb: 0,
            sorted_indices: vec![0, 1, 2, 3],
        };
        (cpu, topology)
    }

    #[test]
    fn test_sensor_clock_matches_the_package_of_the_core() {
        let (cpu, topology) = two_sockets();
        assert_eq!(
            sensor_clock_mhz("coretemp Core 1", Some(0), &cpu, Some(&topology)),
            Some(2000)
        );
        assert_eq!(
            sensor_clock_mhz("coretemp Core 1", Some(1), &cpu, Some(&topology)),
            Some(4000)
        );
    }

    #[test]
    fn test_sensor_clock_of_an_ambiguous_core_is_not_guessed() {
        // Without knowing the socket, "Core 1" could be either one: showing
        // the faster socket's clock would be wrong half of the time.
        let (cpu, topology) = two_sockets();
        assert_eq!(
            sensor_clock_mhz("coretemp Core 1", None, &cpu, Some(&topology)),
            None
        );
    }

    #[test]
    fn test_sensor_clock_package_sensor_averages_its_own_package() {
        let (cpu, topology) = two_sockets();
        assert_eq!(
            sensor_clock_mhz("coretemp Package id 1", None, &cpu, Some(&topology)),
            Some(3500)
        );
        assert_eq!(
            sensor_clock_mhz("coretemp Package id 0", None, &cpu, Some(&topology)),
            Some(1500)
        );
    }

    #[test]
    fn test_sensor_clock_topology_maps_smt_siblings() {
        let cpu = CpuSnapshot {
            cores: vec![
                CpuCoreSnapshot {
                    name: "cpu0".into(),
                    frequency_mhz: 3000,
                    ..Default::default()
                },
                CpuCoreSnapshot {
                    name: "cpu1".into(),
                    frequency_mhz: 2000,
                    ..Default::default()
                },
                CpuCoreSnapshot {
                    name: "cpu2".into(),
                    frequency_mhz: 4800,
                    ..Default::default()
                },
                CpuCoreSnapshot {
                    name: "cpu3".into(),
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
            sensor_clock_mhz("coretemp Core 1", None, &cpu, Some(&topology)),
            Some(4800)
        );
    }

    #[test]
    fn test_sensor_clock_with_an_offline_cpu_maps_by_logical_id() {
        // cpu2 is offline: /proc/stat and the topology list cpu0, cpu1, cpu3,
        // so cpu3 sits at position 2 of the snapshot.
        let core_snapshot = |id: usize, frequency_mhz: u64| CpuCoreSnapshot {
            name: format!("cpu{id}"),
            frequency_mhz,
            ..Default::default()
        };
        let cpu = CpuSnapshot {
            cores: vec![
                core_snapshot(0, 1000),
                core_snapshot(1, 2000),
                core_snapshot(3, 4000),
            ],
            avg_frequency_mhz: 2333,
            ..Default::default()
        };
        let core = |logical_id: usize, physical_core_id: u32| CoreTopology {
            logical_id,
            physical_core_id,
            package_id: 0,
            core_type: CoreType::Unknown,
            is_smt_primary: true,
            smt_siblings: vec![logical_id],
            l2_size_kb: 0,
            l3_size_kb: 0,
        };
        let topology = CpuTopology {
            cores: vec![core(0, 0), core(1, 1), core(3, 3)],
            is_hybrid: false,
            p_core_count: 3,
            e_core_count: 0,
            total_l3_kb: 0,
            sorted_indices: vec![0, 1, 2],
        };
        assert_eq!(
            sensor_clock_mhz("coretemp Core 3", None, &cpu, Some(&topology)),
            Some(4000)
        );
        assert_eq!(
            sensor_clock_mhz("coretemp Core 1", None, &cpu, Some(&topology)),
            Some(2000)
        );
    }
}
