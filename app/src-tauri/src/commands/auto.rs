//! Auto (#71): put Lightroom-like Light and Colour sliders on photos, as ONE change in the library history.
//!
//! `develop.auto.run { paths, pooled?, strength?, dry_run?, actor? }` (`strength` is the percent of the proposal put on the sliders, 100 when left out; `dry_run` answers with the values per photo and writes nothing). Each photo is read once (`export::auto_reading`: its developed
//! picture with the lens correction and the white balance it has, the sliders Auto sets at zero) and
//! `pipeline::auto::values` turns the reading into Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Vibrance
//! and Saturation. White balance follows Settings' "Auto corrects white balance" (#1069). With `pooled` (a stack) every photo gets the
//! values of the middle reading, so the frames of a burst do not flicker. More than [`SYNC_MAX`] photos run as a
//! task, as a vibe that matches a look does.
//!
//! Auto Texture (#749, `auto_texture.rs`) is part of the same change: after a photo's sliders are decided, the photo is rendered as it will look with
//! them and a per-place Texture amount goes on it as a mask named "Auto Texture", in the SAME one history change. It makes every run a task (it
//! renders at the working size), is ON unless the request says `texture: false` (it landed dark, 2807, and went on by default in 2883 after JW looked at
//! the app's renders), and a photo it cannot treat keeps its sliders and says why.
//! `develop.auto.strength.set` moves the mask's Amount with the sliders. Auto on import does not run it.
//!
//! The record (#864): while Settings > 'Store data to train Auto' is on, every real run (a dry run writes nothing) keeps one row per photo in the
//! catalog (`auto_runs`, schema v35): the photo's key, the time, Auto's version, where it was asked from (`source`: button, drawer, utilities,
//! import, tool), the parts it ran with, the strength, the proposal, the reading, and what Auto Texture decided. The rows are written after the
//! change commits and are NOT part of it: an undo of Auto must leave its row, that undo being part of the signal. A failure to write one never fails Auto.
//! `auto.runs.list` reads them, `auto.runs.remove` removes them all (Settings asks first).

use serde_json::{json, Map, Value};
use storylight_catalog::AutoRun;
use storylight_pipeline::CancelFlag;

use super::develop;
use crate::commands::{Ctx, Run};
use crate::export::Failure;

pub const RUN: &str = "develop.auto.run";
pub const STRENGTH: &str = "develop.auto.strength.set";
pub const RUNS_LIST: &str = "auto.runs.list";
pub const RUNS_REMOVE: &str = "auto.runs.remove";

/// More photos than this and Auto is a background task (each takes about as long as a decode).
const SYNC_MAX: usize = 3;

/// The frames Auto WB acts on (#739): path -> the as-shot light in Kelvin, for each frame the gate takes.
/// The as-shot and the grey-world light of a frame, in kelvin: what Auto's white balance blends (#1069).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lights {
    pub shot_k: f32,
    pub grey_k: f32,
}

type Shots = std::collections::HashMap<String, Lights>;

/// #1143: Auto is for raw photos. What a run does when it has none, and what a run that left some says.
const RAW_ONLY: &str = "Nothing changed: Auto is for raw photos.";

/// The raws of `list`, and the other photos (each once), which Auto leaves as they are: a finished file (JPEG, TIFF, PNG) has had its light and colour chosen.
fn raws_and_rest(list: &[String]) -> (Vec<String>, Vec<String>) {
    let (raws, mut rest): (Vec<String>, Vec<String>) = list.iter().cloned().partition(|p| storylight_ingest::is_raw_path(std::path::Path::new(p)));
    let mut seen = std::collections::HashSet::new();
    rest.retain(|p| seen.insert(storylight_catalog::pathkey::canon(p)));
    (raws, rest)
}

fn and_left_alone(line: String, not_raw: usize) -> String {
    if not_raw == 0 {
        line
    } else {
        format!("{line} {not_raw} left alone: not raw.")
    }
}

/// The reading of every distinct path, all or nothing, and with `wb` the as-shot light of each frame the gate takes (a raw of ISO 1600 or more whose
/// reading is -1.6 stops or darker). `step` is told how many are done.
fn read_all(cat: &storylight_catalog::Catalog, list: &[String], wb: bool, cancel: &CancelFlag, step: &mut dyn FnMut(usize)) -> Result<(Vec<(String, f32)>, Shots), String> {
    #[cfg(test)]
    if list.first().is_some_and(|p| p.starts_with("c:/region1132/")) {
        // a test's read (#1132): a fixed reading per photo; no decode
        return Ok((list.iter().map(|p| (p.clone(), 0.3)).collect(), Shots::new()));
    }
    #[cfg(test)]
    if list.first().is_some_and(|p| p.starts_with("c:/lane1025/")) {
        // a test's slow read (#1025): two seconds, then a fixed reading per photo; no decode
        std::thread::sleep(std::time::Duration::from_millis(2000));
        return Ok((list.iter().map(|p| (p.clone(), 0.3)).collect(), Shots::new()));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut shots = Shots::new();
    for path in list {
        if !seen.insert(storylight_catalog::pathkey::canon(path)) {
            continue;
        }
        let (stat, shot) = crate::export::auto_reading_wb(cat, path, cancel).map_err(|f| match f {
            Failure::Cancelled => "cancelled".to_string(),
            Failure::Failed(e) => format!("Not applied: {path}: {e}"),
        })?;
        if let Some((shot_k, grey_k)) = shot.filter(|_| wb) {
            shots.insert(path.clone(), Lights { shot_k, grey_k });
        }
        out.push((path.clone(), stat));
        step(out.len());
    }
    Ok((out, shots))
}

/// The middle value (the mean of the two middle ones for an even count).
fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// The parts of Auto the run has on (#864 slice 2): Exposure, Tone (Contrast, Highlights, Shadows, Whites, Blacks), Colour (Vibrance, Saturation). A part that is
/// off leaves its sliders exactly as they are, and is left out of the proposal kept with the photo. Auto Texture (`texture`) is its own switch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parts {
    pub exposure: bool,
    pub tone: bool,
    pub colour: bool,
    /// White balance (#739): on a frame the gate takes, the light is pulled a quarter of the way to 3200 K in mired. A request has to name it: off when left out.
    pub wb: bool,
}

impl Parts {
    /// The three slider parts on and White balance off: the sliders alone (the import basket's own switches, tests).
    pub const ALL: Parts = Parts { exposure: true, tone: true, colour: true, wb: false };

    /// From the request's `parts` object; a slider part not named is on. White balance is Settings' "Auto corrects white balance" (`wb`, default on), never the
    /// request's: a `parts.wb` in an old request or an old record is not read (#1069).
    fn of(p: &Value, wb: bool) -> Result<Parts, String> {
        // the Auto Texture pass that follows a model download (#1132): no slider and no White balance, whatever the setting
        if p.get("texture_only").and_then(Value::as_bool) == Some(true) {
            return Ok(Parts { exposure: false, tone: false, colour: false, wb: false });
        }
        let all = Parts { wb, ..Parts::ALL };
        let Some(o) = p.get("parts") else { return Ok(all) };
        let o = o.as_object().ok_or("parts is an object: { exposure, tone, colour } of booleans.")?;
        let on = |k: &str| match o.get(k) {
            None | Some(Value::Null) => Ok(true),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(format!("parts.{k} is true or false.")),
        };
        Ok(Parts { exposure: on("exposure")?, tone: on("tone")?, colour: on("colour")?, wb })
    }

    /// Does the part that owns the slider `key` run?
    fn has(&self, key: &str) -> bool {
        match key {
            "exposure" => self.exposure,
            "contrast" | "highlights" | "shadows" | "whites" | "blacks" => self.tone,
            "vibrance" | "saturation" => self.colour,
            _ => false,
        }
    }

    pub fn any(&self) -> bool {
        self.exposure || self.tone || self.colour || self.wb
    }
}

/// What the proposal keeps of a white balance move: the lights it blended, the light it went to (and the one the blend asked for, before the clamp held it), and
/// the Temp it put. The strength drag scales from this; nothing else reads it back.
fn wb_record(l: Lights, t: storylight_pipeline::auto::WbTarget, temp: f64) -> Value {
    json!({ "shot_k": f64::from(l.shot_k), "grey_k": f64::from(l.grey_k), "target_k": f64::from(t.target_k), "asked_k": f64::from(t.asked_k), "clamped": t.clamped, "temp": temp })
}

/// Auto's sliders for a reading at `strength`, the parts that run. `lights` are the as-shot and grey-world light of the frame (a raw whose camera and picture can tell
/// both; none for anything else): with the White balance part on, Temp goes the share of the way `strength` says from as shot to the blend's target (in mired, held
/// within 60 of as shot) and Tint stays 0, and the proposal keeps the full-strength Temp and the lights. A frame with no usable lights gets no move.
fn settings_of(stat: f32, strength: f64, parts: &Parts, lights: Option<Lights>) -> Map<String, Value> {
    let full: Map<String, Value> = storylight_pipeline::auto::values(stat).into_iter().filter(|(k, _)| parts.has(k)).map(|(k, v)| (k.to_string(), json!(v))).collect();
    // What Auto proposed, kept with the photo so its strength can be changed later (#71); the sliders get `strength` percent of it.
    let mut m: Map<String, Value> = full.iter().map(|(k, v)| (k.clone(), json!(applied(k, v.as_f64().unwrap_or(0.0), strength)))).collect();
    let wb = lights.filter(|_| parts.wb).and_then(|l| storylight_pipeline::auto::wb_target(l.shot_k, l.grey_k).map(|t| (l, t)));
    if let Some((l, t)) = wb {
        let temp = storylight_pipeline::auto::wb_temp(l.shot_k, t.target_k, strength);
        m.insert("temp".into(), json!(temp));
        m.insert("tint".into(), json!(0.0));
    }
    if !full.is_empty() || wb.is_some() {
        let mut kept = proposal(&full, strength); // no slider and no White balance run: nothing to keep a proposal of
        if let Some((l, t)) = wb {
            kept["proposed"]["temp"] = json!(storylight_pipeline::auto::wb_temp(l.shot_k, t.target_k, 100.0));
            kept["proposed"]["tint"] = json!(0.0);
            kept["wb"] = wb_record(l, t, m["temp"].as_f64().unwrap_or(0.0));
        }
        m.insert("auto".into(), kept);
    }
    m
}

/// What Auto's click puts on `path` at each of `shares` percent, as sliders (the look browser's Auto tiles, #791): the parts the request's `parts` has on, and
/// White balance on a frame the gate takes. One reading for all the shares. Auto Texture is not here: it is a mask, made apart ([`auto_texture::treat`]).
pub fn tile_values(cat: &storylight_catalog::Catalog, path: &str, shares: &[f64], request: &Value, cancel: &CancelFlag) -> Result<Vec<Map<String, Value>>, String> {
    let parts = Parts::of(request, cat.settings().auto_wb)?;
    let (readings, shots) = read_all(cat, &[path.to_string()], parts.wb, cancel, &mut |_| {})?;
    let stat = readings.first().map_or(0.0, |(_, s)| *s);
    Ok(shares
        .iter()
        .map(|share| {
            let mut m = settings_of(stat, *share, &parts, shot_for(&shots, false, path));
            m.remove("auto"); // the proposal kept with the photo is not a slider
            m
        })
        .collect())
}

/// The `auto` field of an edit: the full-strength values in `settings` (the eight sliders) and the percent they are applied at.
fn proposal(settings: &Map<String, Value>, strength: f64) -> Value {
    let proposed: std::collections::BTreeMap<String, f64> = settings.iter().filter(|(k, _)| k.as_str() != "auto").filter_map(|(k, v)| v.as_f64().map(|x| (k.clone(), x))).collect();
    json!({ "proposed": proposed, "strength": strength })
}

/// A slider's value from Auto's proposal at `strength` percent: scaled from neutral (0) and rounded as the slider rounds
/// (Exposure to the hundredth, the rest whole). The one rule for the strength slider, for "edited", and for the
/// numbers Auto puts at 100%; `ui/develop.js` `autoApplied` is its twin.
pub fn applied(key: &str, proposed: f64, strength: f64) -> f64 {
    let v = proposed * strength / 100.0;
    let r = if key == "exposure" { (v * 100.0).round() / 100.0 } else { v.round() };
    r + 0.0 // no negative zero
}

/// Whether any of the eight sliders of a stored edit differs from its Auto proposal at the strength it was applied at:
/// the edit says "edited [show auto]". An edit with no proposal is not edited.
pub fn is_edited(edit: &crate::DevelopEdit) -> bool {
    let Some(auto) = &edit.auto else { return false };
    let Ok(Value::Object(now)) = serde_json::to_value(edit) else { return false };
    let sliders = auto.proposed.iter().filter(|(k, _)| !matches!(k.as_str(), "temp" | "tint")).any(|(k, p)| {
        let have = now.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        // the stored sliders are f32: compare after the same rounding
        (applied(k, have, 100.0) - applied(k, *p, auto.strength)).abs() > 1e-9
    });
    // White balance is scaled in mired, so it is compared with the Temp Auto put at its strength, and Tint with the 0 it put
    sliders
        || auto.wb.as_ref().is_some_and(|wb| {
            let (temp, tint) = (now.get("temp").and_then(Value::as_f64).unwrap_or(0.0), now.get("tint").and_then(Value::as_f64).unwrap_or(0.0));
            (temp - wb.temp).abs() > 0.5 || tint.abs() > 0.5
        })
}

