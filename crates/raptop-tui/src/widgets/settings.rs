//! # Settings Overlay Widget
//!
//! A modal overlay for editing application settings interactively.
//! Rendered as a centered popup on top of the main dashboard.
//!
//! ## Layout
//!
//! The popup is 60% width, 80% height, with a scrollable list of
//! configuration fields. Each field shows its label, current value,
//! and type-specific editing controls.
//!
//! ## Interactions
//!
//! - `S` — Toggle visibility (from main app).
//! - `Up`/`Down`/`j`/`k` — Navigate settings fields.
//! - `Enter` — Toggle booleans, start editing text/numeric fields.
//! - `Left`/`Right` — Cycle enum values (theme, sort direction).
//! - `Esc` — Cancel editing or close overlay (asks to save or discard
//!   first when there are unsaved changes).
//! - `Ctrl+S` — Save settings to disk.
//!
//! Every change takes effect immediately; discarding reverts it.

use ratatui::{
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

use raptop_core::models::{
    backup_config_file, AppConfig, ConfigError, ConfigLocation, ExportFormat, ProcessSortField,
    SortDirection, REFRESH_MS_MAX, REFRESH_MS_MIN,
};

use crate::theme::{Theme, ThemeName};

/// Get the settings field at a given index.
///
/// Panics if `index >= SettingsField::ALL.len()`.
pub(crate) fn settings_field_at(index: usize) -> SettingsField {
    SettingsField::ALL[index]
}

/// Position of `field` in the overlay, so tests survive new settings.
#[cfg(test)]
pub(crate) fn index_of(field: SettingsField) -> usize {
    SettingsField::ALL
        .iter()
        .position(|&f| f == field)
        .expect("field should be listed in SettingsField::ALL")
}

/// Index of each settings field, matching the order displayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsField {
    Theme,
    RefreshMs,
    DefaultView,
    ShowKernelThreads,
    ShowThreads,
    MouseEnabled,
    ShowHeader,
    ProcessSortField,
    SortDirection,
    ShowCpuIdle,
    ExportFormat,
    ExportDir,
    DockerSocket,
    DockerGrouping,
    HiddenInterfaces,
    HiddenMounts,
}

impl SettingsField {
    /// All fields in display order.
    pub(crate) const ALL: &'static [Self] = &[
        // Grouped in display order — see `group()`.
        Self::Theme,
        Self::DefaultView,
        Self::ShowHeader,
        Self::ShowCpuIdle,
        Self::ShowKernelThreads,
        Self::ShowThreads,
        Self::ProcessSortField,
        Self::SortDirection,
        Self::RefreshMs,
        Self::MouseEnabled,
        Self::HiddenInterfaces,
        Self::HiddenMounts,
        Self::ExportFormat,
        Self::ExportDir,
        Self::DockerSocket,
        Self::DockerGrouping,
    ];

    /// Section this field belongs to, so related settings sit together.
    ///
    /// Sixteen flat rows are a list to be read end to end; grouped, the one
    /// being looked for is found by heading.
    fn group(self) -> &'static str {
        match self {
            Self::Theme | Self::DefaultView | Self::ShowHeader | Self::ShowCpuIdle => "Appearance",
            Self::ShowKernelThreads
            | Self::ShowThreads
            | Self::ProcessSortField
            | Self::SortDirection => "Process list",
            Self::RefreshMs | Self::MouseEnabled | Self::HiddenInterfaces | Self::HiddenMounts => {
                "Data"
            }
            Self::ExportFormat | Self::ExportDir => "Export",
            Self::DockerSocket | Self::DockerGrouping => "Docker",
        }
    }

    /// Human-readable label for this field.
    fn label(self) -> &'static str {
        match self {
            Self::Theme => "Theme",
            Self::RefreshMs => "Refresh Rate (ms)",
            Self::DefaultView => "Default View",
            Self::ShowKernelThreads => "Show Kernel Threads",
            Self::ShowThreads => "Show Threads",
            Self::MouseEnabled => "Mouse Support",
            Self::ShowHeader => "Show Header Bar",
            Self::ProcessSortField => "Process Sort Field",
            Self::SortDirection => "Sort Direction",
            Self::ShowCpuIdle => "Show CPU Idle Line",
            Self::ExportFormat => "Export Format",
            Self::ExportDir => "Export Directory",
            Self::DockerSocket => "Docker Socket",
            Self::DockerGrouping => "Docker Grouping",
            Self::HiddenInterfaces => "Hidden Interfaces",
            Self::HiddenMounts => "Hidden Mounts",
        }
    }

    /// Whether this field is a boolean toggle (no text editing needed).
    pub(crate) fn is_boolean(self) -> bool {
        matches!(
            self,
            Self::ShowKernelThreads
                | Self::ShowThreads
                | Self::MouseEnabled
                | Self::ShowHeader
                | Self::ShowCpuIdle
                | Self::DockerGrouping
        )
    }

    /// Whether this field has a fixed set of values that can be cycled.
    pub(crate) fn is_cycleable(self) -> bool {
        matches!(
            self,
            Self::Theme
                | Self::ProcessSortField
                | Self::SortDirection
                | Self::ExportFormat
                | Self::DefaultView
        )
    }
}

