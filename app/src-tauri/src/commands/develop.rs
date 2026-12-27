//! `develop.set` — one Develop gesture on one photo (a slider drag, a click, a
//! crop drag, a group Reset), recorded in that photo's own history.
//!
//! JW (2026-08-23): one history per image for Develop, kept across restarts
//! (this absorbs TODO #81). The UI still saves live during a drag with the
//! debounced `develop.set` request with `step: false`, served on this command's own lane, in the order sent (not a history step; #1048);
//! at the end of each gesture it sends this request
//! with the state before and after. The receiver writes the "after" edit and
//! records **only the settings that gesture changed**. Undo puts back just
//! those. The check is photo-wide: an undo applies only while the photo's last
//! recorded change is that step (history.rs `step`), so a newer step blocks an
//! older one until it is undone or dropped. Choosing a colour profile is a gesture like any other (#791): the UI sends it with the profile in
//! "before" and "after", so it is one step, and an undo puts the old profile back (Develop then decodes with it, on the `develop.changed` fact).
//!
//! Request payload: `{ "path", "before": {edit}, "after": {edit}, "actor"? }`.
//! Every change, including an undo or redo, publishes [`CHANGED`]
//! `{ path, edit }` with the photo's whole edit, which Develop applies.
//!
//! The same command also takes several photos at once (#623, for an assistant):
//! `{ "paths": [..], "settings": {..}, "mode": "set" | "add", "actor"? }`. The settings
//! given are put on each photo (or, in `add` mode, added to each photo's own value and
//! kept inside the slider's range), as one change: one entry in the library history,
//! one undo, and all or nothing (an unknown setting or a missing photo changes none).

use serde_json::{json, Map, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Catalog, Op, SeqId};

use super::history;
use crate::commands::{Change, Ctx, Run};

pub const TOPIC: &str = "develop.set";
pub const CHANGED: &str = "develop.changed";

/// A photo's own history scope.
pub fn scope(path: &str) -> String {
    format!("image:{}", pathkey::canon(path))
}

/// An edit as the catalog stores it: through `DevelopEdit`, so defaults are
/// filled and every number has been through the same f32 rounding. Comparing
/// two edits only makes sense in this form.
pub fn normalize(v: &Value) -> Map<String, Value> {
    let e: crate::DevelopEdit = serde_json::from_value(v.clone()).unwrap_or_default();
    match serde_json::to_value(e) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// Does a stored edit change the picture from what Develop shows for an
/// untouched photo of this kind? A raw whose edit leaves sharpening and colour
/// noise reduction unset gets capture defaults and any other file gets none
/// (`sharpen_amount_for`, `noise_color_for`), so `is_raw` matters. Develop saves
/// the whole panel on every save, so a row can say a lot and change nothing:
/// values equal to those defaults, and the settings of a stage that is off (a
/// vignette's spread with no shading, the sharpen radius and masking with no
/// sharpening). Those are not edits. A row that cannot be read is what Develop
/// shows: the defaults. Keys the edit has no setting for
/// are ignored.
pub fn is_edited(params: &str, is_raw: bool) -> bool {
    let stored: crate::DevelopEdit = serde_json::from_str(params).unwrap_or_default();
    in_effect(stored, is_raw) != in_effect(crate::DevelopEdit::default(), is_raw)
}

/// A stored edit as Develop shows it, for a reader (`develop_get`): every setting with its
/// value, the capture defaults of a raw filled in where the edit leaves a Detail setting
/// unset, and `changed`: just the settings that make the picture differ from an untouched
/// photo of this kind (a stage that is off, like a vignette's spread with no shading, is
/// not a change). The edit as a whole is `edited` when `changed` is not empty.
pub fn as_shown(params: &str, is_raw: bool) -> (Map<String, Value>, Map<String, Value>) {
    let stored: Value = serde_json::from_str(params).unwrap_or(Value::Null);
    let shown_of = |v: &Value| -> Map<String, Value> {
        let edit: crate::DevelopEdit = serde_json::from_value(v.clone()).unwrap_or_default();
        let mut m = normalize(v);
        // No proposal is no key (Auto's proposal, #71, is shown when there is one).
        if m.get("auto").is_some_and(Value::is_null) {
            m.remove("auto");
        }
        m.insert("sharpen_amount".into(), json!(crate::sharpen_amount_for(&edit, is_raw)));
        m.insert("sharpen_radius".into(), json!(edit.sharpen_radius.unwrap_or(1.0)));
        m.insert("noise_color".into(), json!(crate::noise_color_for(&edit, is_raw)));
        m.insert("grading_blending".into(), json!(edit.grading_blending.unwrap_or(50.0)));
        m.insert("trained_denoise_amount".into(), json!(edit.trained_denoise_amount.unwrap_or(50.0)));
        m
    };
    let shown = shown_of(&stored);
    let effect = |v: &Value| match in_effect(serde_json::from_value(v.clone()).unwrap_or_default(), is_raw) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let (mine, plain) = (effect(&stored), effect(&Value::Null));
    let changed = mine
        .iter()
        .filter(|(k, v)| plain.get(*k) != Some(*v))
        .filter_map(|(k, _)| shown.get(k).map(|v| (k.clone(), v.clone())))
        .collect();
    (shown, changed)
}

/// An edit with every setting that changes nothing set to one fixed value, so
/// two edits that make the same picture compare equal.
fn in_effect(mut e: crate::DevelopEdit, is_raw: bool) -> Value {
    // a filter this version does not have draws nothing (#1144)
    if e.art_filter.as_ref().is_some_and(|f| crate::art_filters::find(&f.id).is_none()) {
        e.art_filter = None;
    }
    let sharpen = crate::sharpen_amount_for(&e, is_raw);
    e.noise_color = Some(crate::noise_color_for(&e, is_raw));
    e.sharpen_amount = Some(sharpen);
    if sharpen > 0.0 {
        e.sharpen_radius = Some(e.sharpen_radius.unwrap_or(1.0));
    } else {
        e.sharpen_radius = None;
        e.sharpen_masking = 0.0;
    }
    // The default is on (#688): a photo that follows the setting, or kept it on, is what Develop shows.
    if e.lens_correction == Some(true) {
        e.lens_correction = None;
    }
    // Amount (#1067) means something only while Trained denoise is on, and unset is 50
    e.trained_denoise_amount = e.trained_denoise.then(|| e.trained_denoise_amount.unwrap_or(50.0));
    if e.vignette_amount == 0.0 {
        (e.vignette_midpoint, e.vignette_feather, e.vignette_roundness) = (0.0, 0.0, 0.0);
    }
    // A wheel with no Saturation tints nothing, so its Hue is not a setting; with no wheel active, Blending and Balance have nothing to shape (#79).
    for (hue, sat, lum) in [
        (&mut e.grading_shadows_hue, e.grading_shadows_sat, e.grading_shadows_lum),
        (&mut e.grading_midtones_hue, e.grading_midtones_sat, e.grading_midtones_lum),
        (&mut e.grading_highlights_hue, e.grading_highlights_sat, e.grading_highlights_lum),
        (&mut e.grading_global_hue, e.grading_global_sat, e.grading_global_lum),
    ] {
        let _ = lum;
        if sat == 0.0 {
            *hue = 0.0;
        }
    }
    let wheels_off = [e.grading_shadows_sat, e.grading_midtones_sat, e.grading_highlights_sat, e.grading_global_sat, e.grading_shadows_lum, e.grading_midtones_lum, e.grading_highlights_lum, e.grading_global_lum]
        .iter()
        .all(|v| *v == 0.0);
    if wheels_off {
        e.grading_blending = None;
        e.grading_balance = 0.0;
    }
    // Auto's proposal (#71) changes no pixel; only the sliders it set do.
    e.auto = None;
    serde_json::to_value(e).unwrap_or(Value::Null)
}

pub fn publish_changed(path: &str, edit: &Map<String, Value>) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "edit": edit }));
}

/// An edit from a request, as the catalog stores it. One that does not read is an error:
/// falling back to the defaults would save a full default edit over the photo's real one
/// (MSG-41). Only an absent `before` (a photo with no edit yet) is the defaults.
fn edit_from(payload: &Value, key: &str, may_be_absent: bool) -> Result<Map<String, Value>, String> {
    match payload.get(key) {
        None | Some(Value::Null) if may_be_absent => Ok(normalize(&Value::Null)),
        None | Some(Value::Null) => Err(format!("{key} is required")),
        Some(v) => {
            serde_json::from_value::<crate::DevelopEdit>(v.clone()).map_err(|e| format!("{key} is not an edit: {e}"))?;
            Ok(normalize(v))
        }
    }
}

/// The command's receiver: one photo's gesture (`path`, `before`, `after`) or the same
/// settings on several photos (`paths`, `settings`).
pub fn run(c: &Ctx) -> Result<Run, String> {
    if c.msg.payload.get("paths").is_some() {
        many(&c.msg.payload)
    } else {
        handle(c.cat, c.msg).map(Run::Done)
    }
}

/// Rotate left and Rotate right (#1164): the menus' rows, Develop's turn buttons and the assistant.
pub const ROTATE: &str = "develop.rotate.run";

/// An edit's geometry turned 90 degrees, as Develop's settings (the rule is [`storylight_pipeline::Turn`]).
fn turned_keys(edit: &crate::DevelopEdit, dir: i32) -> Map<String, Value> {
    let was = storylight_pipeline::Turn { crop: [edit.crop_left, edit.crop_top, edit.crop_right, edit.crop_bottom], quarters: edit.rotate_quarters, flip_h: edit.flip_h, flip_v: edit.flip_v };
    let t = was.turned(dir);
    let [l, top, r, b] = t.crop;
    let all = normalize(&json!({ "crop_left": l, "crop_top": top, "crop_right": r, "crop_bottom": b, "rotate_quarters": t.quarters, "flip_h": t.flip_h, "flip_v": t.flip_v }));
    ["crop_left", "crop_top", "crop_right", "crop_bottom", "rotate_quarters", "flip_h", "flip_v"].iter().filter_map(|k| all.get(*k).map(|v| (k.to_string(), v.clone()))).collect()
}

/// `{ paths, direction }`: each photo turns from its OWN stored edit, read inside the change, all as one step of the library history.
/// `{ edit, direction }` answers that edit's turned geometry and writes nothing (Develop's buttons, which then save it as their own gesture).
pub fn rotate(c: &Ctx) -> Result<Run, String> {
    let payload = &c.msg.payload;
    let dir = match payload.get("direction").and_then(Value::as_str) {
        Some("right") => 1,
        Some("left") => -1,
        _ => return Err("direction is \"left\" or \"right\".".into()),
    };
    if let Some(edit) = payload.get("edit") {
        let edit: crate::DevelopEdit = serde_json::from_value(edit.clone()).map_err(|e| format!("edit is not an edit: {e}"))?;
        return Ok(Run::Done(Value::Object(turned_keys(&edit, dir))));
    }
    let paths: Vec<String> = payload
        .get("paths")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .filter(|v: &Vec<String>| !v.is_empty())
        .ok_or("paths is required (a list of photo paths)")?;
    let actor = super::actor_of(payload);
    let seq = SeqId::or_new(payload.get("seq").and_then(Value::as_str).and_then(SeqId::parse));
    Ok(Run::Ops(Change {
        build: Box::new(move |tx| {
            let mut ops = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for path in &paths {
                let key = pathkey::canon(path);
                if !seen.insert(key.clone()) {
                    continue;
                }
                if !crate::commands::photo_known_tx(tx, path)? {
                    anyhow::bail!("Not applied: {path} is not in the catalog.");
                }
                let row = tx.develop_params(&storylight_ingest::location::File::parse(path)?)?;
                let first = row.is_none();
                let stored = row.and_then(|j| serde_json::from_str::<Value>(&j).ok()).unwrap_or(Value::Null);
                let now = normalize(&stored);
                let edit: crate::DevelopEdit = serde_json::from_value(stored).unwrap_or_default();
                let mut keys = turned_keys(&edit, dir);
                keys.retain(|k, v| now.get(k) != Some(v));
                // A photo's first edit takes the lens-correction setting as its own choice (#688), as every first edit does.
                if first {
                    keys.insert("lens_correction".into(), json!(tx.lens_correction_default()));
                }
                ops.push(Op::SetDevelop { path: key, keys });
            }
            Ok(ops)
        }),
        scope: history::LIBRARY.into(),
        actor,
        seq,
        cause: "update",
        label: Box::new(move |d| label_rotate(dir, d.facts.len(), actor)),
        reply: Box::new(|_, d| Ok(json!({ "changed": d.facts.len() }))),
    }))
}

