//! The numbers about a developed picture, for `histogram_get` (#623): a 64-bin brightness
//! histogram, the brightness at a few percentiles, how much of the picture sits at the very
//! bottom and top of each channel, and the mean colour.
//!
//! This reads a picture as it comes out of Develop (the edit applied), 8 bits a channel, as
//! it would be saved or shown. It is not the tone measurement of `crate::tone`, which reads the
//! 320 px thumbnail of the photo as shot and feeds the rank and the tags; this one answers "what
//! did my edit do to the picture?". Brightness is the same Rec. 709 luma, on the encoded values.

use serde::Serialize;

/// Bins of the brightness histogram.
pub const BINS: usize = 64;

/// A developed picture, measured.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PictureHistogram {
    pub width: u32,
    pub height: u32,
    /// The share of pixels (0..1) in each of 64 equal brightness bands, darkest first.
    pub luma_bins: Vec<f64>,
    /// Brightness (0..255) below which 2%, 10%, 50%, 90% and 98% of the pixels lie: the
    /// smallest brightness that at least that share of the pixels do not exceed.
    pub p2: u8,
    pub p10: u8,
    pub p50: u8,
    pub p90: u8,
    pub p98: u8,
    /// The share of pixels (0..1) with the red, green, blue channel at 0.
    pub clipped_low: [f64; 3],
    /// The share of pixels (0..1) with the red, green, blue channel at 255.
    pub clipped_high: [f64; 3],
    /// Mean red, green, blue, 0..255.
    pub mean_rgb: [f64; 3],
    /// The mean red over the mean green and the mean blue over the mean green (the colour as a cast, 1.0 and 1.0 for a grey): what two spots are
    /// compared by when they are to match (#1095). Null for a picture with no green at all.
    pub r_over_g: Option<f64>,
    pub b_over_g: Option<f64>,
}

/// Measure `w` x `h` RGB8 pixels. None when there are none, or the buffer is not that size.
pub fn measure_rgb8(w: u32, h: u32, rgb: &[u8]) -> Option<PictureHistogram> {
    let n = w as usize * h as usize;
    if n == 0 || rgb.len() != n * 3 {
        return None;
    }
    let mut luma = [0u64; 256];
    let (mut low, mut high, mut sum) = ([0u64; 3], [0u64; 3], [0u64; 3]);
    for px in rgb.chunks_exact(3) {
        let l = (0.2126 * px[0] as f64 + 0.7152 * px[1] as f64 + 0.0722 * px[2] as f64).round() as usize;
        luma[l.min(255)] += 1;
        for c in 0..3 {
            sum[c] += px[c] as u64;
            low[c] += (px[c] == 0) as u64;
            high[c] += (px[c] == 255) as u64;
        }
    }
    let total = n as f64;
    let at = |share: f64| -> u8 {
        let need = share * total;
        let mut seen = 0u64;
        for (v, c) in luma.iter().enumerate() {
            seen += c;
            if seen as f64 >= need {
                return v as u8;
            }
        }
        255
    };
    let mut luma_bins = vec![0.0; BINS];
    for (v, c) in luma.iter().enumerate() {
        luma_bins[v * BINS / 256] += *c as f64 / total;
    }
    let share = |a: [u64; 3]| [a[0] as f64 / total, a[1] as f64 / total, a[2] as f64 / total];
    let mean_rgb = [sum[0] as f64 / total, sum[1] as f64 / total, sum[2] as f64 / total];
    let ratio = |a: f64| (mean_rgb[1] > 0.0).then(|| (a / mean_rgb[1] * 1e4).round() / 1e4);
    Some(PictureHistogram {
        width: w,
        height: h,
        luma_bins,
        p2: at(0.02),
        p10: at(0.10),
        p50: at(0.50),
        p90: at(0.90),
        p98: at(0.98),
        clipped_low: share(low),
        clipped_high: share(high),
        mean_rgb,
        r_over_g: ratio(mean_rgb[0]),
        b_over_g: ratio(mean_rgb[2]),
    })
}

