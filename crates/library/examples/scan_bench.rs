//! When the user leaves a collection whose grouping scan is running and opens
//! another, how soon do the new collection's first piles appear? Today (two
//! `scan_collection_into` calls sharing the index pool) against the work queue
//! (a job per frame, the left collection demoted to Background by attention):
//! docs/design/per-photo-scheduling.md Phase C, #45.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example scan_bench -- \
//!       <folder A> <folder B> [--a 300] [--b 60] [--b-at 3] [--first 12]
//!       [--workers W] [--reps 2] [--max-secs 400]
//!
//! Reads the first `--a` / `--b` media files of each folder in name order
//! (read-only; the folders may be JW's library). Each run has cold caches in a
//! throwaway folder (never the app's). Scan A starts; `--b-at` seconds in, scan B
//! starts. Reported, median (min-max) seconds: from B's start until `--first` of
//! its frames are fingerprinted (what a first partial clustering has), until B is
//! done, and until A is done.

//!
//! Results, 2026-09-13 (PRHS Prom 2026 as A, Juniper Picnic 91, 2026 as B, 5 workers,
//! seconds from B's start, median (min-max)). A = 300 frames, B = 60 opened at 3 s
//! (2 runs): today B's first 12 frames 0.4 (0.4-0.4), B done 1.6, A done 2.6; queue
//! 0.1, 1.4, 2.3: no contest, a cold fingerprint is ~9-14 ms a frame so A is nearly
//! done before B opens (the plan's "30-130 s" first-open figure no longer holds).
//! A = 557 frames (7.7 s cold), B = 80 opened at 1 s (3 runs): today B's first 12
//! frames 4.6 (4.3-5.2), B done 6.7 (6.3-6.9), A done 7.7 (7.3-7.9); queue 0.1
//! (0.1-0.1), 2.0 (1.9-2.0), 7.5 (7.2-7.6): B waits behind A's remaining jobs today,
//! and A finishes no later on the queue.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use storylight_library as lib;
use storylight_library::work::{Job, Lane, Want, WorkQueue, Workers};

struct Folder {
    dir: String,
    files: Vec<PathBuf>,
    /// Lowercased names of every media file NOT in the first `n`: the scan's skip list.
    skip: HashSet<String>,
}

fn folder(dir: &str, n: usize) -> Folder {
    let mut all: Vec<PathBuf> =
        std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && lib::is_media_path(p)).collect();
    all.sort();
    let skip = all.iter().skip(n).filter_map(|p| p.file_name().map(|f| f.to_string_lossy().to_ascii_lowercase())).collect();
    all.truncate(n);
    Folder { dir: dir.to_string(), files: all, skip }
}

struct Run {
    b_first: f64,
    b_done: f64,
    a_done: f64,
}

