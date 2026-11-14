//! #193, measure first: the `flat` / `high-contrast` tags read the standard deviation of brightness (`luma_std`, below 40 and above 75), while the contrast
//! grade reads the 5-to-95 percent spread (`luma_spread`). Over a folder of frames, from the same 320 px thumbnail the analysis record measures, this prints
//! the distribution of both, today's tag counts, the frames tagged flat that still grade well (the contradiction), and the thresholds on the spread that keep
//! the tagged share the same. With `--examples <dir>` it also writes the 320 px thumbnail of the 6 frames each side of each cut (by spread). With `--csv <file>` it writes `file,luma_std,luma_spread,today` for every frame; reads the files only.
//!
//! Usage: `cargo run -p storylight-library --release --example contrast_tags_probe -- [--every K] [--csv out.csv] <dir> [<dir> ...]`
use std::path::PathBuf;

use storylight_library::{analyze_image, tags_from_stats};

fn pct(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut every, mut csv, mut examples) = (1usize, None, None);
    let mut dirs = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--every" => every = args.next().unwrap().parse().unwrap(),
            "--csv" => csv = args.next(),
            "--examples" => examples = args.next(),
            _ => dirs.push(a),
        }
    }
    assert!(!dirs.is_empty(), "usage: contrast_tags_probe [--every K] [--csv out.csv] <dir> [<dir> ...]");
    let mut rows: Vec<(String, f64, f64, &'static str)> = Vec::new();
    for dir in &dirs {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .expect("read_dir")
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()).map_or(false, |e| matches!(e.to_ascii_lowercase().as_str(), "cr3" | "cr2" | "jpg" | "jpeg" | "nef" | "arw" | "dng")))
            .collect();
        files.sort();
        for p in files.iter().step_by(every) {
            let name = p.to_string_lossy().to_string();
            let Some(s) = analyze_image(&name) else { continue };
            let tags = tags_from_stats(&s);
            let today = if tags.iter().any(|t| t == "flat") { "flat" } else if tags.iter().any(|t| t == "high-contrast") { "high-contrast" } else { "" };
            rows.push((name, s.luma_std, s.luma_spread, today));
        }
    }
    let n = rows.len();
    println!("{n} frames");
    let mut stds: Vec<f64> = rows.iter().map(|r| r.1).collect();
    let mut spreads: Vec<f64> = rows.iter().map(|r| r.2).collect();
    stds.sort_by(f64::total_cmp);
    spreads.sort_by(f64::total_cmp);
    for (what, v) in [("luma_std", &stds), ("luma_spread", &spreads)] {
        println!("{what:<12} p5 {:.0}  p10 {:.0}  p25 {:.0}  p50 {:.0}  p75 {:.0}  p90 {:.0}  p95 {:.0}", pct(v, 0.05), pct(v, 0.10), pct(v, 0.25), pct(v, 0.50), pct(v, 0.75), pct(v, 0.90), pct(v, 0.95));
    }
    let flat = rows.iter().filter(|r| r.3 == "flat").count();
    let high = rows.iter().filter(|r| r.3 == "high-contrast").count();
    println!("today: flat {flat} ({:.1}%), high-contrast {high} ({:.1}%)", 100.0 * flat as f64 / n as f64, 100.0 * high as f64 / n as f64);
    // the thresholds on the spread that keep the same count tagged
    let low_cut = pct(&spreads, flat as f64 / n as f64);
    let high_cut = pct(&spreads, 1.0 - high as f64 / n as f64);
    println!("the spread that tags the same count: flat below {low_cut:.0}, high-contrast above {high_cut:.0}");
    // the grade's own contradiction: a frame today's tag calls flat that has a wide spread (the contrast grade reads the spread)
    let wide_flat = rows.iter().filter(|r| r.3 == "flat" && r.2 >= low_cut + 20.0).count();
    let narrow_high = rows.iter().filter(|r| r.3 == "high-contrast" && r.2 <= high_cut - 20.0).count();
    println!("today's flat with a spread 20 above that cut: {wide_flat}; today's high-contrast with a spread 20 below that cut: {narrow_high}");
    // how many frames change tag with the new cut
    let new_tag = |sp: f64| if sp < low_cut { "flat" } else if sp > high_cut { "high-contrast" } else { "" };
    let changed = rows.iter().filter(|r| new_tag(r.2) != r.3).count();
    println!("frames whose tag changes with those cuts: {changed} ({:.1}%)", 100.0 * changed as f64 / n as f64);
    if let Some(dir) = examples {
        std::fs::create_dir_all(&dir).expect("examples dir");
        let mut by_spread: Vec<&(String, f64, f64, &'static str)> = rows.iter().collect();
        by_spread.sort_by(|a, b| a.2.total_cmp(&b.2));
        for (label, cut) in [("flat", low_cut), ("high", high_cut)] {
            let at = by_spread.partition_point(|r| r.2 < cut);
            for (side, range) in [("below", at.saturating_sub(6)..at), ("above", at..(at + 6).min(by_spread.len()))] {
                for r in &by_spread[range] {
                    let name = std::path::Path::new(&r.0).file_stem().unwrap().to_string_lossy().to_string();
                    if let Ok(j) = storylight_ingest::thumbnail_jpeg(&r.0, 320) {
                        let f = format!("{label}-cut{cut:.0}-{side}-spread{:03.0}-std{:02.0}-today-{}-{name}.jpg", r.2, r.1, if r.3.is_empty() { "none" } else { r.3 });
                        std::fs::write(std::path::Path::new(&dir).join(f), j).expect("write thumb");
                    }
                }
            }
        }
        println!("wrote the example thumbnails to {dir}");
    }
    if let Some(out) = csv {
        let mut s = String::from("file,luma_std,luma_spread,today\n");
        for r in &rows {
            s.push_str(&format!("\"{}\",{:.1},{:.1},{}\n", r.0, r.1, r.2, r.3));
        }
        std::fs::write(&out, s).expect("write csv");
        println!("wrote {out}");
    }
}
