//! HDR #635 (b): the coloured dots left in the Base-only shadows after the noise matching.
//! Runs the real merge on one bracket and, for the photosites where the Base alone counts, finds
//! the ones that stand out from their same-colour neighbours (the eight at +-2) by more than
//! `Z` robust sigmas, then says what they are: a dot in the Base's own raw (a hot pixel or a noise
//! outlier the smoothing left), or one the merge made. Per level in stops under the Base's white.
//!
//! A measurement tool, no product code; the raws are opened for reading only.
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example hdr_dots_probe -- <base.CR3> <wing.CR3> <wing.CR3>
//! ```

use std::path::Path;

use rawler::RawImageData;
use storylight_ingest::capture;
use storylight_library::rawcheck;
use storylight_pipeline::hdr::{merge_set, Src};
use storylight_pipeline::CancelFlag;

const Z: f32 = 4.0;
const STOPS: usize = 12;

fn load(path: &Path) -> Result<Src, String> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let facts = capture::read_exif(path).ok_or_else(|| format!("{name}: no header facts"))?;
    let ev = rawcheck::ev100(&facts).ok_or_else(|| format!("{name}: no exposure in the header"))?;
    let raw = rawler::decode_file(path).map_err(|e| format!("{name}: {e}"))?;
    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    Ok(Src { name, raw, ev, black, white })
}

