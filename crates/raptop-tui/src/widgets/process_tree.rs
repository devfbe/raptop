//! # 🌳 Process Tree Widget — Hierarchical Process Viewer
//!
//! ## What it does
//!
//! Renders the process hierarchy as an indented tree with **proper
//! Unicode tree-drawing characters** and expand/collapse support:
//!
//! ```text
//! ╭─ 🌳 Process Tree (142 procs) ────────────────────────────────╮
//! │       PID  User     CPU%  MEM%  MEM       State  Name        │
//! │ ▼     1    root     0.0   0.1   12.3 MiB  S      systemd     │
//! │ ├─▼   400  root     0.0   0.2   28.0 MiB  S      systemd-jo  │
//! │ │ └── 401  root     0.0   0.0   1.2 MiB   S      sd-journal  │
//! │ ├─►   500  root     0.0   0.1   8.4 MiB   S      sshd        │
//! │ └─▼   600  user     2.3   1.5   240 MiB   S      firefox     │
//! │   ├── 601  user     5.1   3.2   512 MiB   S      Web Content │
//! │   └── 602  user     0.8   0.5   80 MiB    S      GPU Process │
//! ╰──────────────────────────────────────────────────────────────╯
//! ```
//!
//! Tree-drawing characters used:
//! - `├──` — child with more siblings below
//! - `└──` — last child in group
//! - `│  ` — continuation line from ancestor
//! - `   ` — no continuation (ancestor was last child)
//! - `▼` — expanded node with children
//! - `►` — collapsed node with children
//!
//! ## Data source
//!
//! Consumes `&[ProcessSnapshot]` from `raptop-core`. Builds the tree
//! from `pid`/`ppid` relationships. Children are sorted by CPU%
//! descending within each group.
//!
//! ## Interactions
//!
//! - **Up/Down** — navigate selection
//! - **Space** — toggle expand/collapse on selected node
//! - **e** — expand all nodes
//! - **c** — collapse all nodes
//! - **Enter** — drill-down to process detail view
//! - **F9/x** — send signal to selected process
//!
//! ## Where it's used
//!
//! - **Tree** view — full-screen process tree

use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table, TableState},
};

use raptop_core::models::ProcessSnapshot;

use crate::{
    theme::{Theme, format_bytes},
    widgets::{
        process::{ProcessTableState, filter_spans},
        table_layout::row_window,
    },
};

/// 🌳 A node in the process tree.
#[derive(Debug, Clone)]
pub struct TreeNode {
    /// Process snapshot data.
    pub process: ProcessSnapshot,
    /// Depth in the tree (0 = root).
    pub depth: usize,
    /// Whether this node's children are expanded.
    pub expanded: bool,
    /// Whether this node has children.
    pub has_children: bool,
    /// Whether this node is the last child of its parent.
    pub is_last_child: bool,
    /// Index of the parent node in the same list (`None` for a root).
    /// Walking up these decides `│` vs ` ` continuation lines.
    pub parent: Option<usize>,
}

/// 🌳 State for the process tree view.
#[derive(Debug, Default)]
pub struct ProcessTreeState {
    /// Table scroll state.
    pub table_state: TableState,
    /// Total visible rows.
    pub visible_count: usize,
    /// Set of expanded PIDs. Changed only through the methods below, which
    /// keep the cached tree in step with it.
    expanded_pids: std::collections::HashSet<u32>,
    /// Bumped whenever `expanded_pids` changes.
    expansion_revision: u64,
    /// What the nodes handed out by the last render were built from.
    built_from: Option<TreeKey>,
    /// Whether to show kernel threads.
    pub show_kernel_threads: bool,
    /// Whether roots have been auto-expanded on first render.
    has_been_expanded: bool,
    /// PID of the selected process.
    ///
    /// The tree is rebuilt and its siblings re-sorted whenever the data
    /// changes, so a row index alone would slide to another process. After
    /// each rebuild the selection is moved back to this PID.
    pub tracked_pid: Option<u32>,
}

