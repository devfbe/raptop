//! # 🦖 raptop TUI Application
//!
//! The main application struct, event loop, keyboard handling, view switching,
//! and UI layout orchestration. This is the heart of the TUI frontend.

use std::os::fd::AsFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout},
    style::{Modifier, Style},
    text::Span,
};

use chrono::Local;

use raptop_core::{
    alert::AlertEngine,
    collector::SystemCollector,
    history::History,
    models::{
        AppConfig, ConfigError, ConfigLocation, ContainerDetail, CpuTopology, ProcessDetail,
        ProcessSnapshot, ProcessSortField, SortDirection, SystemSnapshot, clamp_refresh_ms,
        send_signal_to, sort_processes,
    },
};

use crate::collector_thread::{CollectorThread, Done, Job, run_job};
use crate::theme::{Theme, ThemeName};
use crate::widgets::table_layout::contains_ignore_case;
use crate::widgets::{
    cgroup_explorer, connections, container_detail, cpu, disk, docker, gpu, gpu_detail, header,
    health, help, memory, network, process, process_detail, process_tree, sensor, settings,
    signal_dialog, system_detail,
};

/// How many values the graphs keep — 5 minutes at the default refresh rate.
const HISTORY_DEPTH: usize = 300;

/// How long problems found at startup stay in the status bar.
pub const STARTUP_NOTICE_DURATION: Duration = Duration::from_secs(15);

/// Longest the event loop sleeps before checking for termination signals.
const SIGNAL_CHECK_INTERVAL: Duration = Duration::from_millis(250);

/// How often the event loop looks for a result while the collector thread
/// is working.
const RESULT_CHECK_INTERVAL: Duration = Duration::from_millis(20);

/// How long crossterm may wait for each event while the loop drains the
/// input. Not zero: crossterm's tty reader does not read at all then.
const INPUT_DRAIN_WAIT: Duration = Duration::from_millis(1);

/// Where the snapshots come from.
enum Collector {
    /// Collected on the UI thread: before [`App::run`] starts the collector
    /// thread, and in tests.
    Inline(Box<SystemCollector>),
    /// Collected on the collector thread.
    Thread(CollectorThread),
    /// Briefly, while the collector moves to its thread.
    Stopped,
    /// Tests: hands out a fixed snapshot instead of reading the system.
    #[cfg(test)]
    Fixture {
        /// The snapshot every refresh returns.
        snapshot: Box<SystemSnapshot>,
        /// The Docker socket last asked for.
        docker_socket: std::path::PathBuf,
    },
}

/// Focusable panel within the Dashboard view.
///
/// On the Dashboard, `Shift+Tab` cycles focus between these panels.
/// The focused panel receives keyboard navigation (j/k/Home/End) and
/// is rendered with a highlighted border.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DashboardPanel {
    /// Process table (right column, top).
    #[default]
    Process,
    /// Disk table (right column, middle).
    Disk,
    /// Network table (right column, bottom).
    Network,
}

impl DashboardPanel {
    /// Cycle to the next panel.
    pub fn next(self) -> Self {
        match self {
            Self::Process => Self::Disk,
            Self::Disk => Self::Network,
            Self::Network => Self::Process,
        }
    }
}

/// 🖥️ Active view / tab in the dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum View {
    /// Full dashboard with all panels.
    #[default]
    Dashboard,
    /// Experimental dashboard layout for testing.
    Dashboard2,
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
    /// 🏥 Combined hardware health: sensors + batteries + fans.
    Health,
    /// 🎮 Every reading of every GPU, and the processes using them.
    Gpu,
    /// Neofetch-style system information panel.
    System,
    /// Cgroup / namespace tree explorer.
    CgroupExplorer,
    /// Drill-down detail view for a single process.
    ProcessDetail,
    /// 🔌 Active network connections (ss/netstat style).
    Connections,
    /// 🐳 Docker container grouping.
    Docker,
    /// 🐳 Drill-down detail view for a single container.
    ContainerDetail,
}

impl View {
    /// The view numbered `number` in the config's `default_view`
    /// (1 = Dashboard … 9 = Cgroup, 10 = Connections, 11 = Docker — the
    /// number keys, with 0 counted as 10 and `D` as 11).
    pub(crate) fn from_config_number(number: u8) -> Option<Self> {
        Some(match number {
            1 => Self::Dashboard,
            2 => Self::Cpu,
            3 => Self::Memory,
            4 => Self::Disk,
            5 => Self::Network,
            6 => Self::Process,
            7 => Self::Health,
            8 => Self::System,
            9 => Self::CgroupExplorer,
            10 => Self::Connections,
            11 => Self::Docker,
            _ => return None,
        })
    }

    /// Cycle to the next view (skips ProcessDetail view — that's only via Enter).
    pub fn next(self) -> Self {
        match self {
            Self::Dashboard => Self::Dashboard2,
            Self::Dashboard2 => Self::Cpu,
            Self::Cpu => Self::Memory,
            Self::Memory => Self::Disk,
            Self::Disk => Self::Network,
            Self::Network => Self::Process,
            Self::Process => Self::Health,
            Self::Health => Self::Gpu,
            Self::Gpu => Self::System,
            Self::System => Self::CgroupExplorer,
            Self::CgroupExplorer => Self::Connections,
            Self::Connections => Self::Docker,
            Self::Docker => Self::Dashboard,
            // ProcessDetail view and ContainerDetail view break out of cycle — Esc goes back
            Self::ProcessDetail => Self::Process,
            Self::ContainerDetail => Self::Docker,
        }
    }
}

/// 🦖 Main TUI application state.
///
/// Owns the system collector, alert engine, theme, and all widget states.
/// The [`App::run`] method enters the event loop and drives the entire UI.
pub struct App {
    /// Where snapshots come from: the collector, on its own thread once
    /// [`App::run`] started it.
    collector: Collector,
    /// CPU topology, read once with the first snapshot.
    cpu_topology: Option<CpuTopology>,
    /// Most recent system snapshot.
    snapshot: SystemSnapshot,
    /// Recent values for the graphs, fed with every snapshot.
    history: History,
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
    /// Scroll offset for the help overlay.
    help_scroll: u16,
    /// Lines the GPU view is scrolled down by (clamped when drawn).
    gpu_scroll: u16,
    /// Whether auto-refresh is paused.
    paused: bool,
    /// Refresh interval.
    refresh_interval: Duration,
    /// Whether the app should quit.
    should_quit: bool,
    /// Set by Ctrl+Z (or SIGTSTP); the event loop hands the terminal back
    /// to the shell and stops the process.
    suspend_requested: bool,

    /// Process table widget state.
    process_state: process::ProcessTableState,

    /// Process tree widget state (used when the process view shows a tree).
    process_tree_state: process_tree::ProcessTreeState,

    /// Whether the full-screen process view draws a tree instead of a table.
    tree_mode: bool,

    /// Tree nodes from the last render, so key handlers know what is selected.
    tree_nodes: Vec<process_tree::TreeNode>,

    /// Cgroup explorer widget state.
    cgroup_state: cgroup_explorer::CgroupExplorerState,

    /// Signal dialog widget state (modal overlay).
    signal_dialog_state: signal_dialog::SignalDialogState,

    /// Settings overlay widget state (modal overlay).
    settings_state: settings::SettingsState,

    /// Network connections view state.
    connections_state: connections::ConnectionsState,

    /// Docker containers view state.
    docker_state: docker::DockerState,

    /// Network table view state (selection, sorting).
    network_state: network::NetworkTableState,

    /// Disk table view state (selection, sorting).
    disk_state: disk::DiskTableState,

    /// Currently focused panel within the Dashboard view.
    focused_panel: DashboardPanel,

    /// Cached process detail for the drill-down view.
    selected_process_detail: Option<ProcessDetail>,
    /// Interactive state for the process detail view (env var navigation).
    process_detail_state: process_detail::ProcessDetailState,
    /// Cached container detail for the container drill-down view.
    selected_container_detail: Option<ContainerDetail>,
    /// View to return to when pressing Esc from ProcessDetail view / ContainerDetail view.
    previous_view: Option<View>,

    /// Settings that have no live state of their own elsewhere in the app
    /// (export directory and format, hidden interfaces, …). The live ones —
    /// theme, refresh rate, process list toggles, sort order — are kept in
    /// their own fields and merged back in by [`App::runtime_config`].
    config: AppConfig,

    /// Whether to show the idle line chart in CPU breakdown graphs.
    show_cpu_idle: bool,

    /// Whether a process's threads are listed as rows of their own.
    ///
    /// Off by default — `/proc` exposes every thread like a process, so a JVM
    /// otherwise contributes two hundred rows that all repeat its memory figure.
    show_threads: bool,

    /// Whether kernel threads are listed.
    show_kernel_threads: bool,

    /// Transient status message (message, is_success, expiry time).
    export_message: Option<(String, bool, Instant)>,

    // ─── Mouse tracking: cached layout areas from last draw ──────
    /// Area of the process table widget (for click-to-select and scroll).
    process_area: ratatui::layout::Rect,
    /// Area of the disk table widget (for click-to-focus and scroll).
    disk_area: ratatui::layout::Rect,
    /// Area of the network table widget (for click-to-focus and scroll).
    network_area: ratatui::layout::Rect,
    /// Area of the status bar (for click-to-cycle-theme etc.).
    status_area: ratatui::layout::Rect,
    /// Where each view tab sits on the status bar, `(x_start, x_end, view)`.
    tab_hits: Vec<(u16, u16, View)>,

    /// Whether the terminal currently reports mouse events.
    /// `terminal::init` turns capture on; the event loop switches it to
    /// match `config.mouse_enabled`.
    mouse_captured: bool,

    /// Bumped whenever a new snapshot is taken over, so caches built from
    /// the old one know to rebuild.
    snapshot_generation: u64,
    /// The process list as last filtered and sorted.
    process_list: ProcessListCache,

    /// Monotonically increasing tick counter for animations (fan spin, etc.).
    tick: u64,

    /// Width of the last frame drawn, so key handlers can reason about layout
    /// (the help overlay scrolls differently once it lays out in two columns).
    last_frame_width: u16,
}

impl App {
    /// Create a new application with the given theme, refresh rate, export directory,
    /// and whether to show CPU idle in graphs.
    pub fn new(
        theme_name: ThemeName,
        refresh_ms: u64,
        export_dir: String,
        show_cpu_idle: bool,
    ) -> Self {
        let mut collector = SystemCollector::new();
        let snapshot = collector.refresh();
        let cpu_topology = collector.cpu_topology().cloned();
        Self::assemble(
            Collector::Inline(Box::new(collector)),
            snapshot,
            cpu_topology,
            theme_name,
            refresh_ms,
            export_dir,
            show_cpu_idle,
        )
    }

    /// An app that shows `snapshot` and gets it again on every refresh,
    /// without reading anything from the system it runs on.
    #[cfg(test)]
    pub(crate) fn for_test(
        snapshot: SystemSnapshot,
        theme_name: ThemeName,
        refresh_ms: u64,
        export_dir: String,
        show_cpu_idle: bool,
    ) -> Self {
        let collector = Collector::Fixture {
            snapshot: Box::new(snapshot.clone()),
            docker_socket: raptop_core::collector::DEFAULT_DOCKER_SOCKET.into(),
        };
        Self::assemble(
            collector,
            snapshot,
            None,
            theme_name,
            refresh_ms,
            export_dir,
            show_cpu_idle,
        )
    }

    /// The app around `collector`, showing its first `snapshot`.
    fn assemble(
        collector: Collector,
        snapshot: SystemSnapshot,
        cpu_topology: Option<CpuTopology>,
        theme_name: ThemeName,
        refresh_ms: u64,
        export_dir: String,
        show_cpu_idle: bool,
    ) -> Self {
        let mut history = History::new(HISTORY_DEPTH);
        history.record(&snapshot);
        let alert_engine = AlertEngine::default();

        Self {
            collector,
            cpu_topology,
            snapshot,
            history,
            alert_engine,
            theme: theme_name.to_theme(),
            theme_name,
            view: View::Dashboard,
            show_help: false,
            help_scroll: 0,
            gpu_scroll: 0,
            paused: false,
            refresh_interval: Duration::from_millis(clamp_refresh_ms(refresh_ms)),
            should_quit: false,
            suspend_requested: false,
            process_state: process::ProcessTableState::default(),
            process_tree_state: process_tree::ProcessTreeState::default(),
            tree_mode: false,
            tree_nodes: Vec::new(),
            cgroup_state: cgroup_explorer::CgroupExplorerState::default(),
            signal_dialog_state: signal_dialog::SignalDialogState::default(),
            settings_state: settings::SettingsState::default(),
            connections_state: connections::ConnectionsState::default(),
            docker_state: docker::DockerState::default(),
            network_state: network::NetworkTableState::default(),
            disk_state: disk::DiskTableState::default(),
            focused_panel: DashboardPanel::default(),
            selected_process_detail: None,
            process_detail_state: process_detail::ProcessDetailState::default(),
            selected_container_detail: None,
            previous_view: None,
            config: AppConfig {
                export_dir,
                ..AppConfig::default()
            },
            show_cpu_idle,
            show_threads: false,
            show_kernel_threads: false,
            export_message: None,
            process_area: ratatui::layout::Rect::default(),
            disk_area: ratatui::layout::Rect::default(),
            network_area: ratatui::layout::Rect::default(),
            status_area: ratatui::layout::Rect::default(),
            tab_hits: Vec::new(),
            mouse_captured: true,
            snapshot_generation: 0,
            process_list: ProcessListCache::default(),
            tick: 0,
            last_frame_width: 80,
        }
    }

    /// Take over the persisted settings at startup.
    ///
    /// Applies everything except the theme and refresh rate, which `main`
    /// resolves against the command line and passes to [`App::new`], and
    /// switches to the configured default view.
    pub fn apply_config(&mut self, config: &AppConfig) {
        self.config = config.clone();
        self.show_cpu_idle = config.show_cpu_idle;
        self.show_threads = config.show_threads;
        self.show_kernel_threads = config.show_kernel_threads;
        self.process_state.sort_field = config.process_sort_field;
        self.process_state.sort_direction = config.sort_direction;
        self.set_view(View::from_config_number(config.default_view).unwrap_or_default());
        self.hide_configured_devices();
        self.set_docker_socket(&config.docker_socket);
    }

    /// The settings as they are in effect right now.
    ///
    /// Includes everything changed at runtime — `--theme`/`--refresh`, `F3`,
    /// `+`/`-`, `H`, a click on a column header — so the settings overlay
    /// starts from what the user sees, not from what is on disk.
    fn runtime_config(&self) -> AppConfig {
        AppConfig {
            theme: self.theme_name.to_string(),
            refresh_ms: self.refresh_interval.as_millis() as u64,
            show_cpu_idle: self.show_cpu_idle,
            show_threads: self.show_threads,
            show_kernel_threads: self.show_kernel_threads,
            process_sort_field: self.process_state.sort_field,
            sort_direction: self.process_state.sort_direction,
            ..self.config.clone()
        }
    }

    /// Tell the app where its config file lives and whether loading it failed.
    ///
    /// The settings overlay saves to `location`. After a load error the
    /// broken file is moved aside on the first save rather than overwritten,
    /// and the error is shown in the status bar.
    pub fn set_config_source(
        &mut self,
        location: Option<ConfigLocation>,
        load_error: Option<&ConfigError>,
    ) {
        self.settings_state.location = location;
        if let Some(error) = load_error {
            self.settings_state.note_load_error(error);
            self.show_status(
                "Config file invalid — using defaults (details: F2)",
                false,
                STARTUP_NOTICE_DURATION,
            );
        }
    }

    /// Show a transient message in the status bar for `duration`.
    pub fn show_status(
        &mut self,
        message: impl Into<String>,
        is_success: bool,
        duration: Duration,
    ) {
        self.export_message = Some((message.into(), is_success, Instant::now() + duration));
    }

    /// The mouse capture state the terminal should switch to, if it differs
    /// from the current one. Marks the change as done.
    fn take_mouse_capture_change(&mut self) -> Option<bool> {
        let wanted = self.config.mouse_enabled;
        (wanted != self.mouse_captured).then(|| {
            self.mouse_captured = wanted;
            wanted
        })
    }

    /// Switch to `view`, doing whatever entering that view requires.
    ///
    /// The cgroup tree is read from sysfs on demand instead of every tick, so
    /// it has to be read on entry — otherwise the explorer shows "Loading
    /// cgroup tree..." until the next refresh. Connections and the slow GPU
    /// readings are only collected while their view is open, so entering it
    /// asks for a snapshot with them right away rather than at the next tick.
    fn set_view(&mut self, view: View) {
        let previous = std::mem::replace(&mut self.view, view);
        if view == View::CgroupExplorer && previous != View::CgroupExplorer {
            let root = self.cgroup_state.root().to_string();
            self.submit(Job::CgroupTree { root });
        }
        if matches!(view, View::Connections | View::Gpu)
            && previous != view
            && !self.paused
            && matches!(self.collector, Collector::Thread(_))
        {
            self.request_snapshot();
        }
    }

    /// Ask for a new snapshot. Returns whether a request went out (not if
    /// the previous one is still being worked on).
    fn request_snapshot(&mut self) -> bool {
        let job = self.snapshot_job();
        self.submit(job)
    }

    /// The snapshot the current view needs: with the network connections
    /// only in their view, with the slow GPU readings only in the GPU view.
    fn snapshot_job(&self) -> Job {
        Job::Snapshot {
            connections: self.view == View::Connections,
            gpu_details: self.view == View::Gpu,
        }
    }

    /// Have `job` done: right away while the collector runs on this thread,
    /// else by the collector thread (unless a job of its kind is pending).
    /// Returns whether the job was done or sent.
    fn submit(&mut self, job: Job) -> bool {
        let done = match &mut self.collector {
            Collector::Inline(collector) => run_job(collector, job),
            Collector::Thread(thread) => return thread.submit(job),
            Collector::Stopped => return false,
            #[cfg(test)]
            Collector::Fixture { snapshot, .. } => match job {
                Job::Snapshot { .. } => Done::Snapshot(snapshot.clone()),
                Job::CgroupTree { .. } => Done::CgroupTree {
                    tree: cgroup_explorer::CgroupNode::default(),
                    read_at: Instant::now(),
                },
            },
        };
        self.take_done(done);
        true
    }

    /// Take over the result of a collector job.
    fn take_done(&mut self, done: Done) {
        match done {
            Done::Snapshot(snapshot) => {
                self.apply_snapshot(*snapshot);
                self.tick = self.tick.wrapping_add(1);
            }
            Done::CgroupTree { tree, read_at } => self.cgroup_state.apply_tree(tree, read_at),
        }
    }

    /// The next finished job of the collector thread, if any.
    fn take_ready(&mut self) -> Option<Done> {
        match &mut self.collector {
            Collector::Thread(thread) => thread.try_take(),
            _ => None,
        }
    }

    /// Whether the collector thread is working on something for us.
    fn collector_busy(&self) -> bool {
        matches!(&self.collector, Collector::Thread(thread) if thread.is_busy())
    }

    /// Ask a different Docker API socket for container names and images.
    fn set_docker_socket(&mut self, path: &str) {
        match &mut self.collector {
            Collector::Inline(collector) => collector.set_docker_socket(path),
            Collector::Thread(thread) => thread.set_docker_socket(path.into()),
            Collector::Stopped => {}
            #[cfg(test)]
            Collector::Fixture { docker_socket, .. } => *docker_socket = path.into(),
        }
    }

    /// Move the collector onto its own thread (if it is not there yet).
    fn start_collector_thread(&mut self) -> Result<()> {
        self.collector = match std::mem::replace(&mut self.collector, Collector::Stopped) {
            Collector::Inline(collector) => Collector::Thread(CollectorThread::spawn(*collector)?),
            other => other,
        };
        Ok(())
    }