/// "Rotate left", "Rotate 12 photos right", as the menus say it.
fn label_rotate(dir: i32, n: usize, actor: Actor) -> String {
    let way = if dir > 0 { "right" } else { "left" };
    let what = if n == 1 { format!("Rotate {way}") } else { format!("Rotate {n} photos {way}") };
    if actor == Actor::Assistant {
        format!("Claude: {what}")
    } else {
        what
    }
}

/// The setting groups a copy and paste works by (#647): name, label, and the settings in it. Every Develop setting is in
/// one of them. Geometry (the crop and the turns) is not on unless asked for: the same crop on another photo is rarely wanted.
pub const GROUPS: &[(&str, &str, &[&str])] = &[
    ("light", "Light", &["exposure", "contrast", "highlights", "shadows", "whites", "blacks", "curve_highlights", "curve_lights", "curve_darks", "curve_shadows"]),
    ("colour", "Color", &["temp", "tint", "vibrance", "saturation", "profile"]),
    ("hsl", "Color mixer", &["hsl_hue_red", "hsl_hue_orange", "hsl_hue_yellow", "hsl_hue_green", "hsl_hue_aqua", "hsl_hue_blue", "hsl_hue_purple", "hsl_hue_magenta", "hsl_sat_red", "hsl_sat_orange", "hsl_sat_yellow", "hsl_sat_green", "hsl_sat_aqua", "hsl_sat_blue", "hsl_sat_purple", "hsl_sat_magenta", "hsl_lum_red", "hsl_lum_orange", "hsl_lum_yellow", "hsl_lum_green", "hsl_lum_aqua", "hsl_lum_blue", "hsl_lum_purple", "hsl_lum_magenta"]),
    ("grading", "Color grading", &["grading_shadows_hue", "grading_shadows_sat", "grading_shadows_lum", "grading_midtones_hue", "grading_midtones_sat", "grading_midtones_lum", "grading_highlights_hue", "grading_highlights_sat", "grading_highlights_lum", "grading_global_hue", "grading_global_sat", "grading_global_lum", "grading_blending", "grading_balance"]),
    ("detail", "Detail", &["sharpen_amount", "sharpen_radius", "sharpen_masking", "noise_luminance", "noise_color"]),
    ("effects", "Effects", &["texture", "clarity", "dehaze", "encrisp", "vignette_amount", "vignette_midpoint", "vignette_feather", "vignette_roundness"]),
    ("geometry", "Geometry", &["crop_left", "crop_top", "crop_right", "crop_bottom", "straighten", "rotate_quarters", "flip_h", "flip_v", "lens_correction"]),
    ("masks", "Masks", &["masks"]),
    // The art filter laid over the settings (#1144).
    ("art_filter", "Art filter", &["art_filter"]),
    // The spots Remove has filled (#913): off unless ticked, like the masks. Positions are fractions of the upright picture, so they carry across crops and sizes; the fill is
    // made again on each target. A target of another shape is given none (see `set`'s `spots_from`).
    ("remove", "Remove spots", &["removals"]),
    // Trained denoise (#933): off unless ticked, like the crop: it costs minutes of the graphics card and disk, so it is never a surprise.
    ("trained_denoise", "Trained denoise", &["trained_denoise", "trained_denoise_amount"]),
];

/// The groups a paste carries when none are named.
pub const DEFAULT_GROUPS: &[&str] = &["light", "colour", "hsl", "grading", "detail", "effects", "art_filter"];

/// The settings of the named groups (the default groups when none are named); an unknown group is named in the error.
pub fn group_keys(groups: &[String]) -> Result<Vec<&'static str>, String> {
    let names: Vec<&str> = if groups.is_empty() { DEFAULT_GROUPS.to_vec() } else { groups.iter().map(String::as_str).collect() };
    let mut keys = Vec::new();
    for name in names {
        let Some((_, _, k)) = GROUPS.iter().find(|(n, ..)| n.eq_ignore_ascii_case(name)) else {
            let known: Vec<&str> = GROUPS.iter().map(|(n, ..)| *n).collect();
            return Err(format!("Not applied: {name} is not a settings group. The groups are: {}.", known.join(", ")));
        };
        keys.extend(k.iter().copied());
    }
    Ok(keys)
}

/// A slider's range, in the units Develop shows. None for a setting that is not a plain
/// number slider (the crop insets, quarter-turns, the flips, the profile).
pub fn range_of(key: &str) -> Option<(f64, f64)> {
    Some(match key {
        "exposure" => (-5.0, 5.0),
        "sharpen_amount" => (0.0, 150.0),
        "sharpen_radius" => (0.5, 3.0),
        "sharpen_masking" | "noise_luminance" | "noise_color" | "vignette_midpoint" | "vignette_feather" | "trained_denoise_amount" => (0.0, 100.0),
        "straighten" => (-45.0, 45.0),
        // The colour mixer and colour grading carry Lightroom's own numbers (#79): a wheel's hue is an angle.
        k if k.starts_with("hsl_") => (-100.0, 100.0),
        k if k.starts_with("grading_") && k.ends_with("_hue") => (0.0, 360.0),
        k if k.starts_with("grading_") && k.ends_with("_sat") => (0.0, 100.0),
        "grading_blending" => (0.0, 100.0),
        k if k.starts_with("grading_") => (-100.0, 100.0), // the wheels' luminance and the balance
        // Texture goes to +500: +100 is Lightroom's +100, and 100 to 500 climbs to the strength Storylight's +100 had before (#823, #799).
        "texture" => (-100.0, 500.0),
        "contrast" | "temp" | "tint" | "highlights" | "shadows" | "whites" | "blacks" | "clarity" | "dehaze"
        | "encrisp" | "vibrance" | "saturation" | "curve_highlights" | "curve_lights" | "curve_darks" | "curve_shadows"
        | "vignette_amount" | "vignette_roundness" => (-100.0, 100.0),
        _ => return None,
    })
}

/// Every setting of a request is a known name and a value of its type, or the whole
/// request is refused by naming each bad one. (One bad field must not make a merged edit
/// fail to read: it would come back as all defaults and reset every slider.)
pub fn check_settings(settings: &Map<String, Value>) -> Result<(), String> {
    // Auto's proposal (#71) is written by Auto and nothing else: it is not a setting to put by hand.
    if settings.contains_key("auto") {
        return Err("Not applied: auto (what Auto proposed) is set by Auto itself (develop_auto_run), not by hand.".into());
    }
    check_known(settings)
}

/// [`check_settings`] without that refusal: for the changes Auto itself makes (it writes `auto`).
fn check_known(settings: &Map<String, Value>) -> Result<(), String> {
    let known = normalize(&Value::Null);
    let bad: Vec<String> = settings
        .iter()
        .filter_map(|(k, v)| {
            if !known.contains_key(k) {
                Some(format!("{k} (not a Develop setting)"))
            } else if serde_json::from_value::<crate::DevelopEdit>(json!({ k: v })).is_err() {
                Some(format!("{k} (wrong type: {v})"))
            } else {
                None
            }
        })
        .collect();
    if bad.is_empty() {
        // #150: masks that read other masks: no empty, missing, self or cyclic reference (a refused edit changes nothing)
        if let Some(v) = settings.get("masks") {
            if let Ok(e) = serde_json::from_value::<crate::DevelopEdit>(json!({ "masks": v })) {
                if let Some(why) = crate::mask_limit_problem(&e.masks).or_else(|| crate::mask_reference_problem(&e.masks)) {
                    return Err(format!("Not applied: masks ({why})."));
                }
            }
        }
        // #913: the spots are checked where the edit is made: each is a circle or a brush stroke with its numbers in range, and not too many
        if let Some(Value::Array(list)) = settings.get("removals") {
            if let Err(why) = super::remove::check_list(list) {
                return Err(format!("Not applied: removals ({why})."));
            }
        }
        return Ok(());
    }
    let names: Vec<&str> = known.keys().map(String::as_str).collect();
    Err(format!("Not applied: {}. Develop settings are: {}.", bad.join(", "), names.join(", ")))
}

/// What a photo's setting is now, as a number, the way Develop would show it: a raw's
/// sharpening and colour noise reduction that the edit leaves unset are the capture defaults.
fn current_number(stored: &Value, key: &str, is_raw: bool) -> f64 {
    let edit: crate::DevelopEdit = serde_json::from_value(stored.clone()).unwrap_or_default();
    match key {
        "sharpen_amount" => crate::sharpen_amount_for(&edit, is_raw) as f64,
        "noise_color" => crate::noise_color_for(&edit, is_raw) as f64,
        "sharpen_radius" => edit.sharpen_radius.unwrap_or(1.0) as f64,
        "trained_denoise_amount" => edit.trained_denoise_amount.unwrap_or(50.0) as f64,
        "grading_blending" => edit.grading_blending.unwrap_or(50.0) as f64,
        _ => normalize(stored).get(key).and_then(Value::as_f64).unwrap_or(0.0),
    }
}

/// Several photos, one change. `vibe` (a name, set by `develop.vibe.run`) only labels the history entry.
/// `per_photo` (`{ path: { key: value } }`, set by a vibe that matches a look, #685) puts values on single photos
/// over the shared `settings`; with it, `settings` may be empty.
pub fn snapshot_of(cat: &Catalog, list: &[String]) -> Value {
    let mut m = Map::new();
    for p in list {
        m.insert(p.clone(), cat.develop_get(p).ok().flatten().map_or(Value::Null, |(j, _)| Value::String(j)));
    }
    Value::Object(m)
}

