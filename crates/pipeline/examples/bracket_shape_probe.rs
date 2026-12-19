//! #755 step 2 (measurement only): how well do the frames of each bracket set rule 2 lets through line up, on the thumbnails the cache already holds?
//!
//! Run through build.ps1 (`-p storylight-pipeline --release --example bracket_shape_probe -- <sets.tsv> <out tsv>`), on the file `bracket_shapes_export` (catalog's
//! examples) wrote from a COPY of a catalog backup. It opens no photo and decodes no raw: only the cached thumbnails (never made here), as the todo asks. For each set the
//! middle frame is the base, every other frame is aligned to it with the HDR merge's own alignment (`hdr::align_luma`: median-threshold bitmaps, coarse to fine), and
//! the set is scored by its worst frame: the shift (as a share of the picture's width) and `xor_after` (the share of compared pixels still disagreeing there).

use std::path::PathBuf;
use storylight_pipeline::hdr::align_luma;

const PX: [u32; 6] = [320, 256, 420, 640, 200, 1024];
const W: u32 = 256; // the planes are compared at this width

fn thumb_dir() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA")).join("Storylight").join("thumbs")
}

/// The luma plane of a frame's cached thumbnail at W wide (height by the base's shape), or None when no thumbnail is cached.
fn plane(key: &str, h: Option<u32>) -> Option<(Vec<f32>, u32)> {
    for px in PX {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"content-key-1");
        hasher.update(key.as_bytes());
        hasher.update(&px.to_le_bytes());
        let name = hasher.finalize().to_hex().to_string();
        let Ok(bytes) = std::fs::read(thumb_dir().join(format!("{name}.jpg"))) else { continue };
        let Ok(img) = image::load_from_memory(&bytes) else { continue };
        let hh = h.unwrap_or_else(|| ((img.height() as f32 / img.width() as f32) * W as f32).round().max(8.0) as u32);
        let small = img.resize_exact(W, hh, image::imageops::FilterType::Triangle).to_luma8();
        return Some((small.pixels().map(|p| p.0[0] as f32).collect(), hh));
    }
    None
}

fn main() -> anyhow::Result<()> {
    let sets = std::env::args().nth(1).expect("usage: bracket_shape_probe <sets.tsv> <out tsv>");
    let out = std::env::args().nth(2).expect("usage: bracket_shape_probe <sets.tsv> <out tsv>");
    let text = std::fs::read_to_string(&sets)?;
    let mut rows = Vec::new();
    let (mut with_thumbs, mut without) = (0usize, 0usize);
    for line in text.lines() {
        let mut it = line.splitn(3, '\t');
        let (real, name, frames) = (it.next().unwrap_or("0"), it.next().unwrap_or(""), it.next().unwrap_or(""));
        let keys: Vec<(&str, &str)> = frames.split(',').filter_map(|f| f.split_once('=')).collect();
        if keys.len() < 2 {
            continue;
        }
        let base_i = keys.len() / 2;
        let Some((base, h)) = (!keys[base_i].1.is_empty()).then(|| plane(keys[base_i].1, None)).flatten() else {
            without += 1;
            continue;
        };
        let (mut worst_shift, mut worst_xor, mut capped, mut compared) = (0f64, 0f64, false, 0usize);
        for (i, (_, key)) in keys.iter().enumerate() {
            if i == base_i || key.is_empty() {
                continue;
            }
            let Some((wing, _)) = plane(key, Some(h)) else { continue };
            let a = align_luma(&base, &wing, W as usize, h as usize, 24);
            let shift = (a.shift.0.abs().max(a.shift.1.abs()) as f64) / (W as f64 / 2.0); // the shift is at half resolution: a share of the width
            worst_shift = worst_shift.max(shift);
            worst_xor = worst_xor.max(a.xor_after);
            capped |= a.capped;
            compared += 1;
        }
        if compared == 0 {
            without += 1;
            continue;
        }
        with_thumbs += 1;
        rows.push(format!("{real}\t{name}\t{}\t{compared}\t{worst_shift:.4}\t{worst_xor:.4}\t{}\t{}", keys.len(), capped as u8, keys.iter().map(|(f, _)| *f).collect::<Vec<_>>().join(",")));
    }
    std::fs::write(&out, rows.join("\n"))?;
    println!("{with_thumbs} sets scored, {without} without cached thumbnails");
    Ok(())
}