/// Wait until `f` holds, polling; the bench's own bound ends the process if it never does.
fn until(f: impl Fn() -> bool) {
    while !f() {
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn today(a: &Folder, b: &Folder, b_at: f64, first: usize) -> Run {
    let t0 = Instant::now();
    let (buf_a, buf_b) = (Arc::new(lib::ScanBuffer::default()), Arc::new(lib::ScanBuffer::default()));
    let (a_done, b_done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (ta, tb) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let spawn = |dir: String, skip: HashSet<String>, buf: Arc<lib::ScanBuffer>, done: Arc<AtomicBool>, at: Arc<AtomicUsize>| {
        std::thread::spawn(move || {
            let pause = AtomicBool::new(false);
            let progress = AtomicUsize::new(0);
            lib::scan_collection_into(&dir, lib::GroupingParams::default(), &progress, &buf, &skip, &pause).unwrap();
            at.store(Instant::now().duration_since(t0).as_millis() as usize, Relaxed);
            done.store(true, Relaxed);
        })
    };
    let ja = spawn(a.dir.clone(), a.skip.clone(), buf_a, a_done.clone(), ta.clone());
    std::thread::sleep(Duration::from_secs_f64(b_at));
    let b_start = Instant::now();
    let jb = spawn(b.dir.clone(), b.skip.clone(), buf_b.clone(), b_done.clone(), tb.clone());
    until(|| buf_b.len() >= first);
    let b_first = b_start.elapsed().as_secs_f64();
    jb.join().unwrap();
    ja.join().unwrap();
    Run { b_first, b_done: tb.load(Relaxed) as f64 / 1000.0 - b_at, a_done: ta.load(Relaxed) as f64 / 1000.0 }
}

fn queued(a: &Folder, b: &Folder, b_at: f64, first: usize, workers: usize) -> Run {
    let q = WorkQueue::new();
    let (done_a, done_b) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let t0 = Instant::now();
    let (ta, tb) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let w = {
        let (da, db, ta, tb) = (done_a.clone(), done_b.clone(), ta.clone(), tb.clone());
        let (na, nb) = (a.files.len(), b.files.len());
        Workers::start(&q, workers, move |j| {
            lib::fingerprint_frame(std::path::Path::new(&j.photo));
            let (d, t, n) = if j.collection == "a" { (&da, &ta, na) } else { (&db, &tb, nb) };
            if d.fetch_add(1, Relaxed) + 1 == n {
                t.store(Instant::now().duration_since(t0).as_millis() as usize, Relaxed);
            }
        })
    };
    let want = Want { signature: true, ..Default::default() };
    for (i, p) in a.files.iter().enumerate() {
        q.push(Job { photo: p.to_string_lossy().into_owned(), collection: "a".into(), want, lane: Lane::Collection, order: i as u64 });
    }
    std::thread::sleep(Duration::from_secs_f64(b_at));
    let b_start = Instant::now();
    // The user opens B: attention names it, so A's remaining jobs fall to Background.
    for (i, p) in b.files.iter().enumerate() {
        q.push(Job { photo: p.to_string_lossy().into_owned(), collection: "b".into(), want, lane: Lane::Collection, order: i as u64 });
    }
    q.reprioritise(|j| if j.collection == "b" { (Lane::Collection, j.order) } else { (Lane::Background, j.order) });
    until(|| done_b.load(Relaxed) >= first);
    let b_first = b_start.elapsed().as_secs_f64();
    until(|| done_a.load(Relaxed) == a.files.len() && done_b.load(Relaxed) == b.files.len());
    w.stop();
    Run { b_first, b_done: tb.load(Relaxed) as f64 / 1000.0 - b_at, a_done: ta.load(Relaxed) as f64 / 1000.0 }
}

fn spread(v: &mut [f64]) -> String {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    format!("{:>6.1} ({:.1}-{:.1})", v[v.len() / 2], v[0], v[v.len() - 1])
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (da, db) = (args.next().expect("usage: scan_bench <folder A> <folder B> [options]"), args.next().expect("folder B"));
    let (mut na, mut nb, mut b_at, mut first, mut workers, mut reps, mut max_secs) = (300usize, 60usize, 3.0f64, 12usize, lib::work::default_workers(), 2usize, 400u64);
    while let Some(a) = args.next() {
        let mut next = || args.next().unwrap_or_else(|| panic!("{a} needs a value"));
        match a.as_str() {
            "--a" => na = next().parse().unwrap(),
            "--b" => nb = next().parse().unwrap(),
            "--b-at" => b_at = next().parse().unwrap(),
            "--first" => first = next().parse().unwrap(),
            "--workers" => workers = next().parse().unwrap(),
            "--reps" => reps = next().parse().unwrap(),
            "--max-secs" => max_secs = next().parse().unwrap(),
            _ => panic!("unknown argument {a}"),
        }
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(max_secs));
        eprintln!("scan_bench: aborted, still running after --max-secs {max_secs}");
        std::process::exit(2);
    });
    let (a, b) = (folder(&da, na), folder(&db, nb));
    println!("A: {} frames of {da}\nB: {} frames of {db}, opened {b_at} s into A; first partial = {first} frames; {workers} workers", a.files.len(), b.files.len());
    let root = std::env::temp_dir().join(format!("sl-scan-bench-{}", std::process::id()));
    let mut k = 0;
    let mut one = |queue: bool| {
        k += 1;
        let cache = root.join(format!("cache{k}"));
        std::fs::create_dir_all(&cache).unwrap();
        let _cache = storylight_ingest::localdata::redirect_local_data(&cache); // cold, and never JW's
        if queue { queued(&a, &b, b_at, first, workers) } else { today(&a, &b, b_at, first) }
    };
    let (mut t, mut q) = (Vec::new(), Vec::new());
    for _ in 0..reps {
        t.push(one(false));
        q.push(one(true));
    }
    println!("\n{reps} runs each, seconds from B's start (A's: from the start), median (min-max)");
    println!("{:<34} {:>20} {:>20} {:>20}", "", "B first piles", "B done", "A done");
    for (label, v) in [("today: shared index pool", &t), ("queue: B first, A at Background", &q)] {
        let col = |f: fn(&Run) -> f64| spread(&mut v.iter().map(f).collect::<Vec<_>>());
        println!("{label:<34} {:>20} {:>20} {:>20}", col(|r| r.b_first), col(|r| r.b_done), col(|r| r.a_done));
    }
    let _ = std::fs::remove_dir_all(&root);
}
