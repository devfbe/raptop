//! # ❓ Help Overlay Widget
//!
//! A modal overlay displaying all keyboard shortcuts and navigation hints.
//! Rendered as a centered popup on top of the main dashboard.
//!
//! ## 📐 Layout
//!
//! The popup is wider (70% of screen) and organized into clearly labeled
//! sections with colored headers. When the content exceeds the visible area
//! it can be scrolled with Up/Down arrows.
//!
//! ## 📊 Data Sources
//!
//! None — purely static content (keybinding definitions).
//!
//! ## ⌨️ Interactions
//!
//! - `?` / `F1` — Toggle visibility.
//! - `Up`/`Down`/`j`/`k` — Scroll when content overflows.
//! - `Esc` — Close.
//!
//! ## 🗺️ Where It's Used
//!
//! Rendered as a modal overlay in `App::draw()` when `show_help == true`.
//! Visible from every view.

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
};

use crate::theme::Theme;

/// Share of the screen width the popup takes.
const POPUP_WIDTH_PERCENT: u16 = 70;

/// Section entry: either a section header or a keybinding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpEntry {
    /// A colored section header.
    Section(&'static str),
    /// A keybinding: (key, description).
    Binding(&'static str, &'static str),
    /// Blank separator line.
    Blank,
}

/// All help entries, organized by section.
fn help_entries() -> Vec<HelpEntry> {
    vec![
        HelpEntry::Section("General"),
        HelpEntry::Binding("?/F1", "Toggle this help overlay"),
        HelpEntry::Binding("F2", "Open settings"),
        HelpEntry::Binding("F3", "Cycle theme forward"),
        HelpEntry::Binding("q/Esc", "Quit raptop"),
        HelpEntry::Binding("Ctrl+Z", "Suspend to the shell (fg resumes)"),
        HelpEntry::Binding("Space", "Pause/resume auto-refresh"),
        HelpEntry::Binding("t/T", "Cycle themes forward / backward"),
        HelpEntry::Binding("+/-", "Increase / decrease refresh rate"),
        HelpEntry::Binding("E", "Export snapshot (JSON or CSV)"),
        HelpEntry::Blank,
        HelpEntry::Section("Views"),
        HelpEntry::Binding("1", "Dashboard (all panels)"),
        HelpEntry::Binding("!", "Dashboard 2 (alternative layout)"),
        HelpEntry::Binding("2", "CPU detailed view"),
        HelpEntry::Binding("3", "Memory detailed view"),
        HelpEntry::Binding("4", "Disk detailed view"),
        HelpEntry::Binding("5", "Network detailed view"),
        HelpEntry::Binding("6", "Process table view"),
        HelpEntry::Binding("7", "Hardware health (sensors/battery/fans)"),
        HelpEntry::Binding("a", "GPUs: every reading and GPU processes"),
        HelpEntry::Binding("8", "System information (neofetch-style)"),
        HelpEntry::Binding("9", "Cgroup v2 tree explorer"),
        HelpEntry::Binding("0", "Network connections (ss/netstat)"),
        HelpEntry::Binding("B", "Hardware health (alt shortcut)"),
        HelpEntry::Binding("D", "Docker / Podman container view"),
        HelpEntry::Binding("Tab", "Cycle to next view"),
        HelpEntry::Binding("⇧Tab", "Cycle panel focus (Dashboard / Process Detail)"),
        HelpEntry::Blank,
        HelpEntry::Section("Navigation"),
        HelpEntry::Binding("↑/k", "Move selection up"),
        HelpEntry::Binding("↓/j", "Move selection down"),
        HelpEntry::Binding("←/→", "Scroll table columns left/right"),
        HelpEntry::Binding("Home/g", "Jump to first item"),
        HelpEntry::Binding("End/G", "Jump to last item"),
        HelpEntry::Binding("Enter", "Drill into process/container detail"),
        HelpEntry::Binding("Esc", "Clear the filter / go back from a sub-view"),
        HelpEntry::Blank,
        HelpEntry::Section("Process Sorting"),
        HelpEntry::Binding("</>", "Change sort field"),
        HelpEntry::Binding("r", "Reverse sort direction"),
        HelpEntry::Binding("p/n/u", "Sort by PID / Name / User"),
        HelpEntry::Binding("s/c/m", "Sort by State / CPU% / MEM%"),
        HelpEntry::Binding("d/w/S/i", "Sort by DiskR / DiskW / Swap / CPUtime"),
        HelpEntry::Blank,
        HelpEntry::Section("Table Sorting (views with s/r)"),
        HelpEntry::Binding("s", "Cycle sort field (Net/Disk/Conn)"),
        HelpEntry::Binding("r", "Toggle sort direction (Net/Disk/Conn)"),
        HelpEntry::Blank,
        HelpEntry::Section("Filtering & Signals"),
        HelpEntry::Binding("/", "Filter processes, connections"),
        HelpEntry::Binding("H", "Show/hide a process's own threads"),
        HelpEntry::Binding("I", "CPU%: per core ↔ share of all cores"),
        HelpEntry::Binding("F5", "Process view: table ↔ tree"),
        HelpEntry::Binding("l/L", "Toggle listen-only (connections)"),
        HelpEntry::Binding("v", "Tag/untag the selected process"),
        HelpEntry::Binding("V", "Clear all tags"),
        HelpEntry::Binding("F9/x", "Send signal (to all tagged, if any)"),
        HelpEntry::Blank,
        HelpEntry::Section("Tree Views (Process Tree, Cgroups)"),
        HelpEntry::Binding("Space", "Expand/collapse selected node"),
        HelpEntry::Binding("e", "Expand all nodes"),
        HelpEntry::Binding("c", "Collapse all nodes"),
        HelpEntry::Blank,
        HelpEntry::Section("Mouse"),
        HelpEntry::Binding("Wheel", "Scroll the focused table"),
        HelpEntry::Binding("Click", "Select a row / focus a panel"),
        HelpEntry::Binding("Click ⌃", "Column header: sort by it, again to reverse"),
        HelpEntry::Binding("Click ▁", "Bottom bar: tab = view, else next theme"),
        HelpEntry::Binding("Right ▁", "Bottom bar: previous theme"),
    ]
}

