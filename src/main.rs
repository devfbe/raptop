//! # 🦖 raptop
//!
//! A terminal system monitor for Linux, inspired by btop, htop and glances.
//!
//! This binary entry point wires together `raptop-core` (data collection)
//! and `raptop-tui` (terminal UI) with CLI argument parsing via `clap`.
//! Persistent preferences are loaded from `~/.config/raptop/config.toml`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser};
use tracing_subscriber::EnvFilter;

use raptop_core::models::{AppConfig, ConfigError, ConfigLocation, REFRESH_MS_MAX, REFRESH_MS_MIN};
use raptop_core::paths::BaseDirs;
use raptop_tui::app::{App, STARTUP_NOTICE_DURATION};
use raptop_tui::terminal;
use raptop_tui::theme::ThemeName;

/// A terminal system monitor for Linux, inspired by btop, htop and glances.
///
/// Shows CPU, memory, disks, network, processes, connections, containers,
/// sensors and cgroups in one ratatui dashboard. Press `?` inside for the
/// key bindings.
///
/// Settings are read from $XDG_CONFIG_HOME/raptop/config.toml (by default
/// ~/.config/raptop/config.toml) and saved there from the settings overlay
/// (F2). Command-line options override the file.
#[derive(Parser, Debug)]
#[command(name = "raptop", version, about)]
struct Cli {
    /// Color theme to use.
    ///
    /// Available: cyberpunk, dracula, nord, gruvbox, tokyo-night, catppuccin-mocha, matrix
    #[arg(short, long, value_parser = parse_theme)]
    theme: Option<ThemeName>,

    /// Refresh interval in milliseconds (100–30000).
    #[arg(short, long, value_parser = clap::value_parser!(u64).range(REFRESH_MS_MIN..=REFRESH_MS_MAX))]
    refresh: Option<u64>,

    /// Enable debug logging (writes to ~/.local/state/raptop/raptop.log).
    #[arg(short, long)]
    debug: bool,

    /// Print a completion script for SHELL to stdout and exit.
    #[arg(long, value_name = "SHELL", hide = true, exclusive = true)]
    generate_completions: Option<clap_complete::Shell>,

    /// Print the man page (roff) to stdout and exit.
    #[arg(long, hide = true, exclusive = true)]
    generate_man: bool,
}

/// Write the completion script for `shell` to `out`.
fn write_completions(shell: clap_complete::Shell, out: &mut dyn std::io::Write) {
    clap_complete::generate(shell, &mut Cli::command(), "raptop", out);
}

/// Write the man page to `out`.
fn write_man_page(out: &mut dyn std::io::Write) -> std::io::Result<()> {
    clap_mangen::Man::new(Cli::command()).render(out)
}

/// Where `--debug` writes its log: `$XDG_STATE_HOME/raptop/raptop.log`.
fn debug_log_path(dirs: &BaseDirs) -> Option<PathBuf> {
    dirs.app_state_dir().map(|dir| dir.join("raptop.log"))
}

