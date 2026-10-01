//! # 🔋 Battery / Power Models
//!
//! Data structures for battery monitoring and power supply status.
//! Read from the system batteries under `/sys/class/power_supply/` on Linux.

use serde::{Deserialize, Serialize};

/// 🔋 Snapshot of a single battery.
///
/// # Examples
///
/// ```
/// use raptop_core::models::{BatterySnapshot, BatteryState};
///
/// let bat = BatterySnapshot::default();
/// assert_eq!(bat.charge_percent, 0.0);
/// assert_eq!(bat.state, BatteryState::Unknown);
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BatterySnapshot {
    /// Power supply name (e.g., "BAT0", "CMB0", "macsmc-battery").
    pub name: String,
    /// Current charge percentage (0.0 — 100.0).
    pub charge_percent: f32,
    /// Charging / discharging / full / not-charging state.
    pub state: BatteryState,
    /// Power flowing into or out of the battery, in watts. Always ≥ 0 —
    /// [`Self::state`] tells the direction.
    pub power_watts: f64,
    /// Remaining energy in watt-hours.
    pub energy_wh: f64,
    /// Full charge capacity in watt-hours.
    pub energy_full_wh: f64,
    /// Design capacity in watt-hours (original battery spec).
    pub energy_design_wh: f64,
    /// Current voltage in volts.
    pub voltage_v: f64,
    /// Estimated seconds until the battery is empty, at the present draw.
    /// 0 when not discharging or when it cannot be estimated.
    pub time_to_empty_secs: u64,
    /// Battery health: `energy_full / energy_design * 100` (100 if unknown).
    pub health_percent: f32,
    /// Battery technology string (e.g., "Li-ion", "Li-poly").
    pub technology: String,
    /// Charge/discharge cycle count (if available).
    pub cycle_count: Option<u32>,
}

/// 🔌 Battery charging state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BatteryState {
    /// Currently charging from AC power.
    Charging,
    /// Discharging (running on battery).
    Discharging,
    /// Fully charged.
    Full,
    /// Connected to AC but not charging (e.g., conservation mode).
    NotCharging,
    /// State could not be determined.
    #[default]
    Unknown,
}

impl BatteryState {
    /// Parse from the Linux `/sys/class/power_supply/<name>/status` string.
    pub fn from_sysfs(s: &str) -> Self {
        match s.trim() {
            "Charging" => Self::Charging,
            "Discharging" => Self::Discharging,
            "Full" => Self::Full,
            "Not charging" => Self::NotCharging,
            _ => Self::Unknown,
        }
    }

    /// Emoji indicator for the battery state.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Charging => "⚡",
            Self::Discharging => "🔋",
            Self::Full => "🟢",
            Self::NotCharging => "🔌",
            Self::Unknown => "❓",
        }
    }
}

impl std::fmt::Display for BatteryState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Charging => write!(f, "Charging"),
            Self::Discharging => write!(f, "Discharging"),
            Self::Full => write!(f, "Full"),
            Self::NotCharging => write!(f, "Not Charging"),
            Self::Unknown => write!(f, "Unknown"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_battery_default() {
        let bat = BatterySnapshot::default();
        assert_eq!(bat.charge_percent, 0.0);
        assert_eq!(bat.state, BatteryState::Unknown);
        assert!(bat.name.is_empty());
    }

    #[test]
    fn test_battery_state_from_sysfs() {
        assert_eq!(BatteryState::from_sysfs("Charging"), BatteryState::Charging);
        assert_eq!(
            BatteryState::from_sysfs("Discharging"),
            BatteryState::Discharging
        );
        assert_eq!(BatteryState::from_sysfs("Full"), BatteryState::Full);
        assert_eq!(
            BatteryState::from_sysfs("Not charging"),
            BatteryState::NotCharging
        );
        assert_eq!(BatteryState::from_sysfs("garbage"), BatteryState::Unknown);
    }

    #[test]
    fn test_battery_state_display() {
        assert_eq!(BatteryState::Charging.to_string(), "Charging");
        assert_eq!(BatteryState::Discharging.to_string(), "Discharging");
        assert_eq!(BatteryState::Full.to_string(), "Full");
    }

    #[test]
    fn test_battery_state_icon() {
        assert_eq!(BatteryState::Charging.icon(), "⚡");
        assert_eq!(BatteryState::Discharging.icon(), "🔋");
        assert_eq!(BatteryState::Full.icon(), "🟢");
    }

    #[test]
    fn test_battery_serialization() {
        let bat = BatterySnapshot {
            name: "BAT0".to_string(),
            charge_percent: 85.5,
            state: BatteryState::Discharging,
            power_watts: 15.3,
            energy_wh: 42.0,
            energy_full_wh: 50.0,
            energy_design_wh: 56.0,
            voltage_v: 12.3,
            time_to_empty_secs: 9870,
            health_percent: 89.3,
            technology: "Li-ion".to_string(),
            cycle_count: Some(342),
        };
        let json = serde_json::to_string(&bat).expect("should serialize");
        assert!(json.contains("BAT0"));
        assert!(json.contains("85.5"));
        assert!(json.contains("Discharging"));
    }
}
