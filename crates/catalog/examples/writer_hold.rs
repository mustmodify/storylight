//! How long a background batch holds the catalog's one writer, and what a small
//! write (a flag press) waits behind it (#45 B5, docs/design/per-photo-scheduling.md
//! 3.5): the image-stats pass stores its rows once at the end of a pass, one
//! transaction for the whole collection; the plan batches them (200 rows or 500 ms).
//!
//!   cargo run -p storylight-catalog --release --example writer_hold -- [rows] [batch] [spacing_ms]
//!
//! Stats rows here are 450-byte JSON, the size the pass really stores. Printed:
//! the time of one transaction of all rows and of one of `batch` rows, and the
//! longest and median wait of `set_flag` calls issued while the rows are stored,
//! all at once and in batches. A fresh throwaway catalog each time; JW's is never opened.
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Instant;

use storylight_catalog::{Actor, Catalog, SeqId, StatsRow};

fn rows(n: usize, round: usize) -> Vec<StatsRow> {
    let json = format!("{{\"v\":1,\"pad\":\"{}\"}}", "x".repeat(430));
    (0..n).map(|i| StatsRow { path: format!("c:/bench/shoot/IMG_{i:05}.cr3"), stats_json: format!("{json}{round}") }).collect()
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// Store `all` as `batch` rows a transaction (one transaction when `batch >= len`) on
/// another thread while this one presses flags as fast as it can; returns
/// (total ms, longest flag wait ms, median flag wait ms, presses).
fn run(cat: &Arc<Catalog>, all: &[StatsRow], batch: usize, spacing_ms: u64) -> (f64, f64, f64, usize) {
    let done = Arc::new(AtomicBool::new(false));
    let writer = {
        let (cat, done) = (cat.clone(), done.clone());
        let all = all.to_vec();
        std::thread::spawn(move || {
            let t = Instant::now();
            for chunk in all.chunks(batch.max(1)) {
                cat.set_stats_rows(chunk).unwrap();
                // A sink commits when its rows have gathered (200 rows or 500 ms),
                // so the writer is free in between; without a pause the same thread
                // takes the unfair lock again at once and a press waits for them all.
                if batch < all.len() {
                    std::thread::sleep(std::time::Duration::from_millis(spacing_ms));
                }
            }
            done.store(true, SeqCst);
            t.elapsed().as_secs_f64() * 1000.0
        })
    };
    let mut waits = Vec::new();
    let mut i = 0i8;
    while !done.load(SeqCst) {
        let t = Instant::now();
        cat.set_flag(&storylight_ingest::location::File::parse("c:/bench/shoot/IMG_00001.cr3").unwrap(), i % 2, Actor::User, SeqId::next()).unwrap();
        waits.push(t.elapsed().as_secs_f64() * 1000.0);
        i = i.wrapping_add(1);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let total = writer.join().unwrap();
    let longest = waits.iter().cloned().fold(0.0, f64::max);
    let n = waits.len();
    (total, longest, median(&mut waits), n)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let n: usize = args.next().map(|a| a.parse().unwrap()).unwrap_or(1800);
    let batch: usize = args.next().map(|a| a.parse().unwrap()).unwrap_or(200);
    let spacing: u64 = args.next().map(|a| a.parse().unwrap()).unwrap_or(5);
    let dir = std::env::temp_dir().join(format!("sl-writer-hold-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cat = Arc::new(Catalog::open_at(&dir.join("t.slcat"), None).unwrap().0);
    cat.set_stats_rows(&rows(n, 0)).unwrap(); // the photos exist, as in a library already opened
    println!("{n} stats rows of 450 bytes; flag presses issued meanwhile (every 2 ms)\n");
    println!("{:<34} {:>10} {:>16} {:>16} {:>8}", "stored as", "total ms", "longest flag ms", "median flag ms", "presses");
    for round in 1..=3 {
        for b in [n, batch] {
            let (total, longest, med, presses) = run(&cat, &rows(n, round), b, spacing);
            let label = if b >= n { format!("one transaction of {n}") } else { format!("transactions of {b}") };
            println!("{label:<34} {total:>10.1} {longest:>16.1} {med:>16.2} {presses:>8}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
