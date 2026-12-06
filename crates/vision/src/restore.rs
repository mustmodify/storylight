//! The mean restore (#933, Tech Lead's ruling 2026-11-22): the model's noise removal keeps its own level a little too low in the deep shadows
//! (red and green about 1.1 to 1.6 codes below the sensor's true mean on a high-ISO frame), so each tile gets its low-frequency level back:
//! `restored = out + G(in) - G(out)` per channel, in the LINEAR sensor domain (after the model's answer is back in sensor values), with `G` a wide
//! Gaussian, edges mirrored.
//!
//! `G(in)` is built from the SIGNED mosaic, not the demosaiced strip: Develop's demosaic floors every photosite at zero after the black level, which
//! puts the floor's own bias into the strip's mean (about +1 code in red and green and +5.7 in blue in these shadows, measured). The restore
//! aims at the sensor's true mean, so the shadows come out a little less blue than the original, which still carries the floor's bias until
//! #991 decides about the floor. If #991 moves Develop's floor after noise reduction, `G(in)` could come from the strip itself; nothing here is
//! built for that.
//!
//! HALO STUDY (#933, 2026-11-22): a plain restore spread what the model changed at a bright edge over its dark neighbours (a rim about 30 px wide
//! at full size and a green tint near clipped areas, measured on a night frame: the ring -7.3 codes, G/(R+B) 0.5348 against 0.5125 without Trained
//! denoise). [`restore_masked`] therefore gives no correction near bright pixels (-1.7 and 0.5140 with sigma 16; the model's own rim is -1.4).
//!
//! The black level is the one the decoder gives (one value), as the demosaic uses it; per-site levels are #991 check 4's question.

use crate::denoise::{mirror, TILE};

/// Where a tile's pixels come from in the frame, exactly as the tiler gathers them (the frame's right edge and the strip's bottom edge are
/// padded by reflection).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileMap {
    /// The tile's first column in the frame.
    pub x0: usize,
    /// The first row of the strip the tile's rows come from, in the frame.
    pub y0: usize,
    /// The frame's width.
    pub w: usize,
    /// How many rows the strip has (a tile row near the bottom has fewer than [`TILE`]).
    pub rows: usize,
}

impl TileMap {
    /// The frame photosite tile pixel `(tx, ty)` shows.
    pub fn src(&self, tx: usize, ty: usize) -> (usize, usize) {
        let sx = if self.x0 + tx < self.w { self.x0 + tx } else { mirror(self.x0 + tx, self.w) };
        let sy = if ty < self.rows { ty } else { mirror(ty, self.rows) };
        (sx, self.y0 + sy)
    }
}

/// A raw's mosaic as the sensor recorded it: integer samples, one black level and one range, the colour filter's red and blue sites.
pub struct Mosaic<'a> {
    pub data: &'a [u16],
    pub w: usize,
    pub h: usize,
    pub black: f32,
    pub inv_range: f32,
    /// The red site's (x, y) in a 2 x 2 cell, and the blue's; the other two are green.
    pub red: (usize, usize),
    pub blue: (usize, usize),
}

impl Mosaic<'_> {
    /// 0 red, 1 green, 2 blue, of the site at `(x, y)`.
    fn colour(&self, x: usize, y: usize) -> usize {
        match (x & 1, y & 1) {
            p if p == self.red => 0,
            p if p == self.blue => 2,
            _ => 1,
        }
    }

    /// The site's value as the demosaic normalises it but SIGNED: `(v - black) / (white - black)`.
    fn signed(&self, x: usize, y: usize) -> f32 {
        (self.data[y * self.w + x] as f32 - self.black) * self.inv_range
    }

    /// The mean of the signed values of every site of colour `c` (greens together) in `[x, y, w, h]`: the sensor's true mean there.
    pub fn true_mean(&self, rect: [usize; 4], c: usize) -> f64 {
        let (mut sum, mut n) = (0.0f64, 0usize);
        for y in rect[1]..rect[1] + rect[3] {
            for x in rect[0]..rect[0] + rect[2] {
                if self.colour(x, y) == c {
                    sum += self.signed(x, y) as f64;
                    n += 1;
                }
            }
        }
        sum / n.max(1) as f64
    }
}

