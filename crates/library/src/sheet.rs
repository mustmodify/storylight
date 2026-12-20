//! Contact sheets for a stack — a labelled grid image built for AI-assisted
//! review (SPEC E-11.5).
//!
//! Distinct from `slcli sheets` in one decisive way: this renders from the
//! **thumbnail cache**, not from full raw decodes. `slcli` decodes every frame
//! (~1 s each), which is fine for a batch export but hopeless for an on-demand
//! request — a 63-frame stack would take a minute. Here every tile is an
//! already-cached JPEG at the default tile size ([`DEFAULT_TILE`]), so a sheet takes milliseconds; a larger tile misses the
//! cache and decodes the camera's preview, about 60 ms a tile.
//!
//! The two renderers should eventually converge; `slcli`'s has richer
//! per-frame analysis (bracketing, shake risk) that this one has no source for.

use ab_glyph::{FontVec, PxScale};
use anyhow::Result;
use image::{imageops, Rgb, RgbImage};
use imageproc::drawing::{draw_filled_rect_mut, draw_text_mut, text_size};
use imageproc::rect::Rect;

/// The default tile, in pixels: the size the grid and the analysis cache thumbnails at, so a default sheet reads the cache
/// (#58: at 420 px every tile missed it and decoded the camera's preview, 60 ms a tile cold against 2 ms from the cache,
/// measured on 8 CR3s of a 45 MP body). A larger tile is asked for with `tile`.
pub const DEFAULT_TILE: u32 = crate::analysis::THUMB_PX;

/// One frame on a sheet.
pub struct SheetFrame {
    pub path: String,
    pub filename: String,
    /// -1 reject, 0 none, 1 pick — drawn so a reviewer sees prior culling.
    pub flag: i8,
}

/// A rendered sheet, plus enough description for a caller to talk about it in
/// text as well as pixels. Tiles are numbered in reading order and the numbers
/// are drawn on the image, so an assistant can say "reject 3" unambiguously
/// even when a filename renders too small to read.
pub struct Sheet {
    pub jpeg: Vec<u8>,
    pub cols: u32,
    pub rows: u32,
    /// `(tile number, filename)` in tile order.
    pub index: Vec<(usize, String)>,
    /// Frames whose thumbnail could not be produced at all.
    pub undecodable: Vec<String>,
}

const PAD: u32 = 14;
const LABEL_H: u32 = 30;
const HEADER_H: u32 = 44;

const BG: Rgb<u8> = Rgb([28, 28, 31]);
const TEXT: Rgb<u8> = Rgb([222, 220, 216]);
const ACCENT: Rgb<u8> = Rgb([217, 164, 65]);
const REJECT: Rgb<u8> = Rgb([205, 90, 85]);

/// The word stamped on a frame's tile for its flag, and its colour: none for an undecided frame. A Keep (2) is its own word, never a PICK.
fn flag_stamp(flag: i8) -> Option<(&'static str, Rgb<u8>)> {
    match flag {
        1 => Some(("PICK", ACCENT)),
        2 => Some(("KEEP", ACCENT)),
        -1 => Some(("REJECT", REJECT)),
        _ => None,
    }
}

/// Columns that keep tiles big enough to judge. Vision models downscale an
/// upload to roughly 1.15 MP, so more columns means smaller effective tiles:
/// 4-up leaves ~700 px per tile (edit-quality judgments), 9-up ~520 px
/// (composition and expression only). See docs/slcli.md, "Sizing sheets".
pub fn default_cols(n: usize) -> u32 {
    match n {
        0..=4 => 2,
        5..=9 => 3,
        10..=16 => 4,
        _ => 5,
    }
}

/// Render `frames` as one sheet. `tile` is the pixel box each thumbnail is
/// fitted into; `title` heads the sheet.
pub fn render(frames: &[SheetFrame], title: &str, tile: u32, cols: u32) -> Result<Sheet> {
    render_with(frames, title, tile, cols, &|path, px| storylight_ingest::thumbnail_cached(path, px).ok())
}

