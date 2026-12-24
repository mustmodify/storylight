//! Look like another picture (#685): [`RUN`] `{ from, paths, strength?, dry_run?, actor?, seq? }` measures the DEVELOPED
//! look of the photo `from` (its stored edit, as Develop shows it) and solves each of `paths` to that look, as ONE change in
//! the library history. The album agent's "Match Exposure" and "Match Colour" in one call.
//!
//! The targets are ABSOLUTE: the result should look like `from`, whatever light it was shot in. That is the difference
//! from a vibe (`vibe.rs`), which carries what an edit CHANGED and so judges each photo's light first. Only the Light
//! and Colour sliders are set (`look::solve`, the same solver); everything else on a target stays as it was.
//!
//! Strength 0-100 blends each solved slider from neutral. `dry_run` (at most [`SYNC_MAX`] photos) answers with the values and
//! writes nothing. Over [`SYNC_MAX`] photos the solving is a task (Tasks panel, Cancel), like a vibe's.
//!
//! Naming (naming.md): "look" is the measured picture (colour cast, chroma, tone); this is "match".

use serde_json::{json, Map, Value};

use storylight_pipeline::CancelFlag;

use super::develop;
use super::vibe::{solved_settings, MATCH_OK, SYNC_MAX};
use crate::commands::{Ctx, Run};
use crate::export::Failure;

pub const RUN: &str = "develop.look.run";

/// Which of a look's two groups to solve (#1095): both (default), "light" (Exposure, Contrast, Highlights, Shadows, Whites, Blacks; Temp, Tint,
/// Vibrance and Saturation stay) or "colour" (the reverse). Refused with the allowed words when it is anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Only {
    Both,
    Light,
    Colour,
}

impl Only {
    pub fn parse(v: Option<&Value>) -> Result<Only, String> {
        match v {
            None | Some(Value::Null) => Ok(Only::Both),
            Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "" | "both" => Ok(Only::Both),
                "light" => Ok(Only::Light),
                "colour" | "color" => Ok(Only::Colour),
                other => Err(format!("only is \"light\" or \"colour\" (or leave it out for both), not \"{other}\".")),
            },
            Some(_) => Err("only is \"light\" or \"colour\" (or leave it out for both).".into()),
        }
    }
    fn groups(self) -> Vec<String> {
        match self {
            Only::Both => vec!["light".to_string(), "colour".to_string()],
            Only::Light => vec!["light".to_string()],
            Only::Colour => vec!["colour".to_string()],
        }
    }
    fn solve(self) -> storylight_pipeline::look::Groups {
        match self {
            Only::Both => storylight_pipeline::look::Groups::ALL,
            Only::Light => storylight_pipeline::look::Groups::LIGHT,
            Only::Colour => storylight_pipeline::look::Groups::COLOUR,
        }
    }
    /// The words a result line adds.
    fn said(self) -> &'static str {
        match self {
            Only::Both => "",
            Only::Light => ", light only",
            Only::Colour => ", colour only",
        }
    }
}

/// The groups a look decides.
fn groups() -> Vec<String> {
    Only::Both.groups()
}

/// What a solve of many photos found.
struct Solves {
    /// `{ path: { setting: value } }`, the values to put on each photo.
    per: Map<String, Value>,
    /// Per photo: the values, the residual and whether it matched.
    results: Vec<Value>,
    /// How many could not fully match.
    weak: usize,
}

