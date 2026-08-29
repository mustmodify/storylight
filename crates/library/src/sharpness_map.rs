//! The sharpness map (TODO #164, docs/design/focus-map.md): where a frame is
//! sharp, and how sharp, cell by cell.
//!
//! Each cell is judged on its edges, not on how much its pixels vary:
//!
//! - **Can it be judged?** Only if it has enough edges clearly stronger than
//!   the frame's own noise. Sky, fog and smooth skin with no edges are
//!   "can't tell", never "soft" (JW); a faint but crisp ridge in haze still
//!   counts, because the bar is the noise, not a fixed contrast.
//! - **How sharp?** The steepness of its edges relative to their local
//!   contrast: a blurred edge spreads its rise over more pixels. Contrast
//!   cancels, so a crisp faint edge scores like a crisp bold one and only blur
//!   lowers the score (variance of the Laplacian, the whole-frame measure,
//!   grows with the square of contrast instead).
//! - **Blown out** cells, and edge pixels touching a blown one, can't be
//!   judged: a clipped highlight against a dark edge looks razor sharp.
//!
//! Measured on the embedded preview at [`ANALYSIS_LONG`] px, in the frame's
//! stored orientation (see [`crate::raster`]). Values are stored raw; shading
//! is applied when drawn ([`SharpnessMap::shades`]), so the cuts are settings.

use image::GrayImage;
use serde::{Deserialize, Serialize};

use crate::raster::Raster;

/// Cells along a frame's long side (64 x 43 on a 3:2 frame).
pub const LONG_CELLS: u32 = 64;

/// The long side the preview is measured at. At 1000 px "sharp" and "tack
/// sharp" look the same; at 4096 one pixel is two of an R5's.
pub const ANALYSIS_LONG: u32 = 4096;

/// Preview luma at or above which a pixel counts as blown out: the line
/// `ImageStats.clip_high` uses.
const CLIP_LEVEL: u8 = 251;

/// Half-width of the window local contrast is measured over (9 x 9).
const WINDOW: i64 = 4;

/// Histogram bins for edge steepness, over 0..STEEP_MAX.
const BINS: usize = 64;
const STEEP_MAX: f32 = 1.6;

/// One frame's map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SharpnessMap {
    pub cols: u32,
    pub rows: u32,
    /// Edge steepness per cell, row-major: the 90th percentile over the cell's
    /// edge pixels of (largest step to a neighbour) / (2 x local standard
    /// deviation). About 1 for a perfectly crisp edge, ~0.8 / blur-radius
    /// (in analysis pixels) for a blurred one; 0 when the cell has no edges.
    pub steep: Vec<f32>,
    /// Share of the cell's pixels that are edges above the noise.
    pub edges: Vec<f32>,
    /// Share of the cell's pixels that are blown out.
    pub clipped: Vec<f32>,
    /// The frame's noise (standard deviation, 0..255 luma), from its flattest
    /// cells.
    pub noise: f32,
}

/// How one cell is drawn (JW's three shades of one colour, a blink and nothing).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shade {
    /// Absolutely tack sharp: over a fixed bar, the same for every frame.
    Tack,
    /// Really sharp, relative to this frame's own sharpest area.
    Sharp,
    /// Quite good, further below the frame's peak.
    Good,
    /// Can't tell: no edges to judge, or blown out.
    Null,
    /// Soft.
    Soft,
}

/// Where the shades are cut. Settings, tuned by eye (design §1).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShadeCuts {
    /// Edge steepness at or above which a cell is tack sharp, whatever the frame.
    pub tack: f32,
    /// Fraction of the frame's peak steepness for "really sharp".
    pub sharp: f32,
    /// Fraction of the frame's peak steepness for "quite good".
    pub good: f32,
    /// Share of a cell's pixels that must be edges for it to be judged.
    pub min_edges: f32,
    /// Share of blown-out pixels above which a cell can't be judged.
    pub clip_max: f32,
}

impl Default for ShadeCuts {
    fn default() -> Self {
        ShadeCuts { tack: 0.6, sharp: 0.75, good: 0.5, min_edges: 0.01, clip_max: 0.2 }
    }
}

