//! What the orange-band trickle buys and costs (unmeasured.md #4).
//!
//! At orange every queued job sleeps 200 ms before it runs (`THROTTLE_TRICKLE`, tasks.rs), and an import
//! sleeps 200 ms a file at orange and 500 ms at red (`pace_for`). Nobody showed that the sleep eases the
//! machine. This runs the same background pass (the per-photo measure, from the work queue's workers at
//! the lowest thread priority, as the app does) with a sleep of 0, 50, 200 and 500 ms before each job, and
//! beside it a "foreground" task at normal priority standing in for the user (one measure of a frame,
//! repeated). The table gives, per sleep: how long the pass takes, and how long the foreground task takes
//! while the pass runs, against the foreground task alone.
//!
//! Usage:
//!   trickle_bench <folder> [--n 40] [--workers W] [--load N] [--probes 8] [--max-secs 600]
//!
//! Reads the first `--n` media files of `<folder>` in name order (read-only). Every run uses a throwaway
//! cache folder (never the app's). `--load N`: N busy threads at normal priority, for a busy machine.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use storylight_library as lib;
use storylight_library::work::{Job, Lane, Want, WorkQueue, Workers};

fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// The foreground task: `probes` measures of `frame`, one after the other, at normal priority, each timed.
fn foreground(frame: &Path, probes: usize) -> Vec<f64> {
    (0..probes)
        .map(|_| {
            let t = Instant::now();
            lib::measure_probe(frame.to_str().unwrap());
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect()
}

/// One pass over `files` with `sleep_ms` before each job. Returns (pass seconds, foreground ms per probe).
fn run(files: &[PathBuf], workers: usize, sleep_ms: u64, frame: &Path, probes: usize) -> (f64, Vec<f64>) {
    let q = WorkQueue::new();
    let want = Want { sharp: true, stats: true, blown: true, ..Default::default() };
    for (i, p) in files.iter().enumerate() {
        q.push(Job { photo: p.to_string_lossy().into_owned(), collection: "bench".into(), want, lane: Lane::Collection, order: i as u64 });
    }
    let t0 = Instant::now();
    let w = Workers::start(&q, workers, move |j| {
        if sleep_ms > 0 {
            std::thread::sleep(Duration::from_millis(sleep_ms));
        }
        lib::measure_probe(Path::new(&j.photo));
    });
    std::thread::sleep(Duration::from_millis(500)); // the pass is under way
    let fg = foreground(frame, probes);
    while !q.is_empty() {
        std::thread::sleep(Duration::from_millis(20));
    }
    w.stop();
    (t0.elapsed().as_secs_f64(), fg)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: trickle_bench <folder> [--n 40] [--workers W] [--load N] [--probes 8]");
    let (mut n, mut workers, mut load, mut probes, mut max_secs) = (40usize, lib::work::default_workers(), 0usize, 8usize, 600u64);
    while let Some(a) = args.next() {
        let mut next = || args.next().unwrap_or_else(|| panic!("{a} needs a value"));
        match a.as_str() {
            "--n" => n = next().parse().unwrap(),
            "--workers" => workers = next().parse().unwrap(),
            "--load" => load = next().parse().unwrap(),
            "--probes" => probes = next().parse().unwrap(),
            "--max-secs" => max_secs = next().parse().unwrap(),
            _ => panic!("unknown argument {a}"),
        }
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(max_secs));
        eprintln!("trickle_bench: aborted, still running after --max-secs {max_secs}");
        std::process::exit(2);
    });
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && lib::is_media_path(p)).collect();
    files.sort();
    files.truncate(n);
    let frame = files[files.len() / 2].clone();
    let root = std::env::temp_dir().join(format!("sl-trickle-bench-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let _cache = storylight_ingest::localdata::redirect_local_data(&root); // cold, and never JW's
    println!("{} frames from {dir}; {workers} workers at the lowest priority; foreground probe = one measure of {}, {probes} times", files.len(), frame.file_name().unwrap().to_string_lossy());

    let stop = Arc::new(AtomicBool::new(false));
    let spinners: Vec<_> = (0..load)
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut x = 1u64;
                while !stop.load(Relaxed) {
                    x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407));
                }
            })
        })
        .collect();
    if load > 0 {
        println!("with {load} normal-priority busy threads running beside everything");
    }

    let _ = foreground(&frame, 2); // warm the file cache
    let mut alone = foreground(&frame, probes);
    let base = median(&mut alone);
    println!("\nforeground probe alone: median {base:.0} ms\n");
    println!("{:>9} {:>12} {:>14} {:>16} {:>14}", "sleep ms", "pass s", "frames/s", "foreground ms", "vs alone");
    for sleep_ms in [0u64, 50, 200, 500] {
        let (secs, mut fg) = run(&files, workers, sleep_ms, &frame, probes);
        let m = median(&mut fg);
        println!("{:>9} {:>12.1} {:>14.2} {:>16.0} {:>13.0}%", sleep_ms, secs, files.len() as f64 / secs, m, (m / base - 1.0) * 100.0);
    }
    stop.store(true, Relaxed);
    for s in spinners {
        let _ = s.join();
    }
    let _ = std::fs::remove_dir_all(&root);
}
