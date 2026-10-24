//! YuNet face detector (OpenCV zoo, `face_detection_yunet_2023mar.onnx`, MIT).
//!
//! Input: BGR, 0..255 floats, NCHW, sides a multiple of 32. Outputs, per
//! stride s in {8, 16, 32}: `cls_s` [1, N, 1], `obj_s` [1, N, 1], `bbox_s`
//! [1, N, 4] and `kps_s` [1, N, 10], one row per grid cell (row-major,
//! `N = (W/s) * (H/s)`). Decoding follows OpenCV's `FaceDetectorYN`:
//! score = sqrt(cls * obj); the box centre is (cell + offset) * s and its size
//! exp(raw) * s; landmarks are (cell + offset) * s. Then NMS.

use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use image::RgbImage;

use crate::geom::{letterbox, nms, to_nchw, BBox, Channels, Detection, Fit, Pad};
use crate::provider::{open, OpenOptions, Opened, Want};
use crate::{fixed_input_hw, ms_since, output_f32, Found, Timing};

pub const STRIDES: [u32; 3] = [8, 16, 32];

/// OpenCV's default NMS overlap for YuNet.
pub const NMS_IOU: f32 = 0.3;

/// One stride's raw outputs.
pub struct Level<'a> {
    pub stride: u32,
    pub cls: &'a [f32],
    pub obj: &'a [f32],
    pub bbox: &'a [f32],
    pub kps: &'a [f32],
}

