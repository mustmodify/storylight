//! AI masks (#151): where a model says the sky, the plants, the water, the ground or a building is,
//! as a raster the edit stores (docs/design/masking-trial.md, "A mask is an edit").
//!
//! The small semantic model (EfficientViT-Seg B1 on ADE20K) labels the picture; the classes of the
//! group asked for are summed to a soft map; the guided filter, guided by the picture at a 2048 px
//! working size, snaps that map's edges to the picture's own (leaves and twigs come out, the sky
//! between them stays in). The raster is in the EXIF-oriented picture's own space, so it lines up with
//! the pipeline's `Kind::Raster`. It is made once and stored: re-rendering never runs the model.
//!
//! What made a raster is written into [`AiRaster::source`], the model file's name, the group and the
//! refinement's numbers, so a stored mask says how it came to be.

use std::path::Path;
use std::sync::Mutex;

use image::{imageops, RgbImage};
use storylight_vision::ade20k::{group_of_class, GROUPS};
use storylight_vision::provider::{OpenOptions, Want};
use storylight_vision::refine::{work_size, Guide, Guided};
use storylight_vision::segment::{group_probs, Foreground, Map, Scores, Semantic};

/// The groups a mask can select by, in the words the app and the Claude tool use.
/// `subject` is the main thing in the picture (BiRefNet); the rest are ADE20K groups (the small model).
pub const GROUP_NAMES: [&str; 7] = ["sky", "plants", "person", "water", "building", "ground", "subject"];

const SUBJECT_MODEL: &str = "birefnet_lite.onnx";

/// The raster is stored with its long side this many pixels (the pipeline resamples it to its own square).
pub const RASTER_LONG: u32 = 1024;

const LANDSCAPE_MODEL: &str = "efficientvit_seg_b1_ade20k_512x768.onnx";
const PORTRAIT_MODEL: &str = "efficientvit_seg_b1_ade20k_768x512.onnx";
// (The files are named for height x width of the export: the 512x768 one takes a 768-wide, 512-high picture.)

/// Is the model a mask of `group` needs there? `Ok` or the reason, in the words the screen shows. The region model
/// (Sky, plants, water, ground, building, person) ships with the app; a build without it says so here instead of
/// making an empty mask.
pub fn availability(group: &str) -> Result<(), String> {
    let answer = availability_in(group, &crate::subjects::model_dirs());
    if answer.is_err() {
        crate::subjects::missing_model("a model the mask needs");
    }
    answer
}

/// [`availability`] over the folders `dirs`.
pub fn availability_in(group: &str, dirs: &[std::path::PathBuf]) -> Result<(), String> {
    let has = |file: &str| dirs.iter().any(|d| d.join(file).is_file());
    match target(group)? {
        Target::Group(_) => {
            if has(LANDSCAPE_MODEL) && has(PORTRAIT_MODEL) {
                Ok(())
            } else {
                Err("Sky masks need the region model, which is not downloaded yet (models_download_run with id regions). (Plants, water, ground, building and person masks need it too.)".to_string())
            }
        }
        Target::Subject => {
            if has(SUBJECT_MODEL) {
                Ok(())
            } else {
                Err("The subject mask needs the subject model, which is not installed. It is a download (models_download_run with id subject, or Select with AI > Subject in the Masks tab).".to_string())
            }
        }
    }
}

/// What the model labelled, ready to be stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiRaster {
    pub w: u32,
    pub h: u32,
    /// One byte per pixel, row by row, over the EXIF-oriented picture.
    pub alpha: Vec<u8>,
    /// What made it, as text.
    pub source: String,
}

static SESSIONS: Mutex<Vec<(bool, Semantic)>> = Mutex::new(Vec::new());

/// Is `name` a group a mask can select by? The error names the choices.
pub fn check_group(name: &str) -> Result<(), String> {
    target(name).map(|_| ())
}

/// What a group is made by.
enum Target {
    /// One of the ADE20K groups (index into `GROUPS`).
    Group(usize),
    /// The salient object.
    Subject,
}

fn target(name: &str) -> Result<Target, String> {
    if name == "subject" {
        return Ok(Target::Subject);
    }
    group_index(name).map(Target::Group)
}

fn group_index(name: &str) -> Result<usize, String> {
    GROUPS
        .iter()
        .position(|g| g.name == name || (name == "plants" && g.name == "foliage"))
        .ok_or_else(|| format!("no group called {name:?}; the groups are {}", GROUP_NAMES.join(", ")))
}

/// The raster of `group` for the picture at `path`: decoded, oriented, labelled, refined.
pub fn make(path: &str, group: &str) -> Result<AiRaster, String> {
    let target = target(group)?;
    availability(group)?;
    let picture = picture(path)?;
    let gd = Guided::default();
    let (w, h, alpha, source) = match target {
        Target::Group(g) => {
            let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
            let dir = crate::subjects::models_dir_for(model)?;
            let map = if GROUPS[g].name == "sky" { label_sky(&dir, &picture)?.0 } else { label(&dir, &picture, g)? };
            let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
            if GROUPS[g].name == "sky" {
                // the sky is the one region of an even colour: the colour key takes out what the model calls sky but is not (#151)
                let (w, h, alpha) = refine_sky_to_raster(&picture, &map);
                let radius = storylight_vision::refine::sky_key_radius(picture.width().max(picture.height()));
                let source = format!(
                    "model={model} group=sky key sigma={} radius={radius} guided radius={} eps={} work={} raster={RASTER_LONG} fog cue v3 glow v1",
                    storylight_vision::refine::SKY_KEY_SIGMA,
                    gd.radius,
                    gd.eps,
                    gd.work_long
                );
                (w, h, alpha, source)
            } else {
                let (w, h, alpha) = refine_to_raster(&picture, &map);
                (w, h, alpha, format!("model={model} group={} guided radius={} eps={} work={} raster={RASTER_LONG} v1", GROUPS[g].name, gd.radius, gd.eps, gd.work_long))
            }
        }
        Target::Subject => {
            let dir = crate::subjects::models_dir_for(SUBJECT_MODEL)?;
            let map = subject(&dir, &picture)?;
            let (w, h, alpha) = refine_full_to_raster(&picture, &map);
            (w, h, alpha, format!("model={SUBJECT_MODEL} group=subject guided radius={} eps={} work={} raster={RASTER_LONG} v1", gd.radius, gd.eps, gd.work_long))
        }
    };
    Ok(AiRaster { w, h, alpha, source })
}

impl AiRaster {
    /// The raster's id in the catalog: its content, so the same raster is the same row.
    pub fn id(&self) -> String {
        let mut h = blake3::Hasher::new();
        h.update(&self.w.to_le_bytes());
        h.update(&self.h.to_le_bytes());
        h.update(&self.alpha);
        format!("r{}", &h.finalize().to_hex()[..20])
    }
}

/// The ADE20K classes a studio backdrop is made of (#908), from the region model run over 30 photos of JW's seamless-paper studio shoot
/// (#908): the paper WALL reads as `wall`, and the paper FLOOR SWEEP reads as `floor`, `bed` or `table` (each in several photos), with `ceiling`
/// along the top of a high paper wall. Neither `curtain`, `rug` nor `screen` appeared (curtain 1 % of one photo, as a real curtain at the edge), so they are
/// not in. `bed` and `table` are real furniture too: in a room shot they are taken for backdrop, which a Smooth that keeps grain and edges forgives.
/// (Of these only the wall is in a mask group, "building", with the houses; the rest are in none.)
pub const BACKDROP_CLASSES: [usize; 5] = [0, 3, 5, 7, 15];

/// How far the backdrop mask keeps from the subject, as shares of the subject's box height (the Tech Lead's ruling, board 3267: about 3 %): the
/// creases right under and beside the subject are the photo's to keep (JW), so the subject is GROWN by this before it is taken out of the backdrop,
/// which stops the Smooth short of it. Sideways and upward `BACKDROP_MARGIN_SIDE`; downward `BACKDROP_MARGIN_BELOW`, twice as much, since the creases
/// JW keeps are under the feet or the seat. Never under `BACKDROP_MARGIN_MIN_PX` raster pixels (a small subject still gets a margin).
pub const BACKDROP_MARGIN_SIDE: f32 = 0.03;
pub const BACKDROP_MARGIN_BELOW: f32 = 0.06;
pub const BACKDROP_MARGIN_MIN_PX: usize = 4;

/// The least share of the frame the wall and floor must cover for there to be a backdrop to smooth.
pub const BACKDROP_MIN_COVER: f32 = 0.02;

/// What a backdrop raster is, and what it cost to say so.
#[derive(Debug, Clone, PartialEq)]
pub struct Backdrop {
    pub raster: AiRaster,
    /// The share of the frame the mask selects, 0..1.
    pub covered: f32,
    /// How far the mask keeps from the subject sideways and upward, and downward, in raster pixels (0, 0 when there is no subject).
    pub margin_px: (usize, usize),
    /// What the mask is made of, by the class the region model gives each pixel: (class name, share of the mask's weight), the largest first; what is
    /// not one of the backdrop classes is "other". A room shot shows itself here (a lot of bed and table).
    pub class_shares: Vec<(String, f32)>,
}

