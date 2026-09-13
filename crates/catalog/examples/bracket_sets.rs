//! Lists the exposure-bracket sets (HDR candidates) in a catalog, per collection (#585).
//!
//!     cargo run -p storylight-catalog --example bracket_sets -- <catalog copy>
//!
//! READ A COPY, never the live catalog: opening a catalog migrates it, and the app may be
//! running. Copy `catalog.slcat` (and its `-wal` and `-shm`) somewhere and pass that.
//! Nothing here touches a photo: the detector reads the capture facts the catalog stores
//! (`brackets::detect`, as the app's `brackets_of` does); a derived `-HDR.dng` only gets
//! its header read.
//!
//! One line per set: collection, first frame, size, EV span, ISO, aperture, shutters,
//! time, and whether a Lightroom `-HDR.dng` sits beside it.

use std::path::Path;
use storylight_catalog::Catalog;
use storylight_ingest as ing;
use storylight_library as lib;

fn main() -> anyhow::Result<()> {
    let copy = std::env::args().nth(1).expect("usage: bracket_sets <catalog copy>");
    let (cat, _) = Catalog::open_at(Path::new(&copy), None, None)?;
    let mut rows: Vec<(String, String)> = Vec::new();
    for (dir, name, ..) in cat.collections()? {
        let prefix = ing::pathkey::dir_prefix(&dir);
        let mut facts_of = std::collections::HashMap::new();
        let mut shots = Vec::new();
        let mut hdr_dngs = Vec::new();
        for (path, exif, _) in cat.analysis_under(&dir)? {
            let Some(rest) = path.strip_prefix(prefix.as_str()) else { continue };
            if rest.contains('/') {
                continue;
            }
            if lib::brackets::is_derived_dng(rest) {
                hdr_dngs.push(rest.to_string());
            }
            let Some(facts) = exif.and_then(|j| serde_json::from_str::<ing::capture::ExifFacts>(&j).ok()) else { continue };
            let Some(epoch) = facts.captured_at else { continue };
            let unreadable =
                lib::brackets::is_derived_dng(rest) && !ing::capture::dng_pixels_readable(Path::new(&path)).unwrap_or(false);
            shots.push(lib::brackets::shot_of(rest, epoch, ing::is_raw_path(Path::new(rest)), lib::rawcheck::ev100(&facts), unreadable));
            facts_of.insert(rest.to_string(), (epoch, facts));
        }
        let tags = lib::brackets::detect(&shots, lib::brackets::WINDOW_SECS, lib::brackets::MIN_SPAN_EV);
        let mut sets: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for (file, tag) in &tags {
            if tag.mergeable() {
                sets.entry(tag.id.clone()).or_default().push(file.clone());
            }
        }
        for (id, mut files) in sets {
            files.sort();
            let shots_of: Vec<_> = files.iter().filter_map(|f| facts_of.get(f).map(|(e, x)| (*e, x))).collect();
            let evs: Vec<f64> = shots.iter().filter(|s| files.contains(&s.filename)).filter_map(|s| s.ev).collect();
            let span = evs.iter().cloned().fold(f64::MIN, f64::max) - evs.iter().cloned().fold(f64::MAX, f64::min);
            let iso: Vec<String> = shots_of.iter().map(|(_, x)| x.iso.map_or("?".into(), |i| i.to_string())).collect();
            let shutters: Vec<String> = shots_of.iter().map(|(_, x)| x.shutter.clone().unwrap_or("?".into())).collect();
            let ap = shots_of.first().and_then(|(_, x)| x.aperture).map_or("?".into(), |a| format!("f/{a}"));
            let when = shots_of.first().map_or(0, |(e, _)| *e);
            let when = chrono::DateTime::from_timestamp(when, 0).map(|t| t.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
            let beside = hdr_dngs.iter().filter(|d| d.starts_with(&id[..id.rfind('.').unwrap_or(id.len())])).count();
            rows.push((
                when.clone(),
                format!(
                    "{when} | {name} | {id} +{} | span {span:.1} EV | ISO {} | {ap} | {} | {}",
                    files.len() - 1,
                    iso.join("/"),
                    shutters.join(" "),
                    if beside > 0 { "has -HDR.dng" } else { "" }
                ),
            ));
        }
    }
    rows.sort();
    for (_, line) in &rows {
        println!("{line}");
    }
    println!("{} bracket set(s)", rows.len());
    Ok(())
}
