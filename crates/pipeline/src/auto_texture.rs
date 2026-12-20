//! Auto Texture (#749), slice 1: the pure pieces of the rule that says HOW MUCH Texture each place of a photo wants.
//!
//! `amount(x) = where(x) * veto(x) * cap(x)`, in Texture points (0..[`FIT_MAX`], the slider itself goes to 500); the plan is
//! docs/design/auto-texture.md, the research is <research>\749 (`where.py`, `nmodel.py`, `compose.py`, `proto.py`). Everything here
//! works on plain `f32` luma images (0..255, row by row) and small label maps: no GPU, no model, no catalog. The pieces that need a
//! model (the depth match, the ADE20K class labels, the detector's boxes) come in as arguments, so the tests run on synthetic pictures.
//!
//! * [`NoiseModel`]: sigma(L)^2 = a L + b, fitted from the flattest patches of the WHOLE frame, read per 64 px tile at the tile's own
//!   brightness ([`veto_grid`]); [`noise_veto`] turns sigma into 1..0 between [`VETO_LO`] and [`VETO_HI`].
//! * [`sharp_map`]: where the frame is sharp (Tenengrad's fine-scale share, per cell, normalised to the frame's own 2nd..98th percentile).
//! * [`region_weight`] and [`where_weight`]: which ADE20K classes may gain Texture, and how the sharp map, the depth match and the region
//!   combine ([`Mode`]).
//! * [`halo_caps`]: per tile, the Texture at which the edge overshoot of renders at [`CAP_LEVELS`] (100/300/500) reaches [`HALO_LEVELS`] luma levels.
//! * [`amount_map`] and [`raster_alpha`]: the product, and the byte the stored raster holds (amount / 500).

/// The noise sigma (8-bit luma levels, of the app's own Texture-0 render, capture sharpening and noise reduction on) where the veto starts and where it
/// is complete. It is the SENSOR-noise veto only, for a frame so noisy that Texture would bring the grain out: the yes frames read 1.8 to 4.1 and the
/// blatant ones 12 and over (Fall Foliage 1250 16, Roadside 8363 12). Frames that read 7 to 9 are not noise but clutter (JW 2816: what he called noise
/// there is a busy picture), which this rule does not detect. The edges were 3.5/5.5, then 5.5/7.0 (2807), and are 9/13 (2883, JW 2813: lean toward
/// sharpening more).
pub const VETO_LO: f32 = 9.0;
pub const VETO_HI: f32 = 13.0;
/// The floor of the where-weight: a place that is not sharp still gets this share of the Texture (2883: lean toward sharpening more).
pub const WHERE_FLOOR: f32 = 0.5;
/// Outside a subject box the where-weight is this share of what it would be (2883).
pub const OUTSIDE_SUBJECT: f32 = 0.5;
/// A subject box's edge is feathered over this share of the box's own width and height (2883).
pub const SUBJECT_FEATHER: f32 = 0.05;
/// The most the rule asks for: the fit view's cap (JW: the whole-frame view picks lower than 1:1). +300 is the gain (1.15) that +150 was before the
/// slider went to +500 (#799), so Auto's absolute strength is the same.
pub const FIT_MAX: f32 = 300.0;
/// The slider's top (`TEXTURE_MAX` x 100).
pub const SLIDER_MAX: f32 = 500.0;
/// The Texture amounts the halo cap is read at: +100, +300 and +500 (the gains 0.30, 1.15 and 2.0 that +100, +150 and +200 were).
pub const CAP_LEVELS: [f32; 3] = [100.0, 300.0, 500.0];
/// The halo overshoot, in luma levels, at which a tile's Texture stops.
pub const HALO_LEVELS: f32 = 20.0;
/// Tile side of the veto and the cap, in pixels of the working picture.
pub const TILE: usize = 64;
/// More than this share of sharp cells means sharpness cannot say where the subject is.
pub const SHARE_LIMIT: f32 = 0.45;
/// The patch side of the noise fit.
const PATCH: usize = 16;

use rayon::prelude::*;

// ---------------------------------------------------------------- small image helpers

fn clampi(v: isize, n: usize) -> usize {
    v.clamp(0, n as isize - 1) as usize
}

fn gauss_kernel(sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.0).ceil().max(1.0) as isize;
    let mut k: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let s: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= s);
    k
}

/// A separable Gaussian blur, the edge held (replicated); the rows run in parallel.
fn gaussian(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let k = gauss_kernel(sigma);
    let r = (k.len() / 2) as isize;
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src_row = &src[y * w..(y + 1) * w];
        for (x, out) in row.iter_mut().enumerate() {
            let mut s = 0.0;
            if x as isize >= r && x as isize + r < w as isize {
                let base = x - r as usize;
                for (i, kv) in k.iter().enumerate() {
                    s += kv * src_row[base + i];
                }
            } else {
                for (i, kv) in k.iter().enumerate() {
                    s += kv * src_row[clampi(x as isize + i as isize - r, w)];
                }
            }
            *out = s;
        }
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (i, kv) in k.iter().enumerate() {
            let t = &tmp[clampi(y as isize + i as isize - r, h) * w..][..w];
            for (o, v) in row.iter_mut().zip(t) {
                *o += kv * v;
            }
        }
    });
    out
}

/// A box mean over a `side` x `side` window centred on each pixel (the edge held), through running sums.
fn box_mean(src: &[f32], w: usize, h: usize, side: usize) -> Vec<f32> {
    let r = (side / 2) as isize;
    let n = side as f32;
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let mut s = 0.0f64;
        for i in -r..(side as isize - r) {
            s += src[y * w + clampi(i, w)] as f64;
        }
        for x in 0..w {
            tmp[y * w + x] = (s / n as f64) as f32;
            s += src[y * w + clampi(x as isize + side as isize - r, w)] as f64 - src[y * w + clampi(x as isize - r, w)] as f64;
        }
    }
    let mut out = vec![0.0f32; w * h];
    for x in 0..w {
        let mut s = 0.0f64;
        for i in -r..(side as isize - r) {
            s += tmp[clampi(i, h) * w + x] as f64;
        }
        for y in 0..h {
            out[y * w + x] = (s / n as f64) as f32;
            s += tmp[clampi(y as isize + side as isize - r, h) * w + x] as f64 - tmp[clampi(y as isize - r, h) * w + x] as f64;
        }
    }
    out
}