/// Interactive state for the settings overlay.
#[derive(Default)]
pub(crate) struct SettingsState {
    /// Whether the overlay is visible.
    pub(crate) visible: bool,
    /// Currently selected field index.
    pub(crate) selected: usize,
    /// Scroll offset for the field list.
    pub(crate) scroll_offset: usize,
    /// Whether we are currently editing a text field.
    pub(crate) editing: bool,
    /// Buffer for the field being edited.
    pub(crate) edit_buffer: String,
    /// Transient status message and whether it's a success.
    pub(crate) status_message: Option<(String, bool)>,
    /// Working copy of config (changes are staged here until saved).
    pub(crate) config: AppConfig,
    /// The settings when the overlay was opened or last saved, to tell
    /// changed fields from untouched ones (and to revert on discard).
    pub(crate) saved_config: AppConfig,
    /// Where the config is read from and saved to; `None` when no config
    /// directory could be determined (and in tests, so they never touch the
    /// real user's files).
    pub(crate) location: Option<ConfigLocation>,
    /// The file at `location` exists but failed to load: move it aside
    /// before the first save instead of silently overwriting it.
    pub(crate) backup_before_save: bool,
    /// Why the config file failed to load, shown when the overlay opens.
    pub(crate) load_error: Option<String>,
    /// Closing was asked for with unsaved changes: waiting for save,
    /// discard or cancel.
    pub(crate) confirm_close: bool,
}

impl SettingsState {
    /// Open the settings overlay on `current`, the settings in effect.
    ///
    /// The overlay starts from what the app is running with — including
    /// CLI overrides and live key presses — rather than re-reading the file,
    /// so editing one field never resets another. Unsaved markers are
    /// relative to `current`.
    pub(crate) fn open(&mut self, current: AppConfig) {
        self.visible = true;
        self.selected = 0;
        self.scroll_offset = 0;
        self.editing = false;
        self.confirm_close = false;
        self.edit_buffer.clear();
        self.status_message = self.load_error.as_ref().map(|e| {
            let hint = if self.backup_before_save {
                " — showing defaults; saving keeps the old file as .bak"
            } else {
                " — showing defaults"
            };
            (format!("{e}{hint}"), false)
        });
        self.config = current;
        self.saved_config = self.config.clone();
    }

    /// Remember that loading the config failed, so the broken file is
    /// backed up before a save would overwrite it.
    pub(crate) fn note_load_error(&mut self, error: &ConfigError) {
        if let (Some(location), Some(path)) = (&self.location, error.path()) {
            if path == location.path() {
                self.backup_before_save = true;
            }
        }
        self.load_error = Some(error.to_string());
    }

    /// Whether `field` was changed since the overlay opened or last saved.
    pub(crate) fn is_modified(&self, field: SettingsField) -> bool {
        Self::value_of(&self.config, field) != Self::value_of(&self.saved_config, field)
    }

    /// Whether anything at all is waiting to be saved.
    pub(crate) fn has_unsaved_changes(&self) -> bool {
        SettingsField::ALL
            .iter()
            .any(|&field| self.is_modified(field))
    }

    /// Close the settings overlay.
    pub(crate) fn close(&mut self) {
        self.visible = false;
        self.editing = false;
        self.confirm_close = false;
        self.edit_buffer.clear();
        self.status_message = None;
    }

