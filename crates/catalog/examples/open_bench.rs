//! What does opening a collection cost, step by step? (#259, #256)
//!
//! The open reads the stored stacks and the photo rows, lists the undecodable files, and (before the first paint)
//! seeds flags and edits from every `.xmp` sidecar in the folder. This times each step on a COPY of a real catalog
//! and the real folder (the folder is only read; the seed writes into the copy).
//!
//! Run: `cargo run --release -p storylight-catalog --example open_bench -- <catalog copy> [collection folder]`
//! With no folder it lists the collections and their photo counts.

use std::path::Path;
use std::time::Instant;

use storylight_catalog::Catalog;

fn ms(t: Instant) -> String {
    format!("{:.1} ms", t.elapsed().as_secs_f64() * 1000.0)
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let db = args.next().expect("catalog copy");
    let (cat, _) = Catalog::open_at(Path::new(&db), None, None)?;
    let Some(dir) = args.next() else {
        for (path, name, ..) in cat.collections()? {
            println!("{:>6} photos  {name}  {path}", cat.images_of(&path)?.len());
        }
        return Ok(());
    };
    let n = cat.images_of(&dir)?.len();
    println!("{dir}: {n} photos in the catalog");
    for round in 1..=3 {
        println!("-- open {round}");
        let t = Instant::now();
        let stacks = cat.stacks_of(&dir)?;
        println!("  stacks_of          {:>10}  ({} stacks)", ms(t), stacks.len());
        let t = Instant::now();
        let entered = cat.entered_files(&dir)?;
        println!("  entered_files      {:>10}  ({})", ms(t), entered.len());
        let t = Instant::now();
        let imgs = cat.images_of(&dir)?;
        println!("  images_of          {:>10}  ({})", ms(t), imgs.len());
        let t = Instant::now();
        let bad = cat.decode_errors_under(&dir)?;
        println!("  decode_errors_under{:>10}  ({})", ms(t), bad.len());
        let t = Instant::now();
        let seeded = cat.seed_dir_from_sidecars(Path::new(&dir))?;
        let (f, e) = seeded.counts();
        println!("  seed_dir_from_sidecars {:>6}  ({f} flags, {e} edits)", ms(t));
    }
    Ok(())
}
