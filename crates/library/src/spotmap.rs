//! Unwired prototype: stopped at #689 step 2. See the todo before using it.
//!
//! A shoot's spot map (#689, step 2): a soft dark spot that stays at the same place in the frame while the scene changes is dust or a smudge
//! on the lens, a filter or the sensor.
//!
//! One frame cannot tell such a spot from a cloud. Across frames of one lens, focal length and aperture it can: each frame's high-pass (the
//! frame divided by its own blur, so a spot's depth is a ratio), kept only where the frame is smooth and bright enough to judge, goes into a
//! per-pixel median. The scene differs from frame to frame and cancels; the spot, which does not move, stays. A series that does not move
//! (a tripod bracket) cannot confirm anything and is refused ([`SpotError::Static`]).
//!
//! This is a prototype (the todo's measure-before-shipping): nothing here is wired to a tag, a chip or the catalog. `examples/spot_map.rs`
//! drives it over a shoot's previews and draws the result for JW to judge.

/// One frame at working size: luma in 0..1, row by row.
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub luma: Vec<f32>,
}

/// What counts as a spot.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    /// The blur the high-pass is taken against, as a share of the frame width: larger than a spot, much smaller than the scene.
    pub blur: f32,
    /// A pixel is judged only where the local texture (mean absolute detail) is under this, in luma (0..1).
    pub smooth: f32,
    /// ...and the frame there is at least this bright, so a dark corner or a night sky does not read as a spot.
    pub bright: f32,
    /// A median at or under minus this (a ratio: 0.01 is 1% darker than its surroundings) is part of a spot...
    pub depth: f32,
    /// ...if the pixel is at least half that dark in this share of the frames that judged it: a spot that does not move is dark in nearly
    /// every frame, while the shoulder of a passing cloud is dark only in some.
    pub consistent: f32,
    /// A spot is at least this many working pixels, and at most this share of the frame.
    pub min_area: usize,
    pub max_share: f32,
    /// ...no deeper than this (a ratio): a patch that dark that stays put is the frame's own structure (a horizon, a roof line), not dust...
    pub max_depth: f32,
    /// ...and roughly round: its bounding box no more than this many times longer than wide, and filled to at least this share.
    pub max_aspect: f32,
    pub min_fill: f32,
    /// ...and no wider than this share of the frame width (a stage spotlight's circle is the scene; a smudge or dust is small)...
    pub max_width: f32,
    /// ...and a group with more candidates than this is noise or a busy fixed scene (snow, a stage), not dust, which makes a few spots.
    pub max_spots: usize,
    /// Frames needed in a group, and the pixel must be judged in at least this share of them.
    pub min_frames: usize,
    pub min_valid: f32,
    /// The scene must change between neighbouring frames by at least this (mean absolute difference of 32 px copies, as a share of the mean).
    pub min_change: f32,
}

impl Default for Params {
    fn default() -> Self {
        Params { blur: 0.10, smooth: 0.010, bright: 0.25, depth: 0.0125, consistent: 0.60, min_area: 8, max_share: 0.08, max_depth: 0.08, max_aspect: 2.5, min_fill: 0.45, max_width: 0.08, max_spots: 5, min_frames: 8, min_valid: 0.34, min_change: 0.03 }
    }
}

/// Why a group of frames gives no map.
#[derive(Debug, PartialEq)]
pub enum SpotError {
    /// Fewer frames than [`Params::min_frames`].
    TooFew(usize),
    /// The frames are not all the same size (a portrait among landscapes): group them first.
    Sizes,
    /// More candidates than [`Params::max_spots`]: not dust.
    Noisy(usize),
    /// The scene hardly changes between neighbouring frames (this much): what stays still is the scene, not a spot.
    Static(f32),
}

impl std::fmt::Display for SpotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpotError::TooFew(n) => write!(f, "only {n} frames"),
            SpotError::Sizes => write!(f, "the frames differ in size"),
            SpotError::Noisy(n) => write!(f, "{n} candidate spots: a busy fixed scene or noise, not dust"),
            SpotError::Static(c) => write!(f, "the scene hardly changes between frames ({:.1}%): a series that does not move cannot confirm a spot", c * 100.0),
        }
    }
}

