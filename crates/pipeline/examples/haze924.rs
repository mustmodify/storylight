//! #924 (measure only): does Encrisp prefer hazy patches to clear ones? The CPU twin (`haze.rs`) on synthetic frames and on real raws.
//!
//!   cargo run --release -p storylight-pipeline --example haze924 -- synth
//!   cargo run --release -p storylight-pipeline --example haze924 -- real <raw> <outdir> <stem> [label:x0,y0,x1,y1 ...]   (fractions 0..1)
//!
//! Per region: the p10-p90 spread of the luma after each setting over before (x), the median's move in stops, the region's mean
//! dark channel over the atmosphere's luma (what Encrisp calls haze) and its mean transmission t. No regions: only the base picture is written.

use storylight_pipeline::haze::*;

fn q(v: &[f32], p: f32) -> f32 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s[((s.len() - 1) as f32 * p) as usize]
}

struct Region {
    label: String,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

fn inside(r: &Region, w: usize, i: usize) -> bool {
    let (x, y) = (i % w, i / w);
    x >= r.x0 && x < r.x1 && y >= r.y0 && y < r.y1
}

fn px_of(pyr: &Pyramid) -> Vec<Rgb> {
    let (w, h) = pyr.size();
    (0..w * h).map(|i| pyr.sample(0, ((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32)).collect()
}

/// What Encrisp reads in the region: the mean of dark / atmosphere-luma and of t, and the share of pixels with t under 0.8.
fn reads(pyr: &Pyramid, r: &Region) -> (f32, f32, f32) {
    let (w, h) = pyr.size();
    let (mut d, mut t, mut low, mut n) = (0.0, 0.0, 0.0, 0.0);
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            let c = pyr.sample(LOD_DEHAZE_LOCAL, u, v);
            let dark = c[0].min(c[1]).min(c[2]);
            let a = pyr.sample(LOD_ATMOSPHERE, u, v).map(|x| (x * 1.35).clamp(0.15, 1.0));
            let al = luma(a).max(0.05);
            let tt = (1.0 - 0.85 * dark / al).clamp(0.3, 1.0);
            d += dark / al;
            t += tt;
            if tt < 0.8 {
                low += 1.0;
            }
            n += 1.0;
        }
    }
    (d / n, t / n, low / n)
}

const SETTINGS: [(&str, f32, f32); 4] = [("enc+50", 0.0, 0.5), ("enc+100", 0.0, 1.0), ("dehaze+50", 0.5, 0.0), ("dehaze+100", 1.0, 0.0)];
/// The fixed Encrisp: the patch radius as pixels at a 1400-px-wide frame, scaled to the frame's width.
const FIXED: [(&str, f32, f32); 4] = [("fix7+50", 7.0, 0.5), ("fix7+100", 7.0, 1.0), ("fix15+50", 15.0, 0.5), ("fix15+100", 15.0, 1.0)];

fn radius_for(w: usize, px_at_1400: f32) -> usize {
    ((px_at_1400 * w as f32 / 1400.0).round() as usize).max(1)
}

/// The atmosphere's mip level, relative to the frame: the level whose texel is about 4.6% of the width (64 px at 1400 px wide, as now).
fn atm_lod(w: usize) -> usize {
    ((w as f32 * 0.0457).log2().round().max(0.0) as usize).min(6)
}

/// A blur-free dark channel: the per-pixel min over RGB at the full-res level, then a min filter of radius `r` (a (2r+1) square, separable).
fn dark_map(pyr: &Pyramid, r: usize) -> Vec<f32> {
    let (w, h) = pyr.size();
    let px = px_of(pyr);
    let d: Vec<f32> = px.iter().map(|c| c[0].min(c[1]).min(c[2])).collect();
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
            tmp[y * w + x] = (a..=b).map(|i| d[y * w + i]).fold(f32::MAX, f32::min);
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
        for x in 0..w {
            out[y * w + x] = (a..=b).map(|j| tmp[j * w + x]).fold(f32::MAX, f32::min);
        }
    }
    out
}

fn gain_of64(before: &[f32], after: &[f32]) -> f32 {
    let n = before.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| before[a].total_cmp(&before[b]));
    let mid = &order[n / 4..n - n / 4];
    let stops: f32 = mid.iter().map(|&i| (after[i].max(1e-6) / before[i].max(1e-6)).log2()).sum::<f32>() / mid.len() as f32;
    stops.exp2().clamp(GAIN_MIN, GAIN_MAX)
}

/// Encrisp's positive step with the dark channel given (`dark`, from `dark_map`) and the atmosphere read at `lod`; the rest is `encrisp_step`'s.
fn fixed_step(c: Rgb, raw: Rgb, atm: Rgb, dark: f32, a: f32) -> Rgb {
    let atmosphere = atm.map(|x| (x * 1.35).clamp(0.15, 1.0));
    let a_luma = luma(atmosphere).max(0.05);
    let t = (1.0 - 0.85 * dark / a_luma).clamp(0.3, 1.0);
    let recovered = [0, 1, 2].map(|k| (raw[k] - atmosphere[k] * (1.0 - t)) / t);
    let ratio = (luma(recovered) / luma(raw).max(1e-4)).clamp(0.5, 1.8);
    let m = 1.0 + (ratio - 1.0) * a;
    c.map(|x| (x * m).max(0.0))
}

