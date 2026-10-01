//! # 🌳 Cgroup Explorer Widget
//!
//! A tree-view explorer for the Linux cgroup v2 unified hierarchy.
//! Reads the live cgroup tree from `/sys/fs/cgroup/` and renders it
//! as an interactive, collapsible tree with resource usage statistics.
//!
//! The tree is re-read every [`CGROUP_REFRESH_INTERVAL`] while the view is
//! open, so the numbers stay current; CPU usage is shown as a rate over the
//! time between two readings.
//!
//! Accessed via key `9` or the `View::CgroupExplorer` view.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use raptop_core::sanitize::sanitize_display;
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
    },
    Frame,
};

use crate::{
    theme::{format_bytes, Theme},
    widgets::key_hints::hint_line,
};

// ─── Cgroup Tree Data Model ──────────────────────────────────────────

/// 🌳 A node in the cgroup hierarchy tree.
#[derive(Debug, Clone, Default)]
pub struct CgroupNode {
    /// Name of this cgroup (directory name).
    pub name: String,
    /// Full path (e.g., "/sys/fs/cgroup/user.slice/user-1000.slice").
    pub path: String,
    /// Number of processes in this cgroup (from cgroup.procs).
    pub process_count: u32,
    /// Memory current usage in bytes (from memory.current).
    pub memory_current: u64,
    /// Memory limit in bytes (from memory.max, 0 = unlimited).
    pub memory_max: u64,
    /// CPU usage in microseconds (from cpu.stat "usage_usec"), cumulative.
    pub cpu_usage_usec: u64,
    /// CPU usage between the last two readings, in percent of one CPU.
    /// `None` until there are two readings.
    pub cpu_percent: Option<f64>,
    /// Cgroup controllers enabled (from cgroup.controllers).
    pub controllers: String,
    /// Children nodes (sub-cgroups), sorted by name.
    pub children: Vec<CgroupNode>,
    /// Depth in the tree (0 = root).
    pub depth: usize,
}

/// 🖥️ State for the cgroup explorer widget.
///
/// Tracks which nodes are expanded, scroll position, and selection.
#[derive(Debug, Clone)]
pub struct CgroupExplorerState {
    /// The root cgroup tree (rebuilt on each refresh).
    pub tree: CgroupNode,
    /// Set of expanded paths (all paths here show their children).
    pub expanded: std::collections::HashSet<String>,
    /// Index of the currently selected row in the flattened view.
    pub selected: usize,
    /// Scroll offset for the visible window.
    pub scroll_offset: usize,
    /// Total number of visible (flattened) rows.
    pub visible_count: usize,
    /// Whether the tree has been loaded at least once.
    pub loaded: bool,
    /// The cgroup2 mount the tree is read from.
    root: String,
    /// When the tree was last read.
    last_refresh: Option<Instant>,
    /// `cpu_usage_usec` of every cgroup at the last reading, by path.
    previous_usage: HashMap<String, u64>,
}

/// How often the open explorer re-reads the cgroup tree. Walking the whole
/// hierarchy is a few hundred small file reads, so not on every tick.
pub const CGROUP_REFRESH_INTERVAL: Duration = Duration::from_secs(2);

/// Where the cgroup v2 hierarchy is mounted.
const CGROUP_ROOT: &str = "/sys/fs/cgroup";

impl Default for CgroupExplorerState {
    fn default() -> Self {
        Self::with_root(Path::new(CGROUP_ROOT))
    }
}

impl CgroupExplorerState {
    /// An explorer for the cgroup2 hierarchy mounted at `root`.
    pub fn with_root(root: &Path) -> Self {
        let root = root.to_string_lossy().into_owned();
        let mut expanded = std::collections::HashSet::new();
        // Root is always expanded
        expanded.insert(root.clone());

        Self {
            tree: CgroupNode::default(),
            expanded,
            selected: 0,
            scroll_offset: 0,
            visible_count: 0,
            loaded: false,
            root,
            last_refresh: None,
            previous_usage: HashMap::new(),
        }
    }