/// The photos a `develop.set` reply says it skipped because the user changed them while a task ran (#977).
pub fn skipped_of(reply: &Value) -> Vec<String> {
    reply.get("skipped").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// The sentence a finish line ends with when some photos were left alone (the Tech Lead's words); empty for none.
pub fn left_alone(skipped: usize) -> String {
    match skipped {
        0 => String::new(),
        1 => " Left 1 alone because you changed it while it ran.".into(),
        n => format!(" Left {n} alone because you changed them while it ran."),
    }
}

pub fn many(payload: &Value) -> Result<Run, String> {
    let auto_flag = payload.get("auto").and_then(Value::as_bool).unwrap_or(false);
    // Auto put on an import's photos (#794 S4): the import's name labels the one history step.
    let import_name = payload.get("import").and_then(Value::as_str).map(str::to_string);
    let paths: Vec<String> = payload
        .get("paths")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .filter(|v: &Vec<String>| !v.is_empty())
        .ok_or("paths is required (a list of photo paths)")?;
    // A paste (#647): `from` is a photo whose settings of the named `groups` (the default groups when none are named)
    // go onto every path, in this same one change. The values are read from it inside the change.
    let from = payload.get("from").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let groups: Vec<String> = payload.get("groups").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let settings = if from.is_some() {
        if payload.get("settings").is_some() {
            return Err("Pass settings (values) or from (a photo to copy from), not both.".into());
        }
        group_keys(&groups)?.into_iter().map(|k| (k.to_string(), Value::Null)).collect::<Map<String, Value>>()
    } else {
        if payload.get("groups").is_some() {
            return Err("groups goes with from (a photo to copy the settings of).".into());
        }
        let given = payload.get("settings").and_then(Value::as_object);
        if payload.get("per_photo").is_some() {
            given.cloned().unwrap_or_default()
        } else {
            given.filter(|m| !m.is_empty()).ok_or("settings is required: an object of Develop settings, e.g. {\"exposure\": 0.5}.")?.clone()
        }
    };
    // Values for single photos, by canonical path.
    let mut per: std::collections::HashMap<String, Map<String, Value>> = std::collections::HashMap::new();
    if let Some(each) = payload.get("per_photo") {
        if from.is_some() {
            return Err("per_photo goes with settings, not with from.".into());
        }
        for (path, vals) in each.as_object().ok_or("per_photo is an object of path: settings.")? {
            let vals = vals.as_object().ok_or("per_photo: each photo's settings are an object.")?;
            if auto_flag { check_known(vals)? } else { check_settings(vals)? }
            per.insert(pathkey::canon(path), vals.clone());
        }
    }
    let add = match payload.get("mode").and_then(Value::as_str) {
        None | Some("set") => false,
        Some("add") if from.is_none() => true,
        Some("add") => return Err("A paste puts the source's values on the photos: mode is \"set\".".into()),
        Some(other) => return Err(format!("mode is \"set\" or \"add\", not \"{other}\".")),
    };
    if from.is_none() {
        if auto_flag { check_known(&settings)? } else { check_settings(&settings)? }
    }
    if add {
        for (k, v) in &settings {
            if range_of(k).is_none() {
                return Err(format!("Not applied: {k} (not a slider, so it cannot be added to; use mode \"set\")."));
            }
            if !v.is_number() {
                return Err(format!("Not applied: {k} (add needs a number, got {v})."));
            }
        }
    }
    let actor = super::actor_of(payload);
    let seq = SeqId::or_new(payload.get("seq").and_then(Value::as_str).and_then(SeqId::parse));
    let n = paths.len();
    let mut names: Vec<String> = settings.keys().cloned().collect();
    for vals in per.values() {
        for k in vals.keys() {
            if !names.contains(k) {
                names.push(k.clone());
            }
        }
    }
    let label_names = names.clone();
    // a change of the art filter alone is named for the filter (#1144)
    let filter_label = (from.is_none() && names == ["art_filter"]).then(|| settings.get("art_filter").map(|v| normalize(&json!({ "art_filter": v })))).flatten().map(|m| {
        let id = m.get("art_filter").and_then(|f| f.get("id")).and_then(Value::as_str);
        match id.and_then(crate::art_filters::find) {
            Some(f) => format!("Art filter {}", f.name),
            None => "No art filter".to_string(),
        }
    });
    let group_labels: Vec<&'static str> = if from.is_some() {
        let chosen: Vec<&str> = if groups.is_empty() { DEFAULT_GROUPS.to_vec() } else { groups.iter().map(String::as_str).collect() };
        GROUPS.iter().filter(|(n, ..)| chosen.iter().any(|c| c.eq_ignore_ascii_case(n))).map(|(_, l, _)| *l).collect()
    } else {
        Vec::new()
    };
    // #977: what an Auto task read when it started (`read`: path -> the edit it stored then, or null). A photo whose stored edit has changed since, in
    // anything but its masks, is the user's now: it is skipped whole, and counted. Masks merge by id into the list as stored.
    let read: Option<std::collections::HashMap<String, Value>> = payload
        .get("read")
        .and_then(Value::as_object)
        .map(|m| m.iter().map(|(p, v)| (pathkey::canon(p), v.clone())).collect());
    // the id of the one mask the run owns (Auto Texture's, the backdrop's): only it goes into the list as stored; every other mask is the user's
    let own_mask = payload.get("mask_id").and_then(Value::as_str).map(str::to_string);
    let skipped: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let skipped_in = skipped.clone();
    let from_reply = from.clone();
    // #913: spots go only to a photo of the shape of the one they were made on (dust is on the sensor, and a spot on a turned photo would sit in the wrong place). The
    // source is `from`, or `spots_from` for a paste the page carries the values of. Without a source (spots given outright) they go as given.
    let spots_from: Option<String> = from.clone().or_else(|| payload.get("spots_from").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string));
    let spots_skipped: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let spots_skipped_in = spots_skipped.clone();
    let vibe = payload.get("vibe").and_then(Value::as_str).map(str::to_string);
    let auto = payload.get("auto").and_then(Value::as_bool).unwrap_or(false);
    // #1141: the pass that follows an Auto once its model has landed names that Auto's request, to be one step with it
    let into = payload.get("fold_into").and_then(Value::as_str).map(str::to_string);
    let change = Change {
        build: Box::new(move |tx| {
            // the values to put: as given, or the source's as Develop shows them now
            let settings: Map<String, Value> = match &from {
                None => settings.clone(),
                Some(src) => {
                    if !crate::commands::photo_known_tx(tx, src)? {
                        anyhow::bail!("Not applied: {src} (the photo to copy from) is not in the catalog.");
                    }
                    let params = tx.develop_params(&storylight_ingest::location::File::parse(src)?)?.unwrap_or_default();
                    let (shown, _) = as_shown(&params, storylight_ingest::is_raw_path(std::path::Path::new(src)));
                    settings.keys().filter_map(|k| shown.get(k).map(|v| (k.clone(), v.clone()))).collect()
                }
            };
            // the shape of the spots' source: true landscape (or square), false portrait; `None` when none is stored
            let carries_spots = settings.contains_key("removals") || per.values().any(|m| m.contains_key("removals"));
            let source_shape: Option<Option<bool>> = match (&spots_from, carries_spots) {
                (Some(src), true) => Some(tx.photo_dims(&storylight_ingest::location::File::parse(src).map_err(|e| anyhow::anyhow!("{src}: {e}"))?)?.map(|(w, h)| w >= h)),
                _ => None,
            };
            let mut ops = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for path in &paths {
                let key = pathkey::canon(path);
                if !seen.insert(key.clone()) {
                    continue;
                }
                if !crate::commands::photo_known_tx(tx, path)? {
                    anyhow::bail!("Not applied: {path} is not in the catalog.");
                }
                let row = tx.develop_params(&storylight_ingest::location::File::parse(path)?)?;
                let first = row.is_none();
                let stored = row.and_then(|j| serde_json::from_str::<Value>(&j).ok()).unwrap_or(Value::Null);
                let task_read = read.as_ref().and_then(|r| r.get(&key));
                if task_read.is_some_and(|was| changed_since(was, &stored)) {
                    skipped_in.lock().unwrap_or_else(|e| e.into_inner()).push(path.clone());
                    continue;
                }
                let is_raw = storylight_ingest::is_raw_path(std::path::Path::new(path));
                let mut keys = Map::new();
                let own = per.get(&key);
                let shared = settings.iter().filter(|(k, _)| own.map_or(true, |o| !o.contains_key(*k)));
                for (k, v) in shared.chain(own.into_iter().flatten()) {
                    let given = if add {
                        let (lo, hi) = range_of(k).expect("checked above");
                        json!((current_number(&stored, k, is_raw) + v.as_f64().unwrap_or(0.0)).clamp(lo, hi))
                    } else {
                        v.clone()
                    };
                    // Through DevelopEdit, so the stored number has the f32 rounding every other edit has.
                    keys.insert(k.clone(), normalize(&json!({ k: given })).get(k).cloned().unwrap_or(Value::Null));
                }
                // spots only onto a photo of the same shape as their source; a photo or a source with no size stored is skipped too, and listed
                if let Some(source) = source_shape {
                    if keys.contains_key("removals") {
                        let same = match (source, tx.photo_dims(&storylight_ingest::location::File::parse(path).map_err(|e| anyhow::anyhow!("{path}: {e}"))?)?.map(|(w, h)| w >= h)) {
                            (Some(a), Some(b)) => a == b,
                            _ => false,
                        };
                        if !same {
                            keys.remove("removals");
                            spots_skipped_in.lock().unwrap_or_else(|e| e.into_inner()).push(path.clone());
                        }
                    }
                }
                // the run's mask list was made from the photo as it stood at the start: what is stored now is the base, and only Auto Texture's own
                // mask goes into it (replacing its old one, or added)
                if let (Some(_), Some(id)) = (task_read, own_mask.as_deref()) {
                    let ours = keys.get("masks").and_then(Value::as_array).and_then(|l| l.iter().find(|m| m.get("id").and_then(Value::as_str) == Some(id))).cloned();
                    let now: Vec<Value> = stored.get("masks").and_then(Value::as_array).cloned().unwrap_or_default();
                    match ours.map(|m| merge_own_mask(&now, m, id)) {
                        Some(Some(list)) => keys.insert("masks".into(), Value::Array(list)),
                        _ => keys.remove("masks"), // none of the run's own, or the photo is full: its list stays as it is
                    };
                }
                // A photo's first edit takes the lens-correction setting as its own choice (#688); its undo removes it.
                if first && !keys.contains_key("lens_correction") && keys.iter().any(|(k, v)| stored.get(k).unwrap_or(&Value::Null) != v) {
                    keys.insert("lens_correction".into(), json!(tx.lens_correction_default()));
                }
                ops.push(Op::SetDevelop { path: key, keys });
            }
            Ok(ops)
        }),
        scope: history::LIBRARY.into(),
        actor,
        seq,
        cause: "update",
        label: Box::new(move |d| {
            if auto && import_name.is_some() {
                label_auto_import(import_name.as_deref().unwrap_or(""), d.facts.len())
            } else if auto {
                label_auto(d.facts.len(), actor)
            } else if let Some(name) = &vibe {
                label_vibe(name, d.facts.len(), actor)
            } else if let Some(what) = &filter_label {
                label_filter(what, d.facts.len(), actor)
            } else if group_labels.is_empty() {
                label_many(&label_names, d.facts.len(), actor)
            } else {
                label_paste(&group_labels, d.facts.len(), actor)
            }
        }),
        reply: Box::new(move |_, d| {
            let skipped = skipped.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let skipped_spots = spots_skipped.lock().unwrap_or_else(|e| e.into_inner()).clone();
            Ok(json!({ "photos": n, "changed": d.facts.len(), "settings": names, "mode": if add { "add" } else { "set" }, "from": from_reply, "skipped": skipped, "skipped_spots": skipped_spots }))
        }),
    };
    Ok(match into {
        Some(into) => Run::OpsInto(change, into),
        None => Run::Ops(change),
    })
}

