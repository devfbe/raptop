//! # 🧩 CPU Topology
//!
//! Reads core IDs, packages, SMT siblings and cache sizes from sysfs and
//! tells performance and efficiency cores apart.

use std::path::Path;

use crate::models::{CoreTopology, CoreType, CpuTopology};

// ─── CPU Topology collection ─────────────────────────────────────

/// Collect CPU topology from `cpu_root` (`/sys/devices/system/cpu`).
///
/// Covers the CPUs listed as `online` — offline CPUs have no topology to
/// read, and their IDs leave gaps. Parses core IDs, package IDs, SMT
/// siblings, cache sizes, and detects P/E core types via frequency
/// clustering. Returns `None` if sysfs is inaccessible or parsing fails
/// for an online CPU.
pub(super) fn collect_cpu_topology(cpu_root: &Path) -> Option<CpuTopology> {
    let online = std::fs::read_to_string(cpu_root.join("online")).ok()?;
    let online = parse_cpu_list(online.trim());
    if online.is_empty() {
        return None;
    }

    let mut cores = Vec::with_capacity(online.len());

    for cpu_id in online {
        let base = format!("{}/cpu{cpu_id}", cpu_root.display());

        // ─── topology/core_id ─────────────────────────────
        let core_id = read_sysfs_u32(&format!("{base}/topology/core_id"))?;

        // ─── topology/physical_package_id ──────────────────
        let package_id = read_sysfs_u32(&format!("{base}/topology/physical_package_id"))?;

        // ─── topology/thread_siblings_list ─────────────────
        let siblings_str =
            std::fs::read_to_string(format!("{base}/topology/thread_siblings_list")).ok()?;
        let smt_siblings = parse_cpu_list(siblings_str.trim());

        let is_smt_primary = smt_siblings.first().copied() == Some(cpu_id);

        // ─── Cache sizes (L2, L3) ─────────────────────────
        let (l2_size_kb, l3_size_kb) = parse_cache_sizes(&base);

        cores.push(CoreTopology {
            logical_id: cpu_id,
            physical_core_id: core_id,
            package_id,
            core_type: CoreType::Unknown, // determined below
            smt_siblings,
            is_smt_primary,
            l2_size_kb,
            l3_size_kb,
        });
    }

    // ─── Detect P/E core types via frequency clustering ───
    detect_core_types(cpu_root, &mut cores);

    // ─── Compute summary fields ───────────────────────────
    let is_hybrid = cores.iter().any(|c| c.core_type == CoreType::Performance)
        && cores.iter().any(|c| c.core_type == CoreType::Efficiency);

    // Count distinct physical cores per type
    let mut p_physical = std::collections::HashSet::new();
    let mut e_physical = std::collections::HashSet::new();
    for c in &cores {
        let key = (c.package_id, c.physical_core_id);
        match c.core_type {
            CoreType::Performance => {
                p_physical.insert(key);
            }
            CoreType::Efficiency => {
                e_physical.insert(key);
            }
            CoreType::Unknown => {}
        }
    }

    // Total L3: take the max seen across all cores (usually one shared value)
    let total_l3_kb = cores.iter().map(|c| c.l3_size_kb).max().unwrap_or(0);

    // ─── Build sorted_indices ─────────────────────────────
    // P-cores first (SMT pairs together, sorted by physical core ID),
    // then E-cores, then Unknown.
    let mut sorted_indices: Vec<usize> = (0..cores.len()).collect();
    sorted_indices.sort_by(|&a, &b| {
        let ca = &cores[a];
        let cb = &cores[b];
        // Primary sort: core type (P < E < Unknown)
        let type_ord = |ct: &CoreType| -> u8 {
            match ct {
                CoreType::Performance => 0,
                CoreType::Efficiency => 1,
                CoreType::Unknown => 2,
            }
        };
        type_ord(&ca.core_type)
            .cmp(&type_ord(&cb.core_type))
            // Secondary: package_id
            .then(ca.package_id.cmp(&cb.package_id))
            // Tertiary: physical core ID (keeps SMT siblings adjacent)
            .then(ca.physical_core_id.cmp(&cb.physical_core_id))
            // Quaternary: logical ID (primary thread first)
            .then(ca.logical_id.cmp(&cb.logical_id))
    });

    Some(CpuTopology {
        cores,
        is_hybrid,
        p_core_count: p_physical.len(),
        e_core_count: e_physical.len(),
        total_l3_kb,
        sorted_indices,
    })
}

/// Read a single u32 from a sysfs file. Returns `None` on any failure.
fn read_sysfs_u32(path: &str) -> Option<u32> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse().ok())
}

/// Parse a CPU list like "0-3,8-11" or "0,2,4" into a Vec of CPU indices.
fn parse_cpu_list(s: &str) -> Vec<usize> {
    let mut result = Vec::new();
    for part in s.split(',') {
        let part = part.trim();
        if let Some((start_s, end_s)) = part.split_once('-') {
            if let (Ok(start), Ok(end)) = (start_s.parse::<usize>(), end_s.parse::<usize>()) {
                result.extend(start..=end);
            }
        } else if let Ok(id) = part.parse::<usize>() {
            result.push(id);
        }
    }
    result
}

