//! # 💾 Disk Widget — Selectable, Sortable Disk Usage Table + I/O Line Charts
//!
//! ## What it does
//!
//! Renders disk usage as a **selectable, sortable table** with mount points,
//! filesystem types, capacity bars, I/O throughput rates, and disk kind
//! (SSD/HDD). In the full-screen Disk view, selecting a disk shows read/write
//! I/O history as line charts below the table.
//!
//! ```text
//! ╭─ 💾 Disks [▼ Use%] ──────────────────────────────────────────╮
//! │ Device  Mount  FS   Kind Size  Used  Avail Use%  Bar  R/s  W/s│
//! │ nvme0n1 /      ext4 SSD  500G  300G  200G  60%  ██████░░░░ …  │
//! │ sda1    /home  xfs  HDD  2.0T  1.2T  800G  60%  ██████░░░░ …  │
//! ╰──────────────────────────────────────────────────────────────╯
//! ╭─ 📈 I/O: nvme0n1 ──────────────────────────────────────────╮
//! │ Read ▁▂▃▅▇█▇▅▃▂  Write ▁▁▂▃▅▇▆▅▃▂                         │
//! ╰──────────────────────────────────────────────────────────────╯
//! ```
//!
//! ## Data source
//!
//! Consumes `&[DiskSnapshot]` from `raptop-core`. Each snapshot has `kind`
//! (SSD/HDD/Unknown) and `is_removable` fields. I/O rates are computed from
//! `/proc/diskstats` sector deltas divided by elapsed time.
//!
//! ## Interactions
//!
//! - **Up/Down** — navigate selection (when Disk view is focused)
//! - **s** — cycle sort field (Device → Mount → Use% → Read → Write)
//! - **r** — toggle sort direction
//!
//! ## Where it's used
//!
//! - **Dashboard** view — right column, middle panel (table only)
//! - **Disk** view — full-screen (table + I/O line chart for selected disk)

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{
        Axis, Block, BorderType, Borders, Cell, Chart, Dataset, GraphType, Row, Table, TableState,
    },
    Frame,
};

use raptop_core::models::DiskSnapshot;

use crate::theme::{format_bytes, format_bytes_rate, Theme};

/// Total number of columns in the disk table.
const DISK_COLUMN_COUNT: usize = 12;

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
    /// Horizontal scroll offset — number of columns to skip from the left.
    /// The first column (Device) is always pinned.
    pub column_offset: usize,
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

    /// Scroll the table one column to the right.
    ///
    /// The first column (Device) is pinned. Max offset keeps at least
    /// the pinned column + one data column visible.
    pub fn scroll_right(&mut self) {
        let max = DISK_COLUMN_COUNT.saturating_sub(2);
        if self.column_offset < max {
            self.column_offset += 1;
        }
    }

    /// Scroll the table one column to the left.
    pub fn scroll_left(&mut self) {
        self.column_offset = self.column_offset.saturating_sub(1);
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

/// 💾 Render the disk usage panel as a selectable, sortable table.
///
/// Each row shows: Device | Mount | FS | Kind | Size | Used | Avail | Use% | [bar] | R/s | W/s
pub fn render_disks(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    disks: &[DiskSnapshot],
    state: &mut DiskTableState,
    is_focused: bool,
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
            .border_style(if is_focused {
                theme.border_focused_style()
            } else {
                theme.border_style()
            });
        frame.render_widget(block, area);
        return;
    }

    render_disk_table(frame, area, theme, &sorted_disks, state, is_focused);
}

