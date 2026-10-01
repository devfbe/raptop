//! # 💾 Disk Collection
//!
//! Lists the mounted file systems from `/proc/self/mountinfo`, measures each
//! with one `statvfs` call (space and inodes), and attributes block I/O from
//! `/proc/diskstats` to them — also for file systems whose mount carries an
//! anonymous device number (btrfs, bcachefs), by way of the mount source.

use std::collections::HashMap;
use std::path::Path;

use crate::models::{DiskKind, DiskSnapshot};
use crate::sanitize::{sanitize_display, sanitize_string};

/// A device number as `(major, minor)`.
type DevId = (u32, u32);

/// Normalize a disk device name to its basename.
///
/// sysinfo may return full paths like `/dev/sda1` while `/proc/diskstats`
/// uses bare names like `sda1`. This function strips any directory prefix
/// to ensure consistent HashMap key matching.
///
/// # Examples
///
/// ```
/// use raptop_core::collector::normalize_disk_name;
///
/// assert_eq!(normalize_disk_name("/dev/sda1"), "sda1");
/// assert_eq!(normalize_disk_name("nvme0n1p1"), "nvme0n1p1");
/// assert_eq!(normalize_disk_name("/dev/mapper/vg0-lv0"), "vg0-lv0");
/// ```
pub fn normalize_disk_name(name: &str) -> String {
    name.rsplit('/').next().unwrap_or(name).to_string()
}

/// Compute disk I/O throughput in bytes/sec from sector counters.
///
/// Given current and previous cumulative sector counts from `/proc/diskstats`,
/// computes the delta, converts from 512-byte sectors to bytes, and divides
/// by the elapsed time to produce a true per-second rate.
///
/// Returns `(read_bytes_per_sec, write_bytes_per_sec)`.
///
/// # First-tick behaviour
///
/// When `prev` is `None` (first refresh), the function returns `(0, 0)` to
/// avoid an artificial spike from the full cumulative counter value.
///
/// # Examples
///
/// ```
/// use raptop_core::collector::compute_disk_io_rate;
///
/// // 1000 sectors read in 2 seconds → 256000 bytes/sec
/// let (r, w) = compute_disk_io_rate(2000, 500, Some((1000, 400)), 2.0);
/// assert_eq!(r, 256_000); // (2000−1000) × 512 / 2
/// assert_eq!(w, 25_600);  // (500−400) × 512 / 2
/// ```
pub fn compute_disk_io_rate(
    sectors_read: u64,
    sectors_written: u64,
    prev: Option<(u64, u64)>,
    elapsed_secs: f64,
) -> (u64, u64) {
    let (prev_read, prev_written) = match prev {
        // First tick: no previous data, return zero to avoid spike.
        None => return (0, 0),
        Some(p) => p,
    };

    let read_delta_bytes = sectors_read.saturating_sub(prev_read).saturating_mul(512);
    let write_delta_bytes = sectors_written
        .saturating_sub(prev_written)
        .saturating_mul(512);

    if elapsed_secs > 0.0 {
        (
            (read_delta_bytes as f64 / elapsed_secs) as u64,
            (write_delta_bytes as f64 / elapsed_secs) as u64,
        )
    } else {
        (read_delta_bytes, write_delta_bytes)
    }
}

/// One line of `/proc/diskstats`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DiskStat {
    /// Kernel name of the block device (`sda1`, `dm-0`).
    name: String,
    sectors_read: u64,
    sectors_written: u64,
}

/// Parse `/proc/diskstats` content into `(major, minor) → counters`.
fn parse_proc_diskstats(content: &str) -> HashMap<DevId, DiskStat> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 10 {
            continue;
        }
        let (Ok(major), Ok(minor)) = (fields[0].parse(), fields[1].parse()) else {
            continue;
        };
        map.insert(
            (major, minor),
            DiskStat {
                name: fields[2].to_string(),
                sectors_read: fields[5].parse().unwrap_or(0),
                sectors_written: fields[9].parse().unwrap_or(0),
            },
        );
    }
    map
}

/// One mount from `/proc/self/mountinfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MountEntry {
    /// Where it is mounted, escapes decoded.
    mount_point: String,
    /// The `st_dev` of files on it — anonymous (`0:NN`) for btrfs & co.
    device: DevId,
    /// File system type (`ext4`, `btrfs`).
    fs_type: String,
    /// What was mounted (`/dev/sda1`, `pool/data`, `overlay`), escapes decoded.
    source: String,
}

