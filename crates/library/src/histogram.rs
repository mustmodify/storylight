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
        mean_rgb: [sum[0] as f64 / total, sum[1] as f64 / total, sum[2] as f64 / total],
    })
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
