//! # 🎮 NVIDIA GPUs
//!
//! The proprietary NVIDIA driver offers next to nothing under sysfs; its
//! readings come from NVML (`libnvidia-ml.so.1`, the library `nvidia-smi`
//! uses), loaded at runtime by `nvml-wrapper`. Machines without the
//! driver simply have no NVIDIA GPUs.
//!
//! The PCI devices bound to `nvidia` (`/sys/bus/pci/drivers/nvidia`) say
//! which GPUs exist and where; they have a DRM card only while
//! `nvidia_drm` is loaded. A GPU that runtime power management has powered down is not
//! read: any NVML call would wake it. While every NVIDIA GPU sleeps, NVML
//! is shut down, and it is loaded again once one wakes up. If NVML cannot
//! be loaded, the GPUs are reported with what sysfs knows, and loading is
//! tried again every [`RETRY_EVERY`] refreshes.
//!
//! [`NvidiaSource`] is the seam between this logic and NVML, so the tests
//! run without a GPU.

use crate::models::{
    GpuPcieLink, GpuPowerState, GpuProcess, GpuProcessKind, GpuSnapshot, GpuTemperature,
    GpuTemperatureSource, GpuThrottle, GpuThrottleReason, GpuVendor,
};
use crate::sanitize::sanitize_display;

use super::sysfs::{PciGpu, is_suspended, pcie_link};

/// How many refreshes to wait before trying again to load NVML.
const RETRY_EVERY: u32 = 30;

/// Where NVML may be found: on the loader path, then where NixOS keeps the
/// driver's libraries.
const NVML_PATHS: [&str; 2] = [
    "libnvidia-ml.so.1",
    "/run/opengl-driver/lib/libnvidia-ml.so.1",
];

/// Readings of NVIDIA GPUs: NVML, or a fake in the tests.
pub(super) trait NvidiaSource: Send {
    /// Load and initialise the library. The error is only logged.
    fn open(&mut self) -> Result<(), String>;
    /// Shut the library down.
    fn close(&mut self);
    /// Whether the library is loaded.
    fn is_open(&self) -> bool;
    /// The readings of the GPU at `pci_slot` (sysfs form, `0000:56:00.0`),
    /// `None` if there is no such GPU or it cannot be reached (fell off
    /// the bus). `details` adds the readings that take long (PCIe
    /// throughput). Identity fields (`card`, `vendor` …) are filled in by
    /// the caller.
    fn read(&mut self, pci_slot: &str, details: bool) -> Option<GpuSnapshot>;
}

/// Keeps NVML loaded while an NVIDIA GPU is awake.
pub(super) struct NvidiaTracker {
    source: Box<dyn NvidiaSource>,
    /// Refreshes left before loading NVML is tried again.
    until_retry: u32,
    /// Whether the failure to load NVML has been logged.
    logged_failure: bool,
}

impl std::fmt::Debug for NvidiaTracker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NvidiaTracker")
            .field("open", &self.source.is_open())
            .field("until_retry", &self.until_retry)
            .finish()
    }
}

impl Default for NvidiaTracker {
    fn default() -> Self {
        Self::new(Box::new(NvmlSource::default()))
    }
}

impl NvidiaTracker {
    /// A tracker reading through `source`.
    pub(super) fn new(source: Box<dyn NvidiaSource>) -> Self {
        Self {
            source,
            until_retry: 0,
            logged_failure: false,
        }
    }

    /// Read the NVIDIA GPUs `gpus` (the PCI devices bound to `nvidia`).
    pub(super) fn collect(&mut self, gpus: &[PciGpu], details: bool) -> Vec<GpuSnapshot> {
        let awake: Vec<bool> = gpus
            .iter()
            .map(|gpu| !is_suspended(&gpu.device_dir))
            .collect();
        if awake.iter().any(|awake| *awake) {
            self.ensure_open();
        } else if self.source.is_open() {
            self.source.close();
        }

        gpus.iter()
            .zip(awake)
            .filter_map(|(gpu, awake)| {
                let identity = identity(gpu);
                if !awake {
                    return Some(GpuSnapshot {
                        power_state: GpuPowerState::Suspended,
                        ..identity
                    });
                }
                if !self.source.is_open() {
                    return Some(GpuSnapshot {
                        nvml_unavailable: true,
                        pcie: pcie_link(&gpu.device_dir),
                        ..identity
                    });
                }
                let reading = self.source.read(&gpu.slot, details)?;
                Some(GpuSnapshot {
                    vendor: identity.vendor,
                    driver: identity.driver,
                    card: identity.card,
                    pci_slot: identity.pci_slot,
                    integrated: false,
                    power_state: GpuPowerState::Active,
                    nvml_unavailable: false,
                    ..reading
                })
            })
            .collect()
    }