/// A spot found: its centre and radius as shares of the frame width and height, its depth (a ratio, negative) and size in working pixels.
#[derive(Clone, Debug)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub depth: f32,
    pub area: usize,
    /// Depth times area: what the spots are ranked by.
    pub score: f32,
}

/// The per-pixel median of the frames' high-pass (`NaN` where too few frames judged the pixel), and the share of those frames in which the
/// pixel was at least half of `depth` darker than its surroundings.
pub struct Map {
    pub w: usize,
    pub h: usize,
    pub median: Vec<f32>,
    pub dark_share: Vec<f32>,
}

/// Mean over a (2r+1) square, clamped at the edges, by an integral image.
fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut sum = vec![0f64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = 0f64;
        for x in 0..w {
            row += src[y * w + x] as f64;
            sum[(y + 1) * (w + 1) + x + 1] = sum[y * (w + 1) + x + 1] + row;
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
        for x in 0..w {
            let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
            let s = sum[y1 * (w + 1) + x1] - sum[y0 * (w + 1) + x1] - sum[y1 * (w + 1) + x0] + sum[y0 * (w + 1) + x0];
            out[y * w + x] = (s / ((y1 - y0) * (x1 - x0)) as f64) as f32;
        }
    }
    out
}

/// The mean of the valid (not `NaN`) pixels within `r` of each pixel; `NaN` where a pixel is invalid itself, so the map's holes stay holes.
fn smooth_valid(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let valid: Vec<f32> = src.iter().map(|v| if v.is_nan() { 0.0 } else { 1.0 }).collect();
    let values: Vec<f32> = src.iter().map(|v| if v.is_nan() { 0.0 } else { *v }).collect();
    let (sum, count) = (box_blur(&values, w, h, r), box_blur(&valid, w, h, r));
    (0..w * h).map(|i| if src[i].is_nan() || count[i] < 0.6 { f32::NAN } else { sum[i] / count[i] }).collect()
}

/// A frame's high-pass ratio at each pixel, `NaN` where the frame is too textured or too dark to judge.
fn high_pass(f: &Frame, p: &Params) -> Vec<f32> {
    let big = ((f.w as f32 * p.blur) as usize).max(2);
    // The reference a pixel is compared with is a blur that bright things cannot pull up: a cloud next to a pixel would otherwise raise its
    // surroundings and make the pixel read "dark" in every frame where one is near, and the median of that bias is a false spot. Luma above
    // the blur by more than half a percent is clamped to that, and the blur is taken again, three times: the reference settles toward the
    // sky's own floor, so clouds read as bright, empty sky as level, and only a pixel darker than its surroundings is negative.
    let mut blur = box_blur(&f.luma, f.w, f.h, big);
    for _ in 0..3 {
        let clamped: Vec<f32> = f.luma.iter().zip(&blur).map(|(l, b)| l.min(b * 1.005)).collect();
        blur = box_blur(&clamped, f.w, f.h, big);
    }
    let fine = box_blur(&f.luma, f.w, f.h, 1);
    let detail: Vec<f32> = f.luma.iter().zip(&fine).map(|(a, b)| (a - b).abs()).collect();
    let texture = box_blur(&detail, f.w, f.h, 3);
    (0..f.w * f.h)
        .map(|i| if texture[i] <= p.smooth && blur[i] >= p.bright { (fine[i] - blur[i]) / (blur[i] + 0.02) } else { f32::NAN })
        .collect()
}

/// How much the scene changes between neighbouring frames: the median, over neighbouring pairs, of the mean absolute difference of 32 px copies
/// as a share of their mean luma.
pub fn scene_change(frames: &[Frame]) -> f32 {
    let small = |f: &Frame| -> Vec<f32> {
        (0..32 * 32)
            .map(|i| {
                let (cx, cy) = (i % 32, i / 32);
                let (x0, x1) = (cx * f.w / 32, ((cx + 1) * f.w / 32).max(cx * f.w / 32 + 1));
                let (y0, y1) = (cy * f.h / 32, ((cy + 1) * f.h / 32).max(cy * f.h / 32 + 1));
                let mut s = 0f32;
                let mut n = 0f32;
                for y in y0..y1.min(f.h) {
                    for x in x0..x1.min(f.w) {
                        s += f.luma[y * f.w + x];
                        n += 1.0;
                    }
                }
                s / n.max(1.0)
            })
            .collect()
    };
    let copies: Vec<Vec<f32>> = frames.iter().map(small).collect();
    let mut diffs: Vec<f32> = copies
        .windows(2)
        .map(|w| {
            let mean = (w[0].iter().sum::<f32>() + w[1].iter().sum::<f32>()) / (2.0 * 1024.0);
            let d = w[0].iter().zip(&w[1]).map(|(a, b)| (a - b).abs()).sum::<f32>() / 1024.0;
            d / mean.max(0.01)
        })
        .collect();
    if diffs.is_empty() {
        return 0.0;
    }
    diffs.sort_by(|a, b| a.total_cmp(b));
    diffs[diffs.len() / 2]
}

