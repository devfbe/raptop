//! # 🌳 Process Tree Widget
//!
//! Renders the process hierarchy as an indented tree with expand/collapse
//! support, showing parent-child relationships via ppid.

use ratatui::{
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table, TableState},
    Frame,
};

use raptop_core::models::ProcessSnapshot;

use crate::theme::{format_bytes, Theme};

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
}

impl ProcessTreeState {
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
pub fn build_tree(
    processes: &[ProcessSnapshot],
    expanded: &std::collections::HashSet<u32>,
    show_kernel_threads: bool,
) -> Vec<TreeNode> {
    // Build parent-child map
    let mut children_map: std::collections::HashMap<u32, Vec<&ProcessSnapshot>> =
        std::collections::HashMap::new();
    let pid_set: std::collections::HashSet<u32> = processes.iter().map(|p| p.pid).collect();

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

    fn dfs(
        pid: u32,
        depth: usize,
        children_map: &std::collections::HashMap<u32, Vec<&ProcessSnapshot>>,
        expanded: &std::collections::HashSet<u32>,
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
        });

        if is_expanded {
            if let Some(children) = children_map.get(&pid) {
                for child in children {
                    dfs(child.pid, depth + 1, children_map, expanded, nodes, child);
                }
            }
        }
    }

    for root in &roots {
        dfs(root.pid, 0, &children_map, expanded, &mut nodes, root);
    }

    nodes
}

/// 🌳 Render the process tree.
pub fn render_process_tree(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    processes: &[ProcessSnapshot],
    state: &mut ProcessTreeState,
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

    // Ensure we have a valid selection
    if !nodes.is_empty() && state.table_state.selected().is_none() {
        state.table_state.select(Some(0));
    }

    let block = Block::default()
        .title(Line::from(vec![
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
        ]))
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

    let header_cells = ["", "PID", "User", "CPU%", "MEM", "State", "Name"]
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

        // Build tree indent prefix
        let indent = "  ".repeat(node.depth);
        let expand_icon = if node.has_children {
            if node.expanded {
                "▼ "
            } else {
                "► "
            }
        } else {
            "  "
        };
        let tree_prefix = format!("{indent}{expand_icon}");

        let cpu_color = theme.cpu_color_for_percent(proc.cpu_percent);

        Row::new(vec![
            Cell::from(tree_prefix).style(Style::default().fg(theme.border)),
            Cell::from(proc.pid.to_string()).style(Style::default().fg(theme.fg_dim)),
            Cell::from(proc.user.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(format!("{:.1}", proc.cpu_percent))
                .style(Style::default().fg(cpu_color).add_modifier(Modifier::BOLD)),
            Cell::from(format_bytes(proc.memory_bytes)).style(Style::default().fg(theme.mem_used)),
            Cell::from(proc.state.to_string()).style(Style::default().fg(theme.fg_dim)),
            Cell::from(proc.name.as_str()).style(
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    });

    let widths = [
        Constraint::Min(12),    // Tree indent
        Constraint::Length(8),  // PID
        Constraint::Length(10), // User
        Constraint::Length(7),  // CPU%
        Constraint::Length(9),  // MEM
        Constraint::Length(5),  // State
        Constraint::Min(15),    // Name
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
        let mut state = ProcessTreeState {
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
