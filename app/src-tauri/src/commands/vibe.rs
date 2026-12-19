//! Vibes (#649): a named set of Develop settings, saved by group (the same groups a copy and paste works by,
//! `develop::GROUPS`, #647), listed in Develop, and applied to photos as ONE change in the library history.
//!
//! A vibe is `{ name, groups, settings }`: the settings are the values of the saved groups, as Develop shows
//! them, when it was saved. They are kept in the catalog as one `meta` entry ([`META_KEY`]), a JSON list sorted by
//! name, so they survive a restart and need no schema of their own.
//!
//! Four commands (all in `commands::COMMANDS`):
//! - [`SET`] `{ name, groups?, from?: path | settings?: {..} }`: save under `name` (an existing name is replaced).
//!   The values come from the photo `from` (as its stored edit shows them) or, from the screen, `settings` (what
//!   the sliders show). Not a history step: a saved look is the user's, not a change of a photo.
//! - [`RUN`] `{ name, paths, actor? }`: put the vibe's values on every path, exactly as
//!   `develop.set { paths, settings }` does (develop::many): one entry in the library history, all or nothing.
//! - [`LIST`]: every vibe.
//! - [`REMOVE`] `{ name }`.
//!
//! A vibe that carries Light or Colour also stores the two **looks** of its source photo (#685, `look::measure` on
//! its neutral picture and on its developed one). Applying it decides per photo, from the target's own NEUTRAL render
//! only: when its cast is within `look::SAME_LIGHT_CAST_GAP` of the source's neutral cast it is in the source's light,
//! and its Light and Colour sliders are solved (`look::solve`) to the target's neutral look moved by what the source's
//! edit changed; in other light the saved values are copied. Strength scales either. The reply says which way each
//! photo went (`how`). The other groups copy their values. `docs/design/vibes-match-the-look.md`.
//!
//! Naming (naming.md): "vibe" is a stored look. The crop tool's aspect choices are not vibes.

use serde_json::{json, Map, Value};
use storylight_catalog::Catalog;

use storylight_pipeline::builtin_vibes::{self, Builtin};
use storylight_pipeline::look::{BandTarget, ColourTargets, GradingTargets, LightTargets, LookTargets, MixerTargets, Solved, ZoneTarget, MEASURE_VERSION};
use storylight_pipeline::CancelFlag;

use super::develop;
use crate::commands::{Ctx, Run};
use crate::export::Failure;

pub const SET: &str = "develop.vibe.set";
pub const RUN: &str = "develop.vibe.run";
pub const LIST: &str = "develop.vibe.list";
pub const REMOVE: &str = "develop.vibe.remove";
/// Published when the list changed (a save or a delete), for the screen to read it again.
pub const CHANGED: &str = "develop.vibes.changed";

/// The catalog `meta` key the vibes are kept under.
const META_KEY: &str = "develop_vibes";
/// The longest name; a longer one is refused rather than cut.
const NAME_MAX: usize = 60;

/// One saved look.
#[derive(Clone, Debug, PartialEq)]
pub struct Vibe {
    pub name: String,
    /// The group names saved (`light`, `colour`, ...), in `develop::GROUPS` order.
    pub groups: Vec<String>,
    pub settings: Map<String, Value>,
    /// The DEVELOPED look of the source photo, when the vibe carries Light or Colour and was saved from a photo.
    pub targets: Option<Value>,
    /// The NEUTRAL look of the same photo (its Light and Colour sliders at zero): what its developed look is measured against.
    pub neutral: Option<Value>,
    /// Set for a vibe that ships with Storylight (#828): not kept in the catalog, not deletable, applied always as a change of look.
    pub built_in: Option<&'static Builtin>,
}

/// The sliders a look is matched by, per group; a vibe that has `targets` does not copy these.
const MATCHED: &[(&str, &[&str])] = &[("light", &["exposure", "contrast", "highlights", "shadows", "whites", "blacks"]), ("colour", &["temp", "tint", "vibrance", "saturation"])];
/// A photo whose solve ends with a residual (mean dE76) above this "couldn't fully match".
pub(super) const MATCH_OK: f32 = 5.0;

fn targets_to_json(t: &LookTargets) -> Value {
    json!({
        "version": MEASURE_VERSION,
        "colour": { "cast_a": t.colour.cast_a, "cast_b": t.colour.cast_b, "chroma_mean": t.colour.chroma_mean, "chroma_p90": t.colour.chroma_p90 },
        "light": { "lstar_p": t.light.lstar_p, "clip_white": t.light.clip_white, "face_lstar": t.light.face_lstar },
        // the colour mixer's eight bands and the grading's three zones (#79): what the Hue/Saturation/Luminance sliders and the wheels did to the picture
        "mixer": t.mixer.bands.iter().map(|b| json!({ "weight": b.weight, "hue_shift": b.hue_shift, "chroma": b.chroma, "lightness": b.lightness })).collect::<Vec<_>>(),
        "grading": t.grading.zones.iter().map(|z| json!({ "weight": z.weight, "a": z.a, "b": z.b })).collect::<Vec<_>>(),
    })
}

/// The mixer and grading of a stored look: a look stored before they were measured (MEASURE_VERSION 1) has none, which is every band and zone empty.
fn hsl_from_json(v: &Value) -> (MixerTargets, GradingTargets) {
    let f = |o: &Value, k: &str| o.get(k).and_then(Value::as_f64).map(|x| x as f32);
    let mut mixer = MixerTargets::NONE;
    if let Some(arr) = v.get("mixer").and_then(Value::as_array).filter(|a| a.len() == 8) {
        for (slot, b) in mixer.bands.iter_mut().zip(arr) {
            if let (Some(weight), Some(hue_shift), Some(chroma), Some(lightness)) = (f(b, "weight"), f(b, "hue_shift"), f(b, "chroma"), f(b, "lightness")) {
                *slot = BandTarget { weight, hue_shift, chroma, lightness };
            }
        }
    }
    let mut grading = GradingTargets::NONE;
    if let Some(arr) = v.get("grading").and_then(Value::as_array).filter(|a| a.len() == 3) {
        for (slot, z) in grading.zones.iter_mut().zip(arr) {
            if let (Some(weight), Some(a), Some(b)) = (f(z, "weight"), f(z, "a"), f(z, "b")) {
                *slot = ZoneTarget { weight, a, b };
            }
        }
    }
    (mixer, grading)
}

fn targets_from_json(v: &Value) -> Option<LookTargets> {
    let f = |o: &Value, k: &str| o.get(k).and_then(Value::as_f64).map(|x| x as f32);
    let (c, l) = (v.get("colour")?, v.get("light")?);
    let mut lstar_p = [0.0f32; 9];
    let arr = l.get("lstar_p")?.as_array()?;
    if arr.len() != 9 {
        return None;
    }
    for (slot, x) in lstar_p.iter_mut().zip(arr) {
        *slot = x.as_f64()? as f32;
    }
    let (mixer, grading) = hsl_from_json(v);
    Some(LookTargets {
        mixer,
        grading,
        colour: ColourTargets { cast_a: f(c, "cast_a")?, cast_b: f(c, "cast_b")?, chroma_mean: f(c, "chroma_mean")?, chroma_p90: f(c, "chroma_p90")? },
        light: LightTargets { lstar_p, clip_white: f(l, "clip_white")?, face_lstar: f(l, "face_lstar") },
    })
}

impl Vibe {
    /// The (neutral, developed) looks of the source, when it has both and carries a group that is matched by them.
    pub(crate) fn looks(&self) -> Option<(LookTargets, LookTargets)> {
        let carries = MATCHED.iter().any(|(g, _)| self.groups.iter().any(|x| x == g));
        if !carries {
            return None;
        }
        Some((self.neutral.as_ref().and_then(targets_from_json)?, self.targets.as_ref().and_then(targets_from_json)?))
    }

    /// What the look browser shows for this vibe on a photo (#791): its look solved to the photo when it has one, else its saved values on the photo's own edit.
    pub fn tile_look(&self) -> crate::export::TileLook {
        match self.looks() {
            Some((neutral, developed)) => crate::export::TileLook::Solve(neutral, developed, colour_values(self)),
            None => crate::export::TileLook::Values(copied_settings(self, 100.0)),
        }
    }

    /// A built-in as a vibe: its authored numbers, and its change of look stored as the two looks a vibe holds.
    pub fn from_builtin(b: &'static Builtin) -> Vibe {
        let (neutral, developed) = b.looks();
        Vibe {
            name: b.name.to_string(),
            groups: {
                let mut g = vec!["light".to_string(), "colour".to_string()];
                if b.settings.iter().any(|(k, _)| k.starts_with("hsl_")) {
                    g.push("hsl".to_string());
                }
                if b.settings.iter().any(|(k, _)| k.starts_with("grading_")) {
                    g.push("grading".to_string());
                }
                g
            },
            settings: b.settings.iter().map(|(k, v)| (k.to_string(), json!((f64::from(*v) * 100.0).round() / 100.0))).collect(),
            targets: Some(targets_to_json(&developed)),
            neutral: Some(targets_to_json(&neutral)),
            built_in: Some(b),
        }
    }

    fn to_json(&self) -> Value {
        let mut v = json!({ "name": self.name, "groups": self.groups, "settings": self.settings });
        if let Some(b) = self.built_in {
            v["built_in"] = json!(true);
            v["group"] = json!(b.group);
            v["about"] = json!(b.about);
        }
        if self.built_in.is_some() {
            v["matches_look"] = json!(true); // (its looks are numbers of the build, not worth listing)
        } else if self.targets.is_some() || self.neutral.is_some() {
            v["looks"] = json!({ "neutral": self.neutral, "developed": self.targets });
            v["matches_look"] = json!(self.looks().is_some());
        }
        v
    }

