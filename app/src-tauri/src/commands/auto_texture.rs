//! Auto Texture (#749 slice 3): the part of `develop.auto.run` that decides how much Texture each place of a photo wants, and puts it on the photo as an
//! ordinary mask named "Auto Texture": one `raster` component (the amount over 500 as a stored raster) carrying a Texture local of the slider's top, so the
//! shader needs nothing new, the Masks list shows it, the eye turns it off, the heat map reads it, and one undo takes it away with the sliders Auto set
//! (docs/design/auto-texture.md; the pure rule is `storylight_pipeline::auto_texture`).
//!
//! Per photo: the picture is rendered as it will look once Auto's sliders are on (`export::auto_texture_shots`, one decode), the rule is run on those
//! renders ([`make`]), the raster is stored with the catalog like an AI mask's, and the photo's list of masks gets the mask ([`merge_masks`]): the old
//! Auto Texture mask replaced in place, or the new one added when there is room; a user's mask is never evicted. Nothing here fails Auto: a photo that
//! cannot get the mask (no room, no region model, a render that failed) keeps its sliders and the reason is in the reply.

use serde_json::{json, Map, Value};
use storylight_pipeline::auto_texture as rule;
use storylight_pipeline::CancelFlag;

use crate::export::{Failure, TextureShots};

/// The id of the mask: how a second Auto run finds the mask it made.
pub const MASK_ID: &str = "auto-texture";
/// What the Masks list calls it.
pub const MASK_NAME: &str = "Auto Texture";
const MAX_MASKS: usize = storylight_pipeline::masks::MAX_MASKS;
/// A detector box this wide and high (fractions of the frame) counts as a subject for the mode (the research: 20 px of 1366).
const MIN_BOX: f32 = 0.015;
/// The detector's confidence for a subject (the research's 0.5).
const MIN_SCORE: f32 = 0.5;

/// What the rule made for one photo, and what it cost.
pub struct Made {
    pub raster: storylight_library::ai_mask::AiRaster,
    /// The mean Texture, in slider points, over the picture, and the share of it that gets at least 10 points.
    pub mean_amount: f32,
    pub covered: f32,
    /// How the where-weight was found ("sharp-cells", "subject-box", "region"), and the share of sharp cells that decided it.
    pub mode: &'static str,
    pub share: f32,
    /// The frame's noise at its median brightness (8-bit luma levels), when the model could be fitted.
    pub sigma: Option<f32>,
    /// Milliseconds: the working-size render, the four fit renders, the region model, the rule's own arithmetic.
    pub ms: [f64; 4],
}

/// The mask the edit gets: the stored raster, the Texture local at the slider's top (+500), `amount` the percent Auto's Strength is at.
pub fn mask_value(raster: &str, strength: f64) -> Value {
    json!({
        "id": MASK_ID,
        "name": MASK_NAME,
        "group": "auto-texture",
        "sky_mode": "",
        "rasters": {},
        "invert": false,
        "amount": strength,
        "components": [{ "op": "add", "invert": false, "kind": "raster", "raster": raster }],
        "local": { "texture": storylight_pipeline::TEXTURE_MAX * 100.0 }
    })
}

fn is_ours(mask: &Value) -> bool {
    mask.get("id").and_then(Value::as_str) == Some(MASK_ID)
}

/// `existing` (the photo's masks as they are now) with Auto Texture's mask `new` in place of the old one, or added at the end; `Err` (the reason, in
/// words for the reply) when the photo is full and has none of ours to replace. The user's own masks are never touched.
pub fn merge_masks(existing: &[Value], new: Value) -> Result<Vec<Value>, String> {
    let mut out = existing.to_vec();
    match out.iter().position(is_ours) {
        Some(i) => out[i] = new,
        None if out.len() >= MAX_MASKS => return Err(format!("the photo already has {MAX_MASKS} masks, the most there is room for; Auto Texture was left off it")),
        None => out.push(new),
    }
    Ok(out)
}

/// `masks` with the Auto Texture mask's Amount set to `strength` percent (Auto's Strength slider moves the Texture with the sliders); `None` when
/// the photo has no such mask.
pub fn with_strength(masks: &[Value], strength: f64) -> Option<Vec<Value>> {
    let i = masks.iter().position(is_ours)?;
    let mut out = masks.to_vec();
    out[i]["amount"] = json!(strength);
    Some(out)
}

