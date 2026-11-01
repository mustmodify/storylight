//! The masking trial (docs/design/masking-trial.md).
//!
//! For each listed frame: decodes the full-resolution embedded preview once
//! (`storylight_ingest::preview_rgb_full`, which carries the poison-file
//! guards), shrinks it to the 2048 px working size, runs every model, refines
//! each model's masks with the guided filter, and writes, under `--out`:
//!
//! - `crops/<group>_<frame>_<n>_<kind>.jpg`: 100%-pixel crops of the frame's
//!   hardest edges (leaves against sky, the upper person (head, hair, arms), dress against foliage, water,
//!   building against sky), one cell per model / refinement (`+gf`: the
//!   fast guided filter at the 2048 px working size; `+gff`: the guided
//!   filter at full resolution over the crop; `+key`, sky only: a colour key
//!   inside the mask, then that filter), the selected region shown and
//!   the rest dark blue;
//! - `frames/<group>_<frame>_<variant>.jpg`: each variant's mask over the
//!   whole frame, coloured by group (sky blue, foliage green, person pink,
//!   water cyan, building orange, ground brown);
//! - `sheet_<variant>_NN.jpg`: contact sheets of 12 of those;
//! - `timings.csv`, `coverage.csv`, `summary.txt`.
//!
//! cargo run --release -p storylight-vision --example mask_trial -- \
//!     [--list FILE] [--models DIR] [--out DIR] [--providers cpu,gpu]
//!     [--only b1,l2,m2f,brn_lite,brn] [--limit N] [--bench 3] [--strict-gpu]
//!     [--crop 512] [--gf-radius 16] [--gf-eps 0.001] [--gf-work 2048]
//!
//! The first provider makes the images and coverage; later providers only
//! time the models and report how far their coverage differs from the
//! first's. The list file has one `group|path` per line (`#` comments).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ab_glyph::{FontVec, PxScale};
use anyhow::{Context, Result};
use image::{imageops, Rgb, RgbImage};
use imageproc::drawing::draw_text_mut;
use storylight_vision::ade20k::{group_of_class, GROUPS};
use storylight_vision::provider::{self, OpenOptions, Opened, Want};
use storylight_vision::refine::{resize_bilinear, Guide, Guided};
use storylight_vision::segment::{group_probs, short_side_size, Foreground, Map, Scores, Semantic};
use storylight_vision::tile::{grid, Rect, Stitch};
use storylight_vision::{describe_io, Timing};

const PERSON: usize = 2;

struct Args {
    list: PathBuf,
    models: PathBuf,
    out: PathBuf,
    providers: Vec<Want>,
    only: Vec<String>,
    limit: usize,
    bench: usize,
    strict_gpu: bool,
    crop: u32,
    gf: Guided,
    /// The full-resolution guided filter shown in the crops (`+gff`).
    gff_radius: usize,
    gff_eps: f32,
    /// The colour key before the full-resolution filter (`+key`, sky only).
    key_radius: usize,
    key_sigma: f32,
}

fn parse_args() -> Result<Args> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo = manifest.join("..").join("..");
    let mut a = Args {
        list: manifest.join("examples").join("mask_trial.list"),
        models: repo.join("models"),
        out: repo.join("trial-out").join("mask"),
        providers: vec![Want::Cpu, Want::Gpu],
        only: ["b1", "l2", "m2f", "brn_lite", "brn"].iter().map(|s| s.to_string()).collect(),
        limit: usize::MAX,
        bench: 3,
        strict_gpu: false,
        crop: 512,
        gf: Guided { radius: 16, eps: 1e-3, work_long: 2048 },
        gff_radius: 8,
        gff_eps: 1e-4,
        key_radius: 128,
        key_sigma: 0.35,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().with_context(|| format!("{k} needs a value"));
        match k.as_str() {
            "--list" => a.list = v()?.into(),
            "--models" => a.models = v()?.into(),
            "--out" => a.out = v()?.into(),
            "--providers" => a.providers = v()?.split(',').map(|p| if p.eq_ignore_ascii_case("cpu") { Want::Cpu } else { Want::Gpu }).collect(),
            "--only" => a.only = v()?.split(',').map(String::from).collect(),
            "--limit" => a.limit = v()?.parse()?,
            "--bench" => a.bench = v()?.parse()?,
            "--strict-gpu" => a.strict_gpu = true,
            "--crop" => a.crop = v()?.parse()?,
            "--gf-radius" => a.gf.radius = v()?.parse()?,
            "--gf-eps" => a.gf.eps = v()?.parse()?,
            "--gf-work" => a.gf.work_long = v()?.parse()?,
            "--gff-radius" => a.gff_radius = v()?.parse()?,
            "--gff-eps" => a.gff_eps = v()?.parse()?,
            "--key-radius" => a.key_radius = v()?.parse()?,
            "--key-sigma" => a.key_sigma = v()?.parse()?,
            _ => anyhow::bail!("unknown argument {k}"),
        }
    }
    Ok(a)
}

fn want_label(w: Want) -> &'static str {
    match w {
        Want::Gpu => "gpu",
        Want::Cpu => "cpu",
    }
}

// ------------------------------------------------------------------ models

