//! #595: what does SQLite's WAL auto-checkpoint cost a flag press during a big first open,
//! and does a background PASSIVE checkpoint on a connection of its own take it away without
//! letting the WAL grow without bound?
//!
//!   cargo run -p storylight-catalog --release --example wal_probe -- [photos=4000]
//!
//! The "first open" is the writers of a first open in order (capture times, mtimes, EXIF,
//! stats, loose placement, draft piles; chunked as in #387) on one thread while this one
//! presses a flag every ~1 ms. Per setup: the longest and 95th-percentile press wait, the
//! presses over 20 ms, the largest the -wal file got, and (for a background checkpointer)
//! how many checkpoints ran, the longest one, and whether the last one finished the log.
//! A fresh throwaway catalog each time; JW's is never opened.
//! Measured 2026-09-13 (4000 photos, 5 rounds, the quiet ones; the machine's other builds made
//! later rounds noisy for every setup): longest press / presses over 20 ms / max -wal:
//!   default 1000 pages        27-45 ms / 5-10 / 4.3 MB
//!   every 200 or 50 pages     31-48 ms / 2-44 / 0.6-1 MB (more stalls, each smaller)
//!   off                       14-18 ms / 0 / 64 MB
//!   off + background PASSIVE at 250 pages (own connection, polled every 100 ms)
//!                             14-19 ms / 0 / 64 MB, 19-20 checkpoints of at most 17-20 ms each
//!   auto 16000 + that         14-23 ms / 0-1 / 64 MB (the in-commit checkpoint is only a safety net)
//!   auto 4000 + that          20-69 ms (the safety net fires inside presses)
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

use storylight_catalog::{Actor, Catalog, ExifRow, LoadedImage, NewDraftPile, SeqId, StatsRow};

const DIR: &str = "c:/bench/shoot";

fn path(i: usize) -> String {
    format!("{DIR}/IMG_{i:05}.cr3")
}

fn name(i: usize) -> String {
    format!("IMG_{i:05}.cr3")
}

fn wal_bytes(db: &Path) -> u64 {
    let mut s = db.as_os_str().to_owned();
    s.push("-wal");
    std::fs::metadata(PathBuf::from(s)).map(|m| m.len()).unwrap_or(0)
}

/// The writers of a first open on a thread, presses on this one. Returns
/// (open ms, longest press, p95 press, presses over 20 ms, presses).
fn first_open(cat: &Arc<Catalog>, n: usize) -> (f64, f64, f64, usize, usize) {
    let done = Arc::new(AtomicBool::new(false));
    let h = {
        let (cat, done) = (cat.clone(), done.clone());
        std::thread::spawn(move || {
            let t = Instant::now();
            let json = format!("{{\"v\":1,\"pad\":\"{}\"}}", "x".repeat(430));
            let ejson = format!("{{\"model\":\"Canon EOS R5\",\"pad\":\"{}\"}}", "e".repeat(1500));
            let imgs: Vec<LoadedImage> = (0..n).map(|i| LoadedImage { path: path(i), captured_at: Some(1_700_000_000 + i as i64) }).collect();
            cat.load_images(&imgs).unwrap();
            let mt: Vec<(String, i64)> = (0..n).map(|i| (path(i), 1_700_000_000 + i as i64)).collect();
            cat.set_mtimes(&mt).unwrap();
            let ex: Vec<ExifRow> = (0..n)
                .map(|i| ExifRow {
                    path: path(i),
                    model: Some("Canon EOS R5".into()),
                    exif_json: Some(ejson.clone()),
                    captured_at: Some(1_700_000_000 + i as i64),
                    width: Some(8192),
                    height: Some(5464),
                })
                .collect();
            cat.set_exif_rows(&ex).unwrap();
            let st: Vec<StatsRow> = (0..n).map(|i| StatsRow { path: path(i), stats_json: json.clone() }).collect();
            cat.set_stats_rows(&st).unwrap();
            let piles: Vec<NewDraftPile> =
                (0..n / 5).map(|k| NewDraftPile { name: None, files: (0..5).map(|j| name(k * 5 + j)).collect() }).collect();
            cat.replace_draft_piles(DIR, &piles).unwrap();
            done.store(true, SeqCst);
            t.elapsed().as_secs_f64() * 1000.0
        })
    };
    let mut waits = Vec::new();
    let mut i = 0i8;
    while !done.load(SeqCst) {
        let t = Instant::now();
        cat.set_flag(&path(1), i % 2, Actor::User, SeqId::next()).unwrap();
        waits.push(t.elapsed().as_secs_f64() * 1000.0);
        i = i.wrapping_add(1);
        std::thread::sleep(Duration::from_millis(1));
    }
    let total = h.join().unwrap();
    waits.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let longest = waits.last().copied().unwrap_or(0.0);
    let p95 = waits.get(waits.len() * 95 / 100).copied().unwrap_or(0.0);
    (total, longest, p95, waits.iter().filter(|w| **w > 20.0).count(), waits.len())
}

