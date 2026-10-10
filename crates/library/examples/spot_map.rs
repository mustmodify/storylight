//! #689 step 2, a prototype: a per-shoot map of spots that stay at the same place in the frame while the scene changes
//! (dust or a smudge on the lens, the filter or the sensor).
//!
//! For each folder given (a shoot) the CR3s are grouped by lens, focal length (within 10%) and aperture (within a stop).
//! A group of at least `MIN_FRAMES` whose scene moves enough gets its map: each frame's thumbnail (1024 px, the camera's
//! embedded preview) is turned into a ratio to its own local brightness (so a spot is a depth, not a level), masked to
//! its smooth areas (a spot can only be seen over a smooth sky or wall), and the per-pixel MEDIAN of the ratios over the
//! group is taken: the scene differs from frame to frame and cancels, a spot at the same place does not. Blobs of the
//! median below `DEPTH` are the candidates. Prints one line per group, and for each group that has a candidate writes a
//! picture to `<out>`: a sample frame and the median map side by side with each candidate boxed in red.
//!
//! Reads the files only. Usage: `cargo run -p storylight-library --release --example spot_map -- <out-dir> <dir>...`

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const W_MAX: u32 = 1024;
/// Fewest frames a group needs for a median to mean anything.
const MIN_FRAMES: usize = 8;
/// The median ratio below which a pixel is a candidate: 1.2% darker than its surroundings.
const DEPTH: f32 = 0.012;
/// The deepest and the widest (on the 1024 px frame) a candidate may be.
const MAX_DEPTH: f32 = 0.08;
const MAX_SIZE: usize = 150;
/// Fewest pixels (on the 1024 px frame) a candidate blob has.
const MIN_AREA: usize = 250;
/// The least the scene must change, as the mean difference of the background between two frames over the background
/// itself, for the median to cancel it. A tripod series that does not move (a bracket) is below it.
const MIN_SCENE_CHANGE: f32 = 0.04;
/// Background and texture radii, in pixels of the 1024 px frame.
const R_BACK: usize = 40;
const R_TEXT: usize = 8;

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

/// A box blur of radius `r` (edges clamp), separable, through running sums.
fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let pass = |src: &[f32], horizontal: bool| -> Vec<f32> {
        let (len, lines) = if horizontal { (w, h) } else { (h, w) };
        let at = |line: usize, i: usize| if horizontal { src[line * w + i] } else { src[i * w + line] };
        let mut out = vec![0f32; src.len()];
        for line in 0..lines {
            let mut sum = 0f64;
            let mut count = 0f64;
            let (mut lo, mut hi) = (0usize, 0usize); // window [lo, hi)
            for i in 0..len {
                let want_hi = (i + r + 1).min(len);
                while hi < want_hi {
                    sum += f64::from(at(line, hi));
                    count += 1.0;
                    hi += 1;
                }
                let want_lo = i.saturating_sub(r);
                while lo < want_lo {
                    sum -= f64::from(at(line, lo));
                    count -= 1.0;
                    lo += 1;
                }
                let v = (sum / count) as f32;
                if horizontal {
                    out[line * w + i] = v;
                } else {
                    out[i * w + line] = v;
                }
            }
        }
        out
    };
    pass(&pass(src, true), false)
}

struct Frame {
    luma: Vec<f32>,
}

fn load(path: &str) -> Option<(usize, usize, Frame)> {
    let jpeg = storylight_ingest::thumbnail_jpeg(path, W_MAX).ok()?;
    let rgb = image::load_from_memory(&jpeg).ok()?.to_rgb8();
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    let luma = rgb.pixels().map(|p| 0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])).collect();
    Some((w, h, Frame { luma }))
}

