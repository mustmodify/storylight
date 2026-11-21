//! AI masks (#151): `develop.mask.add` makes a mask of what a model sees in a photo (its sky, plants, water,
//! ground, a building or a person), stores the raster the model made with the catalog, and adds the mask to the
//! photo's edit as ONE change in the library history. The command answers at once with a task; the model runs in it.
//!
//! The raster is made once, here, and kept (the catalog's `mask_rasters`, schema v18): re-rendering reads it and
//! never runs the model again, so a photo's masks do not change with a model, a driver or a GPU (the trial's
//! "a mask is an edit", docs/design/masking-trial.md). The mask the edit holds is an ordinary one with a single
//! `raster` range naming it, so it takes the local sliders, Amount and Invert like any other, and undo takes it out
//! of the edit; the raster row stays (nothing refers to it, and redo needs it).

use serde_json::{json, Value};

use super::develop;
use crate::commands::{Ctx, Run};
use crate::tasks;

pub const ADD: &str = "develop.mask.add";
pub const SKY: &str = "develop.mask.sky.set";

/// The most masks a photo has (the shader's limit, masks.rs `MAX_MASKS`).
const MAX_MASKS: usize = storylight_pipeline::masks::MAX_MASKS;

/// The mask the edit gets: one `raster` range naming the stored raster, no adjustment yet.
pub fn mask_json(raster: &str, name: &str, group: &str) -> Value {
    json!({
        "id": format!("ai-{raster}"),
        "name": name,
        "group": if group == "foliage" { "plants" } else { group },
        "sky_mode": if group == "sky" { "clear" } else { "" },
        "rasters": if group == "sky" { json!({ "clear": raster }) } else { json!({}) },
        "invert": false,
        "amount": 100,
        "components": [{ "op": "add", "invert": false, "kind": "raster", "raster": raster }],
        "local": {}
    })
}

