//! HDR WP4 4c, measured first (#588): can the Eligibility tab's mosaic be made from a
//! superpixel segmentation of the merged picture, and what does it cost? A probe, no product
//! code and no UI: it runs the engine on a bracket (`storylight_pipeline::hdr`), segments the
//! merged picture into tiles (SLIC superpixels, at a working size of about 1/16 of the frame), gives
//! every tile an eligibility per exposure (usable where neither clipped nor crushed nor moved),
//! groups tiles into regions (connected tiles of equal eligibility, small ones absorbed into
//! their neighbour) and reports the numbers: how many tiles and regions, how big, how well the
//! tiles follow the picture's edges (against a plain grid of the same count), and the time.
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example hdr_seg -- <out_dir> <raw> <raw> <raw> [--tiles N] [--compact M]
//! ```

use std::path::{Path, PathBuf};
use std::time::Instant;

use rayon::prelude::*;
use serde_json::json;
use storylight_ingest::capture;
use storylight_library::brackets::{self, Role};
use storylight_library::rawcheck;
use storylight_pipeline::hdr::{self, Src, CLIP_MARGIN, CRUSH_SIGMAS};
use storylight_pipeline::{color, demosaic_half_with};

// ------------------------------------------------------------------------------ loading

fn load(path: &Path) -> Result<Src, String> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let facts = capture::read_exif(path).ok_or_else(|| format!("{name}: no header facts"))?;
    let ev = rawcheck::ev100(&facts).ok_or_else(|| format!("{name}: no exposure in the header"))?;
    let raw = rawler::decode_file(path).map_err(|e| format!("{name}: {e}"))?;
    if raw.cpp != 1 {
        return Err(format!("{name}: not a Bayer mosaic"));
    }
    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    Ok(Src { name, raw, ev, black, white })
}

// ------------------------------------------------------------------------- the working picture

/// What the segmentation sees at the working size: per pixel, log radiance and two chroma
/// ratios, from the merged picture demosaiced at half size and box-averaged by `f`.
struct Work {
    w: usize,
    h: usize,
    /// `[l, a, b]` per pixel, in stops (l: log2 of luminance, a: log2 R/G, b: log2 B/G).
    lab: Vec<[f32; 3]>,
}

fn working_picture(merged_raw: &rawler::RawImage, f: usize) -> Work {
    let profile = color::camera_neutral(merged_raw);
    let (rgb, hw, hh) = demosaic_half_with(merged_raw, &profile).expect("demosaic");
    let (hw, hh) = (hw as usize, hh as usize);
    let (w, h) = (hw / f, hh / f);
    let mut lab = vec![[0f32; 3]; w * h];
    lab.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let mut s = [0f64; 3];
            for dy in 0..f {
                for dx in 0..f {
                    let i = ((y * f + dy) * hw + x * f + dx) * 3;
                    for c in 0..3 {
                        s[c] += rgb[i + c].max(0.0) as f64;
                    }
                }
            }
            let n = (f * f) as f64;
            let (r, g, b) = (s[0] / n + 1e-5, s[1] / n + 1e-5, s[2] / n + 1e-5);
            let y_lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            *o = [y_lum.log2() as f32, (r / g).log2() as f32, (b / g).log2() as f32];
        }
    });
    Work { w, h, lab }
}

// ------------------------------------------------------------------------------------- SLIC

