//! When the user leaves a collection whose grouping scan is running and opens
//! another, how soon do the new collection's first stacks appear? Today (two
//! `scan_collection_into` calls sharing the index pool) against the work queue
//! (a job per frame, the left collection demoted to Background by attention):
//! docs/design/per-photo-scheduling.md Phase C, #45.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example scan_bench -- \
//!       <folder A> <folder B> [--a 300] [--b 60] [--b-at 3] [--first 12]
//!       [--workers W] [--reps 2] [--max-secs 400] [--exif]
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

//! #692, 2026-10-04 (`--exif`; A = Asheville Oak Chorus March 2026, 694 frames, B = Craggy Sunset June 23, 2026, 81
//! frames, B opened 0.3 s in, 5 workers, 3 runs): B's first 12 frames, seconds from B's start, median (min-max): A's
//! EXIF pass left running 0.6 (0.6-1.6); stopped when B opens 0.6 (0.6-0.7). With a warm OS file cache a header read is
//! fast, so the pass is not in B's way; the stop shows only in the worst run (1.6 s down to 0.7 s). JW's 16-42 s were
//! cold-disk header reads (a seek each), which this machine's cache hides after the first rep: the measurement
//! confirms the stop costs nothing, not the size of the win on a cold disk.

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
    /// Canonical keys of every media file NOT in the first `n`: the EXIF pass's skip list.
    skip_keys: HashSet<String>,
}

fn folder(dir: &str, n: usize) -> Folder {
    let mut all: Vec<PathBuf> =
        std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && lib::is_media_path(p)).collect();
    all.sort();
    let skip_keys = all.iter().skip(n).map(|p| storylight_ingest::pathkey::key_from_path(p)).collect();
    let skip = all.iter().skip(n).filter_map(|p| p.file_name().map(|f| f.to_string_lossy().to_ascii_lowercase())).collect();
    all.truncate(n);
    Folder { dir: dir.to_string(), files: all, skip, skip_keys }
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
            let progress = AtomicUsize::new(0);
            lib::scan_collection_into(&dir, lib::GroupingParams::default(), &progress, &buf, &skip).unwrap();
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

/// #692: A's camera-info (EXIF) pass is running when B is opened, and B's scan wants its first frames. With `stop_on` the
/// pass is stopped when B opens (what the app does now); without, it runs on and shares the index pool with B's scan.
/// Returns seconds from B's start to its `first` frames. Note: the OS file cache is warm after the first rep, so this
/// understates a cold disk, where each header read is a seek (JW's log: 16-42 s a pass).
fn with_exif(a: &Folder, b: &Folder, b_at: f64, first: usize, stop_on: bool) -> f64 {
    let stop = Arc::new(AtomicBool::new(false));
    let exif = {
        let (dir, skip, stop) = (a.dir.clone(), a.skip_keys.clone(), stop.clone());
        std::thread::spawn(move || lib::read_exif_under_stoppable(&dir, &skip, &|_| {}, &|_| {}, &|| stop.load(Relaxed)))
    };
    std::thread::sleep(Duration::from_secs_f64(b_at));
    let b_start = Instant::now();
    if stop_on {
        stop.store(true, Relaxed);
    }
    let buf_b = Arc::new(lib::ScanBuffer::default());
    let jb = {
        let (dir, skip, buf) = (b.dir.clone(), b.skip.clone(), buf_b.clone());
        std::thread::spawn(move || {
            let progress = AtomicUsize::new(0);
            lib::scan_collection_into(&dir, lib::GroupingParams::default(), &progress, &buf, &skip).unwrap();
        })
    };
    until(|| buf_b.len() >= first);
    let b_first = b_start.elapsed().as_secs_f64();
    jb.join().unwrap();
    stop.store(true, Relaxed);
    exif.join().unwrap();
    b_first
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
    let mut exif = false;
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
            "--exif" => exif = true,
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
    let mut kx = 0;
    if exif {
        // A's EXIF pass runs from the start; B opens `b_at` s in (use a small --b-at for a pass that is still reading).
        let (mut on, mut off) = (Vec::new(), Vec::new());
        for _ in 0..reps {
            for stop_on in [false, true] {
                kx += 1;
                let cache = root.join(format!("cachex{kx}"));
                std::fs::create_dir_all(&cache).unwrap();
                let _cache = storylight_ingest::localdata::redirect_local_data(&cache);
                let r = with_exif(&a, &b, b_at, first, stop_on);
                if stop_on { on.push(r) } else { off.push(r) }
            }
        }
        println!("
B's first {first} frames, seconds from B's start, while A's EXIF pass runs; median (min-max)");
        println!("{:<34} {:>20}", "pass left running (before)", spread(&mut off));
        println!("{:<34} {:>20}", "pass stopped when B opens (now)", spread(&mut on));
        let _ = std::fs::remove_dir_all(&root);
        return;
    }
    let (mut t, mut q) = (Vec::new(), Vec::new());
    for _ in 0..reps {
        t.push(one(false));
        q.push(one(true));
    }
    println!("\n{reps} runs each, seconds from B's start (A's: from the start), median (min-max)");
    println!("{:<34} {:>20} {:>20} {:>20}", "", "B first stacks", "B done", "A done");
    for (label, v) in [("today: shared index pool", &t), ("queue: B first, A at Background", &q)] {
        let col = |f: fn(&Run) -> f64| spread(&mut v.iter().map(f).collect::<Vec<_>>());
        println!("{label:<34} {:>20} {:>20} {:>20}", col(|r| r.b_first), col(|r| r.b_done), col(|r| r.a_done));
    }
    let _ = std::fs::remove_dir_all(&root);
}
