//! #1030: what does one load reading cost (the PDH collection with every counter the probe has), and what does it say?
//!
//! Run it through the build script: `build.ps1 run --release -p storylight-metrics --example load_cost`.
//!
//! Prints the median and max of 40 `read_by_disk` calls (the first 5 one second apart, so the rates have a baseline, then back to
//! back) and the last reading in full. Read-only; nothing is written.
use std::time::{Duration, Instant};

use storylight_metrics::load::default_load_probe;

fn main() {
    let mut probe = default_load_probe();
    let _ = probe.read_by_disk(); // the first collection only sets the baseline
    let mut times = Vec::new();
    let mut last = Default::default();
    for i in 0..40 {
        if i < 5 {
            std::thread::sleep(Duration::from_secs(1));
        }
        let t = Instant::now();
        let (r, _) = probe.read_by_disk();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        last = r;
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("read_by_disk: median {:.2} ms, max {:.2} ms (40 reads)", times[times.len() / 2], times[times.len() - 1]);
    println!("last reading: {last:?}");
}