/// SLIC superpixels: k-means on (l, a, b, x, y) in a window of twice the grid step around
/// each centre. `compact` weighs distance in the picture against distance in colour (stops per
/// working pixel). Returns the label of every pixel (not necessarily connected: `relabel`).
fn slic(work: &Work, tiles: usize, compact: f32, iters: usize) -> (Vec<u32>, usize) {
    let (w, h) = (work.w, work.h);
    let s = ((w * h) as f32 / tiles as f32).sqrt().max(2.0);
    let (nx, ny) = (((w as f32 / s).round() as usize).max(1), ((h as f32 / s).round() as usize).max(1));
    let mut centres: Vec<[f32; 5]> = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let (cx, cy) = (((i as f32 + 0.5) * w as f32 / nx as f32) as usize, ((j as f32 + 0.5) * h as f32 / ny as f32) as usize);
            let p = work.lab[cy.min(h - 1) * w + cx.min(w - 1)];
            centres.push([p[0], p[1], p[2], cx as f32, cy as f32]);
        }
    }
    let k = centres.len();
    let mut label = vec![u32::MAX; w * h];
    let (sx, sy) = (w as f32 / nx as f32, h as f32 / ny as f32);
    for _ in 0..iters {
        let mut best = vec![f32::MAX; w * h];
        for (ci, c) in centres.iter().enumerate() {
            let (x0, x1) = (((c[3] - sx).max(0.0)) as usize, ((c[3] + sx) as usize + 1).min(w));
            let (y0, y1) = (((c[4] - sy).max(0.0)) as usize, ((c[4] + sy) as usize + 1).min(h));
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = work.lab[y * w + x];
                    let dc = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
                    let ds = ((x as f32 - c[3]).powi(2) + (y as f32 - c[4]).powi(2)) / (sx * sy);
                    let d = dc + compact * compact * ds;
                    if d < best[y * w + x] {
                        best[y * w + x] = d;
                        label[y * w + x] = ci as u32;
                    }
                }
            }
        }
        let mut sum = vec![[0f64; 6]; k];
        for y in 0..h {
            for x in 0..w {
                let l = label[y * w + x];
                if l == u32::MAX {
                    continue;
                }
                let p = work.lab[y * w + x];
                let a = &mut sum[l as usize];
                a[0] += p[0] as f64;
                a[1] += p[1] as f64;
                a[2] += p[2] as f64;
                a[3] += x as f64;
                a[4] += y as f64;
                a[5] += 1.0;
            }
        }
        for (c, a) in centres.iter_mut().zip(&sum) {
            if a[5] > 0.0 {
                *c = [(a[0] / a[5]) as f32, (a[1] / a[5]) as f32, (a[2] / a[5]) as f32, (a[3] / a[5]) as f32, (a[4] / a[5]) as f32];
            }
        }
    }
    for l in label.iter_mut() {
        if *l == u32::MAX {
            *l = 0;
        }
    }
    relabel(&mut label, w, h, (w * h) / (4 * k))
}

/// Make every tile one connected piece: pieces of a label split apart become tiles of their own,
/// and a piece smaller than `min` pixels joins the neighbour it shares the longest border with.
fn relabel(label: &mut [u32], w: usize, h: usize, min: usize) -> (Vec<u32>, usize) {
    let mut out = vec![u32::MAX; w * h];
    let mut sizes: Vec<usize> = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if out[start] != u32::MAX {
            continue;
        }
        let id = sizes.len() as u32;
        let src = label[start];
        out[start] = id;
        stack.push(start);
        let mut n = 0;
        while let Some(p) = stack.pop() {
            n += 1;
            let (x, y) = (p % w, p / w);
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < w && ny < h {
                    let q = ny * w + nx;
                    if out[q] == u32::MAX && label[q] == src {
                        out[q] = id;
                        stack.push(q);
                    }
                }
            }
        }
        sizes.push(n);
    }
    // Absorb the small pieces, smallest first.
    let mut order: Vec<usize> = (0..sizes.len()).filter(|&i| sizes[i] < min).collect();
    order.sort_by_key(|&i| sizes[i]);
    let mut parent: Vec<u32> = (0..sizes.len() as u32).collect();
    let find = |parent: &Vec<u32>, mut i: u32| {
        while parent[i as usize] != i {
            i = parent[i as usize];
        }
        i
    };
    for &i in &order {
        let mut border: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
        for p in 0..w * h {
            if find(&parent, out[p]) != find(&parent, i as u32) {
                continue;
            }
            let (x, y) = (p % w, p / w);
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < w && ny < h {
                    let o = find(&parent, out[ny * w + nx]);
                    if o != find(&parent, i as u32) {
                        *border.entry(o).or_default() += 1;
                    }
                }
            }
        }
        if let Some((&to, _)) = border.iter().max_by_key(|(_, n)| **n) {
            let r = find(&parent, i as u32);
            parent[r as usize] = to;
        }
    }
    let mut remap = std::collections::HashMap::new();
    for p in out.iter_mut() {
        let r = find(&parent, *p);
        let n = remap.len() as u32;
        *p = *remap.entry(r).or_insert(n);
    }
    let count = remap.len();
    (out, count)
}

// --------------------------------------------------------------------------- eligibility

