//! # 📋 Process Table Widget
//!
//! The htop-like core: a sortable, filterable, scrollable process table
//! with column headers, selection highlighting, and keyboard navigation.

use ratatui::{
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table, TableState},
    Frame,
};

use raptop_core::models::{ProcessSnapshot, ProcessSortField, SortDirection};

use crate::theme::{format_bytes, format_cpu_time, Theme};

/// 📋 State for the process table widget.
///
/// Tracks selection index, scroll position, sort configuration,
/// and filter text. Lives in the main App state.
#[derive(Debug, Clone)]
pub struct ProcessTableState {
    /// Ratatui table state for scroll/selection tracking.
    pub table_state: TableState,
    /// Current sort field.
    pub sort_field: ProcessSortField,
    /// Current sort direction.
    pub sort_direction: SortDirection,
    /// Filter string — only processes matching this substring are shown.
    pub filter: String,
    /// Whether the filter input is actively being edited.
    pub filter_active: bool,
    /// Total number of visible (filtered) processes.
    pub visible_count: usize,
}

impl Default for ProcessTableState {
    fn default() -> Self {
        Self {
            table_state: TableState::default(),
            sort_field: ProcessSortField::CpuPercent,
            sort_direction: SortDirection::Descending,
            filter: String::new(),
            filter_active: false,
            visible_count: 0,
        }
    }
}

impl ProcessTableState {
    /// Move selection up by one row.
    pub fn select_previous(&mut self) {
        if self.visible_count == 0 {
            return;
        }
        let i = match self.table_state.selected() {
            Some(i) => {
                if i == 0 {
                    self.visible_count - 1
                } else {
                    i - 1
                }
            }
            None => 0,
        };
        self.table_state.select(Some(i));
    }

    /// Move selection down by one row.
    pub fn select_next(&mut self) {
        if self.visible_count == 0 {
            return;
        }
        let i = match self.table_state.selected() {
            Some(i) => {
                if i >= self.visible_count - 1 {
                    0
                } else {
                    i + 1
                }
            }
            None => 0,
        };
        self.table_state.select(Some(i));
    }

    /// Jump to the top of the list.
    pub fn select_first(&mut self) {
        if self.visible_count > 0 {
            self.table_state.select(Some(0));
        }
    }

    /// Jump to the bottom of the list.
    pub fn select_last(&mut self) {
        if self.visible_count > 0 {
            self.table_state.select(Some(self.visible_count - 1));
        }
    }

    /// Cycle to the next sort field.
    pub fn next_sort_field(&mut self) {
        let all = ProcessSortField::ALL;
        let idx = all.iter().position(|&f| f == self.sort_field).unwrap_or(0);
        self.sort_field = all[(idx + 1) % all.len()];
    }

    /// Cycle to the previous sort field.
    pub fn prev_sort_field(&mut self) {
        let all = ProcessSortField::ALL;
        let idx = all.iter().position(|&f| f == self.sort_field).unwrap_or(0);
        self.sort_field = if idx == 0 {
            all[all.len() - 1]
        } else {
            all[idx - 1]
        };
    }

    /// Toggle sort direction.
    pub fn toggle_sort_direction(&mut self) {
        self.sort_direction = self.sort_direction.toggle();
    }

    /// Get the PID of the currently selected process, if any.
    pub fn selected_pid(&self, processes: &[ProcessSnapshot]) -> Option<u32> {
        self.table_state
            .selected()
            .and_then(|i| processes.get(i))
            .map(|p| p.pid)
    }
}

