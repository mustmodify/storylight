//! HDR #629: the noise islands, measured. At +3 EV on a dark foreground the merge shows rectangular
//! patches clearly noisier than the merged shadows around them. The suspicion is the Base-only
//! pixels: where the ghost test calls a wing's pixel motion its weight goes to nothing, and where
//! both wings are masked the Base (the noisiest frame in the shadows) is all there is.
//!
//! This runs the real merge on one bracket and reports, per level in stops under the Base's white:
//! how much of the shadows are Base-only, and the noise (a robust estimate, relative to the level)
//! in the Base-only pixels against the pixels a wing contributes to. And how big the Base-only
//! areas are, since a speck vanishes and a patch does not.
//!
//! A measurement tool, no product code; the raws are opened for reading only.
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example hdr_island_probe -- <base.CR3> <wing.CR3> <wing.CR3>
//! ```

use std::path::Path;

use storylight_ingest::capture;
use storylight_library::rawcheck;
use storylight_pipeline::hdr::{merge_set, Src};
use storylight_pipeline::CancelFlag;

fn load(path: &Path) -> Result<Src, String> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let facts = capture::read_exif(path).ok_or_else(|| format!("{name}: no header facts"))?;
    let ev = rawcheck::ev100(&facts).ok_or_else(|| format!("{name}: no exposure in the header"))?;
    let raw = rawler::decode_file(path).map_err(|e| format!("{name}: {e}"))?;
    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    Ok(Src { name, raw, ev, black, white })
}

