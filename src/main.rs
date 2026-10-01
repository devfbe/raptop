//! # 🦖 raptop
//!
//! A blazing-fast, unified system monitor combining btop + htop + glances.
//!
//! This binary entry point wires together `raptop-core` (data collection)
//! and `raptop-tui` (terminal UI) with CLI argument parsing via `clap`.
//! Persistent preferences are loaded from `~/.config/raptop/config.toml`.

use anyhow::Result;
use clap::Parser;
use tracing_subscriber::EnvFilter;

use raptop_core::models::{AppConfig, ConfigError, ConfigLocation, REFRESH_MS_MAX, REFRESH_MS_MIN};
use raptop_tui::app::App;
use raptop_tui::terminal;
use raptop_tui::theme::ThemeName;

/// 🦖 raptop — a blazing-fast system monitor for the terminal.
///
/// Combines the best features of btop, htop, and glances into a single,
/// visually stunning TUI dashboard with multiple themes.
///
/// Persistent preferences are stored in `~/.config/raptop/config.toml`
/// (`$XDG_CONFIG_HOME/raptop/config.toml`).
/// CLI arguments override config file values.
#[derive(Parser, Debug)]
#[command(name = "raptop", version, about, long_about = None)]
struct Cli {
    /// Color theme to use.
    ///
    /// Available: cyberpunk, dracula, nord, gruvbox, tokyo-night, catppuccin-mocha, matrix
    #[arg(short, long)]
    theme: Option<String>,

    /// Refresh interval in milliseconds (100–30000).
    #[arg(short, long, value_parser = clap::value_parser!(u64).range(REFRESH_MS_MIN..=REFRESH_MS_MAX))]
    refresh: Option<u64>,

    /// Enable debug logging (writes to /tmp/raptop.log).
    #[arg(short, long)]
    debug: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    // Set up logging if debug mode is enabled
    if cli.debug {
        let file = std::fs::File::create("/tmp/raptop.log")?;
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

    // CLI args override config file values
    let theme_str = cli.theme.unwrap_or_else(|| config.theme.clone());
    let refresh_ms = cli.refresh.unwrap_or(config.refresh_ms);

    // Parse theme name
    let theme_name: ThemeName = theme_str.parse().map_err(|e: String| anyhow::anyhow!(e))?;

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
    app.run(terminal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cli_rejects_zero_refresh() {
        assert!(Cli::try_parse_from(["raptop", "--refresh", "0"]).is_err());
    }

    #[test]
    fn test_cli_rejects_refresh_above_maximum() {
        assert!(Cli::try_parse_from(["raptop", "-r", "30001"]).is_err());
    }

    #[test]
    fn test_cli_accepts_refresh_in_range() {
        let cli = Cli::try_parse_from(["raptop", "-r", "100"]).expect("valid");
        assert_eq!(cli.refresh, Some(100));
    }
}
