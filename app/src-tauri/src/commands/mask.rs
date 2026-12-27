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

/// What a `develop.mask.add` request asks for, or the named reason it is refused before any work: the group (an AI group or a face part), whether it
/// is a face part (#937), and which face (1-based; only for a face part). `dirs` are the folders the models are looked for in.
fn read_request(p: &Value, dirs: &[std::path::PathBuf]) -> Result<(String, bool, Option<usize>), String> {
    let group = p.get("group").and_then(Value::as_str).ok_or_else(|| {
        format!("group is required: what to select ({}, or a face part: {}).", storylight_library::ai_mask::GROUP_NAMES.join(", "), storylight_library::face_parts::GROUPS.join(", "))
    })?.to_string();
    // A face part (#937) is polygons from the face mesh, not a model's raster: its own task below.
    let face_part = storylight_library::face_parts::is_group(&group);
    let face = match p.get("face") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().filter(|n| *n >= 1).ok_or("face is a number from 1: the biggest face is 1.")? as usize),
    };
    if face.is_some() && !face_part {
        return Err("face only goes with a face part (lips, teeth, eyes, irises, face_skin).".to_string());
    }
    let available = if face_part {
        storylight_library::face_parts::availability_in(dirs)
    } else {
        storylight_library::ai_mask::check_group(&group)?;
        storylight_library::ai_mask::availability(&group)
    };
    if let Err(why) = available {
        static LOGGED: std::sync::Once = std::sync::Once::new();
        LOGGED.call_once(|| crate::applog::warn("models", &why));
        return Err(why);
    }
    Ok((group, face_part, face))
}

