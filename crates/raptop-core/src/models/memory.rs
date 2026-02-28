//! # 🧮 Memory Models
//!
//! Data structures for RAM and swap usage metrics.

use serde::{Deserialize, Serialize};

/// 🧮 Memory and swap usage snapshot.
///
/// All values are in **bytes**. Formatting into human-readable units
/// (KiB, MiB, GiB) is the frontend's responsibility.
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

    // — Swap —
    /// Total swap space in bytes.
    pub swap_total_bytes: u64,
    /// Used swap space in bytes.
    pub swap_used_bytes: u64,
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

    /// Returns free memory in bytes (`total - used`).
    pub fn free_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.used_bytes)
    }

    /// Returns free swap in bytes.
    pub fn swap_free_bytes(&self) -> u64 {
        self.swap_total_bytes.saturating_sub(self.swap_used_bytes)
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
            swap_total_bytes: 4_000_000_000,
            swap_used_bytes: 1_000_000_000,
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
            swap_total_bytes: 500,
            swap_used_bytes: 200,
        };
        assert_eq!(mem.free_bytes(), 400);
        assert_eq!(mem.swap_free_bytes(), 300);
    }

    #[test]
    fn test_memory_zero_total_no_panic() {
        let mem = MemorySnapshot {
            total_bytes: 0,
            used_bytes: 0,
            available_bytes: 0,
            swap_total_bytes: 0,
            swap_used_bytes: 0,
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
            swap_total_bytes: 50,
            swap_used_bytes: 100,
        };
        assert_eq!(mem.free_bytes(), 0);
        assert_eq!(mem.swap_free_bytes(), 0);
    }
}
