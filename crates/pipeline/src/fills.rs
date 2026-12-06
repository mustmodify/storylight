//! Remove's fills (#913, slice 3b-1): the patches the fill engine made for a photo's spots, in a form the viewport can write
//! into the working image BEFORE tone and colour, at any size the photo is drawn at.
//!
//! A patch is made ONCE per spot, at the working image's resolution, in the UPRIGHT picture (the way the user saw it when
//! placing the spot: orientation applied, not cropped). The working image is stored un-oriented, and a raw's 100 % window is
//! twice its resolution, so [`FillPatch::render`] maps a patch into a stored frame of any size: it walks the target pixels,
//! finds each one's place in the patch through the orientation (`stored_to_upright`), samples it bilinearly, and adds grain
//! matched to the photo's own noise ([`NoiseTable`], per brightness band, scaled to the size with `at_site`). The grain is
//! seeded by the patch (photo key, spot id and position), so it is the same on every draw and does not shimmer when another
//! slider re-renders; a render at another size uses the same seed at that size.
//!
//! Pure CPU: the viewport blends the rendered patch over the pixels under it on the GPU (`Viewport::set_fills`).

use crate::noise::{NoiseTable, FLOOR};

/// One spot's fill: the picture's pixels inside `rect`, linear, with the alpha that blends them over the photo (the
/// feathered edge of the spot).
#[derive(Clone, Debug, PartialEq)]
pub struct FillPatch {
    /// Where the patch sits in the upright picture, as fractions of its width and height: `[x0, y0, x1, y1]`.
    pub rect: [f32; 4],
    /// The patch's size in pixels (at the working image's resolution): `w` x `h`, `rgb` is `w * h * 3` linear floats (white 1.0,
    /// may exceed it), `alpha` is `w * h` in 0..1.
    pub w: u32,
    pub h: u32,
    pub rgb: Vec<f32>,
    pub alpha: Vec<f32>,
    /// What the grain is drawn from: the photo's key, the spot's id and its position, mixed by the caller.
    pub seed: u64,
}

/// A patch drawn into a stored frame: pixels `x`, `y`, `w`, `h` of that frame, `rgba` (`w * h * 4` floats): the fill, linear, and
/// the alpha to blend it by.
#[derive(Clone, Debug, PartialEq)]
pub struct Rendered {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<f32>,
}

/// Where a point of the STORED picture (`s` across, `t` down, 0..1) shows in the UPRIGHT one, for an EXIF orientation 1..8.
pub fn stored_to_upright(orientation: u32, s: f32, t: f32) -> (f32, f32) {
    match orientation {
        2 => (1.0 - s, t),
        3 => (1.0 - s, 1.0 - t),
        4 => (s, 1.0 - t),
        5 => (t, s),
        6 => (1.0 - t, s),
        7 => (1.0 - t, 1.0 - s),
        8 => (t, 1.0 - s),
        _ => (s, t),
    }
}

/// The inverse: where a point of the upright picture is in the stored one.
pub fn upright_to_stored(orientation: u32, u: f32, v: f32) -> (f32, f32) {
    match orientation {
        2 => (1.0 - u, v),
        3 => (1.0 - u, 1.0 - v),
        4 => (u, 1.0 - v),
        5 => (v, u),
        6 => (v, 1.0 - u),
        7 => (1.0 - v, 1.0 - u),
        8 => (1.0 - v, u),
        _ => (u, v),
    }
}