/// The map and the spots for one group of frames (same lens, focal length, aperture band and size).
pub fn spot_map(frames: &[Frame], p: &Params) -> Result<(Map, Vec<Spot>), SpotError> {
    if frames.len() < p.min_frames {
        return Err(SpotError::TooFew(frames.len()));
    }
    let (w, h) = (frames[0].w, frames[0].h);
    if frames.iter().any(|f| f.w != w || f.h != h) {
        return Err(SpotError::Sizes);
    }
    let change = scene_change(frames);
    if change < p.min_change {
        return Err(SpotError::Static(change));
    }
    let passes: Vec<Vec<f32>> = frames.iter().map(|f| high_pass(f, p)).collect();
    let need = ((frames.len() as f32 * p.min_valid).ceil() as usize).max(3);
    let mut median = vec![f32::NAN; w * h];
    let mut dark_share = vec![0f32; w * h];
    let mut vals: Vec<f32> = Vec::with_capacity(frames.len());
    for i in 0..w * h {
        vals.clear();
        vals.extend(passes.iter().map(|v| v[i]).filter(|v| !v.is_nan()));
        if vals.len() >= need {
            dark_share[i] = vals.iter().filter(|v| **v <= -p.depth * 0.5).count() as f32 / vals.len() as f32;
            vals.sort_by(|a, b| a.total_cmp(b));
            median[i] = vals[vals.len() / 2];
        }
    }
    // Only a pixel that is dark in most of its frames can be part of a spot.
    let kept: Vec<f32> = median.iter().zip(&dark_share).map(|(m, s)| if *s >= p.consistent { *m } else { f32::NAN }).collect();
    // A spot is a blob and noise is not: the median is averaged over the pixels around it that were judged before it is held to the depth.
    let smoothed = smooth_valid(&kept, w, h, 2);
    let spots = blobs(&smoothed, w, h, p);
    if spots.len() > p.max_spots {
        return Err(SpotError::Noisy(spots.len()));
    }
    Ok((Map { w, h, median, dark_share }, spots))
}