/// The shares of a mask's weight by region-model class: `labels` is the model's class per pixel over `lw` x `lh` (stretched over the `w` x `h` mask,
/// nearest), `alpha` the mask. Classes in `names` are named; everything else adds up as "other". Only shares of at least 0.5 % are kept, largest first.
pub fn class_shares(labels: &[u8], lw: usize, lh: usize, alpha: &[u8], w: usize, h: usize, names: &[(usize, &str)]) -> Vec<(String, f32)> {
    let mut weight = vec![0f64; names.len() + 1];
    let mut total = 0f64;
    for y in 0..h {
        for x in 0..w {
            let a = alpha[y * w + x] as f64;
            if a <= 0.0 {
                continue;
            }
            let c = labels[(y * lh / h).min(lh - 1) * lw + (x * lw / w).min(lw - 1)] as usize;
            let i = names.iter().position(|(k, _)| *k == c).unwrap_or(names.len());
            weight[i] += a;
            total += a;
        }
    }
    if total <= 0.0 {
        return Vec::new();
    }
    let mut out: Vec<(String, f32)> = weight
        .iter()
        .enumerate()
        .map(|(i, wt)| (if i < names.len() { names[i].1.to_string() } else { "other".to_string() }, (*wt / total) as f32))
        .filter(|(_, share)| *share >= 0.005)
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// `wall 61%, floor 30%, bed 9%`: the shares as the task's last line says them.
pub fn class_shares_text(shares: &[(String, f32)]) -> String {
    shares.iter().map(|(n, s)| format!("{n} {:.0}%", s * 100.0)).collect::<Vec<_>>().join(", ")
}

/// The margins the backdrop keeps from a subject whose box is `box_h` raster pixels tall: (sideways and upward, downward).
pub fn backdrop_margins(box_h: usize) -> (usize, usize) {
    let of = |share: f32| ((box_h as f32 * share).round() as usize).max(BACKDROP_MARGIN_MIN_PX);
    (of(BACKDROP_MARGIN_SIDE), of(BACKDROP_MARGIN_BELOW))
}

/// `mask` grown: a pixel is set when any set pixel lies within `rx` across it, and between `up` above it and `down` below it. (Growing the subject
/// DOWNWARD means looking UP from a pixel under it, so the window reaches `down` rows up and `up` rows down.)
fn grow(mask: &[bool], w: usize, h: usize, rx: usize, up: usize, down: usize) -> Vec<bool> {
    // across, with a running count
    let mut across = vec![false; w * h];
    for y in 0..h {
        let row = &mask[y * w..(y + 1) * w];
        let mut count = row[..=rx.min(w - 1)].iter().filter(|&&b| b).count();
        for x in 0..w {
            across[y * w + x] = count > 0;
            if x + rx + 1 < w && row[x + rx + 1] {
                count += 1;
            }
            if x >= rx && row[x - rx] {
                count -= 1;
            }
        }
    }
    // down the rows: a pixel is set when a set pixel is `down` rows above it .. `up` rows below it
    let mut out = vec![false; w * h];
    for x in 0..w {
        let col = |y: usize| across[y * w + x];
        let mut count = (0..=up.min(h - 1)).filter(|&y| col(y)).count();
        for y in 0..h {
            out[y * w + x] = count > 0;
            if y + up + 1 < h && col(y + up + 1) {
                count += 1;
            }
            if y >= down && col(y - down) {
                count -= 1;
            }
        }
    }
    out
}

/// The backdrop mask's alpha: where the wall and floor are (`region`), and not where the subject is nor within its margins ([`backdrop_margins`], of
/// the subject's box height; further below it than beside it). Both inputs are `w` x `h` alphas of the same picture. The mask fades in past the
/// margin instead of stopping at a line. Returns the alpha and the margins used ((0, 0) when there is no subject).
pub fn backdrop_alpha(region: &[u8], subject: &[u8], w: usize, h: usize) -> (Vec<u8>, (usize, usize)) {
    let is_subject: Vec<bool> = subject.iter().map(|&a| a >= 26).collect();
    let rows: Vec<usize> = (0..h).filter(|&y| is_subject[y * w..(y + 1) * w].iter().any(|&b| b)).collect();
    let (Some(&top), Some(&bottom)) = (rows.first(), rows.last()) else {
        return (region.to_vec(), (0, 0));
    };
    let (side, below) = backdrop_margins(bottom - top + 1);
    let grown = grow(&is_subject, w, h, side, side, below);
    // soft: the hard edge of the grown subject is blurred over half the sideways margin
    let clear: Vec<f32> = grown.iter().map(|&g| if g { 0.0 } else { 1.0 }).collect();
    let soft = box_blur(&clear, w, h, (side / 2).max(2));
    (region.iter().zip(&soft).map(|(&r, &s)| ((r as f32) * s + 0.5) as u8).collect(), (side, below))
}

/// A separable box blur of radius `r` (edge pixels held).
fn box_blur(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let n = (2 * r + 1) as f32;
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        let row = &v[y * w..(y + 1) * w];
        let mut sum: f32 = (0..=2 * r).map(|k| row[k.saturating_sub(r).min(w - 1)]).sum();
        for x in 0..w {
            tmp[y * w + x] = sum / n;
            let add = row[(x + r + 1).min(w - 1)];
            let sub = row[x.saturating_sub(r)];
            sum += add - sub;
        }
    }
    let mut out = vec![0f32; w * h];
    for x in 0..w {
        let col = |yy: usize| tmp[yy * w + x];
        let mut sum: f32 = (0..=2 * r).map(|k| col(k.saturating_sub(r).min(h - 1))).sum();
        for y in 0..h {
            out[y * w + x] = sum / n;
            sum += col((y + r + 1).min(h - 1)) - col(y.saturating_sub(r));
        }
    }
    out
}

/// The backdrop mask of the picture at `path` (#908): the wall and floor the region model sees, less the subject (BiRefNet) and a margin around it.
/// Needs both models (the region model ships with the app, the subject model is a download); the error says which is missing. `Err` also when the
/// frame has next to no wall or floor in it (a landscape): there is no backdrop to smooth.
pub fn make_backdrop(path: &str) -> Result<Backdrop, String> {
    availability("ground")?;
    availability("subject")?;
    let picture = picture(path)?;
    let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
    let dir = crate::subjects::models_dir_for(model)?;
    let (out, kind) = run_semantic(&dir, &picture)?;
    let group_of: Vec<Option<usize>> = (0..out.classes).map(|c| if BACKDROP_CLASSES.contains(&c) { Some(0) } else { None }).collect();
    let region_map = group_probs(&out.scores, out.classes, out.w, out.h, kind, &group_of, 1).swap_remove(0);
    let (w, h, region) = refine_to_raster(&picture, &region_map);
    let covered_region = region.iter().map(|&a| a as f64).sum::<f64>() / (region.len().max(1) as f64 * 255.0);
    if covered_region < BACKDROP_MIN_COVER as f64 {
        return Err(format!("no backdrop to smooth: the region model finds only {:.1}% of the frame to be wall, floor or the like", covered_region * 100.0));
    }
    let subject_dir = crate::subjects::models_dir_for(SUBJECT_MODEL)?;
    let subject_map = subject(&subject_dir, &picture)?;
    let (sw, sh, subject_alpha) = refine_full_to_raster(&picture, &subject_map);
    if (sw, sh) != (w, h) {
        return Err("the region and subject rasters differ in size".into());
    }
    let (alpha, margin) = backdrop_alpha(&region, &subject_alpha, w as usize, h as usize);
    let labels = storylight_vision::segment::argmax(&out.scores, out.classes, out.w, out.h);
    let named: Vec<(usize, &str)> = BACKDROP_CLASSES.iter().map(|&c| (c, storylight_vision::ade20k::CLASSES[c])).collect();
    let shares = class_shares(&labels, out.w, out.h, &alpha, w as usize, h as usize, &named);
    let covered = alpha.iter().map(|&a| a as f64).sum::<f64>() / (alpha.len().max(1) as f64 * 255.0);
    let source = format!("model={model} backdrop classes=wall,floor,ceiling,bed,table less model={SUBJECT_MODEL} subject kept clear by {} px beside and {} px below raster={RASTER_LONG} v1", margin.0, margin.1);
    Ok(Backdrop { raster: AiRaster { w, h, alpha, source }, covered: covered as f32, margin_px: margin, class_shares: shares })
}

/// The picture at `path` the way the masks see it: the embedded preview (or the image), upright for its
/// EXIF orientation, at most the working size on its long side.
pub fn picture(path: &str) -> Result<RgbImage, String> {
    picture_at(path, Guided::default().work_long)
}

/// [`picture`] at a given working size (long side).
pub fn picture_at(path: &str, long: u32) -> Result<RgbImage, String> {
    let canon = storylight_ingest::pathkey::from_path(Path::new(path));
    let rgb = crate::guarded_decode(&canon, crate::preview_full_rgb_inner).ok_or_else(|| format!("{path} could not be decoded"))?;
    let o = storylight_ingest::orientation_of(Path::new(&canon));
    Ok(crate::subjects::upright(shrink(&rgb, long), o))
}

/// The working size the precise sky is solved at (Tech Lead 2767): twice the 2048 of the ordinary masks, so a twig a pixel or two wide at
/// the photo's own size is still a line.
pub const PRECISE_WORK_LONG: u32 = 4096;

/// The long side a PRECISE-edges raster is stored at (#861, Tech Lead 3949): twice the usual [`RASTER_LONG`]. Measured on the frames of
/// test raws: at 1024 the matte loses about half of a two-texel twig, at 2048 about a fifth of that, at 4096 nothing (research/861). The pipeline keeps
/// such a raster at its own size in its hi tier. Old precise rasters, stored at 1024, are read as they are.
pub const PRECISE_RASTER_LONG: u32 = 2048;

/// The SKY mask with PRECISE EDGES (#860): the colour key, the hybrid trimap it makes, and the closed-form matting solve of what is
/// left in doubt, at [`PRECISE_WORK_LONG`], cut to the usual stored raster. Seconds to tens of seconds (Church _T1A1363: 15 s at 4096), so
/// it runs in a task; `progress` is told how many of its 4 stages are done (decoded, labelled, keyed, solved).
pub fn make_precise(path: &str, progress: &mut dyn FnMut(usize)) -> Result<AiRaster, String> {
    availability("sky")?;
    let picture = picture_at(path, PRECISE_WORK_LONG)?;
    progress(1);
    let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
    let dir = crate::subjects::models_dir_for(model)?;
    let map = label_sky(&dir, &picture)?.0;
    progress(2);
    let p = storylight_vision::refine::resize_bilinear(&map, picture.width() as usize, picture.height() as usize);
    let radius = storylight_vision::refine::sky_key_radius(picture.width().max(picture.height()));
    let key = storylight_vision::refine::colour_key(&picture, &p, radius, storylight_vision::refine::SKY_KEY_SIGMA);
    let trimap = storylight_vision::matting::hybrid_trimap(&key, &p, 3);
    progress(3);
    let (alpha, _) = storylight_vision::matting::solve(&picture, &trimap, Some(&key), &storylight_vision::matting::Options::default());
    progress(4);
    let (w, h, bytes) = cut_to(&picture, &alpha, PRECISE_RASTER_LONG);
    let source = format!(
        "model={model} group=sky precise matting key sigma={} trimap=closeness>0.85&p>={} work={PRECISE_WORK_LONG} raster={PRECISE_RASTER_LONG} fog cue v2 glow v1",
        storylight_vision::refine::SKY_KEY_SIGMA,
        storylight_vision::matting::SKY_P_MIN
    );
    Ok(AiRaster { w, h, alpha: bytes, source })
}

/// `img` with its long side at most `long`.
fn shrink(img: &RgbImage, long: u32) -> RgbImage {
    let (w, h) = work_size(img.width(), img.height(), long);
    if (w, h) == img.dimensions() {
        img.clone()
    } else {
        imageops::resize(img, w, h, imageops::FilterType::Triangle)
    }
}