/// Edge pixels needed before a cell's percentile means anything.
const MIN_EDGE_PIXELS: u32 = 8;

impl SharpnessMap {
    /// The map of a preview already scaled for analysis, in stored orientation.
    pub fn of_luma(g: &GrayImage) -> Option<SharpnessMap> {
        let (w, h) = (g.width() as i64, g.height() as i64);
        if w < 2 * WINDOW + 3 || h < 2 * WINDOW + 3 {
            return None;
        }
        let (cols, rows) = if w >= h {
            (LONG_CELLS, ((LONG_CELLS as i64 * h + w / 2) / w).max(1) as u32)
        } else {
            (((LONG_CELLS as i64 * w + h / 2) / h).max(1) as u32, LONG_CELLS)
        };
        let n = (cols * rows) as usize;
        let px = g.as_raw();
        let at = |x: i64, y: i64| px[(y * w + x) as usize] as i64;
        let cell_of = |x: i64, y: i64| {
            let cx = ((x * cols as i64) / w).min(cols as i64 - 1);
            let cy = ((y * rows as i64) / h).min(rows as i64 - 1);
            (cy * cols as i64 + cx) as usize
        };

        // Integral images of luma and luma² for the local standard deviation.
        let stride = (w + 1) as usize;
        let mut sum = vec![0i64; stride * (h as usize + 1)];
        let mut sq = vec![0i64; stride * (h as usize + 1)];
        for y in 0..h {
            let (mut rs, mut rq) = (0i64, 0i64);
            for x in 0..w {
                let v = at(x, y);
                rs += v;
                rq += v * v;
                let i = (y as usize + 1) * stride + x as usize + 1;
                sum[i] = sum[i - stride] + rs;
                sq[i] = sq[i - stride] + rq;
            }
        }
        let boxed = |t: &[i64], x0: i64, y0: i64, x1: i64, y1: i64| {
            let (x0, y0, x1, y1) = (x0 as usize, y0 as usize, x1 as usize + 1, y1 as usize + 1);
            t[y1 * stride + x1] - t[y0 * stride + x1] - t[y1 * stride + x0] + t[y0 * stride + x0]
        };

        // Noise per cell (Immerkær's estimator); the frame's noise is that of
        // its flattest cells, where texture doesn't inflate it.
        let mut noise_sum = vec![0f64; n];
        let mut noise_cnt = vec![0u32; n];
        let mut pixels = vec![0u32; n];
        let mut clipped = vec![0u32; n];
        for y in 0..h {
            for x in 0..w {
                let i = cell_of(x, y);
                pixels[i] += 1;
                if at(x, y) >= CLIP_LEVEL as i64 {
                    clipped[i] += 1;
                }
                if x > 0 && y > 0 && x < w - 1 && y < h - 1 {
                    let v = at(x - 1, y - 1) - 2 * at(x, y - 1) + at(x + 1, y - 1) - 2 * at(x - 1, y) + 4 * at(x, y)
                        - 2 * at(x + 1, y)
                        + at(x - 1, y + 1)
                        - 2 * at(x, y + 1)
                        + at(x + 1, y + 1);
                    noise_sum[i] += v.abs() as f64;
                    noise_cnt[i] += 1;
                }
            }
        }
        let mut cell_noise: Vec<f32> = (0..n)
            .filter(|&i| noise_cnt[i] > 0 && (clipped[i] as f32) < 0.05 * pixels[i] as f32)
            .map(|i| ((std::f64::consts::FRAC_PI_2).sqrt() / 6.0 * noise_sum[i] / noise_cnt[i] as f64) as f32)
            .collect();
        cell_noise.sort_by(|a, b| a.total_cmp(b));
        let noise = cell_noise.get(cell_noise.len() / 10).copied().unwrap_or(1.0).max(0.5);
        let edge_bar = (4.0 * noise).max(3.0) as i64;

        // Edge steepness histograms.
        let mut hist = vec![[0u32; BINS]; n];
        let mut edge_px = vec![0u32; n];
        let clip = CLIP_LEVEL as i64;
        let area = ((2 * WINDOW + 1) * (2 * WINDOW + 1)) as f64;
        for y in WINDOW..h - WINDOW {
            for x in WINDOW..w - WINDOW {
                let c = at(x, y);
                let (l, r, u, d) = (at(x - 1, y), at(x + 1, y), at(x, y - 1), at(x, y + 1));
                let step = (c - l).abs().max((r - c).abs()).max((c - u).abs()).max((d - c).abs());
                if step < edge_bar || c >= clip || l >= clip || r >= clip || u >= clip || d >= clip {
                    continue;
                }
                let s = boxed(&sum, x - WINDOW, y - WINDOW, x + WINDOW, y + WINDOW) as f64;
                let q = boxed(&sq, x - WINDOW, y - WINDOW, x + WINDOW, y + WINDOW) as f64;
                let var = (q - s * s / area) / area;
                if var < 1.0 {
                    continue;
                }
                let steep = step as f32 / (2.0 * var.sqrt() as f32);
                let i = cell_of(x, y);
                edge_px[i] += 1;
                hist[i][((steep / STEEP_MAX * BINS as f32) as usize).min(BINS - 1)] += 1;
            }
        }
        let steep = (0..n)
            .map(|i| {
                if edge_px[i] < MIN_EDGE_PIXELS {
                    return 0.0;
                }
                let want = (edge_px[i] as f32 * 0.9).ceil() as u32;
                let mut seen = 0;
                for (b, &k) in hist[i].iter().enumerate() {
                    seen += k;
                    if seen >= want {
                        return (b as f32 + 0.5) * STEEP_MAX / BINS as f32;
                    }
                }
                STEEP_MAX
            })
            .collect();
        Some(SharpnessMap {
            cols,
            rows,
            steep,
            edges: (0..n).map(|i| edge_px[i] as f32 / pixels[i].max(1) as f32).collect(),
            clipped: (0..n).map(|i| clipped[i] as f32 / pixels[i].max(1) as f32).collect(),
            noise,
        })
    }

