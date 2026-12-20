//! #387: how long does each bulk catalog write hold the one writer on a big collection's
//! first open, and does a flag press wait past its 20 ms budget behind it?
//!
//!   cargo run -p storylight-catalog --release --example writer_hold_bulk -- [photos=4000]
//!
//! One writer at a time runs on a thread while this one presses a flag every millisecond;
//! printed per writer: its own time (a single transaction of the whole collection, the
//! way the app calls it today unless the name says otherwise) and the longest and the
//! 95th-percentile press wait, and how many presses waited past 20 ms. A fresh throwaway
//! catalog; JW's is never opened.
//! Measured 2026-09-13 (4000 photos, this machine, two rounds, ms): load_images 272-426,
//! set_mtimes 64-151, set_exif_rows 395-417, set_stats_rows 323-340, replace_draft_stacks
//! 412-509, add_draft_stacks 516-520, place_loose (1000 files) 79-93, restore_exif_capture_times
//! 16-17; each one transaction, so a press behind it waited that long. The app's 200-row stats
//! batches with a 5 ms gap: longest press 29-30 ms, 4 of ~73 over 20 ms.
//! After chunking (this file, fresh catalog a round): p95 press 2.5-8 ms for every writer; the
//! longest 17-29 ms, from a WAL auto-checkpoint landing in a chunk (with wal_autocheckpoint off
//! the longest is 4-12 ms for every writer, 0 presses over 20 ms; idle presses: longest 0.4-4.5).
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Instant;

use storylight_catalog::{Actor, Catalog, ExifRow, LoadedImage, NewDraftStack, SeqId, StatsRow};

const DIR: &str = "c:/bench/shoot";

fn path(i: usize) -> String {
    format!("{DIR}/IMG_{i:05}.cr3")
}

fn name(i: usize) -> String {
    format!("IMG_{i:05}.cr3")
}