/// `now` (the photo's masks as stored) with the run's own mask `ours` in place of the one with its id, or added at the end; `None` when the photo
/// is full and has none of ours to replace. (#977)
fn merge_own_mask(now: &[Value], ours: Value, id: &str) -> Option<Vec<Value>> {
    let mut out = now.to_vec();
    match out.iter().position(|m| m.get("id").and_then(Value::as_str) == Some(id)) {
        Some(i) => out[i] = ours,
        None if out.len() >= storylight_pipeline::masks::MAX_MASKS => return None,
        None => out.push(ours),
    }
    Some(out)
}

/// Is the edit stored now different from the one a task read (`was`: its params text, or null for none), in anything but its masks? (#977)
fn changed_since(was: &Value, stored: &Value) -> bool {
    // through DevelopEdit, as every stored edit is: a photo with no edit and one saved with every setting at its default are the same edit
    let parse = |v: &Value| -> Map<String, Value> {
        let m = match v {
            Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
            other => other.clone(),
        };
        let mut n = normalize(&m);
        n.remove("masks");
        n
    };
    let (mut before, mut now) = (parse(was), parse(stored));
    // a photo's first edit takes the lens-correction setting as its own choice (#688): that alone is not the user changing the picture
    if was.is_null() {
        before.remove("lens_correction");
        now.remove("lens_correction");
    }
    before != now
}

/// "Auto on import: Trip, 8 photos".
fn label_auto_import(name: &str, n: usize) -> String {
    let photos = format!("{n} photo{}", if n == 1 { "" } else { "s" });
    if name.trim().is_empty() { format!("Auto on import: {photos}") } else { format!("Auto on import: {}, {photos}", name.trim()) }
}

/// "Auto on 8 photos".
fn label_auto(n: usize, actor: Actor) -> String {
    let what = format!("Auto on {n} photo{}", if n == 1 { "" } else { "s" });
    match actor {
        Actor::Assistant => format!("Claude: {what}"),
        _ => what,
    }
}

/// "Art filter Honey on 8 photos".
fn label_filter(what: &str, n: usize, actor: Actor) -> String {
    let what = format!("{what} on {n} photo{}", if n == 1 { "" } else { "s" });
    match actor {
        Actor::Assistant => format!("Claude: {what}"),
        _ => what,
    }
}

/// "Vibe Moody on 8 photos".
fn label_vibe(name: &str, n: usize, actor: Actor) -> String {
    let what = format!("Vibe {name} on {n} photo{}", if n == 1 { "" } else { "s" });
    match actor {
        Actor::Assistant => format!("Claude: {what}"),
        _ => what,
    }
}

/// "Paste Light, Color on 8 photos".
fn label_paste(groups: &[&str], n: usize, actor: Actor) -> String {
    let what = format!("Paste {} on {} photo{}", groups.join(", "), n, if n == 1 { "" } else { "s" });
    match actor {
        Actor::Assistant => format!("Claude: {what}"),
        _ => what,
    }
}

/// "Exposure on 8 photos", "Claude: Exposure, Temp on 1 photo".
fn label_many(keys: &[String], n: usize, actor: Actor) -> String {
    let what = format!("{} on {} photo{}", label(keys), n, if n == 1 { "" } else { "s" });
    match actor {
        Actor::Assistant => format!("Claude: {what}"),
        _ => what,
    }
}

pub fn handle(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path is required")?;
    let after = edit_from(&msg.payload, "after", false)?;
    let actor = super::actor_of(&msg.payload);
    // `step: false` (#1074): the page's save of the whole edit mid-drag. It is stored like any develop.set and writes no history step (the gesture's own
    // develop.set, at the drag's end, is the one undo step), then says it was saved (`develop.saved`: the render refresh, the deep-denoise worker).
    // Only the page may send it: an agent's edit is always a step.
    let step = msg.payload.get("step").and_then(Value::as_bool).unwrap_or(true);
    if !step && matches!(actor, Actor::Assistant) {
        return Err("step: false is the Develop screen's own save; an edit made by an agent is always one undo step.".into());
    }
    let before = if step { edit_from(&msg.payload, "before", true)? } else { after.clone() };
    let keys = set(cat, &msg.id, path, &before, &after, actor).map_err(|e| e.to_string())?;
    if !step {
        let denoise = serde_json::from_value::<crate::DevelopEdit>(Value::Object(after.clone())).map(|e| e.trained_denoise).unwrap_or_default();
        crate::bus_bridge::publish("develop.saved", json!({ "path": path, "trained_denoise": denoise }));
    }
    // #935: an edit Claude made repaints the photo if it is open in Develop (the screen's own saves show themselves, so they say nothing)
    if matches!(actor, Actor::Assistant) && !keys.is_empty() {
        publish_changed(path, &after);
    }
    Ok(json!({ "path": path, "changed": keys }))
}

/// The Temp and Tint (Develop's -100..100 units, to a tenth) that make the pixels around (`x`, `y`)
/// of `path` neutral, fractions of the developed frame (#648). The patch is read before any white
/// balance, so the answer is the same whatever Temp and Tint are now. A patch that cannot be judged
/// is refused with the reason.
pub fn wb_eyedropper(cat: &Catalog, path: &str, x: f32, y: f32) -> Result<(f32, f32), String> {
    use storylight_pipeline::color::{white_balance_for_neutral, WbRefusal};
    if !(x.is_finite() && y.is_finite()) || !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return Err("x and y are fractions of the frame, 0 to 1 (0,0 is the top left).".into());
    }
    let patch = crate::export::develop_patch(cat, path, x, y, &storylight_pipeline::CancelFlag::default()).map_err(|f| f.message())?;
    if patch.used * 2 < patch.of {
        return Err(format!(
            "Not a usable spot: {} of the {} pixels there are clipped (pure white) or black, so the colour cannot be judged. Pick something that is neutral and not blown out.",
            patch.of - patch.used,
            patch.of
        ));
    }
    let (t, n) = white_balance_for_neutral(patch.mean).map_err(|why| match why {
        WbRefusal::TooDark => "Too dark to judge a colour cast there. Pick a brighter neutral spot.".to_string(),
        WbRefusal::Clipped => "That spot is clipped (a channel is at its maximum), so its colour is not known. Pick something neutral that is not blown out.".to_string(),
        WbRefusal::TooColoured => "That spot is a strong colour, not a grey or white: even the full Temp and Tint would not make it neutral. Pick something that should be neutral.".to_string(),
    })?;
    let round = |v: f32| (v * 1000.0).round() / 10.0; // -1..1 -> -100..100 to a tenth
    Ok((round(t), round(n)))
}

/// The hue (degrees) and saturation (percent) of the spot at (`x`, `y`) of `path`, fractions of the developed
/// frame, as a hue range mask would read it there: after the photo's own global White Balance and Exposure,
/// as the screen encodes it (#151). A spot with no hue to speak of (blown, black, or grey) is refused with
/// the reason, so a range is never set from a colour it cannot select by.
pub fn hue_at(cat: &Catalog, path: &str, x: f32, y: f32) -> Result<(f32, f32), String> {
    if !(x.is_finite() && y.is_finite()) || !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return Err("x and y are fractions of the frame, 0 to 1 (0,0 is the top left).".into());
    }
    let patch = crate::export::develop_patch_shown(cat, path, x, y, &storylight_pipeline::CancelFlag::default()).map_err(|f| f.message())?;
    if patch.encoded_used * 2 < patch.of {
        return Err(format!(
            "Not a usable spot: {} of the {} pixels there are blown out or black, so its colour cannot be judged. Pick a spot with a colour that is not clipped.",
            patch.of - patch.encoded_used,
            patch.of
        ));
    }
    hue_of_encoded(patch.encoded)
}

/// The hue and saturation of an encoded colour, or why it has none worth selecting by (a grey).
pub fn hue_of_encoded(c: [f32; 3]) -> Result<(f32, f32), String> {
    let (h, s) = storylight_pipeline::masks::hue_sat(c);
    if s < 0.08 {
        return Err("That spot is grey, so it has no hue to select by. Pick something with a colour.".into());
    }
    Ok(((h * 10.0).round() / 10.0, (s * 1000.0).round() / 10.0))
}

/// `develop.hue.get` (#151): the hue and saturation at a spot, to set a hue range from. Reads only.
/// Payload: `path`, `x`, `y`.
pub fn hue_get_run(c: &Ctx) -> Result<Run, String> {
    let path = c.msg.payload.get("path").and_then(Value::as_str).ok_or("path is required")?;
    let coord = |k: &str| c.msg.payload.get(k).and_then(Value::as_f64).map(|v| v as f32).ok_or(format!("{k} is required (0 to 1, a fraction of the frame)"));
    let (hue, sat) = hue_at(c.cat, path, coord("x")?, coord("y")?)?;
    Ok(Run::Done(json!({ "path": path, "hue": hue, "saturation": sat })))
}

/// `develop.wb.eyedropper.run`: set the photo's Temp and Tint from a spot that should be neutral, as one undo
/// step in that photo's own Develop history (what moving the two sliders is). Payload: `path`, `x`, `y`.
pub fn wb_eyedropper_run(c: &Ctx) -> Result<Run, String> {
    let path = c.msg.payload.get("path").and_then(Value::as_str).ok_or("path is required")?;
    let coord = |k: &str| c.msg.payload.get(k).and_then(Value::as_f64).map(|v| v as f32).ok_or(format!("{k} is required (0 to 1, a fraction of the frame)"));
    let (temp, tint) = wb_eyedropper(c.cat, path, coord("x")?, coord("y")?)?;
    let stored: Value = c.cat.develop_get(path).ok().flatten().and_then(|(j, _)| serde_json::from_str(&j).ok()).unwrap_or(Value::Null);
    let before = normalize(&stored);
    let mut after = before.clone();
    after.insert("temp".into(), json!(temp));
    after.insert("tint".into(), json!(tint));
    let was = |k: &str| before.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let (was_temp, was_tint) = (was("temp"), was("tint"));
    let keys = set(c.cat, &c.msg.id, path, &before, &after, super::actor_of(&c.msg.payload)).map_err(|e| e.to_string())?;
    publish_changed(path, &after);
    Ok(Run::Done(json!({ "path": path, "temp": temp, "tint": tint, "was_temp": was_temp, "was_tint": was_tint, "changed": keys })))
}

