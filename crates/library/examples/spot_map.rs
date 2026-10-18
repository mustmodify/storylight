//! The dirty-lens prototype (#689, step 2): for each shoot folder given, find the spots that stay at the same place in the frame while the
//! scene changes (`storylight_library::spotmap`), and draw a contact sheet per lens/focal-length/aperture group with every spot ringed and
//! numbered, for JW to say whether they are real.
//!
//! Reads the originals' embedded previews and EXIF, read-only. Never opens a catalog, never writes into the repo: the output folder must be
//! under a `_pictures` folder (the sheets and `summary.txt` go there). No tag, no wiring.
//!
//! Usage: `cargo run -p storylight-library --example spot_map --release -- <out_dir> <stride> <shoot_dir>...`
//! (`stride`: every nth CR3 by path order; 1 for all).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use image::{imageops, Rgb, RgbImage};
use rayon::prelude::*;
use storylight_library::spotmap::{spot_map, Frame, Params, Spot, SpotError};

/// Working width of the frames the map is made from.
const WORK_W: u32 = 320;
/// Most frames per group (sampled evenly): more adds time, not much information.
const MAX_FRAMES: usize = 60;
/// Width of a tile on a sheet.
const TILE_W: u32 = 520;
/// Groups on the one page.
const PAGE_ROWS: usize = 5;
/// Spots shown per group on the page (the sheets keep them all).
const SPOTS_PER_ROW: usize = 3;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("cr3")) {
            out.push(p);
        }
    }
}

struct Shot {
    path: PathBuf,
    key: (String, i32, i32, u32, u32), // lens, focal band, aperture band, preview w, h
    frame: Frame,
}

/// A frame's group: its lens, focal length (bands 10% wide), aperture (half-stop bands) and preview size.
fn load(path: &Path) -> Option<Shot> {
    let exif = storylight_ingest::capture::read_exif(path)?;
    let lens = exif.lens.clone().unwrap_or_else(|| "unknown lens".into());
    let focal = exif.focal_mm? as f64;
    let ap = exif.aperture? as f64;
    let jpeg = storylight_ingest::thumbnail_jpeg(&path.to_string_lossy(), 1024).ok()?;
    let img = image::load_from_memory(&jpeg).ok()?.to_rgb8();
    let (w, h) = (img.width(), img.height());
    let small = imageops::resize(&img, WORK_W, (WORK_W * h / w).max(1), imageops::FilterType::Triangle);
    let luma: Vec<f32> = small.pixels().map(|p| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0).collect();
    Some(Shot {
        path: path.to_path_buf(),
        key: (lens, ((focal.ln() / 1.1f64.ln()).round()) as i32, ((ap.log2() * 2.0).round()) as i32, w, h),
        frame: Frame { w: small.width() as usize, h: small.height() as usize, luma },
    })
}

// ---- drawing -----------------------------------------------------------------------------------------------------------------------

/// 3x5 digits, one row per 3-bit number, top first.
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

fn put(img: &mut RgbImage, x: i64, y: i64, c: Rgb<u8>) {
    if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
        img.put_pixel(x as u32, y as u32, c);
    }
}

/// `n` in big digits with a dark outline, its top-left corner at (x, y).
fn number(img: &mut RgbImage, n: usize, x: i64, y: i64, scale: i64) {
    let mut cx = x;
    for ch in n.to_string().chars() {
        let rows = DIGITS[ch.to_digit(10).unwrap() as usize];
        for (ry, row) in rows.iter().enumerate() {
            for rx in 0..3 {
                if row >> (2 - rx) & 1 == 1 {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let (px, py) = (cx + rx * scale + dx, y + ry as i64 * scale + dy);
                            for (ox, oy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                                put(img, px + ox, py + oy, Rgb([0, 0, 0]));
                            }
                        }
                    }
                }
            }
        }
        for (ry, row) in rows.iter().enumerate() {
            for rx in 0..3 {
                if row >> (2 - rx) & 1 == 1 {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            put(img, cx + rx * scale + dx, y + ry as i64 * scale + dy, Rgb([255, 255, 255]));
                        }
                    }
                }
            }
        }
        cx += 4 * scale;
    }
}