/// The connected runs of pixels at or under minus `depth`, as spots, deepest-and-largest first. A run that touches the frame's edge is the
/// corner story (`corner_dark`), not a spot, and a run larger than `max_share` of the frame is the lens, not a spot.
fn blobs(m: &[f32], w: usize, h: usize, p: &Params) -> Vec<Spot> {
    let mut seen = vec![false; w * h];
    let mut spots = Vec::new();
    let margin = (w as f32 * 0.02) as usize;
    for start in 0..w * h {
        if seen[start] || !(m[start] <= -p.depth) {
            continue;
        }
        let mut stack = vec![start];
        seen[start] = true;
        let (mut n, mut sx, mut sy, mut sd) = (0usize, 0f64, 0f64, 0f64);
        let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0usize, usize::MAX, 0usize);
        let mut edge = false;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            n += 1;
            sx += x as f64;
            sy += y as f64;
            sd += m[i] as f64;
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
            if x < margin || y < margin || x + margin >= w || y + margin >= h {
                edge = true;
            }
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < w && ny < h {
                    let j = ny * w + nx;
                    if !seen[j] && m[j] <= -p.depth {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        if edge || n < p.min_area || n as f32 > p.max_share * (w * h) as f32 {
            continue;
        }
        let depth = (sd / n as f64) as f32;
        let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
        if depth < -p.max_depth || bw.max(bh) / bw.min(bh) > p.max_aspect || (n as f32) / (bw * bh) < p.min_fill || bw.max(bh) > p.max_width * w as f32 {
            continue;
        }
        spots.push(Spot {
            x: (sx / n as f64) as f32 / w as f32,
            y: (sy / n as f64) as f32 / h as f32,
            radius: ((n as f32 / std::f32::consts::PI).sqrt()) / w as f32,
            depth,
            area: n,
            score: -depth * n as f32,
        });
    }
    spots.sort_by(|a, b| b.score.total_cmp(&a.score));
    spots
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny deterministic generator (splitmix64, which mixes even neighbouring seeds apart): the tests need the same "random" scene every
    /// run, and a "moving" sky whose clouds do not move would hold real, persistent features.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
            z ^= z >> 31;
            (z >> 40) as f32 / (1u64 << 24) as f32
        }
    }

    const W: usize = 160;
    const H: usize = 107;

    /// A sky: a smooth gradient and a few soft clouds at places of this frame's own, a little noise, and (if `spot`) a soft dark disc of `depth`
    /// at a given place (shares of the frame), as dust on the lens would be.
    fn sky(seed: u64, spot: Option<(f32, f32, f32)>, depth: f32) -> Frame {
        let mut r = Rng(seed);
        let clouds: Vec<(f32, f32, f32, f32)> = (0..5).map(|_| (r.next() * W as f32, r.next() * H as f32, 8.0 + r.next() * 14.0, 0.05 + r.next() * 0.2)).collect();
        let tilt = r.next() * 0.2;
        let mut luma = Vec::with_capacity(W * H);
        for y in 0..H {
            for x in 0..W {
                let mut v = 0.55 + tilt * (y as f32 / H as f32) - 0.1 * (x as f32 / W as f32);
                for (cx, cy, rad, amp) in &clouds {
                    let d2 = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)) / (rad * rad);
                    v += amp * (-d2).exp();
                }
                if let Some((sx, sy, rad)) = spot {
                    let d2 = ((x as f32 / W as f32 - sx) * W as f32).powi(2) + ((y as f32 / H as f32 - sy) * H as f32).powi(2);
                    v *= 1.0 - depth * (-d2 / (rad * rad * W as f32 * W as f32)).exp();
                }
                v += (r.next() - 0.5) * 0.004;
                luma.push(v.clamp(0.0, 1.0));
            }
        }
        Frame { w: W, h: H, luma }
    }

    #[test]
    fn a_dark_spot_at_the_same_place_in_ten_frames_of_moving_sky_is_found_where_it_is() {
        for base in [1u64, 100, 200, 300, 400] {
            let frames: Vec<Frame> = (0..10).map(|i| sky(base + i, Some((0.62, 0.35, 0.045)), 0.02)).collect();
            let (_, spots) = spot_map(&frames, &Params::default()).expect("a map");
            assert!(!spots.is_empty(), "scene set {base}: the spot is found");
            let s = &spots[0];
            assert!((s.x - 0.62).abs() < 0.04 && (s.y - 0.35).abs() < 0.06, "scene set {base}: at its place: {s:?}");
            assert!(s.depth < -0.0125 && s.depth > -0.03, "scene set {base}: and about as deep as it was made: {s:?}");
        }
    }

    #[test]
    fn a_disc_that_moves_with_the_content_is_not_a_spot() {
        // the same disc, a different place in every frame: a feature of the scene, not of the lens
        for base in [1u64, 100, 200, 300, 400] {
            let frames: Vec<Frame> = (0..10).map(|i| sky(base + i, Some((0.15 + 0.07 * i as f32, 0.2 + 0.05 * (i % 4) as f32, 0.045)), 0.03)).collect();
            let (_, spots) = spot_map(&frames, &Params::default()).expect("a map");
            assert!(spots.is_empty(), "scene set {base}: nothing stays put: {spots:?}");
        }
    }

    #[test]
    fn clean_moving_sky_has_no_spots() {
        for base in [40u64, 140, 240, 340, 440, 540, 640] {
            let frames: Vec<Frame> = (0..10).map(|i| sky(base + i, None, 0.0)).collect();
            let (_, spots) = spot_map(&frames, &Params::default()).expect("a map");
            assert!(spots.is_empty(), "scene set {base}: {spots:?}");
        }
    }

    #[test]
    fn a_series_that_does_not_move_cannot_confirm_a_spot_and_says_so() {
        // ten tripod frames: the same sky, noise aside, with the same dark disc: indistinguishable from a cloud
        let frames: Vec<Frame> = (0..10)
            .map(|i| {
                let mut f = sky(7, Some((0.62, 0.35, 0.045)), 0.03);
                let mut r = Rng(1000 + i);
                for v in f.luma.iter_mut() {
                    *v += (r.next() - 0.5) * 0.002;
                }
                f
            })
            .collect();
        match spot_map(&frames, &Params::default()) {
            Err(SpotError::Static(c)) => assert!(c < 0.03, "{c}"),
            other => panic!("expected Static, got {:?}", other.map(|(_, s)| s.len())),
        }
    }

    #[test]
    fn too_few_frames_and_mixed_sizes_are_refused() {
        let few: Vec<Frame> = (0..5).map(|i| sky(i + 1, None, 0.0)).collect();
        assert_eq!(spot_map(&few, &Params::default()).err(), Some(SpotError::TooFew(5)));
        let mut mixed: Vec<Frame> = (0..9).map(|i| sky(i + 1, None, 0.0)).collect();
        mixed.push(Frame { w: 10, h: 10, luma: vec![0.5; 100] });
        assert_eq!(spot_map(&mixed, &Params::default()).err(), Some(SpotError::Sizes));
    }

    #[test]
    fn a_horizon_that_stays_at_the_same_height_is_the_scene_not_a_spot() {
        // the same land under the same sky line in every frame: it stays put, but it is 40% darker and a band, not a smudge
        for base in [1u64, 100, 200] {
            let frames: Vec<Frame> = (0..10)
                .map(|i| {
                    let mut f = sky(base + i, None, 0.0);
                    for y in 0..H {
                        let land = ((y as f32 - 0.52 * H as f32) / 3.0).clamp(0.0, 1.0); // a soft edge, 3 px
                        for x in 0..W {
                            f.luma[y * W + x] *= 1.0 - 0.45 * land;
                        }
                    }
                    f
                })
                .collect();
            let (_, spots) = spot_map(&frames, &Params::default()).expect("a map");
            assert!(spots.is_empty(), "scene set {base}: the horizon is not a spot: {spots:?}");
        }
    }

    #[test]
    fn a_large_stage_light_circle_is_the_scene_and_a_busy_scene_is_not_dust() {
        // a big soft dark circle at the same place in every frame (a stage light's shadow): wider than a smudge
        let big: Vec<Frame> = (0..10).map(|i| sky(i + 1, Some((0.3, 0.6, 0.2)), 0.04)).collect();
        let (_, spots) = spot_map(&big, &Params::default()).expect("a map");
        assert!(spots.is_empty(), "too wide to be dust: {spots:?}");
        // ten small fixed discs: more candidates than dust makes
        let busy: Vec<Frame> = (0..10)
            .map(|i| {
                let mut f = sky(i + 1, None, 0.0);
                for k in 0..10 {
                    let (cx, cy) = (0.12 + 0.19 * (k % 5) as f32, 0.25 + 0.3 * (k / 5) as f32);
                    for y in 0..H {
                        for x in 0..W {
                            let d2 = ((x as f32 / W as f32 - cx) * W as f32).powi(2) + ((y as f32 / H as f32 - cy) * W as f32 * 107.0 / 160.0).powi(2);
                            f.luma[y * W + x] *= 1.0 - 0.03 * (-d2 / (6.0f32 * 6.0)).exp();
                        }
                    }
                }
                f
            })
            .collect();
        match spot_map(&busy, &Params::default()) {
            Err(SpotError::Noisy(n)) => assert!(n > 5, "{n}"),
            other => panic!("expected Noisy, got {:?}", other.map(|(_, s)| s.len())),
        }
    }

    #[test]
    fn a_dark_night_sky_is_not_judged() {
        // too dark everywhere: no pixel is judged, so no spot can be claimed
        let frames: Vec<Frame> = (0..10)
            .map(|i| {
                let mut f = sky(i + 1, Some((0.62, 0.35, 0.045)), 0.03);
                for v in f.luma.iter_mut() {
                    *v *= 0.1;
                }
                f
            })
            .collect();
        let (map, spots) = spot_map(&frames, &Params::default()).expect("a map");
        assert!(spots.is_empty() && map.median.iter().all(|v| v.is_nan()), "nothing judged in the dark");
    }
}
