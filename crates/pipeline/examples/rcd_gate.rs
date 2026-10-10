//! #76: the quality gate for RCD against Malvar-He-Cutler (what the 100% view and the full-size export use today).
//!
//! Opens one raw (read-only), takes the mosaic as the demosaic sees it (black level off, scaled to 0..1, white
//! balanced), cuts 1:1 crops and demosaics each with MHC and with RCD (`storylight_pipeline::rcd`). Writes, per
//! crop, a side-by-side picture (MHC | RCD | the difference x8) and prints numbers per crop:
//!
//! - sharp: mean luma gradient on the crop's edges (the strongest 10% of gradient under either method); higher is
//!   sharper; and the ratio RCD / MHC.
//! - false colour: the high-pass energy of the colour differences (R-G, B-G) on those edges; lower is cleaner.
//! - maze: the energy of a 2 x 2 checkerboard filter on luma over the whole crop, against the crop's luma gradient
//!   energy; a mazing or zippering demosaic raises it.
//!
//! And the time of each on a large piece of the picture, scaled to 45 MP.
//!
//! The pictures are in camera RGB (white balanced, no matrix, gamma 2.2): for comparing the two demosaics, not
//! for looking at colour. Nothing is written beside the raw.
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example rcd_gate -- <raw> <out dir> [--size 768] [--crops N] [--at x,y]...
//! ```

use std::path::{Path, PathBuf};
use std::time::Instant;

use rawler::rawimage::RawPhotometricInterpretation;
use rawler::RawImageData;
use storylight_pipeline::rcd::{match_sharpen, mhc, rcd, Cfa, FOOTPRINT};

/// The amounts of matched sharpening tried on every crop, and its radius (`rcd::match_sharpen`).
const AMOUNTS: [f32; 6] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0];
const SIGMA: f32 = 0.6;

struct Mosaic {
    w: usize,
    h: usize,
    cfa: Cfa,
    /// 0..1, black off, white balanced.
    data: Vec<f32>,
}

fn load(path: &Path) -> Result<Mosaic, String> {
    let raw = rawler::decode_file(path).map_err(|e| e.to_string())?;
    if raw.cpp != 1 {
        return Err("not a Bayer mosaic".into());
    }
    let RawPhotometricInterpretation::Cfa(c) = &raw.photometric else { return Err("no CFA".into()) };
    let (mut red, mut blue) = ((0, 0), (1, 1));
    for row in 0..2 {
        for col in 0..2 {
            match c.cfa.color_at(row, col) {
                0 => red = (col, row),
                2 => blue = (col, row),
                _ => {}
            }
        }
    }
    let RawImageData::Integer(d) = &raw.data else { return Err("float raw".into()) };
    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    let wb = raw.wb_coeffs;
    let (gr, gb) = if wb[0].is_finite() && wb[1].is_finite() && wb[2].is_finite() && wb[1] > 0.0 { (wb[0] / wb[1], wb[2] / wb[1]) } else { (1.0, 1.0) };
    let cfa = Cfa { red, blue };
    let (w, h) = (raw.width, raw.height);
    let range = white - black;
    let data: Vec<f32> = (0..w * h)
        .map(|i| {
            let v = ((d[i] as f32 - black) / range).max(0.0);
            let g = match cfa.fc(i / w, i % w) {
                0 => gr,
                2 => gb,
                _ => 1.0,
            };
            (v * g).min(1.0)
        })
        .collect();
    let iso = storylight_ingest::capture::read_exif(path).and_then(|f| f.iso).map_or("?".to_string(), |i| i.to_string());
    eprintln!("{}: {w} x {h}, ISO {iso}, red at {:?}, blue at {:?}, WB gains {gr:.3} / {gb:.3}", path.file_name().unwrap().to_string_lossy(), red, blue);
    Ok(Mosaic { w, h, cfa, data })
}

/// A piece of the mosaic: `x0`, `y0` even (so the pattern keeps its phase), `w` x `h`.
fn cut(m: &Mosaic, x0: usize, y0: usize, w: usize, h: usize) -> Vec<f32> {
    (0..w * h).map(|i| m.data[(y0 + i / w) * m.w + x0 + i % w]).collect()
}

fn luma(p: [f32; 3]) -> f32 {
    let l = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    l.clamp(0.0, 1.0).powf(1.0 / 2.2)
}

