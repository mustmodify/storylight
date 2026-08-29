//! Calibrate our default render against a Lightroom export of the same raw.
//!
//! Lines the two up (trying the four quarter-turns), then, for each band of
//! scene brightness in our linear Adobe Standard render, reads off what
//! Lightroom output: that is Lightroom's effective tone curve, highlight
//! handling included. Fits the exposure that best matches it under Adobe's
//! default curve, and prints both side by side, plus saturation by band.
//!
//!   cargo run --release -p storylight-pipeline --example lr_calibrate -- <raw> <lightroom.jpg>

use anyhow::Result;
use storylight_pipeline::acr3_curve::{acr3_default, rgb_tone};
use storylight_pipeline::color::ColorProfile;
use storylight_pipeline::{dcp, demosaic_half_with};

const SRGB_TO_PP: [[f32; 3]; 3] = [
    [0.529_3, 0.330_0, 0.140_7],
    [0.098_4, 0.873_4, 0.028_2],
    [0.016_9, 0.117_7, 0.865_4],
];
const PP_TO_SRGB: [[f32; 3]; 3] = [
    [2.034_2, -0.727_6, -0.306_6],
    [-0.228_8, 1.231_7, -0.002_9],
    [-0.008_6, -0.153_3, 1.161_9],
];

fn mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}
fn enc(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}
fn dec(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}
fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}
fn sat(c: [f32; 3]) -> f32 {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    if mx > 0.0 { (mx - mn) / mx } else { 0.0 }
}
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
/// Adobe's default rendering of one linear sRGB pixel at `ev`, encoded.
fn adobe(rgb: [f32; 3], ev: f32) -> [f32; 3] {
    let white = 1.0 / 2f32.powf(ev.max(0.0));
    let pp = mul(&SRGB_TO_PP, rgb).map(|c| ramp(c.max(0.0), white, 0.005));
    mul(&PP_TO_SRGB, rgb_tone(pp, acr3_default)).map(enc)
}

