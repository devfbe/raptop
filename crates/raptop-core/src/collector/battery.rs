//! # 🔋 Battery Collection
//!
//! Reads the batteries under `/sys/class/power_supply`.

use std::path::Path;

use crate::models::{BatterySnapshot, BatteryState};
use crate::sanitize::sanitize_string;

/// The batteries among the power supplies listed under `root`.
///
/// A battery is a supply of `type` `Battery` that powers the system —
/// whatever its name (`BAT0`, `CMB0`, `macsmc-battery`, …); batteries of
/// peripherals such as wireless mice (`scope` `Device`) are left out.
pub(super) fn collect_batteries(root: &Path) -> Vec<BatterySnapshot> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut batteries: Vec<BatterySnapshot> = entries
        .flatten()
        .filter_map(|entry| {
            read_battery(
                &entry.path(),
                entry.file_name().to_string_lossy().into_owned(),
            )
        })
        .collect();
    batteries.sort_by(|a, b| a.name.cmp(&b.name));
    batteries
}

/// One power supply directory as a battery, `None` if it is none of ours.
fn read_battery(dir: &Path, name: String) -> Option<BatterySnapshot> {
    let read = |file: &str| -> Option<String> {
        std::fs::read_to_string(dir.join(file))
            .ok()
            .map(|s| s.trim().to_string())
    };
    // sysfs reports µWh, µAh, µW, µA and µV; scale to Wh, Ah, W, A and V.
    let read_unit = |file: &str| -> Option<f64> {
        read(file)?
            .parse::<i64>()
            .ok()
            .map(|micro| micro.unsigned_abs() as f64 / 1_000_000.0)
    };

    if read("type").as_deref() != Some("Battery") || read("scope").as_deref() == Some("Device") {
        return None;
    }

    let state = BatteryState::from_sysfs(&read("status").unwrap_or_default());
    let voltage_v = read_unit("voltage_now");

    // Energy drivers report Wh directly; charge drivers report Ah, which
    // the present voltage turns into Wh.
    let energy = |energy_file: &str, charge_file: &str| {
        read_unit(energy_file).or_else(|| Some(read_unit(charge_file)? * voltage_v?))
    };
    let energy_now = energy("energy_now", "charge_now");
    let energy_full = energy("energy_full", "charge_full");
    let energy_design = energy("energy_full_design", "charge_full_design");
    let power_watts = read_unit("power_now")
        .or_else(|| Some(read_unit("current_now")? * voltage_v?))
        .unwrap_or(0.0);

    // `capacity` is the driver's own figure; 0 is a real reading.
    let charge_percent = read("capacity")
        .and_then(|capacity| capacity.parse::<f32>().ok())
        .or_else(|| {
            let (now, full) = (energy_now?, energy_full.filter(|&full| full > 0.0)?);
            Some((now / full * 100.0) as f32)
        })
        .unwrap_or(0.0);

    let health_percent = match (energy_full, energy_design) {
        (Some(full), Some(design)) if design > 0.0 => (full / design * 100.0) as f32,
        _ => 100.0,
    };

    let time_to_empty_secs = match energy_now {
        Some(now) if state == BatteryState::Discharging && power_watts > 0.0 => {
            (now / power_watts * 3600.0) as u64
        }
        _ => 0,
    };

    Some(BatterySnapshot {
        name: sanitize_string(name),
        charge_percent,
        state,
        power_watts,
        energy_wh: energy_now.unwrap_or(0.0),
        energy_full_wh: energy_full.unwrap_or(0.0),
        energy_design_wh: energy_design.unwrap_or(0.0),
        voltage_v: voltage_v.unwrap_or(0.0),
        time_to_empty_secs,
        health_percent,
        technology: sanitize_string(read("technology").unwrap_or_default()),
        cycle_count: read("cycle_count")
            .and_then(|count| count.parse::<u32>().ok())
            .filter(|&count| count > 0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Create power supply `name` under `root` with the given files.
    fn supply(root: &Path, name: &str, files: &[(&str, &str)]) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).expect("mkdir");
        for (file, content) in files {
            std::fs::write(dir.join(file), format!("{content}\n")).expect("write");
        }
    }

    #[test]
    fn test_charge_based_battery_reports_energy_and_power() {
        // Many laptops (this one: Framework) report charge in µAh and
        // current in µA instead of energy and power.
        let root = tempfile::tempdir().expect("tempdir");
        supply(
            root.path(),
            "BAT1",
            &[
                ("type", "Battery"),
                ("status", "Discharging"),
                ("capacity", "77"),
                ("charge_now", "2000000"),
                ("charge_full", "2500000"),
                ("charge_full_design", "3000000"),
                ("current_now", "1000000"),
                ("voltage_now", "16000000"),
            ],
        );
        let batteries = collect_batteries(root.path());
        let bat = &batteries[0];
        assert_eq!(bat.charge_percent, 77.0);
        assert!((bat.energy_wh - 32.0).abs() < 1e-9, "2 Ah × 16 V");
        assert!((bat.energy_full_wh - 40.0).abs() < 1e-9);
        assert!((bat.energy_design_wh - 48.0).abs() < 1e-9);
        assert!((bat.power_watts - 16.0).abs() < 1e-9, "1 A × 16 V");
        assert!((bat.health_percent - 83.333).abs() < 0.01);
        assert_eq!(bat.time_to_empty_secs, 2 * 3600);
    }

    #[test]
    fn test_empty_battery_is_at_zero_percent_not_unknown() {
        let root = tempfile::tempdir().expect("tempdir");
        supply(
            root.path(),
            "BAT0",
            &[
                ("type", "Battery"),
                ("capacity", "0"),
                ("energy_now", "5000000"),
                ("energy_full", "50000000"),
            ],
        );
        assert_eq!(collect_batteries(root.path())[0].charge_percent, 0.0);
    }

    #[test]
    fn test_batteries_are_found_by_type_not_by_name() {
        let root = tempfile::tempdir().expect("tempdir");
        supply(
            root.path(),
            "CMB0",
            &[("type", "Battery"), ("capacity", "50")],
        );
        supply(
            root.path(),
            "macsmc-battery",
            &[("type", "Battery"), ("capacity", "60")],
        );
        supply(root.path(), "AC", &[("type", "Mains"), ("online", "1")]);
        // A wireless mouse is a battery too, but not the system's.
        supply(
            root.path(),
            "hidpp_battery_45",
            &[("type", "Battery"), ("scope", "Device"), ("capacity", "90")],
        );
        let mut names: Vec<String> = collect_batteries(root.path())
            .into_iter()
            .map(|bat| bat.name)
            .collect();
        names.sort();
        assert_eq!(names, vec!["CMB0", "macsmc-battery"]);
    }

    #[test]
    fn test_energy_based_battery() {
        let root = tempfile::tempdir().expect("tempdir");
        supply(
            root.path(),
            "BAT0",
            &[
                ("type", "Battery"),
                ("status", "Charging"),
                ("energy_now", "25000000"),
                ("energy_full", "50000000"),
                ("energy_full_design", "50000000"),
                ("power_now", "10000000"),
                ("voltage_now", "12000000"),
            ],
        );
        let bat = &collect_batteries(root.path())[0];
        assert_eq!(bat.charge_percent, 50.0);
        assert_eq!(bat.state, BatteryState::Charging);
        assert!((bat.power_watts - 10.0).abs() < 1e-9);
        assert_eq!(bat.time_to_empty_secs, 0, "not discharging");
    }
}
