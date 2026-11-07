//! Closed-form matting (Levin, Lischinski and Weiss, 2008) for the sky mask's "Precise edges" option (#860).
//!
//! The sky key ([`crate::refine::colour_key`]) decides most of the frame; what it leaves in doubt is a band around the sky's boundary
//! (twigs, a treeline, haze). Closed-form matting solves that band: it finds, for every unknown pixel, the alpha that makes the picture
//! locally a blend of two colours, with the pixels the key was sure of held fixed. On an isolated bare tree it keeps the fine twigs as
//! thin soft lines and leaves the sky between them clean, which the key (blunt twigs, a dark halo) does not (JW, Church _T1A1363).
//!
//! The matting Laplacian `L` is built over 3x3 windows: `L(i,j) = sum over windows k holding i and j of (delta_ij - (1/9) (1 +
//! (I_i - mu_k)^T (S_k + eps/9 I)^-1 (I_j - mu_k)))`, `mu_k` and `S_k` the window's mean colour and colour covariance. With the known
//! pixels as fixed boundary values the unknowns solve `L_UU x = - L_UK a_K`, by conjugate gradients with a Jacobi (diagonal)
//! preconditioner. `L` is never built: applying it is two passes over the windows (a window's mean alpha and its alpha-colour
//! covariance, then each pixel's sum over its nine windows).
//!
//! Each connected piece of the unknown band is solved on its own box (its bounding box plus a margin), so most solves are independent and
//! need no seams; a piece too big for the memory cap is split into overlapping boxes, blended linearly across the overlap.

use crate::segment::Map;
use image::RgbImage;
use rayon::prelude::*;

/// Trimap values: alpha 0 held, to be solved, alpha 1 held.
pub const NOT_SKY: u8 = 0;
pub const UNKNOWN: u8 = 1;
pub const SKY: u8 = 2;

/// How the solve runs.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// The ridge added to every window's colour covariance (the paper's epsilon).
    pub epsilon: f32,
    /// Stop when the root mean square of the residual over the unknowns is under this.
    pub tol: f32,
    pub max_iter: usize,
    /// The most pixels a solve's box may hold; a piece with a bigger box is split.
    pub max_box: usize,
    /// The least overlap (px) between neighbouring boxes of a split piece; a piece whose band is wider than this overlaps by 1.5 x its
    /// band width instead (the split error is the overlap against the band's width, so this keeps it small whatever the band).
    pub overlap: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options { epsilon: 1e-5, tol: 2e-5, max_iter: 4000, max_box: 4_000_000, overlap: 64 }
    }
}

/// What a solve did, for the timing and the tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub unknown: usize,
    pub pieces: usize,
    pub iterations: usize,
    pub split: bool,
}

/// The trimap of a sky mask from its colour key `key` and the model's own map `p`: sky where the colour is the sky's and the model does not
/// deny it, not sky where either is sure of the opposite, the rest unknown; both eroded by `grow` so the unknown band reaches over the
/// boundary. The key is `p` times the colour's closeness to the sky, so the closeness is `key / p`: asking it of the key alone (and only
/// that the model's `p` is at least [`SKY_P_MIN`]) is what lets a bright sky around an isolated tree be held as sky when the model, unsure
/// there, says 0.5: asking `p > 0.9` as the trial's hybrid did leaves the whole open sky unknown, and an unknown sky floats to whatever the
/// far boundary pulls it to.
pub fn hybrid_trimap(key: &Map, p: &Map, grow: usize) -> Vec<u8> {
    let (w, h) = (p.w, p.h);
    let closeness = |i: usize| (key.v[i] / p.v[i].max(0.05)).clamp(0.0, 1.0);
    let sure_sky: Vec<bool> = (0..w * h).map(|i| closeness(i) > 0.85 && p.v[i] >= SKY_P_MIN).collect();
    let sure_not: Vec<bool> = (0..w * h).map(|i| key.v[i] < 0.1 || p.v[i] < 0.15).collect();
    let sky = erode(&sure_sky, w, h, grow);
    let not = erode(&sure_not, w, h, grow);
    (0..w * h).map(|i| if not[i] { NOT_SKY } else if sky[i] { SKY } else { UNKNOWN }).collect()
}

/// The least the model must say for a sky-coloured pixel to be held as sky.
pub const SKY_P_MIN: f32 = 0.4;

/// `mask` eroded by a (2r+1) square: a pixel stays set only if its whole window is set (outside the frame counts as set).
pub fn erode(mask: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    if r == 0 {
        return mask.to_vec();
    }
    let mut tmp = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
            tmp[y * w + x] = (a..=b).all(|xx| mask[y * w + xx]);
        }
    }
    let mut out = vec![false; w * h];
    for y in 0..h {
        let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
        for x in 0..w {
            out[y * w + x] = (a..=b).all(|yy| tmp[yy * w + x]);
        }
    }
    out
}

