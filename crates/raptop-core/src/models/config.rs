//! # ⚙️ Configuration Models
//!
//! Persistent user preferences stored as TOML at
//! `$XDG_CONFIG_HOME/raptop/config.toml` (`~/.config/raptop/config.toml`).
//! Supports theme selection, refresh rate, default view, and feature toggles.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{ProcessSortField, SortDirection};
use crate::paths::BaseDirs;

/// Shortest refresh interval in milliseconds the app accepts.
///
/// Anything faster turns raptop itself into the top CPU consumer; zero
/// would make the event loop spin.
pub const REFRESH_MS_MIN: u64 = 100;

/// Longest refresh interval in milliseconds the app accepts.
pub const REFRESH_MS_MAX: u64 = 30_000;

/// Clamp a refresh interval into `REFRESH_MS_MIN..=REFRESH_MS_MAX`.
///
/// # Examples
///
/// ```
/// use raptop_core::models::{clamp_refresh_ms, REFRESH_MS_MAX, REFRESH_MS_MIN};
///
/// assert_eq!(clamp_refresh_ms(0), REFRESH_MS_MIN);
/// assert_eq!(clamp_refresh_ms(500), 500);
/// assert_eq!(clamp_refresh_ms(u64::MAX), REFRESH_MS_MAX);
/// ```
pub fn clamp_refresh_ms(ms: u64) -> u64 {
    ms.clamp(REFRESH_MS_MIN, REFRESH_MS_MAX)
}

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

    /// Refresh interval in milliseconds, clamped into
    /// [`REFRESH_MS_MIN`]`..=`[`REFRESH_MS_MAX`] when loaded.
    #[serde(
        default = "default_refresh_ms",
        deserialize_with = "deserialize_refresh_ms"
    )]
    pub refresh_ms: u64,

    /// View shown on startup: 1=Dashboard, 2=CPU, 3=Memory, 4=Disk, 5=Network,
    /// 6=Process, 7=Health, 8=System, 9=Cgroup, 10=Connections, 11=Docker.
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

    /// Process sort field on startup (`"cpu"`, `"mem"`, `"pid"`, …).
    #[serde(default, with = "sort_field_key")]
    pub process_sort_field: ProcessSortField,

    /// Process sort direction on startup (`"asc"` or `"desc"`).
    #[serde(default, with = "sort_direction_key")]
    pub sort_direction: SortDirection,

    /// File format of the `E` export (`"json"` or `"csv"`).
    #[serde(default)]
    pub export_format: ExportFormat,

    /// Directory exports are written to; defaults to
    /// `$XDG_STATE_HOME/raptop/exports` (`~/.local/state/raptop/exports`).
    #[serde(default = "default_export_dir")]
    pub export_dir: String,

    /// Docker API socket queried for container names and images (Podman's
    /// sockets are tried after it).
    #[serde(default = "default_docker_socket")]
    pub docker_socket: String,

    /// Whether the process list keeps each container's processes together
    /// (placed where the container's top process ranks).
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
/// Read `refresh_ms`, clamping it: `0` would spin the event loop.
fn deserialize_refresh_ms<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let ms = u64::deserialize(deserializer)?;
    let clamped = clamp_refresh_ms(ms);
    if clamped != ms {
        tracing::warn!(refresh_ms = ms, clamped, "refresh_ms out of range, clamped");
    }
    Ok(clamped)
}
fn default_view() -> u8 {
    1
}
fn default_true() -> bool {
    true
}
fn default_export_dir() -> String {
    default_export_dir_in(&BaseDirs::from_env())
}
/// `$XDG_STATE_HOME/raptop/exports`: private to the user, unlike `/tmp`.
/// Without a home directory, the working directory.
fn default_export_dir_in(dirs: &BaseDirs) -> String {
    dirs.app_state_dir()
        .map(|dir| dir.join("exports").to_string_lossy().into_owned())
        .unwrap_or_else(|| ".".to_string())
}
fn default_docker_socket() -> String {
    crate::collector::DEFAULT_DOCKER_SOCKET.to_string()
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
            process_sort_field: ProcessSortField::default(),
            sort_direction: SortDirection::default(),
            export_format: ExportFormat::default(),
            export_dir: default_export_dir(),
            docker_socket: default_docker_socket(),
            docker_grouping: false,
            hidden_interfaces: Vec::new(),
            hidden_mounts: Vec::new(),
            show_cpu_idle: true,
        }
    }
}

