//! # 📋 Process Table Widget
//!
//! ## What it does
//!
//! The htop-like core: a sortable, filterable, scrollable process table
//! with column headers, selection highlighting, and keyboard navigation.
//!
//! ## Columns
//!
//! PID | Name | User | State | CPU% | **MEM%** | MEM (bytes) | VIRT |
//! Swap | THR | Time | Disk (R/W) | Command
//!
//! ## Data source
//!
//! Consumes `&[ProcessSnapshot]` from `raptop-core`. The `mem_percent` field
//! is computed during collection as `(rss / total_mem) * 100`.
//!
//! ## Interactions
//!
//! - **Up/Down/Home/End** — navigate selection
//! - **Enter** — drill-down to process detail view
//! - **p/n/u/s/c/m/d/w/i/r** — sort by column / toggle direction
//! - **/** — enter filter mode (substring match on name + command)
//! - **F1–F6** — sort by PID/Name/State/CPU/MEM/User
//! - **Del/k** — send signal to selected process
//! - **Mouse click** — select row
//!
//! ## PID-based selection stability
//!
//! When a process is selected, its PID is tracked. After re-sorting,
//! `restore_selection_by_pid()` finds the tracked PID's new row index,
//! so the highlighted process never "jumps" when sort order changes.
//!
//! ## Where it's used
//!
//! - **Process** view — main panel
//! - **Overview** view — right column

use ratatui::{
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table, TableState},
    Frame,
};

use raptop_core::models::{ProcessIdentity, ProcessSnapshot, ProcessSortField, SortDirection};

use crate::{
    theme::{format_bytes, format_bytes_short, format_cpu_time, Theme},
    widgets::table_layout::{
        fit_columns, fit_columns_from, header_hit_zones, truncate_with_ellipsis, ColumnFit,
        TABLE_COLUMN_SPACING,
    },
};

/// Total number of columns in the process table.
const PROCESS_COLUMN_COUNT: usize = 13;