/// The alpha of `img` under `trimap`: held values where the trimap is sure, the closed-form solution where it is not. `init` (the key's
/// answer, say) starts the solve; it only changes how many iterations it takes, not the answer.
pub fn solve(img: &RgbImage, trimap: &[u8], init: Option<&Map>, opts: &Options) -> (Map, Stats) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    assert_eq!(trimap.len(), w * h, "the trimap is the picture's size");
    let mut alpha = Map { w, h, v: trimap.iter().map(|&t| if t == SKY { 1.0 } else if t == NOT_SKY { 0.0 } else { 0.5 }).collect() };
    let mut stats = Stats { unknown: trimap.iter().filter(|&&t| t == UNKNOWN).count(), ..Default::default() };
    if stats.unknown == 0 {
        return (alpha, stats);
    }
    let planes = planes_of(img);
    for piece in pieces(trimap, w, h) {
        // the piece's own unknown pixels; every other unknown pixel (another piece) is held at its start value while this one solves
        let (x0, y0, x1, y1) = piece.bbox;
        let (bw, bh) = (x1 - x0, y1 - y0);
        if (bw + 2 * PAD) * (bh + 2 * PAD) <= opts.max_box {
            let r = solve_box(&planes, trimap, init, (w, h), (x0, y0, bw, bh), (0, 0, w, h), &piece.members, opts);
            stats.iterations = stats.iterations.max(r.iterations);
            for (k, &(x, y)) in r.coords.iter().enumerate() {
                alpha.v[y * w + x] = r.values[k];
            }
            stats.pieces += 1;
        } else {
            stats.split = true;
            let (iters, n) = solve_split(&planes, trimap, init, (w, h), (x0, y0, bw, bh), &piece.members, opts, &mut alpha);
            stats.iterations = stats.iterations.max(iters);
            stats.pieces += n;
        }
    }
    (alpha, stats)
}

fn planes_of(img: &RgbImage) -> [Vec<f32>; 3] {
    let n = (img.width() * img.height()) as usize;
    let mut p = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
    for (i, px) in img.pixels().enumerate() {
        for c in 0..3 {
            p[c][i] = px.0[c] as f32 / 255.0;
        }
    }
    p
}

/// A connected piece of the unknown band: its pixels and the box that holds them (x0, y0, x1, y1).
struct Piece {
    members: Vec<u32>,
    bbox: (usize, usize, usize, usize),
}

/// Pieces of the unknown band. Unknown pixels within two pixels of each other are coupled by the Laplacian (they share a window), so the
/// band is grown by one pixel before it is labelled: pieces that survive are independent.
fn pieces(trimap: &[u8], w: usize, h: usize) -> Vec<Piece> {
    let mut grown = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            if trimap[y * w + x] == UNKNOWN {
                for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                    for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        grown[yy * w + xx] = true;
                    }
                }
            }
        }
    }
    let mut label = vec![u32::MAX; w * h];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for s in 0..w * h {
        if !grown[s] || label[s] != u32::MAX {
            continue;
        }
        let id = out.len() as u32;
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        let mut members = Vec::new();
        label[s] = id;
        stack.push(s);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            if trimap[i] == UNKNOWN {
                members.push(i as u32);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
            for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = yy * w + xx;
                    if grown[j] && label[j] == u32::MAX {
                        label[j] = id;
                        stack.push(j);
                    }
                }
            }
        }
        if members.is_empty() {
            continue;
        }
        out.push(Piece { members, bbox: (x0, y0, x1, y1) });
    }
    out
}

/// One box's solution: the unknown pixels (frame coordinates) and their alphas.
struct BoxSolution {
    coords: Vec<(usize, usize)>,
    values: Vec<f32>,
    iterations: usize,
}

/// How far (px) around a box the picture is read: a solved pixel needs every window around it, and each window its pixels. Where the box
/// touches the frame's edge the picture is repeated outward.
const PAD: usize = 3;

/// Solve the unknown pixels `members` (frame indices, all inside the box) in the box `(x0, y0, bw, bh)` of the frame `(fw, fh)`.
/// Unknown pixels around the box that are not `members` are held at their start value; `edge` is the rectangle the picture is repeated
/// outward from past the box (the frame's own edge, or, for a piece of a split, that piece's box: a natural boundary, so the cut does not
/// pin the solution to a made-up value).
fn solve_box(planes: &[Vec<f32>; 3], trimap: &[u8], init: Option<&Map>, frame: (usize, usize), bx: (usize, usize, usize, usize), edge: (usize, usize, usize, usize), members: &[u32], opts: &Options) -> BoxSolution {
    let (fw, fh) = frame;
    let _ = fh;
    let (ex0, ey0, ex1, ey1) = edge; // the picture is repeated outward from this rectangle (the frame, or a split piece's own box)
    let (x0, y0, bw, bh) = bx;
    let (pw, ph) = (bw + 2 * PAD, bh + 2 * PAD);
    let n = pw * ph;
    // the box's own copy of the picture (padded) and the held alpha
    let mut col = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
    let mut held = vec![0.0f32; n]; // alpha of the pixels that are not being solved
    let mut is_u = vec![false; n];
    for ly in 0..ph {
        let fy = (y0 as isize + ly as isize - PAD as isize).clamp(ey0 as isize, ey1 as isize - 1) as usize;
        for lx in 0..pw {
            let fx = (x0 as isize + lx as isize - PAD as isize).clamp(ex0 as isize, ex1 as isize - 1) as usize;
            let (i, fi) = (ly * pw + lx, fy * fw + fx);
            for c in 0..3 {
                col[c][i] = planes[c][fi];
            }
            held[i] = match trimap[fi] {
                SKY => 1.0,
                NOT_SKY => 0.0,
                _ => init.map_or(0.5, |m| m.v[fi].clamp(0.0, 1.0)),
            };
        }
    }
    let mut un: Vec<u32> = Vec::with_capacity(members.len());
    for &m in members {
        let (x, y) = (m as usize % fw, m as usize / fw);
        let i = (y - y0 + PAD) * pw + (x - x0 + PAD);
        is_u[i] = true;
        un.push(i as u32);
    }
    let lap = Laplacian::new(&col, pw, ph, &un, &is_u, opts.epsilon);
    // right-hand side: minus the Laplacian applied to the held values (zero on the unknowns)
    let mut known = held.clone();
    for &i in &un {
        known[i as usize] = 0.0;
    }
    let mut b = vec![0.0f32; un.len()];
    lap.apply(&known, &mut b);
    for v in &mut b {
        *v = -*v;
    }
    let (x, iterations) = lap.cg(&b, &un.iter().map(|&i| held[i as usize]).collect::<Vec<f32>>(), opts);
    let coords = un.iter().map(|&i| (x0 + i as usize % pw - PAD, y0 + i as usize / pw - PAD)).collect();
    BoxSolution { coords, values: x.into_iter().map(|v| v.clamp(0.0, 1.0)).collect(), iterations }
}

