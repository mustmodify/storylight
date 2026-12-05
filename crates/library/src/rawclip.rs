//! How much of a raw's sensor is clipped: the raw's own blown area.
//!
//! [`crate::blown`] measures the camera's embedded JPEG preview, which the
//! camera renders with a tone curve that reaches pure white before the sensor
//! does. A frame whose preview is blown can still have a stop or more left in
//! the raw (snow, an overcast sky, a high-key portrait). This counts the
//! photosites that really are at the sensor's white level, per CFA channel,
//! from the raw's sensor plane (`rawler::decode_file`, no demosaic), the same
//! measure as `crates/pipeline/examples/find_blown.rs`.
//!
//! A Bayer photosite records one colour, so "blown" is judged per 2 x 2 quad
//! (one red, two greens, one blue):
//!
//! - **all**: every photosite of the quad is clipped. The colour and the
//!   detail are both gone and no highlight recovery brings them back (the
//!   pipeline's reconstruction lifts it to neutral white). This is what the
//!   rubric scores as blown.
//! - **any**: at least one photosite is clipped. Usually green alone, which
//!   clips first; the other two channels still hold detail, and highlight
//!   reconstruction rebuilds a usable value from them. Reported, not scored.
//!
//! The largest connected region of each is measured on a 512 x 512 grid of
//! cells over the image, like the preview's stats image, where a cell counts
//! when at least half its quads do.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::blown::BlownArea;

/// A photosite at or above this share of the white level is clipped (as
/// `find_blown`).
pub const CLIP_OF_WHITE: f64 = 0.995;

/// The grid the largest regions are measured on, as [`crate::rgb_for_blown`].
const GRID: usize = 512;

/// Shares of the image (the raw's crop area), 0..1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RawClip {
    /// Each CFA channel's clipped photosites, as a share of that channel's.
    /// `g1` is the green on the red row, `g2` the green on the blue row.
    pub r: f32,
    pub g1: f32,
    pub g2: f32,
    pub b: f32,
    /// Quads with every photosite clipped.
    pub all: f32,
    /// Quads with at least one photosite clipped.
    pub any: f32,
    /// The largest connected region of `all` quads.
    pub largest_all: f32,
    /// The largest connected region of `any` quads.
    pub largest_any: f32,
    /// The version of the rule for where a photosite counts as clipped this was counted under (`storylight_ingest::rawwhite::WHITE_RULES`): 0 for
    /// every count made before the stamp, when all bodies were clipped at the stated white. An R5's count under rule 0 is stale (#1000): it
    /// counted samples between the stated white and the real top as blown.
    #[serde(default)]
    pub rules: u8,
}

impl RawClip {
    /// As the [`BlownArea`] the blown rubric scores: blown means every channel
    /// clipped. The preview's near-white band has no raw equivalent, so it
    /// carries `any`, the looser line.
    pub fn as_area(&self) -> BlownArea {
        BlownArea { blown: self.all, near_white: self.any, largest_blown: self.largest_all, largest_near_white: self.largest_any }
    }
}

/// Count the clipped photosites of a 2 x 2 Bayer sensor plane.
///
/// `data` is `width` x `height` row-major; `crop` is `[x, y, w, h]`, the part
/// of the plane that is image; `pattern[row % 2][col % 2]` is the colour at
/// an absolute (row, col) in rawler's numbering (0 red, 1 green, 2 blue, 3 a
/// second green on some sensors). `None` when the pattern isn't one red, one
/// blue and two greens, or the plane is too small for the crop.
pub fn count_clipped(data: &[u16], width: usize, height: usize, crop: [usize; 4], white: u32, pattern: [[usize; 2]; 2]) -> Option<RawClip> {
    count_clipped_by_channel(data, width, height, crop, [white; 3], pattern)
}

/// The clip point of each colour of a decoded raw: `[red, green, blue]`. One white level for every channel, unless the
/// decode left four (the white level, then red's, green's and blue's: an un-baked multiple exposure, #712, whose red and blue
/// clip below the white level).
pub fn channel_whites(raw: &rawler::RawImage) -> [u32; 3] {
    let w = &raw.whitelevel.0;
    match w.as_slice() {
        [_, r, g, b] => [*r, *g, *b],
        _ => [w.first().copied().unwrap_or(u16::MAX as u32); 3],
    }
}

