//! HDR WP3: the engine spike. One real aligned raw HDR merge of one bracket,
//! written as a float CFA DNG, with the numbers the report needs.
//! Design: docs/design/hdr-wp3-spike-design.md; report: docs/design/hdr-merge-spike.md.
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example hdr_spike -- \
//!     <out_dir> <raw> <raw> <raw> [more raws] [--jpg <camera jpg>]
//! cargo run -p storylight-pipeline --release --example hdr_spike -- --iso-check <raw> <raw>
//! ```
//!
//! Writes `<base stem>-SL-HDR.dng`, `report.json`, PNGs and a row in `runs.tsv`
//! into `out_dir`, which must be outside any collection (#207). Nothing here is
//! product code: no UI, no catalog, no task system.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rawler::dng::writer::DngWriter;
use rawler::dng::{CropMode, DngCompression, DngPhotometricConversion, DNG_VERSION_V1_4};
use rawler::rawimage::{BlackLevel, WhiteLevel};
use rawler::tags::{ExifTag, TiffCommonTag};
use rawler::{RawImage, RawImageData};
use rayon::prelude::*;
use serde_json::json;
use storylight_ingest::capture;
use storylight_library::brackets::{self, Role};
use storylight_library::rawcheck;
use storylight_pipeline::{color, crop_to_visible_frame, demosaic_half_with};

// ---------------------------------------------------------------- parameters

/// A pixel within this share of the range below white counts as clipped.
const CLIP_MARGIN: f32 = 0.02;
/// Read-noise multiples below which a pixel counts as crushed.
const CRUSH_SIGMAS: f32 = 4.0;
/// Ghost test: stops of disagreement with the Base after alignment.
const GHOST_TAU: f32 = 0.5;
/// Most the alignment may move a wing, in half-resolution pixels (64 at full).
const MAX_SHIFT_HALF: i32 = 32;
const PYRAMID_LEVELS: usize = 6;
/// Alignment scores closer than this (a fraction of the compared bits) tie.
const TIE_FRACTION: f64 = 2e-4;
/// What a pixel with no usable frame is flagged as.
const FLAG_NONE: u8 = 0;
const FLAG_CLIPPED_EVERYWHERE: u8 = 1;
const FLAG_CRUSHED_EVERYWHERE: u8 = 2;
const FLAG_BORDER: u8 = 3;
const FLAG_OTHER: u8 = 4;

// -------------------------------------------------------------------- inputs

struct Src {
    name: String,
    raw: RawImage,
    ev: f64,
    /// ev100 without the ISO term, for the ISO check only.
    ev_no_iso: f64,
    iso: Option<u32>,
    shutter: Option<String>,
    aperture: Option<f32>,
    role: Role,
    black: f32,
    white: f32,
}

impl Src {
    fn range(&self) -> f32 {
        (self.white - self.black).max(1.0)
    }
    fn data(&self) -> &[u16] {
        match &self.raw.data {
            RawImageData::Integer(d) => d,
            RawImageData::Float(_) => panic!("{}: a float raw is not a merge input", self.name),
        }
    }
}

fn load(path: &Path) -> Result<(Src, rawler::decoders::RawMetadata), String> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let facts = capture::read_exif(path).ok_or_else(|| format!("{name}: no header facts"))?;
    let ev = rawcheck::ev100(&facts).ok_or_else(|| format!("{name}: no exposure in the header"))?;
    let ev_no_iso = ev + (facts.iso.unwrap_or(100).max(1) as f64 / 100.0).log2();
    let raw = rawler::decode_file(path).map_err(|e| format!("{name}: {e}"))?;
    if raw.cpp != 1 {
        return Err(format!("{name}: cpp {} is not a Bayer mosaic", raw.cpp));
    }
    let source = rawler::rawsource::RawSource::new(path).map_err(|e| e.to_string())?;
    let decoder = rawler::get_decoder(&source).map_err(|e| e.to_string())?;
    let meta = decoder.raw_metadata(&source, &Default::default()).map_err(|e| e.to_string())?;
    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    let src = Src {
        name,
        raw,
        ev,
        ev_no_iso,
        iso: facts.iso,
        shutter: facts.shutter.clone(),
        aperture: facts.aperture,
        role: Role::Wing,
        black,
        white,
    };
    Ok((src, meta))
}

/// The read-noise floor in raw units: the standard deviation of the sensor's
/// optical-black areas when the file has them, else of the 1% darkest sampled
/// pixels. Taken on the uncropped plane.
fn read_noise(raw: &RawImage) -> (f32, &'static str) {
    let RawImageData::Integer(d) = &raw.data else { return (0.0, "float") };
    let w = raw.width;
    let mut vals: Vec<f32> = Vec::new();
    for r in &raw.blackareas {
        for y in (r.p.y..(r.p.y + r.d.h).min(raw.height)).step_by(3) {
            for x in (r.p.x..(r.p.x + r.d.w).min(w)).step_by(3) {
                vals.push(d[y * w + x] as f32);
            }
        }
    }
    let mut how = "optical black";
    if vals.len() < 2000 {
        how = "1% darkest pixels";
        vals = d.iter().step_by(37).map(|v| *v as f32).collect();
        vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
        vals.truncate((vals.len() / 100).max(2));
    }
    let n = vals.len() as f32;
    let mean = vals.iter().sum::<f32>() / n;
    ((vals.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n).sqrt(), how)
}

// ------------------------------------------------------------ small helpers

fn hat(x: f32) -> f32 {
    ((x - 0.02) / 0.10).clamp(0.0, 1.0) * ((0.92 - x) / 0.10).clamp(0.0, 1.0)
}

fn percentile(v: &mut [f32], p: f64) -> f32 {
    if v.is_empty() {
        return f32::NAN;
    }
    let k = (((v.len() - 1) as f64) * p).round() as usize;
    v.select_nth_unstable_by(k, |a, b| a.partial_cmp(b).unwrap());
    v[k]
}

fn median(v: &mut [f32]) -> f32 {
    percentile(v, 0.5)
}

fn stage<T>(times: &mut Vec<(String, f64)>, name: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let out = f();
    let secs = t.elapsed().as_secs_f64();
    eprintln!("  {name}: {secs:.2}s");
    times.push((name.to_string(), secs));
    out
}

// ------------------------------------------------------------ alignment (MTB)