/// A piece whose box is over the memory cap: split into overlapping boxes, each solved with the unknowns outside it left out, blended with
/// linear weights across the overlap.
fn solve_split(planes: &[Vec<f32>; 3], trimap: &[u8], init: Option<&Map>, frame: (usize, usize), bx: (usize, usize, usize, usize), members: &[u32], opts: &Options, alpha: &mut Map) -> (usize, usize) {
    let fw = frame.0;
    let (x0, y0, bw, bh) = bx;
    let width = band_width(members, trimap, frame);
    let ov = opts.overlap.max(8).max((1.5 * width).ceil() as usize);
    // a grid of sub-boxes whose area is under the cap, `ov` px overlapping
    let side = ((opts.max_box as f64).sqrt() as usize).saturating_sub(2 * PAD);
    let side = side.max(4 * ov);
    let step = side - ov;
    let nx = ((bw.saturating_sub(ov) + step - 1) / step).max(1);
    let ny = ((bh.saturating_sub(ov) + step - 1) / step).max(1);
    let mut acc = vec![0.0f32; bw * bh];
    let mut wsum = vec![0.0f32; bw * bh];
    let mut iterations = 0;
    let mut count = 0;
    for gy in 0..ny {
        for gx in 0..nx {
            let sx = gx * step;
            let sy = gy * step;
            let ex = if gx + 1 == nx { bw } else { (sx + side).min(bw) };
            let ey = if gy + 1 == ny { bh } else { (sy + side).min(bh) };
            // this sub-box's unknowns, kept away from its own edge by the same margin a piece has
            let sub: Vec<u32> = members
                .iter()
                .copied()
                .filter(|&m| {
                    let (x, y) = (m as usize % fw - x0, m as usize / fw - y0);
                    x >= sx && x < ex && y >= sy && y < ey
                })
                .collect();
            if sub.is_empty() {
                continue;
            }
            let core = (x0 + sx, y0 + sy, ex - sx, ey - sy);
            // a cut between two sub-boxes is a natural boundary (the picture repeats outward from the core's edge there); the piece's own
            // outer edge is the real one, where the held pixels around the band are read
            let edge = (if gx > 0 { core.0 } else { 0 }, if gy > 0 { core.1 } else { 0 }, if gx + 1 < nx { core.0 + core.2 } else { frame.0 }, if gy + 1 < ny { core.1 + core.3 } else { frame.1 });
            let r = solve_box(planes, trimap, init, frame, core, edge, &sub, opts);
            iterations = iterations.max(r.iterations);
            count += 1;
            for (k, &(x, y)) in r.coords.iter().enumerate() {
                // linear weight: 1 in the sub-box's core, falling to 0 across the overlap at each inner edge
                let (lx, ly) = (x - x0, y - y0);
                let wx = edge_weight(lx, sx, ex, bw, ov, gx > 0, gx + 1 < nx);
                let wy = edge_weight(ly, sy, ey, bh, ov, gy > 0, gy + 1 < ny);
                let wgt = wx * wy;
                acc[ly * bw + lx] += r.values[k] * wgt;
                wsum[ly * bw + lx] += wgt;
            }
        }
    }
    for &m in members {
        let (x, y) = (m as usize % fw, m as usize / fw);
        let i = (y - y0) * bw + (x - x0);
        if wsum[i] > 0.0 {
            alpha.v[m as usize] = (acc[i] / wsum[i]).clamp(0.0, 1.0);
        }
    }
    (iterations, count)
}