/// Per exposure, per working pixel: the share of its raw pixels that are clipped, crushed, and
/// (a wing) the mean of the engine's ghost mask: what decides whether the exposure is usable there.
struct Usable {
    clipped: Vec<f32>,
    crushed: Vec<f32>,
    moved: Vec<f32>,
}

fn usability(run: &hdr::Run, f: usize, w: usize, h: usize) -> Vec<Usable> {
    let (fw, fh) = (run.frames[run.base].raw.width, run.frames[run.base].raw.height);
    let hw = fw / 2;
    run.frames
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let d = s.data();
            let range = s.range();
            let (clip, crush) = (s.white - CLIP_MARGIN * range, s.black + CRUSH_SIGMAS * run.sigma_raw);
            let (mut clipped, mut crushed, mut moved) = (vec![0f32; w * h], vec![0f32; w * h], vec![0f32; w * h]);
            let block = 2 * f; // raw pixels per working pixel, per side
            for y in 0..h {
                for x in 0..w {
                    let (mut c, mut k, mut n) = (0u32, 0u32, 0u32);
                    for dy in (0..block).step_by(2) {
                        for dx in (0..block).step_by(2) {
                            let (px, py) = (x * block + dx, y * block + dy);
                            if px >= fw || py >= fh {
                                continue;
                            }
                            let v = d[py * fw + px] as f32;
                            c += (v >= clip) as u32;
                            k += (v <= crush) as u32;
                            n += 1;
                        }
                    }
                    let n = n.max(1) as f32;
                    clipped[y * w + x] = c as f32 / n;
                    crushed[y * w + x] = k as f32 / n;
                    if !run.ghosts[i].is_empty() {
                        let mut m = 0f32;
                        for dy in 0..f {
                            for dx in 0..f {
                                m += run.ghosts[i][(y * f + dy) * hw + x * f + dx];
                            }
                        }
                        moved[y * w + x] = m / (f * f) as f32;
                    }
                }
            }
            Usable { clipped, crushed, moved }
        })
        .collect()
}

/// An exposure is usable in a tile when under 20% of it is clipped, under 20% crushed, and under
/// 25% moved (the Base is never "moved": it is what the others are compared to).
fn eligibility_signature(u: &[Usable], px: &[usize]) -> u32 {
    let mut bits = 0u32;
    for (i, e) in u.iter().enumerate() {
        let n = px.len() as f32;
        let mean = |v: &Vec<f32>| px.iter().map(|&p| v[p]).sum::<f32>() / n;
        let ok = mean(&e.clipped) < 0.2 && mean(&e.crushed) < 0.2 && mean(&e.moved) < 0.25;
        bits |= (ok as u32) << i;
    }
    bits
}

// ---------------------------------------------------------------------------- the regions

/// Tiles of equal eligibility that touch are one region; a region under `min` working pixels
/// joins the neighbour it shares the longest border with. Returns the region of every tile and the count.
fn regions(tile_of: &[u32], tiles: usize, sig: &[u32], w: usize, h: usize, min: usize) -> (Vec<u32>, usize) {
    // Tile adjacency with border lengths.
    let mut border: std::collections::HashMap<(u32, u32), usize> = std::collections::HashMap::new();
    for y in 0..h {
        for x in 0..w {
            let a = tile_of[y * w + x];
            for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                if nx < w && ny < h {
                    let b = tile_of[ny * w + nx];
                    if a != b {
                        *border.entry((a.min(b), a.max(b))).or_default() += 1;
                    }
                }
            }
        }
    }
    let mut size = vec![0usize; tiles];
    for &t in tile_of {
        size[t as usize] += 1;
    }
    let mut parent: Vec<u32> = (0..tiles as u32).collect();
    fn find(parent: &mut Vec<u32>, mut i: u32) -> u32 {
        while parent[i as usize] != i {
            parent[i as usize] = parent[parent[i as usize] as usize];
            i = parent[i as usize];
        }
        i
    }
    for (&(a, b), _) in &border {
        if sig[a as usize] == sig[b as usize] {
            let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
            if ra != rb {
                parent[ra as usize] = rb;
            }
        }
    }
    // Absorb small regions into their best-bordered neighbour, smallest first, until none is small.
    loop {
        let mut rsize: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
        for t in 0..tiles as u32 {
            *rsize.entry(find(&mut parent, t)).or_default() += size[t as usize];
        }
        let Some((&small, _)) = rsize.iter().filter(|(_, &n)| n < min).min_by_key(|(_, &n)| n) else { break };
        let mut by: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
        for (&(a, b), &len) in &border {
            let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
            if ra == small && rb != small {
                *by.entry(rb).or_default() += len;
            } else if rb == small && ra != small {
                *by.entry(ra).or_default() += len;
            }
        }
        match by.iter().max_by_key(|(_, &n)| n) {
            Some((&to, _)) => parent[small as usize] = to,
            None => break, // the whole picture is one region
        }
    }
    let mut remap: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
    let mut region_of_tile = vec![0u32; tiles];
    for t in 0..tiles as u32 {
        let r = find(&mut parent, t);
        let n = remap.len() as u32;
        region_of_tile[t as usize] = *remap.entry(r).or_insert(n);
    }
    (region_of_tile, remap.len())
}

