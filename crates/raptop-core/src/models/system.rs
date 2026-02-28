//! # 🖥️ System Information Models
//!
//! Static system information that doesn't change between refreshes.
//! Includes neofetch/fastfetch-style details like distribution, shell,
//! terminal emulator, desktop environment, total RAM, and GPU info.

use serde::{Deserialize, Serialize};

/// 🖥️ Static system information.
///
/// Contains hostname, OS name, kernel version, and other metadata
/// that remains constant throughout the monitoring session. Extended
/// with neofetch-style fields for the OS details panel.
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

    // ─── Neofetch-style extended fields ──────────────────────────
    /// Distribution ID (e.g., "Ubuntu", "Arch Linux", "NixOS").
    /// Falls back to `os_name` if not determinable.
    pub distro: String,
    /// Current user's login shell (e.g., "/bin/zsh").
    pub shell: String,
    /// Terminal emulator name (e.g., "alacritty", "kitty").
    pub terminal: String,
    /// Desktop environment or window manager (e.g., "GNOME", "sway").
    pub desktop_env: String,
    /// Total physical RAM in bytes (duplicated here for convenience
    /// so the system panel doesn't need to cross-reference MemorySnapshot).
    pub total_ram_bytes: u64,
    /// Total swap space in bytes.
    pub total_swap_bytes: u64,
    /// GPU name(s) if detectable (e.g., "NVIDIA RTX 4090").
    pub gpus: Vec<String>,
    /// Current locale (e.g., "en_US.UTF-8").
    pub locale: String,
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
        assert!(info.gpus.is_empty());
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
            distro: "NixOS 24.05".to_string(),
            shell: "/bin/zsh".to_string(),
            terminal: "alacritty".to_string(),
            desktop_env: "sway".to_string(),
            total_ram_bytes: 32_000_000_000,
            total_swap_bytes: 8_000_000_000,
            gpus: vec!["NVIDIA RTX 4090".to_string()],
            locale: "en_US.UTF-8".to_string(),
        };
        let json = serde_json::to_string(&info).unwrap();
        assert!(json.contains("devbox"));
        assert!(json.contains("AMD Ryzen 7"));
        assert!(json.contains("NixOS"));
        assert!(json.contains("RTX 4090"));
    }
}
