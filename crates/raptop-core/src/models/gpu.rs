//! # 🎮 GPU Models
//!
//! Vendor-neutral data structures for GPUs: Intel graphics (`i915`, `xe`)
//! and AMD (`amdgpu`) read from `/sys/class/drm`, NVIDIA read through NVML.
//! How busy a GPU is, its memory, clocks, power, temperature and fan,
//! its PCIe link, whether its clock is held back and why, and the
//! processes using it. Which of these a GPU reports depends on its
//! vendor, driver and hardware, so every reading is optional.

use serde::{Deserialize, Serialize};

/// 🎮 Snapshot of one GPU.
///
/// Every reading is optional: which values a driver offers depends on the
/// vendor, the driver, the kernel version and the hardware. A reading the
/// driver does not support is `None`, never `0`.
///
/// # Examples
///
/// ```
/// use raptop_core::models::{GpuSnapshot, GpuVendor};
///
/// let gpu = GpuSnapshot::default();
/// assert_eq!(gpu.vendor, GpuVendor::Intel);
/// assert!(gpu.busy_percent.is_none());
/// assert!(!gpu.is_throttled());
/// assert!(!gpu.is_asleep());
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuSnapshot {
    /// Who made the GPU.
    pub vendor: GpuVendor,
    /// The kernel driver: `i915`, `xe`, `amdgpu` or `nvidia`.
    pub driver: String,
    /// The product name, where the driver reports one (NVIDIA).
    pub name: Option<String>,
    /// The DRM card, e.g. `card1`.
    pub card: Option<String>,
    /// The PCI slot in sysfs form, e.g. `0000:56:00.0`.
    pub pci_slot: Option<String>,
    /// `true` for graphics built into the CPU, `false` for a discrete card.
    pub integrated: bool,
    /// Whether the GPU is awake or powered down by runtime power
    /// management. A suspended GPU is not read, so it has no readings.
    pub power_state: GpuPowerState,
    /// `true` for an NVIDIA GPU whose management library (NVML) could
    /// not be loaded: only what sysfs knows about it is reported.
    pub nvml_unavailable: bool,
    /// The version of the kernel driver, where reported (NVIDIA).
    pub driver_version: Option<String>,
    /// The CUDA version the driver supports, e.g. `12.9` (NVIDIA).
    pub cuda_version: Option<String>,
    /// How busy the GPU was, `0.0..=100.0`. For Intel: the share of the
    /// last refresh interval it was awake (not in RC6 / idle); `None` on
    /// the first refresh.
    pub busy_percent: Option<f32>,
    /// How busy the memory controller was, `0.0..=100.0`.
    pub memory_controller_percent: Option<f32>,
    /// How busy the video encoder was, `0.0..=100.0`.
    pub encoder_percent: Option<f32>,
    /// How busy the video decoder was, `0.0..=100.0`.
    pub decoder_percent: Option<f32>,
    /// Video memory in use, in bytes.
    pub vram_used_bytes: Option<u64>,
    /// Video memory in total, in bytes.
    pub vram_total_bytes: Option<u64>,
    /// System memory mapped for the GPU (GTT) in use, in bytes (AMD).
    pub gtt_used_bytes: Option<u64>,
    /// System memory the GPU may map (GTT), in bytes (AMD).
    pub gtt_total_bytes: Option<u64>,
    /// The graphics clock, in MHz. Intel reports 0 while the GPU sleeps.
    pub graphics_mhz: Option<u32>,
    /// The graphics clock the driver asked for, in MHz (Intel).
    pub requested_mhz: Option<u32>,
    /// The highest graphics clock the hardware supports, in MHz.
    pub graphics_max_mhz: Option<u32>,
    /// The streaming multiprocessor clock, in MHz (NVIDIA).
    pub sm_mhz: Option<u32>,
    /// The memory clock, in MHz.
    pub memory_mhz: Option<u32>,
    /// The highest memory clock, in MHz.
    pub memory_max_mhz: Option<u32>,
    /// Power drawn, in watts.
    pub power_watts: Option<f32>,
    /// The power limit in effect, in watts.
    pub power_limit_watts: Option<f32>,
    /// The performance state: `P0`–`P15` (NVIDIA) or the DPM level, e.g.
    /// `auto` (AMD).
    pub performance_state: Option<String>,
    /// The GPU's temperature, if known.
    pub temperature: Option<GpuTemperature>,
    /// Fan speed, as a share of its maximum, `0..=100`.
    pub fan_percent: Option<u8>,
    /// Fan speed, in revolutions per minute.
    pub fan_rpm: Option<u32>,
    /// The PCIe link the GPU sits on.
    pub pcie: Option<GpuPcieLink>,
    /// PCIe traffic to the GPU, in bytes per second (NVIDIA; only read
    /// on request, it takes tens of milliseconds).
    pub pcie_rx_bytes_per_sec: Option<u64>,
    /// PCIe traffic from the GPU, in bytes per second (NVIDIA; see
    /// [`Self::pcie_rx_bytes_per_sec`]).
    pub pcie_tx_bytes_per_sec: Option<u64>,
    /// Whether the clock is held back, and why. `None` when the driver
    /// does not report it.
    pub throttle: Option<GpuThrottle>,
    /// The processes using the GPU, where the driver reports them (NVIDIA).
    pub processes: Vec<GpuProcess>,
}