/// [`render`] with the tile pictures from `source(path, long edge)`: encoded image bytes, or
/// None for a placeholder. The app passes the developed render when there is one (#646).
pub fn render_with(
    frames: &[SheetFrame],
    title: &str,
    tile: u32,
    cols: u32,
    source: &dyn Fn(&str, u32) -> Option<Vec<u8>>,
) -> Result<Sheet> {
    anyhow::ensure!(!frames.is_empty(), "no frames to render");
    anyhow::ensure!(tile > 0, "tile must be at least 1 px");
    let font = load_font()?;
    let cols = cols.max(1);
    let rows = (frames.len() as u32).div_ceil(cols);

    // Load and fit every thumbnail first, so rows can be packed to the height
    // they actually need. Fitting landscape frames into a square box wastes
    // roughly a third of the sheet, and sheet area is the scarce resource here:
    // a vision model downscales the whole upload to ~1.15 MP regardless, so
    // empty pixels come straight out of the detail budget.
    let mut tiles: Vec<Option<RgbImage>> = Vec::with_capacity(frames.len());
    let mut undecodable = Vec::new();
    let mut index = Vec::with_capacity(frames.len());
    for (i, f) in frames.iter().enumerate() {
        index.push((i + 1, f.filename.clone()));
        let thumb = source(&f.path, tile).and_then(|b| image::load_from_memory(&b).ok());
        match thumb {
            Some(img) => {
                let img = img.to_rgb8();
                let (iw, ih) = (img.width() as f32, img.height() as f32);
                let scale = (tile as f32 / iw).min(tile as f32 / ih);
                tiles.push(Some(imageops::resize(
                    &img,
                    ((iw * scale) as u32).max(1),
                    ((ih * scale) as u32).max(1),
                    imageops::FilterType::Triangle,
                )));
            }
            None => {
                undecodable.push(f.filename.clone());
                tiles.push(None);
            }
        }
    }

    // Each row is as tall as its tallest frame; a row of placeholders falls
    // back to a square so the "can't decode" note still fits.
    let row_heights: Vec<u32> = (0..rows)
        .map(|r| {
            let lo = (r * cols) as usize;
            let hi = ((r + 1) * cols).min(frames.len() as u32) as usize;
            tiles[lo..hi]
                .iter()
                .map(|t| t.as_ref().map(|i| i.height()).unwrap_or(tile))
                .max()
                .unwrap_or(tile)
        })
        .collect();

    let w = PAD + cols * (tile + PAD);
    let h = HEADER_H + PAD + row_heights.iter().map(|r| r + LABEL_H + PAD).sum::<u32>();

    let mut sheet = RgbImage::from_pixel(w, h, BG);
    draw_text_mut(&mut sheet, ACCENT, PAD as i32, 12, PxScale::from(23.0), &font, title);

    let mut row_top = HEADER_H + PAD;
    for (i, f) in frames.iter().enumerate() {
        let col = i as u32 % cols;
        let row = i as u32 / cols;
        if col == 0 && row > 0 {
            row_top += row_heights[(row - 1) as usize] + LABEL_H + PAD;
        }
        let cx = PAD + col * (tile + PAD);
        let cy = row_top;
        let rh = row_heights[row as usize];

        match &tiles[i] {
            Some(img) => {
                // Centred horizontally in its column, top-aligned in the row.
                let ox = cx + (tile - img.width()) / 2;
                imageops::replace(&mut sheet, img, ox as i64, cy as i64);
            }
            None => {
                // Say so on the sheet rather than leaving a hole a reviewer
                // would read as a rendering bug.
                draw_filled_rect_mut(
                    &mut sheet,
                    Rect::at(cx as i32, cy as i32).of_size(tile, rh),
                    Rgb([46, 38, 20]),
                );
                draw_text_mut(
                    &mut sheet,
                    ACCENT,
                    (cx + 10) as i32,
                    (cy + rh / 2 - 8) as i32,
                    PxScale::from(17.0),
                    &font,
                    "can't decode",
                );
            }
        }

        draw_number_chip(&mut sheet, &font, cx, cy, i + 1);

        let label_scale = PxScale::from(18.0);
        let label_y = (cy + rh + 6) as i32;
        draw_text_mut(&mut sheet, TEXT, cx as i32, label_y, label_scale, &font, &f.filename);
        if let Some((txt, color)) = flag_stamp(f.flag) {
            let (tw, _) = text_size(label_scale, &font, txt);
            draw_text_mut(
                &mut sheet,
                color,
                (cx + tile).saturating_sub(tw) as i32,
                label_y,
                label_scale,
                &font,
                txt,
            );
        }
    }

    let mut jpeg = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 82);
    sheet.write_with_encoder(encoder)?;
    Ok(Sheet { jpeg, cols, rows, index, undecodable })
}

