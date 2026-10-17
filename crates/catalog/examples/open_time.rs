//! How long does the catalog take to open, on a COPY of a real one? (#407)
//!
//! The app opens its catalog on the window thread before the first paint. This times that open on a fresh copy
//! (which also migrates it, when the catalog is a version behind this build) and then plain opens of the same file.
//! Never touches the original.
//!
//! Run: `cargo run --release -p storylight-catalog --example open_time -- <catalog.slcat>`

use std::path::{Path, PathBuf};
use std::time::Instant;

use rusqlite::Connection;

/// A fresh copy of `src` (and its WAL) in a folder of its own.
fn copy_of(src: &Path, tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("storylight-open-time-{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let to = dir.join("catalog.slcat");
    std::fs::copy(src, &to)?;
    for suffix in ["-wal", "-shm"] {
        let (mut from, mut dest) = (src.as_os_str().to_owned(), to.as_os_str().to_owned());
        from.push(suffix);
        dest.push(suffix);
        let _ = std::fs::copy(PathBuf::from(from), PathBuf::from(dest));
    }
    Ok(to)
}

fn timed_open(db: &Path) -> anyhow::Result<f64> {
    let t = Instant::now();
    let (cat, _) = storylight_catalog::Catalog::open_at(db, None, None)?;
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    drop(cat);
    Ok(ms)
}

fn main() -> anyhow::Result<()> {
    let src = PathBuf::from(std::env::args().nth(1).expect("usage: open_time <catalog.slcat>"));
    println!("catalog: {} ({:.1} MB)", src.display(), std::fs::metadata(&src)?.len() as f64 / 1e6);

    // The first open of a fresh copy, then the same file again (warm). If the catalog is a version behind the build,
    // the first open also migrates it (with its whole-file `.pre-vN` copy) and the warm ones are plain opens.
    let copy = copy_of(&src, "open")?;
    let stamped: String = Connection::open(&copy)?.query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| r.get(0))?;
    let first = timed_open(&copy)?;
    let again: Vec<f64> = (0..3).map(|_| timed_open(&copy)).collect::<anyhow::Result<_>>()?;
    println!("schema stamped v{stamped}, this build v{}", storylight_catalog::schema::CURRENT_VERSION);
    println!("first open (migrates if behind) {first:>8.1} ms");
    println!("plain open, warm x3             {:>8.1} / {:.1} / {:.1} ms", again[0], again[1], again[2]);
    Ok(())
}
