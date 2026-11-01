//! Edge refinement without a model: the guided filter (He, Sun and Tang,
//! "Guided Image Filtering", 2010/2013), colour-guided, in its "fast" form.
//!
//! A segmentation model sees the photo at ~512 px and returns a mask at a
//! fraction of that, so its edges are soft and in the wrong place by up to
//! a few model pixels (tens of photo pixels). The guided filter fits, in
//! every small window, the mask as a linear function of the photo's RGB
//! (`q = a . I + b`), so the refined mask's edges follow the photo's edges:
//! a leaf's outline against the sky, a strand of hair.
//!
//! Fast form: the coefficients `a`, `b` are computed on the photo shrunk to
//! a working size, then upsampled and applied to the full-resolution photo.
//! Edges come out at full resolution because the last step reads the
//! full-resolution pixels; only the smoothness of `a`, `b` is coarse.

use image::{imageops, RgbImage};

use crate::segment::Map;

/// The mean over a `(2r+1)` square window at every pixel, the window clipped
/// to the image (so the edges average fewer pixels, not zeros).
pub fn box_mean(src: &Map, r: usize) -> Map {
    let (w, h) = (src.w, src.h);
    let mut tmp = vec![0f32; w * h];
    // Horizontal pass: running sums in f64 so long rows don't drift.
    for y in 0..h {
        let row = &src.v[y * w..(y + 1) * w];
        let mut prefix = vec![0f64; w + 1];
        for x in 0..w {
            prefix[x + 1] = prefix[x] + row[x] as f64;
        }
        for x in 0..w {
            let lo = x.saturating_sub(r);
            let hi = (x + r + 1).min(w);
            tmp[y * w + x] = ((prefix[hi] - prefix[lo]) / (hi - lo) as f64) as f32;
        }
    }
    let mut out = vec![0f32; w * h];
    let mut prefix = vec![0f64; h + 1];
    for x in 0..w {
        for y in 0..h {
            prefix[y + 1] = prefix[y] + tmp[y * w + x] as f64;
        }
        for y in 0..h {
            let lo = y.saturating_sub(r);
            let hi = (y + r + 1).min(h);
            out[y * w + x] = ((prefix[hi] - prefix[lo]) / (hi - lo) as f64) as f32;
        }
    }
    Map { w, h, v: out }
}

/// Bilinear resize with pixel centres aligned (pixel `i` of the output
/// samples the input at `(i + 0.5) * in / out - 0.5`), clamped at the edges.
pub fn resize_bilinear(src: &Map, w: usize, h: usize) -> Map {
    if src.w == 0 || src.h == 0 || w == 0 || h == 0 {
        return Map::new(w, h, 0.0);
    }
    let sx = src.w as f32 / w as f32;
    let sy = src.h as f32 / h as f32;
    let mut v = vec![0f32; w * h];
    let xs: Vec<(usize, usize, f32)> = (0..w)
        .map(|x| {
            let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (src.w - 1) as f32);
            let x0 = fx.floor() as usize;
            (x0, (x0 + 1).min(src.w - 1), fx - x0 as f32)
        })
        .collect();
    for y in 0..h {
        let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (src.h - 1) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(src.h - 1);
        let ty = fy - y0 as f32;
        let (r0, r1) = (&src.v[y0 * src.w..(y0 + 1) * src.w], &src.v[y1 * src.w..(y1 + 1) * src.w]);
        for (x, &(x0, x1, tx)) in xs.iter().enumerate() {
            let top = r0[x0] + (r0[x1] - r0[x0]) * tx;
            let bot = r1[x0] + (r1[x1] - r1[x0]) * tx;
            v[y * w + x] = top + (bot - top) * ty;
        }
    }
    Map { w, h, v }
}

/// The three channels of an RGB image as 0..1 maps.
pub fn rgb_planes(img: &RgbImage) -> [Map; 3] {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut p = [Map::new(w, h, 0.0), Map::new(w, h, 0.0), Map::new(w, h, 0.0)];
    for (i, px) in img.pixels().enumerate() {
        for c in 0..3 {
            p[c].v[i] = px.0[c] as f32 / 255.0;
        }
    }
    p
}