/// 📋 State for the process table widget.
///
/// Tracks selection index, scroll position, sort configuration,
/// and filter text. Lives in the main App state.
///
/// ## 🎯 PID-based selection stability
///
/// When a process is selected, its PID is stored in `tracked_pid`.
/// After re-sorting, the table selection is restored to the row
/// containing that PID — so the highlighted process never "jumps"
/// just because the sort order reshuffled.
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
    /// PID of the currently tracked (selected) process.
    /// Used to restore selection after re-sort.
    pub tracked_pid: Option<u32>,
    /// Horizontal scroll offset — number of columns to skip from the left.
    /// The first column (PID) is always pinned.
    pub column_offset: usize,

    /// Processes the user has tagged, to act on several at once, by PID.
    ///
    /// Tags survive re-sorting and refreshes because they are PIDs, not row
    /// indices — the row a process sits on changes every second. Each keeps
    /// the full identity (PID + start time) so that a tag whose process
    /// exited does not carry over to whatever process gets the PID next.
    pub tags: std::collections::HashMap<u32, ProcessIdentity>,

    /// Divisor applied to CPU percentages before they are shown.
    ///
    /// `1.0` is htop's "Irix mode": a process pinned to two cores reads 200%.
    /// Set to the core count, the same process reads as its share of the whole
    /// machine instead. Sorting is unaffected — dividing by a constant cannot
    /// reorder anything.
    pub cpu_divisor: f32,

    /// Where each visible header cell sits, recorded during the last render.
    ///
    /// Lets a click on a column header be mapped back to the field it sorts
    /// by, without the click handler having to re-derive the layout.
    pub header_hits: Vec<(u16, u16, ProcessSortField)>,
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
            tracked_pid: None,
            column_offset: 0,
            tags: std::collections::HashMap::new(),
            cpu_divisor: 1.0,
            header_hits: Vec::new(),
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
        // Clear tracked PID so restore_selection_by_pid won't override us
        self.tracked_pid = None;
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
        // Clear tracked PID so restore_selection_by_pid won't override us
        self.tracked_pid = None;
    }

    /// Jump to the top of the list.
    pub fn select_first(&mut self) {
        if self.visible_count > 0 {
            self.table_state.select(Some(0));
            self.tracked_pid = None;
        }
    }

    /// Jump to the bottom of the list.
    pub fn select_last(&mut self) {
        if self.visible_count > 0 {
            self.table_state.select(Some(self.visible_count - 1));
            self.tracked_pid = None;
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

    /// Restore the table selection index to the row containing [`tracked_pid`].
    ///
    /// Call this **after** sorting and filtering but **before** rendering.
    /// If the tracked PID is no longer in the list (e.g. process exited),
    /// the selection is clamped to the nearest valid row.
    pub fn restore_selection_by_pid(&mut self, processes: &[ProcessSnapshot]) {
        let Some(pid) = self.tracked_pid else {
            return;
        };
        if let Some(idx) = processes.iter().position(|p| p.pid == pid) {
            self.table_state.select(Some(idx));
        } else {
            // Process gone — clamp to last visible row
            if processes.is_empty() {
                self.table_state.select(None);
                self.tracked_pid = None;
            } else {
                let clamped = self
                    .table_state
                    .selected()
                    .unwrap_or(0)
                    .min(processes.len() - 1);
                self.table_state.select(Some(clamped));
                // Update tracked PID to the process now at the clamped position
                self.tracked_pid = processes.get(clamped).map(|p| p.pid);
            }
        }
    }

    /// Update `tracked_pid` from the current table selection index.
    ///
    /// Call this whenever the user moves the selection manually
    /// (arrow keys, mouse click, Home/End, etc.).
    pub fn sync_tracked_pid(&mut self, processes: &[ProcessSnapshot]) {
        self.tracked_pid = self
            .table_state
            .selected()
            .and_then(|i| processes.get(i))
            .map(|p| p.pid);
    }

    /// Tag or untag the selected process, then move to the next row.
    ///
    /// Advancing afterwards is what makes tagging a run of processes a matter
    /// of pressing one key repeatedly, the way htop does it.
    pub fn toggle_tag(&mut self, processes: &[ProcessSnapshot]) {
        let Some(process) = self.table_state.selected().and_then(|i| processes.get(i)) else {
            return;
        };
        self.toggle_tag_process(process);
        self.select_next();
    }

    /// Tag `process` if it is untagged, untag it otherwise. Leaves the
    /// cursor alone — the tree view uses this with its own selection.
    pub fn toggle_tag_process(&mut self, process: &ProcessSnapshot) {
        if self.tags.remove(&process.pid).is_none() {
            self.tags.insert(process.pid, ProcessIdentity::of(process));
        }
    }

    /// Whether `pid` is tagged.
    pub fn is_tagged(&self, pid: u32) -> bool {
        self.tags.contains_key(&pid)
    }

    /// How many processes are tagged.
    pub fn tag_count(&self) -> usize {
        self.tags.len()
    }

    /// Drop the tag on `pid`, if any.
    pub fn untag(&mut self, pid: u32) {
        self.tags.remove(&pid);
    }

    /// Drop every tag.
    pub fn clear_tags(&mut self) {
        self.tags.clear();
    }

    /// Drop the tags of processes that are gone from `processes` (the full,
    /// unfiltered snapshot), including those whose PID now belongs to a
    /// different process. Call after every refresh.
    pub fn prune_tags(&mut self, processes: &[ProcessSnapshot]) {
        if self.tags.is_empty() {
            return;
        }
        let mut alive = std::collections::HashSet::with_capacity(self.tags.len());
        for process in processes {
            if self.tags.get(&process.pid) == Some(&ProcessIdentity::of(process)) {
                alive.insert(process.pid);
            }
        }
        self.tags.retain(|pid, _| alive.contains(pid));
    }

    /// Tagged processes among `processes`, in the order they are listed.
    ///
    /// Only processes whose identity still matches the tag count: a PID
    /// that was recycled since tagging belongs to something else entirely.
    pub fn tagged_processes<'a>(
        &self,
        processes: &'a [ProcessSnapshot],
    ) -> Vec<&'a ProcessSnapshot> {
        processes
            .iter()
            .filter(|p| self.tags.get(&p.pid) == Some(&ProcessIdentity::of(p)))
            .collect()
    }

    /// Set sort field directly (used for keyboard shortcuts).
    ///
    /// If the field is already active, toggles the sort direction instead.
    pub fn set_sort_field(&mut self, field: ProcessSortField) {
        if self.sort_field == field {
            self.sort_direction = self.sort_direction.toggle();
        } else {
            self.sort_field = field;
            // Default direction per field type
            self.sort_direction = match field {
                ProcessSortField::Name
                | ProcessSortField::User
                | ProcessSortField::Command
                | ProcessSortField::State => SortDirection::Ascending,
                _ => SortDirection::Descending,
            };
        }
    }

    /// Scroll the table one column to the right (increase column offset).
    ///
    /// The first column (PID) is always pinned, so `column_offset` applies
    /// to columns 1..N. The maximum offset is `total_columns - 2` so at
    /// least the pinned column + one data column remain visible.
    pub fn scroll_right(&mut self) {
        // 13 total columns, first is pinned → 12 scrollable, max offset = 11
        let max = PROCESS_COLUMN_COUNT.saturating_sub(2);
        if self.column_offset < max {
            self.column_offset += 1;
        }
    }

    /// Scroll the table one column to the left (decrease column offset).
    pub fn scroll_left(&mut self) {
        self.column_offset = self.column_offset.saturating_sub(1);
    }
}