/// splitmix64: a good 64-bit mix for a counter.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A standard normal number drawn from `seed` and the pixel (Box-Muller on two hashes): the same for the same arguments.
fn gauss(seed: u64, x: u32, y: u32) -> f32 {
    let h = mix(seed ^ mix(((x as u64) << 32) | y as u64));
    let u1 = (((h >> 40) as f32) + 1.0) / 16_777_217.0; // (0, 1)
    let u2 = ((mix(h) >> 40) as f32) / 16_777_216.0; // [0, 1)
    (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos()
}

/// The stored-frame rectangle `[x, y, w, h]` (pixels) that an upright rectangle of the same kind covers, for a picture whose stored frame is
/// `stored_w` x `stored_h` and whose EXIF orientation is `o`. The upright rectangle is clipped to the upright picture first; `None` if
/// nothing is left.
pub fn stored_rect(o: u32, stored_w: u32, stored_h: u32, upright: [u32; 4]) -> Option<[u32; 4]> {
    let (uw, uh) = if matches!(o, 5..=8) { (stored_h, stored_w) } else { (stored_w, stored_h) };
    let (x0, y0) = (upright[0].min(uw), upright[1].min(uh));
    let (x1, y1) = ((upright[0] + upright[2]).min(uw), (upright[1] + upright[3]).min(uh));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    // the two opposite corners of the upright rectangle (pixel centres), taken to the stored frame
    let (a, b) = (upright_px_to_stored(o, stored_w, stored_h, x0, y0), upright_px_to_stored(o, stored_w, stored_h, x1 - 1, y1 - 1));
    let (sx0, sx1) = (a.0.min(b.0), a.0.max(b.0));
    let (sy0, sy1) = (a.1.min(b.1), a.1.max(b.1));
    Some([sx0, sy0, sx1 - sx0 + 1, sy1 - sy0 + 1])
}

/// The stored pixel an upright pixel `(u, v)` is, for orientation `o` (integer form of [`upright_to_stored`]).
pub fn upright_px_to_stored(o: u32, stored_w: u32, stored_h: u32, u: u32, v: u32) -> (u32, u32) {
    let (cw, ch) = (stored_w, stored_h);
    match o {
        2 => (cw - 1 - u, v),
        3 => (cw - 1 - u, ch - 1 - v),
        4 => (u, ch - 1 - v),
        5 => (v, u),
        6 => (v, ch - 1 - u),
        7 => (cw - 1 - v, ch - 1 - u),
        8 => (cw - 1 - v, u),
        _ => (u, v),
    }
}

/// Turn a crop of the stored frame (`w` x `h`, 3 floats a pixel) upright for orientation `o`: the turned crop is `h` x `w` for the
/// transposing orientations (5 to 8), else `w` x `h`. The crop is the part `stored_rect` named, so its pixels are the upright
/// rectangle's, in the upright rectangle's order.
pub fn turn_upright(o: u32, w: u32, h: u32, rgb: &[f32]) -> (u32, u32, Vec<f32>) {
    let (uw, uh) = if matches!(o, 5..=8) { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(rgb.len());
    for v in 0..uh {
        for u in 0..uw {
            let (sx, sy) = upright_px_to_stored(o, w, h, u, v);
            let i = (sy * w + sx) as usize * 3;
            out.extend_from_slice(&rgb[i..i + 3]);
        }
    }
    (uw, uh, out)
}

impl Rendered {
    /// The part of the patch inside `rect` (`[x, y, w, h]` of the frame), in `rect`'s own pixels (a 100 % window's); `None` if none is.
    pub fn clip(&self, rect: [u32; 4]) -> Option<Rendered> {
        let (x0, y0) = (self.x.max(rect[0]), self.y.max(rect[1]));
        let (x1, y1) = ((self.x + self.w).min(rect[0] + rect[2]), (self.y + self.h).min(rect[1] + rect[3]));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for y in y0..y1 {
            let row = ((y - self.y) as usize * self.w as usize + (x0 - self.x) as usize) * 4;
            rgba.extend_from_slice(&self.rgba[row..row + w as usize * 4]);
        }
        Some(Rendered { x: x0 - rect[0], y: y0 - rect[1], w, h, rgba })
    }
}

impl FillPatch {
    /// Is the patch well formed (a non-empty rect of the picture, the pixel counts agreeing with `w` and `h`)?
    pub fn valid(&self) -> bool {
        let [x0, y0, x1, y1] = self.rect;
        self.w > 0
            && self.h > 0
            && x1 > x0
            && y1 > y0
            && self.rect.iter().all(|v| v.is_finite())
            && self.rgb.len() == self.w as usize * self.h as usize * 3
            && self.alpha.len() == self.w as usize * self.h as usize
    }

    /// The patch's box in the STORED picture, as fractions `[s0, t0, s1, t1]`.
    pub fn stored_bounds(&self, orientation: u32) -> [f32; 4] {
        let [x0, y0, x1, y1] = self.rect;
        let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(u, v)| upright_to_stored(orientation, u, v));
        let lo = |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::MAX, f32::min);
        let hi = |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::MIN, f32::max);
        [lo(|c| c.0), lo(|c| c.1), hi(|c| c.0), hi(|c| c.1)]
    }

    /// The patch bilinearly sampled at a point of the upright picture: `(r, g, b, alpha)`, alpha 0 outside the patch.
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let [x0, y0, x1, y1] = self.rect;
        if u < x0 || u >= x1 || v < y0 || v >= y1 {
            return [0.0; 4];
        }
        let px = ((u - x0) / (x1 - x0) * self.w as f32 - 0.5).clamp(0.0, self.w as f32 - 1.0);
        let py = ((v - y0) / (y1 - y0) * self.h as f32 - 0.5).clamp(0.0, self.h as f32 - 1.0);
        let (ix, iy) = (px.floor() as usize, py.floor() as usize);
        let (jx, jy) = ((ix + 1).min(self.w as usize - 1), (iy + 1).min(self.h as usize - 1));
        let (fx, fy) = (px - ix as f32, py - iy as f32);
        let at = |x: usize, y: usize| {
            let i = y * self.w as usize + x;
            [self.rgb[i * 3], self.rgb[i * 3 + 1], self.rgb[i * 3 + 2], self.alpha[i]]
        };
        let (a, b, c, d) = (at(ix, iy), at(jx, iy), at(ix, jy), at(jx, jy));
        let mut o = [0.0; 4];
        for k in 0..4 {
            o[k] = (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy;
        }
        o
    }

    /// The patch drawn into a stored frame of `frame_w` x `frame_h` pixels: the pixels its box covers, each with the fill and its
    /// blend alpha, and grain from `noise` (the photo's table AT THIS FRAME's scale: `table.at_site(photosites per pixel)`).
    /// `None` for a patch that is not well formed or lies outside the frame.
    pub fn render(&self, orientation: u32, frame_w: u32, frame_h: u32, noise: &NoiseTable) -> Option<Rendered> {
        if !self.valid() || frame_w == 0 || frame_h == 0 {
            return None;
        }
        let [s0, t0, s1, t1] = self.stored_bounds(orientation);
        let x0 = ((s0 * frame_w as f32).floor().max(0.0)) as u32;
        let y0 = ((t0 * frame_h as f32).floor().max(0.0)) as u32;
        let x1 = ((s1 * frame_w as f32).ceil().min(frame_w as f32)) as u32;
        let y1 = ((t1 * frame_h as f32).ceil().min(frame_h as f32)) as u32;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let mut rgba = vec![0.0f32; w as usize * h as usize * 4];
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x0 + x, y0 + y);
                let (s, t) = ((fx as f32 + 0.5) / frame_w as f32, (fy as f32 + 0.5) / frame_h as f32);
                let (u, v) = stored_to_upright(orientation, s, t);
                let [mut r, mut g, mut b, a] = self.sample(u, v);
                if a > 0.0005 {
                    // Grain in the square root of brightness, where the table is measured; added to all three channels alike, so the
                    // fill keeps the colour it was made with.
                    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    let root = (luma.max(0.0) + FLOOR).sqrt();
                    let noisy = root + gauss(self.seed, fx, fy) * noise.spread_at(luma);
                    let delta = (noisy * noisy - FLOOR).max(0.0) - luma.max(0.0);
                    (r, g, b) = ((r + delta).max(0.0), (g + delta).max(0.0), (b + delta).max(0.0));
                }
                let i = (y as usize * w as usize + x as usize) * 4;
                rgba[i..i + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
        Some(Rendered { x: x0, y: y0, w, h, rgba })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: NoiseTable = NoiseTable { spread: [0.0; crate::noise::BANDS] };

    fn flat(rect: [f32; 4], w: u32, h: u32, rgb: [f32; 3], alpha: f32, seed: u64) -> FillPatch {
        FillPatch {
            rect,
            w,
            h,
            rgb: (0..w * h).flat_map(|_| rgb).collect(),
            alpha: vec![alpha; (w * h) as usize],
            seed,
        }
    }

    /// The eight orientations map a point of the stored picture to the upright one and back; the corners go where a turned photo's do.
    #[test]
    fn the_orientations_are_inverses_and_turn_the_corners_as_exif_says() {
        for o in 1..=8u32 {
            for &(s, t) in &[(0.0, 0.0), (1.0, 0.0), (0.3, 0.8), (0.9, 0.1)] {
                let (u, v) = stored_to_upright(o, s, t);
                let (s2, t2) = upright_to_stored(o, u, v);
                assert!((s - s2).abs() < 1e-6 && (t - t2).abs() < 1e-6, "orientation {o}: ({s},{t}) came back as ({s2},{t2})");
            }
        }
        // 6: the stored top-left corner is at the upright top-right (a clockwise quarter turn); 8: at the bottom-left.
        assert_eq!(stored_to_upright(6, 0.0, 0.0), (1.0, 0.0));
        assert_eq!(stored_to_upright(8, 0.0, 0.0), (0.0, 1.0));
        assert_eq!(stored_to_upright(3, 0.0, 0.0), (1.0, 1.0));
        // They agree with the quarter-turn composition the shader uses: a clockwise turn of orientation 1 is 6.
        assert_eq!(crate::compose_quarter_turns(1, 1), 6);
    }

    /// An opaque flat patch drawn at its own scale fills exactly its box, whatever the orientation, and nothing else is touched.
    #[test]
    fn a_patch_covers_its_box_in_the_stored_frame_for_every_orientation() {
        for o in 1..=8u32 {
            // the patch's box in the upright picture: a 4:3 frame (stored 400 x 300, or 300 x 400 for the turned orientations)
            let (fw, fh) = if matches!(o, 5..=8) { (300u32, 400u32) } else { (400, 300) };
            let patch = flat([0.25, 0.5, 0.5, 0.75], 10, 10, [0.5, 0.25, 0.125], 1.0, 1);
            let r = patch.render(o, fw, fh, &NONE).expect("inside the frame");
            let b = patch.stored_bounds(o);
            assert!((r.x as f32 - b[0] * fw as f32).abs() <= 1.0 && (r.y as f32 - b[1] * fh as f32).abs() <= 1.0, "orientation {o}: box starts at ({}, {})", r.x, r.y);
            assert!(((r.w as f32) - (b[2] - b[0]) * fw as f32).abs() <= 2.0 && ((r.h as f32) - (b[3] - b[1]) * fh as f32).abs() <= 2.0, "orientation {o}: {} x {}", r.w, r.h);
            let mid = ((r.h / 2 * r.w + r.w / 2) * 4) as usize;
            for (got, want) in r.rgba[mid..mid + 4].iter().zip([0.5f32, 0.25, 0.125, 1.0]) {
                assert!((got - want).abs() < 1e-4, "orientation {o}: the middle is the fill ({got} vs {want})");
            }
        }
        // a patch outside the frame draws nothing
        assert!(flat([1.5, 1.5, 2.0, 2.0], 4, 4, [1.0; 3], 1.0, 1).render(1, 100, 100, &NONE).is_none());
        let mut bad = flat([0.1, 0.1, 0.2, 0.2], 4, 4, [1.0; 3], 1.0, 1);
        bad.alpha.pop();
        assert!(!bad.valid() && bad.render(1, 100, 100, &NONE).is_none(), "pixel counts that do not agree are refused");
    }

    /// A patch with a gradient drawn at the working scale and at twice it (a raw's 100 % window) is the same picture: the value at
    /// the same place of the photo agrees, and the 2x draw has four times the pixels.
    #[test]
    fn the_same_patch_at_twice_the_size_shows_the_same_picture() {
        let (w, h) = (16u32, 16u32);
        let patch = FillPatch {
            rect: [0.25, 0.25, 0.5, 0.5],
            w,
            h,
            rgb: (0..w * h).flat_map(|i| { let v = (i % w) as f32 / w as f32; [v, v, v] }).collect(),
            alpha: vec![1.0; (w * h) as usize],
            seed: 7,
        };
        let one = patch.render(1, 200, 200, &NONE).unwrap();
        let two = patch.render(1, 400, 400, &NONE).unwrap();
        assert_eq!((one.w, one.h), (50, 50));
        assert_eq!((two.w, two.h), (100, 100));
        // the same place of the photo: x = 0.375 across (a quarter of the patch's width in)
        let a = one.rgba[((25 * one.w + (75 - one.x)) * 4) as usize];
        let b = two.rgba[((50 * two.w + (150 - two.x)) * 4) as usize];
        assert!((a - b).abs() < 0.03, "{a} vs {b}");
    }

    /// The grain is matched to the table: its spread, in the square root of brightness, is the band's; the same seed draws the
    /// same grain; another seed draws another; it does not shift the fill's mean.
    #[test]
    fn the_grain_has_the_tables_spread_and_is_the_same_every_draw() {
        let luma = 0.18f32;
        let patch = flat([0.0, 0.0, 1.0, 1.0], 8, 8, [luma; 3], 1.0, 42);
        let mut table = NoiseTable::default();
        table.spread = [0.02; crate::noise::BANDS];
        let r = patch.render(1, 128, 128, &table).unwrap();
        let roots: Vec<f32> = r.rgba.chunks(4).map(|p| (p[0].max(0.0) + FLOOR).sqrt()).collect();
        let mean = roots.iter().sum::<f32>() / roots.len() as f32;
        let sd = (roots.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / roots.len() as f32).sqrt();
        let want = 0.02;
        assert!((sd - want).abs() < 0.1 * want, "grain spread {sd}, the table's {want}");
        assert!((mean - (luma + FLOOR).sqrt()).abs() < 0.002, "the mean stays: {mean}");
        assert_eq!(patch.render(1, 128, 128, &table).unwrap(), r, "the same seed, the same grain");
        let other = FillPatch { seed: 43, ..patch.clone() };
        assert_ne!(other.render(1, 128, 128, &table).unwrap().rgba, r.rgba, "another seed, another grain");
        // a band the table says is quiet is quiet: the spread follows the fill's own brightness
        let mut by_band = NoiseTable::default();
        by_band.spread = [0.0, 0.0, 0.05, 0.0, 0.0, 0.0, 0.0, 0.0];
        let bright = flat([0.0, 0.0, 1.0, 1.0], 4, 4, [0.9; 3], 1.0, 1).render(1, 64, 64, &by_band).unwrap();
        assert!(bright.rgba.chunks(4).all(|p| (p[0] - 0.9).abs() < 1e-5), "a bright fill is in a band with no grain");
    }

    /// A transparent part of a patch draws no grain (the fill is not there).
    #[test]
    fn no_grain_where_the_fill_is_not_blended() {
        let patch = flat([0.0, 0.0, 1.0, 1.0], 4, 4, [0.3; 3], 0.0, 9);
        let mut t = NoiseTable::default();
        t.spread = [0.03; crate::noise::BANDS];
        let r = patch.render(1, 32, 32, &t).unwrap();
        assert!(r.rgba.chunks(4).all(|p| p[3] == 0.0 && p[0] == 0.3), "alpha 0: the fill as it was, no grain");
    }

    /// The mapping is the one ingest's `orient` makes (the display's too, XC-14): for every tag, each upright pixel of a turned picture
    /// of distinct pixels maps back to the stored pixel `orient` put there.
    #[test]
    fn the_mapping_is_the_one_ingests_orient_makes_for_all_eight_tags() {
        let (w, h) = (6u32, 4u32);
        let stored = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8 * 30, y as u8 * 40, 7]));
        for o in 1u32..=8 {
            let upright = storylight_ingest::orient(stored.clone(), o);
            let (uw, uh) = upright.dimensions();
            for v in 0..uh {
                for u in 0..uw {
                    let (s, t) = upright_to_stored(o, (u as f32 + 0.5) / uw as f32, (v as f32 + 0.5) / uh as f32);
                    let (px, py) = (((s * w as f32).floor() as u32).min(w - 1), ((t * h as f32).floor() as u32).min(h - 1));
                    assert_eq!(stored.get_pixel(px, py), upright.get_pixel(u, v), "tag {o}: upright ({u},{v})");
                }
            }
        }
    }

    #[test]
    fn a_patch_is_clipped_to_a_window_in_the_windows_own_pixels() {
        let r = Rendered { x: 10, y: 20, w: 4, h: 3, rgba: (0..4 * 3 * 4).map(|i| i as f32).collect() };
        let c = r.clip([12, 21, 100, 100]).unwrap();
        assert_eq!((c.x, c.y, c.w, c.h), (0, 0, 2, 2), "its corner is the window's origin");
        assert_eq!(c.rgba[0..4], r.rgba[(1 * 4 + 2) * 4..(1 * 4 + 2) * 4 + 4], "the first pixel is the patch's pixel (2, 1)");
        assert!(r.clip([0, 0, 5, 5]).is_none() && r.clip([20, 20, 5, 5]).is_none(), "a window that misses it gets nothing");
        let inside = r.clip([5, 15, 50, 50]).unwrap();
        assert_eq!((inside.x, inside.y, inside.w, inside.h), (5, 5, 4, 3), "a window around it keeps all, shifted");
    }

    /// The rectangle a crop is taken from, and the turn after it, give exactly the upright rectangle of the turned picture, for all eight
    /// orientations: the same pixels `orient` makes (XC-14 again, in integers).
    #[test]
    fn a_crop_of_the_stored_frame_turned_upright_is_the_upright_rectangle() {
        let (w, h) = (7u32, 5u32);
        let stored = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8 * 30, y as u8 * 40, 9]));
        for o in 1u32..=8 {
            let upright = storylight_ingest::orient(stored.clone(), o);
            let (uw, uh) = upright.dimensions();
            for rect in [[0, 0, uw, uh], [1, 1, 3, 2], [uw - 2, uh - 3, 5, 5], [2, 0, 1, uh]] {
                let sr = stored_rect(o, w, h, rect).expect("inside");
                let mut crop = Vec::new();
                for y in sr[1]..sr[1] + sr[3] {
                    for x in sr[0]..sr[0] + sr[2] {
                        crop.extend(stored.get_pixel(x, y).0.iter().map(|&c| f32::from(c)));
                    }
                }
                let (tw, th, turned) = turn_upright(o, sr[2], sr[3], &crop);
                let (ex0, ey0) = (rect[0].min(uw), rect[1].min(uh));
                let (ex1, ey1) = ((rect[0] + rect[2]).min(uw), (rect[1] + rect[3]).min(uh));
                assert_eq!((tw, th), (ex1 - ex0, ey1 - ey0), "orientation {o}, rect {rect:?}");
                for v in 0..th {
                    for u in 0..tw {
                        let want = upright.get_pixel(ex0 + u, ey0 + v).0.map(f32::from);
                        let i = (v * tw + u) as usize * 3;
                        assert_eq!(&turned[i..i + 3], &want, "orientation {o}, rect {rect:?}, pixel ({u},{v})");
                    }
                }
            }
        }
        assert!(stored_rect(1, 10, 10, [20, 20, 5, 5]).is_none());
    }
}
