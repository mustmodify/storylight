//! #71 step 2 / #685 step 5, measure-first: how close can an Auto get to Lightroom's Auto, leaving each photo out?
//!
//!   cargo run -p storylight-pipeline --release --example auto_fit -- <set.tsv>
//!
//! `set.tsv`: one photo per line, tab separated: raw path, Lightroom's Auto export (JPEG, white balance As Shot),
//! then Lightroom's Exposure Contrast Highlights Shadows Whites Blacks Vibrance Saturation read from its XMP. For
//! each photo, with that photo left out of every fit, four renders at 256 px are held against Lightroom's export
//! (resized), by the mean per-pixel dE76 over the middle 60% of the frame (the export has lens correction on, this
//! render has none):
//!   neutral      every slider 0
//!   LR numbers   Lightroom's own slider values put on Storylight's sliders (what copying them does)
//!   recipe       the other photos' median Contrast .. Saturation, and Exposure from a line through the other
//!                photos' (mean log2 luminance of the neutral render, Lightroom's Exposure)
//!   solve        `look::solve_opts` (white balance kept) against the mean look of the other photos' exports
//! Reads the raws and the exports only.
use storylight_pipeline::look::{measure, solve_opts, srgb8_to_lab, LookTargets};
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;

struct Row {
    raw: String,
    jpg: String,
    lr: [f32; 8], // exposure, contrast, highlights, shadows, whites, blacks, vibrance, saturation
}

struct Seen {
    stat: f32, // mean log2(Y / 0.18) of the neutral render
    look: LookTargets,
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

fn lin(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn log_mean(rgb: &[u8]) -> f32 {
    let mut sum = 0.0f64;
    let n = rgb.len() / 3;
    for px in rgb.chunks_exact(3) {
        let y = 0.2126 * lin(px[0]) + 0.7152 * lin(px[1]) + 0.0722 * lin(px[2]);
        sum += ((y.max(1e-4)) / 0.18).log2() as f64;
    }
    (sum / n as f64) as f32
}

fn mid_de(a: &[u8], b: &[u8], w: u32, h: u32) -> f32 {
    let (x0, x1, y0, y1) = ((w as f32 * 0.2) as u32, (w as f32 * 0.8) as u32, (h as f32 * 0.2) as u32, (h as f32 * 0.8) as u32);
    let (mut sum, mut n) = (0.0f64, 0u32);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * w + x) * 3) as usize;
            let p = srgb8_to_lab(a[i], a[i + 1], a[i + 2]);
            let q = srgb8_to_lab(b[i], b[i + 1], b[i + 2]);
            sum += (((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)) as f64).sqrt();
            n += 1;
        }
    }
    (sum / n as f64) as f32
}

fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// Least squares line y = a + b x.
fn line(x: &[f32], y: &[f32]) -> (f32, f32) {
    let n = x.len() as f32;
    let (mx, my) = (x.iter().sum::<f32>() / n, y.iter().sum::<f32>() / n);
    let sxx: f32 = x.iter().map(|v| (v - mx).powi(2)).sum();
    let sxy: f32 = x.iter().zip(y).map(|(a, b)| (a - mx) * (b - my)).sum();
    let b = if sxx > 1e-9 { sxy / sxx } else { 0.0 };
    (my - b * mx, b)
}

fn mean_look(all: &[&LookTargets]) -> LookTargets {
    let n = all.len() as f32;
    let mut t = *all[0];
    for f in [&mut t.colour.cast_a, &mut t.colour.cast_b, &mut t.colour.chroma_mean, &mut t.colour.chroma_p90, &mut t.light.clip_white] {
        *f = 0.0;
    }
    t.light.lstar_p = [0.0; 9];
    t.light.face_lstar = None;
    for l in all {
        t.colour.cast_a += l.colour.cast_a / n;
        t.colour.cast_b += l.colour.cast_b / n;
        t.colour.chroma_mean += l.colour.chroma_mean / n;
        t.colour.chroma_p90 += l.colour.chroma_p90 / n;
        t.light.clip_white += l.light.clip_white / n;
        for i in 0..9 {
            t.light.lstar_p[i] += l.light.lstar_p[i] / n;
        }
    }
    t
}

fn open(raw: &str) -> anyhow::Result<Viewport> {
    let decoded = Viewport::decode_raw(std::path::Path::new(raw), None, &CancelFlag::default(), true)?;
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    vp.load_decoded(&decoded)?;
    Ok(vp)
}