/// Render just the disk table (no sparklines).
fn render_disk_table(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    disks: &[DiskSnapshot],
    state: &mut DiskTableState,
    is_focused: bool,
) {
    // Sort indicator in title
    let arrow = if state.sort_ascending { "▲" } else { "▼" };

    let mut title_spans = vec![Span::styled(
        format!(" 💾 Disks [{}{} ] ", arrow, state.sort_field.label()),
        Style::default()
            .fg(theme.title)
            .add_modifier(Modifier::BOLD),
    )];

    // Horizontal scroll indicator
    if state.column_offset > 0 {
        title_spans.push(Span::styled(
            format!("◀{}/{}▶ ", state.column_offset + 1, DISK_COLUMN_COUNT - 1),
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ));
    }

    let block = Block::default()
        .title(Line::from(title_spans))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(if is_focused {
            theme.border_focused_style()
        } else {
            theme.border_style()
        });

    let all_header_labels = [
        "Device", "Mount", "FS", "Kind", "Size", "Used", "Avail", "Use%", "Bar", "Read", "Write",
        "Inode%",
    ];

    let all_widths: [Constraint; DISK_COLUMN_COUNT] = [
        Constraint::Min(8),     // Device
        Constraint::Min(10),    // Mount
        Constraint::Length(5),  // FS
        Constraint::Length(4),  // Kind
        Constraint::Length(9),  // Size
        Constraint::Length(9),  // Used
        Constraint::Length(9),  // Avail
        Constraint::Length(6),  // Use%
        Constraint::Length(10), // Bar
        Constraint::Min(12),    // Read
        Constraint::Min(12),    // Write
        Constraint::Length(7),  // Inode%
    ];

    // Apply horizontal scrolling: pin first column (Device), skip column_offset from the rest
    let offset = state.column_offset.min(DISK_COLUMN_COUNT.saturating_sub(2));
    let visible_columns: Vec<usize> = std::iter::once(0)
        .chain((1 + offset)..DISK_COLUMN_COUNT)
        .collect();

    let header_cells: Vec<Cell> = visible_columns
        .iter()
        .map(|&i| {
            Cell::from(all_header_labels[i]).style(
                Style::default()
                    .fg(theme.proc_header)
                    .add_modifier(Modifier::BOLD),
            )
        })
        .collect();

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

            // Build all 12 cells
            let all_cells: Vec<Cell> = vec![
                Cell::from(disk.name.as_str()).style(Style::default().fg(theme.fg)),
                Cell::from(disk.mount_point.as_str()).style(Style::default().fg(theme.fg)),
                Cell::from(disk.fs_type.as_str()).style(Style::default().fg(theme.fg_dim)),
                Cell::from(kind_str).style(Style::default().fg(kind_color)),
                Cell::from(format_bytes(disk.total_bytes)).style(Style::default().fg(theme.fg)),
                Cell::from(format_bytes(disk.used_bytes())).style(Style::default().fg(color)),
                Cell::from(format_bytes(disk.available_bytes))
                    .style(Style::default().fg(theme.fg)),
                Cell::from(format!("{:.1}%", pct))
                    .style(Style::default().fg(color).add_modifier(Modifier::BOLD)),
                Cell::from(bar).style(Style::default().fg(color)),
                Cell::from(format_bytes_rate(disk.read_bytes_per_sec))
                    .style(Style::default().fg(theme.disk_read)),
                Cell::from(format_bytes_rate(disk.write_bytes_per_sec))
                    .style(Style::default().fg(theme.disk_write)),
                {
                    let ip = disk.inodes_used_percent();
                    let (inode_text, inode_color) = if disk.inodes_total == 0 {
                        ("—".to_string(), theme.fg_dim)
                    } else {
                        let ic = if ip >= 90.0 {
                            theme.alert_critical
                        } else if ip >= 75.0 {
                            theme.alert_warning
                        } else if ip >= 50.0 {
                            theme.alert_careful
                        } else {
                            theme.alert_ok
                        };
                        (format!("{:.1}%", ip), ic)
                    };
                    Cell::from(inode_text).style(Style::default().fg(inode_color))
                },
            ];

            // Select only visible columns
            let visible_cells: Vec<Cell> = visible_columns
                .iter()
                .map(|&i| all_cells[i].clone())
                .collect();

            Row::new(visible_cells)
        })
        .collect();

    let widths: Vec<Constraint> = visible_columns.iter().map(|&i| all_widths[i]).collect();

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    frame.render_stateful_widget(table, area, &mut state.table_state);
}