    fn from_json(v: &Value) -> Option<Vibe> {
        // Trained denoise is a per-photo choice a vibe never carries (#933 S7b): a stored vibe that has it (written by hand or by an old build) loses it here
        let mut settings = v.get("settings")?.as_object()?.clone();
        settings.remove(TRAINED);
        settings.remove("trained_denoise_amount"); // #1067: the Amount that goes with it
        Some(Vibe {
            name: v.get("name")?.as_str()?.to_string(),
            groups: v.get("groups")?.as_array()?.iter().filter_map(|g| g.as_str().map(str::to_string)).filter(|g| !g.eq_ignore_ascii_case(TRAINED)).collect(),
            settings,
            targets: v.pointer("/looks/developed").filter(|t| t.is_object()).cloned(),
            neutral: v.pointer("/looks/neutral").filter(|t| t.is_object()).cloned(),
            built_in: None,
        })
    }
}

/// The built-in vibes (#828), in their own order: by group, as they are listed.
pub fn builtins() -> Vec<Vibe> {
    builtin_vibes::BUILTINS.iter().map(Vibe::from_builtin).collect()
}

/// Every vibe of the user, sorted by name (case-insensitively). Unreadable entries are skipped.
pub fn load(cat: &Catalog) -> Vec<Vibe> {
    let text = cat.meta_get(META_KEY).ok().flatten().unwrap_or_default();
    let mut all: Vec<Vibe> = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.as_array().map(|a| a.iter().filter_map(Vibe::from_json).collect()))
        .unwrap_or_default();
    all.sort_by_key(|p| p.name.to_lowercase());
    all
}

fn store(cat: &Catalog, all: &[Vibe]) -> Result<(), String> {
    let list: Vec<Value> = all.iter().map(Vibe::to_json).collect();
    cat.meta_set(META_KEY, &Value::Array(list).to_string()).map_err(|e| e.to_string())
}

/// The vibe called `name`, however it is cased: a built-in, else one the user saved.
pub fn find(cat: &Catalog, name: &str) -> Option<Vibe> {
    if let Some(b) = builtin_vibes::find(name) {
        return Some(Vibe::from_builtin(b));
    }
    load(cat).into_iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}

/// A name as it is kept: trimmed, not empty, not longer than [`NAME_MAX`].
fn clean_name(payload: &Value) -> Result<String, String> {
    let name = payload.get("name").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if name.is_empty() {
        return Err("name is required: what to call the vibe.".into());
    }
    if name.chars().count() > NAME_MAX {
        return Err(format!("A vibe's name is at most {NAME_MAX} characters."));
    }
    Ok(name.to_string())
}

/// The paste group and the setting of Trained denoise (#933): a vibe never saves or applies it.
const TRAINED: &str = "trained_denoise";

/// A save that names the Trained denoise group is refused: whether a photo is cleaned is that photo's own choice.
fn refuse_trained(groups: &[String]) -> Result<(), String> {
    if groups.iter().any(|g| g.eq_ignore_ascii_case(TRAINED)) {
        return Err("Not saved: Trained denoise is chosen photo by photo and is not part of a vibe.".into());
    }
    Ok(())
}

