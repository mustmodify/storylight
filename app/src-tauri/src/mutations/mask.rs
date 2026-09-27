//! AI masks (#151): `develop.mask.add` makes a mask of what a model sees in a photo (its sky, plants, water,
//! ground, a building or a person), stores the raster the model made with the catalog, and adds the mask to the
//! photo's edit as ONE change in the library history.
//!
//! The raster is made once, here, and kept (the catalog's `mask_rasters`, schema v18): re-rendering reads it and
//! never runs the model again, so a photo's masks do not change with a model, a driver or a GPU (the trial's
//! "a mask is an edit", docs/design/masking-trial.md). The mask the edit holds is an ordinary one with a single
//! `raster` range naming it, so it takes the local sliders, Amount and Invert like any other, and undo takes it out
//! of the edit; the raster row stays (nothing refers to it, and redo needs it).

use serde_json::{json, Value};

use super::develop;
use crate::commands::{Ctx, Run};

pub const ADD: &str = "develop.mask.add";

/// The most masks a photo has (the shader's limit, masks.rs `MAX_MASKS`).
const MAX_MASKS: usize = storylight_pipeline::masks::MAX_MASKS;

/// The mask the edit gets: one `raster` range naming the stored raster, no adjustment yet.
pub fn mask_json(raster: &str, name: &str) -> Value {
    json!({
        "id": format!("ai-{raster}"),
        "name": name,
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

pub fn add(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let path = p.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("path is required: the photo to make the mask of.")?;
    let group = p.get("group").and_then(Value::as_str).ok_or_else(|| {
        format!("group is required: what to select ({}).", storylight_library::ai_mask::GROUP_NAMES.join(", "))
    })?;
    let name = p.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| default_name(group));

    let (params, photo_id) = c
        .cat
        .transaction(|tx| Ok((tx.develop_params(path)?.unwrap_or_default(), tx.photo_exists(path)?)))
        .map_err(|e| e.to_string())?;
    if !photo_id {
        return Err(format!("Not made: {path} is not in the catalog."));
    }
    let (shown, _) = develop::as_shown(&params, storylight_ingest::is_raw_path(std::path::Path::new(path)));
    let mut masks: Vec<Value> = shown.get("masks").and_then(Value::as_array).cloned().unwrap_or_default();
    if masks.len() >= MAX_MASKS {
        return Err(format!("Not made: a photo has at most {MAX_MASKS} masks; delete one first."));
    }

    let made = storylight_library::ai_mask::make(path, group)?;
    let id = made.id();
    let row = c.cat.photo_id_of(path).map_err(|e| e.to_string())?.ok_or_else(|| format!("Not made: {path} is not in the catalog."))?;
    c.cat.mask_raster_put(&id, row, made.w, made.h, &made.alpha, &made.source).map_err(|e| e.to_string())?;

    masks.push(mask_json(&id, &name));
    let mut payload = json!({ "paths": [path], "settings": { "masks": masks }, "mode": "set" });
    for k in ["actor", "seq"] {
        if let Some(v) = p.get(k) {
            payload[k] = v.clone();
        }
    }
    let run = develop::many(&payload)?;
    let Run::Done(mut reply) = run else { return Ok(run) };
    if let Some(o) = reply.as_object_mut() {
        o.insert("mask".into(), json!({ "id": format!("ai-{id}"), "name": name, "group": group, "raster": id, "source": made.source }));
    }
    Ok(Run::Done(reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mask_an_edit_gets_is_one_raster_range_that_the_edit_reads() {
        let m = mask_json("rabc", "Sky");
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
