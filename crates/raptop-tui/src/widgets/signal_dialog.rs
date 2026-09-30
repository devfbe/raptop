//! # 🔫 Signal Dialog Widget
//!
//! A modal popup for sending Unix signals to the selected process.
//! Shows a list of signals with descriptions and a confirmation prompt.

use ratatui::{
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

use raptop_core::models::ProcessSignal;

use crate::theme::Theme;

/// 🔫 State for the signal dialog.
#[derive(Debug, Default)]
pub struct SignalDialogState {
    /// Whether the dialog is currently visible.
    pub visible: bool,
    /// The PID of the target process.
    ///
    /// When several processes are tagged this is the first of them; the full
    /// list lives in [`Self::extra_pids`].
    pub target_pid: u32,
    /// Further PIDs the signal goes to, when the user tagged more than one.
    pub extra_pids: Vec<u32>,
    /// The name of the target process, or how many are being signalled.
    pub target_name: String,
    /// Currently selected signal index.
    pub selected: usize,
    /// Result message to show after sending (clears on next open).
    pub result_message: Option<(bool, String)>,
}

impl SignalDialogState {
    /// Open the dialog for a specific process.
    pub fn open(&mut self, pid: u32, name: &str) {
        self.visible = true;
        self.target_pid = pid;
        self.extra_pids.clear();
        self.target_name = name.to_string();
        self.selected = 0; // Default to SIGTERM
        self.result_message = None;
    }

    /// Open the dialog for several tagged processes at once.
    ///
    /// Does nothing when the list is empty — there would be nothing to signal.
    pub fn open_many(&mut self, pids: &[u32]) {
        let Some((&first, rest)) = pids.split_first() else {
            return;
        };
        self.visible = true;
        self.target_pid = first;
        self.extra_pids = rest.to_vec();
        self.target_name = format!("{} tagged processes", pids.len());
        self.selected = 0;
        self.result_message = None;
    }

    /// Every PID this dialog will signal.
    pub fn targets(&self) -> Vec<u32> {
        let mut pids = Vec::with_capacity(1 + self.extra_pids.len());
        pids.push(self.target_pid);
        pids.extend_from_slice(&self.extra_pids);
        pids
    }

    /// Close the dialog.
    pub fn close(&mut self) {
        self.visible = false;
        self.result_message = None;
    }

    /// Move selection up.
    pub fn select_prev(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// Move selection down.
    pub fn select_next(&mut self) {
        if self.selected + 1 < ProcessSignal::ALL.len() {
            self.selected += 1;
        }
    }

    /// Get the currently selected signal.
    pub fn selected_signal(&self) -> ProcessSignal {
        ProcessSignal::ALL[self.selected]
    }
}

/// 🔫 Render the signal dialog as a centered popup.
pub fn render_signal_dialog(frame: &mut Frame, theme: &Theme, state: &SignalDialogState) {
    if !state.visible {
        return;
    }

    let area = frame.area();
    let popup_area = centered_rect(50, 60, area);

    // Clear background
    frame.render_widget(Clear, popup_area);

    let block = Block::default()
        .title(Line::from(vec![
            Span::styled(" 🔫 ", Style::default().fg(theme.alert_warning)),
            Span::styled(
                if state.extra_pids.is_empty() {
                    format!("Send Signal to PID {} ", state.target_pid)
                } else {
                    format!("Send Signal to {} PIDs ", state.extra_pids.len() + 1)
                },
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
        ]))
        .title_bottom(
            Line::from(Span::styled(
                " Enter=Send  Esc=Cancel  ↑↓=Select ",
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

    let mut lines: Vec<Line> = Vec::with_capacity(ProcessSignal::ALL.len() + 6);

    // Process info header
    lines.push(Line::from(vec![
        Span::styled("  Process: ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            &state.target_name,
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            if state.extra_pids.is_empty() {
                format!(" (PID {})", state.target_pid)
            } else {
                // Naming every PID would overflow the popup; the count is the
                // thing the user needs to confirm before pulling the trigger.
                format!(
                    " (PID {} and {} more)",
                    state.target_pid,
                    state.extra_pids.len()
                )
            },
            Style::default().fg(theme.fg_dim),
        ),
    ]));
    lines.push(Line::from(""));

    // Signal list
    for (i, signal) in ProcessSignal::ALL.iter().enumerate() {
        let is_selected = i == state.selected;
        let (fg, bg, modifier) = if is_selected {
            (
                theme.proc_selected_fg,
                theme.proc_selected_bg,
                Modifier::BOLD,
            )
        } else {
            (theme.fg, theme.bg, Modifier::empty())
        };

        let danger = match signal {
            ProcessSignal::Kill => Style::default()
                .fg(theme.alert_critical)
                .add_modifier(modifier),
            ProcessSignal::Stop => Style::default()
                .fg(theme.alert_warning)
                .add_modifier(modifier),
            _ => Style::default().fg(fg).add_modifier(modifier),
        };

        let prefix = if is_selected { " ► " } else { "   " };

        lines.push(Line::from(vec![
            Span::styled(prefix, Style::default().fg(fg).bg(bg)),
            Span::styled(format!("{signal:>10}"), danger.bg(bg)),
            Span::styled("  │  ", Style::default().fg(theme.border).bg(bg)),
            Span::styled(
                signal.description(),
                Style::default().fg(fg).bg(bg).add_modifier(modifier),
            ),
        ]));
    }

    // Result message
    if let Some((success, ref msg)) = state.result_message {
        lines.push(Line::from(""));
        let color = if success {
            theme.alert_ok
        } else {
            theme.alert_critical
        };
        let icon = if success { "✅" } else { "❌" };
        lines.push(Line::from(Span::styled(
            format!("  {icon} {msg}"),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        )));
    }

    let text = Paragraph::new(lines);
    frame.render_widget(text, inner);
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
    fn test_open_many_targets_every_tagged_pid() {
        let mut state = SignalDialogState::default();
        state.open_many(&[10, 20, 30]);
        assert!(state.visible);
        assert_eq!(state.targets(), vec![10, 20, 30]);
        assert!(state.target_name.contains('3'));
    }

    #[test]
    fn test_open_many_with_no_targets_does_nothing() {
        let mut state = SignalDialogState::default();
        state.open_many(&[]);
        assert!(!state.visible, "there is nothing to signal");
    }

    #[test]
    fn test_open_single_clears_a_previous_multi_selection() {
        let mut state = SignalDialogState::default();
        state.open_many(&[10, 20]);
        state.open(42, "nginx");
        assert_eq!(state.targets(), vec![42]);
        assert_eq!(state.target_name, "nginx");
    }

    #[test]
    fn test_signal_dialog_state_default() {
        let state = SignalDialogState::default();
        assert!(!state.visible);
        assert_eq!(state.target_pid, 0);
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn test_signal_dialog_open_close() {
        let mut state = SignalDialogState::default();
        state.open(1234, "nginx");
        assert!(state.visible);
        assert_eq!(state.target_pid, 1234);
        assert_eq!(state.target_name, "nginx");

        state.close();
        assert!(!state.visible);
    }

    #[test]
    fn test_signal_dialog_selection() {
        let mut state = SignalDialogState::default();
        state.open(1, "test");
        assert_eq!(state.selected_signal(), ProcessSignal::Term);

        state.select_next();
        assert_eq!(state.selected_signal(), ProcessSignal::Kill);

        state.select_prev();
        assert_eq!(state.selected_signal(), ProcessSignal::Term);

        // Can't go below 0
        state.select_prev();
        assert_eq!(state.selected, 0);
    }
}
