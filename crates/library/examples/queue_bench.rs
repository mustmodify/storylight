//! What the per-photo work queue buys (docs/design/per-photo-scheduling.md §7,
//! #45 Phase B, slice B1): how long after the user opens a stack until its
//! frames are measured, today (a rayon pass over the folder in file order, as
//! `collection_quality_in_stacks` does) against the queue (the opened stack
//! promoted to the `Open` lane),.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example queue_bench -- \
//!       <folder> [--n 60] [--stack 12] [--open-at 3] [--workers W] [--reps 3] [--load N] [--max-secs 300]
//!
//! Reads the first `--n` media files of `<folder>` in name order (read-only; the
//! folder may be JW's library). The "stack" the user opens is `--stack` frames from
//! the middle of that list, opened `--open-at` seconds into the pass. Every run
//! uses cold caches in a throwaway folder (never the app's), measures each frame
//! as the quality pass does (sharpness, tone, blown area; no detectors), at the
//! lowest thread priority. One untimed run warms the OS file cache; then `--reps`
//! rounds of the two variants run interleaved and the table gives each
//! variant's median and range.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rayon::prelude::*;
use storylight_library as lib;
use storylight_library::work::{Job, Lane, Want, WorkQueue, Workers};

struct Run {
    name: &'static str,
    /// Seconds from the start of the pass until the last frame of the stack was measured.
    stack_done: f64,
    total: f64,
}

fn since(t0: Instant) -> u64 {
    t0.elapsed().as_micros() as u64
}

/// The latest finish time among the stack's frames, in seconds.
fn latest(done: &[AtomicU64], stack: &std::ops::Range<usize>) -> f64 {
    stack.clone().map(|i| done[i].load(Relaxed)).max().unwrap_or(0) as f64 / 1e6
}

fn today(files: &[PathBuf], stack: &std::ops::Range<usize>, workers: usize) -> Run {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .start_handler(|_| lib::lowest_current_thread_priority())
        .build()
        .unwrap();
    let done: Vec<AtomicU64> = files.iter().map(|_| AtomicU64::new(0)).collect();
    let t0 = Instant::now();
    pool.install(|| {
        files.par_iter().enumerate().for_each(|(i, p)| {
            lib::measure_probe(p);
            done[i].store(since(t0), Relaxed);
        })
    });
    Run { name: "today: rayon pass in file order", stack_done: latest(&done, stack), total: t0.elapsed().as_secs_f64() }
}

fn queued(name: &'static str, files: &[PathBuf], stack: &std::ops::Range<usize>, workers: usize, open_at: f64) -> Run {
    let q = WorkQueue::new();
    let index: Arc<std::collections::HashMap<String, usize>> =
        Arc::new(files.iter().enumerate().map(|(i, p)| (p.to_string_lossy().into_owned(), i)).collect());
    let done: Arc<Vec<AtomicU64>> = Arc::new(files.iter().map(|_| AtomicU64::new(0)).collect());
    let want = Want { sharp: true, stats: true, blown: true, ..Default::default() };
    for (i, p) in files.iter().enumerate() {
        q.push(Job { photo: p.to_string_lossy().into_owned(), collection: "bench".into(), want, lane: Lane::Collection, order: i as u64 });
    }
    let t0 = Instant::now();
    let w = {
        let (index, done) = (index.clone(), done.clone());
        Workers::start(&q, workers, move |j| {
            lib::measure_probe(Path::new(&j.photo));
            done[index[&j.photo]].store(since(t0), Relaxed);
        })
    };
    std::thread::sleep(Duration::from_secs_f64(open_at));
    let open: HashSet<String> = stack.clone().map(|i| files[i].to_string_lossy().into_owned()).collect();
    q.reprioritise(|j| if open.contains(&j.photo) { (Lane::Open, j.order) } else { (Lane::Collection, j.order) });
    while !q.is_empty() {
        std::thread::sleep(Duration::from_millis(20));
    }
    w.stop(); // a worker finishes the job it holds
    Run { name, stack_done: latest(&done, stack), total: t0.elapsed().as_secs_f64() }
}

