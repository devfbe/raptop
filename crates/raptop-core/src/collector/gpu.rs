//! # 🎮 GPUs
//!
//! Collects every GPU the machine has into vendor-neutral
//! [`GpuSnapshot`]s. The DRM cards under `/sys/class/drm` are listed now
//! and then; each vendor's submodule reads the cards of its drivers:
//!
//! - [`intel`] — `i915` and `xe`
//! - [`amd`] — `amdgpu`
//!
//! The result lists integrated GPUs first, then the others by PCI slot.

mod amd;
mod intel;
mod sysfs;

use std::path::Path;
use std::time::Instant;

use crate::models::GpuSnapshot;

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
    /// Refreshes left until the cards are listed again.
    until_rescan: u32,
}

impl GpuTracker {
    /// Read every GPU under `drm_root` (`/sys/class/drm`) at `now`.
    pub(super) fn collect(&mut self, drm_root: &Path, now: Instant) -> Vec<GpuSnapshot> {
        if self.until_rescan == 0 {
            let cards = sysfs::list_drm_cards(drm_root);
            self.intel.update(&cards);
            self.amd = cards
                .into_iter()
                .filter(|card| card.driver == "amdgpu")
                .collect();
            self.until_rescan = RESCAN_EVERY;
        }
        self.until_rescan -= 1;

        let mut gpus = self.intel.collect(now);
        gpus.extend(self.amd.iter().map(amd::read));
        gpus.sort_by(|a, b| (!a.integrated, &a.pci_slot).cmp(&(!b.integrated, &b.pci_slot)));
        gpus
    }
}

#[cfg(test)]
mod tests {
    use super::sysfs::testing::{card, write};
    use super::*;
    use crate::models::GpuVendor;

    #[test]
    fn test_amd_cards_are_collected_after_the_integrated_gpu() {
        let root = tempfile::tempdir().expect("tempdir");
        let amd = card(root.path(), "card0", "0000:03:00.0", "amdgpu");
        write(&amd, "device/gpu_busy_percent", "10");
        card(root.path(), "card1", "0000:00:02.0", "i915");

        let gpus = GpuTracker::default().collect(&root.path().join("drm"), Instant::now());

        let vendors: Vec<_> = gpus
            .iter()
            .map(|gpu| (gpu.vendor, gpu.integrated))
            .collect();
        assert_eq!(vendors, [(GpuVendor::Intel, true), (GpuVendor::Amd, false)]);
        assert_eq!(gpus[1].busy_percent, Some(10.0));
    }

    #[test]
    fn test_cards_of_unknown_drivers_are_left_out() {
        let root = tempfile::tempdir().expect("tempdir");
        card(root.path(), "card0", "0000:01:00.0", "nouveau");
        card(root.path(), "card1", "0000:02:00.0", "simpledrm");

        let gpus = GpuTracker::default().collect(&root.path().join("drm"), Instant::now());

        assert!(gpus.is_empty());
    }

    #[test]
    fn test_missing_drm_directory_means_no_gpus() {
        let root = tempfile::tempdir().expect("tempdir");
        let gpus = GpuTracker::default().collect(&root.path().join("nope"), Instant::now());
        assert!(gpus.is_empty());
    }
}