/// A mask's default name: the group, capitalised ("Sky", "Plants").
fn default_name(group: &str) -> String {
    let word = if group == "foliage" { "plants" } else { group };
    let mut cs = word.chars();
    cs.next().map(|f| f.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_default()
}

/// The photo's masks as its stored edit has them now.
pub(crate) fn masks_of(cat: &storylight_catalog::Catalog, path: &str) -> Result<Vec<Value>, String> {
    let params = cat.transaction(|tx| Ok(tx.develop_params(&storylight_ingest::location::File::parse(path)?)?.unwrap_or_default())).map_err(|e| e.to_string())?;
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
    let (out, raster) = flatten_plan(cat, path, masks, id, aspect)?;
    raster.put(cat)?;
    Ok(out)
}

/// The raster a flatten made, not yet stored: `(its photo's row, the raster)`.
pub(crate) struct FlatRaster {
    row: i64,
    raster: storylight_library::ai_mask::AiRaster,
}

impl FlatRaster {
    /// The one catalog write of a flatten.
    pub(crate) fn put(&self, cat: &storylight_catalog::Catalog) -> Result<(), String> {
        cat.mask_raster_put(&self.raster.id(), self.row, self.raster.w, self.raster.h, &self.raster.alpha, &self.raster.source).map_err(|e| e.to_string())
    }
}

/// [`flatten`] without its write: the decode and the draw (CPU passes over the stored rasters, reads of the catalog), answering the new masks and the raster to store.
pub(crate) fn flatten_plan(cat: &storylight_catalog::Catalog, path: &str, masks: &[Value], id: &str, aspect: Option<f32>) -> Result<(Vec<Value>, FlatRaster), String> {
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
    let row = storylight_ingest::location::File::parse(path).ok().map(|f| cat.photo_id_of(&f)).transpose().map_err(|e| e.to_string())?.flatten().ok_or_else(|| format!("Not flattened: {path} is not in the catalog."))?;
    let raster = storylight_library::ai_mask::AiRaster { w, h, alpha, source: format!("flatten of {name} {w}x{h}") };
    let rid = raster.id();
    let mut out = masks.to_vec();
    out[at]["components"] = json!([{ "op": "add", "invert": false, "kind": "raster", "raster": rid }]);
    out[at]["invert"] = json!(false);
    Ok((out, FlatRaster { row, raster }))
}

/// `develop.mask.flatten.run` (#1048 3c): the page's Flatten, the person's "bake this mask into one raster". `{path, masks, id, aspect}`; answers the edit's masks with that one replaced (the
/// Develop screen puts them in as ONE undo step, as before). No history step of its own, no tool of its own (`develop_set`'s `flatten` is the agent's way). It runs OFF the command lane: the
/// draw is a CPU pass over the stored rasters (seconds on a large mask). The one catalog write, the raster's row, is a step on the lane ([`WRITE`]).
pub const FLATTEN: &str = "develop.mask.flatten.run";
/// The lane step that stores the raster a flatten drew; not a command.
pub const WRITE: &str = "develop.mask.write";

static HANDOFF: std::sync::Mutex<Vec<(String, FlatRaster)>> = std::sync::Mutex::new(Vec::new());

pub fn flatten_row(c: &Ctx) -> Result<Value, String> {
    let p = &c.msg.payload;
    let path = p.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("path is required (the photo)")?;
    let id = p.get("id").and_then(Value::as_str).ok_or("id is required (the mask to flatten)")?;
    let masks = p.get("masks").and_then(Value::as_array).ok_or("masks is required (the photo's masks as the page has them)")?;
    let aspect = p.get("aspect").and_then(Value::as_f64).map(|a| a as f32);
    let (out, raster) = flatten_plan(c.cat, path, masks, id, aspect)?;
    let key = raster.raster.id();
    HANDOFF.lock().unwrap_or_else(|e| e.into_inner()).push((key.clone(), raster));
    let sent = c.bus.call(storylight_bus::Message::backend(WRITE, json!({ "key": key })), std::time::Duration::from_secs(300));
    if let Err(e) = sent {
        HANDOFF.lock().unwrap_or_else(|e| e.into_inner()).retain(|(k, _)| *k != key);
        return Err(e);
    }
    Ok(Value::Array(out))
}

/// The lane step: store the raster [`set`] drew.
pub fn write(cat: &storylight_catalog::Catalog, m: &storylight_bus::Message) -> Result<Value, String> {
    let key = m.payload.get("key").and_then(Value::as_str).ok_or("key is required")?;
    let taken = {
        let mut h = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
        h.iter().position(|(k, _)| k == key).map(|i| h.remove(i).1)
    };
    taken.ok_or("no raster is waiting under that key")?.put(cat)?;
    Ok(Value::Null)
}

/// The command: checks the request and starts the job, answering at once with its task. The model takes
/// seconds (the decode of a 45 MP raw's preview, the labelling, the refinement; 3 to 5 s measured), and a
/// command holds every other command behind it, so the work is a task (Tasks panel) that adds the mask when
/// it is done and publishes `develop.changed` like any edit.
pub fn add(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let path = p.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("path is required: the photo to make the mask of.")?.to_string();
    // #1132: a region group without the model is made when the model has been downloaded
    let asked = p.get("group").and_then(Value::as_str).unwrap_or_default();
    let by_region = asked != "subject" && !storylight_library::face_parts::is_group(asked) && storylight_library::ai_mask::check_group(asked).is_ok();
    // #1169: and a subject mask the same way, behind its own download
    let needs: &[&'static str] = if asked == "subject" { &["subject"] } else if by_region { &["regions"] } else { &[] };
    if !needs.is_empty() && crate::commands::photo_known(c.cat, &path).map_err(|e| e.to_string())? {
        if let Some(later) = crate::region_model::defer_for(c, std::slice::from_ref(&path), needs) {
            return later;
        }
    }
    let (group, face_part, face) = read_request(p, &storylight_library::subjects::model_dirs())?;
    let given = p.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let name = given.clone().unwrap_or_else(|| if face_part { storylight_library::face_parts::base_name(&group) } else { default_name(&group) });
    if !crate::commands::photo_known(c.cat, &path).map_err(|e| e.to_string())? {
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
        if face_part {
            return add_face_parts(cat, task, &path, &job_group, face, given.as_deref(), actor, seq);
        }
        let made = storylight_library::ai_mask::make(&path, &job_group).map_err(anyhow::Error::msg)?;
        tasks::progress(task, 2);
        let id = made.id();
        let row = cat.photo_id_of(&storylight_ingest::location::File::parse(&path)?)?.ok_or_else(|| anyhow::anyhow!("{path} is no longer in the catalog"))?;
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

/// What a photo's edit may hold, from the pipeline's own limits.
fn face_limits() -> storylight_library::face_parts::Limits {
    use storylight_pipeline::masks as m;
    storylight_library::face_parts::Limits { masks: m::MAX_MASKS, components: m::MAX_COMPONENTS, polygon_points: m::MAX_POLYGON_POINTS, pool_points: m::POLY_POOL_POINTS }
}

/// The masks a face-part request adds to `masks` (the photo's masks now): one per face, with ids no mask of the photo has. A name the caller gave is
/// the first face's, and "<name> 2" the second's; without one, the part's own word ("Lips", "Lips 2": Tech Lead 3890).
fn face_masks(masks: &[Value], made: &[storylight_library::face_parts::PartMask], group: &str, given: Option<&str>, stamp: u128) -> Vec<Value> {
    use storylight_library::face_parts as fp;
    let mut out: Vec<Value> = Vec::new();
    for pm in made {
        let mut id = format!("face-{group}-{}-{stamp:x}", pm.face);
        while masks.iter().chain(&out).any(|m| m.get("id").and_then(Value::as_str) == Some(id.as_str())) {
            id.push('x');
        }
        let shown = match given {
            Some(n) if pm.face > 1 => format!("{n} {}", pm.face),
            Some(n) => n.to_string(),
            None => fp::default_name(group, pm.face),
        };
        out.push(fp::mask_json(&id, &shown, &pm.components));
    }
    out
}

/// The masks of a photo after a face-part request, or why nothing is made. Pure: what `made` says (no face found is its error), what the photo can hold,
/// and the names and ids. Nothing is written here.
fn plan_face_parts(existing: &[Value], made: Result<Vec<storylight_library::face_parts::PartMask>, String>, group: &str, given: Option<&str>, stamp: u128) -> Result<Vec<Value>, String> {
    let made = made?;
    storylight_library::face_parts::check_room(existing, &made, face_limits())?;
    let mut all = existing.to_vec();
    all.extend(face_masks(existing, &made, group, given, stamp));
    Ok(all)
}

/// The task of a face-part request (#937): the faces' parts from the mesh, checked against what the photo can hold, added as ONE change.
#[allow(clippy::too_many_arguments)]
fn add_face_parts(cat: &storylight_catalog::Catalog, task: u64, path: &str, group: &str, face: Option<usize>, given: Option<&str>, actor: Option<Value>, seq: Option<Value>) -> anyhow::Result<String> {
    let made = storylight_library::face_parts::make(path, group, face);
    tasks::progress(task, 2);
    // The masks as they are NOW: the user may have changed them while the models ran.
    let existing = masks_of(cat, path).map_err(anyhow::Error::msg)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let masks = plan_face_parts(&existing, made, group, given, stamp).map_err(anyhow::Error::msg)?;
    let mut payload = json!({ "paths": [path], "settings": { "masks": masks }, "mode": "set" });
    for (k, v) in [("actor", actor), ("seq", seq)] {
        if let Some(v) = v {
            payload[k] = v;
        }
    }
    storylight_bus::bus().call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(30)).map_err(anyhow::Error::msg)?;
    Ok(given.map_or_else(|| storylight_library::face_parts::base_name(group), str::to_string))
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
    if !crate::commands::photo_known(c.cat, &path).map_err(|e| e.to_string())? {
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
        if let Some(later) = crate::region_model::defer(c, std::slice::from_ref(&path)) {
            return later;
        }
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
    // the catalog this row was served on (the app's, and a test's own), not the global one
    let cat = crate::commands::arc_of(c.cat).or_else(|| crate::CATALOG.get().cloned()).ok_or("the catalog is not ready")?;
    let task = tasks::spawn_job_task(spec, move |task| {
        let cat = &cat;
        tasks::progress(task, 0);
        // the selection, made and stored first when there is none yet; the mask is changed after, as it is then
        let raster = match &plan {
            SkyPlan::Swap(r) => r.clone(),
            SkyPlan::Make { whole, precise } => {
                let made = storylight_library::ai_mask::make_sky(&path, *whole, *precise, &mut |done| tasks::progress(task, done)).map_err(anyhow::Error::msg)?;
                let rid = made.id();
                let row = cat.photo_id_of(&storylight_ingest::location::File::parse(&path)?)?.ok_or_else(|| anyhow::anyhow!("{path} is no longer in the catalog"))?;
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

    fn flat_world(name: &str) -> (&'static storylight_bus::Bus, std::sync::Arc<storylight_catalog::Catalog>, Vec<storylight_bus::Receiver>) {
        let d = std::env::temp_dir().join(format!("sl-flat-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        cat.photo_add(&[("c:/shoot/a.cr3".into(), 1)]).unwrap();
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let rx = crate::commands::init_on(bus, cat.clone());
        (bus, cat, rx)
    }

    /// #1074 (#1076, JW 327): the page and an agent change the same sky mask through the one row, each as ONE change of the photo's edit, so one undo step each,
    /// and the undo puts the mask back. The selections are stored already (a swap: no model runs).
    #[test]
    fn the_page_and_an_agent_change_the_same_sky_mask_through_one_row_each_one_undo_step() {
        let _turn = crate::commands::GLOBAL_BUS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("sl-sky-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let path = "c:/shoot/sky1074.cr3";
        cat.photo_add(&[(path.into(), 1)]).unwrap();
        let bus = storylight_bus::bus();
        let _lanes = crate::commands::init_on(bus, cat.clone());
        let sky = json!({"id": "s1", "name": "Sky", "group": "sky", "sky_mode": "clear", "precise": false, "rasters": {"clear": "r-clear", "whole": "r-whole"},
            "invert": false, "amount": 100, "components": [{"op": "add", "invert": false, "kind": "raster", "raster": "r-clear"}], "local": {}});
        let turn = std::time::Duration::from_secs(10);
        bus.call(storylight_bus::Message::backend(develop::TOPIC, json!({"path": path, "after": {"masks": [sky]}, "step": false})), turn).unwrap();
        let mode = || masks_of(&cat, path).unwrap()[0]["sky_mode"].as_str().unwrap_or_default().to_string();
        let raster = || masks_of(&cat, path).unwrap()[0]["components"][0]["raster"].as_str().unwrap_or_default().to_string();
        // a change written for `paths` (as the sky job writes it) is a step of the library history, not of the photo's own
        let steps = || cat.history_list("library", 20).unwrap().len();
        let wait_for = |want: &str| {
            for _ in 0..400 {
                if mode() == want {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            bus.wait_idle(std::time::Duration::from_secs(5));
        };
        assert_eq!((mode().as_str(), steps()), ("clear", 0), "the page's save is no history step");
        let ask = |actor: &str, mode: &str| bus.call(storylight_bus::Message::backend(SKY, json!({"path": path, "mask": "s1", "mode": mode, "actor": actor})), turn).unwrap();
        // the page
        assert!(ask("user", "whole")["task"].is_u64(), "the row starts the change as a task");
        wait_for("whole");
        assert_eq!((raster().as_str(), steps()), ("r-whole", 1), "one change, one step");
        // an agent
        assert!(ask("assistant", "clear")["task"].is_u64());
        wait_for("clear");
        assert_eq!((raster().as_str(), steps()), ("r-clear", 2), "the agent's change is a step of its own");
        // undo takes them back one at a time
        let undo = || bus.call(storylight_bus::Message::backend("history.undo", json!({"scope": "library"})), turn).unwrap();
        undo();
        assert_eq!((mode().as_str(), raster().as_str()), ("whole", "r-whole"), "the agent's change is undone");
        undo();
        assert_eq!((mode().as_str(), raster().as_str()), ("clear", "r-clear"), "and the page's");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn disc() -> Value {
        json!({"id": "m1", "name": "Disc", "components": [{"op": "add", "kind": "radial", "cx": 50.0, "cy": 50.0, "rx": 25.0, "ry": 25.0, "radial_feather": 20, "angle": 0}]})
    }

    /// #1048 3c: Flatten is a row, off the command lane for the draw, with no history step and no tool of its own; its one write is a lane step.
    #[test]
    fn flatten_is_a_row_that_draws_off_the_lane_and_writes_in_one_lane_step() {
        let spec = crate::commands::list::find(FLATTEN).expect("develop.mask.flatten.run is a row");
        assert_eq!(spec.effects.undo, crate::commands::Undo::Not);
        assert!(spec.mcp.is_none(), "develop_set's flatten is the agent's way");
        assert!(crate::commands::list::OFF_LANE.contains(&FLATTEN), "the draw is off the lane");
        assert!(!crate::commands::list::OFF_LANE.contains(&WRITE) && crate::commands::list::find(WRITE).is_none(), "the write is a lane step, not a command");
    }

    /// The row answers the masks with the one replaced by a raster range, and the raster is stored (by the lane step). Refused without a mask of that id, and by name for a colour range.
    #[test]
    fn the_flatten_row_replaces_the_mask_with_a_stored_raster() {
        let (bus, cat, _rx) = flat_world("row");
        let wait = std::time::Duration::from_secs(60);
        let reply = bus
            .call(storylight_bus::Message::backend(FLATTEN, json!({"path": "c:/shoot/a.cr3", "masks": [disc()], "id": "m1", "aspect": 1.5})), wait)
            .unwrap();
        let comp = &reply[0]["components"][0];
        assert_eq!(comp["kind"], "raster", "{reply}");
        let rid = comp["raster"].as_str().unwrap();
        let row = cat.mask_raster_get(rid).unwrap().expect("the lane step stored the raster");
        assert_eq!((row.w, row.h), (1024, 683));
        let (inside, corner) = (row.alpha[(341 * 1024 + 512) as usize], row.alpha[8]);
        assert!(inside > 200 && corner == 0, "selected in the disc, not in the corner: {inside} vs {corner}");
        assert!(HANDOFF.lock().unwrap().is_empty(), "nothing is left waiting");
        let e = bus.call(storylight_bus::Message::backend(FLATTEN, json!({"path": "c:/shoot/a.cr3", "masks": [disc()], "id": "nope", "aspect": 1.5})), wait).err().expect("no such mask");
        assert!(e.contains("no mask with the id"), "{e}");
        let colour = json!({"id": "c1", "name": "Skin", "components": [{"op": "add", "kind": "hue", "hue": 10.0, "width": 20.0, "min_sat": 10.0}]});
        let e = bus.call(storylight_bus::Message::backend(FLATTEN, json!({"path": "c:/shoot/a.cr3", "masks": [colour], "id": "c1", "aspect": 1.5})), wait).err().expect("a colour range");
        assert!(e.contains("reads the photo's colours"), "{e}");
    }

    /// The hold time on the lane is the raster's one write, not the draw: the step is far under the 50 ms the Tech Lead named, and the draw (the plan) runs without touching the lane.
    #[test]
    fn the_lane_step_is_the_write_alone() {
        let (_bus, cat, _rx) = flat_world("hold");
        // five rasters left for the step, one per run; the fastest run is the hold (FPA 4259: a neighbour's build only makes a run slower)
        let mut left: Vec<(String, _)> = (0..5)
            .map(|_| {
                let (_, raster) = flatten_plan(&cat, "c:/shoot/a.cr3", &[disc()], "m1", Some(1.5)).unwrap();
                (raster.raster.id(), raster)
            })
            .collect();
        let held = crate::commands::hold_time_min_of(5, || {
            let (key, raster) = left.pop().unwrap();
            HANDOFF.lock().unwrap().push((key.clone(), raster));
            write(&cat, &storylight_bus::Message::backend(WRITE, json!({ "key": key }))).unwrap()
        });
        eprintln!("develop.mask.write held the lane for {held:?} (fastest of 5)");
        assert!(held < std::time::Duration::from_millis(50), "{held:?}");
        assert!(write(&cat, &storylight_bus::Message::backend(WRITE, json!({ "key": "gone" }))).is_err(), "a key nobody left is refused");
    }

    /// A 478-point mesh with ellipses for the lips (outer 30 x 14 crop px, opening 20 x 5), centred at crop (128, 180): the lips of a face in the middle of
    /// a 1000 x 800 picture, as percent (50, 56.5).
    fn mouth_mesh() -> (storylight_vision::facemesh::Mesh, storylight_library::subjects::CropGeom) {
        use storylight_vision::facemesh as fm;
        let mut m = fm::Mesh { points: vec![[0.0; 3]; 478], face: 1.0 };
        for (ids, rx, ry) in [(&fm::LIPS_OUTER[..], 30.0f32, 14.0f32), (&fm::LIPS_INNER[..], 20.0, 5.0)] {
            for (k, &i) in ids.iter().enumerate() {
                let a = k as f32 / ids.len() as f32 * std::f32::consts::TAU;
                m.points[i] = [128.0 + rx * a.cos(), 180.0 + ry * a.sin(), 0.0];
            }
        }
        (m, storylight_library::subjects::CropGeom { cx: 500.0, cy: 400.0, size: fm::SIDE as f32, angle: 0.0 })
    }

    /// #937: a face-part mask, made from a mesh by the library, goes through the edit's own parse and the pipeline's own mask evaluation: the lips are
    /// selected, the mouth opening and the skin round them are not; teeth are the opening's bright pixels only.
    #[test]
    fn a_face_part_mask_selects_what_its_polygons_and_ops_say() {
        use storylight_library::face_parts as fp;
        use storylight_pipeline::masks::Pixel;
        let (mesh, geom) = mouth_mesh();
        let made = |group: &str| fp::mask_json("m", "M", &fp::part_components(group, &mesh, &geom, (1000, 800)).unwrap());
        let alpha_at = |mask: &Value, x: f32, y: f32, luma: f32| {
            let edit: crate::DevelopEdit = serde_json::from_value(json!({ "masks": [mask] })).expect("the edit reads the mask");
            assert_eq!(edit.masks.len(), 1);
            edit.masks[0].to_pipeline().alpha(Pixel { luma, pos: [x / 100.0, y / 100.0], aspect: 1.25, ..Pixel::default() })
        };
        let lips = made("lips");
        assert_eq!(alpha_at(&lips, 52.5, 56.5, 0.4), 1.0, "the lip: between the opening's edge (2 %) and the outer edge (3 %) to the right of the middle");
        assert_eq!(alpha_at(&lips, 50.0, 56.5, 0.4), 0.0, "the mouth opening is not the lips");
        assert_eq!(alpha_at(&lips, 50.0, 70.0, 0.4), 0.0, "the chin is not");
        let teeth = made("teeth");
        assert_eq!(alpha_at(&teeth, 50.0, 56.5, 0.8), 1.0, "a bright tooth in the opening");
        assert_eq!(alpha_at(&teeth, 50.0, 56.5, 0.1), 0.0, "the dark of the mouth in the opening is not");
        assert_eq!(alpha_at(&teeth, 52.5, 56.5, 0.8), 0.0, "a bright lip outside the opening is not");
    }

    /// #937: what a request asks for is read before any work, and a refusal names why.
    #[test]
    fn a_face_part_request_is_read_and_refused_by_name() {
        let here = [std::path::PathBuf::from(".")];
        let models = std::env::temp_dir().join(format!("sl-face937-models-{}", std::process::id()));
        std::fs::create_dir_all(&models).unwrap();
        for f in [storylight_library::subjects::YUNET_FILE, storylight_library::subjects::FACEMESH_FILE] {
            std::fs::write(models.join(f), b"x").unwrap();
        }
        let have = [models.clone()];
        // a face part, with or without a face number
        assert_eq!(read_request(&json!({ "group": "lips" }), &have), Ok(("lips".to_string(), true, None)));
        assert_eq!(read_request(&json!({ "group": "face_skin", "face": 2 }), &have), Ok(("face_skin".to_string(), true, Some(2))));
        // refused: unknown group, a face number with an AI group, face 0, no group, the face models missing
        assert!(read_request(&json!({ "group": "hair" }), &have).is_err(), "hair is not a group");
        assert!(read_request(&json!({ "group": "sky", "face": 1 }), &have).unwrap_err().contains("face only goes with a face part"));
        assert!(read_request(&json!({ "group": "lips", "face": 0 }), &have).unwrap_err().contains("from 1"));
        assert!(read_request(&json!({}), &have).unwrap_err().contains("face part: lips, teeth, eyes, irises, face_skin"));
        assert!(read_request(&json!({ "group": "lips" }), &[]).unwrap_err().contains("face models"), "named when the models are missing");
        assert!(read_request(&json!({ "group": "lips" }), &here).unwrap_err().contains("face models"), "and in a folder that has none");
        let _ = std::fs::remove_dir_all(&models);
    }

    /// #937: what the photo's masks become: no face found writes nothing (an error, no new masks); a photo without room is refused by name; faces get
    /// the names and ids of Tech Lead 3890.
    #[test]
    fn a_face_part_plan_writes_nothing_when_it_cannot_make_the_masks() {
        use storylight_library::face_parts as fp;
        let (mesh, geom) = mouth_mesh();
        let one = |face| fp::PartMask { face, components: fp::part_components("lips", &mesh, &geom, (1000, 800)).unwrap() };
        let held = vec![json!({ "id": "face-lips-1-7", "name": "Mine", "components": [] })];
        // no face: the error is the library's, and the plan is an error
        let err = plan_face_parts(&held, Err("Not made: no face was found in this photo.".into()), "lips", None, 7).unwrap_err();
        assert_eq!(err, "Not made: no face was found in this photo.");
        // a full photo: refused by name
        let full: Vec<Value> = (0..16).map(|i| json!({ "id": format!("m{i}"), "components": [] })).collect();
        assert!(plan_face_parts(&full, Ok(vec![one(1)]), "lips", None, 7).unwrap_err().contains("at most 16 masks"));
        // two faces: the photo's masks, then "Lips" and "Lips 2", with ids nobody has
        let all = plan_face_parts(&held, Ok(vec![one(1), one(2)]), "lips", None, 7).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0]["name"], "Mine", "the photo's own masks come first, untouched");
        assert_eq!((all[1]["name"].as_str(), all[2]["name"].as_str()), (Some("Lips"), Some("Lips 2")));
        let ids: Vec<&str> = all.iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["face-lips-1-7", "face-lips-1-7x", "face-lips-2-7"], "the first id was taken");
        // a name the caller gave is the first face's, "<name> 2" the second's
        let named = plan_face_parts(&[], Ok(vec![one(1), one(2)]), "lips", Some("Mouth"), 7).unwrap();
        assert_eq!((named[0]["name"].as_str(), named[1]["name"].as_str()), (Some("Mouth"), Some("Mouth 2")));
        let limits = face_limits();
        assert_eq!((limits.masks, limits.components, limits.polygon_points, limits.pool_points), (16, 16, 256, 2048), "the pipeline's limits, which the room check is made against");
    }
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
