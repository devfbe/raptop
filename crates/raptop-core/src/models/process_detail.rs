//! # 🔍 Process Detail Models
//!
//! Deep-dive data structures for a single process, gathered from
//! `/proc/<pid>/` pseudo-files. Includes cgroups, namespaces,
//! aggregated memory maps (from `smaps_rollup`), open file descriptor
//! counts, OOM scores, I/O statistics, and more.
//!
//! These structures are intentionally separate from [`ProcessSnapshot`](super::ProcessSnapshot)
//! because collecting them is expensive (multiple `/proc` reads) and
//! only needed when the user drills into a specific process.

use serde::{Deserialize, Serialize};

/// 🔍 Full detail view for a single process.
///
/// Populated by [`SystemCollector::collect_process_detail`](crate::collector::SystemCollector::collect_process_detail) from various
/// `/proc/<pid>/*` files. Text fields that require elevated privileges
/// are set to `"(not visible without root)"`; ones that could not be read
/// for another reason (the process exited, a kernel thread has no `exe`)
/// to `"(not available)"`.
///
/// # Examples
///
/// ```
/// use raptop_core::models::ProcessDetail;
///
/// let detail = ProcessDetail::default();
/// assert_eq!(detail.pid, 0);
/// assert!(detail.cgroups.is_empty());
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProcessDetail {
    /// Process ID.
    pub pid: u32,

    /// Full command line (args separated by spaces).
    /// Sourced from `/proc/PID/cmdline` (null-byte separated).
    pub cmdline: String,

    /// Resolved executable path (`readlink /proc/PID/exe`).
    pub exe: String,

    /// Current working directory (`readlink /proc/PID/cwd`).
    pub cwd: String,

    /// Root directory (`readlink /proc/PID/root`).
    pub root: String,

    /// Environment variables (`/proc/PID/environ`, null-byte separated).
    pub environ: Vec<String>,

    // ─── Identity ────────────────────────────────────────────────
    /// Real UID (first field from `/proc/PID/status` `Uid:` line).
    pub uid: String,

    /// Real GID (first field from `/proc/PID/status` `Gid:` line).
    pub gid: String,

    // ─── Threading / scheduling ──────────────────────────────────
    /// Number of threads (`/proc/PID/status` `Threads:` field).
    pub threads: u32,

    /// Voluntary context switches (`/proc/PID/status`).
    pub voluntary_ctxt_switches: u64,

    /// Non-voluntary context switches (`/proc/PID/status`).
    pub nonvoluntary_ctxt_switches: u64,

    // ─── Cgroups & namespaces ────────────────────────────────────
    /// Cgroup memberships parsed from `/proc/PID/cgroup`.
    pub cgroups: Vec<CgroupEntry>,

    /// Namespace inodes from `/proc/PID/ns/*` symlinks.
    pub namespaces: Vec<NamespaceEntry>,

    // ─── Memory maps (aggregated) ────────────────────────────────
    /// Aggregated memory map fields from `/proc/PID/smaps_rollup`.
    /// Includes Rss, Pss, Shared_Clean/Dirty, Private_Clean/Dirty,
    /// Referenced, Anonymous, Swap, SwapPss, and Locked.
    pub memory_maps: Vec<MemoryMapEntry>,

    // ─── File descriptors ────────────────────────────────────────
    /// Number of currently open file descriptors (`/proc/PID/fd/` count).
    pub open_fds: u32,

    /// File descriptor limit from `/proc/PID/limits`.
    pub fd_limit: u64,

    // ─── OOM ─────────────────────────────────────────────────────
    /// OOM score (`/proc/PID/oom_score`). Higher = more likely to be killed.
    pub oom_score: i32,

    /// OOM score adjustment (`/proc/PID/oom_score_adj`).
    pub oom_score_adj: i32,

    // ─── I/O statistics ──────────────────────────────────────────
    /// Total bytes read (from `/proc/PID/io` `read_bytes:`).
    pub io_read_bytes: u64,

    /// Total bytes written (from `/proc/PID/io` `write_bytes:`).
    pub io_write_bytes: u64,

    /// Total read system calls (from `/proc/PID/io` `syscr:`).
    pub io_read_syscalls: u64,

    /// Total write system calls (from `/proc/PID/io` `syscw:`).
    pub io_write_syscalls: u64,

    // ─── Misc ────────────────────────────────────────────────────
    /// Login UID from `/proc/PID/loginuid`.
    pub loginuid: String,

    /// Cpuset from `/proc/PID/cpuset`.
    pub cpuset: String,

    // ─── Memory regions (from /proc/PID/maps) ────────────────────
    /// Aggregated virtual memory regions parsed from `/proc/PID/maps`.
    /// Groups mappings by type (heap, stack, shared libraries, anonymous,
    /// vdso, etc.) with total virtual size per category.
    pub memory_regions: Vec<MemoryRegion>,

    /// Shared libraries loaded by this process, extracted from
    /// `/proc/PID/maps`. Each entry includes the library path and
    /// its total virtual mapping size (sum of all segments).
    pub shared_libraries: Vec<SharedLibrary>,
}

