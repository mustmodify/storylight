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
    let out = std::path::PathBuf::from(args.next().expect("usage: rim_probe <out dir> <raw>..."));
    std::fs::create_dir_all(&out)?;
    let mut vp = Viewport::new_offscreen(FIT, FIT, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("file\twindow\tmhc_rim\tmhc_coloured\tmhc_greencyan\trcd_rim\trcd_coloured\trcd_greencyan");
    for path in args {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let d = match Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true) {
            Ok(d) => d,
            Err(e) => {
                println!("{name}\tdecode failed: {e}");
                continue;
            }
        };
        vp.load_decoded(&d)?;
        vp.params = PipelineParams::default();
        vp.demosaic_method = DemosaicMethod::Mhc;
        let fit = vp.export_fit_rgb8(FIT)?;
        let (fw, fh) = vp.export_frame_size().unwrap_or((fit.w, fit.h));
        // small bright features: tiles with 2 to 120 near-white pixels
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
        if chosen.is_empty() {
            println!("{name}\tno small bright feature in the frame");
            continue;
        }
        let mut worst: Option<(f64, Vec<u8>, Vec<u8>, Vec<u8>)> = None;
        for (i, (cx, cy)) in chosen.iter().enumerate() {
            let (fx, fy) = (*cx as f32 / w as f32, *cy as f32 / h as f32);
            let win = [
                (fx - WIN as f32 / 2.0 / fw as f32).clamp(0.0, 1.0 - WIN as f32 / fw as f32),
                (fy - WIN as f32 / 2.0 / fh as f32).clamp(0.0, 1.0 - WIN as f32 / fh as f32),
                WIN as f32 / fw as f32,
                WIN as f32 / fh as f32,
            ];
            let mut res = Vec::new();
            for m in [DemosaicMethod::Mhc, DemosaicMethod::Rcd, DemosaicMethod::MhcBalanced] {
                vp.demosaic_method = m;
                let img = vp.export_window_rgb8(win)?;
                let r = rims(&img.rgb, img.w as usize, img.h as usize);
                res.push((r, img));
            }
            println!(
                "{name}\t{i}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                res[0].0 .0, res[0].0 .1, res[0].0 .2, res[1].0 .0, res[1].0 .1, res[1].0 .2, res[2].0 .0, res[2].0 .1, res[2].0 .2
            );
            let share = if res[0].0 .0 > 0 { res[0].0 .1 as f64 / res[0].0 .0 as f64 } else { 0.0 };
            if worst.as_ref().map_or(true, |(s, _, _, _)| share > *s) {
                worst = Some((share, res[0].1.rgb.clone(), res[1].1.rgb.clone(), res[2].1.rgb.clone()));
            }
        }
        if let Some((_, a, b, c)) = worst {
            let mut strip = Vec::with_capacity(a.len() * 3);
            for y in 0..WIN as usize {
                strip.extend_from_slice(&a[y * WIN as usize * 3..(y + 1) * WIN as usize * 3]);
                strip.extend_from_slice(&b[y * WIN as usize * 3..(y + 1) * WIN as usize * 3]);
                strip.extend_from_slice(&c[y * WIN as usize * 3..(y + 1) * WIN as usize * 3]);
            }
            if let Some(img) = image::RgbImage::from_raw(WIN * 3, WIN, strip) {
                let _ = img.save(out.join(format!("{name}.png")));
            }
        }
    }
    Ok(())
}
