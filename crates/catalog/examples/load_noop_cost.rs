//! #384: what does re-loading images whose rows already say what the scan would write cost? (a reopen of a collection)
//!
//!   test.ps1 example load_noop_cost -p storylight-catalog --release -- [photos=4000] [exif bytes=1500]
//!
//! Photos carry EXIF and stats blobs of a realistic size (the rows a rewrite would copy). Printed per round: the wall time
//! (the chunk pauses are included: one chunk, then a breath for the flag presses) and how much the -wal file grew, which is
//! what a row rewrite and its stamp trigger cost in disk writes. A fresh throwaway catalog; JW's is never opened.
use storylight_catalog::{Catalog, ExifRow, LoadedImage, StatsRow};

const DIR: &str = "c:/bench/shoot";

fn main() {
    let n: usize = std::env::args().nth(1).map(|a| a.parse().unwrap()).unwrap_or(4000);
    let exif_bytes: usize = std::env::args().nth(2).map(|a| a.parse().unwrap()).unwrap_or(1500);
    let dir = std::env::temp_dir().join(format!("sl-load-noop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("t.slcat");
    let cat = Catalog::open_at(&file, None, None).unwrap().0;
    cat.collection_add(DIR, "shoot", "registered").unwrap();
    let path = |i: usize| format!("{DIR}/IMG_{i:05}.cr3");
    let stats: Vec<StatsRow> =
        (0..n).map(|i| StatsRow { path: path(i), stats_json: format!("{{\"v\":1,\"pad\":\"{}\"}}", "x".repeat(430)) }).collect();
    cat.set_stats_rows(&stats).unwrap();
    let exif_json = format!("{{\"model\":\"Canon EOS R5\",\"pad\":\"{}\"}}", "e".repeat(exif_bytes));
    let exif: Vec<ExifRow> = (0..n)
        .map(|i| ExifRow {
            path: path(i),
            model: Some("Canon EOS R5".into()),
            exif_json: Some(exif_json.clone()),
            captured_at: Some(1_700_000_000 + i as i64),
            width: Some(8192),
            height: Some(5464),
        })
        .collect();
    cat.set_exif_rows(&exif).unwrap();
    let imgs: Vec<LoadedImage> =
        (0..n).map(|i| LoadedImage { path: path(i), captured_at: Some(1_700_000_000 + i as i64) }).collect();
    let wal = || std::fs::metadata(dir.join("t.slcat-wal")).map(|m| m.len()).unwrap_or(0);
    // Everything so far is checkpointed away, so the growth below is this round's alone.
    let _ = cat.checkpoint_truncate();
    println!("{n} photos, exif blob {exif_bytes} bytes");
    for round in 1..=3 {
        let (w0, t) = (wal(), std::time::Instant::now());
        cat.load_images(&imgs).unwrap();
        println!(
            "load_images, rows as the scan would write them (round {round}): {:>7.1} ms, -wal grew {:>6.2} MB",
            t.elapsed().as_secs_f64() * 1000.0,
            (wal() as f64 - w0 as f64).max(0.0) / 1e6
        );
        let _ = cat.checkpoint_truncate();
    }
    let _ = std::fs::remove_dir_all(&dir);
}