/// Rings at every spot, numbered from `first` in rank order.
fn ring(img: &mut RgbImage, spots: &[Spot], first: usize) {
    let w = img.width() as f32;
    let h = img.height() as f32;
    for (i, s) in spots.iter().enumerate() {
        let (cx, cy) = (s.x * w, s.y * h);
        let r = (s.radius * w * 1.8).max(10.0);
        for k in 0..3 {
            imageproc::drawing::draw_hollow_circle_mut(img, (cx as i32, cy as i32), (r + k as f32) as i32, Rgb([255, 40, 40]));
        }
        number(img, first + i, (cx + r + 5.0) as i64, (cy - r - 2.0) as i64, 3);
    }
}

fn tile(img: &RgbImage) -> RgbImage {
    imageops::resize(img, TILE_W, (TILE_W * img.height() / img.width()).max(1), imageops::FilterType::Triangle)
}

/// The evidence as a picture: how many of the frames that could judge each pixel found it darker than its surroundings (bright = most of
/// them: a spot is a bright blob here), and nearly black where too few could judge it.
fn map_picture(m: &storylight_library::spotmap::Map) -> RgbImage {
    let mut img = RgbImage::new(m.w as u32, m.h as u32);
    for (i, v) in m.median.iter().enumerate() {
        let c = if v.is_nan() { 18 } else { (30.0 + m.dark_share[i] * 225.0) as u8 };
        img.put_pixel((i % m.w) as u32, (i / m.w) as u32, Rgb([c, c, c]));
    }
    imageops::resize(&img, TILE_W, (TILE_W as usize * m.h / m.w).max(1) as u32, imageops::FilterType::Triangle)
}