/// Write the "after" edit and record the keys that differ from "before".
/// Returns those keys (empty = nothing to record).
pub fn set(
    cat: &Catalog,
    msg_id: &str,
    path: &str,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    actor: Actor,
) -> anyhow::Result<Vec<String>> {
    // #934: the mask limits are checked here too, so the Develop screen (which sends the whole edit) is held to them like the MCP is
    if let Some(v) = after.get("masks") {
        if let Ok(e) = serde_json::from_value::<crate::DevelopEdit>(json!({ "masks": v })) {
            if let Some(why) = crate::mask_limit_problem(&e.masks) {
                anyhow::bail!("Not applied: masks ({why}).");
            }
        }
    }
    let mut keys: Vec<String> = after.keys().filter(|k| before.get(*k) != after.get(*k)).cloned().collect();
    // The photo's lens-correction choice (#688) is its own: an edit that names none keeps the stored one (the
    // Develop screen sends the whole edit), and a photo's first edit takes the setting as its choice. The reply does
    // not list it.
    let mut after = after.clone();
    let mut lens_added = false;
    if after.get("lens_correction").map_or(true, Value::is_null) {
        let row = cat.develop_get(path)?;
        let kept = row.as_ref().and_then(|(j, _)| serde_json::from_str::<Value>(j).ok()).and_then(|v| v.get("lens_correction").cloned()).filter(|v| !v.is_null());
        match kept {
            Some(v) => {
                after.insert("lens_correction".into(), v);
            }
            None if row.is_none() && !keys.is_empty() => {
                after.insert("lens_correction".into(), json!(cat.settings().lens_correction_default));
                keys.push("lens_correction".into());
                lens_added = true;
            }
            None => {}
        }
    }
    let after = &after;
    super::record_change(cat, TOPIC, msg_id, &scope(path), actor, |tx| {
        tx.develop_write(&storylight_ingest::location::File::parse(path)?, &serde_json::to_string(after)?)?;
        if keys.is_empty() {
            return Ok(((), None));
        }
        // A setting the "before" edit does not have is put back by removing it (null).
        let pick = |m: &Map<String, Value>| -> Map<String, Value> {
            keys.iter().map(|k| (k.clone(), m.get(k).cloned().unwrap_or(Value::Null))).collect()
        };
        let canon = pathkey::canon(path);
        let forward = Op::SetDevelop { path: canon.clone(), keys: pick(after) };
        let inverse = Op::SetDevelop { path: canon, keys: pick(before) };
        Ok(((), Some(super::Recorded { forward, inverse, label: label(&keys) })))
    })?;
    if lens_added {
        keys.retain(|k| k != "lens_correction");
    }
    Ok(keys)
}

/// "Exposure", "Exposure, Contrast", "Exposure, Contrast + 3 more".
fn label(keys: &[String]) -> String {
    let nice = |k: &str| {
        let mut s = k.replace('_', " ");
        if let Some(c) = s.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        s
    };
    // The lens choice a first edit carries along is not what the user changed (#688).
    let named: Vec<String> = keys.iter().filter(|k| k.as_str() != "lens_correction").cloned().collect();
    let keys = if named.is_empty() { keys } else { &named[..] };
    let shown: Vec<String> = keys.iter().take(2).map(|k| nice(k)).collect();
    match keys.len() {
        0 => "Develop edit".into(),
        1 | 2 => shown.join(", "),
        n => format!("{} + {} more", shown.join(", "), n - 2),
    }
}

#[cfg(test)]
mod tests {
    /// The history says "Auto on N photos" (JW, 2026-12-12, #1068: one Auto, one name everywhere; it said "Auto fix" from #737), and Claude's runs say so too.
    #[test]
    fn the_history_calls_auto_fix_by_its_name() {
        assert_eq!(label_auto(1, Actor::User), "Auto on 1 photo");
        assert_eq!(label_auto(8, Actor::User), "Auto on 8 photos");
        assert_eq!(label_auto(2, Actor::Assistant), "Claude: Auto on 2 photos");
    }

    /// #151: a hue picked off the photo is the hue a range mask reads: pure red is 0, a sky blue is near 210,
    /// and a grey (or nothing) has none to select by.
    #[test]
    fn a_hue_is_read_from_the_encoded_colour_and_a_grey_has_none() {
        assert_eq!(hue_of_encoded([0.9, 0.1, 0.1]).unwrap().0, 0.0);
        let (h, s) = hue_of_encoded([0.35, 0.55, 0.9]).unwrap();
        assert!((h - 218.2).abs() < 0.1 && (s - 61.1).abs() < 0.1, "{h} {s}");
        assert!(hue_of_encoded([0.5, 0.5, 0.5]).unwrap_err().contains("grey"));
        assert!(hue_of_encoded([0.50, 0.52, 0.5]).is_err(), "a nearly grey spot has no hue worth selecting by");
        assert!(hue_of_encoded([0.0, 0.0, 0.0]).is_err());
    }

    use super::*;

    /// A stored edit counts as an edit only when it changes the picture from
    /// what Develop shows for an untouched photo of that kind. Develop saves
    /// the whole panel on every save (ui/develop.js), so a row can say a lot and
    /// change nothing; every case reports its own result, so one run shows all
    /// the wrong ones.
    /// #647: every Develop setting is in exactly one group, so a paste of all the groups carries the whole edit,
    /// and Geometry is the one group that is not on by default.
    #[test]
    fn every_develop_setting_is_in_exactly_one_group_and_geometry_is_off_by_default() {
        let all: Vec<String> = normalize(&Value::Null).keys().cloned().collect();
        for key in &all {
            if key == "auto" {
                continue; // Auto's proposal (#71) is no setting
            }
            let n = GROUPS.iter().filter(|(_, _, keys)| keys.contains(&key.as_str())).count();
            assert_eq!(n, 1, "{key} is in {n} groups");
        }
        for (name, _, keys) in GROUPS {
            for k in *keys {
                assert!(all.iter().any(|a| a == k), "{name} names {k}, which is not a Develop setting");
            }
        }
        let default: Vec<&str> = DEFAULT_GROUPS.to_vec();
        assert!(!default.contains(&"geometry") && !default.contains(&"masks") && default.len() == GROUPS.len() - 4 && !default.contains(&"trained_denoise") && !default.contains(&"remove"), "{default:?}");
        assert_eq!(group_keys(&[]).unwrap().len(), default.iter().map(|g| GROUPS.iter().find(|(n, ..)| n == g).unwrap().2.len()).sum::<usize>(), "no groups named means the default ones");
        assert!(!group_keys(&[]).unwrap().contains(&"crop_left"), "a paste with no groups named never carries the crop");
        assert!(group_keys(&["geometry".to_string()]).unwrap().contains(&"crop_left"));
        assert!(group_keys(&["wibble".to_string()]).unwrap_err().contains("wibble"), "an unknown group is named");
    }