/// Half-resolution luminance of one frame in the Base's exposure units (the 2x2
/// quad mean of its black-subtracted values times `k`), and whether every pixel
/// of the quad is usable (neither clipped nor crushed).
fn half_luma(s: &Src, k: f32, sigma_raw: f32) -> (Vec<f32>, Vec<u8>) {
    let (w, h) = (s.raw.width, s.raw.height);
    let (hw, hh) = (w / 2, h / 2);
    let d = s.data();
    let clip = s.white - CLIP_MARGIN * s.range();
    let crush = s.black + CRUSH_SIGMAS * sigma_raw;
    let range = s.range();
    let mut y = vec![0f32; hw * hh];
    let mut ok = vec![0u8; hw * hh];
    y.par_chunks_mut(hw).zip(ok.par_chunks_mut(hw)).enumerate().for_each(|(j, (yr, okr))| {
        for i in 0..hw {
            let mut sum = 0.0;
            let mut good = 1u8;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let v = d[(2 * j + dy) * w + 2 * i + dx] as f32;
                if v >= clip || v <= crush {
                    good = 0;
                }
                sum += (v - s.black).max(0.0);
            }
            yr[i] = sum * 0.25 * k / range;
            okr[i] = good;
        }
    });
    (y, ok)
}

struct Level {
    w: usize,
    h: usize,
    /// Per pixel: bit 0 = above the median, bit 1 = outside the exclusion band.
    bm: Vec<u8>,
}

fn pyramid(y: &[f32], w: usize, h: usize) -> Vec<Level> {
    let mut levels = Vec::new();
    let mut cur: Vec<f32> = y.to_vec();
    let (mut cw, mut ch) = (w, h);
    for _ in 0..PYRAMID_LEVELS {
        let mut sample: Vec<f32> = cur.iter().step_by((cur.len() / 400_000).max(1)).copied().collect();
        let lo = percentile(&mut sample, 0.01);
        let hi = percentile(&mut sample, 0.99);
        let med = median(&mut sample);
        let band = 4.0 / 255.0 * (hi - lo).max(1e-6);
        let bm: Vec<u8> = cur.par_iter().map(|v| (*v > med) as u8 | (((v - med).abs() > band) as u8) << 1).collect();
        levels.push(Level { w: cw, h: ch, bm });
        let (nw, nh) = (cw / 2, ch / 2);
        if nw < 8 || nh < 8 {
            break;
        }
        let mut next = vec![0f32; nw * nh];
        next.par_chunks_mut(nw).enumerate().for_each(|(j, row)| {
            for (i, o) in row.iter_mut().enumerate() {
                let p = |dx: usize, dy: usize| cur[(2 * j + dy) * cw + 2 * i + dx];
                *o = (p(0, 0) + p(1, 0) + p(0, 1) + p(1, 1)) * 0.25;
            }
        });
        cur = next;
        cw = nw;
        ch = nh;
    }
    levels
}

