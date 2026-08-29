//! The focus map (TODO #164, docs/design/focus-map.md): where a frame is
//! sharp, and how sharp, cell by cell.
//!
//! The per-region version of [`crate::assess_sharpness`]: the same measure
//! (variance of a 4-neighbour Laplacian on the 1000 x 1000 preview luma the
//! score thresholds were fitted on), kept for every cell of a grid instead of
//! reduced to two numbers. Each cell also records how much detail it has, so a
//! flat cell (sky, fog, a smooth wall) reads as "can't tell", never "soft"
//! (JW). Shading is applied when the map is drawn ([`FocusMap::shades`]), so
//! thresholds can change without recomputing.

use image::GrayImage;
use serde::{Deserialize, Serialize};

/// Cells along a frame's long side. ~64 x 43 on a 3:2 frame, ~2.7 KB per map
/// (design, proposed; to be checked by eye).
pub const LONG_CELLS: u32 = 64;

/// Preview luma at or above which a pixel counts as blown out: the line
/// `ImageStats.clip_high` uses.
const CLIP_LEVEL: f64 = 251.0;

/// One frame's map, in the orientation the preview is stored in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FocusMap {
    pub cols: u32,
    pub rows: u32,
    /// Variance of the Laplacian per cell, row-major.
    pub vol: Vec<f32>,
    /// Standard deviation of the luma per cell (0..255): how much detail there
    /// is to judge.
    pub detail: Vec<f32>,
    /// Share of the cell's pixels that are blown out (0..1).
    pub clipped: Vec<f32>,
}

/// How one cell is drawn (JW's three shades of one colour, a blink and nothing).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shade {
    /// Absolutely tack sharp: over a fixed bar, the same for every frame.
    Tack,
    /// Really, really sharp, relative to this frame's own sharpest area.
    Sharp,
    /// Quite good, further below the frame's peak.
    Good,
    /// Too little detail to judge, or blown out.
    Null,
    /// Soft.
    Soft,
}

/// Where the shades are cut. Settings, tuned by eye (design §1).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShadeCuts {
    /// VoL at or above which a cell is tack sharp, whatever the frame. Starts at
    /// the whole-frame score's "4" bar ([`crate::sharpness_score`]).
    pub tack: f32,
    /// Fraction of the frame's peak VoL for "really sharp".
    pub sharp: f32,
    /// Fraction of the frame's peak VoL for "quite good".
    pub good: f32,
    /// Luma standard deviation below which a cell can't be judged.
    pub detail_floor: f32,
    /// Share of blown-out pixels above which a cell can't be judged: a blown
    /// highlight against a dark edge reads as strong detail.
    pub clip_max: f32,
}

impl Default for ShadeCuts {
    fn default() -> Self {
        ShadeCuts { tack: 700.0, sharp: 0.5, good: 0.25, detail_floor: 6.0, clip_max: 0.2 }
    }
}

impl FocusMap {
    /// The map of a preview already squeezed to the 1000 x 1000 sharpness luma.
    /// `portrait` says the frame's own long side is vertical, which sets the
    /// grid's shape (the squeeze itself is the same on both axes' counts).
    pub fn of_luma(g: &GrayImage, portrait: bool) -> Option<FocusMap> {
        let (w, h) = (g.width() as i64, g.height() as i64);
        if w < 8 || h < 8 {
            return None;
        }
        let short = (LONG_CELLS * 2 / 3).max(1);
        let (cols, rows) = if portrait { (short, LONG_CELLS) } else { (LONG_CELLS, short) };
        let n = (cols * rows) as usize;
        // Welford accumulators: Laplacian (n, mean, m2) and luma (n, mean, m2).
        let mut lap = vec![(0f64, 0f64, 0f64); n];
        let mut lum = vec![(0f64, 0f64, 0f64); n];
        let mut clip = vec![0u32; n];
        let at = |x: i64, y: i64| g.get_pixel(x as u32, y as u32).0[0] as f64;
        let push = |acc: &mut (f64, f64, f64), v: f64| {
            acc.0 += 1.0;
            let d = v - acc.1;
            acc.1 += d / acc.0;
            acc.2 += d * (v - acc.1);
        };
        for y in 1..h - 1 {
            let cy = ((y * rows as i64) / h).min(rows as i64 - 1);
            for x in 1..w - 1 {
                let cx = ((x * cols as i64) / w).min(cols as i64 - 1);
                let i = (cy * cols as i64 + cx) as usize;
                let v = at(x, y);
                let l = 4.0 * v - at(x - 1, y) - at(x + 1, y) - at(x, y - 1) - at(x, y + 1);
                push(&mut lap[i], l);
                push(&mut lum[i], v);
                if v >= CLIP_LEVEL {
                    clip[i] += 1;
                }
            }
        }
        let var = |a: &(f64, f64, f64)| if a.0 > 1.0 { a.2 / a.0 } else { 0.0 };
        Some(FocusMap {
            cols,
            rows,
            vol: lap.iter().map(|a| var(a) as f32).collect(),
            detail: lum.iter().map(|a| var(a).sqrt() as f32).collect(),
            clipped: clip.iter().zip(&lum).map(|(&c, a)| if a.0 > 0.0 { (c as f64 / a.0) as f32 } else { 0.0 }).collect(),
        })
    }

