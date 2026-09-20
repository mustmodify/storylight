//! How long a user action waits for a cold stack while a chore pass runs on the
//! work queue (docs/design/per-photo-scheduling.md §3.6, #45 Phase B step 3):
//! ranking the stack inline on the caller's thread, as `rank_stack` and the MCP
//! tools do today, against sending its frames to the queue at the `Action` lane
//! and waiting for them (`push_and_wait`) before ranking.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example action_bench -- \
//!       <folder> [--n 60] [--stack 12] [--act-at 3] [--workers W] [--reps 3]
//!       [--load N] [--max-secs 300] [--only inline|parallel|queued]
//!
//! Reads the first `--n` media files of `<folder>` in name order (read-only).
//! A chore pass over all of them is queued at `Collection` and served by the
//! workers (lowest priority); `--act-at` seconds in, the action asks for
//! `--stack` frames from the middle. Each run has cold caches in a throwaway
//! folder (never the app's). `--load N` runs N busy threads at normal priority
//! beside the workers. The table gives the action's wait, median (min-max).
//! `--only` runs one way alone (and its warm-up), so an outside sampler can read
//! that process's peak memory.
//!
//! Results, 60 CR3s from the PRHS Prom folder, 5 workers, 3 runs, median (min-max)
//! seconds, 2026-09-13. Quiet machine: inline 4.8 (4.6-4.9); in the queue at Action
//! 3.5 (3.3-3.6). **The machine was busy (other sessions building) during the second
//! run, so its spreads are wide:** inline 16.4 (6.0-19.4), measured at once on the
//! action's own threads 4.0 (3.9-4.3), queue 4.1 (3.4-5.6); with 4 busy threads
//! inline 25.0 (19.4-26.4), own threads 4.5 (4.2-6.2), queue 13.2 (9.2-15.4). The
//! win over inline is the parallelism, not the queue (its workers are lowest
//! priority and starve under load), hence `lib::measure_many`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use storylight_library as lib;
use storylight_library::work::{Job, Lane, Want, WorkQueue, Workers};

/// One run: the chore pass starts, the action comes `act_at` seconds later; returns the
/// action's wait in seconds (from asking to the ranks in hand).
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// `rank_stack` on the caller's thread: frames one after another.
    Inline,
    /// The caller measures the frames itself, on `workers` threads of its own at
    /// normal priority, then ranks.
    InlineParallel,
    /// The frames go to the queue at `Action`; the caller waits, then ranks.
    Queued,
}

fn run(files: &[PathBuf], stack: &std::ops::Range<usize>, workers: usize, act_at: f64, way: Way) -> f64 {
    let q = WorkQueue::new();
    let done: Arc<(Mutex<HashSet<String>>, Condvar)> = Arc::new((Mutex::new(HashSet::new()), Condvar::new()));
    let w = {
        let done = done.clone();
        Workers::start(&q, workers, move |j| {
            lib::measure_probe(std::path::Path::new(&j.photo));
            done.0.lock().unwrap().insert(j.photo);
            done.1.notify_all();
        })
    };
    let want = Want { sharp: true, stats: true, blown: true, ..Default::default() };
    for (i, p) in files.iter().enumerate() {
        q.push(Job { photo: p.to_string_lossy().into_owned(), collection: "bench".into(), want, lane: Lane::Collection, order: i as u64 });
    }
    std::thread::sleep(Duration::from_secs_f64(act_at));
    let stack: Vec<(String, Option<i64>)> = stack.clone().map(|i| (files[i].to_string_lossy().into_owned(), None)).collect();
    let t = Instant::now();
    if way == Way::InlineParallel {
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|sc| {
            for _ in 0..workers {
                sc.spawn(|| loop {
                    let i = next.fetch_add(1, Relaxed);
                    let Some((p, _)) = stack.get(i) else { break };
                    lib::measure_probe(std::path::Path::new(p));
                });
            }
        });
    }
    if way == Way::Queued {
        for (p, _) in &stack {
            q.push(Job { photo: p.clone(), collection: "bench".into(), want, lane: Lane::Action, order: 0 });
        }
        let mut have = done.0.lock().unwrap();
        while !stack.iter().all(|(p, _)| have.contains(p)) {
            have = done.1.wait_timeout(have, Duration::from_millis(200)).unwrap().0;
        }
    }
    let ranked = lib::rank_stack(&stack); // inline: decodes what is missing, reads the rest
    assert_eq!(ranked.len(), stack.len());
    let wait = t.elapsed().as_secs_f64();
    q.close();
    w.stop();
    wait
}