/// Box-downsample an RGB float image to `ow` x `oh`.
fn shrink(src: &[[f32; 3]], w: usize, h: usize, ow: usize, oh: usize) -> Vec<[f32; 3]> {
    let mut out = vec![[0.0; 3]; ow * oh];
    for oy in 0..oh {
        for ox in 0..ow {
            let (x0, x1) = (ox * w / ow, ((ox + 1) * w / ow).max(ox * w / ow + 1));
            let (y0, y1) = (oy * h / oh, ((oy + 1) * h / oh).max(oy * h / oh + 1));
            let mut s = [0.0f32; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = src[y * w + x];
                    for c in 0..3 {
                        s[c] += p[c];
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as f32;
            out[oy * ow + ox] = s.map(|v| v / n);
        }
    }
    out
}

/// Quarter-turn `k` (0..4, clockwise) of a w x h image.
fn turn(src: &[[f32; 3]], w: usize, h: usize, k: usize) -> (Vec<[f32; 3]>, usize, usize) {
    let mut img = (src.to_vec(), w, h);
    for _ in 0..k {
        let (s, w, h) = img;
        let mut o = vec![[0.0; 3]; w * h];
        for y in 0..h {
            for x in 0..w {
                o[x * h + (h - 1 - y)] = s[y * w + x];
            }
        }
        img = (o, h, w);
    }
    img
}

/// The new default look (base_tone.rs), encoded.
fn newdef(rgb: [f32; 3]) -> [f32; 3] {
    storylight_pipeline::base_tone::apply(rgb).map(storylight_pipeline::base_tone::srgb_encode)
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let raw_path = args.next().expect("usage: lr_calibrate <raw> <lightroom.jpg>");
    let lr_path = args.next().expect("usage: lr_calibrate <raw> <lightroom.jpg>");
    let raw = rawler::decode_file(std::path::Path::new(&raw_path))?;
    let model = format!("{} {}", raw.clean_make, raw.clean_model);
    let d = dcp::read(dcp::for_camera(&model).get("Adobe Standard").expect("Adobe Standard"))?;
    let profile = ColorProfile::from_dcp(&d, d.slot_for(storylight_pipeline::color::daylight_weight(&raw))).expect("forward matrix");
    let (lin, w, h) = demosaic_half_with(&raw, &profile)?;
    let ours: Vec<[f32; 3]> = lin.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();

    let lr = image::open(&lr_path)?.to_rgb8();
    let (lw, lh) = (lr.width() as usize, lr.height() as usize);
    let lr_lin: Vec<[f32; 3]> = lr.pixels().map(|p| p.0.map(|c| dec(c as f32 / 255.0))).collect();
    println!("{model}: ours {w}x{h} (sensor), Lightroom {lw}x{lh}");

    // Work at ~240 px on the long side; pick the quarter-turn that lines up.
    let (ow, oh) = if lw >= lh { (240, 240 * lh / lw) } else { (240 * lw / lh, 240) };
    let lr_small = shrink(&lr_lin, lw, lh, ow, oh);
    let mut best = (f32::MAX, 0usize, Vec::new());
    for k in 0..4 {
        let (t, tw, th) = turn(&ours, w as usize, h as usize, k);
        if (tw >= th) != (ow >= oh) {
            continue;
        }
        let s = shrink(&t, tw, th, ow, oh);
        // Compare structure only: correlation of log luma.
        let a: Vec<f32> = s.iter().map(|p| (luma(*p) + 1e-4).ln()).collect();
        let b: Vec<f32> = lr_small.iter().map(|p| (luma(*p) + 1e-4).ln()).collect();
        let (ma, mb) = (a.iter().sum::<f32>() / a.len() as f32, b.iter().sum::<f32>() / b.len() as f32);
        let cov: f32 = a.iter().zip(&b).map(|(x, y)| (x - ma) * (y - mb)).sum();
        let va: f32 = a.iter().map(|x| (x - ma).powi(2)).sum();
        let vb: f32 = b.iter().map(|y| (y - mb).powi(2)).sum();
        let r = cov / (va * vb).sqrt();
        println!("  quarter-turn {k}: correlation {r:.3}");
        if -r < best.0 {
            best = (-r, k, s);
        }
    }
    let ours_small = best.2;
    println!("  using quarter-turn {}", best.1);

    // Lightroom's effective curve: bin our linear luma by stop.
    let bins = 14usize; // stops -12 .. +2 relative to white
    let mut groups: Vec<Vec<(f32, f32, f32, [f32; 3])>> = vec![Vec::new(); bins];
    for (o, l) in ours_small.iter().zip(&lr_small) {
        let y = luma(*o);
        if y <= 0.0 {
            continue;
        }
        let stop = y.log2();
        let b = ((stop + 12.0).floor() as isize).clamp(0, bins as isize - 1) as usize;
        groups[b].push((y, enc(luma(*l)), sat(l.map(enc)), *o));
    }
    // Fit EV on the median outputs, weighted by count.
    let med = |v: &mut Vec<f32>| -> f32 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    };
    let mut fit = (f32::MAX, 0.0f32);
    for i in 0..=60 {
        let ev = -0.5 + i as f32 * 0.05;
        let mut err = 0.0;
        for g in groups.iter().filter(|g| g.len() >= 5) {
            let mut lrv: Vec<f32> = g.iter().map(|t| t.1).collect();
            let mut mv: Vec<f32> = g.iter().map(|t| luma(adobe(t.3, ev))).collect();
            err += g.len() as f32 * (med(&mut lrv) - med(&mut mv)).powi(2);
        }
        if err < fit.0 {
            fit = (err, ev);
        }
    }
    let ev = fit.1;
    println!("\nbest exposure under Adobe's default curve: {ev:+.2} EV\n");
    println!("{:>6} {:>6} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10}", "stop", "pixels", "today", "model", "new", "Lightroom", "sat model", "sat new", "sat LR");
    for (b, g) in groups.iter_mut().enumerate() {
        if g.len() < 5 {
            continue;
        }
        let mut today: Vec<f32> = g.iter().map(|t| t.0.clamp(0.0, 1.0).powf(1.0 / 2.2)).collect();
        let mut model: Vec<f32> = g.iter().map(|t| luma(adobe(t.3, ev))).collect();
        let mut lrv: Vec<f32> = g.iter().map(|t| t.1).collect();
        let mut sm: Vec<f32> = g.iter().map(|t| sat(adobe(t.3, ev))).collect();
        let mut nw: Vec<f32> = g.iter().map(|t| luma(newdef(t.3))).collect();
        let mut sn: Vec<f32> = g.iter().map(|t| sat(newdef(t.3))).collect();
        let mut sl: Vec<f32> = g.iter().map(|t| t.2).collect();
        println!(
            "{:>6} {:>6} {:>10.0} {:>10.0} {:>10.0} {:>10.0} {:>10.3} {:>10.3} {:>10.3}",
            b as isize - 12,
            g.len(),
            med(&mut today) * 255.0,
            med(&mut model) * 255.0,
            med(&mut nw) * 255.0,
            med(&mut lrv) * 255.0,
            med(&mut sm),
            med(&mut sn),
            med(&mut sl)
        );
    }
    // Alignment-free: match the two brightness distributions percentile by
    // percentile. Monotone by construction; no pixel has to line up.
    let mut ol: Vec<f32> = ours.iter().map(|p| luma(*p)).collect();
    let mut ll: Vec<f32> = lr_lin.iter().map(|p| luma(*p)).collect();
    ol.sort_by(|a, b| a.partial_cmp(b).unwrap());
    ll.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("\npercentile mapping (scene linear -> Lightroom):");
    println!("{:>6} {:>12} {:>8} {:>12} {:>10} {:>10}", "pct", "scene lin", "stops", "LR lin", "LR enc", "model enc");
    for q in [0.01, 0.02, 0.05, 0.10, 0.20, 0.30, 0.40, 0.50, 0.60, 0.70, 0.80, 0.90, 0.95, 0.98, 0.99, 0.995, 0.999] {
        let x = ol[((ol.len() - 1) as f32 * q) as usize];
        let y = ll[((ll.len() - 1) as f32 * q) as usize];
        let m = luma(adobe([x, x, x], ev));
        println!("{:>6.3} {:>12.5} {:>8.2} {:>12.5} {:>10.0} {:>10.0}", q, x, x.max(1e-6).log2(), y, enc(y) * 255.0, m * 255.0);
    }
    // The curve as a table: output linear luma at 64 inputs spaced evenly in
    // stops from 2^-12 to 2^2, from the percentile pairs, made monotone and
    // lightly smoothed. Printed as WGSL and Rust constants.
    let pairs: Vec<(f32, f32)> = (0..4096)
        .map(|i| {
            let q = (i as f32 + 0.5) / 4096.0;
            (ol[((ol.len() - 1) as f32 * q) as usize], ll[((ll.len() - 1) as f32 * q) as usize])
        })
        .filter(|(x, _)| *x > 0.0)
        .collect();
    const N: usize = 64;
    let stop_of = |i: usize| -12.0 + 14.0 * i as f32 / (N - 1) as f32;
    let mut table = vec![f32::NAN; N];
    for (i, t) in table.iter_mut().enumerate() {
        let (lo, hi) = (2f32.powf(stop_of(i) - 0.15), 2f32.powf(stop_of(i) + 0.15));
        let mut ys: Vec<f32> = pairs.iter().filter(|(x, _)| *x >= lo && *x < hi).map(|p| p.1).collect();
        if ys.len() >= 3 {
            *t = med(&mut ys);
        }
    }
    // Fill gaps by interpolating in stops; the top end runs to white.
    let known: Vec<usize> = (0..N).filter(|i| table[*i].is_finite()).collect();
    for i in 0..N {
        if table[i].is_finite() {
            continue;
        }
        let below = known.iter().rev().find(|k| **k < i).copied();
        let above = known.iter().find(|k| **k > i).copied();
        table[i] = match (below, above) {
            (Some(b), Some(a)) => table[b] + (table[a] - table[b]) * (i - b) as f32 / (a - b) as f32,
            (Some(b), None) => table[b] + (1.0 - table[b]) * ((i - b) as f32 / (N - 1 - b).max(1) as f32),
            (None, Some(a)) => table[a] * 2f32.powf(stop_of(i) - stop_of(a)),
            (None, None) => 0.0,
        };
    }
    table[N - 1] = table[N - 1].max(1.0).min(1.0);
    for i in 1..N {
        table[i] = table[i].max(table[i - 1]);
    }
    let smooth: Vec<f32> = (0..N)
        .map(|i| if i == 0 || i == N - 1 { table[i] } else { 0.25 * table[i - 1] + 0.5 * table[i] + 0.25 * table[i + 1] })
        .collect();
    println!("\nbase curve table (stop -> linear out):");
    for (i, y) in smooth.iter().enumerate() {
        if i % 4 == 0 {
            println!("  {:>6.2} -> {:.5} ({:.0})", stop_of(i), y, enc(*y) * 255.0);
        }
    }
    println!("TABLE {}", smooth.iter().map(|v| format!("{v:.6}")).collect::<Vec<_>>().join(", "));
    println!("illuminants: {:?}", d.illuminant);
    let all_lr: f32 = lr_small.iter().map(|p| enc(luma(*p))).sum::<f32>() / lr_small.len() as f32;
    let all_model: f32 = ours_small.iter().map(|p| luma(adobe(*p, ev))).sum::<f32>() / ours_small.len() as f32;
    // Side by side at ~600 px tall: today | new default | Lightroom.
    if let Some(out) = std::env::args().nth(3) {
        let (sw, sh) = (600 * lw / lh, 600);
        let (t, tw, th) = turn(&ours, w as usize, h as usize, best.1);
        let s = shrink(&t, tw, th, sw, sh);
        let l = shrink(&lr_lin, lw, lh, sw, sh);
        let gap = 6;
        let mut img = image::RgbImage::from_pixel((sw * 3 + gap * 2) as u32, sh as u32, image::Rgb([20, 20, 22]));
        for y in 0..sh {
            for x in 0..sw {
                let i = y * sw + x;
                let px = |c: [f32; 3]| image::Rgb(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
                img.put_pixel(x as u32, y as u32, px(s[i].map(|v| v.clamp(0.0, 1.0).powf(1.0 / 2.2))));
                img.put_pixel((sw + gap + x) as u32, y as u32, px(newdef(s[i])));
                img.put_pixel((2 * (sw + gap) + x) as u32, y as u32, px(l[i].map(enc)));
            }
        }
        img.save(&out)?;
        println!("wrote {out}: today | new default | Lightroom");
    }
    let all_new: f32 = ours_small.iter().map(|p| luma(newdef(*p))).sum::<f32>() / ours_small.len() as f32;
    let sat_new: f32 = ours_small.iter().map(|p| sat(newdef(*p))).sum::<f32>() / ours_small.len() as f32;
    let sat_lr: f32 = lr_small.iter().map(|p| sat(p.map(enc))).sum::<f32>() / lr_small.len() as f32;
    println!("new default: mean luma {:.0}, mean saturation {:.3}; Lightroom saturation {:.3}", all_new * 255.0, sat_new, sat_lr);
    let all_today: f32 = ours_small.iter().map(|p| luma(*p).clamp(0.0, 1.0).powf(1.0 / 2.2)).sum::<f32>() / ours_small.len() as f32;
    println!("\nmean luma: today {:.0}, model {:.0}, Lightroom {:.0}", all_today * 255.0, all_model * 255.0, all_lr * 255.0);
    Ok(())
}
