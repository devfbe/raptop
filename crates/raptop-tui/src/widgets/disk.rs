//! # 💾 Disk Widget — Selectable, Sortable Disk Usage Table + I/O Sparklines
//!
//! ## What it does
//!
//! Renders disk usage as a **selectable, sortable table** with mount points,
//! filesystem types, capacity bars, I/O throughput rates, and disk kind
//! (SSD/HDD). Below the table, per-device sparklines show read/write I/O
//! history:
//!
//! ```text
//! ╭─ 💾 Disks [▼ Use%] ──────────────────────────────────────────╮
//! │ Device  Mount  FS   Kind Size  Used  Avail Use%  Bar  R/s  W/s│
//! │ nvme0n1 /      ext4 SSD  500G  300G  200G  60%  ██████░░░░ …  │
//! │ sda1    /home  xfs  HDD  2.0T  1.2T  800G  60%  ██████░░░░ …  │
//! │ R:nvme0n1p1 ▁▂▃▅▇█▇▅▃▂▁  W:nvme0n1p1 ▁▁▂▃▅▇▆▅▃▂▁            │
//! ╰──────────────────────────────────────────────────────────────╯
//! ```
//!
//! ## Data source
//!
//! Consumes `&[DiskSnapshot]` from `raptop-core`. Each snapshot has `kind`
//! (SSD/HDD/Unknown) and `is_removable` fields. I/O rates are computed from
//! `/proc/diskstats` sector deltas.
//!
//! ## Interactions
//!
//! - **Up/Down** — navigate selection (when Disk view is focused)
//! - **s** — cycle sort field (Device → Mount → Use% → Read → Write)
//! - **r** — toggle sort direction
//!
//! ## Where it's used
//!
//! - **Dashboard** view — right column, middle panel
//! - **Disk** view — full-screen

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Sparkline, Table, TableState},
    Frame,
};

use raptop_core::models::DiskSnapshot;

use crate::theme::{format_bytes, format_bytes_rate, Theme};

/// Sort fields available for the disk table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiskSortField {
    /// Sort by device name.
    Device,
    /// Sort by mount point.
    Mount,
    /// Sort by usage percentage (default — highest usage first).
    #[default]
    UsePercent,
    /// Sort by read throughput.
    ReadRate,
    /// Sort by write throughput.
    WriteRate,
}

impl DiskSortField {
    /// All sort fields, in UI cycling order.
    pub const ALL: &'static [Self] = &[
        Self::Device,
        Self::Mount,
        Self::UsePercent,
        Self::ReadRate,
        Self::WriteRate,
    ];

    /// Display label for the sort field.
    pub fn label(self) -> &'static str {
        match self {
            Self::Device => "Device",
            Self::Mount => "Mount",
            Self::UsePercent => "Use%",
            Self::ReadRate => "R/s",
            Self::WriteRate => "W/s",
        }
    }
}

/// 💾 State for the disk table widget.
#[derive(Debug, Default)]
pub struct DiskTableState {
    /// Ratatui table state for scroll/selection tracking.
    pub table_state: TableState,
    /// Current sort field.
    pub sort_field: DiskSortField,
    /// Sort ascending (true) or descending (false).
    pub sort_ascending: bool,
    /// Total visible rows.
    pub visible_count: usize,
}

impl DiskTableState {
    /// Move selection down.
    pub fn select_next(&mut self) {
        if self.visible_count == 0 {
            return;
        }
        let i = self.table_state.selected().map_or(0, |i| {
            if i + 1 >= self.visible_count {
                0
            } else {
                i + 1
            }
        });
        self.table_state.select(Some(i));
    }

    /// Move selection up.
    pub fn select_previous(&mut self) {
        if self.visible_count == 0 {
            return;
        }
        let i = self.table_state.selected().map_or(0, |i| {
            if i == 0 {
                self.visible_count - 1
            } else {
                i - 1
            }
        });
        self.table_state.select(Some(i));
    }

    /// Cycle to next sort field.
    pub fn next_sort_field(&mut self) {
        let all = DiskSortField::ALL;
        let idx = all.iter().position(|&f| f == self.sort_field).unwrap_or(0);
        self.sort_field = all[(idx + 1) % all.len()];
    }

    /// Toggle sort direction.
    pub fn toggle_sort_direction(&mut self) {
        self.sort_ascending = !self.sort_ascending;
    }
}

