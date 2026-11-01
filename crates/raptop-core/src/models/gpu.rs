//! # 🎮 GPU Models
//!
//! Data structures for Intel graphics, read from the DRM devices under
//! `/sys/class/drm/` that are driven by `i915` or `xe`: how busy the GPU
//! is, its clock, whether its clock is being held back and why, and its
//! temperature.

use serde::{Deserialize, Serialize};

/// 🎮 Snapshot of one Intel GPU.
///
/// Every reading is optional: which files a driver offers depends on the
/// driver (`i915` or `xe`), the kernel version and the hardware.
///
/// # Examples
///
/// ```
/// use raptop_core::models::{GpuDriver, GpuSnapshot};
///
/// let gpu = GpuSnapshot::default();
/// assert_eq!(gpu.driver, GpuDriver::I915);
/// assert!(gpu.busy_percent.is_none());
/// assert!(!gpu.is_throttled());
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GpuSnapshot {
    /// The DRM card, e.g. `card1`.
    pub card: String,
    /// The kernel driver.
    pub driver: GpuDriver,
    /// `true` for the graphics built into the CPU (PCI slot `00:02.0`),
    /// `false` for a discrete card.
    pub integrated: bool,
    /// Share of the last refresh interval the GPU was awake (not in its
    /// RC6 / idle power state), `0.0..=100.0`. `None` on the first refresh
    /// and when the driver does not report idle residency.
    pub busy_percent: Option<f32>,
    /// The clock the GPU actually runs at, in MHz (0 while it sleeps).
    pub frequency_mhz: Option<u32>,
    /// The clock the driver asked for, in MHz.
    pub requested_frequency_mhz: Option<u32>,
    /// The highest clock the hardware supports (`RP0`), in MHz.
    pub max_frequency_mhz: Option<u32>,
    /// Whether the clock is held below the requested one, and why.
    /// `None` when the driver does not report it.
    pub throttle: Option<GpuThrottle>,
    /// The GPU's temperature, if known.
    pub temperature: Option<GpuTemperature>,
}

impl GpuSnapshot {
    /// Whether the GPU's clock is currently held back.
    pub fn is_throttled(&self) -> bool {
        self.throttle
            .as_ref()
            .is_some_and(|throttle| throttle.active)
    }
}

/// 🧩 The kernel driver of an Intel GPU.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GpuDriver {
    /// `i915` — Intel graphics up to Meteor Lake and Arc Alchemist.
    #[default]
    I915,
    /// `xe` — Lunar Lake, Arc Battlemage and newer.
    Xe,
}

impl GpuDriver {
    /// The driver's kernel module name.
    pub fn name(self) -> &'static str {
        match self {
            Self::I915 => "i915",
            Self::Xe => "xe",
        }
    }
}

/// 🐢 Whether, and why, the GPU's clock is held back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuThrottle {
    /// `true` while the clock is below the requested one.
    pub active: bool,
    /// The limits currently in effect, in a fixed order. May be empty
    /// while `active` when the firmware does not say why.
    pub reasons: Vec<GpuThrottleReason>,
}

/// 🚦 A limit that holds back the GPU's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GpuThrottleReason {
    /// Long-term package power limit (PL1, "TDP").
    Pl1,
    /// Short-term package power limit (PL2, turbo).
    Pl2,
    /// Peak current limit (PL4).
    Pl4,
    /// `PROCHOT#`: the platform asked the processor to slow down.
    Prochot,
    /// Running average thermal limit.
    Ratl,
    /// The GPU's own thermal limit.
    Thermal,
    /// Voltage regulator current limit.
    VrTdc,
    /// Voltage regulator thermal alert.
    VrThermalert,
}

impl GpuThrottleReason {
    /// Every reason, in display order.
    pub const ALL: [Self; 8] = [
        Self::Pl1,
        Self::Pl2,
        Self::Pl4,
        Self::Prochot,
        Self::Ratl,
        Self::Thermal,
        Self::VrTdc,
        Self::VrThermalert,
    ];

    /// The suffix of the reason's sysfs file: `throttle_reason_<suffix>`
    /// (`i915`) or `throttle/reason_<suffix>` (`xe`).
    pub fn sysfs_suffix(self) -> &'static str {
        match self {
            Self::Pl1 => "pl1",
            Self::Pl2 => "pl2",
            Self::Pl4 => "pl4",
            Self::Prochot => "prochot",
            Self::Ratl => "ratl",
            Self::Thermal => "thermal",
            Self::VrTdc => "vr_tdc",
            Self::VrThermalert => "vr_thermalert",
        }
    }

    /// A short label for display.
    pub fn label(self) -> &'static str {
        match self {
            Self::Pl1 => "PL1",
            Self::Pl2 => "PL2",
            Self::Pl4 => "PL4",
            Self::Prochot => "PROCHOT",
            Self::Ratl => "RATL",
            Self::Thermal => "thermal",
            Self::VrTdc => "VR current",
            Self::VrThermalert => "VR thermal",
        }
    }
}

/// 🌡️ A GPU temperature and where it comes from.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GpuTemperature {
    /// Degrees Celsius.
    pub celsius: f32,
    /// Which sensor it was read from.
    pub source: GpuTemperatureSource,
}

/// 📍 Where a GPU temperature was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GpuTemperatureSource {
    /// The GPU's own sensor (discrete cards).
    Gpu,
    /// The CPU package sensor: integrated graphics share the die with the
    /// CPU cores and have no sensor of their own.
    CpuPackage,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gpu_is_throttled_only_with_an_active_throttle() {
        let mut gpu = GpuSnapshot::default();
        assert!(!gpu.is_throttled());
        gpu.throttle = Some(GpuThrottle::default());
        assert!(!gpu.is_throttled());
        gpu.throttle = Some(GpuThrottle {
            active: true,
            reasons: vec![GpuThrottleReason::Pl1],
        });
        assert!(gpu.is_throttled());
    }
}