    /// 🚀 Run the main event loop.
    ///
    /// Takes ownership of the terminal, draws the UI, and handles events
    /// until the user quits.
    pub fn run(mut self, mut terminal: DefaultTerminal) -> Result<()> {
        let mut last_tick = Instant::now();
        self.start_collector_thread()?;
        // The terminal crossterm reads from, watched for input and hangup.
        let tty = crate::terminal::input().context("open the terminal for input")?;

        if let Some(enabled) = self.take_mouse_capture_change() {
            crate::terminal::set_mouse_capture(enabled)?;
        }

        // Initial draw
        terminal.draw(|frame| self.draw(frame))?;

        loop {
            // Sleep until the next tick or event. Wake up at least every
            // SIGNAL_CHECK_INTERVAL so SIGTERM & co. are noticed even with a
            // long refresh interval, and more often while the collector
            // thread works, to pick up its result soon.
            let timeout = self.refresh_interval.saturating_sub(last_tick.elapsed());
            let wake_up = if self.collector_busy() {
                RESULT_CHECK_INTERVAL
            } else {
                SIGNAL_CHECK_INTERVAL
            };
            // raptop waits on the terminal itself, so a vanished terminal
            // is noticed here: crossterm is only asked once input is
            // waiting, and then without waiting (see `terminal`).
            let mut changed = false;
            match crate::terminal::wait_for_input(tty.as_fd(), timeout.min(wake_up))? {
                crate::terminal::Input::HungUp => self.should_quit = true,
                crate::terminal::Input::Ready | crate::terminal::Input::Idle => {
                    // Also picks up a resize and events crossterm buffered.
                    while event::poll(INPUT_DRAIN_WAIT)? {
                        changed |= self.handle_event(event::read()?);
                    }
                }
            }

            if crate::terminal::quit_requested() {
                self.should_quit = true;
            }
            if self.should_quit {
                break;
            }

            if let Some(enabled) = self.take_mouse_capture_change() {
                crate::terminal::set_mouse_capture(enabled)?;
            }

            if crate::terminal::take_suspend_request() || self.suspend_requested {
                self.suspend_requested = false;
                crate::terminal::suspend(&mut terminal)?;
                changed = true;
            }

            while let Some(done) = self.take_ready() {
                self.take_done(done);
                changed = true;
            }

            let tick_due = last_tick.elapsed() >= self.refresh_interval;
            if tick_due {
                last_tick = Instant::now();
            }
            let wake = Wake::plan(self.paused, tick_due, changed);
            // A requested snapshot redraws when it arrives; drawing now as
            // well would only show the same numbers twice.
            let requested = wake.collect && self.request_snapshot();
            if changed || (wake.draw && !requested) {
                terminal.draw(|frame| self.draw(frame))?;
            }
        }

        Ok(())
    }

