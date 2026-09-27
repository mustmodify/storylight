//! #539: how sharp is the SUBJECT of a frame, against what the score uses today?
//!
//!   STORYLIGHT_MODELS=<models> cargo run -p storylight-library --example subject_sharp_probe -- <out dir> <photo>...
//!
//! Per photo, prints the current score (`best_region`: variance of the Laplacian of the sharpest-but-one of a
//! 6x4 tile grid of the 1000 px preview) next to the same measure taken only inside
//!   - `subject`: the BiRefNet-lite subject mask (slow, 5-15 s; the reference),
//!   - `salient`: the top of a cheap colour-contrast saliency on a 320 px copy (about 10 ms),
//! with each mask's share of the frame, and writes `<out>/<name>.jpg`: the picture with the subject mask in red
//! and the saliency in blue, to look at. Reads photos only. Nothing here changes a score.

use image::{imageops, GrayImage, Rgb, RgbImage};
use storylight_library::ai_mask;

/// Variance of the Laplacian over the pixels where `mask` (same size as `g`) is set; None under 400 pixels.
fn vol_in(g: &GrayImage, mask: &[bool]) -> Option<f64> {
    let (w, h) = (g.width() as i64, g.height() as i64);
    let at = |x: i64, y: i64| g.get_pixel(x as u32, y as u32).0[0] as f64;
    let (mut n, mut mean, mut m2) = (0f64, 0f64, 0f64);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            if !mask[(y * w + x) as usize] {
                continue;
            }
            let lap = 4.0 * at(x, y) - at(x - 1, y) - at(x + 1, y) - at(x, y - 1) - at(x, y + 1);
            n += 1.0;
            let d = lap - mean;
            mean += d / n;
            m2 += d * (lap - mean);
        }
    }
    (n >= 400.0).then(|| m2 / n)
}

/// A cheap saliency on a 320 px copy of `rgb`: the distance of each pixel's colour from the frame's mean colour,
/// smoothed; the top `share` of the pixels are salient. Returned at the size of `size`.
fn salient(rgb: &RgbImage, share: f32, size: (u32, u32)) -> Vec<bool> {
    let small = imageops::resize(rgb, 320, (320.0 * rgb.height() as f32 / rgb.width() as f32).round().max(1.0) as u32, imageops::FilterType::Triangle);
    let blurred = imageops::blur(&small, 3.0);
    let n = (blurred.width() * blurred.height()) as f64;
    let mut mean = [0f64; 3];
    for p in blurred.pixels() {
        for c in 0..3 {
            mean[c] += p.0[c] as f64 / n;
        }
    }
    let dist: Vec<f32> = blurred.pixels().map(|p| (0..3).map(|c| (p.0[c] as f64 - mean[c]).powi(2)).sum::<f64>().sqrt() as f32).collect();
    let mut sorted = dist.clone();
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap());
    let cut = sorted[((sorted.len() as f32 * share) as usize).min(sorted.len() - 1)];
    let low = GrayImage::from_fn(blurred.width(), blurred.height(), |x, y| image::Luma([if dist[(y * blurred.width() + x) as usize] >= cut { 255 } else { 0 }]));
    let up = imageops::resize(&low, size.0, size.1, imageops::FilterType::Triangle);
    up.pixels().map(|p| p.0[0] > 127).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: subject_sharp_probe <out dir> <photo>...");
        std::process::exit(2);
    }
    let out = std::path::PathBuf::from(&args[1]);
    std::fs::create_dir_all(&out).unwrap();
    println!("{:<18} {:>9} | {:>9} {:>6} | {:>9} {:>6}", "frame", "current", "subject", "share", "salient", "share");
    for path in &args[2..] {
        let name = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let current = storylight_library::assess_sharpness(path).map(|s| s.best_region);
        let Ok(picture) = ai_mask::picture(path) else {
            println!("{name:<18} cannot decode");
            continue;
        };
        // the measure's own scale: a 1000 px long side (the thresholds were fitted on 1000 x 1000, so only
        // ratios inside one frame and between frames of one burst mean anything here)
        let scale = 1000.0 / picture.width().max(picture.height()) as f32;
        let (w, h) = (((picture.width() as f32 * scale).round() as u32).max(8), ((picture.height() as f32 * scale).round() as u32).max(8));
        let shown = imageops::resize(&picture, w, h, imageops::FilterType::Triangle);
        let luma = imageops::grayscale(&shown);

        let subject = ai_mask::make(path, "subject").ok().map(|r| {
            let a = GrayImage::from_raw(r.w, r.h, r.alpha).unwrap();
            let up = imageops::resize(&a, w, h, imageops::FilterType::Triangle);
            up.pixels().map(|p| p.0[0] > 127).collect::<Vec<bool>>()
        });
        let sal = salient(&picture, 0.2, (w, h));
        let share = |m: &[bool]| m.iter().filter(|&&b| b).count() as f64 / m.len() as f64 * 100.0;
        let f = |v: Option<f64>| v.map_or("-".to_string(), |x| format!("{x:.1}"));
        println!(
            "{name:<18} {:>9} | {:>9} {:>5.1}% | {:>9} {:>5.1}%",
            f(current),
            f(subject.as_deref().and_then(|m| vol_in(&luma, m))),
            subject.as_deref().map_or(0.0, share),
            f(vol_in(&luma, &sal)),
            share(&sal)
        );
        let mut img = shown.clone();
        for (i, p) in img.pixels_mut().enumerate() {
            let s = subject.as_ref().is_some_and(|m| m[i]);
            let c = sal[i];
            *p = Rgb([
                (p.0[0] as f32 * if s { 0.5 } else { 1.0 } + if s { 120.0 } else { 0.0 }).min(255.0) as u8,
                p.0[1],
                (p.0[2] as f32 * if c { 0.6 } else { 1.0 } + if c { 80.0 } else { 0.0 }).min(255.0) as u8,
            ]);
        }
        img.save(out.join(format!("{name}.jpg"))).unwrap();
    }
}