    /// Load NVML unless it is loaded or the last attempt failed less than
    /// [`RETRY_EVERY`] refreshes ago.
    fn ensure_open(&mut self) {
        if self.source.is_open() {
            return;
        }
        self.until_retry = self.until_retry.saturating_sub(1);
        if self.until_retry > 0 {
            return;
        }
        match self.source.open() {
            Ok(()) => self.logged_failure = false,
            Err(error) => {
                if !self.logged_failure {
                    tracing::debug!(%error, "NVML not available; NVIDIA GPUs without readings");
                    self.logged_failure = true;
                }
                self.until_retry = RETRY_EVERY;
            }
        }
    }
}

/// What sysfs says about the NVIDIA GPU `gpu`.
fn identity(gpu: &PciGpu) -> GpuSnapshot {
    GpuSnapshot {
        vendor: GpuVendor::Nvidia,
        driver: gpu.driver.clone(),
        card: gpu.card.clone(),
        pci_slot: Some(gpu.slot.clone()),
        ..GpuSnapshot::default()
    }
}

/// The NVML bus id of a PCI slot: NVML writes the domain with eight hex
/// digits, sysfs with four (`0000:56:00.0` → `00000000:56:00.0`).
fn slot_to_nvml_bus_id(slot: &str) -> String {
    match slot.split_once(':') {
        Some((domain, rest)) => format!("{:0>8}:{rest}", domain.to_ascii_uppercase()),
        None => slot.to_ascii_uppercase(),
    }
}

/// The throttle state of an NVML clocks-event bitmask. Only the limits
/// that hold the clock below what the GPU would run at count; idle (0x1),
/// application clocks (0x2), sync boost (0x10) and display clocks (0x100)
/// are not throttling.
fn throttle_from_nvml(bits: u64) -> GpuThrottle {
    const LIMITS: [(u64, GpuThrottleReason); 5] = [
        (0x4, GpuThrottleReason::SwPowerCap),
        (0x8, GpuThrottleReason::HwSlowdown),
        (0x20, GpuThrottleReason::SwThermal),
        (0x40, GpuThrottleReason::HwThermal),
        (0x80, GpuThrottleReason::HwPowerBrake),
    ];
    let reasons: Vec<GpuThrottleReason> = LIMITS
        .iter()
        .filter(|(bit, _)| bits & bit != 0)
        .map(|(_, reason)| *reason)
        .collect();
    GpuThrottle {
        active: !reasons.is_empty(),
        reasons,
    }
}

/// NVML, loaded on [`NvidiaSource::open`].
#[derive(Default)]
pub(super) struct NvmlSource {
    nvml: Option<nvml_wrapper::Nvml>,
}

impl NvidiaSource for NvmlSource {
    fn open(&mut self) -> Result<(), String> {
        let mut errors = Vec::with_capacity(NVML_PATHS.len());
        for path in NVML_PATHS {
            match nvml_wrapper::Nvml::builder()
                .lib_path(std::ffi::OsStr::new(path))
                .init()
            {
                Ok(nvml) => {
                    self.nvml = Some(nvml);
                    return Ok(());
                }
                Err(error) => errors.push(format!("{path}: {error}")),
            }
        }
        Err(errors.join("; "))
    }

    fn close(&mut self) {
        // Dropping `Nvml` shuts the library down.
        self.nvml = None;
    }

    fn is_open(&self) -> bool {
        self.nvml.is_some()
    }