/// 📤 File format of a snapshot export.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ExportFormat {
    /// The whole snapshot as pretty-printed JSON.
    #[default]
    Json,
    /// The process table as comma-separated values.
    Csv,
}

impl ExportFormat {
    /// File name extension for this format.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
        }
    }
}

impl std::fmt::Display for ExportFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.extension())
    }
}

/// (De)serialize a [`ProcessSortField`] by its config key (`"cpu"`).
mod sort_field_key {
    use super::ProcessSortField;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        field: &ProcessSortField,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(field.config_key())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<ProcessSortField, D::Error> {
        let key = String::deserialize(deserializer)?;
        ProcessSortField::from_config_key(&key).ok_or_else(|| {
            let known: Vec<&str> = ProcessSortField::ALL
                .iter()
                .map(|f| f.config_key())
                .collect();
            serde::de::Error::custom(format!(
                "unknown sort field `{key}`, expected one of: {}",
                known.join(", ")
            ))
        })
    }
}

/// (De)serialize a [`SortDirection`] as `"asc"` / `"desc"`.
mod sort_direction_key {
    use super::SortDirection;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        direction: &SortDirection,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match direction {
            SortDirection::Ascending => "asc",
            SortDirection::Descending => "desc",
        })
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<SortDirection, D::Error> {
        let value = String::deserialize(deserializer)?;
        match value.to_lowercase().as_str() {
            "asc" | "ascending" => Ok(SortDirection::Ascending),
            "desc" | "descending" => Ok(SortDirection::Descending),
            _ => Err(serde::de::Error::custom(format!(
                "unknown sort direction `{value}`, expected \"asc\" or \"desc\""
            ))),
        }
    }
}

/// ❌ Why the config file could not be loaded or saved.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// Neither `XDG_CONFIG_HOME` nor `HOME` names an absolute directory.
    #[error(
        "cannot determine the config directory (neither XDG_CONFIG_HOME nor HOME is set to an absolute path)"
    )]
    NoConfigDir,
    /// The file exists but could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The file that failed.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The file was read but is not a valid raptop config.
    #[error("invalid config in {}: {source}", path.display())]
    Parse {
        /// The file that failed.
        path: PathBuf,
        /// What is wrong with it, including line and column.
        #[source]
        source: Box<toml::de::Error>,
    },
    /// The config could not be turned into TOML.
    #[error("cannot serialize config: {0}")]
    Serialize(#[from] toml::ser::Error),
    /// Writing the file (or its directory, or its backup) failed.
    #[error("cannot write {}: {source}", path.display())]
    Write {
        /// The file or directory that failed.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
}

impl ConfigError {
    /// The file the error is about, if it is about a file.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Read { path, .. } | Self::Parse { path, .. } | Self::Write { path, .. } => {
                Some(path)
            }
            Self::NoConfigDir | Self::Serialize(_) => None,
        }
    }
}

/// 📍 Where the config file lives.
///
/// The file is `$XDG_CONFIG_HOME/raptop/config.toml`. Older versions kept it
/// at `$XDG_CONFIG_HOME/raptop.toml`; that legacy file is still read when the
/// new one does not exist, and the next save writes the new location.
///
/// # Examples
///
/// ```
/// use std::ffi::OsString;
/// use std::path::Path;
/// use raptop_core::models::ConfigLocation;
/// use raptop_core::paths::BaseDirs;
///
/// let dirs = BaseDirs::resolve(|key| (key == "HOME").then(|| OsString::from("/home/alice")));
/// let location = ConfigLocation::new(&dirs).expect("HOME is absolute");
/// assert_eq!(location.path(), Path::new("/home/alice/.config/raptop/config.toml"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLocation {
    path: PathBuf,
    legacy_path: PathBuf,
}