/// The subject boxes of a photo (2883): the LARGEST person or animal the detector is sure of, and every face found (a face is a subject too), each big
/// enough to matter; fractions of the upright picture, `[x1, y1, x2, y2]`. Empty when there is none (or nothing was measured).
pub fn pick_boxes(subjects: Option<Vec<[f32; 4]>>, faces: Option<Vec<[f32; 4]>>) -> Vec<[f32; 4]> {
    let big = |r: &&[f32; 4]| r[2] - r[0] > MIN_BOX && r[3] - r[1] > MIN_BOX;
    let area = |r: &[f32; 4]| (r[2] - r[0]) * (r[3] - r[1]);
    let mut out: Vec<[f32; 4]> = subjects.iter().flatten().filter(big).max_by(|a, b| area(a).total_cmp(&area(b))).copied().into_iter().collect();
    out.extend(faces.iter().flatten().filter(big).copied());
    out
}

fn nearest(labels: &[u8], lw: usize, lh: usize, w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        let sy = (y * lh / h).min(lh - 1);
        for x in 0..w {
            out[y * w + x] = labels[sy * lw + (x * lw / w).min(lw - 1)];
        }
    }
    out
}

/// The rule on one photo's renders. `labels` is the region model's class per pixel over `labels_wh` (`None`: the model could not run, and a frame that
/// needs regions then gets nothing); `boxes` the photo's subject boxes ([`pick_boxes`]): the Texture is full inside them and the weight halved outside
/// (2883). The depth match is not in (no depth model, 2883), so it is 1.
pub fn make(shots: &TextureShots, labels: Option<(&[u8], usize, usize)>, boxes: &[[f32; 4]], region_ms: f64) -> Made {
    let started = std::time::Instant::now();
    let (w, h) = (shots.fit[0].w, shots.fit[0].h);
    let base = &shots.fit[0].v;
    // the noise, read once over the whole working-size frame, and each tile's veto at that tile's brightness
    let model = rule::NoiseModel::fit(&shots.big.v, shots.big.w, shots.big.h);
    let veto = match &model {
        Some(m) => {
            let (g, tw, th) = rule::veto_grid(m, base, w, h);
            rule::grid_field(&g, tw, th, w, h)
        }
        None => vec![1.0; w * h],
    };
    // where: the sharp cells, and how they are to be read
    let sharp = rule::sharp_map(base, w, h, 24);
    let share = rule::sharp_share(&sharp);
    let mode = rule::mode(share, !boxes.is_empty());
    let full: Option<Vec<u8>> = labels.map(|(l, lw, lh)| nearest(l, lw, lh, w, h));
    let mut where_w = rule::where_weight(&sharp, mode, None, full.as_deref());
    if mode == rule::Mode::Region {
        // the labels are an 18 px grid at this size: soften the region's edge so it does not show as steps
        where_w = rule::feather(&where_w, w, h, 10.0);
    }
    where_w = rule::apply_subject(&where_w, boxes, w, h);
    // the halo cap
    let (grid, tw, th) = rule::halo_caps(base, [&shots.fit[1].v, &shots.fit[2].v, &shots.fit[3].v], w, h);
    let cap = rule::grid_field(&grid, tw, th, w, h);
    let amount = rule::amount_map(&where_w, &veto, &cap);
    let mean_amount = amount.iter().sum::<f32>() / amount.len().max(1) as f32;
    let covered = amount.iter().filter(|a| **a >= 10.0).count() as f32 / amount.len().max(1) as f32;
    // the raster: the amount over 500 as a byte, its long side the one every stored raster has
    let bytes: Vec<u8> = amount.iter().map(|a| rule::raster_alpha(*a)).collect();
    let gray = image::GrayImage::from_raw(w as u32, h as u32, bytes).expect("a byte per pixel");
    let long = storylight_library::ai_mask::RASTER_LONG;
    let (rw, rh) = if w >= h { (long, ((h as f32 * long as f32 / w as f32).round() as u32).max(1)) } else { (((w as f32 * long as f32 / h as f32).round() as u32).max(1), long) };
    let small = image::imageops::resize(&gray, rw, rh, image::imageops::FilterType::Triangle);
    let source = format!(
        "auto-texture v1: sharp-cells, ade-b1, noise-frame, halo-cap, veto {}/{}, mode {}, sigma {}",
        rule::VETO_LO,
        rule::VETO_HI,
        match mode {
            rule::Mode::SharpCells => "sharp-cells",
            rule::Mode::SubjectBox => "subject-box",
            rule::Mode::Region => "region",
        },
        model.map_or("none".to_string(), |m| format!("{:.2}", m.sigma(median(&shots.fit[0].v))))
    );
    let raster = storylight_library::ai_mask::AiRaster { w: rw, h: rh, alpha: small.into_raw(), source };
    Made {
        raster,
        mean_amount,
        covered,
        mode: match mode {
            rule::Mode::SharpCells => "sharp-cells",
            rule::Mode::SubjectBox => "subject-box",
            rule::Mode::Region => "region",
        },
        share,
        sigma: model.map(|m| m.sigma(median(&shots.fit[0].v))),
        ms: [shots.ms.0, shots.ms.1, region_ms, started.elapsed().as_secs_f64() * 1000.0],
    }
}

