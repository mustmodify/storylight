//! Better animal detection (todo #640): does a larger RT-DETR, or a CLIP second look at each animal box,
//! tell a real animal from a costume? Per animal box, per model: class, score, how much of it lies inside
//! a person box, and CLIP's verdict on the crop ("a photo of a <animal>" against "a person wearing a
//! <animal> costume", "a person", "a toy <animal>"). Prints a tab-separated table on stdout, timings on
//! stderr. Changes nothing in the app.
//!
//! Usage (STORYLIGHT_MODELS = the models folder):
//!   cargo run --release -p storylight-library --example detector_trial -- [--every K] [--cpu|--gpu]
//!       [--dump-crops dir] <folder> [name-prefix ...]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use image::{imageops, RgbImage};
use storylight_library as lib;
use storylight_library::subjects::{keeps_person, PERSON_LOW_THRESHOLD};
use storylight_vision::provider::{self, OpenOptions, Want};
use storylight_vision::rtdetr::{RtDetr, OBJECT_CLASSES};

const ANIMAL_FLOOR: f32 = 0.3; // read lower than the app's 0.5 so a model's calibration shows
const CLIP_SIDE: u32 = 224;
const CTX: usize = 77;
const SOT: i64 = 49406;
const EOT: i64 = 49407;

// ---- CLIP's byte-pair tokenizer, for the plain lower-case words of the prompts ----

struct Tokenizer {
    vocab: HashMap<String, i64>,
    ranks: HashMap<(String, String), usize>,
}

impl Tokenizer {
    fn open(dir: &Path) -> Self {
        let vocab_text = std::fs::read_to_string(dir.join("clip_b32_vocab.json")).expect("clip vocab");
        let raw: HashMap<String, i64> = serde_json::from_str(&vocab_text).expect("vocab json");
        let merges = std::fs::read_to_string(dir.join("clip_b32_merges.txt")).expect("clip merges");
        let ranks = merges
            .lines()
            .skip(1)
            .filter_map(|l| l.split_once(' '))
            .enumerate()
            .map(|(i, (a, b))| ((a.to_string(), b.to_string()), i))
            .collect();
        Tokenizer { vocab: raw, ranks }
    }

    fn bpe(&self, word: &str) -> Vec<String> {
        let mut parts: Vec<String> = word.chars().map(|c| c.to_string()).collect();
        if let Some(last) = parts.last_mut() {
            last.push_str("</w>");
        }
        loop {
            let best = parts.windows(2).enumerate().filter_map(|(i, w)| self.ranks.get(&(w[0].clone(), w[1].clone())).map(|r| (*r, i))).min();
            let Some((_, i)) = best else { break };
            let merged = format!("{}{}", parts[i], parts[i + 1]);
            parts.splice(i..i + 2, [merged]);
        }
        parts
    }

    /// `text` as CTX ids: start, the words, end, zero padding. Lower-case ASCII words only.
    fn encode(&self, text: &str) -> Vec<i64> {
        let mut ids = vec![SOT];
        for word in text.to_lowercase().split_whitespace() {
            for piece in self.bpe(word) {
                ids.push(*self.vocab.get(&piece).unwrap_or_else(|| panic!("no token {piece}")));
            }
        }
        ids.push(EOT);
        ids.resize(CTX, 0);
        ids
    }
}

// ---- CLIP ----

struct Clip {
    text: provider::Opened,
    vision: provider::Opened,
    text_in: Vec<String>,
}

fn session_io(o: &provider::Opened) -> String {
    storylight_vision::describe_io(&o.session)
}

fn l2(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter_mut().for_each(|x| *x /= n);
}

impl Clip {
    fn open(dir: &Path, want: Want) -> Self {
        let text = provider::open(&dir.join("clip_b32_text_int8.onnx"), Want::Cpu, OpenOptions::default()).expect("text model");
        let vision = provider::open(&dir.join("clip_b32_vision_int8.onnx"), want, OpenOptions::default()).expect("vision model");
        eprintln!("clip text: {}\nclip vision: {}", session_io(&text), session_io(&vision));
        let text_in = text.session.inputs().iter().map(|i| i.name().to_string()).collect();
        Clip { text, vision, text_in }
    }

