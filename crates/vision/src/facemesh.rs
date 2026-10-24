//! MediaPipe Face Mesh V2 and Blendshape V2 (Google, Apache-2.0), converted
//! from the `face_landmarker.task` bundle's TFLite files to ONNX
//! (`crates/vision/MODELS.md` says how and checks the conversion).
//!
//! - [`FaceMesh`]: a 256 x 256 RGB crop of one face (0..1 floats, NHWC), the
//!   face in the middle with a quarter of its size as margin on every side and
//!   turned so the eyes are level ([`face_crop`]). Outputs 478 landmarks
//!   (x, y in the crop's pixels, z relative) and a face-present logit.
//! - [`Blendshapes`]: 146 of those landmarks ([`BLENDSHAPE_POINTS`], x and y)
//!   to 52 coefficients, each 0..1 ([`blendshape`] names the ones used). The
//!   model normalises position, scale and rotation itself, so the crop's
//!   pixels serve as well as the photo's.

use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use image::RgbImage;

use crate::provider::{open, OpenOptions, Opened, Want};
use crate::{ms_since, output_f32, Timing};

/// The mesh model's square input side, px.
pub const SIDE: u32 = 256;

/// The crop is the face's longer box side times this (a quarter of the face's
/// size as margin on each side, as the model card asks).
pub const CROP_SCALE: f32 = 1.5;

/// The landmark indices the blendshape model reads, in its order (Blendshape
/// V2 model card, appendix).
pub const BLENDSHAPE_POINTS: [usize; 146] = [
    0, 1, 4, 5, 6, 7, 8, 10, 13, 14, 17, 21, 33, 37, 39, 40, 46, 52, 53, 54, 55, 58, 61, 63, 65, 66, 67, 70, 78, 80, 81, 82, 84, 87, 88, 91, 93, 95,
    103, 105, 107, 109, 127, 132, 133, 136, 144, 145, 146, 148, 149, 150, 152, 153, 154, 155, 157, 158, 159, 160, 161, 162, 163, 168, 172, 173,
    176, 178, 181, 185, 191, 195, 197, 234, 246, 249, 251, 263, 267, 269, 270, 276, 282, 283, 284, 285, 288, 291, 293, 295, 296, 297, 300, 308,
    310, 311, 312, 314, 317, 318, 321, 323, 324, 332, 334, 336, 338, 356, 361, 362, 365, 373, 374, 375, 377, 378, 379, 380, 381, 382, 384, 385,
    386, 387, 388, 389, 390, 397, 398, 400, 402, 405, 409, 415, 454, 466, 468, 469, 470, 471, 472, 473, 474, 475, 476, 477,
];

/// Positions in the blendshape output (MediaPipe's order: `_neutral` first,
/// then the 51 named in the model card).
pub mod blendshape {
    pub const EYE_BLINK_LEFT: usize = 9;
    pub const EYE_BLINK_RIGHT: usize = 10;
    pub const EYE_LOOK_DOWN_LEFT: usize = 11;
    pub const EYE_LOOK_DOWN_RIGHT: usize = 12;
    pub const BROW_INNER_UP: usize = 3;
    pub const BROW_OUTER_UP_LEFT: usize = 4;
    pub const BROW_OUTER_UP_RIGHT: usize = 5;
    pub const EYE_SQUINT_LEFT: usize = 19;
    pub const EYE_SQUINT_RIGHT: usize = 20;
    pub const JAW_OPEN: usize = 25;
    pub const MOUTH_SMILE_LEFT: usize = 44;
    pub const MOUTH_SMILE_RIGHT: usize = 45;
    pub const COUNT: usize = 52;
}

/// Mesh points around each eye: the two corners, then three upper-lid points
/// matched with three lower-lid points (each pair roughly one above the other).
pub struct EyePoints {
    pub corners: (usize, usize),
    pub upper: [usize; 3],
    pub lower: [usize; 3],
}

/// The eye on the left of a level crop (the subject's right eye).
pub const EYE_VIEWER_LEFT: EyePoints = EyePoints { corners: (33, 133), upper: [160, 159, 158], lower: [144, 145, 153] };
/// The eye on the right of a level crop (the subject's left eye).
pub const EYE_VIEWER_RIGHT: EyePoints = EyePoints { corners: (362, 263), upper: [385, 386, 387], lower: [380, 374, 373] };

