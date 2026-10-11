//! #739, measure-first: a partial cooling for the dark, high-ISO frames, held against Lightroom's Auto WB.
//!
//!   cargo run -p storylight-pipeline --release --example auto_wb -- <auto_wb_pairs.tsv> [<page dir> <estimate: grey|bright> <fraction 0..1>]
//!
//! `auto_wb_pairs.tsv` (tools/lr-calibration/auto_set.py): raw path, an export that shows the as-shot cast, Lightroom's Auto WB + Auto
//! export, that export's eight sliders, kind, "Kelvin/tint", then ISO, f-number, shutter, hour. Every render takes the Auto WB export's
//! sliders, so only the white balance differs. Per photo, at 256 px, two estimates of the light's colour:
//!   grey    the mean linear colour of the mid-tone, low-chroma pixels (the grey world of #734)
//!   bright  the mean linear colour of the brightest tenth that is not clipped
//! each made neutral through `color::white_balance_for_neutral` at 50, 75 and 100% of its move. The fraction is taken on the colour's
//! log-ratio to grey, which is linear in mired (Wien's approximation), not on the gains. Columns after the name: gated (ISO 1600 or more and
//! mean stops -1.6 or darker), ISO, stops, Lightroom's mean b* move, dE76 of the as-shot render to the Auto WB export, then per estimate the
//! share of pixels used and, for each fraction, the dE76 to the Auto WB export and the render's own b* move from the as-shot render.
//! With a page dir, estimate and fraction: the render of each photo at that setting, 1100 px, goes to <dir>/<name>.jpg for the 3-up page.
use storylight_pipeline::color::white_balance_for_neutral;
use storylight_pipeline::look::srgb8_to_lab;
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;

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

/// The mean linear colour of the mid-tone, low-chroma pixels of an sRGB8 render, and the share of pixels used.
fn grey_mean(rgb: &[u8]) -> (Option<[f32; 3]>, f32) {
    let (mut sum, mut used, mut n) = ([0.0f64; 3], 0u32, 0u32);
    for px in rgb.chunks_exact(3) {
        n += 1;
        let (r, g, b) = (lin(px[0]), lin(px[1]), lin(px[2]));
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
        if !(0.05..0.6).contains(&y) || (mx - mn) / (mx + mn).max(1e-4) > 0.25 {
            continue;
        }
        sum[0] += f64::from(r);
        sum[1] += f64::from(g);
        sum[2] += f64::from(b);
        used += 1;
    }
    if used == 0 {
        return (None, 0.0);
    }
    (Some([sum[0] as f32 / used as f32, sum[1] as f32 / used as f32, sum[2] as f32 / used as f32]), used as f32 / n.max(1) as f32)
}

/// The mean linear colour of the brightest tenth of the pixels that are not clipped.
fn bright_mean(rgb: &[u8]) -> Option<[f32; 3]> {
    let mut px: Vec<(f32, [f32; 3])> = rgb
        .chunks_exact(3)
        .map(|p| {
            let c = [lin(p[0]), lin(p[1]), lin(p[2])];
            (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2], c)
        })
        .filter(|(_, c)| c[0].max(c[1]).max(c[2]) < 0.97)
        .collect();
    if px.is_empty() {
        return None;
    }
    px.sort_by(|a, b| b.0.total_cmp(&a.0));
    let k = (px.len() / 10).max(1);
    let mut m = [0.0f32; 3];
    for (_, c) in &px[..k] {
        for i in 0..3 {
            m[i] += c[i] / k as f32;
        }
    }
    Some(m)
}

/// The Temp and Tint that make `m` neutral, `frac` of the way: the colour's log-ratio to grey is scaled by `frac` (mired is linear in it).
fn partial(m: [f32; 3], frac: f32) -> Option<(f32, f32)> {
    let mean = (m[0] + m[1] + m[2]) / 3.0;
    let geo = (m[0].max(1e-6) * m[1].max(1e-6) * m[2].max(1e-6)).cbrt();
    let mf = [(m[0] / geo).powf(frac) * mean, (m[1] / geo).powf(frac) * mean, (m[2] / geo).powf(frac) * mean];
    white_balance_for_neutral(mf).ok()
}

/// (mean chroma of the brightest tenth, share of the top third that is bright and blue, mean stops from middle grey).
fn scene(rgb: &[u8], w: u32, h: u32) -> (f32, f32, f32) {
    let mut by_y: Vec<(f32, f32)> = Vec::new(); // (luminance, chroma)
    let (mut stops, mut sky, mut top) = (0.0f64, 0u32, 0u32);
    for (i, px) in rgb.chunks_exact(3).enumerate() {
        let (r, g, b) = (lin(px[0]), lin(px[1]), lin(px[2]));
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
        by_y.push((y, (mx - mn) / (mx + mn).max(1e-4)));
        stops += f64::from((y.max(1e-4) / 0.18).log2());
        if (i as u32 / w) < h / 3 {
            top += 1;
            if y > 0.3 && b > r * 1.08 {
                sky += 1;
            }
        }
    }
    by_y.sort_by(|a, c| c.0.total_cmp(&a.0));
    let k = (by_y.len() / 10).max(1);
    let bright_chroma = by_y[..k].iter().map(|v| v.1).sum::<f32>() / k as f32;
    (bright_chroma, sky as f32 / top.max(1) as f32, (stops / by_y.len() as f64) as f32)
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
    let tsv = std::fs::read_to_string(args.next().expect("usage: auto_wb <auto_wb_pairs.tsv> [<page dir> <grey|bright> <fraction>]"))?;
    let page: Option<(String, String, f32)> = match (args.next(), args.next(), args.next()) {
        (Some(d), Some(e), Some(f)) => Some((d, e, f.parse().expect("a fraction"))),
        _ => None,
    };
    if page.is_none() {
        println!("photo\tgated\tiso\tstops\tlr_db\tde_asshot\tg_used\tg50\tg50_db\tg75\tg75_db\tg100\tg100_db\tb_used\tb50\tb50_db\tb75\tb75_db\tb100\tb100_db");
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
        let (grey_m, grey_used) = grey_mean(&neutral.rgb);
        let bright_m = bright_mean(&neutral.rgb);
        let (_, _, stops) = scene(&neutral.rgb, w, h);
        let gated = iso >= 1600.0 && stops <= -1.6;
        let name = f[2].rsplit('/').next().unwrap_or(f[2]);

        let base = params_of(&s);
        let with = |m: Option<[f32; 3]>, frac: f32| -> PipelineParams {
            let mut p = base;
            if let Some((t, n)) = m.and_then(|m| partial(m, frac)) {
                p.temp = t;
                p.tint = n;
            }
            p
        };
        if let Some((dir, which, frac)) = &page {
            let m = if which == "grey" { grey_m } else { bright_m };
            vp.params = with(m, *frac);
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
        let mut out = format!("{name}\t{}\t{iso:.0}\t{stops:+.2}\t{lr_db:+.1}\t{:.2}", u8::from(gated), mid_de(&shot, &lr_wb, w, h));
        for (m, used) in [(grey_m, grey_used), (bright_m, 0.1)] {
            out += &format!("\t{used:.2}");
            for frac in [0.5f32, 0.75, 1.0] {
                vp.params = with(m, frac);
                let r = vp.export_fit_rgb8(EDGE)?.rgb;
                out += &format!("\t{:.2}\t{:+.1}", mid_de(&r, &lr_wb, w, h), mean_ab(&r, w, h)[1] - own_b0);
            }
        }
        println!("{out}");
    }
    Ok(())
}
