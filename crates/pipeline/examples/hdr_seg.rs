//! HDR WP4 4c, measured first (#588): can the Eligibility tab's mosaic be made from a
//! superpixel segmentation of the merged picture, what does it cost, and can the Draft (the picture
//! re-made from the user's choices) follow an edit fast enough? A probe, no product code and no UI.
//!
//! It runs the engine on a bracket (`storylight_pipeline::hdr`), segments the merged picture into
//! tiles (SLIC superpixels at a working size of about 1/16 of the frame), gives every tile an
//! eligibility per exposure, groups tiles into regions, and reports the numbers. Then it builds the
//! Draft at 1/4 of the frame (2048 px wide for a 45 MP raw): a one-off preparation (the exposures binned
//! to RGB) and the per-edit render (the engine's weights, times the user's choices per region, summed and
//! tone-mapped), timed against the 300 ms target.
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example hdr_seg -- <out_dir> <raw> <raw> <raw> [more raws]
//! ```
//!
//! The Tech Lead's rulings (2026-09-13): SLIC at about 1200 tiles, compactness 1; pieces under 0.5%
//! of the picture are absorbed by union-find with border counts; the three eligibility thresholds are the
//! named constants below, kept next to each other and tunable.

use std::collections::{BinaryHeap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rawler::RawImageData;
use rayon::prelude::*;
use serde_json::json;
use storylight_ingest::capture;
use storylight_library::brackets::{self, Role};
use storylight_library::rawcheck;
use storylight_pipeline::hdr::{self, Src, CLIP_MARGIN, CRUSH_SIGMAS};
use storylight_pipeline::{color, demosaic_half_with};

// ------------------------------------------------------------------ the tunable constants

/// An exposure is usable in a tile when under this share of the tile is clipped...
const CLIPPED_MAX: f32 = 0.20;
/// ...under this share is crushed...
const CRUSHED_MAX: f32 = 0.20;
/// ...and (a wing) under this share is where the engine's ghost mask says something moved.
const MOVED_MAX: f32 = 0.25;
/// A region under this share of the picture is absorbed into the neighbour it shares the longest border with.
const MIN_REGION: f64 = 0.005;
/// About this many tiles, and how much the tiles keep to a compact shape against following the picture's edges.
const TILES: usize = 1200;
const COMPACT: f32 = 1.0;
/// Half-resolution pixels per working pixel.
const WORK_FACTOR: usize = 8;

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

/// SLIC superpixels: k-means on (l, a, b, x, y) in a window of twice the grid step around each
/// centre. Returns the tile of every pixel, every tile one connected piece.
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
    connect(&label, w, h, (w * h) / (4 * k))
}

// --------------------------------------------------------------- union-find with border counts

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Absorb every piece under `min` (by `size`) into the neighbour it shares the longest border with,
/// smallest first. `adj[i]` holds the border length of piece `i` with each neighbour; absorbing
/// folds the borders together, so nothing is rescanned. Returns each piece's surviving piece.
fn absorb(size: &mut [usize], adj: &mut [HashMap<usize, usize>], min: usize) -> Vec<usize> {
    let n = size.len();
    let mut parent: Vec<usize> = (0..n).collect();
    let mut heap: BinaryHeap<std::cmp::Reverse<(usize, usize)>> = (0..n).filter(|&i| size[i] < min).map(|i| std::cmp::Reverse((size[i], i))).collect();
    while let Some(std::cmp::Reverse((sz, i))) = heap.pop() {
        if parent[i] != i || size[i] != sz || sz >= min {
            continue; // already absorbed, or grew since it was queued
        }
        let Some((&to, _)) = adj[i].iter().max_by_key(|(&o, &len)| (len, std::cmp::Reverse(o))) else { continue };
        let borders = std::mem::take(&mut adj[i]);
        for (o, len) in borders {
            adj[o].remove(&i);
            if o != to {
                *adj[to].entry(o).or_default() += len;
                *adj[o].entry(to).or_default() += len;
            }
        }
        parent[i] = to;
        size[to] += size[i];
        if size[to] < min {
            heap.push(std::cmp::Reverse((size[to], to)));
        }
    }
    (0..n).map(|i| find(&mut parent, i)).collect()
}