    /// When the tree was last read, if ever.
    pub fn last_refresh(&self) -> Option<Instant> {
        self.last_refresh
    }

    /// The cgroup2 mount the tree is read from, for [`read_cgroup_tree`].
    pub fn root(&self) -> &str {
        &self.root
    }

    /// Re-read the cgroup tree now.
    pub fn refresh(&mut self) {
        self.refresh_at(Instant::now());
    }

    /// Whether [`CGROUP_REFRESH_INTERVAL`] has passed since the last reading
    /// (`now` is the current time), or there was none yet.
    pub fn is_due(&self, now: Instant) -> bool {
        self.last_refresh
            .is_none_or(|last| now.saturating_duration_since(last) >= CGROUP_REFRESH_INTERVAL)
    }

    /// Re-read the tree if [`CGROUP_REFRESH_INTERVAL`] has passed since the
    /// last reading (`now` is the current time). Returns whether it did.
    pub fn refresh_if_due(&mut self, now: Instant) -> bool {
        let due = self.is_due(now);
        if due {
            self.refresh_at(now);
        }
        due
    }

    /// Re-read the tree, taking `now` as the time of the reading.
    pub fn refresh_at(&mut self, now: Instant) {
        let tree = read_cgroup_tree(&self.root);
        self.apply_tree(tree, now);
    }

    /// Take over a `tree` read (by [`read_cgroup_tree`]) at `read_at`: CPU
    /// rates are the usage since the previous reading divided by the time
    /// between.
    pub fn apply_tree(&mut self, mut tree: CgroupNode, read_at: Instant) {
        // Keep the cursor on the same cgroup, not the same row: cgroups come
        // and go, and the rows shift with them.
        let selected_path = flatten_tree(&self.tree, &self.expanded)
            .get(self.selected)
            .map(|(_, node)| node.path.clone());

        let elapsed = self
            .last_refresh
            .map(|last| read_at.saturating_duration_since(last))
            .filter(|elapsed| !elapsed.is_zero());
        let mut usage = HashMap::with_capacity(self.previous_usage.len());
        apply_cpu_rates(&mut tree, &self.previous_usage, elapsed, &mut usage);

        self.tree = tree;
        self.previous_usage = usage;
        self.last_refresh = Some(read_at);
        self.loaded = true;

        if let Some(path) = selected_path {
            let flat = flatten_tree(&self.tree, &self.expanded);
            if let Some(index) = flat.iter().position(|(_, node)| node.path == path) {
                self.selected = index;
            }
        }
    }

    /// Move selection up by one row.
    pub fn select_previous(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
            self.adjust_scroll();
        }
    }

    /// Move selection down by one row.
    pub fn select_next(&mut self) {
        if self.visible_count > 0 && self.selected < self.visible_count - 1 {
            self.selected += 1;
            self.adjust_scroll();
        }
    }

    /// Toggle expansion of the currently selected node.
    pub fn toggle_expand(&mut self) {
        let flat = flatten_tree(&self.tree, &self.expanded);
        if let Some((_, node)) = flat.get(self.selected) {
            let path = node.path.clone();
            if self.expanded.contains(&path) {
                self.expanded.remove(&path);
            } else {
                self.expanded.insert(path);
            }
        }
    }

    /// Expand all nodes.
    pub fn expand_all(&mut self) {
        fn collect_paths(node: &CgroupNode, paths: &mut std::collections::HashSet<String>) {
            paths.insert(node.path.clone());
            for child in &node.children {
                collect_paths(child, paths);
            }
        }
        collect_paths(&self.tree, &mut self.expanded);
    }

    /// Collapse all nodes (except root).
    pub fn collapse_all(&mut self) {
        self.expanded.clear();
        self.expanded.insert(self.root.clone());
        self.selected = 0;
        self.scroll_offset = 0;
    }

    /// Adjust scroll to keep selection visible.
    fn adjust_scroll(&mut self) {
        // We'll use the viewport height from the render function,
        // but for now do basic bounds checking.
        if self.selected < self.scroll_offset {
            self.scroll_offset = self.selected;
        }
    }
}