/// A mask's default name: the group, capitalised ("Sky", "Plants").
fn default_name(group: &str) -> String {
    let word = if group == "foliage" { "plants" } else { group };
    let mut cs = word.chars();
    cs.next().map(|f| f.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_default()
}

/// The photo's masks as its stored edit has them now.
pub(crate) fn masks_of(cat: &storylight_catalog::Catalog, path: &str) -> Result<Vec<Value>, String> {
    let params = cat.transaction(|tx| Ok(tx.develop_params(path)?.unwrap_or_default())).map_err(|e| e.to_string())?;
    let (shown, _) = develop::as_shown(&params, storylight_ingest::is_raw_path(std::path::Path::new(path)));
    Ok(shown.get("masks").and_then(Value::as_array).cloned().unwrap_or_default())
}

/// FLATTEN (#934): bake mask `id` of `masks` (an edit's masks as JSON) into ONE stored raster component, so a mask built of many
/// ranges fits the limit. The raster is the mask's selection (its components in order, then its invert, no Amount) on a grid the picture's
/// shape, [`storylight_library::ai_mask::RASTER_LONG`] on the long side; the new mask keeps its id, name, Amount, eye and sliders, and has the
/// one raster range and no invert (the raster holds it). Returns the edit's masks with that one replaced, for the caller to write as ONE
/// change (one undo step); the raster row stays on undo, as an AI mask's does. A mask that reads the photo's colours (a brightness or
/// colour range, or a reference to one) is refused by name: a grid of places cannot hold what depends on the pixels.
pub(crate) fn flatten(cat: &storylight_catalog::Catalog, path: &str, masks: &[Value], id: &str, aspect: Option<f32>) -> Result<Vec<Value>, String> {
    let at = masks.iter().position(|m| m.get("id").and_then(Value::as_str) == Some(id)).ok_or_else(|| format!("Not flattened: the photo has no mask with the id {id:?}."))?;
    let name = masks[at].get("name").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(|s| format!("'{}'", s.trim())).unwrap_or_else(|| format!("mask {}", at + 1));
    let edit: crate::DevelopEdit = serde_json::from_value(json!({ "masks": masks })).map_err(|e| format!("Not flattened: the masks are not readable: {e}"))?;
    let layers = crate::raster_layers(&edit.masks);
    let ids: Vec<String> = edit.masks.iter().map(|m| m.id.clone()).collect();
    let pm: Vec<_> = edit.masks.iter().map(|m| m.to_pipeline_in(&layers, &ids)).collect();
    if storylight_pipeline::masks::reads_pixels(&pm, at) {
        return Err(format!("Not flattened: {name} reads the photo's colours (a brightness or colour range, here or in a mask it reads), so it can't be flattened yet. A mask may have {} components, so it fits without flattening.", storylight_pipeline::masks::MAX_COMPONENTS));
    }
    let aspect = match aspect.filter(|a| a.is_finite() && *a > 0.05) {
        Some(a) => a,
        None => {
            let dir = std::path::Path::new(path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let dims = cat.dims_under(&dir).map_err(|e| e.to_string())?;
            let (w, h) = dims.get(&storylight_catalog::pathkey::canon(path)).copied().ok_or("Not flattened: the photo's size is not known yet.")?;
            w as f32 / h as f32
        }
    };
    let rows: Vec<Option<storylight_catalog::MaskRasterRow>> = layers.iter().map(|r| cat.mask_raster_get(r).ok().flatten()).collect();
    let rasters: Vec<Option<(u32, u32, &[u8])>> = rows.iter().map(|r| r.as_ref().map(|r| (r.w, r.h, r.alpha.as_slice()))).collect();
    let long = storylight_library::ai_mask::RASTER_LONG;
    let (w, h) = if aspect >= 1.0 { (long, ((long as f32 / aspect).round() as u32).max(1)) } else { (((long as f32 * aspect).round() as u32).max(1), long) };
    let alpha = storylight_pipeline::masks::selection_grid(&pm, at, &rasters, aspect, w, h).ok_or_else(|| format!("Not flattened: {name} could not be drawn."))?;
    let row = cat.photo_id_of(path).map_err(|e| e.to_string())?.ok_or_else(|| format!("Not flattened: {path} is not in the catalog."))?;
    let raster = storylight_library::ai_mask::AiRaster { w, h, alpha, source: format!("flatten of {name} {w}x{h}") };
    let rid = raster.id();
    cat.mask_raster_put(&rid, row, raster.w, raster.h, &raster.alpha, &raster.source).map_err(|e| e.to_string())?;
    let mut out = masks.to_vec();
    out[at]["components"] = json!([{ "op": "add", "invert": false, "kind": "raster", "raster": rid }]);
    out[at]["invert"] = json!(false);
    Ok(out)
}

/// The command: checks the request and starts the job, answering at once with its task. The model takes
/// seconds (the decode of a 45 MP raw's preview, the labelling, the refinement; 3 to 5 s measured), and a
/// command holds every other command behind it, so the work is a task (Tasks panel) that adds the mask when
/// it is done and publishes `develop.changed` like any edit.
pub fn add(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let path = p.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("path is required: the photo to make the mask of.")?.to_string();
    let group = p.get("group").and_then(Value::as_str).ok_or_else(|| {
        format!("group is required: what to select ({}).", storylight_library::ai_mask::GROUP_NAMES.join(", "))
    })?.to_string();
    if storylight_library::face_parts::is_group(&group) {
        return add_face_part(c, path, group);
    }
    storylight_library::ai_mask::check_group(&group)?;
    if let Err(why) = storylight_library::ai_mask::availability(&group) {
        static LOGGED: std::sync::Once = std::sync::Once::new();
        LOGGED.call_once(|| crate::applog::warn("models", &why));
        return Err(why);
    }
    let name = p.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| default_name(&group));
    if !c.cat.photo_exists(&path).map_err(|e| e.to_string())? {
        return Err(format!("Not made: {path} is not in the catalog."));
    }
    if masks_of(c.cat, &path)?.len() >= MAX_MASKS {
        return Err(format!("Not made: a photo has at most {MAX_MASKS} masks; delete one first."));
    }
    let (actor, seq) = (p.get("actor").cloned(), p.get("seq").cloned());
    let file = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let spec = tasks::Spec {
        kind: "ai-mask",
        label: format!("{name} mask of {file}"),
        resource: tasks::Resource::IndexCpu,
        class: tasks::Class::Action,
        total: 3,
        writes_disk: false,
    };
    let job_group = group.clone();
    let task = tasks::spawn_job_task(spec, move |task| {
        let cat = crate::CATALOG.get().ok_or_else(|| anyhow::anyhow!("the catalog is not ready"))?;
        tasks::progress(task, 0);
        let made = storylight_library::ai_mask::make(&path, &job_group).map_err(anyhow::Error::msg)?;
        tasks::progress(task, 2);
        let id = made.id();
        let row = cat.photo_id_of(&path)?.ok_or_else(|| anyhow::anyhow!("{path} is no longer in the catalog"))?;
        cat.mask_raster_put(&id, row, made.w, made.h, &made.alpha, &made.source)?;
        // The masks as they are NOW: the user may have changed them while the model ran.
        let mut masks = masks_of(cat, &path).map_err(anyhow::Error::msg)?;
        if masks.len() >= MAX_MASKS {
            anyhow::bail!("a photo has at most {MAX_MASKS} masks; delete one first");
        }
        masks.push(mask_json(&id, &name, &job_group));
        let mut payload = json!({ "paths": [path], "settings": { "masks": masks }, "mode": "set" });
        for (k, v) in [("actor", actor), ("seq", seq)] {
            if let Some(v) = v {
                payload[k] = v;
            }
        }
        storylight_bus::bus()
            .call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(30))
            .map_err(anyhow::Error::msg)?;
        Ok(name.clone())
    });
    Ok(Run::Done(json!({ "task": task, "group": group })))
}