    fn judgeable(&self, i: usize, cuts: &ShadeCuts) -> bool {
        self.steep[i] > 0.0 && self.edges[i] >= cuts.min_edges && self.clipped[i] <= cuts.clip_max
    }

    /// The frame's own sharpest area: a high percentile of the judgeable
    /// cells' steepness (so one hot edge doesn't set it), or 0 when none can be
    /// judged.
    pub fn peak(&self, cuts: &ShadeCuts) -> f32 {
        let mut v: Vec<f32> =
            (0..self.steep.len()).filter(|&i| self.judgeable(i, cuts)).map(|i| self.steep[i]).collect();
        if v.is_empty() {
            return 0.0;
        }
        v.sort_by(|a, b| a.total_cmp(b));
        v[((v.len() - 1) as f32 * 0.98) as usize]
    }

    /// Each cell's shade under `cuts`.
    pub fn shades(&self, cuts: &ShadeCuts) -> Vec<Shade> {
        let peak = self.peak(cuts);
        (0..self.steep.len())
            .map(|i| {
                let v = self.steep[i];
                if !self.judgeable(i, cuts) {
                    Shade::Null
                } else if v >= cuts.tack {
                    Shade::Tack
                } else if v >= peak * cuts.sharp {
                    Shade::Sharp
                } else if v >= peak * cuts.good {
                    Shade::Good
                } else {
                    Shade::Soft
                }
            })
            .collect()
    }

    /// The map ready to draw: the shades as strengths (tack strongest), and
    /// the can't-tell cells, as two rasters one value per cell.
    pub fn rasters(&self, cuts: &ShadeCuts) -> (Raster, Raster) {
        let mut strength = Raster::new(self.cols, self.rows);
        let mut cant_tell = Raster::new(self.cols, self.rows);
        for (i, s) in self.shades(cuts).into_iter().enumerate() {
            match s {
                Shade::Tack => strength.data[i] = 204,
                Shade::Sharp => strength.data[i] = 128,
                Shade::Good => strength.data[i] = 64,
                Shade::Soft => {}
                Shade::Null => cant_tell.data[i] = 255,
            }
        }
        (strength, cant_tell)
    }
}

