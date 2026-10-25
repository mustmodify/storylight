//! What starting the analysis as the photos land does to an import (#226, #559 I2): the copy time, and the
//! time until every new photo is measured ("ranked"), when the analysis
//!
//!   - `after`: is queued once the copy has ended (today's order), or
//!   - `overlap`: is queued per file as each one lands, at the Background lane.
//!
//!   cargo run --release -p storylight-library --example landing_overlap_probe -- <source folder> [--n 300] [--rounds 2] [--modes after,overlap,1,2] [--cold] [--skip 0] [--copy-threads 3]
//!
//! `--cold` (#664, 2026-10-25): no warm-up read of the source, and every run copies its OWN slice of `--n` files (run k takes
//! files k*n .. (k+1)*n of the sorted list), so no run reads a file an earlier run touched; the card's read speed is then
//! part of every run, as in a real import. `--copy-threads T` copies up to T files at once, in order, as the importer does
//! since #288 (default 1, one at a time, as before). `--skip K` starts the cold slices at file K, for a second invocation
//! that must not touch what the first one read.
//!
//! Reads the first `--n` media files of the source (read-only; it may be JW's library) and copies them one at a
//! time into a folder of its own under the temp folder, which it removes after each run. Each run has cold
//! analysis caches in a throwaway folder (never the app's). Rounds alternate `after`, `overlap`, so the source's
//! warmth in the OS cache favours neither.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Instant;

use storylight_library as lib;
use storylight_library::work::{Job, Lane, Want, WorkQueue, Workers};