/// A face-part mask (#937: lips, teeth, eyes, irises, face_skin): one mask per face, each of polygon components from the face mesh (the
/// pieces add or subtract; teeth also keep only the bright pixels). `face` (1 = the largest) picks one face; without it every face gets its own mask.
fn add_face_part(c: &Ctx, path: String, group: String) -> Result<Run, String> {
    use storylight_library::face_parts::{label, Join};
    let p = &c.msg.payload;
    let face = match p.get("face") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().filter(|n| *n >= 1).ok_or("face must be a whole number from 1 (the largest face)")? as usize),
    };
    let base = p.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if !c.cat.photo_exists(&path).map_err(|e| e.to_string())? {
        return Err(format!("Not made: {path} is not in the catalog."));
    }
    if masks_of(c.cat, &path)?.len() >= MAX_MASKS {
        return Err(format!("Not made: a photo has at most {MAX_MASKS} masks; delete one first."));
    }
    let (actor, seq) = (p.get("actor").cloned(), p.get("seq").cloned());
    let file = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let spec = tasks::Spec {
        kind: "face-mask",
        label: format!("{} mask of {file}", label(&group)),
        resource: tasks::Resource::IndexCpu,
        class: tasks::Class::Action,
        total: 2,
        writes_disk: false,
    };
    let job_group = group.clone();
    let task = tasks::spawn_job_task(spec, move |task| {
        let cat = crate::CATALOG.get().ok_or_else(|| anyhow::anyhow!("the catalog is not ready"))?;
        tasks::progress(task, 0);
        let faces = storylight_library::face_parts::make(&path, &job_group, face).map_err(anyhow::Error::msg)?;
        tasks::progress(task, 1);
        let mut masks = masks_of(cat, &path).map_err(anyhow::Error::msg)?;
        let many = faces.len() > 1;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let mut made = 0;
        for (i, pieces) in faces.iter().enumerate() {
            if masks.len() >= MAX_MASKS {
                break;
            }
            let number = face.unwrap_or(i + 1);
            let name = match (&base, many || face.is_some()) {
                (Some(b), true) => format!("{b} {number}"),
                (Some(b), false) => b.clone(),
                (None, true) => format!("{} {number}", label(&job_group)),
                (None, false) => label(&job_group).to_string(),
            };
            masks.push(face_mask_json(&job_group, &name, number, stamp, pieces.iter().map(|q| (q.join == Join::Subtract, &q.points, q.feather))));
            made += 1;
        }
        if made == 0 {
            anyhow::bail!("a photo has at most {MAX_MASKS} masks; delete one first");
        }
        let mut payload = json!({ "paths": [path], "settings": { "masks": masks }, "mode": "set" });
        for (k, v) in [("actor", actor), ("seq", seq)] {
            if let Some(v) = v {
                payload[k] = v;
            }
        }
        storylight_bus::bus()
            .call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(30))
            .map_err(anyhow::Error::msg)?;
        Ok(format!("{made} mask(s)"))
    });
    Ok(Run::Done(json!({ "task": task, "group": group })))
}