/// Parse `/proc/self/mountinfo`:
///
/// ```text
/// mount_id parent_id major:minor root mount_point options [optional…] - fs_type source super_options
/// ```
fn parse_mountinfo(content: &str) -> Vec<MountEntry> {
    content
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let fields: Vec<&str> = before.split_whitespace().collect();
            let mut after = after.split_whitespace();
            let (major, minor) = fields.get(2)?.split_once(':')?;
            Some(MountEntry {
                mount_point: unescape_octal(fields.get(4)?),
                device: (major.parse().ok()?, minor.parse().ok()?),
                fs_type: after.next()?.to_string(),
                source: unescape_octal(after.next().unwrap_or_default()),
            })
        })
        .collect()
}

/// Decode the `\ooo` octal escapes the kernel uses for blanks, tabs,
/// newlines and backslashes in mount table fields (`My\040Drive`).
fn unescape_octal(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escape = bytes
            .get(i + 1..i + 4)
            .filter(|digits| bytes[i] == b'\\' && digits.iter().all(|d| (b'0'..=b'7').contains(d)));
        match escape {
            Some(digits) => {
                let value = digits
                    .iter()
                    .fold(0u32, |acc, d| acc * 8 + u32::from(d - b'0'));
                out.push(u8::try_from(value).unwrap_or(b'?'));
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a mount is shown as a disk: real and network-free file systems,
/// not kernel pseudo file systems or what lives under `/sys`, `/proc` and
/// `/run`. Network file systems are left out because `statvfs` on a hard
/// NFS/CIFS mount whose server is gone blocks indefinitely.
fn is_listed(mount: &MountEntry) -> bool {
    let pseudo = matches!(
        mount.fs_type.as_str(),
        "rootfs"
            | "sysfs"
            | "proc"
            | "devtmpfs"
            | "cgroup"
            | "cgroup2"
            | "pstore"
            | "squashfs"
            | "rpc_pipefs"
            | "iso9660"
            | "devpts"
            | "hugetlbfs"
            | "mqueue"
            | "tmpfs"
            | "cifs"
            | "smb3"
            | "nfs"
            | "nfs4"
            | "fuse.sshfs"
    );
    let path = mount.mount_point.as_str();
    !(pseudo
        || path.starts_with("/sys")
        || path.starts_with("/proc")
        || (path.starts_with("/run") && !path.starts_with("/run/media"))
        || mount.source.starts_with("sunrpc"))
}

/// The block devices in `stats` that a mount's I/O shows up on.
///
/// Normally that is the mount's own device number. btrfs, bcachefs and
/// friends give their mounts an anonymous device (`0:NN`) that is not in
/// `/proc/diskstats`; then the device(s) named as the mount source are used
/// — found by device number (`rdev_of`, i.e. `stat`) or by kernel name. A
/// multi-device source (`/dev/sda:/dev/sdb`) contributes every device.
/// Sources that are no block device (ZFS datasets, `overlay`) give nothing.
fn io_devices(
    mount: &MountEntry,
    stats: &HashMap<DevId, DiskStat>,
    rdev_of: impl Fn(&str) -> Option<DevId>,
) -> Vec<DevId> {
    if stats.contains_key(&mount.device) {
        return vec![mount.device];
    }
    let mut devices = Vec::new();
    for source in mount.source.split(':').filter(|s| s.starts_with('/')) {
        let by_number = rdev_of(source).filter(|dev| stats.contains_key(dev));
        let by_name = || {
            let name = normalize_disk_name(source);
            stats
                .iter()
                .find(|(_, stat)| stat.name == name)
                .map(|(dev, _)| *dev)
        };
        if let Some(dev) = by_number.or_else(by_name) {
            if !devices.contains(&dev) {
                devices.push(dev);
            }
        }
    }
    devices
}

/// The device number of the device node at `path` (following links).
fn rdev_of(path: &str) -> Option<DevId> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.file_type().is_block_device() {
        return None;
    }
    let rdev = metadata.rdev();
    // The glibc encoding of dev_t, as in `major(3)` / `minor(3)`.
    let major = ((rdev >> 8) & 0xfff) | ((rdev >> 32) & !0xfff);
    let minor = (rdev & 0xff) | ((rdev >> 12) & !0xff);
    Some((u32::try_from(major).ok()?, u32::try_from(minor).ok()?))
}

/// Space and inode figures of one file system, from `statvfs`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct FsUsage {
    total_bytes: u64,
    available_bytes: u64,
    free_bytes: u64,
    inodes_total: u64,
    inodes_free: u64,
}

/// `statvfs(mount_point)`, or `None` if the call fails.
fn statvfs(mount_point: &str) -> Option<FsUsage> {
    let c_path = std::ffi::CString::new(mount_point.as_bytes()).ok()?;
    let mut buf = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c_path` is a valid NUL-terminated string and `buf` is large
    // enough for a `statvfs`; it is only read after the call succeeded.
    let stat = unsafe {
        if libc::statvfs(c_path.as_ptr(), buf.as_mut_ptr()) != 0 {
            return None;
        }
        buf.assume_init()
    };
    // Block counts are in units of the fragment size, not the block size.
    let fragment = stat.f_frsize as u64;
    Some(FsUsage {
        total_bytes: (stat.f_blocks as u64).saturating_mul(fragment),
        available_bytes: (stat.f_bavail as u64).saturating_mul(fragment),
        free_bytes: (stat.f_bfree as u64).saturating_mul(fragment),
        inodes_total: stat.f_files as u64,
        inodes_free: stat.f_ffree as u64,
    })
}

/// What kind of drive the block device at `source` is, and whether it is
/// removable. Reads sysfs; the answer never changes, so it is cached.
fn device_info(source: &str) -> (DiskKind, bool) {
    let Some(name) = std::fs::canonicalize(source)
        .ok()
        .filter(|path| path.starts_with("/dev"))
        .and_then(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()))
    else {
        return (DiskKind::Unknown, false);
    };
    let class = Path::new("/sys/class/block");
    // A partition's queue settings live with its parent disk.
    let disk = if class.join(&name).join("partition").exists() {
        std::fs::canonicalize(class.join(&name))
            .ok()
            .and_then(|path| {
                path.parent()
                    .and_then(|parent| parent.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| name.clone())
    } else {
        name.clone()
    };
    let read = |file: &str| {
        std::fs::read_to_string(class.join(&disk).join(file))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let kind = match read("queue/rotational").as_str() {
        "0" => DiskKind::Ssd,
        "1" => DiskKind::Hdd,
        _ => DiskKind::Unknown,
    };
    (kind, read("removable") == "1" || is_usb_device(&disk))
}

/// Whether `/dev/disk/by-id` lists block device `disk` as a USB device —
/// USB hard disks do not set the `removable` flag.
fn is_usb_device(disk: &str) -> bool {
    let Ok(entries) = std::fs::read_dir("/dev/disk/by-id") else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.file_name().to_string_lossy().starts_with("usb-")
            && std::fs::canonicalize(entry.path())
                .is_ok_and(|target| target.file_name().is_some_and(|n| n == disk))
    })
}

/// Keeps what disk collection needs across refreshes.
#[derive(Debug, Default)]
pub(super) struct DiskTracker {
    /// Sector counters of every block device at the previous refresh.
    prev_io: HashMap<DevId, (u64, u64)>,
    /// Drive kind and removability by mount source.
    device_info: HashMap<String, (DiskKind, bool)>,
}

impl DiskTracker {
    /// The mounted file systems with their usage and the I/O rate over the
    /// last `elapsed_secs`.
    pub(super) fn collect(&mut self, elapsed_secs: f64) -> Vec<DiskSnapshot> {
        let stats =
            parse_proc_diskstats(&std::fs::read_to_string("/proc/diskstats").unwrap_or_default());
        let mounts =
            parse_mountinfo(&std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default());

        let snapshots: Vec<DiskSnapshot> = mounts
            .iter()
            .filter(|mount| is_listed(mount))
            .map(|mount| {
                let usage = statvfs(&mount.mount_point).unwrap_or_default();
                let (kind, is_removable) = *self
                    .device_info
                    .entry(mount.source.clone())
                    .or_insert_with(|| device_info(&mount.source));

                let (mut read_bytes_per_sec, mut write_bytes_per_sec) = (0u64, 0u64);
                for dev in io_devices(mount, &stats, rdev_of) {
                    let Some(stat) = stats.get(&dev) else {
                        continue;
                    };
                    let (read, written) = compute_disk_io_rate(
                        stat.sectors_read,
                        stat.sectors_written,
                        self.prev_io.get(&dev).copied(),
                        elapsed_secs,
                    );
                    read_bytes_per_sec = read_bytes_per_sec.saturating_add(read);
                    write_bytes_per_sec = write_bytes_per_sec.saturating_add(written);
                }

                DiskSnapshot {
                    name: sanitize_string(mount.source.clone()),
                    mount_point: sanitize_string(mount.mount_point.clone()),
                    extra_mounts: Vec::new(),
                    fs_type: sanitize_display(&mount.fs_type).into_owned(),
                    kind,
                    is_removable,
                    total_bytes: usage.total_bytes,
                    available_bytes: usage.available_bytes,
                    free_bytes: usage.free_bytes,
                    read_bytes_per_sec,
                    write_bytes_per_sec,
                    inodes_total: usage.inodes_total,
                    inodes_free: usage.inodes_free,
                }
            })
            .collect();

        // Replace rather than update, so devices that went away are dropped.
        self.prev_io = stats
            .into_iter()
            .map(|(dev, stat)| (dev, (stat.sectors_read, stat.sectors_written)))
            .collect();
        let sources: std::collections::HashSet<&str> =
            mounts.iter().map(|mount| mount.source.as_str()).collect();
        self.device_info
            .retain(|source, _| sources.contains(source.as_str()));

        merge_duplicate_devices(snapshots)
    }
}

/// Collapse repeated entries for one device into a single row.
///
/// A bind mount, a btrfs subvolume or a `/nix/store` mount makes the kernel
/// report the same filesystem several times, with identical size and usage. As
/// separate rows they read as separate disks and push real devices out of the
/// panel, so they are merged: the shortest mount path wins as the primary one
/// (`/` rather than `/var/lib/systemd/coredump`) and the rest are recorded in
/// `extra_mounts`.
///
/// Devices are matched by name and size — two distinct disks that happen to
/// share a name would have to share their capacity too, which real devices
/// do not. Pseudo filesystems reporting no size at all (`envfs`, `tmpfs`
/// helpers) are left alone, since they legitimately appear many times.
fn merge_duplicate_devices(disks: Vec<DiskSnapshot>) -> Vec<DiskSnapshot> {
    let mut merged: Vec<DiskSnapshot> = Vec::with_capacity(disks.len());

    for disk in disks {
        let duplicate = if disk.total_bytes > 0 {
            merged.iter_mut().find(|existing| {
                existing.name == disk.name && existing.total_bytes == disk.total_bytes
            })
        } else {
            None
        };

        match duplicate {
            Some(existing) => {
                // Keep the shallowest mount point as the one worth showing.
                if disk.mount_point.matches('/').count() < existing.mount_point.matches('/').count()
                {
                    let demoted = std::mem::replace(&mut existing.mount_point, disk.mount_point);
                    existing.extra_mounts.push(demoted);
                } else {
                    existing.extra_mounts.push(disk.mount_point);
                }
                existing.extra_mounts.sort();
            }
            None => merged.push(disk),
        }
    }

    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    // ─── Disk I/O rate regression tests ──────────────────────────────
    //
    // These tests cover bugs that caused read/write columns to always
    // show "0 B" or garbage:
    //   1. Missing time division: deltas were raw bytes-since-last-tick,
    //      not bytes/sec.
    //   2. First-tick spike: without special-casing the first tick (no
    //      previous data), the full cumulative counter leaked through.
    //   3. Overflow: a huge sector delta times 512 overflowed.

    #[test]
    fn test_normalize_disk_name_strips_dev_prefix() {
        assert_eq!(normalize_disk_name("/dev/sda1"), "sda1");
        assert_eq!(normalize_disk_name("/dev/nvme0n1p1"), "nvme0n1p1");
        assert_eq!(normalize_disk_name("/dev/mapper/vg0-root"), "vg0-root");
    }

    #[test]
    fn test_normalize_disk_name_bare_name_unchanged() {
        assert_eq!(normalize_disk_name("sda1"), "sda1");
        assert_eq!(normalize_disk_name("dm-0"), "dm-0");
        assert_eq!(normalize_disk_name(""), "");
    }

    #[test]
    fn test_compute_disk_io_rate_basic_delta() {
        // 1000 sector delta over 1 second → 512000 bytes/sec
        let (r, w) = compute_disk_io_rate(2000, 500, Some((1000, 200)), 1.0);
        assert_eq!(r, 512_000);
        assert_eq!(w, 153_600);
    }

    #[test]
    fn test_compute_disk_io_rate_divides_by_elapsed_time() {
        let (r, w) = compute_disk_io_rate(2000, 500, Some((1000, 200)), 2.0);
        assert_eq!(r, 256_000);
        assert_eq!(w, 76_800);
    }

    #[test]
    fn test_compute_disk_io_rate_first_tick_returns_zero() {
        assert_eq!(compute_disk_io_rate(999_999, 888_888, None, 1.0), (0, 0));
    }

    #[test]
    fn test_compute_disk_io_rate_zero_elapsed_returns_raw_delta() {
        let (r, w) = compute_disk_io_rate(200, 100, Some((100, 50)), 0.0);
        assert_eq!(r, 51_200);
        assert_eq!(w, 25_600);
    }

    #[test]
    fn test_compute_disk_io_rate_counter_wrap_saturates() {
        assert_eq!(compute_disk_io_rate(50, 30, Some((100, 80)), 1.0), (0, 0));
    }

    #[test]
    fn test_compute_disk_io_rate_no_activity() {
        assert_eq!(
            compute_disk_io_rate(1000, 500, Some((1000, 500)), 1.0),
            (0, 0)
        );
    }

    #[test]
    fn test_compute_disk_io_rate_huge_delta_does_not_overflow() {
        let (r, _) = compute_disk_io_rate(u64::MAX, 0, Some((0, 0)), 1.0);
        assert_eq!(r, u64::MAX);
    }

    const DISKSTATS: &str = "\
   8       0 sda 1000 0 2000 100 500 0 3000 200 0 300 300 0 0 0 0 0 0
   8       1 sda1 800 0 1600 80 400 0 2400 160 0 240 240 0 0 0 0 0 0
 259       2 nvme0n1p2 10 0 20 1 5 0 30 2 0 3 3 0 0 0 0 0 0
";

    #[test]
    fn test_parse_proc_diskstats_basic() {
        let map = parse_proc_diskstats(DISKSTATS);
        assert_eq!(map[&(8, 0)].sectors_read, 2000);
        assert_eq!(map[&(8, 0)].sectors_written, 3000);
        assert_eq!(map[&(8, 1)].name, "sda1");
        assert!(parse_proc_diskstats("").is_empty());
        assert!(parse_proc_diskstats("   8       0 sda 1 2 3\n").is_empty());
    }

    #[test]
    fn test_parse_mountinfo_basic() {
        let mounts = parse_mountinfo(
            "22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n\
             30 22 0:28 / /sys rw,nosuid - sysfs sysfs rw\n",
        );
        assert_eq!(
            mounts[0],
            MountEntry {
                mount_point: "/".to_string(),
                device: (8, 1),
                fs_type: "ext4".to_string(),
                source: "/dev/sda1".to_string(),
            }
        );
        assert_eq!(mounts[1].device, (0, 28));
        assert!(parse_mountinfo("").is_empty());
    }

    #[test]
    fn test_parse_mountinfo_decodes_escaped_mount_points() {
        let mounts =
            parse_mountinfo("40 22 8:17 / /mnt/My\\040Drive rw,relatime - ext4 /dev/sdb1 rw\n");
        assert_eq!(mounts[0].mount_point, "/mnt/My Drive");
        assert_eq!(unescape_octal(r"a\011b\134c\012"), "a\tb\\c\n");
        // Not an escape: left alone.
        assert_eq!(unescape_octal(r"a\09"), r"a\09");
    }

    fn mount(device: DevId, fs_type: &str, source: &str) -> MountEntry {
        MountEntry {
            mount_point: "/data".to_string(),
            device,
            fs_type: fs_type.to_string(),
            source: source.to_string(),
        }
    }

    #[test]
    fn test_io_devices_uses_the_mounts_own_device() {
        let stats = parse_proc_diskstats(DISKSTATS);
        let devices = io_devices(&mount((8, 1), "ext4", "/dev/sda1"), &stats, |_| None);
        assert_eq!(devices, vec![(8, 1)]);
    }

    #[test]
    fn test_io_devices_of_btrfs_go_by_the_mount_source() {
        // btrfs mounts carry an anonymous 0:NN device that diskstats lacks.
        let stats = parse_proc_diskstats(DISKSTATS);
        let btrfs = mount((0, 45), "btrfs", "/dev/nvme0n1p2");
        assert_eq!(
            io_devices(&btrfs, &stats, |path| (path == "/dev/nvme0n1p2")
                .then_some((259, 2))),
            vec![(259, 2)]
        );
        // Without a device node to stat, the kernel name still matches.
        assert_eq!(io_devices(&btrfs, &stats, |_| None), vec![(259, 2)]);
    }

    #[test]
    fn test_io_devices_of_a_multi_device_bcachefs_sum_all_members() {
        let stats = parse_proc_diskstats(DISKSTATS);
        let bcachefs = mount((0, 50), "bcachefs", "/dev/sda1:/dev/nvme0n1p2");
        assert_eq!(
            io_devices(&bcachefs, &stats, |_| None),
            vec![(8, 1), (259, 2)]
        );
    }

    #[test]
    fn test_io_devices_of_datasets_and_overlays_are_none() {
        let stats = parse_proc_diskstats(DISKSTATS);
        assert!(io_devices(&mount((0, 60), "zfs", "pool/data"), &stats, |_| None).is_empty());
        assert!(io_devices(&mount((0, 61), "overlay", "overlay"), &stats, |_| None).is_empty());
    }

    #[test]
    fn test_is_listed_skips_pseudo_and_network_file_systems() {
        let at = |mount_point: &str, fs_type: &str| MountEntry {
            mount_point: mount_point.to_string(),
            device: (0, 1),
            fs_type: fs_type.to_string(),
            source: "x".to_string(),
        };
        assert!(is_listed(&at("/", "ext4")));
        assert!(is_listed(&at("/run/media/usb", "vfat")));
        assert!(!is_listed(&at("/sys/fs/cgroup", "cgroup2")));
        assert!(!is_listed(&at("/run/user/1000", "tmpfs")));
        assert!(!is_listed(&at("/mnt/nas", "nfs4")));
    }

    #[test]
    fn test_statvfs_of_the_root_is_consistent() {
        let usage = statvfs("/").expect("statvfs /");
        assert!(usage.free_bytes >= usage.available_bytes);
        assert!(usage.total_bytes >= usage.free_bytes);
    }

    fn disk(name: &str, mount: &str, total: u64) -> DiskSnapshot {
        DiskSnapshot {
            name: name.to_string(),
            mount_point: mount.to_string(),
            total_bytes: total,
            available_bytes: total / 2,
            ..Default::default()
        }
    }

    #[test]
    fn test_merge_duplicate_devices_keeps_the_shallowest_mount() {
        let merged = merge_duplicate_devices(vec![
            disk("/dev/mapper/data", "/nix/store", 228),
            disk("/dev/mapper/data", "/", 228),
            disk("/dev/mapper/data", "/var/lib/systemd/coredump", 228),
        ]);

        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].mount_point, "/");
        assert_eq!(
            merged[0].extra_mounts,
            vec!["/nix/store", "/var/lib/systemd/coredump"]
        );
    }

    #[test]
    fn test_merge_duplicate_devices_leaves_distinct_devices_alone() {
        let merged = merge_duplicate_devices(vec![
            disk("/dev/nvme0n1p1", "/efi", 511),
            disk("/dev/mapper/data-home", "/home", 665),
        ]);
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().all(|d| d.extra_mounts.is_empty()));
    }

    #[test]
    fn test_merge_duplicate_devices_keeps_same_name_different_size_apart() {
        // Same name but different capacity means these are not one device.
        let merged = merge_duplicate_devices(vec![
            disk("overlay", "/var/lib/docker/a", 100),
            disk("overlay", "/var/lib/docker/b", 200),
        ]);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn test_merge_duplicate_devices_leaves_sizeless_pseudo_filesystems_alone() {
        // envfs and friends report no capacity and legitimately mount twice.
        let merged =
            merge_duplicate_devices(vec![disk("envfs", "/usr/bin", 0), disk("envfs", "/bin", 0)]);
        assert_eq!(merged.len(), 2);
    }
}
