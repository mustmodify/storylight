//! Pictures of one slider across a list of values, from a real raw, for
//! judging how strong the slider should be. `slider_strips` is `#[ignore]`d:
//!
//! ```text
//! cargo test -p storylight-pipeline slider_strips -- --ignored --nocapture
//! ```
//!
//! It writes one PNG per value and one contact strip with the value printed
//! above each tile, plus `stats.txt` (mean, 5th and 95th percentile of the
//! displayed brightness), into `STORYLIGHT_STRIP_DIR` (default
//! `<repo>/target/slider-strips/<slider>/<label>/`). A missing GPU or raw fails
//! the run. Environment:
//!
//! - `STORYLIGHT_STRIP_LABEL`: the last folder, e.g. `before` / `after` (default `run`).
//! - `STORYLIGHT_STRIP_SLIDER`: which slider (default `contrast`; see the table in the test).
//! - `STORYLIGHT_STRIP_VALUES`: comma-separated values replacing the slider's list.
//! - `STORYLIGHT_STRIP_RAW`: the raw (default `live-tests/_T1A8048.CR3`, see live-tests/README.md).
//! - `STORYLIGHT_STRIP_DUMP`: a file to write the linear source to (see `dump_source`), so a
//!   change to a slider can be tried on the CPU before it is written in the shader.
//! - `STORYLIGHT_STRIP_WIDTH`: how wide the source is made, in px (default 1200; a raw's
//!   working image in the app is 4096 px wide for an R5).
//! - `STORYLIGHT_STRIP_SHOWN`: how wide the picture is drawn, in px (default: as wide as the
//!   source, which is 1:1). Smaller draws it minified, as in an easel smaller than the photo:
//!   4096 drawn at 1366 is a fit view of an R5 raw.
//!
//! What the pictures show: the real display shader (`display_pipeline`), the
//! default look on as a raw gets it, over the CPU half-resolution demosaic
//! through the camera's Adobe Standard profile (the camera's matrix when that
//! is not installed), shrunk in linear light and turned upright, with the
//! source's whole mip chain as in the app (so Texture, Clarity, Dehaze's local
//! share and Encrisp all show). What they leave out: the full-resolution
//! window, noise reduction, capture sharpening, crop and straighten, and the
//! app's own scaling to the window (unless `STORYLIGHT_STRIP_SHOWN` is set).

use super::*;
use std::path::PathBuf;

/// A raw as Develop first shows it, shrunk for a quick render.
struct Source {
    rgb: Vec<[f32; 3]>,
    w: u32,
    h: u32,
    /// Which profile it went through, for the log.
    profile: String,
}

/// Average `rgb` (`w`×`h`, linear) down to `to_w` wide, keeping the aspect.
fn shrink(rgb: &[f32], w: u32, h: u32, to_w: u32) -> (Vec<[f32; 3]>, u32, u32) {
    let to_w = to_w.clamp(1, w);
    let to_h = ((h as u64 * to_w as u64 + w as u64 / 2) / w as u64).max(1) as u32;
    // Source rows or columns `o` of `to` cover: floor to ceil of their span.
    let span = |o: u32, to: u32, n: u32| {
        let lo = (o as u64 * n as u64 / to as u64) as usize;
        let hi = ((o as u64 + 1) * n as u64).div_ceil(to as u64).min(n as u64) as usize;
        lo..hi
    };
    let mut out = Vec::with_capacity((to_w * to_h) as usize);
    for oy in 0..to_h {
        let rows = span(oy, to_h, h);
        for ox in 0..to_w {
            let cols = span(ox, to_w, w);
            let mut sum = [0.0f64; 3];
            for y in rows.clone() {
                for x in cols.clone() {
                    let i = (y * w as usize + x) * 3;
                    for c in 0..3 {
                        sum[c] += rgb[i + c] as f64;
                    }
                }
            }
            let n = (rows.len() * cols.len()) as f64;
            out.push([(sum[0] / n) as f32, (sum[1] / n) as f32, (sum[2] / n) as f32]);
        }
    }
    (out, to_w, to_h)
}