/// Sobel's two responses (the unnormalised 3 x 3 kernels), the edge held; the rows run in parallel.
fn sobel(src: &[f32], w: usize, h: usize) -> (Vec<f32>, Vec<f32>) {
    let mut gx = vec![0.0f32; w * h];
    let mut gy = vec![0.0f32; w * h];
    gx.par_chunks_mut(w).zip(gy.par_chunks_mut(w)).enumerate().for_each(|(y, (rx, ry))| {
        let (ya, yb, yc) = (clampi(y as isize - 1, h), y, clampi(y as isize + 1, h));
        let at = |yy: usize, x: isize| src[yy * w + clampi(x, w)];
        for x in 0..w as isize {
            let (a, b, c) = (at(ya, x - 1), at(ya, x), at(ya, x + 1));
            let (d, f) = (at(yb, x - 1), at(yb, x + 1));
            let (g, hh, i) = (at(yc, x - 1), at(yc, x), at(yc, x + 1));
            rx[x as usize] = (c + 2.0 * f + i) - (a + 2.0 * d + g);
            ry[x as usize] = (g + 2.0 * hh + i) - (a + 2.0 * b + c);
        }
    });
    (gx, gy)
}

/// The `p`th percentile (0..100) with linear interpolation between ranks (two selections, not a sort).
fn percentile(values: &[f32], p: f32) -> f32 {
    let mut v: Vec<f32> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return f32::NAN;
    }
    let pos = (p / 100.0) * (v.len() - 1) as f32;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    let (_, lo_v, upper) = v.select_nth_unstable_by(lo, f32::total_cmp);
    let lo_v = *lo_v;
    let hi_v = if hi == lo { lo_v } else { upper.iter().copied().min_by(f32::total_cmp).unwrap_or(lo_v) };
    lo_v + (hi_v - lo_v) * (pos - lo as f32)
}

fn median(values: &[f32]) -> f32 {
    percentile(values, 50.0)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// ---------------------------------------------------------------- the noise model and its veto

/// sigma(L)^2 = `a` L + `b` of the Texture-0 render, in 8-bit luma levels: shot noise grows with L, read noise is the floor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoiseModel {
    pub a: f32,
    pub b: f32,
}

impl NoiseModel {
    /// The noise at brightness `l` (0..255).
    pub fn sigma(&self, l: f32) -> f32 {
        (self.a * l + self.b).max(0.0).sqrt()
    }

    /// Fitted from the flattest patches over the whole frame: 16 px patches, each with its mean brightness, mean gradient (of the picture blurred
    /// 2 px) and mean power of the residual to the picture blurred 1.5 px; per brightness bin (12, 8..247) the flattest 10% by gradient, the
    /// median power of those; then `power = a L + b` by weighted non-negative least squares. `None` when fewer than two bins have 40 patches.
    pub fn fit(luma: &[f32], w: usize, h: usize) -> Option<NoiseModel> {
        let (pw, ph) = (w / PATCH, h / PATCH);
        if pw < 8 || ph < 8 {
            return None;
        }
        let blur15 = gaussian(luma, w, h, 1.5);
        let resid: Vec<f32> = luma.iter().zip(&blur15).map(|(g, b)| (g - b) * (g - b)).collect();
        let blur2 = gaussian(luma, w, h, 2.0);
        let (gx, gy) = sobel(&blur2, w, h);
        let mag: Vec<f32> = gx.iter().zip(&gy).map(|(x, y)| x.hypot(*y)).collect();
        let patch_mean = |src: &[f32]| -> Vec<f32> {
            let mut out = vec![0.0f32; pw * ph];
            for py in 0..ph {
                for px in 0..pw {
                    let mut s = 0.0f64;
                    for y in 0..PATCH {
                        for x in 0..PATCH {
                            s += src[(py * PATCH + y) * w + px * PATCH + x] as f64;
                        }
                    }
                    out[py * pw + px] = (s / (PATCH * PATCH) as f64) as f32;
                }
            }
            out
        };
        let (l, gr, v) = (patch_mean(luma), patch_mean(&mag), patch_mean(&resid));
        const BINS: usize = 12;
        let edge = |i: usize| 8.0 + (247.0 - 8.0) * i as f32 / BINS as f32;
        let (mut xs, mut ys, mut ws) = (Vec::new(), Vec::new(), Vec::new());
        for b in 0..BINS {
            let idx: Vec<usize> = (0..l.len()).filter(|&i| l[i] >= edge(b) && l[i] < edge(b + 1)).collect();
            if idx.len() < 40 {
                continue;
            }
            let g: Vec<f32> = idx.iter().map(|&i| gr[i]).collect();
            let cut = percentile(&g, 10.0);
            let flat: Vec<usize> = idx.iter().copied().filter(|&i| gr[i] <= cut).collect();
            xs.push(flat.iter().map(|&i| l[i]).sum::<f32>() / flat.len() as f32);
            ys.push(median(&flat.iter().map(|&i| v[i]).collect::<Vec<_>>()));
            ws.push((flat.len() as f32).sqrt());
        }
        if xs.len() < 2 {
            return None;
        }
        let (a, b) = nnls2(&xs, &ys, &ws);
        Some(NoiseModel { a, b })
    }
}

