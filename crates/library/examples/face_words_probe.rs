//! How the face words (#788) read real frames: per word, how many faces and photos carry it, and 20 face crops per word
//! to look at, half just above the threshold and half just under, so a threshold can be set by eye.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example face_words_probe -- \
//!       --out <dir> [--every K] [--per-word 10] <folder> [name-prefix ...]
//!
//! Reads each Kth frame of the folder (the originals are only read), measures its subjects as the app does
//! (`subjects::subjects_probe`, nothing stored) and writes under `--out`: `faces.csv` (one line per face with the
//! numbers and words), `summary.txt` (counts per word), and `crops/<word>_<above|under>_<n>_<photo>_f<i>.jpg`, each
//! crop the face box with a margin; the file name says the word's margin past its threshold. `STORYLIGHT_MODELS`
//! finds the models as the app does.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use storylight_library as lib;
use storylight_library::expression::{self as ex, GazeCall};

/// A word's reading on one face: how far past its threshold (positive = has the word) and the name.
fn margins(e: &lib::subjects::Eyes) -> Vec<(&'static str, f32)> {
    let Some(x) = &e.expression else { return Vec::new() };
    let smile = (x.smile[0] + x.smile[1]) / 2.0;
    let squint = (x.squint[0] + x.squint[1]) / 2.0;
    let brows = x.brows[0].max((x.brows[1] + x.brows[2]) / 2.0);
    let mut v = vec![
        ("smiling", smile - ex::SMILE),
        ("laughing", (smile - ex::SMILE).min(x.mouth_open - ex::LAUGH_OPEN)),
        ("mouth-open", x.mouth_open - ex::MOUTH_OPEN),
        ("squinting", squint - ex::SQUINT),
        ("brows-raised", brows - ex::BROWS_UP),
    ];
    if let Some(g) = e.look.as_ref().map(ex::gaze_of) {
        let (gx, gy) = ex::gaze_degrees(e, &g);
        // Positive inside the limits: how many degrees of room are left on the tighter axis.
        v.push(("looking-at-camera", (ex::CAMERA_HORIZ_DEG - gx.abs()).min(ex::CAMERA_VERT_DEG - gy.abs())));
    }
    v
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut every, mut per_word, mut out) = (1usize, 10usize, PathBuf::from("face-words-out"));
    let mut all_faces = false;
    let mut time_frames = 0usize;
    let mut gaze_sheet = false;
    let mut rest = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--every" => every = args.next().unwrap().parse().unwrap(),
            "--per-word" => per_word = args.next().unwrap().parse().unwrap(),
            "--out" => out = args.next().unwrap().into(),
            // Write a crop of every face read, named with its two eye-sharpness numbers (#788 F3).
            "--all-faces" => all_faces = true,
            // Time the first N frames that have faces: the eye stage, the eye-sharpness work inside it, the decode.
            // Write a crop of every open-eyed face named with its gaze readings (#788 eye contact).
            "--gaze" => gaze_sheet = true,
            "--time" => time_frames = args.next().unwrap().parse().unwrap(),
            _ => rest.push(a),
        }
    }
    let dir = rest.first().expect("usage: face_words_probe --out DIR [--every K] <folder> [prefix ...]").clone();
    let prefixes: Vec<String> = rest[1..].to_vec();
    if let Err(why) = lib::subjects::availability() {
        eprintln!("detectors not available: {why}");
        std::process::exit(2);
    }
    std::fs::create_dir_all(out.join("crops")).unwrap();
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
    eprintln!("{} frame(s)", files.len());

    let mut csv = String::from("photo,face,px,smile,jaw_open,squint,brows,blink_max,yaw,gaze_across_deg,gaze_down_deg,words,gaze\n");
    // word -> (faces, photos with it, faces read)
    let mut counts: BTreeMap<&'static str, (usize, std::collections::BTreeSet<String>)> = BTreeMap::new();
    // word -> candidates (margin, photo path, face index), kept to pick the nearest above and under
    let mut cands: BTreeMap<&'static str, Vec<(f32, String, usize)>> = BTreeMap::new();
    let mut read_faces = 0usize;
    // (decode ms, eye stage ms, eye-sharpness ms) per frame with faces read
    let mut timings: Vec<(f64, f64, f64)> = Vec::new();
    for p in &files {
        let path = p.to_string_lossy().to_string();
        let name = p.file_stem().unwrap().to_string_lossy().to_string();
        let ns0 = lib::subjects::EYE_SHARP_NS.load(std::sync::atomic::Ordering::Relaxed);
        let Some((Some(s), decode_ms, st)) = lib::subjects::subjects_probe(&path) else { continue };
        let sharp_ms = (lib::subjects::EYE_SHARP_NS.load(std::sync::atomic::Ordering::Relaxed) - ns0) as f64 / 1e6;
        if time_frames > 0 && st.eyes > 0.0 && timings.len() < time_frames {
            timings.push((decode_ms, st.eyes, sharp_ms));
        }
        for (i, f) in s.faces.iter().enumerate() {
            let Some(e) = &f.eyes else { continue };
            let (Some(x), Some(look)) = (&e.expression, &e.look) else { continue };
            let g = ex::gaze_of(look);
            read_faces += 1;
            if gaze_sheet && !lib::rubric::face::eyes_shut(e) {
                let (gx, gy) = ex::gaze_degrees(e, &g);
                let b = g.blend;
                crop(&path, i, &out, "gaze", "faces", read_faces, &format!("gx{gx:+.0}_gy{gy:+.0}_bx{:+.2}_by{:+.2}_yaw{:+.0}", b[0], b[1], g.yaw));
            }
            if all_faces {
                if let Some(es) = e.eye_sharp {
                    crop(&path, i, &out, "all", "faces", read_faces, &format!("m{:+.2}", es[0].min(es[1])));
                }
            }
            let words = ex::expression_words(e);
            let call = ex::gaze_call(e);
            let (gx, gy) = ex::gaze_degrees(e, &g);
            let _ = writeln!(
                csv,
                "{name},{i},{}x{},{:.2},{:.2},{:.2},{:.2},{:.2},{:+.0},{gx:+.0},{gy:+.0},{},{}",
                f.px.0,
                f.px.1,
                (x.smile[0] + x.smile[1]) / 2.0,
                x.mouth_open,
                (x.squint[0] + x.squint[1]) / 2.0,
                x.brows[0].max((x.brows[1] + x.brows[2]) / 2.0),
                e.blink[0].max(e.blink[1]),
                g.yaw,
                words.join("+"),
                match call {
                    Some(GazeCall::Camera) => "camera".to_string(),
                    Some(GazeCall::Away(d)) => format!("away-{d}"),
                    None => "unread".to_string(),
                }
            );
            let mut has: Vec<&'static str> = words.iter().map(|w| if *w == "eyes closed" { "eyes-closed" } else { *w }).collect();
            if call == Some(GazeCall::Camera) {
                has.push("looking-at-camera");
            }
            for w in has {
                let c = counts.entry(w).or_default();
                c.0 += 1;
                c.1.insert(name.clone());
            }
            for (w, m) in margins(e) {
                cands.entry(w).or_default().push((m, path.clone(), i));
            }
        }
    }
    std::fs::write(out.join("faces.csv"), &csv).unwrap();
    if !timings.is_empty() {
        let stat = |f: &dyn Fn(&(f64, f64, f64)) -> f64| {
            let mut v: Vec<f64> = timings.iter().map(f).collect();
            v.sort_by(|a, b| a.total_cmp(b));
            (v.iter().sum::<f64>() / v.len() as f64, v[((v.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(v.len() - 1)])
        };
        let (d, e, s) = (stat(&|t| t.0), stat(&|t| t.1), stat(&|t| t.2));
        println!("{} frames with faces: decode mean {:.0} p95 {:.0} ms; eye stage mean {:.0} p95 {:.0} ms; eye sharpness inside it mean {:.1} p95 {:.1} ms ({:.1}% of the stage without it)", timings.len(), d.0, d.1, e.0, e.1, s.0, s.1, s.0 / (e.0 - s.0) * 100.0);
    }

    let mut summary = format!("{} frame(s) read, {read_faces} face(s) with eyes read\n\n", files.len());
    for (w, (faces, photos)) in &counts {
        let _ = writeln!(summary, "{w}: {faces} face(s) in {} photo(s)", photos.len());
    }
    // The crops: per word the `per_word` faces just at or above the threshold and the `per_word` just under it.
    for (w, mut v) in cands {
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let above: Vec<_> = v.iter().filter(|c| c.0 >= 0.0).take(per_word).cloned().collect();
        let under: Vec<_> = v.iter().rev().filter(|c| c.0 < 0.0).take(per_word).cloned().collect();
        for (kind, set) in [("above", above), ("under", under)] {
            for (n, (m, path, i)) in set.iter().enumerate() {
                if let Some(file) = crop(&path, *i, &out, w, kind, n, &format!("m{m:+.2}")) {
                    let _ = writeln!(summary, "  {file}");
                }
            }
        }
    }
    std::fs::write(out.join("summary.txt"), &summary).unwrap();
    println!("{summary}");
}

/// Save the face `i` of `path` with a margin as a JPEG named for the word, side of the threshold, rank and margin.
fn crop(path: &str, i: usize, out: &std::path::Path, word: &str, kind: &str, n: usize, label: &str) -> Option<String> {
    let (s, _, _) = lib::subjects::subjects_probe(path)?;
    let f = s?.faces.get(i)?.clone();
    let (rgba, w, h) = storylight_ingest::preview_rgba8(path).ok()?;
    let img = image::RgbaImage::from_raw(w, h, rgba)?;
    let (cx, cy) = ((f.rect.x1 + f.rect.x2) / 2.0 * w as f32, (f.rect.y1 + f.rect.y2) / 2.0 * h as f32);
    let half = ((f.rect.x2 - f.rect.x1) * w as f32).max((f.rect.y2 - f.rect.y1) * h as f32) * 0.8;
    let (x0, y0) = ((cx - half).max(0.0) as u32, (cy - half).max(0.0) as u32);
    let (x1, y1) = (((cx + half) as u32).min(w), ((cy + half) as u32).min(h));
    if x1 <= x0 + 8 || y1 <= y0 + 8 {
        return None;
    }
    let crop = image::imageops::crop_imm(&img, x0, y0, x1 - x0, y1 - y0).to_image();
    let rgb = image::DynamicImage::ImageRgba8(crop).into_rgb8();
    let stem = std::path::Path::new(path).file_stem()?.to_string_lossy().to_string();
    let file = format!("{word}_{kind}_{n:02}_{stem}_f{i}_{label}.jpg");
    rgb.save(out.join("crops").join(&file)).ok()?;
    Some(file)
}