// ----------------------------------------------------------------------------- the numbers

/// Of the strongest edges of the picture (the top 6% of gradient), the share that lie within one
/// working pixel of a boundary between two tiles.
fn edge_recall(work: &Work, tile_of: &[u32]) -> f64 {
    let (w, h) = (work.w, work.h);
    let mut grad = vec![0f32; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let g = |dx: i32, dy: i32| work.lab[((y as i32 + dy) as usize) * w + (x as i32 + dx) as usize][0];
            let (gx, gy) = (g(1, 0) - g(-1, 0), g(0, 1) - g(0, -1));
            grad[y * w + x] = (gx * gx + gy * gy).sqrt();
        }
    }
    let mut sorted: Vec<f32> = grad.iter().copied().filter(|v| *v > 0.0).collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let thr = sorted[(sorted.len() as f64 * 0.94) as usize];
    let mut near = vec![false; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let t = tile_of[y * w + x];
            if [(x + 1, y), (x, y + 1), (x - 1, y), (x, y - 1)].iter().any(|&(nx, ny)| tile_of[ny * w + nx] != t) {
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        near[((y as i32 + dy) as usize) * w + (x as i32 + dx) as usize] = true;
                    }
                }
            }
        }
    }
    let (mut hit, mut total) = (0u64, 0u64);
    for i in 0..w * h {
        if grad[i] >= thr {
            total += 1;
            hit += near[i] as u64;
        }
    }
    hit as f64 / total.max(1) as f64
}

fn grid_labels(w: usize, h: usize, tiles: usize) -> Vec<u32> {
    let s = ((w * h) as f32 / tiles as f32).sqrt();
    let nx = (w as f32 / s).ceil() as usize;
    (0..w * h).map(|p| (((p / w) as f32 / s) as usize * nx + ((p % w) as f32 / s) as usize) as u32).collect()
}

// ------------------------------------------------------------------------------------ main

