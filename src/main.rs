//! # 🦖 raptop
//!
//! A blazing-fast, unified system monitor combining btop + htop + glances.
//!
//! This binary entry point wires together `raptop-core` (data collection)
//! and `raptop-tui` (terminal UI) with CLI argument parsing via `clap`.

use std::io;

use anyhow::Result;
use clap::Parser;
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use tracing_subscriber::EnvFilter;

use raptop_tui::app::App;
use raptop_tui::theme::ThemeName;

/// 🦖 raptop — a blazing-fast system monitor for the terminal.
///
/// Combines the best features of btop, htop, and glances into a single,
/// visually stunning TUI dashboard with multiple themes.
#[derive(Parser, Debug)]
#[command(name = "raptop", version, about, long_about = None)]
struct Cli {
    /// Color theme to use.
    ///
    /// Available: cyberpunk, dracula, nord, gruvbox, tokyo-night, catppuccin-mocha, matrix
    #[arg(short, long, default_value = "cyberpunk")]
    theme: String,

    /// Refresh interval in milliseconds.
    #[arg(short, long, default_value_t = 1000)]
    refresh: u64,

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

    // Parse theme name
    let theme_name: ThemeName = cli.theme.parse().map_err(|e: String| anyhow::anyhow!(e))?;

    tracing::info!(
        theme = %theme_name,
        refresh_ms = cli.refresh,
        "Starting raptop"
    );

    // Initialize terminal with mouse capture enabled
    let terminal = ratatui::init();
    execute!(io::stdout(), EnableMouseCapture)?;

    // Create and run the app
    let app = App::new(theme_name, cli.refresh);
    let result = app.run(terminal);

    // Restore terminal on exit (always, even on error)
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();

    result
}