/// Guided-filter settings. `radius` is in working-size pixels; `eps` is the
/// regularisation (on 0..1 RGB: ~1e-4 follows fine edges closely, ~1e-2
/// only strong ones); `work_long` is the long side of the working size the
/// coefficients are computed at.
#[derive(Debug, Clone, Copy)]
pub struct Guided {
    pub radius: usize,
    pub eps: f32,
    pub work_long: u32,
}

impl Default for Guided {
    fn default() -> Self {
        Guided { radius: 8, eps: 1e-3, work_long: 2048 }
    }
}

/// The colour guided filter's coefficients for mask `p`, guided by `i`
/// (both the same size): per pixel `a` (3) and `b`, already box-averaged,
/// so the output is `a . I + b`.
pub fn guided_coeffs(i: &[Map; 3], p: &Map, r: usize, eps: f32) -> ([Map; 3], Map) {
    let (w, h) = (p.w, p.h);
    let n = w * h;
    let mul = |a: &Map, b: &Map| Map { w, h, v: a.v.iter().zip(&b.v).map(|(x, y)| x * y).collect() };
    let mi: Vec<Map> = i.iter().map(|c| box_mean(c, r)).collect();
    let mp = box_mean(p, r);
    let mip: Vec<Map> = i.iter().map(|c| box_mean(&mul(c, p), r)).collect();
    // var(I) as a symmetric 3x3: rr, rg, rb, gg, gb, bb.
    let pairs = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
    let var: Vec<Map> = pairs.iter().map(|&(a, b)| box_mean(&mul(&i[a], &i[b]), r)).collect();
    let mut a = [Map::new(w, h, 0.0), Map::new(w, h, 0.0), Map::new(w, h, 0.0)];
    let mut b = Map::new(w, h, 0.0);
    for k in 0..n {
        let m = [mi[0].v[k], mi[1].v[k], mi[2].v[k]];
        let cov = [mip[0].v[k] - m[0] * mp.v[k], mip[1].v[k] - m[1] * mp.v[k], mip[2].v[k] - m[2] * mp.v[k]];
        let s = |idx: usize, x: usize, y: usize| var[idx].v[k] - m[x] * m[y];
        // Sigma + eps*U, in f64 for the inverse.
        let (rr, rg, rb, gg, gb, bb) = (
            (s(0, 0, 0) + eps) as f64,
            s(1, 0, 1) as f64,
            s(2, 0, 2) as f64,
            (s(3, 1, 1) + eps) as f64,
            s(4, 1, 2) as f64,
            (s(5, 2, 2) + eps) as f64,
        );
        let inv = [gg * bb - gb * gb, gb * rb - rg * bb, rg * gb - gg * rb, rr * bb - rb * rb, rg * rb - rr * gb, rr * gg - rg * rg];
        let det = rr * inv[0] + rg * inv[1] + rb * inv[2];
        let (c0, c1, c2) = (cov[0] as f64, cov[1] as f64, cov[2] as f64);
        let ak = [
            (c0 * inv[0] + c1 * inv[1] + c2 * inv[2]) / det,
            (c0 * inv[1] + c1 * inv[3] + c2 * inv[4]) / det,
            (c0 * inv[2] + c1 * inv[4] + c2 * inv[5]) / det,
        ];
        for c in 0..3 {
            a[c].v[k] = ak[c] as f32;
        }
        b.v[k] = mp.v[k] - (ak[0] * m[0] as f64 + ak[1] * m[1] as f64 + ak[2] * m[2] as f64) as f32;
    }
    ([box_mean(&a[0], r), box_mean(&a[1], r), box_mean(&a[2], r)], box_mean(&b, r))
}

/// The guided filter at one size: `p` refined against `img` (same size).
pub fn guided_filter(img: &RgbImage, p: &Map, r: usize, eps: f32) -> Map {
    let i = rgb_planes(img);
    let (a, b) = guided_coeffs(&i, p, r, eps);
    apply(&i, &a, &b)
}

