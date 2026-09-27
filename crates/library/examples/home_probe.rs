//! What a Home visit costs on real folders, before and after one listing per folder (todo #299). Read-only.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example home_probe -- <recent-folders.txt> <all-folders.txt>
//!
//! Each file holds one folder per line (the 10 recent collections Home describes, and every collection the
//! counts cover). The OLD functions are copies of what `home_data` and `collection_image_counts` did
//! (`describe_collection` read the folder with walkdir; `sample_frames` and `scene_samples` read it again with
//! a stat per file, the latter a second one for the time; the counts stat every file of every folder). The NEW
//! ones are `media_listing`, `describe_collection_from` and `count_media`. Each is run twice (the first run is
//! the cold cache, the second the warm one) and the results are compared.

use std::path::{Path, PathBuf};
use std::time::Instant;

use storylight_library as lib;

fn is_media_file(p: &Path) -> bool {
    p.is_file() && lib::is_media_path(p)
}

fn sample_frames_old(dir: &str, k: usize) -> Vec<String> {
    let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| is_media_file(p)).collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    if files.is_empty() {
        return Vec::new();
    }
    let n = files.len();
    (0..k.min(n)).map(|i| i * (n - 1) / k.max(1)).collect::<std::collections::BTreeSet<_>>().into_iter().map(|i| files[i].to_string_lossy().into_owned()).collect()
}

fn scene_samples_old(dir: &str) -> usize {
    let files: Vec<(i64, PathBuf)> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| is_media_file(p))
            .filter_map(|p| {
                let m = std::fs::metadata(&p).ok()?;
                let epoch = chrono::DateTime::<chrono::Local>::from(m.modified().ok()?).timestamp();
                Some((epoch, p))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    files.len()
}

fn counts_old(dir: &str) -> usize {
    std::fs::read_dir(dir).map(|rd| rd.filter_map(|e| e.ok()).filter(|e| is_media_file(&e.path())).count()).unwrap_or(0)
}

/// `describe_collection` as it was: a walkdir of the folder, the entry's own file type and metadata.
fn describe_old(dir: &str) -> (usize, u64, String, String) {
    let (mut count, mut bytes) = (0usize, 0u64);
    let (mut first, mut last): (Option<i64>, Option<i64>) = (None, None);
    for e in walkdir::WalkDir::new(dir).max_depth(1).into_iter().filter_map(|e| e.ok()) {
        if !e.file_type().is_file() || !lib::is_media_path(e.path()) {
            continue;
        }
        count += 1;
        if let Ok(md) = e.metadata() {
            bytes += md.len();
            if let Ok(m) = md.modified() {
                let s = chrono::DateTime::<chrono::Local>::from(m).timestamp();
                first = Some(first.map_or(s, |f: i64| f.min(s)));
                last = Some(last.map_or(s, |l: i64| l.max(s)));
            }
        }
    }
    let fmt = |e: Option<i64>| e.and_then(|s| chrono::DateTime::from_timestamp(s, 0)).map(|t| t.with_timezone(&chrono::Local).naive_local().format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default();
    (count, bytes, fmt(first), fmt(last))
}

fn lines(path: &str) -> Vec<String> {
    std::fs::read_to_string(path).expect("folder list").lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let recent = lines(&args.next().expect("usage: home_probe <recent.txt> <all.txt>"));
    let all = lines(&args.next().expect("usage: home_probe <recent.txt> <all.txt>"));
    let present = |d: &&String| Path::new(d.as_str()).is_dir();
    let recent: Vec<&String> = recent.iter().filter(present).collect();
    let all: Vec<&String> = all.iter().filter(present).collect();
    println!("{} recent folders, {} folders for the counts (those that exist)", recent.len(), all.len());

    for run in ["cold", "warm"] {
        // Home's recents, old: describe + sample + scenes, each its own read.
        let t = Instant::now();
        let mut files_old = 0usize;
        let mut old_cards = Vec::new();
        for d in &recent {
            old_cards.push(describe_old(d));
            files_old += sample_frames_old(d, 20).len() + scene_samples_old(d);
        }
        let old_ms = t.elapsed().as_secs_f64() * 1000.0;

        // Home's recents, new: one listing per folder.
        let t = Instant::now();
        let mut new_cards = Vec::new();
        for d in &recent {
            let files = lib::media_listing(d);
            let c = lib::describe_collection_from(d, "x", None, &files);
            new_cards.push((c.count, c.total_bytes, c.start.clone(), c.end.clone()));
        }
        let new_ms = t.elapsed().as_secs_f64() * 1000.0;

        // The counts of every collection.
        let t = Instant::now();
        let counts_a: Vec<usize> = all.iter().map(|d| counts_old(d)).collect();
        let counts_old_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        let counts_b: Vec<usize> = all.iter().map(|d| lib::count_media(d)).collect();
        let counts_new_ms = t.elapsed().as_secs_f64() * 1000.0;

        let frames: usize = new_cards.iter().map(|c| c.0).sum();
        println!(
            "{run}: recents ({} folders, {frames} frames) old {old_ms:.0} ms, new {new_ms:.0} ms | counts ({} folders) old {counts_old_ms:.0} ms, new {counts_new_ms:.0} ms | same cards: {}, same counts: {} (old walk visited {files_old} listings)",
            recent.len(),
            all.len(),
            old_cards == new_cards,
            counts_a == counts_b
        );
    }
}