    /// Unit text embeddings, one per prompt.
    fn embed_text(&mut self, tok: &Tokenizer, prompts: &[String]) -> Vec<Vec<f32>> {
        let n = prompts.len();
        let ids: Vec<i64> = prompts.iter().flat_map(|p| tok.encode(p)).collect();
        let t_ids = ort::value::Tensor::from_array(([n, CTX], ids.clone())).expect("ids");
        let out = if self.text_in.len() > 1 {
            let mask: Vec<i64> = ids.iter().map(|&i| i64::from(i != 0)).collect();
            let t_mask = ort::value::Tensor::from_array(([n, CTX], mask)).expect("mask");
            self.text.session.run(ort::inputs![self.text_in[0].as_str() => t_ids, self.text_in[1].as_str() => t_mask]).expect("text run")
        } else {
            self.text.session.run(ort::inputs![self.text_in[0].as_str() => t_ids]).expect("text run")
        };
        let v = pick_embeds(&out, "text_embeds");
        let d = v.len() / n;
        (0..n).map(|i| { let mut e = v[i * d..(i + 1) * d].to_vec(); l2(&mut e); e }).collect()
    }

    /// The unit image embedding of a 224 x 224 crop.
    fn embed_image(&mut self, crop: &RgbImage) -> Vec<f32> {
        const MEAN: [f32; 3] = [0.48145466, 0.4578275, 0.40821073];
        const STD: [f32; 3] = [0.26862954, 0.26130258, 0.27577711];
        let n = CLIP_SIDE as usize;
        let mut data = vec![0f32; 3 * n * n];
        for (i, px) in crop.pixels().enumerate() {
            for c in 0..3 {
                data[c * n * n + i] = (px[c] as f32 / 255.0 - MEAN[c]) / STD[c];
            }
        }
        let name = self.vision.session.inputs()[0].name().to_string();
        let t = ort::value::Tensor::from_array(([1usize, 3, n, n], data)).expect("pixels");
        let out = self.vision.session.run(ort::inputs![name.as_str() => t]).expect("vision run");
        let mut e = pick_embeds(&out, "image_embeds");
        l2(&mut e);
        e
    }
}

fn pick_embeds(out: &ort::session::SessionOutputs<'_>, name: &str) -> Vec<f32> {
    let v = out.get(name).unwrap_or_else(|| panic!("no output {name}; outputs: {:?}", out.keys().collect::<Vec<_>>()));
    let (_, d) = v.try_extract_tensor::<f32>().expect("f32 embeds");
    d.to_vec()
}

/// The square window around a box (10% wider than its long side), kept inside the frame, as 224 x 224.
fn crop_for(small: &RgbImage, r: &lib::subjects::Rect) -> RgbImage {
    let (w, h) = (small.width() as f32, small.height() as f32);
    let (cx, cy) = ((r.x1 + r.x2) / 2.0 * w, (r.y1 + r.y2) / 2.0 * h);
    let side = (((r.x2 - r.x1) * w).max((r.y2 - r.y1) * h) * 1.1).max(32.0).min(w.min(h));
    let x = (cx - side / 2.0).clamp(0.0, w - side);
    let y = (cy - side / 2.0).clamp(0.0, h - side);
    let c = imageops::crop_imm(small, x as u32, y as u32, side as u32, side as u32).to_image();
    imageops::resize(&c, CLIP_SIDE, CLIP_SIDE, imageops::FilterType::CatmullRom)
}

fn inside(a: &lib::subjects::Rect, b: &lib::subjects::Rect) -> f32 {
    let (w, h) = ((a.x2.min(b.x2) - a.x1.max(b.x1)).max(0.0), (a.y2.min(b.y2) - a.y1.max(b.y1)).max(0.0));
    if a.area() <= 0.0 { 0.0 } else { w * h / a.area() }
}

fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() { return 0.0; }
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut every, mut want, mut dump) = (1usize, Want::Cpu, None::<PathBuf>);
    let mut rest = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--every" => every = args.next().unwrap().parse().unwrap(),
            "--gpu" => want = Want::Gpu,
            "--cpu" => want = Want::Cpu,
            "--dump-crops" => dump = args.next().map(PathBuf::from),
            _ => rest.push(a),
        }
    }
    let dir = rest.first().expect("usage: detector_trial [--every K] <dir> [prefix ...]").clone();
    let prefixes: Vec<String> = rest[1..].to_vec();
    let models = PathBuf::from(std::env::var("STORYLIGHT_MODELS").expect("set STORYLIGHT_MODELS"));
    if let Some(d) = &dump { std::fs::create_dir_all(d).unwrap(); }

    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read_dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && lib::is_media_path(p))
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            prefixes.is_empty() || prefixes.iter().any(|x| n.starts_with(x.as_str()))
        })
        .collect();
    files.sort();
    let files: Vec<PathBuf> = files.into_iter().step_by(every.max(1)).collect();

    let opts = OpenOptions::default();
    let mut detectors: Vec<(&str, RtDetr)> = vec![
        ("r18", RtDetr::open(&models.join("rtdetr_v2_r18vd.onnx"), want, opts, 640).expect("r18")),
        ("r50", RtDetr::open(&models.join("rtdetr_v2_r50vd.onnx"), want, opts, 640).expect("r50")),
    ];
    for (n, d) in &detectors {
        eprintln!("{n}: {} (opened in {:.0} ms)", d.opened.active.label(), d.opened.create_ms);
    }
    let tok = Tokenizer::open(&models);
    let mut clip = Clip::open(&models, want);

    // Per animal class: [real, costume, person, toy] text embeddings.
    let animals: Vec<(usize, &str)> = OBJECT_CLASSES.iter().enumerate().filter(|(_, c)| c.2).map(|(i, c)| (i, c.1)).collect();
    let mut text: HashMap<usize, Vec<Vec<f32>>> = HashMap::new();
    let t = Instant::now();
    for (i, name) in &animals {
        let prompts = vec![
            format!("a photo of a {name}"),
            format!("a photo of a person wearing a {name} costume"),
            "a photo of a person".to_string(),
            format!("a toy {name}"),
        ];
        text.insert(*i, clip.embed_text(&tok, &prompts));
    }
    eprintln!("text prompts embedded in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);

    eprintln!("{} frame(s)", files.len());
    println!("frame\tmodel\tclass\tscore\tarea%\tinPerson%\tdropped\tp_real\tp_costume\tp_person\tp_toy");
    let (mut ms_det, mut ms_clip): (HashMap<&str, Vec<f64>>, Vec<f64>) = (HashMap::new(), Vec::new());
    for (fi, p) in files.iter().enumerate() {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let Some(small) = lib::subjects::probe_small(&p.to_string_lossy()) else {
            eprintln!("{name}: not decoded");
            continue;
        };
        let (w, h) = (small.width() as f32, small.height() as f32);
        for (mname, det) in detectors.iter_mut() {
            let t = Instant::now();
            let res = det.detect_all(&small, PERSON_LOW_THRESHOLD, |i| if OBJECT_CLASSES.iter().any(|c| c.0 == i && c.2) { ANIMAL_FLOOR } else { f32::INFINITY });
            let total = t.elapsed().as_secs_f64() * 1000.0;
            let Ok((found, objects)) = res else { eprintln!("{name} {mname}: run failed"); continue };
            if fi > 0 { ms_det.entry(*mname).or_default().push(total); }
            let persons: Vec<lib::subjects::Rect> = found
                .dets
                .iter()
                .filter(|d| keeps_person(d.score, d.bbox.area() / (w * h)))
                .map(|d| lib::subjects::Rect { x1: d.bbox.x1 / w, y1: d.bbox.y1 / h, x2: d.bbox.x2 / w, y2: d.bbox.y2 / h })
                .collect();
            for o in &objects {
                let b = &o.detection.bbox;
                let rect = lib::subjects::Rect { x1: b.x1 / w, y1: b.y1 / h, x2: b.x2 / w, y2: b.y2 / h };
                let inp = persons.iter().map(|q| inside(&rect, q)).fold(0.0f32, f32::max);
                let dropped = inp >= lib::subjects::ANIMAL_IN_PERSON;
                let t = Instant::now();
                let crop = crop_for(&small, &rect);
                let e = clip.embed_image(&crop);
                if fi > 0 { ms_clip.push(t.elapsed().as_secs_f64() * 1000.0); }
                let logits: Vec<f32> = text[&o.class].iter().map(|te| 100.0 * te.iter().zip(&e).map(|(a, b)| a * b).sum::<f32>()).collect();
                let mx = logits.iter().cloned().fold(f32::MIN, f32::max);
                let ex: Vec<f32> = logits.iter().map(|l| (l - mx).exp()).collect();
                let sum: f32 = ex.iter().sum();
                let pr: Vec<f32> = ex.iter().map(|x| x / sum).collect();
                let cname = OBJECT_CLASSES[o.class].1;
                println!(
                    "{name}\t{mname}\t{cname}\t{:.2}\t{:.1}\t{:.0}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}",
                    o.detection.score, rect.area() * 100.0, inp * 100.0, if dropped { "Y" } else { "N" }, pr[0], pr[1], pr[2], pr[3]
                );
                if let Some(d) = &dump {
                    let stem = name.rsplit_once('.').map(|s| s.0).unwrap_or(&name);
                    let _ = crop.save(d.join(format!("{stem}_{mname}_{cname}_s{:.2}_r{:.2}.png", o.detection.score, pr[0])));
                }
            }
        }
    }
    for (m, v) in ms_det.iter_mut() {
        eprintln!("{m}: median {:.0} ms/frame (detect_all incl. resize), {} frames", median(v), v.len());
    }
    eprintln!("clip: median {:.0} ms per crop (crop+resize+vision), {} crops", median(&mut ms_clip), ms_clip.len());
}
