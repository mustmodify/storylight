//! Remove: fill a spot, a wire or a stray mark from what is round it, with LaMa (#913; the research is #909 and #910).
//!
//! The model takes a 512 x 512 picture and a mask and returns the picture with the masked part painted in. Never the whole
//! photo shrunk to 512 (#909 showed that is clearly worse): the fill runs on a WINDOW cut round the spot, at the photo's own
//! scale when the spot is small and at a scale where the spot is at most [`MAX_SPOT_SHARE`] of the window when it is big
//! ([`plan_window`]). The window is resampled to 512, filled, resampled back and pasted in through a feathered edge
//! ([`blend`]), so the picture outside the spot is the photo's own, untouched.
//!
//! Only the file `lama_dml.onnx` runs (the downloaded file rewritten for DirectML, [`crate::onnx_rewrite`]); DirectML first and the
//! CPU when it will not open, as every model here ([`crate::provider`]).

use std::path::Path;

use anyhow::{ensure, Result};
use image::{imageops, GrayImage, RgbImage};

use crate::provider::{open, OpenOptions, Opened, Want};

/// The model's file name in the models folder (made from `lama_fp32.onnx` after the download).
pub const FILE: &str = "lama_dml.onnx";
/// The model's square input side, px.
pub const SIDE: u32 = 512;
/// The most of the window's side a spot's extent may take, so the fill has the picture round the spot to work from.
pub const MAX_SPOT_SHARE: f32 = 0.4;
/// The mask is grown by this many px (at the window's own scale) before the fill: the edge of a stroke or circle is rarely clean,
/// and a fill that starts one pixel late leaves a ring (the research dilated by 4).
pub const GROW_PX: u32 = 4;
/// The width of the feathered paste edge, px at the photo's scale: a window cut at the photo's scale uses the smaller, a
/// window that was shrunk to fit uses the larger (the research's 2.0 and 3.0).
pub const FEATHER_1X: f32 = 2.0;
pub const FEATHER_SHRUNK: f32 = 3.0;

/// The model, open.
pub struct Lama {
    pub opened: Opened,
    image: String,
    mask: String,
}

impl Lama {
    pub fn open(model: &Path, want: Want, opts: OpenOptions) -> Result<Self> {
        let opened = open(model, want, opts)?;
        let names: Vec<String> = opened.session.inputs().iter().map(|i| i.name().to_string()).collect();
        ensure!(names.len() == 2, "the removal model has {} inputs, not image and mask", names.len());
        Ok(Lama { image: names[0].clone(), mask: names[1].clone(), opened })
    }