/// Decode raw outputs for an input of `in_w` x `in_h` into detections in
/// input pixels, keeping scores >= `score_threshold`, then NMS. An error when a level's outputs are
/// shorter than its grid needs: the model is not the one this decodes (QLT-70), and slicing them would panic.
pub fn decode(levels: &[Level<'_>], in_w: u32, in_h: u32, score_threshold: f32) -> Result<Vec<Detection>, String> {
    let mut dets = Vec::new();
    for l in levels {
        let s = l.stride as f32;
        let cols = (in_w / l.stride) as usize;
        let rows = (in_h / l.stride) as usize;
        let cells = cols * rows;
        for (what, have, want) in [("cls", l.cls.len(), cells), ("obj", l.obj.len(), cells), ("bbox", l.bbox.len(), cells * 4), ("kps", l.kps.len(), cells * 10)] {
            if have < want {
                return Err(format!("YuNet output {what} at stride {} has {have} values, a {cols}x{rows} grid needs {want}", l.stride));
            }
        }
        for r in 0..rows {
            for c in 0..cols {
                let i = r * cols + c;
                if i >= l.cls.len() || i >= l.obj.len() {
                    continue;
                }
                let score = (l.cls[i].clamp(0.0, 1.0) * l.obj[i].clamp(0.0, 1.0)).sqrt();
                if score < score_threshold {
                    continue;
                }
                let b = &l.bbox[i * 4..i * 4 + 4];
                let cx = (c as f32 + b[0]) * s;
                let cy = (r as f32 + b[1]) * s;
                let w = b[2].exp() * s;
                let h = b[3].exp() * s;
                let k = &l.kps[i * 10..i * 10 + 10];
                let mut lm = [(0.0, 0.0); 5];
                for (n, p) in lm.iter_mut().enumerate() {
                    *p = ((k[2 * n] + c as f32) * s, (k[2 * n + 1] + r as f32) * s);
                }
                dets.push(Detection { bbox: BBox::from_cxcywh(cx, cy, w, h), score, landmarks: Some(lm) });
            }
        }
    }
    Ok(nms(dets, NMS_IOU))
}

pub struct YuNet {
    pub opened: Opened,
    /// The longest side the image is scaled to (the model's own size if it
    /// fixes one).
    pub size: u32,
    fixed: Option<(u32, u32)>,
    input: String,
}

impl YuNet {
    /// Open the model. `size` is the longest input side for a model with a
    /// dynamic input; a model with a fixed input uses its own.
    pub fn open(model: &Path, want: Want, opts: OpenOptions, size: u32) -> Result<Self> {
        let opened = open(model, want, opts)?;
        let fixed = fixed_input_hw(&opened.session);
        let input = opened.session.inputs()[0].name().to_string();
        let size = fixed.map(|(h, w)| h.max(w)).unwrap_or(size);
        Ok(YuNet { opened, size, fixed, input })
    }

    /// Faces in `img`, boxes and landmarks in `img`'s pixels.
    pub fn detect(&mut self, img: &RgbImage, score_threshold: f32) -> Result<Found> {
        let t = Instant::now();
        let (cw, ch) = match self.fixed {
            Some((h, w)) => (w, h),
            None => {
                let s = self.size as f32 / img.width().max(img.height()) as f32;
                let up32 = |v: f32| ((v.round() as u32).div_ceil(32) * 32).max(32);
                (up32(img.width() as f32 * s), up32(img.height() as f32 * s))
            }
        };
        let (canvas, fit) = letterbox(img, cw, ch, Pad::TopLeft, [0, 0, 0]);
        let pre_ms = ms_since(t);
        let (raw, timing) = self.run_canvas(&canvas, score_threshold)?;
        let t = Instant::now();
        let dets = raw.into_iter().map(|d| map_detection(d, &fit, img)).collect();
        Ok(Found { dets, timing: Timing { pre_ms: pre_ms + timing.pre_ms, run_ms: timing.run_ms, post_ms: timing.post_ms + ms_since(t) } })
    }

    /// Faces in `img` found at a higher resolution than one model input
    /// allows: the whole frame once, plus `img` scaled so its longest side is
    /// `long_side` and cut into model-sized tiles overlapping by a quarter,
    /// each run separately. Results are merged by NMS. For faces too small
    /// to register when the whole frame is squeezed into one input.
    pub fn detect_tiled(&mut self, img: &RgbImage, score_threshold: f32, long_side: u32) -> Result<Found> {
        let mut all = self.detect(img, score_threshold)?;
        let tiles = self.detect_tiles(img, score_threshold, long_side)?;
        all.dets.extend(tiles.dets);
        let t = Instant::now();
        all.dets = nms(all.dets, NMS_IOU);
        all.timing = Timing {
            pre_ms: all.timing.pre_ms + tiles.timing.pre_ms,
            run_ms: all.timing.run_ms + tiles.timing.run_ms,
            post_ms: all.timing.post_ms + tiles.timing.post_ms + ms_since(t),
        };
        Ok(all)
    }

    /// The tiles of [`YuNet::detect_tiled`] alone, without the whole-frame
    /// run: for a caller that has already run [`YuNet::detect`] on the frame.
    /// Merged by NMS among themselves.
    pub fn detect_tiles(&mut self, img: &RgbImage, score_threshold: f32, long_side: u32) -> Result<Found> {
        let mut all = Found { dets: Vec::new(), timing: Timing::default() };
        let mut timing = all.timing;
        let t = Instant::now();
        let s = long_side as f32 / img.width().max(img.height()) as f32;
        // An image already at `long_side` is cut as it is.
        let resized;
        let big = if img.width().max(img.height()) == long_side {
            img
        } else {
            resized = image::imageops::resize(
                img,
                ((img.width() as f32 * s).round() as u32).max(1),
                ((img.height() as f32 * s).round() as u32).max(1),
                image::imageops::FilterType::Triangle,
            );
            &resized
        };
        timing.pre_ms += ms_since(t);
        let side = self.size;
        for (x, y) in tile_origins(big.width(), big.height(), side, side / 4) {
            let t = Instant::now();
            let crop = image::imageops::crop_imm(big, x, y, side.min(big.width() - x), side.min(big.height() - y)).to_image();
            let mut canvas = RgbImage::new(side, side);
            image::imageops::replace(&mut canvas, &crop, 0, 0);
            timing.pre_ms += ms_since(t);
            let (raw, tt) = self.run_canvas(&canvas, score_threshold)?;
            timing.pre_ms += tt.pre_ms;
            timing.run_ms += tt.run_ms;
            timing.post_ms += tt.post_ms;
            // Image pixel = (tile pixel + origin) / s, i.e. (p - pad) / s with pad = -origin.
            let fit = Fit { scale_x: s, scale_y: s, pad_x: -(x as f32), pad_y: -(y as f32) };
            all.dets.extend(raw.into_iter().map(|d| map_detection(d, &fit, img)));
        }
        let t = Instant::now();
        all.dets = nms(all.dets, NMS_IOU);
        timing.post_ms += ms_since(t);
        all.timing = timing;
        Ok(all)
    }

    /// Run the model on a canvas of exactly the model's input size; detections
    /// in canvas pixels.
    fn run_canvas(&mut self, canvas: &RgbImage, score_threshold: f32) -> Result<(Vec<Detection>, Timing)> {
        let (cw, ch) = (canvas.width(), canvas.height());
        let t = Instant::now();
        let data = to_nchw(canvas, Channels::Bgr, 1.0);
        let tensor = ort::value::Tensor::from_array(([1usize, 3, ch as usize, cw as usize], data)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let pre_ms = ms_since(t);

        let t = Instant::now();
        let outputs = self.opened.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut raw = Vec::new();
        for s in STRIDES {
            raw.push((
                s,
                output_f32(&outputs, &format!("cls_{s}"))?,
                output_f32(&outputs, &format!("obj_{s}"))?,
                output_f32(&outputs, &format!("bbox_{s}"))?,
                output_f32(&outputs, &format!("kps_{s}"))?,
            ));
        }
        drop(outputs);
        let run_ms = ms_since(t);

        let t = Instant::now();
        let levels: Vec<Level<'_>> =
            raw.iter().map(|(s, cls, obj, bbox, kps)| Level { stride: *s, cls, obj, bbox, kps }).collect();
        let dets = decode(&levels, cw, ch, score_threshold).map_err(anyhow::Error::msg)?;
        Ok((dets, Timing { pre_ms, run_ms, post_ms: ms_since(t) }))
    }
}

fn map_detection(d: Detection, fit: &Fit, img: &RgbImage) -> Detection {
    Detection {
        bbox: fit.box_to_image(d.bbox).clamp(img.width() as f32, img.height() as f32),
        score: d.score,
        // clamped to the image as the box is, so a stored landmark fraction stays within 0..1 (QLT-69)
        landmarks: d.landmarks.map(|lm| {
            lm.map(|(x, y)| {
                let (x, y) = fit.to_image(x, y);
                (x.clamp(0.0, img.width() as f32), y.clamp(0.0, img.height() as f32))
            })
        }),
    }
}

/// Top-left corners of `tile`-sized tiles covering a `w` x `h` image, each
/// overlapping its neighbour by at least `overlap`; the last tile in a row or
/// column is pulled back to end at the edge. A side shorter than `tile` gets
/// one tile at 0.
pub fn tile_origins(w: u32, h: u32, tile: u32, overlap: u32) -> Vec<(u32, u32)> {
    fn axis(len: u32, tile: u32, overlap: u32) -> Vec<u32> {
        if len <= tile {
            return vec![0];
        }
        let step = tile.saturating_sub(overlap).max(1);
        let mut v: Vec<u32> = (0..).map(|i| i * step).take_while(|&p| p + tile < len).collect();
        v.push(len - tile);
        v
    }
    let xs = axis(w, tile, overlap);
    let ys = axis(h, tile, overlap);
    ys.iter().flat_map(|&y| xs.iter().map(move |&x| (x, y))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16x16 input at stride 8 is a 2x2 grid. One cell (row 1, col 0)
    /// holds a face; the rest score 0.
    #[test]
    fn decodes_one_cell_into_box_score_and_landmarks() {
        let mut cls = vec![0.0f32; 4];
        let mut obj = vec![0.0f32; 4];
        let mut bbox = vec![0.0f32; 16];
        let mut kps = vec![0.0f32; 40];
        let i = 2; // row 1 * 2 cols + col 0
        cls[i] = 0.81;
        obj[i] = 1.0;
        bbox[i * 4..i * 4 + 4].copy_from_slice(&[0.5, 0.5, 2f32.ln(), 0.0]);
        kps[i * 10] = 0.25;
        kps[i * 10 + 1] = 0.75;
        let level = Level { stride: 8, cls: &cls, obj: &obj, bbox: &bbox, kps: &kps };
        let dets = decode(&[level], 16, 16, 0.5).unwrap();
        assert_eq!(dets.len(), 1, "{dets:?}");
        let d = &dets[0];
        assert!((d.score - 0.9).abs() < 1e-6, "score {}", d.score);
        // centre (0.5 * 8, 1.5 * 8) = (4, 12); size (2 * 8, 1 * 8) = (16, 8).
        let b = d.bbox;
        assert!((b.x1 + 4.0).abs() < 1e-4 && (b.y1 - 8.0).abs() < 1e-4, "{b:?}");
        assert!((b.x2 - 12.0).abs() < 1e-4 && (b.y2 - 16.0).abs() < 1e-4, "{b:?}");
        let lm = d.landmarks.unwrap();
        assert!((lm[0].0 - 2.0).abs() < 1e-4 && (lm[0].1 - 14.0).abs() < 1e-4, "{lm:?}");
        assert!((lm[1].0 - 0.0).abs() < 1e-4 && (lm[1].1 - 8.0).abs() < 1e-4, "{lm:?}");
    }

    #[test]
    fn tiles_cover_the_image_with_overlap_and_end_at_the_edges() {
        // 1280 x 853 in 640 tiles, overlap 160: x at 0, 480, 640; y at 0, 213.
        let t = tile_origins(1280, 853, 640, 160);
        assert_eq!(t, vec![(0, 0), (480, 0), (640, 0), (0, 213), (480, 213), (640, 213)]);
        // A side no longer than a tile is one tile.
        assert_eq!(tile_origins(640, 300, 640, 160), vec![(0, 0)]);
    }

    /// QLT-70: outputs shorter than the grid needs are an error naming which and how short, not an index panic (which reopened the pair
    /// and panicked again on every frame).
    #[test]
    fn outputs_shorter_than_the_grid_are_an_error_not_a_panic() {
        let (cls, obj) = (vec![0.0f32; 4], vec![0.0f32; 4]);
        let (bbox, kps) = (vec![0.0f32; 16], vec![0.0f32; 40]);
        let ok = Level { stride: 8, cls: &cls, obj: &obj, bbox: &bbox, kps: &kps };
        assert!(decode(&[ok], 16, 16, 0.5).is_ok());
        let short_bbox = vec![0.0f32; 8];
        let e = decode(&[Level { stride: 8, cls: &cls, obj: &obj, bbox: &short_bbox, kps: &kps }], 16, 16, 0.5).unwrap_err();
        assert!(e.contains("bbox") && e.contains("needs 16"), "{e}");
        let short_kps = vec![0.0f32; 39];
        let e = decode(&[Level { stride: 8, cls: &cls, obj: &obj, bbox: &bbox, kps: &short_kps }], 16, 16, 0.5).unwrap_err();
        assert!(e.contains("kps"), "{e}");
        let short_cls = vec![0.0f32; 3];
        assert!(decode(&[Level { stride: 8, cls: &short_cls, obj: &obj, bbox: &bbox, kps: &kps }], 16, 16, 0.5).is_err());
    }

    /// QLT-69: a landmark the model puts beyond the picture's edge is held at the edge, as the box is.
    #[test]
    fn landmarks_are_held_inside_the_image() {
        let img = RgbImage::new(100, 50);
        let (_canvas, fit) = letterbox(&img, 160, 160, Pad::TopLeft, [0, 0, 0]);
        let d = Detection {
            bbox: BBox { x1: 10.0, y1: 10.0, x2: 40.0, y2: 40.0 },
            score: 0.9,
            landmarks: Some([(-5.0, 500.0), (20.0, 20.0), (900.0, -3.0), (0.0, 0.0), (159.0, 159.0)]),
        };
        let lm = map_detection(d, &fit, &img).landmarks.unwrap();
        for (x, y) in lm {
            assert!((0.0..=100.0).contains(&x) && (0.0..=50.0).contains(&y), "({x}, {y}) is outside 100x50");
        }
        assert_eq!(lm[0], (0.0, 50.0));
        assert_eq!(lm[2], (100.0, 0.0));
    }

    #[test]
    fn scores_below_threshold_and_out_of_range_values_are_handled() {
        // cls 1.7 clamps to 1; obj 0.16 -> score 0.4: dropped at 0.5, kept at 0.3.
        let cls = vec![1.7f32];
        let obj = vec![0.16f32];
        let bbox = vec![0.0f32; 4];
        let kps = vec![0.0f32; 10];
        let mk = || Level { stride: 32, cls: &cls, obj: &obj, bbox: &bbox, kps: &kps };
        assert!(decode(&[mk()], 32, 32, 0.5).unwrap().is_empty());
        let kept = decode(&[mk()], 32, 32, 0.3).unwrap();
        assert_eq!(kept.len(), 1);
        assert!((kept[0].score - 0.4).abs() < 1e-6);
    }
}
