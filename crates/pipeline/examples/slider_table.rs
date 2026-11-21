//! #489: a measured table of what each Develop slider does, on real raws, at the screen's fit view.
//!
//!   cargo run -p storylight-pipeline --release --example slider_table -- <out.tsv> <raw> [<raw> ...]
//!
//! For each raw and each slider, the picture is drawn at 256 px (the fit view: the working image shown several times smaller, which is how a
//! person judges a slider) at the slider's -100, -50, +50 and +100 (a one-sided slider at half and full travel; Exposure at +-2.5 and +-5 EV;
//! Texture also at +500, its range's end), against the same raw with every slider at 0. Per picture:
//!   spread  the display luma's p95 - p5 in levels of 255 (the audit's measure), and its change against the neutral picture
//!   dL      the mean change of L* over the picture (signed: darker is negative)
//!   dE      the mean per-pixel dE76 against the neutral picture (how much of the picture the slider moved, whatever the direction)
//! The raws are only read. Writes a TSV of every picture and prints the table averaged over the raws.
use std::collections::BTreeMap;
use storylight_pipeline::look::srgb8_to_lab;
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;

struct Slider {
    name: &'static str,
    /// The slider's UI values to draw, and what turns one into the parameter.
    values: &'static [f32],
    set: fn(&mut PipelineParams, f32),
}

const SIGNED: &[f32] = &[-100.0, -50.0, 50.0, 100.0];
const POSITIVE: &[f32] = &[50.0, 100.0];

fn sliders() -> Vec<Slider> {
    vec![
        Slider { name: "Exposure (EV: +-5, +-2.5)", values: &[-5.0, -2.5, 2.5, 5.0], set: |p, v| p.exposure_ev = v },
        Slider { name: "Contrast", values: SIGNED, set: |p, v| p.contrast = v / 100.0 },
        Slider { name: "Highlights", values: SIGNED, set: |p, v| p.highlights = v / 100.0 },
        Slider { name: "Shadows", values: SIGNED, set: |p, v| p.shadows = v / 100.0 },
        Slider { name: "Whites", values: SIGNED, set: |p, v| p.whites = v / 100.0 },
        Slider { name: "Blacks", values: SIGNED, set: |p, v| p.blacks = v / 100.0 },
        Slider { name: "Temp", values: SIGNED, set: |p, v| p.temp = v / 100.0 },
        Slider { name: "Tint", values: SIGNED, set: |p, v| p.tint = v / 100.0 },
        Slider { name: "Vibrance", values: SIGNED, set: |p, v| p.vibrance = v / 100.0 },
        Slider { name: "Saturation", values: SIGNED, set: |p, v| p.saturation = v / 100.0 },
        Slider { name: "Texture (also +500)", values: &[-100.0, -50.0, 50.0, 100.0, 500.0], set: |p, v| p.texture = v / 100.0 },
        Slider { name: "Clarity", values: SIGNED, set: |p, v| p.clarity = v / 100.0 },
        Slider { name: "Dehaze", values: SIGNED, set: |p, v| p.dehaze = v / 100.0 },
        Slider { name: "Encrisp", values: SIGNED, set: |p, v| p.dehaze_adaptive = v / 100.0 },
        Slider { name: "Curve Highlights", values: SIGNED, set: |p, v| p.curve_highlights = v / 100.0 },
        Slider { name: "Curve Lights", values: SIGNED, set: |p, v| p.curve_lights = v / 100.0 },
        Slider { name: "Curve Darks", values: SIGNED, set: |p, v| p.curve_darks = v / 100.0 },
        Slider { name: "Curve Shadows", values: SIGNED, set: |p, v| p.curve_shadows = v / 100.0 },
        Slider { name: "Vignette amount", values: SIGNED, set: |p, v| p.vignette_amount = v / 100.0 },
        Slider { name: "Sharpen amount (75, 150)", values: &[75.0, 150.0], set: |p, v| p.sharpen_amount = v / 100.0 },
        Slider { name: "Noise luminance", values: POSITIVE, set: |p, v| p.noise_luminance = v / 100.0 },
        Slider { name: "Noise colour", values: POSITIVE, set: |p, v| p.noise_color = v / 100.0 },
    ]
}

