//! Terminal-escape injection: strings other users control must never put a
//! control character into the frame buffer that is flushed to the terminal.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use ratatui::{backend::TestBackend, Terminal};

use raptop_core::collector::SystemCollector;
use raptop_tui::{
    theme::Theme,
    widgets::{cgroup_explorer, process, process_detail},
};

/// A shell whose `comm`, `argv[0]`, cwd and environment carry escape
/// sequences. Killed when dropped.
struct EvilProcess {
    child: Child,
    dir: PathBuf,
}

impl Drop for EvilProcess {
    fn drop(&mut self) {
        // Best effort: the test outcome does not depend on cleanup.
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn spawn_evil_process() -> EvilProcess {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("tui-sanitize-{}", std::process::id()));
    let cwd = dir.join("cwd\x1b]0;cwd\x07");
    std::fs::create_dir_all(&cwd).expect("create evil cwd");
    let link = dir.join("\x1b]0;pwn\x07");
    let _ = std::fs::remove_file(&link);
    let path = std::env::var_os("PATH").expect("PATH is set");
    let sh = std::env::split_paths(&path)
        .map(|d| d.join("sh"))
        .find(|candidate| candidate.is_file())
        .expect("sh in PATH");
    std::os::unix::fs::symlink(sh, &link).expect("create evil symlink");

    let child = Command::new(&link)
        .arg0("\x1b]52;c;aGk=\x07")
        .args(["-c", "read -r line"])
        .stdin(Stdio::piped())
        .current_dir(&cwd)
        .env("EVIL", "\x1b[2J\u{202E}")
        .spawn()
        .expect("spawn evil shell");
    EvilProcess { child, dir }
}

/// Draw into a `TestBackend` and return every cell symbol, row by row.
fn render(width: u16, height: u16, draw: impl FnOnce(&mut ratatui::Frame)) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
    terminal.draw(draw).expect("draw");
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn assert_no_control_chars(screen: &str) {
    for (row, line) in screen.lines().enumerate() {
        assert!(
            !line.chars().any(|c| c.is_control()
                || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')),
            "row {row} contains a control character: {line:?}"
        );
    }
}

#[test]
fn test_evil_process_renders_without_control_chars() {
    let evil = spawn_evil_process();
    let pid = evil.child.id();
    let mut collector = SystemCollector::new(2);
    let snapshot = collector.refresh();
    let procs: Vec<_> = snapshot
        .processes
        .into_iter()
        .filter(|p| p.pid == pid)
        .collect();
    assert_eq!(procs.len(), 1, "spawned process is in the snapshot");
    let detail = collector.collect_process_detail(pid);
    let theme = Theme::cyberpunk();

    let table = render(200, 8, |frame| {
        let mut state = process::ProcessTableState::default();
        process::render_processes(frame, frame.area(), &theme, &procs, &mut state, false);
    });
    assert!(table.contains("]52;c;aGk="), "command is shown:\n{table}");
    assert_no_control_chars(&table);

    let detail_screen = render(200, 80, |frame| {
        let mut state = process_detail::ProcessDetailState::default();
        process_detail::render_process_detail(frame, frame.area(), &theme, &detail, &mut state);
    });
    assert!(detail_screen.contains("]0;cwd"), "cwd is shown");
    assert_no_control_chars(&detail_screen);
}

#[test]
fn test_cgroup_explorer_renders_evil_names_without_control_chars() {
    let evil_name = "evil\x1b]0;x\x07.scope";
    let evil_path = format!("/sys/fs/cgroup/{evil_name}");
    let mut state = cgroup_explorer::CgroupExplorerState {
        tree: cgroup_explorer::CgroupNode {
            name: "cgroup".into(),
            path: "/sys/fs/cgroup".into(),
            children: vec![cgroup_explorer::CgroupNode {
                name: evil_name.into(),
                path: evil_path,
                depth: 1,
                ..Default::default()
            }],
            ..Default::default()
        },
        loaded: true,
        ..Default::default()
    };
    // Select the evil child so the detail pane shows its name and path.
    state.select_next();
    let theme = Theme::cyberpunk();

    let screen = render(120, 15, |frame| {
        cgroup_explorer::render_cgroup_explorer(frame, frame.area(), &theme, &mut state);
    });
    assert!(screen.contains("]0;x"), "evil name is shown:\n{screen}");
    assert_no_control_chars(&screen);
}
