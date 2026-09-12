//! How long does relinking a collection hold the catalog's writer? (audit IMP-25)
//!
//! `collection_relink` re-roots every path-keyed row of the old folder in one
//! transaction. The audit estimated 10-50 ms and did not measure; this does, on a
//! catalog of `PHOTOS` rows (JW's has a few thousand today; a library of years
//! is a hundred thousand), moving one collection of `PER` photos.
//!
//! Run: `cargo run -p storylight-catalog --release --example relink_bench`

use std::time::Instant;

use storylight_catalog::{Catalog, LoadedImage};

const COLLECTIONS: usize = 100;
const PER: usize = 1000;

fn main() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("sl-relink-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let db = dir.join("bench.slcat");
    let _ = std::fs::remove_file(&db);
    let (cat, _) = Catalog::open_at(&db, None, None)?;

    let t = Instant::now();
    for c in 0..COLLECTIONS {
        let coll = format!("e:/photography/2026/shoot-{c:03}");
        cat.collection_add(&coll, &format!("Shoot {c}"), "import")?;
        let imgs: Vec<LoadedImage> = (0..PER)
            .map(|i| LoadedImage { path: format!("{coll}/img_{i:05}.cr3"), captured_at: Some(1_700_000_000 + i as i64) })
            .collect();
        cat.load_images(&imgs)?;
        for i in (0..PER).step_by(10) {
            cat.develop_set(&format!("{coll}/img_{i:05}.cr3"), "{\"exposure\":0.5}")?;
        }
    }
    println!("built {} photos in {:.1}s", COLLECTIONS * PER, t.elapsed().as_secs_f64());

    // Move out, back, and out again, so the timing isn't a one-off.
    const HOME: &str = "e:/photography/2026/shoot-050";
    const MOVED: &str = "e:/photography/2026/shoot-050-moved";
    for (old, new) in [(HOME, MOVED), (MOVED, HOME), (HOME, MOVED)] {
        let t = Instant::now();
        cat.collection_relink(&old, &new)?;
        println!("relink {old} -> {new}: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