/// The picture as an EXIF `orientation` (1..8) says to show it, the same
/// mapping the display shader's orientation swizzle makes.
fn upright(px: &[[f32; 3]], w: u32, h: u32, orientation: u32) -> (Vec<[f32; 3]>, u32, u32) {
    let (ow, oh) = if (5..=8).contains(&orientation) { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(px.len());
    for oy in 0..oh {
        for ox in 0..ow {
            let (sx, sy) = match orientation {
                2 => (w - 1 - ox, oy),
                3 => (w - 1 - ox, h - 1 - oy),
                4 => (ox, h - 1 - oy),
                5 => (oy, ox),
                6 => (oy, h - 1 - ox),
                7 => (w - 1 - oy, h - 1 - ox),
                8 => (w - 1 - oy, ox),
                _ => (ox, oy),
            };
            out.push(px[(sy * w + sx) as usize]);
        }
    }
    (out, ow, oh)
}

fn load_source(path: &Path, width: u32) -> Result<Source> {
    // The app's own decode, which leaves the ISO on the raw for the baseline exposure by ISO (#544).
    let (raw, _) = rawread::decode_chunked(path, &CancelFlag::default())?;
    if raw.cpp != 1 {
        return Err(anyhow!("{} is not a Bayer raw", path.display()));
    }
    // As `load_image` picks it: Adobe Standard when installed for this camera.
    let model = format!("{} {}", raw.clean_make, raw.clean_model);
    let adobe = dcp::for_camera(&model)
        .get(color::DEFAULT_PROFILE)
        .and_then(|p| dcp::read(p).ok())
        .and_then(|d| color::ColorProfile::from_dcp_for_light(&d, color::daylight_weight(&raw)));
    let (profile, name) = match adobe {
        Some(p) => (p, color::DEFAULT_PROFILE.to_string()),
        None => (color::camera_neutral(&raw), "the camera's matrix".to_string()),
    };
    let (full, fw, fh) = demosaic_half_with(&raw, &profile)?;
    let (small, sw, sh) = shrink(&full, fw, fh, width);
    let (rgb, w, h) = upright(&small, sw, sh, exif_orientation(path).unwrap_or(1));
    Ok(Source { rgb, w, h, profile: name })
}

/// Write the source as the strips render it, for trying a change on the CPU
/// first: two little-endian u32 (width, height), then width×height×3 little-endian
/// f32 (linear RGB, row by row, upright).
fn dump_source(src: &Source, path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut bytes = Vec::with_capacity(8 + src.rgb.len() * 12);
    bytes.extend_from_slice(&src.w.to_le_bytes());
    bytes.extend_from_slice(&src.h.to_le_bytes());
    for px in &src.rgb {
        for c in px {
            bytes.extend_from_slice(&c.to_le_bytes());
        }
    }
    std::fs::write(path, bytes)
}

/// Display brightness of an 8-bit pixel (Rec. 709 weights on the encoded values).
fn display_luma(p: [u8; 3]) -> f32 {
    0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
}

/// Mean and the 5th and 95th percentile of the displayed brightness, 0..255.
fn luma_stats(rgb8: &[u8]) -> (f32, f32, f32) {
    let mut bins = [0u64; 256];
    let mut sum = 0.0f64;
    for p in rgb8.chunks_exact(3) {
        let l = display_luma([p[0], p[1], p[2]]);
        sum += l as f64;
        bins[(l.round() as usize).min(255)] += 1;
    }
    let n = (rgb8.len() / 3) as u64;
    let percentile = |percent: u64| {
        let want = (n * percent).div_ceil(100).max(1);
        let mut seen = 0;
        for (v, c) in bins.iter().enumerate() {
            seen += c;
            if seen >= want {
                return v as f32;
            }
        }
        255.0
    };
    ((sum / n as f64) as f32, percentile(5), percentile(95))
}

/// 5×7 glyphs for `-`, `+` and the digits, one byte a row with the leftmost
/// pixel in bit 4 (the same font display.wgsl draws the zoom labels with).
const GLYPHS: [[u8; 7]; 12] = [
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
    [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
    [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
    [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
    [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
];

/// `text` (digits, `-`, `+`) in white at (`x`, `y`), `scale` px per font pixel.
fn draw_text(img: &mut image::RgbImage, x: u32, y: u32, scale: u32, text: &str) {
    for (i, ch) in text.chars().enumerate() {
        let glyph = match ch {
            '0'..='9' => GLYPHS[ch as usize - '0' as usize],
            '-' => GLYPHS[10],
            _ => GLYPHS[11],
        };
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..5u32 {
                if bits >> (4 - col) & 1 == 1 {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let (px, py) = (x + i as u32 * 6 * scale + col * scale + dx, y + row as u32 * scale + dy);
                            if px < img.width() && py < img.height() {
                                img.put_pixel(px, py, image::Rgb([255, 255, 255]));
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A slider value as the UI shows it: -1..1 as -100..100.
fn value_label(value: f32) -> String {
    match (value * 100.0).round() as i32 {
        0 => "0".to_string(),
        v => format!("{v:+}"),
    }
}

/// Render `src` (with its mip chain) drawn `shown_w` px wide, once per value of
/// the Params float `index` (with `companions` set on every picture), write
/// `<slider>_<value>.png` per value and `<slider>_strip.png` into `dir`, and
/// return the lines of `stats.txt`.
#[allow(clippy::too_many_arguments)]
fn write_slider_strips(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    src: &Source,
    shown_w: u32,
    slider: &str,
    index: usize,
    companions: &[(usize, f32)],
    values: &[f32],
    dir: &Path,
) -> Result<Vec<String>> {
    std::fs::create_dir_all(dir)?;
    let shown_h = ((src.h as u64 * shown_w as u64 + src.w as u64 / 2) / src.w as u64).max(1) as u32;
    let (tile_w, gap, band) = (600u32, 6u32, 44u32);
    let tile_h = (shown_h as u64 * tile_w as u64 / shown_w as u64) as u32;
    let mut strip = image::RgbImage::from_pixel(
        values.len() as u32 * (tile_w + gap) - gap,
        band + tile_h,
        image::Rgb([24, 24, 24]),
    );
    let mut stats = Vec::new();
    for (n, &value) in values.iter().enumerate() {
        let mut set = companions.to_vec();
        set.push((index, value));
        // The default look is on (geom.w bit 5), as it is for a raw in the app.
        let levels = mip_count_for(src.w, src.h);
        let linear =
            render_rgb_shown(device, queue, &src.rgb, src.w, src.h, (shown_w, shown_h), levels, [0.0; 4], 1 << 5, &set);
        let rgb8: Vec<u8> = linear
            .iter()
            .flat_map(|p| p.map(|c| (base_tone::srgb_encode(c) * 255.0).round() as u8))
            .collect();
        let (mean, p5, p95) = luma_stats(&rgb8);
        let label = value_label(value);
        stats.push(format!("{slider} {label:>5}: mean {mean:6.1}  p5 {p5:5.0}  p95 {p95:5.0}  spread {:4.0}", p95 - p5));

        let tile = image::RgbImage::from_raw(shown_w, shown_h, rgb8).ok_or_else(|| anyhow!("pixel buffer size"))?;
        let file = format!("{slider}_{:+04}.png", (value * 100.0).round() as i32);
        tile.save(dir.join(file))?;
        let small = image::imageops::resize(&tile, tile_w, tile_h, image::imageops::FilterType::Triangle);
        let x = n as u32 * (tile_w + gap);
        image::imageops::overlay(&mut strip, &small, x as i64, band as i64);
        draw_text(&mut strip, x + 8, 8, 4, &label);
    }
    strip.save(dir.join(format!("{slider}_strip.png")))?;
    std::fs::write(dir.join("stats.txt"), stats.join("\n") + "\n")?;
    Ok(stats)
}

/// Shrinking averages, the orientations turn the picture the way the shader
/// does, and the brightness numbers are what a plain ramp should give.
#[test]
fn strip_helpers_shrink_turn_and_measure() {
    let mut wrong = Vec::new();

    // A 4×2 picture shrunk to 2 wide: each output pixel is the mean of a 2×2 block.
    let src: Vec<f32> = (0..8).flat_map(|i| [i as f32; 3]).collect();
    let (small, w, h) = shrink(&src, 4, 2, 2);
    if (w, h) != (2, 1) || small != vec![[2.5; 3], [4.5; 3]] {
        wrong.push(format!("shrink: {w}×{h} {small:?}"));
    }

    // A 3×2 picture (0 1 2 / 3 4 5) shown as each EXIF orientation says. 1 is
    // untouched; 5 to 8 turn it, so it becomes 2×3: 6 is 90° clockwise (the old
    // top-left corner lands top-right), 5 and 7 mirror it across a diagonal, 8
    // is 90° anticlockwise. The table lists the first row of each result.
    let px: Vec<[f32; 3]> = (0..6).map(|i| [i as f32; 3]).collect();
    let mut turns = Vec::new();
    if upright(&px, 3, 2, 1).0 != px {
        turns.push("1: changed the picture".to_string());
    }
    for (orientation, first_row) in [(5, [0.0, 3.0]), (6, [3.0, 0.0]), (7, [5.0, 2.0]), (8, [2.0, 5.0])] {
        let (turned, w, h) = upright(&px, 3, 2, orientation);
        let got: Vec<f32> = turned[..2].iter().map(|p| p[0]).collect();
        if (w, h) != (2, 3) || got != first_row {
            turns.push(format!("{orientation}: {w}×{h} first row {got:?}"));
        }
    }
    if !turns.is_empty() {
        wrong.push(format!("upright: {turns:?}"));
    }

    // 100 grey pixels 0..99: mean 49.5, 5th percentile 4, 95th 94.
    let ramp: Vec<u8> = (0..100u8).flat_map(|v| [v; 3]).collect();
    let (mean, p5, p95) = luma_stats(&ramp);
    if (mean - 49.5).abs() > 0.1 || (p5, p95) != (4.0, 94.0) {
        wrong.push(format!("luma_stats: mean {mean} p5 {p5} p95 {p95}"));
    }
    let labels = (value_label(-1.0), value_label(0.0), value_label(0.5));
    if labels != ("-100".to_string(), "0".to_string(), "+50".to_string()) {
        wrong.push(format!("value_label: {labels:?}"));
    }
    assert!(wrong.is_empty(), "strip helpers: {}", wrong.join("; "));
}

/// The pictures for one slider; see the module comment for how to run it.
#[test]
#[ignore = "writes pictures from a real raw: cargo test -p storylight-pipeline slider_strips -- --ignored --nocapture"]
fn slider_strips() {
    // Asked for by hand, so a missing GPU or raw fails the run instead of
    // leaving the last run's pictures to be taken for this one's.
    let (device, queue) = gpu_device().expect("no DX12 adapter");
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let raw = std::env::var_os("STORYLIGHT_STRIP_RAW")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("live-tests").join("_T1A8048.CR3"));
    assert!(raw.exists(), "no raw at {} (set STORYLIGHT_STRIP_RAW)", raw.display());
    // The sliders there are strips for: the Params float and the values (the
    // UI's -100..100 as -1..1). A slider that needs companion floats set (a
    // vignette's midpoint and feather) lists them in the second field.
    let slider = std::env::var("STORYLIGHT_STRIP_SLIDER").unwrap_or_else(|_| "contrast".to_string());
    let (index, companions, mut values): (usize, Vec<(usize, f32)>, Vec<f32>) = match slider.as_str() {
        // Exposure is in stops, not the UI's -1..1: the values are the stops themselves.
        "exposure" => (P_EXPOSURE, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "contrast" => (P_CONTRAST, vec![], vec![-1.0, -0.75, -0.5, -0.25, 0.0, 0.5, 1.0]),
        "dehaze" => (P_DEHAZE, vec![], vec![-1.0, -0.5, 0.0, 0.25, 0.5, 0.75, 1.0]),
        "highlights" => (P_HIGHLIGHTS, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "whites" => (P_WHITES, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "texture" => (P_TEXTURE, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "clarity" => (P_CLARITY, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "encrisp" => (P_ENCRISP, vec![], vec![-1.0, -0.5, 0.0, 0.25, 0.5, 1.0]),
        "temp" => (P_TEMP, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "tint" => (P_TINT, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "saturation" => (P_SATURATION, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "vibrance" => (P_VIBRANCE, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "highlights" => (P_HIGHLIGHTS, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "shadows" => (P_SHADOWS, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "whites" => (P_WHITES, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "blacks" => (P_BLACKS, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "curve_highlights" => (P_CURVE_HIGHLIGHTS, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "curve_lights" => (P_CURVE_LIGHTS, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "curve_darks" => (P_CURVE_DARKS, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "curve_shadows" => (P_CURVE_SHADOWS, vec![], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        // The vignette rows set the other floats of their group to the UI's defaults
        // (midpoint and feather 50) and the slider being looked at needs the
        // group's amount on: -100 shading.
        "vignette" => (P_VIGNETTE_AMOUNT, vec![(P_VIGNETTE_MIDPOINT, 0.5), (P_VIGNETTE_FEATHER, 0.5)], vec![-1.0, -0.5, 0.0, 0.5, 1.0]),
        "vignette_midpoint" => (P_VIGNETTE_MIDPOINT, vec![(P_VIGNETTE_AMOUNT, -1.0), (P_VIGNETTE_FEATHER, 0.5)], vec![0.0, 0.25, 0.5, 0.75, 1.0]),
        "vignette_feather" => (P_VIGNETTE_FEATHER, vec![(P_VIGNETTE_AMOUNT, -1.0), (P_VIGNETTE_MIDPOINT, 0.5)], vec![0.0, 0.25, 0.5, 0.75, 1.0]),
        "vignette_roundness" => (
            P_VIGNETTE_ROUNDNESS,
            vec![(P_VIGNETTE_AMOUNT, -1.0), (P_VIGNETTE_MIDPOINT, 0.5), (P_VIGNETTE_FEATHER, 0.5)],
            vec![-1.0, -0.5, 0.0, 0.5, 1.0],
        ),
        other => panic!("no strip is set up for the slider {other:?}: add it to the table in slider_strips"),
    };
    if let Ok(list) = std::env::var("STORYLIGHT_STRIP_VALUES") {
        values = list
            .split(',')
            .map(|v| v.trim().parse().expect("STORYLIGHT_STRIP_VALUES: comma-separated numbers"))
            .collect();
    }
    let label = std::env::var("STORYLIGHT_STRIP_LABEL").unwrap_or_else(|_| "run".to_string());
    let dir = match std::env::var_os("STORYLIGHT_STRIP_DIR") {
        Some(d) => PathBuf::from(d),
        None => manifest.join("..").join("..").join("target").join("slider-strips").join(&slider).join(&label),
    };

    let width = std::env::var("STORYLIGHT_STRIP_WIDTH").map_or(1200, |v| v.trim().parse().expect("STORYLIGHT_STRIP_WIDTH: px"));
    let src = load_source(&raw, width).expect("load the raw");
    let shown_w = std::env::var("STORYLIGHT_STRIP_SHOWN").map_or(src.w, |v| v.trim().parse().expect("STORYLIGHT_STRIP_SHOWN: px"));
    eprintln!("{}: {}×{} through {}, drawn {} px wide", raw.display(), src.w, src.h, src.profile, shown_w);
    if let Some(path) = std::env::var_os("STORYLIGHT_STRIP_DUMP") {
        dump_source(&src, Path::new(&path)).expect("write the source dump");
        eprintln!("source dumped to {}", Path::new(&path).display());
    }
    let stats =
        write_slider_strips(&device, &queue, &src, shown_w, &slider, index, &companions, &values, &dir).expect("write the strips");
    let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
    eprintln!("pictures in {}", dir.display());
    for line in &stats {
        eprintln!("{line}");
    }
    assert_eq!(stats.len(), values.len());
    assert!(dir.join(format!("{slider}_strip.png")).exists());
}

/// Texture samples for #823: each raw of a list drawn at Texture values side by side, as a 1:1 crop of the 4096 px working image and
/// as the whole frame at fit, into `STORYLIGHT_TEX_DIR/<label>/`. `STORYLIGHT_TEX_LIST` is a text file, one line a photo:
/// `label|path of the raw|centre x of the crop|centre y` (the centre as a 0..1 fraction of the picture, upright; `#` starts a comment).
/// `STORYLIGHT_STRIP_VALUES` replaces the values (default `0,1,1.5,2`: nothing, Lightroom's +100, halfway, the top).
#[test]
#[ignore = "writes pictures from real raws: see texture_samples in slider_strips.rs"]
fn texture_samples() {
    let (device, queue) = gpu_device().expect("no DX12 adapter");
    let list = std::fs::read_to_string(std::env::var("STORYLIGHT_TEX_LIST").expect("STORYLIGHT_TEX_LIST")).expect("read the list");
    let out = PathBuf::from(std::env::var("STORYLIGHT_TEX_DIR").expect("STORYLIGHT_TEX_DIR"));
    let values: Vec<f32> = std::env::var("STORYLIGHT_STRIP_VALUES")
        .unwrap_or_else(|_| "0,1,1.5,2".to_string())
        .split(',')
        .map(|v| v.trim().parse().expect("STORYLIGHT_STRIP_VALUES: numbers"))
        .collect();
    // the pictures' sizes: the whole frame at fit (default 1366 px wide) and the 1:1 crop (1200 x 800), each replaceable: a page that is shown at
    // 560-600 px wants them at 2-3 times that, so opening one in a tab shows real pixels (#749)
    let env_px = |k: &str, d: u32| std::env::var(k).ok().map_or(d, |v| v.trim().parse().unwrap_or_else(|_| panic!("{k}: px")));
    let (crop_w, crop_h, fit_w) = (env_px("STORYLIGHT_TEX_CROPW", 1200), env_px("STORYLIGHT_TEX_CROPH", 800), env_px("STORYLIGHT_TEX_FIT", 1366));
    for line in list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let parts: Vec<&str> = line.split('|').collect();
        assert!(parts.len() == 4, "label|raw|cx|cy: {line}");
        let (label, raw) = (parts[0], Path::new(parts[1]));
        let (cx, cy): (f32, f32) = (parts[2].parse().expect("cx"), parts[3].parse().expect("cy"));
        let src = load_source(raw, 4096).unwrap_or_else(|e| panic!("{}: {e}", raw.display()));
        let dir = out.join(label);
        std::fs::create_dir_all(&dir).unwrap();
        let levels = mip_count_for(src.w, src.h);
        let encode = |linear: &[[f32; 3]]| -> Vec<u8> {
            linear.iter().flat_map(|p| p.map(|c| (base_tone::srgb_encode(c) * 255.0).round() as u8)).collect()
        };
        let fit_h = ((src.h as u64 * fit_w as u64 + src.w as u64 / 2) / src.w as u64) as u32;
        for &v in &values {
            let tag = format!("{:+04}", (v * 100.0).round() as i32);
            // 1:1: the picture at its own width, then the crop of it
            let full = render_rgb_shown(&device, &queue, &src.rgb, src.w, src.h, (src.w, src.h), levels, [0.0; 4], 1 << 5, &[(P_TEXTURE, v)]);
            let rgb8 = encode(&full);
            let img = image::RgbImage::from_raw(src.w, src.h, rgb8).expect("pixels");
            let (cw, ch) = (crop_w.min(src.w), crop_h.min(src.h));
            let x0 = ((cx * src.w as f32) as i64 - cw as i64 / 2).clamp(0, (src.w - cw) as i64) as u32;
            let y0 = ((cy * src.h as f32) as i64 - ch as i64 / 2).clamp(0, (src.h - ch) as i64) as u32;
            image::imageops::crop_imm(&img, x0, y0, cw, ch).to_image().save(dir.join(format!("crop_{tag}.png"))).unwrap();
            // fit: drawn minified, as in an easel smaller than the photo
            let fit = render_rgb_shown(&device, &queue, &src.rgb, src.w, src.h, (fit_w, fit_h), levels, [0.0; 4], 1 << 5, &[(P_TEXTURE, v)]);
            image::RgbImage::from_raw(fit_w, fit_h, encode(&fit)).expect("pixels").save(dir.join(format!("fit_{tag}.png"))).unwrap();
        }
        eprintln!("{label}: {}x{} done", src.w, src.h);
    }
}

/// #924 step 1a (measure only): which raws of a list have a hazy part and a clear part? Per raw, the dark channel (the minimum of R, G, B over a
/// 9x9 patch, display-encoded) at its median over the top, middle and bottom third and the left and right half; a thumbnail beside it.
/// `STORYLIGHT_ENC_LIST` a text file of raw paths, `STORYLIGHT_ENC_DIR` the output folder (outside the repo). Does nothing without them.
#[test]
fn encrisp_scan() {
    let (Some(list), Some(dir)) = (std::env::var_os("STORYLIGHT_ENC_LIST"), std::env::var_os("STORYLIGHT_ENC_DIR")) else { return };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(dir.join("thumbs")).unwrap();
    let mut tsv = String::from("n\tfile\ttop\tmid\tbottom\tleft\tright\tvert_gap\thoriz_gap\n");
    for (n, line) in std::fs::read_to_string(list).unwrap().lines().map(str::trim).filter(|l| !l.is_empty()).enumerate() {
        let Ok(src) = load_source(Path::new(line), 320) else { continue };
        let (w, h) = (src.w as usize, src.h as usize);
        let enc = |v: f32| base_tone::srgb_encode(v.max(0.0));
        let min_ch: Vec<f32> = src.rgb.iter().map(|p| p[0].min(p[1]).min(p[2])).collect();
        // 9x9 patch minimum, separable
        let r = 4usize;
        let mut tmp = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                tmp[y * w + x] = (x.saturating_sub(r)..=(x + r).min(w - 1)).map(|i| min_ch[y * w + i]).fold(f32::MAX, f32::min);
            }
        }
        let mut dark = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                dark[y * w + x] = enc((y.saturating_sub(r)..=(y + r).min(h - 1)).map(|j| tmp[j * w + x]).fold(f32::MAX, f32::min));
            }
        }
        let med = |x0: usize, x1: usize, y0: usize, y1: usize| {
            let mut v: Vec<f32> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| dark[y * w + x]).collect();
            v.sort_by(|a, b| a.total_cmp(b));
            v[v.len() / 2]
        };
        let (t, m, b) = (med(0, w, 0, h / 3), med(0, w, h / 3, 2 * h / 3), med(0, w, 2 * h / 3, h));
        let (l, rr) = (med(0, w / 2, 0, h), med(w / 2, w, 0, h));
        let name = Path::new(line).file_stem().unwrap().to_string_lossy().to_string();
        tsv += &format!("{n}\t{name}\t{t:.3}\t{m:.3}\t{b:.3}\t{l:.3}\t{rr:.3}\t{:.3}\t{:.3}\n", (t - b).abs(), (l - rr).abs());
        let rgb8: Vec<u8> = src.rgb.iter().flat_map(|p| p.map(|c| (enc(c) * 255.0).round() as u8)).collect();
        image::RgbImage::from_raw(w as u32, h as u32, rgb8).unwrap().save(dir.join("thumbs").join(format!("{n:03}.jpg"))).unwrap();
    }
    std::fs::write(dir.join("scan.tsv"), tsv).unwrap();
}

/// #924 step 1b (measure only): per region of a raw, how far does Encrisp and Dehaze open the spread? `STORYLIGHT_ENC_REGIONS` is a text file, one line a
/// photo: `raw path|label=x0,y0,x1,y1|label=...` (fractions of the upright picture). Each is drawn through the real display shader (as `slider_strips`)
/// with Encrisp 0, +50, +100 and Dehaze +50, +100; per region the display-luma p10, p90 and their spread, the spread ratio against the untouched render,
/// the mean, and the median of the source's own darkest channel. Numbers to `halves.txt`, a 600 px tile of each render beside it, in `STORYLIGHT_ENC_DIR`.
#[test]
fn encrisp_halves() {
    let (Some(spec), Some(dir)) = (std::env::var_os("STORYLIGHT_ENC_REGIONS"), std::env::var_os("STORYLIGHT_ENC_DIR")) else { return };
    let (device, queue) = gpu_device().expect("no DX12 adapter");
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(dir.join("tiles")).unwrap();
    let mut out = String::new();
    let runs: [(&str, usize, f32); 5] = [("base", P_ENCRISP, 0.0), ("encrisp+50", P_ENCRISP, 0.5), ("encrisp+100", P_ENCRISP, 1.0), ("dehaze+50", P_DEHAZE, 0.5), ("dehaze+100", P_DEHAZE, 1.0)];
    for (n, line) in std::fs::read_to_string(spec).unwrap().lines().map(str::trim).filter(|l| !l.is_empty()).enumerate() {
        let mut parts = line.split('|');
        let path = parts.next().unwrap();
        let regions: Vec<(String, [f32; 4])> = parts
            .map(|r| {
                let (label, v) = r.split_once('=').unwrap();
                let v: Vec<f32> = v.split(',').map(|x| x.parse().unwrap()).collect();
                (label.to_string(), [v[0], v[1], v[2], v[3]])
            })
            .collect();
        let src = load_source(Path::new(path), 1200).expect("load");
        let (w, h) = (src.w as usize, src.h as usize);
        let enc = |v: f32| base_tone::srgb_encode(v.max(0.0));
        let rect = |r: [f32; 4]| ((r[0] * w as f32) as usize, (r[1] * h as f32) as usize, ((r[2] * w as f32) as usize).min(w), ((r[3] * h as f32) as usize).min(h));
        let pct = |v: &mut Vec<f32>, q: f32| {
            v.sort_by(|a, b| a.total_cmp(b));
            v[((v.len() - 1) as f32 * q) as usize]
        };
        out += &format!("# {n:02} {}\n", Path::new(path).file_stem().unwrap().to_string_lossy());
        for (label, r) in &regions {
            let (x0, y0, x1, y1) = rect(*r);
            let mut dk: Vec<f32> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| enc(src.rgb[y * w + x].iter().cloned().fold(f32::MAX, f32::min))).collect();
            out += &format!("{label}: source darkest channel median {:.3}\n", pct(&mut dk, 0.5));
        }
        let mut base: Vec<f32> = vec![0.0; regions.len()];
        for (rn, (name, idx, value)) in runs.iter().enumerate() {
            let levels = mip_count_for(src.w, src.h);
            let linear = render_rgb_shown(&device, &queue, &src.rgb, src.w, src.h, (src.w, src.h), levels, [0.0; 4], 1 << 5, &[(*idx, *value)]);
            let luma: Vec<f32> = linear.iter().map(|p| enc(0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2])).collect();
            for (ri, (label, r)) in regions.iter().enumerate() {
                let (x0, y0, x1, y1) = rect(*r);
                let lumas = &luma;
                let mut v: Vec<f32> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| lumas[y * w + x])).collect();
                let mean = v.iter().sum::<f32>() / v.len() as f32;
                let (p10, p90) = (pct(&mut v, 0.1), pct(&mut v, 0.9));
                let spread = p90 - p10;
                if rn == 0 {
                    base[ri] = spread;
                }
                out += &format!("{n:02} {label:>8} {name:>12}: p10 {p10:.3} p90 {p90:.3} spread {spread:.3} x{:.2} mean {mean:.3}\n", spread / base[ri].max(1e-6));
            }
            let rgb8: Vec<u8> = linear.iter().flat_map(|p| p.map(|c| (enc(c) * 255.0).round() as u8)).collect();
            let tile = image::RgbImage::from_raw(src.w, src.h, rgb8).unwrap();
            let small = image::imageops::resize(&tile, 600, (600.0 * h as f32 / w as f32) as u32, image::imageops::FilterType::Triangle);
            small.save(dir.join("tiles").join(format!("{n:02}_{name}.jpg"))).unwrap();
        }
    }
    std::fs::write(dir.join("halves.txt"), out).unwrap();
}
