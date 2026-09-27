//! How much of a frame is blown out, and in how big a piece.
//!
//! `ImageStats::clip_high` (the tone measurement, on the 320 px thumbnail) is
//! one number for the whole frame: the fraction of pixels at or above luma
//! 251. It can't tell one large blown patch (a sun-lit dress) from sparkle
//! scattered through leaves, and it only tags a frame at 5%, which most frames
//! with a visibly blown patch never reach. This adds the
//! piece: the largest connected blown region, plus a looser near-white band so a
//! patch just under the clip still shows.
//!
//! Measured on a 512 x 512 copy of the camera's embedded preview (the one
//! [`crate::rgb_for_blown`] makes), in the analysis decode.
//! It describes the preview the camera rendered, not the raw's latitude.

use serde::{Deserialize, Serialize};

/// Luma at or above this is blown. `ImageStats::clip_high` uses the same line,
/// computed the same way (Rec. 709 luma, not a single channel), so a saturated
/// red or blue, which has a low luma, is not counted as blown white.
pub(crate) const BLOWN_LUMA: f64 = 251.0;
/// Luma at or above this is near-white: the looser band.
pub(crate) const NEAR_WHITE_LUMA: f64 = 235.0;

/// Fractions of the frame, 0..1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BlownArea {
    /// Pixels at or above [`BLOWN_LUMA`].
    pub blown: f32,
    /// Pixels at or above [`NEAR_WHITE_LUMA`] (includes the blown ones).
    pub near_white: f32,
    /// The largest 4-connected group of blown pixels.
    pub largest_blown: f32,
    /// The largest 4-connected group of near-white pixels.
    pub largest_near_white: f32,
}

/// Measure [`BlownArea`] of an RGB image. `None` for an empty image.
pub(crate) fn blown_of(rgb: &image::RgbImage) -> Option<BlownArea> {
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    let n = w * h;
    if n == 0 {
        return None;
    }
    let mut blown = vec![false; n];
    let mut near = vec![false; n];
    for (i, p) in rgb.pixels().enumerate() {
        let [r, g, b] = p.0;
        let l = 0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64;
        blown[i] = l >= BLOWN_LUMA;
        near[i] = l >= NEAR_WHITE_LUMA;
    }
    let count = |m: &[bool]| m.iter().filter(|x| **x).count();
    let frac = |k: usize| (k as f64 / n as f64) as f32;
    Some(BlownArea {
        blown: frac(count(&blown)),
        near_white: frac(count(&near)),
        largest_blown: frac(largest_region(&blown, w, h)),
        largest_near_white: frac(largest_region(&near, w, h)),
    })
}


/// For the `blown_probe` example: decode `path`'s preview and measure it,
/// returning the area with the milliseconds the decode took, the resize to
/// the 512 px copy took, and `blown_of` took. Not used by the app.
#[doc(hidden)]
pub fn blown_probe(path: &str) -> Option<(BlownArea, f64, f64, f64)> {
    let canon = storylight_ingest::pathkey::from_path(std::path::Path::new(path));
    let t0 = std::time::Instant::now();
    let rgb = crate::guarded_decode(&canon, crate::preview_full_rgb_inner)?;
    let decode_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = std::time::Instant::now();
    let small = crate::rgb_for_blown(&crate::analysis_small(&rgb));
    let resize_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let t2 = std::time::Instant::now();
    let area = blown_of(&small)?;
    Some((area, decode_ms, resize_ms, t2.elapsed().as_secs_f64() * 1000.0))
}

/// Size in pixels of the largest 4-connected run of `true` in a `w` x `h` mask.
pub(crate) fn largest_region(mask: &[bool], w: usize, h: usize) -> usize {
    let mut seen = vec![false; mask.len()];
    let mut stack: Vec<usize> = Vec::new();
    let mut best = 0;
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let mut size = 0;
        while let Some(i) = stack.pop() {
            size += 1;
            let (x, y) = (i % w, i / w);
            let mut visit = |j: usize| {
                if mask[j] && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < w {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - w);
            }
            if y + 1 < h {
                visit(i + w);
            }
        }
        best = best.max(size);
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, v: u8) -> image::RgbImage {
        image::RgbImage::from_pixel(w, h, image::Rgb([v, v, v]))
    }

    #[test]
    fn an_all_white_frame_is_one_blown_region() {
        let b = blown_of(&solid(64, 64, 255)).unwrap();
        assert_eq!((b.blown, b.near_white, b.largest_blown, b.largest_near_white), (1.0, 1.0, 1.0, 1.0));
    }

    #[test]
    fn a_frame_with_nothing_blown_reports_zero() {
        let b = blown_of(&solid(64, 64, 120)).unwrap();
        assert_eq!(b, BlownArea::default());
    }

    #[test]
    fn a_half_white_frame_is_half_blown_in_one_piece() {
        let img = image::RgbImage::from_fn(64, 64, |x, _| if x < 32 { image::Rgb([255, 255, 255]) } else { image::Rgb([10, 10, 10]) });
        let b = blown_of(&img).unwrap();
        assert!((b.blown - 0.5).abs() < 1e-6 && (b.largest_blown - 0.5).abs() < 1e-6, "{b:?}");
    }

    /// The same number of blown pixels, scattered or in one block: the totals
    /// match and the largest region tells them apart.
    #[test]
    fn scattered_specks_and_one_block_have_the_same_total_but_different_largest_region() {
        // 16 blown pixels each, on a 64 x 64 frame.
        let specks = image::RgbImage::from_fn(64, 64, |x, y| {
            if x % 16 == 0 && y % 16 == 0 { image::Rgb([255, 255, 255]) } else { image::Rgb([20, 20, 20]) }
        });
        let block = image::RgbImage::from_fn(64, 64, |x, y| {
            if x < 4 && y < 4 { image::Rgb([255, 255, 255]) } else { image::Rgb([20, 20, 20]) }
        });
        let (s, b) = (blown_of(&specks).unwrap(), blown_of(&block).unwrap());
        assert_eq!(s.blown, b.blown);
        assert!((s.largest_blown - 1.0 / 4096.0).abs() < 1e-9, "specks: {s:?}");
        assert!((b.largest_blown - 16.0 / 4096.0).abs() < 1e-9, "block: {b:?}");
    }

    #[test]
    fn near_white_is_a_looser_band_than_blown() {
        let b = blown_of(&solid(32, 32, 240)).unwrap();
        assert_eq!((b.blown, b.largest_blown), (0.0, 0.0));
        assert_eq!((b.near_white, b.largest_near_white), (1.0, 1.0));
    }

    #[test]
    fn a_saturated_colour_is_not_blown() {
        let red = image::RgbImage::from_pixel(32, 32, image::Rgb([255, 0, 0]));
        assert_eq!(blown_of(&red).unwrap(), BlownArea::default());
    }
}
