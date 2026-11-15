//! Describe-the-photo words (#790): sunset, waterfall, river, clouds, and any word JW names later, from an image-text
//! model.
//!
//! What is STORED per photo is the picture's embedding (512 signed bytes, `storylight_vision::clip`); the words are DERIVED
//! on read from it against a baked table of word vectors (`storylight_vision::clip_words`), so a threshold moves, and a
//! new word is one more table row, without measuring a photo again. The model is the CLIP ViT-B/32 image model; it is not
//! in a fresh install: until its file is in a models folder nothing here runs, no record changes, and no tag appears.
//! When the file arrives, a record that lacks the embedding gets it from the next pass that wants subjects (the same
//! low-priority chore and the same decoded preview, `analysis::measure_claimed`), with nothing else measured again.
//!
//! The cuts are from the 16-of-20 eye check of board 1973 (243 frames of 16 shoots): waterfall 2.0, river 2.0, sunset 1.5
//! and clouds 1.5 passed; sunray, mountain and trees did not (they wait for a better model); butterfly passed on one shoot
//! and ships after its second check.

use std::path::PathBuf;
use std::sync::Mutex;

use image::RgbImage;
use serde::{Deserialize, Serialize};
use storylight_vision::clip::{self, Clip};
use storylight_vision::clip_words::{NEUTRAL, VECTORS, WORDS};
use storylight_vision::provider::{OpenOptions, Want};

/// What the embedding was made with: another id is a record to embed again.
pub const MODEL: &str = "clip-b32-int8";

/// The words that make tags, in a stable order, with the margin each one is read at. The last four are the scene words of #120, each cut where about
/// 16 of 20 or better are right by eye on 461 frames (E:\research\120): outdoor 1.3 (160 of the top 160 right), backlit 1.8 (21 of 23), studio 2.0
/// (37 of 39), indoor 1.3 (7 of 7, thin: few frames reach it). Macro, silhouette and golden hour had no honest cut; night is the camera-fact tag.
pub const CUTS: [(&str, f32); 8] = [("waterfall", 2.0), ("river", 2.0), ("sunset", 1.5), ("clouds", 1.5), ("outdoor", 1.3), ("indoor", 1.3), ("backlit", 1.8), ("studio", 2.0)];

/// One photo's embedding, as stored in its analysis record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Embedding {
    pub model: String,
    /// `clip::DIM` values: the unit vector times 127.
    pub v: Vec<i8>,
}

impl Embedding {
    /// Whether this was made by the current model and is whole.
    pub fn is_current(&self) -> bool {
        self.model == MODEL && self.v.len() == clip::DIM
    }

    /// The margin of every baked word for this photo (see `clip::margin`).
    pub fn margins(&self) -> Vec<(&'static str, f32)> {
        WORDS.iter().zip(VECTORS.iter()).map(|(w, v)| (*w, clip::margin(&self.v, v, &NEUTRAL))).collect()
    }

    /// One word's margin, `None` for a word the table does not have or an embedding that is not current.
    pub fn margin_of(&self, word: &str) -> Option<f32> {
        if !self.is_current() {
            return None;
        }
        WORDS.iter().position(|w| *w == word).map(|i| clip::margin(&self.v, &VECTORS[i], &NEUTRAL))
    }
}

/// The tags of a photo, in a stable order (the order of [`CUTS`]).
pub fn tags_of(e: &Embedding) -> Vec<String> {
    CUTS.iter().filter(|(w, cut)| e.margin_of(w).is_some_and(|m| m >= *cut)).map(|(w, _)| w.to_string()).collect()
}