    fn read(&mut self, pci_slot: &str, details: bool) -> Option<GpuSnapshot> {
        use nvml_wrapper::enum_wrappers::device::{
            Clock, PcieUtilCounter, PerformanceState, TemperatureSensor,
        };
        use nvml_wrapper::enums::device::UsedGpuMemory;

        let nvml = self.nvml.as_ref()?;
        let device = nvml
            .device_by_pci_bus_id(slot_to_nvml_bus_id(pci_slot))
            .ok()?;

        // Every reading is optional: an `Err` (`NotSupported` for a fan
        // the card does not report, …) leaves it out.
        let utilization = device.utilization_rates().ok();
        let memory = device.memory_info().ok();
        let watts = |milliwatts: u32| milliwatts as f32 / 1000.0;
        let small = |value: u32| u8::try_from(value).ok();
        let bytes_per_sec = |counter| {
            details
                .then(|| device.pcie_throughput(counter).ok())
                .flatten()
                .map(|kib_per_sec| u64::from(kib_per_sec) * 1024)
        };
        let pcie = GpuPcieLink {
            generation: device.current_pcie_link_gen().ok().and_then(small),
            width: device.current_pcie_link_width().ok().and_then(small),
            max_generation: device.max_pcie_link_gen().ok().and_then(small),
            max_width: device.max_pcie_link_width().ok().and_then(small),
        };
        let performance_state = device.performance_state().ok().and_then(|state| {
            let number = match state {
                PerformanceState::Zero => 0,
                PerformanceState::One => 1,
                PerformanceState::Two => 2,
                PerformanceState::Three => 3,
                PerformanceState::Four => 4,
                PerformanceState::Five => 5,
                PerformanceState::Six => 6,
                PerformanceState::Seven => 7,
                PerformanceState::Eight => 8,
                PerformanceState::Nine => 9,
                PerformanceState::Ten => 10,
                PerformanceState::Eleven => 11,
                PerformanceState::Twelve => 12,
                PerformanceState::Thirteen => 13,
                PerformanceState::Fourteen => 14,
                PerformanceState::Fifteen => 15,
                PerformanceState::Unknown => return None,
            };
            Some(format!("P{number}"))
        });
        let processes = |list: Result<Vec<_>, _>, kind| {
            list.unwrap_or_default().into_iter().map(
                move |process: nvml_wrapper::struct_wrappers::device::ProcessInfo| GpuProcess {
                    pid: process.pid,
                    name: String::new(),
                    kind,
                    vram_bytes: match process.used_gpu_memory {
                        UsedGpuMemory::Used(bytes) => Some(bytes),
                        UsedGpuMemory::Unavailable => None,
                    },
                },
            )
        };
        let mut gpu_processes: Vec<GpuProcess> = processes(
            device.running_graphics_processes(),
            GpuProcessKind::Graphics,
        )
        .chain(processes(
            device.running_compute_processes(),
            GpuProcessKind::Compute,
        ))
        .collect();
        gpu_processes.sort_by_key(|process| (process.pid, process.kind == GpuProcessKind::Compute));
        gpu_processes.dedup_by_key(|process| process.pid);

        Some(GpuSnapshot {
            name: device
                .name()
                .ok()
                .map(|name| sanitize_display(&name).into_owned()),
            driver_version: nvml
                .sys_driver_version()
                .ok()
                .map(|version| sanitize_display(&version).into_owned()),
            cuda_version: nvml.sys_cuda_driver_version().ok().map(|version| {
                format!(
                    "{}.{}",
                    nvml_wrapper::cuda_driver_version_major(version),
                    nvml_wrapper::cuda_driver_version_minor(version)
                )
            }),
            busy_percent: utilization.as_ref().map(|rates| rates.gpu as f32),
            memory_controller_percent: utilization.as_ref().map(|rates| rates.memory as f32),
            encoder_percent: device
                .encoder_utilization()
                .ok()
                .map(|info| info.utilization as f32),
            decoder_percent: device
                .decoder_utilization()
                .ok()
                .map(|info| info.utilization as f32),
            vram_used_bytes: memory.as_ref().map(|memory| memory.used),
            vram_total_bytes: memory.as_ref().map(|memory| memory.total),
            graphics_mhz: device.clock_info(Clock::Graphics).ok(),
            graphics_max_mhz: device.max_clock_info(Clock::Graphics).ok(),
            sm_mhz: device.clock_info(Clock::SM).ok(),
            memory_mhz: device.clock_info(Clock::Memory).ok(),
            memory_max_mhz: device.max_clock_info(Clock::Memory).ok(),
            power_watts: device.power_usage().ok().map(watts),
            // Consumer cards often support only the management limit.
            power_limit_watts: device
                .enforced_power_limit()
                .or_else(|_| device.power_management_limit())
                .ok()
                .map(watts),
            performance_state,
            temperature: device
                .temperature(TemperatureSensor::Gpu)
                .ok()
                .map(|celsius| GpuTemperature {
                    celsius: celsius as f32,
                    source: GpuTemperatureSource::Gpu,
                }),
            fan_percent: device.fan_speed(0).ok().and_then(small),
            pcie: (pcie != GpuPcieLink::default()).then_some(pcie),
            pcie_rx_bytes_per_sec: bytes_per_sec(PcieUtilCounter::Receive),
            pcie_tx_bytes_per_sec: bytes_per_sec(PcieUtilCounter::Send),
            throttle: device
                .current_throttle_reasons()
                .ok()
                .map(|reasons| throttle_from_nvml(reasons.bits())),
            processes: gpu_processes,
            ..GpuSnapshot::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use super::super::sysfs::testing::{card, write};
    use super::super::sysfs::{list_bound_devices, list_drm_cards};
    use std::path::PathBuf;

    use super::*;

    /// What the fake saw, shared with the test.
    #[derive(Debug, Default)]
    struct Calls {
        opens: u32,
        closes: u32,
        reads: Vec<(String, bool)>,
    }

    /// An NVML stand-in with a fixed set of GPUs.
    struct FakeSource {
        calls: Arc<Mutex<Calls>>,
        fail_open: bool,
        open: bool,
        devices: HashMap<String, GpuSnapshot>,
    }

    impl NvidiaSource for FakeSource {
        fn open(&mut self) -> Result<(), String> {
            self.calls.lock().expect("lock").opens += 1;
            if self.fail_open {
                return Err("libnvidia-ml.so.1: cannot open shared object file".into());
            }
            self.open = true;
            Ok(())
        }

        fn close(&mut self) {
            self.calls.lock().expect("lock").closes += 1;
            self.open = false;
        }

        fn is_open(&self) -> bool {
            self.open
        }

        fn read(&mut self, pci_slot: &str, details: bool) -> Option<GpuSnapshot> {
            assert!(self.open, "read while NVML is closed");
            self.calls
                .lock()
                .expect("lock")
                .reads
                .push((pci_slot.to_string(), details));
            self.devices.get(pci_slot).cloned()
        }
    }

    /// A tracker over a fake with an RTX 2080 SUPER at `0000:56:00.0`.
    fn tracker(fail_open: bool) -> (NvidiaTracker, Arc<Mutex<Calls>>) {
        let calls = Arc::new(Mutex::new(Calls::default()));
        let devices = HashMap::from([(
            "0000:56:00.0".to_string(),
            GpuSnapshot {
                name: Some("NVIDIA GeForce RTX 2080 SUPER".into()),
                busy_percent: Some(12.0),
                ..GpuSnapshot::default()
            },
        )]);
        let source = FakeSource {
            calls: Arc::clone(&calls),
            fail_open,
            open: false,
            devices,
        };
        (NvidiaTracker::new(Box::new(source)), calls)
    }

    /// The NVIDIA GPUs of the fixture tree under `root`.
    fn nvidia_gpus(root: &std::path::Path) -> Vec<PciGpu> {
        list_bound_devices(
            &root.join("drivers/nvidia"),
            "nvidia",
            &list_drm_cards(&root.join("drm")),
        )
    }

    /// An eGPU on Thunderbolt, as on the dev machine; returns its card's
    /// directory.
    fn egpu(root: &std::path::Path) -> PathBuf {
        let dir = card(root, "card0", "0000:56:00.0", "nvidia");
        write(&dir, "device/power/runtime_status", "active");
        write(&dir, "device/current_link_speed", "2.5 GT/s PCIe");
        write(&dir, "device/current_link_width", "4");
        dir
    }

    #[test]
    fn test_nvml_bus_id_of_a_sysfs_slot() {
        assert_eq!(slot_to_nvml_bus_id("0000:56:00.0"), "00000000:56:00.0");
        assert_eq!(slot_to_nvml_bus_id("000a:01:00.0"), "0000000A:01:00.0");
    }

    #[test]
    fn test_idle_bits_alone_are_not_throttling() {
        assert_eq!(
            throttle_from_nvml(0x1 | 0x2 | 0x10 | 0x100),
            GpuThrottle::default()
        );
        assert_eq!(
            throttle_from_nvml(0x4 | 0x40),
            GpuThrottle {
                active: true,
                reasons: vec![GpuThrottleReason::SwPowerCap, GpuThrottleReason::HwThermal],
            }
        );
        assert_eq!(
            throttle_from_nvml(0x8 | 0x20 | 0x80).reasons,
            [
                GpuThrottleReason::HwSlowdown,
                GpuThrottleReason::SwThermal,
                GpuThrottleReason::HwPowerBrake,
            ]
        );
    }

    #[test]
    fn test_awake_card_is_read_through_nvml() {
        let root = tempfile::tempdir().expect("tempdir");
        egpu(root.path());
        let (mut tracker, calls) = tracker(false);

        let gpus = tracker.collect(&nvidia_gpus(root.path()), true);

        assert_eq!(gpus.len(), 1);
        let gpu = &gpus[0];
        assert_eq!(gpu.vendor, GpuVendor::Nvidia);
        assert_eq!(gpu.driver, "nvidia");
        assert_eq!(gpu.card.as_deref(), Some("card0"));
        assert_eq!(gpu.pci_slot.as_deref(), Some("0000:56:00.0"));
        assert_eq!(gpu.name.as_deref(), Some("NVIDIA GeForce RTX 2080 SUPER"));
        assert_eq!(gpu.busy_percent, Some(12.0));
        assert!(!gpu.integrated);
        assert_eq!(
            calls.lock().expect("lock").reads,
            [("0000:56:00.0".to_string(), true)]
        );
    }

    #[test]
    fn test_sleeping_cards_close_nvml_and_are_not_read() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = egpu(root.path());
        let (mut tracker, calls) = tracker(false);
        let set_status = |status: &str| write(&dir, "device/power/runtime_status", status);

        set_status("suspended");
        let asleep = tracker.collect(&nvidia_gpus(root.path()), false);
        set_status("active");
        let awake = tracker.collect(&nvidia_gpus(root.path()), false);
        set_status("suspended");
        let asleep_again = tracker.collect(&nvidia_gpus(root.path()), false);

        for gpus in [&asleep, &asleep_again] {
            assert_eq!(gpus.len(), 1);
            assert_eq!(gpus[0].power_state, GpuPowerState::Suspended);
            assert_eq!(gpus[0].card.as_deref(), Some("card0"));
            assert_eq!(gpus[0].busy_percent, None);
        }
        assert_eq!(awake[0].power_state, GpuPowerState::Active);
        let calls = calls.lock().expect("lock");
        assert_eq!(calls.opens, 1);
        assert_eq!(calls.closes, 1);
        assert_eq!(calls.reads.len(), 1, "only read while awake");
    }

    #[test]
    fn test_failed_nvml_load_is_retried_after_thirty_refreshes() {
        let root = tempfile::tempdir().expect("tempdir");
        egpu(root.path());
        let cards = nvidia_gpus(root.path());
        let (mut tracker, calls) = tracker(true);

        let gpus = tracker.collect(&cards, false);
        assert_eq!(gpus.len(), 1);
        assert!(gpus[0].nvml_unavailable);
        assert_eq!(gpus[0].vendor, GpuVendor::Nvidia);
        assert_eq!(
            gpus[0].pcie,
            Some(GpuPcieLink {
                generation: Some(1),
                width: Some(4),
                max_generation: None,
                max_width: None,
            })
        );

        for _ in 1..30 {
            tracker.collect(&cards, false);
        }
        assert_eq!(calls.lock().expect("lock").opens, 1, "after 30 refreshes");
        tracker.collect(&cards, false);
        assert_eq!(calls.lock().expect("lock").opens, 2, "on the 31st");
    }

    #[test]
    fn test_lost_device_is_left_out() {
        let root = tempfile::tempdir().expect("tempdir");
        card(root.path(), "card3", "0000:99:00.0", "nvidia");
        let (mut tracker, _) = tracker(false);

        let gpus = tracker.collect(&nvidia_gpus(root.path()), false);

        assert!(gpus.is_empty());
    }

    #[test]
    fn test_no_nvidia_cards_means_nvml_is_never_loaded() {
        let (mut tracker, calls) = tracker(false);

        let gpus = tracker.collect(&[], false);

        assert!(gpus.is_empty());
        assert_eq!(calls.lock().expect("lock").opens, 0);
    }
}
