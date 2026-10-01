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

use crate::{
    theme::{format_uptime, Theme},
    widgets::table_layout::display_width,
};

/// 🖥️ Render the system information header bar.
///
/// How much of the hostname / OS / CPU summary the header has room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InfoParts {
    /// Just the hostname, which is always shown.
    HostnameOnly,
    /// Hostname and OS.
    HostnameAndOs,
    /// Hostname, OS and CPU brand.
    All,
}

/// Decide which parts fit into `avail` cells. The CPU brand goes first,
/// then the OS. Measured in display cells: a CJK hostname takes two per
/// character, the 🧠 in front of the CPU brand two as well.
fn info_parts_that_fit(hostname: &str, os: &str, cpu: &str, avail: usize) -> InfoParts {
    let host_and_os = display_width(hostname) + display_width(os);
    if host_and_os + display_width(cpu) <= avail {
        InfoParts::All
    } else if host_and_os <= avail {
        InfoParts::HostnameAndOs
    } else {
        InfoParts::HostnameOnly
    }
}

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

    let parts = info_parts_that_fit(&hostname_str, &os_str, &cpu_str, avail);
    let mut spans = vec![Span::styled(
        hostname_str,
        Style::default().fg(theme.fg_highlight).bold(),
    )];
    if parts != InfoParts::HostnameOnly {
        spans.push(Span::styled(os_str, Style::default().fg(theme.fg_dim)));
    }
    if parts == InfoParts::All {
        spans.push(Span::styled(cpu_str, Style::default().fg(theme.fg)));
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
        Span::styled(format!("{thread_count}"), Style::default().fg(theme.fg_dim)),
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

    #[test]
    fn test_responsive_shows_all_when_wide_enough() {
        let parts = info_parts_that_fit("myhost ", "Linux 6.1 ", "🧠 X CPU", 40);
        assert_eq!(parts, InfoParts::All);
    }

    #[test]
    fn test_responsive_hides_cpu_brand_first() {
        // 7 + 10 cells for hostname and OS, 20 more for the CPU brand.
        let parts = info_parts_that_fit("devbox ", "Linux 6.1 ", "🧠 AMD Ryzen 9 7950X", 19);
        assert_eq!(parts, InfoParts::HostnameAndOs);
        let parts = info_parts_that_fit("devbox ", "Linux 6.1 ", "🧠 AMD Ryzen 9 7950X", 37);
        assert_eq!(parts, InfoParts::All, "exactly enough room");
    }

    #[test]
    fn test_responsive_shows_only_hostname_when_narrow() {
        let parts = info_parts_that_fit("devbox ", "Ubuntu 24.04 LTS ", "🧠 Intel i9-13900K", 8);
        assert_eq!(parts, InfoParts::HostnameOnly);
    }

    #[test]
    fn test_responsive_measures_display_cells_not_bytes() {
        // "サーバー " is 13 bytes but 9 cells; "🧠 x" is 6 bytes, 4 cells.
        let parts = info_parts_that_fit("サーバー ", "Linux ", "🧠 x", 19);
        assert_eq!(parts, InfoParts::All);
    }
}
