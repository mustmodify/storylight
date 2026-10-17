//! What do the bracket rules of #748 (one ISO, no repeated exposure) change on a real catalog?
//!
//!     cargo run -p storylight-catalog --example bracket_rules -- <catalog copy> [<out file>]
//!
//! READ A COPY, never the live catalog. Nothing here touches a photo: the capture facts the
//! catalog stores are all it reads. For every collection it runs `brackets::detect_with` as it
//! was before the rules and with them (the repeated-exposure rule; and, to count, one ISO as well), and prints the count of brackets (sets with
//! at least two raws to merge) each way, then every set the rules LOSE: its frames, ISOs, EVs and
//! whether the camera's own JPG sits in it (a real in-camera HDR set has one).
//! With an out file the lines are written there as well (a path with no spaces; the tool wrapper
//! splits arguments on them).

use std::collections::BTreeMap;
use std::path::Path;
use storylight_catalog::Catalog;
use storylight_ingest as ing;
use storylight_library as lib;

type Sets = BTreeMap<String, Vec<String>>;

fn sets_of(shots: &[lib::brackets::Shot], rules: lib::brackets::Rules) -> Sets {
    let tags = lib::brackets::detect_with(shots, lib::brackets::WINDOW_SECS, lib::brackets::MIN_SPAN_EV, rules);
    let mut sets: Sets = Default::default();
    for (file, tag) in &tags {
        if tag.mergeable() {
            sets.entry(tag.id.clone()).or_default().push(file.clone());
        }
    }
    for files in sets.values_mut() {
        files.sort();
    }
    sets
}

fn main() -> anyhow::Result<()> {
    let copy = std::env::args().nth(1).expect("usage: bracket_rules <catalog copy> [<out file>]");
    let out_path = std::env::args().nth(2);
    let (cat, _) = Catalog::open_at(Path::new(&copy), None, None)?;
    let mut lines: Vec<String> = Vec::new();
    let (mut total_old, mut total_new, mut total_lost, mut total_both) = (0usize, 0usize, 0usize, 0usize);
    for (dir, name, ..) in cat.collections()? {
        let prefix = ing::pathkey::dir_prefix(&dir);
        let mut shots = Vec::new();
        let mut facts_of = std::collections::HashMap::new();
        let mut jpgs = std::collections::HashMap::new();
        for (path, exif, _) in cat.analysis_under(&dir)? {
            let Some(rest) = path.strip_prefix(prefix.as_str()) else { continue };
            if rest.contains('/') {
                continue;
            }
            let Some(facts) = exif.and_then(|j| serde_json::from_str::<ing::capture::ExifFacts>(&j).ok()) else { continue };
            let Some(epoch) = facts.captured_at else { continue };
            let raw = ing::is_raw_path(Path::new(rest));
            if !raw {
                jpgs.insert(rest.to_string(), epoch);
            }
            let ev = lib::rawcheck::ev100(&facts);
            let mut shot = lib::brackets::shot_of(rest, epoch, raw, ev, false);
            shot.iso = facts.iso;
            shots.push(shot);
            facts_of.insert(rest.to_string(), (epoch, facts));
        }
        let old = sets_of(&shots, lib::brackets::Rules::OLD);
        let new = sets_of(&shots, lib::brackets::Rules::DEFAULT);
        let both = sets_of(&shots, lib::brackets::Rules::BOTH);
        total_both += both.len();
        total_old += old.len();
        total_new += new.len();
        if old.len() != new.len() {
            lines.push(format!("{name}: {} bracket(s) before, {} now", old.len(), new.len()));
        }
        // what the rules still let through with more than three raws: a real bracket rarely has more
        for files in new.values().filter(|f| f.len() > 3) {
            let detail: Vec<String> = files
                .iter()
                .map(|f| {
                    let (_, x) = &facts_of[f];
                    format!("{f} iso {} {} f/{} ev {}", x.iso.map_or("?".into(), |i| i.to_string()), x.shutter.clone().unwrap_or("?".into()), x.aperture.map_or("?".into(), |a| a.to_string()), lib::rawcheck::ev100(x).map_or("?".into(), |e| format!("{e:.2}")))
                })
                .collect();
            lines.push(format!("  KEPT with {} raws in {name}: {}", files.len(), detail.join(" ; ")));
        }
        for (id, files) in &old {
            if new.contains_key(id) {
                continue;
            }
            total_lost += 1;
            let detail: Vec<String> = files
                .iter()
                .map(|f| {
                    let (_, x) = &facts_of[f];
                    format!(
                        "{f} iso {} {} f/{} ev {}",
                        x.iso.map_or("?".into(), |i| i.to_string()),
                        x.shutter.clone().unwrap_or("?".into()),
                        x.aperture.map_or("?".into(), |a| a.to_string()),
                        lib::rawcheck::ev100(x).map_or("?".into(), |e| format!("{e:.2}"))
                    )
                })
                .collect();
            // the camera's own HDR JPG: a non-raw within a few seconds of the set's last frame
            let last = files.iter().filter_map(|f| facts_of.get(f).map(|(e, _)| *e)).max().unwrap_or(0);
            let jpg = jpgs.values().any(|e| (*e - last).abs() <= 3);
            lines.push(format!("  LOST in {name}: {} frames, JPG beside: {} | {}", files.len(), if jpg { "YES" } else { "no" }, detail.join(" ; ")));
        }
    }
    lines.push(format!("TOTAL: {total_old} bracket(s) before, {total_new} with the repeated-exposure rule (the default), {total_lost} set(s) lost; one ISO as well would leave {total_both}"));
    for l in &lines {
        println!("{l}");
    }
    if let Some(p) = out_path {
        std::fs::write(p, lines.join("\n"))?;
    }
    Ok(())
}