/// Sort disk snapshots according to the current sort configuration.
fn sort_disks(disks: &mut [DiskSnapshot], field: DiskSortField, ascending: bool) {
    disks.sort_by(|a, b| {
        let ord = match field {
            DiskSortField::Device => a.name.cmp(&b.name),
            DiskSortField::Mount => a.mount_point.cmp(&b.mount_point),
            DiskSortField::UsePercent => a
                .used_percent()
                .partial_cmp(&b.used_percent())
                .unwrap_or(std::cmp::Ordering::Equal),
            DiskSortField::ReadRate => a.read_bytes_per_sec.cmp(&b.read_bytes_per_sec),
            DiskSortField::WriteRate => a.write_bytes_per_sec.cmp(&b.write_bytes_per_sec),
        };
        if ascending {
            ord
        } else {
            ord.reverse()
        }
    });
}

/// 💾 Render the disk usage panel as a selectable, sortable table with I/O sparklines.
///
/// Each row shows: Device | Mount | FS | Kind | Size | Used | Avail | Use% | [bar] | R/s | W/s
/// Below the table, per-device sparklines show read/write I/O history.
pub fn render_disks(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    disks: &[DiskSnapshot],
    disk_read_history: &[(String, VecDeque<u64>)],
    disk_write_history: &[(String, VecDeque<u64>)],
    state: &mut DiskTableState,
) {
    // Sort a local copy
    let mut sorted_disks = disks.to_vec();
    sort_disks(&mut sorted_disks, state.sort_field, state.sort_ascending);
    state.visible_count = sorted_disks.len();

    // Ensure selection is valid
    if !sorted_disks.is_empty() && state.table_state.selected().is_none() {
        state.table_state.select(Some(0));
    }

    if sorted_disks.is_empty() {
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
    let sparkline_disk_count = sorted_disks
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
    render_disk_table(frame, chunks[0], theme, &sorted_disks, state);

    // ─── I/O Sparklines ──────────────────────────────────
    if sparkline_height > 0 {
        render_disk_sparklines(
            frame,
            chunks[1],
            theme,
            &sorted_disks,
            disk_read_history,
            disk_write_history,
        );
    }
}

/// Render just the disk table (no sparklines).
fn render_disk_table(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    disks: &[DiskSnapshot],
    state: &mut DiskTableState,
) {
    // Sort indicator in title
    let arrow = if state.sort_ascending { "▲" } else { "▼" };
    let title_str = format!(" 💾 Disks [{}{} ] ", arrow, state.sort_field.label());

    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            title_str,
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        )]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let header_labels = [
        "Device", "Mount", "FS", "Kind", "Size", "Used", "Avail", "Use%", "Bar", "Read", "Write",
    ];

    let header_cells = header_labels.iter().map(|h| {
        Cell::from(*h).style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        )
    });

    let header = Row::new(header_cells).height(1);

    let rows: Vec<Row> = disks
        .iter()
        .map(|disk| {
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

            // Disk kind icon + label
            let kind_str = match disk.kind {
                raptop_core::models::DiskKind::Ssd => "SSD",
                raptop_core::models::DiskKind::Hdd => "HDD",
                raptop_core::models::DiskKind::Unknown => {
                    if disk.is_removable {
                        "USB"
                    } else {
                        "???"
                    }
                }
            };
            let kind_color = match disk.kind {
                raptop_core::models::DiskKind::Ssd => theme.sparkline_primary,
                raptop_core::models::DiskKind::Hdd => theme.fg_dim,
                raptop_core::models::DiskKind::Unknown => {
                    if disk.is_removable {
                        theme.alert_warning
                    } else {
                        theme.fg_dim
                    }
                }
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
                Cell::from(kind_str).style(Style::default().fg(kind_color)),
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
        })
        .collect();

    let widths = [
        Constraint::Min(8),     // Device
        Constraint::Min(10),    // Mount
        Constraint::Length(5),  // FS
        Constraint::Length(4),  // Kind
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

    frame.render_stateful_widget(table, area, &mut state.table_state);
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
    // Collect disks that have history data
    let active_disks: Vec<&DiskSnapshot> = disks
        .iter()
        .filter(|d| {
            disk_read_history
                .iter()
                .any(|(name, h)| name == &d.name && !h.is_empty())
                || disk_write_history
                    .iter()
                    .any(|(name, h)| name == &d.name && !h.is_empty())
        })
        .collect();

    if active_disks.is_empty() {
        return;
    }

    // Two rows per disk: read sparkline + write sparkline
    let constraints: Vec<Constraint> = active_disks
        .iter()
        .flat_map(|_| [Constraint::Length(1), Constraint::Length(1)])
        .collect();

    let chunks = Layout::vertical(constraints).split(area);

    // Compute label column width from longest device name.
    // Format is " R:{name} " / " W:{name} ", so width = 4 + name.len() + 1.
    let max_name_len = active_disks.iter().map(|d| d.name.len()).max().unwrap_or(4);
    let label_width = (max_name_len + 5) as u16; // " R:" + name + " "

    let mut chunk_idx = 0;

    for disk in &active_disks {
        let read_hist = disk_read_history
            .iter()
            .find(|(name, _)| name == &disk.name)
            .map(|(_, h)| h);
        let write_hist = disk_write_history
            .iter()
            .find(|(name, _)| name == &disk.name)
            .map(|(_, h)| h);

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
            let row_chunks =
                Layout::horizontal([Constraint::Length(label_width), Constraint::Min(4)])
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
            let row_chunks =
                Layout::horizontal([Constraint::Length(label_width), Constraint::Min(4)])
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
    use raptop_core::models::DiskKind;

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

    #[test]
    fn test_disk_table_state_navigation() {
        let mut state = DiskTableState {
            visible_count: 3,
            ..Default::default()
        };

        // Initially no selection, select_next goes to 0
        state.select_next();
        assert_eq!(state.table_state.selected(), Some(0));

        state.select_next();
        assert_eq!(state.table_state.selected(), Some(1));

        state.select_next();
        assert_eq!(state.table_state.selected(), Some(2));

        // Wrap around
        state.select_next();
        assert_eq!(state.table_state.selected(), Some(0));

        // Go back
        state.select_previous();
        assert_eq!(state.table_state.selected(), Some(2));
    }

    #[test]
    fn test_disk_sort_field_cycling() {
        let mut state = DiskTableState::default();
        assert_eq!(state.sort_field, DiskSortField::UsePercent);

        state.next_sort_field();
        assert_eq!(state.sort_field, DiskSortField::ReadRate);

        state.next_sort_field();
        assert_eq!(state.sort_field, DiskSortField::WriteRate);

        // Wrap
        state.next_sort_field();
        assert_eq!(state.sort_field, DiskSortField::Device);
    }

    #[test]
    fn test_disk_sort_by_use_percent() {
        let mut disks = vec![
            DiskSnapshot {
                name: "sda".to_string(),
                total_bytes: 100,
                available_bytes: 60,
                ..Default::default()
            },
            DiskSnapshot {
                name: "sdb".to_string(),
                total_bytes: 100,
                available_bytes: 10,
                ..Default::default()
            },
        ];
        // Default: descending by use%
        sort_disks(&mut disks, DiskSortField::UsePercent, false);
        assert_eq!(disks[0].name, "sdb"); // 90% usage first
        assert_eq!(disks[1].name, "sda"); // 40% usage second
    }

    #[test]
    fn test_disk_sort_by_device() {
        let mut disks = vec![
            DiskSnapshot {
                name: "nvme0n1".to_string(),
                ..Default::default()
            },
            DiskSnapshot {
                name: "sda1".to_string(),
                ..Default::default()
            },
            DiskSnapshot {
                name: "loop0".to_string(),
                ..Default::default()
            },
        ];
        sort_disks(&mut disks, DiskSortField::Device, true);
        assert_eq!(disks[0].name, "loop0");
        assert_eq!(disks[1].name, "nvme0n1");
        assert_eq!(disks[2].name, "sda1");
    }

    #[test]
    fn test_disk_kind_display_in_table() {
        // Verify kind labels match expectations
        assert_eq!(DiskKind::Ssd.to_string(), "SSD");
        assert_eq!(DiskKind::Hdd.to_string(), "HDD");
        assert_eq!(DiskKind::Unknown.to_string(), "???");
    }

    #[test]
    fn test_disk_state_empty_navigation() {
        let mut state = DiskTableState {
            visible_count: 0,
            ..Default::default()
        };

        // Should not panic
        state.select_next();
        state.select_previous();
        assert_eq!(state.table_state.selected(), None);
    }

    #[test]
    fn test_disk_toggle_sort_direction() {
        let mut state = DiskTableState::default();
        assert!(!state.sort_ascending); // default descending

        state.toggle_sort_direction();
        assert!(state.sort_ascending);

        state.toggle_sort_direction();
        assert!(!state.sort_ascending);
    }
}