fn main() {
    if let Err(e) = run() {
        eprintln!("hdr_seg: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mut tiles, mut compact) = (1200usize, 3.0f32);
    let mut rest: Vec<&String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--tiles" => tiles = it.next().and_then(|v| v.parse().ok()).ok_or("--tiles N")?,
            "--compact" => compact = it.next().and_then(|v| v.parse().ok()).ok_or("--compact M")?,
            _ => rest.push(a),
        }
    }
    if rest.len() < 3 {
        return Err("usage: hdr_seg <out_dir> <raw> <raw> [raw..] [--tiles N] [--compact M]".into());
    }
    let out_dir = PathBuf::from(rest.remove(0));
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let inputs: Vec<PathBuf> = rest.iter().map(|a| PathBuf::from(a.as_str())).collect();

    let t0 = Instant::now();
    let frames: Vec<Src> = inputs.iter().map(|p| load(p)).collect::<Result<_, _>>()?;
    // The Base: the bracket detector's choice.
    let shots: Vec<brackets::Shot> = inputs
        .iter()
        .zip(&frames)
        .map(|(p, s)| brackets::shot_of(&s.name, capture::read_exif(p).and_then(|f| f.captured_at).unwrap_or(0), true, Some(s.ev), false))
        .collect();
    let tags = brackets::detect(&shots, brackets::WINDOW_SECS, brackets::MIN_SPAN_EV);
    let base = frames.iter().position(|s| tags.get(&s.name).is_some_and(|t| t.role == Role::Base)).ok_or("no Base in the set")?;
    let load_s = t0.elapsed().as_secs_f64();

    let t1 = Instant::now();
    let mut run = hdr::merge_set(frames, base, false, &mut |_, _| {})?;
    let merge_s = t1.elapsed().as_secs_f64();
    let samples = std::mem::take(&mut run.merged.e);
    let merged_raw = hdr::merged_raw(&run.frames[base].raw, samples);

    const F: usize = 8; // half-resolution pixels per working pixel
    let t2 = Instant::now();
    let work = working_picture(&merged_raw, F);
    let work_s = t2.elapsed().as_secs_f64();

    let t3 = Instant::now();
    let (tile_of, n_tiles) = slic(&work, tiles, compact, 6);
    let slic_s = t3.elapsed().as_secs_f64();

    let t4 = Instant::now();
    let usable = usability(&run, F, work.w, work.h);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); n_tiles];
    for (p, &t) in tile_of.iter().enumerate() {
        members[t as usize].push(p);
    }
    let sig: Vec<u32> = members.iter().map(|m| eligibility_signature(&usable, m)).collect();
    let distinct_sigs = sig.iter().collect::<std::collections::BTreeSet<_>>().len();
    let total_px = work.w * work.h;
    let (region_of_tile, n_regions_small) = regions(&tile_of, n_tiles, &sig, work.w, work.h, total_px / 400); // >= 0.25%
    let (_, n_regions_raw) = regions(&tile_of, n_tiles, &sig, work.w, work.h, 0);
    let elig_s = t4.elapsed().as_secs_f64();

    // Region areas, largest first.
    let mut area = vec![0usize; n_regions_small];
    for &t in &tile_of {
        area[region_of_tile[t as usize] as usize] += 1;
    }
    let mut areas: Vec<f64> = area.iter().map(|&a| 100.0 * a as f64 / total_px as f64).collect();
    areas.sort_by(|a, b| b.partial_cmp(a).unwrap());

    // The tiles against a plain grid of the same count.
    let recall = edge_recall(&work, &tile_of);
    let recall_grid = edge_recall(&work, &grid_labels(work.w, work.h, n_tiles));
    let mut tile_sizes: Vec<usize> = members.iter().map(|m| m.len()).collect();
    tile_sizes.sort();

    // A picture: the merged picture with the tile borders and the regions tinted.
    let mut img = image::RgbImage::new(work.w as u32, work.h as u32);
    for p in 0..total_px {
        let l = work.lab[p][0];
        let v = ((l.exp2() * 1.0).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
        let r = region_of_tile[tile_of[p] as usize];
        let tint = [(r * 97 % 200 + 40) as u8, (r * 57 % 200 + 40) as u8, (r * 151 % 200 + 40) as u8];
        let px = [((v as u16 + tint[0] as u16) / 2) as u8, ((v as u16 + tint[1] as u16) / 2) as u8, ((v as u16 + tint[2] as u16) / 2) as u8];
        let (x, y) = (p % work.w, p / work.w);
        let edge = x + 1 < work.w && y + 1 < work.h && (tile_of[p] != tile_of[p + 1] || tile_of[p] != tile_of[p + work.w]);
        img.put_pixel(x as u32, y as u32, image::Rgb(if edge { [0, 0, 0] } else { px }));
    }
    img.save(out_dir.join("tiles-and-regions.png")).map_err(|e| e.to_string())?;

    let names: Vec<&str> = run.frames.iter().map(|f| f.name.as_str()).collect();
    let report = json!({
        "set": names,
        "working_size": [work.w, work.h],
        "tiles_asked": tiles, "compactness": compact,
        "tiles": n_tiles,
        "tile_px_min_median_max": [tile_sizes[0], tile_sizes[tile_sizes.len() / 2], tile_sizes[tile_sizes.len() - 1]],
        "edge_recall": { "tiles": recall, "plain_grid_same_count": recall_grid },
        "eligibility": { "distinct_signatures": distinct_sigs, "regions_before_absorbing": n_regions_raw, "regions": n_regions_small,
                         "largest_region_areas_pct": areas.iter().take(8).collect::<Vec<_>>(),
                         "regions_over_1pct": areas.iter().filter(|a| **a >= 1.0).count() },
        "seconds": { "load": load_s, "merge": merge_s, "working_picture": work_s, "slic": slic_s, "eligibility_and_regions": elig_s },
    });
    std::fs::write(out_dir.join("seg.json"), serde_json::to_string_pretty(&report).unwrap()).map_err(|e| e.to_string())?;
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    Ok(())
}
