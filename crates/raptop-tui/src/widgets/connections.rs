//! # 🔌 Network Connections Widget
//!
//! Renders active TCP/UDP connections in a sortable, scrollable table
//! with ss/netstat-style columns: Protocol, Local Address, Remote Address,
//! State, PID, and Process Name.

use ratatui::{
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table, TableState},
    Frame,
};

use raptop_core::models::{NetConnection, NetState};

use crate::theme::Theme;

/// 🔌 State for the network connections view.
#[derive(Debug, Default)]
pub struct ConnectionsState {
    /// Table scroll state.
    pub table_state: TableState,
    /// Total number of visible connections.
    pub visible_count: usize,
    /// Filter: show only LISTEN sockets.
    pub filter_listen_only: bool,
    /// Text filter for process name / address.
    pub filter: String,
}

impl ConnectionsState {
    /// Select next row.
    pub fn select_next(&mut self) {
        if self.visible_count == 0 {
            return;
        }
        let i = self.table_state.selected().map_or(0, |i| {
            if i + 1 >= self.visible_count {
                i
            } else {
                i + 1
            }
        });
        self.table_state.select(Some(i));
    }

    /// Select previous row.
    pub fn select_prev(&mut self) {
        let i = self
            .table_state
            .selected()
            .map_or(0, |i| i.saturating_sub(1));
        self.table_state.select(Some(i));
    }
}

/// 🔌 Render the network connections table.
pub fn render_connections(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    connections: &[NetConnection],
    state: &mut ConnectionsState,
) {
    let block = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " 🔌 Network Connections ",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("({}) ", connections.len()),
                Style::default().fg(theme.fg_dim),
            ),
            if state.filter_listen_only {
                Span::styled("[LISTEN only] ", Style::default().fg(theme.alert_warning))
            } else {
                Span::styled("", Style::default())
            },
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    // Filter connections
    let filtered: Vec<&NetConnection> = connections
        .iter()
        .filter(|c| {
            if state.filter_listen_only && c.state != NetState::Listen {
                return false;
            }
            if !state.filter.is_empty() {
                let f = state.filter.to_lowercase();
                let matches = c.local_addr.to_lowercase().contains(&f)
                    || c.remote_addr.to_lowercase().contains(&f)
                    || c.process_name
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&f)
                    || c.local_port.to_string().contains(&f)
                    || c.remote_port.to_string().contains(&f);
                if !matches {
                    return false;
                }
            }
            true
        })
        .collect();

    state.visible_count = filtered.len();

    if filtered.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let msg = ratatui::widgets::Paragraph::new(Line::from(Span::styled(
            "No connections found",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, inner);
        return;
    }

    let header_cells = [
        "Proto",
        "Local Address",
        "Port",
        "Remote Address",
        "Port",
        "State",
        "PID",
        "Process",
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

    let rows = filtered.iter().map(|conn| {
        let state_color = match conn.state {
            NetState::Established => theme.alert_ok,
            NetState::Listen => theme.net_rx,
            NetState::TimeWait | NetState::FinWait1 | NetState::FinWait2 => theme.alert_careful,
            NetState::CloseWait | NetState::Close | NetState::LastAck => theme.alert_warning,
            NetState::SynSent | NetState::SynRecv => theme.alert_careful,
            NetState::Stateless => theme.fg_dim,
            _ => theme.fg,
        };

        let pid_str = conn.pid.map_or("-".to_string(), |p| p.to_string());
        let name_str = conn.process_name.as_deref().unwrap_or("-");

        Row::new(vec![
            Cell::from(conn.protocol.to_string()).style(Style::default().fg(theme.fg_highlight)),
            Cell::from(conn.local_addr.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(conn.local_port.to_string()).style(Style::default().fg(theme.net_rx)),
            Cell::from(conn.remote_addr.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(conn.remote_port.to_string()).style(Style::default().fg(theme.net_tx)),
            Cell::from(conn.state.to_string()).style(
                Style::default()
                    .fg(state_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Cell::from(pid_str).style(Style::default().fg(theme.fg_dim)),
            Cell::from(name_str).style(Style::default().fg(theme.fg)),
        ])
    });

    let widths = [
        Constraint::Length(5),  // Proto
        Constraint::Min(15),    // Local Addr
        Constraint::Length(6),  // Local Port
        Constraint::Min(15),    // Remote Addr
        Constraint::Length(6),  // Remote Port
        Constraint::Length(12), // State
        Constraint::Length(7),  // PID
        Constraint::Min(10),    // Process
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    frame.render_stateful_widget(table, area, &mut state.table_state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_connections_state_default() {
        let state = ConnectionsState::default();
        assert_eq!(state.visible_count, 0);
        assert!(!state.filter_listen_only);
    }

    #[test]
    fn test_connections_state_navigation() {
        let mut state = ConnectionsState {
            visible_count: 5,
            ..Default::default()
        };
        state.select_next();
        assert_eq!(state.table_state.selected(), Some(0));
        state.select_next();
        assert_eq!(state.table_state.selected(), Some(1));
        state.select_prev();
        assert_eq!(state.table_state.selected(), Some(0));
    }
}