/// Connected pieces of equal label become tiles of their own; a piece under `min` pixels joins the
/// neighbour it shares the longest border with. Returns the tile of every pixel and the count.
fn connect(label: &[u32], w: usize, h: usize, min: usize) -> (Vec<u32>, usize) {
    let mut piece = vec![u32::MAX; w * h];
    let mut size: Vec<usize> = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if piece[start] != u32::MAX {
            continue;
        }
        let id = size.len() as u32;
        piece[start] = id;
        stack.push(start);
        let mut n = 0;
        while let Some(p) = stack.pop() {
            n += 1;
            let (x, y) = (p % w, p / w);
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < w && ny < h {
                    let q = ny * w + nx;
                    if piece[q] == u32::MAX && label[q] == label[start] {
                        piece[q] = id;
                        stack.push(q);
                    }
                }
            }
        }
        size.push(n);
    }
    let mut adj: Vec<HashMap<usize, usize>> = vec![HashMap::new(); size.len()];
    for y in 0..h {
        for x in 0..w {
            let a = piece[y * w + x] as usize;
            for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                if nx < w && ny < h {
                    let b = piece[ny * w + nx] as usize;
                    if a != b {
                        *adj[a].entry(b).or_default() += 1;
                        *adj[b].entry(a).or_default() += 1;
                    }
                }
            }
        }
    }
    let root = absorb(&mut size, &mut adj, min);
    let mut remap: HashMap<usize, u32> = HashMap::new();
    let tile_of: Vec<u32> = piece
        .iter()
        .map(|&p| {
            let r = root[p as usize];
            let n = remap.len() as u32;
            *remap.entry(r).or_insert(n)
        })
        .collect();
    (tile_of, remap.len())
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
            let block = 2 * f;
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

/// What the mosaic keeps for a tile and each exposure: the shares the reasons shown to the user are
/// made from ("Bright: 12% clipped"), and whether the exposure is usable there by the three constants.
#[derive(Clone, Debug)]
struct TileExposure {
    clipped: f32,
    crushed: f32,
    moved: f32,
    usable: bool,
}

fn tile_exposures(u: &[Usable], px: &[usize]) -> Vec<TileExposure> {
    let n = px.len().max(1) as f32;
    u.iter()
        .map(|e| {
            let mean = |v: &Vec<f32>| px.iter().map(|&p| v[p]).sum::<f32>() / n;
            let (clipped, crushed, moved) = (mean(&e.clipped), mean(&e.crushed), mean(&e.moved));
            TileExposure { clipped, crushed, moved, usable: clipped < CLIPPED_MAX && crushed < CRUSHED_MAX && moved < MOVED_MAX }
        })
        .collect()
}

fn signature(t: &[TileExposure]) -> u32 {
    t.iter().enumerate().fold(0, |bits, (i, e)| bits | ((e.usable as u32) << i))
}

// ---------------------------------------------------------------------------- the regions

/// Touching tiles of equal eligibility are one region; a region under `min` working pixels joins
/// the neighbour it shares the longest border with. Returns the region of every tile and the count.
fn regions(tile_of: &[u32], tiles: usize, sig: &[u32], w: usize, h: usize, min: usize) -> (Vec<u32>, usize) {
    let mut border: HashMap<(usize, usize), usize> = HashMap::new();
    for y in 0..h {
        for x in 0..w {
            let a = tile_of[y * w + x] as usize;
            for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                if nx < w && ny < h {
                    let b = tile_of[ny * w + nx] as usize;
                    if a != b {
                        *border.entry((a.min(b), a.max(b))).or_default() += 1;
                    }
                }
            }
        }
    }
    let mut parent: Vec<usize> = (0..tiles).collect();
    for &(a, b) in border.keys() {
        if sig[a] == sig[b] {
            let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
            if ra != rb {
                parent[ra] = rb;
            }
        }
    }
    // Regions as pieces: sizes and borders between them, then the same absorption as the tiles'.
    let mut ids: HashMap<usize, usize> = HashMap::new();
    let piece_of_tile: Vec<usize> = (0..tiles)
        .map(|t| {
            let r = find(&mut parent, t);
            let n = ids.len();
            *ids.entry(r).or_insert(n)
        })
        .collect();
    let n = ids.len();
    let mut size = vec![0usize; n];
    for &t in tile_of {
        size[piece_of_tile[t as usize]] += 1;
    }
    let mut adj: Vec<HashMap<usize, usize>> = vec![HashMap::new(); n];
    for (&(a, b), &len) in &border {
        let (pa, pb) = (piece_of_tile[a], piece_of_tile[b]);
        if pa != pb {
            *adj[pa].entry(pb).or_default() += len;
            *adj[pb].entry(pa).or_default() += len;
        }
    }
    let raw_regions = n;
    let root = absorb(&mut size, &mut adj, min);
    let mut remap: HashMap<usize, u32> = HashMap::new();
    let region_of_tile: Vec<u32> = (0..tiles)
        .map(|t| {
            let r = root[piece_of_tile[t]];
            let k = remap.len() as u32;
            *remap.entry(r).or_insert(k)
        })
        .collect();
    let _ = raw_regions;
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