/// The slider values `plan` puts on `path` (Auto's eight, at `strength`), for the render Auto Texture reads: the photo's own reading, or the middle one for a stack.
fn sliders_for(readings: &[(String, f32)], pooled: bool, strength: f64, parts: &Parts, shots: &Shots, path: &str) -> Map<String, Value> {
    let stat = if pooled { median(readings.iter().map(|(_, s)| *s).collect()) } else { readings.iter().find(|(p, _)| p == path).map_or(0.0, |(_, s)| *s) };
    settings_of(stat, strength, parts, shot_for(shots, pooled, path))
}

/// The lights Auto WB blends for `path`: its own, or for a stack (`pooled`) the middle of its frames' (a burst is one light); none for a frame whose lights could not be told.
fn shot_for(shots: &Shots, pooled: bool, path: &str) -> Option<Lights> {
    let own = shots.get(path).copied()?;
    if pooled {
        Some(Lights { shot_k: median(shots.values().map(|l| l.shot_k).collect()), grey_k: median(shots.values().map(|l| l.grey_k).collect()) })
    } else {
        Some(own)
    }
}

/// Auto Texture on each photo read: the masks each photo is to have, and what was decided for it (the numbers, or why it goes without). `store` false
/// (a dry run) leaves no raster in the catalog. `step` is told how many are done. `Err("cancelled")` when stopped.
fn texture_all(
    cat: &storylight_catalog::Catalog,
    readings: &[(String, f32)],
    pooled: bool,
    strength: f64,
    parts: &Parts,
    shots: &Shots,
    cancel: &CancelFlag,
    store: bool,
    step: &mut dyn FnMut(usize),
) -> Result<(Vec<(String, Vec<Value>)>, std::collections::HashMap<String, Value>), String> {
    let mut masks = Vec::new();
    let mut reports = std::collections::HashMap::new();
    for (i, (path, _)) in readings.iter().enumerate() {
        let sliders = sliders_for(readings, pooled, strength, parts, shots, path);
        match super::auto_texture::treat(cat, path, &sliders, strength, cancel, store) {
            Ok(t) => {
                masks.push((path.clone(), t.masks));
                reports.insert(path.clone(), t.report);
            }
            Err(e) if e == "cancelled" => return Err(e),
            Err(why) => {
                reports.insert(path.clone(), json!({ "skipped": why }));
            }
        }
        step(i + 1);
    }
    Ok((masks, reports))
}

/// Put each photo's masks in `payload` (as that photo's own `masks` setting, over the shared sliders), so the sliders and the Auto Texture mask
/// are one change.
fn add_masks(payload: &mut Value, masks: &[(String, Vec<Value>)]) {
    for (path, list) in masks {
        let per = payload.as_object_mut().expect("a payload is an object").entry("per_photo").or_insert_with(|| json!({}));
        let own = per.as_object_mut().expect("per_photo is an object").entry(path.clone()).or_insert_with(|| json!({}));
        own["masks"] = Value::Array(list.clone());
    }
}

/// Each answer's photo gets what Auto Texture decided for it.
fn add_reports(results: &mut [Value], reports: &std::collections::HashMap<String, Value>) {
    for r in results.iter_mut() {
        if let Some(rep) = r.get("path").and_then(Value::as_str).and_then(|p| reports.get(p)) {
            r["texture"] = rep.clone();
        }
    }
}

/// The task's finish line (the Tech Lead's words, #977): "Auto applied to 11 photos (Auto Texture on 9). Left 2 alone because you changed them while it ran."
/// Singular for one; no parenthesis when Auto Texture ran on none; no second sentence when nothing was skipped.
fn finish_line(applied: usize, textured: usize, skipped: usize) -> String {
    let photos = |n: usize| if n == 1 { "1 photo".to_string() } else { format!("{n} photos") };
    let mut line = format!("Auto applied to {}", photos(applied));
    if textured > 0 {
        line.push_str(&format!(" (Auto Texture on {textured})"));
    }
    line.push('.');
    line.push_str(&develop::left_alone(skipped));
    line
}

/// The `develop.set` payload (develop::many) and the per-photo values for the reply.
fn plan(list: &[String], readings: &[(String, f32)], pooled: bool, strength: f64, parts: &Parts, shots: &Shots, actor: Option<&Value>, seq: Option<&Value>) -> (Value, Vec<Value>) {
    let mut payload = json!({ "paths": list, "mode": "set", "auto": true });
    let middle = median(readings.iter().map(|(_, s)| *s).collect());
    let shared = settings_of(middle, strength, parts, None);
    if pooled {
        payload["settings"] = Value::Object(shared.clone());
        // a stack's frames the gate took each get the White balance (and the proposal that names it); the rest keep theirs as it is
        let gated: Map<String, Value> = readings
            .iter()
            .filter_map(|(p, _)| shot_for(shots, true, p).filter(|_| parts.wb).map(|l| (p.clone(), Value::Object(settings_of(middle, strength, parts, Some(l))))))
            .collect();
        if !gated.is_empty() {
            payload["per_photo"] = Value::Object(gated);
        }
    } else {
        let per: Map<String, Value> = readings.iter().map(|(p, s)| (p.clone(), Value::Object(settings_of(*s, strength, parts, shot_for(shots, false, p))))).collect();
        payload["per_photo"] = Value::Object(per);
    }
    for (key, v) in [("actor", actor), ("seq", seq)] {
        if let Some(v) = v {
            payload[key] = v.clone();
        }
    }
    let shown = |m: Map<String, Value>| -> Map<String, Value> { m.into_iter().filter(|(k, _)| k != "auto").collect() };
    let results = readings
        .iter()
        .map(|(p, s)| json!({ "path": p, "reading": (f64::from(*s) * 100.0).round() / 100.0, "settings": shown(if pooled { settings_of(middle, strength, parts, shot_for(shots, true, p)) } else { settings_of(*s, strength, parts, shot_for(shots, false, p)) }) }))
        .collect();
    (payload, results)
}

/// Where Auto was asked from, for the record: what the request says, else `tool` for Claude and `button` for the user.
fn source_of(p: &Value) -> Result<&'static str, String> {
    match p.get("source").and_then(Value::as_str) {
        None => Ok(if matches!(super::actor_of(p), storylight_catalog::Actor::Assistant) { "tool" } else { "button" }),
        Some("button") => Ok("button"),
        Some("drawer") => Ok("drawer"),
        Some("utilities") => Ok("utilities"),
        Some("import") => Ok("import"),
        Some("tool") => Ok("tool"),
        Some(other) => Err(format!("source is button, drawer, utilities, import or tool, not \"{other}\".")),
    }
}

/// The rows of one run, one per photo read: the photo's own reading, the proposal it was given (a stack's is the middle reading's), the parts the run
/// had on, and what Auto Texture decided for the photo when it ran (`reports`, by path).
fn run_rows(readings: &[(String, f32)], pooled: bool, strength: f64, parts: &Parts, shots: &Shots, source: &str, texture: bool, reports: &std::collections::HashMap<String, Value>) -> Vec<AutoRun> {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let middle = median(readings.iter().map(|(_, s)| *s).collect());
    readings
        .iter()
        .map(|(path, stat)| {
            let full = settings_of(if pooled { middle } else { *stat }, strength, parts, shot_for(shots, pooled, path));
            let mut proposed = full.get("auto").and_then(|a| a.get("proposed")).cloned().unwrap_or_else(|| json!({})); // only the parts that ran
            if let Some((l, t)) = shot_for(shots, pooled, path).filter(|_| parts.wb).and_then(|l| storylight_pipeline::auto::wb_target(l.shot_k, l.grey_k).map(|t| (l, t))) {
                // the lights and where they went, kept for the tuning that reads the record (and to count how often the clamp held)
                proposed["shot_k"] = json!(f64::from(l.shot_k));
                proposed["grey_k"] = json!(f64::from(l.grey_k));
                proposed["target_k"] = json!(f64::from(t.target_k));
                proposed["clamped"] = json!(t.clamped);
            }
            AutoRun {
                path: path.clone(),
                at,
                auto_version: i64::from(storylight_pipeline::auto::VERSION),
                source: source.to_string(),
                options: json!({ "exposure": parts.exposure, "tone": parts.tone, "colour": parts.colour, "wb": parts.wb, "texture": texture, "pooled": pooled }).to_string(),
                strength,
                proposal: proposed.to_string(),
                reading: f64::from(*stat),
                texture: texture.then(|| reports.get(path).cloned().unwrap_or_else(|| json!({ "skipped": "no decision was made" })).to_string()),
            }
        })
        .collect()
}

/// Keep the rows of a run that succeeded, if the setting says to. Never fails the run: a record that cannot be written is logged and the run stands.
fn record(cat: &storylight_catalog::Catalog, rows: Vec<AutoRun>) {
    if rows.is_empty() || !cat.settings().store_auto_training {
        return;
    }
    if let Err(e) = cat.auto_runs_add(&rows) {
        crate::applog::warn("auto-record", &format!("a run of Auto was not recorded: {e}"));
    }
}

/// The photos of `paths` that have no edit of their own yet. A photo the user has edited (or that came with an edit, from a Lightroom
/// sidecar) keeps it: Auto on import never writes over what someone chose (#794 S4).
/// An emptied edit (`{}`, what an undone carry leaves, #1157) is no edit.
pub(crate) fn has_stored_edit(cat: &storylight_catalog::Catalog, path: &str) -> bool {
    cat.develop_get(path).ok().flatten().is_some_and(|(json, _)| json.trim() != "{}")
}

fn without_edits(paths: Vec<String>, has_edit: impl Fn(&str) -> bool) -> Vec<String> {
    paths.into_iter().filter(|p| !has_edit(p)).collect()
}

/// Auto color correction for an import (#794 S4): read each photo (`tick(i)` is called before each, where the caller paces and
/// reports), then put the sliders on all of them as ONE change in the library history, "Auto on import: <name>, N photos", so one Undo
/// takes it off every photo and the history is not buried under one step per photo. A photo that has an edit by the time it is reached,
/// or again just before the change, is skipped: its edit wins; a photo that is not a raw is left alone (#1143). The files are never
/// touched; Auto only sets the library's edit rows.
pub fn apply_to_import(name: &str, paths: Vec<String>, sliders: bool, wb: bool, cancel: &CancelFlag, tick: &mut dyn FnMut(usize)) -> Result<Imported, String> {
    let cat = crate::CATALOG.get().ok_or("the catalog is not ready")?;
    apply_to_import_on(cat, name, paths, sliders, wb, cancel, tick)
}

/// What Auto on an import did.
#[derive(Debug, PartialEq)]
pub struct Imported {
    pub applied: usize,
    pub skipped: usize,
    pub not_raw: usize,
}

impl Imported {
    pub fn line(&self) -> String {
        let Imported { applied, skipped, not_raw } = *self;
        if applied + skipped == 0 && not_raw > 0 {
            return RAW_ONLY.to_string();
        }
        let mut line = if skipped == 0 {
            format!("Auto color applied to {applied} photos")
        } else {
            format!("Auto color applied to {applied} photos; {skipped} left as they were (edited, or not readable)")
        };
        if not_raw > 0 {
            line = and_left_alone(format!("{line}."), not_raw);
        }
        line
    }
}

fn apply_to_import_on(cat: &storylight_catalog::Catalog, name: &str, paths: Vec<String>, sliders: bool, wb: bool, cancel: &CancelFlag, tick: &mut dyn FnMut(usize)) -> Result<Imported, String> {
    let has_edit = |p: &str| has_stored_edit(cat, p);
    let (paths, rest) = raws_and_rest(&paths); // #1143
    for path in &rest {
        crate::auto_pending::skip_path(path); // nothing is coming for it (#995)
    }
    let not_raw = rest.len();
    let total = paths.len();
    let mut readings: Vec<(String, f32)> = Vec::new();
    let mut shots = Shots::new();
    for (i, path) in paths.iter().enumerate() {
        tick(i);
        if cancel.is_set() {
            return Err("cancelled".into());
        }
        if has_edit(path) || !crate::commands::photo_known(cat, path).unwrap_or(false) {
            crate::auto_pending::skip_path(path); // nothing is coming for it (#995)
            continue;
        }
        match crate::export::auto_reading_wb(cat, path, cancel) {
            Ok((stat, shot)) => {
                if let Some((shot_k, grey_k)) = shot.filter(|_| wb) {
                    shots.insert(path.clone(), Lights { shot_k, grey_k });
                }
                readings.push((path.clone(), stat));
            }
            Err(Failure::Cancelled) => return Err("cancelled".into()),
            Err(Failure::Failed(_)) => crate::auto_pending::skip_path(path), // a photo Auto cannot read is left as it is: nothing is coming (#995)
        }
    }
    // Look again right before the one change: an edit made while the readings ran wins as well.
    let keep: std::collections::HashSet<String> = without_edits(readings.iter().map(|(p, _)| p.clone()).collect(), has_edit).into_iter().collect();
    for (p, _) in readings.iter().filter(|(p, _)| !keep.contains(p)) {
        crate::auto_pending::skip_path(p); // an edit arrived while the readings ran: it wins, and nothing is coming (#995)
    }
    readings.retain(|(p, _)| keep.contains(p));
    if readings.is_empty() {
        return Ok(Imported { applied: 0, skipped: total, not_raw });
    }
    let list: Vec<String> = readings.iter().map(|(p, _)| p.clone()).collect();
    let parts = Parts { exposure: sliders, tone: sliders, colour: sliders, wb };
    let (mut payload, _) = plan(&list, &readings, false, 100.0, &parts, &shots, Some(&json!("import")), None);
    payload["import"] = json!(name);
    storylight_bus::bus().call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(180))?;
    record(cat, run_rows(&readings, false, 100.0, &parts, &shots, "import", false, &std::collections::HashMap::new()));
    Ok(Imported { applied: readings.len(), skipped: total - readings.len(), not_raw })
}

