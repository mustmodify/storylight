//! Why does Develop look duller and darker than Lightroom? Renders one raw the
//! way we do today and with each piece of Adobe's default rendering added,
//! measures each, and writes a side-by-side strip.
//!
//! Adobe's default (DNG SDK `dng_render`): exposure = user + baseline; a small
//! soft black point ("Shadows 5"); the profile's tone curve, or Adobe's default
//! one when it has none, in linear ProPhoto with hue kept; sRGB encode.
//!
//!   cargo run --release -p storylight-pipeline --example default_look -- <raw> <out.jpg> [baseline EV]

use anyhow::Result;
use storylight_pipeline::acr3_curve::{acr3_default, rgb_tone};
use storylight_pipeline::color::{camera_neutral, ColorProfile};
use storylight_pipeline::{dcp, demosaic_half_with};

/// Linear sRGB (D65) -> linear ProPhoto (D50), Bradford-adapted.
const SRGB_TO_PP: [[f32; 3]; 3] = [
    [0.529_3, 0.330_0, 0.140_7],
    [0.098_4, 0.873_4, 0.028_2],
    [0.016_9, 0.117_7, 0.865_4],
];

fn mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn inv(m: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let d = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            let (a, b) = ((j + 1) % 3, (j + 2) % 3);
            let (c, e) = ((i + 1) % 3, (i + 2) % 3);
            r[i][j] = (m[a][c] * m[b][e] - m[a][e] * m[b][c]) / d;
        }
    }
    r
}