/// `i` reflected into `0..n` for any `i` (the edge sample is not repeated), however far out.
fn reflect(i: isize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let period = 2 * (n as isize - 1);
    let m = i.rem_euclid(period);
    (if m < n as isize { m } else { period - m }) as usize
}

/// One box blur pass along rows (`stride` 1) or columns of a `w` x `h` plane, radius `r`, edges reflected.
fn box_pass(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize, rows: bool) {
    let (lines, n, line_stride, step) = if rows { (h, w, w, 1) } else { (w, h, 1, w) };
    let inv = 1.0 / (2 * r + 1) as f32;
    for l in 0..lines {
        let base = l * line_stride;
        let at = |i: isize| src[base + reflect(i, n) * step];
        let mut sum: f32 = (-(r as isize)..=r as isize).map(at).sum();
        for i in 0..n {
            dst[base + i * step] = sum * inv;
            sum += at((i + r + 1) as isize) - at(i as isize - r as isize);
        }
    }
}

/// A Gaussian of standard deviation `sigma` (pixels) as three box passes, edges mirrored.
pub fn gaussian(plane: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    // the widths of the three boxes (Kovesi): two sizes, `m` of the lower one
    let wl = {
        let v = ((12.0 * sigma * sigma / 3.0 + 1.0).sqrt()).floor() as usize;
        if v % 2 == 0 { v.saturating_sub(1).max(1) } else { v }
    };
    let wu = wl + 2;
    let m = ((12.0 * sigma * sigma - 3.0 * (wl * wl) as f32 - 12.0 * wl as f32 - 9.0) / (-4.0 * wl as f32 - 4.0)).round().clamp(0.0, 3.0) as usize;
    let mut a = plane.to_vec();
    let mut b = vec![0.0f32; plane.len()];
    for pass in 0..3 {
        let r = ((if pass < m { wl } else { wu }) - 1) / 2;
        box_pass(&a, &mut b, w, h, r, true);
        box_pass(&b, &mut a, w, h, r, false);
    }
    a
}

/// What the tile's low frequencies were before the model: per channel, in sensor units (no white balance), `TILE * TILE * 3` interleaved, and
/// how many photosites were left out as hot (one site far above its neighbours would tint a whole blob).
///
/// Each colour is gathered at half the tile's resolution (a 2 x 2 cell holds one red, one blue, two greens wherever it falls), blurred there
/// with `sigma / 2`, and brought back to the tile's grid bilinearly.
pub fn reference_levels(m: &Mosaic, map: &TileMap, sigma: f32) -> (Vec<f32>, usize) {
    let half = TILE / 2;
    let mut planes = vec![vec![0.0f32; half * half]; 3];
    let mut count = vec![vec![0u8; half * half]; 3];
    for ty in 0..TILE {
        for tx in 0..TILE {
            let (sx, sy) = map.src(tx, ty);
            let (c, cell) = (m.colour(sx, sy), (ty / 2) * half + tx / 2);
            planes[c][cell] += m.signed(sx, sy);
            count[c][cell] += 1;
        }
    }
    let mut hot = 0usize;
    for c in 0..3 {
        for (v, n) in planes[c].iter_mut().zip(&count[c]) {
            *v /= (*n).max(1) as f32;
        }
        hot += replace_hot(&mut planes[c], half, half);
    }
    let blurred: Vec<Vec<f32>> = planes.iter().map(|p| gaussian(p, half, half, (sigma / 2.0).max(0.5))).collect();
    let mut out = vec![0.0f32; TILE * TILE * 3];
    for ty in 0..TILE {
        let (y0, y1, fy) = bilinear(ty, half);
        for tx in 0..TILE {
            let (x0, x1, fx) = bilinear(tx, half);
            for c in 0..3 {
                let p = &blurred[c];
                let top = p[y0 * half + x0] * (1.0 - fx) + p[y0 * half + x1] * fx;
                let bottom = p[y1 * half + x0] * (1.0 - fx) + p[y1 * half + x1] * fx;
                out[(ty * TILE + tx) * 3 + c] = top * (1.0 - fy) + bottom * fy;
            }
        }
    }
    (out, hot)
}

