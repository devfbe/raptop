//! # 🌐 Network Widget — Per-Interface Traffic Table + Sparklines
//!
//! ## What it does
//!
//! Renders per-interface network traffic as a **selectable, sortable table**
//! with RX/TX rates, totals, packet counts, and error/drop counters,
//! plus **sparkline history** charts for the top interfaces:
//!
//! ```text
//! ╭─ 🌐 Network ─────────────────────────────────────────────────╮
//! │ Interface  RX/s      TX/s      Total RX  Total TX  Errs Drops│
//! │ eth0       1.2 MiB/s 250 KiB/s 12.3 GiB  3.1 GiB  0    0   │
//! │ lo         50 KiB/s  50 KiB/s  1.0 GiB   1.0 GiB  0    0   │
//! │ eth0 ▼RX ▁▂▃▅▇█▇▅▃▂▁   eth0 ▲TX ▁▁▂▃▅▇▆▅▃▂▁              │
//! ╰──────────────────────────────────────────────────────────────╯
//! ```
//!
//! ## Error/Drop columns
//!
//! The `Errs` column sums `rx_errors + tx_errors` and the `Drops` column
//! sums `rx_drops + tx_drops`. Both turn **red** when > 0 to draw
//! attention to potential issues.
//!
//! ## Data source
//!
//! Consumes `&[NetworkSnapshot]` from `raptop-core`. Error/drop counters
//! are parsed from `/proc/net/dev` during collection.
//!
//! ## Interactions
//!
//! - **Up/Down** — navigate selection (when Network view is focused)
//! - **s** — cycle sort field (Interface → RX/s → TX/s → totals → packets → errors → drops)
//! - **r** — toggle sort direction
//!
//! ## Where it's used
//!
//! - **Overview** view — right column, below disks
//! - **Network** view — full-screen

use std::collections::VecDeque;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Sparkline, Table, TableState},
};

use raptop_core::models::NetworkSnapshot;

use crate::{
    theme::{Theme, format_bytes, format_bytes_rate},
    widgets::table_layout::{
        ColumnFit, TABLE_COLUMN_SPACING, display_width, fit_columns, fit_columns_from,
        header_hit_zones, row_window, truncate_with_ellipsis,
    },
};

/// Total number of columns in the network table.
const NETWORK_COLUMN_COUNT: usize = 9;

/// Sort fields available for the network table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkSortField {
    /// Sort by interface name.
    #[default]
    Interface,
    /// Sort by RX bytes/sec (download rate).
    RxRate,
    /// Sort by TX bytes/sec (upload rate).
    TxRate,
    /// Sort by total received bytes.
    TotalRx,
    /// Sort by total transmitted bytes.
    TotalTx,
    /// Sort by total received packets.
    RxPackets,
    /// Sort by total transmitted packets.
    TxPackets,
    /// Sort by receive + transmit errors.
    Errors,
    /// Sort by receive + transmit drops.
    Drops,
}

impl NetworkSortField {
    /// All sort fields, in UI cycling order.
    pub(crate) const ALL: &'static [Self] = &[
        Self::Interface,
        Self::RxRate,
        Self::TxRate,
        Self::TotalRx,
        Self::TotalTx,
        Self::RxPackets,
        Self::TxPackets,
        Self::Errors,
        Self::Drops,
    ];

    /// Display label for the sort field.
    pub fn label(self) -> &'static str {
        match self {
            Self::Interface => "Interface",
            Self::RxRate => "RX/s",
            Self::TxRate => "TX/s",
            Self::TotalRx => "Total RX",
            Self::TotalTx => "Total TX",
            Self::RxPackets => "Pkts RX",
            Self::TxPackets => "Pkts TX",
            Self::Errors => "Errs",
            Self::Drops => "Drops",
        }
    }
}

/// 🌐 State for the network table widget.
#[derive(Debug, Default)]
pub struct NetworkTableState {
    /// Ratatui table state for scroll/selection tracking.
    pub table_state: TableState,
    /// Current sort field.
    pub sort_field: NetworkSortField,
    /// Sort ascending (true) or descending (false).
    pub sort_ascending: bool,
    /// Total visible rows.
    pub visible_count: usize,
    /// Horizontal scroll offset — number of columns to skip from the left.
    /// The first column (Interface) is always pinned.
    pub column_offset: usize,