/// Title spans showing a table's text filter, and a prompt while it is
/// being typed. Empty when there is neither.
pub(crate) fn filter_spans(theme: &Theme, filter: &str, active: bool) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if !filter.is_empty() || active {
        spans.push(Span::styled("Filter: ", Style::default().fg(theme.fg_dim)));
        spans.push(Span::styled(
            format!("\"{filter}\" "),
            Style::default()
                .fg(theme.alert_warning)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if active {
        spans.push(Span::styled(
            "[FILTER: Enter keeps, Esc clears] ",
            Style::default()
                .fg(theme.alert_warning)
                .add_modifier(Modifier::BOLD | Modifier::SLOW_BLINK),
        ));
    }
    spans
}

/// 📋 Render the process table.
///
/// The `processes` slice should already be sorted and filtered.
/// Supports horizontal scrolling: the first column (PID) is always
/// pinned, while `state.column_offset` controls how many of the
/// remaining columns are hidden on the left.
pub fn render_processes(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    processes: &[ProcessSnapshot],
    state: &mut ProcessTableState,
    is_focused: bool,
) {
    state.visible_count = processes.len();

    // A zero divisor would turn every reading into infinity.
    let cpu_divisor = if state.cpu_divisor > 0.0 {
        state.cpu_divisor
    } else {
        1.0
    };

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

    if state.tag_count() > 0 {
        title_spans.push(Span::styled(
            format!("{} tagged ", state.tag_count()),
            Style::default()
                .fg(theme.alert_careful)
                .add_modifier(Modifier::BOLD),
        ));
    }

    // Say when CPU% is a share of the whole machine rather than of one core,
    // otherwise the numbers look like the process simply went quiet.
    if cpu_divisor > 1.0 {
        title_spans.push(Span::styled(
            "CPU%: all cores ",
            Style::default().fg(theme.fg_highlight),
        ));
    }

    // Horizontal scroll indicator
    if state.column_offset > 0 {
        title_spans.push(Span::styled(
            format!(
                "◀{}/{}▶ ",
                state.column_offset + 1,
                PROCESS_COLUMN_COUNT - 1
            ),
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ));
    }

    title_spans.extend(filter_spans(theme, &state.filter, state.filter_active));

    let sort_hint = Line::from(vec![
        Span::styled(" Sort: ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "p",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("id ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "n",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("ame ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "u",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("ser ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "s",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("tate ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "c",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("pu ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "m",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("em% ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "d",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("isk-r ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "w",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("rite ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "S",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("wap ", Style::default().fg(theme.fg_dim)),
        Span::styled("t", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "i",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("me ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "/ ",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("filter ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "r",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("everse ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "◀▶",
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("scroll ", Style::default().fg(theme.fg_dim)),
    ]);

    let block = Block::default()
        .title(Line::from(title_spans))
        .title_bottom(sort_hint)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(if is_focused {
            theme.border_focused_style()
        } else {
            theme.border_style()
        });

    // --- Column definitions (all 14 columns) ---
    let all_columns: [(&str, ProcessSortField); PROCESS_COLUMN_COUNT] = [
        ("PID", ProcessSortField::Pid),
        ("Name", ProcessSortField::Name),
        ("User", ProcessSortField::User),
        ("State", ProcessSortField::State),
        ("CPU%", ProcessSortField::CpuPercent),
        ("MEM%", ProcessSortField::MemPercent),
        ("MEM", ProcessSortField::MemoryBytes),
        ("VIRT", ProcessSortField::VirtualMemory),
        ("Swap", ProcessSortField::Swap),
        ("THR", ProcessSortField::ThreadCount),
        ("Time", ProcessSortField::CpuTime),
        ("Disk", ProcessSortField::DiskRead),
        ("Command", ProcessSortField::Command),
    ];

    // Width each column needs to stay readable, and how hard it fights for the
    // space. PID identifies the row, CPU%/MEM% are what the table is usually
    // opened for, and Command says what the process actually is; the rest is
    // detail a narrow panel can do without.
    const COLUMN_FITS: [ColumnFit; PROCESS_COLUMN_COUNT] = [
        ColumnFit::new(8, 0),  // PID (plus room for the tag bullet)
        ColumnFit::new(15, 2), // Name
        ColumnFit::new(8, 7),  // User
        ColumnFit::new(5, 8),  // State
        ColumnFit::new(6, 1),  // CPU%
        ColumnFit::new(6, 3),  // MEM%
        ColumnFit::new(9, 5),  // MEM
        ColumnFit::new(9, 11), // VIRT
        ColumnFit::new(9, 10), // Swap
        ColumnFit::new(4, 12), // THR
        ColumnFit::new(9, 9),  // Time
        ColumnFit::new(10, 6), // Disk
        ColumnFit::new(12, 4), // Command (grows into whatever is left over)
    ];

    /// The trailing free-text column: it absorbs whatever width is left.
    const COMMAND_COLUMN: usize = PROCESS_COLUMN_COUNT - 1;

    // Inside the block, minus its two borders.
    let inner_width = area.width.saturating_sub(2);

    // Without horizontal scrolling, show what fits by priority. Once the user
    // scrolls they have asked for specific columns, so hand them a consecutive
    // run instead — still without clipping anything.
    let visible_columns: Vec<usize> = if state.column_offset == 0 {
        fit_columns(inner_width, TABLE_COLUMN_SPACING, &COLUMN_FITS)
    } else {
        let offset = state
            .column_offset
            .min(PROCESS_COLUMN_COUNT.saturating_sub(2));
        let min_widths: Vec<u16> = COLUMN_FITS.iter().map(|c| c.min_width).collect();
        fit_columns_from(
            inner_width,
            TABLE_COLUMN_SPACING,
            &min_widths,
            &[0],
            1 + offset,
        )
    };

    // ratatui clips a cell that overflows its column, which turns a long path
    // into a path that merely looks complete. Work out what the two text
    // columns really get and cut them ourselves, with an ellipsis to show it.
    let name_width = COLUMN_FITS[1].min_width as usize;
    let command_width = {
        let others: u16 = visible_columns
            .iter()
            .filter(|&&i| i != COMMAND_COLUMN)
            .map(|&i| COLUMN_FITS[i].min_width)
            .sum();
        let gaps = TABLE_COLUMN_SPACING * (visible_columns.len().saturating_sub(1) as u16);
        inner_width.saturating_sub(others + gaps) as usize
    };

    let header_cells: Vec<Cell> = visible_columns
        .iter()
        .map(|&i| {
            let (label, sort_field) = all_columns[i];
            // "Disk" column highlights for both DiskRead and DiskWrite sort.
            let is_active = state.sort_field == sort_field
                || (label == "Disk" && state.sort_field == ProcessSortField::DiskWrite);
            let header_label = if label == "Disk"
                && (state.sort_field == ProcessSortField::DiskRead
                    || state.sort_field == ProcessSortField::DiskWrite)
            {
                if state.sort_field == ProcessSortField::DiskRead {
                    "Disk↑R"
                } else {
                    "Disk↑W"
                }
            } else {
                label
            };
            let style = if is_active {
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default()
                    .fg(theme.proc_header)
                    .add_modifier(Modifier::BOLD)
            };
            Cell::from(header_label).style(style)
        })
        .collect();

    let header = Row::new(header_cells).height(1);

    let rows = processes.iter().map(|proc| {
        // Colour and weight follow the number shown, so with Irix mode off a
        // process busy on two of sixteen cores does not glow red.
        let shown_cpu = proc.cpu_percent / cpu_divisor;
        let cpu_color = theme.cpu_color_for_percent(shown_cpu);

        // Kernel threads get dimmed styling and a [K] prefix
        let dim = if proc.is_kernel_thread {
            Modifier::DIM
        } else {
            Modifier::empty()
        };

        let name_display = truncate_with_ellipsis(
            &if proc.is_kernel_thread {
                format!("[K] {}", proc.name)
            } else {
                proc.name.clone()
            },
            name_width,
        );

        let tagged = state.tags.contains_key(&proc.pid);

        // Build all 14 cells
        let all_cells: Vec<Cell> = vec![
            // PID — tagged rows carry a bullet, which reads at a glance
            // without spending a column on it.
            Cell::from(if tagged {
                format!("•{}", proc.pid)
            } else {
                proc.pid.to_string()
            })
            .style(if tagged {
                Style::default()
                    .fg(theme.alert_careful)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.fg_dim).add_modifier(dim)
            }),
            // Name
            Cell::from(name_display).style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else {
                        theme.fg_highlight
                    })
                    .add_modifier(dim),
            ),
            // User
            Cell::from(proc.user.as_str()).style(Style::default().fg(theme.fg).add_modifier(dim)),
            // State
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
            // CPU%
            Cell::from(format!("{shown_cpu:.1}")).style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else {
                        cpu_color
                    })
                    .add_modifier(if shown_cpu > 50.0 && !proc.is_kernel_thread {
                        Modifier::BOLD
                    } else {
                        dim
                    }),
            ),
            // MEM%
            Cell::from(format!("{:.1}", proc.mem_percent)).style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else if proc.mem_percent > 10.0 {
                        theme.alert_warning
                    } else if proc.mem_percent > 5.0 {
                        theme.mem_used
                    } else {
                        theme.fg
                    })
                    .add_modifier(if proc.mem_percent > 10.0 && !proc.is_kernel_thread {
                        Modifier::BOLD
                    } else {
                        dim
                    }),
            ),
            // MEM (absolute)
            Cell::from(format_bytes(proc.memory_bytes)).style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else if proc.mem_percent > 10.0 {
                        theme.alert_warning
                    } else {
                        theme.fg
                    })
                    .add_modifier(dim),
            ),
            // VIRT
            Cell::from(format_bytes(proc.virtual_memory_bytes))
                .style(Style::default().fg(theme.fg_dim).add_modifier(dim)),
            // Swap
            Cell::from(format_bytes(proc.swap_bytes)).style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else if proc.swap_bytes > 0 {
                        theme.alert_warning
                    } else {
                        theme.fg_dim
                    })
                    .add_modifier(dim),
            ),
            // THR
            Cell::from(proc.thread_count.to_string())
                .style(Style::default().fg(theme.fg_dim).add_modifier(dim)),
            // Time
            Cell::from(format_cpu_time(proc.cpu_time_secs))
                .style(Style::default().fg(theme.fg).add_modifier(dim)),
            // Disk I/O (combined R/W)
            Cell::from(format!(
                "{}/{}",
                format_bytes_short(proc.disk_read_bytes),
                format_bytes_short(proc.disk_written_bytes)
            ))
            .style(
                Style::default()
                    .fg(if proc.is_kernel_thread {
                        theme.fg_dim
                    } else if proc.disk_read_bytes > 0 || proc.disk_written_bytes > 0 {
                        theme.disk_read
                    } else {
                        theme.fg_dim
                    })
                    .add_modifier(dim),
            ),
            // Command
            Cell::from(truncate_with_ellipsis(&proc.command, command_width))
                .style(Style::default().fg(theme.fg_dim).add_modifier(dim)),
        ];

        // Select only visible columns
        let visible_cells: Vec<Cell> = visible_columns
            .iter()
            .map(|&i| all_cells[i].clone())
            .collect();

        Row::new(visible_cells)
    });

    // Widths come from the same table the column choice was made from, so what
    // was budgeted is what ratatui lays out. Command takes the leftover space.
    let widths: Vec<Constraint> = visible_columns
        .iter()
        .map(|&i| {
            if i == COMMAND_COLUMN {
                Constraint::Min(COLUMN_FITS[i].min_width)
            } else {
                Constraint::Length(COLUMN_FITS[i].min_width)
            }
        })
        .collect();

    // Remember where the headers ended up so a click can find them again.
    // The header sits one row below the block's top border.
    let header_area = Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: 1,
    };
    state.header_hits = header_hit_zones(header_area, &widths, TABLE_COLUMN_SPACING)
        .into_iter()
        .zip(visible_columns.iter())
        .map(|((start, end), &i)| (start, end, all_columns[i].1))
        .collect();

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    frame.render_stateful_widget(table, area, &mut state.table_state);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy_process() -> ProcessSnapshot {
        ProcessSnapshot {
            pid: 42,
            tgid: 42,
            name: "builder".into(),
            cpu_percent: 800.0,
            ..Default::default()
        }
    }

    fn render_table(state: &mut ProcessTableState) -> String {
        let theme = Theme::cyberpunk();
        let procs = vec![busy_process()];
        let backend = ratatui::backend::TestBackend::new(120, 6);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_processes(f, f.area(), &theme, &procs, state, false))
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .map(|(x, y)| buf[(x, y)].symbol())
            .collect()
    }

    fn procs(pids: &[u32]) -> Vec<ProcessSnapshot> {
        pids.iter()
            .map(|&pid| ProcessSnapshot {
                pid,
                tgid: pid,
                name: format!("proc{pid}"),
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn test_toggle_tag_marks_the_selection_and_steps_on() {
        let list = procs(&[1, 2, 3]);
        let mut state = ProcessTableState {
            visible_count: list.len(),
            ..Default::default()
        };
        state.table_state.select(Some(0));

        state.toggle_tag(&list);
        assert!(state.is_tagged(1));
        assert_eq!(
            state.table_state.selected(),
            Some(1),
            "tagging should advance so a run can be tagged by repeating the key"
        );

        state.toggle_tag(&list);
        assert!(state.is_tagged(2));
        assert_eq!(state.tag_count(), 2);
    }

    #[test]
    fn test_toggle_tag_untags_a_tagged_process() {
        let list = procs(&[1, 2]);
        let mut state = ProcessTableState {
            visible_count: list.len(),
            ..Default::default()
        };
        state.table_state.select(Some(0));
        state.toggle_tag(&list);
        state.table_state.select(Some(0));
        state.toggle_tag(&list);
        assert_eq!(state.tag_count(), 0);
    }

    #[test]
    fn test_clear_tags() {
        let list = procs(&[1, 2]);
        let mut state = ProcessTableState {
            visible_count: list.len(),
            ..Default::default()
        };
        state.table_state.select(Some(0));
        state.toggle_tag(&list);
        state.clear_tags();
        assert_eq!(state.tag_count(), 0);
    }

    fn tag_all(state: &mut ProcessTableState, list: &[ProcessSnapshot]) {
        for process in list {
            state.toggle_tag_process(process);
        }
    }

    #[test]
    fn test_tagged_processes_skips_processes_that_have_exited() {
        let mut state = ProcessTableState::default();
        tag_all(&mut state, &procs(&[1, 2, 999]));

        let still_running = procs(&[1, 2, 3]);
        let tagged: Vec<u32> = state
            .tagged_processes(&still_running)
            .iter()
            .map(|p| p.pid)
            .collect();
        assert_eq!(tagged, vec![1, 2]);
    }

    #[test]
    fn test_tagged_processes_skips_a_reused_pid() {
        let mut state = ProcessTableState::default();
        tag_all(&mut state, &procs(&[7]));

        let mut reused = procs(&[7]);
        reused[0].start_time_secs += 60; // same PID, newer process
        assert!(state.tagged_processes(&reused).is_empty());
    }

    #[test]
    fn test_prune_tags_drops_exited_and_reused_processes() {
        let mut state = ProcessTableState::default();
        tag_all(&mut state, &procs(&[1, 2, 3]));

        let mut snapshot = procs(&[1, 2]); // 3 exited
        snapshot[1].start_time_secs += 60; // 2 was reused
        state.prune_tags(&snapshot);
        assert!(state.is_tagged(1));
        assert!(
            !state.is_tagged(2),
            "a recycled PID must not inherit the tag"
        );
        assert!(!state.is_tagged(3));
        assert_eq!(state.tag_count(), 1);
    }

    #[test]
    fn test_tagged_rows_are_marked_in_the_table() {
        let mut state = ProcessTableState {
            visible_count: 1,
            ..Default::default()
        };
        state.toggle_tag_process(&busy_process());
        let text = render_table(&mut state);
        assert!(text.contains("•42"), "a tagged row should carry a bullet");
        assert!(text.contains("1 tagged"), "the title should count the tags");
    }

    #[test]
    fn test_cpu_percent_is_per_core_by_default() {
        let mut state = ProcessTableState::default();
        let text = render_table(&mut state);
        assert!(text.contains("800.0"), "expected the raw per-core reading");
    }

    #[test]
    fn test_cpu_percent_normalised_by_the_divisor() {
        let mut state = ProcessTableState {
            cpu_divisor: 8.0,
            ..Default::default()
        };
        let text = render_table(&mut state);
        assert!(text.contains("100.0"), "800% across 8 cores is 100%");
        assert!(
            text.contains("CPU%: all cores"),
            "the title should say the reading is normalised"
        );
    }

    #[test]
    fn test_cpu_colour_follows_the_value_shown() {
        // 160% of one core is 20% of an 8-core machine: a calm reading.
        let theme = Theme::cyberpunk();
        let procs = vec![ProcessSnapshot {
            cpu_percent: 160.0,
            ..busy_process()
        }];
        let mut state = ProcessTableState {
            cpu_divisor: 8.0,
            ..Default::default()
        };
        let backend = ratatui::backend::TestBackend::new(120, 6);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_processes(f, f.area(), &theme, &procs, &mut state, false))
            .unwrap();
        let buf = terminal.backend().buffer();
        let (x, y) = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width.saturating_sub(4)).map(move |x| (x, y)))
            .find(|&(x, y)| (0..4).map(|i| buf[(x + i, y)].symbol()).collect::<String>() == "20.0")
            .expect("the normalised reading is drawn");
        let cell = &buf[(x, y)];
        assert_eq!(cell.fg, theme.cpu_color_for_percent(20.0));
        assert!(
            !cell.modifier.contains(Modifier::BOLD),
            "20% is not worth shouting about"
        );
    }

    #[test]
    fn test_cpu_divisor_of_zero_does_not_produce_infinity() {
        let mut state = ProcessTableState {
            cpu_divisor: 0.0,
            ..Default::default()
        };
        let text = render_table(&mut state);
        assert!(text.contains("800.0"));
        assert!(!text.contains("inf"));
    }

    #[test]
    fn test_process_table_state_navigation() {
        let mut state = ProcessTableState {
            visible_count: 5,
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
        let mut state = ProcessTableState {
            visible_count: 10,
            ..Default::default()
        };

        state.select_last();
        assert_eq!(state.table_state.selected(), Some(9));

        state.select_first();
        assert_eq!(state.table_state.selected(), Some(0));
    }

    #[test]
    fn test_process_table_state_empty_navigation() {
        let mut state = ProcessTableState {
            visible_count: 0,
            ..Default::default()
        };

        state.select_next();
        assert_eq!(state.table_state.selected(), None);

        state.select_previous();
        assert_eq!(state.table_state.selected(), None);
    }

    #[test]
    fn test_scroll_right_left() {
        let mut state = ProcessTableState::default();
        assert_eq!(state.column_offset, 0);

        state.scroll_right();
        assert_eq!(state.column_offset, 1);

        state.scroll_right();
        assert_eq!(state.column_offset, 2);

        state.scroll_left();
        assert_eq!(state.column_offset, 1);

        state.scroll_left();
        assert_eq!(state.column_offset, 0);

        // Cannot go below 0
        state.scroll_left();
        assert_eq!(state.column_offset, 0);
    }

    #[test]
    fn test_scroll_right_max() {
        let mut state = ProcessTableState::default();
        // Max offset is PROCESS_COLUMN_COUNT - 2 = 12
        for _ in 0..20 {
            state.scroll_right();
        }
        assert_eq!(state.column_offset, PROCESS_COLUMN_COUNT - 2);
    }

    #[test]
    fn test_sort_direction_toggle() {
        let mut state = ProcessTableState::default();
        assert_eq!(state.sort_direction, SortDirection::Descending);

        state.toggle_sort_direction();
        assert_eq!(state.sort_direction, SortDirection::Ascending);
    }
}