/// Per pixel: the frame's ratio to its own background minus one, and whether the pixel is in a smooth area.
fn ratio_and_smooth(f: &Frame, w: usize, h: usize) -> (Vec<f32>, Vec<bool>, Vec<f32>) {
    let back = box_blur(&f.luma, w, h, R_BACK);
    let ratio: Vec<f32> = f.luma.iter().zip(&back).map(|(l, b)| l / (b + 6.0) - 1.0).collect();
    let fine = box_blur(&f.luma, w, h, 3);
    let diff: Vec<f32> = f.luma.iter().zip(&fine).map(|(l, b)| (l - b).abs()).collect();
    let texture = box_blur(&diff, w, h, R_TEXT);
    let smooth = texture.iter().zip(&back).map(|(t, b)| *t < 2.2 && *b > 25.0).collect();
    (ratio, smooth, back)
}

fn median(v: &mut [f32]) -> f32 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

struct Blob {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    area: usize,
    depth: f32,
}

fn blobs(map: &[f32], w: usize, h: usize) -> Vec<Blob> {
    let mut seen = vec![false; map.len()];
    let mut out = Vec::new();
    for start in 0..map.len() {
        if seen[start] || !(map[start] < -DEPTH) {
            continue;
        }
        let mut stack = vec![start];
        seen[start] = true;
        let (mut x0, mut y0, mut x1, mut y1, mut area, mut depth) = (w, h, 0, 0, 0usize, 0f32);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
            area += 1;
            depth = depth.min(map[i]);
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < w && ny < h {
                    let j = ny * w + nx;
                    if !seen[j] && map[j] < -DEPTH {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        // A spot is a compact, roundish, shallow patch: not the whole sky, and not a deep dark thing the scene keeps in one
        // place (a tree line, a horizon). Dust and smudges on glass are 1% to 8% deep and under about 150 px on this frame.
        let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
        let fill = area as f32 / (bw * bh) as f32;
        let round = bw.max(bh) as f32 / bw.min(bh) as f32;
        if area >= MIN_AREA && -depth <= MAX_DEPTH && bw.max(bh) <= MAX_SIZE && fill >= 0.45 && round <= 2.2 {
            out.push(Blob { x0, y0, x1, y1, area, depth });
        }
    }
    out
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out_dir = PathBuf::from(args.next().expect("usage: spot_map <out-dir> <dir>..."));
    std::fs::create_dir_all(&out_dir).unwrap();
    for dir in args {
        let mut files = Vec::new();
        walk(Path::new(&dir), &mut files);
        files.sort();
        // group by lens, focal length (10% bands) and aperture (one-stop bands)
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for p in &files {
            let path = p.to_string_lossy().into_owned();
            let Some(f) = storylight_ingest::capture::read_exif(p) else { continue };
            let band = |v: f32, step: f32| if v > 0.0 { (v.ln() / step.ln()).round() as i32 } else { 0 };
            let key = format!(
                "{} {:.0}mm f/{:.1}|{}|{}",
                f.lens.clone().unwrap_or_default(),
                f.focal_mm.unwrap_or(0.0),
                f.aperture.unwrap_or(0.0),
                band(f.focal_mm.unwrap_or(0.0), 1.1),
                band(f.aperture.unwrap_or(0.0), 1.41)
            );
            groups.entry(key).or_default().push(path);
        }
        let shoot = Path::new(&dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        for (key, paths) in &groups {
            let label = key.split('|').next().unwrap_or("");
            if paths.len() < MIN_FRAMES {
                println!("{shoot} | {label} | {} frames: too few", paths.len());
                continue;
            }
            // load, keeping the frames of the commonest size
            let mut loaded: Vec<(usize, usize, Frame, String)> = paths.iter().filter_map(|p| load(p).map(|(w, h, f)| (w, h, f, p.clone()))).collect();
            let mut sizes: BTreeMap<(usize, usize), usize> = BTreeMap::new();
            for (w, h, ..) in &loaded {
                *sizes.entry((*w, *h)).or_default() += 1;
            }
            let Some((&(w, h), _)) = sizes.iter().max_by_key(|(_, n)| **n) else { continue };
            loaded.retain(|(fw, fh, ..)| (*fw, *fh) == (w, h));
            if loaded.len() < MIN_FRAMES {
                println!("{shoot} | {label} | {} frames of one size: too few", loaded.len());
                continue;
            }
            let per: Vec<(Vec<f32>, Vec<bool>, Vec<f32>)> = loaded.iter().map(|(_, _, f, _)| ratio_and_smooth(f, w, h)).collect();
            // does the scene move? the background of consecutive frames, in time order of the files
            let mut changes: Vec<f32> = per
                .windows(2)
                .map(|p| {
                    let (a, b) = (&p[0].2, &p[1].2);
                    let d: f32 = a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>();
                    let m: f32 = a.iter().sum::<f32>().max(1.0);
                    d / m
                })
                .collect();
            let change = median(&mut changes);
            if change < MIN_SCENE_CHANGE {
                println!("{shoot} | {label} | {} frames: the scene hardly moves ({change:.3}), a spot cannot be told from it", loaded.len());
                continue;
            }
            // the per-pixel median over the frames where the pixel is smooth
            let mut map = vec![f32::NAN; w * h];
            let need = (loaded.len() * 6 / 10).max(5);
            let mut vals: Vec<f32> = Vec::with_capacity(loaded.len());
            for i in 0..w * h {
                vals.clear();
                for (ratio, smooth, _) in &per {
                    if smooth[i] {
                        vals.push(ratio[i]);
                    }
                }
                if vals.len() >= need {
                    map[i] = median(&mut vals);
                }
            }
            // a little smoothing of the map before thresholding: the noise of the previews' JPEG blocks
            let filled: Vec<f32> = map.iter().map(|v| if v.is_nan() { 0.0 } else { *v }).collect();
            let smoothed = box_blur(&filled, w, h, 4);
            let map: Vec<f32> = smoothed.iter().zip(&map).map(|(s, m)| if m.is_nan() { 0.0 } else { *s }).collect();
            let found = blobs(&map, w, h);
            let shown: Vec<&Blob> = found.iter().collect();
            println!(
                "{shoot} | {label} | {} frames, scene change {change:.3}: {} candidate spot(s){}",
                loaded.len(),
                shown.len(),
                shown
                    .iter()
                    .map(|b| format!(
                        " [{:.0}% across, {:.0}% down, {} px wide, {:.1}% deep]",
                        (b.x0 + b.x1) as f32 / 2.0 / w as f32 * 100.0,
                        (b.y0 + b.y1) as f32 / 2.0 / h as f32 * 100.0,
                        b.x1 - b.x0 + 1,
                        -b.depth * 100.0
                    ))
                    .collect::<String>()
            );
            if shown.is_empty() {
                continue;
            }
            // the picture: the middle frame, and the median map (grey 128 = nothing, darker = a dark spot), each spot boxed
            let mut img = image::RgbImage::new(w as u32 * 2, h as u32);
            let mid = &loaded[loaded.len() / 2].2.luma;
            for y in 0..h {
                for x in 0..w {
                    let l = mid[y * w + x].clamp(0.0, 255.0) as u8;
                    img.put_pixel(x as u32, y as u32, image::Rgb([l, l, l]));
                    let m = (128.0 + map[y * w + x] * 2500.0).clamp(0.0, 255.0) as u8;
                    img.put_pixel((x + w) as u32, y as u32, image::Rgb([m, m, m]));
                }
            }
            for b in &shown {
                for off in [0, w] {
                    for x in b.x0.saturating_sub(4)..=(b.x1 + 4).min(w - 1) {
                        for y in [b.y0.saturating_sub(4), (b.y1 + 4).min(h - 1)] {
                            img.put_pixel((x + off) as u32, y as u32, image::Rgb([255, 40, 40]));
                        }
                    }
                    for y in b.y0.saturating_sub(4)..=(b.y1 + 4).min(h - 1) {
                        for x in [b.x0.saturating_sub(4), (b.x1 + 4).min(w - 1)] {
                            img.put_pixel((x + off) as u32, y as u32, image::Rgb([255, 40, 40]));
                        }
                    }
                }
            }
            let name: String = format!("{shoot}_{label}").chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            let file = out_dir.join(format!("{name}.png"));
            img.save(&file).unwrap();
            println!("    picture: {}", file.display());
        }
    }
}
