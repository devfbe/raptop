//! End-to-end check that strings controlled by other processes reach the
//! frontend without terminal control sequences.
//!
//! Spawns a real `sh` through a symlink whose name (→ `comm`), `argv[0]`,
//! working directory and environment all carry escape sequences, then runs
//! it through the collector. (`sh` rather than `sleep`: multicall coreutils
//! builds pick the applet from `argv[0]`.)

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use raptop_core::collector::SystemCollector;

/// Kills the child when the test ends, even on assertion failure.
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

fn find_in_path(program: &str) -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is set");
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("{program} not found in PATH"))
}

fn spawn_evil_process(tag: &str) -> EvilProcess {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("sanitize-{tag}-{}", std::process::id()));
    let cwd = dir.join("cwd\x1b]0;cwd\x07");
    std::fs::create_dir_all(&cwd).expect("create evil cwd");
    let link = dir.join("\x1b]0;pwn\x07");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(find_in_path("sh"), &link).expect("create evil symlink");

    // `read` blocks on the piped stdin until the test kills the shell.
    let child = Command::new(&link)
        .arg0("\x1b]52;c;aGk=\x07")
        .args(["-c", "read -r line"])
        .stdin(Stdio::piped())
        .current_dir(&cwd)
        .env("EVIL", "\x1b[2J\u{202E}")
        .spawn()
        .expect("spawn evil shell");
    wait_until_exec_done(child.id());
    EvilProcess { child, dir }
}

/// `spawn` can return while the child still runs the pre-exec copy of the
/// test process, whose `/proc` entries (environment, command line) are ours.
/// Wait until the child's command line is the one we asked for.
fn wait_until_exec_done(pid: u32) {
    let cmdline = format!("/proc/{pid}/cmdline");
    let script: &[u8] = b"read -r line";
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if std::fs::read(&cmdline)
            .is_ok_and(|bytes| bytes.windows(script.len()).any(|w| w == script))
        {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("process {pid} did not exec within 5 s");
}

fn assert_clean(what: &str, s: &str) {
    assert!(
        !s.chars()
            .any(|c| c.is_control()
                || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')),
        "{what} contains a control character: {s:?}"
    );
}

#[test]
fn test_collected_process_strings_have_no_control_chars() {
    let evil = spawn_evil_process("snapshot");
    let pid = evil.child.id();
    let mut collector = SystemCollector::new();
    let snapshot = collector.refresh();

    let proc = snapshot
        .processes
        .iter()
        .find(|p| p.pid == pid)
        .expect("spawned process is in the snapshot");
    assert!(proc.command.contains("]52;c;aGk="), "{:?}", proc.command);
    assert_clean("name", &proc.name);
    assert_clean("command", &proc.command);
    assert_clean("exe", &proc.exe);
    assert_clean("user", &proc.user);
}

#[test]
fn test_collected_process_detail_has_no_control_chars() {
    let evil = spawn_evil_process("detail");
    let detail = SystemCollector::collect_process_detail(evil.child.id());

    assert!(detail.cwd.contains("]0;cwd"), "{:?}", detail.cwd);
    assert!(
        detail.environ.iter().any(|e| e.starts_with("EVIL=")),
        "{:?}",
        detail.environ
    );
    assert_clean("cmdline", &detail.cmdline);
    assert_clean("exe", &detail.exe);
    assert_clean("cwd", &detail.cwd);
    assert_clean("root", &detail.root);
    for var in &detail.environ {
        assert_clean("environ", var);
    }
    for cg in &detail.cgroups {
        assert_clean("cgroup path", &cg.path);
    }
    for lib in &detail.shared_libraries {
        assert_clean("shared library", &lib.path);
    }
}
