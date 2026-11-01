//! Compare what is measured from a frame's 320 px thumbnail made two ways, over
//! the first N CR3s of a folder (by name): from the full-size embedded preview,
//! as `thumbnail_jpeg` made it before #222 and as the analysis decode still
//! makes it, and from `thumbnail_jpeg` as it is now (a CR3's PRVW JPEG).
//! Prints, for the tone measurement (`ImageStats`), the largest and the median
//! difference per field, and how many frames change a develop-state tag or move
//! a rank sub-score by more than 0.02; for the grouping signature, the dhash
//! Hamming distance, the mean colour-grid difference and the grouping distance
//! between the two, against the grouping thresholds. Reads the files only; no
//! cache is written.
//!
//! Usage: `cargo run -p storylight-library --release --example thumb_tone_compare -- <dir> [n=50]`

use storylight_library::{rubric, tags_from_stats, tone, StackingParams, ImageStats};

fn fields(s: &ImageStats) -> [(&'static str, f64); 12] {
    [
        ("luma_mean", s.luma_mean),
        ("luma_std", s.luma_std),
        ("luma_spread", s.luma_spread),
        ("clip_low", s.clip_low),
        ("clip_high", s.clip_high),
        ("dark_frac", s.dark_frac),
        ("bright_frac", s.bright_frac),
        ("chroma_mean", s.chroma_mean),
        ("colourfulness", s.colourfulness),
        ("r_mean", s.r_mean),
        ("g_mean", s.g_mean),
        ("b_mean", s.b_mean),
    ]
}

/// A copy of the library's private `signature` (lib.rs): 64-bit dhash of a
/// 9x8 luma image, and the mean RGB of a 4x4 grid. Keep it in step.
fn signature(thumb_jpeg: &[u8]) -> Option<(u64, [u8; 48])> {
    let img = image::load_from_memory(thumb_jpeg).ok()?;
    let small = img.resize_exact(9, 8, image::imageops::FilterType::Triangle).to_luma8();
    let mut dhash = 0u64;
    for y in 0..8u32 {
        for x in 0..8u32 {
            if small.get_pixel(x, y).0[0] > small.get_pixel(x + 1, y).0[0] {
                dhash |= 1 << (y * 8 + x);
            }
        }
    }
    let grid = img.resize_exact(4, 4, image::imageops::FilterType::Triangle).to_rgb8();
    let mut color = [0u8; 48];
    for (i, px) in grid.pixels().enumerate() {
        color[i * 3..i * 3 + 3].copy_from_slice(&px.0);
    }
    Some((dhash, color))
}

/// The dhash Hamming distance, the mean colour-grid difference (0..255 levels),
/// and the library's private `distance` from them (lib.rs; 0..64). Keep it in step.
fn distances(a: &(u64, [u8; 48]), b: &(u64, [u8; 48])) -> (u32, f32, f32) {
    let ham = (a.0 ^ b.0).count_ones();
    let mean = a.1.iter().zip(b.1.iter()).map(|(x, y)| x.abs_diff(*y) as u32).sum::<u32>() as f32 / 48.0;
    (ham, mean, 64.0 * (0.6 * ham as f32 / 64.0 + 0.4 * (mean / 40.0).min(1.0)))
}

fn max_median(v: &mut [f64]) -> (f64, f64) {
    v.sort_by(f64::total_cmp);
    (v[v.len() - 1], v[v.len() / 2])
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: thumb_tone_compare <dir> [n]");
    let n: usize = args.next().map(|s| s.parse().expect("n is a number")).unwrap_or(50);
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("read_dir")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cr3")))
        .collect();
    files.sort();
    files.truncate(n);

    let mut diffs: Vec<Vec<f64>> = vec![Vec::new(); 12];
    let (mut hams, mut colours, mut dists) = (Vec::new(), Vec::new(), Vec::new());
    let (mut frames, mut tag_changes, mut score_moves) = (0, 0, 0);
    for p in &files {
        let path = p.to_string_lossy();
        let full = rawler::analyze::extract_thumbnail_pixels(p, &Default::default())
            .ok()
            .and_then(|i| storylight_ingest::thumbnail_jpeg_from_rgb(&path, i.into_rgb8(), 320).ok());
        let now = storylight_ingest::thumbnail_jpeg(&path, 320).ok();
        let (Some(full), Some(now)) = (full, now) else {
            println!("SKIP {path}: a thumbnail failed");
            continue;
        };
        let (Some(a), Some(b), Some(sa), Some(sb)) = (tone::measure(&full), tone::measure(&now), signature(&full), signature(&now))
        else {
            println!("SKIP {path}: a thumbnail didn't decode");
            continue;
        };
        frames += 1;
        for (i, ((_, x), (_, y))) in fields(&a).iter().zip(fields(&b).iter()).enumerate() {
            diffs[i].push((x - y).abs());
        }
        let name = p.file_name().unwrap().to_string_lossy();
        let (ta, tb) = (tags_from_stats(&a), tags_from_stats(&b));
        if ta != tb {
            tag_changes += 1;
            println!("tags {name}: {ta:?} -> {tb:?}");
        }
        let (ra, rb) = (rubric::tone::sub_scores(&a), rubric::tone::sub_scores(&b));
        if (ra.0 - rb.0).abs().max((ra.1 - rb.1).abs()).max((ra.2 - rb.2).abs()) > 0.02 {
            score_moves += 1;
            println!("scores {name}: {ra:?} -> {rb:?}");
        }
        let (ham, colour, dist) = distances(&sa, &sb);
        hams.push(ham as f64);
        colours.push(colour as f64);
        dists.push(dist as f64);
    }
    if frames == 0 {
        println!("no frames compared");
        return;
    }
    println!("{frames} frames; field: max / median |full-size thumb - thumbnail_jpeg|");
    let names = fields(&ImageStats::default());
    for (i, d) in diffs.iter_mut().enumerate() {
        let (max, median) = max_median(d);
        println!("  {:14} {max:.4} / {median:.4}", names[i].0);
    }
    println!("frames whose develop-state tags change: {tag_changes}; whose rank sub-scores move > 0.02: {score_moves}");
    let ((hm, hd), (cm, cd), (dm, dd)) = (max_median(&mut hams), max_median(&mut colours), max_median(&mut dists));
    println!("signature, max / median: dhash Hamming {hm:.0} / {hd:.0} of 64; colour grid {cm:.2} / {cd:.2} levels");
    println!(
        "  grouping distance {dm:.2} / {dd:.2} of 64 (joins at <= {}, identical at <= 4)",
        StackingParams::default().max_distance
    );
}
