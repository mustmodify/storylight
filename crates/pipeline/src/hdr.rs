//! The HDR merge engine (WP3's spike, WP4's engine; docs/design/hdr-merge-plan.md,
//! hdr-merge-spike.md). Raw frames of one bracket in, one merged float plane on the
//! Base's Bayer mosaic out, and a float DNG writer. No catalog, no UI, no task
//! system: the callers build the [`Src`]s (the `hdr_spike` example now, the merge
//! task of WP4b later) and read the [`Run`]. The `hdr_vs_lr` harness measures the
//! DNG it writes, so a change here is measured by the same functions the app calls.
//!
//! The merge is on the Bayer plane (no demosaic): exposure-normalise each frame in
//! linear sensor space, align the wings to the Base on a half-resolution luminance
//! (median-threshold bitmaps), fit each wing's gain, mask the pixels where a wing
//! disagrees with the Base (ghosts), then weight per pixel by well-exposedness and
//! exposure time.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rawler::dng::writer::DngWriter;
use rawler::dng::{CropMode, DngCompression, DngPhotometricConversion, DNG_VERSION_V1_4};
use rawler::rawimage::{BlackLevel, WhiteLevel};
use rawler::formats::tiff::SRational;
use rawler::tags::{DngTag, ExifTag, TiffCommonTag};
use rawler::{RawImage, RawImageData};
use rayon::prelude::*;

use crate::{crop_to_visible_frame, CancelFlag};

/// Which engine source a build was made from: FNV-1a 64 of this file's bytes at
/// compile time. The spike writes it into its report and the harness prints it, and
/// `hdrstep.sh` compares it with the file on disk, so numbers from a stale binary
/// (a build that did not take the latest edit) show up as a different id instead of
/// passing for a measurement of the change (#588).
pub const ENGINE_ID: u64 = fnv1a(include_str!("hdr.rs").as_bytes());

const fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(0x100000001b3);
        i += 1;
    }
    h
}

// ---------------------------------------------------------------- parameters

/// A pixel within this share of the range below white counts as clipped.
pub const CLIP_MARGIN: f32 = 0.02;
/// Read-noise multiples below which a pixel counts as crushed.
pub const CRUSH_SIGMAS: f32 = 4.0;
/// Ghost test: stops of disagreement with the Base after alignment.
pub const GHOST_TAU: f32 = 0.5;
/// Most the alignment may move a wing, in half-resolution pixels (128 at full; 126 was
/// measured on a hand-held set, hdr-merge-spike.md section 10; the pyramid reaches 63).
pub const MAX_SHIFT_HALF: i32 = 64;
pub const PYRAMID_LEVELS: usize = 6;
/// Alignment scores closer than this (a fraction of the compared bits) tie.
pub const TIE_FRACTION: f64 = 2e-4;
/// What a pixel with no usable frame is flagged as.
pub const FLAG_NONE: u8 = 0;
pub const FLAG_CLIPPED_EVERYWHERE: u8 = 1;
pub const FLAG_CRUSHED_EVERYWHERE: u8 = 2;
pub const FLAG_BORDER: u8 = 3;
pub const FLAG_OTHER: u8 = 4;


// -------------------------------------------------------------------- inputs

/// One frame of the bracket, decoded: the sensor plane and what the merge needs
/// to know about it.
pub struct Src {
    pub name: String,
    pub raw: RawImage,
    /// ev100 of the frame's exposure (shutter, aperture and ISO), from its header.
    pub ev: f64,
    pub black: f32,
    pub white: f32,
}

impl Src {
    pub fn range(&self) -> f32 {
        (self.white - self.black).max(1.0)
    }
    pub fn data(&self) -> &[u16] {
        match &self.raw.data {
            RawImageData::Integer(d) => d,
            RawImageData::Float(_) => panic!("{}: a float raw is not a merge input", self.name),
        }
    }
}