/// Cost of the queue itself: push then pop `n` jobs, in nanoseconds per job.
fn overhead(n: usize) -> f64 {
    let q = WorkQueue::new();
    let t = Instant::now();
    for i in 0..n {
        q.push(Job { photo: format!("p{i}"), collection: "c".into(), want: Want::default(), lane: Lane::Collection, order: i as u64 });
    }
    while q.try_pop_up_to(Lane::Background).is_some() {}
    t.elapsed().as_nanos() as f64 / n as f64
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: queue_bench <folder> [--n 60] [--stack 12] [--open-at 3] [--workers W]");
    let (mut n, mut stack_len, mut open_at, mut workers, mut reps, mut load) = (60usize, 12usize, 3.0f64, lib::work::default_workers(), 3usize, 0usize);
    let mut max_secs = 300u64;
    while let Some(a) = args.next() {
        let mut next = || args.next().unwrap_or_else(|| panic!("{a} needs a value"));
        match a.as_str() {
            "--load" => load = next().parse().unwrap(),
            "--max-secs" => max_secs = next().parse().unwrap(),
            "--n" => n = next().parse().unwrap(),
            "--stack" => stack_len = next().parse().unwrap(),
            "--open-at" => open_at = next().parse().unwrap(),
            "--workers" => workers = next().parse().unwrap(),
            "--reps" => reps = next().parse().unwrap(),
            _ => panic!("unknown argument {a}"),
        }
    }
    // A bound on the whole run: busy threads at normal priority can starve the
    // lowest-priority workers for good, and this holds the machine while it does.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(max_secs));
        eprintln!("queue_bench: aborted, still running after --max-secs {max_secs}");
        std::process::exit(2);
    });
    let mut files: Vec<PathBuf> =
        std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && lib::is_media_path(p)).collect();
    files.sort();
    files.truncate(n);
    let n = files.len();
    let start = n.saturating_sub(stack_len) / 2;
    let stack = start..(start + stack_len).min(n);
    let root = std::env::temp_dir().join(format!("sl-queue-bench-{}", std::process::id()));
    println!(
        "{n} frames from {dir}; stack = frames {}..{} opened {open_at} s in; {workers} workers (+ the pass runs at lowest priority)",
        stack.start, stack.end
    );

    // `--load N`: N busy threads at normal priority beside the lowest-priority
    // workers, standing in for another app using the machine (an import hashing
    // files, a build). Both variants run under it, so the table says what the
    // lowest priority costs the opened stack.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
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
        println!("with {load} normal-priority busy threads running beside the workers");
    }

    // One untimed run warms the OS file cache; then `reps` rounds of the two
    // variants, interleaved so drift hits all of them alike.
    let mut k = 0;
    let mut one = |which: &str| {
        k += 1;
        let cache = root.join(format!("cache{k}"));
        std::fs::create_dir_all(&cache).unwrap();
        let _cache = storylight_ingest::localdata::redirect_local_data(&cache); // cold, and never JW's
        match which {
            "today" => today(&files, &stack, workers),
            _ => queued("queue: stack promoted to the Open lane", &files, &stack, workers, open_at),
        }
    };
    let _ = one("today");
    let mut runs: Vec<Vec<Run>> = vec![Vec::new(), Vec::new()];
    for _ in 0..reps {
        for (i, which) in ["today", "queue"].iter().enumerate() {
            runs[i].push(one(which));
        }
    }
    let spread = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        format!("{:>5.1} ({:.1}-{:.1})", v[v.len() / 2], v[0], v[v.len() - 1])
    };
    println!("\n{reps} runs each, median (min-max), seconds\n{:<46} {:>22} {:>22}", "variant", "stack, after opening", "whole pass");
    for rs in &runs {
        let after: Vec<f64> = rs.iter().map(|r| (r.stack_done - open_at).max(0.0)).collect();
        let total: Vec<f64> = rs.iter().map(|r| r.total).collect();
        println!("{:<46} {:>22} {:>22}", rs[0].name, spread(&mut after.clone()), spread(&mut total.clone()));
    }
    stop.store(true, Relaxed);
    for s in spinners {
        let _ = s.join();
    }
    println!("\nqueue overhead: {:.0} ns per job (push + pop, 100000 jobs)", overhead(100_000));
    let _ = std::fs::remove_dir_all(&root);
}
