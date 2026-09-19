//! # 🖥️ System Info Header Widget
//!
//! Renders the top bar with system info, hostname, uptime, raptop logo,
//! CPU and memory mini-bars, and process count.
//!
//! ## 📐 Layout
//!
//! ```text
//! ╭─ 🦖 RAPTOP ──────────────────────────────────────────────────────────╮
//! │ hostname OS  🧠 CPU  │ CPU ██████░░ 42.3% │ MEM ████░░ 61% │ Load… │
//! ╰───────────────────────────────────────────────────────────────────────╯
//! ```
//!
//! ## 📊 Data Sources
//!
//! | Field                | Source                                     |
//! |----------------------|--------------------------------------------|
//! | `system_info`        | `SystemSnapshot::system_info`              |
//! | `load_average`       | `SystemSnapshot::load_average`             |
//! | `uptime_secs`        | `SystemSnapshot::uptime_secs`              |
//! | `global_cpu_history` | `SystemCollector::global_cpu_history`       |
//! | `memory`             | `SystemSnapshot::memory`                   |
//! | `process_count`      | processes in `SystemSnapshot::processes`   |
//! | `thread_count`       | threads of those processes                 |
//!
//! ## ⌨️ Interactions
//!
//! None — passive display only.
//!
//! ## 🗺️ Where It's Used
//!
//! Every view renders the header at the top (3 rows). It is the only widget
//! that is always visible regardless of the active view.

use std::collections::VecDeque;

use ratatui::{
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};

use raptop_core::models::{LoadAverage, MemorySnapshot, SystemInfo};

use crate::theme::{format_uptime, Theme};

