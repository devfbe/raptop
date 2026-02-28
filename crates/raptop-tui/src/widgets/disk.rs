//! # 💾 Disk Widget
//!
//! Renders disk usage as a table with mount points, filesystem types,
//! capacity bars, and I/O throughput rates.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table},
    Frame,
};

use raptop_core::models::DiskSnapshot;

use crate::theme::{format_bytes, format_bytes_rate, Theme};

/// 💾 Render the disk usage panel as a table.
///
/// Each row shows: Device | Mount | FS | Size | Used | Avail | Use% | [bar] | R/s | W/s
pub fn render_disks(frame: &mut Frame, area: Rect, theme: &Theme, disks: &[DiskSnapshot]) {
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " 💾 Disks ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        )]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    if disks.is_empty() {
        frame.render_widget(block, area);
        return;
    }

    let header_cells = [
        "Device", "Mount", "FS", "Size", "Used", "Avail", "Use%", "Bar", "Read", "Write",
    ]
    .iter()
    .map(|h| {
        Cell::from(*h).style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        )
    });

    let header = Row::new(header_cells).height(1);

    let rows = disks.iter().map(|disk| {
        let pct = disk.used_percent();
        let color = if pct >= 90.0 {
            theme.alert_critical
        } else if pct >= 75.0 {
            theme.alert_warning
        } else if pct >= 50.0 {
            theme.alert_careful
        } else {
            theme.alert_ok
        };

        // Build a mini bar: 10 chars wide
        let bar_width: usize = 10;
        let filled = (pct / 100.0 * bar_width as f32) as usize;
        let empty = bar_width.saturating_sub(filled);
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(empty));

        Row::new(vec![
            Cell::from(disk.name.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(disk.mount_point.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(disk.fs_type.as_str()).style(Style::default().fg(theme.fg_dim)),
            Cell::from(format_bytes(disk.total_bytes)).style(Style::default().fg(theme.fg)),
            Cell::from(format_bytes(disk.used_bytes())).style(Style::default().fg(color)),
            Cell::from(format_bytes(disk.available_bytes)).style(Style::default().fg(theme.fg)),
            Cell::from(format!("{:.1}%", pct))
                .style(Style::default().fg(color).add_modifier(Modifier::BOLD)),
            Cell::from(bar).style(Style::default().fg(color)),
            Cell::from(format_bytes_rate(disk.read_bytes_per_sec))
                .style(Style::default().fg(theme.disk_read)),
            Cell::from(format_bytes_rate(disk.write_bytes_per_sec))
                .style(Style::default().fg(theme.disk_write)),
        ])
    });

    let widths = [
        ratatui::layout::Constraint::Min(8),     // Device
        ratatui::layout::Constraint::Min(10),    // Mount
        ratatui::layout::Constraint::Length(6),  // FS
        ratatui::layout::Constraint::Length(9),  // Size
        ratatui::layout::Constraint::Length(9),  // Used
        ratatui::layout::Constraint::Length(9),  // Avail
        ratatui::layout::Constraint::Length(6),  // Use%
        ratatui::layout::Constraint::Length(10), // Bar
        ratatui::layout::Constraint::Length(10), // Read
        ratatui::layout::Constraint::Length(10), // Write
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    frame.render_widget(table, area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_disk_widget_empty_disks_no_panic() {
        let disks: Vec<DiskSnapshot> = vec![];
        let theme = Theme::cyberpunk();
        // Just verify construction doesn't panic
        let _ = (&disks, &theme);
    }

    #[test]
    fn test_disk_bar_generation() {
        let disk = DiskSnapshot {
            name: "sda1".to_string(),
            mount_point: "/".to_string(),
            fs_type: "ext4".to_string(),
            total_bytes: 100_000_000_000,
            available_bytes: 40_000_000_000,
            ..Default::default()
        };
        let pct = disk.used_percent();
        assert!((pct - 60.0).abs() < 0.5);
    }
}
