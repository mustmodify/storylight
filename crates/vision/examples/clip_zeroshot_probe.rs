//! #790: how far does the CLIP ViT-B/32 already in `models/` get on JW's scene words, zero-shot? A measurement tool, no
//! product code; the photos are only read (their embedded previews), nothing is stored beside them.
//!
//! ```text
//! cargo run -p storylight-vision --example clip_zeroshot_probe -- <frames.txt> <out-dir> [--models DIR] [--providers gpu,cpu]
//! ```
//!
//! `frames.txt` has one image path per line. For each frame: the upright embedded preview, bicubic to a 224 px short side,
//! centre-cropped (what the model was trained on), CLIP-normalised, through the vision model; each word's score is
//! `100 * (cos(image, word) - cos(image, neutral))`, the margin of "a photo of <word>" over a neutral prompt set ("a photo",
//! "a picture"), so a frame none of the words fits scores low on all of them (a sigmoid-style margin, not a softmax winner).
//! Writes `scores.csv` (path, then one margin per word), `thumbs/NNN.jpg` (256 px) for contact sheets, and prints the
//! vision model's ms per image on each provider.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use image::{imageops, RgbImage};
use storylight_vision::clip::{preprocess, unit};
use storylight_vision::provider::{self, OpenOptions, Want};

const WORDS: [&str; 8] = ["waterfall", "river", "sunset", "sunray", "mountain", "clouds", "butterfly", "trees"];
const TEMPLATES: [&str; 3] = ["a photo of {}", "a photograph of {}", "{}"];
const NEUTRAL: [&str; 4] = ["a photo", "a picture", "a photograph", "an image"];
const SOT: i64 = 49406;
const EOT: i64 = 49407;
const CTX: usize = 77;

// ------------------------------------------------------------------ the CLIP BPE tokenizer (lower case, plain words)

/// The vocabulary: the JSON object `{"token": id, ...}`, parsed by hand (a flat string-to-int object).
fn load_vocab(path: &Path) -> Result<std::collections::HashMap<String, i64>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let chars: Vec<char> = text.chars().collect();
    let mut map = std::collections::HashMap::new();
    let mut i = 0;
    let mut key = String::new();
    while i < chars.len() {
        if chars[i] == '"' {
            let mut s = String::new();
            i += 1;
            while chars[i] != '"' {
                if chars[i] == '\\' {
                    i += 1;
                    match chars[i] {
                        'u' => {
                            let code: String = chars[i + 1..i + 5].iter().collect();
                            s.push(char::from_u32(u32::from_str_radix(&code, 16)?).unwrap_or('?'));
                            i += 4;
                        }
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        c => s.push(c),
                    }
                } else {
                    s.push(chars[i]);
                }
                i += 1;
            }
            i += 1;
            // a key is followed by ':'
            let mut j = i;
            while chars[j] == ' ' {
                j += 1;
            }
            if chars[j] == ':' {
                key = s;
            }
        } else if chars[i].is_ascii_digit() {
            let mut n = 0i64;
            while i < chars.len() && chars[i].is_ascii_digit() {
                n = n * 10 + chars[i] as i64 - '0' as i64;
                i += 1;
            }
            map.insert(std::mem::take(&mut key), n);
            continue;
        }
        i += 1;
    }
    Ok(map)
}

struct Tokenizer {
    vocab: std::collections::HashMap<String, i64>,
    ranks: std::collections::HashMap<(String, String), usize>,
}

impl Tokenizer {
    fn open(dir: &Path) -> Result<Tokenizer> {
        let vocab = load_vocab(&dir.join("clip_b32_vocab.json"))?;
        let merges = std::fs::read_to_string(dir.join("clip_b32_merges.txt"))?;
        let ranks = merges
            .lines()
            .skip(1)
            .enumerate()
            .filter_map(|(r, l)| {
                let mut p = l.split(' ');
                Some(((p.next()?.to_string(), p.next()?.to_string()), r))
            })
            .collect();
        Ok(Tokenizer { vocab, ranks })
    }

    /// The BPE tokens of one lower-case ASCII word, the last symbol carrying `</w>`.
    fn bpe(&self, word: &str) -> Vec<String> {
        let mut parts: Vec<String> = word.chars().map(|c| c.to_string()).collect();
        if let Some(last) = parts.last_mut() {
            last.push_str("</w>");
        }
        loop {
            let best = (0..parts.len().saturating_sub(1))
                .filter_map(|i| self.ranks.get(&(parts[i].clone(), parts[i + 1].clone())).map(|r| (*r, i)))
                .min();
            let Some((_, i)) = best else { break };
            let merged = format!("{}{}", parts[i], parts[i + 1]);
            parts.splice(i..i + 2, [merged]);
        }
        parts
    }

