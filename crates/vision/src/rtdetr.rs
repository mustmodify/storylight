//! RT-DETRv2 (r18vd, COCO; `onnx-community/rtdetr_v2_r18vd-ONNX`, Apache-2.0).
//! `person` through [`RtDetr::detect`]; the other COCO classes Storylight tags
//! ([`OBJECT_CLASSES`]) come out of the same run through [`RtDetr::detect_all`],
//! which costs no more model time: the network scores all 80 classes for every
//! query whether or not they are read.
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

/// The COCO classes Storylight tags besides `person`: (index in this model's
/// labels, tag, is it an animal). An animal frame is tagged `animal` and the
/// class (JW, 2026-09-05). `tie`, `wine-glass` and `book` are tagged as what
/// they are, not as the occasion they hint at. The labels are this model's own
/// (`rtdetr_v2_r18vd.config.json`), so the indices are not the 91-slot COCO ids.
pub const OBJECT_CLASSES: [(usize, &str, bool); 27] = [
    (14, "bird", true),
    (15, "cat", true),
    (16, "dog", true),
    (17, "horse", true),
    (18, "sheep", true),
    (19, "cow", true),
    (20, "elephant", true),
    (21, "bear", true),
    (22, "zebra", true),
    (23, "giraffe", true),
    (1, "bicycle", false),
    (2, "car", false),
    (3, "motorbike", false),
    (4, "aeroplane", false),
    (6, "train", false),
    (7, "truck", false),
    (8, "boat", false),
    (27, "tie", false),
    (29, "frisbee", false),
    (30, "skis", false),
    (31, "snowboard", false),
    (32, "sports-ball", false),
    (33, "kite", false),
    (36, "skateboard", false),
    (37, "surfboard", false),
    (40, "wine-glass", false),
    (73, "book", false),
];

/// One kept-class object a query found.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectDet {
    /// Index into [`OBJECT_CLASSES`].
    pub class: usize,
    pub detection: Detection,
}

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

