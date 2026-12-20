//! Finding people and faces in photos, through ONNX Runtime.
//!
//! Three off-the-shelf detectors behind one session layer. The trial
//! (docs/design/person-detection-trial.md) compared them on real frames; the
//! app uses RT-DETRv2 and YuNet on the CPU, from the analysis decode
//! (`storylight_library::subjects`). YOLO stays for comparison only.
//!
//! - [`yunet`]: OpenCV's YuNet face detector (box + five landmarks).
//! - [`rtdetr`]: RT-DETRv2 (COCO), the `person` class.
//! - [`yolo`]: Ultralytics YOLO11 (COCO), the `person` class.
//!
//! And for the masking trial (docs/design/masking-trial.md):
//!
//! - [`segment`]: ADE20K semantic segmentation (EfficientViT-Seg,
//!   Mask2Former) and BiRefNet foreground masks; [`ade20k`] names the
//!   classes and the groups (sky, foliage, person, ...) selected by.
//! - [`refine`]: the colour guided filter, which moves a low-resolution
//!   mask's edges onto the full-resolution photo's edges.
//! - [`tile`]: overlapping tiles and seam-free stitching.
//! - [`denoise`]: a fixed-size denoiser run over a whole image in raised-cosine-blended tiles (#933); [`scunet`]: the model
//!   (DirectML) and the wrapper that feeds it gamma-encoded, white-balanced values.
//!
//! Models are not in git. `crates/vision/MODELS.md` lists each one's source
//! URL, size, sha256 and licence, and `crates/vision/fetch-models.ps1`
//! downloads and verifies them into the gitignored `models/` folder at the
//! repo root.
//!
//! All model access goes through [`provider::open`], which picks the
//! execution provider (DirectML, else CPU; the caller asks for the CPU only
//! with [`provider::Want::Cpu`]).

pub mod ade20k;
pub mod clip;
pub mod clip_text;
pub mod clip_words;
pub mod denoise;
pub mod restore;
pub mod facemesh;
pub mod geom;
pub mod http;
pub mod matting;
pub mod models;
pub mod onnx_rewrite;
pub mod provider;
pub mod refine;
pub mod remove;
pub mod removals;
pub mod rtdetr;
pub mod scunet;
pub mod segment;
pub mod tile;
pub mod yolo;
pub mod yunet;

use std::time::Instant;

pub use geom::{BBox, Detection};

/// Where one detection call spent its time, in milliseconds: resizing and
/// packing the input, the model run itself, and decoding the outputs.
#[derive(Debug, Clone, Copy, Default)]
pub struct Timing {
    pub pre_ms: f64,
    pub run_ms: f64,
    pub post_ms: f64,
}

impl Timing {
    pub fn total_ms(&self) -> f64 {
        self.pre_ms + self.run_ms + self.post_ms
    }
}

/// Detections in the input image's pixels, plus the time taken.
#[derive(Debug, Clone)]
pub struct Found {
    pub dets: Vec<Detection>,
    pub timing: Timing,
}

pub(crate) fn ms_since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// The fixed (height, width) of a session's first input if the model fixes
/// them, `None` if either is dynamic.
pub(crate) fn fixed_input_hw(session: &ort::session::Session) -> Option<(u32, u32)> {
    let shape = session.inputs().first()?.dtype().tensor_shape()?;
    if shape.len() == 4 && shape[2] > 0 && shape[3] > 0 {
        Some((shape[2] as u32, shape[3] as u32))
    } else {
        None
    }
}

/// Copy one named f32 output out of a run, with a clear error naming the
/// outputs that do exist.
pub(crate) fn output_f32(outputs: &ort::session::SessionOutputs<'_>, name: &str) -> anyhow::Result<Vec<f32>> {
    let v = outputs.get(name).ok_or_else(|| {
        let names: Vec<&str> = outputs.keys().collect();
        anyhow::anyhow!("model has no output `{name}` (outputs: {names:?})")
    })?;
    let (_, data) = v.try_extract_tensor::<f32>().map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(data.to_vec())
}

/// One sentence per input and output (name and type), for checking a model
/// file is the one the decoder expects.
pub fn describe_io(session: &ort::session::Session) -> String {
    let ins: Vec<String> = session.inputs().iter().map(|o| format!("{}: {}", o.name(), o.dtype())).collect();
    let outs: Vec<String> = session.outputs().iter().map(|o| format!("{}: {}", o.name(), o.dtype())).collect();
    format!("inputs [{}] outputs [{}]", ins.join(", "), outs.join(", "))
}
