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
//! - `Esc` — Cancel editing or close overlay.
//! - `Ctrl+S` — Save settings to disk.

use ratatui::{
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

use raptop_core::models::AppConfig;

use crate::theme::{Theme, ThemeName};

/// Total number of settings fields.
pub(crate) const SETTINGS_FIELD_COUNT: usize = 15;

/// Get the settings field at a given index.
///
/// Panics if `index >= SETTINGS_FIELD_COUNT`.
pub(crate) fn settings_field_at(index: usize) -> SettingsField {
    SettingsField::ALL[index]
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
    const ALL: &'static [Self] = &[
        Self::Theme,
        Self::RefreshMs,
        Self::DefaultView,
        Self::ShowKernelThreads,
        Self::ShowThreads,
        Self::MouseEnabled,
        Self::ShowHeader,
        Self::ProcessSortField,
        Self::SortDirection,
        Self::ShowCpuIdle,
        Self::ExportFormat,
        Self::ExportDir,
        Self::DockerSocket,
        Self::DockerGrouping,
        Self::HiddenInterfaces,
        Self::HiddenMounts,
    ];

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
            Self::Theme | Self::SortDirection | Self::ExportFormat | Self::DefaultView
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
}

impl SettingsState {
    /// Open the settings overlay, loading current config from disk.
    pub(crate) fn open(&mut self) {
        self.visible = true;
        self.selected = 0;
        self.scroll_offset = 0;
        self.editing = false;
        self.edit_buffer.clear();
        self.status_message = None;
        self.config = AppConfig::load();
    }