#[derive(Clone, Copy)]
enum Kind {
    /// A semantic model: (landscape file, portrait file), each fixed at
    /// 768 x 512 / 512 x 768 (export-seg-models.py says why); `dynamic` for
    /// a file whose height / width are free (fixed here by dimension overrides).
    Sem { land: &'static str, port: &'static str, scores: Scores, dynamic: bool },
    Fg { file: &'static str, size: u32 },
}

#[derive(Clone, Copy)]
struct Spec {
    id: &'static str,
    kind: Kind,
}

const SPECS: [Spec; 5] = [
    Spec {
        id: "b1",
        kind: Kind::Sem { land: "efficientvit_seg_b1_ade20k_512x768.onnx", port: "efficientvit_seg_b1_ade20k_768x512.onnx", scores: Scores::Logits, dynamic: false },
    },
    Spec {
        id: "l2",
        kind: Kind::Sem { land: "efficientvit_seg_l2_ade20k_512x768.onnx", port: "efficientvit_seg_l2_ade20k_768x512.onnx", scores: Scores::Logits, dynamic: false },
    },
    Spec {
        id: "m2f",
        kind: Kind::Sem { land: "mask2former_swin_large_ade_512x768.onnx", port: "mask2former_swin_large_ade_768x512.onnx", scores: Scores::Probs, dynamic: false },
    },
    Spec { id: "brn_lite", kind: Kind::Fg { file: "birefnet_lite.onnx", size: 1024 } },
    Spec { id: "brn", kind: Kind::Fg { file: "birefnet.onnx", size: 1024 } },
];

const DIMS_LAND: &[(&str, i64)] = &[("height", 512), ("width", 768)];
const DIMS_PORT: &[(&str, i64)] = &[("height", 768), ("width", 512)];

/// One model's sessions on one provider, opened when first needed.
struct Loaded {
    spec: Spec,
    land: Option<Semantic>,
    port: Option<Semantic>,
    fg: Option<Foreground>,
}

struct Models {
    want: Want,
    dir: PathBuf,
    strict: bool,
    loaded: Vec<Loaded>,
    log: String,
}

impl Models {
    fn new(a: &Args, want: Want) -> Self {
        let loaded = SPECS.iter().filter(|s| a.only.iter().any(|o| o == s.id)).map(|&spec| Loaded { spec, land: None, port: None, fg: None }).collect();
        Models { want, dir: a.models.clone(), strict: a.strict_gpu, loaded, log: String::new() }
    }

    fn note(&mut self, id: &str, what: &str, o: &Opened) {
        let line = format!(
            "{} {id} {what}: on {}, session created in {:.0} ms{}\n    {}\n",
            want_label(self.want),
            o.active.label(),
            o.create_ms,
            o.note.as_deref().map(|n| format!(" (fell back: {n})")).unwrap_or_default(),
            describe_io(&o.session)
        );
        print!("{line}");
        self.log.push_str(&line);
    }

    /// The semantic session for model `i` in this orientation.
    fn sem(&mut self, i: usize, landscape: bool) -> Result<&mut Semantic> {
        let opts = OpenOptions { strict_gpu: self.strict, ..Default::default() };
        let Kind::Sem { land, port, scores, dynamic } = self.loaded[i].spec.kind else { anyhow::bail!("not semantic") };
        let id = self.loaded[i].spec.id;
        let missing = if landscape { self.loaded[i].land.is_none() } else { self.loaded[i].port.is_none() };
        if missing {
            let (file, size, dims) = if landscape { (land, (768, 512), DIMS_LAND) } else { (port, (512, 768), DIMS_PORT) };
            let s = Semantic::open(&self.dir.join(file), self.want, opts, scores, size, if dynamic { dims } else { &[] })?;
            self.note(id, if landscape { "768x512" } else { "512x768" }, &s.opened);
            if landscape {
                self.loaded[i].land = Some(s);
            } else {
                self.loaded[i].port = Some(s);
            }
        }
        Ok(if landscape { self.loaded[i].land.as_mut().unwrap() } else { self.loaded[i].port.as_mut().unwrap() })
    }

    fn fg(&mut self, i: usize) -> Result<&mut Foreground> {
        let Kind::Fg { file, size } = self.loaded[i].spec.kind else { anyhow::bail!("not foreground") };
        if self.loaded[i].fg.is_none() {
            let opts = OpenOptions { strict_gpu: self.strict, ..Default::default() };
            let f = Foreground::open(&self.dir.join(file), self.want, opts, size)?;
            let id = self.loaded[i].spec.id;
            self.note(id, &format!("{size}x{size}"), &f.opened);
            self.loaded[i].fg = Some(f);
        }
        Ok(self.loaded[i].fg.as_mut().unwrap())
    }

    fn active(&self, i: usize, landscape: bool) -> &'static str {
        let l = &self.loaded[i];
        let sem = if landscape { l.land.as_ref() } else { l.port.as_ref() };
        let o = l.fg.as_ref().map(|f| &f.opened).or(sem.map(|s| &s.opened));
        o.map(|o| o.active.label()).unwrap_or("?")
    }
}

/// One model's masks for one frame: per group, a map covering the whole
/// frame (any resolution), `None` for groups the model doesn't give.
struct Masks {
    groups: Vec<Option<Map>>,
    timing: Timing,
    in_size: (u32, u32),
}

fn run_semantic(m: &mut Models, i: usize, work: &RgbImage) -> Result<Masks> {
    let landscape = work.width() >= work.height();
    let s = m.sem(i, landscape)?;
    let out = s.run(work)?;
    let t = Instant::now();
    let maps = group_probs(&out.scores, out.classes, out.w, out.h, s.kind, &group_of_class(), GROUPS.len());
    let mut timing = out.timing;
    timing.post_ms = ms(t);
    Ok(Masks { groups: maps.into_iter().map(Some).collect(), timing, in_size: s.size })
}