    fn judgeable(&self, i: usize, cuts: &ShadeCuts) -> bool {
        self.detail[i] >= cuts.detail_floor && self.clipped[i] <= cuts.clip_max
    }

    /// The frame's own sharpest area: a high percentile of the judgeable cells'
    /// VoL (so one hot edge doesn't set it), or 0 when none can be judged.
    pub fn peak(&self, cuts: &ShadeCuts) -> f32 {
        let mut v: Vec<f32> =
            (0..self.vol.len()).filter(|&i| self.judgeable(i, cuts)).map(|i| self.vol[i]).collect();
        if v.is_empty() {
            return 0.0;
        }
        v.sort_by(|a, b| a.total_cmp(b));
        v[((v.len() - 1) as f32 * 0.98) as usize]
    }

    /// Each cell's shade under `cuts`.
    pub fn shades(&self, cuts: &ShadeCuts) -> Vec<Shade> {
        let peak = self.peak(cuts);
        (0..self.vol.len())
            .map(|i| {
                let v = self.vol[i];
                if !self.judgeable(i, cuts) {
                    Shade::Null
                } else if v >= cuts.tack {
                    Shade::Tack
                } else if peak > 0.0 && v >= peak * cuts.sharp {
                    Shade::Sharp
                } else if peak > 0.0 && v >= peak * cuts.good {
                    Shade::Good
                } else {
                    Shade::Soft
                }
            })
            .collect()
    }
}

/// The focus map of one frame, from its embedded preview (the source the
/// design starts with). None when the preview can't be decoded.
pub fn focus_map(path: &str) -> Option<FocusMap> {
    let (gray, portrait) = crate::preview_luma_full(path)?;
    FocusMap::of_luma(&crate::luma_for_sharpness(&gray), portrait)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Left half: a fine checkerboard (sharp detail); right half: flat grey.
    fn half_sharp() -> GrayImage {
        GrayImage::from_fn(1000, 1000, |x, y| {
            image::Luma([if x < 500 { if (x + y) % 2 == 0 { 40 } else { 220 } } else { 128 }])
        })
    }

    #[test]
    fn a_sharp_area_is_tack_sharp_and_a_flat_one_cant_be_judged() {
        let m = FocusMap::of_luma(&half_sharp(), false).unwrap();
        assert_eq!((m.cols, m.rows), (64, 42));
        let s = m.shades(&ShadeCuts::default());
        let row = m.rows as usize / 2;
        assert_eq!(s[row * m.cols as usize + 5], Shade::Tack, "fine checkerboard");
        assert_eq!(s[row * m.cols as usize + 60], Shade::Null, "flat grey is can't-tell, never soft");
    }

    #[test]
    fn soft_detail_is_graded_against_the_frames_own_peak() {
        // A gentle ramp in the right half: detail, but far below the left's edges.
        let g = GrayImage::from_fn(1000, 1000, |x, y| {
            image::Luma([if x < 500 { if (x / 3 + y / 3) % 2 == 0 { 60 } else { 200 } } else { ((x * 7 + y * 3) % 251) as u8 / 2 + 40 }])
        });
        let m = FocusMap::of_luma(&g, false).unwrap();
        let s = m.shades(&ShadeCuts { tack: f32::MAX, ..ShadeCuts::default() });
        let row = m.rows as usize / 2;
        assert_eq!(s[row * m.cols as usize + 5], Shade::Sharp, "the frame's sharpest area");
        assert!(matches!(s[row * m.cols as usize + 55], Shade::Soft | Shade::Good), "{:?}", s[row * m.cols as usize + 55]);
    }

    #[test]
    fn a_blown_highlight_with_a_hard_edge_cant_be_judged() {
        // Left half: a fine checkerboard. Right half: blown white with a few
        // dark lines, the edge a clipped highlight makes.
        let g = GrayImage::from_fn(1000, 1000, |x, y| {
            image::Luma([if x < 500 { if (x + y) % 2 == 0 { 40 } else { 220 } } else if x % 40 == 0 { 20 } else { 255 }])
        });
        let m = FocusMap::of_luma(&g, false).unwrap();
        let s = m.shades(&ShadeCuts::default());
        let row = m.rows as usize / 2;
        assert_eq!(s[row * m.cols as usize + 5], Shade::Tack);
        assert_eq!(s[row * m.cols as usize + 50], Shade::Null, "blown out blinks, never tack sharp");
    }

    #[test]
    fn a_portrait_frame_gets_a_tall_grid() {
        let m = FocusMap::of_luma(&half_sharp(), true).unwrap();
        assert_eq!((m.cols, m.rows), (42, 64));
    }
}
