//! What the per-photo work queue buys (docs/design/per-photo-scheduling.md §7,
//! #45 Phase B, slice B1): how long after the user opens a stack until its
//! frames are measured, today (a rayon pass over the folder in file order, as
//! `collection_quality_in_piles` does) against the queue (the opened stack
//! promoted to the `Open` lane), and what the reserved worker costs the pass.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example queue_bench -- \
//!       <folder> [--n 60] [--pile 12] [--open-at 3] [--workers W]
//!
//! Reads the first `--n` media files of `<folder>` in name order (read-only; the
//! folder may be JW's library). The "stack" the user opens is `--pile` frames from
//! the middle of that list, opened `--open-at` seconds into the pass. Every run
//! uses cold caches in a throwaway folder (never the app's), measures each frame
//! as the quality pass does (sharpness, tone, blown area; no detectors), at the
//! lowest thread priority. The OS file cache is warm after the first run, so the
//! last run repeats the first: compare the runs after the first with each other.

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
    pile_done: f64,
    total: f64,
}

fn since(t0: Instant) -> u64 {
    t0.elapsed().as_micros() as u64
}

/// The latest finish time among the stack's frames, in seconds.
fn latest(done: &[AtomicU64], pile: &std::ops::Range<usize>) -> f64 {
    pile.clone().map(|i| done[i].load(Relaxed)).max().unwrap_or(0) as f64 / 1e6
}

fn today(files: &[PathBuf], pile: &std::ops::Range<usize>, workers: usize) -> Run {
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
    Run { name: "today: rayon pass in file order", pile_done: latest(&done, pile), total: t0.elapsed().as_secs_f64() }
}

fn queued(name: &'static str, files: &[PathBuf], pile: &std::ops::Range<usize>, workers: usize, reserve: bool, open_at: f64) -> Run {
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
        Workers::start(&q, workers, reserve, move |j| {
            lib::measure_probe(Path::new(&j.photo));
            done[index[&j.photo]].store(since(t0), Relaxed);
        })
    };
    std::thread::sleep(Duration::from_secs_f64(open_at));
    let open: HashSet<String> = pile.clone().map(|i| files[i].to_string_lossy().into_owned()).collect();
    q.reprioritise(|j| if open.contains(&j.photo) { (Lane::Open, j.order) } else { (Lane::Collection, j.order) });
    while !q.is_empty() {
        std::thread::sleep(Duration::from_millis(20));
    }
    w.stop(); // a worker finishes the job it holds
    Run { name, pile_done: latest(&done, pile), total: t0.elapsed().as_secs_f64() }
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
    let dir = args.next().expect("usage: queue_bench <folder> [--n 60] [--pile 12] [--open-at 3] [--workers W]");
    let (mut n, mut pile_len, mut open_at, mut workers) = (60usize, 12usize, 3.0f64, lib::work::default_workers());
    while let Some(a) = args.next() {
        let mut next = || args.next().unwrap_or_else(|| panic!("{a} needs a value"));
        match a.as_str() {
            "--n" => n = next().parse().unwrap(),
            "--pile" => pile_len = next().parse().unwrap(),
            "--open-at" => open_at = next().parse().unwrap(),
            "--workers" => workers = next().parse().unwrap(),
            _ => panic!("unknown argument {a}"),
        }
    }
    let mut files: Vec<PathBuf> =
        std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && lib::is_media_path(p)).collect();
    files.sort();
    files.truncate(n);
    let n = files.len();
    let start = n.saturating_sub(pile_len) / 2;
    let pile = start..(start + pile_len).min(n);
    let root = std::env::temp_dir().join(format!("sl-queue-bench-{}", std::process::id()));
    println!(
        "{n} frames from {dir}; stack = frames {}..{} opened {open_at} s in; {workers} workers (+ the pass runs at lowest priority)",
        pile.start, pile.end
    );

    let mut runs = Vec::new();
    for (k, which) in ["today", "queue-reserved", "queue-shared", "today"].iter().enumerate() {
        let cache = root.join(format!("cache{k}"));
        std::fs::create_dir_all(&cache).unwrap();
        let _cache = storylight_ingest::localdata::redirect_local_data(&cache); // cold, and never JW's
        runs.push(match *which {
            "today" => today(&files, &pile, workers),
            "queue-reserved" => queued("queue: stack promoted, 1 worker reserved", &files, &pile, workers, true, open_at),
            _ => queued("queue: stack promoted, all workers shared", &files, &pile, workers, false, open_at),
        });
    }
    println!("\n{:<46} {:>12} {:>14} {:>10}", "run", "stack done", "after opening", "whole pass");
    for r in &runs {
        println!("{:<46} {:>10.1} s {:>12.1} s {:>8.1} s", r.name, r.pile_done, (r.pile_done - open_at).max(0.0), r.total);
    }
    println!("\nqueue overhead: {:.0} ns per job (push + pop, 100000 jobs)", overhead(100_000));
    let _ = std::fs::remove_dir_all(&root);
}
