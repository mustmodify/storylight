//! #71 / #734, measure-first: what a grey-world white balance does to a photo, held against what Lightroom's Auto WB does to it.
//!
//!   cargo run -p storylight-pipeline --release --example auto_wb -- <auto_wb_pairs.tsv>
//!
//! `auto_wb_pairs.tsv` (tools/lr-calibration/auto_set.py): raw path, an export that shows the as-shot cast, Lightroom's Auto WB + Auto
//! export, that export's eight sliders (Exposure .. Saturation); the columns after are for the scene facts and are ignored here.
//! Storylight's Temp and Tint are relative gains (-100..100), Lightroom's are Kelvin and tint, so the two are compared as what they do to the
//! picture: the move of the middle 60%'s mean a* and b* (CIELAB) from the as-shot cast. Per photo, at 256 px:
//!   LR move     the Auto WB export's mean (a*, b*) minus the as-shot export's
//!   our move    our grey-world estimate rendered, minus the as-shot render (both with the Auto WB export's sliders)
//!   dE as shot  the as-shot render held against Lightroom's Auto WB export (mean per-pixel dE76, middle 60%)
//!   dE grey     the grey-world render held against it
//! The estimate is LightCraft's idea (auto.rs there): the mean linear colour of the mid-tone, low-chroma pixels, made neutral through
//! `color::white_balance_for_neutral`. `used` is the share of pixels that qualified (its confidence).
//! Scene facts, from the neutral as-shot render: the mean chroma of the brightest tenth (saturated light), the share of the top third that is
//! bright and blue (sky), and the mean luminance in stops from middle grey.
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

/// Grey world over the mid-tone, low-chroma pixels of an sRGB8 render: (temp, tint) in -1..1 and the share of pixels used.
fn grey_world(rgb: &[u8]) -> (Option<(f32, f32)>, f32) {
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
    let share = used as f32 / n.max(1) as f32;
    if used == 0 {
        return (None, 0.0);
    }
    let m = [sum[0] as f32 / used as f32, sum[1] as f32 / used as f32, sum[2] as f32 / used as f32];
    (white_balance_for_neutral(m).ok(), share)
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
    let tsv = std::fs::read_to_string(std::env::args().nth(1).expect("usage: auto_wb <auto_wb_pairs.tsv>"))?;
    println!("photo\tused\test_temp\test_tint\tlr_da\tlr_db\tour_da\tour_db\tde_asshot\tde_grey\tbright_chroma\tsky\tstops");
    for line in tsv.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        let mut s = [0.0f32; 8];
        for (i, slot) in s.iter_mut().enumerate() {
            *slot = f[3 + i].trim().parse().expect("a number");
        }
        let mut vp = open(f[0])?;
        vp.params = PipelineParams::default();
        let neutral = vp.export_fit_rgb8(EDGE)?;
        let (w, h) = (neutral.w, neutral.h);
        let (est, used) = grey_world(&neutral.rgb);
        let (bright_chroma, sky, stops) = scene(&neutral.rgb, w, h);

        let mut draw = |p: &PipelineParams| -> anyhow::Result<Vec<u8>> {
            vp.params = *p;
            Ok(vp.export_fit_rgb8(EDGE)?.rgb)
        };
        let base = params_of(&s);
        let shot = draw(&base)?;
        let mut grey_p = base;
        if let Some((t, n)) = est {
            grey_p.temp = t;
            grey_p.tint = n;
        }
        let grey = draw(&grey_p)?;
        let lr_shot = load(f[1], w, h)?;
        let lr_wb = load(f[2], w, h)?;

        let (a0, a1) = (mean_ab(&lr_shot, w, h), mean_ab(&lr_wb, w, h));
        let (o0, o1) = (mean_ab(&shot, w, h), mean_ab(&grey, w, h));
        let name = f[2].rsplit('/').next().unwrap_or(f[2]);
        println!(
            "{name}\t{used:.2}\t{:+.0}\t{:+.0}\t{:+.1}\t{:+.1}\t{:+.1}\t{:+.1}\t{:.2}\t{:.2}\t{bright_chroma:.2}\t{sky:.2}\t{stops:+.2}",
            est.map_or(0.0, |e| e.0 * 100.0),
            est.map_or(0.0, |e| e.1 * 100.0),
            a1[0] - a0[0],
            a1[1] - a0[1],
            o1[0] - o0[0],
            o1[1] - o0[1],
            mid_de(&shot, &lr_wb, w, h),
            mid_de(&grey, &lr_wb, w, h),
        );
    }
    Ok(())
}
