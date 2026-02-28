//! # 🖥️ System Information Models
//!
//! Static system information that doesn't change between refreshes.

use serde::{Deserialize, Serialize};

/// 🖥️ Static system information.
///
/// Contains hostname, OS name, kernel version, and other metadata
/// that remains constant throughout the monitoring session.
///
/// # Examples
///
/// ```
/// use raptop_core::models::SystemInfo;
///
/// let info = SystemInfo::default();
/// assert!(info.hostname.is_empty());
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SystemInfo {
    /// The system hostname.
    pub hostname: String,
    /// Operating system name (e.g., "Linux", "macOS").
    pub os_name: String,
    /// OS version string (e.g., "Ubuntu 22.04").
    pub os_version: String,
    /// Kernel version string (e.g., "6.1.0-generic").
    pub kernel_version: String,
    /// Total number of physical CPU cores.
    pub physical_core_count: usize,
    /// Total number of logical CPUs (threads).
    pub logical_cpu_count: usize,
    /// CPU architecture (e.g., "x86_64", "aarch64").
    pub cpu_arch: String,
    /// CPU brand string (e.g., "AMD Ryzen 9 7950X").
    pub cpu_brand: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_system_info_default() {
        let info = SystemInfo::default();
        assert!(info.hostname.is_empty());
        assert!(info.os_name.is_empty());
        assert_eq!(info.physical_core_count, 0);
    }

    #[test]
    fn test_system_info_serialization() {
        let info = SystemInfo {
            hostname: "devbox".to_string(),
            os_name: "Linux".to_string(),
            os_version: "6.1".to_string(),
            kernel_version: "6.1.0".to_string(),
            physical_core_count: 8,
            logical_cpu_count: 16,
            cpu_arch: "x86_64".to_string(),
            cpu_brand: "AMD Ryzen 7".to_string(),
        };
        let json = serde_json::to_string(&info).unwrap();
        assert!(json.contains("devbox"));
        assert!(json.contains("AMD Ryzen 7"));
    }
}
