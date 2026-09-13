//! What the first open of a collection feels like (audit HIGHs #221, #224, #225):
//! how long until the first fingerprints arrive, and in what order, when
//!
//!   1. the collection scans alone;
//!   2. the camera-info (EXIF) pass starts at the same moment, as `enterCollection`
//!      does (`library_exif` is fired first);
//!   3. another collection is already being scanned (the one the user just left).
//!
//!   cargo run -p storylight-library --example first_open_probe -- <folder B> <folder A>
//!
//! B is the collection opened; A is the big one left behind (a few hundred raws).
//! Each phase uses a fresh fingerprint cache (LOCALAPPDATA redirected), so every
//! frame is decoded. The operating system's file cache is NOT reset between phases:
//! B's files are warmer in phases 2 and 3 than in phase 1, which favours those
//! phases, so a slowdown that still shows is real.
//!
//! "Order" is where in B's file-name order (camera files: capture order) the first
//! 10 and first 50 fingerprinted frames are: if the pool works through the list
//! from the top, they are the first 10 and the first 50.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use storylight_library as lib;

#[derive(Default, Debug)]
struct Timeline {
    first_ms: f64,
    ten_ms: f64,
    fifty_ms: f64,
    total_ms: f64,
    frames: usize,
    /// Positions in B's file-name order of the frames done when the 10th / 50th finished.
    at10: Vec<usize>,
    at50: Vec<usize>,
}

fn media_names(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            [".cr3", ".cr2", ".dng", ".nef", ".arw", ".raf", ".jpg", ".jpeg", ".heic", ".png", ".tif", ".tiff"].iter().any(|e| l.ends_with(e))
        })
        .collect();
    v.sort_by_key(|n| n.to_ascii_lowercase());
    v
}

/// Scan `dir` on a thread and watch its progress every 2 ms.
fn watch(dir: &str, order: &[String]) -> Timeline {
    let params = lib::GroupingParams::default();
    let counter = AtomicUsize::new(0);
    let buf = lib::ScanBuffer::default();
    let skip = HashSet::new();
    let pause = AtomicBool::new(false);
    let t0 = Instant::now();
    let mut tl = Timeline::default();
    let positions = |buf: &lib::ScanBuffer| -> Vec<usize> {
        let mut at: Vec<usize> = buf
            .cluster(dir, &params)
            .iter()
            .flat_map(|g| g.frames.iter())
            .filter_map(|f| order.iter().position(|n| n.eq_ignore_ascii_case(&f.filename)))
            .collect();
        at.sort();
        at
    };
    std::thread::scope(|s| {
        let h = s.spawn(|| lib::scan_collection_into(dir, params, &counter, &buf, &skip, &pause));
        loop {
            let n = counter.load(Relaxed);
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            if n >= 1 && tl.first_ms == 0.0 {
                tl.first_ms = ms;
            }
            if n >= 10 && tl.ten_ms == 0.0 {
                tl.ten_ms = ms;
                tl.at10 = positions(&buf);
            }
            if n >= 50 && tl.fifty_ms == 0.0 {
                tl.fifty_ms = ms;
                tl.at50 = positions(&buf);
            }
            if h.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        tl.total_ms = t0.elapsed().as_secs_f64() * 1000.0;
        tl.frames = h.join().ok().and_then(|r| r.ok()).map(|g| g.iter().map(|x| x.frames.len()).sum()).unwrap_or(0);
    });
    tl
}

fn fresh_cache(root: &Path, n: u32) {
    let c = root.join(format!("cache{n}"));
    std::fs::create_dir_all(&c).unwrap();
    std::env::set_var("LOCALAPPDATA", &c);
}

fn report(what: &str, tl: &Timeline) {
    let spread = |v: &[usize], k: usize| {
        let inside = v.iter().filter(|&&i| i < k).count();
        format!("{inside} of {} from the first {k} files, positions {}..{}", v.len(), v.first().unwrap_or(&0), v.last().unwrap_or(&0))
    };
    println!(
        "{what:<34} first {:>7.0} ms   10th {:>7.0} ms   50th {:>7.0} ms   all {:>7.0} ms ({} frames)\n{:<34} order at the 10th: {}\n{:<34} order at the 50th: {}",
        tl.first_ms,
        tl.ten_ms,
        tl.fifty_ms,
        tl.total_ms,
        tl.frames,
        "",
        spread(&tl.at10, 10),
        "",
        spread(&tl.at50, 50)
    );
}

fn main() {
    let mut args = std::env::args().skip(1);
    let b = args.next().expect("usage: first_open_probe <folder B> <folder A>");
    let a = args.next().expect("usage: first_open_probe <folder B> <folder A>");
    let root = std::env::temp_dir().join(format!("sl-first-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let order = media_names(&b);
    println!("B = {b} ({} media files); A = {a} ({} media files)\n", order.len(), media_names(&a).len());

    fresh_cache(&root, 1);
    let alone = watch(&b, &order);
    report("1. B alone", &alone);

    fresh_cache(&root, 2);
    let exif_secs = std::thread::scope(|s| {
        let h = s.spawn(|| {
            let t = Instant::now();
            let n = lib::read_exif_under(&b, &HashSet::new()).len();
            (t.elapsed().as_secs_f64(), n)
        });
        let tl = watch(&b, &order);
        report("2. B with its EXIF pass started", &tl);
        h.join().unwrap()
    });
    println!("   (the EXIF pass alone-ish: {} frames in {:.2} s while the scan ran)\n", exif_secs.1, exif_secs.0);

    fresh_cache(&root, 3);
    let left_behind = PathBuf::from(&a);
    let a_progress = std::sync::Arc::new(AtomicUsize::new(0));
    {
        let a_progress = a_progress.clone();
        let dir = left_behind.to_string_lossy().into_owned();
        std::thread::spawn(move || {
            let buf = lib::ScanBuffer::default();
            let pause = AtomicBool::new(false);
            let _ = lib::scan_collection_into(&dir, lib::GroupingParams::default(), &a_progress, &buf, &HashSet::new(), &pause);
        });
    }
    std::thread::sleep(Duration::from_millis(1500));
    let a_before = a_progress.load(Relaxed);
    let tl = watch(&b, &order);
    println!("   A had fingerprinted {a_before} frames when B was opened, {} when B finished.", a_progress.load(Relaxed));
    report("3. B opened while A scans", &tl);
    let _ = std::fs::remove_dir_all(&root);
    std::process::exit(0);
}