/// `y ~ a x + b` with `a, b >= 0`, weights `w`: the best of the free fit, `a` alone and `b` alone.
fn nnls2(xs: &[f32], ys: &[f32], ws: &[f32]) -> (f32, f32) {
    let (mut sw, mut sx, mut sy, mut sxx, mut sxy) = (0.0f64, 0.0, 0.0, 0.0, 0.0);
    for ((x, y), w) in xs.iter().zip(ys).zip(ws) {
        let w2 = (*w as f64).powi(2);
        let (x, y) = (*x as f64, *y as f64);
        sw += w2;
        sx += w2 * x;
        sy += w2 * y;
        sxx += w2 * x * x;
        sxy += w2 * x * y;
    }
    let cost = |a: f64, b: f64| -> f64 { xs.iter().zip(ys).zip(ws).map(|((x, y), w)| ((*w as f64) * (a * *x as f64 + b - *y as f64)).powi(2)).sum() };
    let det = sw * sxx - sx * sx;
    let mut best = (0.0f64, (sy / sw).max(0.0));
    let mut best_cost = cost(best.0, best.1);
    if det.abs() > 1e-9 {
        let a = (sw * sxy - sx * sy) / det;
        let b = (sy - a * sx) / sw;
        if a >= 0.0 && b >= 0.0 && cost(a, b) < best_cost {
            best = (a, b);
            best_cost = cost(a, b);
        }
    }
    if sxx > 1e-9 {
        let a = (sxy / sxx).max(0.0);
        if cost(a, 0.0) < best_cost {
            best = (a, 0.0);
        }
    }
    (best.0 as f32, best.1 as f32)
}

/// 1 where the noise is small enough to amplify, 0 where it is not: `1 - smoothstep(VETO_LO, VETO_HI, sigma)`.
pub fn noise_veto(sigma: f32) -> f32 {
    1.0 - smoothstep(VETO_LO, VETO_HI, sigma)
}

/// The veto per [`TILE`] tile (row by row, `ceil(w / TILE)` by `ceil(h / TILE)`): each tile's sigma is the model at the tile's mean brightness.
pub fn veto_grid(model: &NoiseModel, luma: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let (tw, th) = (w.div_ceil(TILE), h.div_ceil(TILE));
    let mut out = vec![1.0f32; tw * th];
    for ty in 0..th {
        for tx in 0..tw {
            let (x1, y1) = (((tx + 1) * TILE).min(w), ((ty + 1) * TILE).min(h));
            let (mut s, mut n) = (0.0f64, 0usize);
            for y in ty * TILE..y1 {
                for x in tx * TILE..x1 {
                    s += luma[y * w + x] as f64;
                    n += 1;
                }
            }
            out[ty * tw + tx] = noise_veto(model.sigma((s / n.max(1) as f64) as f32));
        }
    }
    (out, tw, th)
}

// ---------------------------------------------------------------- where: sharp cells, regions

/// Where the frame is sharp, 0..1 per pixel: per `cell` pixels (24 at about 1500 px wide; scale it with the picture) the share of the edge energy that
/// is at the finest scale (the picture blurred 0.8 px, then the Laplacian, squared, over Tenengrad), times how much edge there is (to 30 levels),
/// blurred `cell / 2`, then stretched between the frame's own 2nd and 98th percentile. `luma` is 0..255.
pub fn sharp_map(luma: &[f32], w: usize, h: usize, cell: usize) -> Vec<f32> {
    let (gx, gy) = sobel(luma, w, h);
    let ten: Vec<f32> = gx.iter().zip(&gy).map(|(x, y)| x * x + y * y).collect();
    let g = gaussian(luma, w, h, 0.8);
    let mut fine = vec![0.0f32; w * h];
    for y in 0..h as isize {
        for x in 0..w as isize {
            let at = |dx: isize, dy: isize| g[clampi(y + dy, h) * w + clampi(x + dx, w)];
            let l = at(1, 0) + at(-1, 0) + at(0, 1) + at(0, -1) - 4.0 * at(0, 0);
            fine[y as usize * w + x as usize] = l * l;
        }
    }
    let (t, f) = (box_mean(&ten, w, h, cell), box_mean(&fine, w, h, cell));
    let m: Vec<f32> = t.iter().zip(&f).map(|(t, f)| (f / (t + 1.0)) * (t.sqrt() / 30.0).min(1.0)).collect();
    let m = gaussian(&m, w, h, cell as f32 / 2.0);
    let (lo, hi) = (percentile(&m, 2.0), percentile(&m, 98.0));
    let span = (hi - lo).max(1e-9);
    m.iter().map(|v| ((v - lo) / span).clamp(0.0, 1.0)).collect()
}

/// The share of pixels with a sharp-map value over 0.6: how much of the frame sharpness covers.
pub fn sharp_share(sharp: &[f32]) -> f32 {
    sharp.iter().filter(|v| **v > 0.6).count() as f32 / sharp.len().max(1) as f32
}

/// The ADE20K classes (0-based) that may gain Texture: tree, grass, plant, mountain, rock, hill, palm.
pub const REGION_ON: [u8; 7] = [4, 9, 17, 16, 34, 68, 72];

/// 1 for a class that may gain Texture (foliage, grass, rock, mountain face), 0 for building, wall, sky, road, floor, water, earth, fence, anything else.
pub fn region_weight(class: u8) -> f32 {
    if REGION_ON.contains(&class) { 1.0 } else { 0.0 }
}

/// How the where-weight is found for a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The sharp cells cover a compact part of the frame: the in-focus plane is read from them.
    SharpCells,
    /// Sharpness covers most of the frame but the detector found a subject: its box says where the in-focus plane is.
    SubjectBox,
    /// Sharpness covers most of the frame and nothing was detected: the region (what kind of thing) decides.
    Region,
}

/// Which way the where-weight is made for a frame whose sharp cells cover `share` of it.
pub fn mode(share: f32, has_subject_box: bool) -> Mode {
    if share <= SHARE_LIMIT {
        Mode::SharpCells
    } else if has_subject_box {
        Mode::SubjectBox
    } else {
        Mode::Region
    }
}

/// The where-weight per pixel. `depth_match` (the Gaussian match of Depth Anything's depth to the in-focus plane's, 0..1) is `None` until that model is in
/// the app, and then reads as 1 everywhere; `labels` are the ADE20K class per pixel (any size equal to the picture). `Region` mode needs the labels
/// and gives 0 without them.
pub fn where_weight(sharp: &[f32], mode: Mode, depth_match: Option<&[f32]>, labels: Option<&[u8]>) -> Vec<f32> {
    sharp
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let base = WHERE_FLOOR + (1.0 - WHERE_FLOOR) * s;
            match mode {
                Mode::SharpCells | Mode::SubjectBox => base * depth_match.map_or(1.0, |d| d[i]),
                Mode::Region => base * labels.map_or(0.0, |l| region_weight(l[i])),
            }
        })
        .collect()
}

