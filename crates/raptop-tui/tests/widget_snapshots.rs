//! # 📸 Widget Snapshot Tests
//!
//! Renders each widget into a virtual terminal via `TestBackend` and
//! compares the output against insta snapshots. Run `cargo insta review`
//! to accept new/changed snapshots.
//!
//! ## 🎯 Coverage
//!
//! Every public `render_*` function in `raptop_tui::widgets` has at least
//! one snapshot test here, plus edge-case scenarios (empty data, boundary
//! values, all-themes consistency). Crate-private widgets (the settings
//! overlay, the key hint line) have theirs as unit tests next to the code.

use std::collections::VecDeque;

use ratatui::{Terminal, backend::TestBackend};

use raptop_core::history::History;
use raptop_core::models::{
    BatterySnapshot, BatteryState, CgroupEntry, Container, ContainerDetail, ContainerProcess,
    ContainerRuntime, ContainerState, CoreTopology, CoreType, CpuCoreSnapshot, CpuSnapshot,
    CpuTopology, DiskKind, DiskSnapshot, FanSnapshot, GpuPcieLink, GpuPowerState, GpuProcess,
    GpuProcessKind, GpuSnapshot, GpuTemperature, GpuTemperatureSource, GpuThrottle,
    GpuThrottleReason, GpuVendor, LoadAverage, MemoryMapEntry, MemoryRegion, MemorySnapshot,
    NamespaceEntry, NetConnection, NetProtocol, NetState, NetworkSnapshot, ProcessDetail,
    ProcessIdentity, ProcessSnapshot, ProcessState, PsiLine, PsiResource, PsiSnapshot,
    SensorSnapshot, SharedLibrary, SystemInfo,
};
use raptop_tui::{
    theme::Theme,
    widgets::{
        cgroup_explorer, connections, container_detail, cpu, disk, docker, gpu, gpu_detail, header,
        health, help, memory, network, process, process_detail, process_tree, sensor,
        signal_dialog, system_detail,
    },
};

// ─── Helper ──────────────────────────────────────────────────────────

/// Render a closure into a `TestBackend` and return the buffer content
/// as a multi-line string suitable for snapshot comparison.
fn render_to_string(width: u16, height: u16, draw: impl FnOnce(&mut ratatui::Frame)) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            draw(frame);
        })
        .unwrap();

    let buf = terminal.backend().buffer();
    let mut lines = Vec::new();
    for y in 0..buf.area.height {
        let mut line = String::new();
        for x in 0..buf.area.width {
            let cell = &buf[(x, y)];
            line.push_str(cell.symbol());
        }
        // Trim trailing whitespace for cleaner snapshots
        lines.push(line.trim_end().to_string());
    }
    // Remove empty trailing lines
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

// ═══════════════════════════════════════════════════════════════════════
//  Memory Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_memory_normal_usage() {
    let theme = Theme::cyberpunk();
    let mem = MemorySnapshot {
        total_bytes: 16_000_000_000,
        used_bytes: 6_400_000_000,
        available_bytes: 9_600_000_000,
        free_bytes: 6_000_000_000,
        swap_total_bytes: 4_000_000_000,
        swap_used_bytes: 512_000_000,
        cached_bytes: 0,
        buffers_bytes: 0,
        shared_bytes: 0,
        zram_total_bytes: 0,
        zram_used_bytes: 0,
        zram_mem_bytes: 0,
    };

    let output = render_to_string(60, 8, |frame| {
        memory::render_memory(frame, frame.area(), &theme, &mem);
    });

    insta::assert_snapshot!("memory_normal_usage", output);
}

#[test]
fn snapshot_memory_high_usage() {
    let theme = Theme::cyberpunk();
    let mem = MemorySnapshot {
        total_bytes: 32_000_000_000,
        used_bytes: 30_000_000_000,
        available_bytes: 2_000_000_000,
        free_bytes: 1_000_000_000,
        swap_total_bytes: 8_000_000_000,
        swap_used_bytes: 7_000_000_000,
        cached_bytes: 0,
        buffers_bytes: 0,
        shared_bytes: 0,
        zram_total_bytes: 0,
        zram_used_bytes: 0,
        zram_mem_bytes: 0,
    };

    let output = render_to_string(60, 8, |frame| {
        memory::render_memory(frame, frame.area(), &theme, &mem);
    });

    insta::assert_snapshot!("memory_high_usage", output);
}

#[test]
fn snapshot_memory_zero() {
    let theme = Theme::cyberpunk();
    let mem = MemorySnapshot::default();

    let output = render_to_string(60, 8, |frame| {
        memory::render_memory(frame, frame.area(), &theme, &mem);
    });

    insta::assert_snapshot!("memory_zero", output);
}

/// Regression: on a host with *both* a swap partition and a zram device, a
/// fixed 8-row panel rendered RAM + swap and clipped the zram rows entirely.
/// Sizing the panel via [`memory::panel_height`] must keep zram visible.
#[test]
fn memory_panel_shows_zram_alongside_swap() {
    let theme = Theme::cyberpunk();
    let mem = MemorySnapshot {
        total_bytes: 32_000_000_000,
        used_bytes: 8_000_000_000,
        available_bytes: 24_000_000_000,
        free_bytes: 20_000_000_000,
        swap_total_bytes: 20_000_000_000,
        swap_used_bytes: 0,
        cached_bytes: 0,
        buffers_bytes: 0,
        shared_bytes: 0,
        zram_total_bytes: 16_000_000_000,
        zram_used_bytes: 1_600_000,
        zram_mem_bytes: 800_000,
    };

    let height = memory::panel_height(&mem);
    // RAM(2) + legend(1) + spacer(1) + swap(2) + zram(2) + border(2) = 10.
    assert_eq!(height, 10, "panel must grow to fit both swap and zram");

    let output = render_to_string(60, height, |frame| {
        memory::render_memory(frame, frame.area(), &theme, &mem);
    });

    assert!(
        output.contains("Zram"),
        "zram section must be rendered, got:\n{output}"
    );
    assert!(output.contains("Swap"), "swap section must remain visible");
}

// ═══════════════════════════════════════════════════════════════════════
//  Sensor Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_sensors_mixed_status() {
    let theme = Theme::cyberpunk();
    let sensors = vec![
        SensorSnapshot {
            label: "CPU Core 0".into(),
            temperature_celsius: 45.0,
            max_celsius: 60.0,
            critical_celsius: Some(100.0),
            ..Default::default()
        },
        SensorSnapshot {
            label: "GPU".into(),
            temperature_celsius: 82.0,
            max_celsius: 90.0,
            critical_celsius: Some(100.0),
            ..Default::default()
        },
        SensorSnapshot {
            label: "NVMe SSD".into(),
            temperature_celsius: 105.0,
            max_celsius: 105.0,
            critical_celsius: Some(100.0),
            ..Default::default()
        },
    ];

    let output = render_to_string(70, 10, |frame| {
        sensor::render_sensors(
            frame,
            frame.area(),
            &theme,
            &sensors,
            &CpuSnapshot::default(),
            None,
        );
    });

    insta::assert_snapshot!("sensors_mixed_status", output);
}

#[test]
fn snapshot_sensors_empty() {
    let theme = Theme::cyberpunk();
    let sensors: Vec<SensorSnapshot> = vec![];

    let output = render_to_string(60, 6, |frame| {
        sensor::render_sensors(
            frame,
            frame.area(),
            &theme,
            &sensors,
            &CpuSnapshot::default(),
            None,
        );
    });

    insta::assert_snapshot!("sensors_empty", output);
}

