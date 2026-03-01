//! # ❓ Help Overlay Widget
//!
//! A modal overlay displaying all keyboard shortcuts and navigation hints.
//! Rendered as a centered popup on top of the main dashboard.

use ratatui::{
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

use crate::theme::Theme;

/// Keybinding entry: (key, description).
const KEYBINDINGS: &[(&str, &str)] = &[
    // ── General ──────────────────────────────────────────────
    ("?/F1", "Toggle this help overlay"),
    ("q/Esc", "Quit raptop"),
    ("Space", "Pause/resume auto-refresh"),
    ("t/T", "Cycle themes forward / backward"),
    ("+/-", "Increase / decrease refresh rate"),
    ("E", "Export snapshot to JSON file"),
    // ── Views ────────────────────────────────────────────────
    ("1", "Dashboard view (all panels)"),
    ("2", "CPU detailed view"),
    ("3", "Memory detailed view"),
    ("4", "Disk detailed view"),
    ("5", "Network detailed view"),
    ("6", "Process table view"),
    ("7", "Sensor / temperature view"),
    ("8", "System information (neofetch-style)"),
    ("9", "Cgroup v2 tree explorer"),
    ("0", "Network connections (ss/netstat)"),
    ("P", "Process tree (parent-child hierarchy)"),
    ("B", "Battery / power monitoring"),
    ("D", "Docker container view"),
    ("Tab", "Cycle to next view"),
    // ── Navigation ───────────────────────────────────────────
    ("↑/k", "Move selection up / scroll up"),
    ("↓/j", "Move selection down / scroll down"),
    ("Home/g", "Jump to first item"),
    ("End/G", "Jump to last item"),
    ("Enter", "Drill into process detail"),
    ("Esc", "Go back from detail/sub-view"),
    // ── Process sorting ──────────────────────────────────────
    ("</>", "Change process sort field"),
    ("r", "Reverse sort direction"),
    ("p", "Sort by PID"),
    ("n", "Sort by Name"),
    ("u", "Sort by User"),
    ("s", "Sort by State"),
    ("c", "Sort by CPU%"),
    ("m", "Sort by Memory"),
    ("d", "Sort by Disk Read"),
    ("w", "Sort by Disk Write"),
    ("i", "Sort by CPU Time"),
    ("F2-F6", "Sort: PID/Name/CPU/MEM/User (any view)"),
    // ── Process filtering ────────────────────────────────────
    ("/", "Enter filter mode (processes)"),
    // ── Signals ──────────────────────────────────────────────
    ("F9/x", "Send signal to selected process"),
    // ── Connections view ─────────────────────────────────────
    ("l/L", "Toggle listen-only filter (connections)"),
    // ── Tree views ───────────────────────────────────────────
    ("Space", "Expand/collapse node (tree views)"),
    ("e", "Expand all (tree views)"),
    ("c", "Collapse all (tree views)"),
];

/// ❓ Render the help overlay as a centered popup.
pub fn render_help(frame: &mut Frame, theme: &Theme) {
    let area = frame.area();

    // Calculate centered popup area (60% width, 85% height)
    let popup_area = centered_rect(60, 85, area);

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
                " Press ? or F1 to close ",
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

    // Build keybinding lines
    let mut lines: Vec<Line> = Vec::with_capacity(KEYBINDINGS.len() + 4);

    // Header
    lines.push(Line::from(vec![
        Span::styled(
            "  🦖 RAPTOP ",
            Style::default()
                .fg(theme.logo_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("— System Monitor", Style::default().fg(theme.fg_dim)),
    ]));
    lines.push(Line::from(""));

    // Keybindings
    for (key, desc) in KEYBINDINGS {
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

    // Footer
    lines.push(Line::from(""));
    lines.push(Line::from(vec![Span::styled(
        "  Themes: cyberpunk · dracula · nord · gruvbox · tokyo-night · catppuccin · matrix",
        Style::default().fg(theme.fg_dim),
    )]));

    let help_text = Paragraph::new(lines);
    frame.render_widget(help_text, inner);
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
    fn test_keybindings_are_populated() {
        assert!(KEYBINDINGS.len() > 10);
    }

    #[test]
    fn test_centered_rect() {
        let outer = Rect::new(0, 0, 100, 50);
        let inner = centered_rect(50, 50, outer);
        // Should be roughly centered
        assert!(inner.x > 0);
        assert!(inner.y > 0);
        assert!(inner.width <= 50);
        assert!(inner.height <= 25);
    }

    #[test]
    fn test_keybindings_have_descriptions() {
        for (key, desc) in KEYBINDINGS {
            assert!(!key.is_empty(), "Key should not be empty");
            assert!(!desc.is_empty(), "Description should not be empty");
        }
    }
}