fn main() -> anyhow::Result<()> {
    let tsv = std::fs::read_to_string(std::env::args().nth(1).expect("usage: auto_fit <set.tsv>"))?;
    let rows: Vec<Row> = tsv
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let mut lr = [0.0f32; 8];
            for (i, slot) in lr.iter_mut().enumerate() {
                *slot = f[2 + i].trim().parse().expect("a number");
            }
            Row { raw: f[0].to_string(), jpg: f[1].to_string(), lr }
        })
        .collect();

    // Pass 1: each photo's neutral statistic, and the look and pixels of Lightroom's export at the render's size.
    let mut seen = Vec::new();
    let mut theirs: Vec<Vec<u8>> = Vec::new();
    let mut dims = Vec::new();
    for r in &rows {
        let mut vp = open(&r.raw)?;
        vp.params = PipelineParams::default();
        let base = vp.export_fit_rgb8(EDGE)?;
        let jpg = image::open(&r.jpg)?.to_rgb8();
        let small = image::imageops::resize(&jpg, base.w, base.h, image::imageops::FilterType::Lanczos3).into_raw();
        let aspect = (jpg.width() as f32 / jpg.height() as f32) / (base.w as f32 / base.h as f32);
        if !(0.97..1.03).contains(&aspect) {
            println!("note: {} has another aspect than the render ({aspect:.2}); its pixels are stretched", r.jpg);
        }
        seen.push(Seen { stat: log_mean(&base.rgb), look: measure(&small, base.w, base.h, None) });
        theirs.push(small);
        dims.push((base.w, base.h));
    }

    println!("{:<34} {:>8} {:>10} {:>8} {:>8}   (mean px dE76 vs Lightroom's Auto, middle 60%)", "photo", "neutral", "LR numbers", "recipe", "solve");
    let mut total = [0.0f32; 4];
    for (i, r) in rows.iter().enumerate() {
        let others: Vec<usize> = (0..rows.len()).filter(|&j| j != i).collect();
        // the recipe, from the others
        let stats: Vec<f32> = others.iter().map(|&j| seen[j].stat).collect();
        let exps: Vec<f32> = others.iter().map(|&j| rows[j].lr[0]).collect();
        let (a, b) = line(&stats, &exps);
        let mut recipe = [0.0f32; 8];
        recipe[0] = a + b * seen[i].stat;
        for k in 1..8 {
            recipe[k] = median(others.iter().map(|&j| rows[j].lr[k]).collect());
        }
        let target = mean_look(&others.iter().map(|&j| &seen[j].look).collect::<Vec<_>>());

        let mut vp = open(&r.raw)?;
        let (w, h) = dims[i];
        let mut draw = |p: &PipelineParams| -> anyhow::Result<(Vec<u8>, u32, u32)> {
            vp.params = *p;
            let img = vp.export_fit_rgb8(EDGE)?;
            Ok((img.rgb, img.w, img.h))
        };
        let neutral = PipelineParams::default();
        let solved = solve_opts(&mut draw, &neutral, &target, None, false)?;
        let mut de = [0.0f32; 4];
        for (k, p) in [neutral, params_of(&r.lr), params_of(&recipe), solved.params].iter().enumerate() {
            let (rgb, ..) = draw(p)?;
            de[k] = mid_de(&rgb, &theirs[i], w, h);
            total[k] += de[k] / rows.len() as f32;
        }
        let name = r.jpg.rsplit('/').next().unwrap_or(&r.jpg);
        println!("{:<34} {:>8.2} {:>10.2} {:>8.2} {:>8.2}", &name[..name.len().min(34)], de[0], de[1], de[2], de[3]);
        let s = solved.params;
        println!(
            "    LR: exp {:+.2} con {:+.0} hi {:+.0} sh {:+.0} wh {:+.0} bl {:+.0} vib {:+.0} sat {:+.0} | recipe exp {:+.2} | solve: exp {:+.2} con {:+.0} hi {:+.0} sh {:+.0} wh {:+.0} bl {:+.0} vib {:+.0} sat {:+.0}",
            r.lr[0], r.lr[1], r.lr[2], r.lr[3], r.lr[4], r.lr[5], r.lr[6], r.lr[7], recipe[0], s.exposure_ev, s.contrast * 100.0, s.highlights * 100.0, s.shadows * 100.0, s.whites * 100.0, s.blacks * 100.0, s.vibrance * 100.0, s.saturation * 100.0
        );
    }
    println!("{:<34} {:>8.2} {:>10.2} {:>8.2} {:>8.2}", "MEAN", total[0], total[1], total[2], total[3]);
    let stats: Vec<f32> = seen.iter().map(|s| s.stat).collect();
    let exps: Vec<f32> = rows.iter().map(|r| r.lr[0]).collect();
    let (a, b) = line(&stats, &exps);
    println!("Exposure line over all {}: {a:+.2} {b:+.2} x (mean log2 luminance of the neutral render)", rows.len());
    for k in 1..8 {
        let v: Vec<f32> = rows.iter().map(|r| r.lr[k]).collect();
        println!("  slider {k}: median {:+.0}, range {:+.0} .. {:+.0}", median(v.clone()), v.iter().cloned().fold(f32::MAX, f32::min), v.iter().cloned().fold(f32::MIN, f32::max));
    }
    Ok(())
}