/// Everything a built tree depends on; while it stays the same the nodes
/// from the last build are still right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TreeKey {
    /// Version of the process list, as handed in by the caller.
    list_version: u64,
    /// [`ProcessTreeState::expansion_revision`] at build time.
    expansion_revision: u64,
    show_kernel_threads: bool,
}

impl ProcessTreeState {
    /// Select next row. `nodes` are the rows of the last render.
    pub fn select_next(&mut self, nodes: &[TreeNode]) {
        let i = self.table_state.selected().map_or(0, |i| i + 1);
        self.select_index(i, nodes);
    }

    /// Select previous row. `nodes` are the rows of the last render.
    pub(crate) fn select_prev(&mut self, nodes: &[TreeNode]) {
        let i = self
            .table_state
            .selected()
            .map_or(0, |i| i.saturating_sub(1));
        self.select_index(i, nodes);
    }

    /// Select row `index` (clamped to the last row) and remember its PID.
    pub fn select_index(&mut self, index: usize, nodes: &[TreeNode]) {
        if nodes.is_empty() {
            self.table_state.select(None);
            self.tracked_pid = None;
            return;
        }
        let index = index.min(nodes.len() - 1);
        self.table_state.select(Some(index));
        self.tracked_pid = Some(nodes[index].process.pid);
    }

    /// Put the selection back on [`Self::tracked_pid`] after the tree was
    /// rebuilt. If that process is no longer shown (it exited or its
    /// parent was collapsed), keep the row index, clamped to the tree.
    fn restore_selection(&mut self, nodes: &[TreeNode]) {
        let index = self
            .tracked_pid
            .and_then(|pid| nodes.iter().position(|n| n.process.pid == pid))
            .or(self.table_state.selected())
            .unwrap_or(0);
        self.select_index(index, nodes);
    }

    /// Toggle expand/collapse of the selected node.
    pub fn toggle_expand(&mut self, nodes: &[TreeNode]) {
        if let Some(idx) = self.table_state.selected()
            && idx < nodes.len()
        {
            let pid = nodes[idx].process.pid;
            if nodes[idx].has_children {
                if !self.expanded_pids.remove(&pid) {
                    self.expanded_pids.insert(pid);
                }
                self.expansion_revision += 1;
            }
        }
    }

    /// Expand all nodes.
    pub fn expand_all(&mut self, processes: &[ProcessSnapshot]) {
        self.expanded_pids.extend(processes.iter().map(|p| p.pid));
        self.expansion_revision += 1;
    }

    /// Collapse all nodes.
    pub(crate) fn collapse_all(&mut self) {
        self.expanded_pids.clear();
        self.expansion_revision += 1;
    }

    /// The PIDs whose children are shown.
    #[cfg(test)]
    pub(crate) fn expanded_pids(&self) -> &std::collections::HashSet<u32> {
        &self.expanded_pids
    }

    /// Get the PID of the currently selected node.
    pub(crate) fn selected_pid(&self, nodes: &[TreeNode]) -> Option<u32> {
        self.table_state
            .selected()
            .and_then(|i| nodes.get(i))
            .map(|n| n.process.pid)
    }
}

/// The parent/child structure of a process list.
struct Forest<'a> {
    /// Top-level processes, busiest first.
    roots: Vec<&'a ProcessSnapshot>,
    /// Children of each PID, busiest first.
    children: std::collections::HashMap<u32, Vec<&'a ProcessSnapshot>>,
}

/// Order siblings busiest first, by PID among equals. `total_cmp` keeps
/// this a total order even for a NaN reading, which `sort_by` requires.
fn by_cpu_descending(a: &&ProcessSnapshot, b: &&ProcessSnapshot) -> std::cmp::Ordering {
    b.cpu_percent
        .total_cmp(&a.cpu_percent)
        .then_with(|| a.pid.cmp(&b.pid))
}