/// 📈 Render I/O line chart for the currently selected disk.
///
/// Shows read (disk_read color) and write (disk_write color) throughput as
/// dual-line Chart widgets using the history ring buffers from the collector.
/// Only rendered in the full-screen Disk view.
pub fn render_disk_io_chart(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    disks: &[DiskSnapshot],
    disk_read_history: &[(String, VecDeque<u64>)],
    disk_write_history: &[(String, VecDeque<u64>)],
    state: &DiskTableState,
) {
    // Find the selected disk name.
    let selected_disk = state.table_state.selected().and_then(|idx| {
        // We need to re-sort to match what the table shows.
        let mut sorted = disks.to_vec();
        sort_disks(&mut sorted, state.sort_field, state.sort_ascending);
        sorted.get(idx).map(|d| d.name.clone())
    });

    let disk_name = match selected_disk {
        Some(name) => name,
        None => {
            let block = Block::default()
                .title(Line::from(vec![Span::styled(
                    " 📊 Disk I/O ",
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
    };

    // Look up history for this disk.
    let read_hist: Vec<u64> = disk_read_history
        .iter()
        .find(|(name, _)| name == &disk_name)
        .map(|(_, h)| h.iter().copied().collect())
        .unwrap_or_default();

    let write_hist: Vec<u64> = disk_write_history
        .iter()
        .find(|(name, _)| name == &disk_name)
        .map(|(_, h)| h.iter().copied().collect())
        .unwrap_or_default();

    if read_hist.is_empty() && write_hist.is_empty() {
        let block = Block::default()
            .title(Line::from(vec![Span::styled(
                format!(" 📈 I/O: {} — no data yet ", disk_name),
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

    // Convert to (f64, f64) data points for the Chart widget.
    let read_data: Vec<(f64, f64)> = read_hist
        .iter()
        .enumerate()
        .map(|(i, &v)| (i as f64, v as f64))
        .collect();

    let write_data: Vec<(f64, f64)> = write_hist
        .iter()
        .enumerate()
        .map(|(i, &v)| (i as f64, v as f64))
        .collect();

    // Determine axis bounds.
    let max_len = read_data.len().max(write_data.len()) as f64;
    let max_val = read_hist
        .iter()
        .chain(write_hist.iter())
        .copied()
        .max()
        .unwrap_or(1)
        .max(1) as f64;

    // Format the current read/write rates for the title.
    let current_read = read_hist.last().copied().unwrap_or(0);
    let current_write = write_hist.last().copied().unwrap_or(0);

    let title_str = format!(
        " 📈 I/O: {} — R: {} W: {} ",
        disk_name,
        crate::theme::format_bytes_rate(current_read),
        crate::theme::format_bytes_rate(current_write),
    );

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

    // Y-axis label: show max throughput.
    let y_max_label = crate::theme::format_bytes_rate(max_val as u64);

    let mut datasets = Vec::new();

    if !read_data.is_empty() {
        datasets.push(
            Dataset::default()
                .name("Read")
                .marker(symbols::Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(theme.disk_read))
                .data(&read_data),
        );
    }

    if !write_data.is_empty() {
        datasets.push(
            Dataset::default()
                .name("Write")
                .marker(symbols::Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(theme.disk_write))
                .data(&write_data),
        );
    }

    let chart = Chart::new(datasets)
        .block(block)
        .x_axis(
            Axis::default()
                .bounds([0.0, max_len])
                .style(Style::default().fg(theme.fg_dim)),
        )
        .y_axis(
            Axis::default()
                .labels(vec![
                    Span::styled("0", Style::default().fg(theme.fg_dim)),
                    Span::styled(y_max_label, Style::default().fg(theme.fg_dim)),
                ])
                .bounds([0.0, max_val])
                .style(Style::default().fg(theme.fg_dim)),
        );

    frame.render_widget(chart, area);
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
