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
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table, TableState},
    Frame,
};

use raptop_core::models::ProcessSnapshot;

use crate::{
    theme::{format_bytes, Theme},
    widgets::process::{filter_spans, ProcessTableState},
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
    /// For each ancestor depth 1..=depth, whether that ancestor was the
    /// last child of *its* parent. Used to decide `│` vs ` ` continuation.
    pub ancestor_is_last: Vec<bool>,
}

/// 🌳 State for the process tree view.
#[derive(Debug, Default)]
pub struct ProcessTreeState {
    /// Table scroll state.
    pub table_state: TableState,
    /// Total visible rows.
    pub visible_count: usize,
    /// Set of expanded PIDs.
    pub expanded_pids: std::collections::HashSet<u32>,
    /// Whether to show kernel threads.
    pub show_kernel_threads: bool,
    /// Whether roots have been auto-expanded on first render.
    has_been_expanded: bool,
    /// PID of the selected process.
    ///
    /// The tree is rebuilt and its siblings re-sorted on every frame, so a
    /// row index alone would slide to another process. After each rebuild
    /// the selection is moved back to this PID.
    pub tracked_pid: Option<u32>,
}

impl ProcessTreeState {
    /// Select next row. `nodes` are the rows of the last render.
    pub fn select_next(&mut self, nodes: &[TreeNode]) {
        let i = self.table_state.selected().map_or(0, |i| i + 1);
        self.select_index(i, nodes);
    }

    /// Select previous row. `nodes` are the rows of the last render.
    pub fn select_prev(&mut self, nodes: &[TreeNode]) {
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
        if let Some(idx) = self.table_state.selected() {
            if idx < nodes.len() {
                let pid = nodes[idx].process.pid;
                if nodes[idx].has_children {
                    if self.expanded_pids.contains(&pid) {
                        self.expanded_pids.remove(&pid);
                    } else {
                        self.expanded_pids.insert(pid);
                    }
                }
            }
        }
    }

    /// Expand all nodes.
    pub fn expand_all(&mut self, processes: &[ProcessSnapshot]) {
        for p in processes {
            self.expanded_pids.insert(p.pid);
        }
    }

    /// Collapse all nodes.
    pub fn collapse_all(&mut self) {
        self.expanded_pids.clear();
    }

    /// Get the PID of the currently selected node.
    pub fn selected_pid(&self, nodes: &[TreeNode]) -> Option<u32> {
        self.table_state
            .selected()
            .and_then(|i| nodes.get(i))
            .map(|n| n.process.pid)
    }
}

