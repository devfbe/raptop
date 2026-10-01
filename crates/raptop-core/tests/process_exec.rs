//! A process that replaces its program with `exec` must show up under its new
//! name and command line, not the ones it had when raptop first saw it.

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use raptop_core::collector::SystemCollector;

/// Kills the child when the test ends, even on assertion failure.
struct Shell(Child);

impl Drop for Shell {
    fn drop(&mut self) {
        // Best effort: the test outcome does not depend on cleanup.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for_comm(pid: u32, comm: &str) {
    let path = format!("/proc/{pid}/comm");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if std::fs::read_to_string(&path).is_ok_and(|c| c.trim_end() == comm) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("process {pid} never became {comm:?}");
}

#[test]
fn test_process_shows_its_new_program_after_exec() {
    // The shell waits for a line on stdin, then becomes `sleep`.
    let mut shell = Shell(
        Command::new("sh")
            .args(["-c", "read -r line; exec sleep 30"])
            .stdin(Stdio::piped())
            .spawn()
            .expect("spawn sh"),
    );
    let pid = shell.0.id();
    wait_for_comm(pid, "sh");

    let mut collector = SystemCollector::new();
    let before = collector.refresh();
    let shell_entry = before
        .processes
        .iter()
        .find(|p| p.pid == pid)
        .expect("shell is in the first snapshot");
    assert_eq!(shell_entry.name, "sh");

    shell
        .0
        .stdin
        .as_mut()
        .expect("stdin is piped")
        .write_all(b"go\n")
        .expect("wake the shell");
    wait_for_comm(pid, "sleep");

    let after = collector.refresh();
    let entry = after
        .processes
        .iter()
        .find(|p| p.pid == pid)
        .expect("process is still there after exec");
    assert_eq!(entry.name, "sleep");
    assert_eq!(entry.command, "sleep 30");
    assert!(
        entry.exe.ends_with("sleep") || entry.exe.contains("coreutils"),
        "{:?}",
        entry.exe
    );
}
