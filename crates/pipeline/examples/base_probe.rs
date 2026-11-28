//! #991 check 2: the base Highlights and Shadows weigh a pixel by. Today's edge-aware (guided) base against a plain Gaussian of the log luminance
//! with sigma 2% and 4% of the long edge, and a Gaussian whose sigma is today's radius (1.5%) read as a sigma. Needs the test-only switch
//! `storylight_pipeline::set_base_probe` (the testset991 branch only). Reads the raw only.
//!
//! For each raw: render the fit picture (1600 px) with the default look and find hard horizontal edges (dark side below 0.35 display luminance,
//! bright side above 0.70, each over 56 px). At the three strongest edges, per base:
//!  * Highlights -100: HALO = how far from the edge, on the DARK side, the picture is changed by more than 5% (it should not be: it is the
//!    dark side that gets darkened by a base that is too wide); DETAIL = the gradient energy kept in the BRIGHT side (out / orig).
//!  * Shadows +100: the same mirrored (halo on the bright side, detail in the dark side).
//! Writes a table (one line per frame, edge, base) to stdout and, per frame, a PNG of the worst edge's window:
//! orig | guided | 2% | 4% | 1.5%, for Highlights and below it for Shadows.
//!
//! Usage (through build.ps1): run --release -p storylight-pipeline --example base_probe -- <out dir> <raw>...

use storylight_pipeline::{set_base_probe, CancelFlag, DecodedImage, PipelineParams, Samples, Viewport};

const FIT: u32 = 1600;
const BASES: [(&str, u8, f32); 4] = [("guided", 0, 0.0), ("gauss2", 1, 0.02), ("gauss4", 1, 0.04), ("gauss1.5", 1, 0.015)];
const WINW: usize = 160;
const WINH: usize = 96;