/// `develop.auto.run`.
/// The steps of one Auto run, in milliseconds, for the one log line a run leaves (#1009, measure only): the reading of every photo (decode, the engine, the
/// render at 256 px), Auto Texture's own steps summed over the photos (the working-size render, the four fit renders, the region model, the rule) and what is left
/// of its wall time (the decode, the engine, the stored picture: `decode_and_engine`, never below 0), the change put on the library, and the whole.
fn timing_extra(photos: usize, read_ms: f64, texture_wall_ms: Option<f64>, reports: &std::collections::HashMap<String, Value>, apply_ms: f64, total_ms: f64, decodes: &[crate::export::DecodeNote]) -> Value {
    let round = |x: f64| (x * 10.0).round() / 10.0;
    let sum = |key: &str| reports.values().filter_map(|r| r["ms"][key].as_f64()).sum::<f64>();
    let mut out = json!({ "photos": photos, "read_ms": round(read_ms), "apply_ms": round(apply_ms), "total_ms": round(total_ms) });
    // #1017: how the run's decodes were served: out of Develop's pool (`held`), or read from the file (`read`), how many of those found the photo's own decode
    // still in flight in the pool (a press right after opening: the file is read twice), and the time spent waiting for the ranked permit.
    out["decode"] = json!({
        "held": decodes.iter().filter(|d| d.held).count(),
        "read": decodes.iter().filter(|d| !d.held).count(),
        "in_flight": decodes.iter().filter(|d| d.in_flight).count(),
        "permit_wait_ms": round(decodes.iter().map(|d| d.permit_wait_ms).sum::<f64>()),
    });
    if let Some(wall) = texture_wall_ms {
        let own = ["render_big", "renders_fit", "region_model", "rule"].map(sum);
        out["texture"] = json!({
            "wall_ms": round(wall),
            "render_big": round(own[0]),
            "renders_fit": round(own[1]),
            "region_model": round(own[2]),
            "rule": round(own[3]),
            "decode_and_engine": round((wall - own.iter().sum::<f64>()).max(0.0)),
        });
    }
    out
}

pub fn run(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let list: Vec<String> = p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if list.is_empty() {
        return Err("paths is required (a list of photo paths)".into());
    }
    let pooled = p.get("pooled").and_then(Value::as_bool).unwrap_or(false);
    let strength = match p.get("strength") {
        None | Some(Value::Null) => 100.0,
        Some(v) => v.as_f64().filter(|x| x.is_finite() && (0.0..=100.0).contains(x)).ok_or("strength is 0 to 100 (percent of Auto's proposal); leave it out for 100.")?,
    };
    for path in &list {
        if !crate::commands::photo_known(c.cat, path).map_err(|e| e.to_string())? {
            return Err(format!("Not applied: {path} is not in the catalog."));
        }
    }
    // #1143: here, once, before anything is decoded: everything below sees the raws only (a stack's shared values come from them alone)
    let (list, not_raw) = raws_and_rest(&list);
    let distinct = list.iter().map(|x| storylight_catalog::pathkey::canon(x)).collect::<std::collections::HashSet<_>>().len();
    let dry = p.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let source = source_of(p)?;
    let parts = Parts::of(p, c.cat.settings().auto_wb)?;
    // Auto Texture (#749) is on unless the request says `texture: false` (2883). It renders at the working size, so a run with it is always a task
    let texture = p.get("texture").and_then(Value::as_bool).unwrap_or(true);
    if !parts.any() && !texture {
        return Err("Nothing chosen in Auto: turn on Exposure, Tone, Colour or Texture.".into());
    }
    if list.is_empty() {
        let mut reply = json!({ "auto": true, "photos": 0, "not_raw": not_raw, "results": [], "line": RAW_ONLY });
        if dry {
            reply["dry_run"] = json!(true);
        }
        return Ok(Run::Done(reply));
    }
    // #1132: without the region model the sliders go on now, and Auto Texture follows when it has been downloaded
    let texture_later = texture && !dry && crate::region_model::missing(&list);
    let texture = texture && !texture_later;
    if texture_later && !parts.any() {
        texture_when_landed(c.cat, &list, strength, source, None)?; // no Auto step for it to join
        let mut reply = json!({ "getting": crate::region_model::getting(), "photos": distinct });
        say_left(&mut reply, &not_raw, distinct);
        return Ok(Run::Done(reply));
    }
    if dry && distinct > SYNC_MAX {
        return Err(format!("A dry run covers at most {SYNC_MAX} photos; run it on fewer, or apply for real, which runs as a task."));
    }
    if distinct > SYNC_MAX || (texture && !dry) {
        let (actor, seq) = (p.get("actor").cloned(), p.get("seq").cloned());
        let left = not_raw.len();
        let fold_into = p.get("fold_into").and_then(Value::as_str).map(str::to_string);
        let spec = crate::tasks::Spec {
            kind: "auto",
            label: format!("Auto on {distinct} photos"),
            resource: crate::tasks::Resource::GpuDecode,
            class: crate::tasks::Class::Action,
            total: distinct * if texture { 2 } else { 1 },
            writes_disk: false,
        };
        let task = crate::tasks::spawn_job_task(spec, move |task| {
            let cat = crate::CATALOG.get().ok_or_else(|| anyhow::anyhow!("the catalog is not ready"))?;
            let cancel = CancelFlag::default();
            crate::tasks::register_cancel(task, cancel.clone());
            crate::tasks::progress(task, 0);
            let began = std::time::Instant::now();
            let snapshot = develop::snapshot_of(cat, &list);
            crate::export::take_decode_notes(); // this thread's, from the start of this run
            let (readings, shots) = read_all(cat, &list, parts.wb, &cancel, &mut |n| crate::tasks::progress(task, n)).map_err(|e| {
                if e == "cancelled" { anyhow::Error::new(storylight_pipeline::Cancelled) } else { anyhow::anyhow!(e) }
            })?;
            let read_ms = began.elapsed().as_secs_f64() * 1000.0;
            let (mut payload, _) = plan(&list, &readings, pooled, strength, &parts, &shots, actor.as_ref(), seq.as_ref());
            let mut textured: Vec<String> = Vec::new();
            let mut decided = std::collections::HashMap::new();
            let mut texture_wall_ms = None;
            if texture {
                let texture_began = std::time::Instant::now();
                let done = readings.len();
                let (masks, reports) = texture_all(cat, &readings, pooled, strength, &parts, &shots, &cancel, true, &mut |n| crate::tasks::progress(task, done + n)).map_err(|e| {
                    if e == "cancelled" { anyhow::Error::new(storylight_pipeline::Cancelled) } else { anyhow::anyhow!(e) }
                })?;
                for (path, rep) in &reports {
                    if let Some(why) = rep.get("skipped") {
                        crate::applog::warn("auto-texture", &format!("{path}: {why}"));
                    }
                }
                textured = masks.iter().map(|(p, _)| storylight_catalog::pathkey::canon(p)).collect();
                add_masks(&mut payload, &masks);
                decided = reports;
                texture_wall_ms = Some(texture_began.elapsed().as_secs_f64() * 1000.0);
            }
            payload["read"] = snapshot;
            if texture {
                payload["mask_id"] = json!(super::auto_texture::MASK_ID);
            }
            let apply_began = std::time::Instant::now();
            if let Some(into) = &fold_into {
                payload["fold_into"] = json!(into);
            }
            let msg = storylight_bus::Message::backend(develop::TOPIC, payload);
            let step = msg.id.clone(); // the Auto step a late Auto Texture pass belongs to (#1141)
            let reply = storylight_bus::bus().call(msg, std::time::Duration::from_secs(60)).map_err(anyhow::Error::msg)?;
            let skipped: Vec<String> = develop::skipped_of(&reply);
            for path in &skipped {
                crate::applog::warn("auto-977", &format!("{path}: changed while Auto ran, left as it is"));
            }
            let skipped_keys: std::collections::HashSet<String> = skipped.iter().map(|p| storylight_catalog::pathkey::canon(p)).collect();
            let apply_ms = apply_began.elapsed().as_secs_f64() * 1000.0;
            // one line for the run, its steps in milliseconds (#1009; measure only, no photo is named)
            let total_ms = began.elapsed().as_secs_f64() * 1000.0;
            crate::applog::event(&crate::applog::Event::new("auto.timing").ms(total_ms).extra(timing_extra(readings.len(), read_ms, texture_wall_ms, &decided, apply_ms, total_ms, &crate::export::take_decode_notes())));
            let applied: Vec<(String, f32)> = readings.iter().filter(|(p, _)| !skipped_keys.contains(&storylight_catalog::pathkey::canon(p))).cloned().collect();
            record(cat, run_rows(&applied, pooled, strength, &parts, &shots, source, texture, &decided));
            let textured_now = textured.iter().filter(|p| !skipped_keys.contains(*p)).count();
            let mut line = and_left_alone(finish_line(applied.len(), textured_now, skipped.len()), left);
            if texture_later {
                let paths: Vec<String> = applied.iter().map(|(p, _)| p.clone()).collect();
                line = format!("{line} {}", follows(texture_when_landed(cat, &paths, strength, source, Some(step))));
            }
            Ok(line)
        });
        let mut reply = json!({ "task": task, "photos": distinct, "pooled": pooled });
        if texture_later {
            reply["getting"] = json!(crate::region_model::getting());
        }
        if !not_raw.is_empty() {
            reply["not_raw"] = json!(not_raw); // the task's own line says the count when it ends
        }
        return Ok(Run::Done(reply));
    }
    // Up to SYNC_MAX photos, no Auto Texture (#1025): the row runs OFF the command lane, on its own thread, so the 1 to 3 s it takes to read the photos holds no
    // other command (a flag, a rating, an undo on another photo). It sends the lane ONE step, the same `develop.set` the task path sends, with the snapshot of what
    // the photos held before it read (#977): a photo the user changed meanwhile is left as it is. The row's requests are served one after another on its thread, so
    // a second Auto on the same photo starts after the first has landed, never in between.
    let snapshot = develop::snapshot_of(c.cat, &list);
    let (readings, shots) = read_all(c.cat, &list, parts.wb, &CancelFlag::default(), &mut |_| {})?;
    let (mut payload, mut results) = plan(&list, &readings, pooled, strength, &parts, &shots, p.get("actor"), p.get("seq"));
    if dry {
        if texture {
            // the same decisions, nothing stored: at most SYNC_MAX photos, each a render at the working size
            let (_, reports) = texture_all(c.cat, &readings, pooled, strength, &parts, &shots, &CancelFlag::default(), false, &mut |_| {})?;
            add_reports(&mut results, &reports);
        }
        let mut reply = json!({ "dry_run": true, "photos": readings.len(), "pooled": pooled, "results": results });
        say_left(&mut reply, &not_raw, readings.len());
        return Ok(Run::Done(reply));
    }
    payload["read"] = snapshot;
    let msg = storylight_bus::Message::backend(develop::TOPIC, payload);
    let step = msg.id.clone();
    let mut reply = c.bus.call(msg, std::time::Duration::from_secs(60))?;
    let skipped_keys: std::collections::HashSet<String> = develop::skipped_of(&reply).iter().map(|p| storylight_catalog::pathkey::canon(p)).collect();
    let applied: Vec<(String, f32)> = readings.iter().filter(|(p, _)| !skipped_keys.contains(&storylight_catalog::pathkey::canon(p))).cloned().collect();
    record(c.cat, run_rows(&applied, pooled, strength, &parts, &shots, source, false, &std::collections::HashMap::new()));
    reply["auto"] = json!(true);
    reply["pooled"] = json!(pooled);
    reply["results"] = Value::Array(results);
    say_left(&mut reply, &not_raw, applied.len());
    if texture_later {
        let paths: Vec<String> = applied.iter().map(|(p, _)| p.clone()).collect();
        match texture_when_landed(c.cat, &paths, strength, source, Some(step)) {
            Ok(()) => reply["getting"] = json!(crate::region_model::getting()),
            Err(why) => reply["texture_left_out"] = json!(follows(Err(why))),
        }
    }
    Ok(Run::Done(reply))
}

