//! CLIP ViT-B/32 (OpenAI, MIT; `Xenova/clip-vit-base-patch32`'s `onnx/vision_model_int8.onnx`) as a describe-the-photo
//! model for JW's own scene words (#790).
//!
//! Only the IMAGE side runs in the app. [`Clip::embed`] turns a photo's preview into a 512-number unit vector, stored per
//! photo as 512 `i8` ([`quantize`], cosine error about 0.01). A word is not run through the text model at runtime: its
//! unit vector is a baked table ([`crate::clip_words`], made once from the text model by
//! `examples/clip_zeroshot_probe.rs --emit-table`), so a word's score for a photo is a read: [`margin`], 100 times how
//! much closer the photo is to the word than to a neutral prompt ("a photo"). Another word, now or later, needs only a new row
//! of the table and no measuring of any photo again.
//!
//! Measured on 243 frames of 16 shoots (board 1973, 16 of 20 right per word): waterfall (margin 2.0), sunset (1.5), butterfly
//! (3.5-4.0), clouds (1.5) and river (2.0) pass; sunray, mountain and trees do not. 14 ms an image on the 2060 with
//! DirectML, 22 ms on the CPU, after the preview decode the measure pass already does.

use std::path::Path;

use anyhow::Result;
use image::{imageops, RgbImage};

use crate::provider::{open, OpenOptions, Opened, Want};
use crate::output_f32;

/// The image model's file name in the models folder.
pub const IMAGE_FILE: &str = "clip_b32_vision_int8.onnx";
/// Numbers in an embedding.
pub const DIM: usize = 512;
/// The model's square input side, px.
pub const SIDE: u32 = 224;

/// The CLIP preprocessing the model was trained with: bicubic to a `SIDE` px short side, a centre crop, the CLIP mean and
/// standard deviation, laid out as one NCHW float image.
pub fn preprocess(rgb: &RgbImage) -> Vec<f32> {
    const MEAN: [f32; 3] = [0.481_454_66, 0.457_827_5, 0.408_210_73];
    const STD: [f32; 3] = [0.268_629_54, 0.261_302_6, 0.275_777_1];
    let side = SIDE as usize;
    let (w, h) = (rgb.width() as f32, rgb.height() as f32);
    let k = SIDE as f32 / w.min(h);
    let (nw, nh) = (((w * k).round() as u32).max(SIDE), ((h * k).round() as u32).max(SIDE));
    let small = imageops::resize(rgb, nw, nh, imageops::FilterType::CatmullRom);
    let (x0, y0) = ((nw - SIDE) / 2, (nh - SIDE) / 2);
    let mut out = vec![0f32; 3 * side * side];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let p = small.get_pixel(x0 + x, y0 + y).0;
            for c in 0..3 {
                out[c * side * side + (y * SIDE + x) as usize] = (p[c] as f32 / 255.0 - MEAN[c]) / STD[c];
            }
        }
    }
    out
}

/// A vector scaled to unit length.
pub fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter_mut().for_each(|x| *x /= n);
    v
}

/// A unit vector as `DIM` signed bytes (each component times 127): what is stored per photo.
pub fn quantize(unit: &[f32]) -> Vec<i8> {
    unit.iter().map(|x| (x * 127.0).round().clamp(-127.0, 127.0) as i8).collect()
}

/// The cosine of a stored image embedding and a unit word vector.
pub fn cosine(image: &[i8], word: &[f32]) -> f32 {
    let dot: f32 = image.iter().zip(word).map(|(a, b)| *a as f32 * b).sum();
    let norm = image.iter().map(|a| (*a as f32).powi(2)).sum::<f32>().sqrt().max(1e-9);
    dot / norm
}

/// A word's score for a photo: 100 times how much closer the photo is to the word than to the neutral prompt. Above 0 the
/// word fits better than "a photo"; the thresholds a tag needs are the measured ones (see the module note).
pub fn margin(image: &[i8], word: &[f32], neutral: &[f32]) -> f32 {
    100.0 * (cosine(image, word) - cosine(image, neutral))
}

/// The image model: one session.
pub struct Clip {
    pub opened: Opened,
    input: String,
}

impl Clip {
    pub fn open(model: &Path, want: Want, opts: OpenOptions) -> Result<Self> {
        let opened = open(model, want, opts)?;
        let input = opened.session.inputs()[0].name().to_string();
        Ok(Clip { opened, input })
    }