// --------------------------------------------------------------------------------- the Draft

/// The Draft at 1/4 of the frame: every exposure binned to RGB in the Base's units (its white = 1),
/// with whether it is usable at each pixel. Made once per merge; an edit re-weights and re-sums it.
struct Draft {
    w: usize,
    h: usize,
    /// `e[f]`: normalised radiance, three floats a pixel.
    e: Vec<Vec<f32>>,
    /// `lin[f]`: the exposure's own linear value (its black 0, white 1), for the hat weight.
    lin: Vec<Vec<f32>>,
    ok: Vec<Vec<u8>>,
    scale: Vec<f32>,
}

fn build_draft(run: &hdr::Run, bin: usize) -> Draft {
    let (fw, fh) = (run.frames[run.base].raw.width, run.frames[run.base].raw.height);
    let (w, h) = (fw / bin, fh / bin);
    let cfa = match &run.frames[run.base].raw.photometric {
        rawler::rawimage::RawPhotometricInterpretation::Cfa(c) => c.cfa.clone(),
        _ => panic!("not a mosaic"),
    };
    let mut e = Vec::new();
    let mut lin = Vec::new();
    let mut ok = Vec::new();
    for (i, s) in run.frames.iter().enumerate() {
        let d = s.data();
        let range = s.range();
        let (clip, crush) = (s.white - CLIP_MARGIN * range, s.black + CRUSH_SIGMAS * run.sigma_raw);
        let mut ef = vec![0f32; w * h * 3];
        let mut lf = vec![0f32; w * h];
        let mut of = vec![0u8; w * h];
        ef.par_chunks_mut(w * 3).zip(lf.par_chunks_mut(w)).zip(of.par_chunks_mut(w)).enumerate().for_each(|(y, ((erow, lrow), orow))| {
            for x in 0..w {
                let (mut sum, mut cnt) = ([0f32; 3], [0u32; 3]);
                let mut bad = false;
                for dy in 0..bin {
                    for dx in 0..bin {
                        // The exposure is read where the engine's alignment puts it (the shift is in half-size pixels).
                        let (px, py) = (x * bin + dx, y * bin + dy);
                        let (sx, sy) = (px as i32 + 2 * run.shifts[i].0, py as i32 + 2 * run.shifts[i].1);
                        let inside = sx >= 0 && sy >= 0 && (sx as usize) < fw && (sy as usize) < fh;
                        let (qx, qy) = if inside { (sx as usize, sy as usize) } else { (px, py) };
                        bad |= !inside;
                        let v = d[qy * fw + qx] as f32;
                        bad |= v >= clip || v <= crush;
                        let c = match cfa.color_at(qy, qx) {
                            0 => 0,
                            2 => 2,
                            _ => 1,
                        };
                        sum[c] += (v - s.black).max(0.0);
                        cnt[c] += 1;
                    }
                }
                let mut mean = 0f32;
                for c in 0..3 {
                    let m = sum[c] / cnt[c].max(1) as f32 / range;
                    erow[x * 3 + c] = m * run.scales[i];
                    mean += m / 3.0;
                }
                lrow[x] = mean;
                orow[x] = (!bad) as u8;
            }
        });
        e.push(ef);
        lin.push(lf);
        ok.push(of);
    }
    Draft { w, h, e, lin, ok, scale: run.scales.clone() }
}

/// What the user can say about an exposure in a region.
#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Auto,
    Include,
    Exclude,
}