/// The iris centres: 468 in the viewer's left eye, 473 in the viewer's right (the eye whose corners are
/// [`EYE_VIEWER_LEFT`] and [`EYE_VIEWER_RIGHT`]).
pub const IRIS_VIEWER_LEFT: usize = 468;
pub const IRIS_VIEWER_RIGHT: usize = 473;
/// The cheek edges (viewer's left, viewer's right) the head's turn is read from.
const CHEEKS: (usize, usize) = (234, 454);

/// One face's mesh.
#[derive(Debug, Clone)]
pub struct Mesh {
    /// 478 landmarks: x, y in the crop's pixels, z relative depth.
    pub points: Vec<[f32; 3]>,
    /// The model's confidence that the crop holds a face, 0..1.
    pub face: f32,
}

impl Mesh {
    /// Eye opening over eye width, from the lid points: about 0.25-0.35 for an
    /// open eye seen from the front, under 0.1 for a closed one.
    pub fn aspect(&self, e: &EyePoints) -> f32 {
        let d = |a: usize, b: usize| {
            let (p, q) = (self.points[a], self.points[b]);
            ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt()
        };
        let width = d(e.corners.0, e.corners.1).max(1e-6);
        let open: f32 = e.upper.iter().zip(&e.lower).map(|(u, l)| d(*u, *l)).sum::<f32>() / 3.0;
        open / width
    }