struct Shot {
    spread: f32,
    mean_l: f32,
    rgb: Vec<u8>,
}

fn luma8(r: u8, g: u8, b: u8) -> f32 {
    0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32
}

fn shot(rgb: Vec<u8>) -> Shot {
    let mut ys: Vec<f32> = rgb.chunks_exact(3).map(|p| luma8(p[0], p[1], p[2])).collect();
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |q: f32| ys[((ys.len() - 1) as f32 * q) as usize];
    let n = rgb.len() / 3;
    let mean_l = rgb.chunks_exact(3).map(|p| srgb8_to_lab(p[0], p[1], p[2])[0]).sum::<f32>() / n as f32;
    Shot { spread: at(0.95) - at(0.05), mean_l, rgb }
}

fn mean_de(a: &[u8], b: &[u8]) -> f32 {
    let n = a.len() / 3;
    let mut sum = 0.0f64;
    for i in 0..n {
        let x = srgb8_to_lab(a[i * 3], a[i * 3 + 1], a[i * 3 + 2]);
        let y = srgb8_to_lab(b[i * 3], b[i * 3 + 1], b[i * 3 + 2]);
        sum += (((x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2) + (x[2] - y[2]).powi(2)) as f64).sqrt();
    }
    (sum / n as f64) as f32
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().expect("usage: slider_table <out.tsv> <raw> [<raw> ...]"));
    let raws: Vec<std::path::PathBuf> = args.map(std::path::PathBuf::from).collect();
    assert!(!raws.is_empty(), "name at least one raw");
    let sl = sliders();
    let mut tsv = String::from("raw\tslider\tvalue\tspread\tspread_change\td_L\tdE\n");
    // (slider, value) -> [spread_change, dL, dE] summed over raws, and the neutral spreads
    let mut sum: BTreeMap<(usize, i32), [f32; 3]> = BTreeMap::new();
    let mut neutral_spread = 0.0f32;
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    for raw in &raws {
        let decoded = Viewport::decode_raw(raw, None, &CancelFlag::default(), true)?;
        vp.load_decoded(&decoded)?;
        vp.params = PipelineParams::default();
        let base = shot(vp.export_fit_rgb8(EDGE)?.rgb);
        neutral_spread += base.spread;
        let name = raw.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        println!("{name}: neutral spread {:.0}, mean L* {:.1}", base.spread, base.mean_l);
        for (si, s) in sl.iter().enumerate() {
            for &v in s.values {
                let mut p = PipelineParams::default();
                (s.set)(&mut p, v);
                vp.params = p;
                let img = shot(vp.export_fit_rgb8(EDGE)?.rgb);
                let (ds, dl, de) = (img.spread - base.spread, img.mean_l - base.mean_l, mean_de(&img.rgb, &base.rgb));
                tsv.push_str(&format!("{name}\t{}\t{v}\t{:.1}\t{ds:+.1}\t{dl:+.2}\t{de:.2}\n", s.name, img.spread));
                let e = sum.entry((si, (v * 10.0) as i32)).or_insert([0.0; 3]);
                e[0] += ds;
                e[1] += dl;
                e[2] += de;
            }
        }
    }
    std::fs::write(&out, tsv)?;
    let n = raws.len() as f32;
    println!("\nneutral spread (mean of {} raws): {:.0} levels of 255. Per slider value: spread change / mean dL* / mean dE76 against the neutral picture, averaged over the raws.", raws.len(), neutral_spread / n);
    for (si, s) in sl.iter().enumerate() {
        let cells: Vec<String> = s
            .values
            .iter()
            .map(|&v| {
                let e = sum[&(si, (v * 10.0) as i32)];
                format!("{v:+}: {:+.1} / {:+.2} / {:.2}", e[0] / n, e[1] / n, e[2] / n)
            })
            .collect();
        println!("{:<28} {}", s.name, cells.join("   "));
    }
    Ok(())
}