/// The preview scaled for analysis: [`ANALYSIS_LONG`] on the long side,
/// aspect kept, never enlarged.
pub fn for_analysis(g: &GrayImage) -> GrayImage {
    let (w, h) = (g.width(), g.height());
    let long = w.max(h);
    if long <= ANALYSIS_LONG {
        return g.clone();
    }
    let (nw, nh) = ((w as u64 * ANALYSIS_LONG as u64 / long as u64) as u32, (h as u64 * ANALYSIS_LONG as u64 / long as u64) as u32);
    image::imageops::resize(g, nw.max(1), nh.max(1), image::imageops::FilterType::Triangle)
}

/// The sharpness map of one frame, from its embedded preview (the source the
/// design starts with). None when the preview can't be decoded.
pub fn sharpness_map(path: &str) -> Option<SharpnessMap> {
    SharpnessMap::of_luma(&for_analysis(&crate::preview_luma_full(path)?))
}

/// Bumped whenever the measure changes, so cached maps are measured again.
pub const MAP_VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
struct Cached {
    v: u32,
    map: SharpnessMap,
}

/// Where a frame's map is cached: next to the analysis records, keyed by the
/// canonical path, modified time and size, so an edited file misses.
fn cache_file(path: &str) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(path);
    let md = std::fs::metadata(p).ok()?;
    let mtime = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let mut h = blake3::Hasher::new();
    h.update(storylight_ingest::pathkey::from_path(p).as_bytes());
    h.update(&mtime.to_le_bytes());
    h.update(&md.len().to_le_bytes());
    let base = std::env::var("LOCALAPPDATA").or_else(|_| std::env::var("APPDATA")).unwrap_or_else(|_| ".".into());
    Some(std::path::PathBuf::from(base).join("Storylight").join("sharpness-maps").join(format!("{}.json", h.finalize().to_hex())))
}

/// At most this many maps are measured at once: each holds a full preview
/// decode (~45 MP on an R5) in memory, and a grid can ask for dozens.
const AT_ONCE: u32 = 2;
static RUNNING: std::sync::Mutex<u32> = std::sync::Mutex::new(0);
static SLOT_FREED: std::sync::Condvar = std::sync::Condvar::new();

struct Slot;

impl Slot {
    fn take() -> Slot {
        let mut n = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= AT_ONCE {
            n = SLOT_FREED.wait(n).unwrap_or_else(|e| e.into_inner());
        }
        *n += 1;
        Slot
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        SLOT_FREED.notify_one();
    }
}