impl<'a> Forest<'a> {
    /// Link up the processes that are shown (kernel threads only with
    /// `show_kernel_threads`).
    ///
    /// A process becomes a root when its parent is not shown — even when the
    /// parent exists but is a hidden kernel thread — and when it is its own
    /// parent. Processes caught in a parent cycle (a torn snapshot) are not
    /// reachable from any root; the first of each cycle is made a root too,
    /// so nothing silently vanishes from the tree.
    fn new(processes: &'a [ProcessSnapshot], show_kernel_threads: bool) -> Self {
        use std::collections::{HashMap, HashSet};

        let shown: Vec<&ProcessSnapshot> = processes
            .iter()
            .filter(|p| show_kernel_threads || !p.is_kernel_thread)
            .collect();
        let shown_pids: HashSet<u32> = shown.iter().map(|p| p.pid).collect();

        let mut roots = Vec::new();
        let mut children: HashMap<u32, Vec<&ProcessSnapshot>> = HashMap::new();
        for &proc in &shown {
            match proc.ppid {
                Some(ppid) if ppid != proc.pid && shown_pids.contains(&ppid) => {
                    children.entry(ppid).or_default().push(proc);
                }
                _ => roots.push(proc),
            }
        }

        // Everything reachable from a root; whatever is left sits in a cycle.
        let mut reached: HashSet<u32> = HashSet::with_capacity(shown.len());
        let mut stack: Vec<u32> = roots.iter().map(|p| p.pid).collect();
        let mark = |stack: &mut Vec<u32>, reached: &mut HashSet<u32>| {
            while let Some(pid) = stack.pop() {
                if reached.insert(pid)
                    && let Some(kids) = children.get(&pid)
                {
                    stack.extend(kids.iter().map(|k| k.pid));
                }
            }
        };
        mark(&mut stack, &mut reached);
        for &proc in &shown {
            if !reached.contains(&proc.pid) {
                roots.push(proc);
                stack.push(proc.pid);
                mark(&mut stack, &mut reached);
            }
        }

        roots.sort_by(by_cpu_descending);
        for kids in children.values_mut() {
            kids.sort_by(by_cpu_descending);
        }
        Self { roots, children }
    }
}

/// Build the visible tree nodes from a flat process list.
///
/// Walks the tree depth-first without recursion — a process tree can be
/// arbitrarily deep — and never visits a process twice, so a parent cycle
/// cannot loop forever. Only expanded nodes have their children listed.
pub(crate) fn build_tree(
    processes: &[ProcessSnapshot],
    expanded: &std::collections::HashSet<u32>,
    show_kernel_threads: bool,
) -> Vec<TreeNode> {
    let forest = Forest::new(processes, show_kernel_threads);
    let mut nodes = Vec::new();
    let mut visited = std::collections::HashSet::new();

    /// A node still to be listed: (process, depth, is_last_child, parent index).
    type Pending<'p> = (&'p ProcessSnapshot, usize, bool, Option<usize>);
    /// Queue `kids` so they pop off the stack in display order.
    fn push_children<'p>(
        stack: &mut Vec<Pending<'p>>,
        kids: &[&'p ProcessSnapshot],
        depth: usize,
        parent: Option<usize>,
    ) {
        let count = kids.len();
        for (i, &kid) in kids.iter().enumerate().rev() {
            stack.push((kid, depth, i + 1 == count, parent));
        }
    }

    let mut stack: Vec<Pending> = Vec::new();
    push_children(&mut stack, &forest.roots, 0, None);

    while let Some((proc, depth, is_last_child, parent)) = stack.pop() {
        if !visited.insert(proc.pid) {
            continue;
        }
        let kids = forest
            .children
            .get(&proc.pid)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let is_expanded = expanded.contains(&proc.pid);
        let index = nodes.len();
        nodes.push(TreeNode {
            process: proc.clone(),
            depth,
            expanded: is_expanded,
            has_children: !kids.is_empty(),
            is_last_child,
            parent,
        });
        if is_expanded {
            push_children(&mut stack, kids, depth + 1, Some(index));
        }
    }

    nodes
}

/// PIDs of the processes at the top of the tree.
fn root_pids(processes: &[ProcessSnapshot], show_kernel_threads: bool) -> Vec<u32> {
    Forest::new(processes, show_kernel_threads)
        .roots
        .iter()
        .map(|p| p.pid)
        .collect()
}

/// Deepest level whose continuation line is still drawn; deeper ancestors
/// are summed up by a leading `…` so a pathological chain cannot push the
/// names off screen.
const MAX_DRAWN_DEPTH: usize = 32;