/// Decode every query whose single best class (of all `classes`) is one of
/// [`OBJECT_CLASSES`] and scores at least `score_threshold(class index)`, best
/// first. A query is one object, so it counts once, for its best class: a
/// "dog" query that is really a person at 0.45 does not also tag a dog.
pub fn decode_objects(logits: &[f32], boxes: &[f32], classes: usize, img_w: f32, img_h: f32, score_threshold: impl Fn(usize) -> f32) -> Vec<ObjectDet> {
    if classes == 0 {
        return Vec::new();
    }
    let queries = boxes.len() / 4;
    let mut out: Vec<ObjectDet> = (0..queries)
        .filter_map(|q| {
            let row = logits.get(q * classes..(q + 1) * classes)?;
            let (best, logit) = row.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1))?;
            let class = OBJECT_CLASSES.iter().position(|c| c.0 == best)?;
            let score = sigmoid(logit);
            if score < score_threshold(best) {
                return None;
            }
            let b = &boxes[q * 4..q * 4 + 4];
            let bbox = BBox::from_cxcywh(b[0] * img_w, b[1] * img_h, b[2] * img_w, b[3] * img_h).clamp(img_w, img_h);
            Some(ObjectDet { class, detection: Detection { bbox, score, landmarks: None } })
        })
        .collect();
    out.sort_by(|a, b| b.detection.score.total_cmp(&a.detection.score));
    out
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

    /// One model run: (logits, boxes, pre ms, run ms).
    fn run(&mut self, img: &RgbImage) -> Result<(Vec<f32>, Vec<f32>, f64, f64)> {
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
        Ok((logits, boxes, pre_ms, ms_since(t)))
    }

    pub fn detect(&mut self, img: &RgbImage, score_threshold: f32) -> Result<Found> {
        Ok(self.detect_all(img, score_threshold, |_| f32::INFINITY)?.0)
    }

    /// People from `person_threshold` and the [`OBJECT_CLASSES`] objects from
    /// `object_threshold(class index)`, from one run of the model.
    pub fn detect_all(&mut self, img: &RgbImage, person_threshold: f32, object_threshold: impl Fn(usize) -> f32) -> Result<(Found, Vec<ObjectDet>)> {
        let (logits, boxes, pre_ms, run_ms) = self.run(img)?;
        let t = Instant::now();
        let queries = boxes.len() / 4;
        let classes = if queries > 0 { logits.len() / queries } else { 0 };
        let (w, h) = (img.width() as f32, img.height() as f32);
        let dets = decode(&logits, &boxes, classes, w, h, person_threshold);
        let objects = decode_objects(&logits, &boxes, classes, w, h, object_threshold);
        Ok((Found { dets, timing: Timing { pre_ms, run_ms, post_ms: ms_since(t) } }, objects))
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

    #[test]
    fn objects_count_once_for_their_best_class_and_only_the_kept_ones() {
        // 80 classes: query 0 is a zebra (22) at logit 3, query 1 is a person
        // with a weaker dog (16) beside it, query 2 is a toothbrush (79), query
        // 3 is an unsure zebra.
        let classes = 80;
        let mut logits = vec![-8.0f32; 4 * classes];
        logits[22] = 3.0;
        logits[classes] = 2.0;
        logits[classes + 16] = -0.2;
        logits[2 * classes + 79] = 4.0;
        logits[3 * classes + 22] = -0.5;
        let boxes = vec![0.5, 0.5, 0.2, 0.4, /**/ 0.1, 0.1, 0.1, 0.1, /**/ 0.2, 0.2, 0.1, 0.1, /**/ 0.9, 0.9, 0.1, 0.1];
        let objs = decode_objects(&logits, &boxes, classes, 1000.0, 500.0, |_| 0.5);
        assert_eq!(objs.len(), 1, "{objs:?}");
        assert_eq!(OBJECT_CLASSES[objs[0].class].1, "zebra");
        assert!((objs[0].detection.score - sigmoid(3.0)).abs() < 1e-6);
        // A looser threshold admits the unsure zebra, but still not the dog
        // under the person or the toothbrush.
        let low = decode_objects(&logits, &boxes, classes, 1000.0, 500.0, |_| 0.3);
        assert_eq!(low.len(), 2);
        assert!(low.iter().all(|o| OBJECT_CLASSES[o.class].1 == "zebra"));
    }

    #[test]
    fn the_class_table_has_no_duplicates_and_leaves_person_alone() {
        let mut idx: Vec<usize> = OBJECT_CLASSES.iter().map(|c| c.0).collect();
        idx.sort();
        idx.dedup();
        assert_eq!(idx.len(), OBJECT_CLASSES.len());
        assert!(!idx.contains(&PERSON));
        assert_eq!(OBJECT_CLASSES.iter().filter(|c| c.2).count(), 10);
    }

    /// The model's own label list, from `rtdetr_v2_r18vd.config.json` in
    /// `STORYLIGHT_MODELS` or the repo's `models` folder. `None` (the test is
    /// skipped) when the file isn't there: the models are not in git.
    fn id2label() -> Option<Vec<(usize, String)>> {
        let dirs = [std::env::var("STORYLIGHT_MODELS").ok().map(std::path::PathBuf::from), Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models"))];
        let text = dirs.into_iter().flatten().find_map(|d| std::fs::read_to_string(d.join("rtdetr_v2_r18vd.config.json")).ok())?;
        let block = &text[text.find("\"id2label\"")?..];
        let block = &block[block.find('{')? + 1..];
        let block = &block[..block.find('}')?];
        Some(
            block
                .lines()
                .filter_map(|l| {
                    let (k, v) = l.trim().trim_end_matches(',').split_once(':')?;
                    Some((k.trim().trim_matches('"').parse().ok()?, v.trim().trim_matches('"').to_string()))
                })
                .collect(),
        )
    }

    /// A different model file with another label order would shift every tag
    /// without a compile error, so each [`OBJECT_CLASSES`] index is checked
    /// against the model's own `id2label`: the tag is the label, spaces
    /// hyphenated (`sports ball` is `sports-ball`). Skipped without the models.
    #[test]
    fn every_object_class_index_is_that_labels_slot_in_the_models_id2label() {
        let Some(labels) = id2label() else {
            eprintln!("skipped: rtdetr_v2_r18vd.config.json not found (set STORYLIGHT_MODELS)");
            return;
        };
        assert_eq!(labels.len(), 80, "the model has 80 classes");
        assert_eq!(labels.iter().find(|l| l.0 == PERSON).map(|l| l.1.as_str()), Some("person"));
        for (index, tag, _) in OBJECT_CLASSES {
            let label = labels.iter().find(|l| l.0 == index).map(|l| l.1.replace(' ', "-"));
            assert_eq!(label.as_deref(), Some(tag), "OBJECT_CLASSES index {index} is `{tag}` but the model's label there is {label:?}");
        }
    }
}