/// How far `v[i]` is from the median of its eight same-colour neighbours, in robust sigmas (the
/// neighbours' own spread, floored at a thousandth of their level).
fn z_of(v: &dyn Fn(usize) -> f32, i: usize, w: usize) -> f32 {
    let mut n = [0f32; 8];
    let mut k = 0;
    for dy in [-2i64, 0, 2] {
        for dx in [-2i64, 0, 2] {
            if dx == 0 && dy == 0 {
                continue;
            }
            n[k] = v((i as i64 + dy * w as i64 + dx) as usize);
            k += 1;
        }
    }
    n.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = (n[3] + n[4]) / 2.0;
    let mut d: Vec<f32> = n.iter().map(|x| (x - med).abs()).collect();
    d.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let sigma = (1.4826 * (d[3] + d[4]) / 2.0).max(med.abs() * 1e-3).max(1e-6);
    (v(i) - med) / sigma
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        return Err("usage: hdr_dots_probe <base.CR3> <wing.CR3> [<wing.CR3>]".into());
    }
    let frames: Result<Vec<Src>, String> = args.iter().map(|p| load(Path::new(p))).collect();
    let run = merge_set(frames?, 0, true, &CancelFlag::default(), &mut |_, _| {}).map_err(|e| format!("{e:#}"))?;
    let base = &run.frames[0];
    let (w, h) = (base.raw.width, base.raw.height);
    let RawImageData::Integer(raw) = &base.raw.data else { return Err("float raw".into()) };
    let lin = |i: usize| (raw[i] as f32 - base.black) / (base.white - base.black);
    let e = &run.merged.e;
    let dom = &run.merged.dominant;
    println!("{w}x{h}, Base {}; noise matching: {} quads, crispness {:.3}", base.name, run.noise_match.quads, run.noise_match.crispness());
    println!("stop  base-only sites  dots in merge  of those: also in Base raw  left alone (e = raw)  rate/1000 (merge)  rate/1000 (Base raw)");
    let mut tally = vec![[0usize; 5]; STOPS];
    for y in 3..h - 3 {
        for x in 3..w - 3 {
            let i = y * w + x;
            if dom[i] != 0 {
                continue;
            }
            let l = lin(i).max(1e-6);
            let stop = ((-l.log2()).floor().max(0.0) as usize).min(STOPS - 1);
            let t = &mut tally[stop];
            t[0] += 1;
            let zm = z_of(&|j| e[j], i, w);
            let zr = z_of(&|j| lin(j), i, w);
            if zr.abs() > Z {
                t[4] += 1;
            }
            if zm.abs() > Z {
                t[1] += 1;
                if zr.abs() > Z {
                    t[2] += 1;
                }
                if (e[i] - lin(i)).abs() < 1e-5 {
                    t[3] += 1;
                }
            }
        }
    }
    for (s, t) in tally.iter().enumerate() {
        if t[0] == 0 {
            continue;
        }
        println!("{s:>4}  {:>15}  {:>13}  {:>25}  {:>20}  {:>18.2}  {:>20.2}", t[0], t[1], t[2], t[3], 1000.0 * t[1] as f64 / t[0] as f64, 1000.0 * t[4] as f64 / t[0] as f64);
    }
    blocks(&run, &lin, w, h);
    grain(&run, w, h);
    // STATS=x0,y0,x1,y1: what the merge did in a rectangle: levels, who carried the weight, how much is the Base's own value
    if let Ok(c) = std::env::var("STATS") {
        let v: Vec<usize> = c.split(',').filter_map(|t| t.trim().parse().ok()).collect();
        let (mut se, mut sl, mut n, mut alone) = (0f64, 0f64, 0usize, 0usize);
        let mut who = [0usize; 8];
        for y in v[1]..v[3] {
            for x in v[0]..v[2] {
                let i = y * w + x;
                se += e[i] as f64;
                sl += lin(i) as f64;
                n += 1;
                alone += ((e[i] - lin(i)).abs() < 1e-5) as usize;
                who[(dom[i] as usize).min(7)] += 1;
            }
        }
        // the spread of the quads' luma and each channel, merged against the Base's own
        {
            let (mut a, mut b) = (Vec::new(), Vec::new());
            for y in (v[1] & !1..v[3] & !1).step_by(2) {
                for x in (v[0] & !1..v[2] & !1).step_by(2) {
                    let i = y * w + x;
                    a.push([e[i], (e[i + 1] + e[i + w]) / 2.0, e[i + w + 1]]);
                    b.push([lin(i), (lin(i + 1) + lin(i + w)) / 2.0, lin(i + w + 1)]);
                }
            }
            let sd = |q: &Vec<[f32; 3]>, c: usize| {
                let m = q.iter().map(|x| x[c] as f64).sum::<f64>() / q.len() as f64;
                ((q.iter().map(|x| (x[c] as f64 - m).powi(2)).sum::<f64>() / q.len() as f64).sqrt(), m)
            };
            for (c, name) in ["R", "G", "B"].iter().enumerate() {
                let (sa, ma) = sd(&a, c);
                let (sb, mb) = sd(&b, c);
                println!("STATS {name}: merged mean {ma:.5} sd {sa:.5}   Base mean {mb:.5} sd {sb:.5}");
            }
        }
        println!("STATS {n} sites: merged mean {:.5}, Base mean {:.5}, left as the Base had them {:.2}, dominant frame counts {:?}", se / n as f64, sl / n as f64, alone as f64 / n as f64, who);
    }
    // CROP=x,y,size: write the merged mosaic and the Base's own, binned to colour (one pixel per quad, x8 bright), as a PPM pair
    if let Ok(c) = std::env::var("CROP") {
        let v: Vec<usize> = c.split(',').filter_map(|t| t.trim().parse().ok()).collect();
        let (cx, cy, n) = (v[0] & !1, v[1] & !1, v[2]);
        let write = |name: &str, f: &dyn Fn(usize) -> f32| {
            let mut out = format!("P6
{} {}
255
", n / 2, n / 2).into_bytes();
            for qy in 0..n / 2 {
                for qx in 0..n / 2 {
                    let i = (cy + 2 * qy) * w + cx + 2 * qx;
                    let (r, g, b) = (f(i), (f(i + 1) + f(i + w)) / 2.0, f(i + w + 1));
                    for ch in [r, g, b] {
                        out.push(((ch * 8.0).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8);
                    }
                }
            }
            std::fs::write(name, out).unwrap();
        };
        write("crop_merged.ppm", &|i| e[i]);
        write("crop_base.ppm", &|i| lin(i).max(0.0));
    }
    Ok(())
}

/// Patches: the noise of each 16x16 block of Base-only shadows against the blocks around it.
fn blocks(run: &storylight_pipeline::hdr::Run, lin: &dyn Fn(usize) -> f32, w: usize, h: usize) {
    const B: usize = 16;
    let (bw, bh) = (w / B, h / B);
    let e = &run.merged.e;
    let dom = &run.merged.dominant;
    // per block: (noise relative to level, level, Base-only share, left-alone share)
    let mut m: Vec<Option<(f32, f32, f32, f32)>> = vec![None; bw * bh];
    for by in 1..bh - 1 {
        for bx in 1..bw - 1 {
            let (mut dev, mut lev, mut base, mut alone, mut n) = (Vec::new(), 0f32, 0usize, 0usize, 0usize);
            for y in by * B..(by + 1) * B {
                for x in bx * B..(bx + 1) * B {
                    let i = y * w + x;
                    n += 1;
                    lev += e[i];
                    if dom[i] == 0 {
                        base += 1;
                        if (e[i] - lin(i)).abs() < 1e-5 {
                            alone += 1;
                        }
                    }
                    let z = z_of(&|j| e[j], i, w);
                    let _ = z;
                    let mut nb = [0f32; 4];
                    nb[0] = e[i - 2];
                    nb[1] = e[i + 2];
                    nb[2] = e[i - 2 * w];
                    nb[3] = e[i + 2 * w];
                    nb.sort_by(|a, b| a.partial_cmp(b).unwrap());
                    dev.push((e[i] - (nb[1] + nb[2]) / 2.0).abs());
                }
            }
            lev /= n as f32;
            if lev < 1e-4 || lev > 1.0 / 16.0 || (base as f32) < 0.9 * n as f32 {
                continue;
            }
            dev.sort_by(|a, b| a.partial_cmp(b).unwrap());
            m[by * bw + bx] = Some((dev[dev.len() / 2] / lev, lev, base as f32 / n as f32, alone as f32 / n as f32));
        }
    }
    let mut flagged = Vec::new();
    let mut seen = 0usize;
    for by in 4..bh - 4 {
        for bx in 4..bw - 4 {
            let Some((r, lev, _, alone)) = m[by * bw + bx] else { continue };
            seen += 1;
            let mut around: Vec<f32> = Vec::new();
            for dy in -3i64..=3 {
                for dx in -3i64..=3 {
                    if dx.abs() <= 1 && dy.abs() <= 1 {
                        continue;
                    }
                    if let Some((q, lv, _, _)) = m[((by as i64 + dy) as usize) * bw + (bx as i64 + dx) as usize] {
                        if (lv / lev).log2().abs() < 0.5 {
                            around.push(q);
                        }
                    }
                }
            }
            if around.len() < 12 {
                continue;
            }
            around.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let med = around[around.len() / 2];
            if r > 1.4 * med {
                flagged.push((r / med, bx * B, by * B, lev, alone));
            }
        }
    }
    flagged.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    println!("
16x16 blocks of Base-only shadows: {seen} judged, {} noisier than their surround by over 1.4x", flagged.len());
    let alone_mean = flagged.iter().map(|f| f.4).sum::<f32>() / flagged.len().max(1) as f32;
    println!("their mean share of sites left exactly as the Base had them: {:.2}", alone_mean);
    for (r, x, y, lev, alone) in flagged.iter().take(12) {
        println!("  x {x:>5} y {y:>5}  {r:>4.2}x  level {lev:.4} ({:.1} stops)  left alone {alone:.2}", -lev.log2());
    }
}

/// The grain gate (#635): the lag-one autocorrelation of the high-passed luma and chroma of quads in the
/// Base-only shadows against the same in the shadows a wing feeds, at the same levels (stops 7 to 10 under
/// the Base's white), on flat 5x5 neighbourhoods of one kind. Blobs show as a higher correlation.
fn grain(run: &storylight_pipeline::hdr::Run, w: usize, h: usize) {
    let e = &run.merged.e;
    let dom = &run.merged.dominant;
    let (hw, hh) = (w / 2, h / 2);
    let quad = |qx: usize, qy: usize| -> [f32; 4] {
        let i = 2 * qy * w + 2 * qx;
        [e[i], e[i + 1], e[i + w], e[i + w + 1]]
    };
    let kind = |qx: usize, qy: usize| -> u8 {
        let i = 2 * qy * w + 2 * qx;
        let d = [dom[i], dom[i + 1], dom[i + w], dom[i + w + 1]];
        if d.iter().all(|&x| x == 0) {
            0
        } else if d.iter().all(|&x| x != 0 && x < 9) {
            1
        } else {
            2
        }
    };
    // luma, chroma per quad
    let (mut lum, mut chr, mut kd) = (vec![0f32; hw * hh], vec![0f32; hw * hh], vec![2u8; hw * hh]);
    for qy in 0..hh {
        for qx in 0..hw {
            let v = quad(qx, qy);
            let l = (v[0] + v[1] + v[2] + v[3]) * 0.25;
            lum[qy * hw + qx] = l;
            chr[qy * hw + qx] = if l > 1e-6 { (v[0] - v[3]) / l } else { 0.0 };
            kd[qy * hw + qx] = kind(qx, qy);
        }
    }
    // [kind][luma/chroma] -> (sum r r_next, sum r r, count)
    let mut acc = [[(0f64, 0f64, 0usize); 2]; 2];
    let mut var = [[0f64; 2]; 2];
    for qy in 4..hh - 4 {
        for qx in 4..hw - 4 {
            let k = kd[qy * hw + qx];
            if k > 1 {
                continue;
            }
            let l = lum[qy * hw + qx];
            if !(2f32.powi(-10)..2f32.powi(-7)).contains(&l) {
                continue;
            }
            // flat and one kind over 5x5
            let (mut lo, mut hi, mut same) = (f32::MAX, 0f32, true);
            for dy in -2i64..=2 {
                for dx in -2i64..=2 {
                    let j = ((qy as i64 + dy) as usize) * hw + (qx as i64 + dx) as usize;
                    lo = lo.min(lum[j]);
                    hi = hi.max(lum[j]);
                    same &= kd[j] == k;
                }
            }
            if !same || hi > 1.3 * lo {
                continue;
            }
            for (ci, f) in [&lum, &chr].into_iter().enumerate() {
                let hp = |x: usize, y: usize| -> f32 {
                    let mut m = 0f32;
                    for dy in -1i64..=1 {
                        for dx in -1i64..=1 {
                            if dx != 0 || dy != 0 {
                                m += f[((y as i64 + dy) as usize) * hw + (x as i64 + dx) as usize];
                            }
                        }
                    }
                    f[y * hw + x] - m / 8.0
                };
                let r0 = hp(qx, qy) as f64;
                let a = &mut acc[k as usize][ci];
                a.0 += r0 * (hp(qx + 1, qy) as f64 + hp(qx, qy + 1) as f64) * 0.5;
                a.1 += r0 * r0;
                a.2 += 1;
                var[k as usize][ci] += r0 * r0;
            }
        }
    }
    println!("
grain at stops 7-10 on flat same-kind 5x5 areas (lag-1 autocorrelation of the high-passed quads):");
    for (k, name) in ["Base-only", "wing-fed "].iter().enumerate() {
        let (l, c) = (acc[k][0], acc[k][1]);
        println!("  {name}: luma {:+.3}  chroma {:+.3}   ({} quads)", l.0 / l.1.max(1e-12), c.0 / c.1.max(1e-12), l.2);
    }
}
