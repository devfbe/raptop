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
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

use crate::theme::Theme;

/// Section entry: either a section header or a keybinding.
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
        HelpEntry::Binding("Space", "Pause/resume auto-refresh"),
        HelpEntry::Binding("t/T", "Cycle themes forward / backward"),
        HelpEntry::Binding("+/-", "Increase / decrease refresh rate"),
        HelpEntry::Binding("E", "Export snapshot to JSON file"),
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
        HelpEntry::Binding("Esc", "Go back from detail/sub-view"),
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
        HelpEntry::Binding("/", "Enter filter mode (processes)"),
        HelpEntry::Binding("H", "Show/hide a process's own threads"),
        HelpEntry::Binding("l/L", "Toggle listen-only (connections)"),
        HelpEntry::Binding("F9/x", "Send signal to selected process"),
        HelpEntry::Blank,
        HelpEntry::Section("Tree Views (Cgroup Explorer)"),
        HelpEntry::Binding("Space", "Expand/collapse selected node"),
        HelpEntry::Binding("e", "Expand all nodes"),
        HelpEntry::Binding("c", "Collapse all nodes"),
        HelpEntry::Blank,
        HelpEntry::Section("Mouse"),
        HelpEntry::Binding("Wheel", "Scroll the focused table"),
        HelpEntry::Binding("Click", "Select a row / focus a panel"),
        HelpEntry::Binding("Click ▁", "Status bar: left = next theme, right = previous"),
    ]
}

/// ❓ Render the help overlay as a centered popup with scroll support.
///
/// `scroll_offset` controls how many lines are scrolled from the top.
pub fn render_help(frame: &mut Frame, theme: &Theme, scroll_offset: u16) {
    let area = frame.area();

    // Calculate centered popup area (70% width, 85% height)
    let popup_area = centered_rect(70, 85, area);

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

    // Build lines from entries
    let entries = help_entries();
    let mut lines: Vec<Line> = Vec::with_capacity(entries.len() + 4);

    // Title
    lines.push(Line::from(vec![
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
    ]));
    lines.push(Line::from(""));

    for entry in &entries {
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
                    Span::styled(
                        format!(" {}", "─".repeat(40)),
                        Style::default().fg(theme.border),
                    ),
                ]));
            }
            HelpEntry::Binding(key, desc) => {
                lines.push(Line::from(vec![
                    Span::styled("  ", Style::default()),
                    Span::styled(
                        format!("{key:>12}"),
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

    let help_text = Paragraph::new(lines).scroll((scroll_offset, 0));
    frame.render_widget(help_text, inner);
}

/// Total number of lines in the help content (for scroll bounds).
pub fn help_line_count() -> u16 {
    // 2 for title + blank, then each entry is 1 line
    (2 + help_entries().len()) as u16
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
        let count = help_line_count();
        assert!(count > 20);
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