/// Run `write` on another thread while presses are issued; (write ms, longest, p95, over 20 ms, presses).
fn measure(cat: &Arc<Catalog>, write: impl FnOnce(&Catalog) + Send + 'static) -> (f64, f64, f64, usize, usize) {
    let done = Arc::new(AtomicBool::new(false));
    let h = {
        let (cat, done) = (cat.clone(), done.clone());
        std::thread::spawn(move || {
            let t = Instant::now();
            write(&cat);
            done.store(true, SeqCst);
            t.elapsed().as_secs_f64() * 1000.0
        })
    };
    let mut waits = Vec::new();
    let mut i = 0i8;
    while !done.load(SeqCst) {
        let t = Instant::now();
        cat.set_flag(&storylight_ingest::location::File::parse(&path(1)).unwrap(), i % 2, Actor::User, SeqId::next()).unwrap();
        waits.push(t.elapsed().as_secs_f64() * 1000.0);
        i = i.wrapping_add(1);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let total = h.join().unwrap();
    waits.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let longest = waits.last().copied().unwrap_or(0.0);
    let p95 = waits.get(waits.len() * 95 / 100).copied().unwrap_or(0.0);
    let over = waits.iter().filter(|w| **w > 20.0).count();
    (total, longest, p95, over, waits.len())
}

fn main() {
    let n: usize = std::env::args().nth(1).map(|a| a.parse().unwrap()).unwrap_or(4000);
    let dir = std::env::temp_dir().join(format!("sl-writer-hold-bulk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let stats = |round: usize| -> Vec<StatsRow> {
        let json = format!("{{\"v\":1,\"pad\":\"{}\"}}{round}", "x".repeat(430));
        (0..n).map(|i| StatsRow { path: path(i), stats_json: json.clone() }).collect()
    };
    // A fresh catalog for each round (the photos exist, as in a library already opened once,
    // and none is placed yet: a placed photo is not taken by a draft stack).
    let fresh = |round: usize| -> Arc<Catalog> {
        let cat = Arc::new(Catalog::open_at(&dir.join(format!("t{round}.slcat")), None).unwrap().0);
        cat.collection_add(DIR, "shoot", "registered").unwrap();
        cat.set_stats_rows(&stats(0)).unwrap();
        cat
    };
    let exif = |round: usize| -> Vec<ExifRow> {
        let json = format!("{{\"model\":\"Canon EOS R5\",\"pad\":\"{}\"}}{round}", "e".repeat(1500));
        (0..n)
            .map(|i| ExifRow {
                path: path(i),
                model: Some("Canon EOS R5".into()),
                exif_json: Some(json.clone()),
                captured_at: Some(1_700_000_000 + i as i64),
                width: Some(8192),
                height: Some(5464),
            })
            .collect()
    };
    let stacks = |per: usize| -> Vec<NewDraftStack> {
        (0..n / per).map(|k| NewDraftStack { name: None, files: (0..per).map(|j| name(k * per + j)).collect() }).collect()
    };

    println!("{n} photos in one collection; a flag press every ~1 ms meanwhile\n");
    println!("{:<44} {:>9} {:>11} {:>9} {:>10} {:>8}", "writer", "own ms", "longest ms", "p95 ms", "over 20ms", "presses");
    let mut row = |label: &str, r: (f64, f64, f64, usize, usize)| {
        println!("{label:<44} {:>9.1} {:>11.1} {:>9.1} {:>10} {:>8}", r.0, r.1, r.2, r.3, r.4);
    };

    let cat = fresh(0);
    row("idle: presses with no writer", measure(&cat, |_| std::thread::sleep(std::time::Duration::from_millis(600))));
    println!();
    for round in 1..=2 {
        let cat = fresh(round);
        let imgs: Vec<LoadedImage> = (0..n).map(|i| LoadedImage { path: path(i), captured_at: Some(1_700_000_000 + (round * 7 + i) as i64) }).collect();
        let again = imgs.clone();
        row("load_images (all)", measure(&cat, move |c| c.load_images(&imgs).unwrap()));
        // A reopen: the same images, nothing changed (#384). The rows are written only when something in them changed.
        row("load_images again, nothing changed", measure(&cat, move |c| c.load_images(&again).unwrap()));
        let mt: Vec<(String, i64)> = (0..n).map(|i| (path(i), 1_700_000_000 + (round * 5 + i) as i64)).collect();
        row("set_mtimes (all)", measure(&cat, move |c| c.set_mtimes(&mt).unwrap()));
        let ex = exif(round);
        row("set_exif_rows (all)", measure(&cat, move |c| c.set_exif_rows(&ex).unwrap()));
        let st = stats(round);
        row("set_stats_rows (all, one transaction)", measure(&cat, move |c| c.set_stats_rows(&st).unwrap()));
        let st = stats(round + 10);
        row("set_stats_rows (200 a transaction, 5 ms gap)", measure(&cat, move |c| {
            for ch in st.chunks(200) {
                c.set_stats_rows(ch).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }));
        let loose: Vec<String> = (n - n / 4..n).map(name).collect();
        row(&format!("place_loose ({} files)", loose.len()), measure(&cat, move |c| c.place_loose(DIR, &loose).unwrap()));
        let p = stacks(5);
        row(&format!("replace_draft_stacks ({} stacks of 5)", n / 5), measure(&cat, move |c| c.replace_draft_stacks(DIR, &p).unwrap()));
        let p = stacks(5);
        row("replace_draft_stacks again, same stacks", measure(&cat, move |c| c.replace_draft_stacks(DIR, &p).unwrap()));
        cat.replace_draft_stacks(DIR, &[]).unwrap();
        let p = stacks(5);
        row(&format!("add_draft_stacks ({} stacks of 5)", n / 5), measure(&cat, move |c| c.add_draft_stacks(DIR, &p).unwrap()));
        row("restore_exif_capture_times", measure(&cat, move |c| {
            c.restore_exif_capture_times(DIR).unwrap();
        }));
        cat.replace_draft_stacks(DIR, &[]).unwrap();
        println!();
    }
    let _ = std::fs::remove_dir_all(&dir);
}
