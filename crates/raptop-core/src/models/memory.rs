//! # 🧮 Memory Models
//!
//! Data structures for RAM and swap usage metrics.
//!
//! The snapshot includes both high-level sysinfo data **and** detailed
//! breakdown fields (`cached`, `buffers`, `shared`) parsed directly from
//! `/proc/meminfo`.  These extra fields enable the TUI to render
//! multi-segment memory bars (used | cached | buffers | free) like htop.

use serde::{Deserialize, Serialize};

/// 🧮 Memory and swap usage snapshot.
///
/// All values are in **bytes**. Formatting into human-readable units
/// (KiB, MiB, GiB) is the frontend's responsibility.
///
/// The `cached_bytes`, `buffers_bytes`, and `shared_bytes` fields are
/// sourced from `/proc/meminfo` rather than `sysinfo`, because `sysinfo`
/// does not expose them individually.
///
/// # Examples
///
/// ```
/// use raptop_core::models::MemorySnapshot;
///
/// let mem = MemorySnapshot::default();
/// assert_eq!(mem.total_bytes, 0);
/// assert_eq!(mem.used_percent(), 0.0);
/// ```
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct MemorySnapshot {
    // — RAM —
    /// Total physical memory in bytes.
    pub total_bytes: u64,
    /// Used memory in bytes.
    pub used_bytes: u64,
    /// Available memory in bytes (accounts for caches/buffers).
    pub available_bytes: u64,

    // — Detailed breakdown (from /proc/meminfo) —
    /// Free memory in bytes (`MemFree` from `/proc/meminfo`).
    ///
    /// Unlike `available_bytes` (which estimates reclaimable cache/buffers),
    /// this is the raw "unallocated" memory the kernel reports.  Needed for
    /// the htop-style breakdown: `used = total - free - cached - buffers`.
    pub free_bytes: u64,
    /// Page-cache memory in bytes (`Cached` from `/proc/meminfo`).
    pub cached_bytes: u64,
    /// Kernel buffer memory in bytes (`Buffers` from `/proc/meminfo`).
    pub buffers_bytes: u64,
    /// Shared memory (tmpfs / shmem) in bytes (`Shmem` from `/proc/meminfo`).
    pub shared_bytes: u64,

    // — Swap (non-zram only) —
    /// Total swap space in bytes (excluding zram devices).
    pub swap_total_bytes: u64,
    /// Used swap space in bytes (excluding zram devices).
    pub swap_used_bytes: u64,

    // — Zram —
    /// Total zram swap space in bytes.
    pub zram_total_bytes: u64,
    /// Used zram swap space in bytes.
    pub zram_used_bytes: u64,
    /// Actual physical RAM consumed by zram (from `/sys/block/zram*/mm_stat`).
    ///
    /// This is the `mem_used_total` field and represents the real memory
    /// footprint of compressed pages, including allocator overhead.
    pub zram_mem_bytes: u64,
}

