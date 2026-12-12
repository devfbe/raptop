//! # 🎮 GPUs
//!
//! Collects every GPU the machine has into vendor-neutral
//! [`GpuSnapshot`]s. The DRM cards under `/sys/class/drm` are listed now
//! and then; each vendor's submodule reads the cards of its drivers:
//!
//! - [`intel`] — `i915` and `xe`
//! - [`amd`] — `amdgpu`
//! - [`nvidia`] — `nvidia`, through NVML
//!
//! The result lists integrated GPUs first, then the others by PCI slot.

mod amd;
mod intel;
mod nvidia;
mod sysfs;

use std::path::Path;
use std::time::Instant;

use crate::models::{GpuSnapshot, ProcessSnapshot};
use crate::sanitize::sanitize_display;

pub(super) use intel::add_package_temperature;

/// How many refreshes the list of cards is reused before `/sys/class/drm`
/// is listed again.
const RESCAN_EVERY: u32 = 30;

/// Keeps the list of DRM cards and each vendor's state between refreshes.
#[derive(Debug, Default)]
pub(super) struct GpuTracker {
    intel: intel::IntelTracker,
    /// The cards driven by `amdgpu`.
    amd: Vec<sysfs::DrmCard>,
    /// The cards driven by `nvidia`.
    nvidia_cards: Vec<sysfs::DrmCard>,
    nvidia: nvidia::NvidiaTracker,
    /// Refreshes left until the cards are listed again.
    until_rescan: u32,
}

impl GpuTracker {
    /// A tracker reading NVIDIA GPUs through `source` instead of NVML.
    #[cfg(test)]
    fn with_nvidia_source(source: Box<dyn nvidia::NvidiaSource>) -> Self {
        Self {
            nvidia: nvidia::NvidiaTracker::new(source),
            ..Self::default()
        }
    }

    /// Read every GPU under `drm_root` (`/sys/class/drm`) at `now`.
    /// `details` adds the readings that take long (NVIDIA PCIe throughput).
    pub(super) fn collect(
        &mut self,
        drm_root: &Path,
        now: Instant,
        details: bool,
    ) -> Vec<GpuSnapshot> {
        if self.until_rescan == 0 {
            let cards = sysfs::list_drm_cards(drm_root);
            self.intel.update(&cards);
            let by_driver = |driver: &str| -> Vec<sysfs::DrmCard> {
                cards
                    .iter()
                    .filter(|card| card.driver == driver)
                    .cloned()
                    .collect()
            };
            self.amd = by_driver("amdgpu");
            self.nvidia_cards = by_driver("nvidia");
            self.until_rescan = RESCAN_EVERY;
        }
        self.until_rescan -= 1;

        let mut gpus = self.intel.collect(now);
        gpus.extend(self.amd.iter().map(amd::read));
        gpus.extend(self.nvidia.collect(&self.nvidia_cards, details));
        gpus.sort_by(|a, b| (!a.integrated, &a.pci_slot).cmp(&(!b.integrated, &b.pci_slot)));
        gpus
    }
}

/// Name the processes using each GPU after the process list, by PID.
pub(super) fn add_process_names(gpus: &mut [GpuSnapshot], processes: &[ProcessSnapshot]) {
    for process in gpus.iter_mut().flat_map(|gpu| gpu.processes.iter_mut()) {
        if let Some(known) = processes.iter().find(|known| known.pid == process.pid) {
            process.name = sanitize_display(&known.name).into_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sysfs::testing::{card, write};
    use super::*;
    use crate::models::{GpuProcess, GpuProcessKind, GpuVendor, ProcessSnapshot};

    #[test]
    fn test_amd_cards_are_collected_after_the_integrated_gpu() {
        let root = tempfile::tempdir().expect("tempdir");
        let amd = card(root.path(), "card0", "0000:03:00.0", "amdgpu");
        write(&amd, "device/gpu_busy_percent", "10");
        card(root.path(), "card1", "0000:00:02.0", "i915");

        let gpus = GpuTracker::default().collect(&root.path().join("drm"), Instant::now(), false);

        let vendors: Vec<_> = gpus
            .iter()
            .map(|gpu| (gpu.vendor, gpu.integrated))
            .collect();
        assert_eq!(vendors, [(GpuVendor::Intel, true), (GpuVendor::Amd, false)]);
        assert_eq!(gpus[1].busy_percent, Some(10.0));
    }

    /// An NVIDIA source whose library never loads.
    struct MissingNvml;

    impl nvidia::NvidiaSource for MissingNvml {
        fn open(&mut self) -> Result<(), String> {
            Err("not installed".into())
        }
        fn close(&mut self) {}
        fn is_open(&self) -> bool {
            false
        }
        fn read(&mut self, _: &str, _: bool) -> Option<GpuSnapshot> {
            None
        }
    }

    #[test]
    fn test_nvidia_cards_are_collected_after_the_integrated_gpu() {
        let root = tempfile::tempdir().expect("tempdir");
        card(root.path(), "card0", "0000:56:00.0", "nvidia");
        card(root.path(), "card1", "0000:00:02.0", "i915");
        let mut tracker = GpuTracker::with_nvidia_source(Box::new(MissingNvml));

        let gpus = tracker.collect(&root.path().join("drm"), Instant::now(), false);

        let vendors: Vec<_> = gpus.iter().map(|gpu| gpu.vendor).collect();
        assert_eq!(vendors, [GpuVendor::Intel, GpuVendor::Nvidia]);
        assert!(gpus[1].nvml_unavailable);
    }

    #[test]
    fn test_gpu_process_names_come_from_the_process_list_sanitised() {
        let mut gpus = vec![GpuSnapshot {
            processes: vec![
                GpuProcess {
                    pid: 42,
                    name: String::new(),
                    kind: GpuProcessKind::Graphics,
                    vram_bytes: Some(1),
                },
                GpuProcess {
                    pid: 7,
                    name: String::new(),
                    kind: GpuProcessKind::Compute,
                    vram_bytes: None,
                },
            ],
            ..GpuSnapshot::default()
        }];
        let processes = [ProcessSnapshot {
            pid: 42,
            name: "evil\x1b[2Jname".into(),
            ..ProcessSnapshot::default()
        }];

        add_process_names(&mut gpus, &processes);

        let names: Vec<_> = gpus[0].processes.iter().map(|p| p.name.as_str()).collect();
        assert!(!names[0].contains('\x1b'), "{:?}", names[0]);
        assert!(names[0].starts_with("evil"), "{:?}", names[0]);
        assert_eq!(names[1], "", "unknown PID keeps no name");
    }

    #[test]
    fn test_cards_of_unknown_drivers_are_left_out() {
        let root = tempfile::tempdir().expect("tempdir");
        card(root.path(), "card0", "0000:01:00.0", "nouveau");
        card(root.path(), "card1", "0000:02:00.0", "simpledrm");

        let gpus = GpuTracker::default().collect(&root.path().join("drm"), Instant::now(), false);

        assert!(gpus.is_empty());
    }

    #[test]
    fn test_missing_drm_directory_means_no_gpus() {
        let root = tempfile::tempdir().expect("tempdir");
        let gpus = GpuTracker::default().collect(&root.path().join("nope"), Instant::now(), false);
        assert!(gpus.is_empty());
    }
}
