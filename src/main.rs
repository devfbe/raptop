//! # 🦖 raptop
//!
//! A blazing-fast, unified system monitor combining btop + htop + glances.
//!
//! This binary entry point wires together `raptop-core` (data collection)
//! and `raptop-tui` (terminal UI) with CLI argument parsing via `clap`.
//! Persistent preferences are loaded from `~/.config/raptop.toml`.

use std::io;

use anyhow::Result;
use clap::Parser;
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use tracing_subscriber::EnvFilter;

use raptop_core::models::AppConfig;
use raptop_tui::app::App;
use raptop_tui::theme::ThemeName;

/// 🦖 raptop — a blazing-fast system monitor for the terminal.
///
/// Combines the best features of btop, htop, and glances into a single,
/// visually stunning TUI dashboard with multiple themes.
///
/// Persistent preferences are stored in `~/.config/raptop.toml`.
/// CLI arguments override config file values.
#[derive(Parser, Debug)]
#[command(name = "raptop", version, about, long_about = None)]
struct Cli {
    /// Color theme to use.
    ///
    /// Available: cyberpunk, dracula, nord, gruvbox, tokyo-night, catppuccin-mocha, matrix
    #[arg(short, long)]
    theme: Option<String>,

    /// Refresh interval in milliseconds.
    #[arg(short, long)]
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

    // Load persistent config from ~/.config/raptop.toml
    let config = AppConfig::load();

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

    // Initialize terminal with mouse capture enabled
    let terminal = ratatui::init();
    execute!(io::stdout(), EnableMouseCapture)?;

    // Create and run the app
    let mut app = App::new(
        theme_name,
        refresh_ms,
        config.export_dir.clone(),
        config.show_cpu_idle,
    );
    app.apply_config(&config);
    let result = app.run(terminal);

    // Restore terminal on exit (always, even on error)
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();

    result
}