fn groups_of(payload: &Value) -> Vec<String> {
    payload.get("groups").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// The resolved group names (default groups when none are named), in `develop::GROUPS` order.
fn resolved_groups(groups: &[String]) -> Vec<String> {
    let chosen: Vec<&str> = if groups.is_empty() { develop::DEFAULT_GROUPS.to_vec() } else { groups.iter().map(String::as_str).collect() };
    develop::GROUPS.iter().filter(|(n, ..)| chosen.iter().any(|c| c.eq_ignore_ascii_case(n))).map(|(n, ..)| n.to_string()).collect()
}

/// Save the vibe: its values from `from` (a photo's stored edit, as Develop shows it) or from `settings` (the
/// screen's), limited to the keys of the groups.
pub fn save(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let name = clean_name(p)?;
    if builtin_vibes::find(&name).is_some() {
        return Err(format!("\"{name}\" is the name of a built-in vibe: choose another."));
    }
    let groups = groups_of(p);
    refuse_trained(&groups)?;
    let keys = develop::group_keys(&groups)?; // refuses an unknown group by name
    let given = p.get("settings").and_then(Value::as_object);
    let from = p.get("from").and_then(Value::as_str).filter(|s| !s.is_empty());
    let settings: Map<String, Value> = match (from, given) {
        (Some(_), Some(_)) => return Err("Pass from (a photo to save the look of) or settings (values), not both.".into()),
        (None, None) => return Err("Pass from (a photo to save the look of) or settings (the values).".into()),
        (Some(src), None) => {
            let (params, exists) = c
                .cat
                .transaction(|tx| match storylight_ingest::location::File::parse(src) {
                    Ok(file) => Ok((tx.develop_params(&file)?.unwrap_or_default(), tx.photo_exists(&file)?)),
                    Err(_) => Ok((String::new(), false)), // text that is no place is no photo row
                })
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
    let groups = resolved_groups(&groups);
    // The look of the photo the vibe is saved from (`from`, or `look_from` beside the screen's values): measured
    // on its developed 512 px picture, kept so an apply can match it.
    let look_src = from.or_else(|| p.get("look_from").and_then(Value::as_str).filter(|s| !s.is_empty()));
    // A look that cannot be measured (an unreadable file) does not stop the save: the vibe then copies its values,
    // and the reply says why.
    let mut look_error = None;
    let (targets, neutral) = match look_src.filter(|_| MATCHED.iter().any(|(g, _)| groups.iter().any(|x| x == g))) {
        Some(src) => {
            let cancel = CancelFlag::default();
            match (crate::export::measure_look(c.cat, src, &cancel, None), crate::export::measure_neutral_look(c.cat, src, &cancel)) {
                (Ok(developed), Ok(neutral)) => (Some(targets_to_json(&developed)), Some(targets_to_json(&neutral))),
                (Err(f), _) | (_, Err(f)) => {
                    look_error = Some(f.message());
                    (None, None)
                }
            }
        }
        None => (None, None),
    };
    let vibe = Vibe { name: name.clone(), groups, settings, targets, neutral, built_in: None };
    let mut all = load(c.cat);
    let replaced = all.iter().any(|x| x.name.eq_ignore_ascii_case(&name));
    all.retain(|x| !x.name.eq_ignore_ascii_case(&name));
    all.push(vibe.clone());
    store(c.cat, &all)?;
    crate::bus_bridge::publish(CHANGED, json!({}));
    Ok(Run::Done(json!({ "saved": name, "replaced": replaced, "groups": vibe.groups, "settings": vibe.settings.len(), "matches_look": vibe.looks().is_some(), "look_error": look_error })))
}

/// Apply the vibe to the paths: the same change `develop.set` makes for several photos, labelled with the
/// vibe's name.
pub fn apply(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let name = clean_name(p)?;
    let vibe = find(c.cat, &name).ok_or_else(|| {
        let known: Vec<String> = builtins().into_iter().chain(load(c.cat)).map(|x| x.name).collect();
        format!("Not applied: there is no vibe called \"{name}\". The vibes are: {}.", known.join(", "))
    })?;
    let paths = p.get("paths").cloned().ok_or("paths is required (a list of photo paths)")?;
    if let Some((neutral, developed)) = vibe.looks() {
        return apply_matching(c, &vibe, &Looks { neutral, developed }, &paths);
    }
    // a vibe with no look to match brings its saved values; Strength blends them in from each photo's own (#912)
    let strength = (p.get("strength").and_then(Value::as_f64).unwrap_or(100.0) / 100.0).clamp(0.0, 1.0) as f32;
    let absolute = vibe.settings.clone(); // no look to solve: every saved value is a value to put on
    let mut per_photo = Map::new();
    for path in paths.as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or_default() {
        let blend = blend_values(&absolute, &current_values(c.cat, path), strength);
        if !blend.is_empty() {
            per_photo.insert(path.to_string(), Value::Object(blend));
        }
    }
    if strength <= 0.0 {
        return Ok(Run::Done(json!({ "changed": 0, "strength": 0, "vibe": vibe.name, "line": "Strength 0 leaves the photos as they were" })));
    }
    let mut payload = json!({ "paths": paths, "settings": copied_absolute(&absolute, strength), "mode": "set", "vibe": vibe.name });
    if !per_photo.is_empty() {
        payload["per_photo"] = Value::Object(per_photo);
    }
    if let Some(actor) = p.get("actor") {
        payload["actor"] = actor.clone();
    }
    if let Some(seq) = p.get("seq") {
        payload["seq"] = seq.clone();
    }
    // off the lane (#1025): the row runs on its own thread and sends the lane the one apply step
    c.bus.call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(60)).map(Run::Done)
}

/// The slider values of a solve as Develop shows them (the sliders -100..100, Exposure in stops), each blended
/// from neutral by `strength` (0..1), for the groups the vibe carries.
pub(super) fn solved_settings(solved: &Solved, groups: &[String], strength: f32) -> Map<String, Value> {
    let p = &solved.params;
    let tenth = |x: f32| json!((f64::from(x) * 100.0 * f64::from(strength) * 10.0).round() / 10.0);
    let mut out = Map::new();
    if groups.iter().any(|g| g == "light") {
        out.insert("exposure".into(), json!((f64::from(p.exposure_ev) * f64::from(strength) * 100.0).round() / 100.0));
        out.insert("contrast".into(), tenth(p.contrast));
        out.insert("highlights".into(), tenth(p.highlights));
        out.insert("shadows".into(), tenth(p.shadows));
        out.insert("whites".into(), tenth(p.whites));
        out.insert("blacks".into(), tenth(p.blacks));
    }
    if groups.iter().any(|g| g == "colour") {
        out.insert("temp".into(), tenth(p.temp));
        out.insert("tint".into(), tenth(p.tint));
        out.insert("vibrance".into(), tenth(p.vibrance));
        out.insert("saturation".into(), tenth(p.saturation));
    }
    out
}

/// More photos than this and an apply of a matching vibe is a background task (Tasks panel, progress, Cancel):
/// each photo takes about 1.7 s (decode, upload, ~140 small renders), and a command holds every other command.
pub(super) const SYNC_MAX: usize = 3;

/// The two looks of a vibe's source.
#[derive(Clone, Copy)]
struct Looks {
    neutral: LookTargets,
    developed: LookTargets,
}

/// What a solve of many photos found.
struct Solves {
    /// `{ path: { setting: value } }`, the values to put on each photo.
    per: Map<String, Value>,
    /// Per photo: the values, how it was treated (`how`), the residual and whether it matched.
    results: Vec<Value>,
    /// How many photos were in the source's light and matched, and how many were copied (other light).
    matched: usize,
    copied: usize,
    /// The photos left unchanged because their result would be too far from the source's look (file names).
    skipped: Vec<String>,
    /// How many matched photos could not fully match.
    weak: usize,
}

/// The settings groups whose numbers a vibe BLENDS in (#912, Tech Lead): everything a vibe brings that is not solved, except what is not an amount (a crop, a
/// turn, a mask, a profile). The solved ones (Light and Colour sliders, `MATCHED`) are the look solve's when the vibe has a look; a vibe with none brings every
/// number as a value, and blends those too.
const BLENDED_GROUPS: &[&str] = &["light", "colour", "hsl", "grading", "detail", "effects"];

/// Is `key` one of the numbers a vibe blends from the photo's own value (see [`BLENDED_GROUPS`])?
fn blended(key: &str, v: &Value) -> bool {
    v.is_number() && develop::GROUPS.iter().any(|(g, _, keys)| BLENDED_GROUPS.contains(g) && keys.contains(&key))
}

/// The wheel hue key's saturation key (`grading_shadows_hue` -> `grading_shadows_sat`), when `key` is a wheel's hue.
fn wheel_sat_key(key: &str) -> Option<String> {
    key.strip_prefix("grading_").and_then(|r| r.strip_suffix("_hue")).map(|zone| format!("grading_{zone}_sat"))
}

/// A vibe's absolute values: what it brings that its look solve does not decide.
fn absolute_of(vibe: &Vibe) -> Map<String, Value> {
    let decided: Vec<&str> = MATCHED.iter().filter(|(g, _)| vibe.groups.iter().any(|x| x == g)).flat_map(|(_, k)| k.iter().copied()).collect();
    vibe.settings.iter().filter(|(k, _)| !decided.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// What Strength puts on a photo of the vibe's absolute values (#912): each blended number goes from the photo's OWN value toward the vibe's,
/// `new = current + strength * (vibe - current)`: Strength 0 leaves the photo exactly as it was and 100 is the vibe's value, and a photo that already has
/// grading or Clarity does not lose it at a low Strength (which "times Strength" would have done). A wheel's hue is a circle: it goes by the shorter arc
/// (350 to 10 passes through 0), and where the photo's wheel has no saturation its hue means nothing, so the vibe's hue is taken. At Strength 0 nothing is
/// written. `current` is the photo's values as Develop shows them.
pub(super) fn blend_values(absolute: &Map<String, Value>, current: &Map<String, Value>, strength: f32) -> Map<String, Value> {
    let mut out = Map::new();
    if strength <= 0.0 {
        return out;
    }
    let s = f64::from(strength.min(1.0));
    for (k, v) in absolute {
        let Some(target) = v.as_f64().filter(|_| blended(k, v)) else { continue };
        let cur = current.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let value = match wheel_sat_key(k) {
            Some(sat_key) if current.get(&sat_key).and_then(Value::as_f64).unwrap_or(0.0) <= 0.0 => target,
            Some(_) => {
                let arc = (target - cur + 540.0).rem_euclid(360.0) - 180.0;
                (cur + s * arc).rem_euclid(360.0)
            }
            None => cur + s * (target - cur),
        };
        out.insert(k.clone(), json!((value * 100.0).round() / 100.0));
    }
    out
}

/// The vibe's absolute values that are not blended (a crop, a turn, masks, a profile): copied as saved, and not at all at Strength 0.
fn copied_absolute(absolute: &Map<String, Value>, strength: f32) -> Map<String, Value> {
    if strength <= 0.0 {
        return Map::new();
    }
    absolute.iter().filter(|(k, v)| !blended(k, v)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// A photo's own values as Develop shows them; none (every number then reads as the default) when it has no stored edit or the catalog cannot say.
fn current_values(cat: &storylight_catalog::Catalog, path: &str) -> Map<String, Value> {
    let params = storylight_ingest::location::File::parse(path).ok().and_then(|f| cat.transaction(|tx| tx.develop_params(&f)).ok().flatten()).unwrap_or_default();
    develop::as_shown(&params, storylight_ingest::is_raw_path(std::path::Path::new(path))).0
}

/// The vibe's colour mixer and colour grading values as the vibe has them (a look-browser tile is the look at full Strength, which is the vibe's own values).
pub fn colour_values(vibe: &Vibe) -> Map<String, Value> {
    vibe.settings.iter().filter(|(k, _)| builtin_vibes::is_colour_group_key(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// The saved values of the sliders a look decides, scaled by `strength` from neutral: what a photo in other light gets.
fn copied_settings(vibe: &Vibe, strength: f32) -> Map<String, Value> {
    let decided: Vec<&str> = MATCHED.iter().filter(|(g, _)| vibe.groups.iter().any(|x| x == g)).flat_map(|(_, k)| k.iter().copied()).collect();
    vibe
        .settings
        .iter()
        .filter(|(k, _)| decided.contains(&k.as_str()))
        .filter_map(|(k, v)| v.as_f64().map(|x| (k.clone(), json!((x * f64::from(strength) * 100.0).round() / 100.0))))
        .collect()
}

/// The sentence that says how a batch went: "matched 18, copied the values on 6 (different light), left 2 unchanged
/// because the result would be flat, a good deal narrower in tone than the source (_T1A2899, _T1A2900); 2 couldn't fully match".
pub fn how_line(matched: usize, copied: usize, weak: usize, skipped: &[String]) -> String {
    let mut out = format!("matched {matched}");
    if copied > 0 {
        out.push_str(&format!(", copied the values on {copied} (different light)"));
    }
    if !skipped.is_empty() {
        let shown: Vec<&str> = skipped.iter().take(5).map(String::as_str).collect();
        let more = if skipped.len() > 5 { format!(" and {} more", skipped.len() - 5) } else { String::new() };
        out.push_str(&format!(", left {} unchanged because the result would be flat, a good deal narrower in tone than the source ({}{more})", skipped.len(), shown.join(", ")));
    }
    if weak > 0 {
        out.push_str(&format!("; {weak} couldn't fully match"));
    }
    out
}

/// A photo's file name without its folder or extension, for a result line.
fn short_name(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

/// The middle value of each setting over the photos' solved values: what a stack shares (a burst of near-identical
/// frames solves to near-identical values, and the median ignores a frame that went its own way).
fn median_settings(per: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(first) = per.values().next().and_then(Value::as_object) else {
        return out;
    };
    for key in first.keys() {
        let mut v: Vec<f64> = per.values().filter_map(|s| s.get(key).and_then(Value::as_f64)).collect();
        v.sort_by(f64::total_cmp);
        let mid = if v.len() % 2 == 1 { v[v.len() / 2] } else { (v[v.len() / 2 - 1] + v[v.len() / 2]) / 2.0 };
        out.insert(key.clone(), json!((mid * 100.0).round() / 100.0));
    }
    out
}

/// Treat every distinct path of `list` for the vibe, all or nothing: a photo in the source's light is solved to what the
/// source's edit changed, any other is given the vibe's saved values. `step` is told how many are done. With `pooled`
/// every photo gets the same values, the median of the individual results (each result keeps its own `how` and residual).
#[allow(clippy::too_many_arguments)]
fn solve_all(cat: &storylight_catalog::Catalog, vibe: &Vibe, looks: &Looks, list: &[String], strength: f32, pooled: bool, cancel: &CancelFlag, step: &mut dyn FnMut(usize)) -> Result<Solves, String> {
    let mut seen = std::collections::HashSet::new();
    #[cfg(test)]
    if list.first().is_some_and(|p| p.starts_with("c:/lane1025/")) {
        // a test's slow solve (#1025): two seconds, then a fixed value per photo; no decode
        std::thread::sleep(std::time::Duration::from_millis(2000));
        return Ok(Solves { per: list.iter().map(|p| (p.clone(), json!({ "exposure": 0.5 }))).collect(), results: list.iter().map(|p| json!({ "path": p })).collect(), matched: list.len(), copied: 0, skipped: Vec::new(), weak: 0 });
    }
    let mut out = Solves { per: Map::new(), results: Vec::new(), matched: 0, copied: 0, skipped: Vec::new(), weak: 0 };
    let saved = copied_settings(vibe, 1.0);
    for path in list {
        if !seen.insert(storylight_catalog::pathkey::canon(path)) {
            continue;
        }
        let t = crate::export::solve_for_vibe(cat, path, cancel, &looks.neutral, &looks.developed, &saved, vibe.built_in.is_some()).map_err(|f| match f {
            Failure::Cancelled => "cancelled".to_string(),
            Failure::Failed(e) => format!("Not applied: {path}: {e}"),
        })?;
        let gap = (f64::from(t.gap) * 10.0).round() / 10.0;
        let ratio = (f64::from(t.spread_ratio) * 100.0).round() / 100.0;
        if t.too_flat() && vibe.built_in.is_none() {
            // JW: a dull result is not a good fit; do nothing to that photo.
            out.skipped.push(short_name(path));
            out.results.push(json!({ "path": path, "how": "skipped", "cast_gap": gap, "tonal_range_vs_source": ratio, "settings": {}, "reason": format!("the result would be flat: its tonal range is {ratio} of the source's (under {}), so the photo is left unchanged", storylight_pipeline::look::FLATTER_THAN_SOURCE) }));
            step(out.results.len());
            continue;
        }
        match t.solved {
            Some(solved) => {
                let values = solved_settings(&solved, &vibe.groups, strength);
                let matched = solved.residual <= MATCH_OK;
                out.matched += 1;
                out.weak += usize::from(!matched);
                out.results.push(json!({ "path": path, "how": "matched", "cast_gap": gap, "tonal_range_vs_source": ratio, "settings": values, "residual": (solved.residual * 10.0).round() / 10.0, "matched": matched, "renders": solved.renders }));
                out.per.insert(path.clone(), Value::Object(values));
            }
            None => {
                let values = copied_settings(vibe, strength);
                out.copied += 1;
                out.results.push(json!({ "path": path, "how": "copied", "cast_gap": gap, "tonal_range_vs_source": ratio, "settings": values }));
                out.per.insert(path.clone(), Value::Object(values));
            }
        }
        step(out.results.len());
    }
    if pooled {
        let shared = median_settings(&out.per);
        for v in out.per.values_mut() {
            *v = Value::Object(shared.clone());
        }
        for r in &mut out.results {
            r["settings"] = Value::Object(shared.clone());
            r["pooled"] = json!(true);
        }
    }
    // the absolute values, blended from each photo's own (#912): after the pooling, for they depend on what each photo has now, not on the solve
    let absolute = absolute_of(vibe);
    if strength > 0.0 && absolute.iter().any(|(k, v)| blended(k, v)) {
        for (path, entry) in out.per.iter_mut() {
            let blend = blend_values(&absolute, &current_values(cat, path), strength);
            if let Value::Object(m) = entry {
                m.extend(blend);
            }
        }
        for r in &mut out.results {
            if let Some(entry) = r["path"].as_str().and_then(|p| out.per.get(p)) {
                r["settings"] = entry.clone();
            }
        }
    }
    Ok(out)
}

/// The change that puts the solved values on the photos: what is copied (the saved values less the sliders the
/// look decides) for all, the solved values per photo, as `develop::many` takes them.
fn apply_payload(vibe: &Vibe, list: &[String], per: Map<String, Value>, strength: f32, actor: Option<&Value>, seq: Option<&Value>) -> Value {
    // A photo with no entry in `per` was left out (too different from the source): it is not touched at all.
    let keep: std::collections::HashSet<String> = per.keys().map(|k| storylight_catalog::pathkey::canon(k)).collect();
    let list: Vec<String> = list.iter().filter(|p| keep.contains(&storylight_catalog::pathkey::canon(p))).cloned().collect();
    let list = &list[..];
    // the tone and colour were solved per photo (their values are in `per`, with each photo's blended absolute values, #912); what is left is copied as
    // saved (a crop, masks), in the same change as the solve (one undo step)
    let absolute = copied_absolute(&absolute_of(vibe), strength);
    let mut payload = json!({ "paths": list, "settings": absolute, "per_photo": per, "mode": "set", "vibe": vibe.name });
    for (key, v) in [("actor", actor), ("seq", seq)] {
        if let Some(v) = v {
            payload[key] = v.clone();
        }
    }
    payload
}

/// Apply a vibe that matches a look (#685): each photo's Light and Colour sliders are solved to reach the
/// vibe's look, the other saved settings are copied, and all of it is ONE change in the library history.
/// `strength` (0..100, default 100) blends each solved slider from neutral; `pooled` gives every photo the same
/// values, the median of the individual solves (a stack or a burst that must not flicker); `dry_run` answers with what would be
/// put on each photo and writes nothing (at most [`SYNC_MAX`] photos). The reply lists, per photo, the values,
/// the residual (mean dE76 from the look; how far it still is) and whether it matched. Over [`SYNC_MAX`] photos
/// the solving is a task: the reply is `{ task }`, and the task's end carries "Applied ...; N couldn't fully match".
fn apply_matching(c: &Ctx, vibe: &Vibe, looks: &Looks, paths: &Value) -> Result<Run, String> {
    let p = &c.msg.payload;
    let strength = (p.get("strength").and_then(Value::as_f64).unwrap_or(100.0) / 100.0).clamp(0.0, 1.0) as f32;
    let dry = p.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let pooled = p.get("pooled").and_then(Value::as_bool).unwrap_or(false);
    let list: Vec<String> = paths.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if list.is_empty() {
        return Err("paths is required (a list of photo paths)".into());
    }
    let distinct = list.iter().map(|x| storylight_catalog::pathkey::canon(x)).collect::<std::collections::HashSet<_>>().len();
    if distinct > SYNC_MAX {
        if dry {
            return Err(format!("A dry run covers at most {SYNC_MAX} photos (each takes a couple of seconds to solve); run it on fewer, or apply for real, which runs as a task."));
        }
        for path in &list {
            if !crate::commands::photo_known(c.cat, path).map_err(|e| e.to_string())? {
                return Err(format!("Not applied: {path} is not in the catalog."));
            }
        }
        let (actor, seq) = (p.get("actor").cloned(), p.get("seq").cloned());
        let (vibe, looks) = (vibe.clone(), *looks);
        let spec = crate::tasks::Spec {
            kind: "vibe",
            label: format!("Vibe {} on {} photos", vibe.name, distinct),
            resource: crate::tasks::Resource::GpuDecode,
            class: crate::tasks::Class::Action,
            total: distinct,
            writes_disk: false,
        };
        let task = crate::tasks::spawn_job_task(spec, move |task| {
            let cat = crate::CATALOG.get().ok_or_else(|| anyhow::anyhow!("the catalog is not ready"))?;
            let cancel = CancelFlag::default();
            crate::tasks::register_cancel(task, cancel.clone());
            crate::tasks::progress(task, 0);
            let snapshot = develop::snapshot_of(cat, &list); // what the photos hold now: a photo the user changes meanwhile is left alone (#977)
            let solves = solve_all(cat, &vibe, &looks, &list, strength, pooled, &cancel, &mut |n| crate::tasks::progress(task, n)).map_err(|e| {
                if e == "cancelled" { anyhow::Error::new(storylight_pipeline::Cancelled) } else { anyhow::anyhow!(e) }
            })?;
            let n = solves.results.len();
            let line = how_line(solves.matched, solves.copied, solves.weak, &solves.skipped);
            if solves.per.is_empty() {
                return Ok(format!("Nothing applied: {} left all {n} photos unchanged ({line})", vibe.name));
            }
            let mut payload = apply_payload(&vibe, &list, solves.per, strength, actor.as_ref(), seq.as_ref());
            payload["read"] = snapshot;
            let reply = storylight_bus::bus().call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(60)).map_err(anyhow::Error::msg)?;
            let skipped = develop::skipped_of(&reply);
            for path in &skipped {
                crate::applog::warn("vibe-977", &format!("{path}: changed while the vibe was applied, left as it is"));
            }
            let said = format!("Applied {} to {} photos: {line}", vibe.name, n.saturating_sub(skipped.len()));
            Ok(if skipped.is_empty() { said } else { format!("{said}.{}", develop::left_alone(skipped.len())) })
        });
        return Ok(Run::Done(json!({ "task": task, "photos": distinct, "matched_look": true, "strength": strength * 100.0 })));
    }
    // Up to SYNC_MAX photos (#1025): the solve (a decode and ~140 small renders each) runs on the row's own thread, off the lane; the lane gets ONE apply step with
    // the snapshot of what the photos held before it solved (#977), so a photo the user changed meanwhile is left as it is.
    let snapshot = develop::snapshot_of(c.cat, &list);
    let solves = solve_all(c.cat, vibe, looks, &list, strength, pooled, &CancelFlag::default(), &mut |_| {})?;
    let (n, weak, matched, copied) = (solves.results.len(), solves.weak, solves.matched, solves.copied);
    let (skipped, line) = (solves.skipped.len(), how_line(matched, copied, weak, &solves.skipped));
    if dry {
        return Ok(Run::Done(json!({ "dry_run": true, "photos": n, "matched_count": matched, "copied_count": copied, "skipped_count": skipped, "couldnt_match": weak, "line": line, "strength": strength * 100.0, "results": solves.results })));
    }
    if solves.per.is_empty() {
        // Every photo would look too different from the source: nothing is written.
        return Ok(Run::Done(json!({ "changed": 0, "photos": n, "matched_count": matched, "copied_count": copied, "skipped_count": skipped, "couldnt_match": weak, "line": line, "strength": strength * 100.0, "results": solves.results, "matched_look": true })));
    }
    let mut payload = apply_payload(vibe, &list, solves.per, strength, p.get("actor"), p.get("seq"));
    payload["read"] = snapshot;
    let results = solves.results;
    let mut reply = c.bus.call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(60))?;
    reply["matched_look"] = json!(true);
    reply["matched_count"] = json!(matched);
    reply["copied_count"] = json!(copied);
    reply["skipped_count"] = json!(skipped);
    reply["line"] = json!(line);
    reply["couldnt_match"] = json!(weak);
    reply["strength"] = json!(strength * 100.0);
    reply["results"] = Value::Array(results);
    Ok(Run::Done(reply))
}

pub fn list(c: &Ctx) -> Result<Run, String> {
    // the built-ins first, by group, then the user's own, by name
    let vibes: Vec<Value> = builtins().iter().chain(load(c.cat).iter()).map(Vibe::to_json).collect();
    Ok(Run::Done(json!({ "vibes": vibes })))
}

pub fn delete(c: &Ctx) -> Result<Run, String> {
    let name = clean_name(&c.msg.payload)?;
    if builtin_vibes::find(&name).is_some() {
        return Err(format!("\"{name}\" is a built-in vibe: it cannot be deleted."));
    }
    let mut all = load(c.cat);
    let before = all.len();
    all.retain(|x| !x.name.eq_ignore_ascii_case(&name));
    if all.len() == before {
        return Err(format!("There is no vibe called \"{name}\"."));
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
        assert_eq!(resolved_groups(&[]), ["light", "colour", "hsl", "grading", "detail", "effects"]);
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

    /// A vibe survives a restart: it is in the catalog file, not in memory.
    #[test]
    fn vibes_are_in_the_catalog_and_survive_a_restart() {
        let root = std::env::temp_dir().join(format!("sl-vibes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("t.slcat");
        let moody = Vibe { name: "Moody".into(), groups: vec!["light".into()], settings: json!({ "exposure": -0.3, "contrast": 20 }).as_object().unwrap().clone(), targets: None, neutral: None, built_in: None };
        let airy = Vibe { name: "airy".into(), groups: vec!["light".into(), "colour".into()], settings: json!({ "exposure": 0.5 }).as_object().unwrap().clone(), targets: None, neutral: None, built_in: None };
        {
            let cat = Catalog::open_at(&file, None).unwrap().0;
            assert!(load(&cat).is_empty());
            store(&cat, &[moody.clone(), airy.clone()]).unwrap();
        }
        let cat = Catalog::open_at(&file, None).unwrap().0;
        let all = load(&cat);
        assert_eq!(all, vec![airy.clone(), moody.clone()], "both are back, sorted by name whatever the case");
        assert_eq!(find(&cat, " MOODY "), Some(moody), "found by name, trimmed and case-blind");
        assert_eq!(find(&cat, "nope"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_vibe_round_trips_through_json() {
        let p = Vibe { name: "Moody".into(), groups: vec!["light".into()], settings: json!({ "exposure": -0.3 }).as_object().unwrap().clone(), targets: None, neutral: None, built_in: None };
        assert_eq!(Vibe::from_json(&p.to_json()), Some(p));
        assert_eq!(Vibe::from_json(&json!({ "name": "x" })), None, "an entry that does not read is skipped");
    }

    fn sample_look() -> LookTargets {
        let mut mixer = MixerTargets::NONE;
        mixer.bands[0] = BandTarget { weight: 0.12, hue_shift: -6.5, chroma: 0.14, lightness: 0.61 };
        mixer.bands[5] = BandTarget { weight: 0.3, hue_shift: 3.25, chroma: 0.09, lightness: 0.44 };
        let mut grading = GradingTargets::NONE;
        grading.zones = [ZoneTarget { weight: 0.3, a: -0.01, b: -0.02 }, ZoneTarget { weight: 0.5, a: 0.005, b: 0.02 }, ZoneTarget { weight: 0.2, a: 0.01, b: 0.03 }];
        LookTargets {
            mixer,
            grading,
            colour: ColourTargets { cast_a: 1.5, cast_b: 6.0, chroma_mean: 22.0, chroma_p90: 48.0 },
            light: LightTargets { lstar_p: [4.0, 10.0, 16.0, 30.0, 52.0, 70.0, 84.0, 90.0, 96.0], clip_white: 0.01, face_lstar: Some(61.0) },
        }
    }

    #[test]
    fn a_look_survives_the_vibe_json_and_a_bad_one_is_dropped() {
        let t = sample_look();
        assert_eq!(targets_from_json(&targets_to_json(&t)), Some(t));
        let mut broken = targets_to_json(&t);
        broken["light"]["lstar_p"] = json!([1.0, 2.0]);
        assert_eq!(targets_from_json(&broken), None, "nine percentiles or nothing");
        let mut faceless = targets_to_json(&t);
        faceless["light"]["face_lstar"] = Value::Null;
        assert_eq!(targets_from_json(&faceless).unwrap().light.face_lstar, None);
        // a look stored before the mixer and the grading were measured (version 1) reads with every band and zone empty
        let mut old = targets_to_json(&t);
        old.as_object_mut().unwrap().remove("mixer");
        old.as_object_mut().unwrap().remove("grading");
        let read = targets_from_json(&old).unwrap();
        assert_eq!((read.mixer, read.grading), (MixerTargets::NONE, GradingTargets::NONE));
        assert_eq!(read.colour, t.colour);
    }

    /// A vibe matches its look only when it carries Light or Colour; Detail alone copies.
    #[test]
    fn a_vibe_matches_a_look_only_for_light_and_colour() {
        let mk = |groups: &[&str], targets: Option<Value>| Vibe { name: "p".into(), groups: groups.iter().map(|g| g.to_string()).collect(), settings: Map::new(), neutral: targets.clone(), targets, built_in: None };
        let t = Some(targets_to_json(&sample_look()));
        assert!(mk(&["light"], t.clone()).looks().is_some() && mk(&["colour", "detail"], t.clone()).looks().is_some());
        assert!(mk(&["detail", "effects"], t.clone()).looks().is_none(), "nothing to match: it copies");
        assert!(mk(&["light"], None).looks().is_none(), "no stored look: the old copy");
        let json = mk(&["light"], t).to_json();
        assert_eq!(json["matches_look"], json!(true));
        assert_eq!(Vibe::from_json(&json).unwrap().targets, Some(targets_to_json(&sample_look())), "the developed look is read back");
        assert_eq!(Vibe::from_json(&json).unwrap().neutral, Some(targets_to_json(&sample_look())), "and the neutral one");
    }

    /// The solve's values are put on the photo in Develop's units, blended from neutral by the strength, for the
    /// groups the vibe carries only.
    #[test]
    fn solved_values_are_shown_in_develop_units_and_scaled_by_strength() {
        let mut params = storylight_pipeline::PipelineParams::default();
        params.exposure_ev = 0.8;
        params.contrast = 0.25;
        params.temp = -0.4;
        params.vibrance = 0.123;
        let solved = Solved { params, residual: 1.0, renders: 10 };
        let all = ["light".to_string(), "colour".to_string()];
        let full = solved_settings(&solved, &all, 1.0);
        assert_eq!((full["exposure"].as_f64(), full["contrast"].as_f64(), full["temp"].as_f64(), full["vibrance"].as_f64()), (Some(0.8), Some(25.0), Some(-40.0), Some(12.3)));
        let half = solved_settings(&solved, &all, 0.5);
        assert_eq!((half["exposure"].as_f64(), half["contrast"].as_f64(), half["temp"].as_f64()), (Some(0.4), Some(12.5), Some(-20.0)));
        let light_only = solved_settings(&solved, &["light".to_string()], 1.0);
        assert!(light_only.contains_key("whites") && !light_only.contains_key("temp"), "colour is not carried, so not set");
        assert!(solved_settings(&solved, &all, 0.0).values().all(|v| v.as_f64() == Some(0.0)), "strength 0 is neutral");
    }

    /// #828 1a: a built-in is a change of look: every photo is solved to it, in any light (no "copied", no "left unchanged because flat"), the sliders
    /// move the way the words say, it is listed as built in, and it cannot be saved over or deleted.
    #[test]
    fn a_built_in_is_solved_on_every_photo_whatever_its_light() {
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609, #888)
        let bright = Vibe::from_builtin(builtin_vibes::find("Bright and open").unwrap());
        assert!(bright.built_in.is_some() && bright.looks().is_some() && bright.groups == ["light", "colour"]);
        let json = bright.to_json();
        assert_eq!((json["built_in"].clone(), json["group"].clone()), (json!(true), json!("Clean")));
        assert!(json.get("looks").is_none(), "the listing does not carry the looks");
        assert_eq!(builtins().len(), builtin_vibes::COUNT);
        assert!(builtin_vibes::find("matte").is_some());
        if !crate::export::gpu_or_skip("the built-in vibes") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-builtin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut warm = image::RgbImage::new(160, 120);
        for (x, _, px) in warm.enumerate_pixels_mut() {
            let g = 20.0 + 150.0 * x as f32 / 159.0;
            *px = image::Rgb([g as u8, (g * 0.75) as u8, (g * 0.55) as u8]);
        }
        // a dark photo with a strong blue cast: in the old gate "other light", and flat: it would have been left alone
        let mut blue = image::RgbImage::new(160, 120);
        for (x, _, px) in blue.enumerate_pixels_mut() {
            let g = 3.0 + 22.0 * x as f32 / 159.0;
            *px = image::Rgb([(g * 0.45) as u8, (g * 0.7) as u8, g as u8]);
        }
        let (a, b) = (root.join("a.jpg"), root.join("b.jpg"));
        warm.save(&a).unwrap();
        blue.save(&b).unwrap();
        let (pa, pb) = (a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned());
        let cat = Catalog::open_at(&root.join("t.slcat"), None).unwrap().0;
        let (neutral, developed) = bright.looks().unwrap();
        let solves = solve_all(&cat, &bright, &Looks { neutral, developed }, &[pa.clone(), pb.clone()], 1.0, false, &CancelFlag::default(), &mut |_| {}).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((solves.matched, solves.copied, solves.skipped.len()), (2, 0, 0), "both photos are solved, in whatever light: {:?}", solves.results);
        assert!(solves.results.iter().all(|r| r["how"] == json!("matched")));
        for p in [&pa, &pb] {
            let s = solves.per[p].as_object().unwrap();
            assert!(s["exposure"].as_f64().unwrap() + s["shadows"].as_f64().unwrap() / 100.0 > 0.05, "{p}: a lighter look is a lift: {s:?}");
            develop::check_settings(s).expect("the solved values are valid settings");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The whole matching path on a real picture (needs a GPU): a look made by +0.5 EV is measured from the photo,
    /// solved back on the same photo from its plain edit, and the values it puts on the photo are in range, in
    /// Develop's units, and accepted by the change that writes them.
    #[test]
    fn a_look_measured_from_a_photo_is_solved_on_a_photo_and_written_as_settings() {
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609, #888)
        if !crate::export::gpu_or_skip("the matching vibe") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-match-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut img = image::RgbImage::new(160, 120);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let g = 30.0 + 190.0 * x as f32 / 159.0;
            *px = image::Rgb(if y < 60 { [g as u8; 3] } else { [(g * 0.9) as u8, (g * 0.7) as u8, (g * 0.5) as u8] });
        }
        let file = root.join("a.jpg");
        img.save(&file).unwrap();
        let path = file.to_string_lossy().into_owned();
        let cat = Catalog::open_at(&root.join("t.slcat"), None).unwrap().0;
        let bright: crate::DevelopEdit = serde_json::from_value(json!({ "exposure": 0.5 })).unwrap();
        let cancel = CancelFlag::default();
        let look = crate::export::measure_look(&cat, &path, &cancel, Some(bright)).unwrap_or_else(|f| panic!("{}", f.message()));
        let neutral = crate::export::measure_neutral_look(&cat, &path, &cancel).unwrap_or_else(|f| panic!("{}", f.message()));
        let vibe = Vibe { name: "Bright".into(), groups: vec!["light".into(), "colour".into(), "detail".into()], settings: json!({ "exposure": 0.5, "sharpen_amount": 30 }).as_object().unwrap().clone(), targets: Some(targets_to_json(&look)), neutral: Some(targets_to_json(&neutral)), built_in: None };
        let looks = Looks { neutral, developed: look };
        let list = vec![path.clone(), path.clone()];
        let mut steps = Vec::new();
        let solves = solve_all(&cat, &vibe, &looks, &list, 1.0, false, &cancel, &mut |n| steps.push(n)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(steps, [1], "a path listed twice is solved once");
        assert_eq!((solves.results.len(), solves.matched, solves.copied, solves.weak), (1, 1, 0, 0), "the photo is in its own light: matched. {:?}", solves.results);
        assert_eq!(solves.results[0]["how"], json!("matched"));
        let ev = solves.per[&path]["exposure"].as_f64().unwrap();
        assert!((ev - 0.5).abs() < 0.25, "the +0.5 EV look comes back as about +0.5: {ev}");
        let payload = apply_payload(&vibe, &list, solves.per, 1.0, None, None);
        assert_eq!(payload["settings"], json!({}), "the sliders the look decides are not copied, and detail is blended per photo, not common (#912)");
        assert_eq!(payload["per_photo"][&path]["sharpen_amount"].as_f64(), Some(30.0), "a photo with no sharpening of its own is given the vibe's at Strength 100");
        develop::check_settings(payload["per_photo"][&path].as_object().unwrap()).expect("the solved values are valid settings");

        // A photo in other light (a strong blue cast against the source's neutral one) is not solved: it would be given the
        // saved values, but a very dark one comes out much flatter than the source, so the photo is left unchanged and named.
        let mut blue = image::RgbImage::new(160, 120);
        for (x, _, px) in blue.enumerate_pixels_mut() {
            let g = 3.0 + 22.0 * x as f32 / 159.0;
            *px = image::Rgb([(g * 0.45) as u8, (g * 0.7) as u8, g as u8]);
        }
        let other = root.join("b.jpg");
        blue.save(&other).unwrap();
        let other_path = other.to_string_lossy().into_owned();
        let copies = solve_all(&cat, &vibe, &looks, &[other_path.clone()], 0.5, false, &cancel, &mut |_| {}).unwrap_or_else(|e| panic!("{e}"));
        let ratio = copies.results[0]["tonal_range_vs_source"].as_f64().expect("the result's tonal range is always reported");
        if ratio < f64::from(storylight_pipeline::look::FLATTER_THAN_SOURCE) {
            assert_eq!((copies.matched, copies.copied, copies.skipped.len()), (0, 0, 1), "{:?}", copies.results);
            assert_eq!(copies.results[0]["how"], json!("skipped"));
            assert!(copies.per.is_empty(), "nothing is put on a skipped photo");
            assert_eq!(copies.skipped, ["b"]);
        } else {
            assert_eq!((copies.matched, copies.copied, copies.skipped.len()), (0, 1, 0), "{:?}", copies.results);
            assert_eq!(copies.results[0]["how"], json!("copied"));
            assert_eq!(copies.per[&other_path]["exposure"].as_f64(), Some(0.25), "the saved +0.5 EV at half strength");
        }
        // A photo left out has no entry in `per` and is not even in the change's paths.
        let untouched = apply_payload(&vibe, &[other_path.clone(), path.clone()], solves_per_for(&path), 1.0, None, None);
        assert_eq!(untouched["paths"], json!([path]));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn solves_per_for(path: &str) -> Map<String, Value> {
        let mut per = Map::new();
        per.insert(path.to_string(), json!({ "exposure": 0.5 }));
        per
    }

    /// The values copied to a photo in other light are the saved ones for the sliders a look decides, scaled by the
    /// strength; the line says how the batch went.
    #[test]
    fn copied_values_are_the_saved_ones_scaled_and_the_line_says_how_it_went() {
        let p = Vibe { name: "p".into(), groups: vec!["light".into(), "colour".into(), "detail".into()], settings: json!({ "exposure": 0.8, "temp": 10, "contrast": -20, "sharpen_amount": 30 }).as_object().unwrap().clone(), targets: None, neutral: None, built_in: None };
        let all = copied_settings(&p, 1.0);
        assert_eq!((all["exposure"].as_f64(), all["temp"].as_f64(), all["contrast"].as_f64()), (Some(0.8), Some(10.0), Some(-20.0)));
        assert!(!all.contains_key("sharpen_amount"), "detail is not decided by the look");
        assert_eq!(copied_settings(&p, 0.5)["contrast"].as_f64(), Some(-10.0));
        assert!(copied_settings(&p, 0.0).values().all(|v| v.as_f64() == Some(0.0)));
        let colour_only = Vibe { groups: vec!["colour".into()], ..p.clone() };
        assert!(copied_settings(&colour_only, 1.0).contains_key("temp") && !copied_settings(&colour_only, 1.0).contains_key("exposure"));
        assert_eq!(how_line(18, 0, 0, &[]), "matched 18");
        assert_eq!(how_line(18, 6, 2, &[]), "matched 18, copied the values on 6 (different light); 2 couldn't fully match");
        let two = ["_T1A2899".to_string(), "_T1A2900".to_string()];
        assert_eq!(how_line(1, 0, 0, &two), "matched 1, left 2 unchanged because the result would be flat, a good deal narrower in tone than the source (_T1A2899, _T1A2900)");
        let many: Vec<String> = (1..=7).map(|i| format!("p{i}")).collect();
        assert!(how_line(0, 0, 0, &many).contains("(p1, p2, p3, p4, p5 and 2 more)"));
        assert_eq!(short_name("E:/shoot/_T1A2899.CR3"), "_T1A2899");
    }

    /// A stack shares the middle value of each setting: one frame that went its own way does not move it.
    #[test]
    fn a_stack_shares_the_median_of_its_solved_values() {
        let per = json!({ "a": { "exposure": 0.3, "contrast": 10.0 }, "b": { "exposure": 0.5, "contrast": 12.0 }, "c": { "exposure": 2.0, "contrast": 11.0 } });
        let m = median_settings(per.as_object().unwrap());
        assert_eq!((m["exposure"].as_f64(), m["contrast"].as_f64()), (Some(0.5), Some(11.0)));
        let two = median_settings(json!({ "a": { "exposure": 0.2 }, "b": { "exposure": 0.4 } }).as_object().unwrap());
        assert_eq!(two["exposure"].as_f64(), Some(0.3), "the middle of two is their mean");
        assert!(median_settings(&Map::new()).is_empty());
    }

    // ---- #828 slice 2: the colour mixer and grading are blended in from the photo own by Strength (#912), on top of the tone solve ----------------------------

    fn teal() -> Vibe {
        Vibe::from_builtin(builtin_vibes::find("Teal and orange").unwrap())
    }

    /// A built-in that carries mixer or grading numbers carries those groups; one that does not, does not. The eight new ones are in their groups.
    #[test]
    fn the_colour_built_ins_carry_the_mixer_and_grading_groups() {
        let t = teal();
        assert_eq!(t.groups, ["light", "colour", "hsl", "grading"]);
        assert!(t.settings.contains_key("hsl_sat_orange") && t.settings.contains_key("grading_shadows_hue") && t.settings.contains_key("contrast"));
        let winter = Vibe::from_builtin(builtin_vibes::find("Winter").unwrap());
        assert!(winter.groups.contains(&"hsl".to_string()) && winter.groups.contains(&"grading".to_string()));
        let amber = Vibe::from_builtin(builtin_vibes::find("Amber and steel").unwrap());
        assert!(amber.groups.contains(&"grading".to_string()) && !amber.groups.contains(&"hsl".to_string()), "only grading numbers: no mixer group");
        let skin = Vibe::from_builtin(builtin_vibes::find("Warm skin").unwrap());
        assert!(skin.groups.contains(&"hsl".to_string()) && !skin.groups.contains(&"grading".to_string()));
        for name in ["Amber and steel", "Deep blue and ice", "Teal and orange", "Autumn", "Winter", "Summer haze", "Warm skin", "Muted greens"] {
            let b = builtin_vibes::find(name).unwrap_or_else(|| panic!("{name} is a built-in"));
            assert!(b.settings.iter().any(|(k, _)| builtin_vibes::is_colour_group_key(k)), "{name} carries mixer or grading numbers");
            assert!(b.settings.iter().any(|(k, _)| !builtin_vibes::is_colour_group_key(k)), "{name} has tone or colour numbers for the solve (its delta is measured from them)");
        }
        let bright = Vibe::from_builtin(builtin_vibes::find("Bright and open").unwrap());
        assert_eq!(bright.groups, ["light", "colour"], "the older built-ins are as they were");
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    /// Strength BLENDS every absolute number from the photo's own value (#912): new = current + Strength x (vibe - current). Strength 0 writes nothing, so a
    /// photo that already has grading and Clarity keeps them; 50 lands halfway; 100 is the vibe's value.
    #[test]
    fn strength_blends_each_absolute_value_from_the_photos_own() {
        let vibe = obj(json!({ "clarity": 40.0, "hsl_sat_orange": 12.0, "grading_shadows_sat": 30.0, "grading_shadows_hue": 190.0, "grading_balance": -10.0, "texture": 20.0, "vignette_amount": -30.0 }));
        // a photo that already has Clarity, a little orange saturation and a blue shadow grade
        let photo = obj(json!({ "clarity": 10.0, "hsl_sat_orange": 4.0, "grading_shadows_sat": 50.0, "grading_shadows_hue": 230.0, "grading_balance": 20.0, "texture": 0.0, "vignette_amount": 0.0 }));
        assert!(blend_values(&vibe, &photo, 0.0).is_empty(), "Strength 0 leaves the photo exactly as it was: nothing is written");
        let half = blend_values(&vibe, &photo, 0.5);
        assert_eq!((half["clarity"].as_f64(), half["hsl_sat_orange"].as_f64(), half["grading_shadows_sat"].as_f64()), (Some(25.0), Some(8.0), Some(40.0)), "halfway from its own");
        assert_eq!((half["grading_balance"].as_f64(), half["texture"].as_f64(), half["vignette_amount"].as_f64()), (Some(5.0), Some(10.0), Some(-15.0)));
        assert_eq!(half["grading_shadows_hue"].as_f64(), Some(210.0), "a hue 230 and a hue 190 meet at 210");
        let full = blend_values(&vibe, &photo, 1.0);
        for k in vibe.keys() {
            assert_eq!(full[k], vibe[k], "{k}: Strength 100 is the vibe's value");
        }
        // on a photo with none of them set the blend is the old 'times Strength'
        let bare = blend_values(&vibe, &Map::new(), 0.5);
        assert_eq!((bare["clarity"].as_f64(), bare["hsl_sat_orange"].as_f64()), (Some(20.0), Some(6.0)));
    }

    /// A wheel's hue is a circle: the blend goes by the shorter arc, and with no saturation on the photo's wheel the vibe's hue is taken.
    #[test]
    fn a_wheels_hue_is_blended_along_the_shorter_arc() {
        let vibe = obj(json!({ "grading_shadows_hue": 10.0, "grading_shadows_sat": 30.0 }));
        let photo = |hue: f64, sat: f64| obj(json!({ "grading_shadows_hue": hue, "grading_shadows_sat": sat }));
        // 350 to 10 passes through 0, not 180
        assert_eq!(blend_values(&vibe, &photo(350.0, 40.0), 0.5)["grading_shadows_hue"].as_f64(), Some(0.0));
        assert_eq!(blend_values(&vibe, &photo(350.0, 40.0), 0.25)["grading_shadows_hue"].as_f64(), Some(355.0));
        assert_eq!(blend_values(&vibe, &photo(350.0, 40.0), 0.75)["grading_shadows_hue"].as_f64(), Some(5.0));
        assert_eq!(blend_values(&vibe, &photo(350.0, 40.0), 1.0)["grading_shadows_hue"].as_f64(), Some(10.0));
        // the other way round: 10 to 350
        let back = obj(json!({ "grading_shadows_hue": 350.0, "grading_shadows_sat": 30.0 }));
        assert_eq!(blend_values(&back, &photo(10.0, 40.0), 0.5)["grading_shadows_hue"].as_f64(), Some(0.0));
        // a plain 100 degrees apart goes straight
        assert_eq!(blend_values(&obj(json!({ "grading_shadows_hue": 200.0 })), &photo(100.0, 20.0), 0.5)["grading_shadows_hue"].as_f64(), Some(150.0));
        // a wheel with no saturation has no hue: the vibe's is taken, at any Strength above 0
        assert_eq!(blend_values(&vibe, &photo(123.0, 0.0), 0.3)["grading_shadows_hue"].as_f64(), Some(10.0));
        assert_eq!(blend_values(&vibe, &obj(json!({})), 0.3)["grading_shadows_hue"].as_f64(), Some(10.0), "no grading at all counts as no saturation");
        assert!(blend_values(&vibe, &photo(123.0, 0.0), 0.0).is_empty());
    }

    /// What a blend cannot be (a crop, masks, a profile) is copied as saved, and not at all at Strength 0.
    #[test]
    fn what_is_not_an_amount_is_copied_as_saved() {
        let abs = obj(json!({ "crop_left": 0.1, "masks": [], "profile": "Camera Standard", "clarity": 12.0 }));
        let copied = copied_absolute(&abs, 0.5);
        assert!(copied.contains_key("crop_left") && copied.contains_key("masks") && copied.contains_key("profile") && !copied.contains_key("clarity"));
        assert!(copied_absolute(&abs, 0.0).is_empty());
        assert!(!blend_values(&abs, &Map::new(), 1.0).contains_key("crop_left"), "a crop is not blended");
    }

    /// The solved groups (Light and Colour) are not in the blend: the vibe's own look decides them.
    #[test]
    fn the_solved_groups_are_not_absolute() {
        let t = teal();
        let abs = absolute_of(&t);
        assert!(!abs.contains_key("contrast") && !abs.contains_key("vibrance") && abs.contains_key("hsl_sat_orange") && abs.contains_key("grading_shadows_hue"), "{abs:?}");
        let colour = colour_values(&t);
        assert_eq!((colour["hsl_sat_orange"].as_f64(), colour["grading_shadows_hue"].as_f64()), (Some(12.0), Some(190.0)));
        assert!(!colour.contains_key("contrast"));
    }

    /// The photo's own values come from its stored edit, and the blend starts there.
    #[test]
    fn a_photo_with_grading_and_clarity_set_keeps_them_at_strength_0_and_blends_at_50() {
        let root = std::env::temp_dir().join(format!("sl-blend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let cat = Catalog::open_at(&root.join("t.slcat"), None).unwrap().0;
        let path = "E:/blend/a.cr3";
        cat.transaction(|tx| tx.develop_write(&storylight_ingest::location::File::parse(path).unwrap(), &json!({ "clarity": 10.0, "grading_shadows_hue": 230.0, "grading_shadows_sat": 50.0, "hsl_sat_orange": 4.0 }).to_string())).unwrap();
        let have = current_values(&cat, path);
        assert_eq!((have["clarity"].as_f64(), have["grading_shadows_sat"].as_f64(), have["hsl_sat_orange"].as_f64()), (Some(10.0), Some(50.0), Some(4.0)));
        let vibe = obj(json!({ "clarity": 40.0, "grading_shadows_hue": 190.0, "grading_shadows_sat": 30.0, "hsl_sat_orange": 12.0 }));
        assert!(blend_values(&vibe, &have, 0.0).is_empty());
        let half = blend_values(&vibe, &have, 0.5);
        assert_eq!((half["clarity"].as_f64(), half["grading_shadows_sat"].as_f64(), half["hsl_sat_orange"].as_f64(), half["grading_shadows_hue"].as_f64()), (Some(25.0), Some(40.0), Some(8.0), Some(210.0)));
        // a photo with no stored edit reads as the defaults
        assert!(current_values(&cat, "E:/blend/none.cr3").get("clarity").and_then(Value::as_f64).unwrap_or(0.0) == 0.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The payload: the solve's per-photo values and each photo's blended ones travel together, and the common values are only what a blend cannot be.
    #[test]
    fn the_payload_carries_the_solve_and_the_blend_in_one_change() {
        let t = teal();
        let paths = vec!["E:/a.cr3".to_string(), "E:/b.cr3".to_string()];
        let mut per = Map::new();
        per.insert("E:/a.cr3".into(), json!({ "contrast": 9.0, "vibrance": 5.0, "hsl_sat_orange": 6.0 }));
        per.insert("E:/b.cr3".into(), json!({ "contrast": 14.0, "vibrance": 2.0, "hsl_sat_orange": 7.0 }));
        let p = apply_payload(&t, &paths, per.clone(), 0.5, None, None);
        let common = p["settings"].as_object().unwrap();
        assert!(common.keys().all(|k| !builtin_vibes::is_colour_group_key(k) && k != "contrast"), "nothing in common that is blended or solved: {common:?}");
        assert_eq!(p["per_photo"]["E:/a.cr3"]["contrast"].as_f64(), Some(9.0), "the solved tone is per photo and as it was");
        assert_eq!(p["per_photo"]["E:/b.cr3"]["hsl_sat_orange"].as_f64(), Some(7.0), "and so is each photo's blend");
        assert_eq!(p["mode"], json!("set"), "one change, one undo step");
    }

    /// A vibe saved from a photo with mixer or grading values keeps them (and the groups it was saved with) through its store.
    #[test]
    fn a_vibe_saved_with_mixer_or_grading_values_keeps_them() {
        let settings = json!({ "hsl_hue_green": -20.0, "hsl_sat_blue": 15.0, "grading_shadows_hue": 230.0, "grading_shadows_sat": 25.0, "grading_balance": 12.0 }).as_object().unwrap().clone();
        let v = Vibe { name: "Mine".into(), groups: vec!["hsl".into(), "grading".into()], settings: settings.clone(), targets: None, neutral: None, built_in: None };
        let back = Vibe::from_json(&v.to_json()).expect("reads back");
        assert_eq!(back.settings, settings);
        assert_eq!(back.groups, ["hsl", "grading"]);
        assert!(back.looks().is_none(), "no light or colour group: nothing is matched, the values are copied");
        // and blends in from the photo's own like any absolute value
        let half = blend_values(&absolute_of(&back), &Map::new(), 0.5);
        assert_eq!((half["hsl_hue_green"].as_f64(), half["grading_shadows_sat"].as_f64(), half["grading_balance"].as_f64()), (Some(-10.0), Some(12.5), Some(6.0)));
        assert!(blend_values(&absolute_of(&back), &Map::new(), 0.0).is_empty(), "Strength 0 leaves the photo as it was");
    }

    /// On two photos in different light a colour built-in is solved to its tone and colour change (every photo, whatever its light), and the mixer and
    /// grading values are the same for both: the solve leaves them alone.
    /// #933 S7b: Trained denoise is never part of a vibe: saving with its group is refused, a stored vibe that has it loses it on reading, and no
    /// built-in has it.
    #[test]
    fn a_vibe_never_carries_trained_denoise() {
        assert!(refuse_trained(&["light".to_string(), "Trained_Denoise".to_string()]).unwrap_err().contains("Trained denoise"));
        assert!(refuse_trained(&["light".to_string()]).is_ok() && refuse_trained(&[]).is_ok());
        let stored = json!({ "name": "X", "groups": ["light", "trained_denoise"], "settings": { "exposure": 0.5, "trained_denoise": true } });
        let v = Vibe::from_json(&stored).unwrap();
        assert!(!v.settings.contains_key("trained_denoise") && v.settings.contains_key("exposure"), "{:?}", v.settings);
        assert_eq!(v.groups, vec!["light".to_string()]);
        for b in builtins() {
            assert!(!b.settings.contains_key("trained_denoise"), "{} carries it", b.name);
        }
    }

    #[test]
    fn a_colour_built_in_gives_two_photos_in_different_light_the_same_mixer_and_grading() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("the colour built-in vibes") {
            return;
        }
        let t = teal();
        let root = std::env::temp_dir().join(format!("sl-colour-builtin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut warm = image::RgbImage::new(160, 120);
        for (x, _, px) in warm.enumerate_pixels_mut() {
            let g = 20.0 + 150.0 * x as f32 / 159.0;
            *px = image::Rgb([g as u8, (g * 0.75) as u8, (g * 0.55) as u8]);
        }
        let mut cool = image::RgbImage::new(160, 120);
        for (x, _, px) in cool.enumerate_pixels_mut() {
            let g = 30.0 + 140.0 * x as f32 / 159.0;
            *px = image::Rgb([(g * 0.6) as u8, (g * 0.8) as u8, g as u8]);
        }
        let (a, b) = (root.join("a.jpg"), root.join("b.jpg"));
        warm.save(&a).unwrap();
        cool.save(&b).unwrap();
        let (pa, pb) = (a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned());
        let cat = Catalog::open_at(&root.join("t.slcat"), None).unwrap().0;
        let (neutral, developed) = t.looks().unwrap();
        let solves = solve_all(&cat, &t, &Looks { neutral, developed }, &[pa.clone(), pb.clone()], 1.0, false, &CancelFlag::default(), &mut |_| {}).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((solves.matched, solves.copied, solves.skipped.len(), solves.weak), (2, 0, 0, 0), "both solved, both within MATCH_OK of the stored change: {:?}", solves.results);
        // the blend: photos with no grading of their own are given the vibe's values at Strength 100, and half of them at 50
        for p in [&pa, &pb] {
            let s = solves.per[p].as_object().unwrap();
            assert_eq!((s["hsl_sat_orange"].as_f64(), s["grading_shadows_hue"].as_f64(), s["grading_shadows_sat"].as_f64()), (Some(12.0), Some(190.0), Some(30.0)), "{p}");
            assert!(s.contains_key("contrast") || s.contains_key("exposure"), "the solved tone is still there: {s:?}");
        }
        let half = solve_all(&cat, &t, &Looks { neutral, developed }, &[pa.clone()], 0.5, false, &CancelFlag::default(), &mut |_| {}).unwrap_or_else(|e| panic!("{e}"));
        let hs = half.per[&pa].as_object().unwrap();
        assert_eq!((hs["hsl_sat_orange"].as_f64(), hs["grading_shadows_sat"].as_f64(), hs["grading_shadows_hue"].as_f64()), (Some(6.0), Some(15.0), Some(190.0)), "halfway from none; with no saturation the vibe's hue");
        let zero = solve_all(&cat, &t, &Looks { neutral, developed }, &[pa.clone()], 0.0, false, &CancelFlag::default(), &mut |_| {}).unwrap_or_else(|e| panic!("{e}"));
        assert!(zero.per[&pa].as_object().unwrap().keys().all(|k| !builtin_vibes::is_colour_group_key(k)), "Strength 0 writes none of them");
        let payload = apply_payload(&t, &[pa.clone(), pb.clone()], solves.per, 1.0, None, None);
        let common = payload["settings"].as_object().unwrap();
        develop::check_settings(common).expect("the values are valid settings");
        develop::check_settings(payload["per_photo"][&pa].as_object().unwrap()).expect("and so are a photo's own");
        let _ = std::fs::remove_dir_all(&root);
    }
    /// #1025: a vibe that matches a look, on up to 3 photos, solves on the row's own thread, off the lane (a flag is answered during a slow 2 s solve; the photo the
    /// user changed meanwhile is left as it is). A vibe with no look to match runs off the lane too and still lands as one history step through the lane.
    #[test]
    fn a_flag_is_answered_while_a_vibe_is_solved_and_a_plain_vibe_still_lands_through_the_lane() {
        use storylight_bus::Message;
        assert!(crate::commands::list::OFF_LANE.contains(&"develop.vibe.run"));
        let d = std::env::temp_dir().join(format!("sl-vibe1025-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let paths: Vec<String> = ["a", "b"].iter().map(|n| format!("c:/lane1025/{n}.jpg")).collect();
        cat.photo_add(&paths.iter().map(|p| (p.clone(), 1)).collect::<Vec<_>>()).unwrap();
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = crate::commands::init_on(bus, cat.clone());
        let matching = builtins().into_iter().find(|v| v.looks().is_some()).expect("a built-in vibe with a look").name;
        let list = paths.clone();
        let run = std::thread::spawn(move || bus.call(Message::backend("develop.vibe.run", json!({ "name": matching, "paths": list })), std::time::Duration::from_secs(30)));
        std::thread::sleep(std::time::Duration::from_millis(300));
        let t = std::time::Instant::now();
        let r = bus.call(Message::backend("photo.flag.set", json!({ "paths": [paths[1]], "flag": "pick" })), std::time::Duration::from_secs(20)).unwrap();
        assert_eq!(r["count"], 1);
        assert!(t.elapsed() < std::time::Duration::from_millis(100), "the flag waited for the solve: {:?}", t.elapsed());
        assert!(!run.is_finished(), "the solve was still running when the flag was answered");
        cat.develop_set(&paths[0], &json!({ "exposure": 0.7 }).to_string()).unwrap();
        let reply = run.join().unwrap().unwrap();
        assert_eq!(reply["skipped"], json!([paths[0]]), "{reply}");
        assert_eq!(reply["matched_look"], json!(true));
        let stored = |p: &str| serde_json::from_str::<Value>(&cat.develop_get(p).unwrap().unwrap().0).unwrap();
        assert_eq!(stored(&paths[0])["exposure"].as_f64(), Some(0.7));
        assert_eq!(stored(&paths[1])["exposure"].as_f64(), Some(0.5));
        // a vibe with no look: its saved values, one history step, through the lane's develop.set
        let plain = Vibe { name: "Plain1025".into(), groups: vec!["detail".into()], settings: json!({ "sharpen_amount": 30 }).as_object().unwrap().clone(), targets: None, neutral: None, built_in: None };
        store(&cat, &[plain]).unwrap();
        let reply = bus.call(Message::backend("develop.vibe.run", json!({ "name": "Plain1025", "paths": [paths[1]] })), std::time::Duration::from_secs(20)).unwrap();
        assert_eq!(stored(&paths[1])["sharpen_amount"].as_f64(), Some(30.0), "{reply}");
    }

}
