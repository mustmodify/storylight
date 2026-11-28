//! Running a fixed-size denoiser over a whole image in blended tiles (#933).
//!
//! SCUNet takes exactly 512 x 512. The research run cut a frame into tiles and pasted each tile's inner part with a hard edge; in a
//! flat dark area every tile settles on a slightly different level, so the tile edges showed as rectangles (E:\research\933,
//! measured: 0.53 of a level above the measurement noise). Here the tiles overlap by at least [`OVERLAP`] pixels and each tile's
//! result is weighted by a raised cosine across the overlap, so where two tiles disagree the result moves from one to the other
//! over 128 pixels instead of stepping (measured: no step above the noise, a 39% longer run than the 32-pixel overlap: 330 tiles for a 45 MP frame with the research run's reflect-padded grid, 294 here, where the edge tiles end at the image's edge).
//!
//! The weights are separable and, along each axis, the weights of the tiles covering a pixel add up to exactly 1 (across an overlap
//! the two tiles' ramps are the same pixels and complementary), so their 2-D product also sums to 1 and nothing is divided afterwards: no second
//! full-size array for the weights, and a tile that returns its input comes back out as it went in.
//!
//! Pure: the model is behind [`Denoiser`], so the stitching is tested on the CPU with stand-ins. Pixels are interleaved RGB f32
//! (`[r, g, b, r, g, b, ...]`), row by row; the caller decides what the values mean (the model wants gamma-encoded ones, see
//! the wrapper that feeds it).

use anyhow::{bail, Result};

/// The model's input and output size, in pixels.
pub const TILE: usize = 512;
/// The least two neighbouring tiles share, in pixels.
pub const OVERLAP: usize = 128;

/// Anything that denoises one [`TILE`] x [`TILE`] RGB tile: the model, or a stand-in in a test.
pub trait Denoiser {
    /// `tile` is `TILE * TILE * 3` interleaved values; the answer is the same length.
    fn denoise_tile(&mut self, tile: &[f32]) -> Result<Vec<f32>>;

    /// Called before each [`Denoiser::denoise_tile`] with where the tile's pixels come from in the frame (the mean restore reads the
    /// sensor's own values there, #933). Most denoisers don't care.
    fn tile_origin(&mut self, _map: &crate::restore::TileMap) {}
}

/// An RGB image: `w * h * 3` interleaved f32.
#[derive(Debug, Clone, PartialEq)]
pub struct Rgb32 {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
}

impl Rgb32 {
    pub fn new(w: usize, h: usize, data: Vec<f32>) -> Result<Self> {
        if w == 0 || h == 0 || data.len() != w * h * 3 {
            bail!("an image of {w} x {h} needs {} values, got {}", w * h * 3, data.len());
        }
        Ok(Rgb32 { w, h, data })
    }
}

/// The run was stopped by the caller's progress callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the denoise was stopped")
    }
}

impl std::error::Error for Stopped {}

/// Where tiles start along an axis of length `len`: evenly spread, the first at 0 and the last ending at `len`, neighbours sharing at
/// least [`OVERLAP`]. An axis no longer than a tile has one start, 0.
pub fn starts(len: usize) -> Vec<usize> {
    if len <= TILE {
        return vec![0];
    }
    let stride = TILE - OVERLAP;
    let n = (len - TILE).div_ceil(stride) + 1;
    (0..n).map(|i| (len - TILE) * i / (n - 1)).collect()
}

/// How many tiles an image of `w` x `h` takes (the denominator of the progress).
pub fn tile_count(w: usize, h: usize) -> usize {
    starts(w).len() * starts(h).len()
}

/// Where the ramp sits in an overlap of `o` pixels: its start inside the overlap, and its width. The ramp is at most [`OVERLAP`] wide
/// and sits in the middle of the overlap (a tile counts for nothing where the neighbour sees the same pixels from further in, and for
/// everything past the ramp), and `o - width` is even so both tiles put the ramp in the very same pixels.
fn ramp_zone(o: usize) -> (usize, usize) {
    let mut r = o.min(OVERLAP);
    if (o - r) % 2 == 1 {
        r -= 1;
    }
    ((o - r) / 2, r)
}