impl GpuSnapshot {
    /// Whether the GPU's clock is currently held back.
    pub fn is_throttled(&self) -> bool {
        self.throttle
            .as_ref()
            .is_some_and(|throttle| throttle.active)
    }

    /// Whether runtime power management has powered the GPU down.
    pub fn is_asleep(&self) -> bool {
        self.power_state == GpuPowerState::Suspended
    }

    /// The graphics clock the GPU runs at while awake, in MHz: the actual
    /// clock, or the requested one when the reading caught an Intel GPU
    /// napping between frames (RC6, 0 MHz).
    pub fn awake_mhz(&self) -> Option<u32> {
        match self.graphics_mhz {
            Some(0) => self.requested_mhz.or(Some(0)),
            actual => actual,
        }
    }

    /// What identifies this GPU from one snapshot to the next: its PCI
    /// slot, else its DRM card, else its name (empty without any).
    pub fn history_key(&self) -> &str {
        self.pci_slot
            .as_deref()
            .or(self.card.as_deref())
            .or(self.name.as_deref())
            .unwrap_or("")
    }
}

/// 🏭 Who made a GPU.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GpuVendor {
    /// Intel graphics (`i915`, `xe`).
    #[default]
    Intel,
    /// NVIDIA, with the proprietary driver.
    Nvidia,
    /// AMD (`amdgpu`).
    Amd,
}

impl GpuVendor {
    /// The vendor's name for display.
    pub fn name(self) -> &'static str {
        match self {
            Self::Intel => "Intel",
            Self::Nvidia => "NVIDIA",
            Self::Amd => "AMD",
        }
    }
}

/// 💤 Whether a GPU is powered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GpuPowerState {
    /// Powered and readable.
    #[default]
    Active,
    /// Powered down by runtime power management; reading it would wake it.
    Suspended,
}

/// 🔌 The PCIe link of a GPU.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuPcieLink {
    /// The PCIe generation the link runs at now (1–6).
    pub generation: Option<u8>,
    /// The lanes the link uses now.
    pub width: Option<u8>,
    /// The highest generation the link supports.
    pub max_generation: Option<u8>,
    /// The most lanes the link supports.
    pub max_width: Option<u8>,
}

/// ⚙️ A process using a GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuProcess {
    /// Process ID.
    pub pid: u32,
    /// Process name, empty if the process is not (or no longer) known.
    pub name: String,
    /// What the process uses the GPU for.
    pub kind: GpuProcessKind,
    /// Video memory it uses, in bytes, if reported.
    pub vram_bytes: Option<u64>,
}

/// 🧮 What a process uses a GPU for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GpuProcessKind {
    /// Compute (CUDA, OpenCL …).
    Compute,
    /// Graphics (a display server, a game …).
    Graphics,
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
    /// NVIDIA: the software power cap (the power limit).
    SwPowerCap,
    /// NVIDIA: hardware slowdown (temperature or power brake signal).
    HwSlowdown,
    /// NVIDIA: the software thermal limit.
    SwThermal,
    /// NVIDIA: the hardware thermal limit.
    HwThermal,
    /// NVIDIA: the external power brake signal.
    HwPowerBrake,
}

impl GpuThrottleReason {
    /// The reasons Intel GPUs report, in display order.
    pub const INTEL: [Self; 8] = [
        Self::Pl1,
        Self::Pl2,
        Self::Pl4,
        Self::Prochot,
        Self::Ratl,
        Self::Thermal,
        Self::VrTdc,
        Self::VrThermalert,
    ];

    /// The suffix of the reason's Intel sysfs file:
    /// `throttle_reason_<suffix>` (`i915`) or `throttle/reason_<suffix>`
    /// (`xe`). `None` for the reasons only NVIDIA reports.
    pub fn intel_sysfs_suffix(self) -> Option<&'static str> {
        match self {
            Self::Pl1 => Some("pl1"),
            Self::Pl2 => Some("pl2"),
            Self::Pl4 => Some("pl4"),
            Self::Prochot => Some("prochot"),
            Self::Ratl => Some("ratl"),
            Self::Thermal => Some("thermal"),
            Self::VrTdc => Some("vr_tdc"),
            Self::VrThermalert => Some("vr_thermalert"),
            Self::SwPowerCap
            | Self::HwSlowdown
            | Self::SwThermal
            | Self::HwThermal
            | Self::HwPowerBrake => None,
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
            Self::SwPowerCap => "power cap",
            Self::HwSlowdown => "HW slowdown",
            Self::SwThermal => "SW thermal",
            Self::HwThermal => "HW thermal",
            Self::HwPowerBrake => "power brake",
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

    #[test]
    fn test_history_key_prefers_pci_slot_then_card_then_name() {
        let mut gpu = GpuSnapshot {
            name: Some("RTX".into()),
            card: Some("card0".into()),
            pci_slot: Some("0000:56:00.0".into()),
            ..GpuSnapshot::default()
        };
        assert_eq!(gpu.history_key(), "0000:56:00.0");
        gpu.pci_slot = None;
        assert_eq!(gpu.history_key(), "card0");
        gpu.card = None;
        assert_eq!(gpu.history_key(), "RTX");
        gpu.name = None;
        assert_eq!(gpu.history_key(), "");
    }

    #[test]
    fn test_gpu_is_asleep_only_when_suspended() {
        let mut gpu = GpuSnapshot::default();
        assert!(!gpu.is_asleep());
        gpu.power_state = GpuPowerState::Suspended;
        assert!(gpu.is_asleep());
    }
}