/// (disagreeing bits, bits compared) between the reference and a wing sampled at
/// `(x + dx, y + dy)`.
fn mtb_score(a: &Level, b: &Level, dx: i32, dy: i32) -> (u64, u64) {
    (0..a.h)
        .into_par_iter()
        .map(|y| {
            let ys = y as i32 + dy;
            if ys < 0 || ys >= b.h as i32 {
                return (0, 0);
            }
            let (mut diff, mut seen) = (0u64, 0u64);
            for x in 0..a.w {
                let xs = x as i32 + dx;
                if xs < 0 || xs >= b.w as i32 {
                    continue;
                }
                let (p, q) = (a.bm[y * a.w + x], b.bm[ys as usize * b.w + xs as usize]);
                if p & q & 2 != 0 {
                    seen += 1;
                    diff += ((p ^ q) & 1) as u64;
                }
            }
            (diff, seen)
        })
        .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

struct Aligned {
    /// Half-resolution shift: the wing sampled at `(x + dx, y + dy)` matches the base at `(x, y)`.
    shift: (i32, i32),
    capped: bool,
    xor_before: f64,
    xor_after: f64,
}

fn align(base: &[Level], wing: &[Level]) -> Aligned {
    let n = base.len().min(wing.len());
    let mut cur = (0i32, 0i32);
    for l in (0..n).rev() {
        let start = if l == n - 1 { (0, 0) } else { (cur.0 * 2, cur.1 * 2) };
        // On a smooth scene (a sky) the bitmaps agree at almost any shift, so the
        // scores tie: among candidates within a hair of the best, take the shortest
        // shift, and not whichever was tried first.
        let mut scored = Vec::new();
        for oy in -1..=1 {
            for ox in -1..=1 {
                let (dx, dy) = (start.0 + ox, start.1 + oy);
                let (diff, seen) = mtb_score(&base[l], &wing[l], dx, dy);
                scored.push((diff as f64 / seen.max(1) as f64, (dx, dy)));
            }
        }
        let min = scored.iter().map(|s| s.0).fold(f64::MAX, f64::min);
        cur = scored
            .iter()
            .filter(|s| s.0 <= min + TIE_FRACTION)
            .min_by_key(|s| s.1 .0.abs() + s.1 .1.abs())
            .unwrap()
            .1;
    }
    let capped = cur.0.abs() > MAX_SHIFT_HALF || cur.1.abs() > MAX_SHIFT_HALF;
    let cur = (cur.0.clamp(-MAX_SHIFT_HALF, MAX_SHIFT_HALF), cur.1.clamp(-MAX_SHIFT_HALF, MAX_SHIFT_HALF));
    let frac = |dx, dy| {
        let (d, s) = mtb_score(&base[0], &wing[0], dx, dy);
        d as f64 / s.max(1) as f64
    };
    Aligned { shift: cur, capped, xor_before: frac(0, 0), xor_after: frac(cur.0, cur.1) }
}

// ------------------------------------------------- per-frame radiometric fit

/// How a wing's exposure-normalised values relate to the Base's: `E_wing = gain *
/// E_base + offset`, fitted through the per-brightness medians of aligned,
/// mutually usable pixels. A gain off 1 is an exposure or ISO the header gets
/// wrong; an offset is a black level the header gets wrong (a long exposure's
/// dark current). Units are the Base's white.
struct Fit {
    gain: f32,
    offset: f32,
    bins: usize,
    rms: f32,
    /// Whether the fit is believable (see `radiometric_fit`); only a sane one is applied.
    sane: bool,
}

fn radiometric_fit(base: &Src, wing: &Src, scale: f32, shift: (i32, i32)) -> Fit {
    let (w, h) = (base.raw.width, base.raw.height);
    let (db, dw) = (base.data(), wing.data());
    let (rb, rw) = (base.range(), wing.range());
    const BINS: usize = 24;
    let (lo, hi) = (0.03f32, 0.85f32);
    let mut bins: Vec<Vec<(f32, f32)>> = vec![Vec::new(); BINS];
    for y in (0..h).step_by(5) {
        let ys = y as i32 + shift.1 * 2;
        if ys < 0 || ys >= h as i32 {
            continue;
        }
        for x in (0..w).step_by(5) {
            let xs = x as i32 + shift.0 * 2;
            if xs < 0 || xs >= w as i32 {
                continue;
            }
            let (vb, vw) = (db[y * w + x] as f32, dw[ys as usize * w + xs as usize] as f32);
            if vb >= base.white - CLIP_MARGIN * rb || vw >= wing.white - CLIP_MARGIN * rw {
                continue;
            }
            let (lb, lw) = ((vb - base.black) / rb, (vw - wing.black) / rw);
            if lb < lo || lb > hi || lw * scale < 0.0 {
                continue;
            }
            let k = (((lb / lo).ln() / (hi / lo).ln()) * BINS as f32) as usize;
            bins[k.min(BINS - 1)].push((lb, lw * scale));
        }
    }
    let pts: Vec<(f32, f32)> = bins
        .iter_mut()
        .filter(|b| b.len() >= 200)
        .map(|b| {
            let mut xs: Vec<f32> = b.iter().map(|p| p.0).collect();
            let mut ys: Vec<f32> = b.iter().map(|p| p.1).collect();
            (median(&mut xs), median(&mut ys))
        })
        .collect();
    let n = pts.len() as f32;
    if pts.len() < 3 {
        return Fit { gain: 1.0, offset: 0.0, bins: pts.len(), rms: f32::NAN, sane: false };
    }
    let (sx, sy) = (pts.iter().map(|p| p.0).sum::<f32>(), pts.iter().map(|p| p.1).sum::<f32>());
    let sxx = pts.iter().map(|p| p.0 * p.0).sum::<f32>();
    let sxy = pts.iter().map(|p| p.0 * p.1).sum::<f32>();
    let gain = (n * sxy - sx * sy) / (n * sxx - sx * sx);
    let offset = (sy - gain * sx) / n;
    let rms = (pts.iter().map(|p| (p.1 - gain * p.0 - offset).powi(2)).sum::<f32>() / n).sqrt();
    // A scene that moved between the frames (wind in the leaves) can make the
    // medians meaningless: keep the header's numbers when the fit is far from
    // them or does not describe the points.
    let sane = gain.is_finite() && (0.7..1.4).contains(&gain) && offset.abs() < 0.02 && rms < 0.005;
    Fit { gain, offset, bins: pts.len(), rms, sane }
}

// ------------------------------------------------------------------- ghosts

fn separable(data: &[f32], w: usize, h: usize, r: usize, mean: bool) -> Vec<f32> {
    let pass = |src: &[f32], horizontal: bool| -> Vec<f32> {
        let mut out = vec![0f32; w * h];
        out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let (mut acc, mut n) = (if mean { 0.0 } else { f32::MIN }, 0f32);
                for k in -(r as i32)..=(r as i32) {
                    let (xx, yy) = if horizontal { (x as i32 + k, y as i32) } else { (x as i32, y as i32 + k) };
                    if xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 {
                        continue;
                    }
                    let v = src[yy as usize * w + xx as usize];
                    if mean {
                        acc += v;
                    } else {
                        acc = acc.max(v);
                    }
                    n += 1.0;
                }
                *o = if mean { acc / n.max(1.0) } else { acc.max(0.0) };
            }
        });
        out
    };
    pass(&pass(data, true), false)
}

/// A soft mask (half resolution) where the aligned wing disagrees with the Base
/// by more than `GHOST_TAU` stops, and the share of compared pixels that did.
#[allow(clippy::too_many_arguments)]
fn ghost_mask(
    yb: &[f32], okb: &[u8], yw: &[f32], okw: &[u8], hw: usize, hh: usize, shift: (i32, i32), eps: f32,
) -> (Vec<f32>, f64) {
    let mut raw_mask = vec![0f32; hw * hh];
    let (mut compared, mut ghosts) = (0u64, 0u64);
    for y in 0..hh {
        let ys = y as i32 + shift.1;
        if ys < 0 || ys >= hh as i32 {
            continue;
        }
        for x in 0..hw {
            let xs = x as i32 + shift.0;
            if xs < 0 || xs >= hw as i32 {
                continue;
            }
            let (i, j) = (y * hw + x, ys as usize * hw + xs as usize);
            if okb[i] == 0 || okw[j] == 0 {
                continue;
            }
            compared += 1;
            let d = ((yw[j] + eps) / (yb[i] + eps)).log2();
            if d.abs() > GHOST_TAU {
                raw_mask[i] = 1.0;
                ghosts += 1;
            }
        }
    }
    let dilated = separable(&raw_mask, hw, hh, 2, false);
    (separable(&dilated, hw, hh, 2, true), ghosts as f64 / compared.max(1) as f64)
}

// -------------------------------------------------------------------- merge

struct Merged {
    e: Vec<f32>,
    /// Per pixel: which frame carried most weight (index into the frames), or 250 + flag.
    dominant: Vec<u8>,
    flags: [u64; 5],
}