/// Build the visible tree nodes from a flat process list.
///
/// This function performs a DFS traversal, computing for each node
/// whether it's the last sibling and what the ancestor chain looks
/// like — information needed to draw proper tree lines.
pub fn build_tree(
    processes: &[ProcessSnapshot],
    expanded: &std::collections::HashSet<u32>,
    show_kernel_threads: bool,
) -> Vec<TreeNode> {
    use std::collections::{HashMap, HashSet};

    // Build parent-child map
    let mut children_map: HashMap<u32, Vec<&ProcessSnapshot>> = HashMap::new();
    let pid_set: HashSet<u32> = processes.iter().map(|p| p.pid).collect();

    for proc in processes {
        if !show_kernel_threads && proc.is_kernel_thread {
            continue;
        }
        let parent = proc.ppid.unwrap_or(0);
        children_map.entry(parent).or_default().push(proc);
    }

    // Sort children by CPU descending
    for children in children_map.values_mut() {
        children.sort_by(|a, b| {
            b.cpu_percent
                .partial_cmp(&a.cpu_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }

    // DFS traversal to build visible nodes
    let mut nodes = Vec::new();

    // Find root processes (ppid not in pid_set, or ppid == 0)
    let mut roots: Vec<&ProcessSnapshot> = processes
        .iter()
        .filter(|p| {
            if !show_kernel_threads && p.is_kernel_thread {
                return false;
            }
            p.ppid.is_none() || !pid_set.contains(&p.ppid.unwrap_or(0))
        })
        .collect();
    roots.sort_by(|a, b| {
        b.cpu_percent
            .partial_cmp(&a.cpu_percent)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    /// DFS helper that tracks the ancestor "is_last" chain for tree-line drawing.
    #[allow(clippy::too_many_arguments)]
    fn dfs(
        pid: u32,
        depth: usize,
        is_last: bool,
        ancestor_is_last: &[bool],
        children_map: &HashMap<u32, Vec<&ProcessSnapshot>>,
        expanded: &HashSet<u32>,
        nodes: &mut Vec<TreeNode>,
        proc: &ProcessSnapshot,
    ) {
        let has_children = children_map.get(&pid).is_some_and(|c| !c.is_empty());
        let is_expanded = expanded.contains(&pid);

        nodes.push(TreeNode {
            process: proc.clone(),
            depth,
            expanded: is_expanded,
            has_children,
            is_last_child: is_last,
            ancestor_is_last: ancestor_is_last.to_vec(),
        });

        if is_expanded {
            if let Some(children) = children_map.get(&pid) {
                let count = children.len();
                for (i, child) in children.iter().enumerate() {
                    let child_is_last = i == count - 1;
                    // Build ancestor chain for the child: our chain + our own is_last status
                    let mut child_ancestors = ancestor_is_last.to_vec();
                    child_ancestors.push(is_last);
                    dfs(
                        child.pid,
                        depth + 1,
                        child_is_last,
                        &child_ancestors,
                        children_map,
                        expanded,
                        nodes,
                        child,
                    );
                }
            }
        }
    }

    let root_count = roots.len();
    for (i, root) in roots.iter().enumerate() {
        let is_last = i == root_count - 1;
        dfs(
            root.pid,
            0,
            is_last,
            &[],
            &children_map,
            expanded,
            &mut nodes,
            root,
        );
    }

    nodes
}

/// Build the tree-drawing prefix string for a node.
///
/// The prefix consists of:
/// 1. Continuation lines from ancestors (`│  ` or `   `)
/// 2. Branch connector (`├─` or `└─`)
/// 3. Expand/collapse icon (`▼`/`►` or `─` for leaves)
///
/// Root nodes (depth 0) only get the expand/collapse icon.
fn build_tree_prefix(node: &TreeNode) -> String {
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

    // Ancestor continuation lines (for depth 1+, draw from depth 0's children)
    // ancestor_is_last[i] tells us if the ancestor at depth i was the last child
    // We need continuation lines for depths 1..depth-1 (skip depth 0 since root
    // doesn't have a branch line)
    for d in 1..node.depth {
        if d <= node.ancestor_is_last.len() {
            if node.ancestor_is_last[d - 1] {
                prefix.push_str("   "); // ancestor was last child, no continuation
            } else {
                prefix.push_str("│  "); // ancestor has more siblings, draw line
            }
        } else {
            prefix.push_str("   ");
        }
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
pub fn render_process_tree(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    processes: &[ProcessSnapshot],
    state: &mut ProcessTreeState,
    table: &ProcessTableState,
) -> Vec<TreeNode> {
    // Auto-expand root processes on first render so the tree isn't empty
    if !state.has_been_expanded && !processes.is_empty() {
        state.has_been_expanded = true;
        // Expand all root processes (pid 1 and any other top-level)
        let pid_set: std::collections::HashSet<u32> = processes.iter().map(|p| p.pid).collect();
        for p in processes {
            if p.ppid.is_none() || !pid_set.contains(&p.ppid.unwrap_or(0)) {
                state.expanded_pids.insert(p.pid);
            }
        }
    }

    let nodes = build_tree(processes, &state.expanded_pids, state.show_kernel_threads);
    state.visible_count = nodes.len();
    state.restore_selection(&nodes);

    let mut title_spans = vec![
        Span::styled(
            " 🌳 Process Tree ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("({} procs) ", processes.len()),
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
        return nodes;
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

    let rows = nodes.iter().map(|node| {
        let proc = &node.process;

        // Build proper tree-drawing prefix
        let tree_prefix = build_tree_prefix(node);

        let cpu_color = theme.cpu_color_for_percent(proc.cpu_percent);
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
            Cell::from(format!("{:.1}", proc.cpu_percent))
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

    frame.render_stateful_widget(table, area, &mut state.table_state);
    nodes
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
                render_process_tree(frame, frame.area(), &theme, &procs, &mut state, &table);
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

    #[test]
    fn test_tree_prefix_root_expanded() {
        let node = TreeNode {
            process: ProcessSnapshot {
                pid: 1,
                name: "init".into(),
                ..Default::default()
            },
            depth: 0,
            expanded: true,
            has_children: true,
            is_last_child: true,
            ancestor_is_last: vec![],
        };
        assert_eq!(build_tree_prefix(&node), "▼ ");
    }

    #[test]
    fn test_tree_prefix_root_collapsed() {
        let node = TreeNode {
            process: ProcessSnapshot {
                pid: 1,
                name: "init".into(),
                ..Default::default()
            },
            depth: 0,
            expanded: false,
            has_children: true,
            is_last_child: true,
            ancestor_is_last: vec![],
        };
        assert_eq!(build_tree_prefix(&node), "► ");
    }

    #[test]
    fn test_tree_prefix_leaf_root() {
        let node = TreeNode {
            process: ProcessSnapshot::default(),
            depth: 0,
            expanded: false,
            has_children: false,
            is_last_child: true,
            ancestor_is_last: vec![],
        };
        assert_eq!(build_tree_prefix(&node), "  ");
    }

    #[test]
    fn test_tree_prefix_first_child() {
        let node = TreeNode {
            process: ProcessSnapshot::default(),
            depth: 1,
            expanded: false,
            has_children: false,
            is_last_child: false,
            ancestor_is_last: vec![true], // parent was last root
        };
        // depth=1: no continuation lines, branch = ├─, leaf = ─
        assert_eq!(build_tree_prefix(&node), "├── ");
    }

    #[test]
    fn test_tree_prefix_last_child() {
        let node = TreeNode {
            process: ProcessSnapshot::default(),
            depth: 1,
            expanded: false,
            has_children: false,
            is_last_child: true,
            ancestor_is_last: vec![true],
        };
        assert_eq!(build_tree_prefix(&node), "└── ");
    }

    #[test]
    fn test_tree_prefix_nested_with_continuation() {
        // Grandchild where parent is NOT last child → should show │
        let node = TreeNode {
            process: ProcessSnapshot::default(),
            depth: 2,
            expanded: false,
            has_children: true,
            is_last_child: true,
            ancestor_is_last: vec![
                false, // root is not last root
                false, // parent is not last child
            ],
        };
        // depth=2: continuation for depth 1 ancestor (not last → │  ), branch = └─, has_children+collapsed = ►
        assert_eq!(build_tree_prefix(&node), "│  └─► ");
    }

    #[test]
    fn test_tree_prefix_nested_no_continuation() {
        // Grandchild where parent IS last child → should show spaces
        let node = TreeNode {
            process: ProcessSnapshot::default(),
            depth: 2,
            expanded: true,
            has_children: true,
            is_last_child: false,
            ancestor_is_last: vec![
                true, // root is last root
                true, // parent is last child
            ],
        };
        // depth=2: continuation for depth 1 ancestor (last → "   "), branch = ├─, expanded = ▼
        assert_eq!(build_tree_prefix(&node), "   ├─▼ ");
    }
}