impl Draft {
    /// The Draft under `choice[region][exposure]`, as 8-bit sRGB at the Draft's size: the engine's
    /// weights (the hat on the exposure's own value, by exposure time, zero where unusable or moved)
    /// times the user's choice: Exclude is zero, Include lifts the exposure to at least 15% of the
    /// weight there (D3's floor), Auto leaves the engine's number.
    fn render(&self, region_of: &[u32], choice: &[Vec<Choice>], moved: &[Vec<f32>], out: &mut [u8]) {
        let n = self.e.len();
        out.par_chunks_mut(self.w * 3).enumerate().for_each(|(y, row)| {
            for x in 0..self.w {
                let p = y * self.w + x;
                let r = region_of[p] as usize;
                let mut ws = [0f32; 8];
                let mut total = 0f32;
                for f in 0..n.min(8) {
                    let mut wt = if self.ok[f][p] == 1 { crate::hat_weight(self.lin[f][p]) / self.scale[f] } else { 0.0 };
                    wt *= 1.0 - moved[f][p];
                    ws[f] = wt;
                    total += wt;
                }
                for f in 0..n.min(8) {
                    match choice[r][f] {
                        Choice::Exclude => ws[f] = 0.0,
                        Choice::Include if self.ok[f][p] == 1 => ws[f] = ws[f].max(0.15 * total),
                        _ => {}
                    }
                }
                let sw: f32 = ws[..n.min(8)].iter().sum();
                let mut rgb = [0f32; 3];
                if sw > 0.0 {
                    for f in 0..n.min(8) {
                        for c in 0..3 {
                            rgb[c] += ws[f] * self.e[f][p * 3 + c];
                        }
                    }
                    for c in 0..3 {
                        rgb[c] /= sw;
                    }
                } else {
                    for c in 0..3 {
                        rgb[c] = self.e[0][p * 3 + c];
                    }
                }
                for c in 0..3 {
                    let v = rgb[c].max(0.0);
                    let t = v * (1.0 + v / 16.0) / (1.0 + v); // the plain tone map the other probes use
                    row[x * 3 + c] = (t.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
                }
            }
        });
    }
}

/// The engine's hat weight (`hdr::hat`), by another name here so the Draft reads in one place.
fn hat_weight(x: f32) -> f32 {
    hdr::hat(x).max(1e-3)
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
    if args.len() < 4 {
        return Err("usage: hdr_seg <out_dir> <raw> <raw> [raw..]".into());
    }
    let out_dir = PathBuf::from(&args[0]);
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let inputs: Vec<PathBuf> = args[1..].iter().map(PathBuf::from).collect();

    let t0 = Instant::now();
    let frames: Vec<Src> = inputs.iter().map(|p| load(p)).collect::<Result<_, _>>()?;
    let shots: Vec<brackets::Shot> = inputs
        .iter()
        .zip(&frames)
        .map(|(p, s)| brackets::shot_of(&s.name, capture::read_exif(p).and_then(|f| f.captured_at).unwrap_or(0), true, Some(s.ev), false))
        .collect();
    let tags = brackets::detect(&shots, brackets::WINDOW_SECS, brackets::MIN_SPAN_EV);
    let base = frames.iter().position(|s| tags.get(&s.name).is_some_and(|t| t.role == Role::Base)).ok_or("no Base in the set")?;
    let load_s = t0.elapsed().as_secs_f64();

    let t1 = Instant::now();
    let mut run = hdr::merge_set(frames, base, false, &storylight_pipeline::CancelFlag::default(), &mut |_, _| {}).map_err(|e| e.to_string())?;
    let merge_s = t1.elapsed().as_secs_f64();
    let samples = std::mem::take(&mut run.merged.e);
    let merged_raw = hdr::merged_raw(&run.frames[base].raw, samples);

    // --- the mosaic ---------------------------------------------------------------------------
    let t2 = Instant::now();
    let work = working_picture(&merged_raw, WORK_FACTOR);
    let work_s = t2.elapsed().as_secs_f64();
    let t3 = Instant::now();
    let (tile_of, n_tiles) = slic(&work, TILES, COMPACT, 6);
    let slic_s = t3.elapsed().as_secs_f64();

    let t4 = Instant::now();
    let usable = usability(&run, WORK_FACTOR, work.w, work.h);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); n_tiles];
    for (p, &t) in tile_of.iter().enumerate() {
        members[t as usize].push(p);
    }
    let tile_info: Vec<Vec<TileExposure>> = members.iter().map(|m| tile_exposures(&usable, m)).collect();
    let sig: Vec<u32> = tile_info.iter().map(|t| signature(t)).collect();
    let total_px = work.w * work.h;
    let (region_of_tile, n_regions) = regions(&tile_of, n_tiles, &sig, work.w, work.h, (total_px as f64 * MIN_REGION) as usize);
    let elig_s = t4.elapsed().as_secs_f64();

    let mut area = vec![0usize; n_regions];
    for &t in &tile_of {
        area[region_of_tile[t as usize] as usize] += 1;
    }
    let mut areas: Vec<f64> = area.iter().map(|&a| 100.0 * a as f64 / total_px as f64).collect();
    areas.sort_by(|a, b| b.partial_cmp(a).unwrap());
    let recall = edge_recall(&work, &tile_of);
    let mut tile_sizes: Vec<usize> = members.iter().map(|m| m.len()).collect();
    tile_sizes.sort();
    let distinct_sigs = sig.iter().collect::<std::collections::BTreeSet<_>>().len();

    // --- the Draft ---------------------------------------------------------------------------------
    let t5 = Instant::now();
    let draft = build_draft(&run, 4);
    let prep_s = t5.elapsed().as_secs_f64();
    let (dw, dh) = (draft.w, draft.h);
    // The region and the moved share of every Draft pixel, from the working size and the half-size ghost masks.
    let region_of: Vec<u32> = (0..dw * dh)
        .map(|p| {
            let (x, y) = ((p % dw) * work.w / dw, (p / dw) * work.h / dh);
            region_of_tile[tile_of[y.min(work.h - 1) * work.w + x.min(work.w - 1)] as usize]
        })
        .collect();
    let hw = run.frames[run.base].raw.width / 2;
    let moved: Vec<Vec<f32>> = (0..run.frames.len())
        .map(|f| {
            if run.ghosts[f].is_empty() {
                vec![0f32; dw * dh]
            } else {
                (0..dw * dh).map(|p| run.ghosts[f][((p / dw) * 2).min(run.frames[0].raw.height / 2 - 1) * hw + ((p % dw) * 2).min(hw - 1)]).collect()
            }
        })
        .collect();
    let n_exp = run.frames.len();
    let mut choice: Vec<Vec<Choice>> = vec![vec![Choice::Auto; n_exp]; n_regions];
    let mut out = vec![0u8; dw * dh * 3];
    draft.render(&region_of, &choice, &moved, &mut out); // warm
    let reps = 20;
    let mut times: Vec<f64> = Vec::new();
    for k in 0..reps {
        // An edit: one region's choice for one exposure changes.
        let r = k % n_regions;
        choice[r][1 % n_exp] = match k % 3 {
            0 => Choice::Exclude,
            1 => Choice::Include,
            _ => Choice::Auto,
        };
        let t = Instant::now();
        draft.render(&region_of, &choice, &moved, &mut out);
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    image::RgbImage::from_raw(dw as u32, dh as u32, out.clone()).unwrap().save(out_dir.join("draft.png")).map_err(|e| e.to_string())?;

    // A picture of the mosaic.
    let mut img = image::RgbImage::new(work.w as u32, work.h as u32);
    for p in 0..total_px {
        let v = ((work.lab[p][0].exp2()).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
        let r = region_of_tile[tile_of[p] as usize];
        let tint = [(r * 97 % 200 + 40) as u8, (r * 57 % 200 + 40) as u8, (r * 151 % 200 + 40) as u8];
        let px = [((v as u16 + tint[0] as u16) / 2) as u8, ((v as u16 + tint[1] as u16) / 2) as u8, ((v as u16 + tint[2] as u16) / 2) as u8];
        let (x, y) = (p % work.w, p / work.w);
        let edge = x + 1 < work.w && y + 1 < work.h && (tile_of[p] != tile_of[p + 1] || tile_of[p] != tile_of[p + work.w]);
        img.put_pixel(x as u32, y as u32, image::Rgb(if edge { [0, 0, 0] } else { px }));
    }
    img.save(out_dir.join("tiles-and-regions.png")).map_err(|e| e.to_string())?;

    let _ = RawImageData::Float(Vec::new());
    let names: Vec<&str> = run.frames.iter().map(|f| f.name.as_str()).collect();
    let report = json!({
        "set": names,
        "constants": { "clipped_max": CLIPPED_MAX, "crushed_max": CRUSHED_MAX, "moved_max": MOVED_MAX, "min_region": MIN_REGION, "tiles": TILES, "compact": COMPACT },
        "working_size": [work.w, work.h],
        "tiles": n_tiles,
        "tile_px_min_median_max": [tile_sizes[0], tile_sizes[tile_sizes.len() / 2], tile_sizes[tile_sizes.len() - 1]],
        "edge_recall": recall,
        "eligibility": { "distinct_signatures": distinct_sigs, "regions": n_regions,
                         "largest_region_areas_pct": areas.iter().take(8).collect::<Vec<_>>(),
                         "regions_over_1pct": areas.iter().filter(|a| **a >= 1.0).count() },
        "draft": { "size": [dw, dh], "prep_seconds": prep_s, "render_ms": { "min": times[0], "median": times[times.len() / 2], "max": times[times.len() - 1] }, "target_ms": 300 },
        "seconds": { "load": load_s, "merge": merge_s, "working_picture": work_s, "slic": slic_s, "eligibility_and_regions": elig_s },
    });
    std::fs::write(out_dir.join("seg.json"), serde_json::to_string_pretty(&report).unwrap()).map_err(|e| e.to_string())?;
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    Ok(())
}
