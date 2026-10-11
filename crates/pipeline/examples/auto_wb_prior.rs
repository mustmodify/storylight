//! #739, measure-first: a fixed scene prior for the dark, high-ISO frames instead of an image estimate.
//!
//!   cargo run -p storylight-pipeline --release --example auto_wb_prior -- <auto_wb_pairs.tsv> [<page dir> <fraction 0..1>]
//!
//! On a gated frame (ISO 1600 or more and mean stops -1.6 or darker) Temp is pulled from the as-shot value toward 3200 K by a fraction of
//! the way in mired, Tint unchanged. The as-shot Kelvin is the camera's own (`color::daylight_weight`, 2856 K at 0 to 6504 K at 1, mired-linear;
//! it is within 200 K of Lightroom's as-shot Temp on 30 of 31 frames, not above 6504 K). The Temp that moves the light from the as-shot
//! Kelvin to the target one is found through the blackbody colour of each: the patch that should become neutral is rgb(target) / rgb(as shot),
//! and with Tint at 0 its Temp is (b - r) / (r + b) / 0.3 (`color::white_balance_for_neutral` with k = 0). Every render takes the Auto WB
//! export's eight sliders, so only the white balance differs. Columns: photo, gated, ISO, stops, as-shot K, Lightroom's mean b* move,
//! dE76 (as-shot render to Lightroom's Auto WB export), then for 25, 50 and 75% the dE76 to it and the render's own b* move.
//! With a page dir and a fraction: every photo's render at that setting (gated ones only are moved), 1100 px, to <dir>/<name>.jpg.
use storylight_pipeline::color::daylight_weight;
use storylight_pipeline::look::srgb8_to_lab;
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;
const TARGET_K: f32 = 3200.0;

fn lin(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn params_of(v: &[f32; 8]) -> PipelineParams {
    let mut p = PipelineParams::default();
    p.exposure_ev = v[0];
    p.contrast = v[1] / 100.0;
    p.highlights = v[2] / 100.0;
    p.shadows = v[3] / 100.0;
    p.whites = v[4] / 100.0;
    p.blacks = v[5] / 100.0;
    p.vibrance = v[6] / 100.0;
    p.saturation = v[7] / 100.0;
    p
}

fn middle(w: u32, h: u32) -> (u32, u32, u32, u32) {
    ((w as f32 * 0.2) as u32, (w as f32 * 0.8) as u32, (h as f32 * 0.2) as u32, (h as f32 * 0.8) as u32)
}

/// The middle 60%'s mean a* and b*.
fn mean_ab(rgb: &[u8], w: u32, h: u32) -> [f32; 2] {
    let (x0, x1, y0, y1) = middle(w, h);
    let (mut a, mut b, mut n) = (0.0f64, 0.0f64, 0u32);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * w + x) * 3) as usize;
            let l = srgb8_to_lab(rgb[i], rgb[i + 1], rgb[i + 2]);
            a += f64::from(l[1]);
            b += f64::from(l[2]);
            n += 1;
        }
    }
    [(a / n as f64) as f32, (b / n as f64) as f32]
}

fn mid_de(p: &[u8], q: &[u8], w: u32, h: u32) -> f32 {
    let (x0, x1, y0, y1) = middle(w, h);
    let (mut sum, mut n) = (0.0f64, 0u32);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * w + x) * 3) as usize;
            let a = srgb8_to_lab(p[i], p[i + 1], p[i + 2]);
            let b = srgb8_to_lab(q[i], q[i + 1], q[i + 2]);
            sum += (((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)) as f64).sqrt();
            n += 1;
        }
    }
    (sum / n as f64) as f32
}

/// Mean stops from middle grey of a neutral render (the darkness the gate reads).
fn stops_of(rgb: &[u8]) -> f32 {
    let mut s = 0.0f64;
    for px in rgb.chunks_exact(3) {
        let y = 0.2126 * lin(px[0]) + 0.7152 * lin(px[1]) + 0.0722 * lin(px[2]);
        s += f64::from((y.max(1e-4) / 0.18).log2());
    }
    (s / (rgb.len() / 3) as f64) as f32
}

/// Linear sRGB colour of a blackbody at `k` kelvin (Kim et al.'s Planckian locus, 1667 to 25000 K), at luminance 1.
fn blackbody_rgb(k: f32) -> [f32; 3] {
    let k = k.clamp(1667.0, 25000.0);
    let (t1, t2, t3) = (1.0 / k, 1.0 / (k * k), 1.0 / (k * k * k));
    let x = if k < 4000.0 {
        -0.2661239e9 * t3 - 0.2343589e6 * t2 + 0.8776956e3 * t1 + 0.179910
    } else {
        -3.0258469e9 * t3 + 2.1070379e6 * t2 + 0.2226347e3 * t1 + 0.240390
    };
    let y = if k < 2222.0 {
        -1.1063814 * x * x * x - 1.34811020 * x * x + 2.18555832 * x - 0.20219683
    } else if k < 4000.0 {
        -0.9549476 * x * x * x - 1.37418593 * x * x + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x * x * x - 5.87338670 * x * x + 3.75112997 * x - 0.37001483
    };
    let (xx, zz) = (x / y, (1.0 - x - y) / y);
    [3.2406 * xx - 1.5372 - 0.4986 * zz, -0.9689 * xx + 1.8758 + 0.0415 * zz, 0.0557 * xx - 0.2040 + 1.0570 * zz]
}

