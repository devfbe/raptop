//! # 📂 GPU sysfs helpers
//!
//! Listing the DRM cards under `/sys/class/drm` and reading the small
//! files the GPU drivers offer there.

use std::path::{Path, PathBuf};

use crate::models::GpuPcieLink;
use crate::sanitize::sanitize_display;

/// A DRM card (`cardN`, not a connector or render node) and the driver
/// bound to its device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DrmCard {
    /// `card1`.
    pub(super) name: String,
    /// `/sys/class/drm/card1`.
    pub(super) dir: PathBuf,
    /// The kernel driver, e.g. `amdgpu`.
    pub(super) driver: String,
    /// The PCI slot of the card's device, e.g. `0000:03:00.0`.
    pub(super) pci_slot: Option<String>,
}

/// The DRM cards under `drm_root` that have a driver, by card number.
pub(super) fn list_drm_cards(drm_root: &Path) -> Vec<DrmCard> {
    let Ok(entries) = std::fs::read_dir(drm_root) else {
        return Vec::new();
    };
    let mut cards: Vec<(u32, DrmCard)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            // `card1`, not the connectors `card1-eDP-1` or `renderD128`.
            let number: u32 = name.strip_prefix("card")?.parse().ok()?;
            let dir = entry.path();
            let driver = driver_name(&dir)?;
            Some((
                number,
                DrmCard {
                    name: sanitize_display(name).into_owned(),
                    pci_slot: pci_slot(&dir),
                    driver,
                    dir,
                },
            ))
        })
        .collect();
    cards.sort_by_key(|(number, _)| *number);
    cards.into_iter().map(|(_, card)| card).collect()
}

/// The name of the driver bound to a card's device.
fn driver_name(card_dir: &Path) -> Option<String> {
    let driver = std::fs::read_link(card_dir.join("device/driver")).ok()?;
    Some(sanitize_display(driver.file_name()?.to_str()?).into_owned())
}

/// The PCI slot of a card's device: the name its `device` link points to.
fn pci_slot(card_dir: &Path) -> Option<String> {
    let device = std::fs::canonicalize(card_dir.join("device")).ok()?;
    Some(sanitize_display(device.file_name()?.to_str()?).into_owned())
}

/// Whether runtime power management has powered the card's device down
/// (`suspended`) or is doing so (`suspending`). Reading this file does not
/// wake the device; a missing file means it is awake.
pub(super) fn is_suspended(card_dir: &Path) -> bool {
    matches!(
        read_trimmed(&card_dir.join("device/power/runtime_status")).as_deref(),
        Some("suspended" | "suspending")
    )
}

/// The PCIe link of a card's device, `None` if it reports none (e.g.
/// integrated graphics).
pub(super) fn pcie_link(card_dir: &Path) -> Option<GpuPcieLink> {
    let device = card_dir.join("device");
    let generation = |file: &str| pcie_generation(&read_trimmed(&device.join(file))?);
    let width = |file: &str| read_trimmed(&device.join(file))?.parse().ok();
    let link = GpuPcieLink {
        generation: generation("current_link_speed"),
        width: width("current_link_width"),
        max_generation: generation("max_link_speed"),
        max_width: width("max_link_width"),
    };
    (link != GpuPcieLink::default()).then_some(link)
}

/// The PCIe generation of a link speed such as `16.0 GT/s PCIe`.
fn pcie_generation(speed: &str) -> Option<u8> {
    let transfers: f32 = speed.split_whitespace().next()?.parse().ok()?;
    [2.5, 5.0, 8.0, 16.0, 32.0, 64.0]
        .iter()
        .position(|rate| (transfers - rate).abs() < 0.01)
        .and_then(|index| u8::try_from(index + 1).ok())
}

/// The first of `candidates` that exists.
pub(super) fn first_existing(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|path| path.exists()).cloned()
}

