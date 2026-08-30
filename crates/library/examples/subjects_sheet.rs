//! Draw what the person and face detectors found on named frames, for judging
//! the measures by eye.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example subjects_sheet -- <out-dir> <folder> <name-prefix>...
//!
//! Writes `<out-dir>/<name>.jpg`: the upright preview at 1024 px with people in
//! cyan, faces in yellow (orange if only the tiled pass found them) and the
//! five landmarks, plus `sheet.jpg`, the frames tiled four across with each
//! first face's numbers printed under it.

use image::{imageops, Rgb, RgbImage};
use imageproc::drawing::{draw_filled_circle_mut, draw_hollow_rect_mut};
use imageproc::rect::Rect;
use storylight_library as lib;

fn main() {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().expect("usage: subjects_sheet <out-dir> <folder> <prefix>..."));
    let dir = args.next().expect("folder");
    let names: Vec<String> = args.collect();
    std::fs::create_dir_all(&out).unwrap();
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            p.is_file() && lib::is_media_path(p) && names.iter().any(|x| n.starts_with(x.as_str()))
        })
        .collect();
    files.sort();
    let mut tiles = Vec::new();
    for p in &files {
        let path = p.to_string_lossy().to_string();
        let name = p.file_stem().unwrap().to_string_lossy().to_string();
        let Ok((rgba, w, h)) = storylight_ingest::preview_rgba8(&path) else { continue };
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, rgba).unwrap()).to_rgb8();
        let s = 1024.0 / w.max(h) as f32;
        let mut img: RgbImage = imageops::resize(&img, (w as f32 * s) as u32, (h as f32 * s) as u32, imageops::FilterType::Triangle);
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let Some((Some(sub), _, _)) = lib::subjects::subjects_probe(&path) else { continue };
        let rect = |r: &lib::subjects::Rect| {
            Rect::at((r.x1 * iw) as i32, (r.y1 * ih) as i32).of_size(((r.x2 - r.x1) * iw).max(1.0) as u32, ((r.y2 - r.y1) * ih).max(1.0) as u32)
        };
        for p in &sub.persons {
            for d in 0..2 {
                let r = rect(&p.rect);
                draw_hollow_rect_mut(&mut img, Rect::at(r.left() - d, r.top() - d).of_size(r.width() + 2 * d as u32, r.height() + 2 * d as u32), Rgb([0, 200, 255]));
            }
        }
        for f in &sub.faces {
            let c = if f.tiled { Rgb([255, 128, 0]) } else { Rgb([255, 214, 0]) };
            draw_hollow_rect_mut(&mut img, rect(&f.rect), c);
            for (x, y) in f.landmarks.iter().flatten() {
                draw_filled_circle_mut(&mut img, ((x * iw) as i32, (y * ih) as i32), 2, c);
            }
        }
        img.save(out.join(format!("{name}.jpg"))).unwrap();
        let f = sub.faces.first();
        println!(
            "{name}: persons {} faces {} | p1 {:?} blown {:?} | f1 h {:.3} luma {:?} rest {:?} spread {:?} lr {:?} tb {:?} sharp {:?}",
            sub.persons.len(),
            sub.faces.len(),
            sub.persons.first().map(|p| p.score),
            sub.persons.first().and_then(|p| p.blown).map(|b| (b.blown, b.largest_blown)),
            f.map(|f| f.rect.height()).unwrap_or(0.0),
            f.and_then(|f| f.luma),
            f.and_then(|f| f.vs_rest_ev),
            f.and_then(|f| f.spread_ev),
            f.and_then(|f| f.left_right_ev),
            f.and_then(|f| f.top_bottom_ev),
            f.and_then(|f| f.sharp),
        );
        tiles.push(imageops::resize(&img, (img.width() as f32 * 0.5) as u32, (img.height() as f32 * 0.5) as u32, imageops::FilterType::Triangle));
    }
    if tiles.is_empty() {
        return;
    }
    let cols = 4usize;
    let (tw, th) = (512u32, 512u32);
    let rows = tiles.len().div_ceil(cols);
    let mut sheet = RgbImage::from_pixel(tw * cols as u32, th * rows as u32, Rgb([20, 20, 20]));
    for (i, t) in tiles.iter().enumerate() {
        let (x, y) = ((i % cols) as u32 * tw, (i / cols) as u32 * th);
        imageops::replace(&mut sheet, t, x as i64 + (tw - t.width()) as i64 / 2, y as i64 + (th - t.height()) as i64 / 2);
    }
    sheet.save(out.join("sheet.jpg")).unwrap();
}