impl ConfigLocation {
    /// The config location inside `dirs`, or `None` without a config home.
    pub fn new(dirs: &BaseDirs) -> Option<Self> {
        let config_home = dirs.config_home()?;
        Some(Self {
            path: config_home.join("raptop").join("config.toml"),
            legacy_path: config_home.join("raptop.toml"),
        })
    }

    /// The config location for the current process environment.
    pub fn from_env() -> Option<Self> {
        Self::new(&BaseDirs::from_env())
    }

    /// The config file: read first, and the one that is written.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Where older raptop builds kept the config; only read as a fallback.
    pub fn legacy_path(&self) -> &Path {
        &self.legacy_path
    }
}

impl AppConfig {
    /// Whether the network interface `name` is listed in
    /// `hidden_interfaces`. An entry ending in `*` hides every interface
    /// starting with the rest (`"veth*"`).
    pub fn hides_interface(&self, name: &str) -> bool {
        self.hidden_interfaces
            .iter()
            .any(|hidden| match hidden.strip_suffix('*') {
                Some(prefix) => name.starts_with(prefix),
                None => name == hidden,
            })
    }

    /// Whether the mount point `mount` is listed in `hidden_mounts`, or
    /// lies below one that is (`"/snap"` hides `/snap/core/123`).
    pub fn hides_mount(&self, mount: &str) -> bool {
        let mount = Path::new(mount);
        self.hidden_mounts.iter().any(|hidden| {
            // Path::starts_with compares whole components and ignores a
            // trailing slash, so "/snap" does not hide "/snapshots".
            !hidden.is_empty() && mount.starts_with(hidden)
        })
    }

    /// Load the config from its default location (see [`ConfigLocation`]).
    ///
    /// A missing file is not an error: the defaults are returned.
    ///
    /// # Errors
    ///
    /// Fails when the location cannot be determined, or the file exists but
    /// cannot be read or parsed. Callers should then fall back to the
    /// defaults *and* avoid saving over the broken file.
    pub fn load() -> Result<Self, ConfigError> {
        let location = ConfigLocation::from_env().ok_or(ConfigError::NoConfigDir)?;
        Self::load_from(&location)
    }

