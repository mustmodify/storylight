//! Running a fixed-size model over a larger image in overlapping tiles, and
//! stitching the per-tile maps back together without seams.
//!
//! Tiles overlap by `overlap` pixels. Each tile's result is weighted by a
//! feather that is 1 in the tile's middle and falls linearly to near 0
//! across the overlap (never 0 at the image border, where no other tile
//! covers), and the weighted sum is divided by the summed weight. So a model
//! that would give the same value for a pixel in either tile stitches to
//! exactly that value, and where two tiles disagree the result blends
//! across the overlap instead of stepping at a tile edge.

use crate::segment::Map;

/// One tile: its top-left corner and size in image pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// Start offsets along one axis of length `len` for tiles of `tile` with at
/// least `overlap` shared: evenly spread, first at 0, last ending at `len`.
fn starts(len: usize, tile: usize, overlap: usize) -> Vec<usize> {
    if len <= tile {
        return vec![0];
    }
    let stride = tile.saturating_sub(overlap).max(1);
    let n = (len - tile).div_ceil(stride) + 1;
    (0..n).map(|i| ((len - tile) * i).checked_div(n - 1).unwrap_or(0)).collect()
}

/// The tiles covering a `w` x `h` image (tiles smaller than `tile` only when
/// the image is).
pub fn grid(w: usize, h: usize, tile: usize, overlap: usize) -> Vec<Rect> {
    let (tw, th) = (tile.min(w), tile.min(h));
    let mut out = Vec::new();
    for &y in &starts(h, tile, overlap) {
        for &x in &starts(w, tile, overlap) {
            out.push(Rect { x, y, w: tw, h: th });
        }
    }
    out
}

/// The feather weight of position `i` of `n` along a tile edge: ramps over
/// `ramp` pixels from each side that has a neighbour (`lo_open` /
/// `hi_open` = the tile's edge is not the image's edge).
fn feather(i: usize, n: usize, ramp: usize, lo_open: bool, hi_open: bool) -> f32 {
    let r = ramp.max(1) as f32;
    let lo = if lo_open { ((i as f32 + 0.5) / r).min(1.0) } else { 1.0 };
    let hi = if hi_open { (((n - i) as f32 - 0.5) / r).min(1.0) } else { 1.0 };
    lo.min(hi)
}

/// Accumulates per-tile maps into one image-sized map.
pub struct Stitch {
    w: usize,
    h: usize,
    ramp: usize,
    sum: Vec<f32>,
    weight: Vec<f32>,
}

impl Stitch {
    pub fn new(w: usize, h: usize, overlap: usize) -> Self {
        Stitch { w, h, ramp: overlap, sum: vec![0.0; w * h], weight: vec![0.0; w * h] }
    }

    /// Add `m` (the tile's result, `r.w` x `r.h`) at `r`.
    pub fn add(&mut self, r: Rect, m: &Map) {
        assert_eq!((m.w, m.h), (r.w, r.h), "tile result size");
        let (lo_x, hi_x) = (r.x > 0, r.x + r.w < self.w);
        let (lo_y, hi_y) = (r.y > 0, r.y + r.h < self.h);
        for ty in 0..r.h {
            let wy = feather(ty, r.h, self.ramp, lo_y, hi_y);
            for tx in 0..r.w {
                let wt = wy * feather(tx, r.w, self.ramp, lo_x, hi_x);
                let k = (r.y + ty) * self.w + r.x + tx;
                self.sum[k] += wt * m.v[ty * r.w + tx];
                self.weight[k] += wt;
            }
        }
    }

    /// The stitched map. Panics if a pixel was never covered.
    pub fn finish(self) -> Map {
        let v = self
            .sum
            .iter()
            .zip(&self.weight)
            .map(|(s, w)| {
                assert!(*w > 0.0, "a pixel no tile covered");
                s / w
            })
            .collect();
        Map { w: self.w, h: self.h, v }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_covers_the_image_with_the_overlap_asked_for() {
        let g = grid(1000, 600, 512, 128);
        let xs: Vec<usize> = g.iter().filter(|r| r.y == 0).map(|r| r.x).collect();
        let ys: Vec<usize> = g.iter().filter(|r| r.x == 0).map(|r| r.y).collect();
        assert_eq!(xs.first(), Some(&0));
        assert_eq!(xs.last().unwrap() + 512, 1000);
        assert_eq!(ys.last().unwrap() + 512, 600);
        for p in xs.windows(2) {
            assert!(p[0] + 512 - p[1] >= 128, "overlap {} < 128", p[0] + 512 - p[1]);
        }
        assert_eq!(grid(300, 200, 512, 64), vec![Rect { x: 0, y: 0, w: 300, h: 200 }]);
    }

    /// A pointwise "model" (each output pixel depends only on its own
    /// position) gives the same value in every tile, so stitching must
    /// reproduce it exactly, with no seam at any tile edge.
    #[test]
    fn stitching_a_pointwise_result_has_no_seams() {
        let (w, h) = (700, 450);
        let truth = |x: usize, y: usize| ((x * 7 + y * 13) % 101) as f32 / 100.0;
        let mut s = Stitch::new(w, h, 96);
        for r in grid(w, h, 256, 96) {
            let v = (0..r.h).flat_map(|ty| (0..r.w).map(move |tx| truth(r.x + tx, r.y + ty))).collect();
            s.add(r, &Map { w: r.w, h: r.h, v });
        }
        let m = s.finish();
        for y in 0..h {
            for x in 0..w {
                assert!((m.at(x, y) - truth(x, y)).abs() < 1e-5, "seam at ({x},{y}): {} vs {}", m.at(x, y), truth(x, y));
            }
        }
    }

    /// Two tiles that disagree (one says 0, the other 1) blend smoothly
    /// across the overlap: no step bigger than one ramp increment.
    #[test]
    fn disagreeing_tiles_blend_across_the_overlap() {
        let (w, h) = (400, 8);
        let tiles = grid(w, h, 256, 112);
        assert_eq!(tiles.len(), 2);
        let mut s = Stitch::new(w, h, 112);
        for (i, r) in tiles.iter().enumerate() {
            s.add(*r, &Map::new(r.w, r.h, i as f32));
        }
        let m = s.finish();
        assert_eq!(m.at(0, 4), 0.0);
        assert_eq!(m.at(w - 1, 4), 1.0);
        let biggest = (0..w - 1).map(|x| (m.at(x + 1, 4) - m.at(x, 4)).abs()).fold(0.0f32, f32::max);
        assert!(biggest < 0.05, "a step of {biggest} at a tile edge");
    }
}