/// The two plane cells tile pixel `t` sits between and the weight of the second (cell centres are at `2c + 0.5`).
fn bilinear(t: usize, half: usize) -> (usize, usize, f32) {
    let u = (t as f32 + 0.5) / 2.0 - 0.5;
    let i0 = u.floor().max(0.0) as usize;
    let f = (u - u.floor().max(0.0)).clamp(0.0, 1.0);
    (i0.min(half - 1), (i0 + 1).min(half - 1), if u < 0.0 { 0.0 } else { f })
}

/// Replace every cell more than eight robust standard deviations above the mean of its eight neighbours by that mean. Returns how many.
fn replace_hot(plane: &mut [f32], w: usize, h: usize) -> usize {
    let nb = |p: &[f32], x: usize, y: usize| -> f32 {
        let mut s = 0.0;
        for dy in [-1isize, 0, 1] {
            for dx in [-1isize, 0, 1] {
                if dx != 0 || dy != 0 {
                    s += p[reflect(y as isize + dy, h) * w + reflect(x as isize + dx, w)];
                }
            }
        }
        s / 8.0
    };
    let means: Vec<f32> = (0..w * h).map(|i| nb(plane, i % w, i / w)).collect();
    let mut dev: Vec<f32> = plane.iter().zip(&means).map(|(v, m)| (v - m).abs()).collect();
    let mid = dev.len() / 2;
    let median = *dev.select_nth_unstable_by(mid, |a, b| a.total_cmp(b)).1;
    let sigma = 1.4826 * median;
    if sigma <= 0.0 {
        return 0;
    }
    let mut n = 0;
    for i in 0..w * h {
        if plane[i] - means[i] > 8.0 * sigma {
            plane[i] = means[i];
            n += 1;
        }
    }
    n
}

/// Over this much of the range (white = 1, linear, AFTER the as-shot white balance: what the model was shown) a pixel is "bright" for the masked restore.
pub const BRIGHT: f32 = 0.5;
/// The masked restore's weights: the share of the Gaussian's weight that falls on bright pixels. Full correction at or under `W_FULL`, none at or over
/// `W_ZERO`, linear between (a bright edge 2 sigma away puts about 0.023 there: a correction is zero within about 2 sigma of one).
pub const W_FULL: f32 = 0.002;
pub const W_ZERO: f32 = 0.02;

/// [`restore`] with no correction near bright pixels: wherever `tile` (the model's input) or `out` is over [`BRIGHT`] in any channel, the model has
/// changed a pixel for reasons other than the dark level's bias, and a 32 px blur of that difference would spread it onto the neighbours as a
/// rim and a tint. `weight = 1` in the open dark, falling to 0 as the Gaussian's share of bright pixels goes from `W_FULL` to `W_ZERO`.
pub fn restore_masked(out: &[f32], tile: &[f32], reference: &[f32], sigma: f32, wb: [f32; 3]) -> Vec<f32> {
    let mut bright = vec![0.0f32; TILE * TILE];
    for (i, b) in bright.iter_mut().enumerate() {
        let hot = (0..3).any(|c| tile[i * 3 + c] * wb[c] > BRIGHT || out[i * 3 + c] * wb[c] > BRIGHT);
        *b = if hot { 1.0 } else { 0.0 };
    }
    let share = gaussian(&bright, TILE, TILE, sigma);
    let mut result = out.to_vec();
    let mut plane = vec![0.0f32; TILE * TILE];
    for c in 0..3 {
        for (i, v) in plane.iter_mut().enumerate() {
            *v = out[i * 3 + c];
        }
        let low = gaussian(&plane, TILE, TILE, sigma);
        for (i, l) in low.iter().enumerate() {
            let w = ((W_ZERO - share[i]) / (W_ZERO - W_FULL)).clamp(0.0, 1.0);
            result[i * 3 + c] += w * (reference[i * 3 + c] - l);
        }
    }
    result
}

