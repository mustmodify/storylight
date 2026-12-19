//! #755 step 1: list every bracket set rule 2 lets through, with the thumbnail key of each frame, for the shape probe (pipeline's `bracket_shape_probe`).
//!
//! Run through build.ps1: `-p storylight-catalog --release --example bracket_shapes_export -- <catalog copy> <out tsv>`.
//!
//! READ A COPY, never the live catalog. Reads the catalog's stored capture facts and content keys only: no photo file is opened. One line per set:
//! `real<TAB>collection<TAB>file=key,file=key,...` where `real` is 1 when the camera's own JPG sits beside the set (a real in-camera HDR set has one).

use std::path::Path;
use storylight_catalog::Catalog;
use storylight_ingest as ing;
use storylight_library as lib;

fn main() -> anyhow::Result<()> {
    let copy = std::env::args().nth(1).expect("usage: bracket_shapes_export <catalog copy> <out tsv>");
    let out = std::env::args().nth(2).expect("usage: bracket_shapes_export <catalog copy> <out tsv>");
    let (cat, _) = Catalog::open_copy(Path::new(&copy))?;
    let mut lines = Vec::new();
    for (dir, name, ..) in cat.collections()? {
        let prefix = ing::pathkey::dir_prefix(&dir);
        let mut shots = Vec::new();
        let mut jpgs = Vec::new();
        let mut epoch_of = std::collections::HashMap::new();
        for (path, exif, _) in cat.analysis_under(&dir)? {
            let Some(rest) = path.strip_prefix(prefix.as_str()) else { continue };
            if rest.contains('/') {
                continue;
            }
            let Some(facts) = exif.and_then(|j| serde_json::from_str::<ing::capture::ExifFacts>(&j).ok()) else { continue };
            let Some(epoch) = facts.captured_at else { continue };
            let raw = ing::is_raw_path(Path::new(rest));
            if !raw {
                jpgs.push(epoch);
            }
            let ev = lib::rawcheck::ev100(&facts);
            let mut shot = lib::brackets::shot_of(rest, epoch, raw, ev, false);
            shot.iso = facts.iso;
            shots.push(shot);
            epoch_of.insert(rest.to_string(), epoch);
        }
        let tags = lib::brackets::detect_with(&shots, lib::brackets::WINDOW_SECS, lib::brackets::MIN_SPAN_EV, lib::brackets::Rules::DEFAULT);
        let mut sets: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for (file, tag) in &tags {
            if tag.mergeable() {
                sets.entry(tag.id.clone()).or_default().push(file.clone());
            }
        }
        for files in sets.values_mut() {
            files.sort();
            let last = files.iter().filter_map(|f| epoch_of.get(f)).max().copied().unwrap_or(0);
            let real = jpgs.iter().any(|e| (*e - last).abs() <= 3);
            let frames: Vec<String> = files
                .iter()
                .map(|f| {
                    let full = format!("{}{}", prefix, f);
                    let key = cat
                        .meta_get(&format!("content_key:{}", ing::pathkey::canon(&full)))
                        .ok()
                        .flatten()
                        .and_then(|v| v.splitn(3, ':').nth(2).map(str::to_string))
                        .unwrap_or_default();
                    format!("{f}={key}")
                })
                .collect();
            lines.push(format!("{}\t{}\t{}", real as u8, name, frames.join(",")));
        }
    }
    std::fs::write(&out, lines.join("\n"))?;
    println!("{} sets", lines.len());
    Ok(())
}