/// The subject's share at each pixel, 0..1, for the boxes `boxes` (each `[x1, y1, x2, y2]` as fractions of the picture): 1 inside a box, 0 outside, the
/// edge feathered over [`SUBJECT_FEATHER`] of the box's own width and height (centred on the edge); where boxes overlap, the larger.
pub fn subject_mask(boxes: &[[f32; 4]], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    let ramp = |v: f32, lo: f32, hi: f32, half: f32| -> f32 { smoothstep(lo - half, lo + half, v) * (1.0 - smoothstep(hi - half, hi + half, v)) };
    for b in boxes {
        let (x1, y1, x2, y2) = (b[0] * w as f32, b[1] * h as f32, b[2] * w as f32, b[3] * h as f32);
        if x2 <= x1 || y2 <= y1 {
            continue;
        }
        let (fx, fy) = (((x2 - x1) * SUBJECT_FEATHER / 2.0).max(0.5), ((y2 - y1) * SUBJECT_FEATHER / 2.0).max(0.5));
        let cols: Vec<f32> = (0..w).map(|x| ramp(x as f32 + 0.5, x1, x2, fx)).collect();
        for y in (y1 - fy).floor().max(0.0) as usize..((y2 + fy).ceil() as usize).min(h) {
            let ry = ramp(y as f32 + 0.5, y1, y2, fy);
            if ry <= 0.0 {
                continue;
            }
            for (x, c) in cols.iter().enumerate() {
                let v = ry * c;
                if v > out[y * w + x] {
                    out[y * w + x] = v;
                }
            }
        }
    }
    out
}

/// The where-weight with the subject in it (2883): with a subject box the Texture is full inside it (the weight 1 whatever the sharpness or the
/// region) and the weight is [`OUTSIDE_SUBJECT`] of what it was outside; with no box, the weight as it was.
pub fn apply_subject(where_w: &[f32], boxes: &[[f32; 4]], w: usize, h: usize) -> Vec<f32> {
    if boxes.is_empty() {
        return where_w.to_vec();
    }
    let inside = subject_mask(boxes, w, h);
    where_w.iter().zip(&inside).map(|(ww, s)| ww * OUTSIDE_SUBJECT * (1.0 - s) + s).collect()
}

/// A map softened by a Gaussian of `sigma` px (the region labels come on a grid of about 18 px at the fit size, so a region's edge would show as steps).
pub fn feather(map: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    gaussian(map, w, h, sigma)
}

// ---------------------------------------------------------------- the halo cap

/// Bilinear sample, the edge held.
fn sample(img: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let px = |xx: f32, yy: f32| img[clampi(yy as isize, h) * w + clampi(xx as isize, w)];
    let top = px(x0, y0) * (1.0 - fx) + px(x0 + 1.0, y0) * fx;
    let bot = px(x0, y0 + 1.0) * (1.0 - fx) + px(x0 + 1.0, y0 + 1.0) * fx;
    top * (1.0 - fy) + bot * fy
}

/// A qualifying dark-to-bright edge of the base render: its place, and the base's own overshoot beside it. An edge is a pixel with a gradient over 6
/// levels (of the base blurred 1 px) whose bright side is more than 40 levels over its dark side and whose dark side is under 0.6 of the bright; the
/// profile runs 4 px back to 10 px forward along the gradient; the overshoot is the bright side's peak (1..5 px) over its plateau (7..10 px).
struct Edge {
    tile: usize,
    x: f32,
    y: f32,
    ux: f32,
    uy: f32,
    base_over: f32,
}

