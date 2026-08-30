//! The person-detection trial (docs/design/person-detection-trial.md).
//!
//! Decodes each listed frame's embedded preview once (through
//! `storylight_ingest::preview_rgba8`, which carries the poison-file guards),
//! runs YuNet, RT-DETRv2 and YOLO11n on it on each requested provider, and
//! writes, under `--out`:
//!
//! - `frames/<group>_<name>.jpg`: the frame with every detection drawn
//!   (faces + 5 landmarks yellow, faces only the tiled YuNet run found
//!   orange, RT-DETR persons cyan, YOLO persons magenta, each with its
//!   confidence);
//! - `sheet_NN.jpg`: contact sheets of 12 annotated frames;
//! - `results.csv`: frame, group, detector, provider, count, best confidence,
//!   best box, and pre/run/post/total ms; plus a `decode` row per frame;
//! - `detections.csv`: every detection (first provider), box in preview pixels
//!   and as fractions of the frame;
//! - `summary.txt`: devices, session creation times, timing medians.
//!
//! cargo run --release -p storylight-vision --example person_trial -- \
//!     [--list FILE] [--models DIR] [--out DIR] [--providers gpu,cpu]
//!     [--yunet-tiled 1280,1920] [--limit N] [--bench 30] [--strict-gpu]
//!     [--face-thr 0.6] [--rtdetr-thr 0.4] [--yolo-thr 0.25]
//!
//! `--bench N` first times N back-to-back runs of every detector on the first
//! frame; `--strict-gpu` refuses a DirectML session that would put any node
//! on the CPU (it then falls back to the CPU and says why).
//!
//! The list file has one `group|path` per line (`#` comments).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ab_glyph::{FontVec, PxScale};
use anyhow::{Context, Result};
use image::{imageops, Rgb, RgbImage};
use imageproc::drawing::{draw_filled_circle_mut, draw_filled_rect_mut, draw_hollow_rect_mut, draw_text_mut, text_size};
use imageproc::rect::Rect;
use storylight_vision::provider::{self, OpenOptions, Want};
use storylight_vision::rtdetr::RtDetr;
use storylight_vision::yolo::Yolo;
use storylight_vision::yunet::YuNet;
use storylight_vision::{describe_io, Found};

const FACE: [Rgb<u8>; 2] = [Rgb([255, 214, 0]), Rgb([255, 128, 0])];
const RTDETR: Rgb<u8> = Rgb([0, 200, 255]);
const YOLO: Rgb<u8> = Rgb([255, 0, 200]);

struct Args {
    list: PathBuf,
    models: PathBuf,
    out: PathBuf,
    providers: Vec<Want>,
    yunet_tiled: Vec<u32>,
    limit: usize,
    bench: usize,
    strict_gpu: bool,
    face_thr: f32,
    rtdetr_thr: f32,
    yolo_thr: f32,
}

fn parse_args() -> Result<Args> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo = manifest.join("..").join("..");
    let mut a = Args {
        list: manifest.join("examples").join("person_trial.list"),
        models: repo.join("models"),
        out: repo.join("trial-out").join("person"),
        providers: vec![Want::Gpu, Want::Cpu],
        yunet_tiled: vec![1280, 1920],
        limit: usize::MAX,
        bench: 30,
        strict_gpu: false,
        face_thr: 0.6,
        rtdetr_thr: 0.4,
        yolo_thr: 0.25,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().with_context(|| format!("{k} needs a value"));
        match k.as_str() {
            "--list" => a.list = v()?.into(),
            "--models" => a.models = v()?.into(),
            "--out" => a.out = v()?.into(),
            "--providers" => {
                a.providers = v()?
                    .split(',')
                    .map(|p| if p.eq_ignore_ascii_case("cpu") { Want::Cpu } else { Want::Gpu })
                    .collect()
            }
            "--yunet-tiled" => a.yunet_tiled = v()?.split(',').map(|s| s.parse()).collect::<Result<_, _>>()?,
            "--limit" => a.limit = v()?.parse()?,
            "--bench" => a.bench = v()?.parse()?,
            "--strict-gpu" => a.strict_gpu = true,
            "--face-thr" => a.face_thr = v()?.parse()?,
            "--rtdetr-thr" => a.rtdetr_thr = v()?.parse()?,
            "--yolo-thr" => a.yolo_thr = v()?.parse()?,
            _ => anyhow::bail!("unknown argument {k}"),
        }
    }
    Ok(a)
}