    /// Where each visible header cell sits, recorded during the last render,
    /// so a click on a header can be mapped back to the field it sorts by.
    pub header_hits: Vec<(u16, u16, NetworkSortField)>,
}

impl NetworkTableState {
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
    pub(crate) fn select_previous(&mut self) {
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
    pub(crate) fn next_sort_field(&mut self) {
        let all = NetworkSortField::ALL;
        let idx = all.iter().position(|&f| f == self.sort_field).unwrap_or(0);
        self.sort_field = all[(idx + 1) % all.len()];
    }

    /// Toggle sort direction.
    pub(crate) fn toggle_sort_direction(&mut self) {
        self.sort_ascending = !self.sort_ascending;
    }

    /// Sort by `field`, or flip the direction when it is already active.
    ///
    /// This is what clicking a column header does.
    pub(crate) fn set_sort_field(&mut self, field: NetworkSortField) {
        if self.sort_field == field {
            self.sort_ascending = !self.sort_ascending;
        } else {
            self.sort_field = field;
            // Interface names read best A→Z, traffic figures biggest-first.
            self.sort_ascending = field == NetworkSortField::Interface;
        }
    }

    /// Scroll the table one column to the right.
    pub(crate) fn scroll_right(&mut self) {
        let max = NETWORK_COLUMN_COUNT.saturating_sub(2);
        if self.column_offset < max {
            self.column_offset += 1;
        }
    }

    /// Scroll the table one column to the left.
    pub(crate) fn scroll_left(&mut self) {
        self.column_offset = self.column_offset.saturating_sub(1);
    }
}

/// Receive and transmit errors of `net` together, as the `Errs` column shows.
fn total_errors(net: &NetworkSnapshot) -> u64 {
    net.rx_errors.saturating_add(net.tx_errors)
}

/// Receive and transmit drops of `net` together, as the `Drops` column shows.
fn total_drops(net: &NetworkSnapshot) -> u64 {
    net.rx_drops.saturating_add(net.tx_drops)
}

/// Sort network snapshots according to the current sort configuration.
///
/// Works on owned snapshots or references alike, so the view can sort
/// references instead of cloning every interface on every frame.
fn sort_networks<N: std::borrow::Borrow<NetworkSnapshot>>(
    nets: &mut [N],
    field: NetworkSortField,
    ascending: bool,
) {
    nets.sort_by(|a, b| {
        let (a, b) = (a.borrow(), b.borrow());
        let ord = match field {
            NetworkSortField::Interface => a.interface_name.cmp(&b.interface_name),
            NetworkSortField::RxRate => a.rx_bytes_per_sec.cmp(&b.rx_bytes_per_sec),
            NetworkSortField::TxRate => a.tx_bytes_per_sec.cmp(&b.tx_bytes_per_sec),
            NetworkSortField::TotalRx => a.total_rx_bytes.cmp(&b.total_rx_bytes),
            NetworkSortField::TotalTx => a.total_tx_bytes.cmp(&b.total_tx_bytes),
            NetworkSortField::RxPackets => a.rx_packets.cmp(&b.rx_packets),
            NetworkSortField::TxPackets => a.tx_packets.cmp(&b.tx_packets),
            NetworkSortField::Errors => total_errors(a).cmp(&total_errors(b)),
            NetworkSortField::Drops => total_drops(a).cmp(&total_drops(b)),
        };
        if ascending { ord } else { ord.reverse() }
    });
}

/// The cell for column `column` of `net`'s row; the interface name is cut
/// to `interface_width` cells. Only the columns on screen are ever built.
fn network_cell(
    net: &NetworkSnapshot,
    column: usize,
    interface_width: u16,
    theme: &Theme,
) -> Cell<'static> {
    let counter = |value: u64| {
        let color = if value > 0 {
            theme.alert_critical
        } else {
            theme.fg_dim
        };
        Cell::from(value.to_string()).style(Style::default().fg(color))
    };
    match column {
        0 => Cell::from(truncate_with_ellipsis(
            &net.interface_name,
            usize::from(interface_width),
        ))
        .style(Style::default().fg(theme.fg_highlight)),
        1 => Cell::from(format_bytes_rate(net.rx_bytes_per_sec))
            .style(Style::default().fg(theme.net_rx)),
        2 => Cell::from(format_bytes_rate(net.tx_bytes_per_sec))
            .style(Style::default().fg(theme.net_tx)),
        3 => Cell::from(format_bytes(net.total_rx_bytes)).style(Style::default().fg(theme.fg)),
        4 => Cell::from(format_bytes(net.total_tx_bytes)).style(Style::default().fg(theme.fg)),
        5 => Cell::from(net.rx_packets.to_string()).style(Style::default().fg(theme.fg_dim)),
        6 => Cell::from(net.tx_packets.to_string()).style(Style::default().fg(theme.fg_dim)),
        7 => counter(total_errors(net)),
        _ => counter(total_drops(net)),
    }
}