/// The whole picture through the fixed Encrisp at amount `a`, with the frame's gain.
fn fixed_image(pyr: &Pyramid, dark: &[f32], a: f32) -> Vec<Rgb> {
    let (w, h) = pyr.size();
    let lod = atm_lod(w);
    let dpyr = Pyramid::new(w, h, dark.iter().map(|&d| [d, d, d]).collect());
    let tl = tap_lod(w, h);
    let mut l0 = Vec::new();
    let mut l1 = Vec::new();
    for j in 0..TAP_GRID {
        for i in 0..TAP_GRID {
            let (u, v) = ((i as f32 + 0.5) / TAP_GRID as f32, (j as f32 + 0.5) / TAP_GRID as f32);
            let c = pyr.sample(tl, u, v);
            l0.push(luma(c));
            l1.push(luma(fixed_step(c, c, pyr.sample(lod, u, v), dpyr.sample(tl, u, v)[0], a)));
        }
    }
    let g = gain_of64(&l0, &l1);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            let c = pyr.sample(0, u, v);
            out.push(fixed_step(c, c, pyr.sample(lod, u, v), dark[y * w + x], a).map(|v| v / g));
        }
    }
    out
}

/// Share of the region's pixels the fixed Encrisp opens at all (t < 0.8), for the dark channel `dark`.
fn fixed_low(pyr: &Pyramid, dark: &[f32], r: &Region) -> f32 {
    let (w, h) = pyr.size();
    let lod = atm_lod(w);
    let (mut low, mut n) = (0.0, 0.0);
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            let a = pyr.sample(lod, u, v).map(|x| (x * 1.35).clamp(0.15, 1.0));
            if 1.0 - 0.85 * dark[y * w + x] / luma(a).max(0.05) < 0.8 {
                low += 1.0;
            }
            n += 1.0;
        }
    }
    low / n
}

fn measure(name: &str, pyr: &Pyramid, regions: &[Region]) -> (Vec<String>, Vec<Vec<Rgb>>) {
    let before = px_of(pyr);
    let (w, h) = pyr.size();
    println!("\n== {name} ({w}x{h}; fixed radii {}/{} px, atmosphere lod {}) ==", radius_for(w, 7.0), radius_for(w, 15.0), atm_lod(w));
    print!("{:<12}", "region");
    print!("{:>8}{:>8}{:>9}{:>9}{:>9}", "dark/atm", "mean t", "t<0.8", "f7 t<.8", "f15 t<.8");
    let mut names: Vec<String> = SETTINGS.iter().map(|s| s.0.to_string()).collect();
    names.extend(FIXED.iter().map(|s| s.0.to_string()));
    for n in &names {
        print!("{:>13}", format!("{n} x/st"));
    }
    println!();
    let mut outs: Vec<Vec<Rgb>> = SETTINGS.iter().map(|&(_, d, e)| apply_image(&Frame { raw: pyr, before: pyr }, &Haze { dehaze: d, encrisp: e, ev: 0.0, is_raw: false })).collect();
    let d7 = dark_map(pyr, radius_for(w, 7.0));
    let d15 = dark_map(pyr, radius_for(w, 15.0));
    for &(_, px, a) in &FIXED {
        outs.push(fixed_image(pyr, if px < 10.0 { &d7 } else { &d15 }, a));
    }
    for r in regions {
        let idx: Vec<usize> = (0..before.len()).filter(|&i| inside(r, w, i)).collect();
        let l0: Vec<f32> = idx.iter().map(|&i| luma(before[i])).collect();
        let s0 = q(&l0, 0.9) / q(&l0, 0.1).max(1e-6);
        let (d, t, low) = reads(pyr, r);
        print!("{:<12}{:>8.3}{:>8.3}{:>9.2}{:>9.2}{:>9.2}", r.label, d, t, low, fixed_low(pyr, &d7, r), fixed_low(pyr, &d15, r));
        for o in &outs {
            let l1: Vec<f32> = idx.iter().map(|&i| luma(o[i])).collect();
            let s1 = q(&l1, 0.9) / q(&l1, 0.1).max(1e-6);
            let st = (q(&l1, 0.5) / q(&l0, 0.5).max(1e-6)).log2();
            print!("{:>13}", format!("x{:.2}/{:+.2}", s1 / s0, st));
        }
        println!();
    }
    (names, outs)
}

fn ground(x: usize, y: usize, w: usize, h: usize) -> Rgb {
    let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
    let t = 0.5 + 0.5 * (fx * 6.3 + fy * 2.9).sin() * (fy * 4.1 + 0.7).cos();
    let v = 0.02 * 25f32.powf(t);
    [v * 0.9, v, v * 0.8]
}