/// `cap`: None = the analysis waits for the copy to end; Some(0) = every landed file is queued at once;
/// Some(k) = at most k analysis jobs are outstanding while the copy goes on, the rest wait until it ends.
fn run(files: &[PathBuf], dest: &std::path::Path, cap: Option<usize>, cache: &std::path::Path, copy_threads: usize) -> (f64, f64) {
    std::fs::create_dir_all(cache).unwrap();
    std::env::set_var("LOCALAPPDATA", cache);
    std::fs::create_dir_all(dest).unwrap();
    let queue = WorkQueue::new();
    let done = Arc::new(AtomicUsize::new(0));
    let workers = {
        let done = done.clone();
        Workers::start(&queue, lib::work::default_workers(), move |job: Job| {
            let _ = lib::measure_frame(std::path::Path::new(&job.photo));
            done.fetch_add(1, SeqCst);
        })
    };
    let job = |p: &std::path::Path, order: u64| Job {
        photo: p.to_string_lossy().into_owned(),
        collection: dest.to_string_lossy().into_owned(),
        want: Want { sharp: true, stats: true, blown: true, subjects: true, ..Default::default() },
        lane: Lane::Background,
        order,
    };
    let t0 = Instant::now();
    let landed = std::sync::Mutex::new(Vec::<PathBuf>::new());
    let copying = std::sync::atomic::AtomicBool::new(true);
    let pushed = AtomicUsize::new(0);
    let feed = |all: bool| {
        loop {
            let next = pushed.load(SeqCst);
            let p = landed.lock().unwrap().get(next).cloned();
            let Some(p) = p else { break };
            let room = match cap {
                None => false,
                Some(0) => true,
                Some(k) => all || next < done.load(SeqCst) + k,
            };
            if !room && !all {
                break;
            }
            queue.push(job(&p, next as u64));
            pushed.fetch_add(1, SeqCst);
        }
    };
    let mut copy_ms = 0.0;
    std::thread::scope(|s| {
        let feeder = s.spawn(|| {
            while copying.load(SeqCst) {
                feed(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        });
        // Up to `copy_threads` files at once, each started in order; a file lands when its copy ends.
        let next_file = AtomicUsize::new(0);
        std::thread::scope(|c| {
            for _ in 0..copy_threads.max(1) {
                c.spawn(|| loop {
                    let i = next_file.fetch_add(1, SeqCst);
                    let Some(f) = files.get(i) else { break };
                    let to = dest.join(f.file_name().unwrap());
                    std::fs::copy(f, &to).unwrap();
                    landed.lock().unwrap().push(to);
                });
            }
        });
        copy_ms = t0.elapsed().as_secs_f64() * 1000.0;
        copying.store(false, SeqCst);
        feeder.join().unwrap();
    });
    feed(true);
    while done.load(SeqCst) < files.len() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let ranked_ms = t0.elapsed().as_secs_f64() * 1000.0;
    workers.stop();
    // Only the folder this probe made.
    assert!(dest.starts_with(std::env::temp_dir()) && dest.to_string_lossy().contains("sl-landing-probe"));
    let _ = std::fs::remove_dir_all(dest);
    (copy_ms, ranked_ms)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let source = args.next().expect("usage: landing_overlap_probe <source folder> [--n 300] [--rounds 2] [--modes after,overlap,1,2]");
    let (mut n, mut rounds) = (300usize, 2usize);
    let (mut cold, mut copy_threads, mut skip) = (false, 1usize, 0usize);
    let mut modes: Vec<Option<usize>> = vec![None, Some(0)];
    while let Some(a) = args.next() {
        match a.as_str() {
            "--n" => n = args.next().unwrap().parse().unwrap(),
            "--rounds" => rounds = args.next().unwrap().parse().unwrap(),
            "--cold" => cold = true,
            "--skip" => skip = args.next().unwrap().parse().unwrap(),
            "--copy-threads" => copy_threads = args.next().unwrap().parse().unwrap(),
            // e.g. --modes after,overlap,1,2 (a number is the cap; overlap is uncapped)
            "--modes" => {
                modes = args
                    .next()
                    .unwrap()
                    .split(',')
                    .map(|m| match m {
                        "after" => None,
                        "overlap" => Some(0),
                        k => Some(k.parse().unwrap()),
                    })
                    .collect()
            }
            _ => panic!("unknown argument {a}"),
        }
    }
    let mut files: Vec<PathBuf> =
        std::fs::read_dir(&source).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && lib::is_media_path(p)).collect();
    files.sort();
    let all_files = files.clone();
    files.truncate(n);
    let bytes: u64 = files.iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
    println!("{} files, {:.1} GB, {} workers", files.len(), bytes as f64 / 1e9, lib::work::default_workers());
    // Read the source once so every run copies from the OS cache: the runs differ in what the analysis does, not in how cold the card was.
    if !cold {
        for f in &files {
            let _ = std::fs::read(f);
        }
    } else {
        assert!(all_files.len() >= skip + n * rounds * modes.len(), "--cold needs {} files, the source has {}", n * rounds * modes.len(), all_files.len());
    }
    let mut results: std::collections::BTreeMap<String, Vec<(f64, f64)>> = Default::default();
    let root = std::env::temp_dir().join(format!("sl-landing-probe-{}", std::process::id()));
    let mut k = 0;
    for round in 0..rounds {
        for cap in modes.iter().copied() {
            k += 1;
            // Cold: this run's own slice, so nothing it reads was read before.
            let slice: &[PathBuf] = if cold { &all_files[skip + (k - 1) * n..skip + k * n] } else { &files };
            let (copy, ranked) = run(slice, &root.join(format!("dest{k}")), cap, &root.join(format!("cache{k}")), copy_threads);
            let label = match cap {
                None => "after".to_string(),
                Some(0) => "overlap".to_string(),
                Some(k) => format!("cap{k}"),
            };
            results.entry(label.clone()).or_default().push((copy, ranked));
            println!(
                "round {} {:>7}: copy {:>7.0} ms   ranked {:>7.0} ms   (copy finished, then {:>6.0} ms more)",
                round + 1,
                label,
                copy,
                ranked,
                ranked - copy
            );
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    println!("
min / median over {rounds} rounds (ms):");
    for (label, v) in &results {
        let med = |f: fn(&(f64, f64)) -> f64| {
            let mut x: Vec<f64> = v.iter().map(f).collect();
            x.sort_by(|a, b| a.partial_cmp(b).unwrap());
            (x[0], x[x.len() / 2])
        };
        let (c, r) = (med(|p| p.0), med(|p| p.1));
        println!("{label:>8}: copy {:>6.0} / {:>6.0}   ranked {:>6.0} / {:>6.0}", c.0, c.1, r.0, r.1);
    }
}