fn spread(v: &mut [f64]) -> String {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    format!("{:>5.1} ({:.1}-{:.1})", v[v.len() / 2], v[0], v[v.len() - 1])
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: action_bench <folder> [--n 60] [--stack 12] [--act-at 3] [--workers W] [--reps 3] [--load N] [--max-secs 300]");
    let (mut n, mut stack_len, mut act_at, mut workers, mut reps, mut load, mut max_secs) =
        (60usize, 12usize, 3.0f64, lib::work::default_workers(), 3usize, 0usize, 300u64);
    let mut only: Option<String> = None;
    while let Some(a) = args.next() {
        let mut next = || args.next().unwrap_or_else(|| panic!("{a} needs a value"));
        match a.as_str() {
            "--n" => n = next().parse().unwrap(),
            "--stack" => stack_len = next().parse().unwrap(),
            "--act-at" => act_at = next().parse().unwrap(),
            "--workers" => workers = next().parse().unwrap(),
            "--reps" => reps = next().parse().unwrap(),
            "--load" => load = next().parse().unwrap(),
            "--max-secs" => max_secs = next().parse().unwrap(),
            "--only" => only = Some(next()),
            _ => panic!("unknown argument {a}"),
        }
    }
    // A bound on the whole run: busy threads at normal priority can starve the
    // lowest-priority workers, and this holds the machine while it does.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(max_secs));
        eprintln!("action_bench: aborted, still running after --max-secs {max_secs}");
        std::process::exit(2);
    });
    let mut files: Vec<PathBuf> =
        std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && lib::is_media_path(p)).collect();
    files.sort();
    files.truncate(n);
    let n = files.len();
    let start = n.saturating_sub(stack_len) / 2;
    let stack = start..(start + stack_len).min(n);
    println!(
        "{n} frames from {dir}; the action asks for frames {}..{} {act_at} s into the chore pass; {workers} workers at lowest priority",
        stack.start, stack.end
    );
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
        println!("with {load} normal-priority busy threads running beside the workers");
    }
    let root = std::env::temp_dir().join(format!("sl-action-bench-{}", std::process::id()));
    let mut k = 0;
    let mut one = |way: Way| {
        k += 1;
        let cache = root.join(format!("cache{k}"));
        std::fs::create_dir_all(&cache).unwrap();
        let _cache = storylight_ingest::localdata::redirect_local_data(&cache); // cold, and never JW's
        run(&files, &stack, workers, act_at, way)
    };
    let way_of = |name: &str| match name {
        "inline" => Way::Inline,
        "parallel" => Way::InlineParallel,
        "queued" => Way::Queued,
        other => panic!("--only inline, parallel or queued, not {other}"),
    };
    let wanted = |name: &str| only.as_deref().map_or(true, |o| o == name);
    let _ = one(only.as_deref().map_or(Way::Inline, way_of)); // warms the OS file cache
    let (mut inline, mut parallel, mut queued) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..reps {
        if wanted("inline") {
            inline.push(one(Way::Inline));
        }
        if wanted("parallel") {
            parallel.push(one(Way::InlineParallel));
        }
        if wanted("queued") {
            queued.push(one(Way::Queued));
        }
    }
    stop.store(true, Relaxed);
    for s in spinners {
        let _ = s.join();
    }
    println!("\n{reps} runs each, the action's wait for a cold stack, median (min-max), seconds");
    for (label, v) in [
        ("inline on the caller's thread (today)", &mut inline),
        ("inline, the frames measured on own threads at once", &mut parallel),
        ("frames sent to the queue at Action, then ranked", &mut queued),
    ] {
        if !v.is_empty() {
            println!("{label:<52} {:>22}", spread(v));
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}
