//! How noisy a photo is, measured from its own pixels (#78).
//!
//! Noise reduction needs to know how big the noise is: a bilateral filter that treats a difference smaller than the noise as
//! "the same surface" and a larger one as an edge. A fixed tolerance (the old `GRAIN`, right to about ISO 3200) does nothing
//! on a frame whose shadows carry four times that noise (JW's `_T1A7296`, ISO 10000), so the tolerance comes from the photo.
//!
//! [`measure`] reads the noise in the square root of brightness, the space the denoise shader compares in, where shot noise
//! is about the same size at every level and read noise grows toward black. It returns one spread per brightness band: a
//! [`NoiseTable`]. It looks at small blocks of the image, takes each block's spread from the pixels' difference to their
//! 3 x 3 average, and in each band trusts the quiet end of its blocks, because a block that holds an edge or a texture has a
//! larger spread than noise alone and a block of pure noise has the smallest.
//!
//! One table per photo, measured once from the as-shot pixels before any Develop slider (Exposure and the tone sliders must not
//! change it), and used by fit view, the 100 % window and the export alike. The table is in PHOTOSITES: a view whose texels
//! each average `site` x `site` photosites carries about `1 / site` of the noise ([`NoiseTable::at_site`]).

/// Brightness bands the table has, in the square root of brightness (floor included), dark to light.
pub const BANDS: usize = 8;

/// The upper edge of each band, in sqrt(brightness + FLOOR). The last is open above.
const EDGES: [f32; BANDS - 1] = [0.10, 0.15, 0.22, 0.32, 0.45, 0.62, 0.82];

/// What the denoise shader adds to brightness before the square root, so black is not a cliff. Keep equal to `FLOOR` in
/// denoise.wgsl.
pub const FLOOR: f32 = 0.002;

/// The spread assumed for an ordinary frame in the square root of brightness, per photosite: about a third of the old fixed
/// tolerance `GRAIN` (0.03, "three times the grain of an R5 at ISO 800"). It is what a band with no usable blocks, or an image
/// that could not be read, falls back to.
pub const BASE_SPREAD: f32 = 0.01;

/// The least a measured band may read, per photosite: a clean frame's real spread (JW's _T1A4849-2 reads 0.002 to 0.006). The
/// luminance filter takes it as it is; the colour filter keeps the ordinary frame's [`BASE_SPREAD`] as its own least (see
/// denoise.wgsl), which is what kept its colour speckle where it was on clean frames.

/// The most a measured band may read, per photosite. The noisiest real band measured is about 0.035 (_T1A7296's lights); a band
/// reading far above that is texture the quiet-blocks rule could not get past (_T1A7747's stage lights read 0.10 to 0.17), and
/// would make the filter smooth the picture itself.
pub const MAX_SPREAD: f32 = 0.05;

/// The least a measured band may read. Written out so the rule above is a number.
pub const MIN_SPREAD: f32 = 0.002;

/// Noise spread per brightness band, in sqrt-brightness units per photosite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoiseTable {
    pub spread: [f32; BANDS],
}

impl Default for NoiseTable {
    fn default() -> Self {
        NoiseTable { spread: [BASE_SPREAD; BANDS] }
    }
}

impl NoiseTable {
    /// The same noise as seen by a view whose texels each average `site` x `site` photosites (a raw's half-size working
    /// image is 2): the spread of an average of `site * site` independent values falls by `site`.
    pub fn at_site(&self, site: f32) -> NoiseTable {
        let k = 1.0 / site.max(1.0);
        NoiseTable { spread: self.spread.map(|s| s * k) }
    }
}

impl NoiseTable {
    /// The spread (sqrt-brightness units, as the table) at a pixel of linear brightness `luma`: the band that brightness falls in.
    pub fn spread_at(&self, luma: f32) -> f32 {
        self.spread[band_of((luma.max(0.0) + FLOOR).sqrt())]
    }
}

