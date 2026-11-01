//! Semantic segmentation and foreground matting through ONNX Runtime, for the
//! masking trial (docs/design/masking-trial.md).
//!
//! Two kinds of model:
//!
//! - **Semantic** ([`Semantic`]): one score per ADE20K class per output
//!   pixel, at a fraction of the input size. Either logits (EfficientViT-Seg;
//!   softmax gives probabilities) or probabilities already (the Mask2Former
//!   export, whose wrapper combines its query masks into per-class maps).
//!   [`group_probs`] turns either into one soft map per [`crate::ade20k`]
//!   group.
//! - **Foreground** ([`Foreground`]): BiRefNet, one logit per input pixel
//!   (sigmoid = foreground), at the input size (1024 x 1024).
//!
//! Every map here is a [`Map`]: row-major f32, values 0..1 for masks.

use std::path::Path;
use std::time::Instant;

use anyhow::{anyhow, Result};
use image::{imageops, RgbImage};

use crate::provider::{open, OpenOptions, Opened, Want};
use crate::{ms_since, Timing};

/// A single-channel f32 image, row-major.
#[derive(Debug, Clone, PartialEq)]
pub struct Map {
    pub w: usize,
    pub h: usize,
    pub v: Vec<f32>,
}

impl Map {
    pub fn new(w: usize, h: usize, fill: f32) -> Self {
        Map { w, h, v: vec![fill; w * h] }
    }
    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.v[y * self.w + x]
    }
    /// Mean value (for coverage: the mean of a 0..1 mask is the fraction of
    /// the frame it selects).
    pub fn mean(&self) -> f32 {
        if self.v.is_empty() {
            0.0
        } else {
            (self.v.iter().map(|&x| x as f64).sum::<f64>() / self.v.len() as f64) as f32
        }
    }
}

/// What a semantic model's output holds per class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scores {
    /// Unnormalised; softmax over classes gives probabilities.
    Logits,
    /// Already probabilities (may sum to less than 1: "no class").
    Probs,
}

/// Per-group soft masks from a `[classes, h, w]` score tensor: at each pixel,
/// the probabilities (softmax of logits, or each class's share of the
/// scores' total) of the group's classes, summed. `group_of[c]` names class `c`'s group.
pub fn group_probs(scores: &[f32], classes: usize, w: usize, h: usize, kind: Scores, group_of: &[Option<usize>], groups: usize) -> Vec<Map> {
    let plane = w * h;
    let mut out: Vec<Map> = (0..groups).map(|_| Map::new(w, h, 0.0)).collect();
    // A tensor shorter than `classes * w * h` (a model that returned another shape) used to index past its end and panic (#176): no class, no group.
    if classes == 0 || scores.len() < classes * plane {
        return out;
    }
    let mut p = vec![0f32; classes];
    for i in 0..plane {
        let mut total: f32;
        match kind {
            Scores::Logits => {
                let mut m = f32::NEG_INFINITY;
                for c in 0..classes {
                    m = m.max(scores[c * plane + i]);
                }
                total = 0.0;
                for c in 0..classes {
                    p[c] = (scores[c * plane + i] - m).exp();
                    total += p[c];
                }
            }
            Scores::Probs => {
                // Mask2Former's per-class scores are sums over queries and
                // can total more or less than 1; each class's share is what
                // its post-processing compares (it takes the argmax).
                total = 0.0;
                for c in 0..classes {
                    p[c] = scores[c * plane + i].max(0.0);
                    total += p[c];
                }
                if total <= 0.0 {
                    total = 1.0;
                }
            }
        }
        for c in 0..classes {
            if let Some(g) = group_of.get(c).copied().flatten() {
                out[g].v[i] += p[c] / total;
            }
        }
    }
    out
}

/// The most likely class at each pixel of a `[classes, h, w]` score tensor.
pub fn argmax(scores: &[f32], classes: usize, w: usize, h: usize) -> Vec<u8> {
    let plane = w * h;
    if classes == 0 || scores.len() < classes * plane {
        return vec![0; plane];
    }
    (0..plane)
        .map(|i| {
            let mut best = 0usize;
            for c in 1..classes {
                if scores[c * plane + i] > scores[best * plane + i] {
                    best = c;
                }
            }
            best.min(255) as u8
        })
        .collect()
}

/// ImageNet mean/std normalised planar RGB, `[1, 3, h, w]` (what
/// EfficientViT-Seg, Mask2Former and BiRefNet all expect).
pub fn imagenet_nchw(img: &RgbImage) -> Vec<f32> {
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const STD: [f32; 3] = [0.229, 0.224, 0.225];
    let plane = (img.width() * img.height()) as usize;
    let mut out = vec![0f32; 3 * plane];
    for (i, px) in img.pixels().enumerate() {
        for c in 0..3 {
            out[c * plane + i] = (px.0[c] as f32 / 255.0 - MEAN[c]) / STD[c];
        }
    }
    out
}

