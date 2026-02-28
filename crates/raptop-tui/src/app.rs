//! # 🦖 raptop TUI Application
//!
//! The main application struct, event loop, keyboard handling, view switching,
//! and UI layout orchestration. This is the heart of the TUI frontend.

use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout},
    DefaultTerminal, Frame,
};

use raptop_core::{
    alert::AlertEngine,
    collector::SystemCollector,
    models::{sort_processes, ProcessDetail, ProcessSnapshot, SystemSnapshot},
};

use crate::theme::{Theme, ThemeName};
use crate::widgets::{
    cgroup_explorer, cpu, disk, header, help, memory, network, process, process_detail, sensor,
    system_detail,
};

/// 🖥️ Active view / tab in the dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    /// Full dashboard with all panels.
    #[default]
    Dashboard,
    /// Detailed CPU view.
    Cpu,
    /// Detailed memory view.
    Memory,
    /// Detailed disk view.
    Disk,
    /// Detailed network view.
    Network,
    /// Full-screen process table.
    Process,
    /// Sensor / temperature view.
    Sensor,
    /// Neofetch-style system information panel.
    System,
    /// Cgroup / namespace tree explorer.
    CgroupExplorer,
    /// Drill-down detail view for a single process.
    ProcessDetailView,
}

impl View {
    /// Cycle to the next view (skips ProcessDetailView — that's only via Enter).
    pub fn next(self) -> Self {
        match self {
            Self::Dashboard => Self::Cpu,
            Self::Cpu => Self::Memory,
            Self::Memory => Self::Disk,
            Self::Disk => Self::Network,
            Self::Network => Self::Process,
            Self::Process => Self::Sensor,
            Self::Sensor => Self::System,
            Self::System => Self::CgroupExplorer,
            Self::CgroupExplorer => Self::Dashboard,
            // ProcessDetailView breaks out of cycle — Esc goes back
            Self::ProcessDetailView => Self::Process,
        }
    }
}

/// 🦖 Main TUI application state.
///
/// Owns the system collector, alert engine, theme, and all widget states.
/// The [`App::run`] method enters the event loop and drives the entire UI.
pub struct App {
    /// System data collector (owns sysinfo state + history).
    collector: SystemCollector,
    /// Most recent system snapshot.
    snapshot: SystemSnapshot,
    /// Alert engine for threshold-based alerts.
    alert_engine: AlertEngine,

    /// Current color theme.
    theme: Theme,
    /// Current theme name (for cycling).
    theme_name: ThemeName,

    /// Active view / tab.
    view: View,
    /// Whether the help overlay is visible.
    show_help: bool,
    /// Whether auto-refresh is paused.
    paused: bool,
    /// Refresh interval.
    refresh_interval: Duration,
    /// Whether the app should quit.
    should_quit: bool,

    /// Process table widget state.
    process_state: process::ProcessTableState,

    /// Cgroup explorer widget state.
    cgroup_state: cgroup_explorer::CgroupExplorerState,

    /// Cached process detail for the drill-down view.
    selected_process_detail: Option<ProcessDetail>,
    /// View to return to when pressing Esc from ProcessDetailView.
    previous_view: Option<View>,

    // ─── Mouse tracking: cached layout areas from last draw ──────
    /// Area of the process table widget (for click-to-select and scroll).
    process_area: ratatui::layout::Rect,
    /// Area of the status bar (for click-to-cycle-theme etc.).
    status_area: ratatui::layout::Rect,
}

impl App {
    /// Create a new application with the given theme and refresh rate.
    pub fn new(theme_name: ThemeName, refresh_ms: u64) -> Self {
        let mut collector = SystemCollector::new(300);
        let snapshot = collector.refresh();
        let alert_engine = AlertEngine::default();

        Self {
            collector,
            snapshot,
            alert_engine,
            theme: theme_name.to_theme(),
            theme_name,
            view: View::Dashboard,
            show_help: false,
            paused: false,
            refresh_interval: Duration::from_millis(refresh_ms),
            should_quit: false,
            process_state: process::ProcessTableState::default(),
            cgroup_state: cgroup_explorer::CgroupExplorerState::default(),
            selected_process_detail: None,
            previous_view: None,
            process_area: ratatui::layout::Rect::default(),
            status_area: ratatui::layout::Rect::default(),
        }
    }

