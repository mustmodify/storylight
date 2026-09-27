//! Make an AI mask of a photo and write what it selected, to look at.
//!
//!   cargo run --release -p storylight-library --example ai_mask_probe -- <photo> <group> <out.png>
//!
//! Writes the picture with the selection shaded red over it. Reads the photo only.

use image::{Rgb, RgbImage};
use storylight_library::ai_mask;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: ai_mask_probe <photo> <group> <out.png>");
        std::process::exit(2);
    }
    let t = std::time::Instant::now();
    let r = match ai_mask::make(&args[1], &args[2]) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("failed: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("{} x {} in {:.2} s; {}", r.w, r.h, t.elapsed().as_secs_f64(), r.source);
    let picture = ai_mask::picture(&args[1]).expect("picture");
    let shown = image::imageops::resize(&picture, r.w, r.h, image::imageops::FilterType::Triangle);
    let mut out = RgbImage::new(r.w, r.h);
    let mut covered = 0f64;
    for (x, y, p) in shown.enumerate_pixels() {
        let a = r.alpha[(y * r.w + x) as usize] as f32 / 255.0;
        covered += a as f64;
        let mix = |c: u8, t: u8| (c as f32 * (1.0 - 0.6 * a) + t as f32 * 0.6 * a) as u8;
        out.put_pixel(x, y, Rgb([mix(p[0], 230), mix(p[1], 20), mix(p[2], 20)]));
    }
    eprintln!("selects {:.0}% of the picture", 100.0 * covered / (r.w * r.h) as f64);
    out.save(&args[3]).expect("save");
}