/// How far into the overlap the weight has risen at step `t` of a ramp `r` wide.
fn rise(t: usize, r: usize) -> f32 {
    0.5 - 0.5 * (std::f32::consts::PI * (t as f32 + 0.5) / r as f32).cos()
}

/// The weight of tile `i` along its own axis, for each of its [`TILE`] positions: 1 in the middle; across each overlap with a neighbour
/// 0, then a raised cosine up (or down) over [`ramp_zone`], then 1 (or 0); and 1 right up to the image's edge where there is no neighbour.
/// The two tiles of an overlap use the same pixels for their ramps and go in opposite directions, so their weights add up to 1.
/// `starts` are the tile starts along the axis.
fn axis_weights(starts: &[usize], i: usize) -> Vec<f32> {
    let mut w = vec![1.0f32; TILE];
    if i > 0 {
        let o = (starts[i - 1] + TILE).saturating_sub(starts[i]).min(TILE);
        let (lo, r) = ramp_zone(o);
        for (k, v) in w.iter_mut().take(o).enumerate() {
            *v = if k < lo {
                0.0
            } else if k < lo + r {
                rise(k - lo, r)
            } else {
                1.0
            };
        }
    }
    if i + 1 < starts.len() {
        let o = (starts[i] + TILE).saturating_sub(starts[i + 1]).min(TILE);
        let (lo, r) = ramp_zone(o);
        for j in 0..o {
            // j counts from the tile's far end inwards: the same ramp, the other way round
            let f = if j < lo {
                0.0
            } else if j < lo + r {
                rise(j - lo, r)
            } else {
                1.0
            };
            w[TILE - 1 - j] *= f;
        }
    }
    w
}

/// Index `i` mirrored into `0..len` (reflect, edge pixel not repeated), for padding an image smaller than a tile.
pub(crate) fn mirror(i: usize, len: usize) -> usize {
    if len <= 1 {
        return 0;
    }
    let period = 2 * (len - 1);
    let m = i % period;
    if m < len {
        m
    } else {
        period - m
    }
}

/// Denoise `img` tile by tile. `progress(done, total)` is called after each tile; returning false stops the run with [`Stopped`]
/// (the caller wants to give way to something else, or the photo was closed). An axis shorter than a tile is padded by reflection
/// for the model and the padding is dropped from the result.
pub fn denoise_tiled<D: Denoiser>(den: &mut D, img: &Rgb32, mut progress: impl FnMut(usize, usize) -> bool) -> Result<Rgb32> {
    let (xs, ys) = (starts(img.w), starts(img.h));
    let total = xs.len() * ys.len();
    let mut out = vec![0.0f32; img.w * img.h * 3];
    let mut tile = vec![0.0f32; TILE * TILE * 3];
    let mut done = 0;
    for (j, &y0) in ys.iter().enumerate() {
        let wy = axis_weights(&ys, j);
        for (i, &x0) in xs.iter().enumerate() {
            let wx = axis_weights(&xs, i);
            for ty in 0..TILE {
                let sy = if y0 + ty < img.h { y0 + ty } else { mirror(y0 + ty, img.h) };
                for tx in 0..TILE {
                    let sx = if x0 + tx < img.w { x0 + tx } else { mirror(x0 + tx, img.w) };
                    let (s, t) = ((sy * img.w + sx) * 3, (ty * TILE + tx) * 3);
                    tile[t..t + 3].copy_from_slice(&img.data[s..s + 3]);
                }
            }
            den.tile_origin(&crate::restore::TileMap { x0, y0, w: img.w, rows: TILE.min(img.h - y0) });
            let res = den.denoise_tile(&tile)?;
            if res.len() != tile.len() {
                bail!("the denoiser returned {} values for a tile of {}", res.len(), tile.len());
            }
            for ty in 0..TILE.min(img.h - y0) {
                for tx in 0..TILE.min(img.w - x0) {
                    let w = wx[tx] * wy[ty];
                    let (d, t) = (((y0 + ty) * img.w + x0 + tx) * 3, (ty * TILE + tx) * 3);
                    for c in 0..3 {
                        out[d + c] += w * res[t + c];
                    }
                }
            }
            done += 1;
            if !progress(done, total) {
                return Err(Stopped.into());
            }
        }
    }
    Ok(Rgb32 { w: img.w, h: img.h, data: out })
}

