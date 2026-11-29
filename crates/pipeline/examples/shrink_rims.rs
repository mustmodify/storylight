//! #1001 step 2: do the rims survive the shrink? The frame drawn at full size with MHC and with RCD, shrunk (Lanczos3, as the app's smaller export does) to 2048 px long edge and to half size; rims counted in a 512-photosite region around each feature found in the fit render, a strip of the worst per size. Reads the raw only. Measurement tool, not for main.
//!
//! (the text below is rim_probe's, from which the feature finder and the rim count are copied)
//! #991 check 5: coloured rims beside clipped points, Malvar-He-Cutler against RCD.
//!
//! For each raw given: render the frame small (default look) to find small bright features (a few near-white pixels together: glints, thin bright
//! edges), then render 256 x 256 windows at 100% around the three best of them, once with each demosaic (`Viewport::demosaic_method`), and count in
//! each window the RIM pixels (1 to 3 px from a near-white pixel, not near-white themselves) and how many of them are coloured:
//! chroma (max - min of the 8-bit channels) of at least 30, and the green/cyan kind (green at least 20 above red).
//! Reads the raw only. Writes, per frame, a strip of its worst window (MHC | RCD) to the out dir, for the Tech Lead and JW to look at.
//!
//! Usage (through build.ps1): run --release -p storylight-pipeline --example rim_probe -- <out dir> <raw>...

use storylight_pipeline::{CancelFlag, DemosaicMethod, PipelineParams, Viewport};

const WIN: u32 = 256;
const FIT: u32 = 1600;
const TILE: usize = 24;
const WHITE: u8 = 250;
/// The region around a feature, in photosites of the full frame.
const REGION: u32 = 512;

fn near_white(p: &[u8]) -> bool {
    p[0] >= WHITE && p[1] >= WHITE && p[2] >= WHITE
}