    /// `[SOT, tokens..., EOT]` padded with 0 to [`CTX`], and the attention mask.
    fn encode(&self, text: &str) -> Result<(Vec<i64>, Vec<i64>)> {
        let mut ids = vec![SOT];
        for w in text.to_lowercase().split_whitespace() {
            for t in self.bpe(w) {
                ids.push(*self.vocab.get(&t).with_context(|| format!("no token {t:?} for {w:?}"))?);
            }
        }
        ids.push(EOT);
        anyhow::ensure!(ids.len() <= CTX, "prompt too long");
        let n = ids.len();
        ids.resize(CTX, 0);
        let mut mask = vec![0i64; CTX];
        mask[..n].iter_mut().for_each(|m| *m = 1);
        Ok((ids, mask))
    }
}

// ------------------------------------------------------------------ models

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// One prompt's text embedding (unit length).
fn embed_text(opened: &mut provider::Opened, tok: &Tokenizer, text: &str) -> Result<Vec<f32>> {
    let (ids, mask) = tok.encode(text)?;
    let names: Vec<String> = opened.session.inputs().iter().map(|i| i.name().to_string()).collect();
    let ids_t = ort::value::Tensor::from_array(([1usize, CTX], ids)).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mask_t = ort::value::Tensor::from_array(([1usize, CTX], mask)).map_err(|e| anyhow::anyhow!("{e}"))?;
    let out = if names.iter().any(|n| n == "attention_mask") {
        opened.session.run(ort::inputs![names[0].as_str() => ids_t, "attention_mask" => mask_t])
    } else {
        opened.session.run(ort::inputs![names[0].as_str() => ids_t])
    }
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    let key = out.keys().find(|k| k.contains("embeds")).or_else(|| out.keys().next()).unwrap().to_string();
    let (_, data) = out.get(key.as_str()).unwrap().try_extract_tensor::<f32>().map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(unit(data.to_vec()))
}

/// The ensemble of a word under every template (the mean of unit embeddings, then unit again).
fn embed_prompts(opened: &mut provider::Opened, tok: &Tokenizer, texts: &[String]) -> Result<Vec<f32>> {
    let mut sum: Vec<f32> = Vec::new();
    for t in texts {
        let e = embed_text(opened, tok, t)?;
        if sum.is_empty() {
            sum = vec![0.0; e.len()];
        }
        sum.iter_mut().zip(&e).for_each(|(s, x)| *s += x);
    }
    Ok(unit(sum))
}

