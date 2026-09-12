//! Run the import's size-and-header check (`copycheck::check_copy`) over a real
//! library, to show it rejects no valid file. Read-only: every file is opened
//! for reading, a few small pieces of it are read, nothing is written.
//!
//! Usage: copycheck_sweep <root> [max_files]   (default 3000)
//!
//! Takes up to `max_files` files, spread over every extension found: an
//! extension with few files is taken whole, the rest share what is left, evenly
//! spaced through the sorted file list so every folder is represented. Prints,
//! per extension, how many files exist, how many were checked and how many were
//! rejected (each rejected file and why is printed as it is found). A file that
//! cannot be opened is reported, not skipped. Exits non-zero if anything was
//! rejected or unreadable.
use std::collections::BTreeMap;
use std::path::PathBuf;

use storylight_ingest::copycheck::check_copy;

fn main() {
    let mut args = std::env::args().skip(1);
    let root = args.next().expect("usage: copycheck_sweep <root> [max_files]");
    let max: usize = args.next().map(|a| a.parse().expect("max_files must be a number")).unwrap_or(3000);

    let mut by_ext: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for e in walkdir::WalkDir::new(&root).into_iter().filter_map(|e| e.ok()).filter(|e| e.file_type().is_file()) {
        let ext = e.path().extension().and_then(|x| x.to_str()).unwrap_or("(none)").to_ascii_lowercase();
        by_ext.entry(ext).or_default().push(e.into_path());
    }
    for files in by_ext.values_mut() {
        files.sort();
    }

    // Smallest extensions first, each taking its whole list or an equal share of what is left.
    let mut order: Vec<&String> = by_ext.keys().collect();
    order.sort_by_key(|e| by_ext[*e].len());
    let (mut budget, mut left) = (max, order.len());
    let mut take: BTreeMap<&String, usize> = BTreeMap::new();
    for ext in order {
        let n = by_ext[ext].len().min(budget / left.max(1));
        take.insert(ext, n);
        budget -= n;
        left -= 1;
    }

    println!("{:<8} {:>8} {:>8} {:>9} {:>11}", "ext", "found", "checked", "rejected", "unreadable");
    let (mut rejected_all, mut unreadable_all, mut checked_all) = (0usize, 0usize, 0usize);
    for (ext, files) in &by_ext {
        let n = take[ext];
        let (mut rejected, mut unreadable) = (0usize, 0usize);
        for k in 0..n {
            let p = &files[k * files.len() / n];
            let len = match std::fs::metadata(p) {
                Ok(m) => m.len(),
                Err(e) => {
                    unreadable += 1;
                    println!("UNREADABLE {}: {e}", p.display());
                    continue;
                }
            };
            if let Err(why) = check_copy(p, len, ext) {
                rejected += 1;
                println!("REJECTED   {}: {why}", p.display());
            }
        }
        println!("{:<8} {:>8} {:>8} {:>9} {:>11}", ext, files.len(), n, rejected, unreadable);
        checked_all += n;
        rejected_all += rejected;
        unreadable_all += unreadable;
    }
    println!("\n{checked_all} files checked, {rejected_all} rejected, {unreadable_all} unreadable");
    if rejected_all + unreadable_all > 0 {
        std::process::exit(1);
    }
}