/// The detectors opened on one provider.
struct Set {
    want: Want,
    face: YuNet,
    rtdetr: RtDetr,
    yolo: Yolo,
}

impl Set {
    fn open(a: &Args, want: Want, log: &mut String) -> Result<Set> {
        let o = OpenOptions { strict_gpu: a.strict_gpu, ..Default::default() };
        let face = YuNet::open(&a.models.join("face_detection_yunet_2023mar.onnx"), want, o, 640)?;
        let rtdetr = RtDetr::open(&a.models.join("rtdetr_v2_r18vd.onnx"), want, o, 640)?;
        let yolo = Yolo::open(&a.models.join("yolo11n.onnx"), want, o, 640)?;
        let set = Set { want, face, rtdetr, yolo };
        for (name, opened) in set.sessions() {
            let line = format!(
                "{want:?} {name}: on {} , session created in {:.0} ms{}\n    {}\n",
                opened.active.label(),
                opened.create_ms,
                opened.note.as_deref().map(|n| format!(" (fell back: {n})")).unwrap_or_default(),
                describe_io(&opened.session)
            );
            print!("{line}");
            log.push_str(&line);
        }
        Ok(set)
    }

    fn sessions(&self) -> Vec<(String, &provider::Opened)> {
        let mut v: Vec<(String, &provider::Opened)> = vec![(format!("yunet{}", self.face.size), &self.face.opened)];
        v.push((format!("rtdetr{}", self.rtdetr.size), &self.rtdetr.opened));
        v.push((format!("yolo{}", self.yolo.size), &self.yolo.opened));
        v
    }

    /// Every detector on `img`, as (detector name, result).
    fn run(&mut self, img: &RgbImage, a: &Args) -> Result<Vec<(String, Found)>> {
        let mut out = Vec::new();
        out.push((format!("yunet{}", self.face.size), self.face.detect(img, a.face_thr)?));
        for &l in &a.yunet_tiled {
            out.push((format!("yunet_t{l}"), self.face.detect_tiled(img, a.face_thr, l)?));
        }
        out.push((format!("rtdetr{}", self.rtdetr.size), self.rtdetr.detect(img, a.rtdetr_thr)?));
        out.push((format!("yolo{}", self.yolo.size), self.yolo.detect(img, a.yolo_thr)?));
        Ok(out)
    }

    fn label(&self) -> &'static str {
        match self.want {
            Want::Gpu => "gpu",
            Want::Cpu => "cpu",
        }
    }
}

fn load_font() -> Result<FontVec> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| String::from("C:\\Windows"));
    for name in ["segoeui.ttf", "arial.ttf", "tahoma.ttf"] {
        if let Ok(bytes) = std::fs::read(Path::new(&dir).join("Fonts").join(name)) {
            if let Ok(font) = FontVec::try_from_vec(bytes) {
                return Ok(font);
            }
        }
    }
    anyhow::bail!("no usable system font found")
}

fn colour_of(detector: &str) -> Rgb<u8> {
    if detector.starts_with("yunet_t") {
        FACE[1]
    } else if detector.starts_with("yunet") {
        FACE[0]
    } else if detector.starts_with("rtdetr") {
        RTDETR
    } else {
        YOLO
    }
}

fn tag_of(detector: &str) -> &'static str {
    if detector.starts_with("yunet") {
        "F"
    } else if detector.starts_with("rtdetr") {
        "R"
    } else {
        "Y"
    }
}

