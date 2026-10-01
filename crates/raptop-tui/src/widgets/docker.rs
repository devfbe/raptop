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

use raptop_core::models::{Container, ContainerRuntime};

use crate::{
    theme::{format_bytes, Theme},
    widgets::{
        key_hints::hint_line,
        table_layout::{
            display_width, fit_columns, fit_columns_from, grow_columns, row_window,
            truncate_with_ellipsis, ColumnFit, TABLE_COLUMN_SPACING,
        },
    },
};

/// Total number of columns in the containers table.
const DOCKER_COLUMN_COUNT: usize = 9;

/// 📦 State for the containers view.
#[derive(Debug, Default)]
pub struct DockerState {
    /// Table scroll state.
    pub table_state: TableState,
    /// Total visible containers.
    pub visible_count: usize,
    /// Horizontal scroll offset — number of columns to skip from the left.
    /// The first column (State) is always pinned.
    pub column_offset: usize,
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

    /// Scroll the table one column to the right.
    pub fn scroll_right(&mut self) {
        let max = DOCKER_COLUMN_COUNT.saturating_sub(2);
        if self.column_offset < max {
            self.column_offset += 1;
        }
    }

    /// Scroll the table one column to the left.
    pub fn scroll_left(&mut self) {
        self.column_offset = self.column_offset.saturating_sub(1);
    }
}

