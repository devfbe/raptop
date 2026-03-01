//! # 📦 Container Widget (Docker + Podman)
//!
//! Renders containers in a table with resource usage,
//! grouped by container with per-container CPU, memory, and PID counts.
//! Auto-detects Docker and Podman runtimes via cgroup path analysis.

use ratatui::{
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table, TableState},
    Frame,
};

use raptop_core::models::Container;

use crate::theme::{format_bytes, Theme};

/// 📦 State for the containers view.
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

    /// Get the container ID of the currently selected row.
    ///
    /// Returns `None` if nothing is selected or the index is out of bounds.
    pub fn selected_container_id(&self, containers: &[Container]) -> Option<String> {
        let idx = self.table_state.selected()?;
        containers.get(idx).map(|c| c.id.clone())
    }
}

/// 📦 Render the containers table (Docker + Podman).
pub fn render_docker(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    containers: &[Container],
    state: &mut DockerState,
) {
    state.visible_count = containers.len();

    // Count runtimes for the title
    let docker_count = containers
        .iter()
        .filter(|c| c.runtime == raptop_core::models::ContainerRuntime::Docker)
        .count();
    let podman_count = containers
        .iter()
        .filter(|c| c.runtime == raptop_core::models::ContainerRuntime::Podman)
        .count();

    let title_detail = match (docker_count, podman_count) {
        (0, 0) => format!("({})", containers.len()),
        (d, 0) => format!("({d} Docker)"),
        (0, p) => format!("({p} Podman)"),
        (d, p) => format!("({d} Docker, {p} Podman)"),
    };

    let block = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " 📦 Containers ",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{title_detail} "),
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
            "No containers detected (Docker / Podman)",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, inner);
        return;
    }

    let header_cells = [
        "State", "Runtime", "ID", "Name", "Image", "CPU%", "Memory", "Mem%", "PIDs",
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

        let runtime_color = match c.runtime {
            raptop_core::models::ContainerRuntime::Docker => theme.net_rx,
            raptop_core::models::ContainerRuntime::Podman => theme.net_tx,
            raptop_core::models::ContainerRuntime::Unknown => theme.fg_dim,
        };

        let cpu_color = theme.cpu_color_for_percent(c.cpu_percent);
        let mem_pct = c.memory_percent();

        Row::new(vec![
            Cell::from(format!("{} {}", c.state.icon(), c.state))
                .style(Style::default().fg(state_color)),
            Cell::from(format!("{} {}", c.runtime.icon(), c.runtime))
                .style(Style::default().fg(runtime_color)),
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
                "\u{2014}".to_string()
            })
            .style(Style::default().fg(theme.fg_dim)),
            Cell::from(c.pids.to_string()).style(Style::default().fg(theme.fg)),
        ])
    });

    let widths = [
        Constraint::Length(14), // State (icon + text)
        Constraint::Length(11), // Runtime (icon + text)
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
        let mut state = DockerState {
            visible_count: 3,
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
    fn test_selected_container_id() {
        let mut state = DockerState::default();
        let containers = vec![
            Container {
                id: "abc123".to_string(),
                name: "container-1".to_string(),
                ..Default::default()
            },
            Container {
                id: "def456".to_string(),
                name: "container-2".to_string(),
                ..Default::default()
            },
        ];

        // Nothing selected
        assert_eq!(state.selected_container_id(&containers), None);

        // Select first
        state.table_state.select(Some(0));
        assert_eq!(
            state.selected_container_id(&containers),
            Some("abc123".to_string())
        );

        // Select second
        state.table_state.select(Some(1));
        assert_eq!(
            state.selected_container_id(&containers),
            Some("def456".to_string())
        );

        // Out of bounds
        state.table_state.select(Some(5));
        assert_eq!(state.selected_container_id(&containers), None);

        // Empty containers
        assert_eq!(state.selected_container_id(&[]), None);
    }
}
