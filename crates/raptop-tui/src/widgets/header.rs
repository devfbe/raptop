//! # 🖥️ System Info Header Widget
//!
//! Renders the top bar with system info, hostname, uptime, and the raptop logo.

use std::collections::VecDeque;

use ratatui::{
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};

use raptop_core::models::{LoadAverage, SystemInfo};

use crate::theme::{format_uptime, Theme};

/// 🖥️ Render the system information header bar.
pub fn render_header(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    system_info: &SystemInfo,
    load_average: &LoadAverage,
    uptime_secs: u64,
    global_cpu_history: &VecDeque<f32>,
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

    // Split into 3 columns: system info | CPU mini | uptime/load
    let chunks = Layout::horizontal([
        Constraint::Percentage(40),
        Constraint::Percentage(30),
        Constraint::Percentage(30),
    ])
    .split(inner);

    // ─── Left: System info ────────────────────────────────────────
    let sys_info = Paragraph::new(vec![Line::from(vec![
        Span::styled(
            format!("{} ", system_info.hostname),
            Style::default().fg(theme.fg_highlight).bold(),
        ),
        Span::styled(
            format!("{} {} ", system_info.os_name, system_info.os_version),
            Style::default().fg(theme.fg_dim),
        ),
        Span::styled(
            format!("🧠 {}", system_info.cpu_brand),
            Style::default().fg(theme.fg),
        ),
    ])]);
    frame.render_widget(sys_info, chunks[0]);

    // ─── Middle: Mini CPU sparkline text ──────────────────────────
    let cpu_val = global_cpu_history.back().copied().unwrap_or(0.0);
    let cpu_color = theme.cpu_color_for_percent(cpu_val);
    let bar_width = chunks[1].width.saturating_sub(12) as usize;
    let filled = (cpu_val / 100.0 * bar_width as f32) as usize;
    let empty = bar_width.saturating_sub(filled);
    let cpu_bar = Line::from(vec![
        Span::styled("CPU ", Style::default().fg(theme.fg_dim)),
        Span::styled("█".repeat(filled), Style::default().fg(cpu_color)),
        Span::styled("░".repeat(empty), Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!(" {cpu_val:5.1}%"),
            Style::default().fg(cpu_color).bold(),
        ),
    ]);
    frame.render_widget(Paragraph::new(cpu_bar), chunks[1]);

    // ─── Right: Load average + uptime ─────────────────────────────
    let load_line = Line::from(vec![
        Span::styled("Load ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!(
                "{:.2} {:.2} {:.2}",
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
        chunks[2],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_uptime_in_header() {
        assert_eq!(format_uptime(90061), "1d 1h 1m");
    }
}
