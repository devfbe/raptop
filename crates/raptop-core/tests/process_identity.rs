//! The identity recorded from a snapshot must be recognised by the check
//! that runs right before a signal is sent — otherwise every signal sent
//! from the UI would be refused as "PID reused".

use std::process::{Command, Stdio};

use raptop_core::collector::SystemCollector;
use raptop_core::models::ProcessIdentity;

#[test]
fn test_snapshot_identity_matches_the_running_process() {
    let mut child = Command::new("sh")
        .args(["-c", "read -r line"])
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn sh");
    let snapshot = SystemCollector::new(2).refresh();
    let proc = snapshot
        .processes
        .iter()
        .find(|p| p.pid == child.id())
        .expect("child is in the snapshot");

    let identity = ProcessIdentity::of(proc);
    let running = identity.is_running();

    // Clean up before asserting so a failure does not leak the child.
    child.kill().expect("kill child");
    child.wait().expect("reap child");
    assert!(
        running,
        "{identity:?} vs {:?}",
        ProcessIdentity::current(proc.pid)
    );
}