/// For node `index`, whether each ancestor from depth 1 down to its parent
/// was the last child of its own parent (outermost first).
fn ancestor_is_last(nodes: &[TreeNode], index: usize) -> Vec<bool> {
    let mut flags = Vec::new();
    let mut current = nodes.get(index).and_then(|n| n.parent);
    while let Some(i) = current {
        let Some(ancestor) = nodes.get(i) else {
            break;
        };
        if ancestor.depth == 0 || flags.len() >= MAX_DRAWN_DEPTH {
            break;
        }
        flags.push(ancestor.is_last_child);
        current = ancestor.parent;
    }
    flags.reverse();
    flags
}

/// Build the tree-drawing prefix string for a node.
///
/// The prefix consists of:
/// 1. Continuation lines from ancestors (`│  ` or `   `)
/// 2. Branch connector (`├─` or `└─`)
/// 3. Expand/collapse icon (`▼`/`►` or `─` for leaves)
///
/// `ancestor_is_last` holds, for each ancestor from depth 1 down to the
/// parent, whether it was the last child — see [`ancestor_is_last`]. Root
/// nodes (depth 0) only get the expand/collapse icon.
fn build_tree_prefix(node: &TreeNode, ancestor_is_last: &[bool]) -> String {
    let mut prefix = String::new();

    if node.depth == 0 {
        // Root node — just the expand/collapse icon
        if node.has_children {
            prefix.push(if node.expanded { '▼' } else { '►' });
            prefix.push(' ');
        } else {
            prefix.push_str("  ");
        }
        return prefix;
    }

    // One column per ancestor below the roots: a line where that ancestor
    // has siblings still to come, blank where it was the last child.
    if ancestor_is_last.len() + 1 < node.depth {
        prefix.push('…');
    }
    for &last in ancestor_is_last {
        prefix.push_str(if last { "   " } else { "│  " });
    }

    // Branch connector for this node
    if node.is_last_child {
        prefix.push_str("└─");
    } else {
        prefix.push_str("├─");
    }

    // Expand/collapse icon
    if node.has_children {
        prefix.push(if node.expanded { '▼' } else { '►' });
    } else {
        prefix.push('─');
    }
    prefix.push(' ');

    prefix
}

