//! # 🔫 Signal Dialog Widget
//!
//! A modal popup for sending Unix signals to the selected process.
//! Shows a list of signals with descriptions and a confirmation prompt.

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};

use raptop_core::models::{ProcessIdentity, ProcessSignal, ProcessSnapshot};

use crate::theme::Theme;

/// One process the dialog will signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalTarget {
    /// Which process, robust against PID reuse.
    pub identity: ProcessIdentity,
    /// Its name, for the confirmation line.
    pub name: String,
}

impl SignalTarget {
    /// The target for a process from the current snapshot.
    pub fn of(process: &ProcessSnapshot) -> Self {
        Self {
            identity: ProcessIdentity::of(process),
            name: process.name.clone(),
        }
    }
}

/// 🔫 State for the signal dialog.
#[derive(Debug, Default)]
pub struct SignalDialogState {
    /// Whether the dialog is currently visible.
    pub visible: bool,
    /// The processes the signal goes to. Emptied once the signal was sent,
    /// so a second Enter cannot send it again to PIDs that may have been
    /// recycled in the meantime.
    pub targets: Vec<SignalTarget>,
    /// Currently selected signal index.
    pub selected: usize,
    /// Result message to show after sending (clears on next open).
    pub result_message: Option<(bool, String)>,
    /// Why the targets need a second Enter to confirm, if they do (PID 1,
    /// raptop's parent).
    pub caution: Option<String>,
    /// Whether the first of the two Enters has been pressed.
    pub confirm_armed: bool,
}

impl SignalDialogState {
    /// Open the dialog for the given processes.
    ///
    /// raptop's own process is never a target: it is dropped with a note.
    /// Does nothing when there is nothing to signal at all.
    pub fn open(&mut self, mut targets: Vec<SignalTarget>) {
        if targets.is_empty() {
            return;
        }
        let own_pid = std::process::id();
        let before = targets.len();
        targets.retain(|t| t.identity.pid != own_pid);
        self.result_message = (targets.len() < before).then(|| {
            (
                false,
                format!("raptop will not signal itself (PID {own_pid})"),
            )
        });
        self.caution = caution_for(&targets);
        self.targets = targets;
        self.visible = true;
        self.selected = 0; // Default to SIGTERM
        self.confirm_armed = false;
    }

    /// Every PID this dialog will signal.
    #[cfg(test)]
    pub(crate) fn target_pids(&self) -> Vec<u32> {
        self.targets.iter().map(|t| t.identity.pid).collect()
    }

    /// Handle Enter. Returns the signal and the processes to send it to, or
    /// `None` when there is nothing to send yet:
    ///
    /// - no targets left (already sent, or only raptop itself) → closes
    /// - a cautioned target and this is the first Enter → asks again
    ///
    /// The targets are handed over, so they cannot be signalled twice.
    pub(crate) fn confirm(&mut self) -> Option<(ProcessSignal, Vec<ProcessIdentity>)> {
        if self.targets.is_empty() {
            self.close();
            return None;
        }
        if let Some(caution) = &self.caution
            && !self.confirm_armed
        {
            self.confirm_armed = true;
            self.result_message = Some((
                false,
                format!(
                    "{caution} — press Enter again to send {}",
                    self.selected_signal()
                ),
            ));
            return None;
        }
        self.confirm_armed = false;
        self.caution = None;
        let targets = std::mem::take(&mut self.targets);
        Some((
            self.selected_signal(),
            targets.into_iter().map(|t| t.identity).collect(),
        ))
    }

    /// Close the dialog.
    pub(crate) fn close(&mut self) {
        self.visible = false;
        self.result_message = None;
        self.targets.clear();
        self.caution = None;
        self.confirm_armed = false;
    }

    /// Move selection up.
    pub(crate) fn select_prev(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
            self.disarm();
        }
    }

    /// Move selection down.
    pub fn select_next(&mut self) {
        if self.selected + 1 < ProcessSignal::ALL.len() {
            self.selected += 1;
            self.disarm();
        }
    }

    /// Get the currently selected signal.
    pub(crate) fn selected_signal(&self) -> ProcessSignal {
        ProcessSignal::ALL[self.selected]
    }

    /// A different signal needs its own confirmation.
    fn disarm(&mut self) {
        if self.confirm_armed {
            self.confirm_armed = false;
            self.result_message = None;
        }
    }
}