// ─── Tree building (reads /sys/fs/cgroup/) ───────────────────────────

/// Fill in every node's [`CgroupNode::cpu_percent`] from its usage now and
/// at the previous reading (`previous`, by path) `elapsed` ago, and record
/// the usage now in `usage` for the next round.
fn apply_cpu_rates(
    node: &mut CgroupNode,
    previous: &HashMap<String, u64>,
    elapsed: Option<Duration>,
    usage: &mut HashMap<String, u64>,
) {
    node.cpu_percent = elapsed.and_then(|elapsed| {
        let before = *previous.get(&node.path)?;
        let used_usec = node.cpu_usage_usec.checked_sub(before)?;
        Some(used_usec as f64 / elapsed.as_micros() as f64 * 100.0)
    });
    usage.insert(node.path.clone(), node.cpu_usage_usec);
    for child in &mut node.children {
        apply_cpu_rates(child, previous, elapsed, usage);
    }
}

/// Read the whole cgroup tree under the cgroup2 mount `root` — a few
/// hundred small sysfs reads, so best done off the UI thread.
pub fn read_cgroup_tree(root: &str) -> CgroupNode {
    build_cgroup_tree(root, 0)
}

/// Recursively build a cgroup tree node from the filesystem.
fn build_cgroup_tree(path: &str, depth: usize) -> CgroupNode {
    let name = std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "cgroup".to_string());

    let process_count = read_proc_count(path);
    let memory_current = read_u64_file(&format!("{path}/memory.current"));
    let memory_max = read_memory_max(&format!("{path}/memory.max"));
    let cpu_usage_usec = read_cpu_usage(path);
    let controllers = read_file_trimmed(&format!("{path}/cgroup.controllers"));

    // Read child cgroups (subdirectories only, skip files)
    let mut children: Vec<CgroupNode> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(path) {
        let mut child_dirs: Vec<String> = entries
            .flatten()
            .filter(|e| e.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
            .map(|e| e.path().to_string_lossy().to_string())
            .collect();
        child_dirs.sort();

        for child_path in child_dirs {
            children.push(build_cgroup_tree(&child_path, depth + 1));
        }
    }

    CgroupNode {
        name,
        path: path.to_string(),
        process_count,
        memory_current,
        memory_max,
        cpu_usage_usec,
        cpu_percent: None,
        controllers,
        children,
        depth,
    }
}

/// Read the number of PIDs in a cgroup from `cgroup.procs`.
fn read_proc_count(cgroup_path: &str) -> u32 {
    std::fs::read_to_string(format!("{cgroup_path}/cgroup.procs"))
        .map(|s| s.lines().filter(|l| !l.is_empty()).count() as u32)
        .unwrap_or(0)
}

/// Read a u64 value from a single-value cgroup file.
fn read_u64_file(path: &str) -> u64 {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

/// Read memory.max, handling the "max" string (= unlimited).
fn read_memory_max(path: &str) -> u64 {
    std::fs::read_to_string(path)
        .map(|s| {
            let trimmed = s.trim();
            if trimmed == "max" {
                0 // Unlimited
            } else {
                trimmed.parse::<u64>().unwrap_or(0)
            }
        })
        .unwrap_or(0)
}

/// Read CPU usage from cpu.stat (usage_usec field).
fn read_cpu_usage(cgroup_path: &str) -> u64 {
    std::fs::read_to_string(format!("{cgroup_path}/cpu.stat"))
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("usage_usec"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
        })
        .unwrap_or(0)
}

/// Read a file and return its trimmed contents, or empty string on error.
fn read_file_trimmed(path: &str) -> String {
    std::fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

// ─── Tree flattening for display ─────────────────────────────────────

/// Flat representation of a tree node for rendering.
type FlatRow<'a> = (usize, &'a CgroupNode); // (depth, node)