    /// One 512 fill: `image` and `mask` are [`SIDE`] square; the mask is on (above 127) where the picture is to be painted.
    /// Returns the whole 512 picture, hole filled.
    pub fn run(&mut self, image: &RgbImage, mask: &GrayImage) -> Result<RgbImage> {
        ensure!(image.dimensions() == (SIDE, SIDE) && mask.dimensions() == (SIDE, SIDE), "the removal model takes {SIDE} x {SIDE}");
        let n = (SIDE * SIDE) as usize;
        let mut img = vec![0f32; 3 * n];
        for (i, p) in image.pixels().enumerate() {
            for c in 0..3 {
                img[c * n + i] = f32::from(p.0[c]) / 255.0;
            }
        }
        let m: Vec<f32> = mask.pixels().map(|p| if p.0[0] > 127 { 1.0 } else { 0.0 }).collect();
        let s = SIDE as usize;
        let ti = ort::value::Tensor::from_array(([1usize, 3, s, s], img)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let tm = ort::value::Tensor::from_array(([1usize, 1, s, s], m)).map_err(|e| anyhow::anyhow!("{e}"))?;
        let out = self.opened.session.run(ort::inputs![self.image.as_str() => ti, self.mask.as_str() => tm]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let name = out.keys().next().map(str::to_string).unwrap_or_default();
        let v = crate::output_f32(&out, &name)?;
        drop(out);
        ensure!(v.len() == 3 * n, "the removal model gave {} numbers, not {}", v.len(), 3 * n);
        // The model's output is 0..255 already (the research: a range up to 154 on a dark picture); a model that gave 0..1 would
        // be a different file, which the pinned hash rules out.
        let mut o = RgbImage::new(SIDE, SIDE);
        for (i, p) in o.pixels_mut().enumerate() {
            for c in 0..3 {
                p.0[c] = v[c * n + i].round().clamp(0.0, 255.0) as u8;
            }
        }
        Ok(o)
    }
}

/// Where to cut the window for a spot, in the photo's pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub x: u32,
    pub y: u32,
    /// The window's side in photo pixels; it is resampled to [`SIDE`] for the model.
    pub size: u32,
}

impl Window {
    /// 1 when the window is cut at the photo's own scale, above 1 when it is shrunk to fit.
    pub fn shrink(&self) -> f32 {
        self.size as f32 / SIDE as f32
    }
}

/// The window for a spot whose mask spans `bbox` = (x0, y0, x1, y1) (inclusive), in a `w` x `h` photo: [`SIDE`] px at the photo's
/// scale, or bigger when the spot is more than [`MAX_SPOT_SHARE`] of it, centred on the spot and slid to stay inside the photo.
/// A photo smaller than the window gives the largest square that fits. `None` for an empty box.
pub fn plan_window(w: u32, h: u32, bbox: (u32, u32, u32, u32)) -> Option<Window> {
    let (x0, y0, x1, y1) = bbox;
    if x1 < x0 || y1 < y0 || w == 0 || h == 0 {
        return None;
    }
    let extent = (x1 - x0 + 1).max(y1 - y0 + 1) as f32 + 2.0 * GROW_PX as f32;
    let want = (extent / MAX_SPOT_SHARE).ceil() as u32;
    let size = want.max(SIDE).min(w.min(h));
    let (cx, cy) = ((x0 + x1) / 2, (y0 + y1) / 2);
    let x = cx.saturating_sub(size / 2).min(w - size);
    let y = cy.saturating_sub(size / 2).min(h - size);
    Some(Window { x, y, size })
}

/// The mask grown by `px` with a round brush (a distance test, so a stroke grows evenly), on or off.
pub fn grow(mask: &GrayImage, px: u32) -> GrayImage {
    if px == 0 {
        return mask.clone();
    }
    let (w, h) = mask.dimensions();
    let r = px as i32;
    let mut out = GrayImage::new(w, h);
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let mut hit = false;
            'search: for dy in -r..=r {
                for dx in -r..=r {
                    if dx * dx + dy * dy > r * r {
                        continue;
                    }
                    let (xx, yy) = (x + dx, y + dy);
                    if xx >= 0 && yy >= 0 && xx < w as i32 && yy < h as i32 && mask.get_pixel(xx as u32, yy as u32).0[0] > 127 {
                        hit = true;
                        break 'search;
                    }
                }
            }
            if hit {
                out.put_pixel(x as u32, y as u32, image::Luma([255]));
            }
        }
    }
    out
}

/// The paste weight (0..1) for each pixel: 1 inside the mask, falling to 0 over `feather` px outside it, by distance from the mask.
pub fn feather_alpha(mask: &GrayImage, feather: f32) -> Vec<f32> {
    let (w, h) = mask.dimensions();
    let (w, h) = (w as usize, h as usize);
    // Two-pass chamfer distance to the nearest mask pixel (3-4 weights over 3: close enough to round for a 2-3 px edge).
    let big = 1e6f32;
    let mut d: Vec<f32> = mask.pixels().map(|p| if p.0[0] > 127 { 0.0 } else { big }).collect();
    let (a, b) = (1.0f32, 1.4142f32);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut v = d[i];
            if x > 0 {
                v = v.min(d[i - 1] + a);
            }
            if y > 0 {
                v = v.min(d[i - w] + a);
                if x > 0 {
                    v = v.min(d[i - w - 1] + b);
                }
                if x + 1 < w {
                    v = v.min(d[i - w + 1] + b);
                }
            }
            d[i] = v;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            let mut v = d[i];
            if x + 1 < w {
                v = v.min(d[i + 1] + a);
            }
            if y + 1 < h {
                v = v.min(d[i + w] + a);
                if x + 1 < w {
                    v = v.min(d[i + w + 1] + b);
                }
                if x > 0 {
                    v = v.min(d[i + w - 1] + b);
                }
            }
            d[i] = v;
        }
    }
    d.iter().map(|&v| (1.0 - v / feather.max(1e-3)).clamp(0.0, 1.0)).collect()
}

/// Anything that fills a 512 window: the model, or a stand-in in a test.
pub trait Filler {
    fn fill_512(&mut self, image: &RgbImage, mask: &GrayImage) -> Result<RgbImage>;
}