/// A face-part mask: each piece a polygon component (points and feather as the stored percents); teeth also intersect with the bright pixels.
fn face_mask_json<'a>(group: &str, name: &str, face: usize, stamp: u128, pieces: impl Iterator<Item = (bool, &'a Vec<[f32; 2]>, f32)>) -> Value {
    let mut components: Vec<Value> = pieces
        .map(|(subtract, points, feather)| {
            json!({
                "op": if subtract { "subtract" } else { "add" },
                "invert": false,
                "kind": "polygon",
                "points": points.iter().map(|p| [p[0] * 100.0, p[1] * 100.0]).collect::<Vec<_>>(),
                "polygon_feather": feather * 100.0,
            })
        })
        .collect();
    if group == "teeth" {
        components.push(json!({ "op": "intersect", "invert": false, "kind": "luminance", "lo": 40.0, "lo_feather": 15.0, "hi": 100.0, "hi_feather": 0.0 }));
    }
    json!({
        "id": format!("face-{group}-{face}-{stamp:x}"),
        "name": name,
        "group": group,
        "sky_mode": "",
        "rasters": {},
        "invert": false,
        "amount": 100,
        "components": components,
        "local": {}
    })
}

/// The key of a sky selection in a mask's `rasters`: `clear`, `clear+precise`, `whole`, `whole+precise`.
fn selection_key(whole: bool, precise: bool) -> String {
    format!("{}{}", if whole { "whole" } else { "clear" }, if precise { "+precise" } else { "" })
}

/// What a request to change a sky mask's choice needs (#862, #860).
#[derive(Debug, PartialEq)]
enum SkyPlan {
    /// already so
    Unchanged,
    /// the selection exists: swap the mask's raster for this stored one, no model run
    Swap(String),
    /// make it first (whole, precise)
    Make { whole: bool, precise: bool },
}

/// The plan for sky mask `m` (as its edit holds it) to have `want_whole` and `want_precise`. A mask with no `rasters` (made before the choices
/// existed) is read as having its current raster as the selection of its current choice.
fn sky_plan(m: &Value, want_whole: bool, want_precise: bool) -> SkyPlan {
    let cur_whole = m.get("sky_mode").and_then(Value::as_str) == Some("whole");
    let cur_precise = m.get("precise").and_then(Value::as_bool).unwrap_or(false);
    if cur_whole == want_whole && cur_precise == want_precise {
        return SkyPlan::Unchanged;
    }
    match m.pointer(&format!("/rasters/{}", selection_key(want_whole, want_precise))).and_then(Value::as_str).filter(|s| !s.is_empty()) {
        Some(r) => SkyPlan::Swap(r.to_string()),
        None => SkyPlan::Make { whole: want_whole, precise: want_precise },
    }
}

/// Put the selection `raster` on sky mask `m` as the choice (`whole`, `precise`): the component reads it, the choice is recorded, and the
/// raster it read before is kept under its own key (so it can be swapped back to without a model run).
fn apply_sky_choice(m: &mut Value, whole: bool, precise: bool, raster: &str) -> anyhow::Result<()> {
    let current = m.pointer("/components/0/raster").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| anyhow::anyhow!("the mask has no stored selection"))?.to_string();
    let cur_whole = m.get("sky_mode").and_then(Value::as_str) == Some("whole");
    let cur_precise = m.get("precise").and_then(Value::as_bool).unwrap_or(false);
    let mut rasters = m.get("rasters").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
    rasters[selection_key(cur_whole, cur_precise)] = json!(current);
    rasters[selection_key(whole, precise)] = json!(raster);
    m["components"][0]["raster"] = json!(raster);
    m["sky_mode"] = json!(if whole { "whole" } else { "clear" });
    m["precise"] = json!(precise);
    m["rasters"] = rasters;
    Ok(())
}