/// The photos left alone, and the line that says so, on a run's answer (#1143).
fn say_left(reply: &mut Value, not_raw: &[String], applied: usize) {
    if not_raw.is_empty() {
        return;
    }
    reply["not_raw"] = json!(not_raw);
    reply["line"] = json!(and_left_alone(finish_line(applied, 0, 0), not_raw.len()));
}

/// What the run's answer says about the Auto Texture still to come.
fn follows(queued: Result<(), String>) -> String {
    match queued {
        Ok(()) => format!("{} Auto Texture follows.", crate::region_model::getting()),
        Err(why) => format!("Auto Texture was left out: {why}"),
    }
}

/// A photo's stored edit without its masks: what says whether Auto's sliders are still as they were.
fn sliders_as_stored(cat: &storylight_catalog::Catalog, path: &str) -> Value {
    let mut v = stored_edit_of(cat, path).and_then(|e| serde_json::to_value(e).ok()).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.remove("masks");
    }
    v
}

/// #1132: Auto Texture alone, for photos whose sliders are on, once the region model has landed. A photo changed since (an Undo too) is left as it is.
/// `after` is the request that put the sliders on: the pass joins its undo step when nothing came between (#1141).
fn texture_when_landed(cat: &storylight_catalog::Catalog, paths: &[String], strength: f64, source: &'static str, after: Option<String>) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let then: Vec<(String, Value)> = paths.iter().map(|p| (p.clone(), sliders_as_stored(cat, p))).collect();
    crate::region_model::fetch_then(
        paths,
        Box::new(move || {
            let Some(cat) = crate::CATALOG.get() else { return };
            let still: Vec<String> = then.into_iter().filter(|(p, was)| sliders_as_stored(cat, p) == *was).map(|(p, _)| p).collect();
            if still.is_empty() {
                return;
            }
            let request = json!({ "paths": still, "strength": strength, "source": source, "texture_only": true, "fold_into": after });
            if let Err(e) = storylight_bus::bus().call(storylight_bus::Message::backend("develop.auto.run", request), std::time::Duration::from_secs(60)) {
                crate::applog::warn("auto-texture", &format!("after the region model landed: {e}"));
            }
        }),
    )
}

/// Are Temp and Tint still what Auto WB put (the Temp at the strength it was applied at, and Tint 0)? Only then does the strength slider move them again.
fn wb_untouched(temp: f64, tint: f64, wb: &crate::AutoWb) -> bool {
    (temp - wb.temp).abs() < 0.5 && tint.abs() < 0.5
}

/// The photo's stored edit, if any.
fn stored_edit_of(cat: &storylight_catalog::Catalog, path: &str) -> Option<crate::DevelopEdit> {
    cat.develop_get(path).ok().flatten().and_then(|(j, _)| serde_json::from_str(&j).ok())
}

/// `auto.runs.list { limit?, path? }` (#864): how many runs the record holds (`count`) and the newest `limit` of them (default 50, at most 1000; 0 for the
/// count alone), newest first, `path` for one photo's. Read only.
pub fn runs_list(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let limit = p.get("limit").and_then(Value::as_u64).unwrap_or(50).min(1000) as usize;
    let count = c.cat.auto_runs_count().map_err(|e| e.to_string())?;
    let json_of = |t: &str| serde_json::from_str::<Value>(t).unwrap_or(Value::Null);
    let runs: Vec<Value> = if limit == 0 {
        Vec::new()
    } else {
        c.cat
            .auto_runs_list(p.get("path").and_then(Value::as_str), limit)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|r| {
                json!({ "path": r.path, "at": r.at, "auto_version": r.auto_version, "source": r.source, "options": json_of(&r.options), "strength": r.strength,
                        "proposal": json_of(&r.proposal), "reading": r.reading, "texture": r.texture.as_deref().map(json_of) })
            })
            .collect()
    };
    Ok(Run::Done(json!({ "count": count, "runs": runs })))
}

/// `auto.runs.remove {}` (#864): every kept run goes, for good (Settings asks first). Nothing else is touched.
pub fn runs_remove(c: &Ctx) -> Result<Run, String> {
    let n = c.cat.auto_runs_delete_all().map_err(|e| e.to_string())?;
    Ok(Run::Done(json!({ "deleted": n })))
}

/// `develop.auto.strength.set { paths, strength, actor? }` (#71): put Auto's stored proposal on the photos again at
/// `strength` percent (0..100), the eight sliders only, as ONE change in the library history. White balance, the crop
/// and every other setting stay as they are; a slider the user moved goes back to the proposal. A photo with no proposal
/// (Auto never ran on it, or Reset cleared it) refuses the whole call.
pub fn strength(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let list: Vec<String> = p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if list.is_empty() {
        return Err("paths is required (a list of photo paths)".into());
    }
    let pct = p.get("strength").and_then(Value::as_f64).ok_or("strength is required: 0 to 100 (percent of Auto's proposal).")?;
    if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
        return Err(format!("strength is 0 to 100 (percent of Auto's proposal), not {pct}."));
    }
    let mut per = Map::new();
    let mut seen = std::collections::HashSet::new();
    for path in &list {
        if !seen.insert(storylight_catalog::pathkey::canon(path)) {
            continue;
        }
        if !crate::commands::photo_known(c.cat, path).map_err(|e| e.to_string())? {
            return Err(format!("Not applied: {path} is not in the catalog."));
        }
        let stored = c.cat.develop_get(path).map_err(|e| e.to_string())?.and_then(|(j, _)| serde_json::from_str::<crate::DevelopEdit>(&j).ok());
        let Some(auto) = stored.and_then(|e| e.auto) else {
            return Err(format!("Not applied: {path} has no Auto to scale (run Auto on it first; Reset clears it)."));
        };
        let mut values: Map<String, Value> = auto.proposed.iter().filter(|(k, _)| !matches!(k.as_str(), "temp" | "tint")).map(|(k, v)| (k.clone(), json!(applied(k, *v, pct)))).collect();
        let mut kept = json!({ "proposed": auto.proposed, "strength": pct });
        // White balance (#739) scales in mired, from the light the pull started at, and goes with the slider only while Temp and Tint are still what Auto put
        // (the Temp at the strength it was applied at, and Tint 0): once a hand has moved them, the strength leaves them alone.
        if let Some(wb) = &auto.wb {
            let edit: Option<crate::DevelopEdit> = stored_edit_of(c.cat, path);
            let untouched = edit.as_ref().is_some_and(|e| wb_untouched(f64::from(e.temp), f64::from(e.tint), wb));
            if untouched {
                let temp = storylight_pipeline::auto::wb_temp(wb.shot_k as f32, wb.target_k(), pct);
                values.insert("temp".into(), json!(temp));
                values.insert("tint".into(), json!(0.0));
                kept["wb"] = json!({ "shot_k": wb.shot_k, "grey_k": wb.grey_k, "target_k": wb.target_k(), "asked_k": wb.asked_k, "clamped": wb.clamped, "temp": temp });
            } else {
                kept["wb"] = json!({ "shot_k": wb.shot_k, "grey_k": wb.grey_k, "target_k": wb.target_k(), "asked_k": wb.asked_k, "clamped": wb.clamped, "temp": wb.temp }); // still the Temp Auto put: the edit says 'edited'
            }
        }
        values.insert("auto".into(), kept);
        // Auto Texture's mask moves with the sliders: its Amount is the strength
        if let Some(masks) = super::mask::masks_of(c.cat, path).ok().and_then(|m| super::auto_texture::with_strength(&m, pct)) {
            values.insert("masks".into(), Value::Array(masks));
        }
        per.insert(path.clone(), Value::Object(values));
    }
    let mut payload = json!({ "paths": list, "settings": {}, "per_photo": per, "mode": "set", "auto": true });
    for key in ["actor", "seq"] {
        if let Some(v) = p.get(key) {
            payload[key] = v.clone();
        }
    }
    develop::many(&payload)
}

#[cfg(test)]
mod tests {
    /// #1017: the timing line says how the run's decodes were served: out of Develop's pool or read, any that found the photo's own decode still in flight,
    /// and the time waited for the ranked permit; that is the before/after of Auto taking its place.
    #[test]
    fn the_timing_of_a_run_says_how_its_decodes_were_served() {
        use crate::export::DecodeNote;
        let none = timing_extra(1, 5.0, None, &std::collections::HashMap::new(), 1.0, 6.0, &[]);
        assert_eq!(none["decode"], json!({ "held": 0, "read": 0, "in_flight": 0, "permit_wait_ms": 0.0 }));
        let notes = [
            DecodeNote { held: true, in_flight: false, permit_wait_ms: 0.0 },
            DecodeNote { held: false, in_flight: true, permit_wait_ms: 12.34 },
            DecodeNote { held: false, in_flight: false, permit_wait_ms: 3.0 },
        ];
        let t = timing_extra(3, 5.0, None, &std::collections::HashMap::new(), 1.0, 6.0, &notes);
        assert_eq!(t["decode"], json!({ "held": 1, "read": 2, "in_flight": 1, "permit_wait_ms": 15.3 }));
    }

    /// #1009: the one timing line an Auto run leaves carries each step, and the rest of Auto Texture's time is what its own steps do not count.
    #[test]
    fn the_timing_of_a_run_names_each_step_and_the_rest_of_the_texture_time() {
        let mut reports = std::collections::HashMap::new();
        reports.insert("a".to_string(), json!({ "ms": { "render_big": 400.0, "renders_fit": 300.0, "region_model": 100.0, "rule": 10.0 } }));
        reports.insert("b".to_string(), json!({ "skipped": "no" }));
        let t = timing_extra(2, 1200.0, Some(2000.0), &reports, 30.0, 3300.0, &[]);
        assert_eq!((t["photos"].as_u64(), t["read_ms"].as_f64(), t["apply_ms"].as_f64(), t["total_ms"].as_f64()), (Some(2), Some(1200.0), Some(30.0), Some(3300.0)));
        let x = &t["texture"];
        assert_eq!([x["wall_ms"].as_f64(), x["render_big"].as_f64(), x["renders_fit"].as_f64(), x["region_model"].as_f64(), x["rule"].as_f64()], [Some(2000.0), Some(400.0), Some(300.0), Some(100.0), Some(10.0)]);
        assert_eq!(x["decode_and_engine"].as_f64(), Some(1190.0), "the wall time less what the four steps count");
        assert!(timing_extra(1, 5.0, None, &reports, 1.0, 6.0, &[]).get("texture").is_none(), "a run without Auto Texture has no texture steps");
        assert_eq!(timing_extra(1, 5.0, Some(10.0), &reports, 1.0, 6.0, &[])["texture"]["decode_and_engine"].as_f64(), Some(0.0), "never below 0");
    }

    /// #933 S7b: Auto never sets Trained denoise: with every part on, what it puts on a photo is sliders, white balance and its own record, nothing else.
    #[test]
    fn auto_never_sets_trained_denoise() {
        let all = Parts { exposure: true, tone: true, colour: true, wb: true };
        for stat in [0.05f32, 0.4, 0.9] {
            let m = settings_of(stat, 100.0, &all, Some(Lights { shot_k: 5200.0, grey_k: 4800.0 }));
            assert!(!m.contains_key("trained_denoise"), "{:?}", m.keys().collect::<Vec<_>>());
            assert!(m.keys().all(|k| k == "auto" || matches!(k.as_str(), "exposure" | "contrast" | "highlights" | "shadows" | "whites" | "blacks" | "vibrance" | "saturation" | "temp" | "tint")), "{:?}", m.keys().collect::<Vec<_>>());
        }
    }

    use super::*;

    fn edit_with_auto(extra: Value) -> crate::DevelopEdit {
        let mut v = json!({ "exposure": 0.8, "contrast": 40, "highlights": -20, "vibrance": 30, "auto": { "proposed": { "exposure": 0.8, "contrast": 40, "highlights": -20, "shadows": 0, "whites": 0, "blacks": 0, "vibrance": 30, "saturation": 0 }, "strength": 100 } });
        for (k, x) in extra.as_object().cloned().unwrap_or_default() {
            v[k] = x;
        }
        serde_json::from_value(v).unwrap()
    }