/// Write `crates/vision/src/clip_words.rs`: the eight words' and the neutral prompt's unit vectors, from the text model.
fn emit_table(models: &Path, out: &Path) -> Result<()> {
    let tok = Tokenizer::open(models)?;
    let mut text = provider::open(&models.join("clip_b32_text_int8.onnx"), Want::Cpu, OpenOptions::default())?;
    let row = |v: &[f32]| format!("[{}]", v.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(", "));
    let mut src = String::new();
    src.push_str("//! The scene words' unit vectors, baked (#790): made by `clip_zeroshot_probe --emit-table` from the CLIP ViT-B/32 text\n");
    src.push_str("//! model (`Xenova/clip-vit-base-patch32` `onnx/text_model_int8.onnx`, sha256 18845f2c...3a21). Each word is the mean of the\n");
    src.push_str("//! prompts \"a photo of {word}\", \"a photograph of {word}\" and \"{word}\"; the neutral prompt is the mean of \"a photo\", \"a picture\",\n");
    src.push_str("//! \"a photograph\" and \"an image\". The text model is needed only to add a word (run the probe again); the app never loads it.\n\n");
    src.push_str(&format!("pub const WORDS: [&str; {}] = {:?};\n\n", WORDS.len(), WORDS));
    src.push_str(&format!("pub const VECTORS: [[f32; 512]; {}] = [\n", WORDS.len()));
    for w in WORDS {
        let v = embed_prompts(&mut text, &tok, &TEMPLATES.iter().map(|t| t.replace("{}", w)).collect::<Vec<_>>())?;
        src.push_str(&format!("    {},\n", row(&v)));
    }
    src.push_str("];\n\n");
    let n = embed_prompts(&mut text, &tok, &NEUTRAL.iter().map(|s| s.to_string()).collect::<Vec<_>>())?;
    src.push_str(&format!("pub const NEUTRAL: [f32; 512] = {};\n", row(&n)));
    std::fs::write(out, src)?;
    println!("wrote {}", out.display());
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let frames_file = args.first().context("usage: clip_zeroshot_probe <frames.txt> <out-dir> [--models DIR] [--providers gpu,cpu]")?;
    let out_dir = PathBuf::from(args.get(1).context("an output folder")?);
    let flag = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let models = PathBuf::from(flag("--models").unwrap_or_else(|| "models".into()));
    let providers: Vec<Want> = flag("--providers").unwrap_or_else(|| "gpu".into()).split(',').map(|p| if p == "cpu" { Want::Cpu } else { Want::Gpu }).collect();
    if let Some(table) = flag("--emit-table") {
        // Only the baked word table: no photos.
        return emit_table(&models, &PathBuf::from(table));
    }
    std::fs::create_dir_all(out_dir.join("thumbs"))?;
    let frames: Vec<String> = std::fs::read_to_string(frames_file)?.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    let tok = Tokenizer::open(&models)?;

    // The text side: once, on the CPU (the words do not change).
    let mut text = provider::open(&models.join("clip_b32_text_int8.onnx"), Want::Cpu, OpenOptions::default())?;
    println!("text model: {}", storylight_vision::describe_io(&text.session));
    let words: Vec<Vec<f32>> = WORDS
        .iter()
        .map(|w| embed_prompts(&mut text, &tok, &TEMPLATES.iter().map(|t| t.replace("{}", w)).collect::<Vec<_>>()))
        .collect::<Result<_>>()?;
    let neutral = embed_prompts(&mut text, &tok, &NEUTRAL.iter().map(|s| s.to_string()).collect::<Vec<_>>())?;

    // Preview decode once per frame (the decode is the slow part, and not what is being timed).
    let mut inputs: Vec<(String, Vec<f32>)> = Vec::new();
    let mut thumb_n = 0;
    for p in &frames {
        let Ok((rgba, w, h)) = storylight_ingest::preview_rgba8(p) else {
            eprintln!("no preview: {p}");
            continue;
        };
        let rgb = image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, rgba).unwrap()).into_rgb8();
        let t = imageops::resize(&rgb, 256, (256.0 * h as f32 / w as f32).round().max(1.0) as u32, imageops::FilterType::Triangle);
        t.save(out_dir.join("thumbs").join(format!("{thumb_n:03}.jpg")))?;
        thumb_n += 1;
        inputs.push((p.clone(), preprocess(&rgb)));
    }
    println!("{} frames with a preview", inputs.len());

    let mut csv = format!("n,path,{}\n", WORDS.join(","));
    for (pi, want) in providers.iter().enumerate() {
        let mut vision = provider::open(&models.join("clip_b32_vision_int8.onnx"), *want, OpenOptions::default())?;
        println!("vision model on {:?}: {} (opened in {:.0} ms)", vision.active, storylight_vision::describe_io(&vision.session), vision.create_ms);
        let name = vision.session.inputs()[0].name().to_string();
        let (mut ms, mut n) = (Vec::new(), 0usize);
        for (i, (path, data)) in inputs.iter().enumerate() {
            let t = Instant::now();
            let tensor = ort::value::Tensor::from_array(([1usize, 3, 224, 224], data.clone())).map_err(|e| anyhow::anyhow!("{e}"))?;
            let out = vision.session.run(ort::inputs![name.as_str() => tensor]).map_err(|e| anyhow::anyhow!("{e}"))?;
            let key = out.keys().find(|k| k.contains("embeds")).or_else(|| out.keys().next()).unwrap().to_string();
            let (_, emb) = out.get(key.as_str()).unwrap().try_extract_tensor::<f32>().map_err(|e| anyhow::anyhow!("{e}"))?;
            let img = unit(emb.to_vec());
            let t_ms = t.elapsed().as_secs_f64() * 1000.0;
            if i > 0 {
                ms.push(t_ms); // the first run of a session pays for its set-up
            }
            if pi == 0 {
                let base = dot(&img, &neutral);
                let m: Vec<String> = words.iter().map(|w| format!("{:.2}", 100.0 * (dot(&img, w) - base))).collect();
                csv.push_str(&format!("{n},\"{path}\",{}\n", m.join(",")));
                n += 1;
            }
        }
        ms.sort_by(|a, b| a.total_cmp(b));
        println!("vision ms per image on {:?}: mean {:.1}, median {:.1}, p95 {:.1} ({} images)", vision.active, ms.iter().sum::<f64>() / ms.len().max(1) as f64, ms[ms.len() / 2], ms[(ms.len() as f64 * 0.95) as usize], ms.len());
    }
    std::fs::write(out_dir.join("scores.csv"), csv)?;
    Ok(())
}
