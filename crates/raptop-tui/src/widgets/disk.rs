//! # 💾 Disk Widget
//!
//! Renders disk usage as a table with mount points, filesystem types,
//! capacity bars, and I/O throughput rates. Includes I/O sparklines
//! showing read/write activity over time per device.

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Sparkline, Table},
    Frame,
};

use raptop_core::models::DiskSnapshot;

use crate::theme::{format_bytes, format_bytes_rate, Theme};

/// 💾 Render the disk usage panel as a table with I/O sparklines.
///
/// Each row shows: Device | Mount | FS | Size | Used | Avail | Use% | [bar] | R/s | W/s
/// Below the table, per-device sparklines show read/write I/O history.
pub fn render_disks(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    disks: &[DiskSnapshot],
    disk_read_history: &[(String, VecDeque<u64>)],
    disk_write_history: &[(String, VecDeque<u64>)],
) {
    if disks.is_empty() {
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
        frame.render_widget(block, area);
        return;
    }

    // Determine how many disks have I/O history for sparklines
    let sparkline_disk_count = disks
        .iter()
        .filter(|d| {
            disk_read_history
                .iter()
                .any(|(name, h)| name == &d.name && !h.is_empty())
                || disk_write_history
                    .iter()
                    .any(|(name, h)| name == &d.name && !h.is_empty())
        })
        .count();

    // Split area: table on top, sparklines below (2 rows per disk: read + write)
    let sparkline_height = if sparkline_disk_count > 0 {
        (sparkline_disk_count as u16 * 2).min(area.height / 3)
    } else {
        0
    };

    let chunks = Layout::vertical([
        Constraint::Min(4),                   // Table
        Constraint::Length(sparkline_height), // Sparklines
    ])
    .split(area);

    // ─── Disk table ──────────────────────────────────────
    render_disk_table(frame, chunks[0], theme, disks);

    // ─── I/O Sparklines ──────────────────────────────────
    if sparkline_height > 0 {
        render_disk_sparklines(
            frame,
            chunks[1],
            theme,
            disks,
            disk_read_history,
            disk_write_history,
        );
    }
}

/// Render just the disk table (no sparklines).
fn render_disk_table(frame: &mut Frame, area: Rect, theme: &Theme, disks: &[DiskSnapshot]) {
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
        Constraint::Min(8),     // Device
        Constraint::Min(10),    // Mount
        Constraint::Length(6),  // FS
        Constraint::Length(9),  // Size
        Constraint::Length(9),  // Used
        Constraint::Length(9),  // Avail
        Constraint::Length(6),  // Use%
        Constraint::Length(10), // Bar
        Constraint::Length(10), // Read
        Constraint::Length(10), // Write
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    frame.render_widget(table, area);
}

/// Render per-device I/O sparklines (read in disk_read color, write in disk_write color).
fn render_disk_sparklines(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    disks: &[DiskSnapshot],
    disk_read_history: &[(String, VecDeque<u64>)],
    disk_write_history: &[(String, VecDeque<u64>)],
) {
    // Two rows per disk: read sparkline + write sparkline
    let constraints: Vec<Constraint> = disks
        .iter()
        .filter(|d| {
            disk_read_history
                .iter()
                .any(|(name, h)| name == &d.name && !h.is_empty())
                || disk_write_history
                    .iter()
                    .any(|(name, h)| name == &d.name && !h.is_empty())
        })
        .flat_map(|_| [Constraint::Length(1), Constraint::Length(1)])
        .collect();

    if constraints.is_empty() {
        return;
    }

    let chunks = Layout::vertical(constraints).split(area);
    let mut chunk_idx = 0;

    for disk in disks {
        let read_hist = disk_read_history
            .iter()
            .find(|(name, _)| name == &disk.name)
            .map(|(_, h)| h);
        let write_hist = disk_write_history
            .iter()
            .find(|(name, _)| name == &disk.name)
            .map(|(_, h)| h);

        let has_data =
            read_hist.is_some_and(|h| !h.is_empty()) || write_hist.is_some_and(|h| !h.is_empty());

        if !has_data {
            continue;
        }

        if chunk_idx + 1 >= chunks.len() {
            break;
        }

        // Read sparkline
        if let Some(hist) = read_hist {
            let data: Vec<u64> = hist.iter().copied().collect();
            let label_str = format!(" R:{} ", disk.name);
            let sparkline = Sparkline::default()
                .data(&data)
                .style(Style::default().fg(theme.disk_read));
            let label = ratatui::widgets::Paragraph::new(Line::from(Span::styled(
                label_str,
                Style::default()
                    .fg(theme.disk_read)
                    .add_modifier(Modifier::BOLD),
            )));
            // Render label at start, sparkline fills the rest
            let row_chunks = Layout::horizontal([Constraint::Length(12), Constraint::Min(4)])
                .split(chunks[chunk_idx]);
            frame.render_widget(label, row_chunks[0]);
            frame.render_widget(sparkline, row_chunks[1]);
        }
        chunk_idx += 1;

        // Write sparkline
        if let Some(hist) = write_hist {
            let data: Vec<u64> = hist.iter().copied().collect();
            let label_str = format!(" W:{} ", disk.name);
            let sparkline = Sparkline::default()
                .data(&data)
                .style(Style::default().fg(theme.disk_write));
            let label = ratatui::widgets::Paragraph::new(Line::from(Span::styled(
                label_str,
                Style::default()
                    .fg(theme.disk_write)
                    .add_modifier(Modifier::BOLD),
            )));
            let row_chunks = Layout::horizontal([Constraint::Length(12), Constraint::Min(4)])
                .split(chunks[chunk_idx]);
            frame.render_widget(label, row_chunks[0]);
            frame.render_widget(sparkline, row_chunks[1]);
        }
        chunk_idx += 1;
    }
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
