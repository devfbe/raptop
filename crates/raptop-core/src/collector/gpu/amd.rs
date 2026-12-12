//! # 🎮 AMD GPUs
//!
//! Reads the GPUs driven by `amdgpu` from their DRM card's device
//! directory and its hwmon device, all readable without root:
//!
//! | Reading            | File (below `cardN/device/`)                      |
//! |--------------------|---------------------------------------------------|
//! | busy               | `gpu_busy_percent`, `mem_busy_percent`            |
//! | memory             | `mem_info_{vram,gtt}_{used,total}`                |
//! | clocks             | `pp_dpm_sclk`, `pp_dpm_mclk` (`*` marks the current level) |
//! | performance level  | `power_dpm_force_performance_level`               |
//! | PCIe link          | `{current,max}_link_{speed,width}`                |
//! | temperature        | `hwmon/hwmonN/temp1_input` (edge)                 |
//! | power              | `hwmon/hwmonN/power1_{average,input,cap}`         |
//! | fan                | `hwmon/hwmonN/fan1_input`, `pwm1`                 |
//!
//! A GPU powered down by runtime power management is not read: reading
//! these files would wake it.

use std::path::{Path, PathBuf};

use crate::models::{GpuPowerState, GpuSnapshot, GpuTemperature, GpuTemperatureSource, GpuVendor};

use super::sysfs::{DrmCard, is_suspended, pcie_link, read_number, read_trimmed};

/// APUs carve their video memory out of system RAM and get at most a few
/// hundred MiB of it; discrete cards have gigabytes.
const INTEGRATED_VRAM_BELOW: u64 = 1024 * 1024 * 1024;

/// Read the AMD GPU on `card`.
pub(super) fn read(card: &DrmCard) -> GpuSnapshot {
    let identity = GpuSnapshot {
        vendor: GpuVendor::Amd,
        driver: card.driver.clone(),
        card: Some(card.name.clone()),
        pci_slot: card.pci_slot.clone(),
        ..GpuSnapshot::default()
    };
    if is_suspended(&card.dir) {
        return GpuSnapshot {
            power_state: GpuPowerState::Suspended,
            ..identity
        };
    }

    let device = card.dir.join("device");
    let number = |file: &str| read_number(&device.join(file));
    let percent = |file: &str| number(file).map(|value| value as f32);
    let (graphics_mhz, graphics_max_mhz) = dpm_clocks(&device.join("pp_dpm_sclk"));
    let (memory_mhz, memory_max_mhz) = dpm_clocks(&device.join("pp_dpm_mclk"));
    let vram_total_bytes = number("mem_info_vram_total");

    let hwmon = hwmon_dir(&device);
    let hwmon_number = |file: &str| read_number(&hwmon.as_ref()?.join(file));
    let watts = |file: &str| hwmon_number(file).map(|microwatts| microwatts as f32 / 1e6);

    GpuSnapshot {
        integrated: vram_total_bytes.is_some_and(|total| total < INTEGRATED_VRAM_BELOW),
        busy_percent: percent("gpu_busy_percent"),
        memory_controller_percent: percent("mem_busy_percent"),
        vram_used_bytes: number("mem_info_vram_used"),
        vram_total_bytes,
        gtt_used_bytes: number("mem_info_gtt_used"),
        gtt_total_bytes: number("mem_info_gtt_total"),
        graphics_mhz,
        graphics_max_mhz,
        memory_mhz,
        memory_max_mhz,
        performance_state: read_trimmed(&device.join("power_dpm_force_performance_level")),
        temperature: hwmon_number("temp1_input").map(|millidegrees| GpuTemperature {
            celsius: millidegrees as f32 / 1000.0,
            source: GpuTemperatureSource::Gpu,
        }),
        power_watts: watts("power1_average").or_else(|| watts("power1_input")),
        power_limit_watts: watts("power1_cap"),
        fan_rpm: hwmon_number("fan1_input").and_then(|rpm| u32::try_from(rpm).ok()),
        fan_percent: hwmon_number("pwm1")
            .map(|pwm| ((pwm.min(255) as f32 * 100.0 / 255.0).round()) as u8),
        pcie: pcie_link(&card.dir),
        ..identity
    }
}

/// The current and the highest clock of a DPM table such as
/// `0: 500Mhz\n1: 1800Mhz *`: the level marked `*` is the current one.
fn dpm_clocks(path: &Path) -> (Option<u32>, Option<u32>) {
    let Some(table) = read_trimmed(path) else {
        return (None, None);
    };
    let levels: Vec<(u32, bool)> = table
        .lines()
        .filter_map(|line| {
            let (_, level) = line.split_once(':')?;
            let current = level.trim_end().ends_with('*');
            let mhz = level
                .trim()
                .trim_end_matches('*')
                .trim()
                .to_ascii_lowercase();
            Some((mhz.strip_suffix("mhz")?.trim().parse().ok()?, current))
        })
        .collect();
    let current = levels
        .iter()
        .find(|(_, current)| *current)
        .map(|(mhz, _)| *mhz);
    let max = levels.iter().map(|(mhz, _)| *mhz).max();
    (current, max)
}