/// A background checkpointer on a connection of its own: every `poll`, if the log is past
/// `threshold_pages`, run `PRAGMA wal_checkpoint(PASSIVE)` and note how long it took.
struct Checkpointer {
    stop: Arc<AtomicBool>,
    runs: Arc<AtomicU64>,
    longest_us: Arc<AtomicU64>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Checkpointer {
    fn start(db: &Path, threshold_pages: u64, poll: Duration) -> Checkpointer {
        let (stop, runs, longest_us) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let (s2, r2, l2, db) = (stop.clone(), runs.clone(), longest_us.clone(), db.to_path_buf());
        let handle = std::thread::spawn(move || {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.busy_timeout(Duration::from_secs(5)).unwrap();
            while !s2.load(SeqCst) {
                std::thread::sleep(poll);
                if wal_bytes(&db) / 4096 < threshold_pages {
                    continue;
                }
                let t = Instant::now();
                let _: (i64, i64, i64) =
                    conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
                l2.fetch_max(t.elapsed().as_micros() as u64, SeqCst);
                r2.fetch_add(1, SeqCst);
            }
        });
        Checkpointer { stop, runs, longest_us, handle: Some(handle) }
    }
    fn finish(mut self) -> (u64, f64) {
        self.stop.store(true, SeqCst);
        self.handle.take().unwrap().join().unwrap();
        (self.runs.load(SeqCst), self.longest_us.load(SeqCst) as f64 / 1000.0)
    }
}

fn main() {
    let n: usize = std::env::args().nth(1).map(|a| a.parse().unwrap()).unwrap_or(4000);
    let root = std::env::temp_dir().join(format!("sl-wal-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    println!("{n} photos, first open's writers on one thread, a flag press every ~1 ms\n");
    println!(
        "{:<42} {:>8} {:>11} {:>8} {:>6} {:>9} {:>14}",
        "setup", "open ms", "longest ms", "p95 ms", ">20ms", "max -wal", "checkpoints"
    );
    let rounds: usize = std::env::args().nth(2).map(|a| a.parse().unwrap()).unwrap_or(2);
    let setups: [(&str, Option<i64>, Option<(u64, u64)>); 8] = [
        ("default auto-checkpoint (1000 pages)", None, None),
        ("auto-checkpoint every 200 pages", Some(200), None),
        ("auto-checkpoint every 50 pages", Some(50), None),
        ("auto-checkpoint off, nothing else", Some(0), None),
        ("off + background PASSIVE at 1000 pages", Some(0), Some((1000, 200))),
        ("off + background PASSIVE at 250 pages", Some(0), Some((250, 100))),
        ("auto 16000 (64 MB) + background at 250", Some(16000), Some((250, 100))),
        ("auto 4000 (16 MB) + background at 250", Some(4000), Some((250, 100))),
    ];
    for round in 1..=rounds {
        for (k, (label, auto, bg)) in setups.iter().enumerate() {
            let dir = root.join(format!("r{round}-{k}"));
            std::fs::create_dir_all(&dir).unwrap();
            let db = dir.join("t.slcat");
            let cat = Arc::new(Catalog::open_at(&db, None, None).unwrap().0);
            if let Some(p) = auto {
                cat.set_wal_autocheckpoint(*p).unwrap();
            }
            cat.collection_add(DIR, "shoot", "registered").unwrap();
            let seed: Vec<StatsRow> = (0..n).map(|i| StatsRow { path: path(i), stats_json: "{}".into() }).collect();
            cat.set_stats_rows(&seed).unwrap();
            let cp = bg.map(|(pages, poll)| Checkpointer::start(&db, pages, Duration::from_millis(poll)));
            // Sample the log's size while it runs.
            let sampling = Arc::new(AtomicBool::new(true));
            let max_wal = Arc::new(AtomicU64::new(0));
            let sampler = {
                let (sampling, max_wal, db) = (sampling.clone(), max_wal.clone(), db.clone());
                std::thread::spawn(move || {
                    while sampling.load(SeqCst) {
                        max_wal.fetch_max(wal_bytes(&db), SeqCst);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                })
            };
            let (open, longest, p95, over, _) = first_open(&cat, n);
            sampling.store(false, SeqCst);
            sampler.join().unwrap();
            let cps = cp.map(|c| c.finish()).map(|(runs, longest)| format!("{runs} (max {longest:.0} ms)")).unwrap_or_else(|| "-".into());
            println!(
                "{label:<42} {open:>8.0} {longest:>11.1} {p95:>8.1} {over:>6} {:>7.1}MB {cps:>14}",
                max_wal.load(SeqCst) as f64 / 1e6
            );
        }
        println!();
    }
    let _ = std::fs::remove_dir_all(&root);
}
