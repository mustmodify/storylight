//! RT-DETRv2 (r18vd, COCO; `onnx-community/rtdetr_v2_r18vd-ONNX`, Apache-2.0),
//! `person` class only.
//!
//! Input `pixel_values`: RGB, 0..1, NCHW, the image stretched to 640 x 640
//! (the model's preprocessor config: resize, rescale 1/255, no normalising, no
//! padding). Outputs: `logits` [1, Q, 80] (sigmoid gives each class's
//! probability) and `pred_boxes` [1, Q, 4], each (cx, cy, w, h) as fractions
//! of the input, so of the original image too. A DETR model's queries don't
//! duplicate each other, so there is no NMS.

use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use image::RgbImage;

use crate::geom::{stretch, to_nchw, BBox, Channels, Detection};
use crate::provider::{open, OpenOptions, Opened, Want};
use crate::{fixed_input_hw, ms_since, output_f32, Found, Timing};

/// COCO class index of `person` in this model's labels.
pub const PERSON: usize = 0;

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// Decode `logits` [Q * classes] and `boxes` [Q * 4] into person detections
/// in an image of `img_w` x `img_h`, keeping scores >= `score_threshold`, best
/// first.
pub fn decode(logits: &[f32], boxes: &[f32], classes: usize, img_w: f32, img_h: f32, score_threshold: f32) -> Vec<Detection> {
    let queries = boxes.len() / 4;
    let mut dets: Vec<Detection> = (0..queries)
        .filter_map(|q| {
            let score = sigmoid(*logits.get(q * classes + PERSON)?);
            if score < score_threshold {
                return None;
            }
            let b = &boxes[q * 4..q * 4 + 4];
            let bbox = BBox::from_cxcywh(b[0] * img_w, b[1] * img_h, b[2] * img_w, b[3] * img_h).clamp(img_w, img_h);
            Some(Detection { bbox, score, landmarks: None })
        })
        .collect();
    dets.sort_by(|a, b| b.score.total_cmp(&a.score));
    dets
}

pub struct RtDetr {
    pub opened: Opened,
    pub size: u32,
    input: String,
}

impl RtDetr {
    /// Open the model; `size` is the square input side for a model with a
    /// dynamic input (640 is what it was trained at).
    pub fn open(model: &Path, want: Want, opts: OpenOptions, size: u32) -> Result<Self> {
        const DIMS_640: &[(&str, i64)] = &[("batch_size", 1), ("height", 640), ("width", 640)];
        let opts = if opts.dims.is_empty() && size == 640 { OpenOptions { dims: DIMS_640, ..opts } } else { opts };
        let opened = open(model, want, opts)?;
        let size = fixed_input_hw(&opened.session).map(|(h, _)| h).unwrap_or(size);
        let input = opened.session.inputs()[0].name().to_string();
        Ok(RtDetr { opened, size, input })
    }

    pub fn detect(&mut self, img: &RgbImage, score_threshold: f32) -> Result<Found> {
        let t = Instant::now();
        let (canvas, _) = stretch(img, self.size, self.size);
        let data = to_nchw(&canvas, Channels::Rgb, 1.0 / 255.0);
        let n = self.size as usize;
        let tensor = ort::value::Tensor::from_array(([1usize, 3, n, n], data)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let pre_ms = ms_since(t);

        let t = Instant::now();
        let outputs = self.opened.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let logits = output_f32(&outputs, "logits")?;
        let boxes = output_f32(&outputs, "pred_boxes")?;
        drop(outputs);
        let run_ms = ms_since(t);

        let t = Instant::now();
        let queries = boxes.len() / 4;
        let classes = if queries > 0 { logits.len() / queries } else { 0 };
        let dets = decode(&logits, &boxes, classes, img.width() as f32, img.height() as f32, score_threshold);
        Ok(Found { dets, timing: Timing { pre_ms, run_ms, post_ms: ms_since(t) } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_confident_person_queries_scaled_to_the_image() {
        // 3 queries x 2 classes: a confident person, a confident non-person,
        // and an unsure person.
        let logits = vec![3.0, -5.0, /**/ -5.0, 4.0, /**/ -0.5, -5.0];
        let boxes = vec![0.5, 0.5, 0.2, 0.4, /**/ 0.1, 0.1, 0.1, 0.1, /**/ 0.9, 0.9, 0.1, 0.1];
        let dets = decode(&logits, &boxes, 2, 1000.0, 500.0, 0.5);
        assert_eq!(dets.len(), 1, "{dets:?}");
        assert!((dets[0].score - sigmoid(3.0)).abs() < 1e-6);
        let b = dets[0].bbox;
        // centre (500, 250), size (200, 200).
        assert!((b.x1 - 400.0).abs() < 1e-3 && (b.y1 - 150.0).abs() < 1e-3, "{b:?}");
        assert!((b.x2 - 600.0).abs() < 1e-3 && (b.y2 - 350.0).abs() < 1e-3, "{b:?}");
        // The unsure one appears at a lower threshold, after the confident one.
        let low = decode(&logits, &boxes, 2, 1000.0, 500.0, 0.3);
        assert_eq!(low.len(), 2);
        assert!(low[0].score > low[1].score);
    }
}
