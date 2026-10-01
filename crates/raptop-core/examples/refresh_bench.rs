//! Measure how long one [`SystemCollector::refresh`] takes on this machine.
//!
//! ```text
//! cargo run --release -p raptop-core --example refresh_bench [ROUNDS]
//! ```
//!
//! Prints the time to build the collector and the minimum, median and
//! maximum of `ROUNDS` refreshes (default 20), 200 ms apart so sysinfo has
//! something to diff, like it would at a short refresh interval — once with
//! the network connections listed, once without.

use std::time::{Duration, Instant};

use raptop_core::collector::SystemCollector;

fn main() {
    let rounds: usize = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .filter(|&rounds| rounds > 0)
        .unwrap_or(20);

    let start = Instant::now();
    let mut collector = SystemCollector::new();
    let setup = start.elapsed();

    println!("collector setup: {setup:?}");
    for connections in [true, false] {
        collector.set_collect_connections(connections);
        let mut timings = Vec::with_capacity(rounds);
        let mut processes = 0;
        for _ in 0..rounds {
            std::thread::sleep(Duration::from_millis(200));
            let start = Instant::now();
            let snapshot = collector.refresh();
            timings.push(start.elapsed());
            processes = snapshot.processes.len();
        }
        timings.sort();
        println!(
            "refresh ({rounds} rounds, {processes} processes, connections {}): \
             min {:?}  median {:?}  max {:?}",
            if connections { "on" } else { "off" },
            timings[0],
            timings[timings.len() / 2],
            timings[timings.len() - 1],
        );
    }
}