#[allow(clippy::too_many_arguments)]
fn merge(
    frames: &[Src], base: usize, scales: &[f32], gains: &[f32], offsets: &[f32], sigma_raw: f32, shifts: &[(i32, i32)],
    ghosts: &[Vec<f32>],
) -> Merged {
    let (w, h) = (frames[base].raw.width, frames[base].raw.height);
    let hw = w / 2;
    let n = frames.len();
    let data: Vec<&[u16]> = frames.iter().map(|f| f.data()).collect();
    let mut e = vec![0f32; w * h];
    let mut dominant = vec![0u8; w * h];
    let flags = e
        .par_chunks_mut(w)
        .zip(dominant.par_chunks_mut(w))
        .enumerate()
        .map(|(y, (erow, drow))| {
            let mut flags = [0u64; 5];
            for x in 0..w {
                let (mut sw, mut swe) = (0f32, 0f32);
                let mut best = (0f32, 0usize);
                // For the fallbacks: per frame, (missing, clipped, crushed, E).
                let mut st = [(false, false, false, 0f32); 9];
                for i in 0..n.min(9) {
                    let f = &frames[i];
                    let (dx, dy) = if i == base { (0, 0) } else { (shifts[i].0 * 2, shifts[i].1 * 2) };
                    let (xs, ys) = (x as i32 + dx, y as i32 + dy);
                    if xs < 0 || ys < 0 || xs >= w as i32 || ys >= h as i32 {
                        st[i].0 = true;
                        continue;
                    }
                    let v = data[i][ys as usize * w + xs as usize] as f32;
                    let range = f.range();
                    let lin = (v - f.black) / range;
                    let clipped = v >= f.white - CLIP_MARGIN * range;
                    let crushed = v <= f.black + CRUSH_SIGMAS * sigma_raw;
                    let ei = (lin * scales[i] - offsets[i]) / gains[i];
                    st[i] = (false, clipped, crushed, ei);
                    if clipped || crushed {
                        continue;
                    }
                    let ghost = if i == base { 0.0 } else { ghosts[i][(y / 2) * hw + x / 2] };
                    // The floor keeps a usable pixel in the average even where the hat is
                    // zero (between its top ramp and the clip margin).
                    let wt = hat(lin).max(1e-3) / scales[i] * (1.0 - ghost);
                    sw += wt;
                    swe += wt * ei;
                    if wt > best.0 {
                        best = (wt, i);
                    }
                }
                let (val, flag, dom) = if sw > 0.0 {
                    (swe / sw, FLAG_NONE, best.1 as u8)
                } else {
                    let present: Vec<usize> = (0..n.min(9)).filter(|&i| !st[i].0).collect();
                    if present.is_empty() {
                        (st[base].3, FLAG_BORDER, 250 + FLAG_BORDER)
                    } else if present.iter().all(|&i| st[i].1) {
                        // Clipped everywhere: the darkest frame's value, scaled up.
                        let d = *present.iter().max_by(|a, b| scales[**a].partial_cmp(&scales[**b]).unwrap()).unwrap();
                        (st[d].3, FLAG_CLIPPED_EVERYWHERE, 250 + FLAG_CLIPPED_EVERYWHERE)
                    } else if present.iter().all(|&i| st[i].2) {
                        let b = *present.iter().min_by(|a, b| scales[**a].partial_cmp(&scales[**b]).unwrap()).unwrap();
                        (st[b].3, FLAG_CRUSHED_EVERYWHERE, 250 + FLAG_CRUSHED_EVERYWHERE)
                    } else {
                        (st[base].3, FLAG_OTHER, 250 + FLAG_OTHER)
                    }
                };
                erow[x] = val;
                drow[x] = dom;
                flags[flag as usize] += 1;
            }
            flags
        })
        .reduce(|| [0u64; 5], |mut a, b| {
            for k in 0..5 {
                a[k] += b[k];
            }
            a
        });
    Merged { e, dominant, flags }
}

// ------------------------------------------------------------------- output

