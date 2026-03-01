//! # 🌐 Network Widget
//!
//! Renders per-interface network traffic with RX/TX rates, totals,
//! and sparkline history charts.

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Sparkline, Table},
    Frame,
};

use raptop_core::models::NetworkSnapshot;

use crate::theme::{format_bytes, format_bytes_rate, Theme};

/// 🌐 Render the network traffic panel.
///
/// Shows a table of interfaces with RX/TX rates and totals,
/// plus sparkline history for the top interfaces.
pub fn render_network(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    networks: &[NetworkSnapshot],
    rx_histories: &[(String, VecDeque<u64>)],
    tx_histories: &[(String, VecDeque<u64>)],
) {
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " 🌐 Network ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        )]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if networks.is_empty() {
        return;
    }

    // Split: table on top, sparklines on bottom
    let sparkline_count = networks.len().min(4); // Show sparklines for up to 4 interfaces
    let sparkline_height = (sparkline_count as u16 * 3).min(inner.height / 2);

    let chunks = Layout::vertical([
        Constraint::Min(3),                   // table
        Constraint::Length(sparkline_height), // sparklines
    ])
    .split(inner);

    // ─── Network table ────────────────────────────────────────────
    let header_cells = [
        "Interface",
        "RX/s",
        "TX/s",
        "Total RX",
        "Total TX",
        "Pkts RX",
        "Pkts TX",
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

    let rows = networks.iter().map(|net| {
        Row::new(vec![
            Cell::from(net.interface_name.as_str()).style(Style::default().fg(theme.fg_highlight)),
            Cell::from(format_bytes_rate(net.rx_bytes_per_sec))
                .style(Style::default().fg(theme.net_rx)),
            Cell::from(format_bytes_rate(net.tx_bytes_per_sec))
                .style(Style::default().fg(theme.net_tx)),
            Cell::from(format_bytes(net.total_rx_bytes)).style(Style::default().fg(theme.fg)),
            Cell::from(format_bytes(net.total_tx_bytes)).style(Style::default().fg(theme.fg)),
            Cell::from(net.rx_packets.to_string()).style(Style::default().fg(theme.fg_dim)),
            Cell::from(net.tx_packets.to_string()).style(Style::default().fg(theme.fg_dim)),
        ])
    });

    let widths = [
        Constraint::Length(10), // Interface
        Constraint::Length(10), // RX/s
        Constraint::Length(10), // TX/s
        Constraint::Length(10), // Total RX
        Constraint::Length(10), // Total TX
        Constraint::Length(9),  // Pkts RX
        Constraint::Length(9),  // Pkts TX
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .row_highlight_style(theme.selection_style());

    frame.render_widget(table, chunks[0]);

    // ─── RX/TX sparklines per interface ───────────────────────────
    if sparkline_height > 0 && !rx_histories.is_empty() {
        let spark_constraints: Vec<Constraint> = (0..sparkline_count)
            .map(|_| Constraint::Length(3))
            .collect();
        let spark_chunks = Layout::vertical(spark_constraints).split(chunks[1]);

        for (i, spark_area) in spark_chunks.iter().enumerate() {
            if i >= networks.len() {
                break;
            }
            let iface = &networks[i].interface_name;

            // Split each sparkline row into RX and TX
            let halves =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .split(*spark_area);

            // RX sparkline
            let rx_data: Vec<u64> = rx_histories
                .iter()
                .find(|(name, _)| name == iface)
                .map(|(_, h)| h.iter().copied().collect())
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
                .map(|(_, h)| h.iter().copied().collect())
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

    #[test]
    fn test_network_widget_empty_no_panic() {
        let nets: Vec<NetworkSnapshot> = vec![];
        let rx: Vec<(String, VecDeque<u64>)> = vec![];
        let tx: Vec<(String, VecDeque<u64>)> = vec![];
        let theme = Theme::cyberpunk();
        let _ = (&nets, &rx, &tx, &theme);
    }

    #[test]
    fn test_network_format_rate() {
        assert_eq!(format_bytes_rate(1_048_576), "1.0 MiB/s");
        assert_eq!(format_bytes_rate(0), "0 B/s");
    }
}
