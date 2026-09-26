//! Presets (#649): a named set of Develop settings, saved by group (the same groups a copy and paste works by,
//! `develop::GROUPS`, #647), listed in Develop, and applied to photos as ONE change in the library history.
//!
//! A preset is `{ name, groups, settings }`: the settings are the values of the saved groups, as Develop shows
//! them, when it was saved. They are kept in the catalog as one `meta` entry ([`META_KEY`]), a JSON list sorted by
//! name, so they survive a restart and need no schema of their own.
//!
//! Four commands (all in `commands::COMMANDS`):
//! - [`SET`] `{ name, groups?, from?: path | settings?: {..} }`: save under `name` (an existing name is replaced).
//!   The values come from the photo `from` (as its stored edit shows them) or, from the screen, `settings` (what
//!   the sliders show). Not a history step: a saved look is the user's, not a change of a photo.
//! - [`RUN`] `{ name, paths, actor? }`: put the preset's values on every path, exactly as
//!   `develop.set { paths, settings }` does (develop::many): one entry in the library history, all or nothing.
//! - [`LIST`]: every preset.
//! - [`REMOVE`] `{ name }`.
//!
//! Naming (naming.md): "preset" is a stored look. The crop tool's aspect choices are not presets.

use serde_json::{json, Map, Value};
use storylight_catalog::Catalog;

use super::develop;
use crate::commands::{Ctx, Run};

pub const SET: &str = "develop.preset.set";
pub const RUN: &str = "develop.preset.run";
pub const LIST: &str = "develop.preset.list";
pub const REMOVE: &str = "develop.preset.remove";
/// Published when the list changed (a save or a delete), for the screen to read it again.
pub const CHANGED: &str = "develop.presets.changed";

/// The catalog `meta` key the presets are kept under.
const META_KEY: &str = "develop_presets";
/// The longest name; a longer one is refused rather than cut.
const NAME_MAX: usize = 60;

/// One saved look.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    /// The group names saved (`light`, `colour`, ...), in `develop::GROUPS` order.
    pub groups: Vec<String>,
    pub settings: Map<String, Value>,
}

impl Preset {
    fn to_json(&self) -> Value {
        json!({ "name": self.name, "groups": self.groups, "settings": self.settings })
    }

    fn from_json(v: &Value) -> Option<Preset> {
        Some(Preset {
            name: v.get("name")?.as_str()?.to_string(),
            groups: v.get("groups")?.as_array()?.iter().filter_map(|g| g.as_str().map(str::to_string)).collect(),
            settings: v.get("settings")?.as_object()?.clone(),
        })
    }
}

/// Every preset, sorted by name (case-insensitively). Unreadable entries are skipped.
pub fn load(cat: &Catalog) -> Vec<Preset> {
    let text = cat.meta_get(META_KEY).ok().flatten().unwrap_or_default();
    let mut all: Vec<Preset> = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.as_array().map(|a| a.iter().filter_map(Preset::from_json).collect()))
        .unwrap_or_default();
    all.sort_by_key(|p| p.name.to_lowercase());
    all
}

fn store(cat: &Catalog, all: &[Preset]) -> Result<(), String> {
    let list: Vec<Value> = all.iter().map(Preset::to_json).collect();
    cat.meta_set(META_KEY, &Value::Array(list).to_string()).map_err(|e| e.to_string())
}

/// The preset called `name`, however it is cased.
pub fn find(cat: &Catalog, name: &str) -> Option<Preset> {
    load(cat).into_iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}

/// A name as it is kept: trimmed, not empty, not longer than [`NAME_MAX`].
fn clean_name(payload: &Value) -> Result<String, String> {
    let name = payload.get("name").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if name.is_empty() {
        return Err("name is required: what to call the preset.".into());
    }
    if name.chars().count() > NAME_MAX {
        return Err(format!("A preset's name is at most {NAME_MAX} characters."));
    }
    Ok(name.to_string())
}