/// Group the flat entry list into blocks, one per section.
///
/// A block is a section header plus everything up to the next header, so
/// splitting the help across columns never tears a section in half.
fn section_blocks(entries: Vec<HelpEntry>) -> Vec<Vec<HelpEntry>> {
    let mut blocks: Vec<Vec<HelpEntry>> = Vec::new();
    for entry in entries {
        match entry {
            HelpEntry::Section(_) => blocks.push(vec![entry]),
            // A trailing blank belongs to the block it follows, not the next one.
            _ => match blocks.last_mut() {
                Some(block) => block.push(entry),
                None => blocks.push(vec![entry]),
            },
        }
    }
    blocks
}

/// Deal the section blocks into `columns` columns of roughly equal height.
///
/// Blocks keep their order: reading down the first column and then the second
/// gives the same sequence as the single-column layout.
fn balance_columns(blocks: Vec<Vec<HelpEntry>>, columns: usize) -> Vec<Vec<HelpEntry>> {
    let columns = columns.max(1);
    if columns == 1 {
        return vec![blocks.into_iter().flatten().collect()];
    }

    let total: usize = blocks.iter().map(Vec::len).sum();
    let target = total.div_ceil(columns);

    let mut out: Vec<Vec<HelpEntry>> = vec![Vec::new(); columns];
    let mut current = 0;
    for block in blocks {
        // Move on once this column is full, but never leave the last one empty.
        if current + 1 < columns && !out[current].is_empty() && out[current].len() >= target {
            current += 1;
        }
        out[current].extend(block);
    }
    out
}