    /// Move selection up.
    pub(crate) fn select_prev(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// Move selection down.
    pub(crate) fn select_next(&mut self) {
        let max = SettingsField::ALL.len().saturating_sub(1);
        if self.selected < max {
            self.selected += 1;
        }
    }

    /// Get the currently selected field.
    fn selected_field(&self) -> SettingsField {
        SettingsField::ALL[self.selected]
    }

    /// Get the current value of the selected field as a display string.
    fn field_value(&self, field: SettingsField) -> String {
        Self::value_of(&self.config, field)
    }

    /// Read a field out of any config, so the working copy and the saved one
    /// can be compared field by field.
    fn value_of(config: &AppConfig, field: SettingsField) -> String {
        match field {
            SettingsField::Theme => config.theme.clone(),
            SettingsField::RefreshMs => config.refresh_ms.to_string(),
            SettingsField::DefaultView => view_label(config.default_view),
            SettingsField::ShowKernelThreads => bool_label(config.show_kernel_threads),
            SettingsField::ShowThreads => bool_label(config.show_threads),
            SettingsField::MouseEnabled => bool_label(config.mouse_enabled),
            SettingsField::ShowHeader => bool_label(config.show_header),
            SettingsField::ProcessSortField => config.process_sort_field.config_key().to_string(),
            SettingsField::SortDirection => match config.sort_direction {
                SortDirection::Ascending => "asc".to_string(),
                SortDirection::Descending => "desc".to_string(),
            },
            SettingsField::ShowCpuIdle => bool_label(config.show_cpu_idle),
            SettingsField::ExportFormat => config.export_format.to_string(),
            SettingsField::ExportDir => config.export_dir.clone(),
            SettingsField::DockerSocket => config.docker_socket.clone(),
            SettingsField::DockerGrouping => bool_label(config.docker_grouping),
            SettingsField::HiddenInterfaces => {
                if config.hidden_interfaces.is_empty() {
                    "(none)".to_string()
                } else {
                    config.hidden_interfaces.join(", ")
                }
            }
            SettingsField::HiddenMounts => {
                if config.hidden_mounts.is_empty() {
                    "(none)".to_string()
                } else {
                    config.hidden_mounts.join(", ")
                }
            }
        }
    }

    /// Toggle a boolean field.
    pub(crate) fn toggle_boolean(&mut self) {
        match self.selected_field() {
            SettingsField::ShowKernelThreads => {
                self.config.show_kernel_threads = !self.config.show_kernel_threads;
            }
            SettingsField::ShowThreads => {
                self.config.show_threads = !self.config.show_threads;
            }
            SettingsField::MouseEnabled => {
                self.config.mouse_enabled = !self.config.mouse_enabled;
            }
            SettingsField::ShowHeader => {
                self.config.show_header = !self.config.show_header;
            }
            SettingsField::ShowCpuIdle => {
                self.config.show_cpu_idle = !self.config.show_cpu_idle;
            }
            SettingsField::DockerGrouping => {
                self.config.docker_grouping = !self.config.docker_grouping;
            }
            _ => {}
        }
    }

    /// Position of the working theme in [`ThemeName::ALL`], resolving
    /// aliases like `"catppuccin"`; an unknown name counts as the first.
    fn theme_index(&self) -> usize {
        self.config
            .theme
            .parse::<ThemeName>()
            .ok()
            .and_then(|theme| ThemeName::ALL.iter().position(|&t| t == theme))
            .unwrap_or(0)
    }

    /// Cycle a cycleable field forward.
    pub(crate) fn cycle_forward(&mut self) {
        match self.selected_field() {
            SettingsField::Theme => {
                let all = ThemeName::ALL;
                let idx = self.theme_index();
                self.config.theme = all[(idx + 1) % all.len()].to_string();
            }
            SettingsField::ProcessSortField => {
                let all = ProcessSortField::ALL;
                let idx = all
                    .iter()
                    .position(|&f| f == self.config.process_sort_field)
                    .unwrap_or(0);
                self.config.process_sort_field = all[(idx + 1) % all.len()];
            }
            SettingsField::SortDirection => {
                self.config.sort_direction = self.config.sort_direction.toggle();
            }
            SettingsField::ExportFormat => {
                self.config.export_format = match self.config.export_format {
                    ExportFormat::Json => ExportFormat::Csv,
                    ExportFormat::Csv => ExportFormat::Json,
                };
            }
            SettingsField::DefaultView => {
                let max_view: u8 = 11; // Dashboard(1) through Docker(11)
                self.config.default_view = if self.config.default_view >= max_view {
                    1
                } else {
                    self.config.default_view + 1
                };
            }
            _ => {}
        }
    }

    /// Cycle a cycleable field backward.
    pub(crate) fn cycle_backward(&mut self) {
        match self.selected_field() {
            SettingsField::Theme => {
                let all = ThemeName::ALL;
                let idx = self.theme_index();
                self.config.theme = if idx == 0 {
                    all[all.len() - 1]
                } else {
                    all[idx - 1]
                }
                .to_string();
            }
            SettingsField::ProcessSortField => {
                let all = ProcessSortField::ALL;
                let idx = all
                    .iter()
                    .position(|&f| f == self.config.process_sort_field)
                    .unwrap_or(0);
                self.config.process_sort_field = all[(idx + all.len() - 1) % all.len()];
            }
            SettingsField::SortDirection => self.cycle_forward(), // binary toggle
            SettingsField::ExportFormat => self.cycle_forward(),  // binary toggle
            SettingsField::DefaultView => {
                let max_view: u8 = 11;
                self.config.default_view = if self.config.default_view <= 1 {
                    max_view
                } else {
                    self.config.default_view - 1
                };
            }
            _ => {}
        }
    }

    /// Start editing the current text/numeric field.
    pub(crate) fn start_edit(&mut self) {
        let field = self.selected_field();
        if field.is_boolean() || field.is_cycleable() {
            return; // These don't use text editing
        }
        self.editing = true;
        self.edit_buffer = self.field_value(field);
    }

    /// Confirm the edit and apply to the working config copy.
    pub(crate) fn confirm_edit(&mut self) {
        if !self.editing {
            return;
        }
        let value = self.edit_buffer.trim().to_string();
        match self.selected_field() {
            SettingsField::RefreshMs => {
                if let Ok(ms) = value.parse::<u64>() {
                    if (REFRESH_MS_MIN..=REFRESH_MS_MAX).contains(&ms) {
                        self.config.refresh_ms = ms;
                    } else {
                        self.status_message = Some((
                            format!("Refresh must be {REFRESH_MS_MIN}-{REFRESH_MS_MAX}ms"),
                            false,
                        ));
                    }
                } else {
                    self.status_message = Some(("Invalid number".to_string(), false));
                }
            }
            SettingsField::ExportDir => {
                self.config.export_dir = value;
            }
            SettingsField::DockerSocket => {
                self.config.docker_socket = value;
            }
            SettingsField::HiddenInterfaces => {
                self.config.hidden_interfaces = if value == "(none)" || value.is_empty() {
                    Vec::new()
                } else {
                    value.split(',').map(|s| s.trim().to_string()).collect()
                };
            }
            SettingsField::HiddenMounts => {
                self.config.hidden_mounts = if value == "(none)" || value.is_empty() {
                    Vec::new()
                } else {
                    value.split(',').map(|s| s.trim().to_string()).collect()
                };
            }
            _ => {}
        }
        self.editing = false;
        self.edit_buffer.clear();
    }

    /// Cancel the current edit.
    pub(crate) fn cancel_edit(&mut self) {
        self.editing = false;
        self.edit_buffer.clear();
    }

    /// Save the working config to disk and return whether it succeeded.
    pub(crate) fn save(&mut self) -> bool {
        let Some(location) = self.location.clone() else {
            self.status_message =
                Some((format!("Save failed: {}", ConfigError::NoConfigDir), false));
            return false;
        };
        let mut note = String::new();
        if self.backup_before_save {
            match backup_config_file(location.path()) {
                Ok(Some(backup)) => {
                    note = format!(" The unreadable old file was kept as {}", backup.display());
                }
                Ok(None) => {}
                Err(e) => {
                    self.status_message = Some((format!("Save failed: {e}"), false));
                    return false;
                }
            }
            self.backup_before_save = false;
        }
        match self.config.save_to(&location) {
            Ok(()) => {
                self.saved_config = self.config.clone();
                self.load_error = None;
                self.status_message = Some((format!("Settings saved!{note}"), true));
                true
            }
            Err(e) => {
                self.status_message = Some((format!("Save failed: {e}"), false));
                false
            }
        }
    }
}

/// Render the settings overlay.
pub(crate) fn render_settings(frame: &mut Frame, theme: &Theme, state: &SettingsState) {
    let area = frame.area();
    let popup_area = centered_rect(60, 80, area);

    frame.render_widget(Clear, popup_area);

    let mut title_spans = vec![
        Span::styled(" ", Style::default().fg(theme.logo_color)),
        Span::styled(
            "Settings",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" ", Style::default()),
    ];

    // Show unsaved indicator
    if state.status_message.is_none() {
        if state.has_unsaved_changes() {
            title_spans.push(Span::styled(
                "• unsaved — Ctrl+S to save ",
                Style::default()
                    .fg(theme.alert_careful)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            title_spans.push(Span::styled(
                "(Ctrl+S to save) ",
                Style::default().fg(theme.fg_dim),
            ));
        }
    }

    let block = Block::default()
        .title(Line::from(title_spans))
        .title_bottom(
            Line::from(Span::styled(
                " j/k navigate  Enter edit  Esc close  Ctrl+S save ",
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

    let visible_height = inner.height as usize;
    let fields = SettingsField::ALL;

    let mut lines: Vec<Line> = Vec::with_capacity(fields.len() + 12);
    // Line the selected field ends up on, for the scroll calculation below.
    let mut selected_line = 0usize;
    // Label column: wide enough for the longest label plus its type hint.
    let label_width = 30usize;

    // Asked to close with unsaved changes: say what the keys do.
    if state.confirm_close {
        lines.push(Line::from(Span::styled(
            "  Unsaved — s: save   d: discard   Esc: keep editing",
            Style::default()
                .fg(theme.alert_careful)
                .add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(""));
    }

    // Status message at top if present
    if let Some((ref msg, is_success)) = state.status_message {
        let color = if is_success {
            theme.alert_ok
        } else {
            theme.alert_critical
        };
        lines.push(Line::from(Span::styled(
            format!("  {msg}"),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(""));
    }

    let mut current_group = "";
    for (i, field) in fields.iter().enumerate() {
        // Section heading whenever the group changes.
        if field.group() != current_group {
            current_group = field.group();
            if i > 0 {
                lines.push(Line::from(""));
            }
            lines.push(Line::from(vec![
                Span::styled("  ── ", Style::default().fg(theme.border)),
                Span::styled(
                    current_group,
                    Style::default()
                        .fg(theme.sparkline_primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" ──", Style::default().fg(theme.border)),
            ]));
        }

        let is_selected = i == state.selected;
        if is_selected {
            selected_line = lines.len();
        }

        let marker = if is_selected { " > " } else { "   " };
        let label_style = if is_selected {
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };

        // Type hint
        let hint = if field.is_boolean() {
            " [toggle]"
        } else if field.is_cycleable() {
            " [</>]"
        } else {
            ""
        };

        // Label and value share one line: half the height, and the value is
        // read next to the name it belongs to instead of below it.
        let label = format!("{}{}", field.label(), hint);
        let padding = label_width.saturating_sub(label.chars().count());

        let mut spans = vec![
            Span::styled(marker, Style::default().fg(theme.border_focused)),
            Span::styled(field.label().to_string(), label_style),
            Span::styled(hint, Style::default().fg(theme.fg_dim)),
            Span::styled(" ".repeat(padding + 1), Style::default()),
        ];

        if state.editing && is_selected {
            spans.push(Span::styled(
                format!("{}_", state.edit_buffer),
                Style::default()
                    .fg(theme.fg_highlight)
                    .bg(theme.bg_highlight)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            let value_style = if is_selected {
                Style::default().fg(theme.sparkline_primary)
            } else {
                Style::default().fg(theme.fg_dim)
            };
            spans.push(Span::styled(state.field_value(*field), value_style));
        }

        // A dot marks what is staged but not yet written to disk.
        if state.is_modified(*field) {
            spans.push(Span::styled(
                " •",
                Style::default()
                    .fg(theme.alert_careful)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        lines.push(Line::from(spans));
    }

    // Scroll so the selected line stays on screen.
    let scroll = if selected_line >= visible_height.saturating_sub(2) {
        (selected_line + 2).saturating_sub(visible_height) as u16
    } else {
        0
    };

    let content = Paragraph::new(lines).scroll((scroll, 0));
    frame.render_widget(content, inner);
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

/// Display label for a boolean value.
fn bool_label(val: bool) -> String {
    if val { "ON" } else { "OFF" }.to_string()
}

/// Display label for a view number.
fn view_label(num: u8) -> String {
    match num {
        1 => "1 - Dashboard".to_string(),
        2 => "2 - CPU".to_string(),
        3 => "3 - Memory".to_string(),
        4 => "4 - Disk".to_string(),
        5 => "5 - Network".to_string(),
        6 => "6 - Process".to_string(),
        7 => "7 - Health".to_string(),
        8 => "8 - System".to_string(),
        9 => "9 - Cgroup".to_string(),
        10 => "10 - Connections".to_string(),
        11 => "11 - Docker".to_string(),
        _ => format!("{num} - Unknown"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The overlay for `state`, drawn on a 100×40 screen.
    fn settings_screen(state: &SettingsState) -> String {
        let theme = Theme::cyberpunk();
        let backend = ratatui::backend::TestBackend::new(100, 40);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_settings(frame, &theme, state))
            .unwrap();
        let buf = terminal.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                let line: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                line.trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A config that does not depend on the machine the test runs on.
    fn fixed_config() -> AppConfig {
        AppConfig {
            export_dir: "/srv/raptop/exports".into(),
            docker_socket: "/run/docker.sock".into(),
            hidden_interfaces: vec!["lo".into()],
            ..AppConfig::default()
        }
    }

    #[test]
    fn snapshot_settings_overlay() {
        let mut state = SettingsState::default();
        state.open(fixed_config());
        insta::assert_snapshot!("settings_overlay", settings_screen(&state));
    }

    #[test]
    fn snapshot_settings_overlay_with_unsaved_change_and_close_prompt() {
        let mut state = SettingsState::default();
        state.open(fixed_config());
        state.selected = index_of(SettingsField::ShowThreads);
        state.toggle_boolean();
        state.confirm_close = true;
        insta::assert_snapshot!(
            "settings_overlay_unsaved_close_prompt",
            settings_screen(&state)
        );
    }

    #[test]
    fn test_settings_state_default() {
        let state = SettingsState::default();
        assert!(!state.visible);
        assert_eq!(state.selected, 0);
        assert!(!state.editing);
        assert!(state.edit_buffer.is_empty());
    }

    #[test]
    fn test_every_field_belongs_to_a_group() {
        for field in SettingsField::ALL {
            assert!(!field.group().is_empty(), "{:?} has no group", field);
        }
    }

    #[test]
    fn test_fields_are_listed_grouped_together() {
        // A group must not be interrupted and picked up again later, or the
        // headings would repeat.
        let mut seen: Vec<&str> = Vec::new();
        let mut current = "";
        for field in SettingsField::ALL {
            if field.group() != current {
                assert!(
                    !seen.contains(&field.group()),
                    "group '{}' appears twice",
                    field.group()
                );
                current = field.group();
                seen.push(current);
            }
        }
        assert!(seen.len() >= 4, "expected several groups, got {seen:?}");
    }

    #[test]
    fn test_modified_fields_are_tracked_until_saved() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        assert!(!state.has_unsaved_changes());

        state.selected = index_of(SettingsField::ShowThreads);
        state.toggle_boolean();
        assert!(state.is_modified(SettingsField::ShowThreads));
        assert!(state.has_unsaved_changes());
        assert!(
            !state.is_modified(SettingsField::Theme),
            "an untouched field must not be flagged"
        );
    }

    #[test]
    fn test_settings_field_count() {
        assert_eq!(SettingsField::ALL.len(), 16);
    }

    #[test]
    fn test_settings_field_labels_non_empty() {
        for field in SettingsField::ALL {
            assert!(!field.label().is_empty(), "Field label should not be empty");
        }
    }

    #[test]
    fn test_settings_open_starts_from_given_config() {
        let mut state = SettingsState::default();
        state.open(AppConfig {
            refresh_ms: 750,
            ..AppConfig::default()
        });
        assert!(state.visible);
        assert_eq!(state.selected, 0);
        assert_eq!(state.config.refresh_ms, 750);
        assert!(!state.has_unsaved_changes());
    }

    /// A config location below a fresh temporary `$XDG_CONFIG_HOME`.
    fn temp_location() -> (tempfile::TempDir, ConfigLocation) {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().to_path_buf();
        let dirs = raptop_core::paths::BaseDirs::resolve(move |key| {
            (key == "XDG_CONFIG_HOME").then(|| home.clone().into_os_string())
        });
        let location = ConfigLocation::new(&dirs).expect("absolute config home");
        (dir, location)
    }

    #[test]
    fn test_settings_save_without_location_fails_without_writing() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        assert!(!state.save());
        let (msg, ok) = state.status_message.clone().expect("status shown");
        assert!(!ok);
        assert!(msg.contains("config directory"), "{msg}");
    }

    #[test]
    fn test_settings_save_writes_to_location() {
        let (_dir, location) = temp_location();
        let mut state = SettingsState {
            location: Some(location.clone()),
            ..SettingsState::default()
        };
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::ShowCpuIdle);
        state.toggle_boolean();
        assert!(state.save());
        let saved = AppConfig::load_from(&location).expect("valid file");
        assert!(!saved.show_cpu_idle);
    }

    #[test]
    fn test_settings_save_backs_up_a_file_that_failed_to_parse() {
        let (_dir, location) = temp_location();
        let broken = "theme = \"nord\"\nrefresh_ms = \"oops\"\n";
        std::fs::create_dir_all(location.path().parent().expect("parent")).expect("mkdir");
        std::fs::write(location.path(), broken).expect("write");

        let mut state = SettingsState {
            location: Some(location.clone()),
            ..SettingsState::default()
        };
        let error = AppConfig::load_from(&location).expect_err("broken file");
        state.note_load_error(&error);
        state.open(AppConfig::default());
        assert!(state.save());

        let mut backup = location.path().as_os_str().to_owned();
        backup.push(".bak");
        assert_eq!(
            std::fs::read_to_string(&backup).expect("backup kept"),
            broken,
            "the user's file must not be lost"
        );
        AppConfig::load_from(&location).expect("new file is valid");
        let (msg, ok) = state.status_message.clone().expect("status shown");
        assert!(ok);
        assert!(msg.contains(".bak"), "{msg}");
    }

    #[test]
    fn test_settings_close_resets_state() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::ShowHeader);
        state.editing = true;
        state.edit_buffer = "test".to_string();
        state.close();
        assert!(!state.visible);
        assert!(!state.editing);
        assert!(state.edit_buffer.is_empty());
    }

    #[test]
    fn test_settings_navigation() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        assert_eq!(state.selected, 0);

        state.select_next();
        assert_eq!(state.selected, 1);

        state.select_next();
        assert_eq!(state.selected, 2);

        state.select_prev();
        assert_eq!(state.selected, 1);

        // Cannot go below 0
        state.select_prev();
        state.select_prev();
        assert_eq!(state.selected, 0);

        // Cannot go above max
        for _ in 0..30 {
            state.select_next();
        }
        assert_eq!(state.selected, SettingsField::ALL.len() - 1);
    }

    #[test]
    fn test_settings_toggle_boolean() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());

        // Navigate to ShowKernelThreads (index 3)
        state.selected = index_of(SettingsField::ShowKernelThreads);
        assert!(!state.config.show_kernel_threads);
        state.toggle_boolean();
        assert!(state.config.show_kernel_threads);
        state.toggle_boolean();
        assert!(!state.config.show_kernel_threads);
    }

    #[test]
    fn test_settings_cycle_theme() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::Theme);
        assert_eq!(state.config.theme, "cyberpunk");

        state.cycle_forward();
        assert_eq!(state.config.theme, "dracula");

        state.cycle_backward();
        assert_eq!(state.config.theme, "cyberpunk");

        state.cycle_backward();
        assert_eq!(state.config.theme, "matrix");
    }

    #[test]
    fn test_settings_cycle_theme_from_alias() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::Theme);
        // "catppuccin" is an alias of catppuccin-mocha, which is followed by matrix.
        state.config.theme = "catppuccin".to_string();
        state.cycle_forward();
        assert_eq!(state.config.theme, "matrix");

        state.config.theme = "Catppuccin".to_string();
        state.cycle_backward();
        assert_eq!(state.config.theme, "tokyo-night");
    }

    #[test]
    fn test_settings_cycle_sort_direction() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::SortDirection);
        assert_eq!(state.config.sort_direction, SortDirection::Descending);

        state.cycle_forward();
        assert_eq!(state.config.sort_direction, SortDirection::Ascending);

        state.cycle_forward();
        assert_eq!(state.config.sort_direction, SortDirection::Descending);
    }

    #[test]
    fn test_settings_cycle_sort_field_and_export_format() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::ProcessSortField);
        assert_eq!(
            state.config.process_sort_field,
            ProcessSortField::CpuPercent
        );
        state.cycle_forward();
        assert_ne!(
            state.config.process_sort_field,
            ProcessSortField::CpuPercent
        );
        state.cycle_backward();
        assert_eq!(
            state.config.process_sort_field,
            ProcessSortField::CpuPercent
        );

        state.selected = index_of(SettingsField::ExportFormat);
        state.cycle_forward();
        assert_eq!(state.config.export_format, ExportFormat::Csv);
        state.cycle_backward();
        assert_eq!(state.config.export_format, ExportFormat::Json);
    }

    #[test]
    fn test_settings_cycle_default_view() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::DefaultView);
        assert_eq!(state.config.default_view, 1);

        state.cycle_forward();
        assert_eq!(state.config.default_view, 2);

        state.cycle_backward();
        assert_eq!(state.config.default_view, 1);

        state.cycle_backward();
        assert_eq!(state.config.default_view, 11);

        state.cycle_forward();
        assert_eq!(state.config.default_view, 1);
    }

    #[test]
    fn test_settings_text_edit_flow() {
        let mut state = SettingsState::default();
        state.open(AppConfig {
            export_dir: "/tmp".to_string(),
            ..AppConfig::default()
        });
        state.selected = index_of(SettingsField::ExportDir);

        // Start editing
        state.start_edit();
        assert!(state.editing);
        assert_eq!(state.edit_buffer, "/tmp");

        // Modify buffer
        state.edit_buffer.push_str("/exports");

        // Confirm
        state.confirm_edit();
        assert!(!state.editing);
        assert_eq!(state.config.export_dir, "/tmp/exports");
    }

    #[test]
    fn test_settings_edit_cancel() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::ExportDir);
        let original = state.config.export_dir.clone();