/// Why signalling `targets` deserves a second confirmation, if it does.
fn caution_for(targets: &[SignalTarget]) -> Option<String> {
    let parent = std::os::unix::process::parent_id();
    let pids = || targets.iter().map(|t| t.identity.pid);
    if pids().any(|pid| pid == 1) {
        Some("PID 1 is init: signalling it can take the whole system down".into())
    } else if pids().any(|pid| pid == parent) {
        Some(format!("PID {parent} is raptop's parent (your shell?)"))
    } else {
        None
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
                match state.targets.as_slice() {
                    [] => "Send Signal ".to_string(),
                    [only] => format!("Send Signal to PID {} ", only.identity.pid),
                    many => format!("Send Signal to {} PIDs ", many.len()),
                },
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
        ]))
        .title_bottom(
            Line::from(Span::styled(
                if state.targets.is_empty() {
                    " Enter/Esc=Close "
                } else {
                    " Enter=Send  Esc=Cancel  ↑↓=Select "
                },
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
    let (name, pids) = match state.targets.as_slice() {
        [] => ("—".to_string(), String::new()),
        [only] => (only.name.clone(), format!(" (PID {})", only.identity.pid)),
        // Naming every PID would overflow the popup; the count is the
        // thing the user needs to confirm before pulling the trigger.
        [first, rest @ ..] => (
            format!("{} tagged processes", rest.len() + 1),
            format!(" (PID {} and {} more)", first.identity.pid, rest.len()),
        ),
    };
    lines.push(Line::from(vec![
        Span::styled("  Process: ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            name,
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(pids, Style::default().fg(theme.fg_dim)),
    ]));
    if let Some(caution) = &state.caution {
        lines.push(Line::from(Span::styled(
            format!("  ⚠ {caution}"),
            Style::default()
                .fg(theme.alert_warning)
                .add_modifier(Modifier::BOLD),
        )));
    }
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

    fn target(pid: u32, name: &str) -> SignalTarget {
        SignalTarget {
            identity: ProcessIdentity::new(pid, 1_000),
            name: name.into(),
        }
    }

    #[test]
    fn test_open_targets_every_given_process() {
        let mut state = SignalDialogState::default();
        state.open(vec![target(10, "a"), target(20, "b"), target(30, "c")]);
        assert!(state.visible);
        assert_eq!(state.target_pids(), vec![10, 20, 30]);
    }

    #[test]
    fn test_open_with_no_targets_does_nothing() {
        let mut state = SignalDialogState::default();
        state.open(Vec::new());
        assert!(!state.visible, "there is nothing to signal");
    }

    #[test]
    fn test_open_replaces_a_previous_selection() {
        let mut state = SignalDialogState::default();
        state.open(vec![target(10, "a"), target(20, "b")]);
        state.open(vec![target(42, "nginx")]);
        assert_eq!(state.target_pids(), vec![42]);
    }

    #[test]
    fn test_signal_dialog_state_default() {
        let state = SignalDialogState::default();
        assert!(!state.visible);
        assert!(state.targets.is_empty());
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn test_signal_dialog_open_close() {
        let mut state = SignalDialogState::default();
        state.open(vec![target(1234, "nginx")]);
        assert!(state.visible);
        assert_eq!(state.target_pids(), vec![1234]);

        state.close();
        assert!(!state.visible);
        assert!(state.targets.is_empty());
    }

    #[test]
    fn test_confirm_hands_over_the_targets_only_once() {
        let mut state = SignalDialogState::default();
        state.open(vec![target(1234, "nginx")]);
        let (signal, sent) = state.confirm().expect("first Enter sends");
        assert_eq!(signal, ProcessSignal::Term);
        assert_eq!(sent, vec![ProcessIdentity::new(1234, 1_000)]);

        assert!(state.confirm().is_none(), "a second Enter must not re-send");
        assert!(!state.visible, "it closes the dialog instead");
    }

    #[test]
    fn test_raptop_never_targets_itself() {
        let own = std::process::id();
        let mut state = SignalDialogState::default();
        state.open(vec![target(own, "raptop"), target(1234, "nginx")]);
        assert_eq!(state.target_pids(), vec![1234]);
        assert!(
            state
                .result_message
                .as_ref()
                .is_some_and(|(ok, msg)| !ok && msg.contains("itself"))
        );
    }

    #[test]
    fn test_pid_1_needs_a_second_enter() {
        let mut state = SignalDialogState::default();
        state.open(vec![target(1, "systemd")]);
        assert!(state.caution.is_some());

        assert!(state.confirm().is_none(), "the first Enter only arms");
        assert!(
            state
                .result_message
                .as_ref()
                .is_some_and(|(_, msg)| msg.contains("Enter again"))
        );
        assert_eq!(state.target_pids(), vec![1]);

        assert!(state.confirm().is_some(), "the second Enter sends");
    }

    #[test]
    fn test_parent_process_needs_a_second_enter() {
        let parent = std::os::unix::process::parent_id();
        let mut state = SignalDialogState::default();
        state.open(vec![target(parent, "shell")]);
        assert!(state.confirm().is_none(), "the first Enter only arms");
        assert!(state.confirm().is_some());
    }

    #[test]
    fn test_changing_the_signal_disarms_the_confirmation() {
        let mut state = SignalDialogState::default();
        state.open(vec![target(1, "systemd")]);
        assert!(state.confirm().is_none());
        state.select_next();
        assert!(
            state.confirm().is_none(),
            "SIGKILL needs its own confirmation, not the one given for SIGTERM"
        );
    }

    #[test]
    fn test_signal_dialog_selection() {
        let mut state = SignalDialogState::default();
        state.open(vec![target(1234, "test")]);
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