/// The small semantic model on the frame at twice its usual size (short side
/// 1024), in overlapping tiles of its normal input size, stitched.
fn run_semantic_tiled(m: &mut Models, i: usize, work: &RgbImage) -> Result<Masks> {
    let landscape = work.width() >= work.height();
    let (bw, bh) = short_side_size(work.width(), work.height(), 1024);
    let big = imageops::resize(work, bw, bh, imageops::FilterType::Triangle);
    let s = m.sem(i, landscape)?;
    let (tw, th) = s.size;
    let overlap = 128;
    let mut stitches: Vec<Stitch> = (0..GROUPS.len()).map(|_| Stitch::new(bw as usize, bh as usize, overlap)).collect();
    let mut timing = Timing::default();
    // Tiles of the session's (non-square) size: lay out a grid per axis.
    let xs: Vec<usize> = grid(bw as usize, 1, tw as usize, overlap).iter().map(|r| r.x).collect();
    let ys: Vec<usize> = grid(1, bh as usize, th as usize, overlap).iter().map(|r| r.y).collect();
    for &y in &ys {
        for &x in &xs {
            let r = Rect { x, y, w: (tw as usize).min(bw as usize), h: (th as usize).min(bh as usize) };
            let tile = imageops::crop_imm(&big, x as u32, y as u32, r.w as u32, r.h as u32).to_image();
            let out = s.run(&tile)?;
            let t = Instant::now();
            let maps = group_probs(&out.scores, out.classes, out.w, out.h, s.kind, &group_of_class(), GROUPS.len());
            for (g, mp) in maps.iter().enumerate() {
                stitches[g].add(r, &resize_bilinear(mp, r.w, r.h));
            }
            timing.pre_ms += out.timing.pre_ms;
            timing.run_ms += out.timing.run_ms;
            timing.post_ms += ms(t);
        }
    }
    Ok(Masks { groups: stitches.into_iter().map(|s| Some(s.finish())).collect(), timing, in_size: (bw, bh) })
}

fn run_fg(m: &mut Models, i: usize, work: &RgbImage) -> Result<Masks> {
    let f = m.fg(i)?;
    let (map, timing) = f.run(work)?;
    let mut groups: Vec<Option<Map>> = (0..GROUPS.len()).map(|_| None).collect();
    groups[PERSON] = Some(map);
    Ok(Masks { groups, timing, in_size: (f.size, f.size) })
}

/// Every requested model (and the tiled small model) on one frame, in a
/// fixed order: (variant name, masks or the error).
fn run_all(m: &mut Models, work: &RgbImage) -> Vec<(String, Result<Masks>)> {
    let mut out = Vec::new();
    for i in 0..m.loaded.len() {
        let spec = m.loaded[i].spec;
        match spec.kind {
            Kind::Sem { .. } => {
                out.push((spec.id.to_string(), run_semantic(m, i, work)));
                if spec.id == "b1" {
                    out.push(("b1t".to_string(), run_semantic_tiled(m, i, work)));
                }
            }
            Kind::Fg { .. } => out.push((spec.id.to_string(), run_fg(m, i, work))),
        }
    }
    out
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

// ---------------------------------------------------------------- variants

/// How a variant's mask for a group is read at full resolution.
enum Src {
    Raw(Map),
    Refined(([Map; 3], Map)),
}

struct Variant {
    name: String,
    groups: Vec<Option<Src>>,
}

/// Sample `m` (covering the whole `fw` x `fh` frame) over a window, bilinear.
fn sample_window(m: &Map, fw: u32, fh: u32, x0: u32, y0: u32, cw: u32, ch: u32) -> Map {
    let mut out = Map::new(cw as usize, ch as usize, 0.0);
    let (sx, sy) = (m.w as f32 / fw as f32, m.h as f32 / fh as f32);
    for y in 0..ch {
        let fy = (((y0 + y) as f32 + 0.5) * sy - 0.5).clamp(0.0, (m.h - 1) as f32);
        let (ya, yb) = (fy.floor() as usize, (fy.floor() as usize + 1).min(m.h - 1));
        let ty = fy - ya as f32;
        for x in 0..cw {
            let fx = (((x0 + x) as f32 + 0.5) * sx - 0.5).clamp(0.0, (m.w - 1) as f32);
            let (xa, xb) = (fx.floor() as usize, (fx.floor() as usize + 1).min(m.w - 1));
            let tx = fx - xa as f32;
            let top = m.at(xa, ya) + (m.at(xb, ya) - m.at(xa, ya)) * tx;
            let bot = m.at(xa, yb) + (m.at(xb, yb) - m.at(xa, yb)) * tx;
            out.v[(y * cw + x) as usize] = top + (bot - top) * ty;
        }
    }
    out
}

/// The raw mask `m` refined by the guided filter at full resolution over a
/// window: the window plus a margin (the filter is local, so the result
/// inside the window is what a whole-frame run would give). Returns the mask and the megapixels it actually processed (the window
/// plus the margin, clamped at the frame's edges), which is what a time per megapixel has to be divided by (#375): with the colour
/// key the margin is much wider than the guided filter's alone, so a divisor from the filter's margin overstated the key's cost.
fn full_res_gf(m: &Map, full: &RgbImage, x0: u32, y0: u32, cw: u32, ch: u32, r: usize, eps: f32, key: Option<(usize, f32)>) -> (Map, f64) {
    // The key is three dependent box passes of its radius (reference, two re-estimates), so the window needs three radii (#176, QLT-58).
    let margin = 2 * r as u32 + 2 + key.map(|k| 3 * k.0 as u32).unwrap_or(0);
    let ex0 = x0.saturating_sub(margin);
    let ey0 = y0.saturating_sub(margin);
    let ex1 = (x0 + cw + margin).min(full.width());
    let ey1 = (y0 + ch + margin).min(full.height());
    let img = imageops::crop_imm(full, ex0, ey0, ex1 - ex0, ey1 - ey0).to_image();
    let mut p = sample_window(m, full.width(), full.height(), ex0, ey0, ex1 - ex0, ey1 - ey0);
    if let Some((kr, sigma)) = key {
        p = storylight_vision::refine::colour_key(&img, &p, kr, sigma);
    }
    let q = storylight_vision::refine::guided_filter(&img, &p, r, eps);
    let (ox, oy) = ((x0 - ex0) as usize, (y0 - ey0) as usize);
    let v = (0..ch as usize).flat_map(|y| (0..cw as usize).map(move |x| (x, y))).map(|(x, y)| q.at(ox + x, oy + y)).collect();
    let processed_mp = (ex1 - ex0) as f64 * (ey1 - ey0) as f64 / 1e6;
    (Map { w: cw as usize, h: ch as usize, v }, processed_mp)
}

fn window(v: &Variant, g: usize, guide: &Guide, full: &RgbImage, x0: u32, y0: u32, cw: u32, ch: u32) -> Option<Map> {
    match v.groups.get(g)?.as_ref()? {
        Src::Raw(m) => Some(sample_window(m, full.width(), full.height(), x0, y0, cw, ch)),
        Src::Refined(c) => Some(guide.apply_window(c, full, x0, y0, cw, ch)),
    }
}

// ------------------------------------------------------------------ images

fn load_font() -> Result<FontVec> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| String::from("C:\\Windows"));
    for name in ["segoeui.ttf", "arial.ttf", "tahoma.ttf"] {
        if let Ok(bytes) = std::fs::read(Path::new(&dir).join("Fonts").join(name)) {
            if let Ok(font) = FontVec::try_from_vec(bytes) {
                return Ok(font);
            }
        }
    }
    anyhow::bail!("no usable system font found")
}

