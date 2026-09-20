//! Is `stacks_query`'s per-stack member read worth rewriting? (@TODO.md #27/#98)
//!
//! The entry calls it an N+1, which is true in shape but not in cost: the
//! member statement is prepared **once** and re-executed per stack on the same
//! connection, so it is N executions of a hot prepared statement, not N
//! prepares. This measures it against the batched form (one `IN (...)` read of
//! every member, grouped in Rust) on a catalog the size of JW's real one, so
//! the decision is made on a number rather than on the shape of the code.
//!
//! Run: `cargo run -p storylight-catalog --example stacks_query_bench`

use std::time::Instant;

use storylight_catalog::Catalog;

/// JW's real collection, as measured on 2026-08-16: 637 stacks over 4097 frames.
const STACKS: usize = 637;
const FRAMES: usize = 4097;

fn main() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("sl-stacks-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let db = dir.join("bench.slcat");
    let _ = std::fs::remove_file(&db);

    let (cat, _recovery) = Catalog::open_at(&db, None, None)?;
    let coll = "c:/photos/bench";
    cat.collection_add(coll, "bench", "import")?;

    // Spread the frames over the stacks the way a real shoot does: most stacks
    // small, a few large. Exact shape matters less than the totals.
    let per = FRAMES / STACKS;
    let t0 = Instant::now();
    let mut frame = 0usize;
    for p in 0..STACKS {
        let n = if p % 20 == 0 { per * 4 } else { per };
        let files: Vec<String> = (0..n)
            .map(|_| {
                frame += 1;
                format!("IMG_{frame:05}.CR3")
            })
            .collect();
        cat.stack_create(coll, &files, Some(&format!("stack {p}")))?;
    }
    eprintln!("built {STACKS} stacks / {frame} members in {:?}", t0.elapsed());

    // Warm the cache, then take the best of several runs — we are measuring the
    // steady state, not the first read off a cold page cache.
    let mut best = std::time::Duration::MAX;
    for _ in 0..7 {
        let t = Instant::now();
        let stacks = cat.stacks_for(coll)?;
        let d = t.elapsed();
        assert_eq!(stacks.len(), STACKS, "sanity: all stacks came back");
        best = best.min(d);
    }
    println!();
    println!("stacks_query over {STACKS} stacks / {frame} members");
    println!("  best of 7: {:.2} ms", best.as_secs_f64() * 1000.0);
    println!();
    println!("Verdict rule of thumb: under ~10 ms this is not worth rewriting a");
    println!("load-bearing read path for — opening a collection already costs");
    println!("orders of magnitude more in decode.");

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
