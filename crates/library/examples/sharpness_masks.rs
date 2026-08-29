//! Draws the sharpness map (TODO #164) over each frame's embedded preview and
//! saves it as a PNG, to judge by eye before any UI (docs/design/focus-map.md
//! §7). One hue at three strengths: tack sharp strongest, then sharp, then
//! good; can't-tell (flat or blown out) is striped, since a still can't blink;
//! soft is left clear.
//!
//!   cargo run -p storylight-library --example sharpness_masks -- <out-dir> [--smooth] <file>...
//!
//! `--smooth` also writes each frame with the cells blended into each other,
//! next to the blocky version.

use std::path::Path;

use image::{Rgb, RgbImage};
use storylight_library::sharpness_map::{sharpness_map, Shade, ShadeCuts};

const HUE: [f32; 3] = [57.0, 255.0, 20.0];
const STRIPE: [f32; 3] = [255.0, 255.0, 255.0];
const WIDTH: u32 = 1200;

fn preview_rgb(p: &Path) -> Option<RgbImage> {
    let ext = p.extension()?.to_str()?.to_ascii_lowercase();
    let img = if storylight_ingest::RAW_EXTS.contains(&ext.as_str()) {
        let d = rawler::analyze::extract_preview_pixels(p, Default::default()).ok()?.to_rgb8();
        let (w, h) = (d.width(), d.height());
        RgbImage::from_raw(w, h, d.into_raw())?
    } else {
        image::open(p).ok()?.to_rgb8()
    };
    let h = (img.height() as f64 * WIDTH as f64 / img.width() as f64).round() as u32;
    Some(image::imageops::resize(&img, WIDTH, h, image::imageops::FilterType::Triangle))
}

/// Upright for viewing; the map and the preview are both in stored orientation.
fn upright(img: RgbImage, orientation: u32) -> RgbImage {
    match orientation {
        3 => image::imageops::rotate180(&img),
        6 => image::imageops::rotate90(&img),
        8 => image::imageops::rotate270(&img),
        _ => img,
    }
}

/// Strength of the hue for a shade, or None for can't-tell.
fn strength(s: Shade) -> Option<f32> {
    match s {
        Shade::Tack => Some(0.8),
        Shade::Sharp => Some(0.5),
        Shade::Good => Some(0.25),
        Shade::Soft => Some(0.0),
        Shade::Null => None,
    }
}

fn blend(px: &mut Rgb<u8>, c: [f32; 3], a: f32) {
    for k in 0..3 {
        px.0[k] = (px.0[k] as f32 * (1.0 - a) + c[k] * a).round() as u8;
    }
}

fn draw(base: &RgbImage, cols: u32, rows: u32, shades: &[Shade], smooth: bool) -> RgbImage {
    let mut out = base.clone();
    let (w, h) = (out.width(), out.height());
    let cell = |cx: i64, cy: i64| shades[(cy.clamp(0, rows as i64 - 1) * cols as i64 + cx.clamp(0, cols as i64 - 1)) as usize];
    for y in 0..h {
        for x in 0..w {
            // Position in cell units, centred on cells.
            let fx = (x as f32 + 0.5) * cols as f32 / w as f32 - 0.5;
            let fy = (y as f32 + 0.5) * rows as f32 / h as f32 - 0.5;
            let (cx, cy) = (fx.round() as i64, fy.round() as i64);
            let px = out.get_pixel_mut(x, y);
            if cell(cx, cy) == Shade::Null {
                if (x + y) / 6 % 2 == 0 {
                    blend(px, STRIPE, 0.45);
                }
                continue;
            }
            let a = if smooth {
                // Bilinear over the four nearest cells, can't-tell counting as clear.
                let (x0, y0) = (fx.floor() as i64, fy.floor() as i64);
                let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
                let s = |cx, cy| strength(cell(cx, cy)).unwrap_or(0.0);
                (s(x0, y0) * (1.0 - tx) + s(x0 + 1, y0) * tx) * (1.0 - ty)
                    + (s(x0, y0 + 1) * (1.0 - tx) + s(x0 + 1, y0 + 1) * tx) * ty
            } else {
                strength(cell(cx, cy)).unwrap_or(0.0)
            };
            if a > 0.0 {
                blend(px, HUE, a);
            }
        }
    }
    out
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let smooth = args.iter().any(|a| a == "--smooth");
    args.retain(|a| a != "--smooth");
    let Some((out_dir, files)) = args.split_first() else {
        eprintln!("usage: sharpness_masks <out-dir> [--smooth] <file>...");
        std::process::exit(2);
    };
    std::fs::create_dir_all(out_dir).expect("out dir");
    let cuts = ShadeCuts::default();
    for f in files {
        let p = Path::new(f);
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("frame");
        let t = std::time::Instant::now();
        let (Some(map), Some(base)) = (sharpness_map(f), preview_rgb(p)) else {
            eprintln!("{f}: no preview");
            continue;
        };
        let ms = t.elapsed().as_millis();
        let shades = map.shades(&cuts);
        let count = |s: Shade| shades.iter().filter(|&&x| x == s).count() * 100 / shades.len();
        println!(
            "{stem}: {}x{} cells, noise {:.1}, peak {:.2}, tack {}% sharp {}% good {}% soft {}% can't-tell {}% ({ms} ms)",
            map.cols,
            map.rows,
            map.noise,
            map.peak(&cuts),
            count(Shade::Tack),
            count(Shade::Sharp),
            count(Shade::Good),
            count(Shade::Soft),
            count(Shade::Null),
        );
        let mut st: Vec<f32> = (0..shades.len()).filter(|&i| shades[i] != Shade::Null).map(|i| map.steep[i]).collect();
        st.sort_by(|a, b| a.total_cmp(b));
        let pc = |q: f32| st.get(((st.len().max(1) - 1) as f32 * q) as usize).copied().unwrap_or(0.0);
        println!("    judged steepness p10 {:.2} p50 {:.2} p90 {:.2} max {:.2}", pc(0.1), pc(0.5), pc(0.9), pc(1.0));
        let out = Path::new(out_dir);
        let o = storylight_ingest::orientation_of(p);
        upright(draw(&base, map.cols, map.rows, &shades, false), o).save(out.join(format!("{stem}-sharpness.png"))).expect("save");
        if smooth {
            upright(draw(&base, map.cols, map.rows, &shades, true), o).save(out.join(format!("{stem}-sharpness-smooth.png"))).expect("save");
        }
    }
}