/// Half-size sRGB 8-bit from a raw (integer or float) through the pipeline's CPU
/// path, with a simple `x^(1/2.2)` curve, `stops` of exposure applied first.
fn render(raw: &RawImage, stops: f32) -> image::RgbImage {
    let profile = color::camera_neutral(raw);
    let (rgb, w, h) = demosaic_half_with(raw, &profile).expect("demosaic");
    let k = 2f32.powf(stops);
    let mut img = image::RgbImage::new(w, h);
    for (i, px) in img.pixels_mut().enumerate() {
        for c in 0..3 {
            px.0[c] = ((rgb[i * 3 + c] * k).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
        }
    }
    img
}

/// The same picture with a plain global tone map: `stops` of exposure, then a
/// Reinhard shoulder. Shows what the merge buys over the Base once the shadows
/// are lifted, which the linear renders cannot (they match by construction).
fn render_tm(raw: &RawImage, stops: f32) -> image::RgbImage {
    let profile = color::camera_neutral(raw);
    let (rgb, w, h) = demosaic_half_with(raw, &profile).expect("demosaic");
    let k = 2f32.powf(stops);
    let mut img = image::RgbImage::new(w, h);
    for (i, px) in img.pixels_mut().enumerate() {
        for c in 0..3 {
            let x = (rgb[i * 3 + c] * k).max(0.0);
            let y = x * (1.0 + x / 16.0) / (1.0 + x);
            px.0[c] = (y.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
        }
    }
    img
}

fn weights_image(dominant: &[u8], w: usize, h: usize, base: usize, frames: &[Src]) -> image::RgbImage {
    let (hw, hh) = (w / 2, h / 2);
    let mut img = image::RgbImage::new(hw as u32, hh as u32);
    // Base green; a darker wing (higher EV) blue; a brighter wing red.
    let color_of = |d: u8| -> [u8; 3] {
        if d >= 250 {
            return match d - 250 {
                FLAG_CLIPPED_EVERYWHERE => [255, 255, 255],
                FLAG_CRUSHED_EVERYWHERE => [0, 0, 0],
                FLAG_BORDER => [255, 0, 255],
                _ => [255, 255, 0],
            };
        }
        let i = d as usize;
        if i == base {
            [40, 160, 40]
        } else if frames[i].ev > frames[base].ev {
            [50, 80, 230]
        } else {
            [230, 60, 50]
        }
    };
    for y in 0..hh {
        for x in 0..hw {
            img.put_pixel(x as u32, y as u32, image::Rgb(color_of(dominant[(2 * y) * w + 2 * x])));
        }
    }
    img
}

fn ghost_overlay(base_png: &image::RgbImage, mask: &[f32]) -> image::RgbImage {
    let mut out = base_png.clone();
    for (i, p) in out.pixels_mut().enumerate() {
        let m = mask[i].clamp(0.0, 1.0);
        p.0[0] = (p.0[0] as f32 * (1.0 - m) + 255.0 * m) as u8;
        p.0[1] = (p.0[1] as f32 * (1.0 - 0.6 * m)) as u8;
        p.0[2] = (p.0[2] as f32 * (1.0 - 0.6 * m)) as u8;
    }
    out
}

fn unique_dng_path(out_dir: &Path, base_name: &str) -> PathBuf {
    let stem = Path::new(base_name).file_stem().unwrap().to_string_lossy().into_owned();
    let mut p = out_dir.join(format!("{stem}-SL-HDR.dng"));
    let mut n = 2;
    while p.exists() {
        p = out_dir.join(format!("{stem}-SL-HDR-{n}.dng"));
        n += 1;
    }
    p
}

fn write_dng(path: &Path, merged_raw: &RawImage, meta: &rawler::decoders::RawMetadata, preview: &image::RgbImage, note: &str) -> Result<(), String> {
    let e = |e: rawler::dng::writer::DngError| e.to_string();
    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut dng = DngWriter::new(BufWriter::new(file), DNG_VERSION_V1_4).map_err(e)?;
    dng.load_base_tags(merged_raw).map_err(e)?;
    dng.load_metadata(meta).map_err(e)?;
    dng.root_ifd_mut().add_tag(TiffCommonTag::Software, "Storylight HDR spike");
    dng.root_ifd_mut().add_tag(ExifTag::ImageDescription, note);
    let prev = image::DynamicImage::ImageRgb8(preview.clone());
    {
        let mut sub = dng.subframe(0);
        // Uncompressed is mandatory: Lossless converts floats to u16 silently.
        sub.raw_image(merged_raw, CropMode::Best, DngCompression::Uncompressed, DngPhotometricConversion::Original, 1)
            .map_err(e)?;
        sub.finalize().map_err(e)?;
    }
    {
        // The preview goes in its own sub-IFD: written into the raw's it overwrites
        // the raw's width, sample format and samples-per-pixel (rawler then panics
        // reading its own file back).
        let mut p = dng.subframe(1);
        p.preview(&prev, 0.9).map_err(e)?;
        p.finalize().map_err(e)?;
    }
    dng.thumbnail(&prev).map_err(e)?;
    dng.close().map_err(e)?;
    Ok(())
}

// --------------------------------------------------------------- the ISO check

/// Two frames of one scene at (probably) different ISO: the median stops by which
/// the second, exposure-normalised, differs from the first, with the ISO term in
/// the normalisation and without it. The right one is near zero.
fn iso_check(a: &Path, b: &Path) -> Result<(), String> {
    let (fa, _) = load(a)?;
    let (fb, _) = load(b)?;
    if (fa.raw.width, fa.raw.height) != (fb.raw.width, fb.raw.height) {
        return Err("the two frames differ in size".into());
    }
    println!("A {}: iso {:?} shutter {:?} f/{:?} ev100 {:.3} (no ISO term {:.3})", fa.name, fa.iso, fa.shutter, fa.aperture, fa.ev, fa.ev_no_iso);
    println!("B {}: iso {:?} shutter {:?} f/{:?} ev100 {:.3} (no ISO term {:.3})", fb.name, fb.iso, fb.shutter, fb.aperture, fb.ev, fb.ev_no_iso);
    let (da, db) = (fa.data(), fb.data());
    let (ra, rb) = (fa.range(), fb.range());
    let mut with_iso = Vec::new();
    let mut without = Vec::new();
    for i in (0..da.len()).step_by(7) {
        let (la, lb) = ((da[i] as f32 - fa.black) / ra, (db[i] as f32 - fb.black) / rb);
        // Each frame within its own usable range (the two are stops apart).
        if !(0.03..0.85).contains(&la) || !(0.03..0.9).contains(&lb) {
            continue;
        }
        let lr = (lb / la).log2();
        with_iso.push(lr + (fb.ev - fa.ev) as f32);
        without.push(lr + (fb.ev_no_iso - fa.ev_no_iso) as f32);
    }
    let (m1, m2) = (median(&mut with_iso), median(&mut without));
    println!("{} mid-grey pixels compared", with_iso.len());
    println!("median stops apart, ISO in the normalisation:  {m1:+.3}  ({})", if m1.abs() <= 0.1 { "PASS" } else { "FAIL" });
    println!("median stops apart, ISO left out:              {m2:+.3}  ({})", if m2.abs() <= 0.1 { "PASS" } else { "FAIL" });
    Ok(())
}

// ----------------------------------------------------------------------- main

fn main() {
    if let Err(e) = run() {
        eprintln!("hdr_spike: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--iso-check") {
        if args.len() != 3 {
            return Err("usage: hdr_spike --iso-check <raw> <raw>".into());
        }
        return iso_check(Path::new(&args[1]), Path::new(&args[2]));
    }
    let mut jpg: Option<PathBuf> = None;
    let mut calibrate = false;
    let mut rest: Vec<&String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--jpg" {
            jpg = it.next().map(PathBuf::from);
        } else if a == "--calibrate" {
            calibrate = true;
        } else {
            rest.push(a);
        }
    }
    let first_is_raw = rest.first().is_some_and(|a| storylight_ingest::is_raw_path(Path::new(a)));
    let out_dir = if first_is_raw || rest.is_empty() {
        std::env::temp_dir().join("storylight-hdr-spike")
    } else {
        PathBuf::from(rest.remove(0))
    };
    let inputs: Vec<PathBuf> = rest.iter().map(|a| PathBuf::from(a.as_str())).collect();
    if inputs.len() < 2 {
        return Err("usage: hdr_spike <out_dir> <raw> <raw> [raw...] [--jpg <jpg>]".into());
    }
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let mut times: Vec<(String, f64)> = Vec::new();

    // --- decode ---------------------------------------------------------
    let mut loaded: Vec<(Src, rawler::decoders::RawMetadata)> = stage(&mut times, "decode (all frames)", || {
        inputs.iter().map(|p| load(p)).collect::<Result<Vec<_>, _>>()
    })?;

    // --- roles come from bracket detection --------------------------------
    let shots: Vec<brackets::Shot> = inputs
        .iter()
        .zip(&loaded)
        .map(|(p, (s, _))| {
            let at = capture::read_exif(p).and_then(|f| f.captured_at).unwrap_or(0);
            brackets::shot_of(&s.name, at, true, Some(s.ev), false)
        })
        .collect();
    let tags = brackets::detect(&shots, brackets::WINDOW_SECS, brackets::MIN_SPAN_EV);
    let mut ids = std::collections::BTreeSet::new();
    for (s, _) in loaded.iter_mut() {
        let t = tags.get(&s.name).ok_or_else(|| format!("{}: not in a bracket with the others", s.name))?;
        if !t.mergeable() {
            return Err(format!("{}: role {:?} is not a merge input", s.name, t.role));
        }
        s.role = t.role;
        ids.insert(t.id.clone());
    }
    if ids.len() != 1 {
        return Err(format!("the files are {} brackets, not one", ids.len()));
    }
    let base = loaded.iter().position(|(s, _)| s.role == Role::Base).ok_or("no Base in the set")?;

    // --- noise, then crop every frame to the picture --------------------------
    let (sigma_raw, sigma_how) = read_noise(&loaded[base].0.raw);
    let metas: Vec<rawler::decoders::RawMetadata> = loaded.iter().map(|(_, m)| m.clone()).collect();
    let mut frames: Vec<Src> = loaded.into_iter().map(|(s, _)| s).collect();
    for f in frames.iter_mut() {
        crop_to_visible_frame(&mut f.raw);
    }
    let (w, h) = (frames[base].raw.width, frames[base].raw.height);
    if frames.iter().any(|f| (f.raw.width, f.raw.height) != (w, h)) {
        return Err("the frames differ in size".into());
    }
    let (hw, hh) = (w / 2, h / 2);
    let ev_base = frames[base].ev;
    // E_i = lin_i * 2^(ev_i - ev_base): a darker frame (higher EV) is scaled up.
    let scales: Vec<f32> = frames.iter().map(|f| 2f64.powf(f.ev - ev_base) as f32).collect();
    let sigma_lin = sigma_raw / frames[base].range();
    eprintln!("sensor {w}x{h}; sigma_read {sigma_raw:.2} raw units ({sigma_how}); scales {scales:?}");

    // --- alignment -------------------------------------------------------------
    let (luma, ok): (Vec<_>, Vec<_>) = stage(&mut times, "half-res luminance", || {
        frames.iter().enumerate().map(|(i, f)| half_luma(f, scales[i], sigma_raw)).unzip()
    });
    let pyr: Vec<Vec<Level>> = stage(&mut times, "MTB pyramids", || luma.iter().map(|y| pyramid(y, hw, hh)).collect());
    let aligned: Vec<Option<Aligned>> = stage(&mut times, "align", || {
        (0..frames.len()).map(|i| (i != base).then(|| align(&pyr[base], &pyr[i]))).collect()
    });
    drop(pyr);
    let shifts: Vec<(i32, i32)> = aligned.iter().map(|a| a.as_ref().map_or((0, 0), |a| a.shift)).collect();

    // --- exposure normalisation check, after alignment -----------------------------
    let mut deltas: Vec<Option<(f32, usize)>> = vec![None; frames.len()];
    for i in 0..frames.len() {
        if i == base {
            continue;
        }
        let (db, di) = (frames[base].data(), frames[i].data());
        let (rb, ri) = (frames[base].range(), frames[i].range());
        let mut v = Vec::new();
        for y in (0..h).step_by(7) {
            let ys = y as i32 + shifts[i].1 * 2;
            if ys < 0 || ys >= h as i32 {
                continue;
            }
            for x in (0..w).step_by(7) {
                let xs = x as i32 + shifts[i].0 * 2;
                if xs < 0 || xs >= w as i32 {
                    continue;
                }
                let lb = (db[y * w + x] as f32 - frames[base].black) / rb;
                let li = (di[ys as usize * w + xs as usize] as f32 - frames[i].black) / ri;
                // Each frame within its own usable range, not the normalised one: for a
                // wing three stops brighter than the Base the second test would leave
                // only the Base's darkest tenth.
                if (0.03..0.85).contains(&lb) && (0.03..0.9).contains(&li) {
                    v.push((li * scales[i] / lb).log2());
                }
            }
        }
        let n = v.len();
        deltas[i] = Some((median(&mut v), n));
    }

    // --- radiometric fit: what the header gets wrong about each wing -----------------------
    let fits: Vec<Option<Fit>> = stage(&mut times, "radiometric fit", || {
        (0..frames.len()).map(|i| (i != base).then(|| radiometric_fit(&frames[base], &frames[i], scales[i], shifts[i]))).collect()
    });
    let gains: Vec<f32> = fits.iter().map(|f| f.as_ref().filter(|f| calibrate && f.sane).map_or(1.0, |f| f.gain)).collect();
    // The fitted offset is reported but not applied: it comes from the mid-tones, and
    // extrapolated to the deep shadows (where the merge matters) it crushes them.
    let offsets: Vec<f32> = vec![0.0; frames.len()];

    // --- ghosts ---------------------------------------------------------------------
    let eps = CRUSH_SIGMAS * sigma_lin;
    let ghost_out: Vec<Option<(Vec<f32>, f64)>> = stage(&mut times, "ghost masks", || {
        (0..frames.len())
            .map(|i| (i != base).then(|| ghost_mask(&luma[base], &ok[base], &luma[i], &ok[i], hw, hh, shifts[i], eps)))
            .collect()
    });
    let ghost_area: Vec<f64> = ghost_out.iter().map(|g| g.as_ref().map_or(0.0, |g| g.1)).collect();
    let ghosts: Vec<Vec<f32>> = ghost_out.into_iter().map(|g| g.map_or_else(Vec::new, |g| g.0)).collect();
    drop((luma, ok));

    // --- merge --------------------------------------------------------------------------
    let merged = stage(&mut times, "weights + merge", || merge(&frames, base, &scales, &gains, &offsets, sigma_raw, &shifts, &ghosts));

    // --- numbers: headroom, shadow gain -------------------------------------------------------
    let (headroom, headroom_n) = {
        let bd = frames[base].data();
        let clip = frames[base].white - CLIP_MARGIN * frames[base].range();
        let mut v: Vec<f32> = (0..w * h)
            .step_by(5)
            .filter(|&i| bd[i] as f32 >= clip && merged.dominant[i] < 250)
            .map(|i| merged.e[i])
            .collect();
        let n = v.len();
        (if n == 0 { f32::NAN } else { median(&mut v).max(1e-6).log2() }, n)
    };
    let shadow_gain = {
        // The 1st-percentile darkest 32x32 block of the Base is the "dark flat patch".
        let bd = frames[base].data();
        let (black, range) = (frames[base].black, frames[base].range());
        let mut blocks: Vec<(f32, usize, usize)> = Vec::new();
        for by in (0..h - 32).step_by(64) {
            for bx in (0..w - 32).step_by(64) {
                let mut s = 0.0;
                for y in (by..by + 32).step_by(4) {
                    for x in (bx..bx + 32).step_by(4) {
                        s += (bd[y * w + x] as f32 - black) / range;
                    }
                }
                blocks.push((s, bx, by));
            }
        }
        blocks.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let (_, bx, by) = blocks[blocks.len() / 100];
        let sd = |f: &dyn Fn(usize) -> f32| {
            let mut v = Vec::new();
            for y in by..by + 32 {
                for x in bx..bx + 32 {
                    v.push(f(y * w + x));
                }
            }
            let m = v.iter().sum::<f32>() / v.len() as f32;
            (v.iter().map(|x| (x - m) * (x - m)).sum::<f32>() / v.len() as f32).sqrt()
        };
        let sb = sd(&|i| (bd[i] as f32 - black) / range);
        let sm = sd(&|i| merged.e[i]);
        (sb, sm, (sb / sm.max(1e-9)).log2(), bx, by)
    };
    let total = (w * h) as f64;
    let flagged: Vec<f64> = merged.flags.iter().map(|n| *n as f64 / total * 100.0).collect();

    // --- renders -------------------------------------------------------------------------------
    let mut merged_raw = frames[base].raw.clone();
    let base_png = stage(&mut times, "render base", || render(&frames[base].raw, 0.0));
    base_png.save(out_dir.join("base.png")).map_err(|e| e.to_string())?;
    render(&frames[base].raw, -2.0).save(out_dir.join("base-2ev.png")).map_err(|e| e.to_string())?;
    let max_e = {
        let mut s: Vec<f32> = merged.e.iter().step_by(101).copied().collect();
        percentile(&mut s, 0.9999)
    };
    merged_raw.data = RawImageData::Float(merged.e);
    merged_raw.bps = 32;
    merged_raw.blacklevel = BlackLevel::new(&[0u32], 1, 1, 1);
    merged_raw.whitelevel = WhiteLevel::new(vec![1]);
    merged_raw.active_area = None;
    merged_raw.crop_area = None;
    let merge_png = stage(&mut times, "render merge", || render(&merged_raw, 0.0));
    merge_png.save(out_dir.join("merge.png")).map_err(|e| e.to_string())?;
    render(&merged_raw, -2.0).save(out_dir.join("merge-2ev.png")).map_err(|e| e.to_string())?;
    for stops in [2.0f32, 3.0] {
        render_tm(&frames[base].raw, stops).save(out_dir.join(format!("base-tm+{stops}.png"))).map_err(|e| e.to_string())?;
        render_tm(&merged_raw, stops).save(out_dir.join(format!("merge-tm+{stops}.png"))).map_err(|e| e.to_string())?;
    }
    weights_image(&merged.dominant, w, h, base, &frames).save(out_dir.join("weights.png")).map_err(|e| e.to_string())?;
    for i in 0..frames.len() {
        if i != base {
            ghost_overlay(&base_png, &ghosts[i]).save(out_dir.join(format!("ghost-{}.png", frames[i].name))).map_err(|e| e.to_string())?;
        }
    }
    let jpg_path = jpg.or_else(|| {
        // The camera's own JPG: the first .jpg after the last raw in the folder's name order.
        let dir = inputs[0].parent()?;
        let last = inputs.iter().filter_map(|p| p.file_stem()).max()?.to_owned();
        let mut names: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        names.sort();
        names.into_iter().find(|p| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg")) && p.file_stem().is_some_and(|s| s > last.as_os_str())
        })
    });
    if let Some(j) = &jpg_path {
        if let Ok(img) = image::open(j) {
            img.resize_exact(hw as u32, hh as u32, image::imageops::FilterType::Triangle)
                .to_rgb8()
                .save(out_dir.join("camera-jpg-half.png"))
                .map_err(|e| e.to_string())?;
        }
    }

    // --- the DNG, and reading it back -------------------------------------------------------------
    let dng_path = unique_dng_path(&out_dir, &frames[base].name);
    let note = format!(
        "Storylight HDR spike. Sources: {}. tau {GHOST_TAU} stops, clip margin {CLIP_MARGIN}, crush {CRUSH_SIGMAS} sigma, hat 0.02..0.92 ramps 0.10.",
        frames.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")
    );
    stage(&mut times, "write DNG", || write_dng(&dng_path, &merged_raw, &metas[base], &merge_png, &note))?;
    let size = std::fs::metadata(&dng_path).map(|m| m.len()).unwrap_or(0);
    let readback = stage(&mut times, "read back (rawler)", || rawler::decode_file(&dng_path));
    let readback_report = match &readback {
        Ok(r) => {
            let (is_float, max) = match &r.data {
                RawImageData::Float(d) => (true, d.iter().copied().fold(f32::MIN, f32::max)),
                RawImageData::Integer(d) => (false, *d.iter().max().unwrap_or(&0) as f32),
            };
            if let Ok(()) = render(r, 0.0).save(out_dir.join("readback.png")) {}
            json!({ "ok": true, "float": is_float, "width": r.width, "height": r.height, "cpp": r.cpp,
                    "max": max, "white": r.whitelevel.0, "black": r.blacklevel.levels.iter().map(|b| b.as_f32()).collect::<Vec<_>>(),
                    "same_size_as_base": (r.width, r.height) == (w, h) })
        }
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    };

    // --- report ----------------------------------------------------------------------------------------
    let frame_rows: Vec<_> = frames
        .iter()
        .enumerate()
        .map(|(i, f)| {
            json!({ "file": f.name, "role": format!("{:?}", f.role), "iso": f.iso, "shutter": f.shutter, "aperture": f.aperture,
                    "ev100": f.ev, "scale": scales[i], "black": f.black, "white": f.white,
                    "shift_half_px": shifts[i], "shift_full_px": [shifts[i].0 * 2, shifts[i].1 * 2],
                    "capped": aligned[i].as_ref().map(|a| a.capped), "xor_before": aligned[i].as_ref().map(|a| a.xor_before),
                    "xor_after": aligned[i].as_ref().map(|a| a.xor_after),
                    "normalisation_delta_stops": deltas[i].map(|d| d.0), "normalisation_pixels": deltas[i].map(|d| d.1),
                    "normalisation_pass": deltas[i].map(|d| d.0.abs() <= 0.1), "ghost_area_pct": ghost_area[i] * 100.0,
                    "fit_gain_stops": fits[i].as_ref().map(|f| f.gain.max(1e-6).log2()), "fit_offset_base_white": fits[i].as_ref().map(|f| f.offset),
                    "fit_offset_base_raw_counts": fits[i].as_ref().map(|f| f.offset * frames[base].range()),
                    "fit_bins": fits[i].as_ref().map(|f| f.bins), "fit_sane": fits[i].as_ref().map(|f| f.sane), "fit_rms": fits[i].as_ref().map(|f| f.rms) })
        })
        .collect();
    let report = json!({
        "set": frames.iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
        "calibrated": calibrate,
        "camera_jpg": jpg_path.as_ref().map(|p| p.display().to_string()),
        "size": [w, h], "sigma_read_raw": sigma_raw, "sigma_read_how": sigma_how,
        "sigma_read_stops_below_white": (sigma_lin.max(1e-9)).log2(),
        "frames": frame_rows,
        "flagged_pct": { "clipped_everywhere": flagged[1], "crushed_everywhere": flagged[2], "border": flagged[3], "other": flagged[4] },
        "headroom_stops_median_where_base_clipped": headroom, "headroom_pixels_sampled": headroom_n,
        "e_p99_99": max_e, "e_p99_99_stops": max_e.max(1e-6).log2(),
        "shadow_gain": { "sigma_base": shadow_gain.0, "sigma_merged": shadow_gain.1, "stops": shadow_gain.2, "block": [shadow_gain.3, shadow_gain.4] },
        "dng": { "path": dng_path.display().to_string(), "bytes": size }, "readback": readback_report,
        "stage_seconds": times.iter().map(|(n, s)| json!({ "stage": n, "seconds": s })).collect::<Vec<_>>(),
    });
    std::fs::write(out_dir.join("report.json"), serde_json::to_string_pretty(&report).unwrap()).map_err(|e| e.to_string())?;
    {
        use std::io::Write;
        let mut tsv = std::fs::OpenOptions::new().create(true).append(true).open(out_dir.join("runs.tsv")).map_err(|e| e.to_string())?;
        let total_secs: f64 = times.iter().map(|t| t.1).sum();
        writeln!(
            tsv,
            "{}\t{}\tshifts {:?}\tghost% {:?}\tflagged% {:?}\theadroom {:.2}\tshadow {:.2}\t{:.1}s\t{} MB",
            frames[base].name, size / 1_000_000, shifts, ghost_area.iter().map(|g| (g * 1000.0).round() / 10.0).collect::<Vec<_>>(),
            flagged, headroom, shadow_gain.2, total_secs, size / 1_000_000
        )
        .ok();
    }
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A smooth textured image with structure at every scale of the pyramid.
    fn texture(x: i32, y: i32) -> f32 {
        let (x, y) = (x as f32, y as f32);
        0.5 + 0.15 * (x * 0.07 + 1.0).sin() * (y * 0.05).cos()
            + 0.10 * ((x + y) * 0.11).sin()
            + 0.10 * (x * 0.23 - y * 0.17).cos()
            + 0.05 * (x * 0.9).sin() * (y * 0.7).cos()
    }

    fn image(w: usize, h: usize, f: impl Fn(i32, i32) -> f32) -> Vec<f32> {
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x as i32, y as i32)).collect()
    }

    #[test]
    fn alignment_finds_a_known_shift() {
        let (w, h) = (256, 256);
        let base = image(w, h, texture);
        // The wing, sampled at (x + dx, y + dy), shows what the base shows at (x, y).
        let (dx, dy) = (5, -3);
        let wing = image(w, h, |x, y| texture(x - dx, y - dy) * 0.9);
        let a = align(&pyramid(&base, w, h), &pyramid(&wing, w, h));
        assert_eq!(a.shift, (dx, dy), "xor before {} after {}", a.xor_before, a.xor_after);
        assert!(!a.capped);
        assert!(a.xor_after < a.xor_before, "{} !< {}", a.xor_after, a.xor_before);
    }

    /// A sky: the bitmaps agree at any shift along it, so every candidate ties. The
    /// answer must be "no shift", not whichever candidate was tried first (the
    /// first real run moved both wings to the cap).
    #[test]
    fn a_featureless_gradient_aligns_to_zero() {
        let (w, h) = (256, 256);
        let sky = image(w, h, |_, y| 0.2 + 0.6 * y as f32 / 256.0);
        let a = align(&pyramid(&sky, w, h), &pyramid(&sky, w, h));
        assert_eq!(a.shift, (0, 0));
        assert!(!a.capped);
    }

    #[test]
    fn the_hat_weight_is_zero_at_the_ends_and_one_in_the_middle() {
        assert_eq!(hat(0.0), 0.0);
        assert_eq!(hat(0.02), 0.0);
        assert_eq!(hat(0.5), 1.0);
        assert_eq!(hat(0.92), 0.0);
        assert_eq!(hat(1.0), 0.0);
        assert!(hat(0.07) > 0.0 && hat(0.07) < 1.0);
    }

    #[test]
    fn a_ghost_is_flagged_where_the_wing_disagrees_and_not_where_it_agrees() {
        let (w, h) = (32, 32);
        let base = vec![0.5f32; w * h];
        let mut wing = base.clone();
        for y in 10..14 {
            for x in 10..14 {
                wing[y * w + x] = 1.5; // 1.6 stops brighter: something moved here
            }
        }
        let ok = vec![1u8; w * h];
        let (mask, area) = ghost_mask(&base, &ok, &wing, &ok, w, h, (0, 0), 0.001);
        assert!(mask[12 * w + 12] > 0.9, "the changed pixels are masked");
        assert!(mask[2 * w + 2] < 0.01, "the unchanged ones are not");
        assert!((area - 16.0 / 1024.0).abs() < 1e-6, "{area}");
        // Where the Base is not usable there is no test, so no ghost.
        let mut bad = ok.clone();
        bad[12 * w + 12] = 0;
        let (mask, _) = ghost_mask(&base, &bad, &wing, &ok, w, h, (0, 0), 0.001);
        assert!(mask[12 * w + 12] > 0.0, "a dilated neighbour still reaches it");
    }
}