/// The device's hwmon directory (`device/hwmon/hwmonN`).
fn hwmon_dir(device: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(device.join("hwmon"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::super::sysfs::list_drm_cards;
    use super::super::sysfs::testing::{card, write};
    use super::*;
    use crate::models::{GpuPcieLink, GpuPowerState, GpuTemperature, GpuTemperatureSource};

    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: u64 = 1024 * 1024;

    /// The one card under `root`, as the listing finds it.
    fn only_card(root: &Path) -> DrmCard {
        let mut cards = list_drm_cards(&root.join("drm"));
        assert_eq!(cards.len(), 1);
        cards.remove(0)
    }

    /// An RX 7800-like discrete card with every file.
    fn discrete(root: &Path) -> std::path::PathBuf {
        let dir = card(root, "card0", "0000:03:00.0", "amdgpu");
        let files = [
            ("gpu_busy_percent", "37"),
            ("mem_busy_percent", "12"),
            ("mem_info_vram_used", &(2 * GIB).to_string()),
            ("mem_info_vram_total", &(8 * GIB).to_string()),
            ("mem_info_gtt_used", &(100 * MIB).to_string()),
            ("mem_info_gtt_total", &(16 * GIB).to_string()),
            ("pp_dpm_sclk", "0: 500Mhz\n1: 1800Mhz *\n2: 2500Mhz"),
            ("pp_dpm_mclk", "0: 96Mhz\n1: 1000Mhz *"),
            ("power_dpm_force_performance_level", "auto"),
            ("current_link_speed", "16.0 GT/s PCIe"),
            ("current_link_width", "16"),
            ("max_link_speed", "16.0 GT/s PCIe"),
            ("max_link_width", "16"),
            ("hwmon/hwmon5/temp1_input", "54000"),
            ("hwmon/hwmon5/power1_average", "120500000"),
            ("hwmon/hwmon5/power1_cap", "220000000"),
            ("hwmon/hwmon5/fan1_input", "1450"),
            ("hwmon/hwmon5/pwm1", "128"),
        ];
        for (file, contents) in files {
            write(&dir, &format!("device/{file}"), contents);
        }
        dir
    }

    #[test]
    fn test_amd_discrete_gpu_reads_every_sysfs_value() {
        let root = tempfile::tempdir().expect("tempdir");
        discrete(root.path());

        let gpu = read(&only_card(root.path()));

        assert_eq!(gpu.vendor, GpuVendor::Amd);
        assert_eq!(gpu.driver, "amdgpu");
        assert_eq!(gpu.card.as_deref(), Some("card0"));
        assert_eq!(gpu.pci_slot.as_deref(), Some("0000:03:00.0"));
        assert!(!gpu.integrated);
        assert_eq!(gpu.busy_percent, Some(37.0));
        assert_eq!(gpu.memory_controller_percent, Some(12.0));
        assert_eq!(gpu.vram_used_bytes, Some(2 * GIB));
        assert_eq!(gpu.vram_total_bytes, Some(8 * GIB));
        assert_eq!(gpu.gtt_used_bytes, Some(100 * MIB));
        assert_eq!(gpu.gtt_total_bytes, Some(16 * GIB));
        assert_eq!(gpu.graphics_mhz, Some(1800));
        assert_eq!(gpu.graphics_max_mhz, Some(2500));
        assert_eq!(gpu.memory_mhz, Some(1000));
        assert_eq!(gpu.memory_max_mhz, Some(1000));
        assert_eq!(gpu.performance_state.as_deref(), Some("auto"));
        assert_eq!(
            gpu.temperature,
            Some(GpuTemperature {
                celsius: 54.0,
                source: GpuTemperatureSource::Gpu,
            })
        );
        assert_eq!(gpu.power_watts, Some(120.5));
        assert_eq!(gpu.power_limit_watts, Some(220.0));
        assert_eq!(gpu.fan_rpm, Some(1450));
        assert_eq!(gpu.fan_percent, Some(50));
        assert_eq!(
            gpu.pcie,
            Some(GpuPcieLink {
                generation: Some(4),
                width: Some(16),
                max_generation: Some(4),
                max_width: Some(16),
            })
        );
        assert_eq!(gpu.throttle, None, "amdgpu reports no throttle state");
    }

    #[test]
    fn test_amd_apu_without_fan_is_integrated() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = card(root.path(), "card0", "0000:05:00.0", "amdgpu");
        write(&dir, "device/gpu_busy_percent", "3");
        write(&dir, "device/mem_info_vram_total", &(512 * MIB).to_string());
        write(&dir, "device/hwmon/hwmon3/temp1_input", "41000");

        let gpu = read(&only_card(root.path()));

        assert!(gpu.integrated);
        assert_eq!(gpu.busy_percent, Some(3.0));
        assert_eq!(gpu.fan_rpm, None);
        assert_eq!(gpu.fan_percent, None);
    }

    #[test]
    fn test_amd_partial_readings_keep_the_rest() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = card(root.path(), "card0", "0000:03:00.0", "amdgpu");
        write(&dir, "device/pp_dpm_sclk", "0: 500Mhz\n1: 2100Mhz");
        write(&dir, "device/hwmon/hwmon2/power1_input", "95000000");
        write(&dir, "device/hwmon/hwmon2/pwm1", "255");
        write(&dir, "device/gpu_busy_percent", "not a number");

        let gpu = read(&only_card(root.path()));

        assert_eq!(gpu.graphics_mhz, None, "no level marked current");
        assert_eq!(gpu.graphics_max_mhz, Some(2100));
        assert_eq!(gpu.power_watts, Some(95.0));
        assert_eq!(gpu.fan_percent, Some(100));
        assert_eq!(gpu.fan_rpm, None);
        assert_eq!(gpu.busy_percent, None);
    }

    #[test]
    fn test_suspended_gpu_is_not_read() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = discrete(root.path());
        write(&dir, "device/power/runtime_status", "suspended");

        let gpu = read(&only_card(root.path()));

        assert_eq!(gpu.power_state, GpuPowerState::Suspended);
        assert_eq!(gpu.vendor, GpuVendor::Amd);
        assert_eq!(gpu.card.as_deref(), Some("card0"));
        assert_eq!(gpu.busy_percent, None);
        assert_eq!(gpu.vram_total_bytes, None);
        assert_eq!(gpu.temperature, None);
    }
}
