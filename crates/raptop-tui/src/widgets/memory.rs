//! # 🧮 Memory Widget
//!
//! Renders RAM and swap usage with color-coded gauges and sparklines.

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Gauge, Sparkline},
    Frame,
};

use raptop_core::models::MemorySnapshot;

use crate::theme::{format_bytes, Theme};

/// 🧮 Render the memory and swap panel.
pub fn render_memory(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    memory: &MemorySnapshot,
    memory_history: &VecDeque<f32>,
) {
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " 🧮 Memory ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        )]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let chunks = Layout::vertical([
        Constraint::Length(1), // RAM label
        Constraint::Length(1), // RAM gauge
        Constraint::Length(1), // Swap label
        Constraint::Length(1), // Swap gauge
        Constraint::Min(2),    // Sparkline
    ])
    .split(inner);

    // ─── RAM ──────────────────────────────────────────────────────
    let ram_percent = memory.used_percent();
    let ram_color = if ram_percent >= 90.0 {
        theme.alert_critical
    } else if ram_percent >= 70.0 {
        theme.alert_warning
    } else {
        theme.mem_used
    };

    let ram_label = Line::from(vec![
        Span::styled("RAM  ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!(
                "{} / {}",
                format_bytes(memory.used_bytes),
                format_bytes(memory.total_bytes)
            ),
            Style::default().fg(theme.fg),
        ),
        Span::styled(
            format!("  ({:.1}%)", ram_percent),
            Style::default().fg(ram_color).add_modifier(Modifier::BOLD),
        ),
    ]);
    frame.render_widget(ratatui::widgets::Paragraph::new(ram_label), chunks[0]);

    let ram_gauge = Gauge::default()
        .gauge_style(Style::default().fg(ram_color).bg(theme.mem_free))
        .ratio(f64::from(ram_percent) / 100.0)
        .label("");

    frame.render_widget(ram_gauge, chunks[1]);

    // ─── Swap ─────────────────────────────────────────────────────
    let swap_percent = memory.swap_used_percent();
    let swap_color = if swap_percent >= 80.0 {
        theme.alert_critical
    } else if swap_percent >= 50.0 {
        theme.alert_warning
    } else {
        theme.swap_used
    };

    let swap_label = Line::from(vec![
        Span::styled("Swap ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!(
                "{} / {}",
                format_bytes(memory.swap_used_bytes),
                format_bytes(memory.swap_total_bytes)
            ),
            Style::default().fg(theme.fg),
        ),
        Span::styled(
            format!("  ({:.1}%)", swap_percent),
            Style::default().fg(swap_color).add_modifier(Modifier::BOLD),
        ),
    ]);
    frame.render_widget(ratatui::widgets::Paragraph::new(swap_label), chunks[2]);

    let swap_gauge = Gauge::default()
        .gauge_style(Style::default().fg(swap_color).bg(theme.mem_free))
        .ratio(f64::from(swap_percent) / 100.0)
        .label("");

    frame.render_widget(swap_gauge, chunks[3]);

    // ─── Memory history sparkline ─────────────────────────────────
    let spark_data: Vec<u64> = memory_history.iter().map(|&v| v as u64).collect();
    let spark = Sparkline::default()
        .data(&spark_data)
        .max(100)
        .style(Style::default().fg(theme.sparkline_primary));

    frame.render_widget(spark, chunks[4]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_bytes_in_memory_widget() {
        assert_eq!(format_bytes(8_589_934_592), "8.0 GiB");
    }
}
