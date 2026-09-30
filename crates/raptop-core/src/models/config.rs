//! # ⚙️ Configuration Models
//!
//! Persistent user preferences stored as TOML at
//! `~/.config/raptop.toml`. Supports theme selection,
//! refresh rate, default view, and feature toggles.

use serde::{Deserialize, Serialize};

/// ⚙️ Application configuration — persisted to disk.
///
/// # Examples
///
/// ```
/// use raptop_core::models::AppConfig;
///
/// let cfg = AppConfig::default();
/// assert_eq!(cfg.refresh_ms, 1000);
/// assert_eq!(cfg.theme, "cyberpunk");
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// Color theme name (e.g., "cyberpunk", "dracula", "nord").
    #[serde(default = "default_theme")]
    pub theme: String,

    /// Refresh interval in milliseconds.
    #[serde(default = "default_refresh_ms")]
    pub refresh_ms: u64,

    /// Default view on startup (1=Dashboard, 2=CPU, ..., 9=Cgroup).
    #[serde(default = "default_view")]
    pub default_view: u8,

    /// Whether to show kernel threads in the process list.
    #[serde(default)]
    pub show_kernel_threads: bool,

    /// Whether to list a process's threads as separate rows.
    ///
    /// Off by default: the kernel exposes every thread like a process, so a
    /// JVM or a browser otherwise fills the table with hundreds of rows that
    /// all repeat the same memory figure.
    #[serde(default)]
    pub show_threads: bool,

    /// Whether to enable mouse support.
    #[serde(default = "default_true")]
    pub mouse_enabled: bool,

    /// Whether to show the header bar.
    #[serde(default = "default_true")]
    pub show_header: bool,

    /// Default process sort field name.
    #[serde(default = "default_sort_field")]
    pub process_sort_field: String,

    /// Default sort direction ("asc" or "desc").
    #[serde(default = "default_sort_direction")]
    pub sort_direction: String,

    /// Export format for log export ("json" or "csv").
    #[serde(default = "default_export_format")]
    pub export_format: String,

    /// Export directory path.
    #[serde(default = "default_export_dir")]
    pub export_dir: String,

    /// Docker socket path.
    #[serde(default = "default_docker_socket")]
    pub docker_socket: String,

    /// Whether to group Docker container processes.
    #[serde(default)]
    pub docker_grouping: bool,

    /// Network interfaces to hide (e.g., ["lo", "docker0"]).
    #[serde(default)]
    pub hidden_interfaces: Vec<String>,

    /// Disk mount points to hide (e.g., ["/snap", "/boot/efi"]).
    #[serde(default)]
    pub hidden_mounts: Vec<String>,

    /// Whether to show the idle line chart in the CPU breakdown graphs.
    #[serde(default = "default_true")]
    pub show_cpu_idle: bool,
}

fn default_theme() -> String {
    "cyberpunk".to_string()
}
fn default_refresh_ms() -> u64 {
    1000
}
fn default_view() -> u8 {
    1
}
fn default_true() -> bool {
    true
}
fn default_sort_field() -> String {
    "cpu".to_string()
}
fn default_sort_direction() -> String {
    "desc".to_string()
}
fn default_export_format() -> String {
    "json".to_string()
}
fn default_export_dir() -> String {
    "/tmp".to_string()
}
fn default_docker_socket() -> String {
    "/var/run/docker.sock".to_string()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            refresh_ms: default_refresh_ms(),
            default_view: default_view(),
            show_kernel_threads: false,
            show_threads: false,
            mouse_enabled: true,
            show_header: true,
            process_sort_field: default_sort_field(),
            sort_direction: default_sort_direction(),
            export_format: default_export_format(),
            export_dir: default_export_dir(),
            docker_socket: default_docker_socket(),
            docker_grouping: false,
            hidden_interfaces: Vec::new(),
            hidden_mounts: Vec::new(),
            show_cpu_idle: true,
        }
    }
}

impl AppConfig {
    /// Load config from the default path (`~/.config/raptop.toml`).
    ///
    /// Returns the default config if the file doesn't exist or is unreadable.
    pub fn load() -> Self {
        Self::config_path()
            .and_then(|path| std::fs::read_to_string(&path).ok())
            .and_then(|contents| toml::from_str(&contents).ok())
            .unwrap_or_default()
    }