/// 📦 A single cgroup membership entry.
///
/// Parsed from `/proc/PID/cgroup`, where each line has the format:
/// `hierarchy_id:controllers:path`.
///
/// # Examples
///
/// ```
/// use raptop_core::models::CgroupEntry;
///
/// let entry = CgroupEntry {
///     hierarchy_id: 0,
///     controllers: String::new(),
///     path: "/user.slice/user-1000.slice".to_string(),
/// };
/// assert_eq!(entry.hierarchy_id, 0);
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CgroupEntry {
    /// Cgroup hierarchy ID (0 for cgroup v2 unified hierarchy).
    pub hierarchy_id: u32,

    /// Controller names (comma-separated, empty string for cgroup v2).
    pub controllers: String,

    /// Cgroup path within the hierarchy.
    pub path: String,
}

/// 🏷️ A single namespace entry.
///
/// Read from `/proc/PID/ns/<type>` symlinks, which point to targets
/// like `mnt:[4026531840]`.
///
/// # Examples
///
/// ```
/// use raptop_core::models::NamespaceEntry;
///
/// let ns = NamespaceEntry {
///     ns_type: "pid".to_string(),
///     inode: 4026531836,
///     value: "pid:[4026531836]".to_string(),
/// };
/// assert_eq!(ns.ns_type, "pid");
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NamespaceEntry {
    /// Namespace type (e.g., "pid", "net", "mnt", "user", "uts", "ipc", "cgroup").
    pub ns_type: String,

    /// Inode number of this namespace instance. Processes sharing the
    /// same inode are in the same namespace.
    pub inode: u64,

    /// Raw symlink target (e.g., `"mnt:[4026531840]"`).
    pub value: String,
}

/// 🗺️ A single aggregated memory map entry.
///
/// Parsed from `/proc/PID/smaps_rollup`, which provides summary memory
/// statistics across all mappings. Values are converted from kB to bytes.
///
/// # Examples
///
/// ```
/// use raptop_core::models::MemoryMapEntry;
///
/// let entry = MemoryMapEntry {
///     key: "Rss".to_string(),
///     value_bytes: 1024 * 1024 * 50, // 50 MiB
///     description: "Resident Set Size (physical RAM)".to_string(),
/// };
/// assert_eq!(entry.key, "Rss");
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemoryMapEntry {
    /// Field name (e.g., "Rss", "Pss", "Shared_Clean", "Anonymous").
    pub key: String,

    /// Value in bytes (converted from the kB values in smaps_rollup).
    pub value_bytes: u64,

    /// Human-readable description of what this field measures.
    pub description: String,
}

