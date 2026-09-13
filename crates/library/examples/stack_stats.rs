//! How tight are the stacks? For TODO #580 (JW 2026-09-12: stacks must be VERY
//! similar; the 12-frame cap acts as a chunk size, so stacks come out as runs of
//! 12). A measurement tool, no product code: every folder is opened for reading
//! only (fingerprints come from, and go to, the signature cache, as a scan's do).
//!
//! For each folder: the stack-size histogram under the clustering as it is, how
//! many stacks sit at the cap, and then, over all the folders, 20 stacks drawn at
//! random (a fixed seed): each frame's distance to its stack's centroid and to the
//! frame before it, on the 0..64 scale the join threshold is in.
//!
//! `cargo run -p storylight-library --example stack_stats -- [--max-distance N] [--neighbour N] [--sample 20] FOLDER...`
//! (before #580 stacks were `--max-distance 22 --neighbour 22`), and with
//! `--sheets OUT [--settings 22:22,12:6] [--anchors 12]` contact sheets of the same
//! stacks under each setting.

use std::path::PathBuf;

use rayon::prelude::*;
use storylight_library::{
    centroid, cluster_with_reps, cluster_with_reps_at, distance, fingerprint_one, Frame, GroupingParams, Signature, MAX_STACK,
};

fn is_media(p: &std::path::Path) -> bool {
    storylight_ingest::is_media_path(p)
}

/// The same tiny generator everywhere, so a sample is the same sample next time.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

fn load_font() -> anyhow::Result<ab_glyph::FontVec> {
    for p in ["C:\\Windows\\Fonts\\segoeui.ttf", "C:\\Windows\\Fonts\\arial.ttf"] {
        if let Ok(bytes) = std::fs::read(p) {
            if let Ok(f) = ab_glyph::FontVec::try_from_vec(bytes) {
                return Ok(f);
            }
        }
    }
    anyhow::bail!("no system font found")
}

