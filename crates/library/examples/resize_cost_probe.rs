//! #369: what the separate full-resolution shrinks of a frame's measure cost, and what an integer box average first
//! would cost instead. Read only. Times only (the values differ between the two ways, which is why the shared
//! downscale is a threshold re-fit, not a refactor).
//!
//!   cargo run -p storylight-library --example resize_cost_probe --release -- <photo>...

use image::imageops::{self, FilterType};
use std::time::Instant;

fn med(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}
fn t<T>(mut f: impl FnMut() -> T) -> f64 {
    med((0..5).map(|_| {
        let s = Instant::now();
        std::hint::black_box(f());
        s.elapsed().as_secs_f64() * 1000.0
    }).collect())
}

/// `img` shrunk by the whole factor `k` (each output pixel the mean of a k x k block), as subjects.rs does.
fn box_down(img: &image::RgbImage, k: u32) -> image::RgbImage {
    let (w, h) = (img.width() / k, img.height() / k);
    let mut out = image::RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let mut s = [0u32; 3];
            for dy in 0..k {
                for dx in 0..k {
                    let p = img.get_pixel(x * k + dx, y * k + dy).0;
                    for c in 0..3 {
                        s[c] += p[c] as u32;
                    }
                }
            }
            let n = k * k;
            out.put_pixel(x, y, image::Rgb([(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8]));
        }
    }
    out
}

fn main() {
    for p in std::env::args().skip(1) {
        let rgb = storylight_ingest::preview_rgb_full(&p).expect("preview");
        println!("{p}: {}x{}", rgb.width(), rgb.height());
        let luma = imageops::grayscale(&rgb);
        println!("  luma (full)                          {:>7.0} ms", t(|| imageops::grayscale(&rgb)));
        println!("  luma -> 1000x1000 Triangle (sharp)   {:>7.0} ms", t(|| imageops::resize(&luma, 1000, 1000, FilterType::Triangle)));
        println!("  rgb  -> 512x512 Triangle   (blown)   {:>7.0} ms", t(|| imageops::resize(&rgb, 512, 512, FilterType::Triangle)));
        println!("  box_down /4 (2048 wide)              {:>7.0} ms", t(|| box_down(&rgb, 4)));
        let b = box_down(&rgb, 4);
        println!("  ... then 512x512 Triangle            {:>7.0} ms", t(|| imageops::resize(&b, 512, 512, FilterType::Triangle)));
        println!("  ... then luma 1000x1000 Triangle     {:>7.0} ms", t(|| imageops::resize(&imageops::grayscale(&b), 1000, 1000, FilterType::Triangle)));
        println!("  thumbnail(320) of the full image     {:>7.0} ms", t(|| image::DynamicImage::ImageRgb8(rgb.clone()).thumbnail(320, 320)));
    }
}
