//! #1000 step 2: the pictures for store 228, rendered BY THE BUILT CODE, today vs step 2, so JW judges what would ship.
//!
//! "after" is `demosaic_half` of the raw as it is (the R5 real-top table applies); "before" is the same raw with its model name changed so the table has no
//! entry for it (the old rule: clipped from the stated white). Both at 0 EV and -1 EV, the whole frame at 2560 wide and a crop of the brightest area.
//!
//! Env: STRIP_FILES (a text file of raw paths), STRIP_OUT (a folder). Without STRIP_OUT the test does nothing. Reads the raws; never writes them; writes
//! only under STRIP_OUT (never the repo).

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
        let real = storylight_pipeline::rawread::real_top(&raw.camera.make, &raw.camera.model, white as u32).expect("an R5 band with a real top") as f32;
        let c = (real - black) / (white - black);
        let mut raw_before = raw.clone();
        raw_before.camera.model = "no-real-top-table-entry".to_string();
        let (before, w, h) = pipeline_demosaic(&raw_before);
        let (after, w2, h2) = pipeline_demosaic(&raw);
        assert_eq!((w, h), (w2, h2));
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
