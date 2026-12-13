//! #1079: does every Develop slider DO something, at every step, on real raws? Headless: no app, no catalog.
//!
//!   build.ps1 run -p storylight-pipeline --release --example slider_steps -- <out.tsv> <raw> [<raw> ...]
//!
//! For each raw and each slider, the picture is drawn at 256 px (the fit view) with the slider at -100, -50, -20, +20, +50, +100 (a one-sided slider at +20, +50,
//! +100; Exposure at +-1, +-2.5, +-5 EV), every other slider at its default, against the same raw with every slider at its default. A control that depends on another
//! (grading hue on that wheel's saturation, vignette midpoint on its amount, sharpen radius on its amount) is drawn twice: with the parent at 0, and with the parent
//! set, each against the picture with only the parent set. Per picture, against that baseline:
//!   mean   the mean |change| of the display luma, in levels of 255
//!   p95    the 95th percentile of that change
//!   dE     the mean per-pixel dE76 (how much of the picture moved, in colour too)
//! The table averages the raws. A slider is FLAT when the +-50 (or +50) step moves the picture under 2 levels and under 2 dE76 on average, and NOT MONOTONIC when a
//! bigger step in the same direction moves it LESS than the smaller step did. The raws are only read, and their names stay out of the output.
use std::collections::BTreeMap;
use storylight_pipeline::look::srgb8_to_lab;
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;

struct Slider {
    name: &'static str,
    values: &'static [f32],
    /// What the slider is drawn on: its parent (a wheel's saturation, the vignette's amount), or nothing.
    base: fn(&mut PipelineParams),
    set: fn(&mut PipelineParams, f32),
}

const SIGNED: &[f32] = &[-100.0, -50.0, -20.0, 20.0, 50.0, 100.0];
const POSITIVE: &[f32] = &[20.0, 50.0, 100.0];

fn none(_: &mut PipelineParams) {}

fn grading_two(p: &mut PipelineParams) {
    p.grading_sat[0] = 0.5;
    p.grading_sat[2] = 0.5;
    p.grading_hue[0] = 220.0;
    p.grading_hue[2] = 40.0;
}

fn sliders() -> Vec<Slider> {
    let s = |name, values, set| Slider { name, values, base: none, set };
    let on = |name, values, base, set| Slider { name, values, base, set };
    vec![
        s("Exposure (EV)", &[-5.0, -2.5, -1.0, 1.0, 2.5, 5.0], |p, v| p.exposure_ev = v),
        s("Contrast", SIGNED, |p, v| p.contrast = v / 100.0),
        s("Highlights", SIGNED, |p, v| p.highlights = v / 100.0),
        s("Shadows", SIGNED, |p, v| p.shadows = v / 100.0),
        s("Whites", SIGNED, |p, v| p.whites = v / 100.0),
        s("Blacks", SIGNED, |p, v| p.blacks = v / 100.0),
        s("Temp", SIGNED, |p, v| p.temp = v / 100.0),
        s("Tint", SIGNED, |p, v| p.tint = v / 100.0),
        s("Vibrance", SIGNED, |p, v| p.vibrance = v / 100.0),
        s("Saturation", SIGNED, |p, v| p.saturation = v / 100.0),
        s("Texture", &[-100.0, -50.0, -20.0, 20.0, 50.0, 100.0, 500.0], |p, v| p.texture = v / 100.0),
        s("Clarity", SIGNED, |p, v| p.clarity = v / 100.0),
        s("Dehaze", SIGNED, |p, v| p.dehaze = v / 100.0),
        s("Encrisp", SIGNED, |p, v| p.dehaze_adaptive = v / 100.0),
        s("Curve Highlights", SIGNED, |p, v| p.curve_highlights = v / 100.0),
        s("Curve Lights", SIGNED, |p, v| p.curve_lights = v / 100.0),
        s("Curve Darks", SIGNED, |p, v| p.curve_darks = v / 100.0),
        s("Curve Shadows", SIGNED, |p, v| p.curve_shadows = v / 100.0),
        s("Vignette amount", SIGNED, |p, v| p.vignette_amount = v / 100.0),
        s("Sharpen amount", &[20.0, 50.0, 100.0, 150.0], |p, v| p.sharpen_amount = v / 100.0),
        s("Noise luminance", POSITIVE, |p, v| p.noise_luminance = v / 100.0),
        s("Noise colour", POSITIVE, |p, v| p.noise_color = v / 100.0),
        s("HSL hue, all bands", SIGNED, |p, v| p.hsl_hue = [v / 100.0; 8]),
        s("HSL saturation, all bands", SIGNED, |p, v| p.hsl_sat = [v / 100.0; 8]),
        s("HSL luminance, all bands", SIGNED, |p, v| p.hsl_lum = [v / 100.0; 8]),
        // dependent controls: drawn with the parent at 0 (what a person sees when they reach for it first) ...
        s("[parent 0] Vignette midpoint", &[0.2, 0.8], |p, v| p.vignette_midpoint = v),
        s("[parent 0] Vignette feather", &[0.2, 0.8], |p, v| p.vignette_feather = v),
        s("[parent 0] Vignette roundness", &[-100.0, 100.0], |p, v| p.vignette_roundness = v / 100.0),
        s("[parent 0] Sharpen radius", &[0.5, 3.0], |p, v| p.sharpen_radius = v),
        s("[parent 0] Sharpen masking", &[50.0, 100.0], |p, v| p.sharpen_masking = v / 100.0),
        s("[parent 0] Grading global hue", &[90.0, 180.0, 270.0], |p, v| p.grading_hue[3] = v),
        s("[parent 0] Grading blending", &[0.0, 1.0], |p, v| p.grading_blending = v),
        s("[parent 0] Grading balance", &[-100.0, 100.0], |p, v| p.grading_balance = v / 100.0),
        // ... and with the parent set
        on("[parent set] Vignette midpoint", &[0.2, 0.8], |p| p.vignette_amount = -0.6, |p, v| p.vignette_midpoint = v),
        on("[parent set] Vignette feather", &[0.2, 0.8], |p| p.vignette_amount = -0.6, |p, v| p.vignette_feather = v),
        on("[parent set] Vignette roundness", &[-100.0, 100.0], |p| p.vignette_amount = -0.6, |p, v| p.vignette_roundness = v / 100.0),
        on("[parent set] Sharpen radius", &[0.5, 3.0], |p| p.sharpen_amount = 1.0, |p, v| p.sharpen_radius = v),
        on("[parent set] Sharpen masking", &[50.0, 100.0], |p| p.sharpen_amount = 1.0, |p, v| p.sharpen_masking = v / 100.0),
        on("[parent set] Grading global hue", &[90.0, 180.0, 270.0], |p| p.grading_sat[3] = 0.5, |p, v| p.grading_hue[3] = v),
        on("[parent set] Grading blending", &[0.0, 1.0], grading_two, |p, v| p.grading_blending = v),
        on("[parent set] Grading balance", &[-100.0, 100.0], grading_two, |p, v| p.grading_balance = v / 100.0),
    ]
}