fn srgb_encode(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn gamma22(v: f32) -> f32 {
    v.clamp(0.0, 1.0).powf(1.0 / 2.2)
}

/// The SDK's exposure ramp: black point with a soft quadratic toe, then a
/// linear stretch so `white` maps to 1.
fn ramp(x: f32, white: f32, black: f32) -> f32 {
    let slope = 1.0 / (white - black);
    let radius = (0.5 * black).min((1.0 / 16.0) / slope);
    if x <= black - radius {
        0.0
    } else if x >= black + radius {
        ((x - black) * slope).min(1.0)
    } else {
        let y = x - (black - radius);
        slope / (4.0 * radius) * y * y
    }
}

struct Stats {
    mean: f32,
    median: f32,
    sat: f32,
    clipped: f32,
}

fn stats(px: &[[u8; 3]]) -> Stats {
    let mut lum: Vec<f32> = px.iter().map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32).collect();
    let mean = lum.iter().sum::<f32>() / lum.len() as f32;
    lum.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = lum[lum.len() / 2];
    let sat = px
        .iter()
        .map(|p| {
            let mx = p.iter().copied().max().unwrap() as f32;
            let mn = p.iter().copied().min().unwrap() as f32;
            if mx > 0.0 { (mx - mn) / mx } else { 0.0 }
        })
        .sum::<f32>()
        / px.len() as f32;
    let clipped = px.iter().filter(|p| p.iter().any(|c| *c >= 254)).count() as f32 / px.len() as f32;
    Stats { mean, median, sat, clipped }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: default_look <raw> <out.jpg> [baseline EV]");
    let out = args.next().unwrap_or_else(|| "default_look.jpg".into());
    let baseline: f32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let raw = rawler::decode_file(std::path::Path::new(&path))?;
    let model = format!("{} {}", raw.clean_make, raw.clean_model);

    let profiles = dcp::for_camera(&model);
    let adobe_path = profiles.get("Adobe Standard").expect("no Adobe Standard profile for this camera");
    let d = dcp::read(adobe_path)?;
    println!(
        "{model}: Adobe Standard tone curve: {}, baseline offset: {:?}, black render: {:?}, look table: {}",
        d.tone_curve.as_ref().map(|c| format!("{} pts", c.len())).unwrap_or("none".into()),
        d.baseline_exposure_offset,
        d.default_black_render,
        d.look_table.is_some()
    );
    let adobe = ColorProfile::from_dcp(&d, 1).expect("forward matrix");
    let neutral = camera_neutral(&raw);
    let (lin_neutral, w, h) = demosaic_half_with(&raw, &neutral)?;
    let (lin_adobe, _, _) = demosaic_half_with(&raw, &adobe)?;

    let pp_to_srgb = inv(&SRGB_TO_PP);
    let ev = baseline + d.baseline_exposure_offset.unwrap_or(0.0);
    let white = 1.0 / 2f32.powf(ev.max(0.0));
    let black = if d.default_black_render == Some(1) { 0.0 } else { 0.005 };
    let adobe_default = |rgb: [f32; 3], curve: bool| -> [f32; 3] {
        let pp = mul(&SRGB_TO_PP, rgb).map(|c| ramp(c.max(0.0), white, black));
        let pp = if curve { rgb_tone(pp, acr3_default) } else { pp };
        mul(&pp_to_srgb, pp)
    };

    // Every 4th pixel of the half-res image is plenty for these statistics.
    let step = 4usize;
    let (sw, sh) = ((w as usize) / step, (h as usize) / step);
    type Variant<'a> = (&'a str, Box<dyn Fn(usize) -> [u8; 3] + 'a>);
    let at = |buf: &[f32], i: usize| [buf[i], buf[i + 1], buf[i + 2]];
    let enc = |v: [f32; 3], f: fn(f32) -> f32| v.map(|c| (f(c) * 255.0).round() as u8);
    let variants: Vec<Variant> = vec![
        ("today: camera matrix, 2.2", Box::new(|i| enc(at(&lin_neutral, i), gamma22))),
        ("Adobe Standard, 2.2", Box::new(|i| enc(at(&lin_adobe, i), gamma22))),
        ("+ exposure ramp, sRGB", Box::new(|i| enc(adobe_default(at(&lin_adobe, i), false), srgb_encode))),
        ("+ Adobe default curve", Box::new(|i| enc(adobe_default(at(&lin_adobe, i), true), srgb_encode))),
    ];

    let gap = 6usize;
    let mut strip = image::RgbImage::from_pixel(((sw + gap) * (variants.len() + 1)) as u32, sh as u32, image::Rgb([20, 20, 22]));
    for (k, (name, f)) in variants.iter().enumerate() {
        let mut px = Vec::with_capacity(sw * sh);
        for y in 0..sh {
            for x in 0..sw {
                let i = ((y * step) * w as usize + x * step) * 3;
                let p = f(i);
                strip.put_pixel(((sw + gap) * k + x) as u32, y as u32, image::Rgb(p));
                px.push(p);
            }
        }
        let s = stats(&px);
        println!("{name:<30} mean {:>5.1}  median {:>5.1}  saturation {:.3}  clipped {:>5.2}%", s.mean, s.median, s.sat, s.clipped * 100.0);
    }

    // The camera's own JPEG, as an outside reference (not Lightroom's look).
    let jpeg = rawler::analyze::extract_preview_pixels(std::path::Path::new(&path), &Default::default())?.into_rgb8();
    let jpeg = image::RgbImage::from_raw(jpeg.width(), jpeg.height(), jpeg.into_raw()).unwrap();
    let jpeg = image::imageops::resize(&jpeg, sw as u32, sh as u32, image::imageops::FilterType::Triangle);
    let px: Vec<[u8; 3]> = jpeg.pixels().map(|p| p.0).collect();
    let s = stats(&px);
    println!("{:<30} mean {:>5.1}  median {:>5.1}  saturation {:.3}  clipped {:>5.2}%", "camera JPEG (reference)", s.mean, s.median, s.sat, s.clipped * 100.0);
    image::imageops::replace(&mut strip, &jpeg, ((sw + gap) * variants.len()) as i64, 0);
    strip.save(&out)?;
    println!("wrote {out}: left to right as listed, camera JPEG last (orientation not applied)");
    Ok(())
}