/// 🖥️ Render the system information header bar.
///
/// Displays hostname, OS, CPU brand, CPU usage mini-bar, MEM usage mini-bar,
/// process and thread counts, load averages, and system uptime.
#[allow(clippy::too_many_arguments)]
pub fn render_header(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    system_info: &SystemInfo,
    load_average: &LoadAverage,
    uptime_secs: u64,
    global_cpu_history: &VecDeque<f32>,
    memory: &MemorySnapshot,
    process_count: usize,
    thread_count: usize,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_focused))
        .title(
            Line::from(vec![
                Span::styled(" 🦖 ", Style::default().fg(theme.logo_color).bold()),
                Span::styled(
                    "RAPTOP",
                    Style::default()
                        .fg(theme.logo_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" ", Style::default()),
            ])
            .alignment(Alignment::Left),
        );

    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Split into 4 columns: system info | CPU mini | MEM mini | load/uptime/procs
    let chunks = Layout::horizontal([
        Constraint::Percentage(30),
        Constraint::Percentage(22),
        Constraint::Percentage(22),
        Constraint::Percentage(26),
    ])
    .split(inner);

    // ─── Left: System info (responsive) ───────────────────────────
    // Compute available width for the system info column.
    // Priority of elements (last removed first):
    //   1. Hostname (always shown)
    //   2. OS name + version (hidden when tight)
    //   3. CPU brand (hidden first when space is limited)
    let avail = chunks[0].width as usize;

    let hostname_str = format!("{} ", system_info.hostname);
    let os_str = format!("{} {} ", system_info.os_name, system_info.os_version);
    let cpu_str = format!("🧠 {}", system_info.cpu_brand);

    // emoji "🧠" is 2 display columns wide, so account for that
    let cpu_display_len = cpu_str.len() + 1; // rough estimate for emoji width

    let mut spans = vec![Span::styled(
        hostname_str.clone(),
        Style::default().fg(theme.fg_highlight).bold(),
    )];

    let hostname_len = hostname_str.len();
    let os_len = os_str.len();

    // Show CPU brand only if everything fits
    if hostname_len + os_len + cpu_display_len <= avail {
        spans.push(Span::styled(
            os_str,
            Style::default().fg(theme.fg_dim),
        ));
        spans.push(Span::styled(
            cpu_str,
            Style::default().fg(theme.fg),
        ));
    } else if hostname_len + os_len <= avail {
        // Hide CPU brand, show OS
        spans.push(Span::styled(
            os_str,
            Style::default().fg(theme.fg_dim),
        ));
    }
    // Otherwise: only hostname is shown

    let sys_info = Paragraph::new(vec![Line::from(spans)]);
    frame.render_widget(sys_info, chunks[0]);

    // ─── CPU mini-bar ─────────────────────────────────────────────
    let cpu_val = global_cpu_history.back().copied().unwrap_or(0.0);
    let cpu_color = theme.cpu_color_for_percent(cpu_val);
    let cpu_bar_width = chunks[1].width.saturating_sub(12) as usize;
    let cpu_filled = (cpu_val / 100.0 * cpu_bar_width as f32) as usize;
    let cpu_empty = cpu_bar_width.saturating_sub(cpu_filled);
    let cpu_bar = Line::from(vec![
        Span::styled("CPU ", Style::default().fg(theme.fg_dim)),
        Span::styled("█".repeat(cpu_filled), Style::default().fg(cpu_color)),
        Span::styled("░".repeat(cpu_empty), Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!(" {cpu_val:5.1}%"),
            Style::default().fg(cpu_color).bold(),
        ),
    ]);
    frame.render_widget(Paragraph::new(cpu_bar), chunks[1]);

    // ─── MEM mini-bar ─────────────────────────────────────────────
    let mem_pct = if memory.total_bytes > 0 {
        (memory.used_bytes as f64 / memory.total_bytes as f64 * 100.0) as f32
    } else {
        0.0
    };
    let mem_color = theme.mem_color_for_percent(mem_pct);
    let mem_bar_width = chunks[2].width.saturating_sub(11) as usize;
    let mem_filled = (mem_pct / 100.0 * mem_bar_width as f32) as usize;
    let mem_empty = mem_bar_width.saturating_sub(mem_filled);
    let mem_bar = Line::from(vec![
        Span::styled("MEM ", Style::default().fg(theme.fg_dim)),
        Span::styled("█".repeat(mem_filled), Style::default().fg(mem_color)),
        Span::styled("░".repeat(mem_empty), Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!(" {mem_pct:4.0}%"),
            Style::default().fg(mem_color).bold(),
        ),
    ]);
    frame.render_widget(Paragraph::new(mem_bar), chunks[2]);

    // ─── Right: Load average + uptime + process count ─────────────
    let load_line = Line::from(vec![
        Span::styled(
            format!("{process_count}"),
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        // Processes and threads counted apart: the process table lists
        // processes, and a bare total would not match what it shows.
        Span::styled("p ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!("{thread_count}"),
            Style::default().fg(theme.fg_dim),
        ),
        Span::styled("t ", Style::default().fg(theme.fg_dim)),
        Span::styled("Load ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!(
                "{:.1} {:.1} {:.1}",
                load_average.one, load_average.five, load_average.fifteen
            ),
            Style::default().fg(theme.fg),
        ),
        Span::styled(" ⏱ ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format_uptime(uptime_secs),
            Style::default().fg(theme.fg_highlight),
        ),
    ]);
    frame.render_widget(
        Paragraph::new(load_line).alignment(Alignment::Right),
        chunks[3],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_uptime_in_header() {
        assert_eq!(format_uptime(90061), "1d 1h 1m");
    }

    #[test]
    fn test_mem_percent_calculation() {
        let mem = MemorySnapshot {
            total_bytes: 16_000_000_000,
            used_bytes: 8_000_000_000,
            ..Default::default()
        };
        let pct = mem.used_bytes as f64 / mem.total_bytes as f64 * 100.0;
        assert!((pct - 50.0).abs() < 0.1);
    }

    #[test]
    fn test_mem_percent_zero_total() {
        let mem = MemorySnapshot::default();
        let pct = if mem.total_bytes > 0 {
            (mem.used_bytes as f64 / mem.total_bytes as f64 * 100.0) as f32
        } else {
            0.0
        };
        assert_eq!(pct, 0.0);
    }

    /// Verify the responsive logic: when all three parts fit, all are shown.
    #[test]
    fn test_responsive_shows_all_when_wide_enough() {
        let hostname_str = "myhost ";
        let os_str = "Linux 6.1 ";
        let cpu_str = "X CPU";
        let cpu_display_len = cpu_str.len() + 1; // rough emoji width
        let avail = hostname_str.len() + os_str.len() + cpu_display_len + 5;

        // Mimic the render_header logic
        let mut shown = vec!["hostname"];
        if hostname_str.len() + os_str.len() + cpu_display_len <= avail {
            shown.push("os");
            shown.push("cpu");
        } else if hostname_str.len() + os_str.len() <= avail {
            shown.push("os");
        }

        assert_eq!(shown, vec!["hostname", "os", "cpu"]);
    }

    /// Verify CPU brand is hidden first when space is tight.
    #[test]
    fn test_responsive_hides_cpu_brand_first() {
        let hostname_str = "devbox ";
        let os_str = "Linux 6.1 ";
        let cpu_str = "AMD Ryzen 9 7950X";
        let cpu_display_len = cpu_str.len() + 1;
        // Just enough for hostname + os, but NOT cpu brand
        let avail = hostname_str.len() + os_str.len() + 2;

        let mut shown = vec!["hostname"];
        if hostname_str.len() + os_str.len() + cpu_display_len <= avail {
            shown.push("os");
            shown.push("cpu");
        } else if hostname_str.len() + os_str.len() <= avail {
            shown.push("os");
        }

        assert_eq!(shown, vec!["hostname", "os"]);
    }

    /// Verify only hostname is shown when the column is very narrow.
    #[test]
    fn test_responsive_shows_only_hostname_when_narrow() {
        let hostname_str = "devbox ";
        let os_str = "Ubuntu 24.04 LTS ";
        let cpu_str = "Intel i9-13900K";
        let cpu_display_len = cpu_str.len() + 1;
        // Barely enough for hostname only
        let avail = hostname_str.len() + 1;

        let mut shown = vec!["hostname"];
        if hostname_str.len() + os_str.len() + cpu_display_len <= avail {
            shown.push("os");
            shown.push("cpu");
        } else if hostname_str.len() + os_str.len() <= avail {
            shown.push("os");
        }

        assert_eq!(shown, vec!["hostname"]);
    }
}
