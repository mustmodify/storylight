//! HDR #629: the noise matching on every bracket of a folder. For each set the real merge runs
//! (the matching is part of it) and one line says how much noisier than their surround the
//! Base-only shadows were, how noisy after, the worst level and band, and how the strongest edges
//! of the smoothed area fared. The Tech Lead's conditions: ratio to about 1.2 and never under 1,
//! edges within 5% of before, measured on all the Sunrise sets.
//!
//! A measurement tool, no product code; the raws are opened for reading only.
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example hdr_noise_sets -- <folder> [--max <sets>]
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use storylight_ingest::capture;
use storylight_library::brackets;
use storylight_library::rawcheck;
use storylight_pipeline::hdr::{merge_set, Src, NOISE_MATCH_TARGET};
use storylight_pipeline::CancelFlag;

fn load(path: &Path, ev: f64) -> Result<Src, String> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let raw = rawler::decode_file(path).map_err(|e| format!("{name}: {e}"))?;
    if raw.cpp != 1 {
        return Err(format!("{name}: not a Bayer mosaic"));
    }
    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    Ok(Src { name, raw, ev, black, white })
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = PathBuf::from(args.first().ok_or("usage: hdr_noise_sets <folder> [--max <sets>]")?);
    let max: usize = args.iter().position(|a| a == "--max").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(usize::MAX);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("cr3")))
        .collect();
    files.sort();
    let mut evs: BTreeMap<String, (PathBuf, f64)> = BTreeMap::new();
    let mut shots = Vec::new();
    for p in &files {
        let Some(facts) = capture::read_exif(p) else { continue };
        let Some(ev) = rawcheck::ev100(&facts) else { continue };
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        shots.push(brackets::shot_of(&name, facts.captured_at.unwrap_or(0), true, Some(ev), false));
        evs.insert(name, (p.clone(), ev));
    }
    let tags = brackets::detect(&shots, brackets::WINDOW_SECS, brackets::MIN_SPAN_EV);
    let mut sets: BTreeMap<String, Vec<(String, brackets::Role)>> = BTreeMap::new();
    for (name, t) in &tags {
        if t.mergeable() {
            sets.entry(t.id.clone()).or_default().push((name.clone(), t.role));
        }
    }
    println!("{} CR3 files, {} brackets\n", files.len(), sets.len());
    println!("set (first frame)     frames  ghost%  base-only  ratio before -> after (Base-only, sample-weighted)  worst after  lowest after  crisp   seconds");
    let (mut worst_after, mut lowest_after, mut worst_crisp) = (0f32, f32::MAX, f32::MAX);
    let mut done = 0;
    let only = args.iter().position(|a| a == "--only").and_then(|i| args.get(i + 1)).cloned();
    for (id, members) in sets.iter().filter(|(id, _)| only.as_ref().map_or(true, |o| id.contains(o.as_str()))).take(max) {
        let mut members = members.clone();
        members.sort_by_key(|(_, r)| *r != brackets::Role::Base);
        let t = Instant::now();
        let frames: Result<Vec<Src>, String> = members.iter().map(|(n, _)| load(&evs[n].0, evs[n].1)).collect();
        let frames = match frames {
            Ok(f) => f,
            Err(e) => {
                println!("{id:<20}  skipped: {e}");
                continue;
            }
        };
        let n = frames.len();
        let run = merge_set(frames, 0, true, &CancelFlag::default(), &mut |_, _| {}).map_err(|e| format!("{e:#}"))?;
        let m = &run.noise_match;
        let ghost = run.ghost_area.iter().cloned().fold(0.0f64, f64::max) * 100.0;
        let base0: Vec<_> = m.bins.iter().filter(|b| b.band == 0).collect();
        let weight: f32 = base0.iter().map(|b| b.samples as f32).sum();
        let mean = |f: &dyn Fn(&&storylight_pipeline::hdr::BinMatch) -> f32| if weight > 0.0 { base0.iter().map(|b| f(b) * b.samples as f32).sum::<f32>() / weight } else { f32::NAN };
        let (before, after) = (mean(&|b| b.ratio_before), mean(&|b| b.ratio_after));
        let worst = m.bins.iter().filter(|b| b.alpha > 0.0).map(|b| b.ratio_after).fold(f32::NAN, f32::max);
        let lowest = m.bins.iter().filter(|b| b.alpha > 0.0).map(|b| b.ratio_after).fold(f32::NAN, f32::min);
        if !worst.is_nan() {
            worst_after = worst_after.max(worst);
        }
        if !lowest.is_nan() {
            lowest_after = lowest_after.min(lowest);
        }
        if m.edge_before > 0.0 {
            worst_crisp = worst_crisp.min(m.crispness());
        }
        done += 1;
        if args.iter().any(|a| a == "--detail") {
            for b in &m.bins {
                println!("    stop {:>3} band {}  samples {:>6}  ratio {:>5.2} -> {:>5.2}  alpha {:.2}", b.stop, b.band, b.samples, b.ratio_before, b.ratio_after, b.alpha);
            }
        }
        println!(
            "{id:<20}  {n:>6}  {ghost:>5.1}  {:>9}  {before:>6.2} -> {after:<6.2} {:>40} {worst:>11.2}  {lowest:>12.2}  {:>5.2}  {:>6.1}",
            m.quads,
            if base0.is_empty() { "(nothing to match)" } else { "" },
            m.crispness(),
            t.elapsed().as_secs_f64()
        );
    }
    println!("\n{done} sets: highest ratio left {worst_after:.2} (target {NOISE_MATCH_TARGET}), lowest ratio where smoothed {lowest_after:.2} (never under 1), weakest crispness {worst_crisp:.3} (at least 0.95)");
    Ok(())
}
