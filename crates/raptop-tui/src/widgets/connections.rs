//! # 🔌 Network Connections Widget — Sortable Socket Table
//!
//! ## What it does
//!
//! Renders active TCP/UDP connections in a **selectable, sortable** table
//! with ss/netstat-style columns: Protocol, Local Address, Port, Remote
//! Address, Port, State, RxQ, TxQ, PID, and Process Name:
//!
//! ```text
//! ╭─ 🔌 Network Connections (42) [▼ State] ──────────────────────╮
//! │ Proto  Local Addr  Port  Remote Addr   Port  State      RxQ TxQ PID Process│
//! │ TCP    0.0.0.0     443   0.0.0.0       0     LISTEN     0   0   1234 nginx │
//! │ TCP    10.0.0.1    52341 93.184.216.34 443   ESTABLISHED 0   128 5678 curl  │
//! ╰──────────────────────────────────────────────────────────────╯
//! ```
//!
//! ## Queue columns
//!
//! `RxQ` and `TxQ` show the kernel socket receive/transmit queue sizes.
//! Values > 0 are colored **red** (alert_critical) to draw attention to
//! potential congestion or slow consumers.
//!
//! ## Data source
//!
//! Consumes `&[NetConnection]` from `raptop-core`. Connections are parsed
//! from `/proc/net/tcp`, `/proc/net/tcp6`, `/proc/net/udp`, `/proc/net/udp6`.
//! Queue sizes come from the `rx_queue`/`tx_queue` columns in those files.
//!
//! ## Interactions
//!
//! - **Up/Down** — navigate selection
//! - **s** — cycle sort field (Proto → State → LocalPort → RemotePort → RxQ → TxQ → PID)
//! - **r** — toggle sort direction
//! - **l/L** — toggle LISTEN-only filter
//! - **/** — filter by address, port or process name (Enter keeps, Esc clears)
//!
//! ## Where it's used
//!
//! - **Connections** view — full-screen

use ratatui::{
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table, TableState},
    Frame,
};

use raptop_core::models::{NetConnection, NetState};

use crate::{
    theme::Theme,
    widgets::{key_hints::hint_line, process::filter_spans},
};

/// Total number of columns in the connections table.
const CONNECTIONS_COLUMN_COUNT: usize = 10;

/// Sort fields available for the connections table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionsSortField {
    /// Sort by protocol (TCP/UDP).
    Proto,
    /// Sort by TCP state.
    #[default]
    State,
    /// Sort by local port.
    LocalPort,
    /// Sort by remote port.
    RemotePort,
    /// Sort by receive queue size.
    RxQueue,
    /// Sort by transmit queue size.
    TxQueue,
    /// Sort by PID.
    Pid,
}

impl ConnectionsSortField {
    /// All sort fields, in UI cycling order.
    pub const ALL: &'static [Self] = &[
        Self::Proto,
        Self::State,
        Self::LocalPort,
        Self::RemotePort,
        Self::RxQueue,
        Self::TxQueue,
        Self::Pid,
    ];

    /// Display label for the sort field.
    pub fn label(self) -> &'static str {
        match self {
            Self::Proto => "Proto",
            Self::State => "State",
            Self::LocalPort => "LPort",
            Self::RemotePort => "RPort",
            Self::RxQueue => "RxQ",
            Self::TxQueue => "TxQ",
            Self::Pid => "PID",
        }
    }
}

/// 🔌 State for the network connections view.
#[derive(Debug)]
pub struct ConnectionsState {
    /// Table scroll state.
    pub table_state: TableState,
    /// Total number of visible connections.
    pub visible_count: usize,
    /// Filter: show only LISTEN sockets.
    pub filter_listen_only: bool,
    /// Text filter for process name / address.
    pub filter: String,
    /// Whether the filter text is being typed (`/` was pressed).
    pub filter_active: bool,
    /// Current sort field.
    pub sort_field: ConnectionsSortField,
    /// Sort ascending (true) or descending (false).
    pub sort_ascending: bool,
    /// Horizontal scroll offset — number of columns to skip from the left.
    /// The first column (Proto) is always pinned.
    pub column_offset: usize,
}

impl Default for ConnectionsState {
    /// Sorted by state, ascending — so listeners and established sockets sit
    /// at the top and `TIME_WAIT` churn stays out of the way.
    fn default() -> Self {
        Self {
            table_state: TableState::default(),
            visible_count: 0,
            filter_listen_only: false,
            filter: String::new(),
            filter_active: false,
            sort_field: ConnectionsSortField::default(),
            sort_ascending: true,
            column_offset: 0,
        }
    }
}

impl ConnectionsState {
    /// Select next row (wraps to first).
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

    /// Select previous row (wraps to last).
    pub fn select_prev(&mut self) {
        if self.visible_count == 0 {
            return;
        }
        let i = self.table_state.selected().map_or(0, |i| {
            if i == 0 {
                self.visible_count.saturating_sub(1)
            } else {
                i - 1
            }
        });
        self.table_state.select(Some(i));
    }