/// (rim pixels, coloured rim pixels, green/cyan rim pixels) of an RGB8 picture.
fn rims(rgb: &[u8], w: usize, h: usize) -> (usize, usize, usize) {
    let bright: Vec<bool> = rgb.chunks_exact(3).map(near_white).collect();
    let (mut rim, mut col, mut gc) = (0, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if bright[y * w + x] {
                continue;
            }
            let mut near = false;
            'n: for dy in -3i32..=3 {
                for dx in -3i32..=3 {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h && bright[ny as usize * w + nx as usize] {
                        near = true;
                        break 'n;
                    }
                }
            }
            if !near {
                continue;
            }
            rim += 1;
            let p = &rgb[(y * w + x) * 3..][..3];
            let (mx, mn) = (p.iter().max().copied().unwrap_or(0), p.iter().min().copied().unwrap_or(0));
            if mx - mn >= 30 {
                col += 1;
            }
            if p[1] >= p[0].saturating_add(20) {
                gc += 1;
            }
        }
    }
    (rim, col, gc)
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().expect("usage: shrink_rims <out dir> <raw>..."));
    std::fs::create_dir_all(&out)?;
    let mut vp = Viewport::new_offscreen(FIT, FIT, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("file\twindow\tsize\tmhc_rim\tmhc_coloured\tmhc_greencyan\trcd_rim\trcd_coloured\trcd_greencyan");
    for path in args {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let d = Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true)?;
        vp.load_decoded(&d)?;
        vp.params = PipelineParams::default();
        vp.demosaic_method = DemosaicMethod::Mhc;
        let fit = vp.export_fit_rgb8(FIT)?;
        let (fw, fh) = vp.export_frame_size().unwrap_or((fit.w, fit.h));
        let (w, h) = (fit.w as usize, fit.h as usize);
        let mut cands: Vec<(usize, usize, usize)> = Vec::new();
        for ty in (0..h.saturating_sub(TILE)).step_by(TILE) {
            for tx in (0..w.saturating_sub(TILE)).step_by(TILE) {
                let mut n = 0;
                for y in ty..ty + TILE {
                    for x in tx..tx + TILE {
                        if near_white(&fit.rgb[(y * w + x) * 3..][..3]) {
                            n += 1;
                        }
                    }
                }
                if (2..=120).contains(&n) {
                    cands.push((n, tx + TILE / 2, ty + TILE / 2));
                }
            }
        }
        cands.sort_by(|a, b| b.0.cmp(&a.0));
        let mut chosen: Vec<(usize, usize)> = Vec::new();
        for (_, cx, cy) in cands {
            if chosen.iter().all(|(x, y)| x.abs_diff(cx) > 3 * TILE || y.abs_diff(cy) > 3 * TILE) {
                chosen.push((cx, cy));
            }
            if chosen.len() == 3 {
                break;
            }
        }
        // the whole frame at full size with each method, then shrunk two ways
        let mut sizes: Vec<(&str, u32)> = vec![("2048", 2048), ("half", fw.max(fh) / 2)];
        sizes.retain(|(_, long)| *long < fw.max(fh));
        let mut shrunk: Vec<Vec<(String, image::RgbImage)>> = Vec::new();
        for m in [DemosaicMethod::Mhc, DemosaicMethod::Rcd] {
            vp.demosaic_method = m;
            let full = vp.export_rgb8(2048, storylight_pipeline::EXPORT_TILE_MARGIN, &mut |_, _| true)?;
            let src = image::RgbImage::from_raw(full.w, full.h, full.rgb).expect("frame");
            let mut per = Vec::new();
            for (label, long) in &sizes {
                let scale = *long as f64 / fw.max(fh) as f64;
                let (nw, nh) = (((fw as f64 * scale).round() as u32).max(1), ((fh as f64 * scale).round() as u32).max(1));
                per.push((label.to_string(), image::imageops::resize(&src, nw, nh, image::imageops::FilterType::Lanczos3)));
            }
            shrunk.push(per);
        }
        for si in 0..sizes.len() {
            let mut worst: Option<(f64, image::RgbImage, image::RgbImage)> = None;
            for (i, (cx, cy)) in chosen.iter().enumerate() {
                let (fx, fy) = (*cx as f64 / w as f64, *cy as f64 / h as f64);
                let mut res = Vec::new();
                for mi in 0..2 {
                    let (label, img) = &shrunk[mi][si];
                    let _ = label;
                    let side = ((REGION as f64 * img.width() as f64 / fw as f64).round() as u32).clamp(24, img.width().min(img.height()));
                    let x0 = ((fx * img.width() as f64) as i64 - side as i64 / 2).clamp(0, (img.width() - side) as i64) as u32;
                    let y0 = ((fy * img.height() as f64) as i64 - side as i64 / 2).clamp(0, (img.height() - side) as i64) as u32;
                    let crop = image::imageops::crop_imm(img, x0, y0, side, side).to_image();
                    let r = rims(crop.as_raw(), side as usize, side as usize);
                    res.push((r, crop));
                }
                println!("{name}\t{i}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", sizes[si].0, res[0].0 .0, res[0].0 .1, res[0].0 .2, res[1].0 .0, res[1].0 .1, res[1].0 .2);
                let share = if res[0].0 .0 > 0 { res[0].0 .2 as f64 / res[0].0 .0 as f64 } else { 0.0 };
                if worst.as_ref().map_or(true, |(s, _, _)| share > *s) {
                    worst = Some((share, res[0].1.clone(), res[1].1.clone()));
                }
            }
            if let Some((_, a, b)) = worst {
                let (sw, sh) = (a.width(), a.height());
                let mut strip = image::RgbImage::new(sw * 2, sh);
                image::imageops::replace(&mut strip, &a, 0, 0);
                image::imageops::replace(&mut strip, &b, sw as i64, 0);
                // enlarged 3x so the shrunk region can be looked at (nearest, no new colour)
                let big = image::imageops::resize(&strip, sw * 6, sh * 3, image::imageops::FilterType::Nearest);
                let _ = big.save(out.join(format!("{name}-{}.png", sizes[si].0)));
            }
        }
    }
    Ok(())
}
