//! SCUNet, the denoiser JW picked (#933), on ONNX Runtime and DirectML, and the wrapper that feeds it the right numbers.
//!
//! The model was trained on gamma-encoded pictures and takes exactly 512 x 512. Two things were measured on JW's raws
//! (E:\research\933, input_check3.py and gain_rule.py):
//!
//! - **Linear in fails.** Fed linear values it crushes the darks to black (mean code 0.6 where the input's was 24) and tints the
//!   hair. So the wrapper multiplies the sensor values by the as-shot white balance, encodes them with the sRGB curve, runs the
//!   model, and undoes both. What comes back is in the sensor's own values, where the pipeline's noise reduction already sits, so
//!   white balance, Exposure, tone and the sliders after it are untouched and nothing the user drags can change the result.
//! - **The level comes from the file, never from a slider.** The input is the sensor value normalised by the white level (and
//!   black-subtracted), times the as-shot multipliers: no exposure gain. A gain that moved the median to a fixed level was tried and
//!   denoised no better (noise left in a flat patch, in codes: dark frame 0.42 against 0.44, bright frame 2.58 against 2.61).
//! - **Highlights.** The multipliers (2.73 for one raw's blue) push bright channels over 1.0, and a clip at 1.0 lost 21% of the value
//!   of those pixels on a frame with a light beam in it. The tile is divided by its own largest value when that is over 1.0, and
//!   multiplied back after, so they keep 99.9% of it; the seam across tiles with different scales showed no extra step (0.55
//!   against 0.53 of a level, the measurement's own noise).
//!
//! Only the model file runs (`scunet_dml_fp16.onnx`: fixed 512 x 512, the window-attention `Einsum` nodes rewritten as 3-D matrix
//! multiplies because DirectML runs them 7 times slower than that, and fp16 weights with fp32 in and out). It is made outside the
//! app: its export needs PyTorch. A dynamic-shape export crashes DirectML.

use std::path::Path;

use anyhow::{bail, ensure, Result};

use crate::denoise::{Denoiser, TILE};
use crate::provider::{open, OpenOptions, Opened, Want};

/// The model's file name in the models folder (a placeholder until the file's hosting and pin are decided).
pub const FILE: &str = "scunet_dml_fp16.onnx";

/// A model that takes one gamma-encoded [`TILE`] x [`TILE`] tile and returns the denoised one: `TILE * TILE * 3` interleaved values,
/// 0..1, row by row. The real one is [`Scunet`]; a test uses a stand-in.
pub trait EncodedModel {
    fn run_encoded(&mut self, tile: &[f32]) -> Result<Vec<f32>>;
}

/// The model, open.
pub struct Scunet {
    pub opened: Opened,
    input: String,
}

impl Scunet {
    pub fn open(model: &Path, want: Want, opts: OpenOptions) -> Result<Self> {
        let opened = open(model, want, opts)?;
        let names: Vec<String> = opened.session.inputs().iter().map(|i| i.name().to_string()).collect();
        ensure!(names.len() == 1, "the denoise model has {} inputs, not one image", names.len());
        Ok(Scunet { input: names[0].clone(), opened })
    }
}