    /// Cycle to next sort field.
    pub fn next_sort_field(&mut self) {
        let all = ConnectionsSortField::ALL;
        let idx = all.iter().position(|&f| f == self.sort_field).unwrap_or(0);
        self.sort_field = all[(idx + 1) % all.len()];
    }

    /// Toggle sort direction.
    pub fn toggle_sort_direction(&mut self) {
        self.sort_ascending = !self.sort_ascending;
    }

    /// Scroll the table one column to the right.
    pub fn scroll_right(&mut self) {
        let max = CONNECTIONS_COLUMN_COUNT.saturating_sub(2);
        if self.column_offset < max {
            self.column_offset += 1;
        }
    }

    /// Scroll the table one column to the left.
    pub fn scroll_left(&mut self) {
        self.column_offset = self.column_offset.saturating_sub(1);
    }
}

/// Sort connections according to the current sort configuration.
fn sort_connections(conns: &mut [NetConnection], field: ConnectionsSortField, ascending: bool) {
    conns.sort_by(|a, b| {
        let ord = match field {
            ConnectionsSortField::Proto => a.protocol.to_string().cmp(&b.protocol.to_string()),
            // Rank by usefulness (listeners, then live sockets), not alphabet —
            // otherwise TIME_WAIT churn sits at the top of the list.
            ConnectionsSortField::State => a
                .state
                .sort_rank()
                .cmp(&b.state.sort_rank())
                .then_with(|| a.state.to_string().cmp(&b.state.to_string())),
            ConnectionsSortField::LocalPort => a.local_port.cmp(&b.local_port),
            ConnectionsSortField::RemotePort => a.remote_port.cmp(&b.remote_port),
            ConnectionsSortField::RxQueue => a.rx_queue.cmp(&b.rx_queue),
            ConnectionsSortField::TxQueue => a.tx_queue.cmp(&b.tx_queue),
            ConnectionsSortField::Pid => a.pid.cmp(&b.pid),
        };
        if ascending {
            ord
        } else {
            ord.reverse()
        }
    });
}