fn display(p: [f32; 3]) -> [u8; 3] {
    [0, 1, 2].map(|c| (p[c].clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8)
}

struct Numbers {
    sharp: f32,
    false_colour: f32,
    maze: f32,
    /// the standard deviation of display luma over the whole crop's interior: the noise, in a flat crop
    spread: f32,
}

/// The numbers of one demosaiced crop (`w` x `h`, inside a `skip` rim), over the pixels `edge` marks.
fn measure(img: &[[f32; 3]], w: usize, h: usize, skip: usize, edge: &[bool]) -> Numbers {
    let l: Vec<f32> = img.iter().map(|p| luma(*p)).collect();
    let (cr, cb): (Vec<f32>, Vec<f32>) = img.iter().map(|p| ((p[0] - p[1]).clamp(-1.0, 1.0), (p[2] - p[1]).clamp(-1.0, 1.0))).unzip();
    let (mut g_sum, mut g_n, mut f_sum, mut z_sum, mut e_sum, mut px) = (0f64, 0usize, 0f64, 0f64, 0f64, 0usize);
    for y in skip + 2..h - skip - 2 {
        for x in skip + 2..w - skip - 2 {
            let i = y * w + x;
            let gx = l[i + 1] - l[i - 1];
            let gy = l[i + w] - l[i - w];
            let grad = (gx * gx + gy * gy).sqrt() as f64;
            e_sum += grad * grad;
            // the 2 x 2 checkerboard response of luma
            let chk = (l[i] - l[i + 1] - l[i + w] + l[i + w + 1]) * 0.25;
            z_sum += (chk * chk) as f64;
            px += 1;
            if edge[i] {
                g_sum += grad;
                g_n += 1;
                let hp = |c: &[f32]| -> f32 {
                    let mut m = 0.0;
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            m += c[(i as i32 + dy * w as i32 + dx) as usize];
                        }
                    }
                    c[i] - m / 9.0
                };
                f_sum += (hp(&cr).abs() + hp(&cb).abs()) as f64;
            }
        }
    }
    let _ = px;
    let (mut m1, mut m2, mut n) = (0f64, 0f64, 0f64);
    for y in skip + 2..h - skip - 2 {
        for x in skip + 2..w - skip - 2 {
            let v = l[y * w + x] as f64;
            m1 += v;
            m2 += v * v;
            n += 1.0;
        }
    }
    let spread = ((m2 / n.max(1.0)) - (m1 / n.max(1.0)).powi(2)).max(0.0).sqrt() as f32;
    Numbers { sharp: (g_sum / g_n.max(1) as f64) as f32, false_colour: (f_sum / g_n.max(1) as f64) as f32, maze: (z_sum / e_sum.max(1e-12)) as f32, spread }
}

/// The strongest 10% of gradient under either picture.
fn edges(a: &[[f32; 3]], b: &[[f32; 3]], w: usize, h: usize, skip: usize) -> Vec<bool> {
    let grad = |img: &[[f32; 3]]| -> Vec<f32> {
        let l: Vec<f32> = img.iter().map(|p| luma(*p)).collect();
        let mut g = vec![0f32; w * h];
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = y * w + x;
                let (gx, gy) = (l[i + 1] - l[i - 1], l[i + w] - l[i - w]);
                g[i] = (gx * gx + gy * gy).sqrt();
            }
        }
        g
    };
    let (ga, gb) = (grad(a), grad(b));
    let both: Vec<f32> = ga.iter().zip(&gb).map(|(x, y)| x.max(*y)).collect();
    let mut inner: Vec<f32> = Vec::new();
    for y in skip..h - skip {
        for x in skip..w - skip {
            inner.push(both[y * w + x]);
        }
    }
    inner.sort_by(|p, q| p.partial_cmp(q).unwrap());
    let cut = inner[inner.len() * 9 / 10];
    (0..w * h).map(|i| both[i] >= cut && cut > 0.0).collect()
}