/// The ground with one channel of each block (a sixth of the width, so the same scene at any size) pushed near zero: a clear outdoor patch
/// has such a pixel (a shadow, a saturated colour), so its dark channel is low.
fn dark_ground(x: usize, y: usize, w: usize, h: usize) -> Rgb {
    let mut c = ground(x, y, w, h);
    let b = (w / 6).max(1);
    let k = ((x / b) * 7 + (y / b) * 13) % 3;
    c[k] *= 0.04;
    c
}

fn hazy(c: Rgb, h: f32) -> Rgb {
    [0, 1, 2].map(|k| c[k] * (1.0 - h) + [0.62, 0.66, 0.72][k] * h)
}

fn synth() {
    for (w, h) in [(96usize, 64usize), (192, 128), (384, 256), (1400, 933)] {
        let regions = |a: &str, b: &str| vec![Region { label: a.into(), x0: 0, y0: 0, x1: w / 2, y1: h }, Region { label: b.into(), x0: w / 2, y0: 0, x1: w, y1: h }];
        let frame = |f: &dyn Fn(usize, usize) -> Rgb| Pyramid::new(w, h, (0..w * h).map(|i| f(i % w, i / w)).collect());
        let p1 = frame(&|x, y| if x < w / 2 { hazy(ground(x, y, w, h), 0.3) } else { ground(x, y, w, h) });
        measure("Dev-1's frame: hazy left (0.3), plain ground right", &p1, &regions("hazy", "clear(plain)"));
        let p2 = frame(&|x, y| if x < w / 2 { hazy(dark_ground(x, y, w, h), 0.3) } else { dark_ground(x, y, w, h) });
        measure("clear half with a near-zero channel per block (dark channel low)", &p2, &regions("hazy", "clear(dark)"));
    }
}

fn enc8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8
}

fn save(path: &str, px: &[Rgb], w: usize, h: usize) {
    let mut img = image::RgbImage::new(w as u32, h as u32);
    for (i, c) in px.iter().enumerate() {
        img.put_pixel((i % w) as u32, (i / w) as u32, image::Rgb([enc8(c[0]), enc8(c[1]), enc8(c[2])]));
    }
    img.save(path).unwrap();
}

fn real(args: &[String]) {
    let (path, outdir, stem) = (&args[0], &args[1], &args[2]);
    let raw = rawler::decode_file(std::path::Path::new(path)).unwrap();
    let profile = storylight_pipeline::color::camera_neutral(&raw);
    let (lin, w, h) = storylight_pipeline::demosaic_half_with(&raw, &profile).unwrap();
    let (w, h) = (w as usize, h as usize);
    let step = w.div_ceil(1600).max(1);
    let (sw, sh) = (w / step, h / step);
    let mut px = Vec::with_capacity(sw * sh);
    for y in 0..sh {
        for x in 0..sw {
            let mut a = [0.0f32; 3];
            for dy in 0..step {
                for dx in 0..step {
                    let i = ((y * step + dy) * w + x * step + dx) * 3;
                    for k in 0..3 {
                        a[k] += lin[i + k].max(0.0);
                    }
                }
            }
            px.push(a.map(|v| v / (step * step) as f32));
        }
    }
    // exposure: the frame's median luma to 0.10 (the tone chain's job in the app; here a plain scale, so the numbers are of a mid-toned picture)
    let med = q(&px.iter().map(|&c| luma(c)).collect::<Vec<_>>(), 0.5).max(1e-6);
    let g = 0.10 / med;
    let px: Vec<Rgb> = px.iter().map(|c| c.map(|v| v * g)).collect();
    println!("{stem}: {sw}x{sh} (from {w}x{h}, step {step}), scale x{g:.2}");
    let pyr = Pyramid::new(sw, sh, px.clone());
    save(&format!("{outdir}/{stem}_base.jpg"), &px, sw, sh);
    let regions: Vec<Region> = args[3..]
        .iter()
        .map(|a| {
            let (label, rest) = a.split_once(':').unwrap();
            let f: Vec<f32> = rest.split(',').map(|x| x.parse().unwrap()).collect();
            Region { label: label.into(), x0: (f[0] * sw as f32) as usize, y0: (f[1] * sh as f32) as usize, x1: (f[2] * sw as f32) as usize, y1: (f[3] * sh as f32) as usize }
        })
        .collect();
    if regions.is_empty() {
        return;
    }
    let (names, outs) = measure(stem, &pyr, &regions);
    for (o, name) in outs.iter().zip(names) {
        save(&format!("{outdir}/{stem}_{}.jpg", name.replace('+', "p")), o, sw, sh);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("synth") => synth(),
        Some("real") => real(&args[1..]),
        _ => eprintln!("usage: haze924 synth | real <raw> <outdir> <stem> [label:x0,y0,x1,y1 ...]"),
    }
}
