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

/// The foreground task: one measure of each of `frames`, one after the other, at normal priority, each timed. Every
/// frame is one the run has not measured, so none comes from a cache.
fn foreground(frames: &[PathBuf]) -> Vec<f64> {
    frames
        .iter()
        .map(|f| {
            let t = Instant::now();
            lib::measure_probe(f);
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect()
}

/// One pass over `files` with `sleep_ms` before each job. Returns (pass seconds, foreground ms per probe).
fn run(files: &[PathBuf], workers: usize, sleep_ms: u64, probe_frames: &[PathBuf]) -> (f64, Vec<f64>) {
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
    let fg = foreground(probe_frames);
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
    let (mut sleeps, mut reps) = (vec![0u64, 50, 200, 500], 1usize);
    while let Some(a) = args.next() {
        let mut next = || args.next().unwrap_or_else(|| panic!("{a} needs a value"));
        match a.as_str() {
            "--n" => n = next().parse().unwrap(),
            "--workers" => workers = next().parse().unwrap(),
            "--load" => load = next().parse().unwrap(),
            "--probes" => probes = next().parse().unwrap(),
            "--max-secs" => max_secs = next().parse().unwrap(),
            "--reps" => reps = next().parse().unwrap(),
            "--sleeps" => sleeps = next().split(',').map(|v| v.parse().unwrap()).collect(),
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
    let sets = 1 + sleeps.len() * reps;
    files.truncate(n + sets * probes);
    // the pass takes the first `pass_n` frames; the foreground probes of each run take frames after them, a different
    // set for each run (the alone baseline and the four sleeps), so that nothing is measured twice
    let pass_n = n.min(files.len().saturating_sub(sets * probes)).max(1);
    let probe_sets: Vec<Vec<PathBuf>> = (0..sets).map(|k| files[pass_n + k * probes..pass_n + (k + 1) * probes].to_vec()).collect();
    let pass: Vec<PathBuf> = files[..pass_n].to_vec();
    let root = std::env::temp_dir().join(format!("sl-trickle-bench-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    println!("{} frames in the pass from {dir}; {workers} workers at the lowest priority; foreground probe = {probes} frames not in the pass, measured one after the other", pass.len());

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

    let cache = |k: usize| {
        let c = root.join(format!("cache{k}"));
        std::fs::create_dir_all(&c).unwrap();
        storylight_ingest::localdata::redirect_local_data(&c) // cold, and never JW's
    };
    // the file cache is warmed by reading each frame once; the analysis cache starts empty for every run
    for f in probe_sets.iter().flatten().chain(pass.iter()) {
        let _ = std::fs::read(f);
    }
    let c0 = cache(0);
    let mut alone = foreground(&probe_sets[0]);
    drop(c0);
    let base = median(&mut alone);
    println!("\nforeground probe alone: median {base:.0} ms\n");
    println!("{:>9} {:>12} {:>14} {:>16} {:>14}", "sleep ms", "pass s", "frames/s", "foreground ms", "vs alone");
    let mut results: Vec<(u64, Vec<f64>, Vec<f64>)> = sleeps.iter().map(|&sl| (sl, vec![], vec![])).collect();
    let mut k = 0;
    for _rep in 0..reps {
        for (idx, &sleep_ms) in sleeps.iter().enumerate() {
            k += 1;
            let c = cache(k);
            let (secs, mut fg) = run(&pass, workers, sleep_ms, &probe_sets[k]);
            drop(c);
            let m = median(&mut fg);
            println!("{:>9} {:>12.1} {:>14.2} {:>16.0} {:>13.0}%", sleep_ms, secs, pass.len() as f64 / secs, m, (m / base - 1.0) * 100.0);
            results[idx].1.push(secs);
            results[idx].2.push(m);
        }
    }
    if reps > 1 {
        println!("
over {reps} runs each: median (min-max)");
        println!("{:>9} {:>26} {:>30}", "sleep ms", "pass s", "foreground ms");
        for (sl, mut pass_s, mut fg_ms) in results {
            let (lo_p, hi_p) = (pass_s.iter().cloned().fold(f64::MAX, f64::min), pass_s.iter().cloned().fold(0.0, f64::max));
            let (lo_f, hi_f) = (fg_ms.iter().cloned().fold(f64::MAX, f64::min), fg_ms.iter().cloned().fold(0.0, f64::max));
            println!("{:>9} {:>10.1} ({:.1}-{:.1}) {:>14.0} ({:.0}-{:.0})", sl, median(&mut pass_s), lo_p, hi_p, median(&mut fg_ms), lo_f, hi_f);
        }
    }
    stop.store(true, Relaxed);
    for s in spinners {
        let _ = s.join();
    }
    let _ = std::fs::remove_dir_all(&root);
}
