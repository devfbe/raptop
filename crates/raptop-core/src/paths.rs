//! # 📁 Base Directories
//!
//! Resolves the XDG base directories raptop keeps its files in: the config
//! file under `$XDG_CONFIG_HOME`, the debug log and exports under
//! `$XDG_STATE_HOME`.
//!
//! The environment is injected ([`BaseDirs::resolve`]) instead of read
//! directly, so tests never look at the real user's home.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Name of raptop's own subdirectory inside each base directory.
const APP_DIR: &str = "raptop";

/// The XDG base directories, resolved once from an environment.
///
/// # Examples
///
/// ```
/// use std::ffi::OsString;
/// use std::path::Path;
/// use raptop_core::paths::BaseDirs;
///
/// let dirs = BaseDirs::resolve(|key| match key {
///     "HOME" => Some(OsString::from("/home/alice")),
///     _ => None,
/// });
/// assert_eq!(dirs.config_home(), Some(Path::new("/home/alice/.config")));
/// assert_eq!(dirs.state_home(), Some(Path::new("/home/alice/.local/state")));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseDirs {
    config_home: Option<PathBuf>,
    state_home: Option<PathBuf>,
}

impl BaseDirs {
    /// Resolve the base directories from the process environment.
    pub fn from_env() -> Self {
        Self::resolve(|key| std::env::var_os(key))
    }

    /// Resolve the base directories from `env`, a lookup of environment
    /// variables.
    ///
    /// As the XDG spec demands, an `XDG_*_HOME` that is empty or relative is
    /// ignored and the default below `$HOME` is used instead. A `HOME` that
    /// is empty or relative is ignored as well, so nothing is ever resolved
    /// against the current working directory.
    pub fn resolve(env: impl Fn(&str) -> Option<OsString>) -> Self {
        let absolute = |key: &str| {
            env(key)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let home = absolute("HOME");
        let base = |key: &str, fallback: &str| {
            absolute(key).or_else(|| home.as_ref().map(|home| home.join(fallback)))
        };
        Self {
            config_home: base("XDG_CONFIG_HOME", ".config"),
            state_home: base("XDG_STATE_HOME", ".local/state"),
        }
    }

    /// `$XDG_CONFIG_HOME`, or `~/.config`.
    pub fn config_home(&self) -> Option<&Path> {
        self.config_home.as_deref()
    }

    /// `$XDG_STATE_HOME`, or `~/.local/state`.
    pub fn state_home(&self) -> Option<&Path> {
        self.state_home.as_deref()
    }

    /// raptop's own config directory, `$XDG_CONFIG_HOME/raptop`.
    pub fn app_config_dir(&self) -> Option<PathBuf> {
        self.config_home().map(|dir| dir.join(APP_DIR))
    }

    /// raptop's own state directory (debug log, exports),
    /// `$XDG_STATE_HOME/raptop`.
    pub fn app_state_dir(&self) -> Option<PathBuf> {
        self.state_home().map(|dir| dir.join(APP_DIR))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| {
            vars.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn test_resolve_uses_absolute_xdg_values() {
        let dirs = BaseDirs::resolve(env_of(&[
            ("HOME", "/home/alice"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_STATE_HOME", "/state"),
        ]));
        assert_eq!(dirs.config_home(), Some(Path::new("/cfg")));
        assert_eq!(dirs.state_home(), Some(Path::new("/state")));
        assert_eq!(dirs.app_config_dir(), Some(PathBuf::from("/cfg/raptop")));
        assert_eq!(dirs.app_state_dir(), Some(PathBuf::from("/state/raptop")));
    }

    #[test]
    fn test_resolve_ignores_empty_and_relative_xdg_values() {
        let dirs = BaseDirs::resolve(env_of(&[
            ("HOME", "/home/alice"),
            ("XDG_CONFIG_HOME", ""),
            ("XDG_STATE_HOME", "relative/state"),
        ]));
        assert_eq!(dirs.config_home(), Some(Path::new("/home/alice/.config")));
        assert_eq!(
            dirs.state_home(),
            Some(Path::new("/home/alice/.local/state"))
        );
    }

    #[test]
    fn test_resolve_without_usable_home_gives_none() {
        assert_eq!(BaseDirs::resolve(env_of(&[])).config_home(), None);
        let relative_home = BaseDirs::resolve(env_of(&[("HOME", "alice")]));
        assert_eq!(relative_home.config_home(), None);
        assert_eq!(relative_home.state_home(), None);
    }
}