/// Parse L2 and L3 cache sizes from `/sys/devices/system/cpu/cpuN/cache/indexM/`.
///
/// Returns `(l2_size_kb, l3_size_kb)`. Defaults to 0 if not found.
fn parse_cache_sizes(cpu_base: &str) -> (u32, u32) {
    let mut l2_kb: u32 = 0;
    let mut l3_kb: u32 = 0;

    let cache_dir = format!("{cpu_base}/cache");
    let Ok(entries) = std::fs::read_dir(&cache_dir) else {
        return (0, 0);
    };

    for entry in entries.flatten() {
        let idx_path = entry.path();
        let level_str = std::fs::read_to_string(idx_path.join("level")).unwrap_or_default();
        let level: u32 = level_str.trim().parse().unwrap_or(0);

        if level != 2 && level != 3 {
            continue;
        }

        let size_str = std::fs::read_to_string(idx_path.join("size")).unwrap_or_default();
        let size_str = size_str.trim();
        // Format: "512K", "12288K", "32M", etc.
        let size_kb = parse_cache_size_str(size_str);

        match level {
            2 => l2_kb = l2_kb.max(size_kb),
            3 => l3_kb = l3_kb.max(size_kb),
            _ => {}
        }
    }

    (l2_kb, l3_kb)
}

/// Parse a cache size string like "512K" or "12M" into KiB.
fn parse_cache_size_str(s: &str) -> u32 {
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }
    if let Some(num_str) = s.strip_suffix('K') {
        num_str.trim().parse::<u32>().unwrap_or(0)
    } else if let Some(num_str) = s.strip_suffix('M') {
        num_str.trim().parse::<u32>().unwrap_or(0) * 1024
    } else if let Some(num_str) = s.strip_suffix('G') {
        num_str.trim().parse::<u32>().unwrap_or(0) * 1024 * 1024
    } else {
        // No suffix: assume bytes, convert to KiB
        s.parse::<u32>().unwrap_or(0) / 1024
    }
}