impl Filler for Lama {
    fn fill_512(&mut self, image: &RgbImage, mask: &GrayImage) -> Result<RgbImage> {
        self.run(image, mask)
    }
}

/// A spot's mask, cut to its own box: `img` is on (255) where the picture is to be painted, and its top-left is (`x`, `y`) in the photo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotMask {
    pub x: u32,
    pub y: u32,
    pub img: GrayImage,
}

impl SpotMask {
    fn bbox(&self) -> (u32, u32, u32, u32) {
        (self.x, self.y, self.x + self.img.width() - 1, self.y + self.img.height() - 1)
    }

    fn at(&self, px: u32, py: u32) -> u8 {
        if px >= self.x && py >= self.y && px - self.x < self.img.width() && py - self.y < self.img.height() {
            self.img.get_pixel(px - self.x, py - self.y).0[0]
        } else {
            0
        }
    }
}

/// What a fill gives back: the window's pixels, to be written over the photo at `window`, and the weight of each (0 where the photo
/// stays, 1 where the fill replaces it, between over the feathered edge).
#[derive(Debug, Clone, PartialEq)]
pub struct Filled {
    pub window: Window,
    pub rgb: RgbImage,
    pub alpha: Vec<f32>,
}

impl Filled {
    /// Write the fill over `img` (the photo, or the photo with earlier fills on it).
    pub fn apply(&self, img: &mut RgbImage) {
        self.apply_into(img, 0, 0);
    }