    /// An eye's centre (the middle of its corners) and its width, in the crop's pixels.
    pub fn eye_centre_width(&self, e: &EyePoints) -> ((f32, f32), f32) {
        let (a, b) = (self.points[e.corners.0], self.points[e.corners.1]);
        (((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0), (b[0] - a[0]).hypot(b[1] - a[1]))
    }

    /// Head pitch against the camera, degrees: how far the line from the top
    /// of the forehead (landmark 10) to the chin (152) leans out of the image
    /// plane. Positive when the chin is further from the camera than the
    /// forehead (the head tipped down, as when looking down), negative when it
    /// is tipped back. From the mesh's relative depth, so a rough angle.
    pub fn pitch_deg(&self) -> f32 {
        let (top, chin) = (self.points[10], self.points[152]);
        (chin[2] - top[2]).atan2(chin[1] - top[1]).to_degrees()
    }

    /// Head yaw against the camera, degrees, from the mesh's relative depth like [`Mesh::pitch_deg`]: positive when
    /// the viewer's right cheek is further from the camera than the left (the face turned towards the viewer's right),
    /// negative when turned left, 0 for a face square on. Rough: the depth is the mesh's guess.
    pub fn yaw_deg(&self) -> f32 {
        let (l, r) = (self.points[CHEEKS.0], self.points[CHEEKS.1]);
        (r[2] - l[2]).atan2(r[0] - l[0]).to_degrees()
    }

    /// Where each iris sits in its eye, viewer's left eye first, as (across, down): across is the iris centre's
    /// distance from the middle of the two corners over the eye's width (positive towards the viewer's right, about
    /// 0 for an eye looking straight ahead, +-0.2 for an eye turned far to a side); down is the iris centre's height
    /// below the middle of the lid points over the same width (positive down). The crop is level, so no turning is
    /// needed.
    pub fn iris_offsets(&self) -> [(f32, f32); 2] {
        let one = |e: &EyePoints, iris: usize| {
            // Both eyes' corners run from the viewer's left to the viewer's right (33 to 133, 362 to 263).
            let (a, b) = (self.points[e.corners.0], self.points[e.corners.1]);
            let width = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-6);
            let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            let lids = e.upper.iter().chain(&e.lower).map(|i| self.points[*i][1]).sum::<f32>() / 6.0;
            let c = self.points[iris];
            let dir = [(b[0] - a[0]) / width, (b[1] - a[1]) / width];
            (((c[0] - mid[0]) * dir[0] + (c[1] - mid[1]) * dir[1]) / width, (c[1] - lids) / width)
        };
        [one(&EYE_VIEWER_LEFT, IRIS_VIEWER_LEFT), one(&EYE_VIEWER_RIGHT, IRIS_VIEWER_RIGHT)]
    }
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// A [`SIDE`] x [`SIDE`] crop of `img`: the square of side `size` px centred
/// on (`cx`, `cy`) and turned by `angle` radians (the direction, in `img`, that
/// becomes the crop's +x), sampled bilinearly. A square much bigger than the
/// crop is first shrunk by a whole factor (block means) so every source pixel
/// counts. Outside `img` is black.
pub fn face_crop(img: &RgbImage, cx: f32, cy: f32, size: f32, angle: f32) -> RgbImage {
    let side = SIDE as f32;
    let (c, s) = (angle.cos(), angle.sin());
    let k = (size / side).floor().max(1.0) as u32;
    // The axis-aligned region any rotation of the square can reach.
    let reach = size * std::f32::consts::FRAC_1_SQRT_2 + 2.0;
    let x0 = (cx - reach).floor().max(0.0) as u32;
    let y0 = (cy - reach).floor().max(0.0) as u32;
    let x1 = ((cx + reach).ceil() as u32).min(img.width());
    let y1 = ((cy + reach).ceil() as u32).min(img.height());
    let mut out = RgbImage::new(SIDE, SIDE);
    if x1 <= x0 || y1 <= y0 {
        return out;
    }
    let src = shrink(&image::imageops::crop_imm(img, x0, y0, x1 - x0, y1 - y0).to_image(), k);
    let step = size / side;
    for v in 0..SIDE {
        for u in 0..SIDE {
            let (du, dv) = ((u as f32 + 0.5 - side / 2.0) * step, (v as f32 + 0.5 - side / 2.0) * step);
            // In img pixels, then in the shrunk region's.
            let ix = cx + c * du - s * dv;
            let iy = cy + s * du + c * dv;
            let sx = (ix - x0 as f32) / k as f32 - 0.5;
            let sy = (iy - y0 as f32) / k as f32 - 0.5;
            out.put_pixel(u, v, image::Rgb(bilinear(&src, sx, sy)));
        }
    }
    out
}

/// Block means of `k` x `k` (the ragged edge keeps its partial blocks).
fn shrink(img: &RgbImage, k: u32) -> RgbImage {
    if k <= 1 {
        return img.clone();
    }
    let (sw, sh) = (img.width() as usize, img.height() as usize);
    let (w, h) = (sw.div_ceil(k as usize), sh.div_ceil(k as usize));
    let k = k as usize;
    let src = img.as_raw();
    let mut out = vec![0u8; w * h * 3];
    // One output row at a time: sum its source rows into `acc` by column
    // block, with a count per block for the ragged edges.
    let mut acc = vec![0u32; w * 3];
    let mut cnt = vec![0u32; w];
    for oy in 0..h {
        acc.iter_mut().for_each(|a| *a = 0);
        cnt.iter_mut().for_each(|c| *c = 0);
        for sy in oy * k..((oy + 1) * k).min(sh) {
            let row = &src[sy * sw * 3..(sy + 1) * sw * 3];
            for (sx, p) in row.chunks_exact(3).enumerate() {
                let ox = sx / k;
                acc[ox * 3] += p[0] as u32;
                acc[ox * 3 + 1] += p[1] as u32;
                acc[ox * 3 + 2] += p[2] as u32;
                cnt[ox] += 1;
            }
        }
        let dst = &mut out[oy * w * 3..(oy + 1) * w * 3];
        for ox in 0..w {
            let n = cnt[ox].max(1);
            for c in 0..3 {
                dst[ox * 3 + c] = ((acc[ox * 3 + c] + n / 2) / n) as u8;
            }
        }
    }
    RgbImage::from_raw(w as u32, h as u32, out).expect("sized to fit")
}

fn bilinear(img: &RgbImage, x: f32, y: f32) -> [u8; 3] {
    let (w, h) = (img.width() as i64, img.height() as i64);
    if x < -1.0 || y < -1.0 || x > w as f32 || y > h as f32 {
        return [0, 0, 0];
    }
    let (fx, fy) = (x.floor(), y.floor());
    let (tx, ty) = (x - fx, y - fy);
    let px = |xx: i64, yy: i64| -> [f32; 3] {
        if xx < 0 || yy < 0 || xx >= w || yy >= h {
            [0.0; 3]
        } else {
            img.get_pixel(xx as u32, yy as u32).0.map(|v| v as f32)
        }
    };
    let (x0, y0) = (fx as i64, fy as i64);
    let (a, b, c, d) = (px(x0, y0), px(x0 + 1, y0), px(x0, y0 + 1), px(x0 + 1, y0 + 1));
    let mut out = [0u8; 3];
    for i in 0..3 {
        let top = a[i] + (b[i] - a[i]) * tx;
        let bot = c[i] + (d[i] - c[i]) * tx;
        out[i] = (top + (bot - top) * ty).round().clamp(0.0, 255.0) as u8;
    }
    out
}

pub struct FaceMesh {
    pub opened: Opened,
    input: String,
}

impl FaceMesh {
    pub fn open(model: &Path, want: Want, opts: OpenOptions) -> Result<Self> {
        let opened = open(model, want, opts)?;
        let input = opened.session.inputs()[0].name().to_string();
        Ok(FaceMesh { opened, input })
    }