/// Draw `found` onto `img`, which is the frame scaled by `s`. A tiled YuNet
/// run repeats the whole-frame faces, so only the faces it alone found (no
/// whole-frame or earlier tiled face overlapping by IoU >= 0.3) are drawn.
fn annotate(img: &mut RgbImage, s: f32, found: &[(String, Found)], font: &FontVec) {
    let th = ((img.width().max(img.height()) as f32) / 500.0).ceil().max(2.0) as i32;
    let scale = PxScale::from((img.width().max(img.height()) as f32 / 55.0).max(14.0));
    let mut faces_drawn: Vec<storylight_vision::BBox> = Vec::new();
    for (name, f) in found {
        let c = colour_of(name);
        for d in &f.dets {
            if name.starts_with("yunet") {
                if faces_drawn.iter().any(|b| storylight_vision::geom::iou(b, &d.bbox) >= 0.3) {
                    continue;
                }
                faces_drawn.push(d.bbox);
            }
            let (x1, y1) = ((d.bbox.x1 * s) as i32, (d.bbox.y1 * s) as i32);
            let (w, h) = (((d.bbox.width() * s) as u32).max(1), ((d.bbox.height() * s) as u32).max(1));
            for t in 0..th {
                let ww = w.saturating_sub(2 * t as u32).max(1);
                let hh = h.saturating_sub(2 * t as u32).max(1);
                draw_hollow_rect_mut(img, Rect::at(x1 + t, y1 + t).of_size(ww, hh), c);
            }
            if let Some(lm) = d.landmarks {
                for (x, y) in lm {
                    draw_filled_circle_mut(img, ((x * s) as i32, (y * s) as i32), th + 1, c);
                }
            }
            let label = format!("{}{} {:.2}", tag_of(name), if name.starts_with("yunet") { &name[5..] } else { "" }, d.score);
            let (tw, tht) = text_size(scale, font, &label);
            let ly = (y1 - tht as i32 - 6).max(0);
            draw_filled_rect_mut(img, Rect::at(x1, ly).of_size(tw + 8, tht + 6), Rgb([0, 0, 0]));
            draw_text_mut(img, c, x1 + 4, ly + 2, scale, font, &label);
        }
    }
}

fn fit_long(img: &RgbImage, long: u32) -> (RgbImage, f32) {
    let s = (long as f32 / img.width().max(img.height()) as f32).min(1.0);
    let w = ((img.width() as f32 * s) as u32).max(1);
    let h = ((img.height() as f32 * s) as u32).max(1);
    (imageops::resize(img, w, h, imageops::FilterType::Triangle), s)
}

fn save_jpeg(img: &RgbImage, path: &Path) -> Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 88).encode_image(img)?;
    Ok(())
}

struct Tile {
    img: RgbImage,
    caption: String,
}

fn write_sheets(tiles: &[Tile], out: &Path, font: &FontVec) -> Result<Vec<PathBuf>> {
    const COLS: u32 = 4;
    const PER: usize = 12;
    const TW: u32 = 720;
    const CAP: u32 = 34;
    const PAD: u32 = 10;
    let mut paths = Vec::new();
    for (n, chunk) in tiles.chunks(PER).enumerate() {
        let rows = (chunk.len() as u32).div_ceil(COLS);
        let th = chunk.iter().map(|t| t.img.height()).max().unwrap_or(TW);
        let mut sheet = RgbImage::from_pixel(COLS * (TW + PAD) + PAD, rows * (th + CAP + PAD) + PAD, Rgb([24, 24, 26]));
        for (i, t) in chunk.iter().enumerate() {
            let (c, r) = (i as u32 % COLS, i as u32 / COLS);
            let x = PAD + c * (TW + PAD) + (TW - t.img.width()) / 2;
            let y = PAD + r * (th + CAP + PAD) + (th - t.img.height()) / 2;
            imageops::replace(&mut sheet, &t.img, x as i64, y as i64);
            let cy = PAD + r * (th + CAP + PAD) + th + 4;
            draw_text_mut(&mut sheet, Rgb([225, 222, 216]), (PAD + c * (TW + PAD)) as i32, cy as i32, PxScale::from(24.0), font, &t.caption);
        }
        let p = out.join(format!("sheet_{:02}.jpg", n + 1));
        save_jpeg(&sheet, &p)?;
        paths.push(p);
    }
    Ok(paths)
}

fn stats(v: &mut [f64]) -> (f64, f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let med = v[v.len() / 2];
    let p90 = v[((v.len() as f64 * 0.9) as usize).min(v.len() - 1)];
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    (med, mean, p90)
}