fn y_of(rgb: &[u8], w: usize, x: usize, y: usize) -> f32 {
    let p = &rgb[(y * w + x) * 3..];
    (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0
}

/// (strength, x, y, bright is to the right) of the strongest hard edges of the picture, at most three, well apart.
fn edges(rgb: &[u8], w: usize, h: usize) -> Vec<(f32, usize, usize, bool)> {
    let mut c: Vec<(f32, usize, usize, bool)> = Vec::new();
    for y in (8..h - 8).step_by(4) {
        let row: Vec<f32> = (0..w).map(|x| y_of(rgb, w, x, y)).collect();
        let mean = |a: usize, b: usize| row[a..b].iter().sum::<f32>() / (b - a) as f32;
        for x in 64..w - 64 {
            let (l_near, r_near) = (mean(x - 3, x), mean(x, x + 3));
            let (l_far, r_far) = (mean(x - 59, x - 3), mean(x + 3, x + 59));
            for (dark_left, d_near, b_near, d_far, b_far) in [(true, l_near, r_near, l_far, r_far), (false, r_near, l_near, r_far, l_far)] {
                if d_far < 0.35 && b_far > 0.70 && b_near - d_near > 0.45 {
                    c.push((b_far - d_far, x, y, dark_left));
                }
            }
        }
    }
    c.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    let mut out: Vec<(f32, usize, usize, bool)> = Vec::new();
    for e in c {
        if out.iter().all(|o| o.2.abs_diff(e.2) > 100 || o.1.abs_diff(e.1) > 200) {
            out.push(e);
        }
        if out.len() == 3 {
            break;
        }
    }
    out
}

/// Luminance along row `y` at distances -80..=80 from the edge, the dark side at negative distances.
fn profile(rgb: &[u8], w: usize, x: usize, y: usize, dark_left: bool) -> Vec<f32> {
    (-80i32..=80)
        .map(|d| {
            let dx = if dark_left { d } else { -d };
            y_of(rgb, w, (x as i32 + dx).clamp(0, w as i32 - 1) as usize, y)
        })
        .collect()
}

fn at(d: i32) -> usize {
    (d + 80) as usize
}

/// Distance from the edge (3 px of its own ramp skipped) over which `after` differs from `before` by more than 5% in the given direction
/// (`sign` -1: darker, +1: lighter), counted outward from the edge on one side (`side` -1 dark, +1 bright), until three px in a row are within 5%.
fn halo(before: &[f32], after: &[f32], side: i32) -> usize {
    let (mut reach, mut quiet) = (0usize, 0);
    for k in 4..=70 {
        let i = at(side * k);
        let g = ((after[i] + 0.02) / (before[i] + 0.02)).ln().abs();
        if g > 0.05 {
            reach = k as usize;
            quiet = 0;
        } else {
            quiet += 1;
            if quiet >= 3 {
                break;
            }
        }
    }
    reach
}

/// Gradient energy (mean |dY|) of one side, 10..=70 px from the edge.
fn energy(p: &[f32], side: i32) -> f32 {
    let mut s = 0.0;
    for k in 10..70 {
        s += (p[at(side * (k + 1))] - p[at(side * k)]).abs();
    }
    s / 60.0
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().expect("usage: base_probe <out dir> <raw>..."));
    std::fs::create_dir_all(&out)?;
    let mut vp = Viewport::new_offscreen(FIT, FIT, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("file\tedge\tbase\thl_halo_px\thl_halo_pct\thl_detail\tsh_halo_px\tsh_halo_pct\tsh_detail");
    for path in args {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let d = match Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true) {
            Ok(d) => d,
            Err(e) => {
                println!("{name}\tdecode failed: {e}");
                continue;
            }
        };
        // renders[base] = (default, highlights -100, shadows +100)
        // A raw's Highlights and Shadows use no base (pipeline_common.wgsl, raw_look): the frame is developed once at the default look and fed back
        // as an 8-bit image, the path a JPEG takes, which is where the base acts.
        set_base_probe(0, 0.0);
        vp.load_decoded(&d)?;
        vp.params = PipelineParams::default();
        let fit = vp.export_fit_rgb8(FIT)?;
        let mut rgba = Vec::with_capacity((fit.w * fit.h * 4) as usize);
        for p in fit.rgb.chunks_exact(3) {
            rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
        let di = DecodedImage { samples: Samples::Rgba8(rgba), w: fit.w, h: fit.h, full_w: fit.w, full_h: fit.h, orientation: 1, decode_ms: 0.0 };
        let mut renders = Vec::new();
        for (_, mode, sigma) in BASES {
            set_base_probe(mode, sigma);
            vp.load_decoded_image(&di)?;
            let mut three = Vec::new();
            for (hi, sh) in [(0.0, 0.0), (-1.0, 0.0), (0.0, 1.0)] {
                vp.params = PipelineParams { highlights: hi, shadows: sh, ..PipelineParams::default() };
                three.push(vp.export_fit_rgb8(FIT)?);
            }
            renders.push(three);
        }
        set_base_probe(0, 0.0);
        for (b, (label, _, _)) in BASES.iter().enumerate() {
            let hash = |img: &storylight_pipeline::ExportImage| img.rgb.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3));
            eprintln!("{name}\t{label}\thl={:016x}\tsh={:016x}", hash(&renders[b][1]), hash(&renders[b][2]));
        }
        let (w, h) = (renders[0][0].w as usize, renders[0][0].h as usize);
        let found = edges(&renders[0][0].rgb, w, h);
        if found.is_empty() {
            println!("{name}\tno hard edge in the frame");
            continue;
        }
        let mut worst: Option<(usize, usize, usize)> = None; // (halo of the guided base, x, y)
        for (i, (_, x, y, dark_left)) in found.iter().enumerate() {
            let orig = profile(&renders[0][0].rgb, w, *x, *y, *dark_left);
            for (b, (label, _, _)) in BASES.iter().enumerate() {
                let hl = profile(&renders[b][1].rgb, w, *x, *y, *dark_left);
                let sh = profile(&renders[b][2].rgb, w, *x, *y, *dark_left);
                let (hl_halo, sh_halo) = (halo(&orig, &hl, -1), halo(&orig, &sh, 1));
                let hl_detail = energy(&hl, 1) / energy(&orig, 1).max(1e-4);
                let sh_detail = energy(&sh, -1) / energy(&orig, -1).max(1e-4);
                println!(
                    "{name}\t{i}\t{label}\t{hl_halo}\t{:.2}\t{hl_detail:.2}\t{sh_halo}\t{:.2}\t{sh_detail:.2}",
                    hl_halo as f32 / w as f32 * 100.0,
                    sh_halo as f32 / w as f32 * 100.0
                );
                if b == 0 && worst.map_or(true, |(hh, _, _)| hl_halo + sh_halo > hh) {
                    worst = Some((hl_halo + sh_halo, *x, *y));
                }
            }
        }
        if let Some((_, x, y)) = worst {
            let (x0, y0) = ((x as i32 - WINW as i32 / 2).clamp(0, (w - WINW) as i32) as usize, (y as i32 - WINH as i32 / 2).clamp(0, (h - WINH) as i32) as usize);
            let mut strip = vec![0u8; WINW * 5 * WINH * 2 * 3];
            for (row, which) in [1usize, 2].iter().enumerate() {
                for col in 0..5 {
                    let img = if col == 0 { &renders[0][0] } else { &renders[col - 1][*which] };
                    for yy in 0..WINH {
                        let src = ((y0 + yy) * w + x0) * 3;
                        let dst = ((row * WINH + yy) * WINW * 5 + col * WINW) * 3;
                        strip[dst..dst + WINW * 3].copy_from_slice(&img.rgb[src..src + WINW * 3]);
                    }
                }
            }
            if let Some(img) = image::RgbImage::from_raw((WINW * 5) as u32, (WINH * 2) as u32, strip) {
                let _ = img.save(out.join(format!("{name}.png")));
            }
        }
    }
    Ok(())
}