    /// 🚀 Run the main event loop.
    ///
    /// Takes ownership of the terminal, draws the UI, and handles events
    /// until the user quits.
    pub fn run(mut self, mut terminal: DefaultTerminal) -> Result<()> {
        let mut last_refresh = Instant::now();

        // Initial draw
        terminal.draw(|frame| self.draw(frame))?;

        loop {
            // Calculate time until next refresh
            let elapsed = last_refresh.elapsed();
            let timeout = if self.paused {
                Duration::from_millis(100) // Still poll events when paused
            } else if elapsed >= self.refresh_interval {
                Duration::ZERO
            } else {
                self.refresh_interval - elapsed
            };

            // Poll for events
            if event::poll(timeout)? {
                match event::read()? {
                    Event::Key(key) => {
                        if key.kind == KeyEventKind::Press {
                            self.handle_key(key.code, key.modifiers);
                        }
                    }
                    Event::Mouse(mouse) => {
                        self.handle_mouse(mouse.kind, mouse.column, mouse.row);
                    }
                    _ => {}
                }
            }

            if self.should_quit {
                break;
            }

            // Refresh data if interval elapsed
            if !self.paused && last_refresh.elapsed() >= self.refresh_interval {
                self.snapshot = self.collector.refresh();
                self.alert_engine.evaluate(&self.snapshot);
                last_refresh = Instant::now();
            }

            // Redraw
            terminal.draw(|frame| self.draw(frame))?;
        }

        Ok(())
    }

    /// Handle a key press event.
    fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        // If filter mode is active in process table, route keys there
        if self.process_state.filter_active {
            match code {
                KeyCode::Esc => {
                    self.process_state.filter_active = false;
                }
                KeyCode::Enter => {
                    self.process_state.filter_active = false;
                }
                KeyCode::Backspace => {
                    self.process_state.filter.pop();
                }
                KeyCode::Char(c) => {
                    self.process_state.filter.push(c);
                }
                _ => {}
            }
            return;
        }

        match code {
            // ─── Quit ─────────────────────────────────────────
            KeyCode::Char('q') | KeyCode::Char('Q') => self.should_quit = true,
            KeyCode::Esc => {
                if self.show_help {
                    self.show_help = false;
                } else if self.view == View::ProcessDetailView {
                    // Return to the view we came from
                    self.view = self.previous_view.unwrap_or(View::Process);
                    self.selected_process_detail = None;
                    self.previous_view = None;
                } else if self.view == View::CgroupExplorer || self.view == View::System {
                    self.view = View::Dashboard;
                } else {
                    self.should_quit = true;
                }
            }
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true;
            }

            // ─── Help ─────────────────────────────────────────
            KeyCode::Char('?') | KeyCode::F(1) => {
                self.show_help = !self.show_help;
            }

            // ─── View switching ───────────────────────────────
            KeyCode::Char('1') => self.view = View::Dashboard,
            KeyCode::Char('2') => self.view = View::Cpu,
            KeyCode::Char('3') => self.view = View::Memory,
            KeyCode::Char('4') => self.view = View::Disk,
            KeyCode::Char('5') => self.view = View::Network,
            KeyCode::Char('6') => self.view = View::Process,
            KeyCode::Char('7') => self.view = View::Sensor,
            KeyCode::Char('8') => self.view = View::System,
            KeyCode::Char('9') => {
                // Refresh cgroup tree when entering the view
                if self.view != View::CgroupExplorer {
                    self.cgroup_state.refresh();
                }
                self.view = View::CgroupExplorer;
            }
            KeyCode::Tab => self.view = self.view.next(),

