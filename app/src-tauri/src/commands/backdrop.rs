//! Smooth backdrop (#907, #908): `develop.backdrop.smooth.run { paths, strength?, keep_shadows?, actor? }` puts an ordinary mask named "Smooth backdrop"
//! on each photo: the wall and floor the region model sees, less the subject and a margin around it (the creases right under the subject are the photo's
//! to keep), with the mask-local Smooth (#907, `local.smooth`, 0..100) at `strength`. Smooth flattens the broad creases and ridges of what the mask
//! selects and leaves grain, colour, light falloff and the cast shadows (its lit test) alone, so the whole job is a mask and one slider: the Masks card
//! shows it, the eye turns it off, Amount and Invert and Smooth are the user's to change, and one undo takes it away.
//!
//! The models take seconds a photo (the region model, then the subject model on the CPU), so the command is a task. It makes each photo's raster, stores
//! it with the catalog like an AI mask's, and puts every photo's mask on in ONE `develop.set` (one entry in the library history, one undo for the lot). A
//! photo that cannot have it (no wall or floor in it, no room for another mask, a model missing) keeps its edit and the reason is in the task's last line.
//! A second run replaces the "Smooth backdrop" mask the first made, in place; a user's own masks are never touched.

use serde_json::{json, Value};
use storylight_pipeline::CancelFlag;

use super::{develop, mask};
use crate::commands::{Ctx, Run};

pub const RUN: &str = "develop.backdrop.smooth.run";
/// The id of the mask: how a second run finds the mask it made.
pub const MASK_ID: &str = "backdrop-smooth";
/// What the Masks list calls it (the UI's menu item and the palette word say the same: ui/palette-words.js `SMOOTH_BACKDROP_LABEL`).
pub const MASK_NAME: &str = "Smooth backdrop";
/// Smooth's strength when none is given, in slider points (0..100): firm enough to show on a creased paper, short of ironing out a real texture.
pub const DEFAULT_STRENGTH: f64 = 60.0;
/// The most photos one run takes (a task of a few seconds each).
const MAX_PHOTOS: usize = 200;

/// The mask the edit gets: the stored raster, Smooth at `strength`.
pub fn mask_value(raster: &str, strength: f64) -> Value {
    json!({
        "id": MASK_ID,
        "name": MASK_NAME,
        "group": "backdrop",
        "sky_mode": "",
        "rasters": {},
        "invert": false,
        "amount": 100,
        "components": [{ "op": "add", "invert": false, "kind": "raster", "raster": raster }],
        "local": { "smooth": strength }
    })
}

fn is_ours(m: &Value) -> bool {
    m.get("id").and_then(Value::as_str) == Some(MASK_ID)
}

/// `existing` with our mask `new` in place of the old one, or added at the end; `Err` (words for the reply) when the photo is full and has none of ours.
pub fn merge_masks(existing: &[Value], new: Value) -> Result<Vec<Value>, String> {
    let mut out = existing.to_vec();
    match out.iter().position(is_ours) {
        Some(i) => out[i] = new,
        None if out.len() >= storylight_pipeline::masks::MAX_MASKS => return Err(format!("it already has {} masks, the most there is room for", storylight_pipeline::masks::MAX_MASKS)),
        None => out.push(new),
    }
    Ok(out)
}

/// The strength asked for, or the default; `Err` when it is not 0 to 100.
fn strength_of(p: &Value) -> Result<f64, String> {
    match p.get("strength") {
        None | Some(Value::Null) => Ok(DEFAULT_STRENGTH),
        Some(v) => v.as_f64().filter(|x| x.is_finite() && (0.0..=100.0).contains(x)).ok_or_else(|| "strength is 0 to 100 (Smooth's slider); leave it out for 60.".to_string()),
    }
}

