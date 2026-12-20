//! CLIP ViT-B/32's TEXT side (#790 step 2): the BPE tokenizer, read from the model's own `tokenizer.json`, and the text tower
//! (`Xenova/clip-vit-base-patch32` `onnx/text_model_int8.onnx`, 64 MB, MIT) through ONNX Runtime on the CPU (2.5 ms a phrase).
//!
//! It turns any phrase into a unit vector in the same space as the stored image embeddings ([`crate::clip`]), so a photo's score for a
//! phrase is a dot product: free-text search ("butterfly on a flower") and any word the person adds to the tag list, with no new image pass.
//! It runs only where the two files are in a models folder; the app asks [`crate::clip::IMAGE_FILE`]'s folder for them and hides all of it when
//! they are not there.
//!
//! The tokenizer is a port of what `tokenizer.json` says (normalizer: lower case; split: the CLIP pattern; byte-level BPE with a `</w>` end of word;
//! `<|startoftext|>` and `<|endoftext|>` around), tested for equal ids against the Python `tokenizers` crate's on 53 phrases
//! (`tests/data/clip_tokenizer_parity.json`). Not ported: the NFC step (a decomposed accent tokenizes as its pieces), and `\p{L}` is
//! `char::is_alphabetic` (they differ only on a few combining marks).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};

use crate::clip::{unit, DIM};
use crate::output_f32;
use crate::provider::{open, OpenOptions, Opened, Want};

/// The text model's file name in the models folder.
pub const TEXT_FILE: &str = "clip_b32_text_int8.onnx";
/// The tokenizer's file name in the models folder (the model repo's `tokenizer.json`).
pub const TOKENIZER_FILE: &str = "clip_b32_tokenizer.json";
/// `<|startoftext|>`.
pub const SOT: i64 = 49406;
/// `<|endoftext|>`, also the id of an unknown symbol.
pub const EOT: i64 = 49407;
/// The model's context: at most this many ids, the last one `EOT`.
pub const CTX: usize = 77;

const SPECIALS: [(&str, i64); 2] = [("<|startoftext|>", SOT), ("<|endoftext|>", EOT)];
const CONTRACTIONS: [&str; 7] = ["s", "t", "re", "ve", "m", "ll", "d"];

/// The CLIP byte-level BPE tokenizer.
pub struct ClipTokenizer {
    vocab: HashMap<String, i64>,
    ranks: HashMap<(String, String), usize>,
    /// GPT-2's byte to printable-character table.
    bytes: Vec<char>,
}

impl ClipTokenizer {
    /// From the text of a `tokenizer.json` (`model.vocab`, an object of token to id; `model.merges`, a list of `"a b"` strings or `["a","b"]` pairs).
    pub fn from_json(text: &str) -> Result<ClipTokenizer> {
        let v: serde_json::Value = serde_json::from_str(text).context("tokenizer.json is not JSON")?;
        let model = v.get("model").context("tokenizer.json has no model")?;
        let vocab: HashMap<String, i64> = model
            .get("vocab")
            .and_then(|x| x.as_object())
            .context("tokenizer.json has no vocab")?
            .iter()
            .filter_map(|(k, id)| Some((k.clone(), id.as_i64()?)))
            .collect();
        let merges = model.get("merges").and_then(|x| x.as_array()).context("tokenizer.json has no merges")?;
        let mut ranks = HashMap::with_capacity(merges.len());
        for (rank, m) in merges.iter().enumerate() {
            let pair = match m {
                serde_json::Value::String(s) => s.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())),
                serde_json::Value::Array(a) if a.len() == 2 => Some((a[0].as_str().unwrap_or_default().to_string(), a[1].as_str().unwrap_or_default().to_string())),
                _ => None,
            };
            if let Some(p) = pair {
                ranks.insert(p, rank);
            }
        }
        anyhow::ensure!(vocab.contains_key("<|endoftext|>") && !ranks.is_empty(), "tokenizer.json is not a CLIP BPE tokenizer");
        Ok(ClipTokenizer { vocab, ranks, bytes: byte_chars() })
    }

    pub fn open(path: &Path) -> Result<ClipTokenizer> {
        Self::from_json(&std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?)
    }

    /// The ids of `text` as `tokenizer.json` gives them: `SOT`, the tokens, `EOT`. Not cut to [`CTX`] (see [`ClipTokenizer::encode_for_model`]).
    pub fn encode(&self, text: &str) -> Vec<i64> {
        let mut ids = vec![SOT];
        for piece in pieces(&text.to_lowercase()) {
            if let Some((_, id)) = SPECIALS.iter().find(|(lit, _)| *lit == piece) {
                ids.push(*id);
            } else {
                ids.extend(self.bpe(&piece));
            }
        }
        ids.push(EOT);
        ids
    }

    /// [`ClipTokenizer::encode`] cut to the model's context: the first `CTX - 1` ids and `EOT`.
    pub fn encode_for_model(&self, text: &str) -> Vec<i64> {
        let mut ids = self.encode(text);
        if ids.len() > CTX {
            ids.truncate(CTX - 1);
            ids.push(EOT);
        }
        ids
    }

    /// The BPE ids of one piece: its bytes as printable characters, the last symbol carrying `</w>`, the best-ranked pair merged again and again.
    fn bpe(&self, piece: &str) -> Vec<i64> {
        let mut syms: Vec<String> = piece.bytes().map(|b| self.bytes[b as usize].to_string()).collect();
        let Some(last) = syms.last_mut() else { return Vec::new() };
        last.push_str("</w>");
        loop {
            let best = (0..syms.len().saturating_sub(1))
                .filter_map(|i| self.ranks.get(&(syms[i].clone(), syms[i + 1].clone())).map(|r| (*r, i)))
                .min();
            let Some((_, i)) = best else { break };
            let (a, b) = (syms[i].clone(), syms[i + 1].clone());
            let mut merged = Vec::with_capacity(syms.len());
            let mut k = 0;
            while k < syms.len() {
                if k + 1 < syms.len() && syms[k] == a && syms[k + 1] == b {
                    merged.push(format!("{a}{b}"));
                    k += 2;
                } else {
                    merged.push(std::mem::take(&mut syms[k]));
                    k += 1;
                }
            }
            syms = merged;
        }
        syms.iter().map(|s| self.vocab.get(s).copied().unwrap_or(EOT)).collect()
    }
}