/// Whether the image model's file is in a models folder. Under test this is off unless a test turns it on, so a developer's
/// models folder does not change what the analysis tests decode.
pub fn model_present() -> bool {
    #[cfg(test)]
    {
        return tests::PRESENT.load(std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(not(test))]
    {
        !MODELS_HIDDEN.load(std::sync::atomic::Ordering::Relaxed) && crate::subjects::models_dir_for(clip::IMAGE_FILE).is_ok()
    }
}

/// Set by the tests of another crate (the app's) that need the image-text model to be absent whatever this machine's models folder
/// holds: this crate's own `cfg(test)` switch does not exist in a library built for them. Nothing in the program sets it.
static MODELS_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[doc(hidden)]
pub fn hide_models_for_tests(hidden: bool) {
    MODELS_HIDDEN.store(hidden, std::sync::atomic::Ordering::Relaxed);
}

static SESSION: Mutex<Option<(usize, Clip)>> = Mutex::new(None);

/// Whether Storylight's window is the one in front. While it is, the embedding runs on ONE inference thread (it pegged the processor
/// at its default of a thread per core, JW's log 2026-11-15: cpu score 0.0 for four minutes); with the window behind or minimised it may
/// use the whole machine. The app sets it from the window's focus events.
static IN_FOREGROUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_in_foreground(front: bool) {
    IN_FOREGROUND.store(front, std::sync::atomic::Ordering::Relaxed);
}

/// The inference threads the embedding uses now: 1 with the window in front, else 0 (the runtime's default, a thread per core).
pub fn embed_threads() -> usize {
    if IN_FOREGROUND.load(std::sync::atomic::Ordering::Relaxed) { 1 } else { 0 }
}

/// The embedding of a decoded preview: `rgb` is the full-size stored preview of the frame at `canon`. It is brought to the
/// shared analysis size, turned upright by the file's orientation, and run through the model on the CPU (14 ms on the GPU,
/// 22 ms on the CPU: the CPU keeps the chore off the graphics card).
pub fn embed_of_decoded(canon: &str, rgb: &RgbImage) -> Result<Embedding, String> {
    let dir: PathBuf = crate::subjects::models_dir_for(clip::IMAGE_FILE)?;
    let o = storylight_ingest::orientation_of(std::path::Path::new(canon));
    let small = crate::analysis_small(rgb).into_owned();
    let picture = crate::subjects::upright(small, o);
    let mut slot = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let threads = embed_threads();
    if slot.as_ref().map_or(true, |(t, _)| *t != threads) {
        // opened again when the thread count changes (the window went to the back, or came to the front)
        let opts = OpenOptions { intra_threads: threads, ..OpenOptions::default() };
        let c = std::panic::catch_unwind(|| Clip::open(&dir.join(clip::IMAGE_FILE), Want::Cpu, opts))
            .map_err(|_| "opening the image model panicked".to_string())?
            .map_err(|e| format!("opening {}: {e}", clip::IMAGE_FILE))?;
        *slot = Some((threads, c));
    }
    let model = &mut slot.as_mut().expect("just opened").1;
    let v = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| model.embed(&picture)))
        .map_err(|_| "the image model panicked".to_string())?
        .map_err(|e| format!("running the image model: {e}"))?;
    Ok(Embedding { model: MODEL.to_string(), v: clip::quantize(&v) })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// A test's way to say the image model's file is there (it is off otherwise).
    pub(crate) static PRESENT: AtomicBool = AtomicBool::new(false);

    /// A photo whose embedding IS a word's vector.
    fn photo_of(word: &str) -> Embedding {
        let i = WORDS.iter().position(|w| *w == word).unwrap();
        Embedding { model: MODEL.into(), v: clip::quantize(&VECTORS[i]) }
    }

    #[test]
    fn a_photo_that_is_its_word_gets_that_word_and_no_other_tag() {
        for (word, _) in CUTS {
            let tags = tags_of(&photo_of(word));
            assert!(tags.contains(&word.to_string()), "{word}: {tags:?}");
        }
        // The words that do not pass the check make no tag, whatever their margin.
        for word in ["sunray", "mountain", "trees", "butterfly"] {
            assert!(!tags_of(&photo_of(word)).contains(&word.to_string()), "{word} is no tag yet");
        }
    }

    #[test]
    fn a_neutral_photo_gets_no_tag_and_an_old_embedding_gets_none() {
        let neutral = Embedding { model: MODEL.into(), v: clip::quantize(&NEUTRAL) };
        assert!(tags_of(&neutral).is_empty(), "{:?}", neutral.margins());
        let mut old = photo_of("sunset");
        old.model = "an-older-model".into();
        assert!(tags_of(&old).is_empty() && old.margin_of("sunset").is_none(), "another model's numbers say nothing here");
        let mut short = photo_of("sunset");
        short.v.truncate(10);
        assert!(tags_of(&short).is_empty());
    }

    #[test]
    fn the_tags_come_in_the_order_of_the_cuts() {
        // A photo between waterfall and river: its tags follow CUTS, not the margins' size.
        let tags = tags_of(&Embedding { model: MODEL.into(), v: clip::quantize(&clip::unit(VECTORS[0].iter().zip(VECTORS[1].iter()).map(|(a, b)| a + b).collect())) });
        let order: Vec<&str> = CUTS.iter().map(|c| c.0).filter(|w| tags.contains(&w.to_string())).collect();
        assert_eq!(tags, order);
    }
}