fn apply(i: &[Map; 3], a: &[Map; 3], b: &Map) -> Map {
    let v = (0..b.v.len()).map(|k| (a[0].v[k] * i[0].v[k] + a[1].v[k] * i[1].v[k] + a[2].v[k] * i[2].v[k] + b.v[k]).clamp(0.0, 1.0)).collect();
    Map { w: b.w, h: b.h, v }
}

/// The floor under a colour channel when the key compares colours as ratios (so black does not blow the logarithm up).
const KEY_EPS: f32 = 0.03;

/// A colour key inside a mask, for a region of one even colour (a sky): each
/// pixel keeps its mask value in proportion to how close its colour is to the
/// local sky colour, falling off as a Gaussian of the distance between the two
/// colours' logarithms (`ln(c + 0.03)` per channel, so the distance is a
/// RATIO: 0.35 is about 40 % per channel) with spread `sigma`.
///
/// The local sky colour is a weighted mean over a `(2 radius + 1)` window.
/// A model's sky mask often covers branches and leaves too, so a plain
/// mask-weighted mean is a sky-and-branch grey that matches neither; instead
/// the first estimate weights each pixel by its mask value squared times its
/// brightness relative to the local sky (luma over the local mask-weighted
/// mean luma, clipped at 1.5, to the fourth), and two re-estimates weight by
/// mask squared times the key so far (spread `2 sigma`, then `sigma`), which
/// settles on the sky's colour.
///
/// #176: the first version used the absolute luma to the fourth power, an
/// absolute 0.01 floor on the window's weight and a distance in plain RGB. On
/// a sky darker than about 0.3 the weights fell under the floor, the key found
/// no sky colour and returned the mask unchanged: a deep-blue day sky, dusk,
/// night. Relative brightness and a ratio distance make it independent of
/// exposure (held-out study: docs/design/masking-trial.md, "The sky key on held-out
/// skies").
///
/// This is what the guided filter can't do: where the model says "all sky"
/// over a patch that has twigs or leaves in it, the mask is flat, so there is
/// no edge to move; the key removes what isn't sky-coloured. It only ever
/// LOWERS the mask (it multiplies it), so it cannot bring back sky the model
/// missed. Where the window holds too little weight the mask is kept as is.
pub fn colour_key(img: &RgbImage, p: &Map, radius: usize, sigma: f32) -> Map {
    let (w, h) = (p.w, p.h);
    let planes = rgb_planes(img);
    let logs: [Vec<f32>; 3] = [0, 1, 2].map(|c| planes[c].v.iter().map(|&x| (x + KEY_EPS).ln()).collect());
    let luma: Vec<f32> = (0..w * h).map(|k| 0.299 * planes[0].v[k] + 0.587 * planes[1].v[k] + 0.114 * planes[2].v[k]).collect();
    let reference = |weight: &[f32]| -> (Map, [Map; 3]) {
        let mw = box_mean(&Map { w, h, v: weight.to_vec() }, radius);
        let refs = [0, 1, 2].map(|c| box_mean(&Map { w, h, v: planes[c].v.iter().zip(weight).map(|(a, b)| a * b).collect() }, radius));
        (mw, refs)
    };
    let key = |mw: &Map, refs: &[Map; 3], s: f32| -> Vec<Option<f32>> {
        (0..w * h)
            .map(|k| {
                if mw.v[k] < KEY_FLOOR {
                    return None;
                }
                let d2: f32 = (0..3).map(|c| (logs[c][k] - (refs[c].v[k] / mw.v[k] + KEY_EPS).ln()).powi(2)).sum();
                Some((-d2 / (2.0 * s * s)).exp())
            })
            .collect()
    };
    // First estimate: mask^2 times the brightness relative to the local sky, to the fourth.
    let p2: Vec<f32> = p.v.iter().map(|&x| x * x).collect();
    let lref = {
        let num = box_mean(&Map { w, h, v: luma.iter().zip(&p2).map(|(l, q)| l * q).collect() }, radius);
        let den = box_mean(&Map { w, h, v: p2.clone() }, radius);
        (0..w * h).map(|k| (num.v[k] / den.v[k].max(1e-6)).max(1e-3)).collect::<Vec<f32>>()
    };
    let mut weight: Vec<f32> = (0..w * h).map(|k| p2[k] * (luma[k] / lref[k]).clamp(0.0, 1.5).powi(4)).collect();
    for s in [2.0 * sigma, sigma] {
        let (mw, refs) = reference(&weight);
        let keyed = key(&mw, &refs, s);
        weight = (0..w * h).map(|k| p2[k] * keyed[k].unwrap_or(0.0)).collect();
    }
    let (mw, refs) = reference(&weight);
    let keyed = key(&mw, &refs, sigma);
    Map { w, h, v: (0..w * h).map(|k| keyed[k].map_or(p.v[k], |kv| p.v[k] * kv)).collect() }
}