/// The clip point of each colour of a decoded raw for the count: [`channel_whites`], moved up to the body's real top where it has one (#1000), as
/// the pipeline's `rawread::clip_points` does for Develop's decode.
pub fn clip_points(raw: &rawler::RawImage) -> [u32; 3] {
    storylight_ingest::rawwhite::clip_points(&raw.camera.make, &raw.camera.model, channel_whites(raw))
}

/// [`count_clipped`] with a clip point of its own for red, green and blue.
pub fn count_clipped_by_channel(
    data: &[u16],
    width: usize,
    height: usize,
    crop: [usize; 4],
    white: [u32; 3],
    pattern: [[usize; 2]; 2],
) -> Option<RawClip> {
    let [x0, y0, cw, ch] = crop;
    if cw < 2 || ch < 2 || x0 + cw > width || y0 + ch > height || data.len() < width * height || white.contains(&0) {
        return None;
    }
    // Slot of each position within a quad anchored at (y0, x0): 0 R, 1 G1, 2 G2, 3 B.
    let at = |dy: usize, dx: usize| pattern[(y0 + dy) % 2][(x0 + dx) % 2];
    let mut slot = [[0usize; 2]; 2];
    let (mut reds, mut blues) = (vec![], vec![]);
    for dy in 0..2 {
        for dx in 0..2 {
            match at(dy, dx) {
                0 => reds.push((dy, dx)),
                2 => blues.push((dy, dx)),
                1 | 3 => {}
                _ => return None,
            }
        }
    }
    if reds.len() != 1 || blues.len() != 1 {
        return None;
    }
    let (ry, _) = reds[0];
    for dy in 0..2 {
        for dx in 0..2 {
            slot[dy][dx] = match at(dy, dx) {
                0 => 0,
                2 => 3,
                _ if dy == ry => 1,
                _ => 2,
            };
        }
    }
    // The threshold of each position of the quad, by the colour there.
    let thresh_of = |colour: usize| (white[match colour { 0 => 0, 2 => 2, _ => 1 }] as f64 * CLIP_OF_WHITE) as u16;
    let thresh = [[thresh_of(at(0, 0)), thresh_of(at(0, 1))], [thresh_of(at(1, 0)), thresh_of(at(1, 1))]];
    let (qw, qh) = (cw / 2, ch / 2);
    let gw = GRID.min(qw);
    let gh = GRID.min(qh);
    let mut cell_n = vec![0u32; gw * gh];
    let mut cell_all = vec![0u32; gw * gh];
    let mut cell_any = vec![0u32; gw * gh];
    let mut chan = [0u64; 4];
    let (mut all, mut any) = (0u64, 0u64);
    let col_cell: Vec<usize> = (0..qw).map(|qx| qx * gw / qw).collect();
    for qy in 0..qh {
        let row_cell = (qy * gh / qh) * gw;
        let r0 = (y0 + qy * 2) * width + x0;
        let r1 = r0 + width;
        let (top, bottom) = (&data[r0..r0 + qw * 2], &data[r1..r1 + qw * 2]);
        for qx in 0..qw {
            let c = [
                top[qx * 2] >= thresh[0][0],
                top[qx * 2 + 1] >= thresh[0][1],
                bottom[qx * 2] >= thresh[1][0],
                bottom[qx * 2 + 1] >= thresh[1][1],
            ];
            let k = c.iter().filter(|b| **b).count();
            let cell = row_cell + col_cell[qx];
            cell_n[cell] += 1;
            if k > 0 {
                any += 1;
                cell_any[cell] += 1;
                for (i, hit) in c.iter().enumerate() {
                    if *hit {
                        chan[slot[i / 2][i % 2]] += 1;
                    }
                }
                if k == 4 {
                    all += 1;
                    cell_all[cell] += 1;
                }
            }
        }
    }
    let quads = (qw * qh) as f64;
    let frac = |n: u64| (n as f64 / quads) as f32;
    let mask = |hits: &[u32]| hits.iter().zip(&cell_n).map(|(h, n)| *n > 0 && h * 2 >= *n).collect::<Vec<bool>>();
    let cells = (gw * gh) as f64;
    let largest = |m: Vec<bool>| (crate::blown::largest_region(&m, gw, gh) as f64 / cells) as f32;
    Some(RawClip {
        r: frac(chan[0]),
        g1: frac(chan[1]),
        g2: frac(chan[2]),
        b: frac(chan[3]),
        all: frac(all),
        any: frac(any),
        largest_all: largest(mask(&cell_all)),
        largest_any: largest(mask(&cell_any)),
        rules: storylight_ingest::rawwhite::WHITE_RULES,
    })
}

