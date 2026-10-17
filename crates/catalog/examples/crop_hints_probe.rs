//! What detections are stored for the covers of the named collections? (#758)
//!
//! Run it with the `example` word of scripts/test.ps1, `-p storylight-catalog --release`, then
//! `-- <catalog copy> <name part> [<name part>...]`.
//!
//! READ A COPY of the catalog (`Catalog::open_copy` refuses the live one). For each collection whose name contains
//! one of the parts: its cover and the hints stored for it, and how many of its frames have any (the first frames,
//! if there is no cover). Reads the stored analysis records only: nothing is decoded and no detector runs.

use std::path::Path;
use storylight_catalog::Catalog;
use storylight_library as lib;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let copy = args.next().expect("usage: crop_hints_probe <catalog copy> <name part>...");
    let parts: Vec<String> = args.map(|a| a.to_lowercase()).collect();
    let (cat, _) = Catalog::open_copy(Path::new(&copy))?;
    let show = |label: &str, path: &str| match lib::crop_hints(path) {
        Some(h) => println!("  {label}: {path}\n    eyes {} faces {} persons {}\n    faces {:?}\n    persons {:?}", h.eyes.len(), h.faces.len(), h.persons.len(), h.faces, h.persons),
        None => println!("  {label}: {path}\n    no eye, face or person stored"),
    };
    for (dir, name, _, cover) in cat.collections()? {
        if !parts.iter().any(|p| name.to_lowercase().contains(p)) {
            continue;
        }
        println!("{name} ({dir})");
        match &cover {
            Some(c) => show("cover", c),
            None => println!("  no cover set"),
        }
        let imgs = cat.images_of(&dir)?;
        let with = imgs.iter().filter(|i| lib::crop_hints(&i.path).is_some()).count();
        println!("  {with} of {} frames have a stored eye, face or person", imgs.len());
        if cover.is_none() {
            for i in imgs.iter().take(3) {
                show("frame", &i.path);
            }
        }
    }
    Ok(())
}