/// How thick a piece's band of unknown pixels is: twice the 95th percentile of each member's distance to the nearest held pixel (chamfer,
/// pixels), so a band of one width gives that width and a few wide places do not set it.
fn band_width(members: &[u32], trimap: &[u8], frame: (usize, usize)) -> f32 {
    let (fw, fh) = frame;
    let (mut x0, mut y0, mut x1, mut y1) = (fw, fh, 0usize, 0usize);
    for &m in members {
        let (x, y) = (m as usize % fw, m as usize / fw);
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x + 1);
        y1 = y1.max(y + 1);
    }
    let (bw, bh) = (x1 - x0 + 2, y1 - y0 + 2); // one held pixel all round
    let inf = 1e9f32;
    let mut d = vec![0.0f32; bw * bh];
    for y in 1..bh - 1 {
        for x in 1..bw - 1 {
            if trimap[(y0 + y - 1) * fw + x0 + x - 1] == UNKNOWN {
                d[y * bw + x] = inf;
            }
        }
    }
    for y in 1..bh - 1 {
        for x in 1..bw - 1 {
            let i = y * bw + x;
            if d[i] > 0.0 {
                d[i] = d[i].min(d[i - 1] + 1.0).min(d[i - bw] + 1.0).min(d[i - bw - 1] + 1.414).min(d[i - bw + 1] + 1.414);
            }
        }
    }
    for y in (1..bh - 1).rev() {
        for x in (1..bw - 1).rev() {
            let i = y * bw + x;
            if d[i] > 0.0 {
                d[i] = d[i].min(d[i + 1] + 1.0).min(d[i + bw] + 1.0).min(d[i + bw + 1] + 1.414).min(d[i + bw - 1] + 1.414);
            }
        }
    }
    let mut ds: Vec<f32> = members.iter().map(|&m| { let (x, y) = (m as usize % fw - x0 + 1, m as usize / fw - y0 + 1); d[y * bw + x] }).collect();
    ds.sort_by(|a, b| a.total_cmp(b));
    2.0 * ds[((ds.len() as f32 * 0.95) as usize).min(ds.len() - 1)]
}

/// The weight of position `p` for a sub-box spanning `[s, e)`: 1 inside, a linear ramp over the `ov` px at an edge shared with a neighbour.
fn edge_weight(p: usize, s: usize, e: usize, total: usize, ov: usize, has_prev: bool, has_next: bool) -> f32 {
    let mut w = 1.0f32;
    if has_prev && p < s + ov {
        w = w.min((p - s) as f32 / ov as f32 + 1e-3);
    }
    if has_next && p + ov >= e && e < total {
        w = w.min((e - 1 - p) as f32 / ov as f32 + 1e-3);
    }
    w.max(1e-3)
}

/// The matting Laplacian of a box, applied without being built.
struct Laplacian<'a> {
    w: usize,
    h: usize,
    col: &'a [Vec<f32>; 3],
    unknown: &'a [u32],
    /// window centres that touch an unknown pixel (inside the box), and their index in the compact arrays below (-1 for the others)
    active: Vec<u32>,
    cpos: Vec<i32>,
    mu: Vec<[f32; 3]>,
    /// the inverse of the window's covariance plus epsilon/9, symmetric: xx, xy, xz, yy, yz, zz
    g: Vec<[f32; 6]>,
    diag: Vec<f32>,
}

impl<'a> Laplacian<'a> {
    fn new(col: &'a [Vec<f32>; 3], w: usize, h: usize, unknown: &'a [u32], is_u: &[bool], eps: f32) -> Self {
        // a window is a centre and its 8 neighbours; it must be inside the box, and it matters if it holds an unknown pixel
        let mut cpos = vec![-1i32; w * h];
        let mut active = Vec::new();
        for y in 1..h.saturating_sub(1) {
            for x in 1..w.saturating_sub(1) {
                let touches = (y - 1..=y + 1).any(|yy| (x - 1..=x + 1).any(|xx| is_u[yy * w + xx]));
                if touches {
                    cpos[y * w + x] = active.len() as i32;
                    active.push((y * w + x) as u32);
                }
            }
        }
        let stats: Vec<([f32; 3], [f32; 6])> = active
            .par_iter()
            .map(|&c| {
                let c = c as usize;
                let mut s = [0.0f64; 3];
                let mut ss = [0.0f64; 6];
                for dy in [-1isize, 0, 1] {
                    for dx in [-1isize, 0, 1] {
                        let i = (c as isize + dy * w as isize + dx) as usize;
                        let v = [col[0][i] as f64, col[1][i] as f64, col[2][i] as f64];
                        for a in 0..3 {
                            s[a] += v[a];
                        }
                        ss[0] += v[0] * v[0];
                        ss[1] += v[0] * v[1];
                        ss[2] += v[0] * v[2];
                        ss[3] += v[1] * v[1];
                        ss[4] += v[1] * v[2];
                        ss[5] += v[2] * v[2];
                    }
                }
                let mu = [s[0] / 9.0, s[1] / 9.0, s[2] / 9.0];
                // covariance (1/9) sum I I^T - mu mu^T, plus eps/9 on the diagonal
                let e = eps as f64 / 9.0;
                let cov = [
                    ss[0] / 9.0 - mu[0] * mu[0] + e,
                    ss[1] / 9.0 - mu[0] * mu[1],
                    ss[2] / 9.0 - mu[0] * mu[2],
                    ss[3] / 9.0 - mu[1] * mu[1] + e,
                    ss[4] / 9.0 - mu[1] * mu[2],
                    ss[5] / 9.0 - mu[2] * mu[2] + e,
                ];
                ([mu[0] as f32, mu[1] as f32, mu[2] as f32], inv3(cov))
            })
            .collect();
        let (mu, g): (Vec<[f32; 3]>, Vec<[f32; 6]>) = stats.into_iter().unzip();
        let mut lap = Laplacian { w, h, col, unknown, active, cpos, mu, g, diag: Vec::new() };
        lap.diag = lap.diagonal();
        lap
    }

