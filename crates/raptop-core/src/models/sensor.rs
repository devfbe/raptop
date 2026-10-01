//! # 🌡️ Sensor / Temperature / Fan Models
//!
//! Data structures for hardware temperature sensors, components, and fan speeds.
//! Temperatures come from `/sys/class/hwmon/hwmon*/temp*_input`, fan speeds
//! from `/sys/class/hwmon/hwmon*/fan*_input`.

use serde::{Deserialize, Serialize};

/// 🌡️ Snapshot of a single hardware temperature sensor.
///
/// # Examples
///
/// ```
/// use raptop_core::models::SensorSnapshot;
///
/// let sensor = SensorSnapshot::default();
/// assert!(sensor.label.is_empty());
/// assert_eq!(sensor.temperature_celsius, 0.0);
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SensorSnapshot {
    /// Human-readable label (e.g., "Core 0", "GPU", "nvme0").
    pub label: String,
    /// Current temperature in degrees Celsius.
    pub temperature_celsius: f32,
    /// Maximum recorded temperature in Celsius (if available).
    pub max_celsius: f32,
    /// Critical temperature threshold in Celsius (if available).
    pub critical_celsius: Option<f32>,
    /// Identifies the sensor uniquely, also among sensors with the same
    /// label (e.g. `hwmon6/temp2`). Empty if unknown.
    #[serde(default)]
    pub id: String,
    /// The CPU package (socket) the sensor belongs to, if known — every
    /// socket has its own `Core 0`.
    #[serde(default)]
    pub package: Option<u32>,
}

impl SensorSnapshot {
    /// Returns `true` if the current temperature is at or above the critical threshold.
    pub fn is_critical(&self) -> bool {
        self.critical_celsius
            .is_some_and(|crit| self.temperature_celsius >= crit)
    }

    /// Returns `true` if the temperature is above 80% of the critical threshold.
    pub fn is_warning(&self) -> bool {
        self.critical_celsius
            .is_some_and(|crit| self.temperature_celsius >= crit * 0.8)
    }
}

/// 🌀 Snapshot of a single fan speed sensor.
///
/// Fan speed data is read from `/sys/class/hwmon/hwmon*/fan*_input`.
///
/// # Examples
///
/// ```
/// use raptop_core::models::FanSnapshot;
///
/// let fan = FanSnapshot::default();
/// assert!(fan.label.is_empty());
/// assert_eq!(fan.rpm, 0);
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FanSnapshot {
    /// Human-readable label (e.g., "cpu_fan", "sys_fan1").
    pub label: String,
    /// Current fan speed in RPM (0 = off or not spinning).
    pub rpm: u32,
    /// Minimum RPM (if available from `fan*_min`).
    pub min_rpm: Option<u32>,
    /// Maximum RPM (if available from `fan*_max`).
    pub max_rpm: Option<u32>,
}

impl FanSnapshot {
    /// Returns `true` if the fan is not spinning.
    pub fn is_stopped(&self) -> bool {
        self.rpm == 0
    }

    /// Returns a speed category for UI display: "off", "low", "medium", "high".
    pub fn speed_category(&self) -> &'static str {
        match self.rpm {
            0 => "off",
            1..=800 => "low",
            801..=1500 => "medium",
            _ => "high",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sensor_default() {
        let sensor = SensorSnapshot::default();
        assert!(sensor.label.is_empty());
        assert!(!sensor.is_critical());
        assert!(!sensor.is_warning());
    }

    #[test]
    fn test_sensor_critical_detection() {
        let sensor = SensorSnapshot {
            label: "CPU".into(),
            temperature_celsius: 100.0,
            max_celsius: 100.0,
            critical_celsius: Some(95.0),
            ..Default::default()
        };
        assert!(sensor.is_critical());
        assert!(sensor.is_warning());
    }

    #[test]
    fn test_sensor_warning_detection() {
        let sensor = SensorSnapshot {
            label: "CPU".into(),
            temperature_celsius: 78.0,
            max_celsius: 80.0,
            critical_celsius: Some(95.0),
            ..Default::default()
        };
        assert!(!sensor.is_critical());
        assert!(sensor.is_warning()); // 78 >= 95 * 0.8 = 76
    }

    #[test]
    fn test_sensor_no_critical_threshold() {
        let sensor = SensorSnapshot {
            label: "GPU".into(),
            temperature_celsius: 999.0,
            max_celsius: 999.0,
            critical_celsius: None,
            ..Default::default()
        };
        assert!(!sensor.is_critical());
        assert!(!sensor.is_warning());
    }

    #[test]
    fn test_fan_default() {
        let fan = FanSnapshot::default();
        assert!(fan.label.is_empty());
        assert_eq!(fan.rpm, 0);
        assert!(fan.is_stopped());
        assert_eq!(fan.speed_category(), "off");
    }

    #[test]
    fn test_fan_speed_categories() {
        let low = FanSnapshot {
            rpm: 500,
            ..Default::default()
        };
        assert_eq!(low.speed_category(), "low");
        assert!(!low.is_stopped());

        let medium = FanSnapshot {
            rpm: 1200,
            ..Default::default()
        };
        assert_eq!(medium.speed_category(), "medium");

        let high = FanSnapshot {
            rpm: 3000,
            ..Default::default()
        };
        assert_eq!(high.speed_category(), "high");
    }
}