        state.start_edit();
        state.edit_buffer = "/new/path".to_string();
        state.cancel_edit();

        assert!(!state.editing);
        assert_eq!(state.config.export_dir, original);
    }

    #[test]
    fn test_settings_refresh_ms_validation() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::RefreshMs);

        // Valid value
        state.editing = true;
        state.edit_buffer = "500".to_string();
        state.confirm_edit();
        assert_eq!(state.config.refresh_ms, 500);

        // Too low
        state.editing = true;
        state.edit_buffer = "50".to_string();
        state.confirm_edit();
        assert_eq!(state.config.refresh_ms, 500); // unchanged
        assert!(state.status_message.is_some());

        // Invalid number
        state.editing = true;
        state.edit_buffer = "abc".to_string();
        state.confirm_edit();
        assert_eq!(state.config.refresh_ms, 500); // unchanged
    }

    #[test]
    fn test_settings_hidden_interfaces_parsing() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::HiddenInterfaces);

        state.editing = true;
        state.edit_buffer = "lo, docker0, virbr0".to_string();
        state.confirm_edit();
        assert_eq!(
            state.config.hidden_interfaces,
            vec!["lo", "docker0", "virbr0"]
        );

        // Empty clears
        state.editing = true;
        state.edit_buffer = String::new();
        state.confirm_edit();
        assert!(state.config.hidden_interfaces.is_empty());
    }

    #[test]
    fn test_settings_boolean_fields_no_text_edit() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::ShowKernelThreads);
        state.start_edit();
        assert!(
            !state.editing,
            "Boolean fields should not enter text edit mode"
        );
    }

    #[test]
    fn test_settings_cycleable_fields_no_text_edit() {
        let mut state = SettingsState::default();
        state.open(AppConfig::default());
        state.selected = index_of(SettingsField::Theme);
        state.start_edit();
        assert!(
            !state.editing,
            "Cycleable fields should not enter text edit mode"
        );
    }

    #[test]
    fn test_bool_label() {
        assert_eq!(bool_label(true), "ON");
        assert_eq!(bool_label(false), "OFF");
    }

    #[test]
    fn test_view_label() {
        assert_eq!(view_label(1), "1 - Dashboard");
        assert_eq!(view_label(6), "6 - Process");
        assert_eq!(view_label(11), "11 - Docker");
        assert!(view_label(99).contains("Unknown"));
    }

    #[test]
    fn test_centered_rect() {
        let outer = Rect::new(0, 0, 100, 50);
        let inner = centered_rect(60, 80, outer);
        assert!(inner.x > 0);
        assert!(inner.y > 0);
        assert!(inner.width <= 60);
        assert!(inner.height <= 40);
    }

    #[test]
    fn test_field_value_display() {
        let state = SettingsState::default();
        // Check that all fields return something
        for field in SettingsField::ALL {
            let val = state.field_value(*field);
            assert!(
                !val.is_empty()
                    || *field == SettingsField::HiddenInterfaces
                    || *field == SettingsField::HiddenMounts,
                "Field {:?} should have a non-empty display value",
                field
            );
        }
    }
}
