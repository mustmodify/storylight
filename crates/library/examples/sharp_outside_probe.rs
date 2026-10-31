//! #822 step 1 (measure only): one frame read by every sharpness strategy side by side, over real shoots.
//!
//! Usage:
//!   scripts\test.ps1 example sharp_outside_probe -p storylight-library -- --out <dir> [--every K] [--max N] <folder>...
//!
//! For each Kth frame of each folder (the originals are only read) it decodes the preview as the measure does, runs the region model
//! once and writes under `--out`: `scores.csv` (one row a frame: for each strategy its overall and best-region VoL, grade and the
//! share of the frame it judged; for each scene family its share of the frame and its VoL; model and total ms) and
//! `thumbs/<folder>__<file>.jpg` (blue = featureless by measured texture, green = water family, red = sky family).
//! `STORYLIGHT_MODELS` finds the models as the app does.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use storylight_library as lib;

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut every, mut max, mut out) = (1usize, usize::MAX, PathBuf::from("sharp-out"));
    let mut folders = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" => out = PathBuf::from(args.next().unwrap()),
            "--every" => every = args.next().unwrap().parse().unwrap(),
            "--max" => max = args.next().unwrap().parse().unwrap(),
            _ => folders.push(PathBuf::from(a)),
        }
    }
    std::fs::create_dir_all(out.join("thumbs")).unwrap();
    let mut csv = String::new();
    let mut header_done = false;
    for folder in &folders {
        let name = folder.file_name().map(|n| n.to_string_lossy().replace([' ', ','], "_")).unwrap_or_default();
        let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file() && lib::is_media_path(p))
            .collect();
        files.sort();
        for f in files.iter().enumerate().filter(|(i, _)| i % every == 0).take(max).map(|(_, f)| f) {
            let t = Instant::now();
            let path = f.to_string_lossy().into_owned();
            let Some((s, picture)) = lib::sharpness_strategies(&path, true) else {
                eprintln!("{}: no reading", f.display());
                continue;
            };
            let total = t.elapsed().as_secs_f32() * 1000.0;
            let file = f.file_name().unwrap().to_string_lossy().into_owned();
            if !header_done {
                csv.push_str("folder,file");
                for (n, _, _) in &s.rows {
                    let _ = write!(csv, ",{n}_overall,{n}_best,{n}_grade,{n}_share");
                }
                for (n, _, _) in &s.families {
                    let _ = write!(csv, ",fam_{n}_share,fam_{n}_vol");
                }
                csv.push_str(",model_ms,total_ms\n");
                header_done = true;
            }
            let _ = write!(csv, "{name},{file}");
            for (_, r, share) in &s.rows {
                match r {
                    Some(r) => {
                        let _ = write!(csv, ",{:.1},{:.1},{:.2},{:.3}", r.overall, r.best_region, lib::sharpness_score(r.best_region), share);
                    }
                    None => {
                        let _ = write!(csv, ",,,,{share:.3}");
                    }
                }
            }
            for (_, share, vol) in &s.families {
                match vol {
                    Some(v) => {
                        let _ = write!(csv, ",{share:.3},{v:.1}");
                    }
                    None => {
                        let _ = write!(csv, ",{share:.3},");
                    }
                }
            }
            let _ = writeln!(csv, ",{:.0},{:.0}", s.model_ms, total);
            if let Some(p) = picture {
                let _ = p.save(out.join("thumbs").join(format!("{name}__{}.jpg", file.trim_end_matches(".CR3").trim_end_matches(".cr3"))));
            }
        }
        std::fs::write(out.join("scores.csv"), &csv).unwrap();
        eprintln!("{}: done", folder.display());
    }
}