/// Contact sheets for `--sheets OUT`: for each folder and each setting in
/// `--settings` (`threshold:neighbour,...`), one JPEG of the same `--anchors`
/// stacks, drawn as the stack that holds each anchor picture under that setting: a
/// row of its pictures (a bracket shown by its Base frame), the stack's size in
/// pictures printed in front, in red when it sits at the cap. The anchors are
/// drawn once, at random, from the stacks of 4 or more pictures under the first
/// setting, so the sheets of one folder show the same moments and how each setting
/// cuts them.
fn sheets(folders: &[String], out: &std::path::Path, thresholds: &[(u32, f32)], anchors: usize) -> anyhow::Result<()> {
    use ab_glyph::PxScale;
    use image::{imageops, Rgb, RgbImage};
    use imageproc::drawing::{draw_filled_rect_mut, draw_text_mut};
    use imageproc::rect::Rect;

    const TH: u32 = 112; // thumbnail height
    const TW: u32 = 168; // thumbnail slot width
    const PER_ROW: usize = 14;
    const LABEL: u32 = 150;
    std::fs::create_dir_all(out)?;
    let font = load_font()?;
    for dir in folders {
        let name = PathBuf::from(dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let slug: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let paths: Vec<PathBuf> = walkdir::WalkDir::new(dir)
            .max_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && is_media(e.path()))
            .map(|e| e.into_path())
            .collect();
        let items: Vec<(Frame, Signature)> = paths.par_iter().filter_map(fingerprint_one).collect();
        let runs: Vec<_> = thresholds
            .iter()
            .map(|(t, n)| cluster_with_reps_at(dir, items.clone(), &GroupingParams { max_distance: *t, ..GroupingParams::default() }, *n))
            .collect();
        // Anchors: pictures that lead a stack of 4 or more under the first threshold.
        let mut cands: Vec<String> = runs[0].iter().filter(|(_, r)| r.len() >= 4).map(|(_, r)| r[0].path.clone()).collect();
        let mut rng = Lcg(580);
        let mut picked = vec![];
        while picked.len() < anchors && !cands.is_empty() {
            picked.push(cands.swap_remove(rng.next() as usize % cands.len()));
        }
        picked.sort();
        for ((t, nb), groupings) in thresholds.iter().zip(&runs) {
            let rows: Vec<&(storylight_library::Grouping, Vec<storylight_library::PictureRep>)> = picked
                .iter()
                .filter_map(|a| groupings.iter().find(|(_, r)| r.iter().any(|p| p.path == *a)))
                .collect();
            let lines: usize = rows.iter().map(|(_, r)| r.len().min(PER_ROW * 2).div_ceil(PER_ROW)).sum();
            let (w, h) = (LABEL + PER_ROW as u32 * TW, 70 + lines as u32 * (TH + 6) + rows.len() as u32 * 10);
            let mut sheet = RgbImage::from_pixel(w, h, Rgb([24, 24, 24]));
            draw_text_mut(
                &mut sheet,
                Rgb([230, 230, 230]),
                10,
                10,
                PxScale::from(34.0),
                &font,
                &format!(
                    "{name}: a frame joins a stack within {t} of its centroid or {nb} of the frame before; cap {MAX_STACK} pictures. Each row is the stack holding one of {} fixed moments",
                    rows.len()
                ),
            );
            let mut y = 64u32;
            for (_, reps) in rows {
                let first_y = y;
                for (i, rep) in reps.iter().take(PER_ROW * 2).enumerate() {
                    let (col, line) = ((i % PER_ROW) as u32, (i / PER_ROW) as u32);
                    if let Ok(jpeg) = storylight_ingest::thumbnail_cached(&rep.path, 256) {
                        if let Ok(img) = image::load_from_memory(&jpeg) {
                            let th = imageops::resize(&img.to_rgb8(), TW - 4, TH, imageops::FilterType::Triangle);
                            let th = if th.width() > TW - 4 { imageops::crop_imm(&th, 0, 0, TW - 4, TH).to_image() } else { th };
                            imageops::overlay(&mut sheet, &th, (LABEL + col * TW) as i64, (y + line * (TH + 6)) as i64);
                        }
                    }
                }
                let n = reps.len();
                let colour = if n >= MAX_STACK { Rgb([255, 90, 90]) } else { Rgb([120, 220, 140]) };
                let rows_here = n.min(PER_ROW * 2).div_ceil(PER_ROW) as u32;
                draw_filled_rect_mut(&mut sheet, Rect::at(4, first_y as i32).of_size(6, rows_here * (TH + 6) - 6), colour);
                draw_text_mut(&mut sheet, colour, 18, first_y as i32 + 8, PxScale::from(54.0), &font, &format!("{n}"));
                draw_text_mut(&mut sheet, Rgb([180, 180, 180]), 18, first_y as i32 + 64, PxScale::from(22.0), &font, "pictures");
                y += rows_here * (TH + 6) + 10;
            }
            let file = out.join(format!("{slug}-centroid-{t}-neighbour-{nb}.jpg"));
            sheet.save(&file)?;
            let sizes: Vec<usize> = picked.iter().filter_map(|a| groupings.iter().find(|(_, r)| r.iter().any(|p| p.path == *a))).map(|(_, r)| r.len()).collect();
            println!("{}  (sizes of the {} stacks: {sizes:?})", file.display(), sizes.len());
        }
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let mut max_distance = GroupingParams::default().max_distance;
    let mut sample = 20usize;
    let mut folders: Vec<String> = vec![];
    let mut sheets_out: Option<PathBuf> = None;
    let mut thresholds: Vec<(u32, f32)> = vec![(22, 22.0), (12, 6.0)];
    let mut neighbour: Option<f32> = None;
    let mut anchors = 12usize;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--max-distance" => max_distance = args.next().expect("a number").parse()?,
            "--sample" => sample = args.next().expect("a number").parse()?,
            "--sheets" => sheets_out = Some(args.next().expect("a folder").into()),
            "--neighbour" => neighbour = Some(args.next().expect("a number").parse()?),
            "--settings" => {
                thresholds = args
                    .next()
                    .expect("22:22,12:6")
                    .split(',')
                    .map(|s| {
                        let (t, n) = s.split_once(':').expect("threshold:neighbour");
                        (t.parse().expect("a number"), n.parse().expect("a number"))
                    })
                    .collect()
            }
            "--anchors" => anchors = args.next().expect("a number").parse()?,
            _ => folders.push(a),
        }
    }
    let params = GroupingParams { max_distance, ..GroupingParams::default() };
    println!(
        "join: within {} of the stack's centroid or {} of the frame before (the defaults: {} and 6), cap {MAX_STACK}, identical 4",
        params.max_distance,
        neighbour.map_or("the default".to_string(), |n| n.to_string()),
        GroupingParams::default().max_distance
    );
    if let Some(out) = sheets_out {
        return sheets(&folders, &out, &thresholds, anchors);
    }

    // (folder, size, per-frame (to centroid, to previous), first frame)
    let mut stacks: Vec<(String, usize, Vec<(f32, f32)>, String)> = vec![];
    for dir in &folders {
        let name = PathBuf::from(dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let paths: Vec<PathBuf> = walkdir::WalkDir::new(dir)
            .max_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && is_media(e.path()))
            .map(|e| e.into_path())
            .collect();
        let items: Vec<(Frame, Signature)> = paths.par_iter().filter_map(fingerprint_one).collect();
        let groupings = match neighbour {
            Some(n) => cluster_with_reps_at(dir, items, &params, n),
            None => cluster_with_reps(dir, items, &params),
        };

        // Sizes are in pictures: a bracket (3 raws and a JPG) is one, as the cap counts it.
        let mut hist = [0usize; 14]; // 1..=12, 13+
        let (mut multi, mut at_cap, mut over_cap, mut largest, mut frames) = (0usize, 0usize, 0usize, 0usize, 0usize);
        for (g, reps) in &groupings {
            let n = reps.len();
            frames += g.frames.len();
            largest = largest.max(n);
            hist[(n.min(13)) - 1] += 1;
            if n >= 2 {
                multi += 1;
            }
            if n == MAX_STACK {
                at_cap += 1;
            }
            if n > MAX_STACK {
                over_cap += 1;
            }
            if n >= 3 {
                let sigs: Vec<Signature> = reps.iter().map(|r| r.sig).collect();
                let c = centroid(&sigs);
                let per: Vec<(f32, f32)> = sigs
                    .iter()
                    .enumerate()
                    .map(|(i, s)| (distance(&c, s), if i == 0 { 0.0 } else { distance(&sigs[i - 1], s) }))
                    .collect();
                stacks.push((name.clone(), n, per, g.frames[0].filename.clone()));
            }
        }
        println!("\n{name}: {frames} frames, {} groupings, {multi} stacks of 2 or more pictures, largest {largest} pictures", groupings.len());
        println!(
            "  sizes: {}",
            hist.iter()
                .enumerate()
                .filter(|(_, n)| **n > 0)
                .map(|(i, n)| format!("{}{}:{n}", i + 1, if i == 13 - 1 { "+" } else { "" }))
                .collect::<Vec<_>>()
                .join(" ")
        );
        println!(
            "  at the cap ({MAX_STACK}): {at_cap} = {:.0}% of the stacks of 2 or more; above it (true duplicates): {over_cap}",
            100.0 * at_cap as f64 / multi.max(1) as f64
        );
    }

    println!("\n{sample} random stacks of 3 or more frames (distance to centroid / to the frame before, max and mean):");
    println!("{:<34} {:<14} {:>4}  {:>14}  {:>14}", "collection", "first frame", "n", "to centroid", "to previous");
    let mut rng = Lcg(580);
    let mut pool: Vec<usize> = (0..stacks.len()).collect();
    for _ in 0..sample.min(pool.len()) {
        let at = pool.swap_remove(rng.next() as usize % pool.len());
        let (name, n, per, first) = &stacks[at];
        let stat = |f: fn(&(f32, f32)) -> f32, skip: usize| {
            let v: Vec<f32> = per.iter().skip(skip).map(f).collect();
            (v.iter().cloned().fold(0.0, f32::max), v.iter().sum::<f32>() / v.len().max(1) as f32)
        };
        let (cm, ca) = stat(|p| p.0, 0);
        let (pm, pa) = stat(|p| p.1, 1);
        println!("{:<34} {first:<14} {n:>4}  {cm:>6.1} / {ca:>5.1}  {pm:>6.1} / {pa:>5.1}", name.chars().take(34).collect::<String>());
    }
    Ok(())
}