/// The tile number on a chip at (`cx`, `cy`), so it stays legible over any image.
fn draw_number_chip(sheet: &mut RgbImage, font: &FontVec, cx: u32, cy: u32, n: usize) {
    let num = format!("{n}");
    let num_scale = PxScale::from(20.0);
    let (nw, _) = text_size(num_scale, font, &num);
    draw_filled_rect_mut(sheet, Rect::at(cx as i32, cy as i32).of_size(nw + 12, 24), Rgb([18, 18, 20]));
    draw_text_mut(sheet, ACCENT, (cx + 6) as i32, (cy + 2) as i32, num_scale, font, &num);
}

/// One panel of a [`render_crops`] sheet: a frame's name and its square crop.
pub struct CropPanel {
    pub filename: String,
    pub image: RgbImage,
}

/// Lay square crops (the same region of several frames, for comparing focus or eyes across a
/// burst) in a grid, numbered in reading order like [`render`]'s tiles, each under its
/// filename. Every panel is drawn at 100%, no resampling; panels smaller than the largest
/// (a small frame) are padded, not scaled.
pub fn render_crops(panels: &[CropPanel], title: &str, cols: u32) -> Result<Sheet> {
    anyhow::ensure!(!panels.is_empty(), "no crops to render");
    let font = load_font()?;
    let cols = cols.max(1).min(panels.len() as u32);
    let rows = (panels.len() as u32).div_ceil(cols);
    let side = panels.iter().map(|p| p.image.width().max(p.image.height())).max().unwrap_or(64);
    let w = PAD + cols * (side + PAD);
    let h = HEADER_H + PAD + rows * (side + LABEL_H + PAD);
    let mut sheet = RgbImage::from_pixel(w, h, BG);
    draw_text_mut(&mut sheet, ACCENT, PAD as i32, 12, PxScale::from(23.0), &font, title);
    let mut index = Vec::with_capacity(panels.len());
    for (i, p) in panels.iter().enumerate() {
        let cx = PAD + (i as u32 % cols) * (side + PAD);
        let cy = HEADER_H + PAD + (i as u32 / cols) * (side + LABEL_H + PAD);
        imageops::replace(&mut sheet, &p.image, cx as i64, cy as i64);
        draw_number_chip(&mut sheet, &font, cx, cy, i + 1);
        draw_text_mut(&mut sheet, TEXT, cx as i32, (cy + side + 6) as i32, PxScale::from(18.0), &font, &p.filename);
        index.push((i + 1, p.filename.clone()));
    }
    let mut jpeg = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 88);
    sheet.write_with_encoder(encoder)?;
    Ok(Sheet { jpeg, cols, rows, index, undecodable: Vec::new() })
}

