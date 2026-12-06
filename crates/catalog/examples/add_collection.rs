//! One-off: register a folder as a collection in the default catalog, the
//! same thing the `collection.add` command does from the UI (it registers the
//! folder; `start_walk` in the app then registers the photo folders below it). Must be run
//! unvirtualized (e.g. via explorer.exe, not a Claude Code shell) to touch
//! the user's real %APPDATA%, not the MSIX-redirected copy.
//!
//! Usage: `cargo run -p storylight-catalog --example add_collection -- <path>`

use std::path::Path;

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).expect("usage: add_collection <path>");
    let p = Path::new(&path);
    if !p.is_dir() {
        anyhow::bail!("not a folder: {path}");
    }
    let name = p
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .ok_or_else(|| anyhow::anyhow!("folder has no name"))?;

    let (cat, recovery) = storylight_catalog::Catalog::open_default_real()?;
    if let Some(note) = recovery {
        println!("recovery: {note}");
    }
    cat.collection_add(&path, &name, "registered")?;
    println!("added collection: {name} ({path})");
    Ok(())
}