/// A Sky mask's choices: `develop.mask.sky.set {path, mask, mode?, precise?}`. `mode` is `clear` or `whole` (#862), `precise` the closed-form
/// edge (#860); either or both. A selection already made is swapped in at once; one not made yet is made in a task first (the whole sky takes
/// a few seconds, the precise edges seconds to tens of seconds; the Tasks panel shows it), then swapped. Either way ONE change of the
/// photo's edit, so one undo step. Nothing is switched on by itself: a new Sky mask is the clear sky with ordinary edges.
pub fn sky(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let path = p.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("path is required: the photo.")?.to_string();
    let id = p.get("mask").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("mask is required: the id of the sky mask.")?.to_string();
    let mode = p.get("mode").and_then(Value::as_str);
    let precise = p.get("precise").and_then(Value::as_bool);
    if let Some(m) = mode {
        if m != "clear" && m != "whole" {
            return Err("mode is clear or whole.".to_string());
        }
    }
    if mode.is_none() && precise.is_none() {
        return Err("mode (clear or whole) or precise (true or false) is required.".to_string());
    }
    if !c.cat.photo_exists(&path).map_err(|e| e.to_string())? {
        return Err(format!("Not changed: {path} is not in the catalog."));
    }
    let masks = masks_of(c.cat, &path)?;
    let m = masks.iter().find(|m| m.get("id").and_then(Value::as_str) == Some(id.as_str())).ok_or_else(|| format!("Not changed: the photo has no mask with the id {id:?}."))?;
    if m.get("group").and_then(Value::as_str) != Some("sky") {
        return Err("The sky choices are for a Sky mask made with the Sky tile.".to_string());
    }
    let cur_whole = m.get("sky_mode").and_then(Value::as_str) == Some("whole");
    let cur_precise = m.get("precise").and_then(Value::as_bool).unwrap_or(false);
    let want_whole = mode.map_or(cur_whole, |m| m == "whole");
    let want_precise = precise.unwrap_or(cur_precise);
    let plan = sky_plan(m, want_whole, want_precise);
    if plan == SkyPlan::Unchanged {
        return Ok(Run::Done(json!({ "unchanged": true, "mode": if cur_whole { "whole" } else { "clear" }, "precise": cur_precise })));
    }
    let need_make = matches!(plan, SkyPlan::Make { .. });
    if need_make {
        storylight_library::ai_mask::availability("sky")?;
    }
    let (actor, seq) = (p.get("actor").cloned(), p.get("seq").cloned());
    let file = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let spec = tasks::Spec {
        kind: "sky-mask",
        label: format!("{} of the sky in {file}", if want_whole { "Whole sky" } else { "Clear sky" }) + if want_precise { ", precise edges" } else { "" },
        resource: tasks::Resource::IndexCpu,
        class: tasks::Class::Action,
        total: if need_make { 4 } else { 1 },
        writes_disk: false,
    };
    let mask_id = id.clone();
    let task = tasks::spawn_job_task(spec, move |task| {
        let cat = crate::CATALOG.get().ok_or_else(|| anyhow::anyhow!("the catalog is not ready"))?;
        tasks::progress(task, 0);
        // the selection, made and stored first when there is none yet; the mask is changed after, as it is then
        let raster = match &plan {
            SkyPlan::Swap(r) => r.clone(),
            SkyPlan::Make { whole, precise } => {
                let made = storylight_library::ai_mask::make_sky(&path, *whole, *precise, &mut |done| tasks::progress(task, done)).map_err(anyhow::Error::msg)?;
                let rid = made.id();
                let row = cat.photo_id_of(&path)?.ok_or_else(|| anyhow::anyhow!("{path} is no longer in the catalog"))?;
                cat.mask_raster_put(&rid, row, made.w, made.h, &made.alpha, &made.source)?;
                rid
            }
            SkyPlan::Unchanged => return Ok("unchanged".to_string()),
        };
        // the masks as they are NOW (the user may have changed them while it ran)
        let mut masks = masks_of(cat, &path).map_err(anyhow::Error::msg)?;
        let m = masks.iter_mut().find(|m| m.get("id").and_then(Value::as_str) == Some(mask_id.as_str())).ok_or_else(|| anyhow::anyhow!("the mask was deleted while the sky was made"))?;
        apply_sky_choice(m, want_whole, want_precise, &raster)?;
        let mut payload = json!({ "paths": [path], "settings": { "masks": masks }, "mode": "set" });
        for (k, v) in [("actor", actor), ("seq", seq)] {
            if let Some(v) = v {
                payload[k] = v;
            }
        }
        storylight_bus::bus()
            .call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(30))
            .map_err(anyhow::Error::msg)?;
        Ok(format!("{}{}", if want_whole { "Whole sky" } else { "Clear sky" }, if want_precise { ", precise edges" } else { "" }))
    });
    Ok(Run::Done(json!({ "task": task, "mask": id })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #862, #860: a sky mask has up to four selections; the plan says what a change needs, and applying one keeps the others by key.
    #[test]
    fn a_sky_masks_choices_swap_between_the_selections_made_and_ask_for_the_ones_not() {
        let mut m = mask_json("rclear", "Sky", "sky");
        assert_eq!((m["group"].as_str(), m["sky_mode"].as_str()), (Some("sky"), Some("clear")));
        assert_eq!(sky_plan(&m, false, false), SkyPlan::Unchanged);
        assert_eq!(sky_plan(&m, true, false), SkyPlan::Make { whole: true, precise: false }, "the whole sky is made the first time");
        assert_eq!(sky_plan(&m, false, true), SkyPlan::Make { whole: false, precise: true });
        apply_sky_choice(&mut m, true, false, "rwhole").unwrap();
        assert_eq!((m["components"][0]["raster"].as_str(), m["sky_mode"].as_str(), m["precise"].as_bool()), (Some("rwhole"), Some("whole"), Some(false)));
        assert_eq!(m["rasters"]["clear"], "rclear", "the clear selection is kept");
        assert_eq!(sky_plan(&m, false, false), SkyPlan::Swap("rclear".to_string()), "back to clear is a swap, no model run");
        apply_sky_choice(&mut m, false, false, "rclear").unwrap();
        assert_eq!((m["components"][0]["raster"].as_str(), m["rasters"]["whole"].as_str()), (Some("rclear"), Some("rwhole")));
        assert_eq!(sky_plan(&m, true, false), SkyPlan::Swap("rwhole".to_string()), "and to whole again");
        assert_eq!(sky_plan(&m, true, true), SkyPlan::Make { whole: true, precise: true }, "whole + precise is its own selection");
        // a mask made before the choices existed (no map, no mode): its raster is its clear selection
        let mut old = json!({ "group": "sky", "components": [{ "kind": "raster", "raster": "rold" }] });
        assert_eq!(sky_plan(&old, true, false), SkyPlan::Make { whole: true, precise: false });
        apply_sky_choice(&mut old, true, false, "rnew").unwrap();
        assert_eq!(old["rasters"]["clear"], "rold");
        // the edit reads the new fields and the pipeline form ignores them
        let edit: crate::DevelopEdit = serde_json::from_value(json!({ "masks": [m.clone()] })).unwrap();
        assert!(develop::check_settings(json!({ "masks": [m] }).as_object().unwrap()).is_ok());
        assert_eq!(edit.masks.len(), 1);
    }

    #[test]
    fn a_mask_is_named_for_its_group_and_plants_is_foliage() {
        assert_eq!(default_name("sky"), "Sky");
        assert_eq!(default_name("foliage"), "Plants");
        assert_eq!(default_name(""), "");
    }
}