fn band_of(s: f32) -> usize {
    EDGES.iter().position(|&e| s < e).unwrap_or(BANDS - 1)
}

/// The blocks looked at are this many pixels on a side.
const BLOCK: usize = 16;

/// Of the blocks in a band, the share (the quiet end) whose spread is trusted as noise.
const QUIET_SHARE: f32 = 0.3;

/// The value taken from the quiet end sits a little under the true spread: a block's own estimate has a relative error of
/// about 1 / sqrt(2 x 227) = 4.7 %, and the median of the quietest 30 % is the 15th percentile of those, about one standard
/// deviation low. This puts it back.
const QUIET_BIAS: f32 = 1.05;

/// Fewest blocks a band needs before its own value is used.
const MIN_BLOCKS: usize = 6;

/// The noise of an image: `luma` is brightness per pixel (linear, white = 1; Rec. 709 weights of the working RGB), `w` x `h`
/// pixels, one pixel per photosite or `site` photosites across. The table is returned PER PHOTOSITE (`site` undoes the
/// averaging).
pub fn measure(luma: &[f32], w: usize, h: usize, site: f32) -> NoiseTable {
    measure_strips(luma, w, h, h, site)
}

/// [`measure`] over an image made of horizontal strips `strip_h` rows high stacked one above the other (a few strips read back
/// from a big image instead of all of it): a block never straddles two strips. `strip_h == h` is the whole image.
pub fn measure_strips(luma: &[f32], w: usize, h: usize, strip_h: usize, site: f32) -> NoiseTable {
    // As the shader's `root` (#999): below black it continues as its tangent at 0, so the noise a dark frame has below black is measured, not hidden.
    let root = |l: f32| if l >= 0.0 { (l + FLOOR).sqrt() } else { FLOOR.sqrt() + l / (2.0 * FLOOR.sqrt()) };
    let mut per_band: [Vec<f32>; BANDS] = Default::default();
    if w >= BLOCK + 2 && strip_h >= BLOCK + 2 && h >= strip_h {
        // Blocks on a grid, a few thousand at most, never the border row/column of a strip (the 3 x 3 average needs both
        // sides).
        let (nx, strips, per_strip) = ((w - 2) / BLOCK, h / strip_h, (strip_h - 2) / BLOCK);
        let ny = strips * per_strip;
        let step = (((nx * ny) as f32 / 4096.0).sqrt().ceil() as usize).max(1);
        for by in (0..ny).step_by(step) {
            for bx in (0..nx).step_by(step) {
                let (x0, y0) = (1 + bx * BLOCK, (by / per_strip) * strip_h + 1 + (by % per_strip) * BLOCK);
                let (mut sum, mut sum2, mut mean_s) = (0.0f64, 0.0f64, 0.0f64);
                for y in y0..y0 + BLOCK {
                    for x in x0..x0 + BLOCK {
                        let mut around = 0.0f32;
                        for dy in 0..3 {
                            for dx in 0..3 {
                                around += root(luma[(y + dy - 1) * w + x + dx - 1]);
                            }
                        }
                        let s = root(luma[y * w + x]);
                        let r = (s - around / 9.0) as f64;
                        sum += r;
                        sum2 += r * r;
                        mean_s += s as f64;
                    }
                }
                let n = (BLOCK * BLOCK) as f64;
                // A pixel minus the 3 x 3 average that includes it has variance sigma^2 * (1 - 1/9) for white noise.
                let spread = ((sum2 / n - (sum / n).powi(2)).max(0.0) / (8.0 / 9.0)).sqrt() as f32;
                per_band[band_of((mean_s / n) as f32)].push(spread);
            }
        }
    }
    let mut table = [f32::NAN; BANDS];
    for (b, blocks) in per_band.iter_mut().enumerate() {
        if blocks.len() >= MIN_BLOCKS {
            blocks.sort_by(|a, b| a.total_cmp(b));
            let upto = ((blocks.len() as f32 * QUIET_SHARE).ceil() as usize).clamp(1, blocks.len());
            // The middle of the quiet end: the median of the lowest share.
            table[b] = blocks[upto / 2] * QUIET_BIAS;
        }
    }
    // A band with too few blocks takes its nearest measured neighbour (noise changes smoothly with brightness), else the
    // base spread; no band reads below MIN_SPREAD or above MAX_SPREAD.
    let measured: Vec<usize> = (0..BANDS).filter(|&b| !table[b].is_nan()).collect();
    let mut spread = [BASE_SPREAD / site.max(1.0); BANDS];
    for b in 0..BANDS {
        if let Some(&near) = measured.iter().min_by_key(|&&m| (m as i32 - b as i32).abs()) {
            spread[b] = table[near].clamp(MIN_SPREAD / site.max(1.0), MAX_SPREAD / site.max(1.0));
        }
    }
    // Per photosite.
    NoiseTable { spread: spread.map(|s| s * site.max(1.0)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small deterministic noise source (xorshift), gaussian by the sum of twelve uniforms.
    struct Rng(u64);
    impl Rng {
        fn uniform(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        }
        fn gauss(&mut self) -> f32 {
            (0..12).map(|_| self.uniform()).sum::<f32>() - 6.0
        }
    }

    /// A `w` x `h` luma image whose sqrt-brightness is `base(x, y)` plus gaussian noise of `sigma` (the pixel value is that
    /// squared, minus the floor).
    fn image(w: usize, h: usize, sigma: f32, base: impl Fn(usize, usize) -> f32) -> Vec<f32> {
        let mut rng = Rng(0x9E3779B97F4A7C15);
        (0..w * h)
            .map(|k| {
                let s = (base(k % w, k / w) + sigma * rng.gauss()).max(0.0);
                s * s - FLOOR
            })
            .collect()
    }

    fn near(got: f32, want: f32, tol: f32) -> bool {
        (got - want).abs() <= want * tol
    }

    /// Noise on a flat surface is read to within 10 %, at three sizes of noise and in three bands.
    #[test]
    fn a_flat_surface_reads_its_noise() {
        for &(level, sigma) in &[(0.12f32, 0.02f32), (0.4, 0.04), (0.7, 0.045)] {
            let t = measure(&image(256, 256, sigma, |_, _| level), 256, 256, 1.0);
            let b = band_of(level);
            assert!(near(t.spread[b], sigma, 0.10), "level {level}: wanted {sigma}, read {:?}", t.spread);
        }
    }

    /// A band never reads below a clean frame's spread nor above the most noise a real frame has: a very textured or very noisy
    /// patch is texture, not noise.
    #[test]
    fn a_band_reads_between_the_least_and_the_most() {
        let t = measure(&image(256, 256, 0.15, |_, _| 0.5), 256, 256, 1.0);
        assert_eq!(t.spread[band_of(0.5)], MAX_SPREAD, "{:?}", t.spread);
        let t = measure(&image(256, 256, 0.0005, |_, _| 0.5), 256, 256, 1.0);
        assert_eq!(t.spread[band_of(0.5)], MIN_SPREAD, "{:?}", t.spread);
    }

    /// A hard edge and a smooth gradient through the picture do not read as noise: the quiet blocks hold the noise.
    #[test]
    fn edges_and_gradients_are_not_noise() {
        let sigma = 0.03;
        let edge = image(256, 256, sigma, |x, _| if x < 128 { 0.3 } else { 0.7 });
        let t = measure(&edge, 256, 256, 1.0);
        assert!(near(t.spread[band_of(0.3)], sigma, 0.15) && near(t.spread[band_of(0.7)], sigma, 0.15), "edge: {:?}", t.spread);
        let ramp = image(256, 256, sigma, |x, y| 0.2 + 0.5 * ((x + y) as f32 / 510.0));
        let t = measure(&ramp, 256, 256, 1.0);
        assert!(near(t.spread[band_of(0.35)], sigma, 0.15), "ramp: {:?}", t.spread);
    }

    /// The shadows of a high-ISO frame carry much more noise than the lights, as JW's _T1A7296: the table says so, band by band
    /// (the old fixed tolerance could not).
    #[test]
    fn shadows_noisier_than_lights_read_noisier() {
        let w = 256;
        // The top half dark (0.12) with noise 0.05, the bottom half light (0.7) with noise 0.012.
        let mut rng = Rng(12345);
        let luma: Vec<f32> = (0..w * w)
            .map(|k| {
                let (level, sigma) = if k / w < w / 2 { (0.12f32, 0.05f32) } else { (0.7, 0.012) };
                let s = (level + sigma * rng.gauss()).max(0.0);
                s * s - FLOOR
            })
            .collect();
        let t = measure(&luma, w, w, 1.0);
        assert!(near(t.spread[band_of(0.12)], 0.05, 0.12), "{:?}", t.spread);
        assert!(near(t.spread[band_of(0.7)], 0.012, 0.15), "{:?}", t.spread);
    }

    /// A view that averages 2 x 2 photosites per texel has half the noise, and the table is per photosite either way.
    #[test]
    fn the_table_is_per_photosite_whatever_the_view() {
        let sigma_site = 0.04;
        let fine = measure(&image(256, 256, sigma_site, |_, _| 0.4), 256, 256, 1.0);
        let coarse = measure(&image(256, 256, sigma_site / 2.0, |_, _| 0.4), 256, 256, 2.0);
        let b = band_of(0.4);
        assert!(near(fine.spread[b], sigma_site, 0.1) && near(coarse.spread[b], sigma_site, 0.1), "{:?} vs {:?}", fine.spread, coarse.spread);
        assert!(near(fine.at_site(2.0).spread[b], sigma_site / 2.0, 0.1));
    }

    /// Strips read back from a big image (18 rows each, stacked) give the noise of the image they were cut from, and no block
    /// reaches across two strips: the seam between a light strip and a dark one is not an edge in any block.
    #[test]
    fn stacked_strips_read_like_the_image_they_came_from() {
        let (w, strip) = (512, 18);
        let mut rng = Rng(777);
        let luma: Vec<f32> = (0..w * strip * 6)
            .map(|k| {
                let level = if (k / w / strip) % 2 == 0 { 0.2f32 } else { 0.7 };
                let s = (level + 0.03 * rng.gauss()).max(0.0);
                s * s - FLOOR
            })
            .collect();
        let t = measure_strips(&luma, w, strip * 6, strip, 1.0);
        assert!(near(t.spread[band_of(0.2)], 0.03, 0.10) && near(t.spread[band_of(0.7)], 0.03, 0.10), "{:?}", t.spread);
    }

    /// An image with no usable blocks, or too small, reads as an ordinary frame.
    #[test]
    fn nothing_to_measure_reads_as_an_ordinary_frame() {
        assert_eq!(measure(&[0.5; 100], 10, 10, 1.0), NoiseTable::default());
        assert_eq!(measure(&[], 0, 0, 1.0), NoiseTable::default());
    }

    /// #999: a dark flat frame whose noise goes below black is measured with its noise below black: the same frame floored at black reads as
    /// quieter (half of its noise is gone), which made the colour filter's tolerance too small in exactly the darkest bands.
    #[test]
    fn noise_below_black_is_measured() {
        let mut rng = Rng(4242);
        let signed: Vec<f32> = (0..256 * 256).map(|_| 0.004 * rng.gauss()).collect();
        let floored: Vec<f32> = signed.iter().map(|v| v.max(0.0)).collect();
        let (s, f) = (measure(&signed, 256, 256, 1.0), measure(&floored, 256, 256, 1.0));
        let b = band_of(FLOOR.sqrt());
        assert!(s.spread[b] > 1.2 * f.spread[b], "signed {:?} against floored {:?}", s.spread, f.spread);
    }
}