/// ❓ Render the help overlay as a centered popup with scroll support.
///
/// `scroll_offset` controls how many lines are scrolled from the top.
pub fn render_help(frame: &mut Frame, theme: &Theme, scroll_offset: u16) {
    let area = frame.area();

    // Calculate centered popup area
    let popup_area = centered_rect(POPUP_WIDTH_PERCENT, 85, area);

    // Clear the area behind the popup
    frame.render_widget(Clear, popup_area);

    let block = Block::default()
        .title(Line::from(vec![
            Span::styled(" ❓ ", Style::default().fg(theme.logo_color)),
            Span::styled(
                "Keyboard Shortcuts",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" ", Style::default()),
        ]))
        .title_bottom(
            Line::from(Span::styled(
                " ↑↓ scroll  •  ?/F1/Esc to close ",
                Style::default().fg(theme.fg_dim),
            ))
            .alignment(Alignment::Center),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(theme.border_focused))
        .style(Style::default().bg(theme.bg));

    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);

    // A banner across the top, then the bindings below it.
    let chunks = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).split(inner);

    let banner = Paragraph::new(Line::from(vec![
        Span::styled(
            "  🦖 RAPTOP ",
            Style::default()
                .fg(theme.logo_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("— System Monitor  ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "Themes: cyberpunk · dracula · nord · gruvbox · tokyo-night · catppuccin · matrix",
            Style::default().fg(theme.fg_dim),
        ),
    ]))
    // The theme list is longer than a narrow popup; wrap it instead of cutting it.
    .wrap(Wrap { trim: true });
    frame.render_widget(banner, chunks[0]);

    // Two columns when there is room for them — the full list then fits without
    // scrolling, which is the point of a keybinding reference.
    let column_count = column_count_for_width(chunks[1].width);
    let columns = balance_columns(section_blocks(help_entries()), column_count);
    let column_areas = Layout::horizontal(vec![
        Constraint::Ratio(1, column_count as u32);
        column_count
    ])
    .split(chunks[1]);

    for (entries, area) in columns.iter().zip(column_areas.iter()) {
        let lines = entry_lines(theme, entries);
        frame.render_widget(Paragraph::new(lines).scroll((scroll_offset, 0)), *area);
    }
}

/// How many columns the binding list should use at this width.
///
/// One column needs about 50 cells to show a key and its description; below
/// twice that, a second column would just squeeze both.
fn column_count_for_width(width: u16) -> usize {
    if width >= 100 { 2 } else { 1 }
}

/// Render one column's worth of entries.
fn entry_lines<'a>(theme: &Theme, entries: &[HelpEntry]) -> Vec<Line<'a>> {
    let mut lines: Vec<Line> = Vec::with_capacity(entries.len());

    for entry in entries {
        match entry {
            HelpEntry::Section(title) => {
                lines.push(Line::from(vec![
                    Span::styled("  ── ", Style::default().fg(theme.border)),
                    Span::styled(
                        *title,
                        Style::default()
                            .fg(theme.sparkline_primary)
                            .add_modifier(Modifier::BOLD),
                    ),
                    // No trailing rule: in a two-column layout it would run
                    // straight into the column beside it.
                    Span::styled(" ──", Style::default().fg(theme.border)),
                ]));
            }
            HelpEntry::Binding(key, desc) => {
                lines.push(Line::from(vec![
                    Span::styled("  ", Style::default()),
                    Span::styled(
                        format!("{key:>8}"),
                        Style::default()
                            .fg(theme.fg_highlight)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("  │  ", Style::default().fg(theme.border)),
                    Span::styled(*desc, Style::default().fg(theme.fg)),
                ]));
            }
            HelpEntry::Blank => {
                lines.push(Line::from(""));
            }
        }
    }

    lines
}

/// Number of lines the help occupies on a terminal `width` cells wide.
///
/// With two columns the content is roughly half as tall, so the scroll limit
/// has to follow the layout or the user can scroll into empty space. Takes the
/// terminal width and applies the same popup geometry as [`render_help`].
pub(crate) fn help_line_count_for_width(width: u16) -> u16 {
    // In u32: `width * 70` overflows a u16 from 937 columns on. The result
    // is at most `width`, so it fits back into a u16.
    let popup_width = (u32::from(width) * u32::from(POPUP_WIDTH_PERCENT) / 100) as u16;
    let column_count = column_count_for_width(popup_width.saturating_sub(2));
    let tallest = balance_columns(section_blocks(help_entries()), column_count)
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0);
    // Plus the two-line banner above the columns.
    (2 + tallest) as u16
}

/// Calculate a centered rectangle within `outer` at the given percentage size.
fn centered_rect(percent_x: u16, percent_y: u16, outer: Rect) -> Rect {
    let vertical = Layout::vertical([Constraint::Percentage(percent_y)])
        .flex(Flex::Center)
        .split(outer);

    Layout::horizontal([Constraint::Percentage(percent_x)])
        .flex(Flex::Center)
        .split(vertical[0])[0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_help_entries_are_populated() {
        let entries = help_entries();
        assert!(entries.len() > 20);
    }

    #[test]
    fn test_help_line_count_matches_entries() {
        // One narrow column holds every entry; two columns roughly halve it.
        let narrow = help_line_count_for_width(80);
        let wide = help_line_count_for_width(200);
        assert!(narrow > 20);
        assert!(
            wide < narrow,
            "two columns should be shorter: {wide} vs {narrow}"
        );
    }

    #[test]
    fn test_two_columns_only_when_the_popup_is_wide_enough() {
        assert_eq!(column_count_for_width(60), 1);
        assert_eq!(column_count_for_width(99), 1);
        assert_eq!(column_count_for_width(100), 2);
    }

    #[test]
    fn test_section_blocks_start_at_each_header() {
        let blocks = section_blocks(vec![
            HelpEntry::Section("General"),
            HelpEntry::Binding("q", "quit"),
            HelpEntry::Blank,
            HelpEntry::Section("Views"),
            HelpEntry::Binding("1", "dashboard"),
        ]);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].len(), 3);
        assert_eq!(blocks[1][0], HelpEntry::Section("Views"));
    }

    #[test]
    fn test_balance_columns_keeps_reading_order() {
        let blocks = vec![
            vec![HelpEntry::Section("A"), HelpEntry::Binding("a", "1")],
            vec![HelpEntry::Section("B"), HelpEntry::Binding("b", "2")],
            vec![HelpEntry::Section("C"), HelpEntry::Binding("c", "3")],
            vec![HelpEntry::Section("D"), HelpEntry::Binding("d", "4")],
        ];
        let columns = balance_columns(blocks, 2);
        assert_eq!(columns.len(), 2);
        assert_eq!(columns[0][0], HelpEntry::Section("A"));
        assert_eq!(columns[1][0], HelpEntry::Section("C"));
    }

    #[test]
    fn test_balance_columns_never_splits_a_section() {
        let columns = balance_columns(section_blocks(help_entries()), 2);
        for column in &columns {
            // Every binding must be preceded by its section header.
            let mut seen_section = false;
            for entry in column {
                match entry {
                    HelpEntry::Section(_) => seen_section = true,
                    HelpEntry::Binding(key, _) => assert!(
                        seen_section,
                        "binding '{key}' ended up without its section header"
                    ),
                    HelpEntry::Blank => {}
                }
            }
        }
    }

    #[test]
    fn test_balance_columns_splits_the_work_roughly_evenly() {
        let columns = balance_columns(section_blocks(help_entries()), 2);
        let first = columns[0].len() as i32;
        let second = columns[1].len() as i32;
        assert!(
            (first - second).abs() <= 12,
            "columns are lopsided: {first} vs {second}"
        );
    }

    #[test]
    fn test_balance_columns_single_column_is_the_flat_list() {
        let entries = help_entries();
        let flat = balance_columns(section_blocks(entries.clone()), 1);
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].len(), entries.len());
    }

    #[test]
    fn test_help_line_count_on_very_wide_terminals_does_not_overflow() {
        // 937 * 70 no longer fits a u16.
        for width in [936, 937, 2000, u16::MAX] {
            assert!(help_line_count_for_width(width) > 2, "width {width}");
        }
    }

    #[test]
    fn test_centered_rect() {
        let outer = Rect::new(0, 0, 100, 50);
        let inner = centered_rect(50, 50, outer);
        assert!(inner.x > 0);
        assert!(inner.y > 0);
        assert!(inner.width <= 50);
        assert!(inner.height <= 25);
    }

    #[test]
    fn test_centered_rect_preserves_containment() {
        let outer = Rect::new(0, 0, 80, 40);
        let inner = centered_rect(70, 85, outer);
        assert!(inner.x + inner.width <= outer.width);
        assert!(inner.y + inner.height <= outer.height);
    }

    #[test]
    fn test_help_entries_sections_have_bindings() {
        let entries = help_entries();
        let mut last_was_section = false;
        let mut section_count = 0;
        for entry in &entries {
            match entry {
                HelpEntry::Section(_) => {
                    section_count += 1;
                    last_was_section = true;
                }
                HelpEntry::Binding(_, _) => {
                    last_was_section = false;
                }
                HelpEntry::Blank => {}
            }
        }
        assert!(section_count >= 5, "Should have at least 5 sections");
        // last_was_section should be false at the end (no empty section at end)
        assert!(
            !last_was_section,
            "Last entry should not be a section header"
        );
    }
}
