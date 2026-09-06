//! Print a machine-health snapshot — raw readings beside scores — so the
//! placeholder thresholds in `crates/metrics` can be calibrated against a real
//! machine under real load. Run it while a scan or import is going to see how
//! the scores move.
//!
//!   cargo run -p storylight-metrics --example health_check
//!   cargo run -p storylight-metrics --example health_check -- "E:/Photography"
//!
//! The optional argument is the working path whose disk is graded (defaults to
//! the current directory). Takes a few samples a second apart, since CPU load
//! is a delta between samples and the first read is always ~0.

use storylight_metrics::Monitor;

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| ".".to_string());
    let mut mon = Monitor::new(&path);

    // Prime: the first CPU sample reads ~0 (no prior delta).
    let _ = mon.sample();

    for i in 0..5 {
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let h = mon.sample();
        let mm = h.low_score();
        println!(
            "--- sample {i} — machine score {:?} (grade {:?}, {:?}) ---",
            mm.points(),
            mm.grade(),
            mm.band()
        );
        for m in h.metrics() {
            println!(
                "  {:<10} score {:?} (grade {:?}, {:?})  {}",
                m.kind,
                m.score.points(),
                m.score.grade(),
                m.score.band(),
                m.detail
            );
        }
    }
}