    /// The Laplacian's diagonal at each unknown pixel: the Jacobi preconditioner.
    fn diagonal(&self) -> Vec<f32> {
        let w = self.w;
        self.unknown
            .par_iter()
            .map(|&i| {
                let i = i as usize;
                let iv = [self.col[0][i], self.col[1][i], self.col[2][i]];
                let mut d = 0.0f32;
                for dy in [-1isize, 0, 1] {
                    for dx in [-1isize, 0, 1] {
                        let c = (i as isize + dy * w as isize + dx) as usize;
                        let k = self.cpos[c];
                        if k < 0 {
                            continue;
                        }
                        let (mu, g) = (&self.mu[k as usize], &self.g[k as usize]);
                        let v = [iv[0] - mu[0], iv[1] - mu[1], iv[2] - mu[2]];
                        d += 1.0 - 1.0 / 9.0 - (quad(g, &v)) / 9.0;
                    }
                }
                d.max(1e-6)
            })
            .collect()
    }

    /// `out[k] = (L p)[unknown[k]]` for a vector `p` over the whole box (the unknown entries may be anything; the held ones are what they are).
    fn apply(&self, p: &[f32], out: &mut [f32]) {
        let w = self.w;
        // pass 1: per window, a_k = G_k * c_k and s_k = mean(p) - mu_k . a_k
        let sa: Vec<[f32; 4]> = self
            .active
            .par_iter()
            .enumerate()
            .map(|(k, &c)| {
                let c = c as usize;
                let (mut sp, mut spi) = (0.0f32, [0.0f32; 3]);
                for dy in [-1isize, 0, 1] {
                    for dx in [-1isize, 0, 1] {
                        let i = (c as isize + dy * w as isize + dx) as usize;
                        let v = p[i];
                        sp += v;
                        spi[0] += v * self.col[0][i];
                        spi[1] += v * self.col[1][i];
                        spi[2] += v * self.col[2][i];
                    }
                }
                let mu = &self.mu[k];
                // c = (1/9) sum (I_j - mu) p_j
                let cv = [(spi[0] - mu[0] * sp) / 9.0, (spi[1] - mu[1] * sp) / 9.0, (spi[2] - mu[2] * sp) / 9.0];
                let a = sym_mul(&self.g[k], &cv);
                [sp / 9.0 - (mu[0] * a[0] + mu[1] * a[1] + mu[2] * a[2]), a[0], a[1], a[2]]
            })
            .collect();
        // pass 2: each unknown pixel sums its windows
        out.par_iter_mut().zip(self.unknown.par_iter()).for_each(|(o, &i)| {
            let i = i as usize;
            let iv = [self.col[0][i], self.col[1][i], self.col[2][i]];
            let mut acc = 0.0f32;
            for dy in [-1isize, 0, 1] {
                for dx in [-1isize, 0, 1] {
                    let c = (i as isize + dy * w as isize + dx) as usize;
                    let k = self.cpos[c];
                    if k < 0 {
                        continue;
                    }
                    let s = &sa[k as usize];
                    acc += p[i] - s[0] - (iv[0] * s[1] + iv[1] * s[2] + iv[2] * s[3]);
                }
            }
            *o = acc;
        });
    }

    /// Conjugate gradients with the Jacobi preconditioner for `L_UU x = b`, from `x0`; the solution and the iterations it took.
    fn cg(&self, b: &[f32], x0: &[f32], opts: &Options) -> (Vec<f32>, usize) {
        let m = self.unknown.len();
        let mut full = vec![0.0f32; self.w * self.h];
        let mut ap = vec![0.0f32; m];
        let mut x = x0.to_vec();
        // r = b - A x
        self.apply_compact(&x, &mut full, &mut ap);
        let mut r: Vec<f32> = b.iter().zip(&ap).map(|(b, a)| b - a).collect();
        let mut z: Vec<f32> = r.iter().zip(&self.diag).map(|(r, d)| r / d).collect();
        let mut p = z.clone();
        let mut rz: f64 = r.iter().zip(&z).map(|(a, b)| *a as f64 * *b as f64).sum();
        let rms = |r: &[f32]| (r.iter().map(|&v| v as f64 * v as f64).sum::<f64>() / m as f64).sqrt() as f32;
        let mut it = 0;
        while it < opts.max_iter && rms(&r) > opts.tol {
            self.apply_compact(&p, &mut full, &mut ap);
            let pap: f64 = p.iter().zip(&ap).map(|(a, b)| *a as f64 * *b as f64).sum();
            if pap <= 0.0 {
                break;
            }
            let alpha = (rz / pap) as f32;
            for k in 0..m {
                x[k] += alpha * p[k];
                r[k] -= alpha * ap[k];
            }
            for k in 0..m {
                z[k] = r[k] / self.diag[k];
            }
            let rz_new: f64 = r.iter().zip(&z).map(|(a, b)| *a as f64 * *b as f64).sum();
            let beta = (rz_new / rz) as f32;
            rz = rz_new;
            for k in 0..m {
                p[k] = z[k] + beta * p[k];
            }
            it += 1;
        }
        (x, it)
    }

    /// `A v` for a vector over the unknowns only (scattered into the box, the held pixels zero).
    fn apply_compact(&self, v: &[f32], full: &mut [f32], out: &mut [f32]) {
        for (k, &i) in self.unknown.iter().enumerate() {
            full[i as usize] = v[k];
        }
        self.apply(full, out);
        for &i in self.unknown {
            full[i as usize] = 0.0;
        }
    }
}

/// `v^T G v` for a symmetric 3x3 `g` stored xx, xy, xz, yy, yz, zz.
fn quad(g: &[f32; 6], v: &[f32; 3]) -> f32 {
    g[0] * v[0] * v[0] + g[3] * v[1] * v[1] + g[5] * v[2] * v[2] + 2.0 * (g[1] * v[0] * v[1] + g[2] * v[0] * v[2] + g[4] * v[1] * v[2])
}