/// EfficientViT-Seg's ADE20K input size: short side `short`, long side
/// scaled to keep the aspect ratio and rounded up to a multiple of 32.
/// Returns (width, height).
pub fn short_side_size(w: u32, h: u32, short: u32) -> (u32, u32) {
    let (w, h, short) = (w.max(1), h.max(1), short.max(1));
    let up32 = |x: f32| ((x / 32.0).ceil() as u32) * 32;
    if h <= w {
        (up32(w as f32 / h as f32 * short as f32), short)
    } else {
        (short, up32(h as f32 / w as f32 * short as f32))
    }
}

fn first_output(outputs: &ort::session::SessionOutputs<'_>) -> Result<(Vec<i64>, Vec<f32>)> {
    let name = outputs.keys().next().ok_or_else(|| anyhow!("model has no outputs"))?.to_string();
    let v = outputs.get(name.as_str()).ok_or_else(|| anyhow!("model has no output `{name}`"))?;
    let (shape, data) = v.try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
    Ok((shape.iter().copied().collect(), data.to_vec()))
}

/// A semantic segmentation model with a fixed input size.
pub struct Semantic {
    pub opened: Opened,
    pub kind: Scores,
    /// Input (width, height) the session was built for.
    pub size: (u32, u32),
    input: String,
}

/// One semantic run: the score tensor `[classes, h, w]` at the model's
/// output resolution, and where the time went.
pub struct SemanticOut {
    pub scores: Vec<f32>,
    pub classes: usize,
    pub w: usize,
    pub h: usize,
    pub timing: Timing,
}

impl Semantic {
    /// Open `model` with its `height` / `width` input dimensions fixed to
    /// `size` (DirectML compiles once for a known shape).
    pub fn open(model: &Path, want: Want, opts: OpenOptions, kind: Scores, size: (u32, u32), dims: &'static [(&'static str, i64)]) -> Result<Self> {
        let opened = open(model, want, OpenOptions { dims, ..opts })?;
        let input = opened.session.inputs()[0].name().to_string();
        Ok(Semantic { opened, kind, size, input })
    }

    /// Run on `img` (any size; it is stretched to the session's input size,
    /// which callers choose to match the image's aspect ratio).
    pub fn run(&mut self, img: &RgbImage) -> Result<SemanticOut> {
        if img.width() == 0 || img.height() == 0 || self.size.0 == 0 || self.size.1 == 0 {
            return Err(anyhow!("a semantic model needs a non-empty photo and a session size above 0 (got {}x{} at {:?})", img.width(), img.height(), self.size));
        }
        let t = Instant::now();
        let (w, h) = self.size;
        let resized = if img.dimensions() == (w, h) { img.clone() } else { imageops::resize(img, w, h, imageops::FilterType::Triangle) };
        let data = imagenet_nchw(&resized);
        let tensor = ort::value::Tensor::from_array(([1usize, 3, h as usize, w as usize], data)).map_err(|e| anyhow!("{e}"))?;
        let pre_ms = ms_since(t);
        let t = Instant::now();
        let outputs = self.opened.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(|e| anyhow!("{e}"))?;
        let (shape, scores) = first_output(&outputs)?;
        drop(outputs);
        let run_ms = ms_since(t);
        if shape.len() != 4 || shape.iter().any(|&d| d <= 0) {
            return Err(anyhow!("expected [1, classes, h, w], got {shape:?}"));
        }
        let (classes, oh, ow) = (shape[1] as usize, shape[2] as usize, shape[3] as usize);
        if scores.len() != classes * oh * ow {
            return Err(anyhow!("output {shape:?} holds {} values, not {}", scores.len(), classes * oh * ow));
        }
        Ok(SemanticOut { scores, classes, h: oh, w: ow, timing: Timing { pre_ms, run_ms, post_ms: 0.0 } })
    }
}

/// BiRefNet: a foreground (salient object) mask at 1024 x 1024.
pub struct Foreground {
    pub opened: Opened,
    pub size: u32,
    input: String,
}

impl Foreground {
    pub fn open(model: &Path, want: Want, opts: OpenOptions, size: u32) -> Result<Self> {
        let opened = open(model, want, opts)?;
        let input = opened.session.inputs()[0].name().to_string();
        Ok(Foreground { opened, size, input })
    }

