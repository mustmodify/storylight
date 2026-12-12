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
//! `--sheets OUT [--settings 22:22,12:6] [--anchors 12 | --anchor-file NAME ...]` contact sheets of the same
//! stacks under each setting.

use std::path::PathBuf;

use storylight_library::{stack_stats_probe, StackingParams};

/// The cap #580 put on a stack, removed by #1026: kept here only to count how many stacks are at or over the old size.
const OLD_CAP: usize = 8;

/// One stack as `stack_stats_probe` returns it: (files, first file, pictures as
/// (path shown, distance to the stack's centroid, distance to the picture before)).
type Stack = (usize, String, Vec<(String, f32, f32)>);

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
fn sheets(folders: &[String], out: &std::path::Path, thresholds: &[(u32, f32)], anchors: usize, anchor_files: &[String]) -> anyhow::Result<()> {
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
        let runs: Vec<Vec<Stack>> = thresholds.iter().map(|(t, n)| stack_stats_probe(dir, *t, Some(*n))).collect();
        // Anchors: pictures that lead a stack of 4 or more under the first threshold.
        let mut cands: Vec<String> = runs[0].iter().filter(|(_, _, r)| r.len() >= 4).map(|(_, _, r)| r[0].0.clone()).collect();
        let mut rng = Lcg(580);
        let mut picked = vec![];
        if anchor_files.is_empty() {
            while picked.len() < anchors && !cands.is_empty() {
                picked.push(cands.swap_remove(rng.next() as usize % cands.len()));
            }
        } else {
            // `--anchor-file NAME`: the stacks holding these named pictures (#1026: look at one stack), not random ones.
            for (_, _, reps) in &runs[0] {
                if let Some(r) = reps.iter().find(|r| anchor_files.iter().any(|f| r.0.to_lowercase().ends_with(&f.to_lowercase()))) {
                    picked.push(r.0.clone());
                }
            }
        }
        picked.sort();
        for ((t, nb), groupings) in thresholds.iter().zip(&runs) {
            let rows: Vec<&Stack> =
                picked.iter().filter_map(|a| groupings.iter().find(|(_, _, r)| r.iter().any(|p| p.0 == *a))).collect();
            let lines: usize = rows.iter().map(|(_, _, r)| r.len().min(PER_ROW * 2).div_ceil(PER_ROW)).sum();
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
                    "{name}: a frame joins a stack within {t} of its centroid or {nb} of the frame before; no cap since #1026. Each row is the stack holding one of {} fixed moments",
                    rows.len()
                ),
            );
            let mut y = 64u32;
            for (_, _, reps) in rows {
                let first_y = y;
                for (i, rep) in reps.iter().take(PER_ROW * 2).enumerate() {
                    let (col, line) = ((i % PER_ROW) as u32, (i / PER_ROW) as u32);
                    if let Ok(jpeg) = storylight_ingest::thumbnail_cached(&rep.0, 256) {
                        if let Ok(img) = image::load_from_memory(&jpeg) {
                            let th = imageops::resize(&img.to_rgb8(), TW - 4, TH, imageops::FilterType::Triangle);
                            let th = if th.width() > TW - 4 { imageops::crop_imm(&th, 0, 0, TW - 4, TH).to_image() } else { th };
                            imageops::overlay(&mut sheet, &th, (LABEL + col * TW) as i64, (y + line * (TH + 6)) as i64);
                        }
                    }
                }
                let n = reps.len();
                let colour = if n >= OLD_CAP { Rgb([255, 90, 90]) } else { Rgb([120, 220, 140]) };
                let rows_here = n.min(PER_ROW * 2).div_ceil(PER_ROW) as u32;
                draw_filled_rect_mut(&mut sheet, Rect::at(4, first_y as i32).of_size(6, rows_here * (TH + 6) - 6), colour);
                draw_text_mut(&mut sheet, colour, 18, first_y as i32 + 8, PxScale::from(54.0), &font, &format!("{n}"));
                draw_text_mut(&mut sheet, Rgb([180, 180, 180]), 18, first_y as i32 + 64, PxScale::from(22.0), &font, "pictures");
                y += rows_here * (TH + 6) + 10;
            }
            let file = out.join(format!("{slug}-centroid-{t}-neighbour-{nb}.jpg"));
            sheet.save(&file)?;
            let sizes: Vec<usize> = picked
                .iter()
                .filter_map(|a| groupings.iter().find(|(_, _, r)| r.iter().any(|p| p.0 == *a)))
                .map(|(_, _, r)| r.len())
                .collect();
            println!("{}  (sizes of the {} stacks: {sizes:?})", file.display(), sizes.len());
        }
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let mut max_distance = StackingParams::default().max_distance;
    let mut sample = 20usize;
    let mut folders: Vec<String> = vec![];
    let mut sheets_out: Option<PathBuf> = None;
    let mut thresholds: Vec<(u32, f32)> = vec![(22, 22.0), (12, 6.0)];
    let mut neighbour: Option<f32> = None;
    let mut anchors = 12usize;
    let mut anchor_files: Vec<String> = vec![];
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
            "--anchor-file" => anchor_files.push(args.next().expect("a file name")),
            _ => folders.push(a),
        }
    }
    let params = StackingParams { max_distance, ..StackingParams::default() };
    println!(
        "join: within {} of the stack's centroid or {} of the frame before (the defaults: {} and 6), no cap (#1026); stacks are compared with the old cap of {OLD_CAP}",
        params.max_distance,
        neighbour.map_or("the default".to_string(), |n| n.to_string()),
        StackingParams::default().max_distance
    );
    if let Some(out) = sheets_out {
        return sheets(&folders, &out, &thresholds, anchors, &anchor_files);
    }

    // (folder, size, per-frame (to centroid, to previous), first frame)
    let mut stacks: Vec<(String, usize, Vec<(f32, f32)>, String)> = vec![];
    for dir in &folders {
        let name = PathBuf::from(dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let groupings: Vec<Stack> = stack_stats_probe(dir, params.max_distance, neighbour);

        // Sizes are in pictures: a bracket (3 raws and a JPG) is one, as the cap counts it.
        let mut hist = [0usize; 14]; // 1..=12, 13+
        let (mut multi, mut at_cap, mut over_cap, mut largest, mut frames) = (0usize, 0usize, 0usize, 0usize, 0usize);
        let mut by_size: Vec<(usize, &str)> = vec![];
        for (files, first, reps) in &groupings {
            let n = reps.len();
            by_size.push((n, first));
            frames += files;
            largest = largest.max(n);
            hist[(n.min(13)) - 1] += 1;
            if n >= 2 {
                multi += 1;
            }
            if n == OLD_CAP {
                at_cap += 1;
            }
            if n > OLD_CAP {
                over_cap += 1;
            }
            if n >= 3 {
                let per: Vec<(f32, f32)> = reps.iter().map(|r| (r.1, r.2)).collect();
                stacks.push((name.clone(), n, per, first.clone()));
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
            "  at the old cap ({OLD_CAP}): {at_cap} = {:.0}% of the stacks of 2 or more; above it: {over_cap}",
            100.0 * at_cap as f64 / multi.max(1) as f64
        );
        by_size.sort_by(|a, b| b.0.cmp(&a.0));
        println!(
            "  over 30 pictures: {}; over 100: {}; the largest five (pictures, first frame): {}",
            by_size.iter().filter(|s| s.0 > 30).count(),
            by_size.iter().filter(|s| s.0 > 100).count(),
            by_size.iter().take(5).map(|(n, f)| format!("{n} {f}")).collect::<Vec<_>>().join("; ")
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
