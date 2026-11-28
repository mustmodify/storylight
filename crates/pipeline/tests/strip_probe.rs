//! #1000 step 2, measure only: before/after strips for the R5 white-level change, WITHOUT touching the pipeline.
//!
//! The change moves "clipped" from the stated white to the real top while keeping exposure. That equals: demosaic with the white level set to
//! the real top (so 1.0 means the real top, and the highlight reconstruction clips there), then multiply by (top - black) / (white - black) to
//! put exposure back (the matrix is linear, the reconstruction is homogeneous in it). So the "after" is `demosaic_half` of a raw whose white
//! level is the real top, scaled; the "before" is `demosaic_half` of the raw as it is. Both are written as JPEGs at 0 EV and -1 EV, whole
//! frame at 2560 wide and a crop of the brightest area at the half-resolution render's 100%.
//!
//! Env: STRIP_FILES (a text file of raw paths), STRIP_OUT (a folder). Without STRIP_OUT the test does nothing. Reads the raws; never writes them.

use image::{imageops, ImageBuffer, Rgb};

fn enc(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

fn picture(lin: &[f32], w: u32, h: u32, ev: f32) -> ImageBuffer<Rgb<u8>, Vec<u8>> {
    let k = 2f32.powf(ev);
    ImageBuffer::from_fn(w, h, |x, y| {
        let i = (y * w + x) as usize * 3;
        Rgb([enc(lin[i] * k), enc(lin[i + 1] * k), enc(lin[i + 2] * k)])
    })
}

#[test]
fn strip_probe() {
    let Ok(out) = std::env::var("STRIP_OUT") else { return };
    std::fs::create_dir_all(&out).unwrap();
    let files = std::fs::read_to_string(std::env::var("STRIP_FILES").expect("STRIP_FILES")).unwrap();
    let mut summary = String::new();
    for (n, path) in files.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate() {
        let raw = rawler::decode_file(path).expect("decode");
        let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
        let white = raw.whitelevel.0.first().copied().unwrap() as f32;
        let (margin, top) = if white < 14500.0 { (300.0, 16383.0) } else { (150.0, 16383.0) };
        let real = top - margin;
        let c = (real - black) / (white - black);
        let mut raw2 = raw.clone();
        raw2.whitelevel = rawler::rawimage::WhiteLevel::new(vec![real as u32]);
        let (before, w, h) = pipeline_demosaic(&raw);
        let (mut after, w2, h2) = pipeline_demosaic(&raw2);
        assert_eq!((w, h), (w2, h2));
        for v in after.iter_mut() {
            *v *= c;
        }
        // how much of the frame differs at all, and the brightest 700x500 block of "above 0.95 of the stated white"
        let px = (w * h) as usize;
        let differ = (0..px).filter(|&i| (0..3).any(|k| (before[i * 3 + k] - after[i * 3 + k]).abs() > 0.01)).count();
        let (bw, bh) = (700u32.min(w), 500u32.min(h));
        let mut best = (0usize, 0u32, 0u32);
        for by in (0..h - bh + 1).step_by(100) {
            for bx in (0..w - bw + 1).step_by(100) {
                let mut cnt = 0usize;
                for y in (by..by + bh).step_by(4) {
                    for x in (bx..bx + bw).step_by(4) {
                        let i = (y * w + x) as usize * 3;
                        if before[i].max(before[i + 1]).max(before[i + 2]) > 0.95 {
                            cnt += 1;
                        }
                    }
                }
                if cnt > best.0 {
                    best = (cnt, bx, by);
                }
            }
        }
        let name = std::path::Path::new(path).file_stem().unwrap().to_string_lossy().to_string();
        for (label, lin) in [("before", &before), ("after", &after)] {
            for (evn, ev) in [("0ev", 0.0f32), ("m1ev", -1.0)] {
                let full = picture(lin, w, h, ev);
                let scaled = imageops::resize(&full, 2560, (2560.0 * h as f32 / w as f32) as u32, imageops::FilterType::Triangle);
                scaled.save(format!("{out}/{n:02}_{label}_{evn}_full.jpg")).unwrap();
                let crop = imageops::crop_imm(&full, best.1, best.2, bw, bh).to_image();
                crop.save(format!("{out}/{n:02}_{label}_{evn}_crop.jpg")).unwrap();
            }
        }
        summary += &format!("{n:02}\t{name}\twhite {white}\treal {real}\tc {c:.4}\tdiffering pixels {:.3}%\tcrop at {},{}\n", differ as f64 * 100.0 / px as f64, best.1, best.2);
    }
    std::fs::write(format!("{out}/summary.tsv"), summary).unwrap();
}

fn pipeline_demosaic(raw: &rawler::RawImage) -> (Vec<f32>, u32, u32) {
    storylight_pipeline::demosaic_half(raw).expect("demosaic")
}