/// Format a queue size for display — show raw bytes, highlight when > 0.
fn format_queue(val: u64) -> String {
    if val == 0 {
        "0".to_string()
    } else if val < 1024 {
        val.to_string()
    } else if val < 1024 * 1024 {
        format!("{:.1}K", val as f64 / 1024.0)
    } else {
        format!("{:.1}M", val as f64 / (1024.0 * 1024.0))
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

    // Sort filtered connections: clone into owned vec for sorting
    let mut sorted: Vec<NetConnection> = filtered.into_iter().cloned().collect();
    sort_connections(&mut sorted, state.sort_field, state.sort_ascending);

    state.visible_count = sorted.len();

    // Sort indicator in title
    let arrow = if state.sort_ascending { "▲" } else { "▼" };

    let mut title_spans = vec![
        Span::styled(
            " 🔌 Connections ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("({}) ", sorted.len()),
            Style::default().fg(theme.fg_dim),
        ),
        Span::styled(
            format!("[{}{}] ", arrow, state.sort_field.label()),
            Style::default().fg(theme.fg_dim),
        ),
    ];
    if state.filter_listen_only {
        title_spans.push(Span::styled(
            "[LISTEN only] ",
            Style::default().fg(theme.alert_warning),
        ));
    }
    title_spans.extend(filter_spans(theme, &state.filter, state.filter_active));

    let block = Block::default()
        .title(Line::from(title_spans))
        .title_bottom(hint_line(
            theme,
            &[
                ("l", "listen-only"),
                ("s", "sort"),
                ("r", "reverse"),
                ("/", "filter"),
                ("◀▶", "scroll"),
            ],
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    if sorted.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let msg = ratatui::widgets::Paragraph::new(Line::from(Span::styled(
            "No connections found",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, inner);
        return;
    }

    let all_header_labels = [
        "Proto",
        "Local Address",
        "Port",
        "Remote Address",
        "Port",
        "State",
        "RxQ",
        "TxQ",
        "PID",
        "Process",
    ];

    let all_widths: [Constraint; CONNECTIONS_COLUMN_COUNT] = [
        Constraint::Length(5),  // Proto
        Constraint::Min(12),    // Local Addr
        Constraint::Length(6),  // Local Port
        Constraint::Min(12),    // Remote Addr
        Constraint::Length(6),  // Remote Port
        Constraint::Length(12), // State
        Constraint::Length(6),  // RxQ
        Constraint::Length(6),  // TxQ
        Constraint::Length(7),  // PID
        Constraint::Min(10),    // Process
    ];

    // Apply horizontal scrolling: pin first column (Proto)
    let offset = state
        .column_offset
        .min(CONNECTIONS_COLUMN_COUNT.saturating_sub(2));
    let visible_columns: Vec<usize> = std::iter::once(0)
        .chain((1 + offset)..CONNECTIONS_COLUMN_COUNT)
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

    let rows: Vec<Row> = sorted
        .iter()
        .map(|conn| {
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

            // Queue colors: red when > 0
            let rxq_color = if conn.rx_queue > 0 {
                theme.alert_critical
            } else {
                theme.fg_dim
            };
            let txq_color = if conn.tx_queue > 0 {
                theme.alert_critical
            } else {
                theme.fg_dim
            };

            let all_cells: Vec<Cell> = vec![
                Cell::from(conn.protocol.to_string())
                    .style(Style::default().fg(theme.fg_highlight)),
                Cell::from(conn.local_addr.as_str()).style(Style::default().fg(theme.fg)),
                Cell::from(conn.local_port.to_string()).style(Style::default().fg(theme.net_rx)),
                Cell::from(conn.remote_addr.as_str()).style(Style::default().fg(theme.fg)),
                Cell::from(conn.remote_port.to_string()).style(Style::default().fg(theme.net_tx)),
                Cell::from(conn.state.to_string()).style(
                    Style::default()
                        .fg(state_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Cell::from(format_queue(conn.rx_queue)).style(
                    Style::default()
                        .fg(rxq_color)
                        .add_modifier(if conn.rx_queue > 0 {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                Cell::from(format_queue(conn.tx_queue)).style(
                    Style::default()
                        .fg(txq_color)
                        .add_modifier(if conn.tx_queue > 0 {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                Cell::from(pid_str).style(Style::default().fg(theme.fg_dim)),
                Cell::from(name_str).style(Style::default().fg(theme.fg)),
            ];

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

#[cfg(test)]
mod tests {
    use super::*;
    use raptop_core::models::NetProtocol;

    #[test]
    fn test_connections_state_default() {
        let state = ConnectionsState::default();
        assert_eq!(state.visible_count, 0);
        assert!(!state.filter_listen_only);
        assert_eq!(state.sort_field, ConnectionsSortField::State);
        // Ascending by default: the state ranking reads best top-down.
        assert!(state.sort_ascending);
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

    #[test]
    fn test_connections_sort_field_cycling() {
        let mut state = ConnectionsState::default();
        assert_eq!(state.sort_field, ConnectionsSortField::State);

        state.next_sort_field();
        assert_eq!(state.sort_field, ConnectionsSortField::LocalPort);

        state.next_sort_field();
        assert_eq!(state.sort_field, ConnectionsSortField::RemotePort);

        state.next_sort_field();
        assert_eq!(state.sort_field, ConnectionsSortField::RxQueue);

        state.next_sort_field();
        assert_eq!(state.sort_field, ConnectionsSortField::TxQueue);

        state.next_sort_field();
        assert_eq!(state.sort_field, ConnectionsSortField::Pid);

        // Wrap
        state.next_sort_field();
        assert_eq!(state.sort_field, ConnectionsSortField::Proto);
    }

    #[test]
    fn test_connections_sort_by_state_puts_listeners_first() {
        let conn = |state: NetState| NetConnection {
            state,
            ..Default::default()
        };
        let mut conns = vec![
            conn(NetState::TimeWait),
            conn(NetState::Established),
            conn(NetState::Listen),
            conn(NetState::CloseWait),
        ];
        sort_connections(&mut conns, ConnectionsSortField::State, true);
        let order: Vec<NetState> = conns.iter().map(|c| c.state).collect();
        assert_eq!(
            order,
            vec![
                NetState::Listen,
                NetState::Established,
                NetState::CloseWait,
                NetState::TimeWait,
            ]
        );
    }

    #[test]
    fn test_connections_sort_by_local_port() {
        let mut conns = vec![
            NetConnection {
                local_port: 443,
                ..Default::default()
            },
            NetConnection {
                local_port: 80,
                ..Default::default()
            },
            NetConnection {
                local_port: 8080,
                ..Default::default()
            },
        ];
        sort_connections(&mut conns, ConnectionsSortField::LocalPort, true);
        assert_eq!(conns[0].local_port, 80);
        assert_eq!(conns[1].local_port, 443);
        assert_eq!(conns[2].local_port, 8080);
    }

    #[test]
    fn test_connections_sort_by_rx_queue_desc() {
        let mut conns = vec![
            NetConnection {
                rx_queue: 0,
                protocol: NetProtocol::Tcp,
                ..Default::default()
            },
            NetConnection {
                rx_queue: 4096,
                protocol: NetProtocol::Tcp,
                ..Default::default()
            },
            NetConnection {
                rx_queue: 128,
                protocol: NetProtocol::Tcp,
                ..Default::default()
            },
        ];
        sort_connections(&mut conns, ConnectionsSortField::RxQueue, false);
        assert_eq!(conns[0].rx_queue, 4096);
        assert_eq!(conns[1].rx_queue, 128);
        assert_eq!(conns[2].rx_queue, 0);
    }

    #[test]
    fn test_format_queue_values() {
        assert_eq!(format_queue(0), "0");
        assert_eq!(format_queue(512), "512");
        assert_eq!(format_queue(1024), "1.0K");
        assert_eq!(format_queue(1536), "1.5K");
        assert_eq!(format_queue(1048576), "1.0M");
    }

    #[test]
    fn test_connections_toggle_sort_direction() {
        let mut state = ConnectionsState::default();
        assert!(state.sort_ascending);

        state.toggle_sort_direction();
        assert!(!state.sort_ascending);

        state.toggle_sort_direction();
        assert!(state.sort_ascending);
    }
}