/// 📋 Render the process table.
///
/// The `processes` slice should already be sorted and filtered.
pub fn render_processes(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    processes: &[ProcessSnapshot],
    state: &mut ProcessTableState,
) {
    state.visible_count = processes.len();

    // Build title with sort info and filter
    let mut title_spans = vec![
        Span::styled(
            " 📋 Processes ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("({}) ", processes.len()),
            Style::default().fg(theme.fg_dim),
        ),
        Span::styled("Sort: ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!("{} ", state.sort_field),
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            if state.sort_direction == SortDirection::Descending {
                "▼ "
            } else {
                "▲ "
            },
            Style::default().fg(theme.fg_highlight),
        ),
    ];

    if !state.filter.is_empty() {
        title_spans.push(Span::styled("Filter: ", Style::default().fg(theme.fg_dim)));
        title_spans.push(Span::styled(
            format!("\"{}\" ", state.filter),
            Style::default()
                .fg(theme.alert_warning)
                .add_modifier(Modifier::BOLD),
        ));
    }

    if state.filter_active {
        title_spans.push(Span::styled(
            "[FILTER MODE] ",
            Style::default()
                .fg(theme.alert_warning)
                .add_modifier(Modifier::BOLD | Modifier::SLOW_BLINK),
        ));
    }

    let block = Block::default()
        .title(Line::from(title_spans))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    // Column headers
    let columns = [
        ("PID", ProcessSortField::Pid),
        ("User", ProcessSortField::User),
        ("State", ProcessSortField::State),
        ("CPU%", ProcessSortField::CpuPercent),
        ("MEM", ProcessSortField::MemoryBytes),
        ("VIRT", ProcessSortField::MemoryBytes), // shares sort
        ("THR", ProcessSortField::ThreadCount),
        ("Time", ProcessSortField::CpuTime),
        ("Read", ProcessSortField::DiskRead),
        ("Write", ProcessSortField::DiskWrite),
        ("Name", ProcessSortField::Name),
        ("Command", ProcessSortField::Command),
    ];

    let header_cells = columns.iter().map(|(label, sort_field)| {
        let is_active = state.sort_field == *sort_field;
        let style = if is_active {
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD)
        };
        Cell::from(*label).style(style)
    });

    let header = Row::new(header_cells).height(1);

    let rows = processes.iter().map(|proc| {
        let cpu_color = theme.cpu_color_for_percent(proc.cpu_percent);
        let mem_pct_approx = proc.memory_bytes as f32 / 1_073_741_824.0; // rough GiB for coloring

        // Kernel threads get dimmed styling and a [K] prefix
        let dim = if proc.is_kernel_thread {
            Modifier::DIM
        } else {
            Modifier::empty()
        };

        let name_display = if proc.is_kernel_thread {
            format!("[K] {}", proc.name)
        } else {
            proc.name.clone()
        };

        Row::new(vec![
            Cell::from(proc.pid.to_string())
                .style(Style::default().fg(theme.fg_dim).add_modifier(dim)),
            Cell::from(proc.user.as_str()).style(Style::default().fg(theme.fg).add_modifier(dim)),
            Cell::from(proc.state.to_string()).style(
                Style::default()
                    .fg(match proc.state {
                        raptop_core::models::ProcessState::Running => theme.cpu_low,
                        raptop_core::models::ProcessState::Zombie => theme.alert_critical,
                        raptop_core::models::ProcessState::Stopped => theme.alert_warning,
                        _ => theme.fg_dim,
                    })
                    .add_modifier(dim),
            ),
            Cell::from(format!("{:.1}", proc.cpu_percent)).style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else {
                        cpu_color
                    })
                    .add_modifier(if proc.cpu_percent > 50.0 && !proc.is_kernel_thread {
                        Modifier::BOLD
                    } else {
                        dim
                    }),
            ),
            Cell::from(format_bytes(proc.memory_bytes)).style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else if mem_pct_approx > 4.0 {
                        theme.alert_warning
                    } else {
                        theme.fg
                    })
                    .add_modifier(dim),
            ),
            Cell::from(format_bytes(proc.virtual_memory_bytes))
                .style(Style::default().fg(theme.fg_dim).add_modifier(dim)),
            Cell::from(proc.thread_count.to_string())
                .style(Style::default().fg(theme.fg_dim).add_modifier(dim)),
            Cell::from(format_cpu_time(proc.cpu_time_secs))
                .style(Style::default().fg(theme.fg).add_modifier(dim)),
            Cell::from(format_bytes(proc.disk_read_bytes)).style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else {
                        theme.disk_read
                    })
                    .add_modifier(dim),
            ),
            Cell::from(format_bytes(proc.disk_written_bytes)).style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else {
                        theme.disk_write
                    })
                    .add_modifier(dim),
            ),
            Cell::from(name_display).style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else {
                        theme.fg_highlight
                    })
                    .add_modifier(dim),
            ),
            Cell::from(truncate_command(&proc.command, 40))
                .style(Style::default().fg(theme.fg_dim).add_modifier(dim)),
        ])
    });

    let widths = [
        Constraint::Length(7),  // PID
        Constraint::Length(8),  // User
        Constraint::Length(5),  // State
        Constraint::Length(6),  // CPU%
        Constraint::Length(9),  // MEM
        Constraint::Length(9),  // VIRT
        Constraint::Length(4),  // THR
        Constraint::Length(9),  // Time
        Constraint::Length(9),  // Read
        Constraint::Length(9),  // Write
        Constraint::Length(15), // Name
        Constraint::Min(20),    // Command
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    frame.render_stateful_widget(table, area, &mut state.table_state);
}

/// Truncate a command string for display, adding "..." if needed.
fn truncate_command(cmd: &str, max_len: usize) -> String {
    if cmd.len() <= max_len {
        cmd.to_string()
    } else {
        format!("{}...", &cmd[..max_len.saturating_sub(3)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_process_table_state_navigation() {
        let mut state = ProcessTableState::default();
        state.visible_count = 5;

        state.select_next();
        assert_eq!(state.table_state.selected(), Some(0));

        state.select_next();
        assert_eq!(state.table_state.selected(), Some(1));

        state.select_previous();
        assert_eq!(state.table_state.selected(), Some(0));

        // Wrap around
        state.select_previous();
        assert_eq!(state.table_state.selected(), Some(4));
    }

    #[test]
    fn test_process_table_state_sort_cycling() {
        let mut state = ProcessTableState::default();
        assert_eq!(state.sort_field, ProcessSortField::CpuPercent);

        state.next_sort_field();
        assert_eq!(state.sort_field, ProcessSortField::MemoryBytes);

        state.prev_sort_field();
        assert_eq!(state.sort_field, ProcessSortField::CpuPercent);
    }

    #[test]
    fn test_process_table_state_select_first_last() {
        let mut state = ProcessTableState::default();
        state.visible_count = 10;

        state.select_last();
        assert_eq!(state.table_state.selected(), Some(9));

        state.select_first();
        assert_eq!(state.table_state.selected(), Some(0));
    }

    #[test]
    fn test_process_table_state_empty_navigation() {
        let mut state = ProcessTableState::default();
        state.visible_count = 0;

        state.select_next();
        assert_eq!(state.table_state.selected(), None);

        state.select_previous();
        assert_eq!(state.table_state.selected(), None);
    }

    #[test]
    fn test_truncate_command() {
        assert_eq!(truncate_command("short", 10), "short");
        assert_eq!(
            truncate_command("this is a very long command", 15),
            "this is a ve..."
        );
    }

    #[test]
    fn test_sort_direction_toggle() {
        let mut state = ProcessTableState::default();
        assert_eq!(state.sort_direction, SortDirection::Descending);

        state.toggle_sort_direction();
        assert_eq!(state.sort_direction, SortDirection::Ascending);
    }
}