fn luma8(r: u8, g: u8, b: u8) -> f32 {
    0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32
}

/// (mean |dY|, p95 |dY|, mean dE76) of `a` against `b`.
fn change(a: &[u8], b: &[u8]) -> (f32, f32, f32) {
    let n = a.len() / 3;
    let mut dy: Vec<f32> = Vec::with_capacity(n);
    let mut de = 0.0f64;
    for i in 0..n {
        let (p, q) = (&a[i * 3..i * 3 + 3], &b[i * 3..i * 3 + 3]);
        dy.push((luma8(p[0], p[1], p[2]) - luma8(q[0], q[1], q[2])).abs());
        let (x, y) = (srgb8_to_lab(p[0], p[1], p[2]), srgb8_to_lab(q[0], q[1], q[2]));
        de += (((x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2) + (x[2] - y[2]).powi(2)) as f64).sqrt();
    }
    let mean = dy.iter().sum::<f32>() / n as f32;
    dy.sort_by(|x, y| x.partial_cmp(y).unwrap());
    (mean, dy[((n - 1) as f32 * 0.95) as usize], (de / n as f64) as f32)
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().expect("usage: slider_steps <out.tsv> <raw> [<raw> ...]"));
    let raws: Vec<std::path::PathBuf> = args.map(std::path::PathBuf::from).collect();
    assert!(!raws.is_empty(), "name at least one raw");
    let sl = sliders();
    let mut tsv = String::from("raw\tslider\tvalue\tmean\tp95\tdE\n");
    let mut sum: BTreeMap<(usize, i32), [f32; 3]> = BTreeMap::new();
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    for (ri, raw) in raws.iter().enumerate() {
        let decoded = Viewport::decode_raw(raw, None, &CancelFlag::default(), true)?;
        vp.load_decoded(&decoded)?;
        let name = format!("raw{}", ri + 1);
        for (si, s) in sl.iter().enumerate() {
            let mut b = PipelineParams::default();
            (s.base)(&mut b);
            vp.params = b.clone();
            let base = vp.export_fit_rgb8(EDGE)?.rgb;
            for &v in s.values {
                let mut p = b.clone();
                (s.set)(&mut p, v);
                vp.params = p;
                let img = vp.export_fit_rgb8(EDGE)?.rgb;
                let (m, p95, de) = change(&img, &base);
                tsv.push_str(&format!("{name}\t{}\t{v}\t{m:.2}\t{p95:.1}\t{de:.2}\n", s.name));
                let e = sum.entry((si, (v * 10.0) as i32)).or_insert([0.0; 3]);
                e[0] += m;
                e[1] += p95;
                e[2] += de;
            }
        }
        println!("{name}: done");
    }
    std::fs::write(&out, tsv)?;
    let n = raws.len() as f32;
    println!("\nMean luma change in levels / p95 / mean dE76 against the same picture with the slider at its default, averaged over {} raws.", raws.len());
    for (si, s) in sl.iter().enumerate() {
        let at = |v: f32| sum[&(si, (v * 10.0) as i32)].map(|x| x / n);
        let cells: Vec<String> = s.values.iter().map(|&v| { let e = at(v); format!("{v:+}: {:.1}/{:.0}/{:.1}", e[0], e[1], e[2]) }).collect();
        // the size of a step: the larger of the luma and the colour change
        let size = |v: f32| { let e = at(v); e[0].max(e[2]) };
        let mut flags = Vec::new();
        let half: Vec<f32> = s.values.iter().copied().filter(|v| (v.abs() - 50.0).abs() < 1e-3).collect();
        if !half.is_empty() && half.iter().all(|&v| { let e = at(v); e[0] < 2.0 && e[2] < 2.0 }) {
            flags.push("FLAT at 50".to_string());
        }
        for sign in [-1.0f32, 1.0] {
            let mut side: Vec<f32> = s.values.iter().copied().filter(|v| v * sign > 0.0 && v.abs() < 400.0).collect();
            side.sort_by(|a, b| a.abs().partial_cmp(&b.abs()).unwrap());
            for w in side.windows(2) {
                if size(w[1]) + 0.3 < 0.9 * size(w[0]) {
                    flags.push(format!("NOT MONOTONIC {:+}->{:+}: {:.1} -> {:.1}", w[0], w[1], size(w[0]), size(w[1])));
                }
            }
        }
        println!("{:<34} {}   {}", s.name, cells.join("   "), flags.join("; "));
    }
    Ok(())
}