            // ─── Process detail drill-down (Enter) ───────────
            KeyCode::Enter => {
                if self.view == View::Process || self.view == View::Dashboard {
                    let sorted_procs = self.filter_and_sort_processes();
                    if let Some(pid) = self.process_state.selected_pid(&sorted_procs) {
                        let detail = self.collector.collect_process_detail(pid);
                        self.selected_process_detail = Some(detail);
                        self.previous_view = Some(self.view);
                        self.view = View::ProcessDetailView;
                    }
                }
            }

            // ─── Theme cycling ────────────────────────────────
            KeyCode::Char('t') => self.cycle_theme_forward(),
            KeyCode::Char('T') => self.cycle_theme_backward(),

            // ─── Cgroup explorer navigation ──────────────────
            // These keys have special behavior in the cgroup explorer.
            KeyCode::Down | KeyCode::Char('j') => {
                if self.view == View::CgroupExplorer {
                    self.cgroup_state.select_next();
                } else {
                    self.process_state.select_next();
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.view == View::CgroupExplorer {
                    self.cgroup_state.select_previous();
                } else {
                    self.process_state.select_previous();
                }
            }
            KeyCode::Home | KeyCode::Char('g') => {
                if self.view == View::CgroupExplorer {
                    self.cgroup_state.selected = 0;
                    self.cgroup_state.scroll_offset = 0;
                } else {
                    self.process_state.select_first();
                }
            }
            KeyCode::End | KeyCode::Char('G') => {
                if self.view == View::CgroupExplorer {
                    if self.cgroup_state.visible_count > 0 {
                        self.cgroup_state.selected = self.cgroup_state.visible_count - 1;
                    }
                } else {
                    self.process_state.select_last();
                }
            }

            // ─── Cgroup expand/collapse ──────────────────────
            KeyCode::Char('e') if self.view == View::CgroupExplorer => {
                self.cgroup_state.expand_all();
            }
            KeyCode::Char('c') if self.view == View::CgroupExplorer => {
                self.cgroup_state.collapse_all();
            }

            // ─── Process sorting ──────────────────────────────
            KeyCode::Char('<') | KeyCode::Char(',') => self.process_state.prev_sort_field(),
            KeyCode::Char('>') | KeyCode::Char('.') => self.process_state.next_sort_field(),
            KeyCode::Char('r') => self.process_state.toggle_sort_direction(),

            // ─── Process filtering ────────────────────────────
            KeyCode::Char('/') => {
                self.process_state.filter_active = true;
            }

            // ─── Refresh rate ─────────────────────────────────
            KeyCode::Char('+') | KeyCode::Char('=') => {
                let ms = self.refresh_interval.as_millis() as u64;
                if ms > 200 {
                    self.refresh_interval = Duration::from_millis(ms - 100);
                }
            }
            KeyCode::Char('-') => {
                let ms = self.refresh_interval.as_millis() as u64;
                if ms < 10_000 {
                    self.refresh_interval = Duration::from_millis(ms + 100);
                }
            }

            // ─── Pause / Space ────────────────────────────────
            KeyCode::Char(' ') => {
                if self.view == View::CgroupExplorer {
                    self.cgroup_state.toggle_expand();
                } else {
                    self.paused = !self.paused;
                }
            }

            _ => {}
        }
    }

    /// 🖱️ Handle a mouse event.
    ///
    /// Supports scroll wheel on process table, left-click to select a process
    /// row, and clicking the status bar to cycle themes.
    fn handle_mouse(&mut self, kind: MouseEventKind, column: u16, row: u16) {
        match kind {
            // ─── Scroll wheel on process table / cgroup explorer ─
            MouseEventKind::ScrollDown => {
                if self.view == View::CgroupExplorer {
                    self.cgroup_state.select_next();
                } else if self.process_area.contains((column, row).into()) {
                    self.process_state.select_next();
                }
            }
            MouseEventKind::ScrollUp => {
                if self.view == View::CgroupExplorer {
                    self.cgroup_state.select_previous();
                } else if self.process_area.contains((column, row).into()) {
                    self.process_state.select_previous();
                }
            }

            // ─── Left click ──────────────────────────────────
            MouseEventKind::Down(crossterm::event::MouseButton::Left) => {
                if self.process_area.contains((column, row).into()) {
                    // Map clicked row to process index.
                    // process_area includes a 1-row border on each side and a 1-row header.
                    // So the first data row is at process_area.y + 2 (border + header).
                    let header_offset = self.process_area.y + 2;
                    if row >= header_offset {
                        let clicked_index = (row - header_offset) as usize;
                        // Account for the current scroll offset in the table state
                        let offset = self.process_state.table_state.offset();
                        let absolute_index = offset + clicked_index;
                        if absolute_index < self.process_state.visible_count {
                            self.process_state.table_state.select(Some(absolute_index));
                        }
                    }
                } else if self.status_area.contains((column, row).into()) {
                    // Click on status bar cycles theme forward
                    self.cycle_theme_forward();
                }
            }

            // ─── Right click on status bar cycles backward ───
            MouseEventKind::Down(crossterm::event::MouseButton::Right) => {
                if self.status_area.contains((column, row).into()) {
                    self.cycle_theme_backward();
                }
            }

            _ => {}
        }
    }

    /// Cycle to the next theme.
    fn cycle_theme_forward(&mut self) {
        let all = ThemeName::ALL;
        let idx = all.iter().position(|&t| t == self.theme_name).unwrap_or(0);
        self.theme_name = all[(idx + 1) % all.len()];
        self.theme = self.theme_name.to_theme();
    }

    /// Cycle to the previous theme.
    fn cycle_theme_backward(&mut self) {
        let all = ThemeName::ALL;
        let idx = all.iter().position(|&t| t == self.theme_name).unwrap_or(0);
        self.theme_name = if idx == 0 {
            all[all.len() - 1]
        } else {
            all[idx - 1]
        };
        self.theme = self.theme_name.to_theme();
    }

    /// Draw the full UI for the current frame.
    fn draw(&mut self, frame: &mut Frame) {
        // Clear with theme background
        let area = frame.area();
        frame.render_widget(
            ratatui::widgets::Block::default().style(self.theme.base_style()),
            area,
        );

        match self.view {
            View::Dashboard => self.draw_dashboard(frame, area),
            View::Cpu => self.draw_cpu_detail(frame, area),
            View::Memory => self.draw_memory_detail(frame, area),
            View::Disk => self.draw_disk_detail(frame, area),
            View::Network => self.draw_network_detail(frame, area),
            View::Process => self.draw_process_full(frame, area),
            View::Sensor => self.draw_sensor_detail(frame, area),
            View::System => self.draw_system_view(frame, area),
            View::CgroupExplorer => self.draw_cgroup_explorer(frame, area),
            View::ProcessDetailView => self.draw_process_detail_view(frame, area),
        }

        // Draw help overlay on top if visible
        if self.show_help {
            help::render_help(frame, &self.theme);
        }
    }

    /// Draw the main dashboard with all panels.
    fn draw_dashboard(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let main_chunks = Layout::vertical([
            Constraint::Length(3), // Header
            Constraint::Min(10),   // Body
            Constraint::Length(1), // Status bar
        ])
        .split(area);

        // ─── Header ──────────────────────────────────────────
        header::render_header(
            frame,
            main_chunks[0],
            &self.theme,
            &self.snapshot.system_info,
            &self.snapshot.load_average,
            self.snapshot.uptime_secs,
            &self.collector.global_cpu_history,
        );

        // ─── Body: 2 columns ────────────────────────────────
        let body_cols =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(main_chunks[1]);

        // Left column: CPU, Memory, Sensors
        let left_rows = Layout::vertical([
            Constraint::Percentage(40), // CPU
            Constraint::Percentage(30), // Memory
            Constraint::Percentage(30), // Sensors
        ])
        .split(body_cols[0]);

        cpu::render_cpu(
            frame,
            left_rows[0],
            &self.theme,
            &self.snapshot.cpu,
            &self.collector.global_cpu_history,
            &self.collector.cpu_history,
        );

        memory::render_memory(
            frame,
            left_rows[1],
            &self.theme,
            &self.snapshot.memory,
            &self.collector.memory_history,
        );

        sensor::render_sensors(frame, left_rows[2], &self.theme, &self.snapshot.sensors);

        // Right column: Process table (top), Disks + Network (bottom)
        let right_rows = Layout::vertical([
            Constraint::Percentage(55), // Processes
            Constraint::Percentage(25), // Disks
            Constraint::Percentage(20), // Network
        ])
        .split(body_cols[1]);

        // Cache the process area for mouse hit-testing
        self.process_area = right_rows[0];

        let sorted_procs = self.filter_and_sort_processes();
        process::render_processes(
            frame,
            right_rows[0],
            &self.theme,
            &sorted_procs,
            &mut self.process_state,
        );

        disk::render_disks(frame, right_rows[1], &self.theme, &self.snapshot.disks);

        network::render_network(
            frame,
            right_rows[2],
            &self.theme,
            &self.snapshot.networks,
            &self.collector.net_rx_history,
            &self.collector.net_tx_history,
        );

        // ─── Status bar ──────────────────────────────────────
        self.status_area = main_chunks[2];
        self.draw_status_bar(frame, main_chunks[2]);
    }

    /// Draw full-screen CPU detail view.
    fn draw_cpu_detail(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(area);

        header::render_header(
            frame,
            chunks[0],
            &self.theme,
            &self.snapshot.system_info,
            &self.snapshot.load_average,
            self.snapshot.uptime_secs,
            &self.collector.global_cpu_history,
        );

        cpu::render_cpu(
            frame,
            chunks[1],
            &self.theme,
            &self.snapshot.cpu,
            &self.collector.global_cpu_history,
            &self.collector.cpu_history,
        );
    }

    /// Draw full-screen memory detail view.
    fn draw_memory_detail(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(area);

        header::render_header(
            frame,
            chunks[0],
            &self.theme,
            &self.snapshot.system_info,
            &self.snapshot.load_average,
            self.snapshot.uptime_secs,
            &self.collector.global_cpu_history,
        );

        memory::render_memory(
            frame,
            chunks[1],
            &self.theme,
            &self.snapshot.memory,
            &self.collector.memory_history,
        );
    }

    /// Draw full-screen disk detail view.
    fn draw_disk_detail(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(area);

        header::render_header(
            frame,
            chunks[0],
            &self.theme,
            &self.snapshot.system_info,
            &self.snapshot.load_average,
            self.snapshot.uptime_secs,
            &self.collector.global_cpu_history,
        );

        disk::render_disks(frame, chunks[1], &self.theme, &self.snapshot.disks);
    }

    /// Draw full-screen network detail view.
    fn draw_network_detail(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(area);

        header::render_header(
            frame,
            chunks[0],
            &self.theme,
            &self.snapshot.system_info,
            &self.snapshot.load_average,
            self.snapshot.uptime_secs,
            &self.collector.global_cpu_history,
        );

        network::render_network(
            frame,
            chunks[1],
            &self.theme,
            &self.snapshot.networks,
            &self.collector.net_rx_history,
            &self.collector.net_tx_history,
        );
    }

    /// Draw full-screen process table view.
    fn draw_process_full(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(area);

        header::render_header(
            frame,
            chunks[0],
            &self.theme,
            &self.snapshot.system_info,
            &self.snapshot.load_average,
            self.snapshot.uptime_secs,
            &self.collector.global_cpu_history,
        );

        // Cache the process area for mouse hit-testing
        self.process_area = chunks[1];

        let sorted_procs = self.filter_and_sort_processes();
        process::render_processes(
            frame,
            chunks[1],
            &self.theme,
            &sorted_procs,
            &mut self.process_state,
        );
    }

    /// Draw full-screen sensor view.
    fn draw_sensor_detail(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(area);

        header::render_header(
            frame,
            chunks[0],
            &self.theme,
            &self.snapshot.system_info,
            &self.snapshot.load_average,
            self.snapshot.uptime_secs,
            &self.collector.global_cpu_history,
        );

        sensor::render_sensors(frame, chunks[1], &self.theme, &self.snapshot.sensors);
    }

    /// Draw neofetch-style system information view.
    fn draw_system_view(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(area);

        header::render_header(
            frame,
            chunks[0],
            &self.theme,
            &self.snapshot.system_info,
            &self.snapshot.load_average,
            self.snapshot.uptime_secs,
            &self.collector.global_cpu_history,
        );

        system_detail::render_system_detail(
            frame,
            chunks[1],
            &self.theme,
            &self.snapshot.system_info,
            self.snapshot.uptime_secs,
        );
    }

    /// Draw the cgroup tree explorer view.
    fn draw_cgroup_explorer(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(area);

        header::render_header(
            frame,
            chunks[0],
            &self.theme,
            &self.snapshot.system_info,
            &self.snapshot.load_average,
            self.snapshot.uptime_secs,
            &self.collector.global_cpu_history,
        );

        cgroup_explorer::render_cgroup_explorer(
            frame,
            chunks[1],
            &self.theme,
            &mut self.cgroup_state,
        );
    }

    /// Draw the process detail drill-down view.
    fn draw_process_detail_view(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(area);

        header::render_header(
            frame,
            chunks[0],
            &self.theme,
            &self.snapshot.system_info,
            &self.snapshot.load_average,
            self.snapshot.uptime_secs,
            &self.collector.global_cpu_history,
        );

        if let Some(ref detail) = self.selected_process_detail {
            process_detail::render_process_detail(frame, chunks[1], &self.theme, detail);
        } else {
            let msg =
                ratatui::widgets::Paragraph::new("No process selected. Press Esc to go back.")
                    .style(ratatui::style::Style::default().fg(self.theme.fg_dim));
            frame.render_widget(msg, chunks[1]);
        }
    }

    /// Draw the bottom status bar.
    fn draw_status_bar(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        use ratatui::style::Style;
        use ratatui::text::{Line, Span};
        use ratatui::widgets::Paragraph;

        let refresh_ms = self.refresh_interval.as_millis();
        let alert_count = self
            .alert_engine
            .current_states()
            .iter()
            .filter(|a| a.level != raptop_core::alert::AlertLevel::Ok)
            .count();

        let mut spans = vec![
            Span::styled(
                " 🦖 raptop ",
                Style::default()
                    .fg(self.theme.logo_color)
                    .add_modifier(ratatui::style::Modifier::BOLD),
            ),
            Span::styled("│ ", Style::default().fg(self.theme.border)),
            Span::styled(
                format!("Theme: {} ", self.theme.name),
                Style::default().fg(self.theme.fg),
            ),
            Span::styled("│ ", Style::default().fg(self.theme.border)),
            Span::styled(
                format!("Refresh: {refresh_ms}ms "),
                Style::default().fg(self.theme.fg),
            ),
            Span::styled("│ ", Style::default().fg(self.theme.border)),
            Span::styled(
                format!("View: {:?} ", self.view),
                Style::default().fg(self.theme.fg_highlight),
            ),
        ];

        if self.paused {
            spans.push(Span::styled("│ ", Style::default().fg(self.theme.border)));
            spans.push(Span::styled(
                "⏸ PAUSED ",
                Style::default()
                    .fg(self.theme.alert_warning)
                    .add_modifier(ratatui::style::Modifier::BOLD),
            ));
        }

        if alert_count > 0 {
            spans.push(Span::styled("│ ", Style::default().fg(self.theme.border)));
            spans.push(Span::styled(
                format!("🚨 {alert_count} alert(s) "),
                Style::default()
                    .fg(self.theme.alert_critical)
                    .add_modifier(ratatui::style::Modifier::BOLD),
            ));
        }

        spans.push(Span::styled("│ ", Style::default().fg(self.theme.border)));
        spans.push(Span::styled(
            "? Help ",
            Style::default().fg(self.theme.fg_dim),
        ));

        let status = Paragraph::new(Line::from(spans)).style(self.theme.base_style());
        frame.render_widget(status, area);
    }

    /// Filter and sort the process list based on current state.
    fn filter_and_sort_processes(&self) -> Vec<ProcessSnapshot> {
        let mut procs: Vec<ProcessSnapshot> = if self.process_state.filter.is_empty() {
            self.snapshot.processes.clone()
        } else {
            let filter_lower = self.process_state.filter.to_lowercase();
            self.snapshot
                .processes
                .iter()
                .filter(|p| {
                    p.name.to_lowercase().contains(&filter_lower)
                        || p.command.to_lowercase().contains(&filter_lower)
                        || p.user.to_lowercase().contains(&filter_lower)
                        || p.pid.to_string().contains(&filter_lower)
                })
                .cloned()
                .collect()
        };

        sort_processes(
            &mut procs,
            self.process_state.sort_field,
            self.process_state.sort_direction,
        );

        procs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_view_cycling() {
        assert_eq!(View::Dashboard.next(), View::Cpu);
        assert_eq!(View::Cpu.next(), View::Memory);
        assert_eq!(View::Sensor.next(), View::System);
    }

    #[test]
    fn test_app_creation() {
        let app = App::new(ThemeName::Cyberpunk, 1000);
        assert_eq!(app.theme_name, ThemeName::Cyberpunk);
        assert!(!app.should_quit);
        assert!(!app.paused);
        assert!(!app.show_help);
        assert_eq!(app.view, View::Dashboard);
    }

    #[test]
    fn test_theme_cycling_forward() {
        let mut app = App::new(ThemeName::Cyberpunk, 1000);
        app.cycle_theme_forward();
        assert_eq!(app.theme_name, ThemeName::Dracula);
        assert_eq!(app.theme.name, "Dracula");
    }

    #[test]
    fn test_theme_cycling_backward() {
        let mut app = App::new(ThemeName::Cyberpunk, 1000);
        app.cycle_theme_backward();
        assert_eq!(app.theme_name, ThemeName::Matrix);
    }

    #[test]
    fn test_key_handling_quit() {
        let mut app = App::new(ThemeName::Cyberpunk, 1000);
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.should_quit);
    }

    #[test]
    fn test_key_handling_view_switch() {
        let mut app = App::new(ThemeName::Cyberpunk, 1000);
        app.handle_key(KeyCode::Char('2'), KeyModifiers::NONE);
        assert_eq!(app.view, View::Cpu);

        app.handle_key(KeyCode::Char('6'), KeyModifiers::NONE);
        assert_eq!(app.view, View::Process);
    }

    #[test]
    fn test_key_handling_pause() {
        let mut app = App::new(ThemeName::Cyberpunk, 1000);
        assert!(!app.paused);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(app.paused);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(!app.paused);
    }

    #[test]
    fn test_key_handling_help_toggle() {
        let mut app = App::new(ThemeName::Cyberpunk, 1000);
        assert!(!app.show_help);
        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(app.show_help);
        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(!app.show_help);
    }

    #[test]
    fn test_key_handling_refresh_rate() {
        let mut app = App::new(ThemeName::Cyberpunk, 1000);
        let initial = app.refresh_interval;

        app.handle_key(KeyCode::Char('+'), KeyModifiers::NONE);
        assert!(app.refresh_interval < initial);

        app.handle_key(KeyCode::Char('-'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('-'), KeyModifiers::NONE);
        assert!(app.refresh_interval > initial);
    }

    #[test]
    fn test_filter_mode() {
        let mut app = App::new(ThemeName::Cyberpunk, 1000);

        // Enter filter mode
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        assert!(app.process_state.filter_active);

        // Type filter text
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('u'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);
        assert_eq!(app.process_state.filter, "rust");

        // Backspace
        app.handle_key(KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(app.process_state.filter, "rus");

        // Confirm
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(!app.process_state.filter_active);
        assert_eq!(app.process_state.filter, "rus"); // Filter stays
    }

    #[test]
    fn test_filter_and_sort_processes() {
        let app = App::new(ThemeName::Cyberpunk, 1000);
        let procs = app.filter_and_sort_processes();
        // Should return sorted processes (may be empty in test environment)
        let _ = procs;
    }
}