/// Open (and truncate) the debug log, private to the user.
///
/// The directory is created `0700` and the file `0600`. `O_NOFOLLOW` makes
/// the open fail rather than write through a symlink planted at the log's
/// path — which matters when raptop runs as root.
fn open_debug_log(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

/// clap value parser for `--theme`.
fn parse_theme(name: &str) -> Result<ThemeName, String> {
    name.parse()
}

/// Pick the theme: the CLI flag wins, then the config file. An unknown name
/// in the config falls back to the default theme and returns a warning.
fn resolve_theme(cli: Option<ThemeName>, config_theme: &str) -> (ThemeName, Option<String>) {
    if let Some(theme) = cli {
        return (theme, None);
    }
    match config_theme.parse() {
        Ok(theme) => (theme, None),
        Err(e) => {
            let fallback = ThemeName::default();
            (
                fallback,
                Some(format!("{e} (in config file) — using {fallback}")),
            )
        }
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    // Packaging helpers: print and exit before touching the terminal.
    if let Some(shell) = cli.generate_completions {
        write_completions(shell, &mut std::io::stdout().lock());
        return Ok(());
    }
    if cli.generate_man {
        write_man_page(&mut std::io::stdout().lock()).context("writing the man page")?;
        return Ok(());
    }

    // Set up logging if debug mode is enabled
    if cli.debug {
        let path = debug_log_path(&BaseDirs::from_env()).ok_or_else(|| {
            anyhow::anyhow!(
                "--debug: cannot determine the state directory (set HOME or XDG_STATE_HOME)"
            )
        })?;
        let file = open_debug_log(&path)
            .with_context(|| format!("--debug: cannot open {}", path.display()))?;
        tracing_subscriber::fmt()
            .with_env_filter(EnvFilter::new("debug"))
            .with_writer(file)
            .with_ansi(false)
            .init();
        tracing::info!("🦖 raptop starting with debug logging");
    }

    // Load persistent config from ~/.config/raptop/config.toml. A broken
    // file is reported, not silently replaced by defaults: the error goes to
    // stderr now and to the status bar once the UI is up, and the settings
    // overlay backs the file up before saving over it.
    let location = ConfigLocation::from_env();
    let (config, load_error) = match &location {
        Some(location) => match AppConfig::load_from(location) {
            Ok(config) => (config, None),
            Err(e) => (AppConfig::default(), Some(e)),
        },
        None => (AppConfig::default(), Some(ConfigError::NoConfigDir)),
    };
    if let Some(e) = &load_error {
        eprintln!("raptop: {e}");
        eprintln!("raptop: continuing with the default settings");
        tracing::warn!(error = %e, "config not loaded, using defaults");
    }

    // CLI args override config file values. An unknown theme on the
    // command line is rejected by clap; one in the config file only warns.
    let (theme_name, theme_warning) = resolve_theme(cli.theme, &config.theme);
    if let Some(warning) = &theme_warning {
        eprintln!("raptop: {warning}");
        tracing::warn!("{warning}");
    }
    let refresh_ms = cli.refresh.unwrap_or(config.refresh_ms);

    tracing::info!(
        theme = %theme_name,
        refresh_ms = refresh_ms,
        "Starting raptop"
    );

    // Take over the terminal (raw mode, alternate screen, mouse capture).
    // The guard restores it on every way out: return, `?`, panic, and —
    // via the signal flags the event loop polls — SIGTERM/SIGHUP/SIGINT.
    let (_terminal_guard, terminal) = terminal::init()?;

    // Create and run the app
    let mut app = App::new(
        theme_name,
        refresh_ms,
        config.export_dir.clone(),
        config.show_cpu_idle,
    );
    app.apply_config(&config);
    app.set_config_source(location, load_error.as_ref());
    if let Some(warning) = theme_warning {
        app.show_status(warning, false, STARTUP_NOTICE_DURATION);
    }
    app.run(terminal)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn test_debug_log_path_is_in_state_dir() {
        let dirs = BaseDirs::resolve(|key| {
            (key == "XDG_STATE_HOME").then(|| std::ffi::OsString::from("/state"))
        });
        assert_eq!(
            debug_log_path(&dirs),
            Some(std::path::PathBuf::from("/state/raptop/raptop.log"))
        );
    }

    #[test]
    fn test_open_debug_log_creates_private_file() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("state/raptop/raptop.log");
        open_debug_log(&path).expect("open");
        let mode =
            |p: &std::path::Path| std::fs::metadata(p).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().expect("parent")), 0o700);
    }

    #[test]
    fn test_open_debug_log_refuses_symlink() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let victim = tmp.path().join("victim");
        std::fs::write(&victim, "keep me").expect("write");
        let path = tmp.path().join("raptop.log");
        std::os::unix::fs::symlink(&victim, &path).expect("symlink");
        assert!(open_debug_log(&path).is_err());
        assert_eq!(std::fs::read_to_string(&victim).expect("read"), "keep me");
    }

    #[test]
    fn test_cli_rejects_unknown_theme() {
        assert!(Cli::try_parse_from(["raptop", "--theme", "bogus"]).is_err());
    }

    #[test]
    fn test_cli_accepts_theme_alias() {
        let cli = Cli::try_parse_from(["raptop", "-t", "catppuccin"]).expect("valid");
        assert_eq!(cli.theme, Some(ThemeName::CatppuccinMocha));
    }

    #[test]
    fn test_unknown_config_theme_falls_back_with_warning() {
        let (theme, warning) = resolve_theme(None, "solarized");
        assert_eq!(theme, ThemeName::default());
        assert!(warning.expect("warns").contains("solarized"));
    }

    #[test]
    fn test_cli_theme_overrides_invalid_config_theme_silently() {
        let (theme, warning) = resolve_theme(Some(ThemeName::Nord), "solarized");
        assert_eq!(theme, ThemeName::Nord);
        assert!(warning.is_none());
    }

    #[test]
    fn test_cli_rejects_zero_refresh() {
        assert!(Cli::try_parse_from(["raptop", "--refresh", "0"]).is_err());
    }

    #[test]
    fn test_cli_rejects_refresh_above_maximum() {
        assert!(Cli::try_parse_from(["raptop", "-r", "30001"]).is_err());
    }

    #[test]
    fn test_cli_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn test_completions_cover_the_options() {
        let mut out = Vec::new();
        write_completions(clap_complete::Shell::Bash, &mut out);
        let script = String::from_utf8(out).expect("utf-8");
        assert!(script.contains("--theme") && script.contains("--refresh"));
    }

    #[test]
    fn test_man_page_documents_the_options() {
        let mut out = Vec::new();
        write_man_page(&mut out).expect("render");
        let page = String::from_utf8(out).expect("utf-8");
        assert!(page.contains(".TH raptop"));
        assert!(page.contains("theme") && page.contains("refresh"));
        assert!(!page.contains("generate"), "hidden flags stay hidden");
    }

    #[test]
    fn test_generate_flags_take_no_other_options() {
        assert!(Cli::try_parse_from(["raptop", "--generate-man", "-t", "nord"]).is_err());
        let cli = Cli::try_parse_from(["raptop", "--generate-completions", "zsh"]).expect("valid");
        assert_eq!(cli.generate_completions, Some(clap_complete::Shell::Zsh));
    }

    #[test]
    fn test_cli_accepts_refresh_in_range() {
        let cli = Cli::try_parse_from(["raptop", "-r", "100"]).expect("valid");
        assert_eq!(cli.refresh, Some(100));
    }
}