/// Build frames from paths, asking `flags` for each frame's pick/reject state.
pub fn frames_from_paths(paths: &[String], flags: &dyn Fn(&str) -> i8) -> Vec<SheetFrame> {
    paths
        .iter()
        .map(|p| SheetFrame {
            filename: std::path::Path::new(p)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.clone()),
            flag: flags(p),
            path: p.clone(),
        })
        .collect()
}

/// A system font — the app ships none of its own. Same approach as `slcli`.
fn load_font() -> Result<FontVec> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| String::from("C:\\Windows"));
    for name in ["segoeui.ttf", "arial.ttf", "tahoma.ttf", "calibri.ttf"] {
        let p = std::path::Path::new(&dir).join("Fonts").join(name);
        if let Ok(bytes) = std::fs::read(&p) {
            if let Ok(font) = FontVec::try_from_vec(bytes) {
                return Ok(font);
            }
        }
    }
    anyhow::bail!("no usable system font found")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1073: a Keep is stamped KEEP; it must never read as a pick (the stamp used to be "any flag above 0 is a pick").
    #[test]
    fn the_stamp_says_pick_keep_or_reject_and_nothing_for_undecided() {
        assert_eq!(flag_stamp(1).map(|s| s.0), Some("PICK"));
        assert_eq!(flag_stamp(2).map(|s| s.0), Some("KEEP"));
        assert_eq!(flag_stamp(-1).map(|s| s.0), Some("REJECT"));
        assert!(flag_stamp(0).is_none());
    }

    /// MCP-50: a tile of 0 px is refused, not a placeholder that panics.
    #[test]
    fn a_tile_of_zero_pixels_is_refused() {
        let frames = [SheetFrame { path: "c:/x/a.cr3".into(), filename: "a.cr3".into(), flag: 0 }];
        let e = render_with(&frames, "t", 0, 2, &|_, _| None).err().expect("a zero tile is an error");
        assert!(e.to_string().contains("tile"), "{e}");
    }

    /// #623: crops laid side by side keep each panel's pixels at 100%, in reading order,
    /// numbered and named, in the grid asked for.
    #[test]
    fn a_crop_sheet_lays_the_panels_out_in_reading_order_at_100_percent() {
        let solid = |c: [u8; 3]| RgbImage::from_pixel(64, 64, Rgb(c));
        let panels = vec![
            CropPanel { filename: "a.cr3".into(), image: solid([220, 20, 20]) },
            CropPanel { filename: "b.cr3".into(), image: solid([20, 220, 20]) },
            CropPanel { filename: "c.cr3".into(), image: solid([20, 20, 220]) },
        ];
        let sheet = render_crops(&panels, "crops", 2).unwrap();
        assert_eq!((sheet.cols, sheet.rows), (2, 2));
        assert_eq!(sheet.index, vec![(1, "a.cr3".to_string()), (2, "b.cr3".to_string()), (3, "c.cr3".to_string())]);
        let img = image::load_from_memory(&sheet.jpeg).unwrap().to_rgb8();
        assert_eq!(img.width(), PAD + 2 * (64 + PAD), "two columns of 64 px panels");
        // The middle of each panel, away from the number chip, is its colour.
        let at = |col: u32, row: u32| {
            let x = PAD + col * (64 + PAD) + 40;
            let y = HEADER_H + PAD + row * (64 + LABEL_H + PAD) + 40;
            *img.get_pixel(x, y)
        };
        let near = |p: Rgb<u8>, want: [u8; 3]| p.0.iter().zip(want).all(|(a, b)| (*a as i32 - b as i32).abs() < 30);
        assert!(near(at(0, 0), [220, 20, 20]), "panel 1: {:?}", at(0, 0));
        assert!(near(at(1, 0), [20, 220, 20]), "panel 2: {:?}", at(1, 0));
        assert!(near(at(0, 1), [20, 20, 220]), "panel 3: {:?}", at(0, 1));
        assert!(render_crops(&[], "none", 2).is_err());
    }
}