/// How many containers each runtime runs, for the panel title:
/// `(2 Docker, 1 Podman)`, or just the total when no runtime is known.
fn runtime_counts(containers: &[Container]) -> String {
    let known = [
        ContainerRuntime::Docker,
        ContainerRuntime::Podman,
        ContainerRuntime::Containerd,
        ContainerRuntime::CriO,
    ];
    let counts: Vec<String> = known
        .iter()
        .filter_map(|&runtime| {
            let count = containers.iter().filter(|c| c.runtime == runtime).count();
            (count > 0).then(|| format!("{count} {runtime}"))
        })
        .collect();
    if counts.is_empty() {
        format!("({})", containers.len())
    } else {
        format!("({})", counts.join(", "))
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

    let title_detail = runtime_counts(containers);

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
        .title_bottom(hint_line(
            theme,
            &[("Enter", "details"), ("↑↓", "select"), ("Esc", "back")],
        ))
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

    let all_header_labels = [
        "State", "Runtime", "ID", "Name", "Image", "CPU%", "Memory", "Mem%", "PIDs",
    ];

    // What runs and what it costs come first; IDs and the runtime are detail
    // a narrow terminal can do without.
    const COLUMN_FITS: [ColumnFit; DOCKER_COLUMN_COUNT] = [
        ColumnFit::new(14, 0), // State (icon + text)
        ColumnFit::new(11, 8), // Runtime (icon + text)
        ColumnFit::new(13, 7), // ID
        ColumnFit::new(12, 1), // Name (grows)
        ColumnFit::new(15, 4), // Image (grows)
        ColumnFit::new(7, 2),  // CPU%
        ColumnFit::new(9, 3),  // Memory
        ColumnFit::new(6, 5),  // Mem%
        ColumnFit::new(5, 6),  // PIDs
    ];

    // Inside the block, minus its two borders.
    let inner_width = area.width.saturating_sub(2);

    let visible_columns: Vec<usize> = if state.column_offset == 0 {
        fit_columns(inner_width, TABLE_COLUMN_SPACING, &COLUMN_FITS)
    } else {
        let offset = state
            .column_offset
            .min(DOCKER_COLUMN_COUNT.saturating_sub(2));
        let min_widths: Vec<u16> = COLUMN_FITS.iter().map(|c| c.min_width).collect();
        fit_columns_from(
            inner_width,
            TABLE_COLUMN_SPACING,
            &min_widths,
            &[0],
            1 + offset,
        )
    };

    // Names and image references get the leftover space, up to the longest
    // one; registry paths with tags run long, so anything still too long is
    // cut with an ellipsis rather than clipped silently.
    let widest = |text: fn(&Container) -> &str| -> u16 {
        containers
            .iter()
            .map(|c| display_width(text(c)))
            .max()
            .unwrap_or(0)
            .min(u16::MAX as usize) as u16
    };
    let column_widths = grow_columns(
        inner_width,
        TABLE_COLUMN_SPACING,
        &COLUMN_FITS,
        &visible_columns,
        &[
            (3, widest(|c| c.name.as_str())),
            (4, widest(|c| c.image.as_str())),
        ],
    );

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

    // Only the rows on screen are built: border, header and border take 3.
    let window = row_window(
        &mut state.table_state,
        containers.len(),
        usize::from(area.height.saturating_sub(3)),
    );

    let rows: Vec<Row> = containers[window.range()]
        .iter()
        .map(|c| {
            let cells = visible_columns
                .iter()
                .zip(&column_widths)
                .map(|(&i, &width)| container_cell(c, i, width, theme));
            Row::new(cells)
        })
        .collect();

    let widths: Vec<Constraint> = column_widths
        .iter()
        .map(|&w| Constraint::Length(w))
        .collect();

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    let mut window_state = window.state;
    frame.render_stateful_widget(table, area, &mut window_state);
}

/// Cell `column` of container `c`'s row, cut to `width` cells where it is text.
fn container_cell(c: &Container, column: usize, width: u16, theme: &Theme) -> Cell<'static> {
    use raptop_core::models::ContainerState;

    let fit = |text: &str| truncate_with_ellipsis(text, usize::from(width));
    match column {
        0 => {
            let color = match c.state {
                ContainerState::Running => theme.alert_ok,
                ContainerState::Exited => theme.alert_critical,
                ContainerState::Paused => theme.alert_warning,
                ContainerState::Restarting => theme.alert_careful,
                _ => theme.fg_dim,
            };
            Cell::from(format!("{} {}", c.state.icon(), c.state)).style(Style::default().fg(color))
        }
        1 => {
            let color = match c.runtime {
                ContainerRuntime::Docker => theme.net_rx,
                ContainerRuntime::Podman => theme.net_tx,
                ContainerRuntime::Containerd | ContainerRuntime::CriO => theme.fg,
                ContainerRuntime::Unknown => theme.fg_dim,
            };
            Cell::from(format!("{} {}", c.runtime.icon(), c.runtime))
                .style(Style::default().fg(color))
        }
        2 => Cell::from(fit(&c.short_id)).style(Style::default().fg(theme.fg_dim)),
        3 => Cell::from(fit(&c.name)).style(
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        4 => Cell::from(fit(&c.image)).style(Style::default().fg(theme.fg)),
        5 => Cell::from(format!("{:.1}", c.cpu_percent)).style(
            Style::default()
                .fg(theme.cpu_color_for_percent(c.cpu_percent))
                .add_modifier(Modifier::BOLD),
        ),
        6 => Cell::from(format_bytes(c.memory_bytes)).style(Style::default().fg(theme.mem_used)),
        7 => Cell::from(if c.memory_limit_bytes > 0 {
            format!("{:.1}%", c.memory_percent())
        } else {
            "\u{2014}".to_string()
        })
        .style(Style::default().fg(theme.fg_dim)),
        _ => Cell::from(c.pids.to_string()).style(Style::default().fg(theme.fg)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_runtime_counts_name_every_runtime_present() {
        let of = |runtime| Container {
            runtime,
            ..Default::default()
        };
        let containers = [
            of(ContainerRuntime::Docker),
            of(ContainerRuntime::Containerd),
            of(ContainerRuntime::Docker),
        ];
        assert_eq!(runtime_counts(&containers), "(2 Docker, 1 containerd)");
        assert_eq!(runtime_counts(&[of(ContainerRuntime::Unknown)]), "(1)");
    }

    /// Render with `render` into a `width` × `height` screen, one string per row.
    fn screen(width: u16, height: u16, render: impl FnOnce(&mut Frame)) -> Vec<String> {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(render).unwrap();
        let buf = terminal.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    const IMAGE: &str = "registry.example.com/platform/very-long-image-name:2024.10.01-build.12345";

    #[test]
    fn test_long_image_names_are_shown_whole_or_cut_visibly() {
        let theme = Theme::cyberpunk();
        let containers = vec![Container {
            id: "abc".into(),
            short_id: "abc".into(),
            name: "web".into(),
            image: IMAGE.into(),
            ..Default::default()
        }];
        for width in [80u16, 120, 220] {
            let mut state = DockerState::default();
            let rows = screen(width, 6, |f| {
                render_docker(f, f.area(), &theme, &containers, &mut state)
            });
            let row = rows.iter().find(|r| r.contains("web")).expect("data row");
            assert!(
                row.contains(IMAGE) || row.contains('…'),
                "width {width}: image clipped without a mark: {row:?}"
            );
            if width == 220 {
                assert!(
                    row.contains(IMAGE),
                    "room enough for the whole image: {row:?}"
                );
            }
        }
    }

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