/// Flatten the tree into a list of visible rows based on expansion state.
fn flatten_tree<'a>(
    node: &'a CgroupNode,
    expanded: &std::collections::HashSet<String>,
) -> Vec<FlatRow<'a>> {
    let mut rows = Vec::new();
    flatten_recursive(node, expanded, &mut rows);
    rows
}

fn flatten_recursive<'a>(
    node: &'a CgroupNode,
    expanded: &std::collections::HashSet<String>,
    rows: &mut Vec<FlatRow<'a>>,
) {
    rows.push((node.depth, node));

    if expanded.contains(&node.path) {
        for child in &node.children {
            flatten_recursive(child, expanded, rows);
        }
    }
}

// ─── Rendering ───────────────────────────────────────────────────────

/// 🌳 Render the cgroup explorer tree view.
///
/// Layout (horizontal split):
/// - **Left ~65%**: Tree view with expand/collapse indicators.
/// - **Right ~35%**: Detail panel for the selected cgroup node.
pub fn render_cgroup_explorer(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    state: &mut CgroupExplorerState,
) {
    let outer_block = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " 🌳 Cgroup Explorer ",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("(cgroup v2) ", Style::default().fg(theme.fg_dim)),
        ]))
        // Same place every other view puts its keys: the bottom border.
        .title_bottom(hint_line(
            theme,
            &[
                ("Space", "expand/collapse"),
                ("e", "expand all"),
                ("c", "collapse all"),
                ("Esc", "back"),
            ],
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(theme.border_focused));

    let inner = outer_block.inner(area);
    frame.render_widget(outer_block, area);

    if inner.width < 30 || inner.height < 5 {
        let msg = Paragraph::new("Terminal too small for cgroup explorer")
            .style(Style::default().fg(theme.fg_dim));
        frame.render_widget(msg, inner);
        return;
    }

    if !state.loaded {
        let msg = Paragraph::new("Loading cgroup tree...").style(Style::default().fg(theme.fg_dim));
        frame.render_widget(msg, inner);
        return;
    }

    // Split: tree view (left) and detail panel (right)
    let chunks =
        Layout::horizontal([Constraint::Percentage(65), Constraint::Percentage(35)]).split(inner);

    // Flatten the tree for display
    let flat = flatten_tree(&state.tree, &state.expanded);
    state.visible_count = flat.len();

    // Clamp selection
    if state.selected >= state.visible_count && state.visible_count > 0 {
        state.selected = state.visible_count - 1;
    }

    // Viewport height (inside the tree block)
    let tree_block = Block::default()
        .title(Span::styled(
            " Tree ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let tree_inner = tree_block.inner(chunks[0]);
    frame.render_widget(tree_block, chunks[0]);

    let viewport_h = tree_inner.height as usize;

    // Inline scroll adjustment to avoid borrow conflict with `flat`
    if viewport_h > 0 {
        if state.selected < state.scroll_offset {
            state.scroll_offset = state.selected;
        } else if state.selected >= state.scroll_offset + viewport_h {
            state.scroll_offset = state.selected - viewport_h + 1;
        }
    }

    // Render tree rows — collect into owned lines to avoid lifetime issues
    let visible_rows: Vec<(usize, &CgroupNode)> = flat
        .iter()
        .skip(state.scroll_offset)
        .take(viewport_h)
        .copied()
        .collect();

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(viewport_h);

    for (row_idx, (depth, node)) in visible_rows.iter().enumerate() {
        let absolute_idx = state.scroll_offset + row_idx;
        let is_selected = absolute_idx == state.selected;
        let is_expanded = state.expanded.contains(&node.path);
        let has_children = !node.children.is_empty();

        // Build tree line prefix
        let indent = "  ".repeat(*depth);
        let arrow = if has_children {
            if is_expanded {
                "▼ "
            } else {
                "▶ "
            }
        } else {
            "  "
        };

        // Node icon based on depth/type
        let icon = if *depth == 0 {
            "🌐 "
        } else if has_children {
            "📁 "
        } else {
            "📄 "
        };

        // Memory info (compact)
        let mem_str = if node.memory_current > 0 {
            format!(" [{}]", format_bytes(node.memory_current))
        } else {
            String::new()
        };

        // Process count
        let proc_str = if node.process_count > 0 {
            format!(" ({} procs)", node.process_count)
        } else {
            String::new()
        };

        // CPU right now, when the cgroup is using any
        let cpu_str = match node.cpu_percent {
            Some(pct) if pct >= 0.1 => format!(" {pct:.1}% CPU"),
            _ => String::new(),
        };

        let name_color = if is_selected {
            theme.proc_selected_fg
        } else if has_children {
            theme.fg_highlight
        } else {
            theme.fg
        };

        let bg = if is_selected {
            theme.proc_selected_bg
        } else {
            theme.bg
        };

        let row_style = Style::default().bg(bg);

        // Use owned Strings in Spans to avoid lifetime issues with loop-local vars
        let spans = vec![
            Span::styled(indent, row_style),
            Span::styled(
                arrow,
                Style::default()
                    .fg(theme.border_focused)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(icon, row_style),
            Span::styled(
                sanitize_display(&node.name).into_owned(),
                Style::default()
                    .fg(name_color)
                    .bg(bg)
                    .add_modifier(if is_selected {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
            ),
            Span::styled(mem_str, Style::default().fg(theme.mem_used).bg(bg)),
            Span::styled(proc_str, Style::default().fg(theme.fg_dim).bg(bg)),
            Span::styled(
                cpu_str,
                Style::default()
                    .fg(theme.cpu_color_for_percent(node.cpu_percent.unwrap_or(0.0) as f32))
                    .bg(bg),
            ),
        ];

        lines.push(Line::from(spans));
    }

    let tree_paragraph = Paragraph::new(lines);
    frame.render_widget(tree_paragraph, tree_inner);

    // Scrollbar
    if state.visible_count > viewport_h {
        let mut scrollbar_state = ScrollbarState::default()
            .content_length(state.visible_count)
            .viewport_content_length(viewport_h)
            .position(state.scroll_offset);

        let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(Some("▲"))
            .end_symbol(Some("▼"));

        frame.render_stateful_widget(scrollbar, chunks[0], &mut scrollbar_state);
    }

    // ─── Detail panel (right side) ───────────────────────────────
    render_detail_panel(frame, chunks[1], theme, &flat, state.selected);
}

/// Render the detail panel for the selected cgroup node.
fn render_detail_panel(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    flat: &[FlatRow<'_>],
    selected: usize,
) {
    let block = Block::default()
        .title(Span::styled(
            " Details ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let node = match flat.get(selected) {
        Some((_, n)) => *n,
        None => {
            let msg = Paragraph::new("No node selected").style(Style::default().fg(theme.fg_dim));
            frame.render_widget(msg, inner);
            return;
        }
    };

    let mut lines: Vec<Line<'_>> = Vec::new();

    // Name
    // Cgroup names are chosen by whoever created them (containers, user
    // services), so they are sanitized like process data.
    let name = sanitize_display(&node.name);
    lines.push(make_kv_line("Name", &name, theme));

    // Path (relative to /sys/fs/cgroup)
    let rel_path = node.path.strip_prefix(CGROUP_ROOT).unwrap_or(&node.path);
    let display_path = sanitize_display(if rel_path.is_empty() { "/" } else { rel_path });
    lines.push(make_kv_line("Path", &display_path, theme));

    // Depth
    let depth_str = node.depth.to_string();
    lines.push(make_kv_line("Depth", &depth_str, theme));

    lines.push(Line::from(""));

    // Controllers
    let ctrl = if node.controllers.is_empty() {
        "none".to_string()
    } else {
        node.controllers.clone()
    };
    lines.push(make_kv_line("Controllers", &ctrl, theme));

    // Process count
    let proc_color = if node.process_count > 50 {
        theme.alert_warning
    } else if node.process_count > 0 {
        theme.cpu_low
    } else {
        theme.fg_dim
    };
    lines.push(Line::from(vec![
        Span::styled(
            format!("{:>12}", "Processes"),
            Style::default()
                .fg(theme.logo_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" │ ", Style::default().fg(theme.border)),
        Span::styled(
            node.process_count.to_string(),
            Style::default().fg(proc_color).add_modifier(Modifier::BOLD),
        ),
    ]));

    lines.push(Line::from(""));

    // Memory current
    let mem_current_str = format_bytes(node.memory_current);
    lines.push(make_kv_colored(
        "Mem Current",
        &mem_current_str,
        theme,
        theme.mem_used,
    ));

    // Memory max
    let mem_max_str = if node.memory_max == 0 {
        "unlimited".to_string()
    } else {
        format_bytes(node.memory_max)
    };
    lines.push(make_kv_line("Mem Limit", &mem_max_str, theme));

    // Memory usage bar (if has limit)
    if node.memory_max > 0 && node.memory_current > 0 {
        let pct = (node.memory_current as f64 / node.memory_max as f64 * 100.0).min(100.0);
        let bar_width = (inner.width as usize).saturating_sub(16);
        let filled = (pct / 100.0 * bar_width as f64) as usize;
        let empty = bar_width.saturating_sub(filled);

        let bar_color = if pct > 90.0 {
            theme.alert_critical
        } else if pct > 70.0 {
            theme.alert_warning
        } else {
            theme.mem_used
        };

        lines.push(Line::from(vec![
            Span::styled(
                format!("{:>12}", "Usage"),
                Style::default()
                    .fg(theme.logo_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" │ ", Style::default().fg(theme.border)),
            Span::styled("█".repeat(filled), Style::default().fg(bar_color)),
            Span::styled("░".repeat(empty), Style::default().fg(theme.fg_dim)),
            Span::styled(
                format!(" {pct:.1}%"),
                Style::default().fg(bar_color).add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    lines.push(Line::from(""));

    // CPU now (a rate over the last refresh interval) and in total
    let cpu_total = crate::theme::format_cpu_time(node.cpu_usage_usec / 1_000_000);
    let cpu_str = match node.cpu_percent {
        Some(pct) => format!("{pct:.1}% ({cpu_total} total)"),
        None => format!("{cpu_total} total"),
    };
    lines.push(make_kv_line("CPU", &cpu_str, theme));

    // Children count
    let child_count = node.children.len();
    let child_count_str = child_count.to_string();
    lines.push(make_kv_line("Sub-cgroups", &child_count_str, theme));

    let detail = Paragraph::new(lines);
    frame.render_widget(detail, inner);
}

/// Helper: create a labeled key-value line.
fn make_kv_line<'a>(label: &'a str, value: &'a str, theme: &'a Theme) -> Line<'a> {
    Line::from(vec![
        Span::styled(
            format!("{label:>12}"),
            Style::default()
                .fg(theme.logo_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" │ ", Style::default().fg(theme.border)),
        Span::styled(value, Style::default().fg(theme.fg)),
    ])
}

/// Helper: create a labeled key-value line with a custom value color.
fn make_kv_colored<'a>(
    label: &'a str,
    value: &'a str,
    theme: &'a Theme,
    color: ratatui::style::Color,
) -> Line<'a> {
    Line::from(vec![
        Span::styled(
            format!("{label:>12}"),
            Style::default()
                .fg(theme.logo_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" │ ", Style::default().fg(theme.border)),
        Span::styled(
            value,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A fake cgroup2 mount: the root and one child with the given usage.
    fn fake_cgroups(dir: &std::path::Path, usage_usec: u64, procs: &str) {
        let child = dir.join("app.slice");
        std::fs::create_dir_all(&child).expect("mkdir");
        for cgroup in [dir, child.as_path()] {
            std::fs::write(
                cgroup.join("cpu.stat"),
                format!("usage_usec {usage_usec}\nuser_usec 0\n"),
            )
            .expect("write cpu.stat");
            std::fs::write(cgroup.join("cgroup.procs"), procs).expect("write procs");
        }
    }

    fn child(state: &CgroupExplorerState) -> &CgroupNode {
        &state.tree.children[0]
    }

    #[test]
    fn test_refresh_if_due_rereads_the_tree_after_the_interval() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fake_cgroups(tmp.path(), 0, "1\n");
        let mut state = CgroupExplorerState::with_root(tmp.path());
        let start = Instant::now();
        state.refresh_at(start);
        assert_eq!(child(&state).process_count, 1);

        fake_cgroups(tmp.path(), 0, "1\n2\n3\n");
        assert!(
            !state.refresh_if_due(start + Duration::from_millis(500)),
            "throttled"
        );
        assert_eq!(child(&state).process_count, 1);
        assert!(state.refresh_if_due(start + CGROUP_REFRESH_INTERVAL));
        assert_eq!(child(&state).process_count, 3, "the numbers move on");
    }

    #[test]
    fn test_cpu_usage_is_shown_as_a_rate() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fake_cgroups(tmp.path(), 1_000_000, "");
        let mut state = CgroupExplorerState::with_root(tmp.path());
        let start = Instant::now();
        state.refresh_at(start);
        assert_eq!(
            child(&state).cpu_percent,
            None,
            "one reading is no rate yet"
        );

        // Half a CPU-second in two seconds: 25% of one CPU.
        fake_cgroups(tmp.path(), 1_500_000, "");
        state.refresh_at(start + Duration::from_secs(2));
        let rate = child(&state).cpu_percent.expect("rate after two readings");
        assert!((rate - 25.0).abs() < 0.01, "{rate}");
    }

    #[test]
    fn test_refresh_keeps_the_selection_on_the_same_cgroup() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fake_cgroups(tmp.path(), 0, "");
        let mut state = CgroupExplorerState::with_root(tmp.path());
        state.refresh_at(Instant::now());
        state.visible_count = 2;
        state.select_next();
        assert_eq!(state.selected, 1);

        // A new cgroup sorts in front of the selected one.
        std::fs::create_dir_all(tmp.path().join("a-new.scope")).expect("mkdir");
        state.refresh_at(Instant::now());
        let flat = flatten_tree(&state.tree, &state.expanded);
        assert_eq!(flat[state.selected].1.name, "app.slice");
    }

    #[test]
    fn test_cgroup_node_default() {
        let node = CgroupNode::default();
        assert!(node.name.is_empty());
        assert!(node.children.is_empty());
        assert_eq!(node.depth, 0);
        assert_eq!(node.process_count, 0);
    }

    #[test]
    fn test_cgroup_explorer_state_default() {
        let state = CgroupExplorerState::default();
        assert!(!state.loaded);
        assert_eq!(state.selected, 0);
        assert_eq!(state.scroll_offset, 0);
        assert!(state.expanded.contains("/sys/fs/cgroup"));
    }

    #[test]
    fn test_flatten_tree_single_node() {
        let node = CgroupNode {
            name: "root".to_string(),
            path: "/sys/fs/cgroup".to_string(),
            depth: 0,
            ..Default::default()
        };
        let expanded = std::collections::HashSet::new();
        let flat = flatten_tree(&node, &expanded);
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].1.name, "root");
    }

    #[test]
    fn test_flatten_tree_with_children_collapsed() {
        let node = CgroupNode {
            name: "root".to_string(),
            path: "/sys/fs/cgroup".to_string(),
            depth: 0,
            children: vec![
                CgroupNode {
                    name: "child1".to_string(),
                    path: "/sys/fs/cgroup/child1".to_string(),
                    depth: 1,
                    ..Default::default()
                },
                CgroupNode {
                    name: "child2".to_string(),
                    path: "/sys/fs/cgroup/child2".to_string(),
                    depth: 1,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        // Root not expanded -> only root visible
        let expanded = std::collections::HashSet::new();
        let flat = flatten_tree(&node, &expanded);
        assert_eq!(flat.len(), 1);
    }

    #[test]
    fn test_flatten_tree_with_children_expanded() {
        let node = CgroupNode {
            name: "root".to_string(),
            path: "/sys/fs/cgroup".to_string(),
            depth: 0,
            children: vec![
                CgroupNode {
                    name: "child1".to_string(),
                    path: "/sys/fs/cgroup/child1".to_string(),
                    depth: 1,
                    ..Default::default()
                },
                CgroupNode {
                    name: "child2".to_string(),
                    path: "/sys/fs/cgroup/child2".to_string(),
                    depth: 1,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut expanded = std::collections::HashSet::new();
        expanded.insert("/sys/fs/cgroup".to_string());
        let flat = flatten_tree(&node, &expanded);
        assert_eq!(flat.len(), 3);
        assert_eq!(flat[0].1.name, "root");
        assert_eq!(flat[1].1.name, "child1");
        assert_eq!(flat[2].1.name, "child2");
    }

    #[test]
    fn test_state_navigation() {
        let mut state = CgroupExplorerState {
            visible_count: 5,
            ..Default::default()
        };

        state.select_next();
        assert_eq!(state.selected, 1);

        state.select_next();
        assert_eq!(state.selected, 2);

        state.select_previous();
        assert_eq!(state.selected, 1);

        state.select_previous();
        assert_eq!(state.selected, 0);

        // Can't go below 0
        state.select_previous();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn test_state_navigation_at_end() {
        let mut state = CgroupExplorerState {
            visible_count: 3,
            ..Default::default()
        };

        state.select_next(); // 1
        state.select_next(); // 2
        state.select_next(); // still 2 (clamped)
        assert_eq!(state.selected, 2);
    }

    #[test]
    fn test_toggle_expand() {
        let mut state = CgroupExplorerState {
            tree: CgroupNode {
                name: "root".to_string(),
                path: "/sys/fs/cgroup".to_string(),
                depth: 0,
                children: vec![CgroupNode {
                    name: "child".to_string(),
                    path: "/sys/fs/cgroup/child".to_string(),
                    depth: 1,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };

        // Root is expanded by default
        assert!(state.expanded.contains("/sys/fs/cgroup"));
        state.visible_count = 2;

        // Toggle root -> should collapse
        state.toggle_expand();
        assert!(!state.expanded.contains("/sys/fs/cgroup"));

        // Toggle again -> should expand
        state.toggle_expand();
        assert!(state.expanded.contains("/sys/fs/cgroup"));
    }

    #[test]
    fn test_memory_max_parsing() {
        // "max" should return 0 (unlimited)
        assert_eq!(read_memory_max("/nonexistent/path"), 0);
    }

    #[test]
    fn test_read_file_trimmed_nonexistent() {
        assert_eq!(read_file_trimmed("/nonexistent/path"), "");
    }

    #[test]
    fn test_expand_and_collapse_all() {
        let mut state = CgroupExplorerState {
            tree: CgroupNode {
                name: "root".to_string(),
                path: "/sys/fs/cgroup".to_string(),
                depth: 0,
                children: vec![CgroupNode {
                    name: "a".to_string(),
                    path: "/sys/fs/cgroup/a".to_string(),
                    depth: 1,
                    children: vec![CgroupNode {
                        name: "b".to_string(),
                        path: "/sys/fs/cgroup/a/b".to_string(),
                        depth: 2,
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };

        state.expand_all();
        assert!(state.expanded.contains("/sys/fs/cgroup"));
        assert!(state.expanded.contains("/sys/fs/cgroup/a"));
        assert!(state.expanded.contains("/sys/fs/cgroup/a/b"));

        state.collapse_all();
        assert!(state.expanded.contains("/sys/fs/cgroup"));
        assert!(!state.expanded.contains("/sys/fs/cgroup/a"));
        assert!(!state.expanded.contains("/sys/fs/cgroup/a/b"));
    }
}