/// Detect P/E core types by clustering cores based on max frequency.
///
/// Strategy:
/// 1. Read `cpufreq/cpuinfo_max_freq` for each physical core — the
///    hardware maximum; `scaling_max_freq` is a policy the user may cap.
/// 2. Fallback: `acpi_cppc/highest_perf` if cpufreq is unavailable.
/// 3. Cluster by max frequency. If the difference between the highest
///    and lowest cluster is < 15%, treat all cores as homogeneous.
/// 4. Highest cluster = Performance, lower = Efficiency.
fn detect_core_types(cpu_root: &Path, cores: &mut [CoreTopology]) {
    // Collect max frequency per physical core (deduplicated by core_id+package_id).
    // We only need one logical thread per physical core for frequency comparison.
    let mut freq_map: std::collections::HashMap<(u32, u32), u64> = std::collections::HashMap::new();

    for core in cores.iter() {
        let key = (core.package_id, core.physical_core_id);
        if freq_map.contains_key(&key) {
            continue;
        }
        let base = format!("{}/cpu{}", cpu_root.display(), core.logical_id);

        // The hardware maximum in kHz; the scaling maximum can be capped.
        let freq = std::fs::read_to_string(format!("{base}/cpufreq/cpuinfo_max_freq"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            // Fallback: acpi_cppc/highest_perf (abstract performance units)
            .or_else(|| {
                std::fs::read_to_string(format!("{base}/acpi_cppc/highest_perf"))
                    .ok()
                    .and_then(|s| s.trim().parse::<u64>().ok())
            });

        if let Some(f) = freq {
            freq_map.insert(key, f);
        }
    }

    if freq_map.is_empty() {
        return; // Can't determine types, leave as Unknown
    }

    let max_freq = *freq_map.values().max().unwrap();
    let min_freq = *freq_map.values().min().unwrap();

    // If the difference between max and min frequency is < 15%,
    // treat all cores as homogeneous (Unknown).
    if max_freq == 0 || ((max_freq - min_freq) as f64 / max_freq as f64) < 0.15 {
        return; // homogeneous
    }

    // Use midpoint as threshold between P and E clusters.
    let threshold = (max_freq + min_freq) / 2;

    // Build a map of physical core -> core type.
    let mut type_map: std::collections::HashMap<(u32, u32), CoreType> =
        std::collections::HashMap::new();
    for (&key, &freq) in &freq_map {
        let core_type = if freq >= threshold {
            CoreType::Performance
        } else {
            CoreType::Efficiency
        };
        type_map.insert(key, core_type);
    }

    // Apply to all logical cores (including SMT siblings).
    for core in cores.iter_mut() {
        let key = (core.package_id, core.physical_core_id);
        if let Some(&ct) = type_map.get(&key) {
            core.core_type = ct;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write `content` to `root/rel`, creating directories.
    fn write(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("has a parent")).expect("mkdir");
        std::fs::write(path, format!("{content}\n")).expect("write");
    }

    /// A CPU `id` that is its own core `id` on package 0.
    fn cpu(root: &Path, id: usize) {
        write(root, &format!("cpu{id}/topology/core_id"), &id.to_string());
        write(root, &format!("cpu{id}/topology/physical_package_id"), "0");
        write(
            root,
            &format!("cpu{id}/topology/thread_siblings_list"),
            &id.to_string(),
        );
    }

    #[test]
    fn test_topology_skips_offline_cpus() {
        // CPU 1 is offline: it has no topology directory.
        let root = tempfile::tempdir().expect("tempdir");
        write(root.path(), "online", "0,2");
        cpu(root.path(), 0);
        cpu(root.path(), 2);
        let topology = collect_cpu_topology(root.path()).expect("topology");
        let ids: Vec<usize> = topology.cores.iter().map(|c| c.logical_id).collect();
        assert_eq!(ids, vec![0, 2]);
    }

    #[test]
    fn test_core_types_ignore_a_user_capped_scaling_frequency() {
        // The user capped every core at 2 GHz; the hardware maxima still
        // tell the 5 GHz P-cores from the 3 GHz E-cores.
        let root = tempfile::tempdir().expect("tempdir");
        write(root.path(), "online", "0-3");
        for (id, max) in [
            (0, 5_000_000),
            (1, 5_000_000),
            (2, 3_000_000),
            (3, 3_000_000),
        ] {
            cpu(root.path(), id);
            write(
                root.path(),
                &format!("cpu{id}/cpufreq/scaling_max_freq"),
                "2000000",
            );
            write(
                root.path(),
                &format!("cpu{id}/cpufreq/cpuinfo_max_freq"),
                &max.to_string(),
            );
        }
        let topology = collect_cpu_topology(root.path()).expect("topology");
        let types: Vec<CoreType> = topology.cores.iter().map(|c| c.core_type).collect();
        assert_eq!(
            types,
            vec![
                CoreType::Performance,
                CoreType::Performance,
                CoreType::Efficiency,
                CoreType::Efficiency
            ]
        );
        assert!(topology.is_hybrid);
    }

    // ─── CPU topology helper tests ───────────────────────────────────

    #[test]
    fn test_parse_cpu_list_range() {
        assert_eq!(parse_cpu_list("0-3"), vec![0, 1, 2, 3]);
    }

    #[test]
    fn test_parse_cpu_list_comma_separated() {
        assert_eq!(parse_cpu_list("0,2,4"), vec![0, 2, 4]);
    }

    #[test]
    fn test_parse_cpu_list_mixed() {
        assert_eq!(parse_cpu_list("0-3,8-11"), vec![0, 1, 2, 3, 8, 9, 10, 11]);
    }

    #[test]
    fn test_parse_cpu_list_single() {
        assert_eq!(parse_cpu_list("7"), vec![7]);
    }

    #[test]
    fn test_parse_cpu_list_empty() {
        assert!(parse_cpu_list("").is_empty());
    }

    #[test]
    fn test_parse_cpu_list_whitespace() {
        assert_eq!(parse_cpu_list(" 0 , 2 , 4 "), vec![0, 2, 4]);
    }

    #[test]
    fn test_parse_cpu_list_single_range_element() {
        assert_eq!(parse_cpu_list("5-5"), vec![5]);
    }

    #[test]
    fn test_parse_cache_size_str_kib() {
        assert_eq!(parse_cache_size_str("512K"), 512);
    }

    #[test]
    fn test_parse_cache_size_str_mib() {
        assert_eq!(parse_cache_size_str("12M"), 12 * 1024);
    }

    #[test]
    fn test_parse_cache_size_str_gib() {
        assert_eq!(parse_cache_size_str("1G"), 1024 * 1024);
    }

    #[test]
    fn test_parse_cache_size_str_empty() {
        assert_eq!(parse_cache_size_str(""), 0);
    }

    #[test]
    fn test_parse_cache_size_str_no_suffix_bytes() {
        // No suffix: assume bytes, convert to KiB
        assert_eq!(parse_cache_size_str("2048"), 2);
    }

    #[test]
    fn test_parse_cache_size_str_whitespace() {
        assert_eq!(parse_cache_size_str("  256K  "), 256);
    }

    #[test]
    fn test_detect_core_types_homogeneous() {
        // All cores at the same frequency → should stay Unknown
        let mut cores = vec![
            CoreTopology {
                logical_id: 0,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Unknown,
                smt_siblings: vec![0, 1],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 1,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Unknown,
                smt_siblings: vec![0, 1],
                is_smt_primary: false,
                l2_size_kb: 512,
                l3_size_kb: 12288,
            },
        ];
        // detect_core_types reads from sysfs, which won't exist in test.
        // It should return without modifying cores (no frequency data → stays Unknown).
        detect_core_types(Path::new("/nonexistent"), &mut cores);
        assert_eq!(cores[0].core_type, CoreType::Unknown);
        assert_eq!(cores[1].core_type, CoreType::Unknown);
    }

    #[test]
    fn test_detect_core_types_empty_cores() {
        let mut cores: Vec<CoreTopology> = Vec::new();
        // Should not panic on empty input.
        detect_core_types(Path::new("/nonexistent"), &mut cores);
        assert!(cores.is_empty());
    }
}