    /// #913 3c: spots are pasted only onto a photo of the shape of the one they were made on. A target (or a source) with no size stored is skipped too and listed in
    /// `skipped_spots`; every other setting of the paste still lands on every photo, in ONE history step. Both routes: the page's values with `spots_from`, and `from`.
    #[test]
    fn spots_are_pasted_only_onto_a_photo_of_the_same_shape_and_the_others_are_listed() {
        use crate::commands::{execute, find};
        let d = std::env::temp_dir().join(format!("sl-paste-spots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let photo = |name: &str, dims: Option<(u32, u32)>| -> String {
            std::fs::write(d.join(name), b"raw").unwrap();
            let p = d.join(name).to_string_lossy().replace('\\', "/");
            cat.transaction(|tx| tx.set_exif(&p, None, None, None, dims.map(|x| x.0), dims.map(|x| x.1))).unwrap();
            p
        };
        let (src, same, other, unknown) = (photo("src.cr3", Some((4000, 6000))), photo("same.cr3", Some((3000, 4500))), photo("other.cr3", Some((6000, 4000))), photo("unknown.cr3", None));
        let spot = json!({ "kind": "circle", "cx": 0.3, "cy": 0.4, "r": 0.02, "feather": 20 });
        let send = |payload: Value| execute(find("develop.set").unwrap(), &cat, storylight_bus::bus(), &storylight_bus::Message::backend("develop.set", payload));
        send(json!({ "paths": [src], "settings": { "removals": [spot] } })).unwrap();
        let spots = |p: &str| super::super::remove::spots_of(&cat, p).unwrap().len();
        assert_eq!(spots(&src), 1, "spots given outright go as given (no source named)");
        let history = || cat.history_list("library", 50).unwrap().len();
        let before = history();
        // the page's route: the values with the photo they were copied from
        let r = send(json!({ "paths": [same, other, unknown], "settings": { "removals": [spot], "exposure": 0.5 }, "spots_from": src })).unwrap();
        let listed = |r: &Value| -> Vec<String> { r["skipped_spots"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect() };
        assert_eq!(listed(&r), vec![other.clone(), unknown.clone()], "the other way round, and one with no size stored, are skipped and listed");
        assert_eq!((spots(&same), spots(&other), spots(&unknown)), (1, 0, 0));
        for p in [&same, &other, &unknown] {
            assert_eq!(as_shown(&cat.develop_get(p).unwrap().unwrap().0, true).0["exposure"], json!(0.5), "every other setting still lands on {p}");
        }
        assert_eq!(history(), before + 1, "one paste, one step");
        // Claude's route: from and the group
        let r = send(json!({ "paths": [other, same], "from": src, "groups": ["remove"] })).unwrap();
        assert_eq!(listed(&r), vec![other.clone()]);
        // a source with no size stored: nothing is carried
        let r = send(json!({ "paths": [same], "from": unknown, "groups": ["remove"] })).unwrap();
        assert_eq!(listed(&r), vec![same.clone()], "no size for the source: skipped, not carried");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #147: masks are an ordinary setting: Claude sets them with develop_set, a bad one is named, and Masks is
    /// a group of its own that a copy and paste leaves out unless it is asked for.
    /// #150: masks that read other masks are checked where the edit is made: a good graph passes (the reader may come before
    /// the mask it reads), and an empty, missing, self or cyclic reference is refused with the masks named.
    #[test]
    fn masks_that_read_masks_are_checked_at_the_edit_and_a_bad_graph_is_refused_by_name() {
        let lum = json!({ "op": "add", "kind": "luminance", "lo": 60 });
        let reads = |id: &str| json!({ "op": "add", "kind": "mask", "mask": id });
        let mask = |id: &str, name: &str, comps: Value| json!({ "id": id, "name": name, "components": comps });
        let check = |masks: Value| check_settings(json!({ "masks": masks }).as_object().unwrap());
        assert!(check(json!([mask("a", "Sky", json!([lum])), mask("b", "Bright sky", json!([reads("a"), lum]))])).is_ok(), "a reader after the mask it reads");
        assert!(check(json!([mask("b", "Bright sky", json!([reads("a")])), mask("a", "Sky", json!([lum]))])).is_ok(), "and before it: the order is the host's");
        let err = |masks: Value| check(masks).unwrap_err();
        let e = err(json!([mask("a", "Loop", json!([reads("a")]))]));
        assert!(e.contains("'Loop' would use itself"), "{e}");
        let e = err(json!([mask("a", "Sky", json!([reads("b")])), mask("b", "Bright sky", json!([reads("a")]))]));
        assert!(e.contains("'Sky' -> 'Bright sky' -> 'Sky'"), "a cycle of two, the path named: {e}");
        let e = err(json!([mask("a", "One", json!([reads("b")])), mask("b", "Two", json!([lum, reads("c")])), mask("c", "Three", json!([reads("a")]))]));
        assert!(e.contains("'One' -> 'Two' -> 'Three' -> 'One'"), "a cycle of three: {e}");
        let e = err(json!([mask("b", "Bright sky", json!([reads("zzz")]))]));
        assert!(e.contains("'Bright sky' uses a mask that is not in this edit"), "a reference to a deleted mask: {e}");
        let e = err(json!([mask("a", "", json!([reads("")]))]));
        assert!(e.contains("mask 1 has an 'Another mask' range with no mask chosen"), "an unnamed mask is told by its place: {e}");
        let e = err(json!([mask("a", "Sky", json!([lum])), mask("a", "Plants", json!([lum]))]));
        assert!(e.contains("same id"), "two masks with one id: {e}");
        assert!(err(json!([mask("a", "Loop", json!([reads("a")]))])).starts_with("Not applied: masks ("), "the refusal says it was not applied and names the setting");
    }

    #[test]
    fn masks_are_a_setting_with_a_group_of_their_own_and_a_bad_one_is_named() {
        let good = json!({ "masks": [{ "name": "Sky", "components": [{ "op": "add", "kind": "luminance", "lo": 60 }] }] });
        assert!(check_settings(good.as_object().unwrap()).is_ok());
        let bad_op = json!({ "masks": [{ "components": [{ "op": "wibble" }] }] });
        assert!(check_settings(bad_op.as_object().unwrap()).unwrap_err().contains("masks"), "an unknown join is refused by naming the setting");
        let bad_kind = json!({ "masks": [{ "components": [{ "kind": "sparkle" }] }] });
        assert!(check_settings(bad_kind.as_object().unwrap()).is_err());
        assert!(group_keys(&["masks".to_string()]).unwrap().contains(&"masks"));
        assert!(!group_keys(&[]).unwrap().contains(&"masks"), "a paste with no groups named never carries the masks");
        assert!(normalize(&Value::Null).contains_key("masks"), "an edit always says what masks it has");
    }

    #[test]
    fn a_stored_edit_counts_only_when_it_changes_the_picture() {
        // The panel as Develop saves it for a photo whose sliders are at their
        // defaults: the Detail defaults of a raw (40 sharpening, 25 colour noise
        // reduction) or of a JPEG (0, 0), and the panel's own resting values for
        // the vignette spread and softness and the sharpen radius.
        let panel = |sharpen: f64, color: f64| {
            json!({"exposure": 0, "vignette_midpoint": 50, "vignette_feather": 50,
                   "sharpen_amount": sharpen, "sharpen_radius": 1, "noise_color": color,
                   "crop_left": 0, "crop_top": 0, "crop_right": 0, "crop_bottom": 0,
                   "rotate_quarters": 0, "flip_h": false, "flip_v": false, "profile": null})
        };
        // (what the row says, a raw?, does it count as an edit)
        let cases: Vec<(&str, Value, bool, bool)> = vec![
            ("no settings", json!({}), false, false),
            ("no settings, raw", json!({}), true, false),
            ("panel defaults, JPEG", panel(0.0, 0.0), false, false),
            ("panel defaults, raw", panel(40.0, 25.0), true, false),
            ("a raw's Detail defaults on a JPEG", panel(40.0, 25.0), false, true),
            ("sharpening and colour noise off on a raw", panel(0.0, 0.0), true, true),
            ("exposure", json!({"exposure": 0.5}), false, true),
            ("crop", json!({"crop_left": 0.1}), false, true),
            ("straighten", json!({"straighten": 1.5}), false, true),
            ("flip horizontally", json!({"flip_h": true}), false, true),
            ("flip vertically", json!({"flip_v": true}), false, true),
            ("quarter-turn", json!({"rotate_quarters": 1}), false, true),
            ("colour profile", json!({"profile": "Camera neutral"}), true, true),
            ("vignette", json!({"vignette_amount": -20}), false, true),
            ("sharpening on a JPEG", json!({"sharpen_amount": 30}), false, true),
            ("sharpen radius on a raw", json!({"sharpen_radius": 2.0}), true, true),
            ("sharpen masking on a raw", json!({"sharpen_masking": 50}), true, true),
            ("vignette spread with no vignette", json!({"vignette_midpoint": 80, "vignette_feather": 10, "vignette_roundness": 30}), false, false),
            ("sharpen radius and masking with no sharpening", json!({"sharpen_amount": 0, "sharpen_radius": 2.5, "sharpen_masking": 60}), false, false),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .filter(|(_, row, is_raw, edited)| is_edited(&row.to_string(), *is_raw) != *edited)
            .map(|(what, _, _, edited)| format!("{what} should {}count", if *edited { "" } else { "not " }))
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert!(!is_edited("not json", false), "a row that cannot be read is what Develop shows: the defaults");
    }

    /// MSG-41: an edit that cannot be read is an error, not a full default edit saved over
    /// the photo's real one. A missing `before` (a photo with no edit yet) is the defaults.
    #[test]
    fn develop_set_refuses_an_edit_it_cannot_read() {
        let d = std::env::temp_dir().join(format!("sl-develop-set-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let req = |payload: Value| handle(&cat, &Message::backend(TOPIC, payload));
        let good = json!({"path": "c:/shoot/a.cr3", "after": {"exposure": 0.5}});
        assert!(req(good).is_ok(), "no before: the defaults");
        let stored = cat.develop_get("c:/shoot/a.cr3").unwrap().unwrap().0;
        let bad_after = req(json!({"path": "c:/shoot/a.cr3", "before": {"exposure": 0.5}, "after": {"exposure": "loud"}}));
        assert!(bad_after.is_err(), "an after that does not read is refused");
        let bad_before = req(json!({"path": "c:/shoot/a.cr3", "before": "nonsense", "after": {"exposure": 1.0}}));
        assert!(bad_before.is_err(), "so is a before that does not");
        let no_after = req(json!({"path": "c:/shoot/a.cr3", "before": {"exposure": 0.5}}));
        assert!(no_after.is_err(), "and a missing after");
        assert_eq!(cat.develop_get("c:/shoot/a.cr3").unwrap().unwrap().0, stored, "the stored edit is untouched by the refused ones");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The two lanes of the real wiring (the command lane and the ui-writes lane) on one catalog, with a photo in it.
    fn both_lanes(name: &str) -> (&'static storylight_bus::Bus, std::sync::Arc<Catalog>, Vec<storylight_bus::Receiver>) {
        let d = std::env::temp_dir().join(format!("sl-develop-lanes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        cat.photo_add(&[("c:/shoot/a.cr3".into(), 1)]).unwrap();
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let mut lanes = crate::commands::init_on(bus, cat.clone());
        lanes.extend(crate::ui_writes::init_on(bus, cat.clone()));
        (bus, cat, lanes)
    }

    /// Hold the catalog's one writer for `ms` from a thread, as a slow row does (JW's log: `collection.privacy.set` held it 1238 ms), and return once it has it.
    fn hold_writer(cat: &std::sync::Arc<Catalog>, ms: u64) -> std::thread::JoinHandle<()> {
        let held = std::sync::Arc::new(std::sync::Barrier::new(2));
        let h = {
            let (cat, held) = (cat.clone(), held.clone());
            std::thread::spawn(move || {
                cat.transaction(|_| {
                    held.wait();
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    Ok(())
                })
                .unwrap();
            })
        };
        held.wait();
        h
    }

    fn exposure_stored(cat: &Catalog) -> f64 {
        let j = cat.develop_get("c:/shoot/a.cr3").unwrap().unwrap().0;
        serde_json::from_str::<Value>(&j).unwrap()["exposure"].as_f64().unwrap()
    }

    /// #1048 step 1 (FPA's hypothesis, measured): the gesture's end (`develop.set`, before 0.0 after 0.5) waits behind a slow row; the next drag's save
    /// (`develop.set` with `step: false`, 0.9) is sent after it. Sent in that order, they are stored in that order: the newest edit is the stored one. (On two lanes
    /// the save went through at once and the older gesture then replaced it: stored 0.5.)
    #[test]
    fn a_busy_command_lane_cannot_put_an_older_edit_over_a_newer_save() {
        let (bus, cat, _lanes) = both_lanes("order");
        cat.develop_set("c:/shoot/a.cr3", r#"{"exposure":0.0}"#).unwrap();
        let writer = hold_writer(&cat, 400);
        // a flag press is the row the lane is stuck on (it needs the writer), the gesture is queued behind it, the save comes after
        bus.request(Message::backend("photo.flag.set", json!({"paths": ["c:/shoot/a.cr3"], "flag": "pick"}))).unwrap();
                bus.request(Message::backend(TOPIC, json!({"path": "c:/shoot/a.cr3", "before": {"exposure": 0.0}, "after": {"exposure": 0.5}}))).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(80));
        bus.request(Message::backend(TOPIC, json!({"path": "c:/shoot/a.cr3", "after": {"exposure": 0.9}, "step": false}))).unwrap();
        writer.join().unwrap();
        assert_eq!(bus.wait_idle(std::time::Duration::from_secs(10)), 0);
        let stored = exposure_stored(&cat);
        assert!((stored - 0.9).abs() < 1e-6, "the older gesture's 0.5 replaced the newer save's 0.9: stored {stored}");
        // the history keeps only the gesture's step, its keys before to after (#1048 (d)); the save is no step
        let steps = cat.history_list("image:c:/shoot/a.cr3", 10).unwrap();
        assert_eq!(steps.len(), 1, "{steps:?}");
        assert_eq!(steps[0].op, Op::SetDevelop { path: "c:/shoot/a.cr3".into(), keys: json!({"exposure": 0.5}).as_object().unwrap().clone() });
        assert_eq!(steps[0].inverse, Op::SetDevelop { path: "c:/shoot/a.cr3".into(), keys: json!({"exposure": 0.0}).as_object().unwrap().clone() });
    }

    /// #1048 (b): a save still queued behind a slow row when the app quits is written before it goes: the exit waits for the lanes (`wait_idle`,
    /// EXIT_LANE_WAIT 5 s), and this save is one of the things it waits for. Also measures what a busy lane adds to a save (printed).
    #[test]
    fn a_save_queued_behind_a_slow_row_is_written_before_the_app_exits() {
        let (bus, cat, _lanes) = both_lanes("exit");
        cat.develop_set("c:/shoot/a.cr3", r#"{"exposure":0.0}"#).unwrap();
        // idle lane: the save's own round trip
        let t = std::time::Instant::now();
        bus.call(Message::backend(TOPIC, json!({"path": "c:/shoot/a.cr3", "after": {"exposure": 0.2}, "step": false})), std::time::Duration::from_secs(10)).unwrap();
        let idle_ms = t.elapsed().as_millis();
        // busy lane: a slow row ahead, then the save, then the app quits
        let writer = hold_writer(&cat, 600);
        bus.request(Message::backend(TOPIC, json!({"path": "c:/shoot/a.cr3", "after": {"exposure": 0.7}, "step": false}))).unwrap();
        let t = std::time::Instant::now();
        assert_eq!(bus.wait_idle(std::time::Duration::from_secs(5)), 0, "the exit's wait ended with the save still queued");
        let busy_ms = t.elapsed().as_millis();
        writer.join().unwrap();
        assert!((exposure_stored(&cat) - 0.7).abs() < 1e-6, "the queued save was not written");
        eprintln!("#1048 save delay: idle lane {idle_ms} ms; behind a 600 ms slow row, written {busy_ms} ms after it was sent");
    }

    /// #1074: the page's debounced save and the agent's `develop_set` are ONE command. `develop.set` with `step: false` and the whole edit as `after` stores that edit
    /// and writes no history step (the gesture's own `develop.set` is the step).
    #[test]
    fn develop_set_without_a_step_stores_the_whole_edit_and_records_no_history() {
        let (bus, cat, _lanes) = both_lanes("nostep");
        cat.develop_set("c:/shoot/a.cr3", r#"{"exposure":0.0}"#).unwrap();
        bus.call(Message::backend(TOPIC, json!({"path": "c:/shoot/a.cr3", "after": {"exposure": 0.9}, "step": false})), std::time::Duration::from_secs(10)).unwrap();
        assert!((exposure_stored(&cat) - 0.9).abs() < 1e-6, "the whole edit was stored");
        // through the struct: a field it does not know is dropped
        bus.call(Message::backend(TOPIC, json!({"path": "c:/shoot/a.cr3", "after": {"exposure": 0.5, "nonsense": 1}, "step": false})), std::time::Duration::from_secs(10)).unwrap();
        let stored: Value = serde_json::from_str(&cat.develop_get("c:/shoot/a.cr3").unwrap().unwrap().0).unwrap();
        assert!(stored.get("nonsense").is_none(), "{stored}");
        cat.develop_set("c:/shoot/a.cr3", r#"{"exposure":0.9}"#).unwrap();
        assert!(cat.history_list("image:c:/shoot/a.cr3", 10).unwrap().is_empty(), "a save with step false is no history step");
        // the same message without `step: false` and without a `before` is a step, as it is for an agent
        bus.call(Message::backend(TOPIC, json!({"path": "c:/shoot/a.cr3", "after": {"exposure": 0.4}})), std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(cat.history_list("image:c:/shoot/a.cr3", 10).unwrap().len(), 1);
    }

    /// #1074 (Tech Lead 4498): `step: false` is the page's mid-drag save only; an agent is refused it (its edit is always a step), and nothing is stored.
    #[test]
    fn an_agent_is_refused_a_develop_set_without_a_step() {
        let (bus, cat, _lanes) = both_lanes("agentnostep");
        cat.develop_set("c:/shoot/a.cr3", r#"{"exposure":0.0}"#).unwrap();
        let r = bus.call(Message::backend(TOPIC, json!({"path": "c:/shoot/a.cr3", "after": {"exposure": 0.9}, "step": false, "actor": "assistant"})), std::time::Duration::from_secs(10));
        assert!(r.is_err(), "an agent saved without a history step");
        assert!((exposure_stored(&cat) - 0.0).abs() < 1e-6);
    }

    /// #1074 (Dev-2's skeptic read): a `step: false` save says it was saved on `develop.saved` with the photo and its trained_denoise (the deep-denoise worker and the render
    /// refresh hang on it), and a gesture's step (`develop.set`, step true) says nothing there: the page's save still comes after it.
    #[test]
    fn a_save_without_a_step_publishes_develop_saved_and_a_step_does_not() {
        let (bus, cat, _lanes) = both_lanes("saved");
        let path = "c:/shoot/saved1074.cr3";
        cat.photo_add(&[(path.into(), 1)]).unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let seen_in = seen.clone();
        let _watch = storylight_bus::bus().subscribe(storylight_bus::Filter::exact("develop.saved"), move |m| seen_in.lock().unwrap().push(m.payload.clone()));
        let mine = |seen: &std::sync::Mutex<Vec<Value>>| seen.lock().unwrap().iter().filter(|p| p["path"] == path).cloned().collect::<Vec<_>>();
        let wait = |want: usize| {
            for _ in 0..100 {
                if mine(&seen).len() >= want {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        bus.call(Message::backend(TOPIC, json!({"path": path, "before": {"exposure": 0.0}, "after": {"exposure": 0.2}})), std::time::Duration::from_secs(10)).unwrap();
        storylight_bus::bus().wait_idle(std::time::Duration::from_secs(5));
        assert!(mine(&seen).is_empty(), "a gesture's step publishes no develop.saved: {:?}", mine(&seen));
        bus.call(Message::backend(TOPIC, json!({"path": path, "after": {"exposure": 0.3, "trained_denoise": true}, "step": false})), std::time::Duration::from_secs(10)).unwrap();
        wait(1);
        let got = mine(&seen);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["trained_denoise"], json!(true), "the worker's flag rides along: {:?}", got[0]);
        bus.call(Message::backend(TOPIC, json!({"path": path, "after": {"exposure": 0.4}, "step": false})), std::time::Duration::from_secs(10)).unwrap();
        wait(2);
        assert_eq!(mine(&seen).last().unwrap()["trained_denoise"], json!(false), "and its being off");
    }

    /// #1074: the one command holds the page's save to the limits the agent is held to.
    #[test]
    fn a_save_with_too_many_masks_is_refused_like_any_develop_set() {
        let (bus, cat, _lanes) = both_lanes("masklimit");
        cat.develop_set("c:/shoot/a.cr3", r#"{"exposure":0.0}"#).unwrap();
        let masks: Vec<Value> = (0..=storylight_pipeline::masks::MAX_MASKS).map(|i| json!({"id": format!("m{i}"), "name": format!("M{i}"), "components": []})).collect();
        let r = bus.call(Message::backend(TOPIC, json!({"path": "c:/shoot/a.cr3", "after": {"exposure": 0.9, "masks": masks}, "step": false})), std::time::Duration::from_secs(10));
        assert!(r.is_err(), "a save with {} masks was accepted", storylight_pipeline::masks::MAX_MASKS + 1);
        assert!((exposure_stored(&cat) - 0.0).abs() < 1e-6, "nothing was stored");
    }

    /// #1050: a free-space read that hangs (a network drive that went away) holds up the Export screen's line, never JW's Develop saves: the room check is
    /// not a command-lane row, so a save sent while it hangs is stored at once.
    #[test]
    fn a_held_up_export_room_does_not_delay_a_develop_save() {
        let (bus, cat, _lanes) = both_lanes("room");
        cat.develop_set("c:/shoot/a.cr3", r#"{"exposure":0.0}"#).unwrap();
        let hung = std::thread::spawn(|| {
            crate::export_room::read_with_cap(std::path::Path::new("E:/gone"), |_| { std::thread::sleep(std::time::Duration::from_millis(1500)); None }, crate::export_room::READ_CAP)
        });
        std::thread::sleep(std::time::Duration::from_millis(100)); // the read is under way
        let t = std::time::Instant::now();
        bus.call(Message::backend(TOPIC, json!({"path": "c:/shoot/a.cr3", "after": {"exposure": 0.4}, "step": false})), std::time::Duration::from_secs(10)).unwrap();
        let ms = t.elapsed().as_millis();
        assert!(ms < 500, "the save took {ms} ms while a free-space read hung");
        assert!((exposure_stored(&cat) - 0.4).abs() < 1e-6, "the save was stored");
        assert!(hung.join().unwrap().is_none());
    }

    /// A stored row with grain_amount / grain_size keys (no setting has them)
    /// loads with its other settings: the grain keys are no edit, and
    /// `normalize` leaves them out of what is saved and recorded.
    #[test]
    fn an_old_row_with_grain_keys_loads_and_the_grain_is_no_edit() {
        let old = r#"{"exposure": 0.5, "grain_amount": 40, "grain_size": 60}"#;
        let grain_only = r#"{"grain_amount": 40, "grain_size": 60}"#;
        assert!(!is_edited(grain_only, false) && !is_edited(grain_only, true), "grain alone is no edit");
        assert!(is_edited(old, false), "the row loads: its exposure counts");
        let kept = normalize(&serde_json::from_str(old).unwrap());
        assert!(!kept.contains_key("grain_amount") && !kept.contains_key("grain_size"), "normalize keeps the grain keys: {kept:?}");
        assert_eq!(kept.get("exposure"), Some(&json!(0.5)));
    }
}

/// #79 slice 2: the colour mixer's 24 keys and colour grading's 14 are Develop settings like any other: known by name, in a group, ranged, shown with
/// their defaults, and an edit only when they change the picture. Names and ranges are Lightroom's own units.
#[cfg(test)]
mod rotate_tests {
    use super::*;
    use crate::commands::{execute, find};
    use storylight_bus::Message;

    fn shoot(tag: &str, names: &[&str]) -> (Catalog, Vec<String>) {
        let d = std::env::temp_dir().join(format!("sl-rotate-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let paths = names
            .iter()
            .map(|name| {
                std::fs::write(d.join(name), b"raw").unwrap();
                let p = d.join(name).to_string_lossy().replace('\\', "/");
                cat.transaction(|tx| tx.set_exif(&p, None, None, None, Some(6000), Some(4000))).unwrap();
                p
            })
            .collect();
        (cat, paths)
    }

    fn send(cat: &Catalog, id: &str, payload: Value) -> Result<Value, String> {
        execute(find(id).unwrap(), cat, storylight_bus::bus(), &Message::backend(id, payload))
    }

    fn turn(cat: &Catalog, paths: &[String], way: &str) -> Value {
        send(cat, ROTATE, json!({ "paths": paths, "direction": way })).unwrap()
    }

    fn set(cat: &Catalog, path: &str, settings: Value) {
        send(cat, TOPIC, json!({ "paths": [path], "settings": settings })).unwrap();
    }

    fn edit(cat: &Catalog, path: &str) -> Map<String, Value> {
        normalize(&cat.develop_get(path).unwrap().map_or(Value::Null, |(j, _)| serde_json::from_str(&j).unwrap()))
    }

    fn geometry(cat: &Catalog, path: &str) -> (i64, [f64; 4], bool, bool) {
        let e = edit(cat, path);
        let n = |k: &str| (e[k].as_f64().unwrap() * 1000.0).round() / 1000.0;
        (e["rotate_quarters"].as_i64().unwrap(), [n("crop_left"), n("crop_top"), n("crop_right"), n("crop_bottom")], e["flip_h"].as_bool().unwrap(), e["flip_v"].as_bool().unwrap())
    }

    /// #1164: each photo turns from its OWN edit, the whole selection is one step, and one undo puts every photo back as it was.
    #[test]
    fn a_selection_turns_each_from_its_own_edit_in_one_step_and_one_undo_takes_it_back() {
        let (cat, p) = shoot("mixed", &["plain.cr3", "turned.cr3", "flipped.cr3"]);
        set(&cat, &p[1], json!({ "rotate_quarters": 3, "exposure": 0.5 }));
        set(&cat, &p[2], json!({ "rotate_quarters": 1, "flip_h": true, "crop_left": 0.1, "crop_top": 0.2, "crop_right": 0.3, "straighten": 4.0 }));
        let before: Vec<_> = p.iter().map(|p| edit(&cat, p)).collect();
        let steps = || cat.history_list("library", 50).unwrap().len();
        let was = steps();

        assert_eq!(turn(&cat, &p, "right")["changed"], json!(3));
        assert_eq!(steps(), was + 1, "one step for the whole selection");
        assert_eq!(geometry(&cat, &p[0]).0, 1);
        assert_eq!(geometry(&cat, &p[1]).0, 0, "from its own three");
        assert_eq!(geometry(&cat, &p[2]), (2, [0.0, 0.1, 0.2, 0.3], false, true), "the crop turns with the picture and the flip changes axis");
        assert_eq!((edit(&cat, &p[1])["exposure"].clone(), edit(&cat, &p[2])["straighten"].clone()), (json!(0.5), json!(4.0)), "nothing else moves");

        super::history::step(&cat, history::LIBRARY, false, Actor::User).unwrap();
        for (p, before) in p.iter().zip(&before) {
            assert_eq!(&edit(&cat, p), before, "{p}");
        }
    }

    /// #1164: four turns give back the exact edit, and left then right is nothing changed; two quick turns make 180 degrees.
    #[test]
    fn four_turns_and_left_then_right_change_nothing() {
        let (cat, p) = shoot("four", &["a.cr3"]);
        set(&cat, &p[0], json!({ "flip_v": true, "crop_left": 0.13, "crop_bottom": 0.07, "rotate_quarters": 2 }));
        let before = edit(&cat, &p[0]);
        turn(&cat, &p, "left");
        turn(&cat, &p, "left");
        assert_eq!(geometry(&cat, &p[0]).0, 0, "180 degrees");
        turn(&cat, &p, "left");
        turn(&cat, &p, "left");
        assert_eq!(edit(&cat, &p[0]), before);
        turn(&cat, &p, "left");
        turn(&cat, &p, "right");
        assert_eq!(edit(&cat, &p[0]), before);
    }

    /// #1164: Develop's buttons ask for the turned geometry of the edit they hold; nothing is written. A wrong direction or an unknown photo is
    /// refused and changes nothing.
    #[test]
    fn an_edit_is_answered_turned_without_a_write_and_bad_requests_are_refused() {
        let (cat, p) = shoot("ask", &["a.cr3"]);
        let r = send(&cat, ROTATE, json!({ "edit": { "flip_h": true, "crop_left": 0.25, "rotate_quarters": 0 }, "direction": "left" })).unwrap();
        assert_eq!((r["rotate_quarters"].clone(), r["flip_h"].clone(), r["flip_v"].clone(), r["crop_bottom"].clone()), (json!(3), json!(false), json!(true), json!(0.25)));
        assert!(cat.develop_get(&p[0]).unwrap().is_none());
        assert!(send(&cat, ROTATE, json!({ "paths": p, "direction": "up" })).unwrap_err().contains("left"));
        assert!(send(&cat, ROTATE, json!({ "paths": [p[0], "Z:/nowhere/x.cr3"], "direction": "left" })).is_err());
        assert!(cat.develop_get(&p[0]).unwrap().is_none(), "all or nothing");
    }
}

#[cfg(test)]
mod colour_mixer_tests {
    use super::*;

    const BANDS: [&str; 8] = ["red", "orange", "yellow", "green", "aqua", "blue", "purple", "magenta"];

    fn hsl_keys() -> Vec<String> {
        ["hue", "sat", "lum"].iter().flat_map(|k| BANDS.iter().map(move |b| format!("hsl_{k}_{b}"))).collect()
    }

    fn grading_keys() -> Vec<String> {
        let mut v: Vec<String> = ["shadows", "midtones", "highlights", "global"].iter().flat_map(|r| ["hue", "sat", "lum"].iter().map(move |k| format!("grading_{r}_{k}"))).collect();
        v.extend(["grading_blending".to_string(), "grading_balance".to_string()]);
        v
    }

    #[test]
    fn the_thirty_eight_keys_are_develop_settings_with_lightroom_ranges() {
        let known = normalize(&Value::Null);
        let (hsl, grading) = (hsl_keys(), grading_keys());
        assert_eq!((hsl.len(), grading.len()), (24, 14));
        for k in hsl.iter().chain(&grading) {
            assert!(known.contains_key(k), "{k} is not a Develop setting");
            assert!(range_of(k).is_some(), "{k} has no range");
        }
        assert_eq!(range_of("hsl_hue_red"), Some((-100.0, 100.0)));
        assert_eq!(range_of("hsl_lum_magenta"), Some((-100.0, 100.0)));
        assert_eq!(range_of("grading_shadows_hue"), Some((0.0, 360.0)));
        assert_eq!(range_of("grading_global_sat"), Some((0.0, 100.0)));
        assert_eq!(range_of("grading_midtones_lum"), Some((-100.0, 100.0)));
        assert_eq!(range_of("grading_blending"), Some((0.0, 100.0)));
        assert_eq!(range_of("grading_balance"), Some((-100.0, 100.0)));
    }

    /// #933: Trained denoise is a setting of the photo that only a person sets: stored edits without it read as off, it round-trips, a
    /// paste with no groups named never carries it, the group of its own does, and a wrong type is refused.
    #[test]
    fn trained_denoise_is_off_by_default_never_pasted_unasked_and_checked_as_a_bool() {
        assert_eq!(normalize(&Value::Null).get("trained_denoise"), Some(&json!(false)), "an edit that has no key reads as off");
        let old: crate::DevelopEdit = serde_json::from_str(r#"{"exposure":0.5}"#).unwrap();
        assert!(!old.trained_denoise);
        let on: crate::DevelopEdit = serde_json::from_value(json!({ "trained_denoise": true })).unwrap();
        assert!(on.trained_denoise);
        assert_eq!(normalize(&json!({ "trained_denoise": true })).get("trained_denoise"), Some(&json!(true)), "it survives a store and a read");
        assert!(!group_keys(&[]).unwrap().contains(&"trained_denoise"), "a paste with no groups named never carries it");
        for g in ["light", "colour", "hsl", "grading", "detail", "effects", "geometry", "masks"] {
            assert!(!group_keys(&[g.to_string()]).unwrap().contains(&"trained_denoise"), "{g} does not carry it");
        }
        assert_eq!(group_keys(&["trained_denoise".to_string()]).unwrap(), vec!["trained_denoise", "trained_denoise_amount"], "Amount goes with the switch, and only with it");
        for g in ["light", "colour", "hsl", "grading", "detail", "effects", "geometry", "masks"] {
            assert!(!group_keys(&[g.to_string()]).unwrap().contains(&"trained_denoise_amount"), "{g} does not carry Amount either");
        }
        // Amount (#1067): 0 to 100, unset reads as 50, a number only, and it means nothing while the switch is off
        assert_eq!(range_of("trained_denoise_amount"), Some((0.0, 100.0)));
        assert_eq!(current_number(&json!({}), "trained_denoise_amount", true), 50.0);
        assert_eq!(current_number(&json!({ "trained_denoise_amount": 20 }), "trained_denoise_amount", true), 20.0);
        assert_eq!(as_shown("{}", true).0.get("trained_denoise_amount"), Some(&json!(50.0)));
        let mut amount = Map::new();
        amount.insert("trained_denoise_amount".into(), json!(30));
        assert!(check_settings(&amount).is_ok());
        amount.insert("trained_denoise_amount".into(), json!("lots"));
        assert!(check_settings(&amount).unwrap_err().contains("trained_denoise_amount"));
        assert!(!is_edited(r#"{"trained_denoise":false,"trained_denoise_amount":80}"#, true), "an Amount with the switch off changes no picture");
        assert!(!is_edited(r#"{"trained_denoise_amount":50}"#, true));
        assert!(is_edited(r#"{"trained_denoise":true,"trained_denoise_amount":80}"#, true));
        let mut ok = Map::new();
        ok.insert("trained_denoise".into(), json!(true));
        assert!(check_settings(&ok).is_ok());
        let mut bad = Map::new();
        bad.insert("trained_denoise".into(), json!(0.5));
        assert!(check_settings(&bad).unwrap_err().contains("trained_denoise"), "a number is not a switch");
        assert!(is_edited(r#"{"trained_denoise":true}"#, true), "turning it on is an edit");
        assert!(!is_edited(r#"{"trained_denoise":false}"#, true));
    }

    #[test]
    fn every_setting_is_in_exactly_one_group_and_the_new_groups_are_pasted_by_default() {
        let mut seen: std::collections::BTreeMap<&str, usize> = Default::default();
        for (_, _, keys) in GROUPS {
            for k in *keys {
                *seen.entry(k).or_default() += 1;
            }
        }
        for k in hsl_keys().iter().chain(&grading_keys()) {
            assert_eq!(seen.get(k.as_str()), Some(&1), "{k} must be in exactly one group");
        }
        let hsl = group_keys(&["hsl".to_string()]).unwrap();
        let grading = group_keys(&["grading".to_string()]).unwrap();
        assert_eq!((hsl.len(), grading.len()), (24, 14));
        let default = group_keys(&[]).unwrap();
        assert!(default.contains(&"hsl_sat_green") && default.contains(&"grading_balance"), "a paste with no group named carries them");
        assert!(!default.contains(&"crop_left"), "and still not the crop");
    }

    #[test]
    fn they_are_shown_with_their_defaults_and_blending_defaults_to_fifty() {
        let (shown, changed) = as_shown("{}", true);
        for k in hsl_keys() {
            assert_eq!(shown.get(&k), Some(&json!(0.0)), "{k}");
        }
        assert_eq!(shown.get("grading_blending"), Some(&json!(50.0)), "Lightroom's default");
        assert_eq!(shown.get("grading_balance"), Some(&json!(0.0)));
        assert!(changed.is_empty(), "an untouched photo changes nothing: {changed:?}");
        let (shown, changed) = as_shown(r#"{"hsl_sat_green": -29, "grading_shadows_hue": 200, "grading_shadows_sat": 15}"#, true);
        assert_eq!(shown.get("hsl_sat_green"), Some(&json!(-29.0)));
        assert!(changed.contains_key("hsl_sat_green") && changed.contains_key("grading_shadows_sat"), "{changed:?}");
    }

    #[test]
    fn a_wheel_that_tints_nothing_and_blending_with_no_wheel_are_not_edits() {
        let edited = |json: &str| is_edited(json, true);
        assert!(!edited(r#"{"hsl_hue_red": 0}"#));
        assert!(edited(r#"{"hsl_lum_blue": -35}"#));
        assert!(!edited(r#"{"grading_blending": 80, "grading_balance": 40}"#), "blending and balance shape nothing while no wheel is on");
        assert!(!edited(r#"{"grading_midtones_hue": 120}"#), "a hue with no saturation and no luminance tints nothing");
        assert!(edited(r#"{"grading_midtones_hue": 120, "grading_midtones_sat": 10}"#));
        assert!(edited(r#"{"grading_highlights_lum": 20}"#), "a luminance lift is an edit");
        assert!(edited(r#"{"grading_global_sat": 5, "grading_blending": 80}"#), "and then blending counts");
    }

    #[test]
    fn they_are_accepted_by_name_and_wrong_types_refused() {
        let ok: Map<String, Value> = serde_json::from_value(json!({"hsl_sat_orange": -18.0, "hsl_hue_red": 22, "grading_blending": 60, "grading_global_hue": 351})).unwrap();
        assert!(check_settings(&ok).is_ok());
        let bad: Map<String, Value> = serde_json::from_value(json!({"hsl_sat_orange": "a lot"})).unwrap();
        assert!(check_settings(&bad).unwrap_err().contains("hsl_sat_orange (wrong type"), "{:?}", check_settings(&bad));
        let unknown: Map<String, Value> = serde_json::from_value(json!({"hsl_sat_cyan": 1})).unwrap();
        assert!(check_settings(&unknown).unwrap_err().contains("hsl_sat_cyan (not a Develop setting)"));
        // the numbers a stored edit holds survive a round trip through the catalog form
        let stored = normalize(&json!({"hsl_sat_green": -29, "grading_shadows_sat": 15, "grading_blending": 70}));
        assert_eq!(stored.get("hsl_sat_green"), Some(&json!(-29.0)));
        assert_eq!(stored.get("grading_blending"), Some(&json!(70.0)));
    }

    #[test]
    fn an_old_edit_without_them_reads_as_the_defaults() {
        let old = normalize(&serde_json::from_str::<Value>(r#"{"exposure": 0.5, "saturation": 10}"#).unwrap());
        assert_eq!(old.get("hsl_hue_red"), Some(&json!(0.0)));
        assert_eq!(old.get("grading_shadows_sat"), Some(&json!(0.0)));
        assert_eq!(old.get("exposure"), Some(&json!(0.5)));
        assert_eq!(current_number(&json!({}), "grading_blending", true), 50.0);
        assert_eq!(current_number(&json!({"grading_blending": 20}), "grading_blending", true), 20.0);
    }
}
