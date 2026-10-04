//! How long does `Catalog::search` take on a real catalog? (#697: under 30 ms the slowest of 20, per query.)
//!
//! Usage:
//!   cargo run --release -p storylight-catalog --example search_bench -- <catalog.slcat> [query ...]
//!
//! The catalog is COPIED to a temp folder and opened there (so it is migrated to the current schema, and a live catalog is
//! never touched; pass a `.backup` copy, not the app's file while it runs). Each query runs 20 times: the first is cold (the
//! index pages and the typo vocabulary are loaded), the rest warm. Reported: cold, then median and slowest of the warm runs.

use std::time::Instant;

use storylight_catalog::Catalog;

fn main() {
    let mut args = std::env::args().skip(1);
    let src = args.next().expect("usage: search_bench <catalog.slcat> [query ...]");
    let mut queries: Vec<String> = args.collect();
    if queries.is_empty() {
        queries = ["lis", "5811", "sunrse", "lisbon sunrise", "bird", "e", "cr3", "wedding day", "ab"].iter().map(|s| s.to_string()).collect();
    }
    let dir = std::env::temp_dir().join(format!("sl-search-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let copy = dir.join("catalog.slcat");
    std::fs::copy(&src, &copy).unwrap();
    let t = Instant::now();
    let (cat, _) = Catalog::open_at(&copy, None, None).unwrap();
    println!("opened (and migrated) the copy in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    println!("{:<18} {:>5} {:>9} {:>11} {:>11}", "query", "hits", "cold ms", "median ms", "slowest ms");
    let mut worst = 0.0f64;
    for q in &queries {
        let mut times = Vec::new();
        let mut hits = 0;
        for _ in 0..20 {
            let t = Instant::now();
            hits = cat.search(q, 20).unwrap().len();
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let cold = times[0];
        let mut warm = times[1..].to_vec();
        warm.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let (median, slowest) = (warm[warm.len() / 2], warm[warm.len() - 1]);
        worst = worst.max(slowest);
        println!("{q:<18} {hits:>5} {cold:>9.1} {median:>11.2} {slowest:>11.2}");
    }
    println!("slowest warm run of any query: {worst:.1} ms (budget 30)");
    drop(cat);
    let _ = std::fs::remove_dir_all(&dir);
}