/// [`denoise_tiled`] without the whole frame in memory (#933 S4b): the frame is asked for one tile row at a time and the finished rows are
/// handed on as soon as no later tile can change them, so what is held is a tile row of input and a tile row of accumulator (about
/// 33 MB each at 5464 pixels wide), not 45 MP of each. The result is bit for bit what [`denoise_tiled`] makes: every pixel gets its
/// tiles' contributions in the same order.
///
/// * `source(y0, n)` returns rows `y0..y0 + n` of the `w`-wide frame (`n * w * 3` values). Called once per tile row (the rows the next
///   tile row shares with this one are asked for again; the caller may cache them or recompute them).
/// * `sink(y0, rows)` receives finished rows in order, each row once, from the top.
/// * `before_tile()` is asked before every tile, the first included; returning false stops the run with [`Stopped`]. It is where the
///   caller waits for Develop to be quiet, or for memory, or for a Red band to pass (it may block).
/// * `progress(done, total)` after each tile, false to stop.
pub fn denoise_streamed<D: Denoiser>(
    den: &mut D,
    w: usize,
    h: usize,
    mut source: impl FnMut(usize, usize) -> Result<Vec<f32>>,
    mut sink: impl FnMut(usize, &[f32]) -> Result<()>,
    mut before_tile: impl FnMut() -> bool,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<()> {
    if w == 0 || h == 0 {
        bail!("an image of {w} x {h} has nothing to denoise");
    }
    let (xs, ys) = (starts(w), starts(h));
    let total = xs.len() * ys.len();
    let mut tile = vec![0.0f32; TILE * TILE * 3];
    // the accumulator holds rows `acc_y0 ..` of the frame, `acc_rows` of them
    let mut acc: Vec<f32> = Vec::new();
    let mut acc_y0 = 0usize;
    let mut done = 0;
    for (j, &y0) in ys.iter().enumerate() {
        let rows = TILE.min(h - y0);
        let src = source(y0, rows)?;
        if src.len() != rows * w * 3 {
            bail!("the source returned {} values for {rows} rows of {w}", src.len());
        }
        // rows y0..y0 + rows: the ones before y0 + (what the last tile row left) are already there
        if j == 0 {
            acc = vec![0.0f32; rows * w * 3];
            acc_y0 = y0;
        } else {
            acc.resize(rows * w * 3, 0.0);
        }
        debug_assert_eq!(acc_y0, y0);
        let wy = axis_weights(&ys, j);
        for (i, &x0) in xs.iter().enumerate() {
            if !before_tile() {
                return Err(Stopped.into());
            }
            let wx = axis_weights(&xs, i);
            for ty in 0..TILE {
                let sy = if ty < rows { ty } else { mirror(ty, rows) };
                for tx in 0..TILE {
                    let sx = if x0 + tx < w { x0 + tx } else { mirror(x0 + tx, w) };
                    let (s, t) = ((sy * w + sx) * 3, (ty * TILE + tx) * 3);
                    tile[t..t + 3].copy_from_slice(&src[s..s + 3]);
                }
            }
            den.tile_origin(&crate::restore::TileMap { x0, y0, w, rows });
            let res = den.denoise_tile(&tile)?;
            if res.len() != tile.len() {
                bail!("the denoiser returned {} values for a tile of {}", res.len(), tile.len());
            }
            for ty in 0..rows {
                for tx in 0..TILE.min(w - x0) {
                    let wt = wx[tx] * wy[ty];
                    let (d, t) = ((ty * w + x0 + tx) * 3, (ty * TILE + tx) * 3);
                    for c in 0..3 {
                        acc[d + c] += wt * res[t + c];
                    }
                }
            }
            done += 1;
            if !progress(done, total) {
                return Err(Stopped.into());
            }
        }
        // rows above the next tile row's start are final; the rest stay for it
        let next = ys.get(j + 1).copied();
        let final_rows = next.map_or(rows, |n| n - y0);
        sink(y0, &acc[..final_rows * w * 3])?;
        if let Some(n) = next {
            acc.drain(..final_rows * w * 3);
            acc_y0 = n;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns what it was given.
    struct Identity;
    impl Denoiser for Identity {
        fn denoise_tile(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
            Ok(tile.to_vec())
        }
    }

    /// Every tile settles on its own level, as SCUNet does in flat black: the k-th tile gets `step * k` added.
    struct EachTileItsOwnLevel {
        calls: usize,
        step: f32,
    }
    impl Denoiser for EachTileItsOwnLevel {
        fn denoise_tile(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
            let add = self.step * self.calls as f32;
            self.calls += 1;
            Ok(tile.iter().map(|v| v + add).collect())
        }
    }

    /// Remembers where each tile came from.
    #[derive(Default)]
    struct Recording {
        maps: Vec<crate::restore::TileMap>,
        wrong: usize,
    }
    impl Denoiser for Recording {
        fn tile_origin(&mut self, map: &crate::restore::TileMap) {
            self.maps.push(*map);
        }
        fn denoise_tile(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
            // the image's pixel (x, y) is x + 10000 y in red: every tile pixel must be the photosite the map says
            let map = *self.maps.last().expect("told where before each tile");
            for ty in 0..TILE {
                for tx in 0..TILE {
                    let (sx, sy) = map.src(tx, ty);
                    if tile[(ty * TILE + tx) * 3] != (sx + 10000 * sy) as f32 {
                        self.wrong += 1;
                    }
                }
            }
            Ok(tile.to_vec())
        }
    }

    fn coords(w: usize, h: usize) -> Rgb32 {
        Rgb32::new(w, h, (0..w * h * 3).map(|i| if i % 3 == 0 { ((i / 3) % w + 10000 * ((i / 3) / w)) as f32 } else { 0.0 }).collect()).unwrap()
    }

    #[test]
    fn both_tilers_say_where_each_tile_comes_from_and_the_map_is_right_to_the_pixel() {
        for (w, h) in [(600usize, 700usize), (1100, 1100), (700, 520)] {
            let img = coords(w, h);
            let mut a = Recording::default();
            denoise_tiled(&mut a, &img, |_, _| true).unwrap();
            let mut b = Recording::default();
            denoise_streamed(
                &mut b,
                w,
                h,
                |y0, rows| Ok(img.data[y0 * w * 3..(y0 + rows) * w * 3].to_vec()),
                |_, _| Ok(()),
                || true,
                |_, _| true,
            )
            .unwrap();
            assert_eq!(a.maps.len(), starts(w).len() * starts(h).len(), "{w}x{h}: one map per tile");
            assert_eq!(a.maps, b.maps, "{w}x{h}: both tilers agree");
            assert_eq!((a.wrong, b.wrong), (0, 0), "{w}x{h}: every tile pixel is the photosite its map names");
        }
    }

    fn flat(w: usize, h: usize, v: f32) -> Rgb32 {
        Rgb32::new(w, h, vec![v; w * h * 3]).unwrap()
    }

    fn pattern(w: usize, h: usize) -> Rgb32 {
        let data = (0..w * h * 3).map(|i| ((i * 2654435761usize) % 1000) as f32 / 1000.0).collect();
        Rgb32::new(w, h, data).unwrap()
    }

    /// The largest difference between two neighbouring pixels (either axis, any channel).
    fn max_step(img: &Rgb32) -> f32 {
        let mut m = 0.0f32;
        for y in 0..img.h {
            for x in 0..img.w {
                for c in 0..3 {
                    let v = img.data[(y * img.w + x) * 3 + c];
                    if x + 1 < img.w {
                        m = m.max((img.data[(y * img.w + x + 1) * 3 + c] - v).abs());
                    }
                    if y + 1 < img.h {
                        m = m.max((img.data[((y + 1) * img.w + x) * 3 + c] - v).abs());
                    }
                }
            }
        }
        m
    }

    /// #933: the failure that showed as rectangles. Tiles that each settle on their own level stitch with no step across a seam: the
    /// biggest jump between neighbours is a fraction of the 0.01 to 0.04 the tiles differ by (a hard paste would show all of it).
    #[test]
    fn tiles_on_different_levels_blend_with_no_step_at_the_seams() {
        let img = flat(1500, 900, 0.2);
        let out = denoise_tiled(&mut EachTileItsOwnLevel { calls: 0, step: 0.01 }, &img, |_, _| true).unwrap();
        let step = max_step(&out);
        // tiles one row apart differ by 0.04 here, over a ramp of about 126 pixels: a slope of 0.04 * pi/2 / 126 = 5e-4 at the steepest
        assert!(step < 7e-4, "largest step between neighbours {step}, a hard paste steps by 0.01 and more");
        // and the tiles really did differ: the output spans their levels
        let (lo, hi) = out.data.iter().fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(v), h.max(v)));
        assert!(hi - lo > 0.05, "the stand-in's levels should show: {lo}..{hi}");
    }

    /// A tile that returns what it was given comes back out unchanged, at sizes that are awkward for the grid: smaller than a tile,
    /// exactly one, one over, and long and thin.
    #[test]
    fn a_denoiser_that_changes_nothing_changes_nothing() {
        for (w, h) in [(1, 1), (7, 300), (300, 200), (512, 512), (513, 512), (512, 513), (1100, 530), (2000, 40)] {
            let img = pattern(w, h);
            let out = denoise_tiled(&mut Identity, &img, |_, _| true).unwrap();
            let worst = img.data.iter().zip(&out.data).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(worst < 1e-5, "{w}x{h}: worst difference {worst}");
        }
    }

    /// Along an axis the tiles' weights add up to 1 at every pixel (this is what lets the stitch skip the division), whatever the length.
    #[test]
    fn the_weights_along_an_axis_add_up_to_one() {
        let lens: Vec<usize> = [300usize, 512, 513, 640, 900, 1000, 4097, 8192].into_iter().chain((513..2600).step_by(7)).collect();
        for len in lens {
            let st = starts(len);
            let mut sum = vec![0.0f32; len];
            for i in 0..st.len() {
                let w = axis_weights(&st, i);
                for (k, v) in w.iter().enumerate() {
                    if st[i] + k < len {
                        sum[st[i] + k] += v;
                    }
                }
            }
            let worst = sum.iter().map(|s| (s - 1.0).abs()).fold(0.0f32, f32::max);
            assert!(worst < 1e-5, "len {len}: worst {worst}");
        }
    }

    /// The tile grid: a frame of 5464 x 8192 takes 294 tiles (14 x 21; the research run, padded by reflection, took 330), neighbours share at least the overlap, the last tile
    /// ends at the edge, and nothing is more than the one tile per start.
    #[test]
    fn a_45_megapixel_frame_takes_294_tiles_and_every_pixel_is_covered() {
        assert_eq!(tile_count(5464, 8192), 294);
        for len in [513usize, 1000, 5464, 8192] {
            let st = starts(len);
            assert_eq!(st[0], 0);
            assert_eq!(st[st.len() - 1] + TILE, len);
            assert!(st.windows(2).all(|p| p[0] + TILE - p[1] >= OVERLAP), "{len}: {st:?}");
        }
        assert_eq!(starts(100), vec![0]);
    }

    /// The caller can stop the run between tiles, and sees the count go up to the total.
    #[test]
    fn the_run_reports_its_progress_and_can_be_stopped() {
        let img = flat(1100, 1100, 0.5);
        let mut seen = Vec::new();
        denoise_tiled(&mut Identity, &img, |d, t| {
            seen.push((d, t));
            true
        })
        .unwrap();
        assert_eq!(seen.last(), Some(&(9, 9)), "3 x 3 tiles");
        assert_eq!(seen.len(), 9);
        let err = denoise_tiled(&mut Identity, &img, |d, _| d < 4).unwrap_err();
        assert!(err.downcast_ref::<Stopped>().is_some(), "{err}");
    }

    /// #933 S4b: the streamed run is the whole-image run to the bit, at awkward sizes, for a denoiser that changes things (every tile its own level),
    /// the rows come out once each and in order, and what is held is a tile row, not the frame.
    #[test]
    fn the_streamed_run_equals_the_whole_image_run_to_the_bit() {
        for (w, h) in [(1, 1), (7, 300), (300, 200), (512, 512), (513, 512), (512, 513), (1100, 530), (1500, 1300), (2000, 40)] {
            let img = pattern(w, h);
            let want = denoise_tiled(&mut EachTileItsOwnLevel { calls: 0, step: 0.01 }, &img, |_, _| true).unwrap();
            let mut got = vec![0.0f32; w * h * 3];
            let mut next_row = 0usize;
            let mut asked = 0usize;
            let mut most_asked = 0usize;
            denoise_streamed(
                &mut EachTileItsOwnLevel { calls: 0, step: 0.01 },
                w,
                h,
                |y0, n| {
                    asked += 1;
                    most_asked = most_asked.max(n);
                    Ok(img.data[y0 * w * 3..(y0 + n) * w * 3].to_vec())
                },
                |y0, rows| {
                    assert_eq!(y0, next_row, "{w}x{h}: rows come once each and in order");
                    got[y0 * w * 3..y0 * w * 3 + rows.len()].copy_from_slice(rows);
                    next_row += rows.len() / (w * 3);
                    Ok(())
                },
                || true,
                |_, _| true,
            )
            .unwrap();
            assert_eq!(next_row, h, "{w}x{h}: every row was handed on");
            assert_eq!(asked, starts(h).len(), "{w}x{h}: the source is asked once per tile row");
            assert!(most_asked <= TILE, "{w}x{h}: never more than a tile row of input: {most_asked}");
            assert!(got.iter().zip(&want.data).all(|(a, b)| a.to_bits() == b.to_bits()), "{w}x{h}: not bit-equal to the whole-image run");
        }
    }

    /// `before_tile` is asked before every tile and can stop the run; a failing source or sink is the run's error, not a panic.
    #[test]
    fn the_streamed_run_asks_before_every_tile_and_can_be_stopped() {
        let img = pattern(1100, 1100);
        let src = |y0: usize, n: usize| Ok(img.data[y0 * 1100 * 3..(y0 + n) * 1100 * 3].to_vec());
        let mut asked = 0;
        denoise_streamed(&mut Identity, 1100, 1100, src, |_, _| Ok(()), || { asked += 1; true }, |_, _| true).unwrap();
        assert_eq!(asked, 9, "3 x 3 tiles");
        let mut n = 0;
        let err = denoise_streamed(&mut Identity, 1100, 1100, src, |_, _| Ok(()), || { n += 1; n <= 4 }, |_, _| true).unwrap_err();
        assert!(err.downcast_ref::<Stopped>().is_some(), "{err}");
        assert_eq!(n, 5, "stopped at the fifth ask: no tile ran after it");
        let err = denoise_streamed(&mut Identity, 1100, 1100, |_, _| bail!("disk"), |_, _| Ok(()), || true, |_, _| true).unwrap_err();
        assert!(err.to_string().contains("disk"));
        let err = denoise_streamed(&mut Identity, 1100, 1100, src, |_, _| bail!("full"), || true, |_, _| true).unwrap_err();
        assert!(err.to_string().contains("full"));
    }

    /// A denoiser answering with the wrong number of values is an error, not a panic or a silent garbage frame.
    #[test]
    fn a_wrong_sized_answer_is_an_error() {
        struct Short;
        impl Denoiser for Short {
            fn denoise_tile(&mut self, _: &[f32]) -> Result<Vec<f32>> {
                Ok(vec![0.0; 10])
            }
        }
        assert!(denoise_tiled(&mut Short, &flat(600, 600, 0.1), |_, _| true).is_err());
        assert!(Rgb32::new(2, 2, vec![0.0; 5]).is_err());
    }

    #[test]
    fn mirror_reflects_without_repeating_the_edge() {
        let got: Vec<usize> = (0..9).map(|i| mirror(i, 4)).collect();
        assert_eq!(got, [0, 1, 2, 3, 2, 1, 0, 1, 2]);
        assert_eq!(mirror(5, 1), 0);
    }
}