fn groups_of(payload: &Value) -> Vec<String> {
    payload.get("groups").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// The resolved group names (default groups when none are named), in `develop::GROUPS` order.
fn resolved_groups(groups: &[String]) -> Vec<String> {
    let chosen: Vec<&str> = if groups.is_empty() { develop::DEFAULT_GROUPS.to_vec() } else { groups.iter().map(String::as_str).collect() };
    develop::GROUPS.iter().filter(|(n, ..)| chosen.iter().any(|c| c.eq_ignore_ascii_case(n))).map(|(n, ..)| n.to_string()).collect()
}

/// Save the preset: its values from `from` (a photo's stored edit, as Develop shows it) or from `settings` (the
/// screen's), limited to the keys of the groups.
pub fn save(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let name = clean_name(p)?;
    let groups = groups_of(p);
    let keys = develop::group_keys(&groups)?; // refuses an unknown group by name
    let given = p.get("settings").and_then(Value::as_object);
    let from = p.get("from").and_then(Value::as_str).filter(|s| !s.is_empty());
    let settings: Map<String, Value> = match (from, given) {
        (Some(_), Some(_)) => return Err("Pass from (a photo to save the look of) or settings (values), not both.".into()),
        (None, None) => return Err("Pass from (a photo to save the look of) or settings (the values).".into()),
        (Some(src), None) => {
            let (params, exists) = c
                .cat
                .transaction(|tx| Ok((tx.develop_params(src)?.unwrap_or_default(), tx.photo_exists(src)?)))
                .map_err(|e| e.to_string())?;
            if !exists {
                return Err(format!("Not saved: {src} (the photo to save the look of) is not in the catalog."));
            }
            let (shown, _) = develop::as_shown(&params, storylight_ingest::is_raw_path(std::path::Path::new(src)));
            keys.iter().filter_map(|k| shown.get(*k).map(|v| (k.to_string(), v.clone()))).collect()
        }
        (None, Some(values)) => {
            develop::check_settings(values)?;
            values.iter().filter(|(k, _)| keys.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
        }
    };
    if settings.is_empty() {
        return Err("Not saved: none of the chosen groups has a setting to keep.".into());
    }
    let preset = Preset { name: name.clone(), groups: resolved_groups(&groups), settings };
    let mut all = load(c.cat);
    let replaced = all.iter().any(|x| x.name.eq_ignore_ascii_case(&name));
    all.retain(|x| !x.name.eq_ignore_ascii_case(&name));
    all.push(preset.clone());
    store(c.cat, &all)?;
    crate::bus_bridge::publish(CHANGED, json!({}));
    Ok(Run::Done(json!({ "saved": name, "replaced": replaced, "groups": preset.groups, "settings": preset.settings.len() })))
}

/// Apply the preset to the paths: the same change `develop.set` makes for several photos, labelled with the
/// preset's name.
pub fn apply(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let name = clean_name(p)?;
    let preset = find(c.cat, &name).ok_or_else(|| {
        let known: Vec<String> = load(c.cat).into_iter().map(|x| x.name).collect();
        if known.is_empty() {
            format!("Not applied: there is no preset called \"{name}\" (none are saved yet).")
        } else {
            format!("Not applied: there is no preset called \"{name}\". The presets are: {}.", known.join(", "))
        }
    })?;
    let paths = p.get("paths").cloned().ok_or("paths is required (a list of photo paths)")?;
    let mut payload = json!({ "paths": paths, "settings": preset.settings, "mode": "set", "preset": preset.name });
    if let Some(actor) = p.get("actor") {
        payload["actor"] = actor.clone();
    }
    if let Some(seq) = p.get("seq") {
        payload["seq"] = seq.clone();
    }
    develop::many(&payload)
}

pub fn list(c: &Ctx) -> Result<Run, String> {
    let presets: Vec<Value> = load(c.cat).iter().map(Preset::to_json).collect();
    Ok(Run::Done(json!({ "presets": presets })))
}

pub fn delete(c: &Ctx) -> Result<Run, String> {
    let name = clean_name(&c.msg.payload)?;
    let mut all = load(c.cat);
    let before = all.len();
    all.retain(|x| !x.name.eq_ignore_ascii_case(&name));
    if all.len() == before {
        return Err(format!("There is no preset called \"{name}\"."));
    }
    store(c.cat, &all)?;
    crate::bus_bridge::publish(CHANGED, json!({}));
    Ok(Run::Done(json!({ "deleted": name })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_resolve_in_the_groups_order_with_the_defaults_when_none_are_named() {
        assert_eq!(resolved_groups(&[]), ["light", "colour", "detail", "effects"]);
        assert_eq!(resolved_groups(&["Effects".to_string(), "light".to_string()]), ["light", "effects"], "in GROUPS order, whatever the case");
        assert_eq!(resolved_groups(&["geometry".to_string()]), ["geometry"]);
    }

    #[test]
    fn a_name_is_trimmed_and_must_be_something_that_fits() {
        assert_eq!(clean_name(&json!({ "name": "  Warm look " })).unwrap(), "Warm look");
        assert!(clean_name(&json!({})).is_err() && clean_name(&json!({ "name": "   " })).is_err());
        assert!(clean_name(&json!({ "name": "x".repeat(NAME_MAX + 1) })).unwrap_err().contains("60"));
        assert_eq!(clean_name(&json!({ "name": "x".repeat(NAME_MAX) })).unwrap().len(), NAME_MAX);
    }

    /// A preset survives a restart: it is in the catalog file, not in memory.
    #[test]
    fn presets_are_in_the_catalog_and_survive_a_restart() {
        let root = std::env::temp_dir().join(format!("sl-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("t.slcat");
        let moody = Preset { name: "Moody".into(), groups: vec!["light".into()], settings: json!({ "exposure": -0.3, "contrast": 20 }).as_object().unwrap().clone() };
        let airy = Preset { name: "airy".into(), groups: vec!["light".into(), "colour".into()], settings: json!({ "exposure": 0.5 }).as_object().unwrap().clone() };
        {
            let cat = Catalog::open_at(&file, None, None).unwrap().0;
            assert!(load(&cat).is_empty());
            store(&cat, &[moody.clone(), airy.clone()]).unwrap();
        }
        let cat = Catalog::open_at(&file, None, None).unwrap().0;
        let all = load(&cat);
        assert_eq!(all, vec![airy.clone(), moody.clone()], "both are back, sorted by name whatever the case");
        assert_eq!(find(&cat, " MOODY "), Some(moody), "found by name, trimmed and case-blind");
        assert_eq!(find(&cat, "nope"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_preset_round_trips_through_json() {
        let p = Preset { name: "Moody".into(), groups: vec!["light".into()], settings: json!({ "exposure": -0.3 }).as_object().unwrap().clone() };
        assert_eq!(Preset::from_json(&p.to_json()), Some(p));
        assert_eq!(Preset::from_json(&json!({ "name": "x" })), None, "an entry that does not read is skipped");
    }
}