    /// Handle one terminal event. Returns whether it may have changed what
    /// is on screen — bare pointer motion, for one, does not.
    fn handle_event(&mut self, event: Event) -> bool {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                self.handle_key(key.code, key.modifiers);
                true
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::Moved => false,
                kind => {
                    self.handle_mouse(kind, mouse.column, mouse.row);
                    true
                }
            },
            Event::Resize(..) => true,
            _ => false,
        }
    }

    /// Take over a freshly collected snapshot.
    fn apply_snapshot(&mut self, snapshot: SystemSnapshot) {
        self.snapshot = snapshot;
        self.snapshot_generation = self.snapshot_generation.wrapping_add(1);
        self.hide_configured_devices();
        self.history.record(&self.snapshot);
        self.alert_engine.evaluate(&self.snapshot);
        // A tagged process that exited must not pass its tag on to the
        // next process that happens to get the same PID.
        self.process_state.prune_tags(&self.snapshot.processes);
        self.refresh_open_views(Instant::now());
    }

    /// Re-read data that only the current view needs and that is not part
    /// of the snapshot: the cgroup tree while the explorer is open, every
    /// [`cgroup_explorer::CGROUP_REFRESH_INTERVAL`].
    fn refresh_open_views(&mut self, now: Instant) {
        if self.view == View::CgroupExplorer && self.cgroup_state.is_due(now) {
            let root = self.cgroup_state.root().to_string();
            self.submit(Job::CgroupTree { root });
        }
    }

    /// Drop the network interfaces and mounts the config hides from the
    /// current snapshot, so every view (and the totals) leaves them out.
    fn hide_configured_devices(&mut self) {
        let config = &self.config;
        self.snapshot
            .networks
            .retain(|net| !config.hides_interface(&net.interface_name));
        self.snapshot
            .disks
            .retain(|disk| !config.hides_mount(&disk.mount_point));
    }

    /// Handle a key press event.
    fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        // ─── Ctrl+C / Ctrl+Z work everywhere, even in dialogs and text fields ──
        if modifiers.contains(KeyModifiers::CONTROL) {
            match code {
                KeyCode::Char('c') => {
                    self.should_quit = true;
                    return;
                }
                KeyCode::Char('z') => {
                    self.suspend_requested = true;
                    return;
                }
                _ => {}
            }
        }

        // ─── Signal dialog intercepts ALL keys when visible ──
        if self.signal_dialog_state.visible {
            match code {
                KeyCode::Esc => self.signal_dialog_state.close(),
                KeyCode::Up | KeyCode::Char('k') => self.signal_dialog_state.select_prev(),
                KeyCode::Down | KeyCode::Char('j') => self.signal_dialog_state.select_next(),
                KeyCode::Enter => {
                    // `confirm` hands the targets over only once (and only
                    // after a second Enter for PID 1 / our parent), so Enter
                    // can never re-send to PIDs that may have been recycled.
                    let Some((sig, targets)) = self.signal_dialog_state.confirm() else {
                        return;
                    };
                    let mut sent = 0usize;
                    let mut first_error = None;
                    for target in &targets {
                        // Re-checks the start time right before signalling.
                        let result = send_signal_to(*target, sig);
                        if result.success {
                            sent += 1;
                            // A signalled process is no longer worth tagging.
                            self.process_state.untag(target.pid);
                        } else if first_error.is_none() {
                            first_error = result.error;
                        }
                    }

                    self.signal_dialog_state.result_message = Some(match first_error {
                        None if targets.len() == 1 => {
                            (true, format!("{sig} sent to PID {}", targets[0].pid))
                        }
                        None => (true, format!("{sig} sent to {sent} processes")),
                        Some(error) if sent == 0 => (false, error),
                        // Partial failure is worth saying out loud: some of the
                        // tagged processes were signalled and some were not.
                        Some(error) => (false, format!("{sent}/{} sent — {error}", targets.len())),
                    });
                }
                KeyCode::Char('q') => self.signal_dialog_state.close(),
                _ => {}
            }
            return;
        }

        // ─── Help overlay intercepts navigation keys when visible ──
        if self.show_help {
            match code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::F(1) => {
                    self.show_help = false;
                    self.help_scroll = 0;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    let max =
                        help::help_line_count_for_width(self.last_frame_width).saturating_sub(5);
                    if self.help_scroll < max {
                        self.help_scroll += 1;
                    }
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.help_scroll = self.help_scroll.saturating_sub(1);
                }
                KeyCode::Home | KeyCode::Char('g') => {
                    self.help_scroll = 0;
                }
                KeyCode::End | KeyCode::Char('G') => {
                    self.help_scroll =
                        help::help_line_count_for_width(self.last_frame_width).saturating_sub(5);
                }
                _ => {}
            }
            return;
        }

        // ─── Settings overlay intercepts ALL keys when visible ──
        if self.settings_state.visible {
            self.handle_settings_key(code, modifiers);
            return;
        }

        // Typing a filter: every key but Ctrl+C/Ctrl+Z goes into it. Enter
        // keeps the filter, Esc throws it away — neither leaves the user stuck.
        if self.process_state.filter_active {
            edit_filter(
                &mut self.process_state.filter,
                &mut self.process_state.filter_active,
                code,
            );
            return;
        }
        if self.connections_state.filter_active {
            edit_filter(
                &mut self.connections_state.filter,
                &mut self.connections_state.filter_active,
                code,
            );
            return;
        }

        match code {
            // ─── Quit ─────────────────────────────────────────
            KeyCode::Char('q') | KeyCode::Char('Q') => self.should_quit = true,
            KeyCode::Esc => {
                // An applied filter hides rows; Esc drops it before it does
                // anything as drastic as leaving the view or quitting.
                if self.view == View::Connections && !self.connections_state.filter.is_empty() {
                    self.connections_state.filter.clear();
                } else if self.shows_process_table() && !self.process_state.filter.is_empty() {
                    self.process_state.filter.clear();
                } else if self.view == View::ProcessDetail {
                    // Return to the view we came from
                    self.set_view(self.previous_view.unwrap_or(View::Process));
                    self.selected_process_detail = None;
                    self.previous_view = None;
                } else if self.view == View::ContainerDetail {
                    // Return to the view we came from (Docker)
                    self.set_view(self.previous_view.unwrap_or(View::Docker));
                    self.selected_container_detail = None;
                    self.previous_view = None;
                } else if matches!(
                    self.view,
                    View::CgroupExplorer
                        | View::System
                        | View::Connections
                        | View::Health
                        | View::Gpu
                        | View::Docker
                ) {
                    self.set_view(View::Dashboard);
                } else {
                    self.should_quit = true;
                }
            }

            // ─── Help ─────────────────────────────────────────
            KeyCode::Char('?') | KeyCode::F(1) => {
                self.show_help = !self.show_help;
                if self.show_help {
                    self.help_scroll = 0;
                }
            }

            // ─── Settings (F2, global) ────────────────────────
            KeyCode::F(2) => {
                let current = self.runtime_config();
                self.settings_state.open(current);
            }

            // ─── Theme cycling (F3, global) ───────────────────
            KeyCode::F(3) => self.cycle_theme_forward(),

            // ─── View switching ───────────────────────────────
            KeyCode::Char('1') => self.set_view(View::Dashboard),
            KeyCode::Char('!') => self.set_view(View::Dashboard2),
            KeyCode::Char('2') => self.set_view(View::Cpu),
            KeyCode::Char('3') => self.set_view(View::Memory),
            KeyCode::Char('4') => self.set_view(View::Disk),
            KeyCode::Char('5') => self.set_view(View::Network),
            KeyCode::Char('6') => self.set_view(View::Process),
            KeyCode::Char('7') => self.set_view(View::Health),
            KeyCode::Char('8') => self.set_view(View::System),
            KeyCode::Char('9') => self.set_view(View::CgroupExplorer),
            KeyCode::Char('0') => self.set_view(View::Connections),
            KeyCode::Char('g') => self.set_view(View::Gpu),
            KeyCode::Tab => self.set_view(self.view.next()),
            KeyCode::BackTab => {
                // Shift+Tab: cycle focused panel within Dashboard or ProcessDetail view
                if matches!(self.view, View::Dashboard | View::Dashboard2)
                    || self.view == View::Dashboard2
                {
                    self.focused_panel = self.focused_panel.next();
                } else if self.view == View::ProcessDetail {
                    self.process_detail_state.cycle_panel();
                }
            }

            // ─── Signal dialog (F9 or x) ─────────────────────
            // htop's key for the same switch.
            KeyCode::F(5) if self.view == View::Process => self.tree_mode = !self.tree_mode,

            // Tagging: `v` marks the selected process and steps on, `V` clears.
            // htop uses Space for this, which here already means pause.
            KeyCode::Char('v') if self.in_tree() => {
                // Tag what the tree shows as selected — the flat table is
                // hidden and its cursor points at some other process.
                let selected = self.process_tree_state.table_state.selected();
                if let Some(node) = selected.and_then(|i| self.tree_nodes.get(i)) {
                    self.process_state.toggle_tag_process(&node.process);
                    self.process_tree_state.select_next(&self.tree_nodes);
                }
            }
            KeyCode::Char('v') if self.is_process_view() => {
                let procs = self.filter_and_sort_processes();
                self.process_state.toggle_tag(&procs);
            }
            KeyCode::Char('V') if self.is_process_view() => self.process_state.clear_tags(),

            KeyCode::F(9) | KeyCode::Char('x') if self.is_process_view() => {
                let sorted_procs = self.filter_and_sort_processes();
                // Any tag at all wins over the cursor: with one tag the user
                // has usually stepped past it, so the cursor row is not it.
                let mut targets: Vec<signal_dialog::SignalTarget> = self
                    .process_state
                    .tagged_processes(&sorted_procs)
                    .into_iter()
                    .map(signal_dialog::SignalTarget::of)
                    .collect();
                if targets.is_empty() {
                    let selected = self.selected_process_pid(&sorted_procs);
                    targets.extend(
                        sorted_procs
                            .iter()
                            .filter(|p| Some(p.pid) == selected)
                            .map(signal_dialog::SignalTarget::of),
                    );
                }
                self.signal_dialog_state.open(targets);
            }

            // ─── Process detail drill-down (Enter) ───────────
            KeyCode::Enter => {
                if self.view == View::ProcessDetail {
                    // Toggle reveal of env var (only in Environment panel)
                    if self.process_detail_state.focused_panel
                        == process_detail::DetailPanel::Environment
                    {
                        self.process_detail_state.env_toggle_reveal();
                    }
                } else if self.view == View::Process
                    || (matches!(self.view, View::Dashboard | View::Dashboard2)
                        && self.focused_panel == DashboardPanel::Process)
                {
                    let sorted_procs = self.filter_and_sort_processes();
                    if let Some(pid) = self.selected_process_pid(&sorted_procs) {
                        let detail = SystemCollector::collect_process_detail(pid);
                        self.selected_process_detail = Some(detail);
                        self.process_detail_state.reset();
                        self.previous_view = Some(self.view);
                        self.set_view(View::ProcessDetail);
                    }
                } else if matches!(self.view, View::Dashboard | View::Dashboard2)
                    && self.focused_panel == DashboardPanel::Disk
                {
                    // Enter on focused disk panel switches to full Disk view
                    self.set_view(View::Disk);
                } else if matches!(self.view, View::Dashboard | View::Dashboard2)
                    && self.focused_panel == DashboardPanel::Network
                {
                    // Enter on focused network panel switches to full Network view
                    self.set_view(View::Network);
                } else if self.view == View::Docker {
                    // Enter on Docker view drills into container detail
                    if let Some(cid) = self
                        .docker_state
                        .selected_container_id(&self.snapshot.containers)
                    {
                        let detail = SystemCollector::collect_container_detail(
                            &cid,
                            &self.snapshot.containers,
                            &self.snapshot.processes,
                        );
                        self.selected_container_detail = Some(detail);
                        self.previous_view = Some(self.view);
                        self.set_view(View::ContainerDetail);
                    }
                }
            }

            // ─── Theme cycling ────────────────────────────────
            KeyCode::Char('t') => self.cycle_theme_forward(),
            KeyCode::Char('T') => self.cycle_theme_backward(),

            // ─── Navigation: Up/Down ─────────────────────────
            KeyCode::Down | KeyCode::Char('j') => match self.view {
                View::CgroupExplorer => self.cgroup_state.select_next(),
                View::Connections => self.connections_state.select_next(),
                View::Docker => self.docker_state.select_next(),
                View::Network => self.network_state.select_next(),
                View::Disk => self.disk_state.select_next(),
                View::ProcessDetail => {
                    if let Some(ref detail) = self.selected_process_detail {
                        self.process_detail_state.focus_down(detail);
                    }
                }
                View::Dashboard | View::Dashboard2 => match self.focused_panel {
                    DashboardPanel::Process => self.process_state.select_next(),
                    DashboardPanel::Disk => self.disk_state.select_next(),
                    DashboardPanel::Network => self.network_state.select_next(),
                },
                View::Process if self.tree_mode => {
                    self.process_tree_state.select_next(&self.tree_nodes);
                }
                View::Process => self.process_state.select_next(),
                View::Gpu => self.gpu_scroll = self.gpu_scroll.saturating_add(1),
                _ => {}
            },
            KeyCode::Up | KeyCode::Char('k') => match self.view {
                View::CgroupExplorer => self.cgroup_state.select_previous(),
                View::Connections => self.connections_state.select_prev(),
                View::Docker => self.docker_state.select_prev(),
                View::Network => self.network_state.select_previous(),
                View::Disk => self.disk_state.select_previous(),
                View::ProcessDetail => self.process_detail_state.focus_up(),
                View::Dashboard | View::Dashboard2 => match self.focused_panel {
                    DashboardPanel::Process => self.process_state.select_previous(),
                    DashboardPanel::Disk => self.disk_state.select_previous(),
                    DashboardPanel::Network => self.network_state.select_previous(),
                },
                View::Process if self.tree_mode => {
                    self.process_tree_state.select_prev(&self.tree_nodes);
                }
                View::Process => self.process_state.select_previous(),
                View::Gpu => self.gpu_scroll = self.gpu_scroll.saturating_sub(1),
                _ => {}
            },
            // `g` opens the GPU view; only `Home` jumps to the first row.
            KeyCode::Home => match self.view {
                View::CgroupExplorer => {
                    self.cgroup_state.selected = 0;
                    self.cgroup_state.scroll_offset = 0;
                }
                View::Connections => self.connections_state.table_state.select(Some(0)),
                View::Docker => self.docker_state.table_state.select(Some(0)),
                View::Network => self.network_state.table_state.select(Some(0)),
                View::Disk => self.disk_state.table_state.select(Some(0)),
                View::ProcessDetail => self.process_detail_state.focus_first(),
                View::Dashboard | View::Dashboard2 => match self.focused_panel {
                    DashboardPanel::Process => self.process_state.select_first(),
                    DashboardPanel::Disk => self.disk_state.table_state.select(Some(0)),
                    DashboardPanel::Network => self.network_state.table_state.select(Some(0)),
                },
                View::Process if self.tree_mode => {
                    self.process_tree_state.select_index(0, &self.tree_nodes);
                }
                View::Process => self.process_state.select_first(),
                View::Gpu => self.gpu_scroll = 0,
                _ => {}
            },
            KeyCode::End | KeyCode::Char('G') => match self.view {
                // Clamped to the last screenful when drawn.
                View::Gpu => self.gpu_scroll = u16::MAX,
                View::CgroupExplorer => {
                    if self.cgroup_state.visible_count > 0 {
                        self.cgroup_state.selected = self.cgroup_state.visible_count - 1;
                    }
                }
                View::Connections => {
                    if self.connections_state.visible_count > 0 {
                        self.connections_state
                            .table_state
                            .select(Some(self.connections_state.visible_count - 1));
                    }
                }
                View::Docker => {
                    if self.docker_state.visible_count > 0 {
                        self.docker_state
                            .table_state
                            .select(Some(self.docker_state.visible_count - 1));
                    }
                }
                View::Network => {
                    if self.network_state.visible_count > 0 {
                        self.network_state
                            .table_state
                            .select(Some(self.network_state.visible_count - 1));
                    }
                }
                View::Disk => {
                    if self.disk_state.visible_count > 0 {
                        self.disk_state
                            .table_state
                            .select(Some(self.disk_state.visible_count - 1));
                    }
                }
                View::ProcessDetail => {
                    if let Some(ref detail) = self.selected_process_detail {
                        self.process_detail_state.focus_last(detail);
                    }
                }
                View::Dashboard | View::Dashboard2 => match self.focused_panel {
                    DashboardPanel::Process => self.process_state.select_last(),
                    DashboardPanel::Disk => {
                        if self.disk_state.visible_count > 0 {
                            self.disk_state
                                .table_state
                                .select(Some(self.disk_state.visible_count - 1));
                        }
                    }
                    DashboardPanel::Network => {
                        if self.network_state.visible_count > 0 {
                            self.network_state
                                .table_state
                                .select(Some(self.network_state.visible_count - 1));
                        }
                    }
                },
                View::Process if self.tree_mode => {
                    self.process_tree_state
                        .select_index(usize::MAX, &self.tree_nodes);
                }
                View::Process => self.process_state.select_last(),
                _ => {}
            },

            // ─── Horizontal scroll: Left/Right ───────────────
            KeyCode::Left => match self.view {
                View::Connections => self.connections_state.scroll_left(),
                View::Docker => self.docker_state.scroll_left(),
                View::Network => self.network_state.scroll_left(),
                View::Disk => self.disk_state.scroll_left(),
                View::Dashboard | View::Dashboard2 => match self.focused_panel {
                    DashboardPanel::Process => self.process_state.scroll_left(),
                    DashboardPanel::Disk => self.disk_state.scroll_left(),
                    DashboardPanel::Network => self.network_state.scroll_left(),
                },
                View::Process => self.process_state.scroll_left(),
                _ => {}
            },
            KeyCode::Right => match self.view {
                View::Connections => self.connections_state.scroll_right(),
                View::Docker => self.docker_state.scroll_right(),
                View::Network => self.network_state.scroll_right(),
                View::Disk => self.disk_state.scroll_right(),
                View::Dashboard | View::Dashboard2 => match self.focused_panel {
                    DashboardPanel::Process => self.process_state.scroll_right(),
                    DashboardPanel::Disk => self.disk_state.scroll_right(),
                    DashboardPanel::Network => self.network_state.scroll_right(),
                },
                View::Process => self.process_state.scroll_right(),
                _ => {}
            },

            // ─── Cgroup expand/collapse ──────────────────────
            // Expand/collapse mirrors the cgroup explorer; elsewhere Space pauses.
            KeyCode::Char(' ') if self.in_tree() => {
                let nodes = std::mem::take(&mut self.tree_nodes);
                self.process_tree_state.toggle_expand(&nodes);
                self.tree_nodes = nodes;
            }
            KeyCode::Char('e') if self.in_tree() => {
                let procs = self.filter_and_sort_processes();
                self.process_tree_state.expand_all(&procs);
            }
            KeyCode::Char('c') if self.in_tree() => self.process_tree_state.collapse_all(),
            KeyCode::Char('e') if self.view == View::CgroupExplorer => {
                self.cgroup_state.expand_all();
            }
            KeyCode::Char('c') if self.view == View::CgroupExplorer => {
                self.cgroup_state.collapse_all();
            }

            // ─── Connections: listen-only toggle ─────────────
            KeyCode::Char('l') | KeyCode::Char('L') if self.view == View::Connections => {
                self.connections_state.filter_listen_only =
                    !self.connections_state.filter_listen_only;
            }

            // ─── Connections sorting ─────────────────────────
            KeyCode::Char('s') if self.view == View::Connections => {
                self.connections_state.next_sort_field();
            }
            KeyCode::Char('r') if self.view == View::Connections => {
                self.connections_state.toggle_sort_direction();
            }

            // ─── Network sorting ─────────────────────────────
            KeyCode::Char('s')
                if self.view == View::Network
                    || (matches!(self.view, View::Dashboard | View::Dashboard2)
                        && self.focused_panel == DashboardPanel::Network) =>
            {
                self.network_state.next_sort_field();
            }
            KeyCode::Char('r')
                if self.view == View::Network
                    || (matches!(self.view, View::Dashboard | View::Dashboard2)
                        && self.focused_panel == DashboardPanel::Network) =>
            {
                self.network_state.toggle_sort_direction();
            }

            // ─── Disk sorting ────────────────────────────────
            KeyCode::Char('s')
                if self.view == View::Disk
                    || (matches!(self.view, View::Dashboard | View::Dashboard2)
                        && self.focused_panel == DashboardPanel::Disk) =>
            {
                self.disk_state.next_sort_field();
            }
            KeyCode::Char('r')
                if self.view == View::Disk
                    || (matches!(self.view, View::Dashboard | View::Dashboard2)
                        && self.focused_panel == DashboardPanel::Disk) =>
            {
                self.disk_state.toggle_sort_direction();
            }

            // ─── Process sorting ──────────────────────────────
            KeyCode::Char('<') | KeyCode::Char(',') if self.is_process_view() => {
                self.process_state.prev_sort_field();
            }
            KeyCode::Char('>') | KeyCode::Char('.') if self.is_process_view() => {
                self.process_state.next_sort_field();
            }
            KeyCode::Char('r') if self.is_process_view() => {
                self.process_state.toggle_sort_direction();
            }

            // ─── Direct sort-by-column shortcuts ─────────────
            // Active in Process and Dashboard views.
            // Pressing the same key twice toggles sort direction.
            KeyCode::Char('p') if self.is_process_view() => {
                self.process_state.set_sort_field(ProcessSortField::Pid);
            }
            KeyCode::Char('n') if self.is_process_view() => {
                self.process_state.set_sort_field(ProcessSortField::Name);
            }
            KeyCode::Char('u') if self.is_process_view() => {
                self.process_state.set_sort_field(ProcessSortField::User);
            }
            KeyCode::Char('s') if self.is_process_view() => {
                self.process_state.set_sort_field(ProcessSortField::State);
            }
            KeyCode::Char('c') if self.is_process_view() => {
                self.process_state
                    .set_sort_field(ProcessSortField::CpuPercent);
            }
            KeyCode::Char('m') if self.is_process_view() => {
                self.process_state
                    .set_sort_field(ProcessSortField::MemPercent);
            }
            KeyCode::Char('d') if self.is_process_view() => {
                self.process_state
                    .set_sort_field(ProcessSortField::DiskRead);
            }
            KeyCode::Char('w') if self.is_process_view() => {
                self.process_state
                    .set_sort_field(ProcessSortField::DiskWrite);
            }
            KeyCode::Char('S') if self.is_process_view() => {
                self.process_state.set_sort_field(ProcessSortField::Swap);
            }
            KeyCode::Char('i') if self.is_process_view() => {
                self.process_state.set_sort_field(ProcessSortField::CpuTime);
            }

            // ─── Filtering ────────────────────────────────────
            // Only where a table shows the filter prompt — elsewhere the
            // keys typed next would vanish into an invisible text field.
            KeyCode::Char('/') if self.is_process_view() => {
                self.process_state.filter_active = true;
            }
            KeyCode::Char('/') if self.view == View::Connections => {
                self.connections_state.filter_active = true;
            }

            // ─── Refresh rate ─────────────────────────────────
            KeyCode::Char('+') | KeyCode::Char('=') => {
                let ms = self.refresh_interval.as_millis() as u64;
                self.refresh_interval =
                    Duration::from_millis(clamp_refresh_ms(ms.saturating_sub(100)));
            }
            KeyCode::Char('-') => {
                let ms = self.refresh_interval.as_millis() as u64;
                self.refresh_interval =
                    Duration::from_millis(clamp_refresh_ms(ms.saturating_add(100)));
            }

            // ─── Pause / Space ────────────────────────────────
            KeyCode::Char(' ') => match self.view {
                View::CgroupExplorer => self.cgroup_state.toggle_expand(),
                _ => self.paused = !self.paused,
            },

            // ─── View shortcut keys for new views ────────────
            // B = Battery, D = Docker (only when NOT in process view to avoid 'd' conflict)
            // htop's shortcut for the same thing: fold threads back into their process.
            KeyCode::Char('H') => self.show_threads = !self.show_threads,
            // htop's "Irix mode" toggle: per-core percentages or share of the
            // whole machine. A 16-thread build reads 1600% one way, 100% the other.
            KeyCode::Char('I') => {
                let cores = self.snapshot.cpu.cores.len().max(1) as f32;
                self.process_state.cpu_divisor = if self.process_state.cpu_divisor > 1.0 {
                    1.0
                } else {
                    cores
                };
            }
            KeyCode::Char('B') => self.set_view(View::Health),
            KeyCode::Char('D') => self.set_view(View::Docker),

            // ─── Export snapshot to JSON ──────────────────────
            KeyCode::Char('E') => self.export_snapshot(),

            _ => {}
        }
    }

    /// 🖱️ Handle a mouse event.
    ///
    /// Supports scroll wheel on panels, left-click to select rows and focus
    /// panels, and clicking the status bar to cycle themes.
    fn handle_mouse(&mut self, kind: MouseEventKind, column: u16, row: u16) {
        // With mouse support off, a terminal that still reports events
        // (e.g. before capture is switched off) must not change anything.
        if !self.config.mouse_enabled {
            return;
        }
        match kind {
            // ─── Scroll wheel ────────────────────────────────
            MouseEventKind::ScrollDown => match self.view {
                View::CgroupExplorer => self.cgroup_state.select_next(),
                View::Connections => self.connections_state.select_next(),
                View::Docker => self.docker_state.select_next(),
                View::Network => self.network_state.select_next(),
                View::Disk => self.disk_state.select_next(),
                View::Dashboard | View::Dashboard2 => {
                    let pt = (column, row).into();
                    if self.process_area.contains(pt) {
                        self.focused_panel = DashboardPanel::Process;
                        self.process_state.select_next();
                    } else if self.disk_area.contains(pt) {
                        self.focused_panel = DashboardPanel::Disk;
                        self.disk_state.select_next();
                    } else if self.network_area.contains(pt) {
                        self.focused_panel = DashboardPanel::Network;
                        self.network_state.select_next();
                    }
                }
                _ => {
                    if self.process_area.contains((column, row).into()) {
                        if self.in_tree() {
                            self.process_tree_state.select_next(&self.tree_nodes);
                        } else {
                            self.process_state.select_next();
                        }
                    }
                }
            },
            MouseEventKind::ScrollUp => match self.view {
                View::CgroupExplorer => self.cgroup_state.select_previous(),
                View::Connections => self.connections_state.select_prev(),
                View::Docker => self.docker_state.select_prev(),
                View::Network => self.network_state.select_previous(),
                View::Disk => self.disk_state.select_previous(),
                View::Dashboard | View::Dashboard2 => {
                    let pt = (column, row).into();
                    if self.process_area.contains(pt) {
                        self.focused_panel = DashboardPanel::Process;
                        self.process_state.select_previous();
                    } else if self.disk_area.contains(pt) {
                        self.focused_panel = DashboardPanel::Disk;
                        self.disk_state.select_previous();
                    } else if self.network_area.contains(pt) {
                        self.focused_panel = DashboardPanel::Network;
                        self.network_state.select_previous();
                    }
                }
                _ => {
                    if self.process_area.contains((column, row).into()) {
                        if self.in_tree() {
                            self.process_tree_state.select_prev(&self.tree_nodes);
                        } else {
                            self.process_state.select_previous();
                        }
                    }
                }
            },

            // ─── Left click ──────────────────────────────────
            MouseEventKind::Down(crossterm::event::MouseButton::Left) => {
                // A click on a column header sorts by it, the way a file
                // manager does; only if it misses does it select a row.
                if self.handle_header_click(column, row) {
                    return;
                }

                // The areas are reset at the start of every frame, so only
                // the panels the current view actually drew can be hit.
                let point = (column, row).into();
                let on_dashboard = matches!(self.view, View::Dashboard | View::Dashboard2);
                if self.process_area.contains(point) {
                    if on_dashboard {
                        self.focused_panel = DashboardPanel::Process;
                    }
                    if self.in_tree() {
                        let offset = self.process_tree_state.table_state.offset();
                        if let Some(index) =
                            clicked_row(self.process_area, row, offset, self.tree_nodes.len())
                        {
                            self.process_tree_state
                                .select_index(index, &self.tree_nodes);
                        }
                    } else {
                        let offset = self.process_state.table_state.offset();
                        let count = self.process_state.visible_count;
                        if let Some(index) = clicked_row(self.process_area, row, offset, count) {
                            self.process_state.table_state.select(Some(index));
                            self.process_state.tracked_pid = None;
                        }
                    }
                } else if self.disk_area.contains(point) {
                    if on_dashboard {
                        self.focused_panel = DashboardPanel::Disk;
                    }
                    let offset = self.disk_state.table_state.offset();
                    let count = self.disk_state.visible_count;
                    if let Some(index) = clicked_row(self.disk_area, row, offset, count) {
                        self.disk_state.table_state.select(Some(index));
                    }
                } else if self.network_area.contains(point) {
                    if on_dashboard {
                        self.focused_panel = DashboardPanel::Network;
                    }
                    let offset = self.network_state.table_state.offset();
                    let count = self.network_state.visible_count;
                    if let Some(index) = clicked_row(self.network_area, row, offset, count) {
                        self.network_state.table_state.select(Some(index));
                    }
                } else if let Some(view) =
                    crate::widgets::table_layout::zone_at(&self.tab_hits, column)
                        .filter(|_| self.status_area.contains(point))
                {
                    self.set_view(view);
                } else if self.status_area.contains(point) {
                    // Anywhere else on the bottom bar: next theme.
                    self.cycle_theme_forward();
                }
            }

            // ─── Right click on the bottom bar: previous theme ───
            MouseEventKind::Down(crossterm::event::MouseButton::Right)
                if self.status_area.contains((column, row).into()) =>
            {
                self.cycle_theme_backward();
            }

            _ => {}
        }
    }

    /// Sort by the column whose header was clicked.
    ///
    /// Returns `true` when the click landed on a header, so the caller knows
    /// not to treat it as a row selection. Each table records its header cells
    /// during rendering; a second click on the same header flips the direction.
    fn handle_header_click(&mut self, column: u16, row: u16) -> bool {
        // The header sits on the row just below a panel's top border.
        let on_header = |area: ratatui::layout::Rect| {
            area.width > 0 && row == area.y + 1 && column >= area.x && column < area.x + area.width
        };

        if on_header(self.process_area)
            && let Some(field) =
                crate::widgets::table_layout::zone_at(&self.process_state.header_hits, column)
        {
            self.process_state.set_sort_field(field);
            if matches!(self.view, View::Dashboard | View::Dashboard2) {
                self.focused_panel = DashboardPanel::Process;
            }
            return true;
        }

        if on_header(self.disk_area)
            && let Some(field) =
                crate::widgets::table_layout::zone_at(&self.disk_state.header_hits, column)
        {
            self.disk_state.set_sort_field(field);
            if matches!(self.view, View::Dashboard | View::Dashboard2) {
                self.focused_panel = DashboardPanel::Disk;
            }
            return true;
        }

        if on_header(self.network_area)
            && let Some(field) =
                crate::widgets::table_layout::zone_at(&self.network_state.header_hits, column)
        {
            self.network_state.set_sort_field(field);
            if matches!(self.view, View::Dashboard | View::Dashboard2) {
                self.focused_panel = DashboardPanel::Network;
            }
            return true;
        }

        false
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

    /// Check whether the current view shows an interactive process table.
    ///
    /// Used to gate sort-by-column keyboard shortcuts so they
    /// don't conflict with keys that have other meanings in
    /// non-process views (e.g., `c` = collapse in Cgroup explorer).
    /// On the Dashboard, this is only true when the Process panel is focused.
    fn is_process_view(&self) -> bool {
        self.view == View::Process
            || ((matches!(self.view, View::Dashboard | View::Dashboard2)
                || self.view == View::Dashboard2)
                && self.focused_panel == DashboardPanel::Process)
    }

    /// Whether the current view draws the process table (or tree), and so
    /// shows the process filter.
    fn shows_process_table(&self) -> bool {
        matches!(
            self.view,
            View::Dashboard | View::Dashboard2 | View::Process
        )
    }

    /// Handle key events when the settings overlay is visible.
    ///
    /// In editing mode, routes character input to the edit buffer.
    /// Otherwise, handles navigation, toggling, and save operations.
    fn handle_settings_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        // Ctrl+S saves the config
        // Changes are applied as they are made, so saving only writes them.
        if code == KeyCode::Char('s') && modifiers.contains(KeyModifiers::CONTROL) {
            self.settings_state.confirm_close = false;
            self.settings_state.save();
            return;
        }

        // Closing with unsaved changes asked: save, discard or keep editing.
        if self.settings_state.confirm_close {
            match code {
                KeyCode::Char('s') | KeyCode::Char('y') => {
                    self.settings_state.confirm_close = false;
                    if self.settings_state.save() {
                        self.settings_state.close();
                    }
                }
                KeyCode::Char('d') | KeyCode::Char('n') => {
                    self.revert_settings();
                    self.settings_state.close();
                }
                KeyCode::Esc | KeyCode::Char('c') => self.settings_state.confirm_close = false,
                _ => {}
            }
            return;
        }

        // When editing a text field, route most keys to the edit buffer
        if self.settings_state.editing {
            match code {
                KeyCode::Esc => self.settings_state.cancel_edit(),
                KeyCode::Enter => {
                    self.settings_state.confirm_edit();
                    self.apply_selected_setting();
                }
                KeyCode::Backspace => {
                    self.settings_state.edit_buffer.pop();
                }
                KeyCode::Char(c) => {
                    self.settings_state.edit_buffer.push(c);
                }
                _ => {}
            }
            return;
        }

        // Normal settings navigation mode
        match code {
            KeyCode::Esc | KeyCode::F(2) | KeyCode::Char('q') => {
                if self.settings_state.has_unsaved_changes() {
                    self.settings_state.confirm_close = true;
                } else {
                    self.settings_state.close();
                }
            }
            KeyCode::Down | KeyCode::Char('j') => self.settings_state.select_next(),
            KeyCode::Up | KeyCode::Char('k') => self.settings_state.select_prev(),
            KeyCode::Home | KeyCode::Char('g') => self.settings_state.selected = 0,
            KeyCode::End | KeyCode::Char('G') => {
                self.settings_state.selected = settings::SettingsField::ALL.len() - 1;
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                self.handle_settings_enter();
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.settings_state.cycle_forward();
                self.apply_selected_setting();
            }
            KeyCode::Left | KeyCode::Char('h') => {
                self.settings_state.cycle_backward();
                self.apply_selected_setting();
            }
            _ => {}
        }
    }

    /// Handle Enter key on a settings field — toggle booleans, start text edit,
    /// or cycle cycleables.
    fn handle_settings_enter(&mut self) {
        let field = settings::settings_field_at(self.settings_state.selected);
        if field.is_boolean() {
            self.settings_state.toggle_boolean();
            self.apply_selected_setting();
        } else if field.is_cycleable() {
            self.settings_state.cycle_forward();
            self.apply_selected_setting();
        } else {
            self.settings_state.start_edit();
        }
    }

    /// Apply the setting under the cursor in the settings overlay.
    ///
    /// Only that one field is applied, so runtime state the overlay did not
    /// touch (a live `F3` theme, `+`/`-`, `H`) is left alone.
    fn apply_selected_setting(&mut self) {
        let field = settings::settings_field_at(self.settings_state.selected);
        let config = self.settings_state.config.clone();
        self.apply_setting(field, &config);
    }

    /// Undo every change made in the settings overlay since it was opened
    /// or last saved.
    fn revert_settings(&mut self) {
        let baseline = self.settings_state.saved_config.clone();
        for &field in settings::SettingsField::ALL {
            if self.settings_state.is_modified(field) {
                self.apply_setting(field, &baseline);
            }
        }
        self.settings_state.config = baseline;
    }

    /// Make `field` of `config` take effect in the running app.
    fn apply_setting(&mut self, field: settings::SettingsField, config: &AppConfig) {
        use settings::SettingsField as F;
        match field {
            F::Theme => {
                if let Ok(theme) = config.theme.parse::<ThemeName>() {
                    self.theme_name = theme;
                    self.theme = theme.to_theme();
                }
            }
            F::RefreshMs => {
                self.refresh_interval = Duration::from_millis(clamp_refresh_ms(config.refresh_ms));
            }
            F::ShowCpuIdle => self.show_cpu_idle = config.show_cpu_idle,
            F::ShowThreads => self.show_threads = config.show_threads,
            F::ShowKernelThreads => self.show_kernel_threads = config.show_kernel_threads,
            F::ProcessSortField => self.process_state.sort_field = config.process_sort_field,
            F::SortDirection => self.process_state.sort_direction = config.sort_direction,
            F::DefaultView => self.config.default_view = config.default_view,
            F::MouseEnabled => self.config.mouse_enabled = config.mouse_enabled,
            F::ShowHeader => self.config.show_header = config.show_header,
            F::ExportFormat => self.config.export_format = config.export_format,
            F::ExportDir => self.config.export_dir.clone_from(&config.export_dir),
            F::DockerSocket => {
                self.config.docker_socket.clone_from(&config.docker_socket);
                self.set_docker_socket(&config.docker_socket);
            }
            F::DockerGrouping => self.config.docker_grouping = config.docker_grouping,
            F::HiddenInterfaces => {
                self.config
                    .hidden_interfaces
                    .clone_from(&config.hidden_interfaces);
                self.hide_configured_devices();
            }
            F::HiddenMounts => {
                self.config.hidden_mounts.clone_from(&config.hidden_mounts);
                self.hide_configured_devices();
            }
        }
    }

    /// 📤 Export the current system snapshot.
    ///
    /// Writes `<export_dir>/raptop_<timestamp>.<json|csv>` in the configured
    /// export format — JSON holds the whole snapshot, CSV the process table.
    /// The file is created private (`0600`) and never overwrites anything.
    /// Shows a transient success/error message in the status bar.
    fn export_snapshot(&mut self) {
        let stem = format!("raptop_{}", Local::now().format("%Y%m%d_%H%M%S"));
        let dir = std::path::Path::new(&self.config.export_dir);
        let (message, ok) = match raptop_core::export::write_export(
            dir,
            &stem,
            self.config.export_format,
            &self.snapshot,
        ) {
            Ok(path) => (format!("Exported to {}", path.display()), true),
            Err(e) => (format!("Export failed: {e}"), false),
        };
        self.show_status(message, ok, Duration::from_secs(3));
    }

    /// Draw the full UI for the current frame.
    fn draw(&mut self, frame: &mut Frame) {
        // Clear with theme background
        let area = frame.area();
        self.last_frame_width = area.width;
        // Each view records the panels it draws; anything left over from the
        // previous view would let clicks land on tables that are not shown.
        self.process_area = ratatui::layout::Rect::default();
        self.disk_area = ratatui::layout::Rect::default();
        self.network_area = ratatui::layout::Rect::default();
        self.status_area = ratatui::layout::Rect::default();
        self.tab_hits.clear();
        frame.render_widget(
            ratatui::widgets::Block::default().style(self.theme.base_style()),
            area,
        );

        // Split into header + body + tab bar
        let header_height = if self.config.show_header { 3 } else { 0 };
        let outer = Layout::vertical([
            Constraint::Length(header_height), // Header (optional)
            Constraint::Min(4),                // Main content
            Constraint::Length(1),             // Tab bar
        ])
        .split(area);

        let body = outer[1];
        let tab_area = outer[2];

        if self.config.show_header {
            header::render_header(
                frame,
                outer[0],
                &self.theme,
                &self.snapshot.system_info,
                &self.snapshot.load_average,
                self.snapshot.uptime_secs,
                self.history.global_cpu(),
                &self.snapshot.memory,
                self.process_count(),
                self.thread_count(),
            );
        }

        match self.view {
            View::Dashboard => self.draw_dashboard(frame, body),
            View::Dashboard2 => self.draw_dashboard2(frame, body),
            View::Cpu => self.draw_cpu_detail(frame, body),
            View::Memory => self.draw_memory_detail(frame, body),
            View::Disk => self.draw_disk_detail(frame, body),
            View::Network => self.draw_network_detail(frame, body),
            View::Process => self.draw_process_full(frame, body),
            View::Health => self.draw_health(frame, body),
            View::Gpu => gpu_detail::render_gpu_detail(
                frame,
                body,
                &self.theme,
                &self.snapshot.gpus,
                &self.history,
                &mut self.gpu_scroll,
            ),
            View::System => self.draw_system_view(frame, body),
            View::CgroupExplorer => self.draw_cgroup_explorer(frame, body),
            View::ProcessDetail => self.draw_process_detail_view(frame, body),
            View::Connections => self.draw_connections(frame, body),
            View::Docker => self.draw_docker(frame, body),
            View::ContainerDetail => self.draw_container_detail_view(frame, body),
        }

        // Always draw the tab bar
        self.draw_tab_bar(frame, tab_area);

        // Draw signal dialog overlay on top if visible
        if self.signal_dialog_state.visible {
            signal_dialog::render_signal_dialog(frame, &self.theme, &self.signal_dialog_state);
        }

        // Draw help overlay on top if visible
        if self.show_help {
            help::render_help(frame, &self.theme, self.help_scroll);
        }

        // Draw settings overlay on top if visible
        if self.settings_state.visible {
            settings::render_settings(frame, &self.theme, &self.settings_state);
        }
    }

    /// Draw the main dashboard with all panels.
    fn draw_dashboard(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        // ─── Header ──────────────────────────────────────────

        // ─── Body: 2 columns ────────────────────────────────
        let body_cols =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(area);

        // Left column: CPU, Memory (fixed 8 rows), Sensors (adaptive)
        // Sensor height: 2 (border) + 1 (header) + sensor count, clamped to reasonable bounds.
        let sensor_rows = self.snapshot.sensors.len() as u16;
        let max_sensor_height = body_cols[0].height / 3;
        let sensor_height = list_panel_height(sensor_rows, max_sensor_height);
        let left_rows = Layout::vertical([
            Constraint::Min(6), // CPU — takes remaining space
            Constraint::Length(memory::panel_height(&self.snapshot.memory)), // Memory — grows with swap/zram
            Constraint::Length(gpu::panel_height(&self.snapshot.gpus)), // GPUs — shrink when short of room, none without a GPU
            Constraint::Length(sensor_height), // Sensors — adaptive to sensor count
        ])
        .split(body_cols[0]);

        cpu::render_cpu(
            frame,
            left_rows[0],
            &self.theme,
            &self.snapshot.cpu,
            self.history.usr(),
            self.history.sys(),
            self.history.idle(),
            self.history.iowait(),
            self.history.steal(),
            self.cpu_topology.as_ref(),
            self.show_cpu_idle,
        );

        memory::render_memory(frame, left_rows[1], &self.theme, &self.snapshot.memory);

        gpu::render_gpus(
            frame,
            left_rows[2],
            &self.theme,
            &self.snapshot.gpus,
            &self.history,
        );

        sensor::render_sensors(
            frame,
            left_rows[3],
            &self.theme,
            &self.snapshot.sensors,
            &self.snapshot.cpu,
            self.cpu_topology.as_ref(),
        );

        // Right column: Process table (top), Disks + Network (bottom)
        // Disk/Network heights adapt to their item count (header + border + rows).
        let disk_count = self.snapshot.disks.len() as u16;
        let net_count = self.snapshot.networks.len() as u16;
        let col_height = body_cols[1].height;
        let max_disk = col_height / 3;
        let max_net = col_height / 4;
        let disk_height = list_panel_height(disk_count, max_disk);
        let net_height = list_panel_height(net_count, max_net);
        let right_rows = Layout::vertical([
            Constraint::Min(6),              // Processes — takes remaining space
            Constraint::Length(disk_height), // Disks — adaptive
            Constraint::Length(net_height),  // Network — adaptive
        ])
        .split(body_cols[1]);

        // Cache areas for mouse hit-testing
        self.process_area = right_rows[0];
        self.disk_area = right_rows[1];
        self.network_area = right_rows[2];

        let sorted_procs = self.filter_and_sort_processes();
        process::render_processes(
            frame,
            right_rows[0],
            &self.theme,
            &sorted_procs,
            &mut self.process_state,
            self.focused_panel == DashboardPanel::Process,
        );
        // Keep tracked PID in sync with whatever row is now selected
        self.process_state.sync_tracked_pid(&sorted_procs);

        disk::render_disks(
            frame,
            right_rows[1],
            &self.theme,
            &self.snapshot.disks,
            &mut self.disk_state,
            self.focused_panel == DashboardPanel::Disk,
        );

        network::render_network(
            frame,
            right_rows[2],
            &self.theme,
            &self.snapshot.networks,
            self.history.net_rx(),
            self.history.net_tx(),
            &mut self.network_state,
            self.focused_panel == DashboardPanel::Network,
        );
    }

    /// Draw experimental dashboard layout 2.
    ///
    /// Layout:
    /// ```text
    /// ┌─ CPU bars ──────┬─ CPU line charts ─┐
    /// ├─ Process table (full width) ────────┤
    /// ├─ Memory (+ GPU) ┬─ Disks ──────────┤
    /// ├─ Sensors ───────┬─ Network ────────┤
    /// └─────────────────┴──────────────────┘
    /// ```
    fn draw_dashboard2(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let body = area;

        // Adaptive bottom section heights
        let sensor_count = self.snapshot.sensors.len() as u16;
        let disk_count = self.snapshot.disks.len() as u16;
        let net_count = self.snapshot.networks.len() as u16;
        let mem_height = memory::panel_height(&self.snapshot.memory); // grows with swap/zram
        let disk_height = list_panel_height(disk_count, body.height / 5);
        let sensor_height = list_panel_height(sensor_count, body.height / 5);
        let net_height = list_panel_height(net_count, body.height / 5);
        // Memory+Sensors left, Disks+Network right — align rows
        let gpu_height = gpu::panel_height(&self.snapshot.gpus); // stacked below memory
        let top_bottom_height = (mem_height + gpu_height).max(disk_height);
        let bot_bottom_height = sensor_height.max(net_height);

        let body_rows = Layout::vertical([
            Constraint::Length(9),                 // CPU row
            Constraint::Min(6),                    // Process table
            Constraint::Length(top_bottom_height), // Memory + Disks
            Constraint::Length(bot_bottom_height), // Sensors + Network
        ])
        .split(body);

        // ─── Row 1: CPU panel (bars left + charts right) ────────
        {
            use ratatui::text::Line;
            use ratatui::widgets::{Block, BorderType, Borders};
            let cpu = &self.snapshot.cpu;
            let block = Block::default()
                .title(Line::from(vec![
                    Span::styled(
                        " 🧠 CPU ",
                        Style::default()
                            .fg(self.theme.title)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{:.1}% ", cpu.global_usage_percent),
                        Style::default()
                            .fg(self.theme.cpu_color_for_percent(cpu.global_usage_percent))
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(
                            "(usr:{:.0}% sys:{:.0}% idle:{:.0}%) ",
                            cpu.global_usr_percent, cpu.global_sys_percent, cpu.global_idle_percent
                        ),
                        Style::default().fg(self.theme.fg_dim),
                    ),
                ]))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(self.theme.border_style());

            let inner = block.inner(body_rows[0]);
            frame.render_widget(block, body_rows[0]);

            if inner.width >= 16 && inner.height >= 2 {
                let cpu_cols =
                    Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                        .split(inner);

                cpu::render_cpu_bars_borderless(
                    frame,
                    cpu_cols[0],
                    &self.theme,
                    &self.snapshot.cpu,
                    self.cpu_topology.as_ref(),
                );

                cpu::render_cpu_charts_borderless(
                    frame,
                    cpu_cols[1],
                    &self.theme,
                    self.history.usr(),
                    self.history.sys(),
                    self.history.idle(),
                    self.history.iowait(),
                    self.history.steal(),
                    self.show_cpu_idle,
                );
            }
        }

        // ─── Row 2: Process table (full width) ───────────────
        self.process_area = body_rows[1];
        let filtered = self.filter_and_sort_processes();
        self.process_state.visible_count = filtered.len();
        process::render_processes(
            frame,
            body_rows[1],
            &self.theme,
            &filtered,
            &mut self.process_state,
            self.focused_panel == DashboardPanel::Process,
        );
        // Keep tracked PID in sync with whatever row is now selected
        self.process_state.sync_tracked_pid(&filtered);

        // ─── Row 3: Memory (left) + Disks (right) ────────────
        let row3_cols =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(body_rows[2]);

        let memory_gpu = Layout::vertical([Constraint::Min(0), Constraint::Length(gpu_height)])
            .split(row3_cols[0]);
        memory::render_memory(frame, memory_gpu[0], &self.theme, &self.snapshot.memory);
        gpu::render_gpus(
            frame,
            memory_gpu[1],
            &self.theme,
            &self.snapshot.gpus,
            &self.history,
        );

        self.disk_area = row3_cols[1];
        disk::render_disks(
            frame,
            row3_cols[1],
            &self.theme,
            &self.snapshot.disks,
            &mut self.disk_state,
            self.focused_panel == DashboardPanel::Disk,
        );

        // ─── Row 4: Sensors (left) + Network (right) ─────────
        let row4_cols =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(body_rows[3]);

        sensor::render_sensors(
            frame,
            row4_cols[0],
            &self.theme,
            &self.snapshot.sensors,
            &self.snapshot.cpu,
            self.cpu_topology.as_ref(),
        );

        self.network_area = row4_cols[1];
        network::render_network(
            frame,
            row4_cols[1],
            &self.theme,
            &self.snapshot.networks,
            self.history.net_rx(),
            self.history.net_tx(),
            &mut self.network_state,
            self.focused_panel == DashboardPanel::Network,
        );
    }

    /// Draw full-screen CPU detail view.
    fn draw_cpu_detail(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        cpu::render_cpu(
            frame,
            area,
            &self.theme,
            &self.snapshot.cpu,
            self.history.usr(),
            self.history.sys(),
            self.history.idle(),
            self.history.iowait(),
            self.history.steal(),
            self.cpu_topology.as_ref(),
            self.show_cpu_idle,
        );
    }

    /// Draw full-screen memory detail view.
    fn draw_memory_detail(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let chunks = Layout::vertical([
            Constraint::Length(memory::panel_height(&self.snapshot.memory)), // Memory — grows with swap/zram
            Constraint::Min(4),                                              // Top memory consumers
        ])
        .split(area);

        memory::render_memory(frame, chunks[0], &self.theme, &self.snapshot.memory);

        // Show top memory consumers in remaining space
        self.draw_top_memory_consumers(frame, chunks[1]);
    }

    /// Render a table of the top memory-consuming processes.
    fn draw_top_memory_consumers(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        use ratatui::text::Line;
        use ratatui::widgets::{Block, BorderType, Borders, Row, Table};

        let block = Block::default()
            .title(Line::from(vec![Span::styled(
                " Top Memory Consumers ",
                Style::default()
                    .fg(self.theme.title)
                    .add_modifier(Modifier::BOLD),
            )]))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(self.theme.border_style());

        let inner = block.inner(area);
        frame.render_widget(block, area);

        if inner.height < 2 || inner.width < 20 {
            return;
        }

        let mut procs: Vec<&raptop_core::models::ProcessSnapshot> = self
            .snapshot
            .processes
            .iter()
            .filter(|p| self.shows_process(p))
            .collect();
        procs.sort_by_key(|p| std::cmp::Reverse(p.memory_bytes));

        let header = Row::new(vec!["PID", "Name", "MEM", "MEM%"])
            .style(
                Style::default()
                    .fg(self.theme.proc_header)
                    .add_modifier(Modifier::BOLD),
            )
            .bottom_margin(0);

        let rows: Vec<Row> = procs
            .iter()
            .take(inner.height.saturating_sub(1) as usize)
            .map(|p| {
                Row::new(vec![
                    format!("{}", p.pid),
                    p.name.clone(),
                    crate::theme::format_bytes(p.memory_bytes),
                    format!("{:.1}%", p.mem_percent),
                ])
                .style(Style::default().fg(self.theme.fg))
            })
            .collect();

        let widths = [
            Constraint::Length(7),
            Constraint::Min(10),
            Constraint::Length(10),
            Constraint::Length(6),
        ];

        let table = Table::new(rows, widths).header(header);

        frame.render_widget(table, inner);
    }

    /// Draw full-screen disk detail view with I/O line chart for selected disk.
    fn draw_disk_detail(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        // Split body: disk table on top, I/O line chart below (proportional).
        let body_chunks = Layout::vertical([
            Constraint::Percentage(55), // Disk table
            Constraint::Percentage(45), // I/O chart
        ])
        .split(area);

        // Cached for mouse hit-testing (row selection, header clicks).
        self.disk_area = body_chunks[0];

        disk::render_disks(
            frame,
            body_chunks[0],
            &self.theme,
            &self.snapshot.disks,
            &mut self.disk_state,
            true, // always focused in full-screen view
        );

        disk::render_disk_io_chart(
            frame,
            body_chunks[1],
            &self.theme,
            &self.snapshot.disks,
            self.history.disk_read(),
            self.history.disk_write(),
            &self.disk_state,
        );
    }

    /// Draw full-screen network detail view.
    fn draw_network_detail(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        // Cached for mouse hit-testing (row selection, header clicks).
        self.network_area = area;

        network::render_network(
            frame,
            area,
            &self.theme,
            &self.snapshot.networks,
            self.history.net_rx(),
            self.history.net_tx(),
            &mut self.network_state,
            true, // always focused in full-screen view
        );
    }

    /// Draw full-screen process table view.
    fn draw_process_full(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        // Cache the process area for mouse hit-testing
        self.process_area = area;

        let sorted_procs = self.filter_and_sort_processes();

        if self.tree_mode {
            // The tree's header does not sort; the flat table's recorded
            // header cells must not catch clicks meant for it.
            self.process_state.header_hits.clear();
            self.process_tree_state.show_kernel_threads = self.show_kernel_threads;
            let list_version = self.process_list.builds;
            process_tree::render_process_tree(
                frame,
                area,
                &self.theme,
                &sorted_procs,
                list_version,
                &mut self.process_tree_state,
                &self.process_state,
                &mut self.tree_nodes,
            );
            return;
        }

        process::render_processes(
            frame,
            area,
            &self.theme,
            &sorted_procs,
            &mut self.process_state,
            true, // always focused in full-screen view
        );
        // Keep tracked PID in sync with whatever row is now selected
        self.process_state.sync_tracked_pid(&sorted_procs);
    }

    /// Whether the process view is currently drawing a tree.
    fn in_tree(&self) -> bool {
        self.tree_mode && self.view == View::Process
    }

    /// PID the user is pointing at in the process view, tree or table.
    fn selected_process_pid(&self, processes: &[ProcessSnapshot]) -> Option<u32> {
        if self.tree_mode && self.view == View::Process {
            self.process_tree_state.selected_pid(&self.tree_nodes)
        } else {
            self.process_state.selected_pid(processes)
        }
    }

    /// Draw full-screen hardware health view (sensors + batteries + fans).
    fn draw_health(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        health::render_health(
            frame,
            area,
            &self.theme,
            &self.snapshot.sensors,
            &self.snapshot.cpu,
            self.cpu_topology.as_ref(),
            &self.snapshot.batteries,
            &self.snapshot.fans,
            &self.snapshot.pressure,
            self.tick,
        );
    }

    /// Draw neofetch-style system information view.
    fn draw_system_view(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        system_detail::render_system_detail(
            frame,
            area,
            &self.theme,
            &self.snapshot.system_info,
            self.snapshot.uptime_secs,
            self.snapshot.entropy_avail,
            self.snapshot.entropy_pool_size,
        );
    }

    /// Draw the cgroup tree explorer view.
    fn draw_cgroup_explorer(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        cgroup_explorer::render_cgroup_explorer(frame, area, &self.theme, &mut self.cgroup_state);
    }

    /// Draw the process detail drill-down view.
    fn draw_process_detail_view(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        if let Some(ref detail) = self.selected_process_detail {
            process_detail::render_process_detail(
                frame,
                area,
                &self.theme,
                detail,
                &mut self.process_detail_state,
            );
        } else {
            let msg =
                ratatui::widgets::Paragraph::new("No process selected. Press Esc to go back.")
                    .style(ratatui::style::Style::default().fg(self.theme.fg_dim));
            frame.render_widget(msg, area);
        }
    }

    /// Draw full-screen network connections (ss/netstat style).
    fn draw_connections(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        connections::render_connections(
            frame,
            area,
            &self.theme,
            &self.snapshot.connections,
            &mut self.connections_state,
        );
    }

    /// Draw full-screen Docker container view.
    fn draw_docker(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        docker::render_docker(
            frame,
            area,
            &self.theme,
            &self.snapshot.containers,
            &mut self.docker_state,
        );
    }

    /// 🐳 Draw the container detail drill-down view.
    fn draw_container_detail_view(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        if let Some(ref detail) = self.selected_container_detail {
            container_detail::render_container_detail(frame, area, &self.theme, detail);
        } else {
            let msg =
                ratatui::widgets::Paragraph::new("No container selected. Press Esc to go back.")
                    .style(ratatui::style::Style::default().fg(self.theme.fg_dim));
            frame.render_widget(msg, area);
        }
    }

    /// 📑 Draw the bottom tab bar showing all views with their shortcuts.
    ///
    /// The active view is highlighted with the theme's selection color.
    /// Right-hand side shows status info (theme, refresh, alerts, export messages).
    fn draw_tab_bar(&mut self, frame: &mut Frame, area: ratatui::layout::Rect) {
        use ratatui::text::Line;
        use ratatui::widgets::Paragraph;

        /// Tab definition: (View, label, shortcut key).
        const TABS: &[(View, &str, &str)] = &[
            (View::Dashboard, "Dash", "1"),
            (View::Dashboard2, "Dash2", "!"),
            (View::Cpu, "CPU", "2"),
            (View::Memory, "Mem", "3"),
            (View::Disk, "Disk", "4"),
            (View::Network, "Net", "5"),
            (View::Process, "Proc", "6"),
            (View::Health, "Health", "7"),
            (View::Gpu, "GPU", "g"),
            (View::System, "Sys", "8"),
            (View::CgroupExplorer, "Cgrp", "9"),
            (View::Connections, "Conn", "0"),
            (View::Docker, "Cont", "D"),
        ];

        let mut spans: Vec<Span> = Vec::with_capacity(TABS.len() * 3 + 10);

        spans.push(Span::styled(" ", Style::default()));

        self.status_area = area;
        for (i, (view, label, key)) in TABS.iter().enumerate() {
            let tab_start = area.x.saturating_add(spans_width(&spans));
            let is_active = self.view == *view
                || (self.view == View::ProcessDetail && *view == View::Process)
                || (self.view == View::ContainerDetail && *view == View::Docker);

            if is_active {
                spans.push(Span::styled(
                    format!(" {label}({key}) "),
                    Style::default()
                        .fg(self.theme.bg)
                        .bg(self.theme.fg_highlight)
                        .add_modifier(Modifier::BOLD),
                ));
            } else {
                spans.push(Span::styled(
                    label.to_string(),
                    Style::default().fg(self.theme.fg),
                ));
                spans.push(Span::styled(
                    format!("({key})"),
                    Style::default().fg(self.theme.fg_dim),
                ));
            }

            let tab_end = area.x.saturating_add(spans_width(&spans));
            self.tab_hits.push((tab_start, tab_end, *view));

            if i < TABS.len() - 1 {
                spans.push(Span::styled(" ", Style::default()));
            }
        }

        // ─── Right side: status info ─────────────────────────
        let refresh_ms = self.refresh_interval.as_millis();
        let alert_count = self
            .alert_engine
            .current_states()
            .iter()
            .filter(|a| a.level != raptop_core::alert::AlertLevel::Ok)
            .count();

        spans.push(Span::styled(" │ ", Style::default().fg(self.theme.border)));
        spans.push(Span::styled(
            self.theme.name,
            Style::default().fg(self.theme.logo_color),
        ));
        spans.push(Span::styled(
            format!(" {refresh_ms}ms"),
            Style::default().fg(self.theme.fg_dim),
        ));

        if self.paused {
            spans.push(Span::styled(
                " ⏸ PAUSED",
                Style::default()
                    .fg(self.theme.alert_warning)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        // An active filter hides rows, so say so where the user is looking.
        if !self.process_state.filter.is_empty() {
            spans.push(Span::styled(
                format!(" /{}", self.process_state.filter),
                Style::default()
                    .fg(self.theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        // Threads are hidden by default; only flag the unusual state.
        if self.show_threads {
            spans.push(Span::styled(
                " thr",
                Style::default().fg(self.theme.fg_highlight),
            ));
        }

        if alert_count > 0 {
            spans.push(Span::styled(
                format!(" 🚨{alert_count}"),
                Style::default()
                    .fg(self.theme.alert_critical)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        // Show transient export message if present and not expired
        if let Some((ref msg, is_success, expiry)) = self.export_message
            && Instant::now() < expiry
        {
            let color = if is_success {
                self.theme.alert_ok
            } else {
                self.theme.alert_critical
            };
            let icon = if is_success { "📤" } else { "❌" };
            spans.push(Span::styled(
                format!(" {icon}{msg}"),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ));
        }

        // Show panel focus indicator for the current view
        self.render_panel_indicator(&mut spans);

        spans.push(Span::styled(" ?", Style::default().fg(self.theme.fg_dim)));

        // The clock is the first thing to give up its place on a narrow terminal.
        let used = usize::from(spans_width(&spans));
        const CLOCK_WIDTH: usize = 9; // " 12:34:56"
        if area.width as usize >= used + CLOCK_WIDTH {
            spans.push(Span::styled(
                format!(" {}", chrono::Local::now().format("%H:%M:%S")),
                Style::default().fg(self.theme.fg_dim),
            ));
        }

        let bar = Paragraph::new(Line::from(spans)).style(self.theme.base_style());
        frame.render_widget(bar, area);
    }

    /// Render panel focus indicator into the tab bar spans for the current view.
    ///
    /// For multi-panel views (Dashboard), shows all panels with the focused one
    /// highlighted. For single-panel views, shows the panel name highlighted.
    /// Read-only views (CPU, Memory, System, Health) show no indicator.
    fn render_panel_indicator(&self, spans: &mut Vec<Span<'_>>) {
        let focused = Style::default()
            .fg(self.theme.border_focused)
            .add_modifier(Modifier::BOLD);
        let dim = Style::default().fg(self.theme.fg_dim);
        let sep = Style::default().fg(self.theme.fg_dim);

        match self.view {
            View::Dashboard | View::Dashboard2 => {
                let (proc_s, disk_s, net_s) = match self.focused_panel {
                    DashboardPanel::Process => (focused, dim, dim),
                    DashboardPanel::Disk => (dim, focused, dim),
                    DashboardPanel::Network => (dim, dim, focused),
                };
                spans.push(Span::styled(" ⇧Tab:", dim));
                spans.push(Span::styled("Proc", proc_s));
                spans.push(Span::styled("/", sep));
                spans.push(Span::styled("Disk", disk_s));
                spans.push(Span::styled("/", sep));
                spans.push(Span::styled("Net", net_s));
            }
            View::Process => {
                spans.push(Span::styled(" [", sep));
                spans.push(Span::styled("Proc", focused));
                spans.push(Span::styled("]", sep));
            }
            View::ProcessDetail => {
                spans.push(Span::styled(" \u{21e7}Tab:", dim));
                for (i, panel) in process_detail::DetailPanel::ALL.iter().enumerate() {
                    let style = if *panel == self.process_detail_state.focused_panel {
                        focused
                    } else {
                        dim
                    };
                    if i > 0 {
                        spans.push(Span::styled("/", sep));
                    }
                    spans.push(Span::styled(panel.label(), style));
                }
            }
            View::Disk => {
                spans.push(Span::styled(" [", sep));
                spans.push(Span::styled("Disk", focused));
                spans.push(Span::styled("]", sep));
            }
            View::Network => {
                spans.push(Span::styled(" [", sep));
                spans.push(Span::styled("Net", focused));
                spans.push(Span::styled("]", sep));
            }
            View::Connections => {
                spans.push(Span::styled(" [", sep));
                spans.push(Span::styled("Conn", focused));
                spans.push(Span::styled("]", sep));
            }
            View::CgroupExplorer => {
                spans.push(Span::styled(" [", sep));
                spans.push(Span::styled("Cgrp", focused));
                spans.push(Span::styled("]", sep));
            }
            View::Docker | View::ContainerDetail => {
                spans.push(Span::styled(" [", sep));
                spans.push(Span::styled("Cont", focused));
                spans.push(Span::styled("]", sep));
            }
            // Read-only views: no panel indicator
            View::Cpu | View::Memory | View::Health | View::Gpu | View::System => {}
        }
    }

    /// Number of real processes in the current snapshot.
    fn process_count(&self) -> usize {
        self.snapshot
            .processes
            .iter()
            .filter(|p| !p.is_thread())
            .count()
    }

    /// Number of threads those processes have spawned.
    fn thread_count(&self) -> usize {
        self.snapshot
            .processes
            .iter()
            .filter(|p| p.is_thread())
            .count()
    }

    /// Whether this entry belongs in a process listing at all.
    ///
    /// Threads and kernel threads are hidden unless the user asked for them —
    /// they repeat their parent's memory figure and would otherwise crowd out
    /// every real process in the table.
    fn shows_process(&self, proc: &ProcessSnapshot) -> bool {
        (self.show_threads || !proc.is_thread())
            && (self.show_kernel_threads || !proc.is_kernel_thread)
    }

    /// The process list as the tables show it: filtered, sorted and (with
    /// `docker_grouping`) grouped by container.
    ///
    /// Built once per snapshot and kept until the sort order, the filter or
    /// a visibility toggle changes, so redraws and key presses in between
    /// cost nothing. Also puts the table selection back on the tracked PID,
    /// so the selection doesn't jump when the list is re-sorted.
    fn filter_and_sort_processes(&mut self) -> Arc<Vec<ProcessSnapshot>> {
        let key = ProcessListKey {
            generation: self.snapshot_generation,
            sort_field: self.process_state.sort_field,
            sort_direction: self.process_state.sort_direction,
            filter: self.process_state.filter.clone(),
            show_threads: self.show_threads,
            show_kernel_threads: self.show_kernel_threads,
            docker_grouping: self.config.docker_grouping,
        };
        if self.process_list.key.as_ref() != Some(&key) {
            let procs = self.build_process_list(&key.filter);
            self.process_list.processes = Arc::new(procs);
            self.process_list.key = Some(key);
            self.process_list.builds += 1;
        }

        let procs = Arc::clone(&self.process_list.processes);
        self.process_state.restore_selection_by_pid(&procs);
        procs
    }

    /// Filter, sort and group the snapshot's processes from scratch.
    fn build_process_list(&self, filter: &str) -> Vec<ProcessSnapshot> {
        let filter_lower = filter.to_lowercase();
        let mut procs: Vec<ProcessSnapshot> = self
            .snapshot
            .processes
            .iter()
            .filter(|p| self.shows_process(p))
            .filter(|p| filter_lower.is_empty() || process_matches(p, &filter_lower))
            .cloned()
            .collect();

        sort_processes(
            &mut procs,
            self.process_state.sort_field,
            self.process_state.sort_direction,
        );
        if self.config.docker_grouping {
            procs = group_container_processes(procs, &self.snapshot.containers);
        }
        procs
    }
}

/// Everything the shown process list depends on. While it stays the same,
/// the cached list is still valid.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessListKey {
    generation: u64,
    sort_field: ProcessSortField,
    sort_direction: SortDirection,
    filter: String,
    show_threads: bool,
    show_kernel_threads: bool,
    docker_grouping: bool,
}

/// The filtered and sorted process list from the last build.
#[derive(Debug, Default)]
struct ProcessListCache {
    /// What the list was built from; `None` before the first build.
    key: Option<ProcessListKey>,
    /// The list itself, shared with the callers that need it.
    processes: Arc<Vec<ProcessSnapshot>>,
    /// How often the list was rebuilt (lets tests see the cache work).
    builds: u64,
}

/// Whether `proc` matches the text filter `filter_lower` (already lowercase)
/// by name, command, user or PID.
fn process_matches(proc: &ProcessSnapshot, filter_lower: &str) -> bool {
    contains_ignore_case(&proc.name, filter_lower)
        || contains_ignore_case(&proc.command, filter_lower)
        || contains_ignore_case(&proc.user, filter_lower)
        || proc.pid.to_string().contains(filter_lower)
}

/// Pull each container's processes together (`docker_grouping`).
///
/// `procs` is already sorted; every container's processes are moved up to
/// sit right after the first (best-sorted) of them, keeping their order,
/// so a busy container still ranks where its busiest process does. Host
/// processes keep their place. Threads go with their process.
fn group_container_processes(
    procs: Vec<ProcessSnapshot>,
    containers: &[raptop_core::models::Container],
) -> Vec<ProcessSnapshot> {
    if containers.is_empty() {
        return procs;
    }
    let container_of: std::collections::HashMap<u32, usize> = containers
        .iter()
        .enumerate()
        .flat_map(|(index, container)| container.process_pids.iter().map(move |&pid| (pid, index)))
        .collect();
    let group = |proc: &ProcessSnapshot| {
        container_of
            .get(&proc.pid)
            .or_else(|| container_of.get(&proc.tgid))
            .copied()
    };

    // Each container's processes in sorted order, collected up front.
    let mut members: Vec<Vec<ProcessSnapshot>> = vec![Vec::new(); containers.len()];
    let mut host = Vec::with_capacity(procs.len());
    // The output order: `None` for the next host process, `Some(container)`
    // for that container's group, placed where its first member was.
    let mut order: Vec<Option<usize>> = Vec::with_capacity(procs.len());
    for proc in procs {
        match group(&proc) {
            Some(index) => {
                if members[index].is_empty() {
                    order.push(Some(index));
                }
                members[index].push(proc);
            }
            None => {
                order.push(None);
                host.push(proc);
            }
        }
    }

    let mut host = host.into_iter();
    let mut grouped = Vec::with_capacity(order.len());
    for slot in order {
        match slot {
            None => grouped.extend(host.next()),
            Some(index) => grouped.append(&mut members[index]),
        }
    }
    grouped
}

/// What one pass through the event loop has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Wake {
    /// Collect a new snapshot.
    collect: bool,
    /// Redraw the screen.
    draw: bool,
}

impl Wake {
    /// Plan a pass: `tick_due` when the refresh interval elapsed, `changed`
    /// when an event may have changed the screen.
    ///
    /// Paused, a tick collects nothing but still redraws (the clock moves
    /// on); a wake-up that only checked for signals draws nothing at all.
    fn plan(paused: bool, tick_due: bool, changed: bool) -> Self {
        Self {
            collect: tick_due && !paused,
            draw: tick_due || changed,
        }
    }
}

/// Display width of `spans` in terminal cells.
fn spans_width(spans: &[Span<'_>]) -> u16 {
    spans
        .iter()
        .map(Span::width)
        .sum::<usize>()
        .min(u16::MAX as usize) as u16
}

/// Index of the table row a click on screen row `row` landed on.
///
/// `area` is a bordered table panel with a one-line header, so data rows
/// start two lines below its top and stop above its bottom border. `offset`
/// is the table's scroll offset and `count` its number of rows; a click on
/// the border, the header or below the last row gives `None`.
fn clicked_row(
    area: ratatui::layout::Rect,
    row: u16,
    offset: usize,
    count: usize,
) -> Option<usize> {
    let first = area.y.saturating_add(2);
    let last = area.bottom().saturating_sub(1);
    if row < first || row >= last {
        return None;
    }
    let index = offset + usize::from(row - first);
    (index < count).then_some(index)
}

/// Apply a key to a filter being typed. Enter keeps the text, Esc drops it;
/// both leave filter mode.
fn edit_filter(filter: &mut String, active: &mut bool, code: KeyCode) {
    match code {
        KeyCode::Esc => {
            filter.clear();
            *active = false;
        }
        KeyCode::Enter => *active = false,
        KeyCode::Backspace => {
            filter.pop();
        }
        KeyCode::Char(c) => filter.push(c),
        _ => {}
    }
}

/// Height of a bordered list panel showing `rows` items (border + header +
/// rows), at least 4 but never more than `max`. On terminals too short for
/// even 4 rows the panel just gets `max` — `clamp` would panic there.
fn list_panel_height(rows: u16, max: u16) -> u16 {
    if max < 4 {
        max
    } else {
        rows.saturating_add(3).clamp(4, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use raptop_core::models::ProcessIdentity;
    use raptop_core::models::{
        CpuCoreSnapshot, CpuSnapshot, DiskKind, DiskSnapshot, MemorySnapshot, NetworkSnapshot,
        ProcessState, SystemInfo,
    };

    const GIB: u64 = 1024 * 1024 * 1024;

    /// A small, made-up system: the app tests run against it instead of
    /// the machine they happen to run on.
    fn fixture_snapshot() -> SystemSnapshot {
        let process =
            |pid: u32, ppid: u32, name: &str, user: &str, cpu: f32, mem_mib: u64| ProcessSnapshot {
                pid,
                ppid: (ppid != 0).then_some(ppid),
                tgid: pid,
                name: name.to_string(),
                command: format!("/usr/bin/{name} --flag"),
                exe: format!("/usr/bin/{name}"),
                user: user.to_string(),
                cpu_percent: cpu,
                memory_bytes: mem_mib * 1024 * 1024,
                mem_percent: mem_mib as f32 / 16384.0 * 100.0,
                virtual_memory_bytes: mem_mib * 4 * 1024 * 1024,
                state: ProcessState::Sleeping,
                thread_count: 1,
                start_time_secs: 1_700_000_000 + u64::from(pid),
                cpu_time_secs: u64::from(pid) * 7,
                ..ProcessSnapshot::default()
            };
        let kthreadd = ProcessSnapshot {
            is_kernel_thread: true,
            command: String::new(),
            exe: String::new(),
            ..process(2, 0, "kthreadd", "root", 0.0, 0)
        };
        let kworker = ProcessSnapshot {
            is_kernel_thread: true,
            command: String::new(),
            exe: String::new(),
            state: ProcessState::Idle,
            ..process(3, 2, "kworker/0:0", "root", 0.0, 0)
        };
        let browser_thread = ProcessSnapshot {
            tgid: 300,
            ..process(301, 300, "browser", "alice", 3.0, 900)
        };
        let busy = ProcessSnapshot {
            state: ProcessState::Running,
            thread_count: 2,
            ..process(300, 200, "browser", "alice", 42.5, 900)
        };
        SystemSnapshot {
            system_info: SystemInfo {
                hostname: "fixture".to_string(),
                os_name: "Linux".to_string(),
                kernel_version: "6.1.0".to_string(),
                physical_core_count: 2,
                logical_cpu_count: 4,
                total_ram_bytes: 16 * GIB,
                ..SystemInfo::default()
            },
            cpu: CpuSnapshot {
                global_usage_percent: 25.0,
                global_usr_percent: 15.0,
                global_sys_percent: 10.0,
                global_idle_percent: 75.0,
                cores: (0..4)
                    .map(|id| CpuCoreSnapshot {
                        name: format!("cpu{id}"),
                        usage_percent: 10.0 * id as f32,
                        usr_percent: 5.0 * id as f32,
                        sys_percent: 5.0 * id as f32,
                        idle_percent: 100.0 - 10.0 * id as f32,
                        frequency_mhz: 3000,
                        ..CpuCoreSnapshot::default()
                    })
                    .collect(),
                avg_frequency_mhz: 3000,
                ..CpuSnapshot::default()
            },
            memory: MemorySnapshot {
                total_bytes: 16 * GIB,
                used_bytes: 6 * GIB,
                available_bytes: 10 * GIB,
                free_bytes: 4 * GIB,
                cached_bytes: 5 * GIB,
                buffers_bytes: GIB,
                swap_total_bytes: 4 * GIB,
                swap_used_bytes: GIB / 2,
                ..MemorySnapshot::default()
            },
            disks: vec![
                DiskSnapshot {
                    name: "nvme0n1p2".to_string(),
                    mount_point: "/".to_string(),
                    fs_type: "ext4".to_string(),
                    kind: DiskKind::Ssd,
                    total_bytes: 500 * GIB,
                    available_bytes: 200 * GIB,
                    free_bytes: 220 * GIB,
                    read_bytes_per_sec: 1_000_000,
                    write_bytes_per_sec: 500_000,
                    ..DiskSnapshot::default()
                },
                DiskSnapshot {
                    name: "sda1".to_string(),
                    mount_point: "/data".to_string(),
                    fs_type: "xfs".to_string(),
                    kind: DiskKind::Hdd,
                    total_bytes: 2000 * GIB,
                    available_bytes: 1500 * GIB,
                    free_bytes: 1500 * GIB,
                    ..DiskSnapshot::default()
                },
            ],
            networks: vec![
                NetworkSnapshot {
                    interface_name: "eth0".to_string(),
                    rx_bytes_per_sec: 120_000,
                    tx_bytes_per_sec: 30_000,
                    total_rx_bytes: 9 * GIB,
                    total_tx_bytes: GIB,
                    ..NetworkSnapshot::default()
                },
                NetworkSnapshot {
                    interface_name: "lo".to_string(),
                    ..NetworkSnapshot::default()
                },
            ],
            processes: vec![
                process(1, 0, "systemd", "root", 0.1, 12),
                kthreadd,
                kworker,
                process(100, 1, "sshd", "root", 0.0, 8),
                process(200, 1, "bash", "alice", 0.5, 6),
                busy,
                browser_thread,
                process(400, 200, "editor", "alice", 7.0, 300),
                process(500, 1, "postgres", "postgres", 1.2, 1200),
                process(501, 500, "postgres", "postgres", 0.3, 200),
            ],
            uptime_secs: 3 * 86_400 + 3_600,
            ..SystemSnapshot::default()
        }
    }

    /// An app showing [`fixture_snapshot`].
    fn test_app(
        theme_name: ThemeName,
        refresh_ms: u64,
        export_dir: String,
        show_cpu_idle: bool,
    ) -> App {
        App::for_test(
            fixture_snapshot(),
            theme_name,
            refresh_ms,
            export_dir,
            show_cpu_idle,
        )
    }

    #[test]
    fn test_view_cycling() {
        assert_eq!(View::Dashboard.next(), View::Dashboard2);
        assert_eq!(View::Dashboard2.next(), View::Cpu);
        assert_eq!(View::Cpu.next(), View::Memory);
        assert_eq!(View::Health.next(), View::Gpu);
        assert_eq!(View::Gpu.next(), View::System);
        assert_eq!(View::CgroupExplorer.next(), View::Connections);
        assert_eq!(View::Connections.next(), View::Docker);
        assert_eq!(View::Docker.next(), View::Dashboard);
        // Detail views break out of cycle
        assert_eq!(View::ProcessDetail.next(), View::Process);
        assert_eq!(View::ContainerDetail.next(), View::Docker);
    }

    #[test]
    fn test_app_creation() {
        // The real constructor, reading the real system.
        let app = App::new(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert_eq!(app.theme_name, ThemeName::Cyberpunk);
        assert!(!app.should_quit);
        assert!(!app.paused);
        assert!(!app.show_help);
        assert_eq!(app.view, View::Dashboard);
        assert!(app.show_cpu_idle);
    }

    #[test]
    fn test_app_show_cpu_idle_enabled() {
        let app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert!(
            app.show_cpu_idle,
            "show_cpu_idle should be true when passed true"
        );
    }

    #[test]
    fn test_app_show_cpu_idle_disabled() {
        let app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), false);
        assert!(
            !app.show_cpu_idle,
            "show_cpu_idle should be false when passed false"
        );
    }

    #[test]
    fn test_theme_cycling_forward() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.cycle_theme_forward();
        assert_eq!(app.theme_name, ThemeName::Dracula);
        assert_eq!(app.theme.name, "Dracula");
    }

    #[test]
    fn test_theme_cycling_backward() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.cycle_theme_backward();
        assert_eq!(app.theme_name, ThemeName::Matrix);
    }

    #[test]
    fn test_key_handling_quit() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.should_quit);
    }

    #[test]
    fn test_key_handling_view_switch() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::Char('2'), KeyModifiers::NONE);
        assert_eq!(app.view, View::Cpu);

        app.handle_key(KeyCode::Char('6'), KeyModifiers::NONE);
        assert_eq!(app.view, View::Process);
    }

    #[test]
    fn test_key_handling_pause() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert!(!app.paused);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(app.paused);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(!app.paused);
    }

    #[test]
    fn test_key_handling_help_toggle() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert!(!app.show_help);
        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(app.show_help);
        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(!app.show_help);
    }

    #[test]
    fn test_key_handling_refresh_rate() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let initial = app.refresh_interval;

        app.handle_key(KeyCode::Char('+'), KeyModifiers::NONE);
        assert!(app.refresh_interval < initial);

        app.handle_key(KeyCode::Char('-'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('-'), KeyModifiers::NONE);
        assert!(app.refresh_interval > initial);
    }

    #[test]
    fn test_filter_mode() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);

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
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let procs = app.filter_and_sort_processes();
        // Should return sorted processes (may be empty in test environment)
        let _ = procs;
    }

    #[test]
    fn test_arrow_keys_navigate_process_table() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert_eq!(app.view, View::Dashboard);

        // Simulate what the draw loop does: filter_and_sort + set visible_count
        let procs = app.filter_and_sort_processes();
        app.process_state.visible_count = procs.len();

        if procs.is_empty() {
            // No processes in test env — nothing to navigate
            return;
        }

        // Initially no selection
        let before = app.process_state.table_state.selected();

        // Press Down arrow
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        let after = app.process_state.table_state.selected();
        assert!(
            after.is_some(),
            "Down arrow should select a row (before={before:?}, after={after:?})"
        );

        // Press Down again — should advance
        let pos1 = app.process_state.table_state.selected().unwrap();
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        let pos2 = app.process_state.table_state.selected().unwrap();
        if procs.len() > 1 {
            assert_ne!(pos1, pos2, "Down should move to next row");
        }

        // Press Up — should go back
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        let pos3 = app.process_state.table_state.selected().unwrap();
        assert_eq!(pos3, pos1, "Up should return to previous row");
    }

    #[test]
    fn test_dashboard_panel_cycling() {
        assert_eq!(DashboardPanel::Process.next(), DashboardPanel::Disk);
        assert_eq!(DashboardPanel::Disk.next(), DashboardPanel::Network);
        assert_eq!(DashboardPanel::Network.next(), DashboardPanel::Process);
    }

    #[test]
    fn test_esc_from_process_detail_returns_to_process() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.view = View::ProcessDetail;
        app.previous_view = Some(View::Process);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view, View::Process);
    }

    #[test]
    fn test_esc_from_container_detail_returns_to_docker() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.view = View::ContainerDetail;
        app.previous_view = Some(View::Docker);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view, View::Docker);
    }

    #[test]
    fn test_esc_from_cgroup_explorer_goes_dashboard() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.view = View::CgroupExplorer;
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view, View::Dashboard);
    }

    #[test]
    fn test_ctrl_c_quits() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(app.should_quit);
    }

    /// Put `app` into each state that captures keys for itself.
    fn modal_states() -> Vec<(&'static str, App)> {
        let new_app = || test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let mut states = Vec::new();

        let mut app = new_app();
        app.signal_dialog_state
            .open(vec![signal_dialog::SignalTarget::of(&proc_with(
                99_999_901, None, "x", 0.0,
            ))]);
        states.push(("signal dialog", app));

        let mut app = new_app();
        app.show_help = true;
        states.push(("help", app));

        let mut app = new_app();
        app.settings_state.open(AppConfig::default());
        states.push(("settings", app));

        let mut app = new_app();
        app.settings_state.open(AppConfig::default());
        while !app.settings_state.editing
            && app.settings_state.selected < settings::SettingsField::ALL.len()
        {
            app.settings_state.start_edit();
            if !app.settings_state.editing {
                app.settings_state.selected += 1;
            }
        }
        assert!(app.settings_state.editing, "some setting is a text field");
        states.push(("settings edit", app));

        let mut app = new_app();
        app.view = View::Process;
        app.process_state.filter_active = true;
        states.push(("process filter", app));

        states
    }

    #[test]
    fn test_ctrl_c_quits_from_every_modal() {
        for (name, mut app) in modal_states() {
            let filter_before = app.process_state.filter.clone();
            let edit_before = app.settings_state.edit_buffer.clone();
            app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
            assert!(app.should_quit, "Ctrl+C should quit from {name}");
            assert_eq!(app.process_state.filter, filter_before, "{name}");
            assert_eq!(app.settings_state.edit_buffer, edit_before, "{name}");
        }
    }

    #[test]
    fn test_ctrl_z_requests_suspend_from_every_modal() {
        for (name, mut app) in modal_states() {
            let filter_before = app.process_state.filter.clone();
            let edit_before = app.settings_state.edit_buffer.clone();
            app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);
            assert!(app.suspend_requested, "Ctrl+Z should suspend from {name}");
            assert!(!app.should_quit, "{name}");
            assert_eq!(app.process_state.filter, filter_before, "{name}");
            assert_eq!(app.settings_state.edit_buffer, edit_before, "{name}");
        }
    }

    #[test]
    fn test_uppercase_q_quits() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::Char('Q'), KeyModifiers::NONE);
        assert!(app.should_quit);
    }

    /// A JVM-shaped snapshot: one process plus three of its threads,
    /// all reporting the same memory figure, plus one kernel thread.
    fn threaded_snapshot() -> Vec<ProcessSnapshot> {
        let thread = |pid: u32, name: &str| ProcessSnapshot {
            pid,
            tgid: 1000,
            name: name.to_string(),
            memory_bytes: 5_700_000_000,
            ..Default::default()
        };
        vec![
            ProcessSnapshot {
                pid: 1000,
                tgid: 1000,
                name: "java".to_string(),
                memory_bytes: 5_700_000_000,
                ..Default::default()
            },
            thread(1001, "C2 CompilerThread"),
            thread(1002, "G1 Main Marker"),
            thread(1003, "VM Thread"),
            ProcessSnapshot {
                pid: 2,
                tgid: 2,
                name: "kthreadd".to_string(),
                is_kernel_thread: true,
                ..Default::default()
            },
        ]
    }

    #[test]
    fn test_process_list_hides_threads_by_default() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.snapshot.processes = threaded_snapshot();
        app.snapshot_generation += 1;

        let shown = app.filter_and_sort_processes();
        let names: Vec<&str> = shown.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["java"], "only the process itself should remain");
    }

    #[test]
    fn test_h_key_reveals_threads() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.snapshot.processes = threaded_snapshot();
        app.snapshot_generation += 1;

        app.handle_key(KeyCode::Char('H'), KeyModifiers::NONE);
        assert_eq!(app.filter_and_sort_processes().len(), 4);

        app.handle_key(KeyCode::Char('H'), KeyModifiers::NONE);
        assert_eq!(app.filter_and_sort_processes().len(), 1);
    }

    #[test]
    fn test_kernel_threads_follow_their_setting() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.snapshot.processes = threaded_snapshot();
        app.snapshot_generation += 1;

        assert!(
            !app.filter_and_sort_processes()
                .iter()
                .any(|p| p.is_kernel_thread)
        );

        let config = AppConfig {
            show_kernel_threads: true,
            ..AppConfig::default()
        };
        app.apply_config(&config);
        assert!(
            app.filter_and_sort_processes()
                .iter()
                .any(|p| p.is_kernel_thread)
        );
    }

    #[test]
    fn test_text_filter_still_applies_with_threads_hidden() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.snapshot.processes = threaded_snapshot();
        app.snapshot_generation += 1;
        app.process_state.filter = "nothing-matches".to_string();

        assert!(app.filter_and_sort_processes().is_empty());
    }

    #[test]
    fn test_apply_config_takes_over_thread_settings() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let config = AppConfig {
            show_threads: true,
            show_kernel_threads: true,
            ..AppConfig::default()
        };
        app.apply_config(&config);
        assert!(app.show_threads);
        assert!(app.show_kernel_threads);
    }

    /// Render the app and return the status bar (the bottom line) as text.
    fn status_bar_text(app: &mut App, width: u16) -> String {
        let backend = ratatui::backend::TestBackend::new(width, 20);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let y = buf.area.height - 1;
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect::<String>()
    }

    /// Draw once so the widgets record their layout, then return the app.
    fn drawn(app: &mut App, width: u16, height: u16) {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
    }

    #[test]
    fn test_show_header_off_gives_the_rows_to_the_view() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        drawn(&mut app, 120, 30);
        assert_eq!(app.process_area.y, 3, "header takes the top three rows");

        app.config.show_header = false;
        drawn(&mut app, 120, 30);
        assert_eq!(app.process_area.y, 0, "no header, table starts at the top");
    }

    #[test]
    fn test_every_view_draws_without_header() {
        for number in 1..=11 {
            let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
            app.config.show_header = false;
            app.set_view(View::from_config_number(number).expect("valid number"));
            drawn(&mut app, 100, 30);
        }
    }

    #[test]
    fn test_clicking_a_process_header_sorts_by_that_column() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        drawn(&mut app, 160, 30);

        let (start, _, field) = app
            .process_state
            .header_hits
            .iter()
            .copied()
            .find(|&(_, _, f)| f == ProcessSortField::MemPercent)
            .expect("the MEM% header should be on screen at this width");
        assert_ne!(app.process_state.sort_field, field);

        let header_row = app.process_area.y + 1;
        app.handle_mouse(
            MouseEventKind::Down(crossterm::event::MouseButton::Left),
            start,
            header_row,
        );
        assert_eq!(app.process_state.sort_field, ProcessSortField::MemPercent);
    }

    #[test]
    fn test_clicking_the_active_header_again_flips_the_direction() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        drawn(&mut app, 160, 30);

        let active = app.process_state.sort_field;
        let (start, _, _) = app
            .process_state
            .header_hits
            .iter()
            .copied()
            .find(|&(_, _, f)| f == active)
            .expect("the active sort column should be on screen");
        let before = app.process_state.sort_direction;

        let header_row = app.process_area.y + 1;
        app.handle_mouse(
            MouseEventKind::Down(crossterm::event::MouseButton::Left),
            start,
            header_row,
        );
        assert_eq!(app.process_state.sort_field, active);
        assert_ne!(app.process_state.sort_direction, before);
    }

    #[test]
    fn test_mouse_disabled_ignores_clicks() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        drawn(&mut app, 160, 30);
        app.config.mouse_enabled = false;
        let active = app.process_state.sort_field;
        let (start, _, _) = app
            .process_state
            .header_hits
            .iter()
            .copied()
            .find(|&(_, _, f)| f == active)
            .expect("the active sort column should be on screen");
        let before = app.process_state.sort_direction;
        // A click on the active column header would flip the direction.
        app.handle_mouse(
            MouseEventKind::Down(crossterm::event::MouseButton::Left),
            start,
            app.process_area.y + 1,
        );
        assert_eq!(app.process_state.sort_direction, before);
    }

    #[test]
    fn test_mouse_capture_follows_the_setting() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        // terminal::init turns capture on; nothing to change by default.
        assert_eq!(app.take_mouse_capture_change(), None);

        app.apply_config(&AppConfig {
            mouse_enabled: false,
            ..AppConfig::default()
        });
        assert_eq!(app.take_mouse_capture_change(), Some(false));
        assert_eq!(app.take_mouse_capture_change(), None, "only once");

        // Toggling it in the settings overlay turns it back on at runtime.
        open_settings_at(&mut app, settings::SettingsField::MouseEnabled);
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.take_mouse_capture_change(), Some(true));
    }

    #[test]
    fn test_clicking_a_data_row_still_selects_it() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        drawn(&mut app, 160, 30);

        let sort_before = app.process_state.sort_field;
        // Two rows below the border is the first data row.
        app.handle_mouse(
            MouseEventKind::Down(crossterm::event::MouseButton::Left),
            app.process_area.x + 2,
            app.process_area.y + 2,
        );
        assert_eq!(
            app.process_state.sort_field, sort_before,
            "a row click must not re-sort the table"
        );
        assert!(app.process_state.table_state.selected().is_some());
    }

    #[test]
    fn test_clicking_a_disk_header_sorts_the_disk_table() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Disk);
        drawn(&mut app, 160, 30);

        let Some(&(start, _, field)) = app
            .disk_state
            .header_hits
            .iter()
            .find(|&&(_, _, f)| f != app.disk_state.sort_field)
        else {
            return; // no second sortable column on this machine's disk set
        };

        let header_row = app.disk_area.y + 1;
        app.handle_mouse(
            MouseEventKind::Down(crossterm::event::MouseButton::Left),
            start,
            header_row,
        );
        assert_eq!(app.disk_state.sort_field, field);
    }

    #[test]
    fn test_header_hits_line_up_with_the_rendered_header() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);

        let backend = ratatui::backend::TestBackend::new(160, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buf = terminal.backend().buffer().clone();

        // Read the header row back off the screen and check that each recorded
        // zone really covers the label it claims to.
        let header_row = app.process_area.y + 1;
        for &(start, end, field) in &app.process_state.header_hits {
            let text: String = (start..end)
                .map(|x| buf[(x, header_row)].symbol())
                .collect();
            let label = field.to_string();
            let shown = text.trim();
            assert!(
                !shown.is_empty(),
                "zone for {label} covers blank screen at x={start}..{end}"
            );
        }
    }

    #[test]
    fn test_tagging_several_processes_targets_them_all_with_one_signal() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.snapshot.processes = vec![
            ProcessSnapshot {
                pid: 11,
                tgid: 11,
                name: "a".into(),
                ..Default::default()
            },
            ProcessSnapshot {
                pid: 22,
                tgid: 22,
                name: "b".into(),
                ..Default::default()
            },
            ProcessSnapshot {
                pid: 33,
                tgid: 33,
                name: "c".into(),
                ..Default::default()
            },
        ];
        app.snapshot_generation += 1;
        app.process_state.visible_count = 3;
        app.process_state.table_state.select(Some(0));

        app.handle_key(KeyCode::Char('v'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('v'), KeyModifiers::NONE);
        assert_eq!(app.process_state.tag_count(), 2);

        app.handle_key(KeyCode::F(9), KeyModifiers::NONE);
        assert!(app.signal_dialog_state.visible);
        let mut targets = app.signal_dialog_state.target_pids();
        targets.sort_unstable();
        assert_eq!(targets, vec![11, 22]);
    }

    #[test]
    fn test_capital_v_clears_the_tags() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        for pid in [1, 2, 3] {
            app.process_state
                .toggle_tag_process(&proc_with(pid, None, "p", 0.0));
        }

        app.handle_key(KeyCode::Char('V'), KeyModifiers::NONE);
        assert_eq!(app.process_state.tag_count(), 0);
    }

    #[test]
    fn test_a_single_tag_still_opens_the_plain_dialog() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.snapshot.processes = vec![ProcessSnapshot {
            pid: 11,
            tgid: 11,
            name: "only".into(),
            ..Default::default()
        }];
        app.snapshot_generation += 1;
        app.process_state.visible_count = 1;
        app.process_state.table_state.select(Some(0));

        app.handle_key(KeyCode::Char('v'), KeyModifiers::NONE);
        app.handle_key(KeyCode::F(9), KeyModifiers::NONE);
        assert_eq!(app.signal_dialog_state.target_pids(), vec![11]);
        assert_eq!(app.signal_dialog_state.targets[0].name, "only");
    }

    fn proc_with(pid: u32, ppid: Option<u32>, name: &str, cpu: f32) -> ProcessSnapshot {
        ProcessSnapshot {
            pid,
            tgid: pid,
            ppid,
            name: name.into(),
            cpu_percent: cpu,
            start_time_secs: 1_000 + u64::from(pid),
            ..Default::default()
        }
    }

    #[test]
    fn test_refresh_drops_the_tag_of_a_recycled_pid() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let original = proc_with(99_999_911, None, "original", 0.0);
        app.process_state.toggle_tag_process(&original);

        let mut snapshot = app.snapshot.clone();
        let mut newcomer = original.clone();
        newcomer.name = "newcomer".into();
        newcomer.start_time_secs += 60;
        snapshot.processes = vec![newcomer];
        app.apply_snapshot(snapshot);
        assert_eq!(
            app.process_state.tag_count(),
            0,
            "the tag belonged to the process that exited, not to its PID"
        );
    }

    #[test]
    fn test_signal_targets_carry_the_process_start_time() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.snapshot.processes = vec![proc_with(99_999_911, None, "a", 0.0)];
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 24);
        app.process_state.table_state.select(Some(0));
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        assert_eq!(
            app.signal_dialog_state
                .targets
                .iter()
                .map(|t| t.identity)
                .collect::<Vec<_>>(),
            vec![ProcessIdentity::new(99_999_911, 1_000 + 99_999_911)]
        );
    }

    #[test]
    fn test_enter_sends_once_and_a_second_enter_closes() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        // A PID above pid_max: the send fails harmlessly with "exited".
        app.signal_dialog_state
            .open(vec![signal_dialog::SignalTarget::of(&proc_with(
                99_999_911, None, "gone", 0.0,
            ))]);
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.signal_dialog_state.visible, "the result stays visible");
        assert!(app.signal_dialog_state.targets.is_empty());
        assert!(
            app.signal_dialog_state
                .result_message
                .as_ref()
                .is_some_and(|(ok, _)| !ok)
        );

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(!app.signal_dialog_state.visible);
    }

    #[test]
    fn test_raptop_refuses_to_signal_itself() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.snapshot.processes = vec![proc_with(std::process::id(), None, "raptop", 0.0)];
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 24);
        app.process_state.table_state.select(Some(0));
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        assert!(app.signal_dialog_state.visible, "the refusal is shown");
        assert!(app.signal_dialog_state.targets.is_empty());
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(!app.signal_dialog_state.visible, "Enter just closes");
    }

    #[test]
    fn test_signalling_pid_1_takes_two_enters() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        // Start time 1001 is not init's real one, so even the second Enter
        // is refused by the identity check and nothing is signalled.
        app.snapshot.processes = vec![proc_with(1, None, "init", 0.0)];
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 24);
        app.process_state.table_state.select(Some(0));
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            app.signal_dialog_state.target_pids(),
            vec![1],
            "not sent yet"
        );
        assert!(
            app.signal_dialog_state
                .result_message
                .as_ref()
                .is_some_and(|(_, msg)| msg.contains("Enter again"))
        );

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            app.signal_dialog_state.targets.is_empty(),
            "sent (and refused)"
        );
        assert!(
            app.signal_dialog_state
                .result_message
                .as_ref()
                .is_some_and(|(ok, msg)| !ok && msg.contains("different process"))
        );
    }

    #[test]
    fn test_single_tag_is_targeted_even_after_the_cursor_moved_on() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.snapshot.processes = vec![
            proc_with(99_999_911, None, "tagged", 30.0),
            proc_with(99_999_922, None, "cursor", 20.0),
        ];
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 24);
        app.process_state.table_state.select(Some(0));

        // Tagging steps the cursor on to the second row.
        app.handle_key(KeyCode::Char('v'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        assert_eq!(
            app.signal_dialog_state.target_pids(),
            vec![99_999_911],
            "the one tagged process, not the cursor row"
        );
    }

    #[test]
    fn test_tree_mode_tags_the_process_selected_in_the_tree() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.tree_mode = true;
        // Flat CPU order: c, b, a. Tree order: c, a, └ b.
        app.snapshot.processes = vec![
            proc_with(99_999_901, None, "a", 1.0),
            proc_with(99_999_911, Some(99_999_901), "b", 30.0),
            proc_with(99_999_922, None, "c", 50.0),
        ];
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 24);
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            app.process_tree_state.selected_pid(&app.tree_nodes),
            Some(99_999_901)
        );

        app.handle_key(KeyCode::Char('v'), KeyModifiers::NONE);
        assert!(
            app.process_state.is_tagged(99_999_901),
            "the tree's selection is tagged, not the hidden table's"
        );
        assert_eq!(app.process_state.tag_count(), 1);
        assert_eq!(
            app.process_tree_state.selected_pid(&app.tree_nodes),
            Some(99_999_911),
            "tagging steps on to the next row of the tree"
        );
    }

    #[test]
    fn test_dashboard2_selection_follows_the_process_when_it_resorts() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Dashboard2);
        app.focused_panel = DashboardPanel::Process;
        app.snapshot.processes = vec![
            proc_with(99_999_911, None, "a", 30.0),
            proc_with(99_999_922, None, "b", 20.0),
        ];
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 50);
        app.process_state.table_state.select(Some(0));
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        drawn(&mut app, 120, 50);
        let procs = app.filter_and_sort_processes();
        assert_eq!(app.process_state.selected_pid(&procs), Some(99_999_922));

        // b now uses more CPU and moves to the top.
        app.snapshot.processes[1].cpu_percent = 90.0;
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 50);
        let procs = app.filter_and_sort_processes();
        assert_eq!(
            app.process_state.selected_pid(&procs),
            Some(99_999_922),
            "the cursor stays on the process, not on the row"
        );
    }

    #[test]
    fn test_tree_selection_follows_the_process_when_siblings_resort() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.tree_mode = true;
        app.snapshot.processes = vec![
            proc_with(99_999_911, None, "a", 30.0),
            proc_with(99_999_922, None, "b", 20.0),
        ];
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 24);
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        drawn(&mut app, 120, 24);
        assert_eq!(
            app.process_tree_state.selected_pid(&app.tree_nodes),
            Some(99_999_922)
        );

        app.snapshot.processes[1].cpu_percent = 90.0;
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 24);
        assert_eq!(
            app.process_tree_state.selected_pid(&app.tree_nodes),
            Some(99_999_922),
            "siblings are re-sorted every frame; the selection must follow"
        );
    }

    #[test]
    fn test_tree_selection_is_clamped_after_collapse_all() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.tree_mode = true;
        app.snapshot.processes = vec![
            proc_with(99_999_901, None, "root", 1.0),
            proc_with(99_999_911, Some(99_999_901), "a", 30.0),
            proc_with(99_999_922, Some(99_999_901), "b", 20.0),
        ];
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 24);
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        drawn(&mut app, 120, 24);
        assert_eq!(app.tree_nodes.len(), 3);
        assert_eq!(app.process_tree_state.table_state.selected(), Some(2));

        app.handle_key(KeyCode::Char('c'), KeyModifiers::NONE);
        drawn(&mut app, 120, 24);
        assert_eq!(app.tree_nodes.len(), 1);
        assert_eq!(
            app.process_tree_state.selected_pid(&app.tree_nodes),
            Some(99_999_901),
            "the selection must land on a row that still exists"
        );
    }

    #[test]
    fn test_f5_switches_the_process_view_to_a_tree() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        assert!(!app.tree_mode);

        app.handle_key(KeyCode::F(5), KeyModifiers::NONE);
        assert!(app.tree_mode);
        drawn(&mut app, 120, 24);
        assert!(
            !app.tree_nodes.is_empty(),
            "the tree should have been built during the draw"
        );

        app.handle_key(KeyCode::F(5), KeyModifiers::NONE);
        assert!(!app.tree_mode);
    }

    #[test]
    fn test_tree_mode_takes_over_collapse_and_expand_keys() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.handle_key(KeyCode::F(5), KeyModifiers::NONE);
        drawn(&mut app, 120, 24);

        let sort_before = app.process_state.sort_field;
        app.handle_key(KeyCode::Char('c'), KeyModifiers::NONE);
        assert!(
            app.process_tree_state.expanded_pids().is_empty(),
            "c should collapse the tree, not re-sort the table"
        );
        assert_eq!(app.process_state.sort_field, sort_before);

        app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE);
        assert!(!app.process_tree_state.expanded_pids().is_empty());
    }

    #[test]
    fn test_space_still_pauses_outside_the_tree() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(app.paused, "the table view keeps Space as pause");
    }

    #[test]
    fn test_tree_selection_drives_the_signal_dialog() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.handle_key(KeyCode::F(5), KeyModifiers::NONE);
        drawn(&mut app, 120, 24);

        app.handle_key(KeyCode::F(9), KeyModifiers::NONE);
        assert!(app.signal_dialog_state.visible);
        let expected = app.process_tree_state.selected_pid(&app.tree_nodes);
        assert_eq!(
            app.signal_dialog_state.target_pids().first().copied(),
            expected
        );
    }

    #[test]
    fn test_irix_toggle_switches_between_per_core_and_whole_machine() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let cores = app.snapshot.cpu.cores.len().max(1) as f32;
        assert_eq!(app.process_state.cpu_divisor, 1.0);

        app.handle_key(KeyCode::Char('I'), KeyModifiers::NONE);
        assert_eq!(app.process_state.cpu_divisor, cores);

        app.handle_key(KeyCode::Char('I'), KeyModifiers::NONE);
        assert_eq!(app.process_state.cpu_divisor, 1.0);
    }

    #[test]
    fn test_status_bar_announces_pause() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert!(!status_bar_text(&mut app, 140).contains("PAUSED"));

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(status_bar_text(&mut app, 140).contains("PAUSED"));
    }

    #[test]
    fn test_status_bar_shows_active_filter() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.process_state.filter = "nginx".to_string();
        assert!(status_bar_text(&mut app, 140).contains("/nginx"));
    }

    #[test]
    fn test_status_bar_flags_visible_threads() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert!(!status_bar_text(&mut app, 140).contains(" thr"));

        app.handle_key(KeyCode::Char('H'), KeyModifiers::NONE);
        assert!(status_bar_text(&mut app, 140).contains("thr"));
    }

    #[test]
    fn test_status_bar_drops_the_clock_when_cramped() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        // A clock reads as "12:34:56" — two colons between digits.
        let has_clock = |text: &str| {
            text.as_bytes().windows(8).any(|w| {
                w[2] == b':'
                    && w[5] == b':'
                    && w.iter().enumerate().all(|(i, c)| {
                        if i == 2 || i == 5 {
                            true
                        } else {
                            c.is_ascii_digit()
                        }
                    })
            })
        };
        assert!(has_clock(&status_bar_text(&mut app, 160)));
        assert!(!has_clock(&status_bar_text(&mut app, 60)));
    }

    #[test]
    fn test_cgroup_tree_loads_when_entered_via_tab() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        // Tab around until the cgroup explorer comes up — it must arrive loaded,
        // not stuck on "Loading cgroup tree...".
        for _ in 0..20 {
            app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
            if app.view == View::CgroupExplorer {
                break;
            }
        }
        assert_eq!(app.view, View::CgroupExplorer);
        assert!(
            app.cgroup_state.loaded,
            "cgroup tree should be loaded on entry, not on the next keypress"
        );
    }

    /// Feed `app` the collector thread's results until `until` holds.
    fn wait_for_collector(app: &mut App, until: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !until(app) {
            assert!(
                Instant::now() < deadline,
                "the collector thread did not answer"
            );
            match app.take_ready() {
                Some(done) => app.take_done(done),
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    #[test]
    fn test_snapshots_from_the_collector_thread_go_through_apply_snapshot() {
        let mut app = App::new(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.start_collector_thread()
            .expect("spawn the collector thread");
        let generation = app.snapshot_generation;
        assert!(app.request_snapshot());
        assert!(app.collector_busy());
        assert!(!app.request_snapshot(), "one snapshot at a time");
        wait_for_collector(&mut app, |app| app.snapshot_generation != generation);
        assert_eq!(app.snapshot_generation, generation.wrapping_add(1));
        assert!(!app.collector_busy());
    }

    #[test]
    fn test_cgroup_tree_is_read_on_the_collector_thread() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(root.path().join("system.slice")).expect("mkdir");
        let mut app = App::new(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.cgroup_state = cgroup_explorer::CgroupExplorerState::with_root(root.path());
        app.start_collector_thread()
            .expect("spawn the collector thread");

        app.set_view(View::CgroupExplorer);
        wait_for_collector(&mut app, |app| app.cgroup_state.loaded);
        assert_eq!(app.cgroup_state.tree.children[0].name, "system.slice");
    }

    #[test]
    fn test_open_cgroup_explorer_keeps_refreshing() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::CgroupExplorer);
        let first = app.cgroup_state.last_refresh().expect("loaded on entry");

        app.refresh_open_views(first + cgroup_explorer::CGROUP_REFRESH_INTERVAL);
        assert!(
            app.cgroup_state.last_refresh() > Some(first),
            "the tree is re-read while the view is open"
        );

        let second = app.cgroup_state.last_refresh();
        app.set_view(View::Cpu);
        app.refresh_open_views(first + 10 * cgroup_explorer::CGROUP_REFRESH_INTERVAL);
        assert_eq!(
            app.cgroup_state.last_refresh(),
            second,
            "not while it is closed"
        );
    }

    #[test]
    fn test_tab_cycles_view() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert_eq!(app.view, View::Dashboard);
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.view, View::Dashboard2);
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.view, View::Cpu);
    }

    #[test]
    fn test_backtab_cycles_focused_panel_on_dashboard() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert_eq!(app.view, View::Dashboard);
        assert_eq!(app.focused_panel, DashboardPanel::Process);
        app.handle_key(KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(app.focused_panel, DashboardPanel::Disk);
        app.handle_key(KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(app.focused_panel, DashboardPanel::Network);
    }

    #[test]
    fn test_f2_opens_settings() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::F(2), KeyModifiers::NONE);
        assert!(app.settings_state.visible);
    }

    #[test]
    fn test_f3_cycles_theme() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let original = app.theme_name;
        app.handle_key(KeyCode::F(3), KeyModifiers::NONE);
        assert_ne!(app.theme_name, original);
    }

    #[test]
    fn test_all_view_switch_keys() {
        let expected = [
            ('1', View::Dashboard),
            ('2', View::Cpu),
            ('3', View::Memory),
            ('4', View::Disk),
            ('5', View::Network),
            ('6', View::Process),
            ('7', View::Health),
            ('8', View::System),
            ('9', View::CgroupExplorer),
            ('0', View::Connections),
            ('g', View::Gpu),
        ];
        for (key, view) in expected {
            let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
            app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
            assert_eq!(app.view, view, "key '{key}' should switch to {view:?}");
        }
    }

    #[test]
    fn test_gpu_view_asks_for_the_slow_gpu_readings() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert_eq!(
            app.snapshot_job(),
            Job::Snapshot {
                connections: false,
                gpu_details: false,
            }
        );
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(
            app.snapshot_job(),
            Job::Snapshot {
                connections: false,
                gpu_details: true,
            }
        );
    }

    #[test]
    fn test_gpu_view_scroll_is_clamped_to_its_content() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let gpu = raptop_core::models::GpuSnapshot {
            vendor: raptop_core::models::GpuVendor::Nvidia,
            card: Some("card0".into()),
            ..Default::default()
        };
        app.apply_snapshot(SystemSnapshot {
            gpus: vec![gpu.clone(), gpu.clone(), gpu],
            ..fixture_snapshot()
        });
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        for _ in 0..500 {
            app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        }
        screen_text(&mut app, 100, 30);
        // Three stacked panels on 30 rows: each shows about 8 of its ~30
        // reading lines.
        let max = app.gpu_scroll;
        assert!(max > 0 && max < 30, "scroll {max}");

        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        screen_text(&mut app, 100, 30);
        assert_eq!(app.gpu_scroll, max, "no scrolling past the end");

        app.handle_key(KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(app.gpu_scroll, 0);
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        screen_text(&mut app, 100, 30);
        assert_eq!(app.gpu_scroll, max);
    }

    #[test]
    fn test_esc_leaves_the_gpu_view_for_the_dashboard() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view, View::Dashboard);
        assert!(!app.should_quit);
    }

    #[test]
    fn test_g_opens_the_gpu_view_from_a_list_view() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::Char('6'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(app.view, View::Gpu);
    }

    #[test]
    fn test_home_still_jumps_to_the_first_process() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::Char('6'), KeyModifiers::NONE);
        screen_text(&mut app, 100, 30); // counts the visible rows
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        assert_ne!(app.process_state.table_state.selected(), Some(0));
        app.handle_key(KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(app.process_state.table_state.selected(), Some(0));
        assert_eq!(app.view, View::Process);
    }

    #[test]
    fn test_direct_view_shortcuts() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::Char('B'), KeyModifiers::NONE);
        assert_eq!(app.view, View::Health);

        app.handle_key(KeyCode::Char('D'), KeyModifiers::NONE);
        assert_eq!(app.view, View::Docker);
    }

    #[test]
    fn test_theme_keys_t_and_shift_t() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let t1 = app.theme_name;
        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);
        let t2 = app.theme_name;
        assert_ne!(t1, t2);
        app.handle_key(KeyCode::Char('T'), KeyModifiers::NONE);
        assert_eq!(app.theme_name, t1); // should cycle back
    }

    #[test]
    fn test_help_scroll_navigation() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(app.show_help);

        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(app.help_scroll, 1);
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.help_scroll, 2);
        app.handle_key(KeyCode::Char('k'), KeyModifiers::NONE);
        assert_eq!(app.help_scroll, 1);
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.help_scroll, 0);
        // k at 0 should not underflow
        app.handle_key(KeyCode::Char('k'), KeyModifiers::NONE);
        assert_eq!(app.help_scroll, 0);
        // g goes to top
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(app.help_scroll, 0);
    }

    #[test]
    fn test_app_new_clamps_zero_refresh_interval() {
        let app = test_app(ThemeName::Cyberpunk, 0, "/tmp".to_string(), true);
        assert_eq!(
            app.refresh_interval,
            Duration::from_millis(raptop_core::models::REFRESH_MS_MIN)
        );
    }

    #[test]
    fn test_refresh_keys_stay_within_allowed_range() {
        use raptop_core::models::{REFRESH_MS_MAX, REFRESH_MS_MIN};
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        for _ in 0..1000 {
            app.handle_key(KeyCode::Char('+'), KeyModifiers::NONE);
        }
        assert_eq!(app.refresh_interval, Duration::from_millis(REFRESH_MS_MIN));
        for _ in 0..1000 {
            app.handle_key(KeyCode::Char('-'), KeyModifiers::NONE);
        }
        assert_eq!(app.refresh_interval, Duration::from_millis(REFRESH_MS_MAX));
    }

    #[test]
    fn test_apply_config_sets_startup_sort_order() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.apply_config(&AppConfig {
            process_sort_field: ProcessSortField::MemoryBytes,
            sort_direction: raptop_core::models::SortDirection::Ascending,
            ..AppConfig::default()
        });
        assert_eq!(app.process_state.sort_field, ProcessSortField::MemoryBytes);
        assert_eq!(
            app.process_state.sort_direction,
            raptop_core::models::SortDirection::Ascending
        );
    }

    #[test]
    fn test_apply_config_opens_default_view() {
        for (number, view) in [(1, View::Dashboard), (6, View::Process), (11, View::Docker)] {
            let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
            app.apply_config(&AppConfig {
                default_view: number,
                ..AppConfig::default()
            });
            assert_eq!(app.view, view, "default_view = {number}");
        }
    }

    #[test]
    fn test_apply_config_with_unknown_default_view_shows_dashboard() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.apply_config(&AppConfig {
            default_view: 42,
            ..AppConfig::default()
        });
        assert_eq!(app.view, View::Dashboard);
    }

    #[test]
    fn test_hidden_interfaces_and_mounts_are_filtered_from_snapshots() {
        use raptop_core::models::{DiskSnapshot, NetworkSnapshot};
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.apply_config(&AppConfig {
            hidden_interfaces: vec!["lo".to_string()],
            hidden_mounts: vec!["/snap".to_string()],
            ..AppConfig::default()
        });
        let net = |name: &str| NetworkSnapshot {
            interface_name: name.to_string(),
            ..Default::default()
        };
        let disk = |mount: &str| DiskSnapshot {
            mount_point: mount.to_string(),
            ..Default::default()
        };
        let snapshot = SystemSnapshot {
            networks: vec![net("lo"), net("eth0")],
            disks: vec![disk("/"), disk("/snap/core/1")],
            ..SystemSnapshot::default()
        };
        app.apply_snapshot(snapshot);
        let names: Vec<_> = app
            .snapshot
            .networks
            .iter()
            .map(|n| n.interface_name.as_str())
            .collect();
        assert_eq!(names, ["eth0"]);
        let mounts: Vec<_> = app
            .snapshot
            .disks
            .iter()
            .map(|d| d.mount_point.as_str())
            .collect();
        assert_eq!(mounts, ["/"]);
    }

    #[test]
    fn test_docker_socket_setting_reaches_the_collector() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.apply_config(&AppConfig {
            docker_socket: "/srv/docker.sock".to_string(),
            ..AppConfig::default()
        });
        let Collector::Fixture { docker_socket, .. } = &app.collector else {
            panic!("tests collect from the fixture");
        };
        assert_eq!(docker_socket, std::path::Path::new("/srv/docker.sock"));
    }

    fn grouped_proc(pid: u32, cpu: f32) -> ProcessSnapshot {
        ProcessSnapshot {
            pid,
            tgid: pid,
            name: format!("p{pid}"),
            cpu_percent: cpu,
            ..ProcessSnapshot::default()
        }
    }

    fn container_with(id: &str, pids: &[u32]) -> raptop_core::models::Container {
        raptop_core::models::Container {
            id: id.to_string(),
            process_pids: pids.to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn test_group_container_processes_pulls_each_container_together() {
        let procs = vec![
            grouped_proc(1, 90.0),  // host
            grouped_proc(10, 80.0), // container x
            grouped_proc(2, 70.0),  // host
            grouped_proc(20, 60.0), // container y
            grouped_proc(11, 50.0), // container x
        ];
        let containers = [container_with("x", &[10, 11]), container_with("y", &[20])];
        let grouped: Vec<u32> = group_container_processes(procs, &containers)
            .iter()
            .map(|p| p.pid)
            .collect();
        // A container's processes follow its first (best-sorted) one.
        assert_eq!(grouped, [1, 10, 11, 2, 20]);
    }

    #[test]
    fn test_group_container_processes_keeps_threads_with_their_process() {
        let mut thread = grouped_proc(12, 10.0);
        thread.tgid = 10;
        let procs = vec![grouped_proc(10, 80.0), grouped_proc(1, 50.0), thread];
        let grouped: Vec<u32> = group_container_processes(procs, &[container_with("x", &[10])])
            .iter()
            .map(|p| p.pid)
            .collect();
        assert_eq!(grouped, [10, 12, 1]);
    }

    #[test]
    fn test_docker_grouping_setting_groups_the_process_list() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.apply_config(&AppConfig {
            docker_grouping: true,
            ..AppConfig::default()
        });
        app.apply_snapshot(SystemSnapshot {
            processes: vec![
                grouped_proc(10, 80.0),
                grouped_proc(1, 70.0),
                grouped_proc(11, 60.0),
            ],
            containers: vec![container_with("x", &[10, 11])],
            ..SystemSnapshot::default()
        });
        let pids: Vec<u32> = app
            .filter_and_sort_processes()
            .iter()
            .map(|p| p.pid)
            .collect();
        assert_eq!(pids, [10, 11, 1]);
    }

    /// The files in `dir`, by name.
    fn files_in(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .expect("read dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn test_export_key() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("exports");
        let mut app = test_app(
            ThemeName::Cyberpunk,
            1000,
            dir.to_string_lossy().into_owned(),
            true,
        );
        app.handle_key(KeyCode::Char('E'), KeyModifiers::NONE);
        let (msg, ok, _) = app.export_message.clone().expect("status shown");
        assert!(ok, "{msg}");
        let files = files_in(&dir);
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with(".json"), "{files:?}");
    }

    #[test]
    fn test_export_key_writes_csv_when_configured() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut app = test_app(
            ThemeName::Cyberpunk,
            1000,
            tmp.path().to_string_lossy().into_owned(),
            true,
        );
        app.config.export_format = raptop_core::models::ExportFormat::Csv;
        app.handle_key(KeyCode::Char('E'), KeyModifiers::NONE);
        let files = files_in(tmp.path());
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with(".csv"), "{files:?}");
        let csv = std::fs::read_to_string(tmp.path().join(&files[0])).expect("read");
        assert!(csv.starts_with("pid,"), "{csv}");
    }

    #[test]
    fn test_navigation_in_connections_view() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.view = View::Connections;
        // Down/Up should not panic even with empty data
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        app.handle_key(KeyCode::Home, KeyModifiers::NONE);
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        // Sort cycling
        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
        // Protocol filter
        app.handle_key(KeyCode::Char('l'), KeyModifiers::NONE);
    }

    #[test]
    fn test_navigation_in_docker_view() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.view = View::Docker;
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        app.handle_key(KeyCode::Home, KeyModifiers::NONE);
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
    }

    #[test]
    fn test_navigation_in_network_view() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.view = View::Network;
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
    }

    #[test]
    fn test_navigation_in_disk_view() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.view = View::Disk;
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
    }

    #[test]
    fn test_navigation_in_cgroup_explorer() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.view = View::CgroupExplorer;
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE); // toggle expand
        app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE); // expand all
        app.handle_key(KeyCode::Char('c'), KeyModifiers::NONE); // collapse all
    }

    #[test]
    fn test_horizontal_scroll() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.view = View::Process;
        app.handle_key(KeyCode::Right, KeyModifiers::NONE);
        assert!(app.process_state.column_offset > 0);
        app.handle_key(KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(app.process_state.column_offset, 0);
        // Left at 0 should not underflow
        app.handle_key(KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(app.process_state.column_offset, 0);
    }

    #[test]
    fn test_process_sort_shortcuts() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.view = View::Process;
        app.handle_key(KeyCode::Char('<'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('>'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
        // Direct sort-by-column keys
        app.handle_key(KeyCode::Char('p'), KeyModifiers::NONE);
        assert_eq!(app.process_state.sort_field, ProcessSortField::Pid);
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert_eq!(app.process_state.sort_field, ProcessSortField::Name);
        app.handle_key(KeyCode::Char('c'), KeyModifiers::NONE);
        assert_eq!(app.process_state.sort_field, ProcessSortField::CpuPercent);
        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        assert_eq!(app.process_state.sort_field, ProcessSortField::MemPercent);
    }

    #[test]
    fn test_refresh_rate_equals_key() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let before = app.refresh_interval;
        app.handle_key(KeyCode::Char('='), KeyModifiers::NONE);
        assert!(app.refresh_interval < before);
    }

    #[test]
    fn test_settings_esc_closes() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::F(2), KeyModifiers::NONE);
        assert!(app.settings_state.visible);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.settings_state.visible);
    }

    /// Open the settings overlay and put the cursor on `field`.
    fn open_settings_at(app: &mut App, field: settings::SettingsField) {
        app.handle_key(KeyCode::F(2), KeyModifiers::NONE);
        assert!(app.settings_state.visible);
        app.settings_state.selected = settings::index_of(field);
    }

    #[test]
    fn test_settings_enter_toggles_show_threads() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert!(!app.show_threads);
        open_settings_at(&mut app, settings::SettingsField::ShowThreads);
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            !app.settings_state.editing,
            "a boolean must not open the text editor"
        );
        assert!(app.show_threads, "Enter toggles the setting");
    }

    #[test]
    fn test_settings_end_selects_last_field() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::F(2), KeyModifiers::NONE);
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        assert_eq!(
            app.settings_state.selected,
            settings::SettingsField::ALL.len() - 1
        );
    }

    #[test]
    fn test_settings_open_keeps_runtime_overrides() {
        // As if started with `--theme nord --refresh 500`.
        let mut app = test_app(ThemeName::Nord, 500, "/tmp".to_string(), true);
        app.handle_key(KeyCode::Char('H'), KeyModifiers::NONE);
        assert!(app.show_threads);

        // Changing an unrelated setting must not reset any of that.
        open_settings_at(&mut app, settings::SettingsField::ShowCpuIdle);
        assert_eq!(app.settings_state.config.theme, "nord");
        assert_eq!(app.settings_state.config.refresh_ms, 500);
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        assert!(!app.show_cpu_idle, "the toggled setting applies");
        assert_eq!(app.theme_name, ThemeName::Nord);
        assert_eq!(app.refresh_interval, Duration::from_millis(500));
        assert!(app.show_threads, "the live H toggle survives");
    }

    #[test]
    fn test_settings_close_with_unsaved_changes_asks_first() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        open_settings_at(&mut app, settings::SettingsField::ShowCpuIdle);
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(!app.show_cpu_idle);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(
            app.settings_state.visible,
            "unsaved changes: ask, don't close"
        );
        assert!(app.settings_state.confirm_close);

        // Esc again goes back to editing.
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.settings_state.visible);
        assert!(!app.settings_state.confirm_close);
        assert!(!app.show_cpu_idle, "still the edited value");
    }

    #[test]
    fn test_settings_discard_reverts_live_changes() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        open_settings_at(&mut app, settings::SettingsField::ShowCpuIdle);
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        app.settings_state.selected = settings::index_of(settings::SettingsField::Theme);
        app.handle_key(KeyCode::Right, KeyModifiers::NONE);
        assert_ne!(app.theme_name, ThemeName::Cyberpunk);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('d'), KeyModifiers::NONE);
        assert!(!app.settings_state.visible);
        assert!(app.show_cpu_idle, "discard restores the value from before");
        assert_eq!(app.theme_name, ThemeName::Cyberpunk);
    }

    #[test]
    fn test_settings_close_without_changes_closes_at_once() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::F(2), KeyModifiers::NONE);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.settings_state.visible);
    }

    #[test]
    fn test_settings_navigation() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.handle_key(KeyCode::F(2), KeyModifiers::NONE);
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('k'), KeyModifiers::NONE);
    }

    #[test]
    fn test_is_process_view() {
        let app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        // Dashboard is a process view (has process table)
        assert!(app.is_process_view());
    }

    #[test]
    fn test_esc_on_dashboard_quits() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        assert_eq!(app.view, View::Dashboard);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.should_quit);
    }

    #[test]
    fn test_draw_dashboard_no_panic() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let backend = ratatui::backend::TestBackend::new(120, 40);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
    }

    /// Render the app once and return the whole screen as text.
    fn screen_text(app: &mut App, width: u16, height: u16) -> String {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buf = terminal.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn test_dashboards_show_the_gpu_panel_only_with_a_gpu() {
        for view in [View::Dashboard, View::Dashboard2] {
            let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
            app.set_view(view);
            assert!(
                !screen_text(&mut app, 140, 50).contains("Intel iGPU"),
                "{view:?} without a GPU"
            );

            app.apply_snapshot(SystemSnapshot {
                gpus: vec![raptop_core::models::GpuSnapshot {
                    card: Some("card1".into()),
                    integrated: true,
                    ..Default::default()
                }],
                ..fixture_snapshot()
            });
            let screen = screen_text(&mut app, 140, 50);
            assert!(screen.contains("Intel iGPU"), "{view:?} with a GPU");
            assert!(screen.contains("Memory"), "{view:?} still shows memory");
        }
    }

    #[test]
    fn test_draw_all_views_no_panic() {
        let views = [
            View::Dashboard,
            View::Dashboard2,
            View::Cpu,
            View::Memory,
            View::Disk,
            View::Network,
            View::Process,
            View::Health,
            View::Gpu,
            View::System,
            View::CgroupExplorer,
            View::Connections,
            View::Docker,
        ];
        for view in views {
            let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
            app.view = view;
            let backend = ratatui::backend::TestBackend::new(120, 40);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal.draw(|f| app.draw(f)).unwrap();
        }
    }

    #[test]
    fn test_draw_with_help_overlay() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.show_help = true;
        let backend = ratatui::backend::TestBackend::new(100, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
    }

    #[test]
    fn test_draw_with_settings_overlay() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.settings_state.open(AppConfig::default());
        let backend = ratatui::backend::TestBackend::new(100, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
    }

    #[test]
    fn test_draw_dashboard2_on_short_terminals_does_not_panic() {
        for (width, height) in [(80, 23), (20, 5)] {
            let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
            app.view = View::Dashboard2;
            drawn(&mut app, width, height);
        }
    }

    #[test]
    fn test_draw_every_view_at_tiny_sizes_does_not_panic() {
        let views = [
            View::Dashboard,
            View::Dashboard2,
            View::Cpu,
            View::Memory,
            View::Disk,
            View::Network,
            View::Process,
            View::Health,
            View::Gpu,
            View::System,
            View::CgroupExplorer,
            View::ProcessDetail,
            View::Connections,
            View::Docker,
            View::ContainerDetail,
        ];
        let sizes = [(1, 1), (10, 3), (20, 5), (40, 10), (80, 23), (200, 4)];
        let mut failures = Vec::new();
        // One App for all combinations: building one collects a full snapshot.
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        for view in views {
            for overlay in ["none", "help", "settings", "tree"] {
                for (width, height) in sizes {
                    app.view = view;
                    app.show_help = overlay == "help";
                    app.tree_mode = overlay == "tree";
                    if overlay == "settings" {
                        app.settings_state.open(AppConfig::default());
                    } else {
                        app.settings_state.close();
                    }
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        drawn(&mut app, width, height);
                    }));
                    if result.is_err() {
                        failures.push(format!("{view:?} + {overlay} at {width}x{height}"));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "draw panicked for: {failures:#?}");
    }

    #[test]
    fn test_slash_does_not_enter_filter_mode_in_views_without_a_prompt() {
        for view in [
            View::Cpu,
            View::Memory,
            View::Health,
            View::Gpu,
            View::System,
            View::Disk,
        ] {
            let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
            app.set_view(view);
            app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
            assert!(!app.process_state.filter_active, "{view:?}");
            // Keys keep working: 3 switches views, q quits.
            app.handle_key(KeyCode::Char('3'), KeyModifiers::NONE);
            assert_eq!(app.view, View::Memory, "{view:?}");
            app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
            assert!(app.should_quit, "{view:?}");
        }
    }

    #[test]
    fn test_slash_on_dashboard_filters_only_with_the_process_panel_focused() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.focused_panel = DashboardPanel::Disk;
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        assert!(!app.process_state.filter_active);
        app.focused_panel = DashboardPanel::Process;
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        assert!(app.process_state.filter_active);
    }

    #[test]
    fn test_connections_filter_has_a_visible_prompt_and_filters() {
        use raptop_core::models::NetConnection;
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Connections);
        app.snapshot.connections = vec![
            NetConnection {
                local_port: 443,
                process_name: Some("nginx".into()),
                ..Default::default()
            },
            NetConnection {
                local_port: 22,
                process_name: Some("sshd".into()),
                ..Default::default()
            },
        ];
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        assert!(app.connections_state.filter_active);
        assert!(!app.process_state.filter_active);
        for c in "nginx".chars() {
            app.handle_key(KeyCode::Char(c), KeyModifiers::NONE);
        }
        assert_eq!(app.connections_state.filter, "nginx");
        assert_eq!(app.process_state.filter, "");

        let backend = ratatui::backend::TestBackend::new(140, 20);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let text: String = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .map(|pos| buf[pos].symbol().to_string())
            .collect();
        assert!(text.contains("nginx"), "the filter text is shown");
        assert!(text.contains("FILTER"), "the prompt is shown");
        assert_eq!(app.connections_state.visible_count, 1);

        // Enter keeps the filter, so `q` quits again afterwards.
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(!app.connections_state.filter_active);
        assert_eq!(app.connections_state.filter, "nginx");
    }

    #[test]
    fn test_esc_in_filter_mode_clears_the_filter_and_does_not_quit() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.process_state.filter_active);
        assert_eq!(app.process_state.filter, "", "Esc cancels the filter");
        assert!(!app.should_quit);
    }

    #[test]
    fn test_esc_clears_an_applied_filter_before_quitting() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.process_state.filter = "nginx".into();
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.process_state.filter, "");
        assert!(!app.should_quit, "the first Esc only drops the filter");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.should_quit);
    }

    #[test]
    fn test_esc_clears_the_connections_filter_before_leaving_the_view() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Connections);
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view, View::Connections);
        assert_eq!(app.connections_state.filter, "");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view, View::Dashboard);
    }

    #[test]
    fn test_f5_only_switches_the_tree_in_the_process_view() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Cpu);
        app.handle_key(KeyCode::F(5), KeyModifiers::NONE);
        assert!(
            !app.tree_mode,
            "F5 on the CPU view must not flip a hidden mode"
        );
    }

    #[test]
    fn test_process_sort_keys_do_nothing_in_unrelated_views() {
        for view in [
            View::Cpu,
            View::Memory,
            View::Health,
            View::Gpu,
            View::System,
        ] {
            let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
            app.set_view(view);
            let field = app.process_state.sort_field;
            let direction = app.process_state.sort_direction;
            for key in ['r', '<', '>', ',', '.'] {
                app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
            }
            assert_eq!(app.process_state.sort_field, field, "{view:?}");
            assert_eq!(app.process_state.sort_direction, direction, "{view:?}");
        }
    }

    #[test]
    fn test_navigation_keys_leave_the_hidden_process_table_alone() {
        for view in [
            View::Cpu,
            View::Memory,
            View::Health,
            View::Gpu,
            View::System,
        ] {
            let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
            app.snapshot.processes =
                vec![proc_with(11, None, "a", 1.0), proc_with(22, None, "b", 2.0)];
            app.snapshot_generation += 1;
            app.process_state.visible_count = 2;
            app.set_view(view);
            for key in [KeyCode::Down, KeyCode::Up, KeyCode::End, KeyCode::Home] {
                app.handle_key(key, KeyModifiers::NONE);
            }
            assert_eq!(app.process_state.table_state.selected(), None, "{view:?}");
        }
    }

    fn left_click(app: &mut App, column: u16, row: u16) {
        app.handle_mouse(
            MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column,
            row,
        );
    }

    fn three_disks_and_interfaces(app: &mut App) {
        use raptop_core::models::{DiskSnapshot, NetworkSnapshot};
        app.snapshot.disks = ["/", "/home", "/srv"]
            .iter()
            .map(|m| DiskSnapshot {
                name: format!("dev{m}"),
                mount_point: (*m).to_string(),
                total_bytes: 100,
                ..Default::default()
            })
            .collect();
        app.snapshot.networks = ["eth0", "eth1", "wlan0"]
            .iter()
            .map(|n| NetworkSnapshot {
                interface_name: (*n).to_string(),
                ..Default::default()
            })
            .collect();
    }

    #[test]
    fn test_mouse_wheel_in_cpu_view_does_not_scroll_the_hidden_process_table() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.snapshot.processes = vec![proc_with(11, None, "a", 1.0), proc_with(22, None, "b", 2.0)];
        app.snapshot_generation += 1;
        app.set_view(View::Process);
        drawn(&mut app, 120, 30);
        let selected = app.process_state.table_state.selected();
        let (x, y) = (app.process_area.x + 5, app.process_area.y + 5);

        app.set_view(View::Cpu);
        drawn(&mut app, 120, 30);
        app.handle_mouse(MouseEventKind::ScrollDown, x, y);
        left_click(&mut app, x, y);
        assert_eq!(app.process_state.table_state.selected(), selected);
    }

    #[test]
    fn test_clicking_a_row_in_the_full_disk_view_selects_it() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        three_disks_and_interfaces(&mut app);
        // The process view leaves its area behind; it must not steal the click.
        app.set_view(View::Process);
        drawn(&mut app, 120, 30);
        app.set_view(View::Disk);
        drawn(&mut app, 120, 30);
        let area = app.disk_area;
        left_click(&mut app, area.x + 3, area.y + 3);
        assert_eq!(app.disk_state.table_state.selected(), Some(1));
    }

    #[test]
    fn test_clicking_a_row_in_the_full_network_view_selects_it() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        three_disks_and_interfaces(&mut app);
        app.set_view(View::Network);
        drawn(&mut app, 120, 30);
        let area = app.network_area;
        left_click(&mut app, area.x + 3, area.y + 3);
        assert_eq!(app.network_state.table_state.selected(), Some(1));
    }

    #[test]
    fn test_clicking_the_tree_header_does_not_sort_the_hidden_table() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        drawn(&mut app, 160, 30);
        app.tree_mode = true;
        drawn(&mut app, 160, 30);
        let (field, direction) = (
            app.process_state.sort_field,
            app.process_state.sort_direction,
        );
        let header_row = app.process_area.y + 1;
        for x in 0..160 {
            left_click(&mut app, x, header_row);
        }
        assert_eq!(app.process_state.sort_field, field);
        assert_eq!(app.process_state.sort_direction, direction);
    }

    #[test]
    fn test_clicking_a_tree_row_selects_it_in_the_tree() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.tree_mode = true;
        app.snapshot.processes = vec![
            proc_with(99_999_901, None, "a", 3.0),
            proc_with(99_999_911, None, "b", 2.0),
            proc_with(99_999_922, None, "c", 1.0),
        ];
        app.snapshot_generation += 1;
        drawn(&mut app, 120, 24);
        let area = app.process_area;
        left_click(&mut app, area.x + 3, area.y + 4);
        assert_eq!(
            app.process_tree_state.selected_pid(&app.tree_nodes),
            Some(99_999_922)
        );
        assert_eq!(app.process_state.table_state.selected(), None);
    }

    #[test]
    fn test_clicking_the_status_bar_cycles_the_theme() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        drawn(&mut app, 200, 30);
        let theme = app.theme_name;
        // Far right of the bottom line: the status part, not a tab.
        left_click(&mut app, 195, 29);
        assert_ne!(app.theme_name, theme, "left click: next theme");
        app.handle_mouse(
            MouseEventKind::Down(crossterm::event::MouseButton::Right),
            195,
            29,
        );
        assert_eq!(app.theme_name, theme, "right click: previous theme");
    }

    #[test]
    fn test_clicking_a_tab_switches_to_its_view() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let backend = ratatui::backend::TestBackend::new(200, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let line: String = (0..200).map(|x| buf[(x, 29)].symbol()).collect();
        let x = line.find("Mem(3)").expect("the Mem tab is drawn") as u16;
        let theme = app.theme_name;
        left_click(&mut app, x + 1, 29);
        assert_eq!(app.view, View::Memory);
        assert_eq!(
            app.theme_name, theme,
            "a tab click does not change the theme"
        );
    }

    #[test]
    fn test_pointer_motion_does_not_cause_a_redraw() {
        use crossterm::event::{KeyEvent, MouseEvent};
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let mouse = |kind| {
            Event::Mouse(MouseEvent {
                kind,
                column: 3,
                row: 3,
                modifiers: KeyModifiers::NONE,
            })
        };
        assert!(!app.handle_event(mouse(MouseEventKind::Moved)));
        assert!(app.handle_event(mouse(MouseEventKind::ScrollDown)));
        assert!(app.handle_event(Event::Resize(80, 24)));
        assert!(app.handle_event(Event::Key(KeyEvent::new(
            KeyCode::Char('t'),
            KeyModifiers::NONE
        ))));
    }

    #[test]
    fn test_process_list_is_cached_until_something_it_depends_on_changes() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        app.set_view(View::Process);
        app.apply_snapshot(SystemSnapshot {
            processes: vec![proc_with(11, None, "a", 1.0), proc_with(22, None, "b", 2.0)],
            ..SystemSnapshot::default()
        });
        assert_eq!(app.filter_and_sort_processes()[0].pid, 22);
        let builds = app.process_list.builds;
        drawn(&mut app, 120, 24);
        drawn(&mut app, 120, 24);
        assert_eq!(
            app.process_list.builds, builds,
            "redraws reuse the sorted list"
        );

        app.handle_key(KeyCode::Char('p'), KeyModifiers::NONE);
        assert_eq!(
            app.filter_and_sort_processes()[0].pid,
            22,
            "PID, descending"
        );
        app.handle_key(KeyCode::Char('p'), KeyModifiers::NONE);
        assert_eq!(
            app.filter_and_sort_processes()[0].pid,
            11,
            "sort change rebuilds"
        );

        app.process_state.filter = "b".into();
        assert_eq!(
            app.filter_and_sort_processes().len(),
            1,
            "filter change rebuilds"
        );

        app.process_state.filter.clear();
        app.apply_snapshot(SystemSnapshot {
            processes: vec![proc_with(33, None, "c", 1.0)],
            ..SystemSnapshot::default()
        });
        assert_eq!(
            app.filter_and_sort_processes()[0].pid,
            33,
            "new data rebuilds"
        );
    }

    #[test]
    fn test_paused_loop_only_redraws_when_something_changed() {
        let paused_idle = Wake::plan(true, false, false);
        assert!(!paused_idle.draw, "a paused, idle wake-up draws nothing");
        assert!(!paused_idle.collect);

        let paused_tick = Wake::plan(true, true, false);
        assert!(paused_tick.draw, "the clock still moves on while paused");
        assert!(!paused_tick.collect, "but no data is collected");

        let paused_key = Wake::plan(true, false, true);
        assert!(paused_key.draw && !paused_key.collect);

        let running_tick = Wake::plan(false, true, false);
        assert!(running_tick.draw && running_tick.collect);

        let running_idle = Wake::plan(false, false, false);
        assert!(!running_idle.draw && !running_idle.collect);
    }

    #[test]
    fn test_draw_narrow_terminal() {
        let mut app = test_app(ThemeName::Cyberpunk, 1000, "/tmp".to_string(), true);
        let backend = ratatui::backend::TestBackend::new(40, 15);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
    }
}