/// The window's mean weight under which the key has found no sky colour and keeps the mask as is.
const KEY_FLOOR: f32 = 1e-4;

/// The working size for a `w` x `h` photo: long side `long` (never larger
/// than the photo).
pub fn work_size(w: u32, h: u32, long: u32) -> (u32, u32) {
    let s = (long as f32 / w.max(h) as f32).min(1.0);
    (((w as f32 * s).round() as u32).max(1), ((h as f32 * s).round() as u32).max(1))
}

/// Precomputed fast-guided-filter state for one photo: the working-size
/// guide, so several masks of the same photo share the shrink.
pub struct Guide {
    pub work: RgbImage,
    planes: [Map; 3],
    pub settings: Guided,
}

impl Guide {
    pub fn new(full: &RgbImage, settings: Guided) -> Self {
        let (w, h) = work_size(full.width(), full.height(), settings.work_long);
        let work = if (w, h) == full.dimensions() { full.clone() } else { imageops::resize(full, w, h, imageops::FilterType::Triangle) };
        let planes = rgb_planes(&work);
        Guide { work, planes, settings }
    }

    /// The coefficients for mask `p` (any size; resampled to the working
    /// size first).
    pub fn coeffs(&self, p: &Map) -> ([Map; 3], Map) {
        let (w, h) = (self.work.width() as usize, self.work.height() as usize);
        let p = if (p.w, p.h) == (w, h) { p.clone() } else { resize_bilinear(p, w, h) };
        guided_coeffs(&self.planes, &p, self.settings.radius, self.settings.eps)
    }

    /// The refined mask at the working size.
    pub fn apply_work(&self, coeffs: &([Map; 3], Map)) -> Map {
        apply(&self.planes, &coeffs.0, &coeffs.1)
    }