/// The numbers of the pixels inside `b` = `[left, top, right, bottom]`, fractions of the picture (0 to 1, from the top-left); None for a box with no pixels
/// or a buffer that is not `w` x `h` (#1095). The one door every region measure goes through: a face, a person or a box the caller names.
pub fn measure_rgb8_box(w: u32, h: u32, rgb: &[u8], b: [f32; 4]) -> Option<PictureHistogram> {
    if rgb.len() != w as usize * h as usize * 3 || b.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let (x0, x1) = (((b[0].max(0.0) * w as f32).floor() as u32).min(w), ((b[2].max(0.0) * w as f32).ceil() as u32).min(w));
    let (y0, y1) = (((b[1].max(0.0) * h as f32).floor() as u32).min(h), ((b[3].max(0.0) * h as f32).ceil() as u32).min(h));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut part = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 3) as usize);
    for y in y0..y1 {
        let from = ((y * w + x0) * 3) as usize;
        part.extend_from_slice(&rgb[from..from + ((x1 - x0) * 3) as usize]);
    }
    measure_rgb8(x1 - x0, y1 - y0, &part)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey ramp of 256 pixels, one of each brightness, has the percentiles of a uniform
    /// spread, an even histogram, and one pixel clipped at each end.
    #[test]
    fn a_grey_ramp_has_the_percentiles_of_an_even_spread() {
        let rgb: Vec<u8> = (0..=255u8).flat_map(|v| [v, v, v]).collect();
        let h = measure_rgb8(256, 1, &rgb).unwrap();
        assert_eq!((h.p2, h.p10, h.p50, h.p90, h.p98), (5, 25, 127, 230, 250));
        assert_eq!(h.luma_bins.len(), 64);
        assert!(h.luma_bins.iter().all(|b| (b - 4.0 / 256.0).abs() < 1e-12), "even: {:?}", h.luma_bins);
        assert_eq!(h.clipped_low, [1.0 / 256.0; 3]);
        assert_eq!(h.clipped_high, [1.0 / 256.0; 3]);
        assert!(h.mean_rgb.iter().all(|m| (m - 127.5).abs() < 1e-9));
        assert!((h.luma_bins.iter().sum::<f64>() - 1.0).abs() < 1e-9, "the bins are shares of the whole");
    }

    /// #1095: a box on a known flat patch returns that patch's colour and nothing of the rest; the cast ratios are R/G and B/G.
    #[test]
    fn a_box_on_a_flat_patch_returns_its_colour() {
        // 10 x 4: the left half warm, the right half blue
        let rgb: Vec<u8> = (0..4).flat_map(|_| (0..10).flat_map(|x| if x < 5 { [200u8, 100, 50] } else { [20u8, 40, 160] })).collect();
        let left = measure_rgb8_box(10, 4, &rgb, [0.0, 0.0, 0.5, 1.0]).unwrap();
        assert_eq!((left.width, left.height), (5, 4));
        assert_eq!(left.mean_rgb, [200.0, 100.0, 50.0]);
        assert_eq!((left.r_over_g, left.b_over_g), (Some(2.0), Some(0.5)));
        let right = measure_rgb8_box(10, 4, &rgb, [0.5, 0.25, 1.0, 0.75]).unwrap();
        assert_eq!((right.width, right.height), (5, 2));
        assert_eq!(right.mean_rgb, [20.0, 40.0, 160.0]);
        assert_eq!((right.r_over_g, right.b_over_g), (Some(0.5), Some(4.0)));
        // a box with no pixels, outside the picture, backwards or not a number, and a wrong-size buffer, give nothing
        assert!(measure_rgb8_box(10, 4, &rgb, [0.5, 0.5, 0.5, 0.9]).is_none());
        assert!(measure_rgb8_box(10, 4, &rgb, [0.8, 0.0, 0.2, 1.0]).is_none());
        assert!(measure_rgb8_box(10, 4, &rgb, [f32::NAN, 0.0, 1.0, 1.0]).is_none());
        assert!(measure_rgb8_box(10, 4, &rgb[..10], [0.0, 0.0, 1.0, 1.0]).is_none());
        // the whole picture is what measure_rgb8 says
        assert_eq!(measure_rgb8_box(10, 4, &rgb, [0.0, 0.0, 1.0, 1.0]), measure_rgb8(10, 4, &rgb));
        // no green: no ratio, not a division by zero
        let red: Vec<u8> = (0..4).flat_map(|_| [255u8, 0, 0]).collect();
        assert_eq!(measure_rgb8(2, 2, &red).unwrap().r_over_g, None);
    }

    /// Each channel is counted on its own: a pure red picture clips red high and green and blue low.
    #[test]
    fn clipping_is_counted_per_channel() {
        let rgb: Vec<u8> = (0..100).flat_map(|_| [255u8, 0, 0]).collect();
        let h = measure_rgb8(10, 10, &rgb).unwrap();
        assert_eq!(h.clipped_high, [1.0, 0.0, 0.0]);
        assert_eq!(h.clipped_low, [0.0, 1.0, 1.0]);
        assert_eq!(h.mean_rgb, [255.0, 0.0, 0.0]);
        // Rec. 709: red is 0.2126 of the brightness, so 54.
        assert_eq!((h.p2, h.p50, h.p98), (54, 54, 54));
    }

    #[test]
    fn nothing_to_measure_is_none() {
        assert!(measure_rgb8(0, 0, &[]).is_none());
        assert!(measure_rgb8(2, 2, &[0; 3]).is_none(), "a buffer that is not w x h x 3");
    }
}
