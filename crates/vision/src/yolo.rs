//! Ultralytics YOLO11n (COCO; official `yolo11n.onnx` release asset,
//! AGPL-3.0), `person` class only.
//!
//! Input `images`: RGB, 0..1, NCHW, 640 x 640, the image letterboxed into the
//! centre on grey (114). Output `output0` [1, 4 + classes, A], channel-major:
//! for anchor `a`, `out[k * A + a]` is cx, cy, w, h (k = 0..4, input pixels)
//! then each class's probability. As in Ultralytics' own NMS, an anchor
//! counts as a person only when `person` is its best class, then NMS.

use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use image::RgbImage;

use crate::geom::{letterbox, nms, to_nchw, BBox, Channels, Detection, Fit, Pad};
use crate::provider::{open, OpenOptions, Opened, Want};
use crate::{fixed_input_hw, ms_since, output_f32, Found, Timing};

pub const PERSON: usize = 0;

/// Ultralytics' default NMS overlap.
pub const NMS_IOU: f32 = 0.7;

/// Decode `out` ([4 + classes] x `anchors`, channel-major) into person
/// detections in image pixels via `fit`, keeping scores >= `score_threshold`.
pub fn decode(out: &[f32], anchors: usize, fit: &Fit, score_threshold: f32) -> Vec<Detection> {
    if anchors == 0 {
        return Vec::new();
    }
    let channels = out.len() / anchors;
    let at = |k: usize, a: usize| out[k * anchors + a];
    let mut dets = Vec::new();
    for a in 0..anchors {
        let person = at(4 + PERSON, a);
        if person < score_threshold {
            continue;
        }
        if (4..channels).any(|k| k != 4 + PERSON && at(k, a) > person) {
            continue;
        }
        let bbox = BBox::from_cxcywh(at(0, a), at(1, a), at(2, a), at(3, a));
        dets.push(Detection { bbox: fit.box_to_image(bbox), score: person, landmarks: None });
    }
    nms(dets, NMS_IOU)
}

pub struct Yolo {
    pub opened: Opened,
    pub size: u32,
    input: String,
}

impl Yolo {
    pub fn open(model: &Path, want: Want, opts: OpenOptions, size: u32) -> Result<Self> {
        const DIMS_640: &[(&str, i64)] = &[("batch", 1), ("height", 640), ("width", 640)];
        let opts = if opts.dims.is_empty() && size == 640 { OpenOptions { dims: DIMS_640, ..opts } } else { opts };
        let opened = open(model, want, opts)?;
        let size = fixed_input_hw(&opened.session).map(|(h, _)| h).unwrap_or(size);
        let input = opened.session.inputs()[0].name().to_string();
        Ok(Yolo { opened, size, input })
    }

    pub fn detect(&mut self, img: &RgbImage, score_threshold: f32) -> Result<Found> {
        let t = Instant::now();
        let (canvas, fit) = letterbox(img, self.size, self.size, Pad::Centre, [114, 114, 114]);
        let data = to_nchw(&canvas, Channels::Rgb, 1.0 / 255.0);
        let n = self.size as usize;
        let tensor = ort::value::Tensor::from_array(([1usize, 3, n, n], data)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let pre_ms = ms_since(t);

        let name = self.opened.session.outputs()[0].name().to_string();
        let t = Instant::now();
        let outputs = self.opened.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let out = output_f32(&outputs, &name)?;
        let (shape, _) = outputs[name.as_str()].try_extract_tensor::<f32>().map_err(|e| anyhow::anyhow!("{e}"))?;
        let anchors = shape.last().copied().unwrap_or(0).max(0) as usize;
        drop(outputs);
        let run_ms = ms_since(t);

        let t = Instant::now();
        let dets = decode(&out, anchors, &fit, score_threshold)
            .into_iter()
            .map(|d| Detection { bbox: d.bbox.clamp(img.width() as f32, img.height() as f32), ..d })
            .collect();
        Ok(Found { dets, timing: Timing { pre_ms, run_ms, post_ms: ms_since(t) } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> Fit {
        Fit { scale_x: 1.0, scale_y: 1.0, pad_x: 0.0, pad_y: 0.0 }
    }

    /// 3 anchors, 2 classes, laid out channel-major: rows cx, cy, w, h,
    /// p(person), p(other).
    #[test]
    fn decodes_channel_major_output_with_argmax_and_nms() {
        #[rustfmt::skip]
        let out = vec![
            50.0, 52.0, 200.0, // cx
            50.0, 50.0, 200.0, // cy
            20.0, 20.0,  20.0, // w
            40.0, 40.0,  20.0, // h
             0.9,  0.8,   0.5, // person
             0.1,  0.1,   0.9, // other: anchor 2 is not a person
        ];
        let dets = decode(&out, 3, &identity(), 0.25);
        assert_eq!(dets.len(), 1, "{dets:?}"); // anchor 1 overlaps anchor 0 (IoU 0.82)
        assert_eq!(dets[0].score, 0.9);
        let b = dets[0].bbox;
        assert_eq!((b.x1, b.y1, b.x2, b.y2), (40.0, 30.0, 60.0, 70.0));
    }

    #[test]
    fn maps_letterboxed_boxes_back_to_the_image() {
        // A 1280x640 image in a 640 letterbox: scale 0.5, 160 px bands top and bottom.
        let fit = Fit { scale_x: 0.5, scale_y: 0.5, pad_x: 0.0, pad_y: 160.0 };
        let out = vec![320.0, 320.0, 100.0, 100.0, 0.6];
        let dets = decode(&out, 1, &fit, 0.25);
        let b = dets[0].bbox;
        assert_eq!((b.x1, b.y1, b.x2, b.y2), (540.0, 220.0, 740.0, 420.0));
    }
}