#[test]
fn snapshot_sensors_hottest_first() {
    let theme = Theme::cyberpunk();
    let sensors = vec![
        SensorSnapshot {
            label: "Zenith GPU".into(),
            temperature_celsius: 55.0,
            max_celsius: 70.0,
            critical_celsius: Some(95.0),
            ..Default::default()
        },
        SensorSnapshot {
            label: "Alpha CPU".into(),
            temperature_celsius: 40.0,
            max_celsius: 50.0,
            critical_celsius: Some(90.0),
            ..Default::default()
        },
        SensorSnapshot {
            label: "Mid NVMe".into(),
            temperature_celsius: 48.0,
            max_celsius: 60.0,
            critical_celsius: Some(85.0),
            ..Default::default()
        },
    ];

    let output = render_to_string(70, 10, |frame| {
        sensor::render_sensors(
            frame,
            frame.area(),
            &theme,
            &sensors,
            &CpuSnapshot::default(),
            None,
        );
    });

    insta::assert_snapshot!("sensors_hottest_first", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Disk Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_disk_multiple() {
    let theme = Theme::cyberpunk();
    let disks = vec![
        DiskSnapshot {
            name: "nvme0n1p1".into(),
            mount_point: "/".into(),
            fs_type: "ext4".into(),
            kind: DiskKind::Ssd,
            total_bytes: 500_000_000_000,
            available_bytes: 250_000_000_000,
            read_bytes_per_sec: 150_000_000,
            write_bytes_per_sec: 80_000_000,
            ..Default::default()
        },
        DiskSnapshot {
            name: "sda1".into(),
            mount_point: "/data".into(),
            fs_type: "btrfs".into(),
            kind: DiskKind::Hdd,
            total_bytes: 2_000_000_000_000,
            available_bytes: 500_000_000_000,
            read_bytes_per_sec: 50_000_000,
            write_bytes_per_sec: 20_000_000,
            ..Default::default()
        },
    ];

    let output = render_to_string(70, 12, |frame| {
        let mut state = disk::DiskTableState::default();
        disk::render_disks(frame, frame.area(), &theme, &disks, &mut state, false);
    });

    insta::assert_snapshot!("disk_multiple", output);
}

#[test]
fn snapshot_disk_empty() {
    let theme = Theme::cyberpunk();
    let disks: Vec<DiskSnapshot> = vec![];

    let output = render_to_string(60, 6, |frame| {
        let mut state = disk::DiskTableState::default();
        disk::render_disks(frame, frame.area(), &theme, &disks, &mut state, false);
    });

    insta::assert_snapshot!("disk_empty", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Network Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_network_active() {
    let theme = Theme::cyberpunk();
    let nets = vec![
        NetworkSnapshot {
            interface_name: "eth0".into(),
            rx_bytes_per_sec: 1_500_000,
            tx_bytes_per_sec: 250_000,
            total_rx_bytes: 10_000_000_000,
            total_tx_bytes: 2_000_000_000,
            ..Default::default()
        },
        NetworkSnapshot {
            interface_name: "wlan0".into(),
            rx_bytes_per_sec: 500_000,
            tx_bytes_per_sec: 100_000,
            total_rx_bytes: 5_000_000_000,
            total_tx_bytes: 1_000_000_000,
            ..Default::default()
        },
    ];
    let rx_hist: Vec<(String, VecDeque<u64>)> = vec![];
    let tx_hist: Vec<(String, VecDeque<u64>)> = vec![];

    let output = render_to_string(70, 12, |frame| {
        let mut state = network::NetworkTableState::default();
        network::render_network(
            frame,
            frame.area(),
            &theme,
            &nets,
            &rx_hist,
            &tx_hist,
            &mut state,
            false,
        );
    });

    insta::assert_snapshot!("network_active", output);
}

#[test]
fn snapshot_network_empty() {
    let theme = Theme::cyberpunk();
    let nets: Vec<NetworkSnapshot> = vec![];
    let rx_hist: Vec<(String, VecDeque<u64>)> = vec![];
    let tx_hist: Vec<(String, VecDeque<u64>)> = vec![];

    let output = render_to_string(60, 6, |frame| {
        let mut state = network::NetworkTableState::default();
        network::render_network(
            frame,
            frame.area(),
            &theme,
            &nets,
            &rx_hist,
            &tx_hist,
            &mut state,
            false,
        );
    });

    insta::assert_snapshot!("network_empty", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Header Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_header() {
    let theme = Theme::cyberpunk();
    let sys = SystemInfo {
        hostname: "devbox".into(),
        os_name: "Linux".into(),
        kernel_version: "6.8.0-generic".into(),
        cpu_brand: "AMD Ryzen 9 7950X".into(),
        logical_cpu_count: 32,
        physical_core_count: 16,
        ..Default::default()
    };
    let load = LoadAverage {
        one: 1.23,
        five: 0.89,
        fifteen: 0.45,
    };
    let cpu_hist: VecDeque<f32> = VecDeque::new();

    let output = render_to_string(100, 3, |frame| {
        let mem = MemorySnapshot::default();
        header::render_header(
            frame,
            frame.area(),
            &theme,
            &sys,
            &load,
            3661,
            &cpu_hist,
            &mem,
            42,
            180,
        );
    });

    insta::assert_snapshot!("header", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  CPU Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_cpu_dual_core() {
    let theme = Theme::cyberpunk();
    let cpu_snap = CpuSnapshot {
        global_usage_percent: 42.5,
        global_usr_percent: 30.0,
        global_sys_percent: 12.5,
        global_idle_percent: 57.5,
        global_iowait_percent: 0.0,
        global_steal_percent: 0.0,
        cores: vec![
            CpuCoreSnapshot {
                name: "cpu0".into(),
                usage_percent: 55.0,
                usr_percent: 40.0,
                sys_percent: 15.0,
                idle_percent: 45.0,
                iowait_percent: 0.0,
                steal_percent: 0.0,
                frequency_mhz: 4500,
            },
            CpuCoreSnapshot {
                name: "cpu1".into(),
                usage_percent: 30.0,
                usr_percent: 20.0,
                sys_percent: 10.0,
                idle_percent: 70.0,
                iowait_percent: 0.0,
                steal_percent: 0.0,
                frequency_mhz: 3800,
            },
        ],
        avg_frequency_mhz: 4150,
        ..Default::default()
    };
    let usr_hist: VecDeque<f32> = VecDeque::new();
    let sys_hist: VecDeque<f32> = VecDeque::new();
    let idle_hist: VecDeque<f32> = VecDeque::new();
    let iowait_hist: VecDeque<f32> = VecDeque::new();
    let steal_hist: VecDeque<f32> = VecDeque::new();

    let output = render_to_string(80, 20, |frame| {
        cpu::render_cpu(
            frame,
            frame.area(),
            &theme,
            &cpu_snap,
            &usr_hist,
            &sys_hist,
            &idle_hist,
            &iowait_hist,
            &steal_hist,
            None,
            true,
        );
    });

    insta::assert_snapshot!("cpu_dual_core", output);
}

#[test]
fn snapshot_cpu_eight_cores() {
    let theme = Theme::cyberpunk();
    let cores: Vec<CpuCoreSnapshot> = (0..8)
        .map(|i| CpuCoreSnapshot {
            name: format!("cpu{i}"),
            usage_percent: 10.0 + i as f32 * 12.0,
            usr_percent: 8.0 + i as f32 * 8.0,
            sys_percent: 2.0 + i as f32 * 4.0,
            idle_percent: 90.0 - i as f32 * 12.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 3000 + i as u64 * 200,
        })
        .collect();
    let cpu_snap = CpuSnapshot {
        global_usage_percent: 58.0,
        global_usr_percent: 40.0,
        global_sys_percent: 18.0,
        global_idle_percent: 42.0,
        global_iowait_percent: 0.0,
        global_steal_percent: 0.0,
        cores,
        avg_frequency_mhz: 3700,
        ..Default::default()
    };
    let usr_hist: VecDeque<f32> = VecDeque::new();
    let sys_hist: VecDeque<f32> = VecDeque::new();
    let idle_hist: VecDeque<f32> = VecDeque::new();
    let iowait_hist: VecDeque<f32> = VecDeque::new();
    let steal_hist: VecDeque<f32> = VecDeque::new();

    let output = render_to_string(80, 30, |frame| {
        cpu::render_cpu(
            frame,
            frame.area(),
            &theme,
            &cpu_snap,
            &usr_hist,
            &sys_hist,
            &idle_hist,
            &iowait_hist,
            &steal_hist,
            None,
            true,
        );
    });

    insta::assert_snapshot!("cpu_eight_cores", output);
}

#[test]
fn snapshot_cpu_idle() {
    let theme = Theme::cyberpunk();
    let cpu_snap = CpuSnapshot {
        global_usage_percent: 0.5,
        global_usr_percent: 0.3,
        global_sys_percent: 0.2,
        global_idle_percent: 99.5,
        global_iowait_percent: 0.0,
        global_steal_percent: 0.0,
        cores: vec![CpuCoreSnapshot {
            name: "cpu0".into(),
            usage_percent: 0.5,
            usr_percent: 0.3,
            sys_percent: 0.2,
            idle_percent: 99.5,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 800,
        }],
        avg_frequency_mhz: 800,
        ..Default::default()
    };
    let usr_hist: VecDeque<f32> = VecDeque::new();
    let sys_hist: VecDeque<f32> = VecDeque::new();
    let idle_hist: VecDeque<f32> = VecDeque::new();
    let iowait_hist: VecDeque<f32> = VecDeque::new();
    let steal_hist: VecDeque<f32> = VecDeque::new();

    let output = render_to_string(80, 16, |frame| {
        cpu::render_cpu(
            frame,
            frame.area(),
            &theme,
            &cpu_snap,
            &usr_hist,
            &sys_hist,
            &idle_hist,
            &iowait_hist,
            &steal_hist,
            None,
            true,
        );
    });

    insta::assert_snapshot!("cpu_idle", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Process Table Widget
// ═══════════════════════════════════════════════════════════════════════

/// Verifies that the process table renders all expected content.
///
/// NOTE: This test uses content-based assertions instead of an exact
/// snapshot because ratatui's `Table` constraint solver can produce
/// slightly different column widths depending on the test runner
/// environment, making pixel-perfect snapshots non-deterministic.
#[test]
fn snapshot_process_table_multiple() {
    let theme = Theme::cyberpunk();
    let procs = vec![
        ProcessSnapshot {
            pid: 1,
            ppid: None,
            name: "systemd".into(),
            command: "/usr/lib/systemd/systemd --system".into(),
            user: "root".into(),
            cpu_percent: 0.5,
            memory_bytes: 12_000_000,
            state: ProcessState::Sleeping,
            thread_count: 1,
            cpu_time_secs: 3600,
            ..Default::default()
        },
        ProcessSnapshot {
            pid: 1234,
            ppid: Some(1),
            name: "firefox".into(),
            command: "/usr/lib/firefox/firefox --new-window".into(),
            user: "alice".into(),
            cpu_percent: 45.2,
            memory_bytes: 1_800_000_000,
            state: ProcessState::Running,
            thread_count: 120,
            cpu_time_secs: 7200,
            ..Default::default()
        },
        ProcessSnapshot {
            pid: 5678,
            ppid: Some(1),
            name: "cargo".into(),
            command: "cargo build --release".into(),
            user: "alice".into(),
            cpu_percent: 98.7,
            memory_bytes: 500_000_000,
            state: ProcessState::Running,
            thread_count: 16,
            cpu_time_secs: 120,
            ..Default::default()
        },
        ProcessSnapshot {
            pid: 9999,
            ppid: Some(1),
            name: "zombie".into(),
            command: "[zombie]".into(),
            user: "nobody".into(),
            cpu_percent: 0.0,
            memory_bytes: 0,
            state: ProcessState::Zombie,
            thread_count: 0,
            ..Default::default()
        },
    ];
    let mut state = process::ProcessTableState::default();

    let output = render_to_string(130, 12, |frame| {
        process::render_processes(frame, frame.area(), &theme, &procs, &mut state, false);
    });

    // Verify structural elements
    assert!(
        output.contains("Processes (4)"),
        "should show process count in title"
    );
    assert!(
        output.contains("Sort: CPU%"),
        "should show sort field in title"
    );

    // Verify all header columns are present
    for col in [
        "PID", "User", "State", "CPU%", "MEM%", "MEM", "THR", "Time", "Swap", "Name", "Command",
    ] {
        assert!(output.contains(col), "header should contain column '{col}'");
    }

    // Verify all processes appear with their key data
    assert!(output.contains("systemd"), "should show systemd process");
    assert!(output.contains("firefox"), "should show firefox process");
    assert!(output.contains("cargo"), "should show cargo process");
    assert!(output.contains("zombie"), "should show zombie process");

    // Verify PIDs
    assert!(output.contains("1234"), "should show firefox PID");
    assert!(output.contains("5678"), "should show cargo PID");
    assert!(output.contains("9999"), "should show zombie PID");

    // Verify users
    assert!(output.contains("root"), "should show root user");
    assert!(output.contains("alice"), "should show alice user");

    // Verify process states (abbreviated)
    assert!(output.contains(" S "), "should show Sleeping state");
    assert!(output.contains(" R "), "should show Running state");
    assert!(output.contains(" Z "), "should show Zombie state");

    // Verify CPU percentages
    assert!(output.contains("45.2"), "should show firefox CPU%");
    assert!(output.contains("98.7"), "should show cargo CPU%");

    // Verify footer hint
    assert!(
        output.contains("Sort:") && output.contains("filter"),
        "should show footer keybind hints"
    );
}

#[test]
fn snapshot_process_table_empty() {
    let theme = Theme::cyberpunk();
    let procs: Vec<ProcessSnapshot> = vec![];
    let mut state = process::ProcessTableState::default();

    let output = render_to_string(100, 8, |frame| {
        process::render_processes(frame, frame.area(), &theme, &procs, &mut state, false);
    });

    insta::assert_snapshot!("process_table_empty", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Help Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_help_dialog() {
    let theme = Theme::cyberpunk();

    let output = render_to_string(80, 30, |frame| {
        help::render_help(frame, &theme, 0);
    });

    insta::assert_snapshot!("help_dialog", output);
}

#[test]
fn snapshot_help_dialog_two_columns() {
    let theme = Theme::cyberpunk();

    // A wide terminal lays the bindings out side by side, so the whole
    // reference is visible without scrolling.
    let output = render_to_string(160, 34, |frame| {
        help::render_help(frame, &theme, 0);
    });

    insta::assert_snapshot!("help_dialog_two_columns", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Connections Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_connections_active() {
    let theme = Theme::cyberpunk();
    let conns = vec![
        NetConnection {
            protocol: NetProtocol::Tcp,
            local_addr: "127.0.0.1:8080".into(),
            local_port: 8080,
            remote_addr: "0.0.0.0:0".into(),
            remote_port: 0,
            state: NetState::Listen,
            pid: Some(1234),
            process_name: Some("nginx".into()),
            inode: 12345,
            rx_queue: 0,
            tx_queue: 0,
        },
        NetConnection {
            protocol: NetProtocol::Tcp,
            local_addr: "10.0.0.5:43210".into(),
            local_port: 43210,
            remote_addr: "93.184.216.34:443".into(),
            remote_port: 443,
            state: NetState::Established,
            pid: Some(5678),
            process_name: Some("firefox".into()),
            inode: 67890,
            rx_queue: 1024,
            tx_queue: 256,
        },
        NetConnection {
            protocol: NetProtocol::Udp,
            local_addr: "0.0.0.0:53".into(),
            local_port: 53,
            remote_addr: "0.0.0.0:0".into(),
            remote_port: 0,
            state: NetState::Stateless,
            pid: Some(999),
            process_name: Some("dnsmasq".into()),
            inode: 11111,
            rx_queue: 0,
            tx_queue: 0,
        },
    ];
    let mut state = connections::ConnectionsState::default();

    let output = render_to_string(110, 10, |frame| {
        connections::render_connections(frame, frame.area(), &theme, &conns, &mut state);
    });

    insta::assert_snapshot!("connections_active", output);
}

#[test]
fn snapshot_connections_empty() {
    let theme = Theme::cyberpunk();
    let conns: Vec<NetConnection> = vec![];
    let mut state = connections::ConnectionsState::default();

    let output = render_to_string(100, 8, |frame| {
        connections::render_connections(frame, frame.area(), &theme, &conns, &mut state);
    });

    insta::assert_snapshot!("connections_empty", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Process Detail Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_process_detail_full() {
    let theme = Theme::cyberpunk();
    let detail = ProcessDetail {
        pid: 1234,
        cmdline: "/usr/bin/firefox --new-window https://example.com".into(),
        exe: "/usr/lib/firefox/firefox".into(),
        cwd: "/home/alice".into(),
        root: "/".into(),
        environ: vec![
            "HOME=/home/alice".into(),
            "DISPLAY=:0".into(),
            "LANG=en_US.UTF-8".into(),
        ],
        uid: "1000".into(),
        gid: "1000".into(),
        threads: 120,
        voluntary_ctxt_switches: 500_000,
        nonvoluntary_ctxt_switches: 12_000,
        cgroups: vec![CgroupEntry {
            hierarchy_id: 0,
            controllers: String::new(),
            path: "/user.slice/user-1000.slice/session-1.scope".into(),
        }],
        namespaces: vec![
            NamespaceEntry {
                ns_type: "mnt".into(),
                inode: 4026531840,
                value: "mnt:[4026531840]".into(),
            },
            NamespaceEntry {
                ns_type: "pid".into(),
                inode: 4026531836,
                value: "pid:[4026531836]".into(),
            },
            NamespaceEntry {
                ns_type: "net".into(),
                inode: 4026531992,
                value: "net:[4026531992]".into(),
            },
        ],
        memory_maps: vec![
            MemoryMapEntry {
                key: "Rss".into(),
                value_bytes: 1_800_000_000,
                description: "Resident set size".into(),
            },
            MemoryMapEntry {
                key: "Pss".into(),
                value_bytes: 1_200_000_000,
                description: "Proportional set size".into(),
            },
        ],
        open_fds: 256,
        fd_limit: 1024,
        oom_score: 667,
        oom_score_adj: 0,
        io_read_bytes: 500_000_000,
        io_write_bytes: 120_000_000,
        io_read_syscalls: 1_500_000,
        io_write_syscalls: 300_000,
        loginuid: "1000".into(),
        cpuset: "/".into(),
        memory_regions: vec![
            MemoryRegion {
                region_type: "Shared Libraries".into(),
                size_bytes: 150_000_000,
                count: 45,
            },
            MemoryRegion {
                region_type: "Anonymous".into(),
                size_bytes: 80_000_000,
                count: 12,
            },
            MemoryRegion {
                region_type: "Heap".into(),
                size_bytes: 64_000_000,
                count: 1,
            },
            MemoryRegion {
                region_type: "Mapped Files".into(),
                size_bytes: 32_000_000,
                count: 8,
            },
            MemoryRegion {
                region_type: "Stack".into(),
                size_bytes: 8_000_000,
                count: 120,
            },
        ],
        shared_libraries: vec![
            SharedLibrary {
                path: "/usr/lib/x86_64-linux-gnu/libxul.so".into(),
                size_bytes: 80_000_000,
                segments: 4,
            },
            SharedLibrary {
                path: "/usr/lib/x86_64-linux-gnu/libc.so.6".into(),
                size_bytes: 2_000_000,
                segments: 5,
            },
            SharedLibrary {
                path: "/usr/lib/x86_64-linux-gnu/libpthread.so.0".into(),
                size_bytes: 500_000,
                segments: 4,
            },
        ],
    };

    let output = render_to_string(100, 60, |frame| {
        let mut state = process_detail::ProcessDetailState::default();
        process_detail::render_process_detail(frame, frame.area(), &theme, &detail, &mut state);
    });

    insta::assert_snapshot!("process_detail_full", output);
}

#[test]
fn snapshot_process_detail_minimal() {
    let theme = Theme::cyberpunk();
    let detail = ProcessDetail {
        pid: 42,
        cmdline: "/bin/sleep 3600".into(),
        exe: "/bin/sleep".into(),
        ..Default::default()
    };

    let output = render_to_string(100, 35, |frame| {
        let mut state = process_detail::ProcessDetailState::default();
        process_detail::render_process_detail(frame, frame.area(), &theme, &detail, &mut state);
    });

    insta::assert_snapshot!("process_detail_minimal", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Container Detail Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_container_detail_running() {
    let theme = Theme::cyberpunk();
    let detail = ContainerDetail {
        id: "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2".into(),
        short_id: "a1b2c3d4e5f6".into(),
        name: "my-web-app".into(),
        image: "nginx:1.25-alpine".into(),
        state: ContainerState::Running,
        status: "Up 3 hours".into(),
        runtime: ContainerRuntime::Docker,
        cpu_percent: 2.5,
        memory_bytes: 128_000_000,
        memory_limit_bytes: Some(512_000_000),
        memory_percent: Some(25.0),
        pids: 4,
        cgroup_memory_max: Some(512_000_000),
        cgroup_memory_current: Some(128_000_000),
        cgroup_cpu_max: Some("100000 100000".into()),
        cgroup_pids_max: Some(100),
        cgroup_pids_current: Some(4),
        cgroup_path: "/docker/a1b2c3d4e5f6".into(),
        net_rx_bytes: Some(50_000_000),
        net_tx_bytes: Some(10_000_000),
        block_read_bytes: Some(200_000_000),
        block_write_bytes: Some(80_000_000),
        processes: vec![
            ContainerProcess {
                pid: 2001,
                name: "nginx".into(),
                cpu_percent: 1.5,
                memory_bytes: 64_000_000,
                state: "Running".into(),
                command: "nginx: master process nginx -g daemon off;".into(),
            },
            ContainerProcess {
                pid: 2002,
                name: "nginx".into(),
                cpu_percent: 0.8,
                memory_bytes: 32_000_000,
                state: "Sleeping".into(),
                command: "nginx: worker process".into(),
            },
            ContainerProcess {
                pid: 2003,
                name: "nginx".into(),
                cpu_percent: 0.2,
                memory_bytes: 32_000_000,
                state: "Sleeping".into(),
                command: "nginx: worker process".into(),
            },
        ],
    };

    let output = render_to_string(100, 30, |frame| {
        container_detail::render_container_detail(frame, frame.area(), &theme, &detail);
    });

    insta::assert_snapshot!("container_detail_running", output);
}

#[test]
fn snapshot_container_detail_no_limit() {
    let theme = Theme::cyberpunk();
    let detail = ContainerDetail {
        id: "deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef".into(),
        short_id: "deadbeefdead".into(),
        name: "unlimited-container".into(),
        image: "ubuntu:22.04".into(),
        state: ContainerState::Running,
        status: "Up 1 day".into(),
        runtime: ContainerRuntime::Podman,
        cpu_percent: 0.1,
        memory_bytes: 50_000_000,
        memory_limit_bytes: None,
        memory_percent: None,
        pids: 1,
        cgroup_memory_max: None,
        cgroup_memory_current: Some(50_000_000),
        cgroup_cpu_max: Some("max 100000".into()),
        cgroup_pids_max: None,
        cgroup_pids_current: Some(1),
        cgroup_path: "/libpod-deadbeef".into(),
        processes: vec![ContainerProcess {
            pid: 3001,
            name: "bash".into(),
            cpu_percent: 0.1,
            memory_bytes: 50_000_000,
            state: "Sleeping".into(),
            command: "/bin/bash".into(),
        }],
        ..Default::default()
    };

    let output = render_to_string(100, 25, |frame| {
        container_detail::render_container_detail(frame, frame.area(), &theme, &detail);
    });

    insta::assert_snapshot!("container_detail_no_limit", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  System Detail Widget (Neofetch-style)
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_system_detail_full() {
    let theme = Theme::cyberpunk();
    let info = SystemInfo {
        hostname: "devbox".into(),
        os_name: "Linux".into(),
        os_version: "NixOS 24.05".into(),
        kernel_version: "6.8.0-generic".into(),
        physical_core_count: 16,
        logical_cpu_count: 32,
        cpu_arch: "x86_64".into(),
        cpu_brand: "AMD Ryzen 9 7950X 16-Core Processor".into(),
        distro: "NixOS".into(),
        shell: "/run/current-system/sw/bin/zsh".into(),
        terminal: "alacritty".into(),
        desktop_env: "sway".into(),
        total_ram_bytes: 64_000_000_000,
        total_swap_bytes: 8_000_000_000,
        gpus: vec!["NVIDIA RTX 4090".into()],
        locale: "en_US.UTF-8".into(),
    };

    let output = render_to_string(90, 22, |frame| {
        system_detail::render_system_detail(frame, frame.area(), &theme, &info, 86400, 3942, 4096);
    });

    insta::assert_snapshot!("system_detail_full", output);
}

#[test]
fn snapshot_system_detail_minimal() {
    let theme = Theme::cyberpunk();
    let info = SystemInfo {
        hostname: "server".into(),
        os_name: "Linux".into(),
        kernel_version: "5.15.0".into(),
        ..Default::default()
    };

    let output = render_to_string(90, 22, |frame| {
        system_detail::render_system_detail(frame, frame.area(), &theme, &info, 0, 256, 256);
    });

    insta::assert_snapshot!("system_detail_minimal", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Docker / Container List Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_docker_multiple_containers() {
    let theme = Theme::cyberpunk();
    let containers = vec![
        Container {
            id: "aaaa1111bbbb2222cccc3333dddd4444eeee5555ffff6666aaaa1111bbbb2222".into(),
            short_id: "aaaa1111bbbb".into(),
            name: "web-frontend".into(),
            image: "nginx:1.25-alpine".into(),
            state: ContainerState::Running,
            status: "Up 3 hours".into(),
            runtime: ContainerRuntime::Docker,
            cpu_percent: 2.5,
            memory_bytes: 128_000_000,
            memory_limit_bytes: Some(512_000_000),
            pids: 4,
            net_rx_bytes: Some(50_000_000),
            net_tx_bytes: Some(10_000_000),
            ..Default::default()
        },
        Container {
            id: "1111222233334444555566667777888899990000aaaabbbbccccddddeeee1111".into(),
            short_id: "111122223333".into(),
            name: "api-backend".into(),
            image: "rust:1.77-slim".into(),
            state: ContainerState::Running,
            status: "Up 2 hours".into(),
            runtime: ContainerRuntime::Docker,
            cpu_percent: 15.3,
            memory_bytes: 350_000_000,
            memory_limit_bytes: Some(1_000_000_000),
            pids: 8,
            net_rx_bytes: Some(200_000_000),
            net_tx_bytes: Some(150_000_000),
            ..Default::default()
        },
        Container {
            id: "deadbeef1234deadbeef1234deadbeef1234deadbeef1234deadbeef12340000".into(),
            short_id: "deadbeef1234".into(),
            name: "db-postgres".into(),
            image: "postgres:16".into(),
            state: ContainerState::Exited,
            status: "Exited (0) 5 min ago".into(),
            runtime: ContainerRuntime::Podman,
            cpu_percent: 0.0,
            memory_bytes: 0,
            memory_limit_bytes: Some(2_000_000_000),
            pids: 0,
            ..Default::default()
        },
    ];
    let mut state = docker::DockerState::default();

    let output = render_to_string(120, 10, |frame| {
        docker::render_docker(frame, frame.area(), &theme, &containers, &mut state);
    });

    insta::assert_snapshot!("docker_multiple_containers", output);
}

#[test]
fn snapshot_docker_empty() {
    let theme = Theme::cyberpunk();
    let containers: Vec<Container> = vec![];
    let mut state = docker::DockerState::default();

    let output = render_to_string(100, 8, |frame| {
        docker::render_docker(frame, frame.area(), &theme, &containers, &mut state);
    });

    insta::assert_snapshot!("docker_empty", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Signal Dialog Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_signal_dialog_open() {
    let theme = Theme::cyberpunk();
    let mut state = signal_dialog::SignalDialogState::default();
    state.open(vec![signal_dialog::SignalTarget {
        identity: ProcessIdentity::new(1234, 1_000),
        name: "firefox".into(),
    }]);

    let output = render_to_string(80, 30, |frame| {
        signal_dialog::render_signal_dialog(frame, &theme, &state);
    });

    insta::assert_snapshot!("signal_dialog_open", output);
}

#[test]
fn snapshot_signal_dialog_with_result() {
    let theme = Theme::cyberpunk();
    let mut state = signal_dialog::SignalDialogState::default();
    state.open(vec![signal_dialog::SignalTarget {
        identity: ProcessIdentity::new(5678, 1_000),
        name: "cargo".into(),
    }]);
    state.selected = 2; // SIGQUIT
    state.result_message = Some((true, "Signal sent successfully".into()));

    let output = render_to_string(80, 30, |frame| {
        signal_dialog::render_signal_dialog(frame, &theme, &state);
    });

    insta::assert_snapshot!("signal_dialog_with_result", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Cgroup Explorer Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_cgroup_explorer_with_tree() {
    let theme = Theme::cyberpunk();
    let mut state = cgroup_explorer::CgroupExplorerState::default();
    state.loaded = true;
    state.tree = cgroup_explorer::CgroupNode {
        name: "cgroup".into(),
        path: "/sys/fs/cgroup".into(),
        process_count: 150,
        memory_current: 4_000_000_000,
        memory_max: 0,
        cpu_usage_usec: 50_000_000_000,
        cpu_percent: None,
        controllers: "cpu memory io pids".into(),
        depth: 0,
        children: vec![
            cgroup_explorer::CgroupNode {
                name: "user.slice".into(),
                path: "/sys/fs/cgroup/user.slice".into(),
                process_count: 80,
                memory_current: 2_000_000_000,
                memory_max: 0,
                cpu_usage_usec: 30_000_000_000,
                cpu_percent: Some(12.5),
                controllers: "cpu memory io pids".into(),
                depth: 1,
                children: vec![cgroup_explorer::CgroupNode {
                    name: "user-1000.slice".into(),
                    path: "/sys/fs/cgroup/user.slice/user-1000.slice".into(),
                    process_count: 75,
                    memory_current: 1_800_000_000,
                    memory_max: 8_000_000_000,
                    cpu_usage_usec: 28_000_000_000,
                    cpu_percent: Some(12.0),
                    controllers: "cpu memory io pids".into(),
                    depth: 2,
                    children: vec![],
                }],
            },
            cgroup_explorer::CgroupNode {
                name: "system.slice".into(),
                path: "/sys/fs/cgroup/system.slice".into(),
                process_count: 60,
                memory_current: 1_500_000_000,
                memory_max: 0,
                cpu_usage_usec: 15_000_000_000,
                cpu_percent: Some(0.0),
                controllers: "cpu memory io pids".into(),
                depth: 1,
                children: vec![],
            },
        ],
    };
    // Expand root and user.slice
    state
        .expanded
        .insert("/sys/fs/cgroup/user.slice".to_string());

    let output = render_to_string(100, 15, |frame| {
        cgroup_explorer::render_cgroup_explorer(frame, frame.area(), &theme, &mut state);
    });

    insta::assert_snapshot!("cgroup_explorer_with_tree", output);
}

#[test]
fn snapshot_cgroup_explorer_not_loaded() {
    let theme = Theme::cyberpunk();
    let mut state = cgroup_explorer::CgroupExplorerState::default();
    // loaded = false by default — should show loading message

    let output = render_to_string(80, 10, |frame| {
        cgroup_explorer::render_cgroup_explorer(frame, frame.area(), &theme, &mut state);
    });

    insta::assert_snapshot!("cgroup_explorer_not_loaded", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Theme Consistency
// ═══════════════════════════════════════════════════════════════════════

/// Ensure the memory widget renders consistently across all themes.
#[test]
fn snapshot_memory_all_themes() {
    let mem = MemorySnapshot {
        total_bytes: 16_000_000_000,
        used_bytes: 8_000_000_000,
        available_bytes: 8_000_000_000,
        free_bytes: 4_000_000_000,
        swap_total_bytes: 4_000_000_000,
        swap_used_bytes: 1_000_000_000,
        cached_bytes: 0,
        buffers_bytes: 0,
        shared_bytes: 0,
        zram_total_bytes: 0,
        zram_used_bytes: 0,
        zram_mem_bytes: 0,
    };

    let themes = [
        ("cyberpunk", Theme::cyberpunk()),
        ("dracula", Theme::dracula()),
        ("nord", Theme::nord()),
        ("gruvbox", Theme::gruvbox()),
        ("tokyo_night", Theme::tokyo_night()),
        ("catppuccin", Theme::catppuccin_mocha()),
        ("matrix", Theme::matrix()),
    ];

    for (name, theme) in &themes {
        let output = render_to_string(60, 8, |frame| {
            memory::render_memory(frame, frame.area(), theme, &mem);
        });

        insta::assert_snapshot!(format!("memory_theme_{name}"), output);
    }
}

// ═══════════════════════════════════════════════════════════════════════
//  Health Widget
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_health_full() {
    let theme = Theme::cyberpunk();
    let sensors = vec![
        SensorSnapshot {
            label: "CPU Core 0".into(),
            temperature_celsius: 52.0,
            max_celsius: 65.0,
            critical_celsius: Some(100.0),
            ..Default::default()
        },
        SensorSnapshot {
            label: "GPU".into(),
            temperature_celsius: 78.0,
            max_celsius: 85.0,
            critical_celsius: Some(95.0),
            ..Default::default()
        },
    ];
    let cpu = CpuSnapshot {
        cores: vec![
            CpuCoreSnapshot {
                name: "cpu0".into(),
                frequency_mhz: 4200,
                ..Default::default()
            },
            CpuCoreSnapshot {
                name: "cpu1".into(),
                frequency_mhz: 3800,
                ..Default::default()
            },
        ],
        avg_frequency_mhz: 4000,
        ..Default::default()
    };
    let batteries = vec![BatterySnapshot {
        name: "BAT0".into(),
        charge_percent: 72.0,
        state: BatteryState::Discharging,
        power_watts: 12.5,
        energy_wh: 43.2,
        energy_full_wh: 60.0,
        energy_design_wh: 62.0,
        voltage_v: 11.4,
        time_to_empty_secs: 12480,
        health_percent: 96.8,
        technology: "Li-ion".into(),
        cycle_count: Some(200),
    }];
    let fans = vec![
        FanSnapshot {
            label: "cpu_fan".into(),
            rpm: 1200,
            min_rpm: Some(200),
            max_rpm: Some(3000),
        },
        FanSnapshot {
            label: "sys_fan1".into(),
            rpm: 800,
            min_rpm: None,
            max_rpm: Some(2000),
        },
    ];
    let pressure = PsiSnapshot {
        cpu: PsiResource {
            some: PsiLine {
                avg10: 2.5,
                avg60: 1.8,
                avg300: 0.9,
                total_us: 500_000,
            },
            full: None,
        },
        memory: PsiResource {
            some: PsiLine {
                avg10: 0.3,
                avg60: 0.1,
                avg300: 0.0,
                total_us: 100_000,
            },
            full: Some(PsiLine {
                avg10: 0.0,
                avg60: 0.0,
                avg300: 0.0,
                total_us: 0,
            }),
        },
        io: PsiResource {
            some: PsiLine {
                avg10: 5.2,
                avg60: 3.1,
                avg300: 1.5,
                total_us: 2_000_000,
            },
            full: Some(PsiLine {
                avg10: 1.0,
                avg60: 0.5,
                avg300: 0.2,
                total_us: 500_000,
            }),
        },
    };

    let output = render_to_string(100, 25, |frame| {
        health::render_health(
            frame,
            frame.area(),
            &theme,
            &sensors,
            &cpu,
            None,
            &batteries,
            &fans,
            &pressure,
            42,
        );
    });

    insta::assert_snapshot!("health_full", output);
}

#[test]
fn snapshot_health_empty() {
    let theme = Theme::cyberpunk();
    let pressure = PsiSnapshot::default();

    let output = render_to_string(100, 20, |frame| {
        health::render_health(
            frame,
            frame.area(),
            &theme,
            &[],
            &CpuSnapshot::default(),
            None,
            &[],
            &[],
            &pressure,
            0,
        );
    });

    insta::assert_snapshot!("health_empty", output);
}

#[test]
fn snapshot_health_sensors_only() {
    let theme = Theme::cyberpunk();
    let sensors = vec![
        SensorSnapshot {
            label: "CPU Core 0".into(),
            temperature_celsius: 45.0,
            max_celsius: 60.0,
            critical_celsius: Some(100.0),
            ..Default::default()
        },
        SensorSnapshot {
            label: "NVMe SSD".into(),
            temperature_celsius: 105.0,
            max_celsius: 105.0,
            critical_celsius: Some(100.0),
            ..Default::default()
        },
    ];
    let pressure = PsiSnapshot::default();

    let output = render_to_string(100, 20, |frame| {
        health::render_health(
            frame,
            frame.area(),
            &theme,
            &sensors,
            &CpuSnapshot::default(),
            None,
            &[],
            &[],
            &pressure,
            0,
        );
    });

    insta::assert_snapshot!("health_sensors_only", output);
}

#[test]
fn snapshot_health_high_pressure() {
    let theme = Theme::cyberpunk();
    let sensors = vec![SensorSnapshot {
        label: "CPU Package".into(),
        temperature_celsius: 92.0,
        max_celsius: 95.0,
        critical_celsius: Some(100.0),
        ..Default::default()
    }];
    let fans = vec![FanSnapshot {
        label: "cpu_fan".into(),
        rpm: 4500,
        min_rpm: Some(200),
        max_rpm: Some(5000),
    }];
    let pressure = PsiSnapshot {
        cpu: PsiResource {
            some: PsiLine {
                avg10: 35.0,
                avg60: 28.0,
                avg300: 15.0,
                total_us: 50_000_000,
            },
            full: None,
        },
        memory: PsiResource {
            some: PsiLine {
                avg10: 50.0,
                avg60: 40.0,
                avg300: 20.0,
                total_us: 80_000_000,
            },
            full: Some(PsiLine {
                avg10: 30.0,
                avg60: 20.0,
                avg300: 10.0,
                total_us: 40_000_000,
            }),
        },
        io: PsiResource {
            some: PsiLine {
                avg10: 80.0,
                avg60: 60.0,
                avg300: 30.0,
                total_us: 100_000_000,
            },
            full: Some(PsiLine {
                avg10: 60.0,
                avg60: 45.0,
                avg300: 20.0,
                total_us: 70_000_000,
            }),
        },
    };

    let output = render_to_string(100, 20, |frame| {
        health::render_health(
            frame,
            frame.area(),
            &theme,
            &sensors,
            &CpuSnapshot::default(),
            None,
            &[],
            &fans,
            &pressure,
            10,
        );
    });

    insta::assert_snapshot!("health_high_pressure", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Disk I/O Chart + Focused Disk
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_disk_io_chart_with_history() {
    let theme = Theme::cyberpunk();
    let disks = vec![DiskSnapshot {
        name: "nvme0n1p1".into(),
        mount_point: "/".into(),
        fs_type: "ext4".into(),
        kind: DiskKind::Ssd,
        total_bytes: 500_000_000_000,
        available_bytes: 250_000_000_000,
        read_bytes_per_sec: 100_000_000,
        write_bytes_per_sec: 50_000_000,
        ..Default::default()
    }];
    let read_hist: Vec<(String, VecDeque<u64>)> = vec![(
        "/".into(),
        VecDeque::from(vec![
            50_000_000,
            80_000_000,
            120_000_000,
            90_000_000,
            100_000_000,
        ]),
    )];
    let write_hist: Vec<(String, VecDeque<u64>)> = vec![(
        "/".into(),
        VecDeque::from(vec![
            20_000_000, 30_000_000, 60_000_000, 45_000_000, 50_000_000,
        ]),
    )];
    let mut state = disk::DiskTableState::default();
    state.table_state.select(Some(0));
    state.visible_count = 1;

    let output = render_to_string(80, 12, |frame| {
        disk::render_disk_io_chart(
            frame,
            frame.area(),
            &theme,
            &disks,
            &read_hist,
            &write_hist,
            &state,
        );
    });

    insta::assert_snapshot!("disk_io_chart_with_history", output);
}

#[test]
fn snapshot_disk_io_chart_no_selection() {
    let theme = Theme::cyberpunk();
    let state = disk::DiskTableState::default();

    let output = render_to_string(70, 8, |frame| {
        disk::render_disk_io_chart(frame, frame.area(), &theme, &[], &[], &[], &state);
    });

    insta::assert_snapshot!("disk_io_chart_no_selection", output);
}

#[test]
fn snapshot_disk_focused() {
    let theme = Theme::cyberpunk();
    let disks = vec![DiskSnapshot {
        name: "nvme0n1p1".into(),
        mount_point: "/".into(),
        fs_type: "ext4".into(),
        kind: DiskKind::Ssd,
        total_bytes: 500_000_000_000,
        available_bytes: 50_000_000_000,
        read_bytes_per_sec: 200_000_000,
        write_bytes_per_sec: 100_000_000,
        ..Default::default()
    }];

    let output = render_to_string(70, 8, |frame| {
        let mut state = disk::DiskTableState::default();
        disk::render_disks(frame, frame.area(), &theme, &disks, &mut state, true);
    });

    insta::assert_snapshot!("disk_focused", output);
}

#[test]
fn snapshot_disk_high_usage() {
    let theme = Theme::cyberpunk();
    let disks = vec![
        DiskSnapshot {
            name: "sda1".into(),
            mount_point: "/".into(),
            fs_type: "ext4".into(),
            kind: DiskKind::Ssd,
            total_bytes: 100_000_000_000,
            available_bytes: 5_000_000_000,
            ..Default::default()
        },
        DiskSnapshot {
            name: "sdb1".into(),
            mount_point: "/home".into(),
            fs_type: "btrfs".into(),
            kind: DiskKind::Hdd,
            total_bytes: 2_000_000_000_000,
            available_bytes: 1_800_000_000_000,
            read_bytes_per_sec: 10_000_000,
            write_bytes_per_sec: 5_000_000,
            ..Default::default()
        },
    ];

    let output = render_to_string(70, 10, |frame| {
        let mut state = disk::DiskTableState::default();
        disk::render_disks(frame, frame.area(), &theme, &disks, &mut state, false);
    });

    insta::assert_snapshot!("disk_high_usage", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Process Tree Widget
// ═══════════════════════════════════════════════════════════════════════

fn tree_process(pid: u32, ppid: Option<u32>, name: &str, user: &str, cpu: f32) -> ProcessSnapshot {
    ProcessSnapshot {
        pid,
        tgid: pid,
        ppid,
        name: name.into(),
        user: user.into(),
        cpu_percent: cpu,
        mem_percent: cpu / 10.0,
        memory_bytes: u64::from(pid) * 1_000_000,
        state: ProcessState::Sleeping,
        ..Default::default()
    }
}

#[test]
fn snapshot_process_tree() {
    let theme = Theme::cyberpunk();
    let procs = vec![
        tree_process(1, None, "systemd", "root", 0.1),
        tree_process(400, Some(1), "systemd-journal", "root", 0.3),
        tree_process(500, Some(1), "sshd", "root", 0.0),
        tree_process(510, Some(500), "sshd", "felix", 0.2),
        tree_process(511, Some(510), "zsh", "felix", 0.0),
        tree_process(600, Some(1), "firefox", "felix", 12.5),
        tree_process(601, Some(600), "Web Content", "felix", 8.0),
        tree_process(602, Some(600), "GPU Process", "felix", 3.0),
    ];
    let mut state = process_tree::ProcessTreeState::default();
    let mut table = process::ProcessTableState::default();
    table.toggle_tag_process(&procs[6]);
    // Expand everything but sshd, so a collapsed node shows too.
    state.expand_all(&procs);
    let mut nodes = Vec::new();
    let draw = |state: &mut process_tree::ProcessTreeState,
                nodes: &mut Vec<process_tree::TreeNode>| {
        render_to_string(90, 14, |frame| {
            process_tree::render_process_tree(
                frame,
                frame.area(),
                &theme,
                &procs,
                1,
                state,
                &table,
                nodes,
            );
        })
    };
    draw(&mut state, &mut nodes);
    // Collapse the outer sshd (the row after systemd-journal).
    let sshd = nodes
        .iter()
        .position(|n| n.process.pid == 500)
        .expect("sshd is listed");
    state.select_index(sshd, &nodes);
    state.toggle_expand(&nodes);
    let output = draw(&mut state, &mut nodes);

    insta::assert_snapshot!("process_tree", output);
}

#[test]
fn snapshot_process_tree_empty() {
    let theme = Theme::cyberpunk();
    let mut state = process_tree::ProcessTreeState::default();
    let table = process::ProcessTableState::default();
    let output = render_to_string(60, 5, |frame| {
        process_tree::render_process_tree(
            frame,
            frame.area(),
            &theme,
            &[],
            0,
            &mut state,
            &table,
            &mut Vec::new(),
        );
    });

    insta::assert_snapshot!("process_tree_empty", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Sensor clocks (cpu_clock): per-core MHz next to the temperatures
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_sensors_with_core_clocks() {
    let theme = Theme::cyberpunk();
    let sensor = |label: &str, temp: f32| SensorSnapshot {
        label: label.into(),
        temperature_celsius: temp,
        max_celsius: temp + 10.0,
        critical_celsius: Some(100.0),
        ..Default::default()
    };
    let sensors = vec![
        sensor("coretemp Package id 0", 62.0),
        sensor("coretemp Core 0", 60.0),
        sensor("coretemp Core 1", 55.0),
        sensor("nvme Composite", 41.0),
    ];
    // Two physical cores with two threads each; the faster sibling counts.
    let cpu = CpuSnapshot {
        cores: [4200u64, 3900, 2100, 2400]
            .iter()
            .enumerate()
            .map(|(id, &frequency_mhz)| CpuCoreSnapshot {
                name: format!("cpu{id}"),
                frequency_mhz,
                ..Default::default()
            })
            .collect(),
        avg_frequency_mhz: 3150,
        ..Default::default()
    };
    let core = |logical_id: usize, physical_core_id: u32, siblings: Vec<usize>| CoreTopology {
        logical_id,
        physical_core_id,
        package_id: 0,
        core_type: CoreType::Unknown,
        is_smt_primary: siblings.first() == Some(&logical_id),
        smt_siblings: siblings,
        l2_size_kb: 0,
        l3_size_kb: 0,
    };
    let topology = CpuTopology {
        cores: vec![
            core(0, 0, vec![0, 1]),
            core(1, 0, vec![0, 1]),
            core(2, 1, vec![2, 3]),
            core(3, 1, vec![2, 3]),
        ],
        is_hybrid: false,
        p_core_count: 2,
        e_core_count: 0,
        total_l3_kb: 0,
        sorted_indices: vec![0, 1, 2, 3],
    };

    let output = render_to_string(80, 9, |frame| {
        sensor::render_sensors(frame, frame.area(), &theme, &sensors, &cpu, Some(&topology));
    });

    insta::assert_snapshot!("sensors_with_core_clocks", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  Container detail (the Docker view's drill-down): a stopped container
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn snapshot_container_detail_exited_podman() {
    let theme = Theme::cyberpunk();
    let detail = ContainerDetail {
        id: "0123456789ab0123456789ab0123456789ab0123456789ab0123456789ab0123".into(),
        short_id: "0123456789ab".into(),
        name: "nightly-backup".into(),
        image: "registry.example.com/ops/backup:2024.10".into(),
        state: ContainerState::Exited,
        status: "Exited (1) 2 hours ago".into(),
        runtime: ContainerRuntime::Podman,
        ..Default::default()
    };

    let output = render_to_string(100, 24, |frame| {
        container_detail::render_container_detail(frame, frame.area(), &theme, &detail);
    });

    insta::assert_snapshot!("container_detail_exited_podman", output);
}

// ═══════════════════════════════════════════════════════════════════════
//  GPU Widget
// ═══════════════════════════════════════════════════════════════════════

/// An Alder Lake iGPU at a third of its clock, running hot but unthrottled.
fn integrated_gpu() -> GpuSnapshot {
    GpuSnapshot {
        card: Some("card1".into()),
        driver: "i915".into(),
        integrated: true,
        busy_percent: Some(36.6),
        graphics_mhz: Some(450),
        requested_mhz: Some(500),
        graphics_max_mhz: Some(1300),
        throttle: Some(GpuThrottle::default()),
        temperature: Some(GpuTemperature {
            celsius: 82.0,
            source: GpuTemperatureSource::CpuPackage,
        }),
        ..GpuSnapshot::default()
    }
}

#[test]
fn snapshot_gpu_integrated_not_throttled() {
    let theme = Theme::cyberpunk();
    let gpus = [integrated_gpu()];
    let output = render_to_string(50, gpu::panel_height(&gpus), |frame| {
        gpu::render_gpus(frame, frame.area(), &theme, &gpus, &History::new(60));
    });
    insta::assert_snapshot!("gpu_integrated_not_throttled", output);
}

#[test]
fn snapshot_gpu_discrete_throttled_with_reasons() {
    let theme = Theme::cyberpunk();
    let gpus = [GpuSnapshot {
        card: Some("card0".into()),
        driver: "xe".into(),
        integrated: false,
        busy_percent: Some(99.0),
        graphics_mhz: Some(2100),
        requested_mhz: Some(2850),
        graphics_max_mhz: Some(2850),
        throttle: Some(GpuThrottle {
            active: true,
            reasons: vec![GpuThrottleReason::Pl1, GpuThrottleReason::Thermal],
        }),
        temperature: Some(GpuTemperature {
            celsius: 91.0,
            source: GpuTemperatureSource::Gpu,
        }),
        ..GpuSnapshot::default()
    }];
    let output = render_to_string(50, gpu::panel_height(&gpus), |frame| {
        gpu::render_gpus(frame, frame.area(), &theme, &gpus, &History::new(60));
    });
    insta::assert_snapshot!("gpu_discrete_throttled_with_reasons", output);
}

#[test]
fn snapshot_gpu_first_refresh_without_readings() {
    let theme = Theme::cyberpunk();
    let gpus = [GpuSnapshot {
        card: Some("card0".into()),
        driver: "i915".into(),
        integrated: true,
        ..GpuSnapshot::default()
    }];
    let output = render_to_string(50, gpu::panel_height(&gpus), |frame| {
        gpu::render_gpus(frame, frame.area(), &theme, &gpus, &History::new(60));
    });
    insta::assert_snapshot!("gpu_first_refresh_without_readings", output);
}

/// The dev machine's eGPU: an RTX 2080 SUPER rendering, with fan and power
/// draw the card does not report.
fn nvidia_gpu() -> GpuSnapshot {
    GpuSnapshot {
        vendor: GpuVendor::Nvidia,
        driver: "nvidia".into(),
        name: Some("NVIDIA GeForce RTX 2080 SUPER".into()),
        card: Some("card0".into()),
        pci_slot: Some("0000:56:00.0".into()),
        busy_percent: Some(87.0),
        vram_used_bytes: Some(3 * 1024 * 1024 * 1024),
        vram_total_bytes: Some(8 * 1024 * 1024 * 1024),
        graphics_mhz: Some(1995),
        graphics_max_mhz: Some(2130),
        power_watts: Some(212.4),
        power_limit_watts: Some(250.0),
        fan_percent: Some(64),
        temperature: Some(GpuTemperature {
            celsius: 71.0,
            source: GpuTemperatureSource::Gpu,
        }),
        pcie: Some(GpuPcieLink {
            generation: Some(3),
            width: Some(4),
            max_generation: Some(3),
            max_width: Some(16),
        }),
        throttle: Some(GpuThrottle::default()),
        ..GpuSnapshot::default()
    }
}

/// Render `gpus` 50 columns wide into `height` rows (their full height if
/// `None`).
fn render_gpu_panel(gpus: &[GpuSnapshot], height: Option<u16>) -> String {
    let theme = Theme::cyberpunk();
    let height = height.unwrap_or_else(|| gpu::panel_height(gpus));
    render_to_string(50, height, |frame| {
        gpu::render_gpus(frame, frame.area(), &theme, gpus, &History::new(60));
    })
}

#[test]
fn snapshot_gpu_nvidia_full() {
    insta::assert_snapshot!("gpu_nvidia_full", render_gpu_panel(&[nvidia_gpu()], None));
}

#[test]
fn snapshot_gpu_nvidia_with_load_history() {
    // Ramping up, five refreshes asleep, then busy again.
    let mut history = History::new(60);
    for tick in 0..40_u16 {
        let mut gpu = nvidia_gpu();
        gpu.busy_percent = Some(f32::from(tick * 5 % 101));
        if (20..25).contains(&tick) {
            gpu.power_state = GpuPowerState::Suspended;
        }
        history.record(&raptop_core::models::SystemSnapshot {
            gpus: vec![gpu],
            ..Default::default()
        });
    }
    let gpus = [nvidia_gpu()];
    let theme = Theme::cyberpunk();
    let output = render_to_string(50, gpu::panel_height(&gpus), |frame| {
        gpu::render_gpus(frame, frame.area(), &theme, &gpus, &history);
    });
    insta::assert_snapshot!("gpu_nvidia_with_load_history", output);
}

#[test]
fn snapshot_gpu_nvidia_fan_and_power_missing() {
    let gpus = [GpuSnapshot {
        fan_percent: None,
        power_watts: None,
        throttle: Some(GpuThrottle {
            active: true,
            reasons: vec![GpuThrottleReason::SwPowerCap, GpuThrottleReason::HwThermal],
        }),
        ..nvidia_gpu()
    }];
    insta::assert_snapshot!(
        "gpu_nvidia_fan_and_power_missing",
        render_gpu_panel(&gpus, None)
    );
}

#[test]
fn snapshot_gpu_amd_discrete() {
    let gpus = [GpuSnapshot {
        vendor: GpuVendor::Amd,
        driver: "amdgpu".into(),
        card: Some("card1".into()),
        busy_percent: Some(37.0),
        vram_used_bytes: Some(2 * 1024 * 1024 * 1024),
        vram_total_bytes: Some(16 * 1024 * 1024 * 1024),
        graphics_mhz: Some(1800),
        graphics_max_mhz: Some(2500),
        power_watts: Some(120.5),
        power_limit_watts: Some(220.0),
        fan_rpm: Some(1450),
        temperature: Some(GpuTemperature {
            celsius: 54.0,
            source: GpuTemperatureSource::Gpu,
        }),
        ..GpuSnapshot::default()
    }];
    insta::assert_snapshot!("gpu_amd_discrete", render_gpu_panel(&gpus, None));
}

#[test]
fn snapshot_gpu_suspended() {
    let gpus = [GpuSnapshot {
        vendor: GpuVendor::Nvidia,
        driver: "nvidia".into(),
        card: Some("card0".into()),
        power_state: GpuPowerState::Suspended,
        ..GpuSnapshot::default()
    }];
    insta::assert_snapshot!("gpu_suspended", render_gpu_panel(&gpus, None));
}

#[test]
fn snapshot_gpu_nvml_unavailable() {
    let gpus = [GpuSnapshot {
        vendor: GpuVendor::Nvidia,
        driver: "nvidia".into(),
        card: Some("card0".into()),
        nvml_unavailable: true,
        pcie: Some(GpuPcieLink {
            generation: Some(1),
            width: Some(4),
            ..GpuPcieLink::default()
        }),
        ..GpuSnapshot::default()
    }];
    insta::assert_snapshot!("gpu_nvml_unavailable", render_gpu_panel(&gpus, None));
}

#[test]
fn snapshot_gpu_two_gpus_compact() {
    let gpus = [integrated_gpu(), nvidia_gpu()];
    insta::assert_snapshot!("gpu_two_gpus_compact", render_gpu_panel(&gpus, Some(8)));
}

#[test]
fn snapshot_gpu_four_gpus_title_only() {
    let gpus = [integrated_gpu(), nvidia_gpu(), nvidia_gpu(), nvidia_gpu()];
    insta::assert_snapshot!("gpu_four_gpus_title_only", render_gpu_panel(&gpus, Some(4)));
}

// ═══════════════════════════════════════════════════════════════════════
//  GPU view
// ═══════════════════════════════════════════════════════════════════════

/// Render the GPU view `width`×`height` without history, scrolled to the
/// top.
fn render_gpu_view(gpus: &[GpuSnapshot], width: u16, height: u16) -> String {
    render_gpu_view_with(gpus, &History::new(60), width, height)
}

/// Render the GPU view `width`×`height` with `history`, scrolled to the top.
fn render_gpu_view_with(
    gpus: &[GpuSnapshot],
    history: &History,
    width: u16,
    height: u16,
) -> String {
    let theme = Theme::cyberpunk();
    let mut scroll = 0;
    render_to_string(width, height, |frame| {
        gpu_detail::render_gpu_detail(frame, frame.area(), &theme, gpus, history, &mut scroll);
    })
}

#[test]
fn snapshot_gpu_detail_intel_and_nvidia() {
    let nvidia = GpuSnapshot {
        driver_version: Some("595.104.02".into()),
        cuda_version: Some("13.2".into()),
        memory_controller_percent: Some(12.0),
        encoder_percent: Some(0.0),
        decoder_percent: Some(3.0),
        sm_mhz: Some(1995),
        memory_mhz: Some(7500),
        memory_max_mhz: Some(7751),
        performance_state: Some("P2".into()),
        pcie_rx_bytes_per_sec: Some(250_000),
        pcie_tx_bytes_per_sec: Some(1_200_000),
        processes: vec![
            GpuProcess {
                pid: 409_427,
                name: ".blender-wrappe".into(),
                kind: GpuProcessKind::Graphics,
                vram_bytes: Some(371_134_464),
            },
            GpuProcess {
                pid: 509_012,
                name: ".colmap-wrapped".into(),
                kind: GpuProcessKind::Compute,
                vram_bytes: Some(467_664_896),
            },
        ],
        ..nvidia_gpu()
    };
    insta::assert_snapshot!(
        "gpu_detail_intel_and_nvidia",
        render_gpu_view(&[integrated_gpu(), nvidia], 80, 70)
    );
}

#[test]
fn snapshot_gpu_detail_amd_suspended() {
    let gpus = [GpuSnapshot {
        vendor: GpuVendor::Amd,
        driver: "amdgpu".into(),
        card: Some("card1".into()),
        pci_slot: Some("0000:03:00.0".into()),
        power_state: GpuPowerState::Suspended,
        ..GpuSnapshot::default()
    }];
    insta::assert_snapshot!("gpu_detail_amd_suspended", render_gpu_view(&gpus, 60, 8));
}

#[test]
fn snapshot_gpu_detail_side_by_side_with_charts_and_a_nap() {
    // 40 refreshes: the iGPU idles along, the eGPU ramps up, sleeps for
    // ten refreshes, then renders.
    let mut history = History::new(300);
    for tick in 0..40_u16 {
        let mut nvidia = nvidia_gpu();
        nvidia.busy_percent = Some(f32::from(tick * 2));
        if (15..25).contains(&tick) {
            nvidia.power_state = GpuPowerState::Suspended;
        }
        let mut intel = integrated_gpu();
        intel.busy_percent = Some(f32::from(tick % 5));
        history.record(&raptop_core::models::SystemSnapshot {
            gpus: vec![intel, nvidia],
            ..Default::default()
        });
    }
    let gpus = [integrated_gpu(), nvidia_gpu()];
    insta::assert_snapshot!(
        "gpu_detail_side_by_side_with_charts",
        render_gpu_view_with(&gpus, &history, 140, 24)
    );
}

#[test]
fn snapshot_gpu_detail_without_gpus() {
    insta::assert_snapshot!("gpu_detail_without_gpus", render_gpu_view(&[], 60, 5));
}

/// Between frames an idle iGPU sleeps (RC6) and reads 0 MHz; the panel
/// shows the clock it runs at when awake.
#[test]
fn snapshot_gpu_asleep_between_frames() {
    let theme = Theme::cyberpunk();
    let gpus = [GpuSnapshot {
        graphics_mhz: Some(0),
        requested_mhz: Some(350),
        busy_percent: Some(4.2),
        ..integrated_gpu()
    }];
    let output = render_to_string(50, gpu::panel_height(&gpus), |frame| {
        gpu::render_gpus(frame, frame.area(), &theme, &gpus, &History::new(60));
    });
    insta::assert_snapshot!("gpu_asleep_between_frames", output);
}

#[test]
fn snapshot_gpu_none_takes_no_space() {
    assert_eq!(gpu::panel_height(&[]), 0);
}
