//! #1020 step 2, E (measurement only, not for main): the desk pair for JW and the number of frames E would touch.
//!
//! Per raw: TODAY = `export_fit_rgb8(EDGE)` (what an export up to 4096 px and the background stills draw now); E = `export_rgb8` at full size and a box
//! shrink IN LIGHT (the 8-bit values decoded from sRGB, averaged by area as f32, encoded again) to the same size; REFERENCE = the full-size picture at 100%,
//! a crop of the window with the most lamp edge. `gap` = whole-frame light of TODAY over E. Pictures only for the files named in `IMG` (a comma list of
//! name prefixes), into `OUT`; the table for all of them. Pictures never go in git: OUT is under E:\research.
//!
//! Usage (through build.ps1): run --release -p storylight-pipeline --example lamp_pair -- <raw>...   (env OUT=<dir> IMG=017,015 EDGE=2048)

use storylight_pipeline::{CancelFlag, DemosaicMethod, PipelineParams, Viewport};

fn lin(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn enc(l: f32) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let c = if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

/// Area average of `src` (RGB8, w x h) down to (nw, nh) in light.
fn shrink_in_light(src: &[u8], w: usize, h: usize, nw: usize, nh: usize) -> Vec<u8> {
    let lut: Vec<f32> = (0..=255u8).map(lin).collect();
    // rows first: (nw columns x h rows) in f32
    let (sx, sy) = (w as f64 / nw as f64, h as f64 / nh as f64);
    let mut tmp = vec![0f32; nw * h * 3];
    for y in 0..h {
        for x in 0..nw {
            let (a, b) = (x as f64 * sx, (x + 1) as f64 * sx);
            let (i0, i1) = (a.floor() as usize, (b.ceil() as usize).min(w));
            let mut acc = [0f64; 3];
            for i in i0..i1 {
                let wt = (b.min((i + 1) as f64) - a.max(i as f64)).max(0.0);
                for c in 0..3 {
                    acc[c] += wt * lut[src[(y * w + i) * 3 + c] as usize] as f64;
                }
            }
            for c in 0..3 {
                tmp[(y * nw + x) * 3 + c] = (acc[c] / sx) as f32;
            }
        }
    }
    let mut out = vec![0u8; nw * nh * 3];
    for y in 0..nh {
        let (a, b) = (y as f64 * sy, (y + 1) as f64 * sy);
        let (j0, j1) = (a.floor() as usize, (b.ceil() as usize).min(h));
        for x in 0..nw {
            let mut acc = [0f64; 3];
            for j in j0..j1 {
                let wt = (b.min((j + 1) as f64) - a.max(j as f64)).max(0.0);
                for c in 0..3 {
                    acc[c] += wt * tmp[(j * nw + x) * 3 + c] as f64;
                }
            }
            for c in 0..3 {
                out[(y * nw + x) * 3 + c] = enc((acc[c] / sy) as f32);
            }
        }
    }
    out
}

fn light(rgb: &[u8]) -> f64 {
    let lut: Vec<f64> = (0..=255u8).map(|v| lin(v) as f64).collect();
    rgb.chunks_exact(3).map(|p| 0.2126 * lut[p[0] as usize] + 0.7152 * lut[p[1] as usize] + 0.0722 * lut[p[2] as usize]).sum::<f64>() / (rgb.len() / 3) as f64
}

fn crop(rgb: &[u8], w: usize, x0: usize, y0: usize, cw: usize, ch: usize) -> Vec<u8> {
    let mut o = Vec::with_capacity(cw * ch * 3);
    for y in y0..y0 + ch {
        o.extend_from_slice(&rgb[(y * w + x0) * 3..(y * w + x0 + cw) * 3]);
    }
    o
}

fn save(path: &std::path::Path, rgb: Vec<u8>, w: usize, h: usize) {
    image::RgbImage::from_raw(w as u32, h as u32, rgb).expect("size").save(path).expect("save");
}

fn main() -> anyhow::Result<()> {
    let edge: u32 = std::env::var("EDGE").ok().and_then(|v| v.parse().ok()).unwrap_or(2048);
    let out = std::path::PathBuf::from(std::env::var("OUT").unwrap_or_else(|_| "E:/research/1020".into()));
    let imgs: Vec<String> = std::env::var("IMG").unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(String::from).collect();
    std::fs::create_dir_all(&out)?;
    let mut vp = Viewport::new_offscreen(1600, 1600, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("file\tfull_w\tfull_h\tgap_today_over_E\ttoday_fit_ms\tE_full_draw_ms\tE_shrink_ms");
    for path in std::env::args().skip(1) {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let d = Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true)?;
        vp.load_decoded(&d)?;
        vp.params = PipelineParams::default();
        vp.demosaic_method = if std::env::var("DEMOSAIC").is_ok_and(|v| v == "rcd") { DemosaicMethod::Rcd } else { DemosaicMethod::Mhc }; // the full-size draw (the fit draw has no demosaic choice)
        let t = std::time::Instant::now();
        let today = vp.export_fit_rgb8(edge)?;
        let fit_ms = t.elapsed().as_secs_f64() * 1e3;
        let t = std::time::Instant::now();
        let full = vp.export_rgb8(2048, storylight_pipeline::EXPORT_TILE_MARGIN, &mut |_, _| true)?;
        let draw_ms = t.elapsed().as_secs_f64() * 1e3;
        let t = std::time::Instant::now();
        let (tw, th) = (today.w as usize, today.h as usize);
        let e = shrink_in_light(&full.rgb, full.w as usize, full.h as usize, tw, th);
        let shrink_ms = t.elapsed().as_secs_f64() * 1e3;
        let gap = light(&today.rgb) / light(&e);
        println!("{name}\t{}\t{}\t{gap:.4}\t{fit_ms:.1}\t{draw_ms:.1}\t{shrink_ms:.1}", full.w, full.h);
        if imgs.iter().any(|p| name.starts_with(p.as_str())) {
            let stem = name.split("__").next().unwrap_or(&name).to_string();
            let (fw, fh) = (full.w as usize, full.h as usize);
            // the 1024 x 683 window of the full picture with the most lamp EDGE: pixels near white next to pixels that are not
            let (cw, ch) = (1024usize.min(fw), 683usize.min(fh));
            let mut best = (0usize, 0usize, 0usize);
            let step = 128;
            for y0 in (0..=fh - ch).step_by(step) {
                for x0 in (0..=fw - cw).step_by(step) {
                    let (mut b, mut n) = (0usize, 0usize);
                    for y in (y0..y0 + ch).step_by(8) {
                        for x in (x0..x0 + cw).step_by(8) {
                            let p = &full.rgb[(y * fw + x) * 3..][..3];
                            let hi = p[0] >= 250 || p[1] >= 250 || p[2] >= 250;
                            b += hi as usize;
                            n += 1;
                        }
                    }
                    // most lamp, but not a window that is all white
                    let score = b.min(n - b);
                    if score > best.0 {
                        best = (score, x0, y0);
                    }
                }
            }
            let (_, x0, y0) = best;
            // the reference is drawn the way the app's 100% window draws it (`export_window_rgb8`, #636), and compared with the same area cut from the full-size draw
            let win = vp.export_window_rgb8([x0 as f32 / fw as f32, y0 as f32 / fh as f32, cw as f32 / fw as f32, ch as f32 / fh as f32])?;
            let cut = crop(&full.rgb, fw, x0, y0, cw, ch);
            if (win.w as usize, win.h as usize) == (cw, ch) {
                let diff = win.rgb.iter().zip(&cut).filter(|(a, b)| a != b).count();
                println!("# {stem}: window draw vs crop of the full draw: {diff} of {} values differ", cut.len());
            } else {
                println!("# {stem}: window draw is {}x{} (asked {cw}x{ch}); not compared", win.w, win.h);
            }
            let (cw, ch, refc) = (win.w as usize, win.h as usize, win.rgb);
            // the same area of the two stills, enlarged by the shrink factor with nearest (no new colour), so the three crops are the same size
            let k = fw as f64 / tw as f64;
            let (sx0, sy0, sw, sh) = ((x0 as f64 / k) as usize, (y0 as f64 / k) as usize, (cw as f64 / k).round() as usize, (ch as f64 / k).round() as usize);
            let up = |rgb: &[u8]| -> Vec<u8> {
                let c = crop(rgb, tw, sx0.min(tw - sw), sy0.min(th - sh), sw, sh);
                image::imageops::resize(&image::RgbImage::from_raw(sw as u32, sh as u32, c).unwrap(), cw as u32, ch as u32, image::imageops::FilterType::Nearest).into_raw()
            };
            save(&out.join(format!("{stem}-today-{edge}.png")), today.rgb.clone(), tw, th);
            save(&out.join(format!("{stem}-E-{edge}.png")), e.clone(), tw, th);
            save(&out.join(format!("{stem}-100pct-crop.png")), refc, cw, ch);
            save(&out.join(format!("{stem}-today-crop-enlarged.png")), up(&today.rgb), cw, ch);
            save(&out.join(format!("{stem}-E-crop-enlarged.png")), up(&e), cw, ch);
            println!("# {stem}: crop window x={x0} y={y0} {cw}x{ch} of {fw}x{fh}");
        }
    }
    Ok(())
}