/// The read-noise floor in raw units: the standard deviation of the sensor's
/// optical-black areas when the file has them, else of the 1% darkest sampled
/// pixels. Taken on the uncropped plane.
pub fn read_noise(raw: &RawImage) -> (f32, &'static str) {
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

pub fn hat(x: f32) -> f32 {
    ((x - 0.02) / 0.10).clamp(0.0, 1.0) * ((0.92 - x) / 0.10).clamp(0.0, 1.0)
}

pub fn percentile(v: &mut [f32], p: f64) -> f32 {
    if v.is_empty() {
        return f32::NAN;
    }
    let k = (((v.len() - 1) as f64) * p).round() as usize;
    v.select_nth_unstable_by(k, |a, b| a.partial_cmp(b).unwrap());
    v[k]
}

pub fn median(v: &mut [f32]) -> f32 {
    percentile(v, 0.5)
}

/// Time one step, tell `on_stage` (so a caller can print progress), keep it in `times`.
fn stage<T>(times: &mut Vec<(String, f64)>, on_stage: &mut dyn FnMut(&str, f64), name: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let out = f();
    let secs = t.elapsed().as_secs_f64();
    on_stage(name, secs);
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

pub struct Aligned {
    /// Half-resolution shift: the wing sampled at `(x + dx, y + dy)` matches the base at `(x, y)`.
    pub shift: (i32, i32),
    pub capped: bool,
    pub xor_before: f64,
    pub xor_after: f64,
}

fn align(base: &[Level], wing: &[Level]) -> Aligned {
    align_within(base, wing, MAX_SHIFT_HALF)
}

/// Where the Base and a wing, as luminance planes of one size, line up: the
/// whole-frame shift (the wing sampled at `(x + dx, y + dy)` matches the Base at
/// `(x, y)`) and how well (`xor_after`, the share of compared bitmap pixels that
/// still disagree there, against `xor_before` at no shift). The same alignment the
/// merge runs on its half-resolution luminance (median-threshold bitmaps in a
/// coarse-to-fine pyramid, each level searching one pixel around the last), for
/// other callers that register two frames (the Winnow zoom). Planes are row-major
/// `w` by `h`, in any one unit (a median threshold sees no scale), the two in the
/// same one. A shift beyond `max_shift` pixels is clamped and `capped` is set. The
/// search reaches about `2^levels - 1` pixels (63 at the 256 px this was asked at);
/// a shift near that is not found reliably, which `capped` and `xor_after` show.
pub fn align_luma(base: &[f32], wing: &[f32], w: usize, h: usize, max_shift: i32) -> Aligned {
    assert!(base.len() == w * h && wing.len() == w * h, "planes of {w}x{h}: {} and {}", base.len(), wing.len());
    align_within(&pyramid(base, w, h), &pyramid(wing, w, h), max_shift)
}

fn align_within(base: &[Level], wing: &[Level], max_shift: i32) -> Aligned {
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
    let capped = cur.0.abs() > max_shift || cur.1.abs() > max_shift;
    let cur = (cur.0.clamp(-max_shift, max_shift), cur.1.clamp(-max_shift, max_shift));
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
pub struct Fit {
    pub gain: f32,
    pub offset: f32,
    pub bins: usize,
    pub rms: f32,
    /// Whether the fit is believable (see `radiometric_fit`); only a sane one is applied.
    pub sane: bool,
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
///
/// Edge tolerant (E1, #588): a pixel is motion only if the wing disagrees with it
/// at every position within one pixel, so a bright edge the two frames render a
/// pixel apart (sub-pixel misregistration, lens, rolling light) is not outlined as
/// a ghost; and the mask is opened (eroded, then dilated, one pixel each), so what
/// is left of an outline two or three pixels wide goes. Real motion is whole
/// areas, and survives both.
#[allow(clippy::too_many_arguments)]
fn ghost_mask(
    yb: &[f32], okb: &[u8], yw: &[f32], okw: &[u8], hw: usize, hh: usize, shift: (i32, i32), eps: f32, cancel: &CancelFlag,
) -> (Vec<f32>, f64) {
    let mut disagrees = vec![0f32; hw * hh];
    let (mut compared, mut ghosts) = (0u64, 0u64);
    for y in 0..hh {
        if y % 64 == 0 && cancel.is_set() {
            break; // the caller sees the flag after the step and drops this
        }
        let ys = y as i32 + shift.1;
        if ys < 0 || ys >= hh as i32 {
            continue;
        }
        for x in 0..hw {
            let xs = x as i32 + shift.0;
            if xs < 0 || xs >= hw as i32 {
                continue;
            }
            let i = y * hw + x;
            if okb[i] == 0 || okw[ys as usize * hw + xs as usize] == 0 {
                continue;
            }
            compared += 1;
            // The smallest disagreement over the wing's 3x3 neighbourhood of the
            // matching position (the neighbours that are usable).
            let mut least = f32::MAX;
            for dy in -1..=1i32 {
                for dx in -1..=1i32 {
                    let (xn, yn) = (xs + dx, ys + dy);
                    if xn < 0 || yn < 0 || xn >= hw as i32 || yn >= hh as i32 {
                        continue;
                    }
                    let j = yn as usize * hw + xn as usize;
                    if okw[j] == 0 {
                        continue;
                    }
                    least = least.min(((yw[j] + eps) / (yb[i] + eps)).log2().abs());
                }
            }
            if least > GHOST_TAU {
                disagrees[i] = 1.0;
            }
        }
    }
    // Open: erode one pixel (a pixel stays only if its whole neighbourhood is
    // motion), then dilate one pixel back.
    let inverse: Vec<f32> = disagrees.iter().map(|m| 1.0 - m).collect();
    let eroded: Vec<f32> = separable(&inverse, hw, hh, 1, false).iter().map(|m| 1.0 - m).collect();
    let opened = separable(&eroded, hw, hh, 1, false);
    // The neighbourhood test took a pixel off the edge of every area that moved;
    // one pixel of dilation gives it back, and that is the area that is moving.
    let restored = separable(&opened, hw, hh, 1, false);
    ghosts += restored.iter().filter(|m| **m > 0.5).count() as u64;
    let dilated = separable(&restored, hw, hh, 2, false);
    (separable(&dilated, hw, hh, 2, true), ghosts as f64 / compared.max(1) as f64)
}

// -------------------------------------------------------------------- merge

pub struct Merged {
    pub e: Vec<f32>,
    /// Per pixel: which frame carried most weight (index into the frames), or 250 + flag.
    pub dominant: Vec<u8>,
    pub flags: [u64; 5],
}

/// E2 (#588): how much a pixel counts given the brightest photosite within one
/// pixel of it, `max_lin` in the frame's own units (black 0, white 1). A pixel next
/// to a clipped photosite reads low in the clipped channel once demosaiced (a
/// magenta or green tinge round a bright window or a cloud rim), so its weight
/// falls to nothing as that neighbour nears the clip: 1 up to 0.80, 0 from 0.96,
/// a smoothstep between (LightCraft's weight, docs/design/hdr-merge-plan.md E2).
fn neighbour_factor(max_lin: f32) -> f32 {
    let t = ((max_lin - 0.80) / (0.96 - 0.80)).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// How far a wing's ghost mask counts at a pixel (E1b, #588). Where the Base itself
/// is clipped, "the Base wins" would take a clipped value for the sky or the sun's
/// rim, so one wing's say that something moved there is not enough: it counts only
/// as far as another wing agrees (`other`, the strongest mask of the other wings
/// there; 0 when no other wing could be compared). Where the Base is fine, the
/// wing's own mask counts.
fn counted_ghost(own: f32, other: f32, base_clipped: bool) -> f32 {
    if base_clipped {
        own * other
    } else {
        own
    }
}

#[allow(clippy::too_many_arguments)]
fn merge(
    frames: &[Src], base: usize, scales: &[f32], gains: &[f32], offsets: &[f32], sigma_raw: f32, shifts: &[(i32, i32)],
    ghosts: &[Vec<f32>], cancel: &CancelFlag,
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
            if cancel.is_set() {
                return flags; // a row left unmade: the caller sees the flag and drops the result
            }
            for x in 0..w {
                let (mut sw, mut swe) = (0f32, 0f32);
                let mut best = (0f32, 0usize);
                // For the fallbacks: per frame, (missing, clipped, crushed, E).
                let mut st = [(false, false, false, 0f32); 9];
                // E1b: where the Base is clipped, a wing's ghost mask counts only as far as another wing agrees.
                let base_clipped = {
                    let b = &frames[base];
                    data[base][y * w + x] as f32 >= b.white - CLIP_MARGIN * b.range()
                };
                let mask_at = |j: usize| if j == base { 0.0 } else { ghosts[j][(y / 2) * hw + x / 2] };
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
                    let ghost = if i == base {
                        0.0
                    } else {
                        let other = (0..n.min(9)).filter(|&j| j != i && j != base).map(mask_at).fold(0.0f32, f32::max);
                        counted_ghost(mask_at(i), other, base_clipped)
                    };
                    // The floor keeps a usable pixel in the average even where the hat is
                    // zero (between its top ramp and the clip margin).
                    // E2: the brightest photosite within one pixel (the plane's 3x3 neighbourhood).
                    let near_max = {
                        let (x0, x1) = ((xs - 1).max(0) as usize, (xs + 1).min(w as i32 - 1) as usize);
                        let (y0, y1) = ((ys - 1).max(0) as usize, (ys + 1).min(h as i32 - 1) as usize);
                        let mut m = 0u16;
                        for yy in y0..=y1 {
                            for &vv in &data[i][yy * w + x0..=yy * w + x1] {
                                m = m.max(vv);
                            }
                        }
                        (m as f32 - f.black) / range
                    };
                    let wt = hat(lin).max(1e-3) / scales[i] * (1.0 - ghost) * neighbour_factor(near_max).max(1e-3);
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

// -------------------------------------------------------------------- the run

/// Everything one merge worked out, for the caller to render, write and report.
pub struct Run {
    /// The frames, cropped to the picture (the noise floor was read before).
    pub frames: Vec<Src>,
    pub base: usize,
    /// `2^(ev_i - ev_base)`: what a frame is scaled by to match the Base.
    pub scales: Vec<f32>,
    pub sigma_raw: f32,
    pub sigma_how: &'static str,
    /// `sigma_raw` in the Base's units (its white = 1).
    pub sigma_lin: f32,
    /// Half-resolution shift per frame (the Base's is 0, 0).
    pub shifts: Vec<(i32, i32)>,
    /// The alignment's report per wing (`None` for the Base).
    pub aligned: Vec<Option<Aligned>>,
    /// Median stops by which each normalised wing differs from the Base, and the pixels it took.
    pub deltas: Vec<Option<(f32, usize)>>,
    pub fits: Vec<Option<Fit>>,
    /// Share of compared pixels each wing's ghost mask flagged.
    pub ghost_area: Vec<f64>,
    /// The gain applied per frame (1 unless `calibrate` and the fit was believable).
    pub gains: Vec<f32>,
    /// Soft ghost mask per wing at half resolution (empty for the Base).
    pub ghosts: Vec<Vec<f32>>,
    pub merged: Merged,
    /// (step, seconds) of each step here, in order.
    pub times: Vec<(String, f64)>,
}

/// Merge the frames of one bracket. `base` indexes the Base; the frames are
/// uncropped and all one size (checked after the crop). `calibrate` applies each
/// wing's fitted gain where the fit is believable (the header's exposure otherwise).
///
/// `cancel` is checked between the steps and at the start of every block of rows of the
/// long ones; once it is set the merge returns `Err(Cancelled)` (recognise it with
/// `err.downcast_ref::<Cancelled>()`) and nothing is left half-made: the merge works in
/// memory and writes nothing.
pub fn merge_set(
    mut frames: Vec<Src>, base: usize, calibrate: bool, cancel: &CancelFlag, on_stage: &mut dyn FnMut(&str, f64),
) -> anyhow::Result<Run> {
    let mut times: Vec<(String, f64)> = Vec::new();
    // --- noise, then crop every frame to the picture --------------------------
    let (sigma_raw, sigma_how) = read_noise(&frames[base].raw);
    for f in frames.iter_mut() {
        crop_to_visible_frame(&mut f.raw);
    }
    let (w, h) = (frames[base].raw.width, frames[base].raw.height);
    if frames.iter().any(|f| (f.raw.width, f.raw.height) != (w, h)) {
        anyhow::bail!("the frames differ in size");
    }
    let (hw, hh) = (w / 2, h / 2);
    let ev_base = frames[base].ev;
    // E_i = lin_i * 2^(ev_i - ev_base): a darker frame (higher EV) is scaled up.
    let scales: Vec<f32> = frames.iter().map(|f| 2f64.powf(f.ev - ev_base) as f32).collect();
    let sigma_lin = sigma_raw / frames[base].range();

    // --- alignment -------------------------------------------------------------
    let (luma, ok): (Vec<_>, Vec<_>) = stage(&mut times, on_stage, "half-res luminance", || {
        frames.iter().enumerate().map(|(i, f)| half_luma(f, scales[i], sigma_raw)).unzip()
    });
    cancel.check()?;
    let pyr: Vec<Vec<Level>> = stage(&mut times, on_stage, "MTB pyramids", || luma.iter().map(|y| pyramid(y, hw, hh)).collect());
    cancel.check()?;
    let aligned: Vec<Option<Aligned>> = stage(&mut times, on_stage, "align", || {
        (0..frames.len()).map(|i| (i != base).then(|| align(&pyr[base], &pyr[i]))).collect()
    });
    drop(pyr);
    cancel.check()?;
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
    cancel.check()?;
    let fits: Vec<Option<Fit>> = stage(&mut times, on_stage, "radiometric fit", || {
        (0..frames.len()).map(|i| (i != base).then(|| radiometric_fit(&frames[base], &frames[i], scales[i], shifts[i]))).collect()
    });
    let gains: Vec<f32> = fits.iter().map(|f| f.as_ref().filter(|f| calibrate && f.sane).map_or(1.0, |f| f.gain)).collect();
    // The fitted offset is reported but not applied: it comes from the mid-tones, and
    // extrapolated to the deep shadows (where the merge matters) it crushes them.
    let offsets: Vec<f32> = vec![0.0; frames.len()];

    // --- ghosts ---------------------------------------------------------------------
    let eps = CRUSH_SIGMAS * sigma_lin;
    cancel.check()?;
    let ghost_out: Vec<Option<(Vec<f32>, f64)>> = stage(&mut times, on_stage, "ghost masks", || {
        (0..frames.len())
            .map(|i| (i != base).then(|| ghost_mask(&luma[base], &ok[base], &luma[i], &ok[i], hw, hh, shifts[i], eps, cancel)))
            .collect()
    });
    let ghost_area: Vec<f64> = ghost_out.iter().map(|g| g.as_ref().map_or(0.0, |g| g.1)).collect();
    let ghosts: Vec<Vec<f32>> = ghost_out.into_iter().map(|g| g.map_or_else(Vec::new, |g| g.0)).collect();
    drop((luma, ok));
    cancel.check()?;

    // --- merge --------------------------------------------------------------------------
    let merged = stage(&mut times, on_stage, "weights + merge", || merge(&frames, base, &scales, &gains, &offsets, sigma_raw, &shifts, &ghosts, cancel));
    cancel.check()?;

    Ok(Run { frames, base, scales, sigma_raw, sigma_how, sigma_lin, shifts, aligned, deltas, fits, ghost_area, gains, ghosts, merged, times })
}

/// The merge's ceiling (E5, #588): the highest value in the merge, in the Base's units
/// (its white = 1). Usually the darkest frame at its clip, `scale / gain`, but a pixel
/// clipped in every frame takes the darkest frame's raw value, which a sensor can carry
/// past the white level the file declares, so the samples' own maximum counts too (the
/// first set measured: 8.0 by the scales, 9.41 in the data). The DNG is written divided
/// by it so its own white level (1) is the merge's ceiling, as Lightroom's and
/// LightCraft's are, and nothing is above it.
pub fn ceiling(scales: &[f32], gains: &[f32], e: &[f32]) -> f32 {
    let by_scale = scales.iter().zip(gains).map(|(s, g)| s / g).fold(1.0, f32::max);
    by_scale.max(e.par_iter().copied().reduce(|| f32::MIN, f32::max))
}

/// Divide the merged samples (`RawImageData::Float`) by `ceiling` (in place), so the brightest possible value is the
/// file's white level. A reader that clips at the white level then loses nothing, and one
/// that applies `BaselineExposure` ([`baseline_exposure`]) shows the Base's brightness.
pub fn scale_to_ceiling(samples: &mut [f32], ceiling: f32) {
    let k = 1.0 / ceiling;
    samples.par_iter_mut().for_each(|v| *v *= k);
}

/// `BaselineExposure` (DNG tag 50730, stops) for a file scaled by `ceiling`: `log2(ceiling)`
/// as a signed rational in thousandths of a stop, the precision the tag is read back at.
pub fn baseline_exposure(ceiling: f32) -> (i32, i32) {
    ((ceiling.max(1e-6).log2() * 1000.0).round() as i32, 1000)
}

/// How much of the picture each kind of problem covers, as fractions of its pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProblemStats {
    /// Too bright in every frame: nothing holds it (the sun's core).
    pub clipped: f64,
    /// Too dark in every frame.
    pub crushed: f64,
    /// Something moved between the frames there, so the Base was kept (a wing's ghost mask).
    pub moved: f64,
    /// No frame was usable for another reason (or the frames disagree on which was).
    pub other: f64,
}

/// The Problems view (hdr-merge.md 4.2): `picture` (the merge, half size; `dominant` and `ghosts` are
/// the merge's own, `(w, h)` its full size) with the places the merge
/// could not do its job tinted over it, and how much of it each covers. Red: clipped in every
/// frame. Blue: crushed in every frame. Orange: something moved, so the Base was kept. Yellow:
/// no frame was usable. A pixel is counted once, in that order.
pub fn problems_picture(
    dominant: &[u8], ghosts: &[Vec<f32>], (w, h): (usize, usize), picture: &image::RgbImage,
) -> (image::RgbImage, ProblemStats) {
    let (hw, hh) = (w / 2, h / 2);
    let mut out = picture.clone();
    let (pw, ph) = (picture.width() as usize, picture.height() as usize);
    let mut counts = [0u64; 4];
    for py in 0..ph {
        for px in 0..pw {
            // The picture is half size already; take the merge's own pixel at the same place.
            let (x, y) = ((px * hw / pw.max(1)).min(hw - 1), (py * hh / ph.max(1)).min(hh - 1));
            let code = dominant[(2 * y) * w + 2 * x];
            let moved = ghosts.iter().any(|g| !g.is_empty() && g[y * hw + x] > 0.5);
            let class = match code {
                c if c == 250 + FLAG_CLIPPED_EVERYWHERE => Some(0),
                c if c == 250 + FLAG_CRUSHED_EVERYWHERE => Some(1),
                _ if moved => Some(2),
                c if c == 250 + FLAG_OTHER => Some(3),
                _ => None,
            };
            let Some(k) = class else { continue };
            counts[k] += 1;
            const TINT: [[f32; 3]; 4] = [[255.0, 40.0, 40.0], [50.0, 100.0, 255.0], [255.0, 150.0, 30.0], [255.0, 230.0, 60.0]];
            let px_out = out.get_pixel_mut(px as u32, py as u32);
            for c in 0..3 {
                px_out.0[c] = (px_out.0[c] as f32 * 0.45 + TINT[k][c] * 0.55) as u8;
            }
        }
    }
    let total = (pw * ph).max(1) as f64;
    let f = |n: u64| n as f64 / total;
    (out, ProblemStats { clipped: f(counts[0]), crushed: f(counts[1]), moved: f(counts[2]), other: f(counts[3]) })
}

/// The merge as a raw: the Base's tags and mosaic with the merged radiance as
/// 32-bit float samples, white 1 (the Base's white), black 0.
pub fn merged_raw(base: &RawImage, e: Vec<f32>) -> RawImage {
    let mut raw = base.clone();
    raw.data = RawImageData::Float(e);
    raw.bps = 32;
    raw.blacklevel = BlackLevel::new(&[0u32], 1, 1, 1);
    raw.whitelevel = WhiteLevel::new(vec![1]);
    raw.active_area = None;
    raw.crop_area = None;
    raw
}

// ------------------------------------------------------------------- output

pub fn unique_dng_path(out_dir: &Path, base_name: &str) -> PathBuf {
    let stem = Path::new(base_name).file_stem().unwrap().to_string_lossy().into_owned();
    let mut p = out_dir.join(format!("{stem}-SL-HDR.dng"));
    let mut n = 2;
    while p.exists() {
        p = out_dir.join(format!("{stem}-SL-HDR-{n}.dng"));
        n += 1;
    }
    p
}

/// Half-size sRGB 8-bit of a raw (integer or float) through the pipeline's CPU path, with a
/// plain `x^(1/2.2)` curve and `stops` of exposure applied first: the merge's own picture for
/// the DNG's embedded preview and thumbnail, and for a person looking at what came out. It is
/// not Develop's rendering (a float raw's Develop path is WP6).
pub fn preview(raw: &RawImage, stops: f32) -> anyhow::Result<image::RgbImage> {
    let profile = crate::color::camera_neutral(raw);
    let (rgb, w, h) = crate::demosaic_half_with(raw, &profile)?;
    let k = 2f32.powf(stops);
    let mut img = image::RgbImage::new(w, h);
    for (i, px) in img.pixels_mut().enumerate() {
        for c in 0..3 {
            px.0[c] = ((rgb[i * 3 + c] * k).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
        }
    }
    Ok(img)
}

/// `baseline_exposure` is [`baseline_exposure`]'s answer for a file scaled by [`ceiling`]
/// (`None` writes no tag: the samples are in the Base's units, as before E5).
pub fn write_dng(
    path: &Path, merged_raw: &RawImage, meta: &rawler::decoders::RawMetadata, preview: &image::RgbImage, note: &str,
    baseline_exposure: Option<(i32, i32)>,
) -> Result<(), String> {
    let e = |e: rawler::dng::writer::DngError| e.to_string();
    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut dng = DngWriter::new(BufWriter::new(file), DNG_VERSION_V1_4).map_err(e)?;
    dng.load_base_tags(merged_raw).map_err(e)?;
    dng.load_metadata(meta).map_err(e)?;
    dng.root_ifd_mut().add_tag(TiffCommonTag::Software, "Storylight HDR spike");
    if let Some((n, d)) = baseline_exposure {
        dng.root_ifd_mut().add_tag(DngTag::BaselineExposure, SRational::new(n, d));
    }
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


#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cancelled;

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

    /// E5 (#588): the file's white level is the merge's ceiling, and BaselineExposure
    /// gives the Base's brightness back.
    #[test]
    fn the_ceiling_is_the_darkest_frames_clip_and_the_exposure_tag_undoes_the_scaling() {
        let none: &[f32] = &[0.5, 2.0];
        assert!((ceiling(&[1.0, 8.4, 0.13], &[1.0, 1.0, 1.0], none) - 8.4).abs() < 1e-6, "the darkest frame, scaled up, at its clip");
        assert!((ceiling(&[1.0, 8.4, 0.13], &[1.0, 1.05, 1.0], none) - 8.4 / 1.05).abs() < 1e-5, "its fitted gain counts");
        assert_eq!(ceiling(&[1.0, 8.0], &[1.0, 1.0], &[0.5, 9.41, 3.0]), 9.41, "a pixel clipped everywhere can carry more than the scale says");
        let (n, d) = baseline_exposure(9.41);
        assert_eq!(d, 1000);
        assert!((n as f32 / d as f32 - 9.41f32.log2()).abs() < 1e-3, "{n}/{d}");
        let mut v = vec![0.5f32, 4.7, 9.41, 0.0];
        scale_to_ceiling(&mut v, 9.41);
        assert!((v[2] - 1.0).abs() < 1e-6, "the ceiling is the white level");
        assert!((v[0] - 0.5 / 9.41).abs() < 1e-6);
        let back = v[1] * 2f32.powf(n as f32 / d as f32);
        assert!((back - 4.7).abs() < 0.01, "applying the exposure restores the Base's units: {back}");
    }

    #[test]
    fn the_engine_id_is_a_hash_of_the_source_that_changes_with_it() {
        assert_eq!(fnv1a(b""), 0xcbf29ce484222325, "FNV-1a of nothing is its offset basis");
        assert_eq!(fnv1a(b"a"), 0xaf63dc4c8601ec8c, "a published FNV-1a 64 test vector");
        assert_ne!(fnv1a(b"fn a() {}"), fnv1a(b"fn b() {}"));
        assert_ne!(ENGINE_ID, 0);
    }

    #[test]
    fn a_pixel_next_to_a_clipped_photosite_counts_for_nothing() {
        assert_eq!(neighbour_factor(0.2), 1.0);
        assert_eq!(neighbour_factor(0.80), 1.0);
        assert!((neighbour_factor(0.88) - 0.5).abs() < 1e-6, "halfway up the ramp");
        assert_eq!(neighbour_factor(0.96), 0.0);
        assert_eq!(neighbour_factor(1.0), 0.0);
        assert!(neighbour_factor(0.85) > neighbour_factor(0.90), "monotone");
    }

    /// E1b (#588): a wing the ghost test flags where the Base is clipped is still the
    /// only picture of that pixel unless a second wing also shows motion.
    #[test]
    fn a_ghost_over_a_clipped_base_counts_only_when_a_second_wing_agrees() {
        assert_eq!(counted_ghost(1.0, 0.0, true), 0.0, "alone over a clipped Base: the wing is used");
        assert_eq!(counted_ghost(1.0, 1.0, true), 1.0, "two wings moved: the mask holds");
        assert!(counted_ghost(1.0, 0.5, true) > 0.4 && counted_ghost(1.0, 0.5, true) < 0.6, "soft masks multiply");
        assert_eq!(counted_ghost(1.0, 0.0, false), 1.0, "a Base that is fine keeps the test as it was");
        assert_eq!(counted_ghost(0.3, 0.0, false), 0.3);
    }

    /// The public wrapper (asked for by the Winnow zoom): two luma planes in, the
    /// shift and how well it fits out; a shift of 11% of a 256 px frame is found,
    /// and one past `max_shift` is clamped and says so.
    #[test]
    fn align_luma_finds_a_shift_of_eleven_percent_and_says_when_it_is_capped() {
        let (w, h) = (256, 256);
        let base = image(w, h, texture);
        let (dx, dy) = (28, -19);
        let wing = image(w, h, |x, y| texture(x - dx, y - dy) * 0.9);
        let a = align_luma(&base, &wing, w, h, 38);
        assert_eq!(a.shift, (dx, dy), "xor before {} after {}", a.xor_before, a.xor_after);
        assert!(!a.capped);
        assert!(a.xor_after < 0.05 && a.xor_after < a.xor_before, "{} {}", a.xor_before, a.xor_after);
        let narrow = align_luma(&base, &wing, w, h, 20);
        assert!(narrow.capped, "28 px is past a window of 20");
        assert_eq!(narrow.shift.0, 20);
    }

    /// A synthetic frame: the scene's radiance `scene(x, y)` (the Base's white = 1, so more
    /// than 1 is light the Base cannot hold) as the raw a sensor at this `ev100` would
    /// record: black 512, white 16383, clipped, quantised. A darker frame has the higher EV.
    fn synthetic(name: &str, w: usize, h: usize, ev: f64, ev_base: f64, scene: &dyn Fn(usize, usize) -> f32) -> Src {
        use rawler::rawimage::{BlackLevel, RawPhotometricInterpretation, WhiteLevel};
        let (black, white) = (512.0f32, 16383.0f32);
        let k = 2f64.powf(ev_base - ev) as f32; // the light this frame catches, against the Base's
        let data: Vec<u16> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| (black + scene(x, y) * k * (white - black)).clamp(0.0, white).round() as u16)
            .collect();
        let raw = RawImage::new_with_data(
            rawler::decoders::Camera::default(),
            RawImageData::Integer(data),
            w,
            h,
            1,
            [1.0; 4],
            RawPhotometricInterpretation::BlackIsZero,
            Some(BlackLevel::new(&[black as u32], 1, 1, 1)),
            Some(WhiteLevel::new(vec![white as u32])),
            false,
        );
        Src { name: name.to_string(), raw, ev, black, white }
    }

    /// Three frames of a smooth scene whose brightest part is 1.8 of the Base's white.
    fn bracket() -> (Vec<Src>, impl Fn(usize, usize) -> f32) {
        let (w, h) = (128, 96);
        let scene = move |x: usize, y: usize| 0.02 + 1.78 * (x as f32 / (w - 1) as f32) * (0.5 + 0.5 * y as f32 / (h - 1) as f32);
        let frames = vec![
            synthetic("base", w, h, 8.0, 8.0, &scene),
            synthetic("dark", w, h, 10.0, 8.0, &scene),
            synthetic("bright", w, h, 6.0, 8.0, &scene),
        ];
        (frames, scene)
    }

    /// The Problems view: a spot too bright for every frame is red, a block that moved in one
    /// frame is orange, and the rest of the picture is left as it was.
    #[test]
    fn the_problems_picture_tints_what_no_frame_holds_and_what_moved() {
        let (w, h) = (128usize, 96usize);
        let hot = |x: usize, y: usize| (100..110).contains(&x) && (10..20).contains(&y);
        let calm = move |x: usize, y: usize| if hot(x, y) { 40.0 } else { 0.02 + 0.9 * (x as f32 / (w - 1) as f32) };
        // The dark wing saw something move in the block (20..40 x 40..60): three times the light there.
        let moved = move |x: usize, y: usize| if (20..40).contains(&x) && (40..60).contains(&y) { calm(x, y) * 3.0 + 0.2 } else { calm(x, y) };
        let frames = vec![synthetic("base", w, h, 8.0, 8.0, &calm), synthetic("dark", w, h, 10.0, 8.0, &moved), synthetic("bright", w, h, 6.0, 8.0, &calm)];
        let run = merge_set(frames, 0, false, &CancelFlag::default(), &mut |_, _| {}).unwrap();
        let gray = image::RgbImage::from_pixel((w / 2) as u32, (h / 2) as u32, image::Rgb([100, 100, 100]));
        let (out, stats) = problems_picture(&run.merged.dominant, &run.ghosts, (w, h), &gray);
        let at = |x: u32, y: u32| out.get_pixel(x, y).0;
        let hot_px = at(52, 7); // full-res (104, 14)
        assert!(hot_px[0] > 150 && hot_px[1] < 100 && hot_px[2] < 100, "the spot no frame holds is red: {hot_px:?}");
        let moved_px = at(15, 25); // full-res (30, 50)
        assert!(moved_px[0] > 150 && moved_px[1] > 100 && moved_px[2] < 90, "what moved is orange: {moved_px:?}");
        assert_eq!(at(5, 40), [100, 100, 100], "the rest is the picture as it was");
        assert!(stats.clipped > 0.004 && stats.clipped < 0.02, "{stats:?}");
        assert!(stats.moved > 0.01 && stats.moved < 0.1, "{stats:?}");
        assert_eq!(stats.crushed, 0.0);
    }

    /// E4/#588 engine on synthetic data: what the merge is for. The Base clips above 1;
    /// the dark frame holds the rest, so the merge recovers 1.8 and the shadows too.
    #[test]
    fn a_synthetic_bracket_merges_back_to_the_scene() {
        let (frames, scene) = bracket();
        let run = merge_set(frames, 0, false, &CancelFlag::default(), &mut |_, _| {}).unwrap();
        let (w, h) = (run.frames[0].raw.width, run.frames[0].raw.height);
        let mut worst = 0f32;
        for (x, y) in [(2, 2), (40, 30), (64, 48), (100, 80), (126, 94), (120, 10)] {
            let want = scene(x, y);
            let got = run.merged.e[y * w + x];
            worst = worst.max(((got - want) / want).abs());
        }
        assert!(worst < 0.03, "merged radiance within 3% of the scene, worst {worst}");
        assert!(run.merged.e[(h - 2) * w + (w - 2)] > 1.5, "the highlight the Base clipped is recovered");
        assert_eq!(run.shifts, vec![(0, 0); 3], "frames of one scene need no shift");
    }

    /// #588 4b: the merge is a task the user can cancel. A flag set before it starts stops it
    /// at once; one set between two steps stops it before the next one reports.
    #[test]
    fn a_cancelled_merge_returns_cancelled_and_stops_early() {
        let (frames, _) = bracket();
        let flag = CancelFlag::default();
        flag.set();
        let err = merge_set(frames, 0, false, &flag, &mut |_, _| {}).err().expect("a flag that is set stops the merge");
        assert!(err.downcast_ref::<Cancelled>().is_some(), "{err}");

        let (frames, _) = bracket();
        let flag = CancelFlag::default();
        let mut stages: Vec<String> = Vec::new();
        let err = merge_set(frames, 0, false, &flag, &mut |name, _| {
            stages.push(name.to_string());
            if name == "align" {
                flag.set();
            }
        })
        .err()
        .expect("cancelled during the alignment");
        assert!(err.downcast_ref::<Cancelled>().is_some());
        assert_eq!(stages.last().map(String::as_str), Some("align"), "nothing after the step that was running: {stages:?}");
    }

    /// Smooth value noise at four scales: structure at every scale of the pyramid
    /// that, unlike `texture`'s sines, repeats nowhere (a repeat lets a coarse level
    /// settle on the wrong period).
    fn noise(x: i32, y: i32) -> f32 {
        let lattice = |i: i32, j: i32, seed: u32| -> f32 {
            let mut h = (i as u32).wrapping_mul(0x9E3779B1) ^ (j as u32).wrapping_mul(0x85EBCA6B) ^ seed.wrapping_mul(0xC2B2AE35);
            h ^= h >> 15;
            h = h.wrapping_mul(0x2C1B3C6D);
            h ^= h >> 12;
            (h & 0xFFFF) as f32 / 65535.0
        };
        let mut v = 0.0;
        for (k, cell) in [64.0f32, 32.0, 16.0, 8.0].iter().enumerate() {
            let (fx, fy) = (x as f32 / cell, y as f32 / cell);
            let (i, j) = (fx.floor() as i32, fy.floor() as i32);
            let (tx, ty) = (fx - i as f32, fy - j as f32);
            let (sx, sy) = (tx * tx * (3.0 - 2.0 * tx), ty * ty * (3.0 - 2.0 * ty));
            let a = lattice(i, j, k as u32) * (1.0 - sx) + lattice(i + 1, j, k as u32) * sx;
            let b = lattice(i, j + 1, k as u32) * (1.0 - sx) + lattice(i + 1, j + 1, k as u32) * sx;
            v += (a * (1.0 - sy) + b * sy) / (k as f32 + 1.0);
        }
        v / 2.083
    }

    /// E6 (#588): hand-held frames at 8192 px wide were measured shifted by up to 126
    /// full-resolution pixels (Estatoe Falls, 63 half-resolution); a window of 32
    /// half-resolution pixels clamped them. A shift of 50 is found, not capped.
    #[test]
    fn a_hand_held_shift_of_fifty_half_resolution_pixels_is_found() {
        let (w, h) = (1024, 1024);
        let base = image(w, h, noise);
        let (dx, dy) = (-50, 17);
        let wing = image(w, h, |x, y| noise(x - dx, y - dy) * 0.9);
        let a = align(&pyramid(&base, w, h), &pyramid(&wing, w, h));
        assert_eq!(a.shift, (dx, dy), "xor before {} after {}", a.xor_before, a.xor_after);
        assert!(!a.capped);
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

    /// E1 (#588): the same edge one pixel over (a sub-pixel misregistration, a
    /// lens that renders the frames a hair differently) is not motion. Before, a
    /// step edge shifted by one pixel was masked along the whole edge, which is
    /// the outline round every bright cloud rim.
    #[test]
    fn an_edge_one_pixel_over_is_not_a_ghost() {
        let (w, h) = (32, 32);
        let edge = |at: usize| -> Vec<f32> {
            (0..w * h).map(|i| if i % w < at { 0.2 } else { 0.8 }).collect()
        };
        let (base, wing) = (edge(16), edge(17));
        let ok = vec![1u8; w * h];
        let (mask, area) = ghost_mask(&base, &ok, &wing, &ok, w, h, (0, 0), 0.001, &CancelFlag::default());
        assert!(mask.iter().all(|m| *m < 0.01), "no pixel of the shifted edge is masked");
        assert!(area < 1e-9, "{area}");
        // A real change of level at the edge's size, though, still is.
        let moved: Vec<f32> = (0..w * h).map(|i| if i % w < 16 { 0.2 } else { 0.8 }).collect();
        let darker: Vec<f32> = moved.iter().map(|v| v * 0.25).collect();
        let (mask, _) = ghost_mask(&moved, &ok, &darker, &ok, w, h, (0, 0), 0.001, &CancelFlag::default());
        assert!(mask[16 * w + 8] > 0.9 && mask[16 * w + 24] > 0.9, "a whole area two stops down is motion");
    }

    #[test]
    fn a_ghost_is_flagged_where_the_wing_disagrees_and_not_where_it_agrees() {
        let (w, h) = (32, 32);
        let base = vec![0.5f32; w * h];
        let mut wing = base.clone();
        for y in 10..18 {
            for x in 10..18 {
                wing[y * w + x] = 1.5; // 1.6 stops brighter: something moved here
            }
        }
        let ok = vec![1u8; w * h];
        let (mask, area) = ghost_mask(&base, &ok, &wing, &ok, w, h, (0, 0), 0.001, &CancelFlag::default());
        assert!(mask[13 * w + 13] > 0.9, "the changed pixels are masked");
        assert!(mask[2 * w + 2] < 0.01, "the unchanged ones are not");
        assert!((area - 64.0 / 1024.0).abs() < 1e-6, "{area}");
        // Where the Base is not usable there is no test, so no ghost.
        let mut bad = ok.clone();
        bad[13 * w + 13] = 0;
        let (mask, _) = ghost_mask(&base, &bad, &wing, &ok, w, h, (0, 0), 0.001, &CancelFlag::default());
        assert!(mask[13 * w + 13] > 0.0, "a dilated neighbour still reaches it");
    }
}
