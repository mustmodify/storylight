//! Match white balance (#1095): [`RUN`] `{ from, x, y, paths, spots?, dry_run?, actor?, seq? }` makes a spot of each photo in `paths` look like the spot
//! (`x`, `y`, fractions of the developed frame, like the eyedropper's) of the photo `from`, AS DEVELOPED: it solves Temp and Tint only (every other slider
//! stays as it is) on each photo, and puts them all as ONE change in the library history, all or nothing. The eyedropper makes a spot neutral; this makes
//! a spot match another one, so a set shot against one backdrop can be given one backdrop colour.
//!
//! Each target is measured at the same place as the reference unless `spots` (`{ path: { x, y } }`) names another for it. A spot that cannot be judged
//! (clipped, black) refuses the call by photo name and writes nothing. The answer gives per photo the values, where it measured and how far the spot's
//! R/G and B/G still are from the reference's.

use serde_json::{json, Map, Value};

use storylight_pipeline::CancelFlag;

use super::develop;
use crate::commands::{Ctx, Run};
use crate::export::{Failure, SpotColour};

pub const RUN: &str = "develop.wb.match.run";

/// The most photos one call matches (each is a handful of small renders of one patch).
pub const MAX_PHOTOS: usize = 30;

/// How far a spot's R/G and B/G may still differ from the reference's and the photo count as matched.
pub const MATCH_OK: f32 = 0.01;