    /// Load the config from `location`, falling back to its legacy file.
    ///
    /// # Errors
    ///
    /// Fails when the file exists but cannot be read or parsed.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::ffi::OsString;
    /// use raptop_core::models::{AppConfig, ConfigLocation};
    /// use raptop_core::paths::BaseDirs;
    ///
    /// // Nothing exists below this home, so the defaults come back.
    /// let dirs = BaseDirs::resolve(|key| {
    ///     (key == "HOME").then(|| OsString::from("/nonexistent/raptop-doctest"))
    /// });
    /// let location = ConfigLocation::new(&dirs).expect("HOME is absolute");
    /// let config = AppConfig::load_from(&location).expect("a missing file is fine");
    /// assert_eq!(config.refresh_ms, 1000);
    /// ```
    pub fn load_from(location: &ConfigLocation) -> Result<Self, ConfigError> {
        for path in [location.path(), location.legacy_path()] {
            match std::fs::read_to_string(path) {
                Ok(contents) => {
                    return toml::from_str(&contents).map_err(|source| ConfigError::Parse {
                        path: path.to_path_buf(),
                        source: Box::new(source),
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(source) => {
                    return Err(ConfigError::Read {
                        path: path.to_path_buf(),
                        source,
                    });
                }
            }
        }
        Ok(Self::default())
    }

    /// Save the config to its default location (see [`ConfigLocation`]).
    ///
    /// # Errors
    ///
    /// See [`AppConfig::save_to`].
    pub fn save(&self) -> Result<(), ConfigError> {
        let location = ConfigLocation::from_env().ok_or(ConfigError::NoConfigDir)?;
        self.save_to(&location)
    }

    /// Save the config to `location`, atomically.
    ///
    /// The TOML is written to a temporary file next to the config, flushed
    /// to disk and renamed over it, so a crash or a full disk never leaves a
    /// truncated config behind. The directory is created if missing. When
    /// the config file is a symlink (dotfile managers), the file it points
    /// to is replaced and the link is kept.
    ///
    /// # Errors
    ///
    /// Fails when the config cannot be serialized or the directory, the
    /// temporary file or the rename fails.
    pub fn save_to(&self, location: &ConfigLocation) -> Result<(), ConfigError> {
        let contents = toml::to_string_pretty(self)?;
        write_atomically(location.path(), contents.as_bytes())
    }
}

/// Move a config file that failed to load out of the way, so saving does
/// not destroy what the user wrote.
///
/// Renames `path` to `path.bak` (or `path.bak.1`, `.bak.2`, … if taken) and
/// returns the new name, or `None` when `path` does not exist.
///
/// # Errors
///
/// Fails when the rename fails.
pub fn backup_config_file(path: &Path) -> Result<Option<PathBuf>, ConfigError> {
    if std::fs::symlink_metadata(path).is_err() {
        return Ok(None);
    }
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    let mut backup = PathBuf::from(&name);
    let mut n = 1u32;
    while std::fs::symlink_metadata(&backup).is_ok() {
        let mut numbered = name.clone();
        numbered.push(format!(".{n}"));
        backup = PathBuf::from(numbered);
        n += 1;
    }
    std::fs::rename(path, &backup).map_err(|source| ConfigError::Write {
        path: backup.clone(),
        source,
    })?;
    Ok(Some(backup))
}

/// Replace `path` with `contents` via a temporary file and `rename(2)`.
fn write_atomically(path: &Path, contents: &[u8]) -> Result<(), ConfigError> {
    use std::io::Write;

    // Follow a symlinked config to the real file so the link survives.
    let target = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            std::fs::canonicalize(path).map_err(|source| ConfigError::Write {
                path: path.to_path_buf(),
                source,
            })?
        }
        _ => path.to_path_buf(),
    };
    let write_error = |path: &Path| {
        let path = path.to_path_buf();
        move |source| ConfigError::Write { path, source }
    };

    let dir = target
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(write_error(dir))?;

    let mut tmp_name = target
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    tmp_name.push(format!(".tmp.{}", std::process::id()));
    let tmp = dir.join(tmp_name);

    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        std::fs::rename(&tmp, &target)
    })();
    if let Err(source) = result {
        // Best effort: the error that matters is the one being returned.
        let _ = std::fs::remove_file(&tmp);
        return Err(write_error(&target)(source));
    }
    // Persist the rename itself. Not every filesystem supports fsync on a
    // directory, and the file is already complete, so failure is harmless.
    if let Ok(dir) = std::fs::File::open(dir) {
        let _ = dir.sync_all();
    }
    Ok(())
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
    fn test_config_refresh_ms_zero_is_clamped_to_minimum() {
        let cfg: AppConfig = toml::from_str("refresh_ms = 0").expect("parses");
        assert_eq!(cfg.refresh_ms, REFRESH_MS_MIN);
    }

    #[test]
    fn test_config_refresh_ms_huge_is_clamped_to_maximum() {
        let cfg: AppConfig = toml::from_str("refresh_ms = 99999999").expect("parses");
        assert_eq!(cfg.refresh_ms, REFRESH_MS_MAX);
    }

    #[test]
    fn test_config_typed_fields_parse_from_config_keys() {
        let cfg: AppConfig = toml::from_str(
            r#"
            process_sort_field = "mem"
            sort_direction = "asc"
            export_format = "csv"
            "#,
        )
        .expect("parses");
        assert_eq!(cfg.process_sort_field, ProcessSortField::MemoryBytes);
        assert_eq!(cfg.sort_direction, SortDirection::Ascending);
        assert_eq!(cfg.export_format, ExportFormat::Csv);
    }

    #[test]
    fn test_config_typed_fields_serialize_as_config_keys() {
        let cfg = AppConfig {
            process_sort_field: ProcessSortField::MemoryBytes,
            sort_direction: SortDirection::Ascending,
            export_format: ExportFormat::Csv,
            ..AppConfig::default()
        };
        let toml_str = toml::to_string_pretty(&cfg).expect("serializes");
        assert!(
            toml_str.contains("process_sort_field = \"mem\""),
            "{toml_str}"
        );
        assert!(toml_str.contains("sort_direction = \"asc\""), "{toml_str}");
        assert!(toml_str.contains("export_format = \"csv\""), "{toml_str}");
    }

    #[test]
    fn test_config_rejects_unknown_enum_values() {
        assert!(toml::from_str::<AppConfig>("sort_direction = \"sideways\"").is_err());
        assert!(toml::from_str::<AppConfig>("export_format = \"xml\"").is_err());
        assert!(toml::from_str::<AppConfig>("process_sort_field = \"bogus\"").is_err());
    }

    #[test]
    fn test_hides_interface_matches_names_and_prefix_globs() {
        let cfg = AppConfig {
            hidden_interfaces: vec!["lo".to_string(), "veth*".to_string()],
            ..AppConfig::default()
        };
        assert!(cfg.hides_interface("lo"));
        assert!(cfg.hides_interface("veth12ab"));
        assert!(
            !cfg.hides_interface("lo0"),
            "exact names only match exactly"
        );
        assert!(!cfg.hides_interface("eth0"));
    }

    #[test]
    fn test_hides_mount_matches_mount_point_and_below() {
        let cfg = AppConfig {
            hidden_mounts: vec!["/snap".to_string(), "/boot/efi/".to_string()],
            ..AppConfig::default()
        };
        assert!(cfg.hides_mount("/snap"));
        assert!(cfg.hides_mount("/snap/core/123"));
        assert!(cfg.hides_mount("/boot/efi"), "trailing slash is ignored");
        assert!(!cfg.hides_mount("/snapshots"), "only whole path components");
        assert!(!cfg.hides_mount("/"));
    }

    #[test]
    fn test_default_export_dir_is_private_state_dir() {
        let dirs = BaseDirs::resolve(|key| {
            (key == "HOME").then(|| std::ffi::OsString::from("/home/alice"))
        });
        assert_eq!(
            default_export_dir_in(&dirs),
            "/home/alice/.local/state/raptop/exports"
        );
    }

    #[test]
    fn test_default_export_dir_without_home_is_not_tmp() {
        let dirs = BaseDirs::resolve(|_| None);
        assert_eq!(default_export_dir_in(&dirs), ".");
    }

    #[test]
    fn test_config_json_serialization() {
        let cfg = AppConfig::default();
        let json = serde_json::to_string(&cfg).expect("should serialize to json");
        assert!(json.contains("cyberpunk"));
        assert!(json.contains("1000"));
    }

    /// A config location below a fresh temporary `$XDG_CONFIG_HOME`.
    fn temp_location() -> (tempfile::TempDir, ConfigLocation) {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_home = dir.path().to_path_buf();
        let dirs = BaseDirs::resolve(move |key| {
            (key == "XDG_CONFIG_HOME").then(|| config_home.clone().into_os_string())
        });
        let location = ConfigLocation::new(&dirs).expect("absolute config home");
        (dir, location)
    }

    fn write(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().expect("has parent")).expect("mkdir");
        std::fs::write(path, contents).expect("write");
    }

    #[test]
    fn test_config_location_uses_raptop_subdirectory() {
        let (dir, location) = temp_location();
        assert_eq!(location.path(), dir.path().join("raptop/config.toml"));
        assert_eq!(location.legacy_path(), dir.path().join("raptop.toml"));
    }

    #[test]
    fn test_load_from_missing_file_returns_defaults() {
        let (_dir, location) = temp_location();
        let cfg = AppConfig::load_from(&location).expect("missing file is not an error");
        assert_eq!(cfg.refresh_ms, 1000);
    }

    #[test]
    fn test_load_from_invalid_toml_is_an_error_naming_the_file() {
        let (_dir, location) = temp_location();
        write(location.path(), "theme = \"nord\"\nrefresh_ms = \"fast\"\n");
        let err = AppConfig::load_from(&location).expect_err("must not fall back silently");
        assert!(matches!(err, ConfigError::Parse { .. }), "{err:?}");
        assert!(err.to_string().contains("config.toml"), "{err}");
    }

    #[test]
    fn test_load_from_unreadable_path_is_a_read_error() {
        let (_dir, location) = temp_location();
        // A directory where the file should be cannot be read as a file.
        std::fs::create_dir_all(location.path()).expect("mkdir");
        let err = AppConfig::load_from(&location).expect_err("unreadable file");
        assert!(matches!(err, ConfigError::Read { .. }), "{err:?}");
    }

    #[test]
    fn test_load_from_falls_back_to_legacy_file() {
        let (_dir, location) = temp_location();
        write(location.legacy_path(), "theme = \"nord\"\n");
        let cfg = AppConfig::load_from(&location).expect("legacy file loads");
        assert_eq!(cfg.theme, "nord");
    }

    #[test]
    fn test_load_from_prefers_new_file_over_legacy() {
        let (_dir, location) = temp_location();
        write(location.legacy_path(), "theme = \"nord\"\n");
        write(location.path(), "theme = \"dracula\"\n");
        let cfg = AppConfig::load_from(&location).expect("loads");
        assert_eq!(cfg.theme, "dracula");
    }

    #[test]
    fn test_save_to_creates_directory_and_roundtrips() {
        let (_dir, location) = temp_location();
        let cfg = AppConfig {
            theme: "gruvbox".to_string(),
            ..AppConfig::default()
        };
        cfg.save_to(&location).expect("save");
        let loaded = AppConfig::load_from(&location).expect("load");
        assert_eq!(loaded.theme, "gruvbox");
    }

    #[test]
    fn test_save_to_migrates_legacy_config_to_new_path() {
        let (_dir, location) = temp_location();
        write(location.legacy_path(), "theme = \"nord\"\n");
        let cfg = AppConfig::load_from(&location).expect("load legacy");
        cfg.save_to(&location).expect("save");
        let saved = std::fs::read_to_string(location.path()).expect("new file written");
        assert!(saved.contains("nord"));
    }

    #[test]
    fn test_save_to_leaves_no_temporary_files_behind() {
        let (_dir, location) = temp_location();
        AppConfig::default().save_to(&location).expect("save");
        AppConfig::default().save_to(&location).expect("save again");
        let dir = location.path().parent().expect("parent");
        let names: Vec<_> = std::fs::read_dir(dir)
            .expect("read dir")
            .map(|e| e.expect("entry").file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("config.toml")]);
    }

    #[test]
    fn test_save_to_keeps_a_symlinked_config_a_symlink() {
        let (dir, location) = temp_location();
        let real = dir.path().join("dotfiles/raptop.toml");
        write(&real, "theme = \"nord\"\n");
        std::fs::create_dir_all(location.path().parent().expect("parent")).expect("mkdir");
        std::os::unix::fs::symlink(&real, location.path()).expect("symlink");

        let cfg = AppConfig {
            theme: "matrix".to_string(),
            ..AppConfig::default()
        };
        cfg.save_to(&location).expect("save");

        let meta = std::fs::symlink_metadata(location.path()).expect("meta");
        assert!(meta.file_type().is_symlink(), "link must survive");
        assert!(
            std::fs::read_to_string(&real)
                .expect("read")
                .contains("matrix")
        );
    }

    #[test]
    fn test_backup_config_file_moves_file_aside() {
        let (_dir, location) = temp_location();
        write(location.path(), "broken = [");
        let backup = backup_config_file(location.path())
            .expect("backup")
            .expect("file existed");
        assert!(!location.path().exists());
        assert_eq!(
            std::fs::read_to_string(&backup).expect("read"),
            "broken = ["
        );

        // A second backup does not overwrite the first.
        write(location.path(), "also broken");
        let second = backup_config_file(location.path())
            .expect("backup")
            .expect("file existed");
        assert_ne!(backup, second);
        assert_eq!(
            std::fs::read_to_string(&backup).expect("read"),
            "broken = ["
        );
    }

    #[test]
    fn test_backup_config_file_without_file_is_none() {
        let (_dir, location) = temp_location();
        assert!(
            backup_config_file(location.path())
                .expect("no error")
                .is_none()
        );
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