    /// The unit embedding of a picture (its preview, upright).
    pub fn embed(&mut self, rgb: &RgbImage) -> Result<Vec<f32>> {
        let data = preprocess(rgb);
        let tensor = ort::value::Tensor::from_array(([1usize, 3, SIDE as usize, SIDE as usize], data)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let outputs = self.opened.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let name = outputs.keys().find(|k| k.contains("embeds")).or_else(|| outputs.keys().next()).map(str::to_string).unwrap_or_default();
        let v = output_f32(&outputs, &name)?;
        drop(outputs);
        anyhow::ensure!(v.len() == DIM, "unexpected CLIP embedding size {}", v.len());
        Ok(unit(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preprocessing_crops_the_centre_and_normalises() {
        // A wide picture, red in the middle third and black at the sides: the centre crop of a 3:1 picture is the middle
        // square, so it is (nearly) all red, and its channels are the CLIP-normalised red.
        let img = RgbImage::from_fn(900, 300, |x, _| if (300..600).contains(&x) { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 0]) });
        let v = preprocess(&img);
        assert_eq!(v.len(), 3 * 224 * 224);
        let at = |c: usize, x: usize, y: usize| v[c * 224 * 224 + y * 224 + x];
        let red = (1.0 - 0.481_454_66) / 0.268_629_54;
        let black = (0.0 - 0.457_827_5) / 0.261_302_6;
        assert!((at(0, 112, 112) - red).abs() < 1e-3, "the middle is red");
        assert!((at(1, 112, 112) - black).abs() < 1e-3, "and not green");
        assert!((at(0, 2, 2) - red).abs() < 0.2 && at(0, 2, 2) > 0.0, "the crop reaches the square's edge, not the picture's");
    }

    #[test]
    fn a_stored_embedding_scores_a_word_as_the_unit_vector_would() {
        // A random-ish unit vector, quantised: its cosine with another unit vector is within 0.01 of the exact one.
        let a = unit((0..DIM).map(|i| ((i * 37 % 101) as f32 - 50.0) / 50.0).collect());
        let b = unit((0..DIM).map(|i| ((i * 53 % 97) as f32 - 48.0) / 48.0).collect());
        let exact: f32 = a.iter().zip(&b).map(|(x, y)| x * y).sum();
        assert!((cosine(&quantize(&a), &b) - exact).abs() < 0.01, "{} vs {exact}", cosine(&quantize(&a), &b));
    }

    /// The baked table is what the text model gave: eight unit words and a unit neutral prompt, no two words alike.
    #[test]
    fn the_baked_word_table_is_unit_vectors_for_every_word() {
        use crate::clip_words::{NEUTRAL, VECTORS, WORDS};
        assert_eq!(WORDS.len(), VECTORS.len());
        for (w, v) in WORDS.iter().zip(VECTORS.iter()) {
            let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            assert!((n - 1.0).abs() < 1e-3, "{w} is {n} long");
        }
        let n = NEUTRAL.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((n - 1.0).abs() < 1e-3, "the neutral prompt is {n} long");
        for i in 0..VECTORS.len() {
            for j in 0..i {
                let c: f32 = VECTORS[i].iter().zip(&VECTORS[j]).map(|(a, b)| a * b).sum();
                assert!(c < 0.99, "{} and {} are the same vector", WORDS[i], WORDS[j]);
            }
        }
    }

    /// With the model file present (the dev models folder), a picture's embedding is a unit vector, the same twice, and a
    /// sunset-coloured picture sits nearer "sunset" than a plain grey one does. Skipped without the file.
    #[test]
    fn the_model_embeds_a_picture_as_a_repeatable_unit_vector() {
        let dirs = [std::env::var("STORYLIGHT_MODELS").ok().map(std::path::PathBuf::from), Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models"))];
        let Some(file) = dirs.into_iter().flatten().map(|d| d.join(IMAGE_FILE)).find(|f| f.exists()) else {
            eprintln!("skipped: {IMAGE_FILE} not found (set STORYLIGHT_MODELS)");
            return;
        };
        let mut clip = Clip::open(&file, Want::Cpu, OpenOptions::default()).unwrap();
        let sunset = RgbImage::from_fn(320, 240, |_, y| if y < 120 { image::Rgb([40, 50, 90]) } else { image::Rgb([240, 130, 40]) });
        let a = clip.embed(&sunset).unwrap();
        let b = clip.embed(&sunset).unwrap();
        assert_eq!(a.len(), DIM);
        assert!((a.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-3);
        assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5), "repeatable");
        let sunset_word = crate::clip_words::WORDS.iter().position(|w| *w == "sunset").unwrap();
        let grey = clip.embed(&RgbImage::from_pixel(320, 240, image::Rgb([128, 128, 128]))).unwrap();
        let m = |e: &[f32]| margin(&quantize(e), &crate::clip_words::VECTORS[sunset_word], &crate::clip_words::NEUTRAL);
        assert!(m(&a) > m(&grey), "{} against {}", m(&a), m(&grey));
    }

    #[test]
    fn the_margin_is_positive_when_the_photo_is_closer_to_the_word_than_to_the_neutral_prompt() {
        let word = unit((0..DIM).map(|i| if i < 256 { 1.0 } else { 0.0 }).collect());
        let neutral = unit((0..DIM).map(|i| if i >= 256 { 1.0 } else { 0.0 }).collect());
        let near_word = quantize(&word);
        let near_neutral = quantize(&neutral);
        assert!(margin(&near_word, &word, &neutral) > 50.0);
        assert!(margin(&near_neutral, &word, &neutral) < -50.0);
        assert!(margin(&quantize(&unit(vec![1.0; DIM])), &word, &neutral).abs() < 2.0, "equally far from both: about 0");
    }
}