/// GPT-2's table: each byte to a printable character (the printable ones to themselves, the rest to 256 and up in order).
fn byte_chars() -> Vec<char> {
    let keep = |b: u32| (33..=126).contains(&b) || (161..=172).contains(&b) || (174..=255).contains(&b);
    let mut next = 256u32;
    (0..256u32)
        .map(|b| {
            if keep(b) {
                char::from_u32(b).unwrap()
            } else {
                next += 1;
                char::from_u32(next - 1).unwrap()
            }
        })
        .collect()
}

/// CLIP's split of (lower-cased) text into pieces, as its regex does, leftmost and in this order of alternatives:
/// `<|startoftext|>|<|endoftext|>|'s|'t|'re|'ve|'m|'ll|'d|\p{L}+|\p{N}|[^\s\p{L}\p{N}]+`; whitespace is dropped.
fn pieces(text: &str) -> Vec<String> {
    let c: Vec<char> = text.chars().collect();
    let at = |i: usize, lit: &str| lit.chars().enumerate().all(|(k, ch)| c.get(i + k) == Some(&ch));
    let letter = |ch: char| ch.is_alphabetic() && !ch.is_numeric();
    let mut out = Vec::new();
    let mut i = 0;
    'scan: while i < c.len() {
        for (lit, _) in SPECIALS {
            if at(i, lit) {
                out.push(lit.to_string());
                i += lit.chars().count();
                continue 'scan;
            }
        }
        if c[i] == '\'' {
            for suf in CONTRACTIONS {
                if at(i + 1, suf) {
                    out.push(format!("'{suf}"));
                    i += 1 + suf.len();
                    continue 'scan;
                }
            }
        }
        if letter(c[i]) {
            let j = (i..c.len()).find(|&j| !letter(c[j])).unwrap_or(c.len());
            out.push(c[i..j].iter().collect());
            i = j;
        } else if c[i].is_numeric() {
            out.push(c[i].to_string());
            i += 1;
        } else if !c[i].is_whitespace() {
            let j = (i..c.len()).find(|&j| c[j].is_whitespace() || letter(c[j]) || c[j].is_numeric()).unwrap_or(c.len());
            out.push(c[i..j].iter().collect());
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

/// The text tower: a session on the CPU and the tokenizer.
pub struct ClipText {
    opened: Opened,
    tok: ClipTokenizer,
    ids: String,
    mask: Option<String>,
}

impl ClipText {
    pub fn open(model: &Path, tokenizer_json: &Path) -> Result<ClipText> {
        let tok = ClipTokenizer::open(tokenizer_json)?;
        let opened = open(model, Want::Cpu, OpenOptions::default())?;
        let names: Vec<String> = opened.session.inputs().iter().map(|i| i.name().to_string()).collect();
        let ids = names.iter().find(|n| n.contains("input_ids")).or_else(|| names.first()).cloned().context("the text model has no input")?;
        let mask = names.iter().find(|n| n.contains("attention")).cloned();
        Ok(ClipText { opened, tok, ids, mask })
    }

    pub fn tokenizer(&self) -> &ClipTokenizer {
        &self.tok
    }

    /// The unit embedding of one phrase (any text; cut to the model's 77 ids).
    pub fn embed(&mut self, text: &str) -> Result<Vec<f32>> {
        // Padded with 0 to the full context, as the baked word table was made (the int8 model quantizes its activations over the whole input, so
        // a shorter input gives numbers a little different from the ones the tag cuts were measured with); the pooling reads the first `EOT`.
        let mut ids = self.tok.encode_for_model(text);
        let n = ids.len();
        ids.resize(CTX, 0);
        let ids_t = ort::value::Tensor::from_array(([1usize, CTX], ids)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let outputs = match &self.mask {
            Some(m) => {
                let mut mask = vec![0i64; CTX];
                mask[..n].iter_mut().for_each(|x| *x = 1);
                let mask_t = ort::value::Tensor::from_array(([1usize, CTX], mask)).map_err(|e| anyhow::anyhow!("{e}"))?;
                self.opened.session.run(ort::inputs![self.ids.as_str() => ids_t, m.as_str() => mask_t])
            }
            None => self.opened.session.run(ort::inputs![self.ids.as_str() => ids_t]),
        }
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        let name = outputs.keys().find(|k| k.contains("embeds")).or_else(|| outputs.keys().next()).map(str::to_string).unwrap_or_default();
        let v = output_f32(&outputs, &name)?;
        drop(outputs);
        anyhow::ensure!(v.len() == DIM, "unexpected CLIP text embedding size {}", v.len());
        Ok(unit(v))
    }

    /// One vector for several phrasings of a thing: the mean of their unit embeddings, then unit again.
    pub fn embed_all(&mut self, phrases: &[String]) -> Result<Vec<f32>> {
        anyhow::ensure!(!phrases.is_empty(), "no phrase to embed");
        let mut sum = vec![0f32; DIM];
        for p in phrases {
            for (s, x) in sum.iter_mut().zip(self.embed(p)?) {
                *s += x;
            }
        }
        Ok(unit(sum))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny tokenizer: bytes as themselves, `h e` and `he l` and `hel l` and `hell o</w>` merges, so "hello" is one token.
    fn tiny() -> ClipTokenizer {
        let mut vocab: HashMap<String, i64> = HashMap::new();
        for (i, t) in ["h", "e", "l", "o</w>", "he", "hel", "hell", "hello</w>", "a</w>", "<|startoftext|>", "<|endoftext|>"].iter().enumerate() {
            vocab.insert(t.to_string(), if *t == "<|startoftext|>" { SOT } else if *t == "<|endoftext|>" { EOT } else { i as i64 });
        }
        let merges = ["h e", "he l", "hel l", "hell o</w>"];
        let json = serde_json::json!({ "model": { "vocab": vocab, "merges": merges } }).to_string();
        ClipTokenizer::from_json(&json).unwrap()
    }

    #[test]
    fn the_split_follows_the_clip_pattern() {
        assert_eq!(pieces("it's the sun's rays"), ["it", "'s", "the", "sun", "'s", "rays"]);
        assert_eq!(pieces("don't we'll i'm"), ["don", "'t", "we", "'ll", "i", "'m"]);
        assert_eq!(pieces("2026 sunset!!"), ["2", "0", "2", "6", "sunset", "!!"], "digits one at a time, a punctuation run together");
        assert_eq!(pieces("rock 'n' roll"), ["rock", "'", "n", "'", "roll"]);
        assert_eq!(pieces("  a \t b\n"), ["a", "b"], "whitespace is dropped");
        assert_eq!(pieces("x<|endoftext|>y"), ["x", "<|endoftext|>", "y"]);
    }

    #[test]
    fn bpe_merges_the_best_pair_until_none_is_left() {
        let t = tiny();
        assert_eq!(t.encode("hello"), [SOT, 7, EOT], "h e l l o merge into one token");
        assert_eq!(t.encode("Hello  HELLO"), [SOT, 7, 7, EOT], "lower case, whitespace dropped");
        assert_eq!(t.encode(""), [SOT, EOT]);
        assert_eq!(t.encode("a"), [SOT, 8, EOT]);
        assert_eq!(t.encode("z"), [SOT, EOT, EOT], "an unknown symbol is the unknown token");
    }

    #[test]
    fn a_long_phrase_is_cut_to_the_models_context_with_its_eot() {
        let t = tiny();
        let long = "hello ".repeat(100);
        let ids = t.encode_for_model(&long);
        assert_eq!(ids.len(), CTX);
        assert_eq!((ids[0], ids[CTX - 1]), (SOT, EOT));
        assert!(t.encode(&long).len() > CTX, "encode itself does not cut, as tokenizer.json does not");
    }

    #[test]
    fn the_byte_table_is_gpt2s() {
        let b = byte_chars();
        assert_eq!((b[b'a' as usize], b[b'!' as usize], b[0], b[32], b[255]), ('a', '!', '\u{100}', '\u{120}', 'ÿ'));
        assert_eq!(b.iter().collect::<std::collections::HashSet<_>>().len(), 256, "one character for each byte");
    }

    /// The real tokenizer.json (a model file, not in git): ids equal the Python `tokenizers` crate's on every phrase of the fixture. Ignored when the
    /// file is not there (a dev machine with the model runs it: `STORYLIGHT_CLIP_TOKENIZER=<path> cargo test -p storylight-vision clip_text -- --ignored`).
    #[test]
    #[ignore = "needs the CLIP tokenizer.json (STORYLIGHT_CLIP_TOKENIZER)"]
    fn the_tokenizer_gives_the_ids_of_the_python_tokenizers_crate() {
        let Ok(path) = std::env::var("STORYLIGHT_CLIP_TOKENIZER") else {
            eprintln!("set STORYLIGHT_CLIP_TOKENIZER to the CLIP tokenizer.json; nothing to run");
            return;
        };
        if !Path::new(&path).is_file() {
            eprintln!("no tokenizer.json at {path}; nothing to run");
            return;
        }
        let tok = ClipTokenizer::open(Path::new(&path)).unwrap();
        let fixture: serde_json::Value = serde_json::from_str(include_str!("../tests/data/clip_tokenizer_parity.json")).unwrap();
        let cases = fixture["cases"].as_array().unwrap();
        assert!(cases.len() >= 50);
        let mut bad = Vec::new();
        for c in cases {
            let text = c["text"].as_str().unwrap();
            let want: Vec<i64> = c["ids"].as_array().unwrap().iter().map(|x| x.as_i64().unwrap()).collect();
            let got = tok.encode(text);
            if got != want {
                bad.push(format!("{text:?}: got {got:?} want {want:?}"));
            }
        }
        assert!(bad.is_empty(), "{} of {} phrases differ:\n{}", bad.len(), cases.len(), bad.join("\n"));
    }

    /// The text tower is the one the baked word table came from: a word's three templates, embedded here and averaged, equal the baked vector to
    /// 1e-3 per number (it was made by the probe example through this same runtime), and the fixed phrases agree with the Python onnxruntime's
    /// embeddings (cosine above 0.999: the int8 text model's kernels differ a little between two ONNX Runtime builds, 0.9996 measured, so Python is
    /// a sanity check on the tokenizer and the model's inputs, not an equality). Dev machine with the model.
    #[test]
    #[ignore = "needs clip_b32_text_int8.onnx and tokenizer.json (STORYLIGHT_CLIP_DIR)"]
    fn the_text_encoder_matches_the_baked_table_and_python() {
        let Ok(dir) = std::env::var("STORYLIGHT_CLIP_DIR") else {
            eprintln!("set STORYLIGHT_CLIP_DIR to the CLIP model folder; nothing to run");
            return;
        };
        let (model, tok) = (Path::new(&dir).join("onnx").join("text_model_int8.onnx"), Path::new(&dir).join("tokenizer.json"));
        if !model.is_file() || !tok.is_file() {
            eprintln!("no model at {dir}; nothing to run");
            return;
        }
        let mut text = ClipText::open(&model, &tok).unwrap();
        // the baked table: "waterfall" and "mountain" from their three templates
        for word in ["waterfall", "mountain"] {
            let i = crate::clip_words::WORDS.iter().position(|w| *w == word).unwrap();
            let v = text.embed_all(&[format!("a photo of {word}"), format!("a photograph of {word}"), word.to_string()]).unwrap();
            let worst = v.iter().zip(crate::clip_words::VECTORS[i].iter()).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            assert!(worst < 1e-3, "{word}: the baked vector differs by {worst}");
        }
        let fixture: serde_json::Value = serde_json::from_str(include_str!("../tests/data/clip_text_fixed.json")).unwrap();
        for c in fixture["cases"].as_array().unwrap() {
            let phrase = c["text"].as_str().unwrap();
            let want: Vec<f32> = c["unit_embedding"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect();
            let got = text.embed(phrase).unwrap();
            assert_eq!(got.len(), want.len());
            let cos: f32 = got.iter().zip(&want).map(|(a, b)| a * b).sum();
            assert!(cos > 0.999, "{phrase:?}: cosine with Python's embedding {cos}");
        }
    }
}
