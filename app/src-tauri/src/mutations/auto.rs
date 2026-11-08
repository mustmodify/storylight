//! Auto (#71): put Lightroom-like Light and Colour sliders on photos, as ONE change in the library history.
//!
//! `develop.auto.run { paths, pooled?, strength?, dry_run?, actor? }` (`strength` is the percent of the proposal put on the sliders, 100 when left out; `dry_run` answers with the values per photo and writes nothing). Each photo is read once (`export::auto_reading`: its developed
//! picture with the lens correction and the white balance it has, the sliders Auto sets at zero) and
//! `pipeline::auto::values` turns the reading into Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Vibrance
//! and Saturation. White balance is never touched (its own button). With `pooled` (a stack) every photo gets the
//! values of the middle reading, so the frames of a burst do not flicker. More than [`SYNC_MAX`] photos run as a
//! task, as a preset that matches a look does.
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

/// The reading of every distinct path, all or nothing. `step` is told how many are done.
fn read_all(cat: &storylight_catalog::Catalog, list: &[String], cancel: &CancelFlag, step: &mut dyn FnMut(usize)) -> Result<Vec<(String, f32)>, String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for path in list {
        if !seen.insert(storylight_catalog::pathkey::canon(path)) {
            continue;
        }
        let stat = crate::export::auto_reading(cat, path, cancel).map_err(|f| match f {
            Failure::Cancelled => "cancelled".to_string(),
            Failure::Failed(e) => format!("Not applied: {path}: {e}"),
        })?;
        out.push((path.clone(), stat));
        step(out.len());
    }
    Ok(out)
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
}

impl Parts {
    pub const ALL: Parts = Parts { exposure: true, tone: true, colour: true };

    /// From the request's `parts` object; a part not named is on.
    fn of(p: &Value) -> Result<Parts, String> {
        let Some(o) = p.get("parts") else { return Ok(Parts::ALL) };
        let o = o.as_object().ok_or("parts is an object: { exposure, tone, colour } of booleans.")?;
        let on = |k: &str| match o.get(k) {
            None | Some(Value::Null) => Ok(true),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(format!("parts.{k} is true or false.")),
        };
        Ok(Parts { exposure: on("exposure")?, tone: on("tone")?, colour: on("colour")? })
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
        self.exposure || self.tone || self.colour
    }
}

fn settings_of(stat: f32, strength: f64, parts: &Parts) -> Map<String, Value> {
    let full: Map<String, Value> = storylight_pipeline::auto::values(stat).into_iter().filter(|(k, _)| parts.has(k)).map(|(k, v)| (k.to_string(), json!(v))).collect();
    // What Auto proposed, kept with the photo so its strength can be changed later (#71); the sliders get `strength` percent of it.
    let mut m: Map<String, Value> = full.iter().map(|(k, v)| (k.clone(), json!(applied(k, v.as_f64().unwrap_or(0.0), strength)))).collect();
    if !full.is_empty() {
        m.insert("auto".into(), proposal(&full, strength)); // no slider run: nothing to keep a proposal of
    }
    m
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
    auto.proposed.iter().any(|(k, p)| {
        let have = now.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        // the stored sliders are f32: compare after the same rounding
        (applied(k, have, 100.0) - applied(k, *p, auto.strength)).abs() > 1e-9
    })
}

/// The slider values `plan` puts on `path` (Auto's eight, at `strength`), for the render Auto Texture reads: the photo's own reading, or the middle one for a stack.
fn sliders_for(readings: &[(String, f32)], pooled: bool, strength: f64, parts: &Parts, path: &str) -> Map<String, Value> {
    let stat = if pooled { median(readings.iter().map(|(_, s)| *s).collect()) } else { readings.iter().find(|(p, _)| p == path).map_or(0.0, |(_, s)| *s) };
    settings_of(stat, strength, parts)
}