/// Min (erode) or max (dilate) over a `(2r+1)` square, separable.
fn square(mask: &[bool], w: usize, h: usize, r: usize, grow: bool) -> Vec<bool> {
    let pass = |src: &[bool], horizontal: bool| -> Vec<bool> {
        let mut out = vec![false; src.len()];
        for y in 0..h {
            for x in 0..w {
                let mut acc = !grow;
                for d in -(r as i32)..=r as i32 {
                    let (xx, yy) = if horizontal { (x as i32 + d, y as i32) } else { (x as i32, y as i32 + d) };
                    let v = if xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 { !grow } else { src[yy as usize * w + xx as usize] };
                    if grow {
                        acc |= v;
                    } else {
                        acc &= v;
                    }
                }
                out[y * w + x] = acc;
            }
        }
        out
    };
    pass(&pass(mask, true), false)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.len() != 3 {
        return Err("usage: hdr_island_probe <base.CR3> <wing.CR3> <wing.CR3>".into());
    }
    let frames: Vec<Src> = paths.iter().map(|p| load(Path::new(p))).collect::<Result<_, _>>()?;
    for f in &frames {
        println!("{}: EV100 {:.2}", f.name, f.ev);
    }
    let run = merge_set(frames, 0, true, &CancelFlag::default(), &mut |_, _| {}).map_err(|e| format!("{e:#}"))?;
    let (w, h) = (run.frames[0].raw.width, run.frames[0].raw.height);
    let (hw, hh) = (w / 2, h / 2);
    let e = &run.merged.e;
    println!("merged {w} x {h}; wings' ghost area {:?}; scales {:?}", run.ghost_area, run.scales);

    // per quad: the merged level (mean of its four sites, the Base's white = 1) and how much any wing counts
    let mut level = vec![0f32; hw * hh];
    let mut wing_say = vec![0f32; hw * hh];
    for y in 0..hh {
        for x in 0..hw {
            let i = 2 * y * w + 2 * x;
            level[y * hw + x] = (e[i] + e[i + 1] + e[i + w] + e[i + w + 1]) * 0.25;
            wing_say[y * hw + x] = run.ghosts.iter().filter(|g| !g.is_empty()).map(|g| 1.0 - g[y * hw + x]).fold(0.0, f32::max);
        }
    }
    let base_only: Vec<bool> = wing_say.iter().map(|a| *a < 0.05).collect();
    let wing_fed: Vec<bool> = wing_say.iter().map(|a| *a > 0.95).collect();
    // interiors: away from the edge of their class, so the noise estimate is not at a seam
    let base_interior = square(&base_only, hw, hh, 1, false);
    let wing_interior = square(&wing_fed, hw, hh, 1, false);

    // the noise of a quad, robustly: its level against the mean of its four neighbours, white noise
    // leaves 1.25 sigma^2 in that residual; the MAD of the residuals ignores the odd edge
    let resid = |x: usize, y: usize| -> f32 {
        let n = level[y * hw + x - 1] + level[y * hw + x + 1] + level[(y - 1) * hw + x] + level[(y + 1) * hw + x];
        level[y * hw + x] - n * 0.25
    };
    let mad_sigma = |mut r: Vec<f32>| -> f32 {
        if r.len() < 60 {
            return f32::NAN;
        }
        r.iter_mut().for_each(|v| *v = v.abs());
        r.sort_by(|a, b| a.total_cmp(b));
        1.4826 * r[r.len() / 2] / 1.25f32.sqrt()
    };

    println!("\nlevel (stops under the Base's white)   quads   Base-only   partial   wing-fed   noise/level Base-only   wing-fed   ratio");
    let mut tot = 0usize;
    let mut tot_base = 0usize;
    for lo in (-11..-2).rev().map(|s| s as f32) {
        let (lo_v, hi_v) = (2f32.powf(lo), 2f32.powf(lo + 1.0));
        let (mut n, mut nb, mut nw) = (0usize, 0usize, 0usize);
        let (mut rb, mut rw) = (Vec::new(), Vec::new());
        let (mut mb, mut mw) = (0f64, 0f64);
        for y in 1..hh - 1 {
            for x in 1..hw - 1 {
                let l = level[y * hw + x];
                if !(lo_v..hi_v).contains(&l) {
                    continue;
                }
                n += 1;
                let i = y * hw + x;
                if base_only[i] {
                    nb += 1;
                }
                if wing_fed[i] {
                    nw += 1;
                }
                if base_interior[i] && rb.len() < 400_000 {
                    rb.push(resid(x, y));
                    mb += l as f64;
                }
                if wing_interior[i] && rw.len() < 400_000 {
                    rw.push(resid(x, y));
                    mw += l as f64;
                }
            }
        }
        if n == 0 {
            continue;
        }
        tot += n;
        tot_base += nb;
        let (nbn, nwn) = (rb.len(), rw.len());
        let sb = mad_sigma(rb) / (mb / nbn.max(1) as f64) as f32;
        let sw = mad_sigma(rw) / (mw / nwn.max(1) as f64) as f32;
        println!(
            "[{:>3}, {:>3})                           {:>9}  {:>8.1}%  {:>7.1}%  {:>8.1}%   {:>20.3}   {:>8.3}   {:>5.2}",
            lo as i32,
            lo as i32 + 1,
            n,
            100.0 * nb as f64 / n as f64,
            100.0 * (n - nb - nw) as f64 / n as f64,
            100.0 * nw as f64 / n as f64,
            sb,
            sw,
            sb / sw
        );
    }
    println!("all shadows (below 2^-3 of the Base's white): {tot} quads, {:.1}% Base-only", 100.0 * tot_base as f64 / tot.max(1) as f64);

    // how big the Base-only areas are, among the shadows (flood fill on the quad grid)
    let shadow = |i: usize| level[i] < 0.125;
    let mut seen = vec![false; hw * hh];
    let mut sizes: Vec<usize> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..hw * hh {
        if seen[start] || !base_only[start] || !shadow(start) {
            continue;
        }
        let mut size = 0;
        stack.push(start);
        seen[start] = true;
        while let Some(i) = stack.pop() {
            size += 1;
            let (x, y) = (i % hw, i / hw);
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < hw && ny < hh {
                    let j = ny * hw + nx;
                    if !seen[j] && base_only[j] && shadow(j) {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        sizes.push(size);
    }
    let total: usize = sizes.iter().sum();
    println!("\nBase-only areas in the shadows: {} areas, {total} quads ({:.2}% of the picture)", sizes.len(), 100.0 * total as f64 / (hw * hh) as f64);
    println!("size in quads (a quad is 2x2 photosites)   areas   share of Base-only shadow area");
    for (lo, hi) in [(1, 4), (4, 16), (16, 64), (64, 256), (256, 1024), (1024, 4096), (4096, usize::MAX)] {
        let (c, s) = sizes.iter().filter(|s| (lo..hi).contains(*s)).fold((0, 0), |(c, s), z| (c + 1, s + z));
        println!("[{lo:>5}, {})   {c:>14}   {:>5.1}%", if hi == usize::MAX { "inf".to_string() } else { hi.to_string() }, 100.0 * s as f64 / total.max(1) as f64);
    }
    Ok(())
}