    /// The mesh of the face in `crop` ([`SIDE`] x [`SIDE`], from [`face_crop`]).
    pub fn run(&mut self, crop: &RgbImage) -> Result<(Mesh, Timing)> {
        anyhow::ensure!(crop.width() == SIDE && crop.height() == SIDE, "the face crop must be {SIDE} x {SIDE}");
        let t = Instant::now();
        let data: Vec<f32> = crop.as_raw().iter().map(|v| *v as f32 / 255.0).collect();
        let tensor = ort::value::Tensor::from_array(([1usize, SIDE as usize, SIDE as usize, 3], data)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let pre_ms = ms_since(t);
        let t = Instant::now();
        let outputs = self.opened.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let lm = output_f32(&outputs, "Identity")?;
        let flag = output_f32(&outputs, "Identity_1")?;
        drop(outputs);
        let run_ms = ms_since(t);
        anyhow::ensure!(lm.len() == 478 * 3 && !flag.is_empty(), "unexpected face mesh output sizes ({}, {})", lm.len(), flag.len());
        let points = lm.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
        Ok((Mesh { points, face: sigmoid(flag[0]) }, Timing { pre_ms, run_ms, post_ms: 0.0 }))
    }
}

pub struct Blendshapes {
    pub opened: Opened,
    input: String,
}

impl Blendshapes {
    pub fn open(model: &Path, want: Want, opts: OpenOptions) -> Result<Self> {
        let opened = open(model, want, opts)?;
        let input = opened.session.inputs()[0].name().to_string();
        Ok(Blendshapes { opened, input })
    }