    /// The foreground probability at the model's input size (the image is
    /// stretched to a square, as BiRefNet's preprocessing does).
    pub fn run(&mut self, img: &RgbImage) -> Result<(Map, Timing)> {
        if self.size == 0 || img.width() == 0 || img.height() == 0 {
            return Err(anyhow!("BiRefNet needs a non-empty photo and a size above 0 (got {}x{} at {})", img.width(), img.height(), self.size));
        }
        let t = Instant::now();
        let n = self.size;
        let resized = imageops::resize(img, n, n, imageops::FilterType::Triangle);
        let data = imagenet_nchw(&resized);
        let tensor = ort::value::Tensor::from_array(([1usize, 3, n as usize, n as usize], data)).map_err(|e| anyhow!("{e}"))?;
        let pre_ms = ms_since(t);
        let t = Instant::now();
        let outputs = self.opened.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(|e| anyhow!("{e}"))?;
        // The onnx-community exports have one output, [1, 1, n, n] logits.
        let (shape, logits) = first_output(&outputs)?;
        drop(outputs);
        let run_ms = ms_since(t);
        let t = Instant::now();
        if shape.len() < 2 || shape[shape.len() - 2] <= 0 || shape[shape.len() - 1] <= 0 {
            return Err(anyhow!("expected [.., h, w] logits, got {shape:?}"));
        }
        let (h, w) = (shape[shape.len() - 2] as usize, shape[shape.len() - 1] as usize);
        if logits.len() < h * w {
            return Err(anyhow!("output {shape:?} holds {} values, fewer than {}", logits.len(), h * w));
        }
        let v = logits.iter().map(|&x| 1.0 / (1.0 + (-x).exp())).collect();
        Ok((Map { w, h, v }, Timing { pre_ms, run_ms, post_ms: ms_since(t) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3 classes on a 2 x 1 image: pixel 0 strongly class 2, pixel 1 evenly
    /// split between classes 0 and 1.
    fn scores() -> Vec<f32> {
        // planar: class 0 [p0, p1], class 1 [p0, p1], class 2 [p0, p1]
        vec![0.0, 5.0, /**/ 0.0, 5.0, /**/ 10.0, -5.0]
    }

    #[test]
    fn argmax_reads_planar_class_scores() {
        assert_eq!(argmax(&scores(), 3, 2, 1), vec![2, 0]);
    }

    #[test]
    fn group_probs_softmaxes_logits_and_sums_each_group() {
        // group 0 = class 2, group 1 = classes 0 and 1.
        let group_of = [Some(1), Some(1), Some(0)];
        let g = group_probs(&scores(), 3, 2, 1, Scores::Logits, &group_of, 2);
        assert!(g[0].v[0] > 0.999, "{:?}", g[0].v);
        assert!(g[1].v[0] < 0.001);
        // pixel 1: classes 0 and 1 share almost everything; together ~1.
        assert!((g[1].v[1] - 1.0).abs() < 1e-3, "{:?}", g[1].v);
        for i in 0..2 {
            assert!((g[0].v[i] + g[1].v[i] - 1.0).abs() < 1e-5, "groups cover all classes, so they sum to 1");
        }
    }

    #[test]
    fn group_probs_shares_out_probabilities_and_skips_ungrouped_classes() {
        // Pixel 0 sums to 0.9, pixel 1 to 1.8 (query sums can exceed 1).
        let probs = vec![0.2, 0.6, /**/ 0.3, 0.0, /**/ 0.4, 1.2];
        let group_of = [Some(0), None, Some(0)];
        let g = group_probs(&probs, 3, 2, 1, Scores::Probs, &group_of, 1);
        assert!((g[0].v[0] - 0.6 / 0.9).abs() < 1e-6, "{:?}", g[0].v);
        assert!((g[0].v[1] - 1.0).abs() < 1e-6, "{:?}", g[0].v);
    }

    #[test]
    fn short_tensors_and_empty_sizes_do_not_panic() {
        // The scores hold 3 classes x 2 pixels, the caller says 3 x 4 pixels: no panic, no class.
        let g = group_probs(&scores(), 3, 4, 1, Scores::Logits, &[Some(0), Some(0), Some(0)], 1);
        assert_eq!(g[0].v, vec![0.0; 4]);
        assert_eq!(argmax(&scores(), 3, 4, 1), vec![0; 4]);
        assert_eq!(argmax(&scores(), 0, 2, 1), vec![0; 2]);
        // 300 classes: the class number stops at 255 and does not wrap to a smaller one.
        let many: Vec<f32> = (0..300).map(|c| if c == 299 { 1.0 } else { 0.0 }).collect();
        assert_eq!(argmax(&many, 300, 1, 1), vec![255]);
        // A zero side gave a zero-size input; now it is a size of at least one 32 multiple.
        let (w, h) = short_side_size(0, 700, 512);
        assert!(w >= 32 && h >= 32, "{w}x{h}");
        assert_eq!(short_side_size(1000, 0, 0).1, 1);
    }

    #[test]
    fn short_side_size_keeps_aspect_and_rounds_up_to_32() {
        // 3:2 landscape at short side 512: 768 x 512.
        assert_eq!(short_side_size(8192, 5464, 512), (768, 512));
        // portrait: 512 wide, 768 tall.
        assert_eq!(short_side_size(5464, 8192, 512), (512, 768));
        // 1000 x 700 -> 731.4 -> 736.
        assert_eq!(short_side_size(1000, 700, 512), (736, 512));
    }

    #[test]
    fn imagenet_normalisation_is_planar() {
        let mut img = RgbImage::new(2, 1);
        img.put_pixel(1, 0, image::Rgb([255, 255, 255]));
        let t = imagenet_nchw(&img);
        assert_eq!(t.len(), 6);
        assert!((t[0] - (-0.485 / 0.229)).abs() < 1e-5);
        assert!((t[1] - ((1.0 - 0.485) / 0.229)).abs() < 1e-5);
        assert!((t[3] - ((1.0 - 0.456) / 0.224)).abs() < 1e-5, "green plane second");
    }
}