/// The middle of up to 15 values, sorted in place on the stack.
fn median_small(v: &mut [f32]) -> f32 {
    v.sort_by(f32::total_cmp);
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

fn profile(img: &[f32], w: usize, h: usize, e_x: f32, e_y: f32, ux: f32, uy: f32) -> [f32; 15] {
    let mut p = [0.0f32; 15];
    for (i, v) in p.iter_mut().enumerate() {
        let k = i as f32 - 4.0;
        *v = sample(img, w, h, e_x + ux * k, e_y + uy * k);
    }
    p
}

/// The overshoot of a profile: the bright side's peak over its plateau.
fn overshoot(p: &[f32; 15]) -> f32 {
    let mut plateau = [p[11], p[12], p[13], p[14]];
    p[5..10].iter().copied().fold(f32::MIN, f32::max) - median_small(&mut plateau)
}

fn edges_of(base: &[f32], w: usize, h: usize, tiles_x: usize) -> Vec<Edge> {
    let sm = gaussian(base, w, h, 1.0);
    let (gx, gy) = sobel(&sm, w, h);
    const M: usize = 14;
    let mut cand = Vec::new();
    for y in M..h.saturating_sub(M) {
        for x in M..w.saturating_sub(M) {
            let (a, b) = (gx[y * w + x] / 8.0, gy[y * w + x] / 8.0);
            if a.hypot(b) > 6.0 {
                cand.push((x, y, a, b));
            }
        }
    }
    // a deterministic thinning to at most 120 000 edges
    let step = cand.len().div_ceil(120_000).max(1);
    let mut out = Vec::new();
    for &(x, y, a, b) in cand.iter().step_by(step) {
        let m = a.hypot(b).max(1e-6);
        let (ux, uy) = (a / m, b / m);
        let pb = profile(base, w, h, x as f32, y as f32, ux, uy);
        let dark = median_small(&mut [pb[0], pb[1], pb[2]]);
        let bright = median_small(&mut [pb[11], pb[12], pb[13], pb[14]]);
        if !((bright - dark) > 40.0 && dark < 0.6 * bright) {
            continue;
        }
        out.push(Edge { tile: (y / TILE) * tiles_x + x / TILE, x: x as f32, y: y as f32, ux, uy, base_over: overshoot(&pb) });
    }
    out
}

/// Per [`TILE`] tile, the Texture (points) at which the halo overshoot reaches [`HALO_LEVELS`], interpolating between the renders at Texture 0 and
/// [`CAP_LEVELS`] (`tex` are the luma of the renders at those, `base` the one at 0); never above [`FIT_MAX`]. A tile with fewer than 12 edges
/// (nothing says to stop) gets [`FIT_MAX`]. Returns the grid, row by row, and its size.
pub fn halo_caps(base: &[f32], tex: [&[f32]; 3], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let (tw, th) = (w.div_ceil(TILE), h.div_ceil(TILE));
    let levels = [0.0f32, CAP_LEVELS[0], CAP_LEVELS[1], CAP_LEVELS[2]];
    let edges = edges_of(base, w, h, tw);
    let mut d90 = vec![vec![f32::NAN; tw * th]; 3];
    for (k, t) in tex.iter().enumerate() {
        let mut per_tile: Vec<Vec<f32>> = vec![Vec::new(); tw * th];
        for e in &edges {
            let pt = profile(t, w, h, e.x, e.y, e.ux, e.uy);
            per_tile[e.tile].push(overshoot(&pt) - e.base_over);
        }
        for (i, v) in per_tile.iter().enumerate() {
            if v.len() >= 12 {
                d90[k][i] = percentile(v, 90.0);
            }
        }
    }
    let caps = (0..tw * th)
        .map(|i| {
            let v = [0.0, d90[0][i], d90[1][i], d90[2][i]];
            if v[1].is_nan() || v[2].is_nan() {
                return FIT_MAX;
            }
            let mut t = SLIDER_MAX;
            for a in 0..3 {
                if v[a + 1] >= HALO_LEVELS {
                    t = levels[a] + (levels[a + 1] - levels[a]) * (HALO_LEVELS - v[a]) / (v[a + 1] - v[a]).max(1e-6);
                    break;
                }
            }
            t.min(FIT_MAX)
        })
        .collect();
    (caps, tw, th)
}

/// A per-tile grid spread over the picture: bilinear between tile centres, then blurred half a tile (so no tile edge shows). The blur is done at an
/// eighth of the size (the field is smooth, a tile is 64 px) and the result spread back up bilinearly, which costs a hundredth of blurring every pixel.
pub fn grid_field(grid: &[f32], tw: usize, th: usize, w: usize, h: usize) -> Vec<f32> {
    const DOWN: usize = 8;
    let (sw, sh) = (w.div_ceil(DOWN).max(1), h.div_ceil(DOWN).max(1));
    let mut small = vec![0.0f32; sw * sh];
    for y in 0..sh {
        let fy = (((y as f32 + 0.5) * DOWN as f32) / TILE as f32 - 0.5).clamp(0.0, th as f32 - 1.0);
        let (y0, ty) = (fy.floor() as usize, fy - fy.floor());
        let y1 = (y0 + 1).min(th - 1);
        for x in 0..sw {
            let fx = (((x as f32 + 0.5) * DOWN as f32) / TILE as f32 - 0.5).clamp(0.0, tw as f32 - 1.0);
            let (x0, tx) = (fx.floor() as usize, fx - fx.floor());
            let x1 = (x0 + 1).min(tw - 1);
            let top = grid[y0 * tw + x0] * (1.0 - tx) + grid[y0 * tw + x1] * tx;
            let bot = grid[y1 * tw + x0] * (1.0 - tx) + grid[y1 * tw + x1] * tx;
            small[y * sw + x] = top * (1.0 - ty) + bot * ty;
        }
    }
    let small = gaussian(&small, sw, sh, TILE as f32 / 2.0 / DOWN as f32);
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let fy = ((y as f32 + 0.5) / DOWN as f32 - 0.5).clamp(0.0, sh as f32 - 1.0);
        let (y0, ty) = (fy.floor() as usize, fy - fy.floor());
        let y1 = (y0 + 1).min(sh - 1);
        for (x, o) in row.iter_mut().enumerate() {
            let fx = ((x as f32 + 0.5) / DOWN as f32 - 0.5).clamp(0.0, sw as f32 - 1.0);
            let (x0, tx) = (fx.floor() as usize, fx - fx.floor());
            let x1 = (x0 + 1).min(sw - 1);
            let top = small[y0 * sw + x0] * (1.0 - tx) + small[y0 * sw + x1] * tx;
            let bot = small[y1 * sw + x0] * (1.0 - tx) + small[y1 * sw + x1] * tx;
            *o = top * (1.0 - ty) + bot * ty;
        }
    });
    out
}

// ---------------------------------------------------------------- the amount and its raster

/// The Texture amount per pixel in points: `where * veto * cap`, `veto` and `cap` being fields spread over the picture by [`grid_field`], clamped to 0..[`FIT_MAX`].
pub fn amount_map(where_w: &[f32], veto: &[f32], cap: &[f32]) -> Vec<f32> {
    where_w.iter().zip(veto).zip(cap).map(|((w, v), c)| (w * v * c).clamp(0.0, FIT_MAX)).collect()
}