    /// The refined mask over the window `(x0, y0, cw, ch)` of `full` (the
    /// full-resolution photo this guide was made from), at full resolution.
    /// The window can be the whole photo; a crop needs only its own pixels.
    pub fn apply_window(&self, coeffs: &([Map; 3], Map), full: &RgbImage, x0: u32, y0: u32, cw: u32, ch: u32) -> Map {
        let (a, b) = coeffs;
        let (fw, fh) = (full.width() as f32, full.height() as f32);
        let (ww, wh) = (b.w as f32, b.h as f32);
        let mut out = Map::new(cw as usize, ch as usize, 0.0);
        let sample = |m: &Map, fx: f32, fy: f32| {
            let fx = fx.clamp(0.0, (m.w - 1) as f32);
            let fy = fy.clamp(0.0, (m.h - 1) as f32);
            let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
            let (x1, y1) = ((x0 + 1).min(m.w - 1), (y0 + 1).min(m.h - 1));
            let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
            let top = m.at(x0, y0) + (m.at(x1, y0) - m.at(x0, y0)) * tx;
            let bot = m.at(x0, y1) + (m.at(x1, y1) - m.at(x0, y1)) * tx;
            top + (bot - top) * ty
        };
        for y in 0..ch {
            let fy = ((y0 + y) as f32 + 0.5) * wh / fh - 0.5;
            for x in 0..cw {
                let fx = ((x0 + x) as f32 + 0.5) * ww / fw - 0.5;
                let px = full.get_pixel(x0 + x, y0 + y).0;
                let q = sample(&a[0], fx, fy) * px[0] as f32 / 255.0
                    + sample(&a[1], fx, fy) * px[1] as f32 / 255.0
                    + sample(&a[2], fx, fy) * px[2] as f32 / 255.0
                    + sample(b, fx, fy);
                out.v[(y * cw + x) as usize] = q.clamp(0.0, 1.0);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_mean_averages_the_clipped_window() {
        let m = Map { w: 4, h: 1, v: vec![0.0, 4.0, 8.0, 12.0] };
        let b = box_mean(&m, 1);
        // x=0: (0+4)/2, x=1: (0+4+8)/3, x=3: (8+12)/2
        assert_eq!(b.v, vec![2.0, 4.0, 8.0, 10.0]);
        let c = Map::new(7, 5, 0.25);
        assert!(box_mean(&c, 3).v.iter().all(|&x| (x - 0.25).abs() < 1e-7), "a constant stays constant");
    }

    #[test]
    fn bilinear_resize_aligns_pixel_centres() {
        let m = Map { w: 2, h: 1, v: vec![0.0, 1.0] };
        let r = resize_bilinear(&m, 4, 1);
        // Output centres at input x = -0.25, 0.25, 0.75, 1.25 -> clamped.
        let want = [0.0, 0.25, 0.75, 1.0];
        for (g, w) in r.v.iter().zip(want) {
            assert!((g - w).abs() < 1e-6, "{:?}", r.v);
        }
    }

    /// A photo with a vertical edge between columns `edge - 1` and `edge`:
    /// sky blue on the left, leaf green on the right.
    fn edge_photo(w: u32, h: u32, edge: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, _| if x < edge { image::Rgb([60, 110, 200]) } else { image::Rgb([90, 200, 60]) })
    }

    /// A soft mask as a low-resolution model gives it: a linear ramp from 0
    /// to 1, `width` px wide, centred at `centre` (in this map's pixels).
    fn ramp(w: usize, h: usize, centre: f32, width: f32) -> Map {
        let v = (0..h).flat_map(|_| (0..w).map(move |x| ((x as f32 + 0.5 - centre) / width + 0.5).clamp(0.0, 1.0))).collect();
        Map { w, h, v }
    }

    /// The column after which a row of `m` rises most, and by how much.
    fn biggest_step(m: &Map, row: usize) -> (usize, f32) {
        let r = &m.v[row * m.w..(row + 1) * m.w];
        (0..m.w - 1).map(|x| (x, r[x + 1] - r[x])).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap()
    }

    #[test]
    fn guided_filter_snaps_a_soft_misplaced_edge_to_the_photo_edge() {
        let img = edge_photo(128, 16, 50);
        // The mask's ramp is 16 px wide and centred 3 px right of the edge.
        let p = ramp(128, 16, 53.0, 16.0);
        let (_, step_in) = biggest_step(&p, 8);
        assert!(step_in < 0.07, "the input has no sharp step: {step_in}");
        let q = guided_filter(&img, &p, 12, 1e-4);
        let (x, step) = biggest_step(&q, 8);
        assert_eq!(x, 49, "the refined mask's step sits on the photo's edge (49 -> 50)");
        assert!(step > 0.35, "and is sharp: {step}");
        assert!(q.at(10, 8) < 0.02 && q.at(118, 8) > 0.98, "{} {}", q.at(10, 8), q.at(118, 8));
    }

    /// Sky with a 2 px dark twig across it, and a mask that says "all sky"
    /// (as a low-resolution model does): the guided filter has no edge in
    /// the mask to move, the colour key removes the twig.
    #[test]
    fn colour_key_removes_a_twig_the_mask_calls_sky() {
        let img = RgbImage::from_fn(64, 64, |x, _| if x == 30 || x == 31 { image::Rgb([70, 60, 50]) } else { image::Rgb([200, 215, 235]) });
        let p = Map::new(64, 64, 1.0);
        let gf = guided_filter(&img, &p, 8, 1e-4);
        assert!(gf.at(30, 32) > 0.9, "the guided filter keeps the twig: {}", gf.at(30, 32));
        let k = colour_key(&img, &p, 12, 0.1);
        assert!(k.at(30, 32) < 0.05 && k.at(31, 10) < 0.05, "twig keyed out: {} {}", k.at(30, 32), k.at(31, 10));
        assert!(k.at(10, 32) > 0.9 && k.at(50, 5) > 0.9, "sky kept: {} {}", k.at(10, 32), k.at(50, 5));
        // Where the window holds too little of the mask, it is kept as is.
        let p2 = Map::new(64, 64, 0.005);
        assert_eq!(colour_key(&img, &p2, 4, 0.1).at(30, 32), 0.005);
    }

    /// #176: the same twig at three exposures. The first key returned the mask unchanged on a sky below ~0.3 (its weights fell
    /// under an absolute floor); the relative key removes the twig at any exposure and keeps the sky.
    #[test]
    fn colour_key_works_at_any_exposure() {
        // Down to a sky at about 0.1 of full scale (a dusk sky). Under about 0.03 (code value 8) the 0.03 floor on the colours makes the key soft: that is noise level.
        for scale in [1.0f32, 0.5, 0.25, 0.1] {
            let sky = [200.0 * scale, 215.0 * scale, 235.0 * scale].map(|v| v.round() as u8);
            let twig = [70.0 * scale, 60.0 * scale, 50.0 * scale].map(|v| v.round() as u8);
            let img = RgbImage::from_fn(64, 64, |x, _| if x == 30 || x == 31 { image::Rgb(twig) } else { image::Rgb(sky) });
            let k = colour_key(&img, &Map::new(64, 64, 1.0), 12, 0.35);
            assert!(k.at(30, 32) < 0.1 && k.at(31, 10) < 0.1, "scale {scale}: twig keyed out: {} {}", k.at(30, 32), k.at(31, 10));
            assert!(k.at(10, 32) > 0.9 && k.at(50, 5) > 0.9, "scale {scale}: sky kept: {} {}", k.at(10, 32), k.at(50, 5));
        }
    }

    /// A sky with a slow gradient (dusk) and a twig: the gradient stays, the twig goes.
    #[test]
    fn colour_key_keeps_a_gradient_sky() {
        let img = RgbImage::from_fn(96, 64, |x, y| if x == 40 || x == 41 { image::Rgb([20, 15, 12]) } else { image::Rgb([60 + (y as u8) / 2, 70 + (y as u8) / 2, 110 + (y as u8) / 2]) });
        let k = colour_key(&img, &Map::new(96, 64, 1.0), 16, 0.35);
        assert!(k.at(40, 30) < 0.1, "twig out: {}", k.at(40, 30));
        assert!(k.at(10, 5) > 0.9 && k.at(80, 60) > 0.9, "gradient kept: {} {}", k.at(10, 5), k.at(80, 60));
    }

    #[test]
    fn resize_of_an_empty_map_does_not_panic() {
        assert_eq!(resize_bilinear(&Map::new(0, 0, 0.0), 4, 4).v, vec![0.0; 16]);
        assert!(resize_bilinear(&Map::new(2, 2, 1.0), 0, 3).v.is_empty());
    }

    #[test]
    fn fast_guided_filter_puts_the_edge_at_full_resolution() {
        // Full photo 512 px wide, edge between 201 and 202; working size 128
        // (1/4); the mask at 1/16 (32 px), its ramp 2 px wide, centred half
        // a mask pixel right of the edge (12.625 + 0.5).
        let full = edge_photo(512, 64, 202);
        let p_low = ramp(32, 4, 13.1, 2.0);
        let g = Guide::new(&full, Guided { radius: 8, eps: 1e-4, work_long: 128 });
        let c = g.coeffs(&p_low);
        let q = g.apply_window(&c, &full, 0, 0, 512, 64);
        let (x, step) = biggest_step(&q, 32);
        assert_eq!(x, 201, "step at the full-resolution edge, not at a working-size pixel boundary");
        assert!(step > 0.35, "sharp at full resolution: {step}");
        // A window gives exactly the whole frame's pixels (a crop needs only
        // its own pixels).
        let win = g.apply_window(&c, &full, 190, 20, 24, 10);
        for y in 0..10 {
            for x in 0..24 {
                assert_eq!(win.at(x, y), q.at(190 + x, 20 + y));
            }
        }
    }
}