/// [`count_clipped`] on a decoded rawler image, over its crop area (falling
/// back to the active area, then the whole plane). `None` for anything but an
/// integer 2 x 2 Bayer plane.
pub(crate) fn clip_of_image(raw: &rawler::RawImage) -> Option<RawClip> {
    if raw.cpp != 1 || raw.camera.cfa.width != 2 || raw.camera.cfa.height != 2 {
        return None;
    }
    let rawler::RawImageData::Integer(data) = &raw.data else { return None };
    let crop = raw
        .crop_area
        .or(raw.active_area)
        .map(|r| [r.p.x, r.p.y, r.d.w, r.d.h])
        .unwrap_or([0, 0, raw.width, raw.height]);
    let cfa = &raw.camera.cfa;
    let pattern = [[cfa.color_at(0, 0), cfa.color_at(0, 1)], [cfa.color_at(1, 0), cfa.color_at(1, 1)]];
    count_clipped_by_channel(data, raw.width, raw.height, crop, clip_points(raw), pattern)
}

/// Decode `path`'s sensor plane and count it. `None` for a file that isn't a
/// raw rawler decodes to a Bayer plane (JPEG, TIFF, an undecodable or
/// non-Bayer raw): its blown area stays the preview's.
pub(crate) fn raw_clip_of(path: &str) -> Option<RawClip> {
    #[cfg(test)]
    tests::CHECKED.lock().unwrap().push(path.to_string());
    if !storylight_ingest::is_raw_path(Path::new(path)) {
        return None;
    }
    crate::guarded_decode(path, |p| clip_of_image(&rawler::decode_file(p).ok()?))
}