/// `out + reference - G(out)`: the model's answer with the tile's own low-frequency level back, per channel (the plain form, kept for the tests
/// to compare [`restore_masked`] with; the app uses the masked one). `out` and `reference` are
/// `TILE * TILE * 3` interleaved sensor values.
pub fn restore(out: &[f32], reference: &[f32], sigma: f32) -> Vec<f32> {
    let mut result = out.to_vec();
    let mut plane = vec![0.0f32; TILE * TILE];
    for c in 0..3 {
        for (i, v) in plane.iter_mut().enumerate() {
            *v = out[i * 3 + c];
        }
        let low = gaussian(&plane, TILE, TILE, sigma);
        for (i, l) in low.iter().enumerate() {
            result[i * 3 + c] += reference[i * 3 + c] - l;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mosaic<'a>(data: &'a [u16], w: usize, h: usize) -> Mosaic<'a> {
        Mosaic { data, w, h, black: 100.0, inv_range: 1.0 / 3900.0, red: (0, 0), blue: (1, 1) }
    }

    /// The halo study's fix: a bright edge the model changed must not be spread onto the dark beside it. The left of the tile is dark (0.04) and the
    /// right bright (0.8); the model lowered the bright half by 0.05 and the dark half by 0.002 (the shadow bias the restore is for). The plain restore
    /// pushes the difference of the bright side onto the dark pixels next to the edge; the masked one leaves those alone and still restores the dark
    /// far from the edge.
    #[test]
    fn the_masked_restore_does_not_spread_a_bright_edge_into_the_dark() {
        let edge = TILE * 3 / 4;
        let mut tile = vec![0.0f32; TILE * TILE * 3];
        let mut out = tile.clone();
        for y in 0..TILE {
            for x in 0..TILE {
                for c in 0..3 {
                    let i = (y * TILE + x) * 3 + c;
                    let bright = x >= edge;
                    tile[i] = if bright { 0.8 } else { 0.04 };
                    out[i] = tile[i] - if bright { 0.05 } else { 0.002 };
                }
            }
        }
        let mut plane = vec![0.0f32; TILE * TILE];
        let mut reference = vec![0.0f32; TILE * TILE * 3];
        for c in 0..3 {
            for (i, v) in plane.iter_mut().enumerate() {
                *v = tile[i * 3 + c];
            }
            for (i, l) in gaussian(&plane, TILE, TILE, 32.0).iter().enumerate() {
                reference[i * 3 + c] = *l;
            }
        }
        let (plain, masked) = (restore(&out, &reference, 32.0), restore_masked(&out, &tile, &reference, 32.0, [1.0; 3]));
        let at = |v: &[f32], x: usize| v[(TILE / 2 * TILE + x) * 3 + 1];
        // 20 px left of the edge: the plain restore lifts it by the blurred bright difference (a few thousandths), the masked one leaves the model's answer
        let near = edge - 20;
        assert!((at(&plain, near) - at(&out, near)).abs() > 0.004, "the plain restore spreads: {}", at(&plain, near) - at(&out, near));
        assert!((at(&masked, near) - at(&out, near)).abs() < 1e-6, "the masked one does not: {}", at(&masked, near) - at(&out, near));
        // 200 px from it the dark is restored, to the same value as the plain restore gives
        assert!((at(&masked, 20) - at(&out, 20)).abs() > 0.0015, "the open dark is restored");
        assert!((at(&masked, 20) - at(&plain, 20)).abs() < 1e-4);
    }

    #[test]
    fn a_flat_plane_stays_flat_and_an_impulse_keeps_its_weight_edges_included() {
        for sigma in [2.0f32, 8.0, 32.0] {
            let flat = vec![0.37f32; 64 * 48];
            assert!(gaussian(&flat, 64, 48, sigma).iter().all(|v| (v - 0.37).abs() < 1e-5), "sigma {sigma}");
            let mut imp = vec![0.0f32; 64 * 64];
            imp[32 * 64 + 32] = 1.0;
            let total: f32 = gaussian(&imp, 64, 64, sigma.min(8.0)).iter().sum();
            assert!((total - 1.0).abs() < 1e-3, "the weight is kept: {total}");
        }
    }

    #[test]
    fn the_blur_has_the_width_asked_for() {
        // the spread of an impulse's response is sigma, within a pixel, away from the edges
        let mut imp = vec![0.0f32; 301];
        imp[150] = 1.0;
        let g = gaussian(&imp, 301, 1, 16.0);
        let var: f32 = (0..301).map(|x| g[x] * (x as f32 - 150.0).powi(2)).sum();
        assert!((var.sqrt() - 16.0).abs() < 1.5, "std {}", var.sqrt());
    }

    #[test]
    fn the_reference_is_the_signed_mean_of_each_colour_even_below_black() {
        // red sites 150 (0.0128 above black), greens 60 (BELOW black: -0.0103), blue 100 (0)
        let (w, h) = (700, 700);
        let data: Vec<u16> = (0..w * h).map(|i| match ((i % w) & 1, (i / w) & 1) { (0, 0) => 150, (1, 1) => 100, _ => 60 }).collect();
        let m = mosaic(&data, w, h);
        let map = TileMap { x0: 30, y0: 40, w, rows: TILE };
        let (r, hot) = reference_levels(&m, &map, 16.0);
        assert_eq!(hot, 0);
        let mid = (TILE / 2 * TILE + TILE / 2) * 3;
        assert!((r[mid] - 50.0 / 3900.0).abs() < 1e-4 && (r[mid + 1] + 40.0 / 3900.0).abs() < 1e-4 && r[mid + 2].abs() < 1e-4, "{:?}", &r[mid..mid + 3]);
        assert!(m.true_mean([0, 0, 64, 64], 1) < 0.0, "a green mean below black stays below black");
    }

    #[test]
    fn a_hot_photosite_is_left_out_and_counted() {
        let (w, h) = (700, 700);
        let mut data: Vec<u16> = (0..w * h).map(|i| 200 + ((i * 7919) % 5) as u16).collect(); // a little texture so the noise estimate is not zero
        data[300 * w + 300] = 60000;
        let m = mosaic(&data, w, h);
        let map = TileMap { x0: 100, y0: 100, w, rows: TILE };
        let (r, hot) = reference_levels(&m, &map, 16.0);
        assert!(hot >= 1, "counted: {hot}");
        let at = ((300 - 100) * TILE + (300 - 100)) * 3;
        assert!(r[at..at + 3].iter().all(|v| *v < 0.05), "no tint from the hot site: {:?}", &r[at..at + 3]);
    }

    #[test]
    fn restore_gives_the_level_back_and_keeps_the_models_detail() {
        let n = TILE * TILE;
        // the input: level 0.02 with a pattern; the model's answer: the same pattern halved and the level 0.004 lower
        let pattern = |i: usize| (((i % TILE) / 4 + (i / TILE) / 4) % 2) as f32 * 0.01 - 0.005;
        let reference: Vec<f32> = (0..n * 3).map(|_| 0.02).collect();
        let out: Vec<f32> = (0..n * 3).map(|i| 0.016 + pattern(i / 3) * 0.5).collect();
        let r = restore(&out, &reference, 16.0);
        let mean = |v: &[f32]| v.iter().map(|x| *x as f64).sum::<f64>() / v.len() as f64;
        assert!((mean(&r) - 0.02).abs() < 2e-5, "level back: {}", mean(&r));
        // the detail is the model's, not the input's: the difference to `out` is smooth (a constant, up to the blur's edge response)
        let mid = (n / 2 + TILE / 2) * 3;
        let d_here = r[mid] - out[mid];
        let d_next = r[mid + 12] - out[mid + 12];
        assert!((d_here - d_next).abs() < 2e-4, "the correction is smooth: {d_here} vs {d_next}");
        assert!((d_here - 0.004).abs() < 5e-4, "and about the level that was lost: {d_here}");
    }

    #[test]
    fn a_tile_map_names_the_photosite_each_tile_pixel_shows() {
        let m = TileMap { x0: 200, y0: 1000, w: 600, rows: 300 };
        assert_eq!(m.src(0, 0), (200, 1000));
        assert_eq!(m.src(399, 299), (599, 1299));
        assert_eq!(m.src(400, 300), (598, 1298), "past the frame's right edge and the strip's bottom: reflected");
        assert_eq!(m.src(401, 301), (597, 1297));
    }
}