/// [`sharpness_map`], from the cache when the frame was measured before.
/// Blocks; call it off the window thread.
pub fn sharpness_map_cached(path: &str) -> Option<SharpnessMap> {
    let file = cache_file(path);
    let read = |f: &std::path::Path| {
        std::fs::read(f).ok().and_then(|b| serde_json::from_slice::<Cached>(&b).ok()).filter(|c| c.v == MAP_VERSION).map(|c| c.map)
    };
    if let Some(m) = file.as_deref().and_then(read) {
        return Some(m);
    }
    let _slot = Slot::take();
    // Another request may have measured it while this one waited.
    if let Some(m) = file.as_deref().and_then(read) {
        return Some(m);
    }
    let map = sharpness_map(path)?;
    if let Some(f) = file {
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(b) = serde_json::to_vec(&Cached { v: MAP_VERSION, map: map.clone() }) {
            let _ = std::fs::write(f, b);
        }
    }
    Some(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 1200;
    const H: u32 = 800;

    /// Vertical stripes 16 px wide between `lo` and `hi`, each rising over
    /// `ramp` px (1 = a hard edge).
    fn stripe(x: u32, lo: f32, hi: f32, ramp: u32) -> u8 {
        let p = x % 32;
        let t = if p < 16 { (p as f32 / ramp as f32).min(1.0) } else { 1.0 - ((p - 16) as f32 / ramp as f32).min(1.0) };
        (lo + (hi - lo) * t).round() as u8
    }

    fn cell(m: &SharpnessMap, s: &[Shade], fx: f32) -> Shade {
        s[(m.rows / 2 * m.cols) as usize + (fx * m.cols as f32) as usize]
    }

    #[test]
    fn crisp_edges_are_tack_sharp_and_a_flat_area_cant_be_judged() {
        let g = GrayImage::from_fn(W, H, |x, _| image::Luma([if x < W / 2 { stripe(x, 30.0, 220.0, 1) } else { 128 }]));
        let m = SharpnessMap::of_luma(&g).unwrap();
        assert_eq!((m.cols, m.rows), (64, 43));
        let s = m.shades(&ShadeCuts::default());
        assert_eq!(cell(&m, &s, 0.2), Shade::Tack, "steepness {}", m.steep[(m.rows / 2 * m.cols) as usize + 12]);
        assert_eq!(cell(&m, &s, 0.8), Shade::Null, "flat grey is can't-tell, never soft");
    }

    #[test]
    fn a_faint_crisp_edge_is_as_sharp_as_a_bold_one() {
        // Haze: the right half has a tenth of the contrast, same crispness.
        let g = GrayImage::from_fn(W, H, |x, _| {
            image::Luma([if x < W / 2 { stripe(x, 30.0, 220.0, 1) } else { stripe(x, 110.0, 130.0, 1) }])
        });
        let m = SharpnessMap::of_luma(&g).unwrap();
        let s = m.shades(&ShadeCuts::default());
        assert_eq!(cell(&m, &s, 0.2), Shade::Tack);
        assert_eq!(cell(&m, &s, 0.8), Shade::Tack, "contrast must not count as sharpness");
    }

    #[test]
    fn blurred_edges_are_soft_against_the_frames_own_peak() {
        let g = GrayImage::from_fn(W, H, |x, _| {
            image::Luma([if x < W / 2 { stripe(x, 30.0, 220.0, 1) } else { stripe(x, 30.0, 220.0, 10) }])
        });
        let m = SharpnessMap::of_luma(&g).unwrap();
        let s = m.shades(&ShadeCuts::default());
        assert_eq!(cell(&m, &s, 0.2), Shade::Tack);
        assert_eq!(cell(&m, &s, 0.8), Shade::Soft);
    }

    #[test]
    fn a_blown_highlight_with_a_hard_edge_cant_be_judged() {
        // Right half: blown white with a few dark lines, the edge a clipped
        // highlight makes.
        let g = GrayImage::from_fn(W, H, |x, _| {
            image::Luma([if x < W / 2 { stripe(x, 30.0, 220.0, 1) } else if x % 40 == 0 { 20 } else { 255 }])
        });
        let m = SharpnessMap::of_luma(&g).unwrap();
        let s = m.shades(&ShadeCuts::default());
        assert_eq!(cell(&m, &s, 0.2), Shade::Tack);
        assert_eq!(cell(&m, &s, 0.8), Shade::Null, "blown out can't be judged, never tack sharp");
    }

    #[test]
    fn the_grid_follows_the_stored_shape() {
        let g = GrayImage::from_fn(H, W, |_, y| image::Luma([stripe(y, 30.0, 220.0, 1)]));
        let m = SharpnessMap::of_luma(&g).unwrap();
        assert_eq!((m.cols, m.rows), (43, 64));
    }

    #[test]
    fn rasters_carry_strength_and_cant_tell_per_cell() {
        let g = GrayImage::from_fn(W, H, |x, _| image::Luma([if x < W / 2 { stripe(x, 30.0, 220.0, 1) } else { 128 }]));
        let m = SharpnessMap::of_luma(&g).unwrap();
        let (strength, cant) = m.rasters(&ShadeCuts::default());
        assert_eq!((strength.width, strength.height), (m.cols, m.rows));
        let y = m.rows / 2;
        assert_eq!((strength.get(12, y), cant.get(12, y)), (204, 0));
        assert_eq!((strength.get(50, y), cant.get(50, y)), (0, 255));
    }
}