/// For the `raw_clip_probe` example: decode `path`'s sensor plane and count
/// it, with the milliseconds the decode and the count took. Not used by the
/// app.
#[doc(hidden)]
pub fn raw_clip_probe(path: &str) -> Option<(RawClip, f64, f64)> {
    let t0 = std::time::Instant::now();
    let raw = crate::guarded_decode(path, |p| rawler::decode_file(p).ok())?;
    let decode_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = std::time::Instant::now();
    let clip = clip_of_image(&raw)?;
    Some((clip, decode_ms, t1.elapsed().as_secs_f64() * 1000.0))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Every path `raw_clip_of` was asked to check.
    pub(crate) static CHECKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    const RGGB: [[usize; 2]; 2] = [[0, 1], [1, 2]];

    /// A `w` x `h` plane at `v`, with `f(row, col)` overriding it.
    fn plane(w: usize, h: usize, f: impl Fn(usize, usize) -> Option<u16>) -> Vec<u16> {
        (0..h).flat_map(|y| (0..w).map(move |x| (y, x))).map(|(y, x)| f(y, x).unwrap_or(1000)).collect()
    }

    /// #1000: an R5 sample between the stated white (14888) and the real top (16000) is linear light, not clipped: a frame there is not flagged;
    /// a frame at the pile-up (16383) is. A 5D III keeps its stated white (11900), so a sample just above it still counts as clipped.
    #[test]
    fn a_frame_between_the_stated_and_real_white_is_not_clipped_and_one_at_the_pile_up_is() {
        let between = plane(64, 64, |_, _| Some(15500));
        let pile_up = plane(64, 64, |_, _| Some(16383));
        let r5 = storylight_ingest::rawwhite::clip_points("Canon", "EOS R5", [14888; 3]);
        let count = |d: &[u16], whites: [u32; 3]| count_clipped_by_channel(d, 64, 64, [0, 0, 64, 64], whites, RGGB).unwrap();
        assert_eq!(count(&between, r5).all, 0.0, "15500 is below the R5's real top");
        assert_eq!(count(&between, r5).any, 0.0);
        assert_eq!(count(&pile_up, r5).all, 1.0, "16383 is at the pile-up");
        assert_eq!(count(&between, [14888; 3]).all, 1.0, "counted at the stated white it was (wrongly) blown: the change");
        let iii = storylight_ingest::rawwhite::clip_points("Canon", "EOS 5D Mark III", [11900; 3]);
        assert_eq!(iii, [11900; 3]);
        assert_eq!(count(&plane(64, 64, |_, _| Some(11950)), iii).all, 1.0, "the 5D III is unchanged");
        assert_eq!(count(&pile_up, r5).rules, storylight_ingest::rawwhite::WHITE_RULES, "a new count carries the rule it was made under");
    }

    #[test]
    fn a_saturated_left_half_is_half_all_clipped_in_one_piece() {
        let d = plane(64, 64, |_, x| (x < 32).then_some(16383));
        let c = count_clipped(&d, 64, 64, [0, 0, 64, 64], 16383, RGGB).unwrap();
        assert_eq!((c.all, c.any, c.r, c.g1, c.g2, c.b), (0.5, 0.5, 0.5, 0.5, 0.5, 0.5));
        assert!((c.largest_all - 0.5).abs() < 1e-6, "{c:?}");
    }

    /// #712: an un-baked multiple exposure clips red and blue below the white level; each colour is judged by its own.
    #[test]
    fn each_colour_is_judged_by_its_own_clip_point() {
        // 16 x 16 RGGB. Red clips at 9000, green at 16383, blue at 6500: every site sits at its own clip point.
        let mut d = vec![0u16; 16 * 16];
        for y in 0..16 {
            for x in 0..16 {
                d[y * 16 + x] = match (y % 2, x % 2) {
                    (0, 0) => 9000,
                    (1, 1) => 6500,
                    _ => 16383,
                };
            }
        }
        let c = count_clipped_by_channel(&d, 16, 16, [0, 0, 16, 16], [9000, 16383, 6500], RGGB).unwrap();
        assert_eq!((c.r, c.g1, c.g2, c.b, c.all), (1.0, 1.0, 1.0, 1.0, 1.0), "every site is clipped in every channel");
        // The same plane judged by one white level (green's) sees neither red nor blue clipped.
        let c = count_clipped(&d, 16, 16, [0, 0, 16, 16], 16383, RGGB).unwrap();
        assert_eq!((c.r, c.b, c.all), (0.0, 0.0, 0.0));
    }

    #[test]
    fn green_alone_clipped_is_any_but_not_all() {
        // RGGB: greens at (even row, odd col) and (odd row, even col).
        let d = plane(32, 32, |y, x| ((y + x) % 2 == 1).then_some(16383));
        let c = count_clipped(&d, 32, 32, [0, 0, 32, 32], 16383, RGGB).unwrap();
        assert_eq!((c.all, c.any, c.r, c.b, c.g1, c.g2), (0.0, 1.0, 0.0, 0.0, 1.0, 1.0));
        assert_eq!(c.as_area().blown, 0.0, "the rubric scores all-channel clipping only");
    }

    #[test]
    fn a_crop_with_an_odd_origin_still_finds_each_channel() {
        // Red at odd rows/cols (BGGR shifted), crop starting at (1, 1): the
        // quad anchored there is R G / G B.
        let pattern = [[2, 1], [1, 0]];
        let d = plane(34, 34, |y, x| (y % 2 == 1 && x % 2 == 1).then_some(4000));
        let c = count_clipped(&d, 34, 34, [1, 1, 32, 32], 4000, pattern).unwrap();
        assert_eq!((c.r, c.g1, c.g2, c.b, c.all, c.any), (1.0, 0.0, 0.0, 0.0, 0.0, 1.0));
    }

    #[test]
    fn nothing_near_white_is_nothing_clipped() {
        let d = plane(16, 16, |_, _| None);
        let stamped = RawClip { rules: storylight_ingest::rawwhite::WHITE_RULES, ..RawClip::default() };
        assert_eq!(count_clipped(&d, 16, 16, [0, 0, 16, 16], 16383, RGGB), Some(stamped), "nothing clipped, under today's rule");
    }

    #[test]
    fn a_pattern_that_is_not_bayer_is_refused() {
        let d = plane(16, 16, |_, _| None);
        assert_eq!(count_clipped(&d, 16, 16, [0, 0, 16, 16], 16383, [[0, 0], [1, 2]]), None);
        assert_eq!(count_clipped(&d, 16, 16, [0, 0, 32, 16], 16383, RGGB), None, "crop larger than the plane");
    }

    #[test]
    fn a_file_that_is_not_a_decodable_raw_has_no_raw_measure() {
        let dir = std::env::temp_dir().join(format!("sl-rawclip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let jpg = dir.join("a.jpg");
        image::RgbImage::from_pixel(32, 32, image::Rgb([255, 255, 255])).save(&jpg).unwrap();
        let bad = dir.join("b.cr3");
        std::fs::write(&bad, vec![0u8; 4096]).unwrap();
        let tif = dir.join("c.tif");
        image::RgbImage::from_pixel(32, 32, image::Rgb([255, 255, 255])).save(&tif).unwrap();
        for p in [&jpg, &bad, &tif] {
            assert_eq!(raw_clip_of(&p.to_string_lossy()), None, "{}", p.display());
        }
    }
}
