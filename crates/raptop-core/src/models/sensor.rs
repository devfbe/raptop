//! # 🌡️ Sensor / Temperature Models
//!
//! Data structures for hardware temperature sensors and components.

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
        };
        assert!(!sensor.is_critical());
        assert!(!sensor.is_warning());
    }
}
