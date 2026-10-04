//! Auto (#71): put Lightroom-like Light and Colour sliders on photos, as ONE change in the library history.
//!
//! `develop.auto.run { paths, pooled?, dry_run?, actor? }` (`dry_run` answers with the values per photo and writes nothing). Each photo is read once (`export::auto_reading`: its developed
//! picture with the lens correction and the white balance it has, the sliders Auto sets at zero) and
//! `pipeline::auto::values` turns the reading into Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Vibrance
//! and Saturation. White balance is never touched (its own button). With `pooled` (a stack) every photo gets the
//! values of the middle reading, so the frames of a burst do not flicker. More than [`SYNC_MAX`] photos run as a
//! task, as a preset that matches a look does.

use serde_json::{json, Map, Value};
use storylight_pipeline::CancelFlag;

use super::develop;
use crate::commands::{Ctx, Run};
use crate::export::Failure;

pub const RUN: &str = "develop.auto.run";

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

fn settings_of(stat: f32) -> Map<String, Value> {
    storylight_pipeline::auto::values(stat).into_iter().map(|(k, v)| (k.to_string(), json!(v))).collect()
}

/// The `develop.set` payload (develop::many) and the per-photo values for the reply.
fn plan(list: &[String], readings: &[(String, f32)], pooled: bool, actor: Option<&Value>, seq: Option<&Value>) -> (Value, Vec<Value>) {
    let mut payload = json!({ "paths": list, "mode": "set", "auto": true });
    let shared = settings_of(median(readings.iter().map(|(_, s)| *s).collect()));
    if pooled {
        payload["settings"] = Value::Object(shared.clone());
    } else {
        let per: Map<String, Value> = readings.iter().map(|(p, s)| (p.clone(), Value::Object(settings_of(*s)))).collect();
        payload["per_photo"] = Value::Object(per);
    }
    for (key, v) in [("actor", actor), ("seq", seq)] {
        if let Some(v) = v {
            payload[key] = v.clone();
        }
    }
    let results = readings
        .iter()
        .map(|(p, s)| json!({ "path": p, "reading": (f64::from(*s) * 100.0).round() / 100.0, "settings": if pooled { shared.clone() } else { settings_of(*s) } }))
        .collect();
    (payload, results)
}

/// `develop.auto.run`.
pub fn run(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let list: Vec<String> = p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if list.is_empty() {
        return Err("paths is required (a list of photo paths)".into());
    }
    let pooled = p.get("pooled").and_then(Value::as_bool).unwrap_or(false);
    let distinct = list.iter().map(|x| storylight_catalog::pathkey::canon(x)).collect::<std::collections::HashSet<_>>().len();
    for path in &list {
        if !c.cat.photo_exists(path).map_err(|e| e.to_string())? {
            return Err(format!("Not applied: {path} is not in the catalog."));
        }
    }
    let dry = p.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    if dry && distinct > SYNC_MAX {
        return Err(format!("A dry run covers at most {SYNC_MAX} photos; run it on fewer, or apply for real, which runs as a task."));
    }
    if distinct > SYNC_MAX {
        let (actor, seq) = (p.get("actor").cloned(), p.get("seq").cloned());
        let spec = crate::tasks::Spec {
            kind: "auto",
            label: format!("Auto on {distinct} photos"),
            resource: crate::tasks::Resource::GpuDecode,
            class: crate::tasks::Class::Action,
            total: distinct,
        };
        let task = crate::tasks::spawn_job_task(spec, move |task| {
            let cat = crate::CATALOG.get().ok_or_else(|| anyhow::anyhow!("the catalog is not ready"))?;
            let cancel = CancelFlag::default();
            crate::tasks::register_cancel(task, cancel.clone());
            crate::tasks::progress(task, 0);
            let readings = read_all(cat, &list, &cancel, &mut |n| crate::tasks::progress(task, n)).map_err(|e| {
                if e == "cancelled" { anyhow::Error::new(storylight_pipeline::Cancelled) } else { anyhow::anyhow!(e) }
            })?;
            let (payload, _) = plan(&list, &readings, pooled, actor.as_ref(), seq.as_ref());
            storylight_bus::bus().call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(60)).map_err(anyhow::Error::msg)?;
            Ok(format!("Auto applied to {} photos", readings.len()))
        });
        return Ok(Run::Done(json!({ "task": task, "photos": distinct, "pooled": pooled })));
    }
    let readings = read_all(c.cat, &list, &CancelFlag::default(), &mut |_| {})?;
    let (payload, results) = plan(&list, &readings, pooled, p.get("actor"), p.get("seq"));
    if dry {
        return Ok(Run::Done(json!({ "dry_run": true, "photos": readings.len(), "pooled": pooled, "results": results })));
    }
    match develop::many(&payload)? {
        Run::Ops(mut change) => {
            let inner = change.reply;
            change.reply = Box::new(move |cat, done| {
                let mut reply = inner(cat, done)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stack_gets_the_middle_readings_values_and_single_photos_their_own() {
        let list = vec!["a.cr3".to_string(), "b.cr3".to_string(), "c.cr3".to_string()];
        let readings = vec![("a.cr3".to_string(), -1.0f32), ("b.cr3".to_string(), -0.5), ("c.cr3".to_string(), 2.0)];
        let (pooled, results) = plan(&list, &readings, true, None, None);
        assert!(pooled.get("per_photo").is_none());
        let expect = settings_of(-0.5);
        assert_eq!(pooled["settings"], Value::Object(expect.clone()));
        assert!(results.iter().all(|r| r["settings"] == Value::Object(expect.clone())), "every frame of a stack shows the same values");
        let (each, _) = plan(&list, &readings, false, None, None);
        assert!(each.get("settings").is_none());
        assert_eq!(each["per_photo"]["a.cr3"], Value::Object(settings_of(-1.0)));
        assert_ne!(each["per_photo"]["a.cr3"], each["per_photo"]["c.cr3"]);
    }

    #[test]
    fn the_middle_of_an_even_count_is_their_mean() {
        assert_eq!(median(vec![1.0, 3.0]), 2.0);
        assert_eq!(median(vec![3.0, 1.0, 2.0]), 2.0);
    }

    #[test]
    fn auto_never_writes_white_balance() {
        let m = settings_of(0.3);
        assert!(!m.contains_key("temp") && !m.contains_key("tint"));
        assert!(m.contains_key("vibrance") && m.contains_key("saturation") && m.contains_key("exposure"));
    }
}
