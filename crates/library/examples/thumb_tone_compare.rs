//! Compare the tone measurement (`ImageStats`) of a frame's 320 px thumbnail
//! made two ways, over the first N CR3s of a folder (by name): from the
//! full-size embedded preview, as `thumbnail_jpeg` made it before #222 and as
//! the analysis decode still makes it, and from `thumbnail_jpeg` as it is now
//! (a CR3's PRVW JPEG). Prints, per field, the largest and the median
//! difference, and how many frames change a develop-state tag or move a rank
//! sub-score by more than 0.02. Reads the files only; no cache is written.
//!
//! Usage: `cargo run -p storylight-library --release --example thumb_tone_compare -- <dir> [n=50]`

use storylight_library::{rubric, tags_from_stats, tone, ImageStats};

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
    let (mut frames, mut tag_changes, mut score_moves) = (0, 0, 0);
    for p in &files {
        let path = p.to_string_lossy();
        let full = rawler::analyze::extract_thumbnail_pixels(p, &Default::default())
            .ok()
            .and_then(|i| storylight_ingest::thumbnail_jpeg_from_rgb(&path, i.into_rgb8(), 320).ok())
            .and_then(|j| tone::measure(&j));
        let now = storylight_ingest::thumbnail_jpeg(&path, 320).ok().and_then(|j| tone::measure(&j));
        let (Some(a), Some(b)) = (full, now) else {
            println!("SKIP {path}: a thumbnail failed");
            continue;
        };
        frames += 1;
        for (i, ((_, x), (_, y))) in fields(&a).iter().zip(fields(&b).iter()).enumerate() {
            diffs[i].push((x - y).abs());
        }
        let (ta, tb) = (tags_from_stats(&a), tags_from_stats(&b));
        if ta != tb {
            tag_changes += 1;
            println!("tags {}: {ta:?} -> {tb:?}", p.file_name().unwrap().to_string_lossy());
        }
        let (sa, sb) = (rubric::tone::sub_scores(&a), rubric::tone::sub_scores(&b));
        let moved = (sa.0 - sb.0).abs().max((sa.1 - sb.1).abs()).max((sa.2 - sb.2).abs());
        if moved > 0.02 {
            score_moves += 1;
            println!("scores {}: {sa:?} -> {sb:?}", p.file_name().unwrap().to_string_lossy());
        }
    }
    println!("{frames} frames; field: max / median |full-size thumb - thumbnail_jpeg|");
    let names = fields(&ImageStats::default());
    for (i, d) in diffs.iter_mut().enumerate() {
        if d.is_empty() {
            continue;
        }
        d.sort_by(f64::total_cmp);
        println!("  {:14} {:.4} / {:.4}", names[i].0, d[d.len() - 1], d[d.len() / 2]);
    }
    println!("frames whose develop-state tags change: {tag_changes}; whose rank sub-scores move > 0.02: {score_moves}");
}