fn save_jpeg(img: &RgbImage, path: &Path) -> Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 90).encode_image(img)?;
    Ok(())
}

/// The photo where the mask selects it, and darkened to a dim blue where it
/// doesn't: a leak shows as photo where it shouldn't be (a branch visible
/// inside a sky selection), a bite as dark where the photo should be.
fn shade(photo: &RgbImage, m: &Map) -> RgbImage {
    const DIM: [f32; 3] = [10.0, 14.0, 40.0];
    RgbImage::from_fn(photo.width(), photo.height(), |x, y| {
        let a = m.at(x as usize, y as usize).clamp(0.0, 1.0);
        let p = photo.get_pixel(x, y).0;
        Rgb([0, 1, 2].map(|c| (p[c] as f32 * a + DIM[c] * (1.0 - a)) as u8))
    })
}

/// The whole frame with every group the variant gives coloured where it is
/// the most likely group and above 0.5.
fn overview(small: &RgbImage, v: &Variant, guide: &Guide) -> RgbImage {
    let (w, h) = small.dimensions();
    // Read each group at the small size: refined ones through the working size.
    let maps: Vec<Option<Map>> = v
        .groups
        .iter()
        .map(|s| {
            s.as_ref().map(|s| match s {
                Src::Raw(m) => resize_bilinear(m, w as usize, h as usize),
                Src::Refined(c) => resize_bilinear(&guide.apply_work(c), w as usize, h as usize),
            })
        })
        .collect();
    RgbImage::from_fn(w, h, |x, y| {
        let p = small.get_pixel(x, y).0;
        let mut best: Option<(usize, f32)> = None;
        for (g, m) in maps.iter().enumerate() {
            if let Some(m) = m {
                let val = m.at(x as usize, y as usize);
                if val > 0.5 && best.is_none_or(|(_, b)| val > b) {
                    best = Some((g, val));
                }
            }
        }
        match best {
            Some((g, _)) => {
                let c = GROUPS[g].colour;
                Rgb([0, 1, 2].map(|i| (p[i] as f32 * 0.45 + c[i] as f32 * 0.55) as u8))
            }
            None => Rgb(p.map(|c| (c as f32 * 0.6) as u8)),
        }
    })
}

fn fit_long(img: &RgbImage, long: u32) -> RgbImage {
    let s = (long as f32 / img.width().max(img.height()) as f32).min(1.0);
    imageops::resize(img, ((img.width() as f32 * s) as u32).max(1), ((img.height() as f32 * s) as u32).max(1), imageops::FilterType::Triangle)
}

