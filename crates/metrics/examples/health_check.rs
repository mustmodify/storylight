//! Print a machine-health snapshot — raw readings beside scores — so the
//! thresholds in `crates/metrics` can be calibrated against a real machine
//! under real load. Run it while a scan or import is going to see how the
//! scores move.
//!
//!   cargo run -p storylight-metrics --example health_check
//!   cargo run -p storylight-metrics --example health_check -- "E:/Photography"
//!
//! The optional first argument is the working path whose disk is graded
//! (defaults to the current directory, made absolute). With no other option it
//! takes five samples a second apart, since CPU load is a delta between
//! samples and the first read is always ~0.
//!
//! To LOG a real load (it only reads counters, and writes only the file named):
//!
//!   ... -- "E:/Photography" --minutes 20 --every 2 --csv C:/Users/jw/storylight-wt/_pictures/health-log.csv
//!
//! takes a sample every `--every` seconds (default 1) for `--minutes` minutes and appends one
//! row per metric per sample to the CSV: unix seconds, machine score, the metric's kind, its score points, grade, band and
//! its detail text (which holds the raw reading), so the knee points can be fitted afterwards.

use std::io::Write;
use storylight_metrics::Monitor;

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    let path = match args.peek() {
        Some(a) if !a.starts_with("--") => args.next().unwrap(),
        _ => ".".to_string(),
    };
    let (mut minutes, mut every, mut csv) = (None::<f64>, 1.0f64, None::<String>);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--minutes" => minutes = args.next().and_then(|v| v.parse().ok()),
            "--every" => every = args.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(1.0).max(0.2),
            "--csv" => csv = args.next(),
            other => eprintln!("ignored: {other}"),
        }
    }
    let mut mon = Monitor::new(&path);
    let mut file = csv.as_ref().map(|p| {
        let new = !std::path::Path::new(p).exists();
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p).expect("open the csv");
        if new {
            writeln!(f, "unix_s,machine_points,metric,points,grade,band,detail").ok();
        }
        f
    });

    // Prime: the first CPU sample reads ~0 (no prior delta).
    let _ = mon.sample();

    let samples = match minutes {
        Some(m) => ((m * 60.0) / every).ceil() as usize,
        None => 5,
    };
    for i in 0..samples {
        std::thread::sleep(std::time::Duration::from_millis((every * 1000.0) as u64));
        let h = mon.sample();
        let mm = h.low_score();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if let Some(f) = file.as_mut() {
            for m in h.metrics() {
                // the detail may hold commas: quote it
                writeln!(f, "{now},{:?},{:?},{:?},{:?},{:?},\"{}\"", mm.points(), m.kind, m.score.points(), m.score.grade(), m.score.band(), m.detail.replace('"', "'")).ok();
            }
            f.flush().ok();
            if i % 30 == 0 {
                println!("sample {i} of {samples} (machine score {:?})", mm.points());
            }
            continue;
        }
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