fn short_name(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

fn fraction(v: Option<&Value>, what: &str) -> Result<f32, String> {
    let x = v.and_then(Value::as_f64).ok_or(format!("{what} is required (0 to 1, a fraction of the frame)"))?;
    if !x.is_finite() || !(0.0..=1.0).contains(&x) {
        return Err("x and y are fractions of the frame, 0 to 1 (0,0 is the top left).".into());
    }
    Ok(x as f32)
}

/// What the solve found on one photo, for the reply.
struct Found {
    path: String,
    x: f32,
    y: f32,
    temp: f32,
    tint: f32,
    residual: f32,
    renders: u32,
}

/// The largest difference of the two ratios between a spot and the reference.
pub fn gap(a: SpotColour, b: SpotColour) -> f32 {
    (a.rg - b.rg).abs().max((a.bg - b.bg).abs())
}

/// Develop's units to a tenth.
fn tenth(v: f32) -> f64 {
    (f64::from(v) * 1000.0).round() / 10.0
}

pub fn run(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let from = p.get("from").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("from is required: the photo whose spot to match.")?.to_string();
    let list: Vec<String> = p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if list.is_empty() {
        return Err("paths is required (a list of photo paths)".into());
    }
    let (x, y) = (fraction(p.get("x"), "x")?, fraction(p.get("y"), "y")?);
    let dry = p.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    if !crate::commands::photo_known(c.cat, &from).map_err(|e| e.to_string())? {
        return Err(format!("Not applied: {from} (the photo to match) is not in the catalog."));
    }
    let from_key = storylight_catalog::pathkey::canon(&from);
    let mut seen = std::collections::HashSet::new();
    seen.insert(from_key);
    let targets: Vec<&String> = list.iter().filter(|q| seen.insert(storylight_catalog::pathkey::canon(q))).collect();
    if targets.is_empty() {
        return Err("Nothing to match: every photo listed is the photo to match.".into());
    }
    if targets.len() > MAX_PHOTOS {
        return Err(format!("At most {MAX_PHOTOS} photos in one call, got {}.", targets.len()));
    }
    for q in &targets {
        if !crate::commands::photo_known(c.cat, q).map_err(|e| e.to_string())? {
            return Err(format!("Not applied: {q} is not in the catalog."));
        }
    }
    let spots = p.get("spots").and_then(Value::as_object);
    let cancel = CancelFlag::default();
    let fail = |path: &str, f: Failure| match f {
        Failure::Cancelled => "cancelled".to_string(),
        Failure::Failed(e) => format!("Not applied: {}: {e}. Pick a spot that is not blown out or black.", short_name(path)),
    };
    let reference = crate::export::spot_colour(c.cat, &from, x, y, &cancel).map_err(|f| fail(&from, f))?;
    let snapshot = develop::snapshot_of(c.cat, &list);
    let mut found = Vec::new();
    let mut per = Map::new();
    for path in targets {
        let (tx, ty) = match spots.and_then(|m| m.get(path.as_str())) {
            Some(s) => (fraction(s.get("x"), "x")?, fraction(s.get("y"), "y")?),
            None => (x, y),
        };
        let solved = crate::export::solve_spot_wb(c.cat, path, tx, ty, reference, &cancel).map_err(|f| fail(path, f))?;
        per.insert(path.clone(), json!({ "temp": tenth(solved.temp), "tint": tenth(solved.tint) }));
        found.push(Found { path: path.clone(), x: tx, y: ty, temp: solved.temp, tint: solved.tint, residual: gap(solved.got, reference), renders: solved.renders });
    }
    let weak = found.iter().filter(|f| f.residual > MATCH_OK).count();
    let results: Vec<Value> = found
        .iter()
        .map(|f| {
            json!({
                "path": f.path, "temp": tenth(f.temp), "tint": tenth(f.tint), "measured_at": { "x": f.x, "y": f.y },
                "residual": (f.residual * 10000.0).round() / 10000.0, "matched": f.residual <= MATCH_OK, "renders": f.renders,
            })
        })
        .collect();
    let line = format!("matched the spot on {} to {}{}", found.len(), short_name(&from), if weak > 0 { format!("; {weak} couldn't fully match") } else { String::new() });
    let reference_at = json!({ "path": from, "x": x, "y": y, "r_over_g": reference.rg, "b_over_g": reference.bg });
    if dry {
        return Ok(Run::Done(json!({ "dry_run": true, "photos": found.len(), "couldnt_match": weak, "line": line, "reference": reference_at, "results": results })));
    }
    let mut payload = super::look_match::apply_payload(&from, per, p.get("actor"), p.get("seq"));
    payload["vibe"] = json!(format!("white balance of {}", short_name(&from)));
    payload["read"] = snapshot;
    let mut reply = c.bus.call(storylight_bus::Message::backend(develop::TOPIC, payload), std::time::Duration::from_secs(60))?;
    reply["couldnt_match"] = json!(weak);
    reply["line"] = json!(line);
    reply["reference"] = reference_at;
    reply["results"] = Value::Array(results);
    Ok(Run::Done(reply))
}

#[cfg(test)]
mod tests {
    use super::*;
    use storylight_catalog::Catalog;

    fn card(dir: &std::path::Path, name: &str, colour: [u8; 3]) -> String {
        // 240x160: left quarter blown white, the card in the middle, right quarter near black (the eyedropper's fixture)
        image::RgbImage::from_fn(240, 160, |x, _| match x {
            0..=59 => image::Rgb([255, 255, 255]),
            60..=179 => image::Rgb(colour),
            _ => image::Rgb([2, 2, 2]),
        })
        .save(dir.join(name))
        .unwrap();
        dir.join(name).to_string_lossy().replace('\\', "/")
    }

    #[test]
    fn the_gap_is_the_larger_of_the_two_ratios() {
        let (a, b) = (SpotColour { rg: 1.0, bg: 1.0 }, SpotColour { rg: 1.004, bg: 0.97 });
        assert!((gap(a, b) - 0.03).abs() < 1e-6);
        assert_eq!(gap(a, a), 0.0);
        assert_eq!(tenth(0.253), 25.3);
    }

    #[test]
    fn places_are_fractions_and_a_missing_one_is_named() {
        assert!(fraction(Some(&json!(0.5)), "x").is_ok());
        assert!(fraction(Some(&json!(1.5)), "x").unwrap_err().contains("fractions"));
        assert!(fraction(None, "y").unwrap_err().starts_with("y is required"));
    }

    /// #1095: two grey cards under different white balance. After the match the spot's R/G and B/G are within 0.01 of the reference's, only Temp and
    /// Tint changed (an Exposure the photo had stays), the whole call is one step in the library history, and a spot that is blown out refuses the
    /// whole call by photo name and writes nothing.
    #[test]
    fn a_spot_is_matched_to_a_spot_in_another_photo_in_one_step() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("a_spot_is_matched_to_a_spot_in_another_photo_in_one_step") {
            return;
        }
        let d = std::env::temp_dir().join(format!("sl-wbmatch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let reference = card(&d, "ref.png", [135, 128, 118]);
        let (warm, cool) = (card(&d, "warm.png", [160, 140, 120]), card(&d, "cool.png", [120, 128, 140]));
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        cat.photo_add(&[(reference.clone(), 1), (warm.clone(), 1), (cool.clone(), 1)]).unwrap();
        cat.develop_set(&warm, r#"{"exposure":0.3}"#).unwrap();
        let ask = |dry: bool, extra: Value| {
            let mut payload = json!({ "from": reference, "x": 0.5, "y": 0.5, "paths": [warm, cool], "dry_run": dry });
            if let Value::Object(m) = extra {
                payload.as_object_mut().unwrap().extend(m);
            }
            let m = storylight_bus::Message::backend(RUN, payload);
            crate::commands::execute(crate::commands::find(RUN).unwrap(), &cat, storylight_bus::bus(), &m)
        };
        let reply = ask(true, json!({})).unwrap();
        let results = reply["results"].as_array().unwrap();
        assert_eq!(results.len(), 2, "{reply}");
        assert!(results.iter().all(|r| r["matched"] == json!(true) && r["residual"].as_f64().unwrap() <= f64::from(MATCH_OK)), "{reply}");
        assert_eq!(results[0]["measured_at"], json!({ "x": 0.5, "y": 0.5 }));
        // put the solved values the way the row does, then measure the cards again
        let per: Map<String, Value> = results.iter().map(|r| (r["path"].as_str().unwrap().to_string(), json!({ "temp": r["temp"], "tint": r["tint"] }))).collect();
        let mut payload = super::super::look_match::apply_payload(&reference, per, None, None);
        payload["read"] = develop::snapshot_of(&cat, &[warm.clone(), cool.clone()]);
        let steps = |c: &Catalog| c.history_list("library", 20).unwrap().len();
        let before = steps(&cat);
        let applied = storylight_bus::Message::backend("develop.set", payload);
        crate::commands::execute(crate::commands::find("develop.set").unwrap(), &cat, storylight_bus::bus(), &applied).unwrap();
        assert_eq!(steps(&cat), before + 1, "both photos are one step");
        let cancel = CancelFlag::default();
        let want = crate::export::spot_colour(&cat, &reference, 0.5, 0.5, &cancel).unwrap();
        for p in [&warm, &cool] {
            let got = crate::export::spot_colour(&cat, p, 0.5, 0.5, &cancel).unwrap();
            assert!(gap(got, want) <= MATCH_OK, "{p}: {got:?} against {want:?}");
        }
        let stored: Value = serde_json::from_str(&cat.develop_get(&warm).unwrap().unwrap().0).unwrap();
        assert_eq!(stored["exposure"].as_f64(), Some(0.3), "everything but Temp and Tint stays: {stored}");
        assert!(stored["temp"].as_f64().unwrap().abs() > 1.0, "{stored}");

        // a blown spot on one photo refuses the call, by name, and the other is not written either
        let e = ask(false, json!({ "spots": { cool.clone(): { "x": 0.1, "y": 0.5 } } })).unwrap_err();
        assert!(e.contains("cool") && e.contains("clipped"), "{e}");
        assert!(ask(true, json!({ "x": 2.0 })).unwrap_err().contains("fractions"));
        assert!(ask(true, json!({ "paths": [reference.clone()] })).unwrap_err().contains("Nothing to match"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