fn slug(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().trim_matches('-').to_string()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("usage: spot_map <out_dir under _pictures> <stride> <shoot_dir>..."));
    let stride: usize = args.next().and_then(|s| s.parse().ok()).expect("usage: spot_map <out_dir> <stride> <shoot_dir>...");
    assert!(out.components().any(|c| c.as_os_str() == "_pictures"), "the output goes under a _pictures folder, never into the repo: {out:?}");
    std::fs::create_dir_all(&out).unwrap();
    let params = Params::default();
    let mut summary = String::new();
    let mut page: Vec<PageGroup> = Vec::new();
    for shoot in args {
        let name = Path::new(&shoot).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| shoot.clone());
        let mut files = Vec::new();
        walk(Path::new(&shoot), &mut files);
        files.sort();
        let files: Vec<&PathBuf> = files.iter().step_by(stride.max(1)).collect();
        let shots: Vec<Shot> = files.par_iter().filter_map(|p| load(p)).collect();
        let head = format!("== {name}: {} CR3s, {} read\n", files.len(), shots.len());
        print!("{head}");
        summary.push_str(&head);
        let mut groups: BTreeMap<(String, i32, i32, u32, u32), Vec<&Shot>> = BTreeMap::new();
        for s in &shots {
            groups.entry(s.key.clone()).or_default().push(s);
        }
        for (key, mut group) in groups {
            group.sort_by(|a, b| a.path.cmp(&b.path));
            let step = group.len().div_ceil(MAX_FRAMES);
            let used: Vec<&Shot> = group.iter().step_by(step.max(1)).copied().collect();
            let label = format!("{} {}mm f/{:.1} {}x{}", key.0, (1.1f64.powi(key.1)).round(), 2f64.powf(key.2 as f64 / 2.0), key.3, key.4);
            if group.len() < params.min_frames {
                continue; // a lone lens/aperture the shoot barely used: nothing to say
            }
            let frames: Vec<Frame> = used.iter().map(|s| Frame { w: s.frame.w, h: s.frame.h, luma: s.frame.luma.clone() }).collect();
            let line = match spot_map(&frames, &params) {
                Err(SpotError::Static(c)) => format!("  [{label}] {} frames: no map: the scene hardly changes ({:.1}%): a series that does not move cannot confirm a spot\n", group.len(), c * 100.0),
                Err(e) => format!("  [{label}] {} frames: no spots shown: {e}\n", group.len()),
                Ok((_, spots)) if spots.is_empty() => format!("  [{label}] {} frames ({} used): no spots\n", group.len(), used.len()),
                Ok((map, spots)) => {
                    let spots: Vec<Spot> = spots.into_iter().take(12).collect();
                    // the sheet: the map, then five frames spread across the group, every spot ringed and numbered the same everywhere
                    let mut tiles = vec![map_picture(&map)];
                    for k in 0..5 {
                        let s = used[(k * (used.len() - 1)) / 4];
                        let jpeg = storylight_ingest::thumbnail_jpeg(&s.path.to_string_lossy(), 1024).ok();
                        if let Some(img) = jpeg.and_then(|j| image::load_from_memory(&j).ok()) {
                            tiles.push(tile(&img.to_rgb8()));
                        }
                    }
                    // the first row (the map and two frames), unringed, for the one page
                    page.push(PageGroup { score: spots.iter().map(|s| s.score).sum(), name: name.clone(), label: label.clone(), spots: spots.clone(), tiles: tiles.iter().take(3).cloned().collect() });
                    for t in tiles.iter_mut() {
                        ring(t, &spots, 1);
                    }
                    let (cols, th) = (3u32, tiles[0].height());
                    let rows = (tiles.len() as u32).div_ceil(cols);
                    let mut sheet = RgbImage::from_pixel(cols * TILE_W, rows * th, Rgb([20, 20, 20]));
                    for (i, t) in tiles.iter().enumerate() {
                        imageops::replace(&mut sheet, t, ((i as u32 % cols) * TILE_W) as i64, ((i as u32 / cols) * th) as i64);
                    }
                    let file = format!("{}__{}.jpg", slug(&name), slug(&label));
                    let _ = sheet.save(out.join(&file));
                    let mut l = format!("  [{label}] {} frames ({} used): {} spot(s), sheet {file}\n", group.len(), used.len(), spots.len());
                    for (i, s) in spots.iter().enumerate() {
                        l.push_str(&format!("      #{}: {:.0}% across, {:.0}% down, {:.1}% darker, about {:.0}% of the width wide\n", i + 1, s.x * 100.0, s.y * 100.0, -s.depth * 100.0, s.radius * 200.0));
                    }
                    l
                }
            };
            print!("{line}");
            summary.push_str(&line);
        }
    }
    // The one page JW answers: the strongest groups, each a row of the map and two frames, every ringed spot numbered across the whole page.
    // Ranked by the strongest spot a group has (not their sum: a busy scene returns many weak blobs), the top rows, the top spots of each.
    page.sort_by(|a, b| b.spots[0].score.total_cmp(&a.spots[0].score));
    page.truncate(PAGE_ROWS);
    if !page.is_empty() {
        let heights: Vec<u32> = page.iter().map(|g| g.tiles.iter().map(|t| t.height()).max().unwrap_or(0)).collect();
        let mut img = RgbImage::from_pixel(3 * TILE_W, heights.iter().sum(), Rgb([20, 20, 20]));
        let mut top = 0u32;
        let mut next = 1usize;
        summary.push_str("\nTHE PAGE (dirty-lens-page.jpg): every ringed spot, numbered across the page. Left tile of each row: how many frames found the pixel darker than its surroundings (bright = most). The other two: frames of the same group with the same rings.\n");
        for (row, g) in page.iter_mut().enumerate() {
            g.spots.truncate(SPOTS_PER_ROW);
            summary.push_str(&format!("  row {}: {} / {}\n", row + 1, g.name, g.label));
            for (i, s) in g.spots.iter().enumerate() {
                summary.push_str(&format!("      {}: {:.0}% across, {:.0}% down, {:.1}% darker, about {:.0}% of the width wide\n", next + i, s.x * 100.0, s.y * 100.0, -s.depth * 100.0, s.radius * 200.0));
            }
            for (c, t) in g.tiles.iter_mut().enumerate() {
                ring(t, &g.spots, next);
                imageops::replace(&mut img, t, (c as u32 * TILE_W) as i64, top as i64);
            }
            top += heights[row];
            next += g.spots.len();
        }
        let _ = img.save_with_format(out.join("dirty-lens-page.jpg"), image::ImageFormat::Jpeg);
    }
    let _ = std::fs::write(out.join("summary.txt"), summary);
}

/// A group with spots, kept for the page: its strength, what it is, and its unringed first row of tiles.
struct PageGroup {
    score: f32,
    name: String,
    label: String,
    spots: Vec<Spot>,
    tiles: Vec<RgbImage>,
}