    /// #977: Auto run as a task reads the photos, plans its payload and (with Auto Texture) renders, which takes a while, and only then writes the whole
    /// plan. The edit the user makes to one of its photos in between is what these tests ask about: the run's snapshot (`read`, what the task stored
    /// before it read) is taken, the plan is made, the user's edit is stored, then the payload is applied by the same `develop.set` command the task
    /// calls. A catalog stands for the app; no GPU: the Auto Texture mask list is the one the render would have returned at the start of the run.
    /// Returns what is stored for the first (edited) and second (untouched) photo, and the command's reply.
    fn auto_run_with_a_mid_run_edit(user_edit: Value) -> (Value, Value, Value) {
        let dir = std::env::temp_dir().join(format!("sl-auto977-{}-{}", std::process::id(), std::thread::current().name().unwrap_or("t").len()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap().0;
        let paths: Vec<String> = ["a", "b", "c"].iter().map(|n| format!("c:/shoot/{n}.jpg")).collect();
        cat.photo_add(&paths.iter().map(|p| (p.clone(), 1)).collect::<Vec<_>>()).unwrap();
        let read = develop::snapshot_of(&cat, &paths);
        let readings: Vec<(String, f32)> = paths.iter().zip([-1.0f32, 0.2, 0.9]).map(|(p, s)| (p.clone(), s)).collect();
        let (mut payload, _) = plan(&paths, &readings, false, 100.0, &Parts::ALL, &Shots::new(), None, None);
        let texture: Vec<(String, Vec<Value>)> =
            paths.iter().map(|p| (p.clone(), crate::commands::auto_texture::merge_masks(&[], crate::commands::auto_texture::mask_value("raster", 100.0)).unwrap())).collect();
        add_masks(&mut payload, &texture);
        payload["read"] = read;
        payload["mask_id"] = json!(crate::commands::auto_texture::MASK_ID);
        // meanwhile the user edits the first photo in Develop: what Develop stores
        cat.develop_set(&paths[0], &user_edit.to_string()).unwrap();
        // the run ends: its payload is applied
        let msg = storylight_bus::Message::backend("develop.set", payload);
        let reply = crate::commands::execute(crate::commands::find("develop.set").unwrap(), &cat, storylight_bus::bus(), &msg).unwrap();
        let stored = |p: &str| serde_json::from_str::<Value>(&cat.develop_get(p).unwrap().unwrap().0).unwrap();
        let out = (stored(&paths[0]), stored(&paths[1]), reply);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    /// #977 (a key Auto sets): the user moves Exposure on a photo while Auto runs: his value stays, that photo is skipped whole and counted, and the
    /// photos nobody touched get Auto's work.
    #[test]
    fn a_slider_the_user_sets_while_auto_runs_is_the_users_and_the_photo_is_skipped() {
        let (mine, other, reply) = auto_run_with_a_mid_run_edit(json!({ "exposure": 0.7 }));
        assert_eq!(other["exposure"].as_f64().map(|v| v != 0.0), Some(true), "Auto did its work on the photos nobody touched: {other}");
        assert_eq!(mine["exposure"].as_f64(), Some(0.7), "the user's Exposure, set while Auto ran, is what is stored: {mine}");
        assert!(mine.get("auto").is_none() && mine["masks"].is_null(), "and nothing else of Auto's went onto that photo: {mine}");
        assert_eq!(reply["skipped"], json!(["c:/shoot/a.jpg"]), "the photo is counted as skipped: {reply}");
    }

    /// #977 (a key Auto does not set): a slider outside Auto's eight is the user's too, and the photo is skipped (any change but masks skips).
    #[test]
    fn a_slider_auto_does_not_set_keeps_the_users_value_when_the_run_lands() {
        let (mine, _, reply) = auto_run_with_a_mid_run_edit(json!({ "clarity": 35 }));
        assert_eq!(mine["clarity"].as_f64(), Some(35.0), "Clarity is not one of Auto's sliders: {mine}");
        assert_eq!(reply["skipped"], json!(["c:/shoot/a.jpg"]));
    }

    /// #977 (the masks): the user adds a mask while Auto Texture renders. Only the masks changed, so Auto is applied, his mask is kept, and Auto
    /// Texture's mask is added once.
    #[test]
    fn a_mask_the_user_adds_while_auto_runs_is_still_there_afterwards_and_auto_is_applied() {
        let mask = json!({ "id": "mine", "name": "Mine", "components": [{ "op": "add", "kind": "radial", "cx": 50.0, "cy": 50.0, "rx": 20.0, "ry": 20.0 }] });
        let (mine, _, reply) = auto_run_with_a_mid_run_edit(json!({ "masks": [mask] }));
        assert_eq!(reply["skipped"], json!([]), "nothing skipped: {reply} / {mine}");
        let ids: Vec<&str> = mine["masks"].as_array().map(|a| a.iter().filter_map(|m| m["id"].as_str()).collect()).unwrap_or_default();
        assert!(ids.contains(&"mine"), "the user's mask is kept: {ids:?}");
        assert_eq!(ids.iter().filter(|i| **i == "auto-texture").count(), 1, "and Auto Texture's mask is added once: {ids:?}");
        assert!(mine["exposure"].as_f64().is_some_and(|v| v != 0.0), "Auto's sliders are applied: {mine}");
        assert_eq!(reply["skipped"], json!([]), "nothing skipped: {reply}");
    }

    #[test]
    fn the_finish_line_says_what_was_applied_and_what_was_left_alone() {
        assert_eq!(finish_line(11, 9, 2), "Auto applied to 11 photos (Auto Texture on 9). Left 2 alone because you changed them while it ran.");
        assert_eq!(finish_line(1, 1, 1), "Auto applied to 1 photo (Auto Texture on 1). Left 1 alone because you changed it while it ran.");
        assert_eq!(finish_line(3, 0, 0), "Auto applied to 3 photos.");
    }

    /// #977 (the other tasks that solve first and write last: a look match, a vibe, the backdrop): the payload `make` builds from the photo list is
    /// sent as the task would send it, with the snapshot taken before the user's mid-run edit of the first photo. Returns what is stored for the first
    /// and second photo and the reply.
    fn task_payload_after_a_mid_run_edit(make: impl FnOnce(&[String]) -> Value, user_edit: Value) -> (Value, Value, Value) {
        let dir = std::env::temp_dir().join(format!("sl-task977-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap().0;
        let paths: Vec<String> = ["a", "b"].iter().map(|n| format!("c:/shoot/{n}.jpg")).collect();
        cat.photo_add(&paths.iter().map(|p| (p.clone(), 1)).collect::<Vec<_>>()).unwrap();
        let mut payload = make(&paths);
        payload["read"] = develop::snapshot_of(&cat, &paths);
        cat.develop_set(&paths[0], &user_edit.to_string()).unwrap();
        let msg = storylight_bus::Message::backend("develop.set", payload);
        let reply = crate::commands::execute(crate::commands::find("develop.set").unwrap(), &cat, storylight_bus::bus(), &msg).unwrap();
        let stored = |p: &str| serde_json::from_str::<Value>(&cat.develop_get(p).unwrap().unwrap().0).unwrap();
        let out = (stored(&paths[0]), stored(&paths[1]), reply);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    /// #977: a look match solves the Light and Colour sliders at its start and writes them at its end. A slider the user moves meanwhile is his.
    #[test]
    fn a_look_match_leaves_a_photo_the_user_changed_while_it_solved() {
        let (mine, other, reply) = task_payload_after_a_mid_run_edit(
            |paths| crate::commands::look_match::apply_payload("c:/shoot/from.jpg", paths.iter().map(|p| (p.clone(), json!({ "exposure": 0.4, "contrast": 12.0 }))).collect(), None, None),
            json!({ "exposure": 0.7 }),
        );
        assert_eq!(mine["exposure"].as_f64(), Some(0.7), "his Exposure stays: {mine}");
        assert_eq!(other["exposure"].as_f64().map(|v| (v - 0.4).abs() < 1e-3), Some(true), "the other photo got the look: {other}");
        assert_eq!(reply["skipped"], json!(["c:/shoot/a.jpg"]));
    }

    /// #977: a vibe task (the same door, per-photo solved values) leaves a photo the user changed meanwhile.
    #[test]
    fn a_vibe_task_leaves_a_photo_the_user_changed_while_it_solved() {
        let (mine, other, reply) = task_payload_after_a_mid_run_edit(
            |paths| json!({ "paths": paths, "settings": {}, "per_photo": paths.iter().map(|p| (p.clone(), json!({ "saturation": 20.0, "clarity": 10.0 }))).collect::<Map<String, Value>>(), "mode": "set", "vibe": "Moody" }),
            json!({ "clarity": 33 }),
        );
        assert_eq!(mine["clarity"].as_f64(), Some(33.0), "his Clarity stays: {mine}");
        assert_eq!(other["saturation"].as_f64(), Some(20.0), "the other photo got the vibe: {other}");
        assert_eq!(reply["skipped"], json!(["c:/shoot/a.jpg"]));
    }

    /// #977: the backdrop task's list of masks is the one it read during its loop; a mask the user adds before the write is kept, the backdrop's mask
    /// is added once, and a slider change skips the photo.
    #[test]
    fn a_backdrop_task_keeps_the_masks_the_user_added_meanwhile() {
        let mine_mask = json!({ "id": "mine", "name": "Mine", "components": [{ "op": "add", "kind": "radial", "cx": 50.0, "cy": 50.0, "rx": 20.0, "ry": 20.0 }] });
        let make = |paths: &[String]| {
            let ours = crate::commands::backdrop::mask_value("raster", 100.0);
            let per: Map<String, Value> = paths.iter().map(|p| (p.clone(), json!({ "masks": [ours.clone()] }))).collect();
            json!({ "paths": paths, "settings": {}, "per_photo": per, "mode": "set", "mask_id": crate::commands::backdrop::MASK_ID })
        };
        let (mine, _, reply) = task_payload_after_a_mid_run_edit(make, json!({ "masks": [mine_mask] }));
        let ids: Vec<&str> = mine["masks"].as_array().map(|a| a.iter().filter_map(|m| m["id"].as_str()).collect()).unwrap_or_default();
        assert!(ids.contains(&"mine") && ids.iter().filter(|i| **i == crate::commands::backdrop::MASK_ID).count() == 1, "his mask kept, the backdrop's added once: {ids:?}");
        assert_eq!(reply["skipped"], json!([]));
        let (slid, _, reply) = task_payload_after_a_mid_run_edit(make, json!({ "exposure": 0.5 }));
        assert!(slid["masks"].is_null() || slid["masks"].as_array().is_some_and(|m| m.is_empty()), "a photo whose sliders changed is left whole: {slid}");
        assert_eq!(reply["skipped"], json!(["c:/shoot/a.jpg"]));
    }

    /// #977: a payload with no snapshot (Auto on the spot, an import, a vibe, a paste) is applied exactly as before.
    #[test]
    fn a_payload_with_no_snapshot_is_applied_whole() {
        let dir = std::env::temp_dir().join(format!("sl-auto977n-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap().0;
        cat.photo_add(&[("c:/shoot/a.jpg".to_string(), 1)]).unwrap();
        cat.develop_set("c:/shoot/a.jpg", &json!({ "exposure": 0.7 }).to_string()).unwrap();
        let readings = vec![("c:/shoot/a.jpg".to_string(), -1.0f32)];
        let (payload, _) = plan(&["c:/shoot/a.jpg".to_string()], &readings, false, 100.0, &Parts::ALL, &Shots::new(), None, None);
        let msg = storylight_bus::Message::backend("develop.set", payload);
        crate::commands::execute(crate::commands::find("develop.set").unwrap(), &cat, storylight_bus::bus(), &msg).unwrap();
        let now: Value = serde_json::from_str(&cat.develop_get("c:/shoot/a.jpg").unwrap().unwrap().0).unwrap();
        assert_ne!(now["exposure"].as_f64(), Some(0.7), "Auto's value, as it always was: {now}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #794 S4: a photo that already has an edit keeps it; Auto on import goes only on the ones without.
    #[test]
    fn a_real_edit_is_an_edit_to_auto_on_import() {
        let dir = std::env::temp_dir().join(format!("sl-auto-emptied-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&dir.join("c.db"), None).unwrap();
        cat.develop_set("c:/shoot/b.cr3", r#"{"exposure":1.0}"#).unwrap();
        assert!(!has_stored_edit(&cat, "c:/shoot/a.cr3"), "no row");
        assert!(has_stored_edit(&cat, "c:/shoot/b.cr3"));
    }

    #[test]
    fn auto_on_import_leaves_a_photo_that_has_an_edit_alone() {
        let edited: std::collections::HashSet<&str> = ["b.cr3", "d.cr3"].into();
        let all: Vec<String> = ["a.cr3", "b.cr3", "c.cr3", "d.cr3"].iter().map(|s| s.to_string()).collect();
        assert_eq!(without_edits(all, |p| edited.contains(p)), vec!["a.cr3", "c.cr3"]);
        assert!(without_edits(Vec::new(), |_| false).is_empty());
        assert!(without_edits(vec!["x".into()], |_| true).is_empty(), "everything edited: nothing to do");
    }

    #[test]
    fn a_strength_scales_from_neutral_and_rounds_as_the_slider_does() {
        assert_eq!(applied("exposure", 0.8, 100.0), 0.8);
        assert_eq!(applied("exposure", 0.8, 50.0), 0.4);
        assert_eq!(applied("exposure", 0.37, 33.0), 0.12, "Exposure to the hundredth");
        assert_eq!(applied("contrast", 41.0, 50.0), 21.0, "20.5 rounds away from zero, a whole slider");
        assert_eq!(applied("highlights", -41.0, 50.0), -21.0);
        assert_eq!(applied("shadows", 30.0, 0.0), 0.0);
        assert!(applied("shadows", 0.0, 100.0).is_sign_positive(), "no negative zero");
        assert!(applied("blacks", -1.0, 10.0).is_sign_positive(), "-0.1 rounds to 0, not -0");
    }

    #[test]
    fn a_fresh_auto_is_not_edited_and_one_moved_slider_is() {
        assert!(!is_edited(&edit_with_auto(json!({}))), "a fresh Auto: float noise must not read as edited");
        assert!(is_edited(&edit_with_auto(json!({ "contrast": 41 }))));
        assert!(is_edited(&edit_with_auto(json!({ "saturation": 5 }))), "a slider Auto left at 0 counts too");
        let half = edit_with_auto(json!({ "exposure": 0.4, "contrast": 20, "highlights": -10, "vibrance": 15, "auto": { "proposed": { "exposure": 0.8, "contrast": 40, "highlights": -20, "vibrance": 30 }, "strength": 50 } }));
        assert!(!is_edited(&half), "at 50% the sliders are half the proposal");
        let none: crate::DevelopEdit = serde_json::from_value(json!({ "exposure": 0.8 })).unwrap();
        assert!(!is_edited(&none), "an edit with no proposal is not edited");
    }

    #[test]
    fn an_edit_stored_without_the_field_loads_and_the_field_is_no_edit() {
        let old: crate::DevelopEdit = serde_json::from_str(r#"{"exposure":0.5,"masks":[]}"#).expect("an edit from before #71 still reads (and so passes the #267 stash check, which uses this parse)");
        assert!(old.auto.is_none());
        let with = edit_with_auto(json!({}));
        let round: crate::DevelopEdit = serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(round.auto, with.auto, "the proposal survives a save and a load");
        // the proposal alone changes no picture: a photo with only a proposal is not "edited"
        let only: crate::DevelopEdit = serde_json::from_value(json!({ "auto": { "proposed": { "exposure": 0.8 }, "strength": 100 } })).unwrap();
        assert!(!develop::is_edited(&serde_json::to_string(&only).unwrap(), true));
    }

    #[test]
    fn auto_writes_its_proposal_with_the_sliders_and_the_run_reply_leaves_it_out() {
        let list = vec!["a.cr3".to_string(), "b.cr3".to_string()];
        let readings = vec![("a.cr3".to_string(), -1.0f32), ("b.cr3".to_string(), 0.5)];
        let (each, results) = plan(&list, &readings, false, 100.0, &Parts::ALL, &Shots::new(), None, None);
        let a = &each["per_photo"]["a.cr3"];
        assert_eq!(a["auto"]["strength"], json!(100.0));
        assert_eq!(a["auto"]["proposed"]["contrast"], a["contrast"], "the proposal is the values it put");
        assert_eq!(a["auto"]["proposed"].as_object().unwrap().len(), 8, "the eight sliders");
        assert!(a["auto"]["proposed"].get("temp").is_none(), "never white balance");
        assert!(results.iter().all(|r| r["settings"].get("auto").is_none()), "the answer lists sliders, not the proposal");
        let (pooled, _) = plan(&list, &readings, true, 100.0, &Parts::ALL, &Shots::new(), None, None);
        assert!(pooled["settings"]["auto"]["proposed"].is_object(), "a stack writes the same proposal to every frame");
    }

    #[test]
    fn a_stack_gets_the_middle_readings_values_and_single_photos_their_own() {
        let list = vec!["a.cr3".to_string(), "b.cr3".to_string(), "c.cr3".to_string()];
        let readings = vec![("a.cr3".to_string(), -1.0f32), ("b.cr3".to_string(), -0.5), ("c.cr3".to_string(), 2.0)];
        let (pooled, results) = plan(&list, &readings, true, 100.0, &Parts::ALL, &Shots::new(), None, None);
        assert!(pooled.get("per_photo").is_none());
        let expect = settings_of(-0.5, 100.0, &Parts::ALL, None);
        assert_eq!(pooled["settings"], Value::Object(expect.clone()));
        let sliders: Map<String, Value> = expect.iter().filter(|(k, _)| k.as_str() != "auto").map(|(k, v)| (k.clone(), v.clone())).collect();
        assert!(results.iter().all(|r| r["settings"] == Value::Object(sliders.clone())), "every frame of a stack shows the same values");
        let (each, _) = plan(&list, &readings, false, 100.0, &Parts::ALL, &Shots::new(), None, None);
        assert!(each.get("settings").is_none());
        assert_eq!(each["per_photo"]["a.cr3"], Value::Object(settings_of(-1.0, 100.0, &Parts::ALL, None)));
        assert_ne!(each["per_photo"]["a.cr3"], each["per_photo"]["c.cr3"]);
    }

    #[test]
    fn a_run_at_half_strength_puts_half_the_proposal_and_keeps_all_of_it() {
        let list = vec!["a.cr3".to_string()];
        let readings = vec![("a.cr3".to_string(), -1.0f32)];
        let (full, _) = plan(&list, &readings, false, 100.0, &Parts::ALL, &Shots::new(), None, None);
        let (half, results) = plan(&list, &readings, false, 50.0, &Parts::ALL, &Shots::new(), None, None);
        let (f, h) = (&full["per_photo"]["a.cr3"], &half["per_photo"]["a.cr3"]);
        assert_eq!(h["auto"]["strength"], json!(50.0));
        assert_eq!(h["auto"]["proposed"], f["auto"]["proposed"], "the kept proposal is the full one, so the strength can be raised later");
        for key in ["exposure", "contrast", "highlights", "shadows", "whites", "blacks", "vibrance", "saturation"] {
            assert_eq!(h[key].as_f64().unwrap(), applied(key, f[key].as_f64().unwrap(), 50.0), "{key}");
        }
        assert_eq!(results[0]["settings"]["contrast"], h["contrast"], "the answer lists what was put");
        let stored: crate::DevelopEdit = serde_json::from_value(h.clone()).unwrap();
        assert!(!is_edited(&stored), "a run at 50% is not 'edited'");
    }

    #[test]
    fn the_middle_of_an_even_count_is_their_mean() {
        assert_eq!(median(vec![1.0, 3.0]), 2.0);
        assert_eq!(median(vec![3.0, 1.0, 2.0]), 2.0);
    }

    /// #864: one row per photo, with the photo's own reading and the proposal it was given; a stack's proposal is the middle reading's.
    #[test]
    fn a_run_leaves_one_row_per_photo_with_its_own_reading_and_the_proposal_it_got() {
        let readings = vec![("a.cr3".to_string(), -1.0f32), ("b.cr3".to_string(), -0.5), ("c.cr3".to_string(), 2.0)];
        let none = std::collections::HashMap::new();
        let each = run_rows(&readings, false, 80.0, &Parts::ALL, &Shots::new(), "drawer", false, &none);
        assert_eq!(each.len(), 3);
        assert_eq!(each.iter().map(|r| r.reading).collect::<Vec<_>>(), vec![-1.0, -0.5, 2.0]);
        assert!(each.iter().all(|r| r.source == "drawer" && r.strength == 80.0 && r.texture.is_none() && r.auto_version == i64::from(storylight_pipeline::auto::VERSION)));
        let own: Value = serde_json::from_str(&each[0].proposal).unwrap();
        assert_eq!(own, json!(settings_of(-1.0, 80.0, &Parts::ALL, None)["auto"]["proposed"]), "the full proposal, not the strength's share of it");
        assert_ne!(each[0].proposal, each[2].proposal, "single photos have their own");
        let opts: Value = serde_json::from_str(&each[0].options).unwrap();
        assert_eq!(opts, json!({ "exposure": true, "tone": true, "colour": true, "wb": false, "texture": false, "pooled": false }));
        let stack = run_rows(&readings, true, 100.0, &Parts::ALL, &Shots::new(), "utilities", false, &none);
        assert_eq!(stack[0].proposal, stack[2].proposal, "a stack's frames all got the middle reading's values");
        assert_eq!(stack[0].proposal, run_rows(&[("x".to_string(), -0.5)], false, 100.0, &Parts::ALL, &Shots::new(), "x", false, &none)[0].proposal);
        assert_eq!(stack[2].reading, 2.0, "but each keeps what it measured");
    }

    #[test]
    fn the_texture_decision_is_kept_with_the_row_or_the_reason_it_skipped() {
        let readings = vec![("a.cr3".to_string(), 0.0f32), ("b.cr3".to_string(), 0.0)];
        let mut reports = std::collections::HashMap::new();
        reports.insert("a.cr3".to_string(), json!({ "mean": 0.4, "coverage": 0.3 }));
        reports.insert("b.cr3".to_string(), json!({ "skipped": "no model" }));
        let rows = run_rows(&readings, false, 100.0, &Parts::ALL, &Shots::new(), "tool", true, &reports);
        assert_eq!(serde_json::from_str::<Value>(rows[0].texture.as_deref().unwrap()).unwrap()["coverage"], json!(0.3));
        assert_eq!(serde_json::from_str::<Value>(rows[1].texture.as_deref().unwrap()).unwrap()["skipped"], json!("no model"));
        assert_eq!(serde_json::from_str::<Value>(&rows[0].options).unwrap()["texture"], json!(true));
    }

    /// #864: with the setting on a run is kept (and a second run adds, never overwrites); with it off nothing is written and what is stored stays.
    #[test]
    fn the_record_is_written_only_while_the_setting_is_on_and_what_is_stored_stays_when_it_goes_off() {
        let d = std::env::temp_dir().join(format!("sl-auto-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let readings = vec![("E:/x/a.cr3".to_string(), -0.4f32)];
        let rows = || run_rows(&readings, false, 100.0, &Parts::ALL, &Shots::new(), "button", false, &std::collections::HashMap::new());
        assert!(cat.settings().store_auto_training, "on by default");
        record(&cat, rows());
        record(&cat, rows());
        assert_eq!(cat.auto_runs_count().unwrap(), 2, "a re-run adds a row");
        let mut off = cat.settings();
        off.store_auto_training = false;
        cat.save_settings(&off).unwrap();
        record(&cat, rows());
        assert_eq!(cat.auto_runs_count().unwrap(), 2, "off: no new row, and the old ones stay");
        record(&cat, Vec::new());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_source_is_what_the_request_says_or_tool_for_claude_and_button_for_the_user() {
        assert_eq!(source_of(&json!({})), Ok("button"));
        assert_eq!(source_of(&json!({ "actor": "assistant" })), Ok("tool"));
        assert_eq!(source_of(&json!({ "source": "drawer" })), Ok("drawer"));
        assert_eq!(source_of(&json!({ "source": "utilities", "actor": "assistant" })), Ok("utilities"));
        assert!(source_of(&json!({ "source": "magic" })).is_err());
    }

    /// #864 slice 2: a part that is off leaves its sliders out of what is put, out of the proposal kept with the photo and out of the record, and the
    /// record says what the run had on; with no slider part on there is no proposal at all.
    #[test]
    fn a_part_that_is_off_is_left_out_of_the_sliders_the_proposal_and_the_record() {
        let tone_off = Parts { tone: false, ..Parts::ALL };
        let m = settings_of(-0.5, 100.0, &tone_off, None);
        for k in ["contrast", "highlights", "shadows", "whites", "blacks"] {
            assert!(!m.contains_key(k), "{k} is Tone's, which is off");
        }
        for k in ["exposure", "vibrance", "saturation"] {
            assert!(m.contains_key(k), "{k} stays");
        }
        assert_eq!(m["auto"]["proposed"].as_object().unwrap().len(), 3, "the proposal holds only what ran");
        let exposure_only = settings_of(-0.5, 100.0, &Parts { exposure: true, tone: false, colour: false, wb: false }, None);
        assert_eq!(exposure_only.keys().cloned().collect::<std::collections::BTreeSet<_>>(), ["auto".to_string(), "exposure".to_string()].into());
        let none = settings_of(-0.5, 100.0, &Parts { exposure: false, tone: false, colour: false, wb: false }, None);
        assert!(none.is_empty(), "nothing on: no sliders and no proposal (a Texture-only run leaves the photo's Auto alone)");
        let readings = vec![("a.cr3".to_string(), -0.5f32)];
        let (each, results) = plan(&["a.cr3".to_string()], &readings, false, 100.0, &tone_off, &Shots::new(), None, None);
        assert!(each["per_photo"]["a.cr3"].get("contrast").is_none() && each["per_photo"]["a.cr3"].get("exposure").is_some());
        assert!(results[0]["settings"].get("contrast").is_none());
        let rows = run_rows(&readings, false, 100.0, &tone_off, &Shots::new(), "button", false, &std::collections::HashMap::new());
        assert_eq!(serde_json::from_str::<Value>(&rows[0].options).unwrap(), json!({ "exposure": true, "tone": false, "colour": true, "wb": false, "texture": false, "pooled": false }), "the options as they were, not inferred");
        assert_eq!(serde_json::from_str::<Value>(&rows[0].proposal).unwrap().as_object().unwrap().len(), 3);
        let stored: crate::DevelopEdit = serde_json::from_value(json!({ "exposure": -0.2, "contrast": 30, "auto": { "proposed": m["auto"]["proposed"].clone(), "strength": 100 } })).unwrap();
        assert!(is_edited(&stored), "exposure differs from the proposal, which is all it checks: and Tone, which was not run, never counts");
    }

    #[test]
    fn the_parts_of_a_request_default_to_all_on_and_refuse_a_wrong_shape() {
        assert_eq!(Parts::of(&json!({}), false), Ok(Parts::ALL));
        assert_eq!(Parts::of(&json!({ "parts": { "tone": false } }), false), Ok(Parts { tone: false, ..Parts::ALL }));
        assert_eq!(Parts::of(&json!({ "parts": { "exposure": null } }), false), Ok(Parts::ALL), "a part not named is on");
        assert!(Parts::of(&json!({ "parts": 3 }), false).is_err());
        assert!(Parts::of(&json!({ "parts": { "tone": "no" } }), false).is_err());
        // #1069: White balance is the setting's, not the request's: on with the setting, and a `parts.wb` in an old request is not read either way
        assert_eq!(Parts::of(&json!({}), true), Ok(Parts { wb: true, ..Parts::ALL }));
        assert_eq!(Parts::of(&json!({ "parts": { "wb": false } }), true), Ok(Parts { wb: true, ..Parts::ALL }), "the old request's wb is ignored");
        assert_eq!(Parts::of(&json!({ "parts": { "wb": true } }), false), Ok(Parts::ALL), "...in both directions");
        assert_eq!(Parts::of(&json!({ "texture_only": true }), true), Ok(Parts { exposure: false, tone: false, colour: false, wb: false }), "#1132: the pass after the download moves nothing");
        assert!(!Parts { exposure: false, tone: false, colour: false, wb: false }.any());
        assert!(Parts { exposure: false, tone: false, colour: false, wb: true }.any(), "White balance alone is a run");
    }

    #[test]
    fn auto_never_writes_white_balance() {
        let m = settings_of(0.3, 100.0, &Parts::ALL, None);
        assert!(!m.contains_key("temp") && !m.contains_key("tint"));
        assert!(m.contains_key("vibrance") && m.contains_key("saturation") && m.contains_key("exposure"));
    }

    /// #1069: a frame with both lights, and White balance on: Temp goes to the blend's target and Tint to 0; the proposal keeps the full-strength Temp and the lights.
    #[test]
    fn a_frame_with_both_lights_gets_the_blend_and_the_proposal_names_it() {
        let wb = Parts { wb: true, ..Parts::ALL };
        let l = Lights { shot_k: 4003.0, grey_k: 3500.0 };
        let t = storylight_pipeline::auto::wb_target(l.shot_k, l.grey_k).unwrap();
        let m = settings_of(-2.0, 100.0, &wb, Some(l));
        let full = storylight_pipeline::auto::wb_temp(4003.0, t.target_k, 100.0);
        assert!(full < 0.0, "a grey world warmer than the 4003 K as shot pulls it warmer: the correction cools, Temp goes negative ({full})");
        assert_eq!(m["temp"], json!(full));
        assert_eq!(m["tint"], json!(0.0));
        assert_eq!(m["auto"]["proposed"]["temp"], json!(full));
        assert_eq!(m["auto"]["proposed"]["tint"], json!(0.0));
        assert_eq!(m["auto"]["wb"], wb_record(l, t, full));
        assert_eq!(m["auto"]["wb"]["clamped"], json!(false));
        assert_eq!(m["auto"]["proposed"].as_object().unwrap().len(), 10, "the eight sliders and Temp and Tint");
        // half the strength: half the way in mired (the Temp scales about linearly), the proposal still the full one
        let half = settings_of(-2.0, 50.0, &wb, Some(l));
        let t50 = half["temp"].as_f64().unwrap();
        assert!(t50.abs() < full.abs() && t50.abs() > 0.0, "{t50} vs {full}");
        assert_eq!(half["auto"]["proposed"]["temp"], json!(full), "the proposal is at full strength");
        assert_eq!(half["auto"]["wb"]["temp"], json!(t50), "the Temp put at this strength");
    }

    /// #1069: a bright, low-ISO frame is no longer left out (the gate is gone), and a frame whose camera or picture cannot tell its lights, or a setting that is off,
    /// leaves Temp and Tint alone.
    #[test]
    fn no_lights_or_the_setting_off_leaves_the_white_balance_alone() {
        let wb = Parts { wb: true, ..Parts::ALL };
        let none = settings_of(0.0, 100.0, &wb, None);
        assert!(!none.contains_key("temp") && !none.contains_key("tint"), "an unknown camera, or too few usable blocks: no move");
        assert!(none["auto"].get("wb").is_none() && none["auto"]["proposed"].get("temp").is_none());
        let bright = settings_of(1.2, 100.0, &wb, Some(Lights { shot_k: 5200.0, grey_k: 4700.0 }));
        assert!(bright.contains_key("temp"), "a bright frame at a low ISO gets the move too: there is no gate");
        let off = settings_of(-2.0, 100.0, &Parts::ALL, Some(Lights { shot_k: 4003.0, grey_k: 3500.0 }));
        assert!(!off.contains_key("temp") && !off.contains_key("tint"), "the setting is off: even a frame with lights keeps its own");
        assert!(off["auto"].get("wb").is_none());
        let nonsense = settings_of(-2.0, 100.0, &wb, Some(Lights { shot_k: f32::NAN, grey_k: 3500.0 }));
        assert!(!nonsense.contains_key("temp"), "a light that is not a number is no move");
    }

    /// #1069: when the 60 mired limit holds a move, the proposal and the run's record say so, and the Temp is the limit's, not the blend's.
    #[test]
    fn a_clamp_hit_is_recorded_in_the_proposal_and_the_run_row() {
        let wb = Parts { wb: true, ..Parts::ALL };
        let l = Lights { shot_k: 5000.0, grey_k: 2500.0 };
        let m = settings_of(-2.0, 100.0, &wb, Some(l));
        assert_eq!(m["auto"]["wb"]["clamped"], json!(true));
        let held = m["auto"]["wb"]["target_k"].as_f64().unwrap();
        assert!((1.0e6 / held - 260.0).abs() < 0.1, "held at 60 mired warmer than as shot: {held}");
        assert!(m["auto"]["wb"]["asked_k"].as_f64().unwrap() < held, "the blend asked for a warmer light than the limit allowed");
        let mut shots = Shots::new();
        shots.insert("a.cr3".into(), l);
        let rows = run_rows(&[("a.cr3".to_string(), -2.0f32)], false, 100.0, &wb, &shots, "button", false, &std::collections::HashMap::new());
        let rec: Value = serde_json::from_str(&rows[0].proposal).unwrap();
        assert_eq!((rec["clamped"].clone(), rec["grey_k"].clone()), (json!(true), json!(2500.0)));
        assert_eq!(rows[0].auto_version, 3);
    }

    /// #1069: a record from #739 (no target) still scales its strength: the light it went to was a quarter of the way in mired to 3200 K.
    #[test]
    fn an_old_record_scales_to_the_light_the_old_pull_went_to() {
        let old: crate::AutoWb = serde_json::from_value(json!({ "shot_k": 4003.0, "temp": -12.0 })).unwrap();
        let t = old.target_k();
        let want = 1.0e6 / (1.0e6 / 4003.0 + 0.25 * (1.0e6 / 3200.0 - 1.0e6 / 4003.0));
        assert!((t - want as f32).abs() < 1.0, "{t} vs {want}");
        let new: crate::AutoWb = serde_json::from_value(json!({ "shot_k": 4003.0, "target_k": 3700.0, "temp": -12.0 })).unwrap();
        assert_eq!(new.target_k(), 3700.0, "a record with a target uses it");
    }

    /// #739: White balance alone is a run (no slider part on): Temp and Tint and a proposal that holds only them.
    #[test]
    fn white_balance_alone_is_a_run_with_a_proposal_of_temp_and_tint() {
        let only = Parts { exposure: false, tone: false, colour: false, wb: true };
        let m = settings_of(-2.0, 100.0, &only, Some(Lights { shot_k: 4003.0, grey_k: 3500.0 }));
        let keys: std::collections::BTreeSet<&str> = m.keys().map(String::as_str).collect();
        assert_eq!(keys, ["auto", "temp", "tint"].into());
        assert_eq!(m["auto"]["proposed"].as_object().unwrap().len(), 2);
        let none = settings_of(-2.0, 100.0, &only, None);
        assert!(none.is_empty(), "White balance alone on a frame with no lights changes nothing");
    }

    /// #739: Temp and Tint are compared with what Auto WB put, not scaled from neutral like the eight sliders; the strength slider moves them only while they are.
    #[test]
    fn the_edited_check_and_the_strength_follow_the_white_balance_auto_put() {
        let wb = crate::AutoWb { shot_k: 4003.0, temp: -12.0, ..Default::default() };
        assert!(wb_untouched(-12.0, 0.0, &wb) && wb_untouched(-11.7, 0.2, &wb), "what Auto put, within a hair");
        assert!(!wb_untouched(-3.0, 0.0, &wb), "Temp moved by hand");
        assert!(!wb_untouched(-12.0, 6.0, &wb), "Tint moved by hand");
        let mut e = edit_with_auto(json!({ "temp": -12, "tint": 0 }));
        e.auto.as_mut().unwrap().proposed.insert("temp".into(), -12.0);
        e.auto.as_mut().unwrap().proposed.insert("tint".into(), 0.0);
        e.auto.as_mut().unwrap().wb = Some(wb.clone());
        assert!(!is_edited(&e), "Temp as Auto put it, Tint 0, the eight as proposed");
        let mut moved = e.clone();
        moved.temp = -3.0;
        assert!(is_edited(&moved), "a hand moved Temp");
        let mut tinted = e.clone();
        tinted.tint = 6.0;
        assert!(is_edited(&tinted));
        let mut own = edit_with_auto(json!({ "temp": 25 }));
        own.auto.as_mut().unwrap().wb = None;
        assert!(!is_edited(&own), "no White balance in the proposal: the user's own Temp is not Auto's business");
    }

    /// #739: a stack's frames the gate took each get the pull from the middle light of the gated frames; the others are not touched; the record names the light.
    #[test]
    fn a_stack_pulls_its_gated_frames_to_one_light_and_leaves_the_rest() {
        let list = vec!["a.cr3".to_string(), "b.cr3".to_string(), "c.cr3".to_string()];
        let readings = vec![("a.cr3".to_string(), -2.0f32), ("b.cr3".to_string(), -2.1), ("c.cr3".to_string(), 0.5)];
        let mut shots = Shots::new();
        shots.insert("a.cr3".into(), Lights { shot_k: 4000.0, grey_k: 3500.0 });
        shots.insert("b.cr3".into(), Lights { shot_k: 4100.0, grey_k: 3600.0 });
        let wb = Parts { wb: true, ..Parts::ALL };
        let (payload, results) = plan(&list, &readings, true, 100.0, &wb, &shots, None, None);
        let per = payload["per_photo"].as_object().unwrap();
        assert!(per.contains_key("a.cr3") && per.contains_key("b.cr3") && !per.contains_key("c.cr3"), "only the gated frames");
        assert_eq!(per["a.cr3"]["temp"], per["b.cr3"]["temp"], "one light for the burst: the middle of the gated frames' own");
        assert!(payload["settings"].get("temp").is_none(), "the shared sliders carry no White balance");
        assert!(results[0]["settings"].get("temp").is_some() && results[2]["settings"].get("temp").is_none());
        let rows = run_rows(&readings, true, 100.0, &wb, &shots, "button", false, &std::collections::HashMap::new());
        assert!(serde_json::from_str::<Value>(&rows[0].proposal).unwrap().get("shot_k").is_some(), "the record names the light it pulled from");
        assert!(serde_json::from_str::<Value>(&rows[2].proposal).unwrap().get("shot_k").is_none());
        assert_eq!(serde_json::from_str::<Value>(&rows[0].options).unwrap()["wb"], json!(true));
        let (alone, _) = plan(&list, &readings, true, 100.0, &Parts::ALL, &shots, None, None);
        assert!(alone.get("per_photo").is_none(), "with the box off nothing is per photo");
    }
    /// #1025: Auto on up to 3 photos reads them on its own thread, off the command lane. While a slow read runs (a 2 s stub), a flag is answered at once (under
    /// 100 ms) and a photo the user changed meanwhile is left as it is and the other one gets Auto's work.
    #[test]
    fn a_flag_is_answered_while_auto_reads() {
        use crate::commands::init_on;
        use storylight_bus::Message;
        assert!(crate::commands::list::OFF_LANE.contains(&"develop.auto.run"), "Auto's read is off the lane");
        let d = std::env::temp_dir().join(format!("sl-auto1025-a-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let paths: Vec<String> = ["a", "b"].iter().map(|n| format!("c:/lane1025/{n}.cr3")).collect();
        cat.photo_add(&paths.iter().map(|p| (p.clone(), 1)).collect::<Vec<_>>()).unwrap();
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = init_on(bus, cat.clone());
        let wait = std::time::Duration::from_secs(20);
        let list = paths.clone();
        let run = std::thread::spawn(move || bus.call(Message::backend("develop.auto.run", json!({ "paths": list, "texture": false })), std::time::Duration::from_secs(30)));
        std::thread::sleep(std::time::Duration::from_millis(300)); // the read is under way
        // the fastest of 3 presses (FPA 4259): a neighbour's build can only make a press slower, and a flag stuck behind Auto's 2 s read fails all three
        let mut press = 0;
        let waited = crate::commands::hold_time_min_of(3, || {
            press += 1;
            let flag = if press % 2 == 1 { "pick" } else { "reject" }; // each press changes the flag, so each is a real write
            let r = bus.call(Message::backend("photo.flag.set", json!({ "paths": [paths[1]], "flag": flag })), wait).unwrap();
            assert_eq!(r["count"], 1);
        });
        assert!(waited < std::time::Duration::from_millis(100), "the flag waited for Auto's read: {waited:?}");
        assert!(!run.is_finished(), "Auto was still reading when the flag was answered");
        cat.develop_set(&paths[0], &json!({ "exposure": 0.7 }).to_string()).unwrap(); // the user's edit meanwhile
        let reply = run.join().unwrap().unwrap();
        assert_eq!(reply["skipped"], json!([paths[0]]), "the photo the user changed is left as it is: {reply}");
        let stored = |p: &str| serde_json::from_str::<Value>(&cat.develop_get(p).unwrap().unwrap().0).unwrap();
        assert_eq!(stored(&paths[0])["exposure"].as_f64(), Some(0.7));
        assert_ne!(stored(&paths[1])["exposure"].as_f64().unwrap_or(0.0), 0.0, "the other photo got Auto's work");
        assert_eq!(reply["auto"], json!(true));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #1132: without the region model Auto's sliders go on at once, the answer says what is coming, and one Auto Texture pass for all the run's
    /// photos waits for the model (nothing is downloaded here).
    #[test]
    fn without_the_region_model_the_sliders_apply_at_once_and_texture_waits() {
        use crate::commands::init_on;
        use storylight_bus::Message;
        let d = std::env::temp_dir().join(format!("sl-auto1132-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let paths: Vec<String> = ["a", "b"].iter().map(|n| format!("c:/region1132/{n}.cr3")).collect();
        cat.photo_add(&paths.iter().map(|p| (p.clone(), 1)).collect::<Vec<_>>()).unwrap();
        let _missing = crate::region_model::pretend::missing_under("c:/region1132/");
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = init_on(bus, cat.clone());
        let reply = bus.call(Message::backend("develop.auto.run", json!({ "paths": paths })), std::time::Duration::from_secs(30)).unwrap();
        assert_eq!(reply["getting"], json!("Downloading what this needs (39 MB)…"), "{reply}");
        assert!(reply.get("task").is_none(), "no render to wait for: {reply}");
        for p in &paths {
            let stored: Value = serde_json::from_str(&cat.develop_get(p).unwrap().unwrap().0).unwrap();
            assert_ne!(stored["exposure"].as_f64().unwrap_or(0.0), 0.0, "the sliders are on: {stored}");
        }
        assert_eq!(crate::region_model::pretend::waiting(), 1, "one Auto Texture pass waits, not one a photo");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #1143: a catalog with `names` under `dir`, on its own bus and lane. Under `c:/region1132/` a read is pretend; anywhere else a decode of these files would fail, so a
    /// run that answers there read nothing.
    fn raw_only_setup(tag: &str, dir: &str, names: &[&str]) -> (std::path::PathBuf, std::sync::Arc<storylight_catalog::Catalog>, &'static storylight_bus::Bus, Vec<storylight_bus::Receiver>, Vec<String>) {
        let d = std::env::temp_dir().join(format!("sl-auto1143-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let paths: Vec<String> = names.iter().map(|n| format!("{dir}{n}")).collect();
        cat.photo_add(&paths.iter().map(|p| (p.clone(), 1)).collect::<Vec<_>>()).unwrap();
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let lane = crate::commands::init_on(bus, cat.clone());
        (d, cat, bus, lane, paths)
    }

    fn auto_call(bus: &storylight_bus::Bus, payload: Value) -> Value {
        bus.call(storylight_bus::Message::backend("develop.auto.run", payload), std::time::Duration::from_secs(30)).unwrap()
    }

    #[test]
    fn auto_does_the_raws_of_a_mixed_run_and_says_what_it_left() {
        let (d, cat, bus, _lane, p) = raw_only_setup("mixed", "c:/region1132/mixed/", &["a.cr3", "b.JPG", "c.dng", "d.tif", "e.png"]);
        let reply = auto_call(bus, json!({ "paths": p, "texture": false }));
        assert_eq!(reply["not_raw"], json!([p[1], p[3], p[4]]), "{reply}");
        assert_eq!(reply["line"], json!("Auto applied to 2 photos. 3 left alone: not raw."), "{reply}");
        for i in [1, 3, 4] {
            assert!(cat.develop_get(&p[i]).unwrap().is_none(), "{} was changed", p[i]);
        }
        for i in [0, 2] {
            assert!(cat.develop_get(&p[i]).unwrap().is_some(), "{} got Auto", p[i]);
        }
        assert_eq!(cat.auto_runs_count().unwrap(), 2, "no run is stored for a photo left alone");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn auto_on_finished_files_alone_changes_nothing_and_reads_nothing() {
        let (d, cat, bus, _lane, p) = raw_only_setup("none", "c:/raw1143/", &["a.jpg", "b.tiff"]);
        for extra in [json!({}), json!({ "texture": false }), json!({ "pooled": true }), json!({ "dry_run": true }), json!({ "source": "drawer", "strength": 50 })] {
            let mut payload = json!({ "paths": p });
            payload.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let reply = auto_call(bus, payload);
            assert_eq!(reply["line"], json!("Nothing changed: Auto is for raw photos."), "{reply}");
            assert_eq!(reply["not_raw"], json!(p), "{reply}");
            assert_eq!(reply["photos"], json!(0), "{reply}");
            assert!(reply.get("task").is_none(), "{reply}");
        }
        assert!(p.iter().all(|p| cat.develop_get(p).unwrap().is_none()));
        assert_eq!(cat.auto_runs_count().unwrap(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_stack_of_both_shares_values_among_its_raws_only() {
        let (d, cat, bus, _lane, p) = raw_only_setup("pooled", "c:/region1132/pooled/", &["a.cr3", "b.jpg", "c.cr3"]);
        let reply = auto_call(bus, json!({ "paths": p, "pooled": true, "texture": false }));
        assert_eq!(reply["results"].as_array().unwrap().len(), 2, "{reply}");
        assert_eq!(cat.develop_get(&p[0]).unwrap().unwrap().0, cat.develop_get(&p[2]).unwrap().unwrap().0);
        assert!(cat.develop_get(&p[1]).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_auto_already_on_a_jpeg_stays_and_its_strength_still_moves() {
        let (d, cat, bus, _lane, p) = raw_only_setup("old", "c:/raw1143/old/", &["a.jpg"]);
        cat.develop_set(&p[0], &json!({ "exposure": 0.8, "auto": { "proposed": { "exposure": 0.8 }, "strength": 100 } }).to_string()).unwrap();
        let before = cat.develop_get(&p[0]).unwrap().unwrap().0;
        auto_call(bus, json!({ "paths": p }));
        assert_eq!(cat.develop_get(&p[0]).unwrap().unwrap().0, before);
        bus.call(storylight_bus::Message::backend("develop.auto.strength.set", json!({ "paths": p, "strength": 50 })), std::time::Duration::from_secs(30)).unwrap();
        let now: Value = serde_json::from_str(&cat.develop_get(&p[0]).unwrap().unwrap().0).unwrap();
        assert!((now["exposure"].as_f64().unwrap() - 0.4).abs() < 1e-6, "{now}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn auto_on_import_leaves_finished_files_alone() {
        let (d, cat, _bus, _lane, p) = raw_only_setup("import", "c:/raw1143/import/", &["a.jpg", "b.png"]);
        let got = apply_to_import_on(&cat, "Trip", p.clone(), true, true, &CancelFlag::default(), &mut |_| {}).unwrap();
        assert_eq!(got, Imported { applied: 0, skipped: 0, not_raw: 2 });
        assert_eq!(got.line(), "Nothing changed: Auto is for raw photos.");
        assert_eq!(Imported { applied: 8, skipped: 0, not_raw: 3 }.line(), "Auto color applied to 8 photos. 3 left alone: not raw.");
        assert_eq!(Imported { applied: 8, skipped: 0, not_raw: 0 }.line(), "Auto color applied to 8 photos");
        assert!(p.iter().all(|p| cat.develop_get(p).unwrap().is_none()));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #1025: two Autos on the same photo, back to back, never interleave: the second starts when the first has landed (its snapshot is taken after), so
    /// neither is skipped and the replies arrive in the order sent.
    #[test]
    fn two_autos_on_the_same_photo_run_one_after_the_other() {
        use storylight_bus::Message;
        let d = std::env::temp_dir().join(format!("sl-auto1025-b-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let path = "c:/lane1025/a.cr3".to_string();
        cat.photo_add(&[(path.clone(), 1)]).unwrap();
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = crate::commands::init_on(bus, cat.clone());
        let send = |paths: Vec<String>| bus.request_with_reply(Message::backend("develop.auto.run", json!({ "paths": paths, "texture": false }))).unwrap();
        let (first, second) = (send(vec![path.clone()]), send(vec![path.clone()]));
        let w = std::time::Duration::from_secs(30);
        let t = std::time::Instant::now();
        let one = first.wait(w).unwrap();
        let one_at = t.elapsed();
        let two = second.wait(w).unwrap();
        assert!(t.elapsed() >= one_at + std::time::Duration::from_millis(1500), "the second read began after the first landed: {one_at:?} / {:?}", t.elapsed());
        assert_eq!(develop::skipped_of(&one), Vec::<String>::new(), "{one}");
        assert_eq!(develop::skipped_of(&two), Vec::<String>::new(), "the second saw the first's work in its snapshot: {two}");
        // the run's record (a log, exempt from the commands' one entry by the Tech Lead's ruling) is written once per run, off the lane
        assert_eq!(cat.auto_runs_count().unwrap(), 2, "each run left its row");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #1141: the undo held behind an Auto takes that Auto back. Develop's Ctrl+Z asks for the photo's own history; Auto records in the library's.
    #[test]
    fn develops_undo_after_a_real_auto_takes_it_back_and_redo_returns() {
        use storylight_bus::Message;
        let d = std::env::temp_dir().join(format!("sl-auto1141-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let path = "c:/lane1025/undo.cr3".to_string();
        cat.photo_add(&[(path.clone(), 1)]).unwrap();
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = crate::commands::init_on(bus, cat.clone());
        let wait = std::time::Duration::from_secs(30);
        let exposure = || cat.develop_get(&path).unwrap().map_or(0.0, |(j, _)| serde_json::from_str::<Value>(&j).unwrap()["exposure"].as_f64().unwrap_or(0.0));
        bus.call(Message::backend("develop.auto.run", json!({ "paths": [path], "texture": false })), wait).unwrap();
        let auto = exposure();
        assert_ne!(auto, 0.0, "Auto moved the exposure");
        let undone = bus.call(Message::backend("history.undo", json!({ "image": path })), wait).unwrap();
        assert_eq!(undone["status"], json!("applied"), "{undone}");
        assert_eq!(exposure(), 0.0, "Auto is taken back");
        let redone = bus.call(Message::backend("history.redo", json!({ "image": path })), wait).unwrap();
        assert_eq!(redone["status"], json!("applied"), "{redone}");
        assert_eq!(exposure(), auto);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #1025: Auto's step on the lane is the one write, not the read: the fastest of 5 applies of a run's payload (the snapshot taken, the plan made, no photo
    /// decoded) holds the lane under 50 ms (FPA 4259: the fastest of 5, so a neighbour's build cannot fail it and a decode or a file read on the step would).
    #[test]
    fn autos_step_on_the_lane_is_the_write_alone() {
        let d = std::env::temp_dir().join(format!("sl-auto1025-c-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let paths: Vec<String> = ["a", "b", "c"].iter().map(|n| format!("c:/shoot/{n}.cr3")).collect();
        cat.photo_add(&paths.iter().map(|p| (p.clone(), 1)).collect::<Vec<_>>()).unwrap();
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = crate::commands::init_on(bus, cat.clone());
        let readings: Vec<(String, f32)> = paths.iter().zip([-1.0f32, 0.2, 0.9]).map(|(p, s)| (p.clone(), s)).collect();
        let (payload, _) = plan(&paths, &readings, false, 100.0, &Parts::ALL, &Shots::new(), None, None);
        let held = crate::commands::hold_time_min_of(5, || {
            let mut p = payload.clone();
            p["read"] = develop::snapshot_of(&cat, &paths);
            bus.call(storylight_bus::Message::backend(develop::TOPIC, p), std::time::Duration::from_secs(20)).unwrap()
        });
        eprintln!("Auto's apply step held the lane for {held:?} (fastest of 5)");
        assert!(held < std::time::Duration::from_millis(50), "{held:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

}
