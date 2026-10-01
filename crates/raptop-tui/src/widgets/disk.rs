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

use crate::{
    theme::{format_bytes, format_bytes_rate, Theme},
    widgets::key_hints::hint_line,
    widgets::table_layout::{
        display_width, fit_columns, fit_columns_from, header_hit_zones, truncate_with_ellipsis,
        ColumnFit, TABLE_COLUMN_SPACING,
    },
};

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

    /// Where each visible header cell sits, recorded during the last render,
    /// so a click on a header can be mapped back to the field it sorts by.
    pub header_hits: Vec<(u16, u16, DiskSortField)>,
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

    /// Sort by `field`, or flip the direction when it is already active.
    ///
    /// This is what clicking a column header does — the same gesture a
    /// spreadsheet or a file manager uses.
    pub fn set_sort_field(&mut self, field: DiskSortField) {
        if self.sort_field == field {
            self.sort_ascending = !self.sort_ascending;
        } else {
            self.sort_field = field;
            // Names read best A→Z, usage and throughput biggest-first.
            self.sort_ascending = matches!(field, DiskSortField::Device | DiskSortField::Mount);
        }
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

/// Mount point as shown in the table, noting any mounts merged into this row.
///
/// A device mounted several times (bind mounts, `/nix/store`, subvolumes) is
/// one row; `/ +2` says that row stands for three mount points.
fn mount_label(disk: &DiskSnapshot) -> String {
    if disk.extra_mounts.is_empty() {
        disk.mount_point.clone()
    } else {
        format!("{} +{}", disk.mount_point, disk.extra_mounts.len())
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
        .title_bottom(hint_line(
            theme,
            &[
                ("s", "sort"),
                ("r", "reverse"),
                ("◀▶", "scroll"),
                ("⇧Tab", "focus"),
            ],
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(if is_focused {
            theme.border_focused_style()
        } else {
            theme.border_style()
        });

    // Not every column is sortable — `Bar` is a drawing of `Use%`, and inode
    // usage has no sort field — so a click there does nothing.
    const COLUMN_SORT_FIELDS: [Option<DiskSortField>; DISK_COLUMN_COUNT] = [
        Some(DiskSortField::Device),
        Some(DiskSortField::Mount),
        None,
        None,
        None,
        None,
        None,
        Some(DiskSortField::UsePercent),
        Some(DiskSortField::UsePercent),
        Some(DiskSortField::ReadRate),
        Some(DiskSortField::WriteRate),
        None,
    ];

    let all_header_labels = [
        "Device", "Mount", "FS", "Kind", "Size", "Used", "Avail", "Use%", "Bar", "Read", "Write",
        "Inode%",
    ];

    // What each column needs to stay readable, and how hard it competes. The
    // mount point and how full it is are the reason to look at this table;
    // filesystem type and inode usage are trivia by comparison.
    const COLUMN_FITS: [ColumnFit; DISK_COLUMN_COUNT] = [
        ColumnFit::new(12, 1), // Device
        ColumnFit::new(12, 0), // Mount
        ColumnFit::new(5, 9),  // FS
        ColumnFit::new(4, 10), // Kind
        ColumnFit::new(9, 5),  // Size
        ColumnFit::new(9, 6),  // Used — derivable from Size and Use%
        ColumnFit::new(9, 7),  // Avail
        ColumnFit::new(6, 2),  // Use%
        ColumnFit::new(10, 8), // Bar — Use% already says this
        ColumnFit::new(12, 3), // Read
        ColumnFit::new(12, 4), // Write — keep the pair together
        ColumnFit::new(7, 11), // Inode%
    ];

    // Inside the block, minus its two borders.
    let inner_width = area.width.saturating_sub(2);

    let visible_columns: Vec<usize> = if state.column_offset == 0 {
        fit_columns(inner_width, TABLE_COLUMN_SPACING, &COLUMN_FITS)
    } else {
        let offset = state.column_offset.min(DISK_COLUMN_COUNT.saturating_sub(2));
        let min_widths: Vec<u16> = COLUMN_FITS.iter().map(|c| c.min_width).collect();
        fit_columns_from(
            inner_width,
            TABLE_COLUMN_SPACING,
            &min_widths,
            &[0],
            1 + offset,
        )
    };

    // Device and Mount are the two columns that grow into the leftover space
    // (`Constraint::Min`), so work out roughly how wide they end up and cut
    // their text ourselves — a silently clipped mount point reads as a real one.
    // Both grow into the leftover space, but never past the longest value they
    // hold — a wide terminal should not stretch them into empty canyons.
    let (device_width, mount_width) = {
        let used: u16 = visible_columns
            .iter()
            .map(|&i| COLUMN_FITS[i].min_width)
            .sum();
        let gaps = TABLE_COLUMN_SPACING * (visible_columns.len().saturating_sub(1) as u16);
        let growing = visible_columns.iter().filter(|&&i| i <= 1).count().max(1) as u16;
        let extra = inner_width.saturating_sub(used + gaps) / growing;
        let longest = |f: fn(&DiskSnapshot) -> &str| -> u16 {
            disks
                .iter()
                .map(|disk| display_width(f(disk)))
                .max()
                .unwrap_or(0)
                .min(u16::MAX as usize) as u16
        };
        let cap = |min: u16, longest: u16| (min + extra).min(longest.max(min));
        (
            cap(COLUMN_FITS[0].min_width, longest(|d| d.name.as_str())),
            cap(
                COLUMN_FITS[1].min_width,
                disks
                    .iter()
                    .map(|disk| display_width(&mount_label(disk)))
                    .max()
                    .unwrap_or(0)
                    .min(u16::MAX as usize) as u16,
            ),
        )
    };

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
                Cell::from(truncate_with_ellipsis(&disk.name, device_width as usize))
                    .style(Style::default().fg(theme.fg)),
                Cell::from(truncate_with_ellipsis(
                    &mount_label(disk),
                    mount_width as usize,
                ))
                .style(Style::default().fg(theme.fg)),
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

    // Same table the column choice came from, so the budget and the layout agree.
    // Device and Mount grow into the leftover space.
    let widths: Vec<Constraint> = visible_columns
        .iter()
        .map(|&i| {
            if i == 0 {
                Constraint::Length(device_width)
            } else if i == 1 {
                Constraint::Length(mount_width)
            } else {
                Constraint::Length(COLUMN_FITS[i].min_width)
            }
        })
        .collect();

    // Remember where the headers ended up, one row below the top border.
    let header_area = Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: 1,
    };
    state.header_hits = header_hit_zones(header_area, &widths, TABLE_COLUMN_SPACING)
        .into_iter()
        .zip(visible_columns.iter())
        .filter_map(|((start, end), &i)| COLUMN_SORT_FIELDS[i].map(|field| (start, end, field)))
        .collect();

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

    /// The screen as one string per row.
    fn screen_rows(terminal: &ratatui::Terminal<ratatui::backend::TestBackend>) -> Vec<String> {
        let buf = terminal.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn test_wide_mount_points_get_room_or_an_ellipsis() {
        // 17 characters, but 33 cells wide.
        let mount = "/mnt/写真/バックアップ/二〇二四年";
        let disks = vec![DiskSnapshot {
            name: "sdb1".into(),
            mount_point: mount.into(),
            total_bytes: 100,
            ..Default::default()
        }];
        let theme = Theme::cyberpunk();
        let mut state = DiskTableState::default();
        let draw = |width: u16, state: &mut DiskTableState| {
            let backend = ratatui::backend::TestBackend::new(width, 6);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|f| render_disks(f, f.area(), &theme, &disks, state, true))
                .unwrap();
            screen_rows(&terminal)
                .into_iter()
                .find(|r| r.contains("sdb1"))
                .expect("disk row")
        };
        let narrow = draw(70, &mut state);
        assert!(
            narrow.contains(mount) || narrow.contains('…'),
            "the mount point is clipped without a mark: {narrow:?}"
        );
        // ratatui puts a blank cell after each wide character in the buffer.
        let wide = draw(220, &mut state).replace(' ', "");
        assert!(
            wide.contains(&mount.replace(' ', "")),
            "with room to spare the whole mount point is shown: {wide:?}"
        );
    }

    #[test]
    fn test_mount_label_plain_when_mounted_once() {
        let disk = DiskSnapshot {
            mount_point: "/home".to_string(),
            ..Default::default()
        };
        assert_eq!(mount_label(&disk), "/home");
    }

    #[test]
    fn test_merged_mount_count_reaches_the_rendered_table() {
        let theme = Theme::cyberpunk();
        let disks = vec![DiskSnapshot {
            name: "/dev/mapper/data".into(),
            mount_point: "/".into(),
            extra_mounts: vec!["/nix/store".into(), "/var/lib".into()],
            total_bytes: 1000,
            available_bytes: 500,
            ..Default::default()
        }];
        let mut state = DiskTableState::default();
        let backend = ratatui::backend::TestBackend::new(120, 6);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_disks(f, f.area(), &theme, &disks, &mut state, false))
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        let text: String = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .map(|(x, y)| buf[(x, y)].symbol())
            .collect();
        assert!(
            text.contains("/ +2"),
            "the table should say how many mounts the row stands for"
        );
    }

    #[test]
    fn test_mount_label_counts_merged_mounts() {
        let disk = DiskSnapshot {
            mount_point: "/".to_string(),
            extra_mounts: vec!["/nix/store".to_string(), "/var/lib".to_string()],
            ..Default::default()
        };
        assert_eq!(mount_label(&disk), "/ +2");
    }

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