    /// Save config to the default path.
    ///
    /// Creates the parent directory if it doesn't exist.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path().ok_or("Cannot determine config directory")?;

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create config directory: {e}"))?;
        }

        let toml_str =
            toml::to_string_pretty(self).map_err(|e| format!("Failed to serialize config: {e}"))?;

        std::fs::write(&path, toml_str).map_err(|e| format!("Failed to write config file: {e}"))?;

        Ok(())
    }

    /// Get the default config file path.
    pub fn config_path() -> Option<std::path::PathBuf> {
        dirs_or_xdg_config().map(|p| p.join("raptop.toml"))
    }
}

/// Resolve `~/.config` via `XDG_CONFIG_HOME` or `HOME`.
fn dirs_or_xdg_config() -> Option<std::path::PathBuf> {
    std::env::var("XDG_CONFIG_HOME")
        .ok()
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| std::path::PathBuf::from(h).join(".config"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_default() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.theme, "cyberpunk");
        assert_eq!(cfg.refresh_ms, 1000);
        assert_eq!(cfg.default_view, 1);
        assert!(cfg.mouse_enabled);
        assert!(!cfg.show_kernel_threads);
        assert!(!cfg.show_threads);
        assert!(!cfg.docker_grouping);
        assert!(cfg.show_cpu_idle);
    }

    #[test]
    fn test_config_serialization_roundtrip() {
        let cfg = AppConfig::default();
        let toml_str = toml::to_string_pretty(&cfg).expect("should serialize");
        let deserialized: AppConfig = toml::from_str(&toml_str).expect("should deserialize");
        assert_eq!(deserialized.theme, cfg.theme);
        assert_eq!(deserialized.refresh_ms, cfg.refresh_ms);
        assert_eq!(deserialized.default_view, cfg.default_view);
    }

    #[test]
    fn test_config_partial_toml_uses_defaults() {
        let partial = r#"
            theme = "dracula"
            refresh_ms = 500
        "#;
        let cfg: AppConfig = toml::from_str(partial).expect("should parse partial");
        assert_eq!(cfg.theme, "dracula");
        assert_eq!(cfg.refresh_ms, 500);
        // Defaults for missing fields:
        assert_eq!(cfg.default_view, 1);
        assert!(cfg.mouse_enabled);
    }

    #[test]
    fn test_config_json_serialization() {
        let cfg = AppConfig::default();
        let json = serde_json::to_string(&cfg).expect("should serialize to json");
        assert!(json.contains("cyberpunk"));
        assert!(json.contains("1000"));
    }

    #[test]
    fn test_config_load_returns_default_when_no_file() {
        // In a test environment there's typically no config file
        let cfg = AppConfig::load();
        assert_eq!(cfg.refresh_ms, 1000);
    }

    #[test]
    fn test_config_show_cpu_idle_defaults_true_when_missing() {
        let partial = r#"
            theme = "nord"
        "#;
        let cfg: AppConfig = toml::from_str(partial).expect("should parse partial");
        assert!(
            cfg.show_cpu_idle,
            "show_cpu_idle should default to true when absent"
        );
    }

    #[test]
    fn test_config_show_cpu_idle_can_be_disabled() {
        let partial = r#"
            show_cpu_idle = false
        "#;
        let cfg: AppConfig = toml::from_str(partial).expect("should parse partial");
        assert!(
            !cfg.show_cpu_idle,
            "show_cpu_idle should be false when explicitly set"
        );
    }

    #[test]
    fn test_config_show_cpu_idle_roundtrip() {
        let cfg = AppConfig {
            show_cpu_idle: false,
            ..AppConfig::default()
        };
        let toml_str = toml::to_string_pretty(&cfg).expect("should serialize");
        let deserialized: AppConfig = toml::from_str(&toml_str).expect("should deserialize");
        assert!(
            !deserialized.show_cpu_idle,
            "show_cpu_idle=false should survive roundtrip"
        );
    }
}
