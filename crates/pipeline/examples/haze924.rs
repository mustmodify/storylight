//! #924 (measure only): does Encrisp prefer hazy patches to clear ones? The CPU twin (`haze.rs`) on synthetic frames and on real raws.
//!
//!   cargo run --release -p storylight-pipeline --example haze924 -- synth
//!   cargo run --release -p storylight-pipeline --example haze924 -- real <raw> <outdir> <stem> [label:x0,y0,x1,y1 ...]   (fractions 0..1)
//!
//! Per region: the p10-p90 spread of the luma after each setting over before (x), the median's move in stops, the region's mean
//! dark channel over the atmosphere's luma (what Encrisp calls haze) and its mean transmission t. No regions: only the base picture is written.

use storylight_pipeline::haze::*;

const W: usize = 96;
const H: usize = 64;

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

fn measure(name: &str, pyr: &Pyramid, regions: &[Region]) -> Vec<Vec<Rgb>> {
    let before = px_of(pyr);
    let (w, _) = pyr.size();
    println!("\n== {name} ==");
    print!("{:<12}", "region");
    print!("{:>8}{:>8}{:>9}", "dark/atm", "mean t", "t<0.8");
    for (s, _, _) in SETTINGS {
        print!("{:>14}", format!("{s} x/stops"));
    }
    println!();
    let outs: Vec<Vec<Rgb>> = SETTINGS.iter().map(|&(_, d, e)| apply_image(&Frame { raw: pyr, before: pyr }, &Haze { dehaze: d, encrisp: e, ev: 0.0, is_raw: false })).collect();
    for r in regions {
        let idx: Vec<usize> = (0..before.len()).filter(|&i| inside(r, w, i)).collect();
        let l0: Vec<f32> = idx.iter().map(|&i| luma(before[i])).collect();
        let s0 = q(&l0, 0.9) / q(&l0, 0.1).max(1e-6);
        let (d, t, low) = reads(pyr, r);
        print!("{:<12}{:>8.3}{:>8.3}{:>9.2}", r.label, d, t, low);
        for o in &outs {
            let l1: Vec<f32> = idx.iter().map(|&i| luma(o[i])).collect();
            let s1 = q(&l1, 0.9) / q(&l1, 0.1).max(1e-6);
            let st = (q(&l1, 0.5) / q(&l0, 0.5).max(1e-6)).log2();
            print!("{:>14}", format!("x{:.2}/{:+.2}", s1 / s0, st));
        }
        println!();
    }
    outs
}

fn ground(x: usize, y: usize) -> Rgb {
    let (fx, fy) = (x as f32 / W as f32, y as f32 / H as f32);
    let t = 0.5 + 0.5 * (fx * 6.3 + fy * 2.9).sin() * (fy * 4.1 + 0.7).cos();
    let v = 0.02 * 25f32.powf(t);
    [v * 0.9, v, v * 0.8]
}

/// The ground with one channel of each 16 x 16 block pushed near zero: a clear outdoor patch has such a pixel (a shadow, a saturated colour), so
/// its dark channel is low. The other two channels are kept, so the block is no darker than a plain one by much.
fn dark_ground(x: usize, y: usize) -> Rgb {
    let mut c = ground(x, y);
    let k = ((x / 16) * 7 + (y / 16) * 13) % 3;
    c[k] *= 0.04;
    c
}

fn hazy(c: Rgb, h: f32) -> Rgb {
    [0, 1, 2].map(|k| c[k] * (1.0 - h) + [0.62, 0.66, 0.72][k] * h)
}

fn synth() {
    let regions = |a: &str, b: &str| vec![Region { label: a.into(), x0: 0, y0: 0, x1: W / 2, y1: H }, Region { label: b.into(), x0: W / 2, y0: 0, x1: W, y1: H }];
    // 1. Dev-1's frame: left hazy 0.3, right the plain ground
    let p1 = Pyramid::new(W, H, (0..W * H).map(|i| { let (x, y) = (i % W, i / W); if x < W / 2 { hazy(ground(x, y), 0.3) } else { ground(x, y) } }).collect());
    measure("1. Dev-1's frame: hazy left (0.3), plain ground right", &p1, &regions("hazy", "clear(plain)"));
    // 2. the clear half truly clear: one channel near zero in every 16 px block
    let p2 = Pyramid::new(W, H, (0..W * H).map(|i| { let (x, y) = (i % W, i / W); if x < W / 2 { hazy(dark_ground(x, y), 0.3) } else { dark_ground(x, y) } }).collect());
    measure("2. same, the clear half with a near-zero channel per block (dark channel low)", &p2, &regions("hazy", "clear(dark)"));
    // 3. haze strengths: how t and the gain follow haze, clear half dark-ground
    for hz in [0.15, 0.3, 0.5] {
        let p = Pyramid::new(W, H, (0..W * H).map(|i| { let (x, y) = (i % W, i / W); if x < W / 2 { hazy(dark_ground(x, y), hz) } else { dark_ground(x, y) } }).collect());
        measure(&format!("3. haze {hz} on the left, dark ground on both"), &p, &regions("hazy", "clear(dark)"));
    }
    // 4. a uniformly clear frame and a uniformly hazy one (one body each), the whole frame as one region
    for (n, hz) in [("clear", 0.0f32), ("hazy 0.3", 0.3)] {
        let p = Pyramid::new(W, H, (0..W * H).map(|i| { let (x, y) = (i % W, i / W); hazy(dark_ground(x, y), hz) }).collect());
        measure(&format!("4. uniform {n} (dark ground)"), &p, &[Region { label: "frame".into(), x0: 0, y0: 0, x1: W, y1: H }]);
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
    let outs = measure(stem, &pyr, &regions);
    for (o, (name, _, _)) in outs.iter().zip(SETTINGS) {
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