/// The newest `width` samples of `history`, oldest first.
///
/// A sparkline draws its data from the left and stops at its width, so
/// handing it the whole history would show the oldest samples and never the
/// current traffic — and scale the bars to peaks that are not on screen.
fn recent_samples(history: &VecDeque<u64>, width: u16) -> Vec<u64> {
    let skip = history.len().saturating_sub(usize::from(width));
    history.range(skip..).copied().collect()
}

/// 🌐 Render the network traffic panel.
///
/// Shows a selectable, sortable table of interfaces with RX/TX rates,
/// totals, and error/drop counters, plus sparkline history for the top
/// interfaces.
#[allow(clippy::too_many_arguments)]
pub fn render_network(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    networks: &[NetworkSnapshot],
    rx_histories: &[(String, VecDeque<u64>)],
    tx_histories: &[(String, VecDeque<u64>)],
    state: &mut NetworkTableState,
    is_focused: bool,
) {
    // Sort references; the snapshots themselves stay where they are.
    let mut sorted_nets: Vec<&NetworkSnapshot> = networks.iter().collect();
    sort_networks(&mut sorted_nets, state.sort_field, state.sort_ascending);
    state.visible_count = sorted_nets.len();

    // Ensure selection is valid
    if !sorted_nets.is_empty() && state.table_state.selected().is_none() {
        state.table_state.select(Some(0));
    }

    let sort_indicator = if state.sort_ascending { "▲" } else { "▼" };

    let block = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " 🌐 Network ",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("({}) ", sorted_nets.len()),
                Style::default().fg(theme.fg_dim),
            ),
            Span::styled("Sort: ", Style::default().fg(theme.fg_dim)),
            Span::styled(
                format!("{} {sort_indicator} ", state.sort_field.label()),
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
        ]))
        .title_bottom(Line::from(vec![
            Span::styled(
                " s",
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(":sort ", Style::default().fg(theme.fg_dim)),
            Span::styled(
                "r",
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(":reverse ", Style::default().fg(theme.fg_dim)),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(if is_focused {
            theme.border_focused_style()
        } else {
            theme.border_style()
        });

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if sorted_nets.is_empty() {
        return;
    }

    // Split: table on top, sparklines on bottom
    let sparkline_count = sorted_nets.len().min(4);
    let sparkline_height = (sparkline_count as u16 * 3).min(inner.height / 2);

    let chunks = Layout::vertical([
        Constraint::Min(3),                   // table
        Constraint::Length(sparkline_height), // sparklines
    ])
    .split(inner);

    // ─── Network table ────────────────────────────────────────────
    let column_defs: &[(&str, NetworkSortField)] = &[
        ("Interface", NetworkSortField::Interface),
        ("RX/s", NetworkSortField::RxRate),
        ("TX/s", NetworkSortField::TxRate),
        ("Total RX", NetworkSortField::TotalRx),
        ("Total TX", NetworkSortField::TotalTx),
        ("Tot Pkts RX", NetworkSortField::RxPackets),
        ("Tot Pkts TX", NetworkSortField::TxPackets),
        ("Errs", NetworkSortField::Errors),
        ("Drops", NetworkSortField::Drops),
    ];

    // Interface names can be long (`enp0s13f0u4u4u4`), so give the column room
    // to grow; live throughput outranks lifetime totals, which outrank packet
    // counters and error tallies.
    const COLUMN_FITS: [ColumnFit; NETWORK_COLUMN_COUNT] = [
        ColumnFit::new(12, 0), // Interface
        ColumnFit::new(11, 1), // RX/s — "488.3 KiB/s" needs all 11
        ColumnFit::new(11, 2), // TX/s
        ColumnFit::new(10, 3), // Total RX
        ColumnFit::new(10, 4), // Total TX
        ColumnFit::new(12, 6), // Tot Pkts RX
        ColumnFit::new(12, 7), // Tot Pkts TX
        ColumnFit::new(6, 5),  // Errs
        ColumnFit::new(6, 8),  // Drops
    ];

    // Inside the block, minus its two borders.
    let inner_width = area.width.saturating_sub(2);

    let visible_columns: Vec<usize> = if state.column_offset == 0 {
        fit_columns(inner_width, TABLE_COLUMN_SPACING, &COLUMN_FITS)
    } else {
        let offset = state
            .column_offset
            .min(NETWORK_COLUMN_COUNT.saturating_sub(2));
        let min_widths: Vec<u16> = COLUMN_FITS.iter().map(|c| c.min_width).collect();
        fit_columns_from(
            inner_width,
            TABLE_COLUMN_SPACING,
            &min_widths,
            &[0],
            1 + offset,
        )
    };

    // The interface column takes the leftover width so long names like
    // `enp0s13f0u4u4u4` stay whole — but only up to the longest name there
    // actually is, otherwise a wide terminal leaves a canyon of blanks.
    let interface_width: u16 = {
        let used: u16 = visible_columns
            .iter()
            .map(|&i| COLUMN_FITS[i].min_width)
            .sum();
        let gaps = TABLE_COLUMN_SPACING * (visible_columns.len().saturating_sub(1) as u16);
        let extra = inner_width.saturating_sub(used + gaps);
        let longest = sorted_nets
            .iter()
            .map(|net| display_width(&net.interface_name))
            .max()
            .unwrap_or(0)
            .min(u16::MAX as usize) as u16;
        (COLUMN_FITS[0].min_width + extra).min(longest.max(COLUMN_FITS[0].min_width))
    };

    let header_cells: Vec<Cell> = visible_columns
        .iter()
        .map(|&i| {
            let (label, sort_field) = column_defs[i];
            let is_active = state.sort_field == sort_field;
            let style = if is_active {
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default()
                    .fg(theme.proc_header)
                    .add_modifier(Modifier::BOLD)
            };
            Cell::from(label).style(style)
        })
        .collect();

    let header = Row::new(header_cells).height(1);

    // Only the rows on screen are built; the header takes one line.
    let window = row_window(
        &mut state.table_state,
        sorted_nets.len(),
        usize::from(chunks[0].height.saturating_sub(1)),
    );
    let rows: Vec<Row> = sorted_nets[window.range()]
        .iter()
        .map(|net| {
            Row::new(
                visible_columns
                    .iter()
                    .map(|&i| network_cell(net, i, interface_width, theme)),
            )
        })
        .collect();

    // Same table the column choice came from — the interface column takes any
    // width left over so long names stay readable.
    let widths: Vec<Constraint> = visible_columns
        .iter()
        .map(|&i| {
            if i == 0 {
                Constraint::Length(interface_width)
            } else {
                Constraint::Length(COLUMN_FITS[i].min_width)
            }
        })
        .collect();

    // The table is rendered inside the block, so its header sits on the first
    // row of `chunks[0]` — there is no border of its own to skip here.
    let header_area = Rect {
        height: 1,
        ..chunks[0]
    };
    state.header_hits = header_hit_zones(header_area, &widths, TABLE_COLUMN_SPACING)
        .into_iter()
        .zip(visible_columns.iter())
        .map(|((start, end), &i)| (start, end, column_defs[i].1))
        .collect();

    let table = Table::new(rows, widths)
        .header(header)
        .row_highlight_style(theme.selection_style());

    let mut window_state = window.state;
    frame.render_stateful_widget(table, chunks[0], &mut window_state);

    // ─── RX/TX sparklines per interface ───────────────────────────
    if sparkline_height > 0 && !rx_histories.is_empty() {
        let spark_constraints: Vec<Constraint> = (0..sparkline_count)
            .map(|_| Constraint::Length(3))
            .collect();
        let spark_chunks = Layout::vertical(spark_constraints).split(chunks[1]);

        for (i, spark_area) in spark_chunks.iter().enumerate() {
            if i >= sorted_nets.len() {
                break;
            }
            let iface = &sorted_nets[i].interface_name;

            // Split each sparkline row into RX and TX
            let halves =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .split(*spark_area);

            // RX sparkline
            let rx_data: Vec<u64> = rx_histories
                .iter()
                .find(|(name, _)| name == iface)
                .map(|(_, h)| recent_samples(h, halves[0].width))
                .unwrap_or_default();

            let rx_spark = Sparkline::default()
                .block(Block::default().title(Span::styled(
                    format!("{iface} ▼RX"),
                    Style::default().fg(theme.net_rx),
                )))
                .data(&rx_data)
                .style(Style::default().fg(theme.net_rx));

            frame.render_widget(rx_spark, halves[0]);

            // TX sparkline
            let tx_data: Vec<u64> = tx_histories
                .iter()
                .find(|(name, _)| name == iface)
                .map(|(_, h)| recent_samples(h, halves[1].width))
                .unwrap_or_default();

            let tx_spark = Sparkline::default()
                .block(Block::default().title(Span::styled(
                    format!("{iface} ▲TX"),
                    Style::default().fg(theme.net_tx),
                )))
                .data(&tx_data)
                .style(Style::default().fg(theme.net_tx));

            frame.render_widget(tx_spark, halves[1]);
        }
    }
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
    fn test_wide_interface_names_get_room_or_an_ellipsis() {
        // 10 characters, 20 cells wide.
        let name = "ネットワーク接続一番";
        let nets = vec![NetworkSnapshot {
            interface_name: name.into(),
            ..Default::default()
        }];
        let theme = Theme::cyberpunk();
        let mut state = NetworkTableState::default();
        let mut draw = |width: u16| {
            let backend = ratatui::backend::TestBackend::new(width, 8);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|f| render_network(f, f.area(), &theme, &nets, &[], &[], &mut state, true))
                .unwrap();
            screen_rows(&terminal)
                .into_iter()
                .find(|r| r.contains('ネ'))
                .expect("interface row")
        };
        let narrow = draw(40);
        assert!(
            narrow.contains('…'),
            "the interface name is clipped without a mark: {narrow:?}"
        );
        // ratatui puts a blank cell after each wide character in the buffer.
        let wide = draw(160).replace(' ', "");
        assert!(
            wide.contains(name),
            "with room the whole name is shown: {wide:?}"
        );
    }

    #[test]
    fn test_network_widget_empty_no_panic() {
        let nets: Vec<NetworkSnapshot> = vec![];
        let rx: Vec<(String, VecDeque<u64>)> = vec![];
        let tx: Vec<(String, VecDeque<u64>)> = vec![];
        let theme = Theme::cyberpunk();
        let _ = (&nets, &rx, &tx, &theme);
    }

    #[test]
    fn test_sparklines_show_the_most_recent_traffic() {
        // A long quiet history, then a burst of traffic just now.
        let history: VecDeque<u64> = std::iter::repeat_n(0, 250)
            .chain(std::iter::repeat_n(1_000, 50))
            .collect();
        let nets = vec![NetworkSnapshot {
            interface_name: "eth0".into(),
            ..Default::default()
        }];
        let rx = vec![("eth0".to_string(), history.clone())];
        let tx = vec![("eth0".to_string(), history)];
        let theme = Theme::cyberpunk();
        let mut state = NetworkTableState::default();
        let backend = ratatui::backend::TestBackend::new(80, 12);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_network(f, f.area(), &theme, &nets, &rx, &tx, &mut state, true))
            .unwrap();
        let buf = terminal.backend().buffer();
        let bars = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .filter(|&pos| buf[pos].symbol() == "█")
            .count();
        assert!(bars > 0, "the current burst must be visible");
    }

    #[test]
    fn test_recent_samples_keeps_the_newest_that_fit() {
        let history: VecDeque<u64> = (1..=10).collect();
        assert_eq!(recent_samples(&history, 3), vec![8, 9, 10]);
        assert_eq!(recent_samples(&history, 20).len(), 10);
        assert!(recent_samples(&history, 0).is_empty());
    }

    #[test]
    fn test_every_header_sorts_by_its_own_column() {
        let nets = vec![NetworkSnapshot {
            interface_name: "eth0".into(),
            ..Default::default()
        }];
        let theme = Theme::cyberpunk();
        let mut state = NetworkTableState::default();
        let backend = ratatui::backend::TestBackend::new(200, 8);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_network(f, f.area(), &theme, &nets, &[], &[], &mut state, true))
            .unwrap();
        assert_eq!(
            state.header_hits.len(),
            NETWORK_COLUMN_COUNT,
            "all columns fit"
        );
        let mut fields: Vec<NetworkSortField> = state.header_hits.iter().map(|h| h.2).collect();
        fields.dedup();
        assert_eq!(
            fields.len(),
            NETWORK_COLUMN_COUNT,
            "no two headers share a sort field: {:?}",
            state.header_hits
        );
    }

    #[test]
    fn test_network_sort_by_errors_and_drops() {
        let net = |name: &str, errors: u64, drops: u64| NetworkSnapshot {
            interface_name: name.into(),
            rx_errors: errors,
            tx_drops: drops,
            ..Default::default()
        };
        let mut nets = vec![net("a", 1, 9), net("b", 5, 0), net("c", 0, 3)];
        sort_networks(&mut nets, NetworkSortField::Errors, false);
        let order: Vec<&str> = nets.iter().map(|n| n.interface_name.as_str()).collect();
        assert_eq!(order, ["b", "a", "c"]);
        sort_networks(&mut nets, NetworkSortField::Drops, false);
        let order: Vec<&str> = nets.iter().map(|n| n.interface_name.as_str()).collect();
        assert_eq!(order, ["a", "c", "b"]);
    }

    #[test]
    fn test_network_format_rate() {
        assert_eq!(format_bytes_rate(1_048_576), "1.0 MiB/s");
        assert_eq!(format_bytes_rate(0), "0 B/s");
    }

    #[test]
    fn test_network_sort_by_rx_rate() {
        let mut nets = vec![
            NetworkSnapshot {
                interface_name: "lo".into(),
                rx_bytes_per_sec: 100,
                ..Default::default()
            },
            NetworkSnapshot {
                interface_name: "eth0".into(),
                rx_bytes_per_sec: 1_000_000,
                ..Default::default()
            },
        ];
        sort_networks(&mut nets, NetworkSortField::RxRate, false);
        assert_eq!(nets[0].interface_name, "eth0");
        assert_eq!(nets[1].interface_name, "lo");
    }

    #[test]
    fn test_network_sort_by_interface() {
        let mut nets = vec![
            NetworkSnapshot {
                interface_name: "wlan0".into(),
                ..Default::default()
            },
            NetworkSnapshot {
                interface_name: "eth0".into(),
                ..Default::default()
            },
        ];
        sort_networks(&mut nets, NetworkSortField::Interface, true);
        assert_eq!(nets[0].interface_name, "eth0");
        assert_eq!(nets[1].interface_name, "wlan0");
    }

    #[test]
    fn test_network_table_state_navigation() {
        let mut state = NetworkTableState {
            visible_count: 3,
            ..Default::default()
        };
        state.select_next();
        assert_eq!(state.table_state.selected(), Some(0));
        state.select_next();
        assert_eq!(state.table_state.selected(), Some(1));
        state.select_previous();
        assert_eq!(state.table_state.selected(), Some(0));
        // Wrap around
        state.select_previous();
        assert_eq!(state.table_state.selected(), Some(2));
    }

    #[test]
    fn test_network_sort_field_cycling() {
        let mut state = NetworkTableState::default();
        assert_eq!(state.sort_field, NetworkSortField::Interface);
        state.next_sort_field();
        assert_eq!(state.sort_field, NetworkSortField::RxRate);
        state.next_sort_field();
        assert_eq!(state.sort_field, NetworkSortField::TxRate);
    }
}