/// The byte the stored raster holds for `amount` points: the mask carries a Texture local of the slider's top, so alpha is `amount / 500`.
pub fn raster_alpha(amount: f32) -> u8 {
    ((amount / SLIDER_MAX).clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixed pseudo-random sequence (xorshift) and a normal deviate from it, so a test is the same on every run.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 11) as f64 / (1u64 << 53) as f64) as f32
        }
        fn normal(&mut self) -> f32 {
            let (u, v) = (self.next().max(1e-7), self.next());
            (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
        }
    }

    /// A smooth horizontal ramp from `lo` to `hi` with noise of `sigma(L)` added, `w` x `h`.
    fn noisy_ramp(w: usize, h: usize, lo: f32, hi: f32, sigma: impl Fn(f32) -> f32) -> Vec<f32> {
        let mut r = Rng(0x9E3779B97F4A7C15);
        let mut v = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let l = lo + (hi - lo) * x as f32 / w as f32;
                v[y * w + x] = (l + sigma(l) * r.normal()).clamp(0.0, 255.0);
            }
        }
        v
    }

    /// The frame-wide noise sigmas (8-bit luma) in the window JW judged, in the APP's own render of JW's labelled frames (the ignored test of
    /// `commands/auto_texture.rs`, 2026-11-07), and what he said. `wanted` is whether Texture belongs there. DuPond 8815 is the KNOWN MISS (JW's noisy
    /// square is local; the frame reads 4.84), and Woods is JW's "?".
    const GOLDEN: [(&str, f32, Option<bool>); 14] = [
        ("bilt_8425", 1.76, Some(true)),
        ("bilt_8465", 2.10, Some(true)),
        ("bilt_8265", 2.78, Some(true)),
        ("biltmore_8266", 3.30, Some(true)),
        ("pisgah_1038", 4.14, Some(true)),
        ("bird_4849", 2.38, Some(true)),
        ("bridalveil_7966", 2.05, Some(true)),
        ("bridalveil_8038", 2.21, Some(true)),
        ("church_1385", 3.64, Some(true)),
        ("fallfoliage_1222", 3.33, Some(true)),
        ("fallfoliage_1250", 16.04, Some(false)),
        ("woods_5350", 7.26, None),
        ("pisgah_1188", 8.94, Some(false)),
        ("dupond_8815", 4.84, Some(false)),
    ];

    #[test]
    fn the_sensor_noise_veto_keeps_every_yes_frame_and_stops_fall_1250_and_the_clutter_cases_are_recorded() {
        for (name, sigma, wanted) in GOLDEN {
            let v = noise_veto(sigma);
            match (wanted, name) {
                (Some(true), _) => assert!(v >= 0.9, "{name}: sigma {sigma} must keep Texture, veto {v}"),
                (Some(false), "fallfoliage_1250") => assert!(v <= 0.2, "{name}: sigma {sigma} is blatant sensor noise and must be vetoed, veto {v}"),
                // JW called these noise, 2816 says it was clutter: a busy picture, not a noisy sensor. The veto does not detect them (2883): recorded, not asserted away.
                (_, "dupond_8815" | "woods_5350" | "pisgah_1188") => assert!(v > 0.99, "{name} is a clutter case this rule does not detect: sigma {sigma}, veto {v}"),
                _ => panic!("{name} has no expectation"),
            }
        }
        // the rock that the crop-local estimator read at 5.66 reads 2.05 on the frame-wide model and passes
        assert!(noise_veto(2.05) > 0.99);
        // the roadside frames at ISO 8000 and 5000 (app sigma 12.0 and 9.9) are stopped or nearly so; the ISO 4000 one (8.0) is not
        assert!(noise_veto(12.03) < 0.2 && noise_veto(9.92) > 0.8 && noise_veto(8.01) == 1.0);
    }

    #[test]
    fn the_veto_runs_from_one_to_zero_between_the_two_edges() {
        assert_eq!(noise_veto(VETO_LO), 1.0);
        assert_eq!(noise_veto(VETO_HI), 0.0);
        assert!((noise_veto((VETO_LO + VETO_HI) / 2.0) - 0.5).abs() < 1e-6);
        assert!(noise_veto(3.0) == 1.0 && noise_veto(14.0) == 0.0);
    }

    #[test]
    fn the_model_finds_a_flat_noise_floor_whatever_the_brightness() {
        let (w, h) = (640, 480);
        for sigma in [1.0f32, 3.0, 6.0] {
            let img = noisy_ramp(w, h, 30.0, 220.0, |_| sigma);
            let m = NoiseModel::fit(&img, w, h).expect("a model");
            // the residual to a 1.5 px blur sees about 0.85 of white noise, so allow a quarter either way
            for l in [60.0f32, 120.0, 200.0] {
                let s = m.sigma(l);
                assert!(s > sigma * 0.7 && s < sigma * 1.2, "sigma {sigma}: the model reads {s} at L {l} ({m:?})");
            }
        }
    }

    #[test]
    fn the_model_follows_a_noise_that_grows_with_brightness() {
        let (w, h) = (640, 480);
        let img = noisy_ramp(w, h, 20.0, 230.0, |l| (0.08 * l + 1.0).sqrt() * 1.6);
        let m = NoiseModel::fit(&img, w, h).expect("a model");
        let (lo, hi) = (m.sigma(40.0), m.sigma(210.0));
        assert!(hi > lo * 1.5, "noise at L 210 ({hi}) should clearly exceed noise at L 40 ({lo}): {m:?}");
        assert!(m.a > 0.0);
    }

    #[test]
    fn texture_in_the_picture_is_not_read_as_noise_where_there_are_flat_patches() {
        // the top half is a checker of +-25 levels in 6 px squares (rock: edges at every scale the gradient sees), the bottom half is flat with sigma 1.5 noise, both over the same brightness range;
        // the model must read the flat half, not the rock
        let (w, h) = (640, 480);
        let mut img = noisy_ramp(w, h, 100.0, 140.0, |_| 1.5);
        for y in 0..h / 2 {
            for x in 0..w {
                img[y * w + x] += if (x / 6 + y / 6) % 2 == 0 { 25.0 } else { -25.0 };
            }
        }
        let m = NoiseModel::fit(&img, w, h).expect("a model");
        let s = m.sigma(120.0);
        assert!(s < 3.0, "the textured half must not read as noise: sigma {s}");
        assert!(s > 1.0, "but the flat half's own noise (1.5) is still read: sigma {s}");
    }

    #[test]
    fn a_picture_too_small_to_fit_has_no_model() {
        assert!(NoiseModel::fit(&vec![100.0; 64 * 64], 64, 64).is_none());
    }

    #[test]
    fn the_veto_grid_reads_each_tile_at_its_own_brightness() {
        let (w, h) = (128, 64);
        let img: Vec<f32> = (0..w * h).map(|i| if i % w < 64 { 40.0 } else { 220.0 }).collect();
        let m = NoiseModel { a: 1.0, b: 1.0 };
        let (g, tw, th) = veto_grid(&m, &img, w, h);
        assert_eq!((tw, th), (2, 1));
        assert_eq!(g[0], 1.0, "the dark tile reads sigma {}", m.sigma(40.0));
        assert_eq!(g[1], 0.0, "the light tile reads sigma {}", m.sigma(220.0));
    }

    /// A 256 x 128 picture: the left half a fine random texture, the right half the same texture blurred hard.
    fn sharp_and_blurred() -> (Vec<f32>, usize, usize) {
        let (w, h) = (256usize, 128usize);
        let mut r = Rng(12345);
        let tex: Vec<f32> = (0..w * h).map(|_| 128.0 + 60.0 * r.normal()).collect();
        let soft = gaussian(&tex, w, h, 4.0);
        let img = (0..w * h).map(|i| if i % w < w / 2 { tex[i] } else { soft[i] * 1.0 + 0.0 }).collect();
        (img, w, h)
    }

    #[test]
    fn the_sharp_map_is_high_on_fine_detail_and_low_on_a_blurred_copy_of_it() {
        let (img, w, h) = sharp_and_blurred();
        let m = sharp_map(&img, w, h, 16);
        let mean = |x0: usize, x1: usize| -> f32 { (0..h).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| m[y * w + x]).sum::<f32>() / (h * (x1 - x0)) as f32 };
        let (left, right) = (mean(16, w / 2 - 16), mean(w / 2 + 16, w - 16));
        assert!(left > 0.7 && right < 0.3, "sharp side {left}, blurred side {right}");
        assert!(sharp_share(&m) > 0.3 && sharp_share(&m) < 0.7);
    }

    #[test]
    fn the_regions_that_gain_texture_are_the_ruled_ones() {
        for c in [4u8, 9, 17, 34, 16, 68, 72] {
            assert_eq!(region_weight(c), 1.0, "class {c}");
        }
        // building 1, wall 0, sky 2, floor 3, road 6, water 21, sea 26, earth 13, fence 32, person 12
        for c in [0u8, 1, 2, 3, 6, 21, 26, 13, 32, 12] {
            assert_eq!(region_weight(c), 0.0, "class {c}");
        }
    }

    #[test]
    fn the_mode_follows_the_share_of_sharp_cells_and_the_detector() {
        assert_eq!(mode(0.2, false), Mode::SharpCells);
        assert_eq!(mode(0.45, true), Mode::SharpCells);
        assert_eq!(mode(0.6, true), Mode::SubjectBox);
        assert_eq!(mode(0.6, false), Mode::Region);
    }

    #[test]
    fn in_region_mode_the_church_grass_gets_texture_and_the_building_does_not() {
        // the church frame: sharp everywhere, no subject box; half grass (9), half building (1)
        let sharp = vec![0.8f32; 8];
        let labels = [9u8, 9, 9, 9, 1, 1, 1, 1];
        let w = where_weight(&sharp, Mode::Region, None, Some(&labels));
        assert!(w[..4].iter().all(|v| *v > 0.8) && w[4..].iter().all(|v| *v == 0.0), "{w:?}");
        // with no labels at all, region mode gives nothing (the old "leave it alone")
        assert!(where_weight(&sharp, Mode::Region, None, None).iter().all(|v| *v == 0.0));
        // the sharp-cell mode ignores labels, and a depth match scales it
        let d = vec![0.5f32; 8];
        assert!((where_weight(&sharp, Mode::SharpCells, Some(&d), Some(&labels))[5] - 0.45).abs() < 1e-6, "0.5 + 0.5 x 0.8 sharp, halved by the depth match");
    }

    /// A 200 x 200 picture with a vertical dark-to-bright step at x = 100 (30 to 200 levels) and, in a render at `overshoot` levels, a bright ridge
    /// beside it (1..5 px) over the plateau.
    fn step_render(overshoot: f32) -> Vec<f32> {
        let (w, h) = (200usize, 200usize);
        let mut v = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                v[y * w + x] = if x < 100 {
                    30.0
                } else if x < 105 {
                    200.0 + overshoot
                } else {
                    200.0
                };
            }
        }
        v
    }

    #[test]
    fn the_halo_cap_is_where_the_overshoot_reaches_twenty_levels() {
        let base = step_render(0.0);
        // overshoot 12 at +100, 30 at +300 (over 20), 60 at +500: the cap is between 100 and 300: 100 + 200 * (20 - 12) / (30 - 12) = 188.9
        let (r100, r300, r500) = (step_render(12.0), step_render(30.0), step_render(60.0));
        let (caps, tw, th) = halo_caps(&base, [&r100, &r300, &r500], 200, 200);
        assert_eq!((tw, th), (4, 4));
        // the tile that holds the edge (x 64..128, y 14..) has more than 12 edge pixels, so it has a cap; a tile with no edge keeps FIT_MAX
        let c = caps[1 * tw + 1];
        assert!((c - 188.9).abs() < 4.0, "cap {c}");
        assert_eq!(caps[0], FIT_MAX, "a tile without edges has nothing to stop it");
    }

    #[test]
    fn the_halo_cap_never_passes_the_fit_view_cap_and_a_clean_edge_keeps_it() {
        let base = step_render(0.0);
        let clean = step_render(0.0);
        let (caps, tw, _) = halo_caps(&base, [&clean, &clean, &clean], 200, 200);
        assert_eq!(caps[tw + 1], FIT_MAX);
        // an edge that only halos at +500 would give 450, but is held to FIT_MAX
        let (r100, r300, r500) = (step_render(2.0), step_render(5.0), step_render(25.0));
        let (caps, tw, _) = halo_caps(&base, [&r100, &r300, &r500], 200, 200);
        assert_eq!(caps[tw + 1], FIT_MAX);
    }

    #[test]
    fn the_where_weight_has_a_floor_of_half_and_the_building_and_the_sky_are_still_zero_in_region_mode() {
        assert_eq!(where_weight(&[0.0, 1.0], Mode::SharpCells, None, None), vec![0.5, 1.0], "a place that is not sharp still gets half; a sharp one the whole");
        // the church: grass 9, tree 4, building 1, sky 2: only the grass and the tree keep it
        let w = where_weight(&[0.0; 4], Mode::Region, None, Some(&[9, 4, 1, 2]));
        assert_eq!(w, vec![0.5, 0.5, 0.0, 0.0]);
    }

    #[test]
    fn a_subject_box_is_full_inside_feathered_at_its_edge_and_halves_the_weight_outside() {
        let (w, h) = (400usize, 400usize);
        let at = |x: usize, y: usize| y * w + x;
        let boxes = [[0.4f32, 0.4, 0.6, 0.6]]; // 160..240 px: 80 px wide, so the feather is 4 px
        let m = subject_mask(&boxes, w, h);
        assert!((m[at(200, 200)] - 1.0).abs() < 1e-6, "the middle of the box is the whole subject");
        assert_eq!(m[at(40, 40)], 0.0, "far outside is none");
        let edge = m[at(160, 200)];
        assert!(edge > 0.1 && edge < 0.95, "the edge is feathered: {edge}");
        assert!(m[at(166, 200)] > 0.99 && m[at(154, 200)] < 0.01, "and the feather is narrow: 5% of the box");
        let sharp = apply_subject(&vec![0.8f32; w * h], &boxes, w, h);
        assert!((sharp[at(200, 200)] - 1.0).abs() < 1e-6, "inside the box the Texture is full whatever the weight was");
        assert!((sharp[at(40, 40)] - 0.4).abs() < 1e-6, "outside it the weight is halved");
        // inside a box even the building or the sky gets the whole Texture, and a blurred place too
        let blank = apply_subject(&vec![0.0f32; w * h], &boxes, w, h);
        assert!((blank[at(200, 200)] - 1.0).abs() < 1e-6 && blank[at(40, 40)] == 0.0);
        // no box: the weight as it was
        assert_eq!(apply_subject(&[0.7, 0.2], &[], 2, 1), vec![0.7, 0.2]);
        // two boxes: each is whole in its own middle, and nothing between them
        let two = subject_mask(&[[0.1, 0.1, 0.3, 0.3], [0.5, 0.5, 0.9, 0.9]], w, h);
        assert!((two[at(80, 80)] - 1.0).abs() < 1e-6 && (two[at(280, 280)] - 1.0).abs() < 1e-6 && two[at(160, 160)] < 0.01);
        // a degenerate box does nothing
        assert!(subject_mask(&[[0.5, 0.5, 0.5, 0.9]], w, h).iter().all(|v| *v == 0.0));
    }

    #[test]
    fn a_feathered_edge_has_no_step() {
        let (w, h) = (64usize, 8usize);
        let step: Vec<f32> = (0..w * h).map(|i| if i % w < 32 { 1.0 } else { 0.0 }).collect();
        let f = feather(&step, w, h, 4.0);
        assert!(f[..w].windows(2).all(|p| p[0] - p[1] < 0.2 && p[0] >= p[1] - 1e-6), "falls gently, never rises");
        assert!(f[5] > 0.99 && f[58] < 0.01, "far from the edge it is what it was");
    }

    #[test]
    fn the_amount_is_the_product_clamped_and_the_raster_holds_amount_over_two_hundred() {
        let a = amount_map(&[1.0, 0.5, 1.0, 1.0], &[1.0, 1.0, 0.0, 1.0], &[300.0, 300.0, 300.0, 800.0]);
        assert_eq!(a, vec![300.0, 150.0, 0.0, FIT_MAX]);
        assert_eq!(raster_alpha(0.0), 0);
        assert_eq!(raster_alpha(100.0), 51);
        assert_eq!(raster_alpha(300.0), 153);
        assert_eq!(raster_alpha(500.0), 255);
        assert_eq!(raster_alpha(999.0), 255);
    }

    #[test]
    fn a_grid_spread_over_the_picture_is_smooth_and_keeps_its_levels() {
        let g = vec![0.0, 100.0];
        let f = grid_field(&g, 2, 1, 128, 64);
        assert!(f[10] < 15.0 && f[117] > 85.0, "{} {}", f[10], f[117]);
        assert!(f[..128].windows(2).all(|p| (p[1] - p[0]).abs() < 3.0), "no jump between neighbours");
    }

    /// Not run by default (it reads JW's frames, which are not in git): the Rust fit against the research's numbers on the whole-frame renders
    /// in `$STORYLIGHT_TEX_FULL` (unset: nothing to run)/<frame>/fit_+000.png (Texture 0, 4096 px).
    #[test]
    #[ignore]
    fn the_rust_model_matches_the_research_on_the_real_frames() {
        let Ok(dir) = std::env::var("STORYLIGHT_TEX_FULL") else {
            eprintln!("set STORYLIGHT_TEX_FULL to the folder of whole-frame renders (#749); nothing to run");
            return;
        };
        // (frame, the research's sigma at the frame's median brightness, frame-wide)
        for (name, want) in [("bilt_8425", 0.65f32), ("bridalveil_7966", 1.31), ("bridalveil_8038", 1.52), ("dupond_8815", 3.42), ("fallfoliage_1250", 9.48), ("woods_5350", 4.53)] {
            let img = image::open(format!("{dir}/{name}/fit_+000.png")).expect("the render").to_rgb8();
            let (w, h) = (img.width() as usize, img.height() as usize);
            // OpenCV's gray (0.299 R + 0.587 G + 0.114 B), what the research measured
            let luma: Vec<f32> = img.pixels().map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).collect();
            let m = NoiseModel::fit(&luma, w, h).expect("a model");
            let med = median(&luma);
            let got = m.sigma(med);
            eprintln!("{name}: sigma {got:.2} (research {want:.2}) at L {med:.0}, a {:.4} b {:.3}", m.a, m.b);
            assert!(got > want * 0.8 && got < want * 1.25, "{name}: {got} vs {want}");
        }
    }
}