impl MemorySnapshot {
    /// Returns RAM usage as a percentage (0.0 — 100.0).
    ///
    /// Returns 0.0 if total memory is zero (avoids division by zero).
    pub fn used_percent(&self) -> f32 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.used_bytes as f64 / self.total_bytes as f64 * 100.0) as f32
    }

    /// Returns swap usage as a percentage (0.0 — 100.0).
    ///
    /// Returns 0.0 if total swap is zero.
    pub fn swap_used_percent(&self) -> f32 {
        if self.swap_total_bytes == 0 {
            return 0.0;
        }
        (self.swap_used_bytes as f64 / self.swap_total_bytes as f64 * 100.0) as f32
    }

    /// Returns free memory in bytes (from `/proc/meminfo` `MemFree`).
    ///
    /// This is the raw kernel-reported free memory, **not** the same as
    /// `available_bytes` (which accounts for reclaimable caches).
    pub fn free_bytes(&self) -> u64 {
        self.free_bytes
    }

    /// Returns free swap in bytes (non-zram).
    pub fn swap_free_bytes(&self) -> u64 {
        self.swap_total_bytes.saturating_sub(self.swap_used_bytes)
    }

    /// Returns zram usage as a percentage (0.0 — 100.0).
    ///
    /// Returns 0.0 if total zram is zero.
    pub fn zram_used_percent(&self) -> f32 {
        if self.zram_total_bytes == 0 {
            return 0.0;
        }
        (self.zram_used_bytes as f64 / self.zram_total_bytes as f64 * 100.0) as f32
    }

    /// Returns free zram swap in bytes.
    pub fn zram_free_bytes(&self) -> u64 {
        self.zram_total_bytes.saturating_sub(self.zram_used_bytes)
    }

    /// Returns the physical RAM consumed by zram as a percentage of total RAM (0.0 — 100.0).
    ///
    /// Returns 0.0 if total memory is zero.
    pub fn zram_mem_percent(&self) -> f32 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.zram_mem_bytes as f64 / self.total_bytes as f64 * 100.0) as f32
    }

    /// Returns cached memory as a percentage of total (0.0 — 100.0).
    pub fn cached_percent(&self) -> f32 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.cached_bytes as f64 / self.total_bytes as f64 * 100.0) as f32
    }

    /// Returns buffer memory as a percentage of total (0.0 — 100.0).
    pub fn buffers_percent(&self) -> f32 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.buffers_bytes as f64 / self.total_bytes as f64 * 100.0) as f32
    }

    /// Returns shared memory as a percentage of total (0.0 — 100.0).
    pub fn shared_percent(&self) -> f32 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.shared_bytes as f64 / self.total_bytes as f64 * 100.0) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_memory_default() {
        let mem = MemorySnapshot::default();
        assert_eq!(mem.total_bytes, 0);
        assert_eq!(mem.used_percent(), 0.0);
        assert_eq!(mem.swap_used_percent(), 0.0);
    }

    #[test]
    fn test_memory_percentage_calculation() {
        let mem = MemorySnapshot {
            total_bytes: 16_000_000_000,
            used_bytes: 8_000_000_000,
            available_bytes: 8_000_000_000,
            free_bytes: 4_000_000_000,
            cached_bytes: 0,
            buffers_bytes: 0,
            shared_bytes: 0,
            swap_total_bytes: 4_000_000_000,
            swap_used_bytes: 1_000_000_000,
            zram_total_bytes: 0,
            zram_used_bytes: 0,
            zram_mem_bytes: 0,
        };
        assert!((mem.used_percent() - 50.0).abs() < 0.1);
        assert!((mem.swap_used_percent() - 25.0).abs() < 0.1);
    }

    #[test]
    fn test_memory_free_bytes() {
        let mem = MemorySnapshot {
            total_bytes: 1000,
            used_bytes: 600,
            available_bytes: 400,
            free_bytes: 200,
            cached_bytes: 100,
            buffers_bytes: 100,
            shared_bytes: 0,
            swap_total_bytes: 500,
            swap_used_bytes: 200,
            zram_total_bytes: 0,
            zram_used_bytes: 0,
            zram_mem_bytes: 0,
        };
        assert_eq!(mem.free_bytes(), 200);
        assert_eq!(mem.swap_free_bytes(), 300);
    }

    #[test]
    fn test_memory_zero_total_no_panic() {
        let mem = MemorySnapshot {
            total_bytes: 0,
            used_bytes: 0,
            available_bytes: 0,
            free_bytes: 0,
            cached_bytes: 0,
            buffers_bytes: 0,
            shared_bytes: 0,
            swap_total_bytes: 0,
            swap_used_bytes: 0,
            zram_total_bytes: 0,
            zram_used_bytes: 0,
            zram_mem_bytes: 0,
        };
        assert_eq!(mem.used_percent(), 0.0);
        assert_eq!(mem.swap_used_percent(), 0.0);
    }

    #[test]
    fn test_memory_saturating_free() {
        // Edge case: used > total (shouldn't happen, but be safe)
        let mem = MemorySnapshot {
            total_bytes: 100,
            used_bytes: 200,
            available_bytes: 0,
            free_bytes: 0,
            cached_bytes: 0,
            buffers_bytes: 0,
            shared_bytes: 0,
            swap_total_bytes: 50,
            swap_used_bytes: 100,
            zram_total_bytes: 0,
            zram_used_bytes: 0,
            zram_mem_bytes: 0,
        };
        assert_eq!(mem.free_bytes(), 0);
        assert_eq!(mem.swap_free_bytes(), 0);
    }

    #[test]
    fn test_memory_breakdown_percentages() {
        let mem = MemorySnapshot {
            total_bytes: 16_000_000_000,
            used_bytes: 4_000_000_000,
            available_bytes: 12_000_000_000,
            free_bytes: 4_000_000_000,
            cached_bytes: 6_000_000_000,
            buffers_bytes: 2_000_000_000,
            shared_bytes: 1_000_000_000,
            swap_total_bytes: 0,
            swap_used_bytes: 0,
            zram_total_bytes: 0,
            zram_used_bytes: 0,
            zram_mem_bytes: 0,
        };
        assert!((mem.cached_percent() - 37.5).abs() < 0.1);
        assert!((mem.buffers_percent() - 12.5).abs() < 0.1);
        assert!((mem.shared_percent() - 6.25).abs() < 0.1);
    }
}