impl EncodedModel for Scunet {
    fn run_encoded(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
        let n = TILE * TILE;
        ensure!(tile.len() == 3 * n, "the denoise model takes {TILE} x {TILE} x 3 values, got {}", tile.len());
        let mut chw = vec![0f32; 3 * n];
        for i in 0..n {
            for c in 0..3 {
                chw[c * n + i] = tile[i * 3 + c];
            }
        }
        let t = ort::value::Tensor::from_array(([1usize, 3, TILE, TILE], chw)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let out = self.opened.session.run(ort::inputs![self.input.as_str() => t]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let name = out.keys().next().map(str::to_string).unwrap_or_default();
        let v = crate::output_f32(&out, &name)?;
        drop(out);
        ensure!(v.len() == 3 * n, "the denoise model gave {} numbers, not {}", v.len(), 3 * n);
        let mut hwc = vec![0f32; 3 * n];
        for i in 0..n {
            for c in 0..3 {
                hwc[i * 3 + c] = v[c * n + i];
            }
        }
        Ok(hwc)
    }
}

/// The sRGB encoding curve (linear 0..1 to code 0..1).
pub fn oetf(l: f32) -> f32 {
    if l <= 0.003_130_8 {
        12.92 * l
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// The sRGB decoding curve, the inverse of [`oetf`].
pub fn eotf(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Denoises tiles of the sensor's own values (white-level normalised, black-subtracted, linear, no white balance applied), through a
/// model that wants gamma-encoded pictures. `wb` are the as-shot multipliers (green 1): the file's, never the user's.
pub struct SensorDenoiser<M: EncodedModel> {
    pub model: M,
    pub wb: [f32; 3],
    /// The mean restore (#933, see [`crate::restore`]): the Gaussian's sigma in pixels, `None` for no restore.
    pub restore_sigma: Option<f32>,
    /// The tile's own low-frequency level before the model ([`crate::restore::reference_levels`]), `TILE * TILE * 3` sensor values, set by
    /// the caller before each tile and used once. With a sigma set and none given the tile fails: a restore that silently didn't happen is worse.
    pub reference: Option<Vec<f32>>,
}

impl<M: EncodedModel> SensorDenoiser<M> {
    pub fn new(model: M, wb: [f32; 3]) -> Result<Self> {
        if wb.iter().any(|m| !m.is_finite() || *m <= 0.0) {
            bail!("white-balance multipliers must be positive numbers, got {wb:?}");
        }
        Ok(SensorDenoiser { model, wb, restore_sigma: None, reference: None })
    }

    /// The tile as the model wants it, and the scale that brought it into 0..1 (1 when nothing was over 1).
    fn encode(&self, tile: &[f32]) -> (Vec<f32>, f32) {
        let mut x: Vec<f32> = tile.iter().enumerate().map(|(i, v)| v.max(0.0) * self.wb[i % 3]).collect();
        let scale = x.iter().copied().fold(1.0f32, f32::max);
        for v in &mut x {
            *v = oetf((*v / scale).min(1.0));
        }
        (x, scale)
    }

    /// The model's answer back in sensor values.
    fn decode(&self, answer: &[f32], scale: f32) -> Vec<f32> {
        answer.iter().enumerate().map(|(i, c)| eotf(c.clamp(0.0, 1.0)) * scale / self.wb[i % 3]).collect()
    }
}

impl<M: EncodedModel> Denoiser for SensorDenoiser<M> {
    fn denoise_tile(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
        ensure!(tile.len() == TILE * TILE * 3, "a tile is {TILE} x {TILE} x 3 values, got {}", tile.len());
        let (enc, scale) = self.encode(tile);
        let answer = self.model.run_encoded(&enc)?;
        ensure!(answer.len() == tile.len(), "the model returned {} values for a tile of {}", answer.len(), tile.len());
        let out = self.decode(&answer, scale);
        match (self.restore_sigma, self.reference.take()) {
            (Some(sigma), Some(reference)) => {
                ensure!(reference.len() == out.len(), "the reference is {} values for a tile of {}", reference.len(), out.len());
                Ok(crate::restore::restore_masked(&out, tile, &reference, sigma, self.wb))
            }
            (Some(_), None) => bail!("a restore is asked for and the tile has no reference level"),
            _ => Ok(out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns what it was given, and remembers the range of what it was given.
    #[derive(Default)]
    struct Spy {
        min: f32,
        max: f32,
        first: f32,
    }
    impl EncodedModel for Spy {
        fn run_encoded(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
            self.min = tile.iter().copied().fold(f32::MAX, f32::min);
            self.max = tile.iter().copied().fold(f32::MIN, f32::max);
            self.first = tile[0];
            Ok(tile.to_vec())
        }
    }

    /// A model that cannot return more than 1.0, as the real one cannot.
    struct Clamping;
    impl EncodedModel for Clamping {
        fn run_encoded(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
            Ok(tile.iter().map(|v| v.min(1.0)).collect())
        }
    }

    const WB: [f32; 3] = [1.31, 1.0, 2.73];

    fn tile_of(f: impl Fn(usize) -> f32) -> Vec<f32> {
        (0..TILE * TILE * 3).map(f).collect()
    }

    #[test]
    fn the_curves_are_inverses_and_increase() {
        let mut prev = -1.0f32;
        for i in 0..=1000 {
            let l = i as f32 / 1000.0;
            let c = oetf(l);
            assert!(c > prev, "monotone at {l}");
            prev = c;
            assert!((eotf(c) - l).abs() < 1e-5, "{l}: {}", eotf(c));
        }
        assert!((oetf(0.18) - 0.4614).abs() < 1e-3, "middle grey is code 0.461: {}", oetf(0.18));
        assert_eq!(oetf(0.0), 0.0);
        assert_eq!(oetf(1.0).round(), 1.0);
    }

    /// A model that changes nothing leaves the tile as it was, in the sensor's own values: shadows, mid-tones and highlights over 1.0
    /// after the multipliers alike, to a float's accuracy.
    #[test]
    fn a_model_that_changes_nothing_changes_nothing() {
        let tile = tile_of(|i| ((i * 7919) % 1000) as f32 / 1000.0 * 0.9 + 0.0005 * (i % 3) as f32);
        let mut d = SensorDenoiser::new(Spy::default(), WB).unwrap();
        let out = d.denoise_tile(&tile).unwrap();
        let worst = tile.iter().zip(&out).map(|(a, b)| ((a - b) / a.max(1e-3)).abs()).fold(0.0f32, f32::max);
        assert!(worst < 2e-3, "worst relative difference {worst}");
        assert!(d.model.max > 0.99, "a tile with values over 1.0 after the multipliers reaches 1.0 at the model: {}", d.model.max);
    }

    /// #933: never linear in. Middle grey (0.18 after the multipliers) reaches the model as its sRGB code, 0.46, not as 0.18.
    #[test]
    fn the_model_is_fed_gamma_encoded_values() {
        let tile = tile_of(|i| 0.18 / WB[i % 3]);
        let mut d = SensorDenoiser::new(Spy::default(), WB).unwrap();
        d.denoise_tile(&tile).unwrap();
        assert!((d.model.first - oetf(0.18)).abs() < 1e-5, "{}", d.model.first);
        assert!((d.model.min - d.model.max).abs() < 1e-5, "a flat tile stays flat after the multipliers");
    }

    /// The model always sees 0..1 whatever the tile holds, and a highlight a model that cannot return above 1.0 would have clipped
    /// comes back whole (a clip at 1.0 lost 21% of such pixels on the light-beam frame).
    #[test]
    fn highlights_over_one_after_the_multipliers_survive_a_model_that_clamps() {
        let mut tile = tile_of(|_| 0.1);
        for i in 0..30 {
            tile[i] = 0.95; // after the blue multiplier this is far over 1
        }
        let mut d = SensorDenoiser::new(Clamping, WB).unwrap();
        let out = d.denoise_tile(&tile).unwrap();
        for i in 0..30 {
            assert!((out[i] - 0.95).abs() / 0.95 < 2e-3, "value {i}: {}", out[i]);
        }
        let mut spy = SensorDenoiser::new(Spy::default(), WB).unwrap();
        spy.denoise_tile(&tile).unwrap();
        assert!(spy.model.min >= 0.0 && spy.model.max <= 1.0 + 1e-6, "{}..{}", spy.model.min, spy.model.max);
    }

    /// A tile with nothing over 1.0 is not scaled (no change to the model's input from this step).
    #[test]
    fn a_tile_without_highlights_is_not_scaled() {
        let d = SensorDenoiser::new(Spy::default(), WB).unwrap();
        let (_, scale) = d.encode(&tile_of(|_| 0.2));
        assert_eq!(scale, 1.0);
        let (_, scale) = d.encode(&tile_of(|_| 0.5));
        assert!((scale - 0.5 * 2.73).abs() < 1e-5, "{scale}");
    }

    /// The mean restore (#933): with a sigma and a reference the answer's low-frequency level is the reference's, the detail stays the
    /// model's; with a sigma and no reference the tile fails; with no sigma nothing changes.
    #[test]
    fn the_restore_brings_the_references_level_back_and_a_missing_reference_is_an_error() {
        let tile = vec![0.02f32; TILE * TILE * 3];
        let mut d = SensorDenoiser::new(Spy::default(), [1.0, 1.0, 1.0]).unwrap();
        let plain = d.denoise_tile(&tile).unwrap();
        assert!((plain[100] - 0.02).abs() < 1e-3, "the spy returns what it was given: {}", plain[100]);
        d.restore_sigma = Some(16.0);
        assert!(d.denoise_tile(&tile).is_err(), "a restore without a reference is not skipped quietly");
        d.reference = Some(vec![0.03; TILE * TILE * 3]);
        let restored = d.denoise_tile(&tile).unwrap();
        assert!(restored.iter().all(|v| (v - 0.03).abs() < 1e-3), "the level is the reference's");
        assert!(d.reference.is_none(), "a reference is used once");
        d.restore_sigma = None;
        assert_eq!(d.denoise_tile(&tile).unwrap(), plain, "without a sigma nothing changes");
    }

    #[test]
    fn bad_multipliers_and_sizes_are_errors() {
        assert!(SensorDenoiser::new(Spy::default(), [1.0, 0.0, 1.0]).is_err());
        assert!(SensorDenoiser::new(Spy::default(), [1.0, f32::NAN, 1.0]).is_err());
        let mut d = SensorDenoiser::new(Spy::default(), WB).unwrap();
        assert!(d.denoise_tile(&[0.0; 12]).is_err());
    }

    /// DirectML (fp16, fixed 512, the Einsum nodes rewritten) against PyTorch fp32 on the same encoded tile: the research measured a mean
    /// of 0.03 to 0.06 codes and a worst of 1.0 on real tiles. Needs the model (`STORYLIGHT_SCUNET_MODEL`), the tile and PyTorch's answer
    /// (`STORYLIGHT_SCUNET_TILE`, `STORYLIGHT_SCUNET_REF`: raw little-endian f32, 512 x 512 x 3 interleaved, made by
    /// E:\research\933\ref_tile.py) and a free GPU, so it is ignored: run it with `--ignored` (`STORYLIGHT_REQUIRE_GPU=1` makes a CPU
    /// fallback a failure).
    #[test]
    #[ignore = "GPU: needs STORYLIGHT_SCUNET_MODEL, _TILE and _REF"]
    fn directml_gives_what_pytorch_gives() {
        use crate::provider::Active;
        let read = |name: &str| -> Vec<f32> {
            let bytes = std::fs::read(std::env::var(name).unwrap_or_else(|_| panic!("{name}"))).unwrap();
            bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
        };
        let (tile, reference) = (read("STORYLIGHT_SCUNET_TILE"), read("STORYLIGHT_SCUNET_REF"));
        let mut m = Scunet::open(Path::new(&std::env::var("STORYLIGHT_SCUNET_MODEL").expect("STORYLIGHT_SCUNET_MODEL")), Want::Gpu, OpenOptions::default()).unwrap();
        eprintln!("session: {:?} {:?}", m.opened.active, m.opened.note);
        if std::env::var("STORYLIGHT_REQUIRE_GPU").is_ok() {
            assert_eq!(m.opened.active, Active::DirectMl, "{:?}", m.opened.note);
        }
        let t = std::time::Instant::now();
        m.run_encoded(&tile).unwrap(); // the first run compiles
        let first = t.elapsed();
        let t = std::time::Instant::now();
        let got = m.run_encoded(&tile).unwrap();
        eprintln!("first tile {first:?}, second {:?}", t.elapsed());
        let diffs: Vec<f32> = got.iter().zip(&reference).map(|(a, b)| (a.clamp(0.0, 1.0) - b).abs() * 255.0).collect();
        let (mean, worst) = (diffs.iter().sum::<f32>() / diffs.len() as f32, diffs.iter().copied().fold(0.0f32, f32::max));
        eprintln!("directml fp16 against pytorch fp32: mean {mean:.3} codes, worst {worst:.2}");
        assert!(mean < 0.15 && worst <= 2.0, "mean {mean}, worst {worst}");
    }
}