fn median(v: &[f32]) -> f32 {
    // the brightness at the 50th percentile of a (sub)sample: the rule's noise is read at the frame's middle
    let mut s: Vec<f32> = v.iter().step_by((v.len() / 20_000).max(1)).copied().collect();
    s.sort_by(f32::total_cmp);
    s.get(s.len() / 2).copied().unwrap_or(0.0)
}

/// What Auto Texture decided for one photo: the photo's masks as they must be after it (the old Auto Texture mask replaced or the new one added),
/// and the numbers for the reply.
pub struct Treated {
    pub masks: Vec<Value>,
    pub report: Value,
    #[allow(dead_code)] // read by the tests that measure and render it
    pub made: Made,
}

/// Auto Texture for `path`, whose sliders will be `sliders` (Auto's values at `strength`, the `auto` proposal left out) once the change lands. With
/// `store` the raster is put in the catalog (a dry run passes false and leaves nothing behind). `Err` is the reason this photo goes without, in words.
pub fn treat(cat: &storylight_catalog::Catalog, path: &str, sliders: &Map<String, Value>, strength: f64, cancel: &CancelFlag, store: bool) -> Result<Treated, String> {
    treat_with(cat, path, sliders, strength, cancel, store, None)
}

/// [`treat`] with the subject boxes given (a test that has no analysis record to read them from); `None` reads them from the photo's stored record.
pub fn treat_with(cat: &storylight_catalog::Catalog, path: &str, sliders: &Map<String, Value>, strength: f64, cancel: &CancelFlag, store: bool, boxes: Option<Vec<[f32; 4]>>) -> Result<Treated, String> {
    let existing = super::mask::masks_of(cat, path)?;
    if !existing.iter().any(is_ours) && existing.len() >= MAX_MASKS {
        return Err(format!("the photo already has {MAX_MASKS} masks, the most there is room for; Auto Texture was left off it"));
    }
    storylight_library::ai_mask::availability("plants").map_err(|why| format!("Auto Texture needs the region model: {why}"))?;
    // the photo as it will look: its edit, Auto's sliders on it, and not the Auto Texture mask it made before
    let stored = crate::stored_edit(cat, path)?.unwrap_or_default();
    let mut v = serde_json::to_value(&stored).map_err(|e| e.to_string())?;
    for (k, x) in sliders {
        if k != "auto" {
            v[k] = x.clone();
        }
    }
    v["masks"] = Value::Array(existing.iter().filter(|m| !is_ours(m)).cloned().collect());
    let edit: crate::DevelopEdit = serde_json::from_value(v).map_err(|e| e.to_string())?;
    let shots = crate::export::auto_texture_shots(cat, path, edit, cancel).map_err(|f| match f {
        Failure::Cancelled => "cancelled".to_string(),
        Failure::Failed(e) => format!("the picture could not be rendered for Auto Texture: {e}"),
    })?;
    let t = std::time::Instant::now();
    let labels = storylight_library::ai_mask::class_labels_of(&shots.fit_rgb);
    let region_ms = t.elapsed().as_secs_f64() * 1000.0;
    let labels = labels.map_err(|e| format!("the region model failed: {e}"))?;
    let boxes = boxes.unwrap_or_else(|| {
        let p = std::path::Path::new(path);
        pick_boxes(storylight_library::stored_subject_boxes(p, MIN_SCORE), storylight_library::stored_face_boxes(p))
    });
    let made = make(&shots, Some((&labels.0, labels.1, labels.2)), &boxes, region_ms);
    let id = made.raster.id();
    if store {
        let row = storylight_ingest::location::File::parse(path).ok().map(|f| cat.photo_id_of(&f)).transpose().map_err(|e| e.to_string())?.flatten().ok_or_else(|| format!("{path} is no longer in the catalog"))?;
        cat.mask_raster_put(&id, row, made.raster.w, made.raster.h, &made.raster.alpha, &made.raster.source).map_err(|e| e.to_string())?;
    }
    let masks = merge_masks(&existing, mask_value(&id, strength))?;
    let report = json!({
        "mean_amount": (f64::from(made.mean_amount) * 10.0).round() / 10.0,
        "covered": (f64::from(made.covered) * 1000.0).round() / 1000.0,
        "mode": made.mode,
        "subject_boxes": boxes.len(),
        "sharp_share": (f64::from(made.share) * 100.0).round() / 100.0,
        "noise_sigma": made.sigma.map(|s| (f64::from(s) * 100.0).round() / 100.0),
        "replaced": existing.iter().any(is_ours),
        "ms": { "render_big": made.ms[0].round(), "renders_fit": made.ms[1].round(), "region_model": made.ms[2].round(), "rule": made.ms[3].round() },
    });
    Ok(Treated { masks, report, made })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Luma;

    fn user_mask(n: usize) -> Value {
        json!({ "id": format!("m{n}"), "name": format!("Mask {n}"), "components": [], "local": {} })
    }

    #[test]
    fn the_mask_is_a_raster_mask_with_the_top_texture_and_the_edit_reads_it() {
        let m = mask_value("rabc", 60.0);
        assert_eq!(m["name"], "Auto Texture");
        assert_eq!(m["components"][0]["kind"], "raster");
        assert_eq!(m["components"][0]["raster"], "rabc");
        assert_eq!(m["local"]["texture"], 500.0, "alpha is amount / 500, so the local is the slider's top");
        assert_eq!(m["amount"], 60.0, "Auto's Strength is the mask's Amount");
        let edit: crate::DevelopEdit = serde_json::from_value(json!({ "masks": [m] })).expect("an edit takes it");
        let back = serde_json::to_value(&edit).unwrap();
        assert_eq!(back["masks"][0]["local"]["texture"], 500.0);
        assert_eq!(back["masks"][0]["id"], MASK_ID);
    }

    #[test]
    fn a_second_run_replaces_the_mask_it_made_and_never_stacks() {
        let first = merge_masks(&[user_mask(1)], mask_value("r1", 100.0)).unwrap();
        assert_eq!(first.len(), 2);
        let second = merge_masks(&first, mask_value("r2", 100.0)).unwrap();
        assert_eq!(second.len(), 2, "replaced in place");
        assert_eq!(second[1]["components"][0]["raster"], "r2");
        assert_eq!(second[0]["id"], "m1", "the user's mask is untouched and keeps its place");
    }

    #[test]
    fn a_full_photo_is_skipped_unless_the_mask_is_already_there_and_nothing_is_evicted() {
        let full: Vec<Value> = (0..MAX_MASKS).map(user_mask).collect();
        let why = merge_masks(&full, mask_value("r", 100.0)).unwrap_err();
        assert!(why.contains("already has 16 masks"), "{why}");
        // eight masks one of which is ours: replaced, the other seven stay
        let mut mine: Vec<Value> = (0..MAX_MASKS - 1).map(user_mask).collect();
        mine.push(mask_value("old", 100.0));
        let out = merge_masks(&mine, mask_value("new", 100.0)).unwrap();
        assert_eq!(out.len(), MAX_MASKS);
        assert!(out.iter().take(MAX_MASKS - 1).enumerate().all(|(i, m)| m["id"] == format!("m{i}")));
        assert_eq!(out[MAX_MASKS - 1]["components"][0]["raster"], "new");
    }

    #[test]
    fn auto_strength_moves_the_mask_amount_and_a_photo_without_the_mask_has_nothing_to_move() {
        let masks = vec![user_mask(1), mask_value("r", 100.0)];
        let at40 = with_strength(&masks, 40.0).unwrap();
        assert_eq!(at40[1]["amount"], 40.0);
        assert_eq!(at40[0], masks[0]);
        assert!(with_strength(&[user_mask(1)], 40.0).is_none());
    }

    #[test]
    fn the_subject_boxes_are_the_largest_person_or_animal_and_every_face_each_big_enough_to_count() {
        assert!(pick_boxes(None, None).is_empty());
        assert!(pick_boxes(Some(vec![]), Some(vec![])).is_empty());
        assert!(pick_boxes(Some(vec![[0.5, 0.5, 0.51, 0.52]]), None).is_empty(), "a speck is not a subject");
        let big = [0.4, 0.3, 0.6, 0.7];
        let bigger = [0.1, 0.1, 0.9, 0.9];
        let face = [0.45, 0.32, 0.55, 0.4];
        assert_eq!(pick_boxes(Some(vec![big, bigger]), None), vec![bigger], "the largest of several, not all");
        assert_eq!(pick_boxes(Some(vec![big]), Some(vec![face])), vec![big, face], "and the faces with it");
        assert_eq!(pick_boxes(None, Some(vec![face, [0.1, 0.1, 0.105, 0.105]])), vec![face], "a face alone is a subject; a speck of one is not");
    }

    /// The subject boxes of a real photo for the measuring tests: the analysis record when there is one (a dev shell cannot see the app's cache), else
    /// the detectors run on its preview now (RT-DETR and the face model: `STORYLIGHT_VISION_PROVIDER=cpu` keeps them off the GPU).
    fn probe_boxes(path: &str) -> Vec<[f32; 4]> {
        let p = std::path::Path::new(path);
        let (subs, faces) = (storylight_library::stored_subject_boxes(p, MIN_SCORE), storylight_library::stored_face_boxes(p));
        if subs.is_some() || faces.is_some() {
            return pick_boxes(subs, faces);
        }
        let Some((Some(s), _, _)) = storylight_library::subjects::subjects_probe(path) else { return Vec::new() };
        let mut found: Vec<[f32; 4]> = s.persons.iter().filter(|p| p.score >= MIN_SCORE).map(|p| [p.rect.x1, p.rect.y1, p.rect.x2, p.rect.y2]).chain(s.objects.iter().filter(|o| o.animal && o.score >= MIN_SCORE).map(|o| [o.rect.x1, o.rect.y1, o.rect.x2, o.rect.y2])).collect();
        found.sort_by(|a, b| ((b[2] - b[0]) * (b[3] - b[1])).total_cmp(&((a[2] - a[0]) * (a[3] - a[1]))));
        pick_boxes(Some(found), Some(s.faces.iter().map(|f| [f.rect.x1, f.rect.y1, f.rect.x2, f.rect.y2]).collect()))
    }

    /// A synthetic photo of `w` x `h` at the fit size: the left half a fine texture, the right half smooth, with `noise` added everywhere.
    fn shots(noise: f32) -> TextureShots {
        let (w, h) = (340usize, 226usize);
        let mut state = 0x2545F4914F6CDD1Du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 40) as f32 / (1u64 << 24) as f32 - 0.5
        };
        let mut v = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let tex = if x < w / 2 { if (x / 3 + y / 3) % 2 == 0 { 30.0 } else { -30.0 } } else { 0.0 };
                v[y * w + x] = (120.0 + 0.1 * x as f32 + tex + noise * next() * 3.4).clamp(0.0, 255.0);
            }
        }
        let luma = |v: &[f32]| Luma { w, h, v: v.to_vec() };
        let big_v: Vec<f32> = (0..(680 * 452)).map(|i| (120.0 + noise * next() * 3.4 + (i % 680) as f32 * 0.05).clamp(0.0, 255.0)).collect();
        TextureShots {
            big: Luma { w: 680, h: 452, v: big_v },
            fit: [luma(&v), luma(&v), luma(&v), luma(&v)],
            fit_rgb: image::RgbImage::new(w as u32, h as u32),
            ms: (1.0, 2.0),
        }
    }

    #[test]
    fn the_rule_makes_a_raster_on_the_stored_size_and_a_noisy_picture_gets_nothing() {
        let clean = make(&shots(0.2), None, &[[0.1, 0.1, 0.9, 0.9]], 0.0);
        assert_eq!(clean.raster.w.max(clean.raster.h), storylight_library::ai_mask::RASTER_LONG);
        assert_eq!(clean.raster.alpha.len(), (clean.raster.w * clean.raster.h) as usize);
        assert!(clean.raster.source.starts_with("auto-texture v1"), "{}", clean.raster.source);
        assert!(clean.mean_amount > 0.0, "a clean, textured picture wants Texture somewhere: {}", clean.mean_amount);
        // the same picture with noise well over the veto's end: nothing, whatever the sharpness says
        let noisy = make(&shots(16.0), None, &[[0.1, 0.1, 0.9, 0.9]], 0.0);
        assert!(noisy.sigma.unwrap() > rule::VETO_HI, "sigma {:?}", noisy.sigma);
        assert!(noisy.mean_amount < 1.0 && noisy.raster.alpha.iter().all(|a| *a <= 2), "mean {}", noisy.mean_amount);
        assert!(noisy.mean_amount < clean.mean_amount);
    }

    /// Not run by default: what Auto Texture costs per photo, measured on real raws (`STORYLIGHT_TEX_RAWS`, paths separated by `;`; a GPU and the
    /// models are needed, and Storylight must not be using the GPU). Prints the milliseconds of each part, which is the number the plan (slice 3, ruling 4)
    /// is waiting for: over about 1.5 s of renders per photo and the halo cap is dropped for the fixed 150 cap.
    #[test]
    #[ignore]
    fn the_cost_per_photo_on_real_raws() {
        let raws = std::env::var("STORYLIGHT_TEX_RAWS").expect("STORYLIGHT_TEX_RAWS: raw paths separated by ;");
        let dir = std::env::temp_dir().join(format!("sl-autotex-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap();
        for path in raws.split(';').filter(|s| !s.is_empty()) {
            let t = std::time::Instant::now();
            let shots = match crate::export::auto_texture_shots(&cat, path, crate::DevelopEdit::default(), &CancelFlag::default()) {
                Ok(s) => s,
                Err(Failure::Failed(e)) => panic!("{path}: {e}"),
                Err(Failure::Cancelled) => panic!("{path}: cancelled"),
            };
            let shots_ms = t.elapsed().as_secs_f64() * 1000.0;
            let t = std::time::Instant::now();
            let labels = storylight_library::ai_mask::class_labels_of(&shots.fit_rgb);
            let region_ms = t.elapsed().as_secs_f64() * 1000.0;
            let labels = labels.expect("the region model");
            let made = make(&shots, Some((&labels.0, labels.1, labels.2)), &probe_boxes(path), region_ms);
            // `STORYLIGHT_TEX_DUMP`: the fit luma (f32, row by row) and the noise model of each photo, for re-fitting the veto's edges outside
            if let Ok(dump) = std::env::var("STORYLIGHT_TEX_DUMP") {
                let stem = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let bytes: Vec<u8> = shots.fit[0].v.iter().flat_map(|v| v.to_le_bytes()).collect();
                std::fs::write(format!("{dump}/{stem}.f32"), bytes).unwrap();
                let m = rule::NoiseModel::fit(&shots.big.v, shots.big.w, shots.big.h);
                std::fs::write(format!("{dump}/{stem}.json"), json!({ "w": shots.fit[0].w, "h": shots.fit[0].h, "a": m.map(|m| m.a), "b": m.map(|m| m.b) }).to_string()).unwrap();
            }
            eprintln!(
                "{path}: decode+5 renders {shots_ms:.0} ms (working-size render {:.0}, four fit renders {:.0}), region model {region_ms:.0} ms, rule {:.0} ms; fit {}x{}, mode {} (sharp share {:.2}), sigma {:?}, mean amount {:.1}, covered {:.2}",
                made.ms[0], made.ms[1], made.ms[3], shots.fit[0].w, shots.fit[0].h, made.mode, made.share, made.sigma, made.mean_amount, made.covered
            );
        }
        // the whole of one photo's treatment, nothing stored: the masks it would get and the numbers in the reply
        if let Some(path) = raws.split(';').find(|s| !s.is_empty()) {
            let t = treat_with(&cat, path, &Map::new(), 100.0, &CancelFlag::default(), false, Some(probe_boxes(path))).expect("treat");
            eprintln!("treat {path}: {}", t.report);
            assert_eq!(t.masks.len(), 1);
            assert_eq!(t.masks[0]["id"], MASK_ID);
            assert_eq!(t.masks[0]["components"][0]["raster"], t.made.raster.id());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Not run by default: the app's own pictures for JW's pass (2807 c). For each `label|raw` line of `$STORYLIGHT_TEX_PASS`: Auto's sliders on the photo
    /// from its own reading, then 1600 px renders `<label>_without.png` (those sliders), `<label>_with.png` (those sliders and the Auto Texture mask,
    /// its raster put on the engine) and `<label>_amount.png` (the raster, 0..255 = 0..500 points) and `<label>.json` (Auto's values and the numbers of
    /// the rule), in `$STORYLIGHT_TEX_OUT`. Needs a GPU, the models, and Storylight closed.
    #[test]
    #[ignore]
    fn the_apps_own_pictures_for_the_pass() {
        let list = std::fs::read_to_string(std::env::var("STORYLIGHT_TEX_PASS").expect("STORYLIGHT_TEX_PASS: a label|raw list")).unwrap();
        let out = std::path::PathBuf::from(std::env::var("STORYLIGHT_TEX_OUT").expect("STORYLIGHT_TEX_OUT: a folder"));
        std::fs::create_dir_all(&out).unwrap();
        let dir = std::env::temp_dir().join(format!("sl-autotex-pass-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap();
        let cancel = CancelFlag::default();
        let png = |img: &storylight_pipeline::ExportImage, name: String| {
            image::RgbImage::from_raw(img.w, img.h, img.rgb.clone()).unwrap().save(out.join(name)).unwrap();
        };
        for line in list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let mut parts = line.split('|');
            let (label, path) = (parts.next().unwrap(), parts.next().expect("label|raw"));
            let stat = crate::export::auto_reading(&cat, path, &cancel).unwrap_or_else(|_| panic!("{label}: Auto's reading"));
            let sliders: Map<String, Value> = storylight_pipeline::auto::values(stat).into_iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
            let t = treat_with(&cat, path, &sliders, 100.0, &cancel, false, Some(probe_boxes(path))).unwrap_or_else(|e| panic!("{label}: {e}"));
            let mut v = serde_json::to_value(crate::DevelopEdit::default()).unwrap();
            for (k, x) in &sliders {
                v[k] = x.clone();
            }
            let without: crate::DevelopEdit = serde_json::from_value(v.clone()).unwrap();
            v["masks"] = Value::Array(t.masks.clone());
            let with: crate::DevelopEdit = serde_json::from_value(v).unwrap();
            let r = &t.made.raster;
            let rasters = vec![(r.id(), r.w, r.h, r.alpha.clone())];
            let render = |e: crate::DevelopEdit, rs: &[(String, u32, u32, Vec<u8>)]| match crate::export::render_fit_with_rasters(&cat, path, e, rs, 1600, &cancel) {
                Ok(i) => i,
                Err(Failure::Failed(e)) => panic!("{label}: {e}"),
                Err(Failure::Cancelled) => panic!("{label}: cancelled"),
            };
            png(&render(without, &[]), format!("{label}_without.png"));
            png(&render(with, &rasters), format!("{label}_with.png"));
            image::GrayImage::from_raw(r.w, r.h, r.alpha.clone()).unwrap().save(out.join(format!("{label}_amount.png"))).unwrap();
            std::fs::write(out.join(format!("{label}.json")), json!({ "label": label, "path": path, "auto": sliders, "texture": t.report }).to_string()).unwrap();
            eprintln!("{label}: {}", t.report);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