/// 🌳 Render the process tree.
///
/// `table` is the flat table's state, whose tags and filter the tree shares:
/// tagged rows get the same bullet, and the filter prompt shows here too.
///
/// `nodes` holds the tree's rows and is kept between frames: it is only
/// rebuilt when `list_version` (which the caller bumps whenever `processes`
/// changes), the expanded nodes or the kernel-thread setting change, so
/// redraws in between cost nothing. Only the rows on screen are drawn.
#[allow(clippy::too_many_arguments)]
pub fn render_process_tree(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    processes: &[ProcessSnapshot],
    list_version: u64,
    state: &mut ProcessTreeState,
    table: &ProcessTableState,
    nodes: &mut Vec<TreeNode>,
) {
    // Auto-expand root processes on first render so the tree isn't empty
    if !state.has_been_expanded && !processes.is_empty() {
        state.has_been_expanded = true;
        // Expand all root processes (pid 1 and any other top-level)
        state
            .expanded_pids
            .extend(root_pids(processes, state.show_kernel_threads));
        state.expansion_revision += 1;
    }

    let key = TreeKey {
        list_version,
        expansion_revision: state.expansion_revision,
        show_kernel_threads: state.show_kernel_threads,
    };
    if state.built_from != Some(key) {
        *nodes = build_tree(processes, &state.expanded_pids, state.show_kernel_threads);
        state.built_from = Some(key);
    }
    state.visible_count = nodes.len();
    state.restore_selection(nodes);

    let shown_count = processes
        .iter()
        .filter(|p| state.show_kernel_threads || !p.is_kernel_thread)
        .count();
    let mut title_spans = vec![
        Span::styled(
            " 🌳 Process Tree ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("({shown_count} procs) "),
            Style::default().fg(theme.fg_dim),
        ),
    ];
    title_spans.extend(filter_spans(theme, &table.filter, table.filter_active));

    let block = Block::default()
        .title(Line::from(title_spans))
        .title_bottom(Line::from(vec![
            Span::styled(
                " Space",
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(":expand/collapse ", Style::default().fg(theme.fg_dim)),
            Span::styled(
                "e",
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(":expand-all ", Style::default().fg(theme.fg_dim)),
            Span::styled(
                "c",
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(":collapse-all ", Style::default().fg(theme.fg_dim)),
            Span::styled(
                "Enter",
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(":details ", Style::default().fg(theme.fg_dim)),
            Span::styled(
                "F9/x",
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(":signal ", Style::default().fg(theme.fg_dim)),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    if nodes.is_empty() {
        frame.render_widget(block, area);
        return;
    }

    let header_cells = ["PID", "User", "CPU%", "MEM%", "MEM", "State", "Name"]
        .iter()
        .map(|h| {
            Cell::from(*h).style(
                Style::default()
                    .fg(theme.proc_header)
                    .add_modifier(Modifier::BOLD),
            )
        });

    let header = Row::new(header_cells).height(1);

    // A zero divisor would turn every reading into infinity.
    let cpu_divisor = if table.cpu_divisor > 0.0 {
        table.cpu_divisor
    } else {
        1.0
    };
    // Only the rows on screen are built: border, header and border take 3.
    let window = row_window(
        &mut state.table_state,
        nodes.len(),
        usize::from(area.height.saturating_sub(3)),
    );
    let rows = window.range().map(|index| {
        let node = &nodes[index];
        let proc = &node.process;

        // Build proper tree-drawing prefix
        let tree_prefix = build_tree_prefix(node, &ancestor_is_last(nodes, index));

        // The same per-core / whole-machine reading (`I`) as the table.
        let shown_cpu = proc.cpu_percent / cpu_divisor;
        let cpu_color = theme.cpu_color_for_percent(shown_cpu);
        let tagged = table.is_tagged(proc.pid);

        Row::new(vec![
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
                Style::default().fg(theme.fg_dim)
            }),
            Cell::from(proc.user.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(format!("{shown_cpu:.1}"))
                .style(Style::default().fg(cpu_color).add_modifier(Modifier::BOLD)),
            Cell::from(format!("{:.1}", proc.mem_percent)).style(Style::default().fg(
                if proc.mem_percent > 10.0 {
                    theme.alert_warning
                } else if proc.mem_percent > 5.0 {
                    theme.mem_used
                } else {
                    theme.fg
                },
            )),
            Cell::from(format_bytes(proc.memory_bytes)).style(Style::default().fg(theme.mem_used)),
            Cell::from(proc.state.to_string()).style(Style::default().fg(theme.fg_dim)),
            // Branch and name belong together: an indent column of its own
            // would leave the name floating at the far side of the panel,
            // disconnected from the branch that explains where it sits.
            Cell::from(Line::from(vec![
                Span::styled(tree_prefix, Style::default().fg(theme.border_focused)),
                Span::styled(
                    proc.name.clone(),
                    Style::default()
                        .fg(theme.fg_highlight)
                        .add_modifier(Modifier::BOLD),
                ),
            ])),
        ])
    });

    let widths = [
        Constraint::Length(8),  // PID
        Constraint::Length(10), // User
        Constraint::Length(7),  // CPU%
        Constraint::Length(6),  // MEM%
        Constraint::Length(9),  // MEM
        Constraint::Length(5),  // State
        Constraint::Min(20),    // Tree branch + name
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    let mut window_state = window.state;
    frame.render_stateful_widget(table, area, &mut window_state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_tree_empty() {
        let procs = vec![];
        let expanded = std::collections::HashSet::new();
        let nodes = build_tree(&procs, &expanded, false);
        assert!(nodes.is_empty());
    }

    #[test]
    fn test_build_tree_simple_hierarchy() {
        let procs = vec![
            ProcessSnapshot {
                pid: 1,
                ppid: None,
                name: "init".into(),
                ..Default::default()
            },
            ProcessSnapshot {
                pid: 100,
                ppid: Some(1),
                name: "bash".into(),
                ..Default::default()
            },
            ProcessSnapshot {
                pid: 200,
                ppid: Some(1),
                name: "nginx".into(),
                ..Default::default()
            },
        ];
        let mut expanded = std::collections::HashSet::new();
        expanded.insert(1);

        let nodes = build_tree(&procs, &expanded, false);
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0].process.pid, 1);
        assert_eq!(nodes[0].depth, 0);
        assert!(nodes[0].has_children);
        // Last child of init should have is_last_child = true
        assert!(nodes[nodes.len() - 1].is_last_child);
    }

    #[test]
    fn test_build_tree_collapsed() {
        let procs = vec![
            ProcessSnapshot {
                pid: 1,
                ppid: None,
                name: "init".into(),
                ..Default::default()
            },
            ProcessSnapshot {
                pid: 100,
                ppid: Some(1),
                name: "bash".into(),
                ..Default::default()
            },
        ];
        let expanded = std::collections::HashSet::new();

        let nodes = build_tree(&procs, &expanded, false);
        // Only root should be visible when collapsed
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].process.pid, 1);
    }

    fn proc(pid: u32, ppid: Option<u32>) -> ProcessSnapshot {
        ProcessSnapshot {
            pid,
            tgid: pid,
            ppid,
            name: format!("p{pid}"),
            ..Default::default()
        }
    }

    fn all_pids(procs: &[ProcessSnapshot]) -> std::collections::HashSet<u32> {
        procs.iter().map(|p| p.pid).collect()
    }

    fn shown_pids(nodes: &[TreeNode]) -> Vec<u32> {
        let mut pids: Vec<u32> = nodes.iter().map(|n| n.process.pid).collect();
        pids.sort_unstable();
        pids
    }

    #[test]
    fn test_child_of_a_hidden_kernel_thread_is_still_shown() {
        let mut kthreadd = proc(2, None);
        kthreadd.is_kernel_thread = true;
        let procs = vec![proc(1, None), kthreadd, proc(500, Some(2))];
        let nodes = build_tree(&procs, &all_pids(&procs), false);
        assert_eq!(shown_pids(&nodes), vec![1, 500]);
    }

    #[test]
    fn test_process_that_is_its_own_parent_is_shown() {
        let procs = vec![proc(1, None), proc(7, Some(7))];
        let nodes = build_tree(&procs, &all_pids(&procs), false);
        assert_eq!(shown_pids(&nodes), vec![1, 7]);
    }

    #[test]
    fn test_parent_cycle_is_shown_and_terminates() {
        // A torn snapshot can show two processes as each other's parent.
        let procs = vec![proc(1, None), proc(10, Some(11)), proc(11, Some(10))];
        let nodes = build_tree(&procs, &all_pids(&procs), false);
        assert_eq!(shown_pids(&nodes), vec![1, 10, 11]);
    }

    #[test]
    fn test_very_deep_tree_does_not_overflow_the_stack() {
        let depth = 200_000u32;
        let procs: Vec<ProcessSnapshot> = (1..=depth)
            .map(|pid| proc(pid, (pid > 1).then(|| pid - 1)))
            .collect();
        let nodes = build_tree(&procs, &all_pids(&procs), false);
        assert_eq!(nodes.len(), depth as usize);
        assert_eq!(nodes.last().map(|n| n.depth), Some(depth as usize - 1));
    }

    #[test]
    fn test_nan_cpu_readings_sort_without_panicking() {
        let procs: Vec<ProcessSnapshot> = (1..=200u32)
            .map(|pid| ProcessSnapshot {
                cpu_percent: if pid % 3 == 0 { f32::NAN } else { pid as f32 },
                ..proc(pid, (pid > 1).then_some(1))
            })
            .collect();
        let nodes = build_tree(&procs, &all_pids(&procs), false);
        assert_eq!(nodes.len(), 200);
    }

    #[test]
    fn test_tree_follows_the_irix_setting() {
        let theme = crate::theme::Theme::cyberpunk();
        let procs = vec![ProcessSnapshot {
            cpu_percent: 800.0,
            ..proc(1, None)
        }];
        let mut state = ProcessTreeState::default();
        let table = ProcessTableState {
            cpu_divisor: 8.0,
            ..Default::default()
        };
        let backend = ratatui::backend::TestBackend::new(80, 6);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_process_tree(
                    frame,
                    frame.area(),
                    &theme,
                    &procs,
                    0,
                    &mut state,
                    &table,
                    &mut Vec::new(),
                );
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let text: String = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .map(|pos| buf[pos].symbol().to_string())
            .collect();
        assert!(text.contains("100.0"), "800% over 8 cores: {text}");
    }

    #[test]
    fn test_tree_is_only_rebuilt_when_its_inputs_change() {
        let theme = crate::theme::Theme::cyberpunk();
        let procs = vec![proc(1, None), proc(2, Some(1))];
        let table = ProcessTableState::default();
        let mut state = ProcessTreeState::default();
        let mut nodes = Vec::new();
        let backend = ratatui::backend::TestBackend::new(80, 8);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let mut draw = |procs: &[ProcessSnapshot],
                        version: u64,
                        state: &mut ProcessTreeState,
                        nodes: &mut Vec<TreeNode>| {
            terminal
                .draw(|frame| {
                    render_process_tree(
                        frame,
                        frame.area(),
                        &theme,
                        procs,
                        version,
                        state,
                        &table,
                        nodes,
                    );
                })
                .unwrap();
        };
        draw(&procs, 1, &mut state, &mut nodes);
        assert_eq!(nodes.len(), 2);

        // Same version: the nodes are reused as they are.
        nodes[1].process.name = "marker".into();
        draw(&procs, 1, &mut state, &mut nodes);
        assert_eq!(nodes[1].process.name, "marker");

        // A new list version rebuilds.
        draw(&procs, 2, &mut state, &mut nodes);
        assert_eq!(nodes[1].process.name, "p2");

        // So does collapsing.
        state.collapse_all();
        draw(&procs, 2, &mut state, &mut nodes);
        assert_eq!(nodes.len(), 1);
    }

    #[test]
    fn test_title_counts_only_the_processes_shown() {
        let theme = crate::theme::Theme::cyberpunk();
        let mut kthread = proc(2, None);
        kthread.is_kernel_thread = true;
        let procs = vec![proc(1, None), kthread];
        let mut state = ProcessTreeState::default();
        let table = ProcessTableState::default();
        let backend = ratatui::backend::TestBackend::new(80, 8);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_process_tree(
                    frame,
                    frame.area(),
                    &theme,
                    &procs,
                    0,
                    &mut state,
                    &table,
                    &mut Vec::new(),
                );
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let title: String = (0..buf.area.width)
            .map(|x| buf[(x, 0)].symbol().to_string())
            .collect();
        assert!(title.contains("(1 procs)"), "{title}");
    }

    #[test]
    fn test_tree_state_navigation() {
        let procs: Vec<ProcessSnapshot> = (1..=5)
            .map(|pid| ProcessSnapshot {
                pid,
                ..Default::default()
            })
            .collect();
        let nodes = build_tree(&procs, &std::collections::HashSet::new(), false);
        let mut state = ProcessTreeState::default();
        state.select_next(&nodes);
        assert_eq!(state.table_state.selected(), Some(0));
        state.select_next(&nodes);
        assert_eq!(state.table_state.selected(), Some(1));
        assert_eq!(state.tracked_pid, Some(nodes[1].process.pid));
        state.select_prev(&nodes);
        assert_eq!(state.table_state.selected(), Some(0));
    }

    #[test]
    fn test_select_next_stops_at_the_last_row() {
        let procs = vec![ProcessSnapshot {
            pid: 7,
            ..Default::default()
        }];
        let nodes = build_tree(&procs, &std::collections::HashSet::new(), false);
        let mut state = ProcessTreeState::default();
        state.table_state.select(Some(5)); // stale index from a bigger tree
        state.select_next(&nodes);
        assert_eq!(state.table_state.selected(), Some(0));
        assert_eq!(state.selected_pid(&nodes), Some(7));
    }

    #[test]
    fn test_tagged_processes_are_marked_in_the_tree() {
        let theme = crate::theme::Theme::cyberpunk();
        let procs = vec![
            ProcessSnapshot {
                pid: 42,
                name: "tagged".into(),
                ..Default::default()
            },
            ProcessSnapshot {
                pid: 43,
                name: "plain".into(),
                ..Default::default()
            },
        ];
        let mut table = ProcessTableState::default();
        table.toggle_tag_process(&procs[0]);
        let mut state = ProcessTreeState::default();
        let backend = ratatui::backend::TestBackend::new(80, 8);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_process_tree(
                    frame,
                    frame.area(),
                    &theme,
                    &procs,
                    0,
                    &mut state,
                    &table,
                    &mut Vec::new(),
                );
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let text: String = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .map(|pos| buf[pos].symbol().to_string())
            .collect();
        assert!(text.contains("•42"), "a tagged row should carry a bullet");
        assert!(!text.contains("•43"));
    }

    fn node(depth: usize, expanded: bool, has_children: bool, is_last_child: bool) -> TreeNode {
        TreeNode {
            process: ProcessSnapshot::default(),
            depth,
            expanded,
            has_children,
            is_last_child,
            parent: None,
        }
    }

    #[test]
    fn test_tree_prefix_root_expanded() {
        assert_eq!(build_tree_prefix(&node(0, true, true, true), &[]), "▼ ");
    }

    #[test]
    fn test_tree_prefix_root_collapsed() {
        assert_eq!(build_tree_prefix(&node(0, false, true, true), &[]), "► ");
    }

    #[test]
    fn test_tree_prefix_leaf_root() {
        assert_eq!(build_tree_prefix(&node(0, false, false, true), &[]), "  ");
    }

    #[test]
    fn test_tree_prefix_first_child() {
        // depth=1: no continuation lines, branch = ├─, leaf = ─
        assert_eq!(
            build_tree_prefix(&node(1, false, false, false), &[]),
            "├── "
        );
    }

    #[test]
    fn test_tree_prefix_last_child() {
        assert_eq!(build_tree_prefix(&node(1, false, false, true), &[]), "└── ");
    }

    #[test]
    fn test_tree_prefix_nested_with_continuation() {
        // Grandchild whose parent has siblings below it → │
        assert_eq!(
            build_tree_prefix(&node(2, false, true, true), &[false]),
            "│  └─► "
        );
    }

    #[test]
    fn test_tree_prefix_nested_no_continuation() {
        // Grandchild whose parent was the last child → spaces
        assert_eq!(
            build_tree_prefix(&node(2, true, true, false), &[true]),
            "   ├─▼ "
        );
    }

    #[test]
    fn test_continuation_lines_follow_the_parent_not_the_root() {
        // ▼ a            (a has a sibling root below)
        //   └─▼ b        (b is a's last child)
        //      └── c     ← no │ under b: nothing follows b
        // ▼ z
        let procs = vec![
            ProcessSnapshot {
                cpu_percent: 2.0,
                ..proc(1, None)
            },
            proc(2, Some(1)),
            proc(3, Some(2)),
            proc(4, None),
        ];
        let nodes = build_tree(&procs, &all_pids(&procs), false);
        let pids: Vec<u32> = nodes.iter().map(|n| n.process.pid).collect();
        assert_eq!(pids, vec![1, 2, 3, 4]);
        assert_eq!(
            build_tree_prefix(&nodes[2], &ancestor_is_last(&nodes, 2)),
            "   └── "
        );
    }

    #[test]
    fn test_very_deep_nodes_get_a_bounded_prefix() {
        let procs: Vec<ProcessSnapshot> = (1..=100u32)
            .map(|pid| proc(pid, (pid > 1).then(|| pid - 1)))
            .collect();
        let nodes = build_tree(&procs, &all_pids(&procs), false);
        let last = nodes.len() - 1;
        let prefix = build_tree_prefix(&nodes[last], &ancestor_is_last(&nodes, last));
        assert!(prefix.starts_with('…'), "{prefix}");
        assert!(
            prefix.chars().count() <= 3 * MAX_DRAWN_DEPTH + 5,
            "{prefix}"
        );
    }
}