    /// Close the settings overlay.
    pub(crate) fn close(&mut self) {
        self.visible = false;
        self.editing = false;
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
        match field {
            SettingsField::Theme => self.config.theme.clone(),
            SettingsField::RefreshMs => self.config.refresh_ms.to_string(),
            SettingsField::DefaultView => view_label(self.config.default_view),
            SettingsField::ShowKernelThreads => bool_label(self.config.show_kernel_threads),
            SettingsField::ShowThreads => bool_label(self.config.show_threads),
            SettingsField::MouseEnabled => bool_label(self.config.mouse_enabled),
            SettingsField::ShowHeader => bool_label(self.config.show_header),
            SettingsField::ProcessSortField => self.config.process_sort_field.clone(),
            SettingsField::SortDirection => self.config.sort_direction.clone(),
            SettingsField::ShowCpuIdle => bool_label(self.config.show_cpu_idle),
            SettingsField::ExportFormat => self.config.export_format.clone(),
            SettingsField::ExportDir => self.config.export_dir.clone(),
            SettingsField::DockerSocket => self.config.docker_socket.clone(),
            SettingsField::DockerGrouping => bool_label(self.config.docker_grouping),
            SettingsField::HiddenInterfaces => {
                if self.config.hidden_interfaces.is_empty() {
                    "(none)".to_string()
                } else {
                    self.config.hidden_interfaces.join(", ")
                }
            }
            SettingsField::HiddenMounts => {
                if self.config.hidden_mounts.is_empty() {
                    "(none)".to_string()
                } else {
                    self.config.hidden_mounts.join(", ")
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

    /// Cycle a cycleable field forward.
    pub(crate) fn cycle_forward(&mut self) {
        match self.selected_field() {
            SettingsField::Theme => {
                let all = ThemeName::ALL;
                let idx = all
                    .iter()
                    .position(|t| t.to_string() == self.config.theme)
                    .unwrap_or(0);
                self.config.theme = all[(idx + 1) % all.len()].to_string();
            }
            SettingsField::SortDirection => {
                self.config.sort_direction = if self.config.sort_direction == "asc" {
                    "desc".to_string()
                } else {
                    "asc".to_string()
                };
            }
            SettingsField::ExportFormat => {
                self.config.export_format = if self.config.export_format == "json" {
                    "csv".to_string()
                } else {
                    "json".to_string()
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
                let idx = all
                    .iter()
                    .position(|t| t.to_string() == self.config.theme)
                    .unwrap_or(0);
                self.config.theme = if idx == 0 {
                    all[all.len() - 1]
                } else {
                    all[idx - 1]
                }
                .to_string();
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
                    if (100..=30_000).contains(&ms) {
                        self.config.refresh_ms = ms;
                    } else {
                        self.status_message =
                            Some(("Refresh must be 100-30000ms".to_string(), false));
                    }
                } else {
                    self.status_message = Some(("Invalid number".to_string(), false));
                }
            }
            SettingsField::ProcessSortField => {
                self.config.process_sort_field = value;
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
        match self.config.save() {
            Ok(()) => {
                self.status_message = Some(("Settings saved!".to_string(), true));
                true
            }
            Err(e) => {
                self.status_message = Some((format!("Save failed: {e}"), false));
                false
            }
        }
    }

    /// Get a clone of the working config for applying to the running app.
    pub(crate) fn working_config(&self) -> &AppConfig {
        &self.config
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
        title_spans.push(Span::styled(
            "(Ctrl+S to save) ",
            Style::default().fg(theme.fg_dim),
        ));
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

    // Calculate scroll offset to keep selected item visible
    // We need 2 lines per field (label + value) plus section headers
    let lines_per_field = 2usize;
    let total_lines = fields.len() * lines_per_field + 4; // +4 for header/footer
    let _ = total_lines; // used for bounds

    let mut lines: Vec<Line> = Vec::with_capacity(fields.len() * 2 + 8);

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

    for (i, field) in fields.iter().enumerate() {
        let is_selected = i == state.selected;
        let value = state.field_value(*field);

        // Field label line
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

        lines.push(Line::from(vec![
            Span::styled(marker, Style::default().fg(theme.border_focused)),
            Span::styled(field.label(), label_style),
            Span::styled(hint, Style::default().fg(theme.fg_dim)),
        ]));

        // Value line
        if state.editing && is_selected {
            // Show edit buffer with blinking cursor
            lines.push(Line::from(vec![
                Span::styled("     ", Style::default()),
                Span::styled(
                    format!("{}_", state.edit_buffer),
                    Style::default()
                        .fg(theme.fg_highlight)
                        .bg(theme.bg_highlight)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        } else {
            let value_style = if is_selected {
                Style::default().fg(theme.sparkline_primary)
            } else {
                Style::default().fg(theme.fg_dim)
            };
            lines.push(Line::from(vec![
                Span::styled("     ", Style::default()),
                Span::styled(value, value_style),
            ]));
        }
    }

    // Calculate scroll to keep selection visible
    let selected_line = if state.status_message.is_some() {
        state.selected * lines_per_field + 2
    } else {
        state.selected * lines_per_field
    };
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

    #[test]
    fn test_settings_state_default() {
        let state = SettingsState::default();
        assert!(!state.visible);
        assert_eq!(state.selected, 0);
        assert!(!state.editing);
        assert!(state.edit_buffer.is_empty());
    }

    /// Position of a field in the overlay, so tests survive new settings.
    fn index_of(field: SettingsField) -> usize {
        SettingsField::ALL
            .iter()
            .position(|&f| f == field)
            .expect("field should be listed in SettingsField::ALL")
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
    fn test_settings_open_loads_config() {
        let mut state = SettingsState::default();
        state.open();
        assert!(state.visible);
        assert_eq!(state.selected, 0);
        // Config should be loaded (defaults in test env)
        assert_eq!(state.config.refresh_ms, 1000);
    }

    #[test]
    fn test_settings_close_resets_state() {
        let mut state = SettingsState::default();
        state.open();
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
        state.open();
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
        state.open();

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
        state.open();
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
    fn test_settings_cycle_sort_direction() {
        let mut state = SettingsState::default();
        state.open();
        state.selected = index_of(SettingsField::SortDirection);
        assert_eq!(state.config.sort_direction, "desc");

        state.cycle_forward();
        assert_eq!(state.config.sort_direction, "asc");

        state.cycle_forward();
        assert_eq!(state.config.sort_direction, "desc");
    }

    #[test]
    fn test_settings_cycle_default_view() {
        let mut state = SettingsState::default();
        state.open();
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
        state.open();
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
        state.open();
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
        state.open();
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
        state.open();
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
        state.open();
        state.selected = index_of(SettingsField::ShowKernelThreads);
        state.start_edit();
        assert!(!state.editing, "Boolean fields should not enter text edit mode");
    }

    #[test]
    fn test_settings_cycleable_fields_no_text_edit() {
        let mut state = SettingsState::default();
        state.open();
        state.selected = index_of(SettingsField::Theme);
        state.start_edit();
        assert!(!state.editing, "Cycleable fields should not enter text edit mode");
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
                !val.is_empty() || *field == SettingsField::HiddenInterfaces || *field == SettingsField::HiddenMounts,
                "Field {:?} should have a non-empty display value",
                field
            );
        }
    }
}