/// A grid of captioned cells, `cols` wide.
fn panel(cells: &[(String, RgbImage)], cols: usize, title: &str, font: &FontVec) -> RgbImage {
    const CAP: u32 = 30;
    const PAD: u32 = 6;
    let cw = cells.iter().map(|c| c.1.width()).max().unwrap_or(1);
    let ch = cells.iter().map(|c| c.1.height()).max().unwrap_or(1);
    let rows = cells.len().div_ceil(cols) as u32;
    let mut out = RgbImage::from_pixel(cols as u32 * (cw + PAD) + PAD, CAP + rows * (ch + CAP + PAD) + PAD, Rgb([24, 24, 26]));
    draw_text_mut(&mut out, Rgb([235, 232, 226]), PAD as i32, 4, PxScale::from(22.0), font, title);
    for (i, (cap, img)) in cells.iter().enumerate() {
        let (c, r) = ((i % cols) as u32, (i / cols) as u32);
        let x = PAD + c * (cw + PAD);
        let y = CAP + r * (ch + CAP + PAD);
        draw_text_mut(&mut out, Rgb([225, 222, 216]), x as i32, (y + 4) as i32, PxScale::from(22.0), font, cap);
        imageops::replace(&mut out, img, x as i64, (y + CAP) as i64);
    }
    out
}

fn write_sheets(tiles: &[(String, RgbImage)], out: &Path, name: &str, font: &FontVec) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for (n, chunk) in tiles.chunks(12).enumerate() {
        let small: Vec<(String, RgbImage)> = chunk.iter().map(|(c, i)| (c.clone(), fit_long(i, 600))).collect();
        let sheet = panel(&small, 4, &format!("{name}  (sky blue, foliage green, person pink, water cyan, building orange, ground brown)"), font);
        let p = out.join(format!("sheet_{name}_{:02}.jpg", n + 1));
        save_jpeg(&sheet, &p)?;
        paths.push(p);
    }
    Ok(paths)
}

// ------------------------------------------------------------------- crops

/// Window means of `m` (at working size) for square windows of `win` px,
/// on a grid of stride `win / 4`: (x, y, mean) with x, y the top-left.
fn window_means(m: &Map, win: usize) -> Vec<(usize, usize, f32)> {
    let (w, h) = (m.w, m.h);
    let mut ii = vec![0f64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = 0f64;
        for x in 0..w {
            row += m.v[y * w + x] as f64;
            ii[(y + 1) * (w + 1) + x + 1] = ii[y * (w + 1) + x + 1] + row;
        }
    }
    let stride = (win / 4).max(1);
    let mut out = Vec::new();
    let mut y = 0;
    while y + win <= h {
        let mut x = 0;
        while x + win <= w {
            let s = ii[(y + win) * (w + 1) + x + win] - ii[y * (w + 1) + x + win] - ii[(y + win) * (w + 1) + x] + ii[y * (w + 1) + x];
            out.push((x, y, (s / (win * win) as f64) as f32));
            x += stride;
        }
        y += stride;
    }
    out
}

struct CropPick {
    kind: &'static str,
    target: usize,
    /// Top-left in working pixels.
    x: usize,
    y: usize,
    score: f32,
}

/// The hardest edge windows of a frame, judged on the reference model's
/// masks (`refm`, at working size, per group).
fn pick_crops(refm: &[Option<Map>], win: usize) -> Vec<CropPick> {
    let get = |g: usize| refm.get(g).and_then(|m| m.as_ref());
    let (sky, fol, per, wat, bld) = (0, 1, 2, 3, 4);
    let mut picks: Vec<CropPick> = Vec::new();
    let means = |g: usize| get(g).map(|m| window_means(m, win));
    let (ms, mf, mp) = (means(sky), means(fol), means(per));
    // Boundary density: the share of a window's pixels where the group's
    // mask crosses 0.5 between a pixel and its right or lower neighbour.
    let edges = |g: usize| {
        get(g).map(|m| {
            let e = Map {
                w: m.w,
                h: m.h,
                v: (0..m.h)
                    .flat_map(|y| (0..m.w).map(move |x| (x, y)))
                    .map(|(x, y)| {
                        let here = m.at(x, y) > 0.5;
                        let right = x + 1 < m.w && (m.at(x + 1, y) > 0.5) != here;
                        let down = y + 1 < m.h && (m.at(x, y + 1) > 0.5) != here;
                        if right || down { 1.0 } else { 0.0 }
                    })
                    .collect(),
            };
            window_means(&e, win)
        })
    };
    let (es, ep, ew, eb) = (edges(sky), edges(per), edges(wat), edges(bld));
    // The person's vertical extent (rows with any pixel over 0.5).
    let person_rows = get(per).map(|m| {
        let rows: Vec<usize> = (0..m.h).filter(|&y| (0..m.w).any(|x| m.at(x, y) > 0.5)).collect();
        (rows.first().copied().unwrap_or(0), rows.last().copied().unwrap_or(0))
    });
    let mut best = |kind: &'static str, target: usize, score: &dyn Fn(usize) -> Option<f32>, n: usize, at: &dyn Fn(usize) -> (usize, usize)| {
        let mut top: Option<(usize, f32)> = None;
        for k in 0..n {
            if let Some(s) = score(k) {
                if s > 0.002 && top.is_none_or(|(_, b)| s > b) {
                    top = Some((k, s));
                }
            }
        }
        if let Some((k, s)) = top {
            let (x, y) = at(k);
            picks.push(CropPick { kind, target, x, y, score: s });
        }
    };
    let grid_of = ms.as_ref().or(mf.as_ref()).or(mp.as_ref()).cloned().unwrap_or_default();
    let n = grid_of.len();
    let at = |k: usize| (grid_of[k].0, grid_of[k].1);
    let v = |m: &Option<Vec<(usize, usize, f32)>>, k: usize| m.as_ref().map(|m| m[k].2);
    let some = |m: &Option<Vec<(usize, usize, f32)>>, k: usize| v(m, k).filter(|&p| p > 0.1);
    best("sky-leaves", sky, &|k| some(&mf, k).and(some(&ms, k)).and(v(&es, k)), n, &at);
    if let Some((top, bottom)) = person_rows {
        let hgt = bottom.saturating_sub(top).max(1);
        let centre_y = |k: usize| grid_of[k].1 + win / 2;
        best(
            "upper-person",
            per,
            &|k| {
                let cy = centre_y(k);
                (cy >= top && cy <= top + hgt * 35 / 100).then_some(v(&ep, k)?)
            },
            n,
            &at,
        );
        best(
            "dress-foliage",
            per,
            &|k| {
                let cy = centre_y(k);
                (cy > top + hgt * 40 / 100 && cy <= bottom && some(&mf, k).is_some() && some(&mp, k).is_some()).then_some(v(&ep, k)?)
            },
            n,
            &at,
        );
    }
    best("water", wat, &|k| v(&ew, k), n, &at);
    best("building-sky", bld, &|k| some(&ms, k).and(v(&eb, k)), n, &at);
    picks.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<CropPick> = Vec::new();
    for p in picks {
        let overlaps = kept.iter().any(|q| p.x.abs_diff(q.x) < win && p.y.abs_diff(q.y) < win);
        if !overlaps && kept.len() < 3 {
            kept.push(p);
        }
    }
    kept
}