fn side_by_side(path: &Path, a: &[[f32; 3]], b: &[[f32; 3]], w: usize, h: usize, skip: usize) {
    let (ow, oh) = (w - 2 * skip, h - 2 * skip);
    let mut img = image::RgbImage::new((3 * ow) as u32, oh as u32);
    for y in 0..oh {
        for x in 0..ow {
            let i = (y + skip) * w + x + skip;
            img.put_pixel(x as u32, y as u32, image::Rgb(display(a[i])));
            img.put_pixel((x + ow) as u32, y as u32, image::Rgb(display(b[i])));
            let d = [0, 1, 2].map(|c| (0.5 + 8.0 * (b[i][c] - a[i][c])).clamp(0.0, 1.0));
            img.put_pixel((x + 2 * ow) as u32, y as u32, image::Rgb([(d[0] * 255.0) as u8, (d[1] * 255.0) as u8, (d[2] * 255.0) as u8]));
        }
    }
    img.save(path).expect("the picture is written");
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let raw = PathBuf::from(args.first().ok_or("usage: rcd_gate <raw> <out dir> [--size N] [--crops N] [--at x,y]...")?);
    let out = PathBuf::from(args.get(1).ok_or("an out dir is needed")?);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let size: usize = flag("--size").and_then(|v| v.parse().ok()).unwrap_or(768) & !1;
    let n_crops: usize = flag("--crops").and_then(|v| v.parse().ok()).unwrap_or(4);
    let m = load(&raw)?;
    let stem = raw.file_stem().unwrap().to_string_lossy().into_owned();
    let margin = FOOTPRINT.next_multiple_of(2);

    // where to look: given, or the grid cells with the most detail (by MHC's gradient) and the flattest bright one
    let mut spots: Vec<(usize, usize, &str)> = Vec::new();
    for p in args.windows(2) {
        if p[0] == "--at" {
            if let Some((x, y)) = p[1].split_once(',') {
                if let (Ok(x), Ok(y)) = (x.parse::<usize>(), y.parse::<usize>()) {
                    spots.push((x & !1, y & !1, "chosen"));
                }
            }
        }
    }
    if spots.is_empty() {
        let step = size;
        let mut cells = Vec::new();
        let (mut y, mut x);
        y = 400;
        while y + size + 400 < m.h {
            x = 400;
            while x + size + 400 < m.w {
                let tile = cut(&m, x, y, size, size);
                let (mut g, mut mean) = (0f64, 0f64);
                for i in 0..size * size {
                    mean += tile[i] as f64;
                }
                for yy in 0..size - 2 {
                    for xx in 0..size - 2 {
                        let i = yy * size + xx;
                        g += ((tile[i + 2] - tile[i]).abs() + (tile[i + 2 * size] - tile[i]).abs()) as f64;
                    }
                }
                cells.push((x, y, g / (size * size) as f64, mean / (size * size) as f64));
                x += step;
            }
            y += step;
        }
        cells.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());
        for c in cells.iter().take(n_crops.saturating_sub(1)) {
            spots.push((c.0, c.1, "detail"));
        }
        // the flattest cell that is not dark (a sky or a wall)
        if let Some(c) = cells.iter().rev().find(|c| c.3 > 0.05) {
            spots.push((c.0, c.1, "flat"));
        }
    }

    println!("{stem}: crops of {size} x {size} at 1:1 (rim of {margin} photosites for RCD, then cut off)");
    println!("{:<14} {:>14} | {:>9} {:>9} {:>7} | {:>10} {:>10} {:>7} | {:>9} {:>9}", "crop", "at", "sharp MHC", "sharp RCD", "ratio", "falsecol MHC", "RCD", "ratio", "maze MHC", "maze RCD");
    for (k, (x, y, kind)) in spots.iter().enumerate() {
        let (cx, cy, cw, ch) = (x - margin.min(*x), y - margin.min(*y), size + 2 * margin, size + 2 * margin);
        if cx + cw > m.w || cy + ch > m.h {
            continue;
        }
        let cfa = cut(&m, cx, cy, cw, ch);
        let a = mhc(&cfa, cw, ch, m.cfa);
        let b = rcd(&cfa, cw, ch, m.cfa);
        let a: Vec<[f32; 3]> = a.iter().map(|p| p.map(|v| v.clamp(0.0, 1.0))).collect();
        let skip = margin;
        let edge = edges(&a, &b, cw, ch, skip);
        let (na, nb) = (measure(&a, cw, ch, skip, &edge), measure(&b, cw, ch, skip, &edge));
        println!(
            "{:<14} {:>14} | {:>9.4} {:>9.4} {:>7.3} | {:>10.5} {:>10.5} {:>7.3} | {:>9.5} {:>9.5}",
            format!("{kind} {k}"),
            format!("({x},{y})"),
            na.sharp,
            nb.sharp,
            nb.sharp / na.sharp,
            na.false_colour,
            nb.false_colour,
            nb.false_colour / na.false_colour.max(1e-12),
            na.maze,
            nb.maze
        );
        side_by_side(&out.join(format!("{stem}-{kind}-{k}-{x}x{y}.png")), &a, &b, cw, ch, skip);
        // RCD plus the matched sharpening, at each amount: the ratios to MHC (sharp: want 1.00; false colour: keep 10% under; maze and spread: no higher)
        for amount in AMOUNTS {
            let mut c = b.clone();
            match_sharpen(&mut c, cw, ch, amount, SIGMA);
            let nc = measure(&c, cw, ch, skip, &edge);
            println!(
                "    + match {amount:>4.2}: sharp {:>6.3}  false colour {:>6.3}  maze {:>6.3}  spread {:>6.3}   (ratios to MHC)",
                nc.sharp / na.sharp,
                nc.false_colour / na.false_colour.max(1e-12),
                nc.maze / na.maze.max(1e-12),
                nc.spread / na.spread.max(1e-12)
            );
        }
    }

    // time: a big piece of the picture, each method, best of three, scaled to 45 MP
    let (tw, th) = ((m.w - 600).min(4096) & !1, (m.h - 600).min(2730) & !1);
    let big = cut(&m, 300, 300, tw, th);
    let best = |f: &dyn Fn() -> usize| -> f64 {
        (0..3)
            .map(|_| {
                let t = Instant::now();
                let n = f();
                std::hint::black_box(n);
                t.elapsed().as_secs_f64()
            })
            .fold(f64::MAX, f64::min)
    };
    let (tm, tr) = (best(&|| mhc(&big, tw, th, m.cfa).len()), best(&|| rcd(&big, tw, th, m.cfa).len()));
    let scale = 45.0e6 / (tw * th) as f64;
    println!("time on {tw} x {th} ({:.1} MP), all cores: MHC {:.0} ms, RCD {:.0} ms; scaled to 45 MP: MHC {:.0} ms, RCD {:.0} ms ({:.1}x)", (tw * th) as f64 / 1e6, tm * 1e3, tr * 1e3, tm * scale * 1e3, tr * scale * 1e3, tr / tm);
    Ok(())
}