/// A photo's file name without its folder or extension, for a result line.
fn short_name(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

/// "Matched 18 to _T1A2661; 2 couldn't fully match".
pub fn line(n: usize, from: &str, weak: usize) -> String {
    let mut out = format!("matched {n} to {}", short_name(from));
    if weak > 0 {
        out.push_str(&format!("; {weak} couldn't fully match"));
    }
    out
}

/// Solve every distinct path of `list` (never `from` itself) to the look of `from`, all or nothing. `step` is told how many are done.
fn solve_all(cat: &storylight_catalog::Catalog, from: &str, list: &[String], strength: f32, only: Only, cancel: &CancelFlag, step: &mut dyn FnMut(usize)) -> Result<Solves, String> {
    #[cfg(test)]
    if list.first().is_some_and(|p| p.starts_with("c:/lane1025/")) {
        // a test's slow solve (#1025): two seconds, then a fixed value per photo; no decode
        std::thread::sleep(std::time::Duration::from_millis(2000));
        let others: Vec<&String> = list.iter().filter(|p| p.as_str() != from).collect();
        return Ok(Solves { per: others.iter().map(|p| (p.to_string(), json!({ "exposure": 0.5 }))).collect(), results: others.iter().map(|p| json!({ "path": p })).collect(), weak: 0 });
    }
    let fail = |path: &str, f: Failure| match f {
        Failure::Cancelled => "cancelled".to_string(),
        Failure::Failed(e) => format!("Not applied: {path}: {e}"),
    };
    let targets = crate::export::measure_look(cat, from, cancel, None).map_err(|f| fail(from, f))?;
    let groups = only.groups();
    // a whole match takes the source's art filter too (#1144); a light-only or colour-only one leaves each photo's alone
    let filter = (matches!(only, Only::Both) && strength > 0.0).then(|| super::vibe::scaled_filter(super::vibe::current_values(cat, from).get("art_filter"), strength));
    let mut seen = std::collections::HashSet::new();
    seen.insert(storylight_catalog::pathkey::canon(from));
    let mut out = Solves { per: Map::new(), results: Vec::new(), weak: 0 };
    for path in list {
        if !seen.insert(storylight_catalog::pathkey::canon(path)) {
            continue;
        }
        let solved = crate::export::solve_look(cat, path, cancel, &targets, only.solve()).map_err(|f| fail(path, f))?;
        let mut values = solved_settings(&solved, &groups, strength);
        if let Some(filter) = &filter {
            values.insert("art_filter".into(), filter.clone());
        }
        let matched = solved.residual <= MATCH_OK;
        out.weak += usize::from(!matched);
        out.results.push(json!({ "path": path, "settings": values, "residual": (solved.residual * 10.0).round() / 10.0, "matched": matched, "renders": solved.renders }));
        out.per.insert(path.clone(), Value::Object(values));
        step(out.results.len());
    }
    Ok(out)
}

/// The change that puts the solved values on the photos, as `develop::many` takes them.
pub(super) fn apply_payload(from: &str, per: Map<String, Value>, actor: Option<&Value>, seq: Option<&Value>) -> Value {
    let list: Vec<&String> = per.keys().collect();
    let mut payload = json!({ "paths": list, "settings": {}, "per_photo": per, "mode": "set", "vibe": format!("look of {}", short_name(from)) });
    if let Some(actor) = actor {
        payload["actor"] = actor.clone();
    }
    if let Some(seq) = seq {
        payload["seq"] = seq.clone();
    }
    payload
}

pub fn run(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let from = p.get("from").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("from is required: the photo whose look to match.")?.to_string();
    let list: Vec<String> = p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if list.is_empty() {
        return Err("paths is required (a list of photo paths)".into());
    }
    let strength = (p.get("strength").and_then(Value::as_f64).unwrap_or(100.0) / 100.0).clamp(0.0, 1.0) as f32;
    let dry = p.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let only = Only::parse(p.get("only"))?;
    if !crate::commands::photo_known(c.cat, &from).map_err(|e| e.to_string())? {
        return Err(format!("Not applied: {from} (the photo to match) is not in the catalog."));
    }
    let from_key = storylight_catalog::pathkey::canon(&from);
    let distinct = list.iter().map(|x| storylight_catalog::pathkey::canon(x)).filter(|k| *k != from_key).collect::<std::collections::HashSet<_>>().len();
    if distinct == 0 {
        return Err("Nothing to match: every photo listed is the photo to match.".into());
    }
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
        let from_task = from.clone();
        let spec = crate::tasks::Spec {
            kind: "look",
            label: format!("Match the look of {} on {} photos{}", short_name(&from), distinct, only.said()),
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
            let solves = solve_all(cat, &from_task, &list, strength, only, &cancel, &mut |n| crate::tasks::progress(task, n)).map_err(|e| {
                if e == "cancelled" { anyhow::Error::new(storylight_pipeline::Cancelled) } else { anyhow::anyhow!(e) }
            })?;
            let (n, weak) = (solves.results.len(), solves.weak);
            let mut payload = apply_payload(&from_task, solves.per, actor.as_ref(), seq.as_ref());
            payload["read"] = snapshot;
            let reply = storylight_bus::bus().call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(60)).map_err(anyhow::Error::msg)?;
            let skipped = develop::skipped_of(&reply);
            for path in &skipped {
                crate::applog::warn("look-977", &format!("{path}: changed while the look was matched, left as it is"));
            }
            let said = format!("Applied: {}{}", line(n.saturating_sub(skipped.len()), &from_task, weak), only.said());
            Ok(if skipped.is_empty() { said } else { format!("{said}.{}", develop::left_alone(skipped.len())) })
        });
        return Ok(Run::Done(json!({ "task": task, "photos": distinct, "strength": strength * 100.0, "only": only.said().trim_start_matches(", ") })));
    }
    // Up to SYNC_MAX photos (#1025): the solve runs on the row's own thread, off the lane; the lane gets ONE apply step with the snapshot of what the photos held
    // before it solved (#977): a photo the user changed meanwhile is left as it is.
    let snapshot = develop::snapshot_of(c.cat, &list);
    let solves = solve_all(c.cat, &from, &list, strength, only, &CancelFlag::default(), &mut |_| {})?;
    let (n, weak) = (solves.results.len(), solves.weak);
    let line = format!("{}{}", line(n, &from, weak), only.said());
    if dry {
        return Ok(Run::Done(json!({ "dry_run": true, "photos": n, "couldnt_match": weak, "line": line, "strength": strength * 100.0, "only": only.said().trim_start_matches(", "), "results": solves.results })));
    }
    let mut payload = apply_payload(&from, solves.per, p.get("actor"), p.get("seq"));
    payload["read"] = snapshot;
    let results = solves.results;
    let mut reply = c.bus.call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(60))?;
    reply["couldnt_match"] = json!(weak);
    reply["line"] = json!(line);
    reply["strength"] = json!(strength * 100.0);
    reply["only"] = json!(only.said().trim_start_matches(", "));
    reply["results"] = Value::Array(results);
    Ok(Run::Done(reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #933 S7b: a look match solves Light and Colour only; Trained denoise is not among its groups' keys.
    #[test]
    fn a_look_match_never_carries_trained_denoise() {
        let keys = crate::commands::develop::group_keys(&groups()).unwrap();
        assert!(!keys.contains(&"trained_denoise") && keys.contains(&"exposure"));
    }

    /// #1095: `only` is light, colour (or color), or nothing; anything else is refused with the allowed words, and the groups follow.
    #[test]
    fn only_picks_light_or_colour_and_nothing_else() {
        assert_eq!(Only::parse(None), Ok(Only::Both));
        assert_eq!(Only::parse(Some(&json!("light"))), Ok(Only::Light));
        assert_eq!(Only::parse(Some(&json!("Colour"))), Ok(Only::Colour));
        assert_eq!(Only::parse(Some(&json!("color"))), Ok(Only::Colour));
        assert!(Only::parse(Some(&json!("tone"))).unwrap_err().contains("light"));
        assert!(Only::parse(Some(&json!(3))).is_err());
        assert_eq!(Only::Both.groups(), groups());
        assert_eq!(Only::Light.groups(), vec!["light".to_string()]);
        // the values a light-only match writes carry no colour key, so Temp, Tint, Vibrance and Saturation are never set
        let solved = storylight_pipeline::look::Solved { params: Default::default(), residual: 0.0, renders: 0 };
        let light = solved_settings(&solved, &Only::Light.groups(), 1.0);
        assert!(["exposure", "contrast", "highlights", "shadows", "whites", "blacks"].iter().all(|k| light.contains_key(*k)));
        assert!(["temp", "tint", "vibrance", "saturation"].iter().all(|k| !light.contains_key(*k)));
        let colour = solved_settings(&solved, &Only::Colour.groups(), 1.0);
        assert!(colour.contains_key("temp") && !colour.contains_key("exposure"));
    }

    #[test]
    fn the_line_names_the_photo_to_match_and_the_ones_that_fell_short() {
        assert_eq!(line(3, "E:/p/_T1A2661.CR3", 0), "matched 3 to _T1A2661");
        assert_eq!(line(3, "E:/p/_T1A2661.CR3", 2), "matched 3 to _T1A2661; 2 couldn't fully match");
    }

    #[test]
    fn the_change_puts_each_photos_own_values_and_leaves_everything_else() {
        let mut per = Map::new();
        per.insert("a.cr3".into(), json!({ "exposure": 0.4, "temp": -3.0 }));
        let payload = apply_payload("E:/p/src.cr3", per, None, None);
        assert_eq!(payload["paths"], json!(["a.cr3"]));
        assert_eq!(payload["settings"], json!({}));
        assert_eq!(payload["per_photo"]["a.cr3"]["exposure"], json!(0.4));
        assert_eq!(payload["vibe"], json!("look of src"));
    }

    /// The whole path on real pictures (needs a GPU): a photo is solved to look like a brighter copy of itself, so its
    /// Exposure comes out positive and in range, the photo to match and a path listed twice are each done once, and the
    /// values are accepted by the change that writes them.
    #[test]
    fn a_photo_is_solved_to_look_like_a_brighter_one() {
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609, #888)
        if !crate::export::gpu_or_skip("the look match") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-lookmatch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let ramp = |gain: f32| {
            let mut img = image::RgbImage::new(160, 120);
            for (x, y, px) in img.enumerate_pixels_mut() {
                let g = (30.0 + 190.0 * x as f32 / 159.0) * gain;
                let c = if y < 60 { [g, g, g] } else { [g * 0.9, g * 0.7, g * 0.5] };
                *px = image::Rgb(c.map(|v| v.min(255.0) as u8));
            }
            img
        };
        let (dark, bright) = (root.join("dark.jpg"), root.join("bright.jpg"));
        ramp(0.7).save(&dark).unwrap();
        ramp(1.1).save(&bright).unwrap();
        let (dark, bright) = (dark.to_string_lossy().into_owned(), bright.to_string_lossy().into_owned());
        let cat = storylight_catalog::Catalog::open_at(&root.join("t.slcat"), None).unwrap().0;
        let list = vec![dark.clone(), bright.clone(), dark.clone()];
        let mut steps = Vec::new();
        let solves = solve_all(&cat, &bright, &list, 1.0, Only::Both, &CancelFlag::default(), &mut |n| steps.push(n)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(steps, [1], "the photo to match and a path listed twice are done once");
        assert_eq!(solves.results.len(), 1);
        let ev = solves.per[&dark]["exposure"].as_f64().unwrap();
        assert!(ev > 0.3 && ev < 2.0, "the darker photo is brightened to look like the brighter one: {ev}");
        assert!(solves.per[&dark].get("temp").is_some() && solves.per[&dark].get("sharpen_amount").is_none(), "Light and Colour only");
        let payload = apply_payload(&bright, solves.per, None, None);
        develop::check_settings(payload["per_photo"][&dark].as_object().unwrap()).expect("the solved values are valid settings");
        let half = solve_all(&cat, &bright, &[dark.clone()], 0.5, Only::Both, &CancelFlag::default(), &mut |_| {}).unwrap_or_else(|e| panic!("{e}"));
        let half_ev = half.per[&dark]["exposure"].as_f64().unwrap();
        assert!((half_ev - ev / 2.0).abs() < 0.1, "half strength is about half the exposure: {half_ev} against {ev}");
        // #1095: light only writes the tone sliders and no colour one, and still brightens the photo
        let light = solve_all(&cat, &bright, &[dark.clone()], 1.0, Only::Light, &CancelFlag::default(), &mut |_| {}).unwrap_or_else(|e| panic!("{e}"));
        let l = light.per[&dark].as_object().unwrap();
        assert!(["temp", "tint", "vibrance", "saturation"].iter().all(|k| !l.contains_key(*k)), "{l:?}");
        assert!(l["exposure"].as_f64().unwrap() > 0.3, "{l:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_look_is_light_and_colour() {
        assert_eq!(groups(), vec!["light", "colour"]);
    }
    /// #1025: a look match on up to 3 photos solves on the row's own thread, off the lane: a flag is answered during a slow (2 s) solve, the photo the user changed
    /// meanwhile is left as it is and the other one gets the look; the lane's apply step is the write alone (fastest of 5 under 50 ms).
    #[test]
    fn a_flag_is_answered_while_a_look_is_solved_and_the_step_is_short() {
        use storylight_bus::Message;
        assert!(crate::commands::list::OFF_LANE.contains(&"develop.look.run"));
        let d = std::env::temp_dir().join(format!("sl-look1025-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let paths: Vec<String> = ["src", "a", "b"].iter().map(|n| format!("c:/lane1025/{n}.jpg")).collect();
        cat.photo_add(&paths.iter().map(|p| (p.clone(), 1)).collect::<Vec<_>>()).unwrap();
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = crate::commands::init_on(bus, cat.clone());
        let list = paths.clone();
        let run = std::thread::spawn(move || bus.call(Message::backend("develop.look.run", json!({ "from": list[0], "paths": [list[1], list[2]] })), std::time::Duration::from_secs(30)));
        std::thread::sleep(std::time::Duration::from_millis(300));
        let t = std::time::Instant::now();
        let r = bus.call(Message::backend("photo.flag.set", json!({ "paths": [paths[2]], "flag": "pick" })), std::time::Duration::from_secs(20)).unwrap();
        assert_eq!(r["count"], 1);
        assert!(t.elapsed() < std::time::Duration::from_millis(100), "the flag waited for the solve: {:?}", t.elapsed());
        assert!(!run.is_finished(), "the solve was still running when the flag was answered");
        cat.develop_set(&paths[1], &json!({ "exposure": 0.7 }).to_string()).unwrap();
        let reply = run.join().unwrap().unwrap();
        assert_eq!(reply["skipped"], json!([paths[1]]), "{reply}");
        let stored = |p: &str| serde_json::from_str::<Value>(&cat.develop_get(p).unwrap().unwrap().0).unwrap();
        assert_eq!(stored(&paths[1])["exposure"].as_f64(), Some(0.7));
        assert_eq!(stored(&paths[2])["exposure"].as_f64(), Some(0.5), "the other photo got the look");
        assert!(reply["line"].is_string() && reply["results"].is_array(), "the reply keeps its fields: {reply}");
        // the lane step alone: the fastest of 5 applies of the same payload
        let mut per = Map::new();
        per.insert(paths[1].clone(), json!({ "exposure": 0.2 }));
        let payload = apply_payload(&paths[0], per, None, None);
        let held = crate::commands::hold_time_min_of(5, || bus.call(Message::backend(crate::commands::develop::TOPIC, payload.clone()), std::time::Duration::from_secs(20)).unwrap());
        assert!(held < std::time::Duration::from_millis(50), "{held:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

}
