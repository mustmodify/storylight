//! How long does a tile the user is looking at wait behind cold thumbnails
//! queued ahead of it? A model of thumb:// 's admission queue (SHL-50): four
//! workers take cold decodes first come, first served, as the `GpuDecode`
//! semaphore does, and a "visible" tile arrives after N queued ones. No
//! thumbnail cache is read or written (`thumbnail_jpeg`).
//!
//! For each N it times the visible tile's wait + decode (a) behind N queued
//! decodes, first come first served, and (b) if it could go first (a priority
//! queue): the decode alone with the other workers busy. Run it twice and read
//! the second run when the first was reading the files off disk.
//!
//! Usage: `cargo run -p storylight-ingest --release --example thumb_queue_probe -- <dir> [workers=4]`

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn decode(path: &str) {
    let _ = storylight_ingest::thumbnail_jpeg(path, 320).expect("thumbnail");
}

/// `queued` decodes ahead of `visible` on `workers` workers; milliseconds from
/// the visible request until it is done. `visible_first` puts it at the front.
fn visible_latency_ms(workers: usize, queued: &[String], visible: &str, visible_first: bool) -> f64 {
    let (tx, rx) = mpsc::channel::<(String, bool)>();
    let rx = Arc::new(Mutex::new(rx));
    let (done_tx, done_rx) = mpsc::channel::<Instant>();
    let mut hands = Vec::new();
    for _ in 0..workers {
        let (rx, done_tx) = (rx.clone(), done_tx.clone());
        hands.push(std::thread::spawn(move || loop {
            let job = rx.lock().unwrap().recv();
            match job {
                Ok((p, is_visible)) => {
                    decode(&p);
                    if is_visible {
                        let _ = done_tx.send(Instant::now());
                    }
                }
                Err(_) => break,
            }
        }));
    }
    let start = Instant::now();
    let jobs = queued.iter().map(|p| (p.clone(), false));
    let vis = std::iter::once((visible.to_string(), true));
    let order: Vec<(String, bool)> = if visible_first { vis.chain(jobs).collect() } else { jobs.chain(vis).collect() };
    for j in order {
        tx.send(j).unwrap();
    }
    drop(tx);
    let at = done_rx.recv().unwrap();
    for h in hands {
        let _ = h.join();
    }
    at.duration_since(start).as_secs_f64() * 1000.0
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: thumb_queue_probe <dir> [workers]");
    let workers: usize = args.next().map(|s| s.parse().expect("workers is a number")).unwrap_or(4);
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .expect("read_dir")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cr3")))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert!(files.len() > 41, "needs more than 41 CR3s in {dir}");

    let t = Instant::now();
    for p in files.iter().take(20) {
        decode(p);
    }
    let one = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
    println!("one decode at a time: {one:.1} ms each (20 files)");

    let visible = files[files.len() - 1].clone();
    for n in [10usize, 20, 40] {
        let queued: Vec<String> = files.iter().take(n).cloned().collect();
        let fifo = visible_latency_ms(workers, &queued, &visible, false);
        let first = visible_latency_ms(workers, &queued, &visible, true);
        println!("{n:3} queued ahead, {workers} workers: visible tile done after {fifo:7.0} ms first-come-first-served, {first:6.0} ms if it went first");
    }
}