/// `develop.backdrop.smooth.run`: checks the request and starts the task.
pub fn run(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let list: Vec<String> = p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if list.is_empty() {
        return Err("paths is required (a list of photo paths).".into());
    }
    let strength = strength_of(p)?;
    // The Smooth pass leaves a cast shadow alone by its own lit test, with no switch to turn that off: say so rather than ignore a request for it.
    if p.get("keep_shadows").and_then(Value::as_bool) == Some(false) {
        return Err("keep_shadows false is not available: Smooth always leaves cast shadows alone (it flattens only the lit part of the backdrop). Leave keep_shadows out.".into());
    }
    let mut seen = std::collections::HashSet::new();
    let distinct: Vec<String> = list.into_iter().filter(|x| seen.insert(storylight_catalog::pathkey::canon(x))).collect();
    if distinct.len() > MAX_PHOTOS {
        return Err(format!("At most {MAX_PHOTOS} photos in one run; this is {}.", distinct.len()));
    }
    for path in &distinct {
        if !crate::commands::photo_known(c.cat, path).map_err(|e| e.to_string())? {
            return Err(format!("Not applied: {path} is not in the catalog."));
        }
    }
    // both models are needed: the answer says which one is missing, now, instead of a task that fails. The region model is fetched and the run follows (#1132).
    storylight_library::ai_mask::availability("subject")?;
    if let Some(later) = crate::region_model::defer(c, &distinct) {
        return later;
    }
    storylight_library::ai_mask::availability("ground")?;
    let (actor, seq) = (p.get("actor").cloned(), p.get("seq").cloned());
    let n = distinct.len();
    let spec = crate::tasks::Spec {
        kind: "backdrop-smooth",
        label: format!("{MASK_NAME} on {n} photo{}", if n == 1 { "" } else { "s" }),
        resource: crate::tasks::Resource::IndexCpu,
        class: crate::tasks::Class::Action,
        total: n,
        writes_disk: false,
    };
    let task = crate::tasks::spawn_job_task(spec, move |task| {
        let cat = crate::CATALOG.get().ok_or_else(|| anyhow::anyhow!("the catalog is not ready"))?;
        let cancel = CancelFlag::default();
        crate::tasks::register_cancel(task, cancel.clone());
        crate::tasks::progress(task, 0);
        let snapshot = develop::snapshot_of(cat, &distinct); // what the photos hold now: one the user changes meanwhile is left alone (#977)
        let mut per = serde_json::Map::new();
        let mut done: Vec<String> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        for (i, path) in distinct.iter().enumerate() {
            if cancel.is_set() {
                return Err(anyhow::Error::new(storylight_pipeline::Cancelled));
            }
            let file = std::path::Path::new(path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
            match treat(cat, path, strength) {
                Ok((masks, covered, made_of)) => {
                    per.insert(path.clone(), json!({ "masks": masks }));
                    done.push(done_line(&file, covered, &made_of));
                }
                Err(why) => skipped.push(format!("{file}: {why}")),
            }
            crate::tasks::progress(task, i + 1);
        }
        if per.is_empty() {
            anyhow::bail!("{MASK_NAME} was put on no photo. {}", skipped.join("; "));
        }
        let paths: Vec<String> = per.keys().cloned().collect();
        let mut payload = json!({ "paths": paths, "settings": {}, "per_photo": per, "mode": "set" });
        for (k, v) in [("actor", actor.clone()), ("seq", seq.clone())] {
            if let Some(v) = v {
                payload[k] = v;
            }
        }
        payload["read"] = snapshot;
        payload["mask_id"] = json!(MASK_ID); // the list as stored is the base; only the backdrop's own mask goes into it
        let reply = storylight_bus::bus().call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(60)).map_err(anyhow::Error::msg)?;
        let left = develop::skipped_of(&reply);
        for path in &left {
            crate::applog::warn("backdrop-977", &format!("{path}: changed while the backdrop was made, left as it is"));
        }
        let mut said = format!("{MASK_NAME} on {} photo(s), Smooth {strength:.0}: {}", done.len(), done.join(", "));
        if !skipped.is_empty() {
            said.push_str(&format!(". Left alone: {}", skipped.join("; ")));
        }
        if !left.is_empty() {
            said.push_str(&format!(".{}", develop::left_alone(left.len())));
        }
        Ok(said)
    });
    Ok(Run::Done(json!({ "task": task, "photos": n, "strength": strength })))
}

/// What the task's last line says of one photo: the share of the frame the mask covers and what it is made of by region-model class, so a room shot (a
/// lot of bed and table, which paper reads as too) shows itself: `IMG_1.CR3 62% of the frame (wall 61%, floor 30%, bed 9%)`.
fn done_line(file: &str, covered: f32, made_of: &str) -> String {
    if made_of.is_empty() {
        format!("{file} {:.0}% of the frame", covered * 100.0)
    } else {
        format!("{file} {:.0}% of the frame ({made_of})", covered * 100.0)
    }
}