fn main() -> Result<()> {
    let a = parse_args()?;
    let frames_dir = a.out.join("frames");
    std::fs::create_dir_all(&frames_dir)?;
    let font = load_font()?;

    let list = std::fs::read_to_string(&a.list).with_context(|| format!("reading {}", a.list.display()))?;
    let frames: Vec<(String, PathBuf)> = list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('|').map(|(g, p)| (g.to_string(), PathBuf::from(p))))
        .take(a.limit)
        .collect();

    let mut summary = String::new();
    writeln!(summary, "directml in this ONNX Runtime build: {}", provider::directml_built())?;
    writeln!(summary, "devices ONNX Runtime discovered:")?;
    for d in provider::describe_devices() {
        writeln!(summary, "  {d}")?;
    }
    print!("{summary}");

    let mut sets = Vec::new();
    for &w in &a.providers {
        let mut set = Set::open(&a, w, &mut summary)?;
        // Warm up: the first run on a provider includes kernel compilation.
        let warm = RgbImage::from_pixel(2048, 1365, Rgb([96, 96, 96]));
        for _ in 0..2 {
            set.run(&warm, &a)?;
        }
        sets.push(set);
    }

    // Back-to-back timing on one real frame: in the per-frame loop each model
    // runs after ~0.5 s of CPU decoding, long enough for an idle GPU to drop
    // its clocks, so the two numbers together separate model cost from
    // wake-up cost.
    if a.bench > 0 {
        if let Some((_, path)) = frames.first() {
            let (rgba, w, h) = storylight_ingest::preview_rgba8(&path.to_string_lossy())?;
            let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, rgba).context("preview size")?).to_rgb8();
            writeln!(summary, "\nback-to-back, {} runs each on {}: run-only ms (median, p90) | with pre+post (median)", a.bench, path.display())?;
            for set in &mut sets {
                let mut per: BTreeMap<String, (Vec<f64>, Vec<f64>)> = BTreeMap::new();
                for _ in 0..a.bench {
                    for (det, f) in set.run(&img, &a)? {
                        let e = per.entry(det).or_default();
                        e.0.push(f.timing.run_ms);
                        e.1.push(f.timing.total_ms());
                    }
                }
                for (det, (run, total)) in per.iter_mut() {
                    let (rm, _, rp) = stats(run);
                    let (tm, _, _) = stats(total);
                    writeln!(summary, "  {det:<12} {:<4} run {rm:7.1} {rp:7.1} | total {tm:7.1}", set.label())?;
                }
            }
            print!("{summary}");
        }
    }

    let mut csv = String::from("frame,group,detector,provider,active,count,best_conf,best_x1,best_y1,best_x2,best_y2,img_w,img_h,pre_ms,run_ms,post_ms,total_ms\n");
    let mut det_csv = String::from("frame,group,detector,score,x1,y1,x2,y2,w_frac,h_frac\n");
    let mut times: BTreeMap<(String, String), (Vec<f64>, Vec<f64>)> = BTreeMap::new();
    let mut decode_ms = Vec::new();
    let mut tiles = Vec::new();
    let mut disagreements = Vec::new();

    for (gi, (group, path)) in frames.iter().enumerate() {
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("?").to_string();
        let t = Instant::now();
        let decoded = storylight_ingest::preview_rgba8(&path.to_string_lossy());
        let dms = t.elapsed().as_secs_f64() * 1000.0;
        let (rgba, w, h) = match decoded {
            Ok(x) => x,
            Err(e) => {
                println!("[{}/{}] {group} {name}: undecodable: {e}", gi + 1, frames.len());
                writeln!(csv, "{name},{group},decode,,,,,,,,,,,,,,{dms:.1}")?;
                continue;
            }
        };
        decode_ms.push(dms);
        writeln!(csv, "{name},{group},decode,cpu,cpu,,,,,,,{w},{h},,,,{dms:.1}")?;
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, rgba).context("preview size")?).to_rgb8();

        let mut first: Option<Vec<(String, Found)>> = None;
        for set in &mut sets {
            let found = set.run(&img, &a)?;
            // sessions() is yunet, rtdetr, yolo; the tiled YuNet runs share the yunet session.
            let actives: Vec<&'static str> = set.sessions().iter().map(|(_, o)| o.active.label()).collect();
            let active_of = |det: &str| {
                if det.starts_with("yunet") {
                    actives[0]
                } else if det.starts_with("rtdetr") {
                    actives[1]
                } else {
                    actives[2]
                }
            };
            for (det, f) in found.iter() {
                let best = f.dets.iter().max_by(|x, y| x.score.total_cmp(&y.score));
                let (bc, bb) = match best {
                    Some(d) => (format!("{:.3}", d.score), format!("{:.0},{:.0},{:.0},{:.0}", d.bbox.x1, d.bbox.y1, d.bbox.x2, d.bbox.y2)),
                    None => (String::new(), ",,,".into()),
                };
                writeln!(
                    csv,
                    "{name},{group},{det},{},{},{},{bc},{bb},{w},{h},{:.2},{:.2},{:.2},{:.2}",
                    set.label(),
                    active_of(det),
                    f.dets.len(),
                    f.timing.pre_ms,
                    f.timing.run_ms,
                    f.timing.post_ms,
                    f.timing.total_ms()
                )?;
                let e = times.entry((det.clone(), format!("{}/{}", set.label(), active_of(det)))).or_default();
                e.0.push(f.timing.run_ms);
                e.1.push(f.timing.total_ms());
            }
            match &first {
                None => first = Some(found),
                Some(prev) => {
                    for ((det, p), (_, f)) in prev.iter().zip(found.iter()) {
                        if p.dets.len() != f.dets.len() {
                            disagreements.push(format!("{name} {det}: {} vs {} detections", p.dets.len(), f.dets.len()));
                        }
                    }
                }
            }
        }
        let found = first.unwrap_or_default();
        for (det, f) in &found {
            for d in &f.dets {
                writeln!(
                    det_csv,
                    "{name},{group},{det},{:.3},{:.0},{:.0},{:.0},{:.0},{:.3},{:.3}",
                    d.score,
                    d.bbox.x1,
                    d.bbox.y1,
                    d.bbox.x2,
                    d.bbox.y2,
                    d.bbox.width() / w as f32,
                    d.bbox.height() / h as f32
                )?;
            }
        }

        let (mut big, s) = fit_long(&img, 1600);
        annotate(&mut big, s, &found, &font);
        save_jpeg(&big, &frames_dir.join(format!("{group}_{name}.jpg")))?;
        let (tile, _) = fit_long(&big, 720);
        let counts: Vec<String> = found
            .iter()
            .map(|(det, f)| format!("{}{}:{}", tag_of(det), if det.starts_with("yunet") { &det[5..] } else { "" }, f.dets.len()))
            .collect();
        tiles.push(Tile { img: tile, caption: format!("{group} {name}  {}", counts.join(" ")) });
        let summary_line = found.iter().map(|(d, f)| format!("{d}={} ({:.0} ms)", f.dets.len(), f.timing.total_ms())).collect::<Vec<_>>().join(" ");
        println!("[{}/{}] {group} {name} decode {dms:.0} ms; {summary_line}", gi + 1, frames.len());
    }

    let sheets = write_sheets(&tiles, &a.out, &font)?;
    std::fs::write(a.out.join("results.csv"), csv)?;
    std::fs::write(a.out.join("detections.csv"), det_csv)?;

    writeln!(summary, "\nframes: {} decoded of {}", decode_ms.len(), frames.len())?;
    let (m, mean, p90) = stats(&mut decode_ms);
    writeln!(summary, "preview decode (preview_rgba8, CPU): median {m:.0} ms, mean {mean:.0}, p90 {p90:.0}")?;
    writeln!(summary, "\ndetector / provider: run-only ms (median, mean, p90) | with pre+post (median, mean, p90)")?;
    for ((det, prov), (run, total)) in times.iter_mut() {
        let (rm, rmean, rp) = stats(run);
        let (tm, tmean, tp) = stats(total);
        writeln!(summary, "  {det:<10} {prov:<14} run {rm:7.1} {rmean:7.1} {rp:7.1} | total {tm:7.1} {tmean:7.1} {tp:7.1}")?;
    }
    writeln!(summary, "\nprovider disagreements in detection count: {}", disagreements.len())?;
    for d in &disagreements {
        writeln!(summary, "  {d}")?;
    }
    writeln!(summary, "\nsheets:")?;
    for p in &sheets {
        writeln!(summary, "  {}", p.display())?;
    }
    writeln!(summary, "thresholds: yunet {} rtdetr {} yolo {}", a.face_thr, a.rtdetr_thr, a.yolo_thr)?;
    std::fs::write(a.out.join("summary.txt"), &summary)?;
    println!("{summary}");
    Ok(())
}