    /// The 52 coefficients for `mesh` ([`blendshape`] names the positions).
    pub fn run(&mut self, mesh: &Mesh) -> Result<(Vec<f32>, Timing)> {
        let t = Instant::now();
        let data: Vec<f32> = BLENDSHAPE_POINTS.iter().flat_map(|&i| [mesh.points[i][0], mesh.points[i][1]]).collect();
        let tensor = ort::value::Tensor::from_array(([1usize, BLENDSHAPE_POINTS.len(), 2], data)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let outputs = self.opened.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let name = outputs.keys().next().map(str::to_string).unwrap_or_default();
        let v = output_f32(&outputs, &name)?;
        drop(outputs);
        anyhow::ensure!(v.len() == blendshape::COUNT, "unexpected blendshape output size {}", v.len());
        Ok((v, Timing { pre_ms: 0.0, run_ms: ms_since(t), post_ms: 0.0 }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crop_is_centred_and_turned_by_the_angle() {
        // A 400 x 400 image, red right of x = 200, blue below y = 200 (green
        // where neither). Unturned, the crop's right half is red; turned a
        // quarter turn, the crop's +x points down the image, so its right half
        // is blue.
        let img = RgbImage::from_fn(400, 400, |x, y| image::Rgb([if x >= 200 { 255 } else { 0 }, if x < 200 && y < 200 { 255 } else { 0 }, if y >= 200 { 255 } else { 0 }]));
        let c = face_crop(&img, 200.0, 200.0, 200.0, 0.0);
        assert_eq!((c.width(), c.height()), (SIDE, SIDE));
        assert_eq!(c.get_pixel(SIDE - 10, 10).0[0], 255, "right of centre is red");
        assert_eq!(c.get_pixel(10, 10).0, [0, 255, 0], "top-left is green");
        let t = face_crop(&img, 200.0, 200.0, 200.0, std::f32::consts::FRAC_PI_2);
        assert_eq!(t.get_pixel(SIDE - 10, SIDE / 2 - 30).0[2], 255, "turned: the crop's right is the image's bottom");
        assert_eq!(t.get_pixel(10, SIDE / 2 + 30).0[2], 0, "and its left is the image's top");
        assert_eq!(t.get_pixel(SIDE / 2 - 30, 10).0, [255, 0, 0], "and its top is the image's right, not mirrored");
    }

    #[test]
    fn a_big_square_is_shrunk_first_and_outside_is_black() {
        // 2000 px square from a 2000 px image of mid grey: every sample is grey
        // (block means of grey), and a square hanging off the edge is black there.
        let img = RgbImage::from_pixel(2000, 2000, image::Rgb([128, 128, 128]));
        let c = face_crop(&img, 1000.0, 1000.0, 2000.0, 0.3);
        assert_eq!(c.get_pixel(SIDE / 2, SIDE / 2).0, [128, 128, 128]);
        let edge = face_crop(&img, 0.0, 0.0, 400.0, 0.0);
        assert_eq!(edge.get_pixel(5, 5).0, [0, 0, 0]);
        assert_eq!(edge.get_pixel(SIDE - 5, SIDE - 5).0, [128, 128, 128]);
    }

    #[test]
    fn shrink_averages_blocks_and_keeps_the_ragged_edge() {
        // 5 x 2, k = 2: blocks of columns 0-1, 2-3 and the lone column 4.
        let img = RgbImage::from_fn(5, 2, |x, y| image::Rgb([(x * 10 + y) as u8, 7, 0]));
        let s = shrink(&img, 2);
        assert_eq!((s.width(), s.height()), (3, 1));
        assert_eq!(s.get_pixel(0, 0).0, [6, 7, 0], "(0+1+10+11)/4 rounded");
        assert_eq!(s.get_pixel(2, 0).0, [41, 7, 0], "(40+41)/2 rounded");
    }

    #[test]
    fn eye_aspect_is_opening_over_width() {
        let mut points = vec![[0.0f32; 3]; 478];
        let e = &EYE_VIEWER_LEFT;
        points[e.corners.0] = [0.0, 0.0, 0.0];
        points[e.corners.1] = [40.0, 0.0, 0.0];
        for (u, l) in e.upper.iter().zip(&e.lower) {
            points[*u] = [20.0, -6.0, 0.0];
            points[*l] = [20.0, 6.0, 0.0];
        }
        let m = Mesh { points, face: 1.0 };
        assert!((m.aspect(e) - 0.3).abs() < 1e-6);
    }

    #[test]
    fn yaw_is_positive_when_the_viewers_right_cheek_is_further_away() {
        let mut points = vec![[0.0f32; 3]; 478];
        points[234] = [60.0, 128.0, 0.0];
        points[454] = [200.0, 128.0, 0.0];
        assert!(Mesh { points: points.clone(), face: 1.0 }.yaw_deg().abs() < 1e-4, "square on");
        points[454][2] = 140.0;
        assert!((Mesh { points: points.clone(), face: 1.0 }.yaw_deg() - 45.0).abs() < 1e-3);
        points[454][2] = -140.0;
        assert!((Mesh { points, face: 1.0 }.yaw_deg() + 45.0).abs() < 1e-3);
    }

    #[test]
    fn the_iris_offset_is_across_the_eye_and_down_from_the_lids() {
        let mut points = vec![[0.0f32; 3]; 478];
        for (e, iris, x0) in [(&EYE_VIEWER_LEFT, IRIS_VIEWER_LEFT, 40.0f32), (&EYE_VIEWER_RIGHT, IRIS_VIEWER_RIGHT, 160.0)] {
            points[e.corners.0] = [x0, 100.0, 0.0];
            points[e.corners.1] = [x0 + 40.0, 100.0, 0.0];
            for (u, l) in e.upper.iter().zip(&e.lower) {
                points[*u] = [x0 + 20.0, 94.0, 0.0];
                points[*l] = [x0 + 20.0, 106.0, 0.0];
            }
            points[iris] = [x0 + 20.0, 100.0, 0.0];
        }
        let m = Mesh { points: points.clone(), face: 1.0 };
        for (across, down) in m.iris_offsets() {
            assert!(across.abs() < 1e-6 && down.abs() < 1e-6, "centred iris: ({across}, {down})");
        }
        // Both irises 8 px to the viewer's right and 4 px down in a 40 px wide eye.
        for iris in [IRIS_VIEWER_LEFT, IRIS_VIEWER_RIGHT] {
            points[iris][0] += 8.0;
            points[iris][1] += 4.0;
        }
        for (across, down) in (Mesh { points, face: 1.0 }).iris_offsets() {
            assert!((across - 0.2).abs() < 1e-5 && (down - 0.1).abs() < 1e-5, "({across}, {down})");
        }
    }

    #[test]
    fn pitch_is_positive_when_the_chin_is_further_away() {
        let mut points = vec![[0.0f32; 3]; 478];
        points[10] = [128.0, 40.0, 0.0];
        points[152] = [128.0, 140.0, 0.0];
        let level = Mesh { points: points.clone(), face: 1.0 };
        assert!(level.pitch_deg().abs() < 1e-4);
        points[152][2] = 100.0;
        let down = Mesh { points: points.clone(), face: 1.0 };
        assert!((down.pitch_deg() - 45.0).abs() < 1e-3, "{}", down.pitch_deg());
        points[152][2] = -100.0;
        assert!((Mesh { points, face: 1.0 }.pitch_deg() + 45.0).abs() < 1e-3);
    }
}
