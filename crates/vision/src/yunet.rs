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

use crate::geom::{letterbox, nms, to_nchw, BBox, Channels, Detection, Pad};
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
/// input pixels, keeping scores >= `score_threshold`, then NMS.
pub fn decode(levels: &[Level<'_>], in_w: u32, in_h: u32, score_threshold: f32) -> Vec<Detection> {
    let mut dets = Vec::new();
    for l in levels {
        let s = l.stride as f32;
        let cols = (in_w / l.stride) as usize;
        let rows = (in_h / l.stride) as usize;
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
    nms(dets, NMS_IOU)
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
        let data = to_nchw(&canvas, Channels::Bgr, 1.0);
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
        let dets = decode(&levels, cw, ch, score_threshold)
            .into_iter()
            .map(|d| Detection {
                bbox: fit.box_to_image(d.bbox).clamp(img.width() as f32, img.height() as f32),
                score: d.score,
                landmarks: d.landmarks.map(|lm| lm.map(|(x, y)| fit.to_image(x, y))),
            })
            .collect();
        Ok(Found { dets, timing: Timing { pre_ms, run_ms, post_ms: ms_since(t) } })
    }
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
        let dets = decode(&[level], 16, 16, 0.5);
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
    fn scores_below_threshold_and_out_of_range_values_are_handled() {
        // cls 1.7 clamps to 1; obj 0.16 -> score 0.4: dropped at 0.5, kept at 0.3.
        let cls = vec![1.7f32];
        let obj = vec![0.16f32];
        let bbox = vec![0.0f32; 4];
        let kps = vec![0.0f32; 10];
        let mk = || Level { stride: 32, cls: &cls, obj: &obj, bbox: &bbox, kps: &kps };
        assert!(decode(&[mk()], 32, 32, 0.5).is_empty());
        let kept = decode(&[mk()], 32, 32, 0.3);
        assert_eq!(kept.len(), 1);
        assert!((kept[0].score - 0.4).abs() < 1e-6);
    }
}