/// `G v` for a symmetric 3x3 `g`.
fn sym_mul(g: &[f32; 6], v: &[f32; 3]) -> [f32; 3] {
    [g[0] * v[0] + g[1] * v[1] + g[2] * v[2], g[1] * v[0] + g[3] * v[1] + g[4] * v[2], g[2] * v[0] + g[4] * v[1] + g[5] * v[2]]
}

/// The inverse of a symmetric 3x3 matrix stored xx, xy, xz, yy, yz, zz (in f64; a singular one is returned as zeros).
fn inv3(m: [f64; 6]) -> [f32; 6] {
    let (a, b, c, d, e, f) = (m[0], m[1], m[2], m[3], m[4], m[5]);
    let (co00, co01, co02) = (d * f - e * e, c * e - b * f, b * e - c * d);
    let det = a * co00 + b * co01 + c * co02;
    if det.abs() < 1e-30 {
        return [0.0; 6];
    }
    let i = 1.0 / det;
    [(co00 * i) as f32, (co01 * i) as f32, (co02 * i) as f32, ((a * f - c * c) * i) as f32, ((b * c - a * e) * i) as f32, ((a * d - b * b) * i) as f32]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small deterministic picture: a smooth gradient with a little noise, so every window has a full-rank covariance.
    fn picture(w: u32, h: u32) -> RgbImage {
        let mut s = 99u32;
        RgbImage::from_fn(w, h, |x, y| {
            let mut n = || {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                ((s >> 16) & 0xff) as f32 / 255.0 * 12.0
            };
            image::Rgb([
                (60.0 + x as f32 * 6.0 + n()).clamp(0.0, 255.0) as u8,
                (90.0 + y as f32 * 5.0 + n()).clamp(0.0, 255.0) as u8,
                (140.0 + (x + y) as f32 * 2.0 + n()).clamp(0.0, 255.0) as u8,
            ])
        })
    }

    /// The dense matting Laplacian of a whole picture, built from the definition (the reference the matrix-free one is held to).
    fn dense_laplacian(img: &RgbImage, eps: f64) -> Vec<Vec<f64>> {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let n = w * h;
        let mut l = vec![vec![0.0f64; n]; n];
        let px = |i: usize| -> [f64; 3] {
            let p = img.get_pixel((i % w) as u32, (i / w) as u32).0;
            [p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0]
        };
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let idx: Vec<usize> = (y - 1..=y + 1).flat_map(|yy| (x - 1..=x + 1).map(move |xx| yy * w + xx)).collect();
                let mut mu = [0.0; 3];
                for &i in &idx {
                    for c in 0..3 {
                        mu[c] += px(i)[c] / 9.0;
                    }
                }
                let mut cov = [[0.0f64; 3]; 3];
                for &i in &idx {
                    for a in 0..3 {
                        for b in 0..3 {
                            cov[a][b] += (px(i)[a] - mu[a]) * (px(i)[b] - mu[b]) / 9.0;
                        }
                    }
                }
                for a in 0..3 {
                    cov[a][a] += eps / 9.0;
                }
                let g = inv3([cov[0][0], cov[0][1], cov[0][2], cov[1][1], cov[1][2], cov[2][2]]).map(|v| v as f64);
                for &i in &idx {
                    for &j in &idx {
                        let (a, b) = ([px(i)[0] - mu[0], px(i)[1] - mu[1], px(i)[2] - mu[2]], [px(j)[0] - mu[0], px(j)[1] - mu[1], px(j)[2] - mu[2]]);
                        let q = g[0] * a[0] * b[0] + g[3] * a[1] * b[1] + g[5] * a[2] * b[2] + g[1] * (a[0] * b[1] + a[1] * b[0]) + g[2] * (a[0] * b[2] + a[2] * b[0]) + g[4] * (a[1] * b[2] + a[2] * b[1]);
                        l[i][j] += (i == j) as u8 as f64 - (1.0 + q) / 9.0;
                    }
                }
            }
        }
        l
    }

    fn gauss(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Vec<f64> {
        let n = b.len();
        for c in 0..n {
            let p = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs())).unwrap();
            a.swap(c, p);
            b.swap(c, p);
            for r in c + 1..n {
                let f = a[r][c] / a[c][c];
                for k in c..n {
                    a[r][k] -= f * a[c][k];
                }
                b[r] -= f * b[c];
            }
        }
        let mut x = vec![0.0; n];
        for r in (0..n).rev() {
            x[r] = (b[r] - (r + 1..n).map(|k| a[r][k] * x[k]).sum::<f64>()) / a[r][r];
        }
        x
    }

    /// A trimap with a vertical band of unknowns in the middle, sky on the left, not sky on the right.
    fn band(w: usize, h: usize, x0: usize, x1: usize) -> Vec<u8> {
        (0..w * h).map(|i| { let x = i % w; if x < x0 { SKY } else if x >= x1 { NOT_SKY } else { UNKNOWN } }).collect()
    }

    #[test]
    fn the_matrix_free_laplacian_is_the_dense_one() {
        let (w, h) = (12usize, 10usize);
        let img = picture(w as u32, h as u32);
        let trimap = band(w, h, 4, 8);
        let dense = dense_laplacian(&img, 1e-5);
        let planes = planes_of(&img);
        // the unknown pixels and a random-ish vector over the whole picture
        let un: Vec<u32> = (0..w * h).filter(|&i| trimap[i] == UNKNOWN && i / w >= 2 && i / w < h - 2).map(|i| i as u32).collect();
        let is_u: Vec<bool> = (0..w * h).map(|i| un.contains(&(i as u32))).collect();
        let lap = Laplacian::new(&planes, w, h, &un, &is_u, 1e-5);
        let p: Vec<f32> = (0..w * h).map(|i| ((i * 37 % 101) as f32) / 100.0).collect();
        let mut got = vec![0.0f32; un.len()];
        lap.apply(&p, &mut got);
        for (k, &i) in un.iter().enumerate() {
            let want: f64 = (0..w * h).map(|j| dense[i as usize][j] * p[j] as f64).sum();
            assert!((got[k] as f64 - want).abs() < 2e-3, "pixel {i}: matrix-free {} dense {}", got[k], want);
        }
    }

    #[test]
    fn the_solver_agrees_with_a_dense_solve() {
        let (w, h) = (16usize, 12usize);
        let img = picture(w as u32, h as u32);
        let trimap = band(w, h, 6, 10);
        // restrict to interior rows so the dense Laplacian (built from interior windows) matches the box's
        let mut t = trimap.clone();
        for i in 0..w * h {
            if i / w < 3 || i / w >= h - 3 {
                t[i] = if i % w < 8 { SKY } else { NOT_SKY };
            }
        }
        let (alpha, stats) = solve(&img, &t, None, &Options { tol: 1e-7, ..Options::default() });
        assert_eq!(stats.pieces, 1);
        // the dense reference: L_UU x = - L_UK a_K on the same unknowns, over the same box (the piece's box is the whole picture here)
        let un: Vec<usize> = (0..w * h).filter(|&i| t[i] == UNKNOWN).collect();
        let dense = dense_laplacian(&img, 1e-5);
        let a_k: Vec<f64> = (0..w * h).map(|i| if t[i] == SKY { 1.0 } else { 0.0 }).collect();
        let a: Vec<Vec<f64>> = un.iter().map(|&i| un.iter().map(|&j| dense[i][j]).collect()).collect();
        let b: Vec<f64> = un.iter().map(|&i| -(0..w * h).filter(|&j| t[j] != UNKNOWN).map(|j| dense[i][j] * a_k[j]).sum::<f64>()).collect();
        let want = gauss(a, b);
        for (k, &i) in un.iter().enumerate() {
            let w_ = want[k].clamp(0.0, 1.0) as f32;
            assert!((alpha.v[i] - w_).abs() < 0.02, "pixel {i}: solver {} dense {}", alpha.v[i], w_);
        }
    }

    #[test]
    fn a_thin_dark_twig_over_a_gradient_sky_is_kept_thin_and_the_sky_stays_clean() {
        // sky: a slow blue gradient; a 2 px dark twig runs diagonally; the trimap marks a band 12 px wide around the twig unknown
        let (w, h) = (96usize, 96usize);
        let truth = |x: usize, y: usize| -> f32 {
            let d = ((x as f32 - y as f32).abs()) / std::f32::consts::SQRT_2; // distance to the diagonal
            if d < 1.0 { 0.0 } else if d < 2.0 { d - 1.0 } else { 1.0 } // alpha of the sky: 0 on the twig, soft edge, 1 elsewhere
        };
        // a little sensor noise (a noise-free gradient has windows with no colour variation to hold a blend to: the Laplacian is nearly null)
        let mut seed = 7u32;
        let img = RgbImage::from_fn(w as u32, h as u32, |x, y| {
            let a = truth(x as usize, y as usize);
            let sky = [110.0 + x as f32 * 0.4, 160.0 + y as f32 * 0.3, 235.0];
            let twig = [45.0, 38.0, 30.0];
            image::Rgb([0, 1, 2].map(|c| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = ((seed >> 16) & 0xff) as f32 / 255.0 * 4.0 - 2.0;
                (sky[c] * a + twig[c] * (1.0 - a) + noise).round().clamp(0.0, 255.0) as u8
            }))
        });
        // the twig is held, the sky 3 px out is held, and the soft edge between is what the solve decides
        let trimap: Vec<u8> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let d = ((x as f32 - y as f32).abs()) / std::f32::consts::SQRT_2;
                if d <= 0.6 { NOT_SKY } else if d >= 3.0 { SKY } else { UNKNOWN }
            })
            .collect();
        let (alpha, stats) = solve(&img, &trimap, None, &Options::default());
        assert!(stats.unknown > 150);
        let unknown: Vec<usize> = (0..w * h).filter(|&i| trimap[i] == UNKNOWN).collect();
        let err = unknown.iter().map(|&i| (alpha.v[i] - truth(i % w, i / w)).abs()).sum::<f32>() / unknown.len() as f32;
        assert!(err <= 0.12, "the soft edge of the twig comes out close to the truth: mean error {err}");
        // the twig stays thin: no unknown pixel two or more pixels from the line is mostly twig
        let fat = unknown.iter().filter(|&&i| { let d = (((i % w) as f32 - (i / w) as f32).abs()) / std::f32::consts::SQRT_2; d >= 2.0 && alpha.v[i] < 0.5 }).count();
        assert!(fat <= 3, "the twig is not fattened: {fat} pixels");
    }

    #[test]
    fn a_split_solve_matches_the_unsplit_one_within_one_percent() {
        let (w, h) = (160usize, 240usize);
        let img = picture(w as u32, h as u32);
        // a band of unknowns 30 px wide down the picture: one piece, 240 rows tall
        let trimap = band(w, h, 65, 95);
        let whole = solve(&img, &trimap, None, &Options { tol: 1e-6, ..Options::default() });
        assert!(!whole.1.split);
        // a box cap that forces two sub-boxes, 48 px overlapping (more than the band is wide)
        let split = solve(&img, &trimap, None, &Options { tol: 1e-6, max_box: 8800, overlap: 48, ..Options::default() });
        assert!(split.1.split && split.1.pieces >= 2, "the band was split: {:?}", split.1);
        let diffs: Vec<f32> = (0..w * h).filter(|&i| trimap[i] == UNKNOWN).map(|i| (whole.0.v[i] - split.0.v[i]).abs()).collect();
        let worst = diffs.iter().cloned().fold(0.0f32, f32::max);
        let mean = diffs.iter().sum::<f32>() / diffs.len() as f32;
        assert!(worst <= 0.01, "the split solve differs from the unsplit one by {worst} at most ({mean} on average)");
    }

    #[test]
    fn a_bands_width_is_twice_its_depth_from_the_held_pixels() {
        let (w, h) = (80usize, 60usize);
        let trimap = band(w, h, 30, 50); // 20 px wide
        let members: Vec<u32> = (0..w * h).filter(|&i| trimap[i] == UNKNOWN).map(|i| i as u32).collect();
        let width = band_width(&members, &trimap, (w, h));
        assert!((width - 20.0).abs() <= 2.5, "a 20 px band is measured as {width}");
    }

    /// The sky around a lone tree, where the model is unsure (it says 0.5 over the open sky, 0.35 on the twigs): the hybrid trimap holds the
    /// open sky as sky (the trial's p > 0.9 left all of it unknown, and an unknown sky floats), and the solve fills it, twigs kept thin.
    #[test]
    fn the_open_sky_around_a_lone_tree_is_held_and_filled_though_the_model_is_unsure() {
        use crate::refine::{colour_key, SKY_KEY_SIGMA};
        let (w, h) = (160usize, 160usize);
        let mut seed = 5u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 16) & 0xff) as f32 / 255.0 * 4.0 - 2.0
        };
        // a trunk up the middle and four twigs: dark pixels on a bright sky
        let twig = |x: usize, y: usize| -> bool {
            let (fx, fy) = (x as f32, y as f32);
            (fx - 80.0).abs() < 3.0
                || ((fx - 80.0) - 0.6 * (120.0 - fy)).abs() < 1.2 && fy < 120.0 && fy > 30.0
                || ((fx - 80.0) + 0.6 * (120.0 - fy)).abs() < 1.2 && fy < 120.0 && fy > 30.0
                || ((fx - 80.0) - 1.4 * (90.0 - fy)).abs() < 1.0 && fy < 90.0 && fy > 20.0
                || ((fx - 80.0) + 1.4 * (90.0 - fy)).abs() < 1.0 && fy < 90.0 && fy > 20.0
        };
        let img = RgbImage::from_fn(w as u32, h as u32, |x, y| {
            let base = if twig(x as usize, y as usize) { [70.0, 60.0, 50.0] } else { [226.0, 230.0, 238.0] };
            image::Rgb([0, 1, 2].map(|c| (base[c] + noise()).clamp(0.0, 255.0) as u8))
        });
        let p = Map { w, h, v: (0..w * h).map(|i| if twig(i % w, i / w) { 0.35 } else { 0.5 }).collect() };
        let key = colour_key(&img, &p, 16, SKY_KEY_SIGMA);
        let trimap = hybrid_trimap(&key, &p, 3);
        let sky_share = trimap.iter().filter(|&&t| t == SKY).count() as f32 / (w * h) as f32;
        assert!(sky_share > 0.4, "the open sky is held as sky: {sky_share} of the frame");
        let (alpha, _) = solve(&img, &trimap, Some(&key), &Options::default());
        let open: Vec<usize> = (0..w * h).filter(|&i| !twig(i % w, i / w) && (i % w).abs_diff(80) > 6).collect();
        let fill = open.iter().map(|&i| alpha.v[i]).sum::<f32>() / open.len() as f32;
        assert!(fill >= 0.95, "the open sky comes out as sky after the solve: {fill}");
        let trunk: Vec<usize> = (0..w * h).filter(|&i| (i % w).abs_diff(80) < 2 && (45..110).contains(&(i / w))).collect();
        let trunk_alpha = trunk.iter().map(|&i| alpha.v[i]).sum::<f32>() / trunk.len() as f32;
        assert!(trunk_alpha <= 0.1, "the trunk stays out of the sky: {trunk_alpha}");
    }

    #[test]
    fn the_hybrid_trimap_holds_what_both_are_sure_of() {
        let (w, h) = (20usize, 8usize);
        let key = Map { w, h, v: (0..w * h).map(|i| if i % w < 8 { 1.0 } else if i % w < 12 { 0.5 } else { 0.0 }).collect() };
        let p = Map { w, h, v: (0..w * h).map(|i| if i % w < 12 { 1.0 } else { 0.0 }).collect() };
        let t = hybrid_trimap(&key, &p, 1);
        assert_eq!(t[3 * w + 2], SKY);
        assert_eq!(t[3 * w + 9], UNKNOWN, "where the key is unsure");
        assert_eq!(t[3 * w + 17], NOT_SKY);
        assert_eq!(t[3 * w + 7], UNKNOWN, "next to the unsure band, eroded by 1");
    }
}