/// The soft map of group `g` over `picture`, at the model's output size.
fn label(dir: &Path, picture: &RgbImage, g: usize) -> Result<Map, String> {
    let (out, kind) = run_semantic(dir, picture)?;
    let mut maps = group_probs(&out.scores, out.classes, out.w, out.h, kind, &group_of_class(), GROUPS.len());
    Ok(maps.swap_remove(g))
}

/// ADE20K's "mountain" class: the competing class the model gives to fog, mist and haze lying in the land (#862 follow-up: JW, 145, "fog and
/// haze at or below the horizon are not sky"). In fog its probability averages 0.57-0.59 where sky's is 0.28-0.42; in clouds and clear sky it
/// is 0.00-0.02 (measured on Craggy 5247, 4310, 4326, 5978, 6981: research/fog/plan.md).
const FOG_CLASS: usize = 16;

/// How fogged a pixel is, from the model's "mountain" probability `mt`: 0 under 0.10, 1 over 0.25, a smooth step between.
fn fog_weight(mt: f32) -> f32 {
    let t = ((mt - 0.10) / 0.15).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The glow round a tree (#1046, JW 344): sky the model gave away beside a dark shape against a bright sky, taken back. A pixel the model gave little sky to but the fog
/// cue did NOT cut (the blocky halo the model leaves round a tree) is sky when it joins confident sky (the map is 0.8 or more) by steps that stay smooth (0.03) and near
/// the colour it started from (0.12). Only ever raises the sky map; it never enters a pixel the fog cue cut, so fog stays out, and the tree itself is too dark and too
/// far from the sky's colour to be reached. Works at 384 px wide; returns the maps as they were when nothing was raised, else the raised sky map and the fog map at the working size.
pub fn open_horizon(picture: &RgbImage, sky: &Map, fog: &Map) -> (Map, Map) {
    use storylight_vision::refine::resize_bilinear;
    const W: usize = 384;
    let h = ((W as f32 * picture.height() as f32 / picture.width().max(1) as f32).round() as usize).max(1);
    let small = imageops::resize(picture, W as u32, h as u32, imageops::FilterType::Triangle);
    let p = resize_bilinear(sky, W, h);
    let f = resize_bilinear(fog, W, h);
    let rgb = |i: usize| {
        let c = small.get_pixel((i % W) as u32, (i / W) as u32);
        [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
    };
    let dist = |a: [f32; 3], b: [f32; 3]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
    let sure = |i: usize| p.v[i] >= 0.8;
    let mut raised = vec![false; W * h];
    let mut seen: Vec<bool> = (0..W * h).map(sure).collect();
    let mut queue: std::collections::VecDeque<(usize, [f32; 3])> = (0..W * h).filter(|&i| seen[i]).map(|i| (i, rgb(i))).collect();
    while let Some((i, seed)) = queue.pop_front() {
        let (x, y) = (i % W, i / W);
        for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
            if nx >= W || ny >= h {
                continue;
            }
            let j = ny * W + nx;
            if seen[j] || f.v[j] > 0.3 {
                continue;
            }
            let c = rgb(j);
            if dist(c, rgb(i)) <= 0.03 && dist(c, seed) <= 0.12 {
                seen[j] = true;
                raised[j] = true;
                queue.push_back((j, seed));
            }
        }
    }
    if !raised.iter().any(|&b| b) {
        return (sky.clone(), fog.clone());
    }
    let (mut p2, mut f2) = (p, f);
    for i in 0..W * h {
        if raised[i] {
            p2.v[i] = p2.v[i].max(0.95);
            f2.v[i] = 0.0;
        }
    }
    (p2, f2)
}

/// The SKY map of `picture` with fog taken out, and the fog map itself: `p' = p * (1 - fog_weight(mountain))`, the one place the cue is
/// applied, so Clear sky, Whole sky and Precise edges all inherit it. Both maps at the model's output size.
fn label_sky(dir: &Path, picture: &RgbImage) -> Result<(Map, Map), String> {
    let (out, kind) = run_semantic(dir, picture)?;
    let mut maps = group_probs(&out.scores, out.classes, out.w, out.h, kind, &group_of_class(), GROUPS.len());
    let mut sky = maps.swap_remove(group_index("sky")?);
    let mut only_fog = vec![None; out.classes];
    if FOG_CLASS < out.classes {
        only_fog[FOG_CLASS] = Some(0);
    }
    let mut fog = group_probs(&out.scores, out.classes, out.w, out.h, kind, &only_fog, 1).swap_remove(0);
    for (p, f) in sky.v.iter_mut().zip(fog.v.iter_mut()) {
        *f = fog_weight(*f);
        *p *= 1.0 - *f;
    }
    Ok(open_horizon(picture, &sky, &fog))
}

/// One run of the ADE20K region model over `picture` (its landscape or portrait session, opened once and kept): the class scores.
fn run_semantic(dir: &Path, picture: &RgbImage) -> Result<(storylight_vision::segment::SemanticOut, Scores), String> {
    let landscape = picture.width() >= picture.height();
    let mut sessions = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    if !sessions.iter().any(|(l, _)| *l == landscape) {
        let (file, size) = if landscape { (LANDSCAPE_MODEL, (768, 512)) } else { (PORTRAIT_MODEL, (512, 768)) };
        let s = std::panic::catch_unwind(|| Semantic::open(&dir.join(file), Want::from_env(), OpenOptions::default(), Scores::Logits, size, &[]))
            .map_err(|_| "opening the segmentation model panicked".to_string())?
            .map_err(|e| format!("opening {file}: {e}"))?;
        sessions.push((landscape, s));
    }
    let s = &mut sessions.iter_mut().find(|(l, _)| *l == landscape).expect("just opened").1;
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.run(picture)))
        .map_err(|_| "the segmentation model panicked".to_string())?
        .map_err(|e| format!("running the segmentation model: {e}"))?;
    Ok((out, s.kind))
}

/// What the region model says a picture is made of (#789): the share of its pixels in each of ADE20K's 150 classes (each pixel in
/// the class the model scores highest), summing to 1, over the EXIF-upright working picture. The scene tags (sky, mountain, water,
/// waterfall, flower, beach, trees ...) are read from these shares, so a threshold can move without measuring a photo again.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassShares {
    pub shares: Vec<f32>,
    /// The model's own run time on this picture, milliseconds (the decode and the resize are not in it).
    pub run_ms: f32,
}

/// The class shares of a picture already decoded (see [`picture`]).
pub fn class_shares_of(picture: &RgbImage) -> Result<ClassShares, String> {
    let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
    let dir = crate::subjects::models_dir_for(model)?;
    let (out, _) = run_semantic(&dir, picture)?;
    let labels = storylight_vision::segment::argmax(&out.scores, out.classes, out.w, out.h);
    Ok(ClassShares { shares: shares_of_labels(&labels, out.classes), run_ms: out.timing.run_ms as f32 })
}

/// The scene shares (#789) of a preview `rgb` already decoded for the frame at `canon`: the picture the way the masks see it (upright,
/// at the working size), one run of the region model, the shares of each scene family. Also the model's own run time, in ms.
pub fn scene_shares_of_decoded(canon: &str, rgb: &RgbImage) -> Result<(crate::scene::SceneShares, f32), String> {
    let _span = storylight_flight::span("scene.shares", "analysis"); // the flight recorder (#763)
    let o = storylight_ingest::orientation_of(Path::new(canon));
    let picture = crate::subjects::upright(shrink(rgb, Guided::default().work_long), o);
    let c = class_shares_of(&picture)?;
    Ok((crate::scene::SceneShares::of_classes(&c.shares), c.run_ms))
}

/// The region model's class at each pixel of `picture` (#749), the one it scores highest: ADE20K's 0-based classes over the model's own output grid
/// (an eighth of its input), `(labels, w, h)`. The caller stretches them over the picture (nearest), as the research did.
pub fn class_labels_of(picture: &RgbImage) -> Result<(Vec<u8>, usize, usize), String> {
    let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
    let dir = crate::subjects::models_dir_for(model)?;
    let (out, _) = run_semantic(&dir, picture)?;
    Ok((storylight_vision::segment::argmax(&out.scores, out.classes, out.w, out.h), out.w, out.h))
}

/// Each class's share of `labels` (a class index per pixel).
pub fn shares_of_labels(labels: &[u8], classes: usize) -> Vec<f32> {
    let mut counts = vec![0u32; classes.max(1)];
    for &l in labels {
        if let Some(c) = counts.get_mut(l as usize) {
            *c += 1;
        }
    }
    let total = labels.len().max(1) as f32;
    counts.into_iter().map(|c| c as f32 / total).collect()
}

static FOREGROUND: Mutex<Option<Foreground>> = Mutex::new(None);

/// The salient object's probability over `picture`, at the model's 1024 square.
fn subject(dir: &Path, picture: &RgbImage) -> Result<Map, String> {
    let mut slot = FOREGROUND.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        // CPU only: BiRefNet on DirectML failed here (887A0007, the GPU stops answering), which would also
        // take the other model's GPU session down with it; on the CPU it takes ~5 s, as the trial measured.
        let m = std::panic::catch_unwind(|| Foreground::open(&dir.join(SUBJECT_MODEL), Want::Cpu, OpenOptions::default(), 1024))
            .map_err(|_| "opening the subject model panicked".to_string())?
            .map_err(|e| format!("opening {SUBJECT_MODEL}: {e}"))?;
        *slot = Some(m);
    }
    let model = slot.as_mut().expect("just opened");
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| model.run(picture)))
        .map_err(|_| "the subject model panicked".to_string())?
        .map(|(m, _)| m)
        .map_err(|e| format!("running the subject model: {e}"))
}

/// A map from the model, refined at the picture's own (working) size, which is what BiRefNet's edges want
/// (the trial: not the fast filter at a reduced size), and cut to a stored raster.
pub fn refine_full_to_raster(picture: &RgbImage, map: &Map) -> (u32, u32, Vec<u8>) {
    let g = Guided::default();
    let p = storylight_vision::refine::resize_bilinear(map, picture.width() as usize, picture.height() as usize);
    let refined = storylight_vision::refine::guided_filter(picture, &p, g.radius, g.eps);
    cut(picture, &refined)
}

fn cut(picture: &RgbImage, refined: &Map) -> (u32, u32, Vec<u8>) {
    cut_to(picture, refined, RASTER_LONG)
}