/// A file's trimmed contents, `None` if it cannot be read or is empty.
pub(super) fn read_trimmed(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// A file holding a single unsigned number.
pub(super) fn read_number(path: &Path) -> Option<u64> {
    read_trimmed(path)?.parse().ok()
}

/// Fixtures shared by the GPU tests: a sysfs-like tree in a tempdir.
#[cfg(test)]
pub(super) mod testing {
    use std::path::{Path, PathBuf};

    /// Write `contents` to `root/relative`, creating its directories.
    pub(in crate::collector) fn write(root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, format!("{contents}\n")).expect("write");
    }

    /// A DRM card `card` whose device is the PCI device `slot` bound to
    /// `driver`, laid out like sysfs: `cardN/device` and
    /// `device/driver` are symlinks. The DRM root is `root/drm`.
    pub(in crate::collector) fn card(root: &Path, card: &str, slot: &str, driver: &str) -> PathBuf {
        let devices = root.join("devices");
        let drivers = root.join("drivers");
        std::fs::create_dir_all(devices.join(slot)).expect("mkdir");
        std::fs::create_dir_all(drivers.join(driver)).expect("mkdir");
        let dir = root.join("drm").join(card);
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::os::unix::fs::symlink(devices.join(slot), dir.join("device")).expect("symlink");
        std::os::unix::fs::symlink(drivers.join(driver), devices.join(slot).join("driver"))
            .expect("symlink");
        dir
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{card, write};
    use super::*;

    #[test]
    fn test_pcie_speed_maps_to_generation() {
        let cases = [
            ("2.5 GT/s PCIe", Some(1)),
            ("5.0 GT/s PCIe", Some(2)),
            ("8.0 GT/s PCIe", Some(3)),
            ("16.0 GT/s PCIe", Some(4)),
            ("32.0 GT/s PCIe", Some(5)),
            ("64.0 GT/s PCIe", Some(6)),
            ("Unknown", None),
            ("", None),
        ];
        for (speed, generation) in cases {
            assert_eq!(pcie_generation(speed), generation, "{speed}");
        }
    }

    #[test]
    fn test_pcie_link_reads_current_and_max() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = card(root.path(), "card0", "0000:56:00.0", "nvidia");
        write(&dir, "device/current_link_speed", "2.5 GT/s PCIe");
        write(&dir, "device/current_link_width", "4");
        write(&dir, "device/max_link_speed", "8.0 GT/s PCIe");
        write(&dir, "device/max_link_width", "16");

        assert_eq!(
            pcie_link(&dir),
            Some(GpuPcieLink {
                generation: Some(1),
                width: Some(4),
                max_generation: Some(3),
                max_width: Some(16),
            })
        );
    }

    #[test]
    fn test_pcie_link_is_none_without_link_files() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = card(root.path(), "card0", "0000:00:02.0", "i915");
        assert_eq!(pcie_link(&dir), None);
    }

    #[test]
    fn test_runtime_status_tells_whether_a_card_is_suspended() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = card(root.path(), "card0", "0000:56:00.0", "nvidia");
        assert!(!is_suspended(&dir), "no runtime_status means awake");
        for (status, suspended) in [
            ("active", false),
            ("resuming", false),
            ("suspended", true),
            ("suspending", true),
        ] {
            write(&dir, "device/power/runtime_status", status);
            assert_eq!(is_suspended(&dir), suspended, "{status}");
        }
    }

    #[test]
    fn test_drm_cards_are_listed_with_driver_and_slot_by_number() {
        let root = tempfile::tempdir().expect("tempdir");
        card(root.path(), "card10", "0000:03:00.0", "amdgpu");
        card(root.path(), "card1", "0000:00:02.0", "i915");
        std::fs::create_dir_all(root.path().join("drm/card1-eDP-1")).expect("mkdir");
        std::fs::create_dir_all(root.path().join("drm/renderD128")).expect("mkdir");

        let cards = list_drm_cards(&root.path().join("drm"));

        let summary: Vec<_> = cards
            .iter()
            .map(|card| {
                (
                    card.name.as_str(),
                    card.driver.as_str(),
                    card.pci_slot.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("card1", "i915", Some("0000:00:02.0")),
                ("card10", "amdgpu", Some("0000:03:00.0")),
            ]
        );
    }
}
