//! # 🐳 Docker Container Widget
//!
//! Renders Docker containers in a table with resource usage,
//! grouped by container with per-container CPU, memory, and PID counts.

use ratatui::{
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table, TableState},
    Frame,
};

use raptop_core::models::DockerContainer;

use crate::theme::{format_bytes, Theme};

/// 🐳 State for the Docker containers view.
#[derive(Debug, Default)]
pub struct DockerState {
    /// Table scroll state.
    pub table_state: TableState,
    /// Total visible containers.
    pub visible_count: usize,
}

impl DockerState {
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

/// 🐳 Render the Docker containers table.
pub fn render_docker(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    containers: &[DockerContainer],
    state: &mut DockerState,
) {
    state.visible_count = containers.len();

    let block = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " 🐳 Docker Containers ",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("({}) ", containers.len()),
                Style::default().fg(theme.fg_dim),
            ),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    if containers.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let msg = ratatui::widgets::Paragraph::new(Line::from(Span::styled(
            "No Docker containers detected",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, inner);
        return;
    }

    let header_cells = [
        "State", "ID", "Name", "Image", "CPU%", "Memory", "Mem%", "PIDs",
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

    let rows = containers.iter().map(|c| {
        let state_color = match c.state {
            raptop_core::models::ContainerState::Running => theme.alert_ok,
            raptop_core::models::ContainerState::Exited => theme.alert_critical,
            raptop_core::models::ContainerState::Paused => theme.alert_warning,
            raptop_core::models::ContainerState::Restarting => theme.alert_careful,
            _ => theme.fg_dim,
        };

        let cpu_color = theme.cpu_color_for_percent(c.cpu_percent);
        let mem_pct = c.memory_percent();

        Row::new(vec![
            Cell::from(format!("{} {}", c.state.icon(), c.state))
                .style(Style::default().fg(state_color)),
            Cell::from(c.short_id.as_str()).style(Style::default().fg(theme.fg_dim)),
            Cell::from(c.name.as_str()).style(
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Cell::from(c.image.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(format!("{:.1}", c.cpu_percent))
                .style(Style::default().fg(cpu_color).add_modifier(Modifier::BOLD)),
            Cell::from(format_bytes(c.memory_bytes)).style(Style::default().fg(theme.mem_used)),
            Cell::from(if c.memory_limit_bytes > 0 {
                format!("{:.1}%", mem_pct)
            } else {
                "—".to_string()
            })
            .style(Style::default().fg(theme.fg_dim)),
            Cell::from(c.pids.to_string()).style(Style::default().fg(theme.fg)),
        ])
    });

    let widths = [
        Constraint::Length(14), // State (icon + text)
        Constraint::Length(13), // ID
        Constraint::Min(12),    // Name
        Constraint::Min(15),    // Image
        Constraint::Length(7),  // CPU%
        Constraint::Length(9),  // Memory
        Constraint::Length(6),  // Mem%
        Constraint::Length(5),  // PIDs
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
    fn test_docker_state_default() {
        let state = DockerState::default();
        assert_eq!(state.visible_count, 0);
    }

    #[test]
    fn test_docker_state_navigation() {
        let mut state = DockerState::default();
        state.visible_count = 3;
        state.select_next();
        assert_eq!(state.table_state.selected(), Some(0));
        state.select_next();
        assert_eq!(state.table_state.selected(), Some(1));
        state.select_prev();
        assert_eq!(state.table_state.selected(), Some(0));
    }
}