// -------------------------------------------------------------------- main

fn stats(v: &mut [f64]) -> (f64, f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    (v[v.len() / 2], v.iter().sum::<f64>() / v.len() as f64, v[((v.len() as f64 * 0.9) as usize).min(v.len() - 1)])
}

fn main() -> Result<()> {
    let a = parse_args()?;
    let (frames_dir, crops_dir) = (a.out.join("frames"), a.out.join("crops"));
    std::fs::create_dir_all(&frames_dir)?;
    std::fs::create_dir_all(&crops_dir)?;
    let font = load_font()?;
    let list = std::fs::read_to_string(&a.list).with_context(|| format!("reading {}", a.list.display()))?;
    let frames: Vec<(String, PathBuf)> = list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('|').map(|(g, p)| (g.to_string(), PathBuf::from(p))))
        .take(a.limit)
        .collect();

    let mut summary = String::new();
    writeln!(summary, "directml in this ONNX Runtime build: {}", provider::directml_built())?;
    for d in provider::describe_devices() {
        writeln!(summary, "  device: {d}")?;
    }
    writeln!(summary, "guided filter: radius {} at working long side {}, eps {}", a.gf.radius, a.gf.work_long, a.gf.eps)?;
    print!("{summary}");

    let mut tcsv = String::from("frame,group,variant,provider,active,in_w,in_h,pre_ms,run_ms,post_ms,refine_ms,error\n");
    let mut ccsv = String::from("frame,group,variant,class_group,coverage\n");
    let mut times: BTreeMap<(String, String), Vec<f64>> = BTreeMap::new();
    let mut refine_times: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut decode_ms = Vec::new();
    let mut shrink_ms = Vec::new();
    let mut full_apply_ms = Vec::new();
    let mut gff_ms_per_mp: Vec<f64> = Vec::new();
    let mut key_ms_per_mp: Vec<f64> = Vec::new();
    let mut first_cov: BTreeMap<(String, String, usize), f32> = BTreeMap::new();
    let mut disagreements: Vec<String> = Vec::new();
    let mut sheets: BTreeMap<String, Vec<(String, RgbImage)>> = BTreeMap::new();
    let mut crop_paths: Vec<String> = Vec::new();

    for (pi, &want) in a.providers.iter().enumerate() {
        let first = pi == 0;
        let mut models = Models::new(&a, want);
        for (fi, (group, path)) in frames.iter().enumerate() {
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("?").to_string();
            let t = Instant::now();
            let full = match storylight_ingest::preview_rgb_full(&path.to_string_lossy()) {
                Ok(f) => f,
                Err(e) => {
                    println!("[{}/{}] {group} {name}: undecodable: {e}", fi + 1, frames.len());
                    continue;
                }
            };
            let dms = ms(t);
            let t = Instant::now();
            let guide = Guide::new(&full, a.gf);
            let sms = ms(t);
            if first {
                decode_ms.push(dms);
                shrink_ms.push(sms);
                writeln!(tcsv, "{name},{group},decode,cpu,cpu,{},{},,{dms:.1},,,", full.width(), full.height())?;
                writeln!(tcsv, "{name},{group},shrink_to_work,cpu,cpu,{},{},,{sms:.1},,,", guide.work.width(), guide.work.height())?;
            }
            let work = guide.work.clone();
            let landscape = work.width() >= work.height();

            // Bench: back-to-back runs on the first frame (the GPU stays clocked up).
            if fi == 0 && a.bench > 0 {
                let _ = run_all(&mut models, &work); // warm-up (kernel compilation)
                let mut per: BTreeMap<String, Vec<f64>> = BTreeMap::new();
                for _ in 0..a.bench {
                    for (v, r) in run_all(&mut models, &work) {
                        if let Ok(m) = r {
                            per.entry(v).or_default().push(m.timing.run_ms);
                        }
                    }
                }
                writeln!(summary, "\nback-to-back on {}, {} runs after a warm-up, run-only ms (median):", want_label(want), a.bench)?;
                for (v, mut r) in per {
                    let (med, _, _) = stats(&mut r);
                    writeln!(summary, "  {v:<9} {med:9.1}")?;
                }
            }

            let results = run_all(&mut models, &work);
            let mut variants: Vec<Variant> = Vec::new();
            let mut line = Vec::new();
            for (vname, r) in results {
                let spec_index = models.loaded.iter().position(|l| vname.starts_with(l.spec.id)).unwrap_or(0);
                let active = models.active(spec_index, landscape);
                let masks = match r {
                    Ok(m) => m,
                    Err(e) => {
                        let msg = format!("{e}").replace(['\n', ','], " ");
                        writeln!(tcsv, "{name},{group},{vname},{},{active},,,,,,,{msg}", want_label(want))?;
                        println!("  {vname} failed on {}: {msg}", want_label(want));
                        continue;
                    }
                };
                let tm = masks.timing;
                times.entry((vname.clone(), format!("{}/{active}", want_label(want)))).or_default().push(tm.run_ms + tm.pre_ms + tm.post_ms);
                times.entry((format!("{vname} (run only)"), format!("{}/{active}", want_label(want)))).or_default().push(tm.run_ms);
                // Coverage (raw) per group.
                for (g, m) in masks.groups.iter().enumerate() {
                    if let Some(m) = m {
                        let cov = m.mean();
                        if first {
                            first_cov.insert((name.clone(), vname.clone(), g), cov);
                            writeln!(ccsv, "{name},{group},{vname},{},{cov:.4}", GROUPS[g].name)?;
                        } else if let Some(c0) = first_cov.get(&(name.clone(), vname.clone(), g)) {
                            if (c0 - cov).abs() > 0.01 {
                                disagreements.push(format!("{name} {vname} {}: {c0:.3} vs {cov:.3}", GROUPS[g].name));
                            }
                        }
                    }
                }
                let mut refine_ms = 0.0;
                if first {
                    // Refine every group the model gives that is present.
                    let raw = Variant { name: vname.clone(), groups: masks.groups.iter().map(|m| m.clone().map(Src::Raw)).collect() };
                    if vname != "b1t" {
                        let t = Instant::now();
                        let refined: Vec<Option<Src>> = masks
                            .groups
                            .iter()
                            .map(|m| m.as_ref().filter(|m| m.v.iter().any(|&x| x > 0.2)).map(|m| Src::Refined(guide.coeffs(m))))
                            .collect();
                        refine_ms = ms(t);
                        refine_times.entry(vname.clone()).or_default().push(refine_ms);
                        let rv = Variant { name: format!("{vname}+gf"), groups: refined };
                        for (g, s) in rv.groups.iter().enumerate() {
                            if let Some(Src::Refined(c)) = s {
                                writeln!(ccsv, "{name},{group},{},{},{:.4}", rv.name, GROUPS[g].name, guide.apply_work(c).mean())?;
                            }
                        }
                        variants.push(raw);
                        variants.push(rv);
                    } else {
                        variants.push(raw);
                    }
                }
                writeln!(
                    tcsv,
                    "{name},{group},{vname},{},{active},{},{},{:.1},{:.1},{:.1},{refine_ms:.1},",
                    want_label(want),
                    masks.in_size.0,
                    masks.in_size.1,
                    tm.pre_ms,
                    tm.run_ms,
                    tm.post_ms
                )?;
                line.push(format!("{vname} {:.0}", tm.total_ms()));
            }
            println!("[{}/{}] {} {group} {name} decode {dms:.0} ms, shrink {sms:.0}; {}", fi + 1, frames.len(), want_label(want), line.join(", "));
            if !first {
                continue;
            }

            // Full-resolution application of one refined mask, timed.
            if let Some(Src::Refined(c)) = variants.iter().find(|v| v.name.ends_with("+gf")).and_then(|v| v.groups.iter().flatten().next()) {
                let t = Instant::now();
                let m = guide.apply_window(c, &full, 0, 0, full.width(), full.height());
                full_apply_ms.push(ms(t));
                drop(m);
            }

            // Overviews.
            let small = fit_long(&full, 1024);
            for v in &variants {
                let img = overview(&small, v, &guide);
                save_jpeg(&img, &frames_dir.join(format!("{group}_{name}_{}.jpg", v.name.replace('+', "-"))))?;
                sheets.entry(v.name.clone()).or_default().push((format!("{group} {name}"), img));
            }

            // Crops, picked on the best semantic model available.
            let reference = ["m2f", "l2", "b1"].iter().find_map(|r| variants.iter().find(|v| v.name == *r));
            let Some(reference) = reference else { continue };
            let (ww, wh) = (work.width() as usize, work.height() as usize);
            let refm: Vec<Option<Map>> = reference.groups.iter().map(|s| match s {
                Some(Src::Raw(m)) => Some(resize_bilinear(m, ww, wh)),
                _ => None,
            }).collect();
            let win = (a.crop as f32 * ww as f32 / full.width() as f32).round().max(4.0) as usize;
            for (ci, p) in pick_crops(&refm, win).iter().enumerate() {
                // The window in full-resolution pixels, centred on the pick.
                let cx = ((p.x as f32 + win as f32 / 2.0) * full.width() as f32 / ww as f32) as i64;
                let cy = ((p.y as f32 + win as f32 / 2.0) * full.height() as f32 / wh as f32) as i64;
                let side = a.crop.min(full.width()).min(full.height());
                let x0 = (cx - side as i64 / 2).clamp(0, (full.width() - side) as i64) as u32;
                let y0 = (cy - side as i64 / 2).clamp(0, (full.height() - side) as i64) as u32;
                let photo = imageops::crop_imm(&full, x0, y0, side, side).to_image();
                let mut cells = vec![("photo 100%".to_string(), photo.clone())];
                let order: &[&str] = if p.target == PERSON {
                    &["b1", "b1+gf", "b1+gff", "b1t", "l2", "l2+gf", "l2+gff", "m2f", "m2f+gf", "m2f+gff", "brn_lite", "brn_lite+gf", "brn_lite+gff", "brn", "brn+gf", "brn+gff"]
                } else {
                    &["b1", "b1+gf", "b1+gff", "b1+key", "b1t", "l2", "l2+gf", "l2+gff", "l2+key", "m2f", "m2f+gf", "m2f+gff", "m2f+key"]
                };
                for &vn in order {
                    let (gff, key) = (vn.strip_suffix("+gff"), vn.strip_suffix("+key"));
                    if key.is_some() && p.target != 0 {
                        continue; // the colour key is for sky only
                    }
                    if let Some(base) = gff.or(key) {
                        let raw = variants.iter().find(|v| v.name == base).and_then(|v| match v.groups.get(p.target) {
                            Some(Some(Src::Raw(m))) => Some(m),
                            _ => None,
                        });
                        if let Some(m) = raw {
                            let t = Instant::now();
                            let (q, mp) = full_res_gf(m, &full, x0, y0, side, side, a.gff_radius, a.gff_eps, key.map(|_| (a.key_radius, a.key_sigma)));
                            if key.is_some() {
                                key_ms_per_mp.push(ms(t) / mp);
                            } else {
                                gff_ms_per_mp.push(ms(t) / mp);
                            }
                            cells.push((vn.to_string(), shade(&photo, &q)));
                        }
                        continue;
                    }
                    if let Some(v) = variants.iter().find(|v| v.name == vn) {
                        if let Some(m) = window(v, p.target, &guide, &full, x0, y0, side, side) {
                            cells.push((vn.to_string(), shade(&photo, &m)));
                        }
                    }
                }
                let title = format!("{group} {name}  {} ({} mask: selected shown, the rest dark blue)  at ({x0},{y0}) of {}x{}", p.kind, GROUPS[p.target].name, full.width(), full.height());
                let img = panel(&cells, 4, &title, &font);
                let file = crops_dir.join(format!("{group}_{name}_{}_{}.jpg", ci + 1, p.kind));
                save_jpeg(&img, &file)?;
                crop_paths.push(file.display().to_string());
            }
        }
        summary.push_str("\nsessions:\n");
        summary.push_str(&models.log);
    }

    let mut sheet_paths = Vec::new();
    for (v, tiles) in &sheets {
        sheet_paths.extend(write_sheets(tiles, &a.out, &v.replace('+', "-"), &font)?);
    }
    std::fs::write(a.out.join("timings.csv"), &tcsv)?;
    std::fs::write(a.out.join("coverage.csv"), &ccsv)?;

    writeln!(summary, "\nframes decoded: {} of {}", decode_ms.len(), frames.len())?;
    let (m, mean, p90) = stats(&mut decode_ms);
    writeln!(summary, "full-res preview decode (preview_rgb_full, CPU): median {m:.0} ms, mean {mean:.0}, p90 {p90:.0}")?;
    let (m, _, _) = stats(&mut shrink_ms);
    writeln!(summary, "shrink to working size (CPU): median {m:.0} ms")?;
    let (m, _, p90) = stats(&mut full_apply_ms);
    writeln!(summary, "guided filter, one mask applied at full resolution (CPU): median {m:.0} ms, p90 {p90:.0}")?;
    let (m, _, _) = stats(&mut gff_ms_per_mp);
    writeln!(
        summary,
        "full-resolution guided filter (+gff, radius {}, eps {}), CPU, one thread: median {m:.0} ms per megapixel (a 45 MP frame: ~{:.1} s per mask)",
        a.gff_radius,
        a.gff_eps,
        m * 45.0 / 1000.0
    )?;
    let (m, _, _) = stats(&mut key_ms_per_mp);
    writeln!(summary, "colour key + full-resolution guided filter (+key, radius {}, sigma {}), CPU, one thread: median {m:.0} ms per megapixel (45 MP: ~{:.1} s)", a.key_radius, a.key_sigma, m * 45.0 / 1000.0)?;
    writeln!(summary, "\nguided filter coefficients, all present groups of one model (CPU), median ms:")?;
    for (v, t) in refine_times.iter_mut() {
        let (m, _, _) = stats(t);
        writeln!(summary, "  {v:<9} {m:8.0}")?;
    }
    writeln!(summary, "\nper frame in the loop, pre+run+post ms (median, mean, p90):")?;
    for ((v, p), t) in times.iter_mut() {
        let (m, mean, p90) = stats(t);
        writeln!(summary, "  {v:<22} {p:<14} {m:8.1} {mean:8.1} {p90:8.1}")?;
    }
    writeln!(summary, "\ncoverage differences > 1 point between providers: {}", disagreements.len())?;
    for d in &disagreements {
        writeln!(summary, "  {d}")?;
    }
    writeln!(summary, "\ncrops ({}):", crop_paths.len())?;
    for p in &crop_paths {
        writeln!(summary, "  {p}")?;
    }
    writeln!(summary, "\nsheets:")?;
    for p in &sheet_paths {
        writeln!(summary, "  {}", p.display())?;
    }
    std::fs::write(a.out.join("summary.txt"), &summary)?;
    println!("{summary}");
    Ok(())
}
