//! # 💾 Disk Models
//!
//! Data structures for disk usage and I/O throughput metrics.

use serde::{Deserialize, Serialize};

/// 💾 Snapshot of a single disk / mount point.
///
/// Combines static info (name, mount point, filesystem) with dynamic
/// usage and I/O rate metrics.
///
/// # Examples
///
/// ```
/// use raptop_core::models::DiskSnapshot;
///
/// let disk = DiskSnapshot::default();
/// assert!(disk.name.is_empty());
/// assert_eq!(disk.used_percent(), 0.0);
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiskSnapshot {
    /// Device name (e.g., "sda1", "nvme0n1p2").
    pub name: String,
    /// Mount point (e.g., "/", "/home").
    pub mount_point: String,
    /// Other mount points served by the same device (bind mounts, subvolumes).
    ///
    /// The primary [`Self::mount_point`] is not repeated here, and a device
    /// mounted only once leaves this empty.
    #[serde(default)]
    pub extra_mounts: Vec<String>,
    /// Filesystem type (e.g., "ext4", "btrfs", "zfs").
    pub fs_type: String,
    /// Disk kind — SSD, HDD, or unknown.
    pub kind: DiskKind,
    /// Whether the disk is removable (USB drives, etc.).
    pub is_removable: bool,

    // — Capacity —
    /// Total space in bytes.
    pub total_bytes: u64,
    /// Space available to unprivileged users in bytes (`f_bavail`).
    pub available_bytes: u64,
    /// Free space in bytes, including the blocks reserved for root
    /// (`f_bfree`). At least [`Self::available_bytes`].
    #[serde(default)]
    pub free_bytes: u64,

    // — I/O rates (bytes per second, computed between refreshes) —
    /// Read throughput in bytes/sec since last refresh.
    pub read_bytes_per_sec: u64,
    /// Write throughput in bytes/sec since last refresh.
    pub write_bytes_per_sec: u64,

    // — Inode usage —
    /// Total inodes on this filesystem (0 if unsupported).
    pub inodes_total: u64,
    /// Free (available) inodes on this filesystem.
    pub inodes_free: u64,
}

impl DiskSnapshot {
    /// Used space in bytes, like `df`: total minus free, so the blocks
    /// reserved for root do not count as used.
    pub fn used_bytes(&self) -> u64 {
        // Free space is never below what is available; a snapshot without
        // `free_bytes` falls back to the available space.
        let free = self.free_bytes.max(self.available_bytes);
        self.total_bytes.saturating_sub(free)
    }

    /// Usage percentage (0.0 — 100.0) as `df` shows it: used out of what
    /// users can have, `used / (used + available)`. Returns 0.0 for an
    /// empty or sizeless file system.
    pub fn used_percent(&self) -> f32 {
        let usable = self.used_bytes().saturating_add(self.available_bytes);
        if usable == 0 {
            return 0.0;
        }
        (self.used_bytes() as f64 / usable as f64 * 100.0) as f32
    }

    /// Used inodes.
    pub fn inodes_used(&self) -> u64 {
        self.inodes_total.saturating_sub(self.inodes_free)
    }

    /// Inode usage percentage (0.0 — 100.0). Returns 0.0 if total is zero.
    pub fn inodes_used_percent(&self) -> f32 {
        if self.inodes_total == 0 {
            return 0.0;
        }
        (self.inodes_used() as f64 / self.inodes_total as f64 * 100.0) as f32
    }
}

/// 💿 Physical disk type classification.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum DiskKind {
    /// Solid-state drive.
    Ssd,
    /// Hard disk drive (spinning platter).
    Hdd,
    /// Could not determine disk type.
    #[default]
    Unknown,
}

impl std::fmt::Display for DiskKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ssd => write!(f, "SSD"),
            Self::Hdd => write!(f, "HDD"),
            Self::Unknown => write!(f, "???"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_disk_default() {
        let disk = DiskSnapshot::default();
        assert_eq!(disk.used_percent(), 0.0);
        assert_eq!(disk.used_bytes(), 0);
    }

    #[test]
    fn test_disk_usage_calculation() {
        let disk = DiskSnapshot {
            total_bytes: 500_000_000_000,
            available_bytes: 200_000_000_000,
            ..Default::default()
        };
        assert_eq!(disk.used_bytes(), 300_000_000_000);
        assert!((disk.used_percent() - 60.0).abs() < 0.1);
    }

    #[test]
    fn test_disk_usage_leaves_root_reserved_blocks_out_like_df() {
        // ext4 reserves 5 % for root: 1000 blocks, 100 free, 50 of them
        // available to users. Used is 900, not 950.
        let disk = DiskSnapshot {
            total_bytes: 1000,
            free_bytes: 100,
            available_bytes: 50,
            ..Default::default()
        };
        assert_eq!(disk.used_bytes(), 900);
        // df: used / (used + available) = 900 / 950.
        assert!((disk.used_percent() - 94.74).abs() < 0.01);
    }

    #[test]
    fn test_disk_kind_display() {
        assert_eq!(DiskKind::Ssd.to_string(), "SSD");
        assert_eq!(DiskKind::Hdd.to_string(), "HDD");
        assert_eq!(DiskKind::Unknown.to_string(), "???");
    }
}