    /// Write the fill over `img` when `img` is the part of the photo whose top-left is (`ox`, `oy`); what falls outside it is dropped.
    pub fn apply_into(&self, img: &mut RgbImage, ox: u32, oy: u32) {
        let w = self.window;
        for y in 0..w.size {
            let Some(iy) = (w.y + y).checked_sub(oy).filter(|v| *v < img.height()) else { continue };
            for x in 0..w.size {
                let Some(ix) = (w.x + x).checked_sub(ox).filter(|v| *v < img.width()) else { continue };
                let a = self.alpha[(y * w.size + x) as usize];
                if a <= 0.0 {
                    continue;
                }
                let (src, dst) = (self.rgb.get_pixel(x, y).0, img.get_pixel_mut(ix, iy));
                for c in 0..3 {
                    dst.0[c] = (f32::from(src[c]) * a + f32::from(dst.0[c]) * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// Fill one spot in a `w` x `h` photo. `crop` returns the photo's pixels for the window the plan chose (a square of `window.size`, at
/// the photo's own scale), so the caller keeps the photo in whatever form it has. `extra_feather` widens the paste edge, px at the photo's
/// scale (the spot's own Feather). `None` for an empty spot.
pub fn fill(filler: &mut dyn Filler, w: u32, h: u32, spot: &SpotMask, extra_feather: f32, crop: &mut dyn FnMut(Window) -> Result<RgbImage>) -> Result<Option<Filled>> {
    ensure!(spot.img.width() > 0 && spot.img.height() > 0, "an empty spot");
    let Some(win) = plan_window(w, h, spot.bbox()) else { return Ok(None) };
    let src = crop(win)?;
    ensure!(src.dimensions() == (win.size, win.size), "the window crop is the wrong size");
    let cm = GrayImage::from_fn(win.size, win.size, |x, y| image::Luma([spot.at(win.x + x, win.y + y)]));
    let (src5, cm5) = if win.size == SIDE {
        (src, cm.clone())
    } else {
        (imageops::resize(&src, SIDE, SIDE, imageops::FilterType::Triangle), imageops::resize(&cm, SIDE, SIDE, imageops::FilterType::Nearest))
    };
    // The fill sees the mask grown at the model's scale; the paste uses the grown mask at the photo's scale.
    let grown5 = grow(&cm5, GROW_PX);
    let o5 = filler.fill_512(&src5, &grown5)?;
    let o = if win.size == SIDE { o5 } else { imageops::resize(&o5, win.size, win.size, imageops::FilterType::CatmullRom) };
    let grown = if win.size == SIDE { grown5 } else { grow(&cm, (GROW_PX as f32 * win.shrink()).round() as u32) };
    let base = if win.size == SIDE { FEATHER_1X } else { FEATHER_SHRUNK };
    let alpha = feather_alpha(&grown, base + extra_feather.max(0.0));
    Ok(Some(Filled { window: win, rgb: o, alpha }))
}

/// The box (x0, y0, x1, y1), inclusive, of the pixels that are on; `None` for an empty mask.
pub fn mask_bbox(mask: &GrayImage) -> Option<(u32, u32, u32, u32)> {
    let mut b: Option<(u32, u32, u32, u32)> = None;
    for (x, y, p) in mask.enumerate_pixels() {
        if p.0[0] > 127 {
            b = Some(match b {
                None => (x, y, x, y),
                Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
            });
        }
    }
    b
}

/// What the fill does to a window of LINEAR light before LaMa sees it (#913, Tech Lead ruling 3380): the window is scaled so its median luma is mid-grey
/// (LaMa was trained on display-referred pictures), but never by so much that the 99.5th-percentile channel goes past 1.0, or a fill in a bright area
/// (sky near the sun, a white dress) would clip in the sRGB encode and come back flat. The same factor undoes it after.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gain {
    /// The factor the window is multiplied by.
    pub gain: f32,
    /// What mid-grey alone asked for, before the cap (when it differs from `gain` the cap held it back).
    pub wanted: f32,
    /// The cap: the factor that would put the 99.5th-percentile channel at 1.0.
    pub cap: f32,
}

/// Linear mid-grey (sRGB 0.5).
pub const MID_GREY_LINEAR: f32 = 0.2140;

/// The gain for a window of linear RGB (`rgb`: r,g,b triples). An empty or black window gets 1.
pub fn window_gain(rgb: &[f32]) -> Gain {
    let n = rgb.len() / 3;
    if n == 0 {
        return Gain { gain: 1.0, wanted: 1.0, cap: f32::INFINITY };
    }
    let mut luma: Vec<f32> = (0..n).map(|i| 0.2126 * rgb[i * 3] + 0.7152 * rgb[i * 3 + 1] + 0.0722 * rgb[i * 3 + 2]).collect();
    let mut chan: Vec<f32> = rgb.iter().map(|v| v.max(0.0)).collect();
    let nth = |v: &mut Vec<f32>, q: f32| {
        let k = (((v.len() - 1) as f32) * q).round() as usize;
        v.select_nth_unstable_by(k, |a, b| a.total_cmp(b));
        v[k]
    };
    let median = nth(&mut luma, 0.5);
    let top = nth(&mut chan, 0.995);
    if median <= 1e-6 || top <= 1e-6 {
        return Gain { gain: 1.0, wanted: 1.0, cap: f32::INFINITY };
    }
    let (wanted, cap) = (MID_GREY_LINEAR / median, 1.0 / top);
    Gain { gain: wanted.min(cap), wanted, cap }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Want;

    #[test]
    fn the_gain_takes_the_median_to_mid_grey_and_is_capped_so_bright_areas_do_not_clip() {
        let dark: Vec<f32> = (0..300).map(|_| 0.02).collect();
        let g = window_gain(&dark);
        assert!((g.gain - g.wanted).abs() < 1e-6 && (g.gain * 0.02 - MID_GREY_LINEAR).abs() < 1e-3 && g.gain * 0.02 <= 1.0, "{g:?}");
        // a bright window with a few specular pixels: mid-grey would push the top past 1, so the cap holds
        let mut sky: Vec<f32> = (0..3000).map(|_| 0.1).collect();
        for v in sky.iter_mut().take(60) { *v = 4.0; } // 2% of the channels, above the 99.5th percentile
        let g = window_gain(&sky);
        assert!(g.gain <= g.wanted && g.gain * 4.0 > 1.0 || (g.gain - g.cap).abs() < 1e-6, "{g:?}");
        let mut top: Vec<f32> = sky.iter().map(|v| v * g.gain).collect();
        top.sort_by(|a, b| a.total_cmp(b));
        assert!(top[(top.len() as f32 * 0.995) as usize - 1] <= 1.0 + 1e-4, "the 99.5th percentile stays at or under 1: {g:?}");
        assert_eq!(window_gain(&[]).gain, 1.0);
        assert_eq!(window_gain(&vec![0.0; 30]).gain, 1.0);
    }

    #[test]
    fn a_small_spot_gets_a_window_at_the_photos_own_scale_and_a_big_one_a_shrunk_window() {
        let w = plan_window(6000, 4000, (3000, 2000, 3040, 2030)).unwrap();
        assert_eq!(w.size, SIDE, "a 41 px spot: the window is cut 1:1");
        assert!((w.x..w.x + w.size).contains(&3020) && (w.y..w.y + w.size).contains(&2015));
        let big = plan_window(6000, 4000, (1000, 1000, 1399, 1100)).unwrap();
        assert!(big.size > SIDE, "a 400 px spot needs a bigger window");
        assert!(408.0 / big.size as f32 <= MAX_SPOT_SHARE + 0.01, "the spot, grown, is at most 40% of the window: {}", big.size);
    }

    #[test]
    fn the_window_stays_inside_the_photo_and_shrinks_to_a_small_one() {
        let w = plan_window(6000, 4000, (2, 3, 10, 12)).unwrap();
        assert_eq!((w.x, w.y), (0, 0));
        let w = plan_window(6000, 4000, (5990, 3990, 5999, 3999)).unwrap();
        assert_eq!((w.x + w.size, w.y + w.size), (6000, 4000));
        let small = plan_window(300, 200, (100, 100, 110, 110)).unwrap();
        assert_eq!(small.size, 200, "a photo smaller than the window: the biggest square that fits");
        assert_eq!(plan_window(100, 100, (5, 5, 4, 4)), None);
    }

    #[test]
    fn the_feather_is_one_inside_the_mask_and_zero_past_its_width() {
        let mut m = GrayImage::new(64, 64);
        for y in 28..36 {
            for x in 28..36 {
                m.put_pixel(x, y, image::Luma([255]));
            }
        }
        let a = feather_alpha(&m, 3.0);
        let at = |x: usize, y: usize| a[y * 64 + x];
        assert_eq!(at(30, 30), 1.0);
        assert!(at(36, 30) > 0.3 && at(36, 30) < 0.8, "one px out: {}", at(36, 30));
        assert_eq!(at(40, 30), 0.0);
        assert_eq!(at(2, 2), 0.0);
    }

    #[test]
    fn growing_a_mask_adds_a_round_rim() {
        let mut m = GrayImage::new(32, 32);
        m.put_pixel(16, 16, image::Luma([255]));
        let g = grow(&m, 3);
        assert_eq!(g.get_pixel(19, 16).0[0], 255);
        assert_eq!(g.get_pixel(16, 13).0[0], 255);
        assert_eq!(g.get_pixel(19, 19).0[0], 0, "the corner is past the radius");
        assert_eq!(mask_bbox(&g), Some((13, 13, 19, 19)));
    }

    /// The GPU against the CPU on the same 512 window: the research measured 0.0007 of 255 between them (#910). Needs the file (`STORYLIGHT_LAMA_DML`)
    /// and a free GPU, so it is ignored: run it with `--ignored` while JW's Storylight is closed (`STORYLIGHT_REQUIRE_GPU=1` makes a CPU fallback a failure).
    #[test]
    #[ignore = "GPU: needs STORYLIGHT_LAMA_DML and JW's Storylight closed"]
    fn directml_fills_what_the_cpu_fills() {
        use crate::provider::{Active, OpenOptions};
        let file = std::path::PathBuf::from(std::env::var("STORYLIGHT_LAMA_DML").expect("STORYLIGHT_LAMA_DML"));
        let img = RgbImage::from_fn(SIDE, SIDE, |x, y| image::Rgb([(40 + x / 3) as u8, (80 + y / 4) as u8, (150 - x / 8) as u8]));
        let mask = GrayImage::from_fn(SIDE, SIDE, |x, y| image::Luma([if (240..272).contains(&x) && (200..232).contains(&y) { 255 } else { 0 }]));
        let mut cpu = Lama::open(&file, Want::Cpu, OpenOptions::default()).unwrap();
        let mut gpu = Lama::open(&file, Want::Gpu, OpenOptions::default()).unwrap();
        eprintln!("gpu session: {:?} {:?}", gpu.opened.active, gpu.opened.note);
        if std::env::var("STORYLIGHT_REQUIRE_GPU").is_ok() {
            assert_eq!(gpu.opened.active, Active::DirectMl, "{:?}", gpu.opened.note);
        }
        let (a, b) = (cpu.run(&img, &mask).unwrap(), gpu.run(&img, &mask).unwrap());
        let worst = a.pixels().zip(b.pixels()).flat_map(|(p, q)| (0..3).map(move |c| (i32::from(p.0[c]) - i32::from(q.0[c])).abs())).max().unwrap();
        eprintln!("directml against cpu: worst difference {worst} of 255");
        assert!(worst <= 2, "worst {worst}");
    }
}
