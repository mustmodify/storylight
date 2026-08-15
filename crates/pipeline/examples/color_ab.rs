//! Render one raw twice — uncorrected vs the camera's colour profile — and
//! write a side-by-side JPEG so the change can actually be looked at.
//!
//!   cargo run -p storylight-pipeline --example color_ab -- <file.cr3> [out.jpg]
//!
//! Uses the CPU path (`demosaic_half_with`), which shares `ColorProfile::apply`
//! with the shader, so what this shows is what Develop shows.

use anyhow::Result;
use storylight_pipeline::color::{camera_neutral, ColorProfile};
use storylight_pipeline::demosaic_half_with;

/// Linear to sRGB-encoded 8-bit, matching display.wgsl's gamma step.
fn encode(v: f32) -> u8 {
    (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8
}

fn main() -> Result<()> {
    let path = std::env::args().nth(1).expect("usage: color_ab <raw> [out.jpg]");
    let out_path = std::env::args().nth(2).unwrap_or_else(|| "color_ab.jpg".into());

    let raw = rawler::decode_file(std::path::Path::new(&path))?;
    let profile = camera_neutral(&raw);
    println!("camera:  {} {}", raw.clean_make, raw.clean_model);
    println!("profile: {}", profile.name);
    println!("illuminants available: {:?}", raw.color_matrix.keys().collect::<Vec<_>>());
    println!("matrix:  {:?}", profile.cam_to_srgb);
    for (i, row) in profile.cam_to_srgb.iter().enumerate() {
        println!("  row {i} sums to {:.4}", row.iter().sum::<f32>());
    }

    let (before, w, h) = demosaic_half_with(&raw, &ColorProfile::passthrough())?;
    let (after, _, _) = demosaic_half_with(&raw, &profile)?;

    // Downscale for a readable side-by-side, then stitch with a divider.
    let step = ((w / 700).max(1)) as usize;
    let (sw, sh) = ((w as usize).div_ceil(step), (h as usize).div_ceil(step));
    let gap = 8usize;
    let mut img = image::RgbImage::from_pixel(
        (sw * 2 + gap) as u32,
        sh as u32,
        image::Rgb([20, 20, 22]),
    );
    for (pane, src) in [(0usize, &before), (sw + gap, &after)] {
        for y in 0..sh {
            for x in 0..sw {
                let i = ((y * step) * w as usize + x * step) * 3;
                if i + 2 >= src.len() {
                    continue;
                }
                img.put_pixel(
                    (pane + x) as u32,
                    y as u32,
                    image::Rgb([encode(src[i]), encode(src[i + 1]), encode(src[i + 2])]),
                );
            }
        }
    }
    img.save(&out_path)?;
    println!("\nwrote {out_path}  (left = uncorrected, right = camera profile)");

    // A neutral probe: average the middle of the frame both ways. If the
    // profile is sane the right-hand numbers should be closer together than
    // the left-hand ones on a roughly neutral subject.
    let mut probe = |v: &Vec<f32>, label: &str| {
        let (mut r, mut g, mut b, mut n) = (0.0f64, 0.0f64, 0.0f64, 0usize);
        for y in (sh / 3)..(2 * sh / 3) {
            for x in (sw / 3)..(2 * sw / 3) {
                let i = ((y * step) * w as usize + x * step) * 3;
                if i + 2 >= v.len() {
                    continue;
                }
                r += v[i] as f64;
                g += v[i + 1] as f64;
                b += v[i + 2] as f64;
                n += 1;
            }
        }
        let n = n.max(1) as f64;
        println!("{label:12} mean linear R/G/B = {:.4} {:.4} {:.4}   R/G={:.3} B/G={:.3}",
            r / n, g / n, b / n, (r / n) / (g / n).max(1e-6), (b / n) / (g / n).max(1e-6));
    };
    probe(&before, "uncorrected");
    probe(&after, "profiled");
    Ok(())
}
