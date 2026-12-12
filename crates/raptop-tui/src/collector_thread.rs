//! # 🧵 Collector Thread
//!
//! Runs the [`SystemCollector`] — and the cgroup explorer's sysfs walk —
//! on a thread of its own, so the UI thread only receives results and
//! draws. A refresh reads a few hundred files and can block for as long as
//! a stuck file system pleases; on the UI thread that froze the screen and
//! Ctrl+C with it.
//!
//! The UI thread sends a [`Job`] and later picks up the matching [`Done`].
//! At most one job of each kind is in flight, so a collector that is stuck
//! does not pile up requests behind it.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Instant;

use raptop_core::{collector::SystemCollector, models::SystemSnapshot};

use crate::widgets::cgroup_explorer::{CgroupNode, read_cgroup_tree};

/// Work for the collector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Job {
    /// Take a snapshot; list the network connections if `connections`,
    /// take the slow GPU readings if `gpu_details`.
    Snapshot {
        /// Whether the snapshot should list the network connections.
        connections: bool,
        /// Whether the snapshot should have the GPU readings that take
        /// long (NVIDIA PCIe throughput).
        gpu_details: bool,
    },
    /// Read the cgroup tree under the cgroup2 mount `root`.
    CgroupTree {
        /// Where cgroup2 is mounted.
        root: String,
    },
}

/// The result of a [`Job`].
#[derive(Debug)]
pub(crate) enum Done {
    /// A new snapshot.
    Snapshot(Box<SystemSnapshot>),
    /// The cgroup tree, and when it was read.
    CgroupTree {
        /// The tree as read.
        tree: CgroupNode,
        /// When it was read, for the CPU rates.
        read_at: Instant,
    },
}

/// A message to the collector thread.
enum Command {
    Run(Job),
    SetDockerSocket(PathBuf),
}

/// Carry out `job` with `collector`.
pub(crate) fn run_job(collector: &mut SystemCollector, job: Job) -> Done {
    match job {
        Job::Snapshot {
            connections,
            gpu_details,
        } => {
            collector.set_collect_connections(connections);
            collector.set_collect_gpu_details(gpu_details);
            Done::Snapshot(Box::new(collector.refresh()))
        }
        Job::CgroupTree { root } => Done::CgroupTree {
            tree: read_cgroup_tree(&root),
            read_at: Instant::now(),
        },
    }
}

/// Handle on the collector thread.
///
/// Dropping it closes the command channel; the thread ends after the job
/// it is working on, if any. It is not waited for — a job stuck on a dead
/// NFS server must not keep raptop from quitting.
pub(crate) struct CollectorThread {
    commands: Sender<Command>,
    results: Receiver<Done>,
    snapshot_pending: bool,
    cgroup_tree_pending: bool,
}

impl CollectorThread {
    /// Move `collector` onto a new thread.
    ///
    /// # Errors
    ///
    /// When the thread cannot be spawned.
    pub(crate) fn spawn(mut collector: SystemCollector) -> std::io::Result<Self> {
        let (commands, command_rx) = mpsc::channel::<Command>();
        let (result_tx, results) = mpsc::channel::<Done>();
        std::thread::Builder::new()
            .name("raptop-collector".to_string())
            .spawn(move || {
                // Ends when the UI drops its sender, or stops listening.
                for command in command_rx {
                    match command {
                        Command::Run(job) => {
                            if result_tx.send(run_job(&mut collector, job)).is_err() {
                                break;
                            }
                        }
                        Command::SetDockerSocket(path) => collector.set_docker_socket(path),
                    }
                }
            })?;
        Ok(Self {
            commands,
            results,
            snapshot_pending: false,
            cgroup_tree_pending: false,
        })
    }

    /// Hand `job` to the thread, unless one of its kind is still pending.
    /// Returns whether it was sent.
    pub(crate) fn submit(&mut self, job: Job) -> bool {
        let pending = match job {
            Job::Snapshot { .. } => &mut self.snapshot_pending,
            Job::CgroupTree { .. } => &mut self.cgroup_tree_pending,
        };
        if *pending {
            return false;
        }
        // A send only fails when the thread is gone (it panicked); then
        // there is nobody to wait for either.
        *pending = self.commands.send(Command::Run(job)).is_ok();
        *pending
    }

    /// Whether a job has been sent and its result not yet taken.
    pub(crate) fn is_busy(&self) -> bool {
        self.snapshot_pending || self.cgroup_tree_pending
    }

    /// A finished job's result, if one is ready.
    pub(crate) fn try_take(&mut self) -> Option<Done> {
        match self.results.try_recv() {
            Ok(done) => {
                match done {
                    Done::Snapshot(_) => self.snapshot_pending = false,
                    Done::CgroupTree { .. } => self.cgroup_tree_pending = false,
                }
                Some(done)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                // The thread died; nothing will come any more.
                self.snapshot_pending = false;
                self.cgroup_tree_pending = false;
                None
            }
        }
    }

    /// Ask a different Docker API socket for container metadata.
    pub(crate) fn set_docker_socket(&self, path: PathBuf) {
        // Ignored if the thread is gone: then there are no snapshots anyway.
        let _ = self.commands.send(Command::SetDockerSocket(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Wait up to a few seconds for the thread's next result.
    fn wait_for(thread: &mut CollectorThread) -> Done {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(done) = thread.try_take() {
                return done;
            }
            assert!(
                Instant::now() < deadline,
                "no result from the collector thread"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn test_collector_thread_delivers_snapshots() {
        let mut thread = CollectorThread::spawn(SystemCollector::new()).expect("spawn");
        assert!(thread.submit(Job::Snapshot {
            connections: false,
            gpu_details: false,
        }));
        assert!(thread.is_busy());
        // One snapshot at a time: a second request waits for the first.
        assert!(!thread.submit(Job::Snapshot {
            connections: false,
            gpu_details: false,
        }));

        let Done::Snapshot(snapshot) = wait_for(&mut thread) else {
            panic!("expected a snapshot");
        };
        assert!(!snapshot.processes.is_empty());
        assert!(
            snapshot.connections.is_empty(),
            "connections were not asked for"
        );
        assert!(!thread.is_busy());
        assert!(thread.submit(Job::Snapshot {
            connections: true,
            gpu_details: false,
        }));
    }

    #[test]
    fn test_collector_thread_reads_the_cgroup_tree() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(root.path().join("system.slice")).expect("mkdir");
        let mut thread = CollectorThread::spawn(SystemCollector::new()).expect("spawn");
        let root = root.path().to_string_lossy().into_owned();
        assert!(thread.submit(Job::CgroupTree { root }));
        let Done::CgroupTree { tree, .. } = wait_for(&mut thread) else {
            panic!("expected a cgroup tree");
        };
        assert_eq!(tree.children.len(), 1);
        assert_eq!(tree.children[0].name, "system.slice");
    }
}