/// [`cut`] to a long side of `long`.
fn cut_to(picture: &RgbImage, refined: &Map, long: u32) -> (u32, u32, Vec<u8>) {
    let (w, h) = work_size(picture.width(), picture.height(), long);
    let small = storylight_vision::refine::resize_bilinear(refined, w as usize, h as usize);
    let alpha = small.v.iter().map(|&v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
    (w, h, alpha)
}

/// The SKY's labelled map, colour-keyed and then snapped to the picture's edges by the guided filter (the trial's order, #176), cut to
/// a stored raster. The picture is already at the working size, so the key runs at 2048 px at most. The key only ever lowers the map:
/// twigs, leaves and a treeline the model calls sky come out; sky it missed is not brought back.
pub fn refine_sky_to_raster(picture: &RgbImage, map: &Map) -> (u32, u32, Vec<u8>) {
    let p = storylight_vision::refine::resize_bilinear(map, picture.width() as usize, picture.height() as usize);
    let radius = storylight_vision::refine::sky_key_radius(picture.width().max(picture.height()));
    let keyed = storylight_vision::refine::colour_key(picture, &p, radius, storylight_vision::refine::SKY_KEY_SIGMA);
    let guide = Guide::new(picture, Guided::default());
    let refined = guide.apply_work(&guide.coeffs(&keyed));
    cut(picture, &refined)
}

/// How wide the band is along the sky's boundary with the land, in px at a working size whose long side is `long`: 10 px at 2048.
pub fn whole_sky_band(long: u32) -> usize {
    ((10.0 * long as f32 / 2048.0).round() as usize).max(3)
}

/// The WHOLE SKY selection of a picture whose model sky map is `p` (at the picture's size), #862: everything the model calls sky, clouds and
/// haze at full strength, and none of the land. The sky REGION is the union the #860 trimap uses, where `p` is over a half OR (over 0.4 AND
/// the colour is the sky's: closeness `key / p` over 0.85, which is what holds the open sky around a lone tree where the model says only
/// 0.5), with small holes (an enclosed non-sky blob under 0.1 % of the frame) filled. A pixel of it is SOLID (alpha 1) when a band's width
/// of the region lies all round it and no pixel the colour key calls surely not sky (closeness under 0.1: a twig, a branch against the sky
/// stays a twig, even here) lies within 3 px; clouds key as weaker sky, not as surely not, so they are solid. The colour key and the guided filter run
/// only in the rest: the band along the region's boundary with the non-sky classes and the stripes around twigs, never between cloud and
/// blue. With `precise` that same rest is the unknown of the #860 matting (the twigs' cores its foreground seeds), which then decides the
/// twigs' edges and the boundary alike.
pub fn whole_sky_alpha(picture: &RgbImage, p: &Map, fog: &Map, precise: bool) -> Map {
    use storylight_vision::{matting, refine};
    let (w, h) = (p.w, p.h);
    let long = picture.width().max(picture.height());
    let r = whole_sky_band(long);
    let key = refine::colour_key(picture, p, refine::sky_key_radius(long), refine::SKY_KEY_SIGMA);
    let closeness = |i: usize| (key.v[i] / p.v[i].max(0.05)).clamp(0.0, 1.0);
    let region0: Vec<bool> = (0..w * h).map(|i| p.v[i] >= 0.5 || (p.v[i] >= matting::SKY_P_MIN && closeness(i) > 0.85)).collect();
    // a hole the fog cue made (fog is not sky) is never filled back
    let fogged: Vec<bool> = fog.v.iter().map(|&f| f > 0.3).collect();
    let region = fill_small_holes(&region0, &fogged, w, h, 0.001);
    let sure_not = |i: usize| key.v[i] < 0.1;
    // a pixel the key calls surely not sky (a twig) takes a 3 px margin round it out of the solid interior, as the #860 trimap's unknown band
    // does; the interior is otherwise the region eroded by the band's width
    let twig: Vec<bool> = (0..w * h).map(|i| region[i] && sure_not(i)).collect();
    let near_twig = matting::erode(&twig.iter().map(|&b| !b).collect::<Vec<bool>>(), w, h, 3); // true where NO twig within 3 px
    let interior: Vec<bool> = matting::erode(&region, w, h, r).into_iter().enumerate().map(|(i, b)| b && near_twig[i]).collect();
    // far from the region: not within r px of it (the complement of its dilation)
    let outside_far = matting::erode(&region.iter().map(|&b| !b).collect::<Vec<bool>>(), w, h, r);
    if precise {
        let sure_not_p = matting::erode(&p.v.iter().map(|&v| v < 0.15).collect::<Vec<bool>>(), w, h, 3);
        // the twigs' own cores (the key surely says not sky) are the matting's foreground seeds, as they are; the margin round them
        // (not interior) is what it decides
        let twig_seed = &twig;
        let trimap: Vec<u8> = (0..w * h)
            .map(|i| if interior[i] { matting::SKY } else if outside_far[i] || sure_not_p[i] || twig_seed[i] { matting::NOT_SKY } else { matting::UNKNOWN })
            .collect();
        let (mut alpha, _) = matting::solve(picture, &trimap, Some(&key), &matting::Options::default());
        for i in 0..w * h {
            if interior[i] {
                alpha.v[i] = 1.0;
            }
        }
        return alpha;
    }
    let pre = Map {
        w,
        h,
        v: (0..w * h)
            .map(|i| if interior[i] { 1.0 } else if outside_far[i] || (region[i] && sure_not(i)) { 0.0 } else { key.v[i] })
            .collect(),
    };
    // at the picture's own size, whatever it is (the default working size would shrink a 4096 px picture, and the maps must match it)
    let guide = Guide::new(picture, Guided { work_long: long, ..Guided::default() });
    let mut refined = guide.apply_work(&guide.coeffs(&pre));
    for i in 0..w * h {
        if interior[i] {
            refined.v[i] = 1.0; // the filter must not thin a solid interior near a bright edge of the picture
        }
    }
    refined
}

/// `region` with its holes filled: a connected (4-way) piece of the NOT-region that does not touch the frame's edge, holds no `fogged` pixel and
/// is under `share` of the frame is part of the sky (a patch the model was unsure of in the middle of it).
fn fill_small_holes(region: &[bool], fogged: &[bool], w: usize, h: usize, share: f32) -> Vec<bool> {
    let limit = ((w * h) as f32 * share) as usize;
    let mut out = region.to_vec();
    let mut seen = vec![false; w * h];
    let mut stack = Vec::new();
    for s in 0..w * h {
        if region[s] || seen[s] {
            continue;
        }
        let mut cells = vec![s];
        let mut touches_edge = fogged[s];
        seen[s] = true;
        stack.push(s);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            if x == 0 || y == 0 || x + 1 == w || y + 1 == h || fogged[i] {
                touches_edge = true; // (or fog: a blob with any fogged pixel is left alone)
            }
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < w && ny < h {
                    let j = ny * w + nx;
                    if !region[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                        cells.push(j);
                    }
                }
            }
        }
        if !touches_edge && cells.len() < limit {
            for j in cells {
                out[j] = true;
            }
        }
    }
    out
}

/// [`whole_sky_alpha`] for a model map at the model's own size: resized to the picture, cut to a stored raster.
pub fn refine_whole_sky_to_raster(picture: &RgbImage, map: &Map, fog: &Map, precise: bool) -> (u32, u32, Vec<u8>) {
    let p = storylight_vision::refine::resize_bilinear(map, picture.width() as usize, picture.height() as usize);
    let f = storylight_vision::refine::resize_bilinear(fog, picture.width() as usize, picture.height() as usize);
    let alpha = whole_sky_alpha(picture, &p, &f, precise);
    cut_to(picture, &alpha, if precise { PRECISE_RASTER_LONG } else { RASTER_LONG })
}

/// One of the Sky mask's four selections (#862, #860): `whole` the whole sky or the clear sky (clouds weaker), `precise` with the
/// closed-form edge or not. The clear, ordinary one is [`make`]`(path, "sky")`; the others are made here. Returns the raster and the
/// number of stages it reports to `progress` (decoded, labelled, refined).
pub fn make_sky(path: &str, whole: bool, precise: bool, progress: &mut dyn FnMut(usize)) -> Result<AiRaster, String> {
    if !whole && !precise {
        progress(1);
        let r = make(path, "sky")?;
        progress(3);
        return Ok(r);
    }
    if !whole {
        return make_precise(path, &mut |d| progress(d.min(3)));
    }
    availability("sky")?;
    let long = if precise { PRECISE_WORK_LONG } else { Guided::default().work_long };
    let picture = picture_at(path, long)?;
    progress(1);
    let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
    let dir = crate::subjects::models_dir_for(model)?;
    let (map, fog) = label_sky(&dir, &picture)?;
    progress(2);
    let (w, h, alpha) = refine_whole_sky_to_raster(&picture, &map, &fog, precise);
    progress(3);
    let source = format!(
        "model={model} group=sky whole sky{} band={} key sigma={} work={long} raster={} fog cue v2 glow v1",
        if precise { " precise matting" } else { " guided" },
        whole_sky_band(picture.width().max(picture.height())),
        storylight_vision::refine::SKY_KEY_SIGMA,
        if precise { PRECISE_RASTER_LONG } else { RASTER_LONG }
    );
    Ok(AiRaster { w, h, alpha, source })
}