/// One photo: its backdrop raster (stored with the catalog), and the photo's masks with ours in place; and the share of the frame the mask selects.
fn treat(cat: &storylight_catalog::Catalog, path: &str, strength: f64) -> Result<(Vec<Value>, f32, String), String> {
    let existing = mask::masks_of(cat, path)?;
    // room first: the models are seconds, a full photo should not spend them
    merge_masks(&existing, Value::Null).map_err(|e| format!("{MASK_NAME} was left off it: {e}"))?;
    let made = storylight_library::ai_mask::make_backdrop(path)?;
    let id = made.raster.id();
    let row = storylight_ingest::location::File::parse(path).ok().map(|f| cat.photo_id_of(&f)).transpose().map_err(|e| e.to_string())?.flatten().ok_or_else(|| "it is no longer in the catalog".to_string())?;
    cat.mask_raster_put(&id, row, made.raster.w, made.raster.h, &made.raster.alpha, &made.raster.source).map_err(|e| e.to_string())?;
    // the masks as they are NOW: the user may have changed them while the models ran
    let now = mask::masks_of(cat, path)?;
    Ok((merge_masks(&now, mask_value(&id, strength))?, made.covered, storylight_library::ai_mask::class_shares_text(&made.class_shares)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mask_is_one_raster_with_smooth_on_it() {
        let m = mask_value("r123", 60.0);
        assert_eq!((m["id"].as_str(), m["name"].as_str(), m["group"].as_str()), (Some(MASK_ID), Some(MASK_NAME), Some("backdrop")));
        assert_eq!(m["components"].as_array().map(Vec::len), Some(1));
        assert_eq!((m["components"][0]["kind"].as_str(), m["components"][0]["raster"].as_str(), m["components"][0]["op"].as_str()), (Some("raster"), Some("r123"), Some("add")));
        assert_eq!(m["local"]["smooth"].as_f64(), Some(60.0));
        assert_eq!((m["amount"].as_f64(), m["invert"].as_bool()), (Some(100.0), Some(false)), "ordinary Amount and Invert: the user's to change");
        // it is a mask the edit reads: Smooth lands in the pipeline's local, 0..1
        let edit: crate::DevelopEdit = serde_json::from_value(json!({ "masks": [m] })).unwrap();
        assert!((edit.masks[0].to_pipeline().local.smooth - 0.6).abs() < 1e-6);
    }

    /// A second run replaces our mask in place; the user's own are never touched; a full photo with none of ours is refused in words.
    #[test]
    fn a_second_run_replaces_our_mask_and_never_touches_the_users() {
        let mine = |r: &str, s: f64| mask_value(r, s);
        let users = json!({ "id": "m1", "name": "Sky", "components": [] });
        let once = merge_masks(&[users.clone()], mine("r1", 60.0)).unwrap();
        assert_eq!(once.len(), 2);
        assert_eq!(once[0], users);
        let twice = merge_masks(&once, mine("r2", 30.0)).unwrap();
        assert_eq!(twice.len(), 2, "replaced, not added");
        assert_eq!((twice[1]["components"][0]["raster"].as_str(), twice[1]["local"]["smooth"].as_f64()), (Some("r2"), Some(30.0)));
        assert_eq!(twice[0], users);
        // full of the user's own masks: no room, and nothing is evicted
        let full: Vec<Value> = (0..storylight_pipeline::masks::MAX_MASKS).map(|i| json!({ "id": format!("m{i}") })).collect();
        assert!(merge_masks(&full, mine("r3", 60.0)).unwrap_err().contains("most there is room for"));
        // full, but one of them is ours: it is replaced
        let mut full_with_ours = full.clone();
        full_with_ours[3] = mine("r1", 60.0);
        assert!(merge_masks(&full_with_ours, mine("r4", 60.0)).is_ok());
    }

    /// The mask's name is the label the UI shows on the masks card's tile and for the palette word: one constant on each side, held together here.
    #[test]
    fn the_masks_name_is_the_label_the_ui_shows() {
        let js = include_str!("../../../../ui/palette-words.js");
        assert!(js.contains(&format!("const SMOOTH_BACKDROP_LABEL = \"{MASK_NAME}\";")), "ui/palette-words.js SMOOTH_BACKDROP_LABEL is not {MASK_NAME:?}");
        assert_eq!(crate::commands::for_tool("develop_backdrop_smooth_run").map(|c| c.label), Some(MASK_NAME), "the command's label is the same words");
    }

    #[test]
    fn the_last_line_says_what_the_mask_is_made_of() {
        assert_eq!(done_line("a.CR3", 0.62, "wall 61%, floor 30%, bed 9%"), "a.CR3 62% of the frame (wall 61%, floor 30%, bed 9%)");
        assert_eq!(done_line("b.CR3", 0.5, ""), "b.CR3 50% of the frame", "nothing to say of the classes, nothing said");
    }

    #[test]
    fn strength_is_zero_to_a_hundred_and_defaults_to_sixty() {
        assert_eq!(strength_of(&json!({})).unwrap(), 60.0);
        assert_eq!(strength_of(&json!({ "strength": null })).unwrap(), 60.0);
        assert_eq!(strength_of(&json!({ "strength": 0 })).unwrap(), 0.0);
        assert_eq!(strength_of(&json!({ "strength": 100 })).unwrap(), 100.0);
        assert!(strength_of(&json!({ "strength": 101 })).unwrap_err().contains("0 to 100"));
        assert!(strength_of(&json!({ "strength": -1 })).is_err());
        assert!(strength_of(&json!({ "strength": "high" })).is_err());
    }
}