/// The Temp (Tint 0) that moves the light from `from_k` to the point `frac` of the way, in mired, to `TARGET_K`.
fn prior_temp(from_k: f32, frac: f32) -> f32 {
    let m0 = 1.0e6 / from_k;
    let m1 = m0 + frac * (1.0e6 / TARGET_K - m0);
    let (a, b) = (blackbody_rgb(from_k), blackbody_rgb(1.0e6 / m1));
    let (r, bl) = (b[0] / a[0], b[2] / a[2]);
    (((bl - r) / (r + bl)) / 0.3).clamp(-1.0, 1.0)
}

fn open(raw: &str) -> anyhow::Result<Viewport> {
    let decoded = Viewport::decode_raw(std::path::Path::new(raw), None, &CancelFlag::default(), true)?;
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    vp.load_decoded(&decoded)?;
    Ok(vp)
}

fn load(jpg: &str, w: u32, h: u32) -> anyhow::Result<Vec<u8>> {
    Ok(image::imageops::resize(&image::open(jpg)?.to_rgb8(), w, h, image::imageops::FilterType::Lanczos3).into_raw())
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let tsv = std::fs::read_to_string(args.next().expect("usage: auto_wb_prior <auto_wb_pairs.tsv> [<page dir> <fraction>]"))?;
    let page: Option<(String, f32)> = match (args.next(), args.next()) {
        (Some(d), Some(f)) => Some((d, f.parse().expect("a fraction"))),
        _ => None,
    };
    if page.is_none() {
        println!("photo\tgated\tiso\tstops\tshot_k\tlr_db\tde_asshot\td25\td25_db\td50\td50_db\td75\td75_db");
    }
    for line in tsv.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        let mut s = [0.0f32; 8];
        for (i, slot) in s.iter_mut().enumerate() {
            *slot = f[3 + i].trim().parse().expect("a number");
        }
        let iso: f32 = f[13].trim().parse().unwrap_or(0.0);
        let mut vp = open(f[0])?;
        vp.params = PipelineParams::default();
        let neutral = vp.export_fit_rgb8(EDGE)?;
        let (w, h) = (neutral.w, neutral.h);
        let stops = stops_of(&neutral.rgb);
        let gated = iso >= 1600.0 && stops <= -1.6;
        let raw = rawler::decode_file(std::path::Path::new(f[0]))?;
        let wgt = daylight_weight(&raw);
        let (ma, md) = (1.0e6 / 2856.0f32, 1.0e6 / 6504.0f32);
        let shot_k = 1.0e6 / (ma + wgt * (md - ma));
        let name = f[2].rsplit('/').next().unwrap_or(f[2]);

        let base = params_of(&s);
        let with = |frac: f32| -> PipelineParams {
            let mut p = base;
            if gated {
                p.temp = prior_temp(shot_k, frac);
            }
            p
        };
        if let Some((dir, frac)) = &page {
            vp.params = with(*frac);
            let r = vp.export_fit_rgb8(1100)?;
            std::fs::create_dir_all(dir)?;
            image::RgbImage::from_raw(r.w, r.h, r.rgb).expect("the render's size").save(format!("{dir}/{name}.jpg"))?;
            println!("{name}\tgated={gated}\twritten");
            continue;
        }
        vp.params = base;
        let shot = vp.export_fit_rgb8(EDGE)?.rgb;
        let lr_shot = load(f[1], w, h)?;
        let lr_wb = load(f[2], w, h)?;
        let lr_db = mean_ab(&lr_wb, w, h)[1] - mean_ab(&lr_shot, w, h)[1];
        let own_b0 = mean_ab(&shot, w, h)[1];
        let mut out = format!("{name}\t{}\t{iso:.0}\t{stops:+.2}\t{shot_k:.0}\t{lr_db:+.1}\t{:.2}", u8::from(gated), mid_de(&shot, &lr_wb, w, h));
        for frac in [0.25f32, 0.5, 0.75] {
            let mut p = base;
            p.temp = prior_temp(shot_k, frac); // every frame, so the ungated ones can be read too
            vp.params = p;
            let r = vp.export_fit_rgb8(EDGE)?.rgb;
            out += &format!("\t{:.2}\t{:+.1}", mid_de(&r, &lr_wb, w, h), mean_ab(&r, w, h)[1] - own_b0);
        }
        println!("{out}");
    }
    Ok(())
}