/// The labelled map snapped to the picture's edges by the guided filter and cut to a stored raster.
pub fn refine_to_raster(picture: &RgbImage, map: &Map) -> (u32, u32, Vec<u8>) {
    let guide = Guide::new(picture, Guided::default());
    let refined = guide.apply_work(&guide.coeffs(map));
    cut(picture, &refined)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #789: the shares are counts over the pixels, sum to 1, and a class that is not there is 0.
    #[test]
    fn class_shares_count_the_pixels_of_each_class() {
        let labels = [2u8, 2, 2, 16, 21, 21, 4, 4, 4, 4];
        let s = shares_of_labels(&labels, 150);
        assert_eq!(s.len(), 150);
        assert!((s[2] - 0.3).abs() < 1e-6 && (s[16] - 0.1).abs() < 1e-6 && (s[21] - 0.2).abs() < 1e-6 && (s[4] - 0.4).abs() < 1e-6);
        assert_eq!(s[0], 0.0);
        assert!((s.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert_eq!(shares_of_labels(&[], 3), vec![0.0, 0.0, 0.0], "an empty picture has no shares");
    }

    #[test]
    fn group_names_are_the_trials_and_plants_is_foliage() {
        for n in GROUP_NAMES {
            assert!(target(n).is_ok(), "{n}");
        }
        assert_eq!(group_index("plants"), group_index("foliage"));
        let a = AiRaster { w: 2, h: 1, alpha: vec![1, 2], source: String::new() };
        assert_eq!(a.id(), AiRaster { source: "other".into(), ..a.clone() }.id(), "the id is the raster's content");
        assert_ne!(a.id(), AiRaster { alpha: vec![1, 3], ..a.clone() }.id());
        assert!(group_index("cat").unwrap_err().contains("sky"), "the error names the choices");
        assert_eq!(GROUPS.len() + 1, GROUP_NAMES.len(), "the groups of the small model, and the subject");
        assert!(matches!(target("subject"), Ok(Target::Subject)));
    }

    /// #908: the backdrop is the wall and floor less the subject AND a margin around it, so the creases right under the subject (its feet, its seat) are
    /// left alone: the margin is a share of the subject's box height, further below the subject than beside it, and the mask fades in past it.
    #[test]
    fn the_backdrop_keeps_clear_of_the_subject_and_further_below_it_than_beside_it() {
        let (w, h) = (400usize, 400usize);
        // wall and floor everywhere but the right quarter; the subject a 200-row block in the middle (rows 100..300, columns 150..230)
        let region: Vec<u8> = (0..w * h).map(|i| if i % w < 300 { 255 } else { 0 }).collect();
        let subject: Vec<u8> = (0..w * h).map(|i| if (150..230).contains(&(i % w)) && (100..300).contains(&(i / w)) { 255 } else { 0 }).collect();
        let (a, used) = backdrop_alpha(&region, &subject, w, h);
        let (side, below) = backdrop_margins(200);
        assert_eq!(used, (side, below));
        assert_eq!((side, below), (6, 12), "3 % and 6 % of a 200 px box");
        assert!(below > side, "more room below the subject than beside it");
        let at = |x: usize, y: usize| a[y * w + x];
        assert_eq!(at(190, 200), 0, "not on the subject");
        // a crease band just below the subject (its feet) is left alone, all of it within the margin below
        for dy in 0..=below - 4 {
            assert_eq!(at(190, 300 + dy), 0, "{dy} px under the feet");
        }
        assert_eq!(at(150, 300 + 2), 0, "nor under the corner");
        // beside it, the margin is the smaller one: the same distance that is clear below is open beside
        let d = side + 3;
        assert!(at(229 + d, 200) > 0, "{d} px to the side is past the sideways margin: {}", at(229 + d, 200));
        assert_eq!(at(299 - 0, 200), 255, "far from the subject on the wall: all of it");
        assert_eq!(at(10, 10), 255, "the open wall");
        assert_eq!(at(350, 10), 0, "outside the wall and floor: nothing");
        // it fades in below the margin: monotone along a column under the subject, and full well below
        let col: Vec<u8> = (300..400).map(|y| at(190, y)).collect();
        assert!(col.windows(2).all(|p| p[0] <= p[1]), "fades in: {col:?}");
        assert_eq!(col[col.len() - 1], 255, "well under the subject: all of it");
        // no subject: the whole region, and no margin
        let (none, used) = backdrop_alpha(&region, &vec![0u8; w * h], w, h);
        assert_eq!((none, used), (region.clone(), (0, 0)));
        // a small subject still gets a margin
        assert_eq!(backdrop_margins(20), (BACKDROP_MARGIN_MIN_PX, BACKDROP_MARGIN_MIN_PX.max(1)));
    }

    #[test]
    fn growing_a_mask_reaches_further_in_the_directions_asked() {
        let (w, h) = (21usize, 21usize);
        let mut m = vec![false; w * h];
        m[10 * w + 10] = true; // one pixel in the middle
        let g = grow(&m, w, h, 2, 1, 4); // across 2, upward 1, downward 4
        let at = |x: usize, y: usize| g[y * w + x];
        assert!(at(12, 10) && !at(13, 10), "2 across");
        assert!(at(10, 9) && !at(10, 8), "1 up");
        assert!(at(10, 14) && !at(10, 15), "4 down");
        assert_eq!(g.iter().filter(|&&b| b).count(), 5 * (1 + 1 + 4), "a 5 x 6 block");
    }

    /// #908 (Tech Lead's ruling): the mask says what it is made of by class, so a room shot (a lot of bed and table) shows itself.
    #[test]
    fn the_mask_says_what_it_is_made_of_by_class() {
        // a 4 x 2 label grid over a 8 x 4 mask: wall, wall, floor, bed / wall, wall, floor, table; the mask is full except its last column
        let labels: Vec<u8> = vec![0, 0, 3, 7, 0, 0, 3, 15];
        let alpha: Vec<u8> = (0..8 * 4).map(|i| if i % 8 == 7 { 0 } else { 255 }).collect();
        let named: Vec<(usize, &str)> = vec![(0, "wall"), (3, "floor"), (7, "bed"), (15, "table")];
        let s = class_shares(&labels, 4, 2, &alpha, 8, 4, &named);
        let get = |n: &str| s.iter().find(|(k, _)| k == n).map(|(_, v)| *v).unwrap_or(0.0);
        // wall 16 px, floor 8, bed 2, table 2 (the last label column's cells are half off), 28 in all
        assert!((s.iter().map(|(_, v)| v).sum::<f32>() - 1.0).abs() < 1e-4, "{s:?}");
        assert!(get("wall") > get("floor") && get("floor") > get("bed") && get("bed") == get("table") && get("bed") > 0.0, "{s:?}");
        assert!(s.windows(2).all(|p| p[0].1 >= p[1].1), "largest first: {s:?}");
        // a class outside the list is "other", and a share under half a percent is left out
        let s = class_shares(&[0, 99], 2, 1, &[255, 255], 2, 1, &named);
        assert_eq!(s.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["wall", "other"], "{s:?}");
        assert!(class_shares(&[0], 1, 1, &[0], 1, 1, &named).is_empty(), "an empty mask has no shares");
        // said as the task says it
        let said = class_shares_text(&[("wall".into(), 0.61), ("floor".into(), 0.30), ("bed".into(), 0.09)]);
        assert_eq!(said, "wall 61%, floor 30%, bed 9%");
    }

    #[test]
    fn the_backdrop_classes_are_what_a_paper_backdrop_reads_as() {
        let names: Vec<&str> = BACKDROP_CLASSES.iter().map(|&c| storylight_vision::ade20k::CLASSES[c]).collect();
        assert_eq!(names, ["wall", "floor", "ceiling", "bed", "table"], "calibrated on a studio shoot (#908)");
    }

    /// A blue-over-green picture whose label has its edge a few rows low (the model's map is coarse): the
    /// raster follows the picture's edge, not the label's, and keeps the picture's shape. (The guided filter
    /// moves an edge that is near the picture's own, within its radius; a label wrong over a whole flat area
    /// it cannot fix, and the model is not asked to be.)
    #[test]
    fn the_raster_follows_the_pictures_edge_not_the_labels() {
        let (w, h) = (300u32, 200u32);
        // the picture's real sky/ground edge is at row 100
        let picture = RgbImage::from_fn(w, h, |_, y| if y < 100 { image::Rgb([90, 140, 230]) } else { image::Rgb([60, 140, 50]) });
        // the label, at the picture's size, puts the edge at row 105
        let mut map = Map::new(w as usize, h as usize, 0.0);
        for y in 0..105usize {
            for x in 0..w as usize {
                map.v[y * w as usize + x] = 1.0;
            }
        }
        let (rw, rh, alpha) = refine_to_raster(&picture, &map);
        assert_eq!((rw, rh), (300, 200), "a picture under the long side keeps its size");
        assert_eq!(alpha.len(), (rw * rh) as usize);
        let at = |x: u32, y: u32| alpha[(y * rw + x) as usize];
        assert!(at(150, 20) > 240, "sky is in: {}", at(150, 20));
        assert!(at(150, 180) < 15, "ground is out: {}", at(150, 180));
        assert!(at(150, 96) > 190, "sky just above the picture's edge is in: {}", at(150, 96));
        // the label says 255 down to row 104; the picture's edge is at 100, and the raster is pulled toward it
        assert!(at(150, 101) < 200, "ground just below the edge is drawn down from the label's full sky: {}", at(150, 101));
        assert!(at(150, 101) < at(150, 96), "and the sky above stays more selected than the ground below");
        assert!(at(150, 125) < 15, "further below it (past the filter's radius) is out: {}", at(150, 125));
    }

    /// The subject's refinement: a label that is a blurry blob over a sharp object keeps the object.
    /// #151: sky the model says over a patch with a twig across it: the guided filter alone leaves the twig in the sky mask (the map is flat
    /// there, so there is no edge to move); the sky raster takes it out and keeps the sky around it.
    #[test]
    fn the_sky_raster_takes_a_twig_out_that_the_guided_raster_keeps() {
        let picture = RgbImage::from_fn(256, 128, |x, _| if (120..123).contains(&x) { image::Rgb([60, 50, 40]) } else { image::Rgb([200, 215, 235]) });
        let all_sky = Map { w: 32, h: 16, v: vec![1.0; 32 * 16] };
        let (w, _, guided) = refine_to_raster(&picture, &all_sky);
        let (w2, _, sky) = refine_sky_to_raster(&picture, &all_sky);
        assert_eq!(w, w2);
        let at = |a: &[u8], x: usize, y: usize| a[y * w as usize + x];
        let (tx, ty) = (121usize, 64usize); // the raster is the picture's size here (never enlarged)
        assert!(at(&guided, tx, ty) > 200, "the guided filter keeps the twig: {}", at(&guided, tx, ty));
        assert!(at(&sky, tx, ty) < 60, "the sky raster takes it out: {}", at(&sky, tx, ty));
        assert!(at(&sky, 20, ty) > 200 && at(&sky, w as usize - 20, ty) > 200, "and keeps the sky: {} {}", at(&sky, 20, ty), at(&sky, w as usize - 20, ty));
    }

    /// #151, on real frames (needs the region model and the frames, so it is ignored by default): the sky key keeps at least 90 % of the
    /// model's confident sky (> 0.8) on the dusk and sunset frames the old spread faded (Juniper Picnic 91 _T1A5896, Craggy Sunset _T1A5292,
    /// Aruba GP_1293), and the key plus the guided filter on a 2048 px frame takes well under a second. `SL_SKY_FRAMES` holds the picture
    /// files, `;` between them (the 2048 px PNGs of the #176 study).
    #[test]
    #[ignore]
    fn the_sky_key_keeps_the_confident_sky_on_the_dusk_frames() {
        let Ok(list) = std::env::var("SL_SKY_FRAMES") else { return };
        for file in list.split(';').filter(|f| !f.is_empty()) {
            let picture = image::open(file).unwrap_or_else(|e| panic!("{file}: {e}")).to_rgb8();
            let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
            let dir = crate::subjects::models_dir_for(model).expect("the region model");
            let g = group_index("sky").unwrap();
            let map = label(&dir, &picture, g).expect("the sky map");
            let p = storylight_vision::refine::resize_bilinear(&map, picture.width() as usize, picture.height() as usize);
            let t = std::time::Instant::now();
            let radius = storylight_vision::refine::sky_key_radius(picture.width().max(picture.height()));
            let keyed = storylight_vision::refine::colour_key(&picture, &p, radius, storylight_vision::refine::SKY_KEY_SIGMA);
            let key_ms = t.elapsed().as_secs_f64() * 1000.0;
            let t = std::time::Instant::now();
            let _ = refine_sky_to_raster(&picture, &map);
            let all_ms = t.elapsed().as_secs_f64() * 1000.0;
            let sky: Vec<usize> = (0..p.v.len()).filter(|&i| p.v[i] > 0.8).collect();
            assert!(!sky.is_empty(), "{file}: the model finds a confident sky");
            let kept = sky.iter().filter(|&&i| keyed.v[i] > 0.5).count() as f32 / sky.len() as f32;
            eprintln!("{file}: {}x{} kept {:.3} of the confident sky; colour_key {key_ms:.0} ms; key + guided filter + cut {all_ms:.0} ms", picture.width(), picture.height(), kept);
            assert!(kept >= 0.9, "{file}: the key keeps at least 90 % of the confident sky: {kept}");
        }
    }

    /// #860, on real frames (ignored: needs the region model and the frames): the sky key, the hybrid trimap and the closed-form solve on
    /// each picture of `SL_MATTING_FRAMES` (`;` between them), printing the unknown share, the pieces, the iterations and the milliseconds
    /// of each step, and writing the key and the solved alpha as 8-bit PNGs into `SL_MATTING_OUT` for a look at 1:1.
    #[test]
    #[ignore]
    fn precise_edges_cost_and_look() {
        use storylight_vision::{matting, refine};
        let Ok(list) = std::env::var("SL_MATTING_FRAMES") else { return };
        let out = std::env::var("SL_MATTING_OUT").ok();
        for file in list.split(';').filter(|f| !f.is_empty()) {
            let picture = image::open(file).unwrap_or_else(|e| panic!("{file}: {e}")).to_rgb8();
            let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
            let dir = crate::subjects::models_dir_for(model).expect("the region model");
            let t = std::time::Instant::now();
            let map = label(&dir, &picture, group_index("sky").unwrap()).expect("the sky map");
            let model_ms = t.elapsed().as_secs_f64() * 1000.0;
            let p = refine::resize_bilinear(&map, picture.width() as usize, picture.height() as usize);
            let t = std::time::Instant::now();
            let radius = refine::sky_key_radius(picture.width().max(picture.height()));
            let key = refine::colour_key(&picture, &p, radius, refine::SKY_KEY_SIGMA);
            let key_ms = t.elapsed().as_secs_f64() * 1000.0;
            let trimap = matting::hybrid_trimap(&key, &p, 3);
            let t = std::time::Instant::now();
            let (alpha, stats) = matting::solve(&picture, &trimap, Some(&key), &matting::Options::default());
            let solve_ms = t.elapsed().as_secs_f64() * 1000.0;
            let mp = (picture.width() * picture.height()) as f64 / 1e6;
            // the open sky (what the trimap held as sky before its erosion) must come out as sky: >= 0.95 on Church 1363 (Tech Lead 2767)
            let open: Vec<usize> = (0..p.v.len()).filter(|&i| key.v[i] / p.v[i].max(0.05) > 0.85 && p.v[i] >= matting::SKY_P_MIN).collect();
            let fill = if open.is_empty() { 1.0 } else { open.iter().map(|&i| alpha.v[i]).sum::<f32>() / open.len() as f32 };
            eprintln!("{file}: the open sky comes out {fill:.3}");
            if file.contains("1363") {
                assert!(fill >= 0.95, "{file}: the open sky is filled after the solve: {fill}");
            }
            eprintln!(
                "{file}: {}x{} ({mp:.1} MP): model {model_ms:.0} ms, key {key_ms:.0} ms, unknown {:.1}% ({} px) in {} piece(s){}, {} iterations, solve {solve_ms:.0} ms ({:.1} s/MP)",
                picture.width(),
                picture.height(),
                100.0 * stats.unknown as f64 / (picture.width() * picture.height()) as f64,
                stats.unknown,
                stats.pieces,
                if stats.split { " (split)" } else { "" },
                stats.iterations,
                solve_ms / 1000.0 / mp
            );
            if let Some(dir) = &out {
                let stem = std::path::Path::new(file).file_stem().unwrap().to_string_lossy().to_string();
                let png = |m: &Map, tag: &str| {
                    let g = image::GrayImage::from_raw(m.w as u32, m.h as u32, m.v.iter().map(|&v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect()).unwrap();
                    g.save(std::path::Path::new(dir).join(format!("{stem}_{tag}.png"))).unwrap();
                };
                png(&key, "key");
                png(&alpha, "matte");
            }
        }
    }

    fn no_fog(map: &Map) -> Map {
        Map { w: map.w, h: map.h, v: vec![0.0; map.v.len()] }
    }

    #[test]
    fn the_fog_weight_is_zero_in_sky_one_in_fog_and_smooth_between() {
        assert_eq!(fog_weight(0.0), 0.0);
        assert_eq!(fog_weight(0.10), 0.0);
        assert_eq!(fog_weight(0.25), 1.0);
        assert_eq!(fog_weight(0.9), 1.0);
        let mid = fog_weight(0.175);
        assert!((mid - 0.5).abs() < 1e-6, "{mid}");
    }

    /// A sky of blue with white clouds over dark ground, a twig rising from the ground across the boundary, and a model map that says "sky" for
    /// everything above the ground (cloud and blue alike), at the model's coarse size.
    fn sky_and_clouds() -> (RgbImage, Map) {
        let (w, h, horizon) = (256usize, 192usize, 134usize);
        let cloud = |x: usize, y: usize| ((x as f32 - 70.0) / 22.0).powi(2) + ((y as f32 - 50.0) / 12.0).powi(2) < 1.0 || ((x as f32 - 190.0) / 18.0).powi(2) + ((y as f32 - 80.0) / 9.0).powi(2) < 1.0;
        let twig = |x: usize, y: usize| (x == 100 || x == 101) && y > 100;
        let mut seed = 3u32;
        let picture = RgbImage::from_fn(w as u32, h as u32, |x, y| {
            let (x, y) = (x as usize, y as usize);
            let base = if twig(x, y) { [50.0, 42.0, 34.0] } else if y >= horizon { [30.0, 40.0, 26.0] } else if cloud(x, y) { [245.0, 245.0, 250.0] } else { [110.0, 160.0, 235.0] };
            image::Rgb([0, 1, 2].map(|c| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (base[c] + ((seed >> 16) & 0xff) as f32 / 255.0 * 3.0 - 1.5).clamp(0.0, 255.0) as u8
            }))
        });
        // the model's map at 1/8 size: sky (cloud or blue) = 1 above the horizon, 0 below it
        let (mw, mh) = (w / 8, h / 8);
        let map = Map { w: mw, h: mh, v: (0..mw * mh).map(|i| if ((i / mw) * 8 + 4) < horizon { 1.0 } else { 0.0 }).collect() };
        (picture, map)
    }

    /// #862: the same frame in the two choices. Clear sky keeps today's behaviour (the clouds come out weaker than the blue); Whole sky has
    /// the clouds and the blue both at full strength and the ground not at all; a twig that crosses the boundary into the sky keeps a clean
    /// edge in both (inside the band it is keyed out).
    #[test]
    fn whole_sky_has_clouds_at_full_strength_and_clear_sky_keeps_them_weaker() {
        let (picture, map) = sky_and_clouds();
        let (w, _, clear) = refine_sky_to_raster(&picture, &map);
        let (w2, _, whole) = refine_whole_sky_to_raster(&picture, &map, &no_fog(&map), false);
        assert_eq!(w, w2);
        let at = |a: &[u8], x: usize, y: usize| a[y * w as usize + x] as f32 / 255.0;
        // the cloud centre, the blue beside it, the ground, the twig inside the band (the band is 3 px at this small size)
        let (cloud, blue, ground, twig_in_band) = ((70, 50), (140, 50), (60, 170), (100, 134));
        assert!(at(&clear, cloud.0, cloud.1) < at(&clear, blue.0, blue.1) - 0.1, "Clear sky: the cloud is weaker than the blue: {} vs {}", at(&clear, cloud.0, cloud.1), at(&clear, blue.0, blue.1));
        assert!(at(&whole, cloud.0, cloud.1) >= 0.95 && at(&whole, blue.0, blue.1) >= 0.95, "Whole sky: cloud {} blue {}", at(&whole, cloud.0, cloud.1), at(&whole, blue.0, blue.1));
        assert!(at(&whole, ground.0, ground.1) <= 0.05 && at(&clear, ground.0, ground.1) <= 0.05, "the ground is not sky in either choice");
        // a twig well inside the sky stays a twig in Whole sky too (the colour key calls it surely not sky, so it is not solid)
        assert!(at(&whole, 100, 115) <= 0.2, "the twig inside the region is not solid in Whole sky: {}", at(&whole, 100, 115));
        assert!(at(&whole, twig_in_band.0, twig_in_band.1) < 0.5 && at(&clear, twig_in_band.0, twig_in_band.1) < 0.5, "the twig is keyed out near the boundary in both: {} / {}", at(&whole, twig_in_band.0, twig_in_band.1), at(&clear, twig_in_band.0, twig_in_band.1));
    }

    /// #861: a precise-edges raster is stored 2048 on its long side (the usual ones 1024), whatever the picture's shape, and never upscaled.
    #[test]
    fn a_precise_raster_is_cut_to_2048_on_its_long_side_and_the_usual_to_1024() {
        let map = |w: usize, h: usize| Map { w, h, v: vec![0.5; w * h] };
        for (pw, ph) in [(4096u32, 2732u32), (2732, 4096), (3000, 3000)] {
            let picture = RgbImage::from_pixel(pw, ph, image::Rgb([10, 20, 30]));
            let m = map(pw as usize, ph as usize);
            let (w, h, a) = cut_to(&picture, &m, PRECISE_RASTER_LONG);
            assert_eq!(w.max(h), 2048, "{pw}x{ph}");
            assert_eq!(a.len(), (w * h) as usize);
            let (w1, h1, _) = cut(&picture, &m);
            assert_eq!(w1.max(h1), 1024, "{pw}x{ph}");
            assert_eq!((w * ph).abs_diff(h * pw) <= pw.max(ph), true, "the shape is the picture's: {w}x{h} of {pw}x{ph}");
        }
        let small = RgbImage::from_pixel(800, 500, image::Rgb([1, 2, 3]));
        assert_eq!(cut_to(&small, &map(800, 500), PRECISE_RASTER_LONG).0, 800, "a small picture is not upscaled");
    }

    /// #862 + #860: Whole sky with Precise edges: the band along the boundary is solved by the matting, the interior stays solid. (A twig the
    /// model calls sky inside the interior is held as sky here, so it is NOT taken out: the matting decides only the band.)
    #[test]
    fn whole_sky_with_precise_edges_solves_only_the_band_and_keeps_the_interior_solid() {
        let (picture, map) = sky_and_clouds();
        let (w, _, plain) = refine_whole_sky_to_raster(&picture, &map, &no_fog(&map), false);
        let (_, _, precise) = refine_whole_sky_to_raster(&picture, &map, &no_fog(&map), true);
        let at = |a: &[u8], x: usize, y: usize| a[y * w as usize + x] as f32 / 255.0;
        assert!(at(&precise, 70, 50) >= 0.95 && at(&precise, 140, 50) >= 0.95, "cloud and blue stay full: {} {}", at(&precise, 70, 50), at(&precise, 140, 50));
        assert!(at(&precise, 60, 170) <= 0.05, "the ground is not sky: {}", at(&precise, 60, 170));
        let differ = (0..plain.len()).filter(|&i| (plain[i] as i32 - precise[i] as i32).abs() > 40).count();
        assert!(differ < plain.len() / 20, "the two differ only along the boundary: {differ} of {} px", plain.len());
    }

    /// #862, on real frames (ignored): Clear sky and Whole sky of each picture of `SL_SKY_FRAMES` (`;` between them), written as 8-bit PNGs
    /// into `SL_MATTING_OUT` for a look, with the cloud-to-blue ratio printed (the mean of the selection where the model is sure of sky).
    #[test]
    #[ignore]
    fn whole_sky_against_clear_sky_on_real_frames() {
        let (Ok(list), Ok(out)) = (std::env::var("SL_SKY_FRAMES"), std::env::var("SL_MATTING_OUT")) else { return };
        for file in list.split(';').filter(|f| !f.is_empty()) {
            let picture = image::open(file).unwrap_or_else(|e| panic!("{file}: {e}")).to_rgb8();
            let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
            let dir = crate::subjects::models_dir_for(model).expect("the region model");
            let (map, fogmap) = label_sky(&dir, &picture).expect("the sky map");
            let map_old = label(&dir, &picture, group_index("sky").unwrap()).expect("the sky map");
            let up = |m: &Map| storylight_vision::refine::resize_bilinear(m, picture.width() as usize, picture.height() as usize);
            let p = up(&map);
            let fog = up(&fogmap);
            let p_old = up(&map_old);
            let t = std::time::Instant::now();
            let clear_of = |p: &Map| {
                let radius = storylight_vision::refine::sky_key_radius(picture.width().max(picture.height()));
                let keyed = storylight_vision::refine::colour_key(&picture, p, radius, storylight_vision::refine::SKY_KEY_SIGMA);
                let guide = Guide::new(&picture, Guided { work_long: picture.width().max(picture.height()), ..Guided::default() });
                guide.apply_work(&guide.coeffs(&keyed))
            };
            let clear = clear_of(&p);
            let clear_ms = t.elapsed().as_secs_f64() * 1000.0;
            let t = std::time::Instant::now();
            let whole = whole_sky_alpha(&picture, &p, &fog, false);
            let whole_ms = t.elapsed().as_secs_f64() * 1000.0;
            let sure: Vec<usize> = (0..p.v.len()).filter(|&i| p.v[i] > 0.9).collect();
            let mean = |m: &Map| sure.iter().map(|&i| m.v[i]).sum::<f32>() / sure.len().max(1) as f32;
            // the guards of #862 (Tech Lead 2777): the open sky is held (Church 1363), the lit twigs stay out (Biltmore 7752), the dark clouds stay in
            // (Craggy 5292); the numbers are printed for every frame
            let radius = storylight_vision::refine::sky_key_radius(picture.width().max(picture.height()));
            let key = storylight_vision::refine::colour_key(&picture, &p, radius, storylight_vision::refine::SKY_KEY_SIGMA);
            let clos = |i: usize| (key.v[i] / p.v[i].max(0.05)).clamp(0.0, 1.0);
            let open: Vec<usize> = (0..p.v.len()).filter(|&i| clos(i) > 0.85 && p.v[i] >= 0.4).collect();
            let twigs: Vec<usize> = (0..p.v.len()).filter(|&i| p.v[i] >= 0.5 && key.v[i] < 0.1).collect();
            let sure_not_share = (0..sure.len()).filter(|&k| key.v[sure[k]] < 0.1).count() as f32 / sure.len().max(1) as f32;
            let avg = |m: &Map, ix: &[usize]| if ix.is_empty() { f32::NAN } else { ix.iter().map(|&i| m.v[i]).sum::<f32>() / ix.len() as f32 };
            eprintln!("{file}: Whole: open sky {:.3} ({} px), twigs in the region {:.3} ({} px), where the model is sure of sky {:.1}% are surely-not by the key", avg(&whole, &open), open.len(), avg(&whole, &twigs), twigs.len(), 100.0 * sure_not_share);
            // the plain Whole sky runs at the working size (2048) in the app: its guard is on a 2048 px frame; Whole + Precise runs at 4096 and its
            // guard is on the 4096 px frame
            let long = picture.width().max(picture.height());
            if file.contains("1363") && long <= 2048 {
                assert!(avg(&whole, &open) >= 0.95, "{file}: Whole sky holds the open sky: {}", avg(&whole, &open));
            }
            if file.contains("1363") && long > 2048 {
                let precise = whole_sky_alpha(&picture, &p, &fog, true);
                eprintln!("{file}: Whole + Precise: twigs in the region {:.3}, open sky {:.3}", avg(&precise, &twigs), avg(&precise, &open));
                assert!(avg(&precise, &twigs) <= 0.2, "{file}: Whole + Precise keeps the twigs out: {}", avg(&precise, &twigs));
            }
            // FOG (JW 145): per frame (by file stem) a hand-set horizon row (rows above are clear sky) and a box of fog (x0, y0, x1, y1), at 2048 px
            let stem = std::path::Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let (horizon, fog_box): (usize, Option<(usize, usize, usize, usize)>) = match stem {
                "5247" => (600, Some((0, 720, 1400, 1250))),
                "6981" => (560, Some((700, 640, 1500, 720))),
                "4310" | "4326" => (520, None),
                "5978" => (330, None),
                _ => (0, None),
            };
            if horizon > 0 {
                let (w, h) = (p.w, p.h);
                let (horizon, scale) = (horizon * h / 1366, 1.0);
                let _ = scale;
                let whole_old = whole_sky_alpha(&picture, &p_old, &no_fog(&p_old), false);
                let clear_old = clear_of(&p_old);
                let above: Vec<usize> = (0..w * h).filter(|&i| i / w < horizon && p_old.v[i] >= 0.5).collect();
                let lost = |new: &Map, old: &Map| above.iter().filter(|&&i| old.v[i] >= 0.5 && new.v[i] < 0.5).count() as f32 / above.len().max(1) as f32;
                eprintln!("{file}: fog: clear sky above the horizon lost: Clear {:.3}% Whole {:.3}%", 100.0 * lost(&clear, &clear_old), 100.0 * lost(&whole, &whole_old));
                assert!(lost(&clear, &clear_old) <= 0.02 && lost(&whole, &whole_old) <= 0.02, "{file}: the clear sky above the ridges loses over 2%");
                if let Some((x0, y0, x1, y1)) = fog_box {
                    let boxed: Vec<usize> = (y0 * h / 1366..y1 * h / 1366).flat_map(|y| (x0..x1.min(w)).map(move |x| y * w + x)).filter(|&i| p_old.v[i] >= 0.5).collect();
                    let kept = |m: &Map| boxed.iter().filter(|&&i| m.v[i] > 0.5).count() as f32 / boxed.len().max(1) as f32;
                    eprintln!("{file}: fog box ({} px the old model calls sky) still selected: Clear {:.1}% (was {:.1}%), Whole {:.1}% (was {:.1}%)", boxed.len(), 100.0 * kept(&clear), 100.0 * kept(&clear_old), 100.0 * kept(&whole), 100.0 * kept(&whole_old));
                    assert!(kept(&clear) <= 0.05 && kept(&whole) <= 0.05, "{file}: the fog is still sky");
                }
            }
            // GLOW (JW 344, #1046): the halo the model leaves round the fir against the bright sky comes back: the sunset frame holds more sky than the model alone gave (35.6% before the glow, 35.9% with it)
            if stem == "2944" {
                let share = clear.v.iter().filter(|&&v| v > 0.5).count() as f32 / clear.v.len() as f32;
                eprintln!("{file}: sunset: Clear sky share {:.2}%", 100.0 * share);
                assert!(share >= 0.357, "{file}: the glow round the fir is lost: Clear sky {:.2}%", 100.0 * share);
            }
            if file.contains("7752") {
                assert!(avg(&whole, &twigs) <= 0.2 || twigs.is_empty(), "{file}: the lit twigs stay out of Whole sky: {}", avg(&whole, &twigs));
            }
            if stem == "5978" {
                assert!(mean(&whole) >= 0.9, "{file}: the dark clouds stay in Whole sky: {}", mean(&whole));
            }
            if file.contains("5292") {
                assert!(mean(&whole) >= 0.9, "{file}: the dark clouds stay in Whole sky: {}", mean(&whole));
            }
            eprintln!("{file}: where the model is sure of sky ({} px) the mean selection is Clear {:.3}, Whole {:.3} (Clear {clear_ms:.0} ms, Whole {whole_ms:.0} ms)", sure.len(), mean(&clear), mean(&whole));
            let stem = std::path::Path::new(file).file_stem().unwrap().to_string_lossy().to_string();
            for (m, tag) in [(&clear, "clear"), (&whole, "whole")] {
                let g = image::GrayImage::from_raw(m.w as u32, m.h as u32, m.v.iter().map(|&v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect()).unwrap();
                g.save(std::path::Path::new(&out).join(format!("{stem}_{tag}.png"))).unwrap();
            }
        }
    }

    /// #862: a small unsure patch inside the sky is filled, a big one (or one touching the frame's edge) is not.
    #[test]
    fn small_holes_in_the_sky_region_are_filled_and_big_ones_are_not() {
        let (w, h) = (100usize, 100usize);
        let mut region = vec![true; w * h];
        for y in 40..43 {
            for x in 40..43 {
                region[y * w + x] = false; // 9 px: under 0.1 % of 10000? no: 0.1 % is 10 px, so this one is filled
            }
        }
        for y in 60..70 {
            for x in 60..70 {
                region[y * w + x] = false; // 100 px: kept as a hole
            }
        }
        for x in 0..5 {
            region[x] = false; // touches the edge: it is the frame's own non-sky
        }
        let mut fogged = vec![false; w * h];
        for y in 80..83 {
            for x in 20..23 {
                region[y * w + x] = false; // 9 px, small, but fog made it: it stays a hole
                fogged[y * w + x] = true;
            }
        }
        let out = fill_small_holes(&region, &fogged, w, h, 0.001);
        assert!(out[41 * w + 41], "the small hole is filled");
        assert!(!out[65 * w + 65], "the big hole stays");
        assert!(!out[2], "a piece at the frame's edge stays");
        assert!(!out[81 * w + 21], "a small hole the fog cue made is not filled back");
    }

    #[test]
    fn the_subject_raster_follows_the_objects_edge() {
        let (w, h) = (200u32, 200u32);
        // a red square on grey, from (60,60) to (140,140)
        let picture = RgbImage::from_fn(w, h, |x, y| if (60..140).contains(&x) && (60..140).contains(&y) { image::Rgb([220, 30, 30]) } else { image::Rgb([120, 120, 120]) });
        // the model's 20 x 20 map: the object's cells 1.0, its border cells half
        let mut map = Map::new(20, 20, 0.0);
        for y in 5..15usize {
            for x in 5..15usize {
                let edge = x == 5 || x == 14 || y == 5 || y == 14;
                map.v[y * 20 + x] = if edge { 0.5 } else { 1.0 };
            }
        }
        let (rw, _rh, alpha) = refine_full_to_raster(&picture, &map);
        let at = |x: u32, y: u32| alpha[(y * rw + x) as usize];
        assert!(at(100, 100) > 230, "inside: {}", at(100, 100));
        assert!(at(20, 20) < 15, "outside: {}", at(20, 20));
        assert!(at(100, 66) > at(100, 54), "the object's edge side is more selected than the background beside it");
    }

    /// A build without the region model says so, in words, instead of making an empty mask; with the
    /// files it is available; the subject model is its own.
    #[test]
    fn a_missing_model_is_reported_in_plain_words() {
        let empty = std::env::temp_dir().join(format!("sl-aimask-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&empty);
        std::fs::create_dir_all(&empty).unwrap();
        let why = availability_in("sky", &[empty.clone()]).unwrap_err();
        assert!(why.contains("Sky masks need the region model, which is not downloaded yet"), "{why}");
        assert!(availability_in("plants", &[empty.clone()]).is_err() && availability_in("person", &[empty.clone()]).is_err());
        assert!(availability_in("subject", &[empty.clone()]).unwrap_err().contains("subject model"));
        assert!(availability_in("cat", &[empty.clone()]).unwrap_err().contains("no group"));
        let full = std::env::temp_dir().join(format!("sl-aimask-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&full);
        std::fs::create_dir_all(&full).unwrap();
        std::fs::write(full.join(LANDSCAPE_MODEL), b"x").unwrap();
        assert!(availability_in("sky", &[empty.clone(), full.clone()]).is_err(), "both orientations are needed");
        std::fs::write(full.join(PORTRAIT_MODEL), b"x").unwrap();
        assert!(availability_in("sky", &[empty.clone(), full.clone()]).is_ok(), "found in any folder searched");
        assert!(availability_in("subject", &[full]).is_err(), "the subject model is separate");
    }

    #[test]
    fn a_big_picture_is_cut_to_the_stored_long_side() {
        let picture = RgbImage::from_fn(2048, 1024, |_, _| image::Rgb([100, 100, 100]));
        let map = Map::new(8, 4, 1.0);
        let (w, h, alpha) = refine_to_raster(&picture, &map);
        assert_eq!((w, h), (RASTER_LONG, 512));
        assert_eq!(alpha.len(), (w * h) as usize);
    }
}

/// #1046 (JW 344): the halo the model leaves round a tree against bright sky is sky; the tree, the land and everything the fog cue cut are not.
#[cfg(test)]
mod horizon_tests {
    use super::*;

    const WHITE: [u8; 3] = [255, 255, 255];
    const PALE: [u8; 3] = [225, 225, 228];
    // the sky going down to the pale band by steps of a few percent, as a real horizon does
    const EASE1: [u8; 3] = [248, 248, 250];
    const EASE2: [u8; 3] = [236, 236, 238];
    const DARK_FOG: [u8; 3] = [115, 118, 122];
    const RIDGE: [u8; 3] = [100, 125, 150];
    const LAND: [u8; 3] = [30, 40, 26];

    /// A 384 x 256 frame with its model maps at 96 x 64: `rows` is (first pixel row, colour, sky probability, fog weight) from the top; the fir (dark, no fog, no sky) stands in
    /// the sky on the left with a halo of white round it that the model gave only 0.1.
    fn scene(rows: &[(usize, [u8; 3], f32, f32)]) -> (RgbImage, Map, Map) {
        let at = |y: usize| rows.iter().rev().find(|r| y >= r.0).copied().unwrap();
        let fir = |x: usize, y: usize| (40..64).contains(&x) && (56..100).contains(&y);
        let halo = |x: usize, y: usize| (32..72).contains(&x) && (40..100).contains(&y);
        let picture = RgbImage::from_fn(384, 256, |x, y| image::Rgb(if fir(x as usize, y as usize) { LAND } else { at(y as usize).1 }));
        let (mut sky, mut fog) = (Map { w: 96, h: 64, v: vec![0.0; 96 * 64] }, Map { w: 96, h: 64, v: vec![0.0; 96 * 64] });
        for cy in 0..64 {
            for cx in 0..96 {
                let (x, y) = (cx * 4 + 2, cy * 4 + 2);
                let r = at(y);
                let (mut s, mut f) = (r.2, r.3);
                if fir(x, y) {
                    (s, f) = (0.0, 0.0);
                } else if halo(x, y) && r.2 >= 0.8 {
                    (s, f) = (0.1, 0.0); // the model's blocky blob
                }
                sky.v[cy * 96 + cx] = s;
                fog.v[cy * 96 + cx] = f;
            }
        }
        (picture, sky, fog)
    }

    fn at(m: &Map, x: usize, y: usize) -> f32 {
        m.v[y * m.w + x]
    }

    /// The haze band under open sky is NOT raised here (JW's question): what the fog cue cut stays cut, the ridges and the land too.
    #[test]
    fn what_the_fog_cue_cut_stays_cut_even_under_open_sky() {
        let (picture, sky, fog) = scene(&[(0, WHITE, 1.0, 0.0), (100, EASE1, 0.0, 1.0), (103, EASE2, 0.0, 1.0), (106, PALE, 0.0, 1.0), (118, RIDGE, 0.0, 1.0), (160, LAND, 0.0, 0.0)]);
        let (p, f) = open_horizon(&picture, &sky, &fog);
        assert_eq!((p.w, p.h), (384, 256));
        assert!(at(&p, 200, 108) < 0.1, "the band stays cut: {}", at(&p, 200, 108));
        assert!(at(&f, 200, 108) > 0.9, "and stays fog");
        assert!(at(&p, 200, 140) < 0.1 && at(&p, 200, 200) < 0.1, "ridges and land too");
    }

    /// The glow: the halo the model left round the fir comes back, the fir does not.
    #[test]
    fn the_halo_round_a_tree_comes_back_and_the_tree_does_not() {
        let (picture, sky, fog) = scene(&[(0, WHITE, 1.0, 0.0), (100, LAND, 0.0, 0.0)]);
        let (p, _) = open_horizon(&picture, &sky, &fog);
        assert!(at(&p, 36, 70) >= 0.9, "the halo is sky: {}", at(&p, 36, 70));
        assert!(at(&p, 52, 80) < 0.1, "the fir is not: {}", at(&p, 52, 80));
        assert!(at(&p, 200, 200) < 0.1, "nor is the land");
    }

    /// JW 145: fog in front of land stays cut: fog darker than the sky above it, or a bright fog with land above it in its column.
    #[test]
    fn fog_in_front_of_land_stays_cut() {
        // a dark fog bank right under the sky
        let (picture, sky, fog) = scene(&[(0, WHITE, 1.0, 0.0), (100, DARK_FOG, 0.0, 1.0), (180, LAND, 0.0, 0.0)]);
        let (p, _) = open_horizon(&picture, &sky, &fog);
        assert!(at(&p, 200, 120) < 0.1, "a darker fog bank is not sky: {}", at(&p, 200, 120));
        // a pale fog with a ridge of land between it and the sky: the column is closed at the land
        let (picture, sky, fog) = scene(&[(0, WHITE, 1.0, 0.0), (100, LAND, 0.0, 0.0), (130, EASE2, 0.0, 1.0), (133, PALE, 0.0, 1.0), (180, LAND, 0.0, 0.0)]);
        let (p, _) = open_horizon(&picture, &sky, &fog);
        assert!(at(&p, 200, 150) < 0.1, "a pale fog under a ridge is not sky: {}", at(&p, 200, 150));
    }

    /// With nothing to raise the maps come back as they were (a frame of open sky is not touched, not even resampled).
    #[test]
    fn a_frame_with_nothing_to_raise_comes_back_unchanged() {
        let picture = RgbImage::from_pixel(384, 256, image::Rgb(WHITE));
        let sky = Map { w: 96, h: 64, v: vec![1.0; 96 * 64] };
        let fog = Map { w: 96, h: 64, v: vec![0.0; 96 * 64] };
        let (p, f) = open_horizon(&picture, &sky, &fog);
        assert_eq!((p.w, p.h, f.w, f.h), (96, 64, 96, 64));
        assert_eq!(p.v, sky.v);
    }
}
