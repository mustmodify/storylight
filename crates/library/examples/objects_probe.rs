//! Which object tags (animals, vehicles, `tie`, ...) the detector gives real
//! frames, with each object's confidence, so a class's threshold can be set by
//! looking (todo #512).
//!
//! Usage:
//!   cargo run --release -p storylight-library --example objects_probe -- \
//!       [--every K] [--min 0.3] <folder> [name-prefix ...]
//!
//! Runs `subjects::subjects_probe` (the analysis decode and detectors, nothing
//! stored) on every Kth frame and prints one line per frame that has an object
//! at or above `--min` (default: the app's lowest, `ANIMAL_THRESHOLD`; the app keeps a
//! non-animal only from `THING_THRESHOLD`), then a count
//! per class with its lowest and highest confidence. `STORYLIGHT_MODELS` finds
//! the models as the app does.

use std::collections::BTreeMap;
use std::path::PathBuf;

use storylight_library as lib;

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut every, mut min) = (1usize, lib::subjects::ANIMAL_THRESHOLD);
    let mut rest = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--every" => every = args.next().unwrap().parse().unwrap(),
            "--min" => min = args.next().unwrap().parse().unwrap(),
            _ => rest.push(a),
        }
    }
    let dir = rest.first().expect("usage: objects_probe [--every K] [--min S] <dir> [prefix ...]").clone();
    let prefixes: Vec<String> = rest[1..].to_vec();
    if let Err(why) = lib::subjects::availability() {
        eprintln!("detectors not available: {why}");
        std::process::exit(2);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read_dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && lib::is_media_path(p))
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            prefixes.is_empty() || prefixes.iter().any(|x| n.starts_with(x.as_str()))
        })
        .collect();
    files.sort();
    let files: Vec<PathBuf> = files.into_iter().step_by(every.max(1)).collect();
    eprintln!("{} frame(s)", files.len());

    // class -> (count of frames, lowest score, highest score)
    let mut by_class: BTreeMap<String, (usize, f32, f32)> = BTreeMap::new();
    let mut tagged = 0usize;
    for p in &files {
        let Some((Some(s), ms, _)) = lib::subjects::subjects_probe(&p.to_string_lossy()) else {
            println!("{}: not measured", p.file_name().unwrap().to_string_lossy());
            continue;
        };
        let objs: Vec<_> = s.objects.iter().filter(|o| o.score >= min).collect();
        if objs.is_empty() {
            continue;
        }
        tagged += 1;
        let list: Vec<String> = objs.iter().map(|o| format!("{} {:.2} ({:.0}% of frame)", o.class, o.score, o.rect.area() * 100.0)).collect();
        println!("{}  [{}]  {}  ({ms:.0} ms)", p.file_name().unwrap().to_string_lossy(), lib::subjects::object_tags_of(&s).join(", "), list.join("; "));
        for o in objs {
            let e = by_class.entry(o.class.clone()).or_insert((0, f32::MAX, 0.0));
            e.0 += 1;
            e.1 = e.1.min(o.score);
            e.2 = e.2.max(o.score);
        }
    }
    println!("\n{tagged} of {} frame(s) have an object at {min} or more", files.len());
    for (c, (n, lo, hi)) in by_class {
        println!("  {c:<12} {n:>4} object(s)  score {lo:.2} .. {hi:.2}");
    }
}