/// 🗺️ An aggregated virtual memory region from `/proc/PID/maps`.
///
/// Mappings are grouped by type (heap, stack, shared libraries, anonymous,
/// vdso/vvar, or the binary itself). Each region reports the total virtual
/// address space consumed and the number of individual VMA entries that
/// contributed to it.
///
/// # Examples
///
/// ```
/// use raptop_core::models::MemoryRegion;
///
/// let region = MemoryRegion {
///     region_type: "Heap".to_string(),
///     size_bytes: 4 * 1024 * 1024,
///     count: 1,
/// };
/// assert_eq!(region.region_type, "Heap");
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemoryRegion {
    /// Human-readable region type label (e.g., "Heap", "Stack",
    /// "Shared Libraries", "Anonymous", "\[vdso\]").
    pub region_type: String,

    /// Total virtual mapping size in bytes (sum of `end - start` for all
    /// VMAs in this category).
    pub size_bytes: u64,

    /// Number of VMA entries that contributed to this region.
    pub count: u32,
}

/// 📚 A shared library loaded by the process.
///
/// Extracted from `/proc/PID/maps` by collecting all file-backed mappings
/// that end in `.so` (or contain `.so.`). Multiple VMA segments for the
/// same library (e.g., `.text`, `.rodata`, `.data`) are merged.
///
/// # Examples
///
/// ```
/// use raptop_core::models::SharedLibrary;
///
/// let lib = SharedLibrary {
///     path: "/usr/lib/libc.so.6".to_string(),
///     size_bytes: 2 * 1024 * 1024,
///     segments: 4,
/// };
/// assert_eq!(lib.segments, 4);
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SharedLibrary {
    /// Full path of the shared library on disk.
    pub path: String,

    /// Total virtual mapping size across all segments in bytes.
    pub size_bytes: u64,

    /// Number of VMA segments (typically text, rodata, data, bss).
    pub segments: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_process_detail_default() {
        let detail = ProcessDetail::default();
        assert_eq!(detail.pid, 0);
        assert!(detail.cmdline.is_empty());
        assert!(detail.cgroups.is_empty());
        assert!(detail.namespaces.is_empty());
        assert!(detail.memory_maps.is_empty());
        assert!(detail.memory_regions.is_empty());
        assert!(detail.shared_libraries.is_empty());
        assert_eq!(detail.open_fds, 0);
        assert_eq!(detail.oom_score, 0);
    }

    #[test]
    fn test_cgroup_entry_default() {
        let entry = CgroupEntry::default();
        assert_eq!(entry.hierarchy_id, 0);
        assert!(entry.controllers.is_empty());
        assert!(entry.path.is_empty());
    }

    #[test]
    fn test_namespace_entry_default() {
        let ns = NamespaceEntry::default();
        assert!(ns.ns_type.is_empty());
        assert_eq!(ns.inode, 0);
        assert!(ns.value.is_empty());
    }

    #[test]
    fn test_memory_map_entry_default() {
        let entry = MemoryMapEntry::default();
        assert!(entry.key.is_empty());
        assert_eq!(entry.value_bytes, 0);
        assert!(entry.description.is_empty());
    }

    #[test]
    fn test_process_detail_serialization() {
        let detail = ProcessDetail {
            pid: 1234,
            cmdline: "/usr/bin/test --flag".to_string(),
            exe: "/usr/bin/test".to_string(),
            cwd: "/home/user".to_string(),
            root: "/".to_string(),
            environ: vec!["PATH=/usr/bin".to_string(), "HOME=/home/user".to_string()],
            uid: "1000".to_string(),
            gid: "1000".to_string(),
            threads: 4,
            voluntary_ctxt_switches: 1500,
            nonvoluntary_ctxt_switches: 200,
            cgroups: vec![CgroupEntry {
                hierarchy_id: 0,
                controllers: String::new(),
                path: "/user.slice".to_string(),
            }],
            namespaces: vec![NamespaceEntry {
                ns_type: "pid".to_string(),
                inode: 4026531836,
                value: "pid:[4026531836]".to_string(),
            }],
            memory_maps: vec![MemoryMapEntry {
                key: "Rss".to_string(),
                value_bytes: 50 * 1024 * 1024,
                description: "Resident Set Size".to_string(),
            }],
            open_fds: 42,
            fd_limit: 1024,
            oom_score: 100,
            oom_score_adj: 0,
            io_read_bytes: 1_000_000,
            io_write_bytes: 500_000,
            io_read_syscalls: 300,
            io_write_syscalls: 150,
            loginuid: "1000".to_string(),
            cpuset: "/".to_string(),
            memory_regions: vec![MemoryRegion {
                region_type: "Heap".to_string(),
                size_bytes: 4 * 1024 * 1024,
                count: 1,
            }],
            shared_libraries: vec![SharedLibrary {
                path: "/usr/lib/libc.so.6".to_string(),
                size_bytes: 2 * 1024 * 1024,
                segments: 4,
            }],
        };

        let json = serde_json::to_string(&detail).expect("should serialize");
        assert!(json.contains("1234"));
        assert!(json.contains("test --flag"));
        assert!(json.contains("user.slice"));
        assert!(json.contains("4026531836"));
        assert!(json.contains("Rss"));
        assert!(json.contains("Heap"));
        assert!(json.contains("libc.so.6"));

        // Roundtrip
        let deserialized: ProcessDetail = serde_json::from_str(&json).expect("should deserialize");
        assert_eq!(deserialized.pid, 1234);
        assert_eq!(deserialized.threads, 4);
        assert_eq!(deserialized.cgroups.len(), 1);
        assert_eq!(deserialized.namespaces.len(), 1);
        assert_eq!(deserialized.memory_regions.len(), 1);
        assert_eq!(deserialized.shared_libraries.len(), 1);
    }

    #[test]
    fn test_cgroup_entry_serialization_roundtrip() {
        let entry = CgroupEntry {
            hierarchy_id: 1,
            controllers: "cpu,cpuacct".to_string(),
            path: "/docker/abc123".to_string(),
        };
        let json = serde_json::to_string(&entry).unwrap();
        let back: CgroupEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(back.hierarchy_id, 1);
        assert_eq!(back.controllers, "cpu,cpuacct");
        assert_eq!(back.path, "/docker/abc123");
    }

    #[test]
    fn test_memory_region_default() {
        let region = MemoryRegion::default();
        assert!(region.region_type.is_empty());
        assert_eq!(region.size_bytes, 0);
        assert_eq!(region.count, 0);
    }

    #[test]
    fn test_memory_region_serialization_roundtrip() {
        let region = MemoryRegion {
            region_type: "Heap".to_string(),
            size_bytes: 4 * 1024 * 1024,
            count: 1,
        };
        let json = serde_json::to_string(&region).unwrap();
        let back: MemoryRegion = serde_json::from_str(&json).unwrap();
        assert_eq!(back.region_type, "Heap");
        assert_eq!(back.size_bytes, 4 * 1024 * 1024);
        assert_eq!(back.count, 1);
    }

    #[test]
    fn test_shared_library_default() {
        let lib = SharedLibrary::default();
        assert!(lib.path.is_empty());
        assert_eq!(lib.size_bytes, 0);
        assert_eq!(lib.segments, 0);
    }

    #[test]
    fn test_shared_library_serialization_roundtrip() {
        let lib = SharedLibrary {
            path: "/usr/lib/libc.so.6".to_string(),
            size_bytes: 2 * 1024 * 1024,
            segments: 4,
        };
        let json = serde_json::to_string(&lib).unwrap();
        let back: SharedLibrary = serde_json::from_str(&json).unwrap();
        assert_eq!(back.path, "/usr/lib/libc.so.6");
        assert_eq!(back.size_bytes, 2 * 1024 * 1024);
        assert_eq!(back.segments, 4);
    }
}
