//! # 📸 Widget Snapshot Tests
//!
//! Renders each widget into a virtual terminal via `TestBackend` and
//! compares the output against insta snapshots. Run `cargo insta review`
//! to accept new/changed snapshots.

use std::collections::VecDeque;

use ratatui::{backend::TestBackend, Terminal};

use raptop_core::models::{
    DiskKind, DiskSnapshot, LoadAverage, MemorySnapshot, NetworkSnapshot, SensorSnapshot,
    SystemInfo,
};
use raptop_tui::{
    theme::Theme,
    widgets::{disk, header, memory, network, sensor},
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

// ─── Memory Widget ───────────────────────────────────────────────────

#[test]
fn snapshot_memory_normal_usage() {
    let theme = Theme::cyberpunk();
    let mem = MemorySnapshot {
        total_bytes: 16_000_000_000,
        used_bytes: 6_400_000_000,
        available_bytes: 9_600_000_000,
        swap_total_bytes: 4_000_000_000,
        swap_used_bytes: 512_000_000,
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
        swap_total_bytes: 8_000_000_000,
        swap_used_bytes: 7_000_000_000,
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

// ─── Sensor Widget ───────────────────────────────────────────────────

#[test]
fn snapshot_sensors_mixed_status() {
    let theme = Theme::cyberpunk();
    let sensors = vec![
        SensorSnapshot {
            label: "CPU Core 0".into(),
            temperature_celsius: 45.0,
            max_celsius: 60.0,
            critical_celsius: Some(100.0),
        },
        SensorSnapshot {
            label: "GPU".into(),
            temperature_celsius: 82.0,
            max_celsius: 90.0,
            critical_celsius: Some(100.0),
        },
        SensorSnapshot {
            label: "NVMe SSD".into(),
            temperature_celsius: 105.0,
            max_celsius: 105.0,
            critical_celsius: Some(100.0),
        },
    ];
    let history: Vec<(String, VecDeque<f32>)> = vec![];

    let output = render_to_string(70, 10, |frame| {
        sensor::render_sensors(frame, frame.area(), &theme, &sensors, &history);
    });

    insta::assert_snapshot!("sensors_mixed_status", output);
}

#[test]
fn snapshot_sensors_empty() {
    let theme = Theme::cyberpunk();
    let sensors: Vec<SensorSnapshot> = vec![];
    let history: Vec<(String, VecDeque<f32>)> = vec![];

    let output = render_to_string(60, 6, |frame| {
        sensor::render_sensors(frame, frame.area(), &theme, &sensors, &history);
    });

    insta::assert_snapshot!("sensors_empty", output);
}

#[test]
fn snapshot_sensors_alphabetical_order() {
    let theme = Theme::cyberpunk();
    let sensors = vec![
        SensorSnapshot {
            label: "Zenith GPU".into(),
            temperature_celsius: 55.0,
            max_celsius: 70.0,
            critical_celsius: Some(95.0),
        },
        SensorSnapshot {
            label: "Alpha CPU".into(),
            temperature_celsius: 40.0,
            max_celsius: 50.0,
            critical_celsius: Some(90.0),
        },
        SensorSnapshot {
            label: "Mid NVMe".into(),
            temperature_celsius: 48.0,
            max_celsius: 60.0,
            critical_celsius: Some(85.0),
        },
    ];
    let history: Vec<(String, VecDeque<f32>)> = vec![];

    let output = render_to_string(70, 10, |frame| {
        sensor::render_sensors(frame, frame.area(), &theme, &sensors, &history);
    });

    insta::assert_snapshot!("sensors_alphabetical_order", output);
}

// ─── Disk Widget ─────────────────────────────────────────────────────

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
        disk::render_disks(frame, frame.area(), &theme, &disks, &[], &[]);
    });

    insta::assert_snapshot!("disk_multiple", output);
}

#[test]
fn snapshot_disk_empty() {
    let theme = Theme::cyberpunk();
    let disks: Vec<DiskSnapshot> = vec![];

    let output = render_to_string(60, 6, |frame| {
        disk::render_disks(frame, frame.area(), &theme, &disks, &[], &[]);
    });

    insta::assert_snapshot!("disk_empty", output);
}

// ─── Network Widget ──────────────────────────────────────────────────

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
        network::render_network(frame, frame.area(), &theme, &nets, &rx_hist, &tx_hist);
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
        network::render_network(frame, frame.area(), &theme, &nets, &rx_hist, &tx_hist);
    });

    insta::assert_snapshot!("network_empty", output);
}

// ─── Header Widget ───────────────────────────────────────────────────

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
        header::render_header(frame, frame.area(), &theme, &sys, &load, 3661, &cpu_hist);
    });

    insta::assert_snapshot!("header", output);
}

// ─── Theme Consistency ───────────────────────────────────────────────

/// Ensure the memory widget renders consistently across all themes.
#[test]
fn snapshot_memory_all_themes() {
    let mem = MemorySnapshot {
        total_bytes: 16_000_000_000,
        used_bytes: 8_000_000_000,
        available_bytes: 8_000_000_000,
        swap_total_bytes: 4_000_000_000,
        swap_used_bytes: 1_000_000_000,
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