/// Auto Texture on each photo read: the masks each photo is to have, and what was decided for it (the numbers, or why it goes without). `store` false
/// (a dry run) leaves no raster in the catalog. `step` is told how many are done. `Err("cancelled")` when stopped.
fn texture_all(
    cat: &storylight_catalog::Catalog,
    readings: &[(String, f32)],
    pooled: bool,
    strength: f64,
    parts: &Parts,
    cancel: &CancelFlag,
    store: bool,
    step: &mut dyn FnMut(usize),
) -> Result<(Vec<(String, Vec<Value>)>, std::collections::HashMap<String, Value>), String> {
    let mut masks = Vec::new();
    let mut reports = std::collections::HashMap::new();
    for (i, (path, _)) in readings.iter().enumerate() {
        let sliders = sliders_for(readings, pooled, strength, parts, path);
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

/// The `develop.set` payload (develop::many) and the per-photo values for the reply.
fn plan(list: &[String], readings: &[(String, f32)], pooled: bool, strength: f64, parts: &Parts, actor: Option<&Value>, seq: Option<&Value>) -> (Value, Vec<Value>) {
    let mut payload = json!({ "paths": list, "mode": "set", "auto": true });
    let shared = settings_of(median(readings.iter().map(|(_, s)| *s).collect()), strength, parts);
    if pooled {
        payload["settings"] = Value::Object(shared.clone());
    } else {
        let per: Map<String, Value> = readings.iter().map(|(p, s)| (p.clone(), Value::Object(settings_of(*s, strength, parts)))).collect();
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
        .map(|(p, s)| json!({ "path": p, "reading": (f64::from(*s) * 100.0).round() / 100.0, "settings": shown(if pooled { shared.clone() } else { settings_of(*s, strength, parts) }) }))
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
fn run_rows(readings: &[(String, f32)], pooled: bool, strength: f64, parts: &Parts, source: &str, texture: bool, reports: &std::collections::HashMap<String, Value>) -> Vec<AutoRun> {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let middle = median(readings.iter().map(|(_, s)| *s).collect());
    readings
        .iter()
        .map(|(path, stat)| {
            let full = settings_of(if pooled { middle } else { *stat }, strength, parts);
            let proposed = full.get("auto").and_then(|a| a.get("proposed")).cloned().unwrap_or_else(|| json!({})); // only the parts that ran
            AutoRun {
                path: path.clone(),
                at,
                auto_version: i64::from(storylight_pipeline::auto::VERSION),
                source: source.to_string(),
                options: json!({ "exposure": parts.exposure, "tone": parts.tone, "colour": parts.colour, "texture": texture, "pooled": pooled }).to_string(),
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
fn without_edits(paths: Vec<String>, has_edit: impl Fn(&str) -> bool) -> Vec<String> {
    paths.into_iter().filter(|p| !has_edit(p)).collect()
}

/// Auto color correction for an import (#794 S4): read each photo (`tick(i)` is called before each, where the caller paces and
/// reports), then put the sliders on all of them as ONE change in the library history, "Auto on import: <name>, N photos", so one Undo
/// takes it off every photo and the history is not buried under one step per photo. A photo that has an edit by the time it is reached,
/// or again just before the change, is skipped: its edit wins. Returns how many got Auto and how many were skipped. The files are never
/// touched; Auto only sets the library's edit rows.
pub fn apply_to_import(name: &str, paths: Vec<String>, cancel: &CancelFlag, tick: &mut dyn FnMut(usize)) -> Result<(usize, usize), String> {
    let cat = crate::CATALOG.get().ok_or("the catalog is not ready")?;
    let has_edit = |p: &str| cat.develop_get(p).ok().flatten().is_some();
    let total = paths.len();
    let mut readings: Vec<(String, f32)> = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        tick(i);
        if cancel.is_set() {
            return Err("cancelled".into());
        }
        if has_edit(path) || !cat.photo_exists(path).unwrap_or(false) {
            continue;
        }
        match crate::export::auto_reading(cat, path, cancel) {
            Ok(stat) => readings.push((path.clone(), stat)),
            Err(Failure::Cancelled) => return Err("cancelled".into()),
            Err(Failure::Failed(_)) => {} // a photo Auto cannot read is left as it is
        }
    }
    // Look again right before the one change: an edit made while the readings ran wins as well.
    let keep: std::collections::HashSet<String> = without_edits(readings.iter().map(|(p, _)| p.clone()).collect(), has_edit).into_iter().collect();
    readings.retain(|(p, _)| keep.contains(p));
    if readings.is_empty() {
        return Ok((0, total));
    }
    let list: Vec<String> = readings.iter().map(|(p, _)| p.clone()).collect();
    let (mut payload, _) = plan(&list, &readings, false, 100.0, &Parts::ALL, Some(&json!("import")), None);
    payload["import"] = json!(name);
    storylight_bus::bus().call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(180))?;
    record(cat, run_rows(&readings, false, 100.0, &Parts::ALL, "import", false, &std::collections::HashMap::new()));
    Ok((readings.len(), total - readings.len()))
}

/// `develop.auto.run`.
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
    let distinct = list.iter().map(|x| storylight_catalog::pathkey::canon(x)).collect::<std::collections::HashSet<_>>().len();
    for path in &list {
        if !c.cat.photo_exists(path).map_err(|e| e.to_string())? {
            return Err(format!("Not applied: {path} is not in the catalog."));
        }
    }
    let dry = p.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let source = source_of(p)?;
    let parts = Parts::of(p)?;
    // Auto Texture (#749) is on unless the request says `texture: false` (2883). It renders at the working size, so a run with it is always a task
    let texture = p.get("texture").and_then(Value::as_bool).unwrap_or(true);
    if !parts.any() && !texture {
        return Err("Nothing chosen in Auto: turn on Exposure, Tone, Colour or Texture.".into());
    }
    if dry && distinct > SYNC_MAX {
        return Err(format!("A dry run covers at most {SYNC_MAX} photos; run it on fewer, or apply for real, which runs as a task."));
    }
    if distinct > SYNC_MAX || (texture && !dry) {
        let (actor, seq) = (p.get("actor").cloned(), p.get("seq").cloned());
        let spec = crate::tasks::Spec {
            kind: "auto",
            label: format!("Auto fix on {distinct} photos"),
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
            let readings = read_all(cat, &list, &cancel, &mut |n| crate::tasks::progress(task, n)).map_err(|e| {
                if e == "cancelled" { anyhow::Error::new(storylight_pipeline::Cancelled) } else { anyhow::anyhow!(e) }
            })?;
            let (mut payload, _) = plan(&list, &readings, pooled, strength, &parts, actor.as_ref(), seq.as_ref());
            let mut with_texture = 0;
            let mut decided = std::collections::HashMap::new();
            if texture {
                let done = readings.len();
                let (masks, reports) = texture_all(cat, &readings, pooled, strength, &parts, &cancel, true, &mut |n| crate::tasks::progress(task, done + n)).map_err(|e| {
                    if e == "cancelled" { anyhow::Error::new(storylight_pipeline::Cancelled) } else { anyhow::anyhow!(e) }
                })?;
                for (path, rep) in &reports {
                    if let Some(why) = rep.get("skipped") {
                        crate::applog::warn("auto-texture", &format!("{path}: {why}"));
                    }
                }
                with_texture = masks.len();
                add_masks(&mut payload, &masks);
                decided = reports;
            }
            storylight_bus::bus().call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(60)).map_err(anyhow::Error::msg)?;
            record(cat, run_rows(&readings, pooled, strength, &parts, source, texture, &decided));
            Ok(if texture { format!("Auto applied to {} photos, Auto Texture on {with_texture}", readings.len()) } else { format!("Auto applied to {} photos", readings.len()) })
        });
        return Ok(Run::Done(json!({ "task": task, "photos": distinct, "pooled": pooled })));
    }
    let readings = read_all(c.cat, &list, &CancelFlag::default(), &mut |_| {})?;
    let (payload, mut results) = plan(&list, &readings, pooled, strength, &parts, p.get("actor"), p.get("seq"));
    let rows = run_rows(&readings, pooled, strength, &parts, source, false, &std::collections::HashMap::new());
    if dry {
        if texture {
            // the same decisions, nothing stored: at most SYNC_MAX photos, each a render at the working size
            let (_, reports) = texture_all(c.cat, &readings, pooled, strength, &parts, &CancelFlag::default(), false, &mut |_| {})?;
            add_reports(&mut results, &reports);
        }
        return Ok(Run::Done(json!({ "dry_run": true, "photos": readings.len(), "pooled": pooled, "results": results })));
    }
    match develop::many(&payload)? {
        Run::Ops(mut change) => {
            let inner = change.reply;
            change.reply = Box::new(move |cat, done| {
                let mut reply = inner(cat, done)?;
                record(cat, rows);
                reply["auto"] = json!(true);
                reply["pooled"] = json!(pooled);
                reply["results"] = Value::Array(results);
                Ok(reply)
            });
            Ok(Run::Ops(change))
        }
        done => Ok(done),
    }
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
        if !c.cat.photo_exists(path).map_err(|e| e.to_string())? {
            return Err(format!("Not applied: {path} is not in the catalog."));
        }
        let stored = c.cat.develop_get(path).map_err(|e| e.to_string())?.and_then(|(j, _)| serde_json::from_str::<crate::DevelopEdit>(&j).ok());
        let Some(auto) = stored.and_then(|e| e.auto) else {
            return Err(format!("Not applied: {path} has no Auto to scale (run Auto on it first; Reset clears it)."));
        };
        let mut values: Map<String, Value> = auto.proposed.iter().map(|(k, v)| (k.clone(), json!(applied(k, *v, pct)))).collect();
        values.insert("auto".into(), json!({ "proposed": auto.proposed, "strength": pct }));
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
    use super::*;

    fn edit_with_auto(extra: Value) -> crate::DevelopEdit {
        let mut v = json!({ "exposure": 0.8, "contrast": 40, "highlights": -20, "vibrance": 30, "auto": { "proposed": { "exposure": 0.8, "contrast": 40, "highlights": -20, "shadows": 0, "whites": 0, "blacks": 0, "vibrance": 30, "saturation": 0 }, "strength": 100 } });
        for (k, x) in extra.as_object().cloned().unwrap_or_default() {
            v[k] = x;
        }
        serde_json::from_value(v).unwrap()
    }

    /// #794 S4: a photo that already has an edit keeps it; Auto on import goes only on the ones without.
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
        let (each, results) = plan(&list, &readings, false, 100.0, &Parts::ALL, None, None);
        let a = &each["per_photo"]["a.cr3"];
        assert_eq!(a["auto"]["strength"], json!(100.0));
        assert_eq!(a["auto"]["proposed"]["contrast"], a["contrast"], "the proposal is the values it put");
        assert_eq!(a["auto"]["proposed"].as_object().unwrap().len(), 8, "the eight sliders");
        assert!(a["auto"]["proposed"].get("temp").is_none(), "never white balance");
        assert!(results.iter().all(|r| r["settings"].get("auto").is_none()), "the answer lists sliders, not the proposal");
        let (pooled, _) = plan(&list, &readings, true, 100.0, &Parts::ALL, None, None);
        assert!(pooled["settings"]["auto"]["proposed"].is_object(), "a stack writes the same proposal to every frame");
    }

    #[test]
    fn a_stack_gets_the_middle_readings_values_and_single_photos_their_own() {
        let list = vec!["a.cr3".to_string(), "b.cr3".to_string(), "c.cr3".to_string()];
        let readings = vec![("a.cr3".to_string(), -1.0f32), ("b.cr3".to_string(), -0.5), ("c.cr3".to_string(), 2.0)];
        let (pooled, results) = plan(&list, &readings, true, 100.0, &Parts::ALL, None, None);
        assert!(pooled.get("per_photo").is_none());
        let expect = settings_of(-0.5, 100.0, &Parts::ALL);
        assert_eq!(pooled["settings"], Value::Object(expect.clone()));
        let sliders: Map<String, Value> = expect.iter().filter(|(k, _)| k.as_str() != "auto").map(|(k, v)| (k.clone(), v.clone())).collect();
        assert!(results.iter().all(|r| r["settings"] == Value::Object(sliders.clone())), "every frame of a stack shows the same values");
        let (each, _) = plan(&list, &readings, false, 100.0, &Parts::ALL, None, None);
        assert!(each.get("settings").is_none());
        assert_eq!(each["per_photo"]["a.cr3"], Value::Object(settings_of(-1.0, 100.0, &Parts::ALL)));
        assert_ne!(each["per_photo"]["a.cr3"], each["per_photo"]["c.cr3"]);
    }

    #[test]
    fn a_run_at_half_strength_puts_half_the_proposal_and_keeps_all_of_it() {
        let list = vec!["a.cr3".to_string()];
        let readings = vec![("a.cr3".to_string(), -1.0f32)];
        let (full, _) = plan(&list, &readings, false, 100.0, &Parts::ALL, None, None);
        let (half, results) = plan(&list, &readings, false, 50.0, &Parts::ALL, None, None);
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
        let each = run_rows(&readings, false, 80.0, &Parts::ALL, "drawer", false, &none);
        assert_eq!(each.len(), 3);
        assert_eq!(each.iter().map(|r| r.reading).collect::<Vec<_>>(), vec![-1.0, -0.5, 2.0]);
        assert!(each.iter().all(|r| r.source == "drawer" && r.strength == 80.0 && r.texture.is_none() && r.auto_version == i64::from(storylight_pipeline::auto::VERSION)));
        let own: Value = serde_json::from_str(&each[0].proposal).unwrap();
        assert_eq!(own, json!(settings_of(-1.0, 80.0, &Parts::ALL)["auto"]["proposed"]), "the full proposal, not the strength's share of it");
        assert_ne!(each[0].proposal, each[2].proposal, "single photos have their own");
        let opts: Value = serde_json::from_str(&each[0].options).unwrap();
        assert_eq!(opts, json!({ "exposure": true, "tone": true, "colour": true, "texture": false, "pooled": false }));
        let stack = run_rows(&readings, true, 100.0, &Parts::ALL, "utilities", false, &none);
        assert_eq!(stack[0].proposal, stack[2].proposal, "a stack's frames all got the middle reading's values");
        assert_eq!(stack[0].proposal, run_rows(&[("x".to_string(), -0.5)], false, 100.0, &Parts::ALL, "x", false, &none)[0].proposal);
        assert_eq!(stack[2].reading, 2.0, "but each keeps what it measured");
    }

    #[test]
    fn the_texture_decision_is_kept_with_the_row_or_the_reason_it_skipped() {
        let readings = vec![("a.cr3".to_string(), 0.0f32), ("b.cr3".to_string(), 0.0)];
        let mut reports = std::collections::HashMap::new();
        reports.insert("a.cr3".to_string(), json!({ "mean": 0.4, "coverage": 0.3 }));
        reports.insert("b.cr3".to_string(), json!({ "skipped": "no model" }));
        let rows = run_rows(&readings, false, 100.0, &Parts::ALL, "tool", true, &reports);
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
        let rows = || run_rows(&readings, false, 100.0, &Parts::ALL, "button", false, &std::collections::HashMap::new());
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
        let m = settings_of(-0.5, 100.0, &tone_off);
        for k in ["contrast", "highlights", "shadows", "whites", "blacks"] {
            assert!(!m.contains_key(k), "{k} is Tone's, which is off");
        }
        for k in ["exposure", "vibrance", "saturation"] {
            assert!(m.contains_key(k), "{k} stays");
        }
        assert_eq!(m["auto"]["proposed"].as_object().unwrap().len(), 3, "the proposal holds only what ran");
        let exposure_only = settings_of(-0.5, 100.0, &Parts { exposure: true, tone: false, colour: false });
        assert_eq!(exposure_only.keys().cloned().collect::<std::collections::BTreeSet<_>>(), ["auto".to_string(), "exposure".to_string()].into());
        let none = settings_of(-0.5, 100.0, &Parts { exposure: false, tone: false, colour: false });
        assert!(none.is_empty(), "nothing on: no sliders and no proposal (a Texture-only run leaves the photo's Auto alone)");
        let readings = vec![("a.cr3".to_string(), -0.5f32)];
        let (each, results) = plan(&["a.cr3".to_string()], &readings, false, 100.0, &tone_off, None, None);
        assert!(each["per_photo"]["a.cr3"].get("contrast").is_none() && each["per_photo"]["a.cr3"].get("exposure").is_some());
        assert!(results[0]["settings"].get("contrast").is_none());
        let rows = run_rows(&readings, false, 100.0, &tone_off, "button", false, &std::collections::HashMap::new());
        assert_eq!(serde_json::from_str::<Value>(&rows[0].options).unwrap(), json!({ "exposure": true, "tone": false, "colour": true, "texture": false, "pooled": false }), "the options as they were, not inferred");
        assert_eq!(serde_json::from_str::<Value>(&rows[0].proposal).unwrap().as_object().unwrap().len(), 3);
        let stored: crate::DevelopEdit = serde_json::from_value(json!({ "exposure": -0.2, "contrast": 30, "auto": { "proposed": m["auto"]["proposed"].clone(), "strength": 100 } })).unwrap();
        assert!(is_edited(&stored), "exposure differs from the proposal, which is all it checks: and Tone, which was not run, never counts");
    }

    #[test]
    fn the_parts_of_a_request_default_to_all_on_and_refuse_a_wrong_shape() {
        assert_eq!(Parts::of(&json!({})), Ok(Parts::ALL));
        assert_eq!(Parts::of(&json!({ "parts": { "tone": false } })), Ok(Parts { tone: false, ..Parts::ALL }));
        assert_eq!(Parts::of(&json!({ "parts": { "exposure": null } })), Ok(Parts::ALL), "a part not named is on");
        assert!(Parts::of(&json!({ "parts": 3 })).is_err());
        assert!(Parts::of(&json!({ "parts": { "tone": "no" } })).is_err());
        assert!(!Parts { exposure: false, tone: false, colour: false }.any());
    }

    #[test]
    fn auto_never_writes_white_balance() {
        let m = settings_of(0.3, 100.0, &Parts::ALL);
        assert!(!m.contains_key("temp") && !m.contains_key("tint"));
        assert!(m.contains_key("vibrance") && m.contains_key("saturation") && m.contains_key("exposure"));
    }
}
