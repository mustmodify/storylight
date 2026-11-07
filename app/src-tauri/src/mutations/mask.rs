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
pub const PRECISE: &str = "develop.mask.precise.set";

/// The most masks a photo has (the shader's limit, masks.rs `MAX_MASKS`).
const MAX_MASKS: usize = storylight_pipeline::masks::MAX_MASKS;

/// The mask the edit gets: one `raster` range naming the stored raster, no adjustment yet.
pub fn mask_json(raster: &str, name: &str, group: &str) -> Value {
    json!({
        "id": format!("ai-{raster}"),
        "name": name,
        "group": if group == "foliage" { "plants" } else { group },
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
fn masks_of(cat: &storylight_catalog::Catalog, path: &str) -> Result<Vec<Value>, String> {
    let params = cat.transaction(|tx| Ok(tx.develop_params(path)?.unwrap_or_default())).map_err(|e| e.to_string())?;
    let (shown, _) = develop::as_shown(&params, storylight_ingest::is_raw_path(std::path::Path::new(path)));
    Ok(shown.get("masks").and_then(Value::as_array).cloned().unwrap_or_default())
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

/// Precise edges (#860) on a SKY mask, on or off: `develop.mask.precise.set {path, mask, on}`. Off, or on once a matte exists, swaps the mask's
/// two stored selections (the colour-keyed one and the closed-form matting one) in ONE change of the photo's edit. On the first time the
/// matting is made, in a task (it takes seconds to tens of seconds, with progress in the Tasks panel), and the swap happens when it is
/// done; the keyed selection stays on the mask meanwhile. Either way it is one undo step. Off by default and never switched on by itself.
pub fn precise(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let path = p.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("path is required: the photo.")?.to_string();
    let id = p.get("mask").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("mask is required: the id of the sky mask.")?.to_string();
    let on = p.get("on").and_then(Value::as_bool).ok_or("on is required: true or false.")?;
    if !c.cat.photo_exists(&path).map_err(|e| e.to_string())? {
        return Err(format!("Not changed: {path} is not in the catalog."));
    }
    let masks = masks_of(c.cat, &path)?;
    let m = masks.iter().find(|m| m.get("id").and_then(Value::as_str) == Some(id.as_str())).ok_or_else(|| format!("Not changed: the photo has no mask with the id {id:?}."))?;
    if m.get("group").and_then(Value::as_str) != Some("sky") {
        return Err("Precise edges is for a Sky mask made with the Sky tile.".to_string());
    }
    let now = m.get("precise").and_then(Value::as_bool).unwrap_or(false);
    let alt = m.get("alt_raster").and_then(Value::as_str).unwrap_or("").to_string();
    if now == on {
        return Ok(Run::Done(json!({ "unchanged": true, "precise": now })));
    }
    if on && alt.is_empty() {
        storylight_library::ai_mask::availability("sky")?;
    }
    let (actor, seq) = (p.get("actor").cloned(), p.get("seq").cloned());
    let file = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let need_matte = on && alt.is_empty();
    let spec = tasks::Spec {
        kind: "precise-edges",
        label: format!("Precise edges of the sky in {file}"),
        resource: tasks::Resource::IndexCpu,
        class: tasks::Class::Action,
        total: if need_matte { 4 } else { 1 },
        writes_disk: false,
    };
    let mask_id = id.clone();
    let task = tasks::spawn_job_task(spec, move |task| {
        let cat = crate::CATALOG.get().ok_or_else(|| anyhow::anyhow!("the catalog is not ready"))?;
        tasks::progress(task, 0);
        // the matte, when there is none yet: made and stored first, the mask swapped to it after
        let made = if need_matte {
            let made = storylight_library::ai_mask::make_precise(&path, &mut |done| tasks::progress(task, done)).map_err(anyhow::Error::msg)?;
            let rid = made.id();
            let row = cat.photo_id_of(&path)?.ok_or_else(|| anyhow::anyhow!("{path} is no longer in the catalog"))?;
            cat.mask_raster_put(&rid, row, made.w, made.h, &made.alpha, &made.source)?;
            Some(rid)
        } else {
            None
        };
        // the masks as they are NOW (the user may have changed them while it ran)
        let mut masks = masks_of(cat, &path).map_err(anyhow::Error::msg)?;
        let m = masks.iter_mut().find(|m| m.get("id").and_then(Value::as_str) == Some(mask_id.as_str())).ok_or_else(|| anyhow::anyhow!("the mask was deleted while the precise edges were made"))?;
        swap_selection(m, made.as_deref(), on)?;
        let mut payload = json!({ "paths": [path], "settings": { "masks": masks }, "mode": "set" });
        for (k, v) in [("actor", actor), ("seq", seq)] {
            if let Some(v) = v {
                payload[k] = v;
            }
        }
        storylight_bus::bus()
            .call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(30))
            .map_err(anyhow::Error::msg)?;
        Ok(if on { "Precise edges on".to_string() } else { "Precise edges off".to_string() })
    });
    Ok(Run::Done(json!({ "task": task, "mask": id, "on": on })))
}

/// Switch a sky mask between its two stored selections: on, the component reads `matte` (just made) or the mask's `alt_raster`, and the
/// raster it read goes to `alt_raster`; off, the other way round. Err when there is nothing to swap to.
fn swap_selection(m: &mut Value, matte: Option<&str>, on: bool) -> anyhow::Result<()> {
    let current = m.pointer("/components/0/raster").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| anyhow::anyhow!("the mask has no stored selection to swap"))?.to_string();
    let other = match matte {
        Some(r) => r.to_string(),
        None => m.get("alt_raster").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| anyhow::anyhow!("the mask has no second selection to swap to"))?.to_string(),
    };
    m["components"][0]["raster"] = json!(other);
    m["alt_raster"] = json!(current);
    m["precise"] = json!(on);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #860: the swap puts the matte on the mask and the keyed selection on the side, and back, in the one change.
    #[test]
    fn precise_edges_swaps_the_masks_two_selections() {
        let mut m = mask_json("rkey", "Sky", "sky");
        assert_eq!(m["group"], "sky");
        swap_selection(&mut m, Some("rmatte"), true).unwrap();
        assert_eq!((m["components"][0]["raster"].as_str(), m["alt_raster"].as_str(), m["precise"].as_bool()), (Some("rmatte"), Some("rkey"), Some(true)));
        swap_selection(&mut m, None, false).unwrap();
        assert_eq!((m["components"][0]["raster"].as_str(), m["alt_raster"].as_str(), m["precise"].as_bool()), (Some("rkey"), Some("rmatte"), Some(false)));
        swap_selection(&mut m, None, true).unwrap();
        assert_eq!(m["components"][0]["raster"], "rmatte", "on again costs nothing: the stored matte is used");
        let mut none = json!({ "components": [{ "kind": "raster", "raster": "r1" }] });
        assert!(swap_selection(&mut none, None, true).is_err(), "nothing to swap to without a second selection");
        // the edit reads the new fields and the pipeline form ignores them
        let edit: crate::DevelopEdit = serde_json::from_value(json!({ "masks": [m.clone()] })).unwrap();
        assert!(develop::check_settings(json!({ "masks": [m] }).as_object().unwrap()).is_ok());
        assert_eq!(edit.masks.len(), 1);
    }

    #[test]
    fn the_mask_an_edit_gets_is_one_raster_range_that_the_edit_reads() {
        let m = mask_json("rabc", "Sky", "sky");
        let edit: crate::DevelopEdit = serde_json::from_value(json!({ "masks": [m.clone()] })).unwrap();
        assert_eq!(edit.masks.len(), 1);
        let layers = crate::raster_layers(&edit.masks);
        assert_eq!(layers, vec!["rabc".to_string()]);
        let mask = edit.masks[0].to_pipeline_with(&layers);
        assert_eq!(mask.components[0].kind, storylight_pipeline::masks::Kind::Raster { layer: 0 });
        assert!((mask.amount - 1.0).abs() < 1e-6 && !mask.invert);
        assert!(develop::check_settings(json!({ "masks": [m] }).as_object().unwrap()).is_ok(), "Develop accepts it as a setting");
    }

    #[test]
    fn a_mask_is_named_for_its_group_and_plants_is_foliage() {
        assert_eq!(default_name("sky"), "Sky");
        assert_eq!(default_name("foliage"), "Plants");
        assert_eq!(default_name(""), "");
    }
}
