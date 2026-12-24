//! Remove (#913), slice 3a: the spots a photo has. `develop.remove.run { path, spots, mode? }` puts spots (circles and brush strokes, in fractions of
//! the picture) on a photo's edit as ONE change in the library history, so one undo takes them away. They are the edit's `removals` list, kept
//! with the rest of the edit (the catalog's develop row and the sidecar's `storylight:Params`, which is the whole edit as JSON: a photo with no
//! spots has no key to read, so every older edit and sidecar reads as before).
//!
//! A spot is the ORDERED list the fill engine takes (`storylight_vision::removals`): a later spot fills over an earlier one's result. `mode` is
//! `add` (the default: the new spots go at the end) or `set` (the new spots are the whole list; an empty list takes every spot away), which is
//! also how the screen moves, resizes and deletes one spot: it sends the list as it now is. Positions are fractions of the picture's own edges
//! (x of the width, y of the height) and sizes fractions of its long edge, kept to six decimals; a crop or a rotation does not move them.
//!
//! This slice only records the spots. What is drawn in their place is the next slice (the fills, made off the render thread and applied before
//! tone and colour), so the command is not offered to Claude as a tool yet: it would say "done" and show nothing.

use serde_json::{json, Value};
use storylight_vision::removals::{Spot, MAX_SPOTS};

use super::develop;
use crate::commands::{Ctx, Run};

pub const RUN: &str = "develop.remove.run";

/// The photo's spots as its stored edit has them now.
pub(crate) fn spots_of(cat: &storylight_catalog::Catalog, path: &str) -> Result<Vec<Value>, String> {
    let params = cat.transaction(|tx| Ok(tx.develop_params(&storylight_ingest::location::File::parse(path)?)?.unwrap_or_default())).map_err(|e| e.to_string())?;
    let (shown, _) = develop::as_shown(&params, storylight_ingest::is_raw_path(std::path::Path::new(path)));
    Ok(shown.get("removals").and_then(Value::as_array).cloned().unwrap_or_default())
}

/// One spot as the edit stores it: read, checked and rounded; an error names the spot.
pub fn stored_spot(v: &Value) -> Result<Value, String> {
    let mut stored = Spot::from_json(v).and_then(|s| s.normalised()).map(|s| s.to_json()).map_err(|e| e.to_string())?;
    round6(&mut stored);
    Ok(stored)
}

/// The numbers of a stored spot as six-decimal f64s: a spot's f32 widened to JSON reads 0.12345699965953827, and the stored edit should say 0.123457.
fn round6(v: &mut Value) {
    match v {
        Value::Number(n) => {
            if let Some(x) = n.as_f64() {
                *v = json!((x * 1e6).round() / 1e6);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(round6),
        Value::Object(o) => o.values_mut().for_each(round6),
        _ => {}
    }
}

/// Every spot of a list as stored, and not more than a photo holds; an error says which spot (counting from 1) and what is wrong.
pub fn check_list(list: &[Value]) -> Result<Vec<Value>, String> {
    if list.len() > MAX_SPOTS {
        return Err(format!("a photo has at most {MAX_SPOTS} spots, not {}", list.len()));
    }
    list.iter().enumerate().map(|(i, v)| stored_spot(v).map_err(|e| format!("spot {}: {e}", i + 1))).collect()
}

/// The list a photo gets: the old list with the new spots after it (`add`), or the new spots alone (`set`).
pub fn merged(existing: &[Value], new: &[Value], mode: &str) -> Result<Vec<Value>, String> {
    let list: Vec<Value> = match mode {
        "add" => existing.iter().chain(new).cloned().collect(),
        "set" => new.to_vec(),
        other => return Err(format!("mode is \"add\" or \"set\", not \"{other}\".")),
    };
    check_list(&list)
}

/// The command: checks the request and makes the change.
pub fn run(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let path = p.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("path is required: the photo to remove spots on.")?.to_string();
    let spots = p.get("spots").and_then(Value::as_array).ok_or("spots is required: a list of circles ({kind:\"circle\", cx, cy, r}) and brush strokes ({kind:\"brush\", points:[[x,y],..], size}), as fractions of the picture.")?;
    let mode = p.get("mode").and_then(Value::as_str).unwrap_or("add");
    if !crate::commands::photo_known(c.cat, &path).map_err(|e| e.to_string())? {
        return Err(format!("Not changed: {path} is not in the catalog."));
    }
    if spots.is_empty() && mode == "add" {
        return Err("spots is empty: give at least one spot, or mode \"set\" with an empty list to take every spot away.".into());
    }
    let new = check_list(spots).map_err(|e| format!("Not changed: {e}."))?;
    let list = merged(&spots_of(c.cat, &path)?, &new, mode).map_err(|e| format!("Not changed: {e}."))?;
    let n = list.len();
    let mut payload = json!({ "paths": [path], "settings": { "removals": list }, "mode": "set" });
    for k in ["actor", "seq"] {
        if let Some(v) = p.get(k) {
            payload[k] = v.clone();
        }
    }
    match develop::many(&payload)? {
        Run::Ops(mut change) => {
            let inner = change.reply;
            change.reply = Box::new(move |cat, done| {
                let mut reply = inner(cat, done)?;
                reply["spots"] = json!(n);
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

    fn circle(cx: f64) -> Value {
        json!({ "kind": "circle", "cx": cx, "cy": 0.5, "r": 0.01, "feather": 20 })
    }

    #[test]
    fn add_puts_the_new_spots_last_and_set_replaces_the_list() {
        let a = check_list(&[circle(0.1)]).unwrap();
        let b = check_list(&[circle(0.2), circle(0.3)]).unwrap();
        let added = merged(&a, &b, "add").unwrap();
        assert_eq!(added.len(), 3);
        assert_eq!((added[0]["cx"].as_f64(), added[2]["cx"].as_f64()), (Some(0.1), Some(0.3)), "in the order drawn: a later spot fills over an earlier one");
        assert_eq!(merged(&added, &b, "set").unwrap(), b);
        assert!(merged(&added, &[], "set").unwrap().is_empty(), "set with no spots takes them all away");
        assert!(merged(&a, &b, "wibble").unwrap_err().contains("wibble"));
    }

    #[test]
    fn a_photo_holds_at_most_the_most_spots_and_a_bad_spot_is_named() {
        let full: Vec<Value> = (0..MAX_SPOTS).map(|i| circle(i as f64 / 100.0)).collect();
        assert!(check_list(&full).is_ok());
        assert!(merged(&full, &[circle(0.5)], "add").unwrap_err().contains("at most"), "one too many");
        let err = check_list(&[circle(0.1), json!({ "kind": "circle", "cx": 2.0, "cy": 0.5, "r": 0.01 })]).unwrap_err();
        assert!(err.starts_with("spot 2:") && err.contains("cx"), "{err}");
        assert!(check_list(&[json!({ "kind": "blob" })]).unwrap_err().contains("circle or brush"));
    }

    #[test]
    fn a_spot_is_stored_to_six_decimals() {
        let s = check_list(&[json!({ "kind": "circle", "cx": 0.1234567891, "cy": 0.5, "r": 0.0123456789 })]).unwrap();
        assert_eq!((s[0]["cx"].as_f64(), s[0]["r"].as_f64()), (Some(0.123457), Some(0.012346)));
    }

    /// An edit with no spots reads and compares as it always did; one with spots is an edit, comes back from `develop_get` and round-trips whole.
    #[test]
    fn an_edit_without_spots_reads_as_before_and_one_with_spots_is_an_edit() {
        for old in ["{}", r#"{"exposure":0.5}"#, r#"{"exposure":0.5,"masks":[]}"#] {
            let e: crate::DevelopEdit = serde_json::from_str(old).unwrap();
            assert!(e.removals.is_empty(), "{old}: no key, no spots");
        }
        assert!(!develop::is_edited("{}", true) && !develop::is_edited(r#"{"removals":[]}"#, true), "an empty list is no edit");
        let with = json!({ "removals": [circle(0.1)] }).to_string();
        assert!(develop::is_edited(&with, true), "a spot is an edit");
        let (shown, changed) = develop::as_shown(&with, true);
        assert_eq!(shown["removals"], json!([circle(0.1)]));
        assert!(changed.contains_key("removals"), "develop_get lists it as changed");
        let e: crate::DevelopEdit = serde_json::from_str(&with).unwrap();
        assert_eq!(serde_json::to_value(&e).unwrap()["removals"], json!([circle(0.1)]), "stored whole");
        let (empty, _) = develop::as_shown("{}", true);
        assert_eq!(empty["removals"], json!([]), "an edit says what spots it has: none");
    }

    #[test]
    fn develop_set_checks_the_spots_and_names_the_setting() {
        assert!(develop::check_settings(json!({ "removals": [circle(0.1)] }).as_object().unwrap()).is_ok());
        let e = develop::check_settings(json!({ "removals": [{ "kind": "circle", "cx": 9, "cy": 0.5, "r": 0.01 }] }).as_object().unwrap()).unwrap_err();
        assert!(e.starts_with("Not applied: removals (") && e.contains("spot 1"), "{e}");
        assert!(develop::check_settings(json!({ "removals": "dust" }).as_object().unwrap()).unwrap_err().contains("removals"));
    }

    /// One call, one history step: the spots land through the real command and an undo takes them away, a second call stacks on the first, and an
    /// edit made by hand since is left alone.
    #[test]
    fn one_call_is_one_undo_step() {
        let d = std::env::temp_dir().join(format!("sl-remove-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let path = "c:/remove913-test/spot-photo.cr3";
        let msg = |payload: Value| storylight_bus::Message::backend(RUN, payload);
        cat.load_images(&[storylight_catalog::LoadedImage { path: path.into(), captured_at: None }]).unwrap();
        assert!(cat.photo_exists(&storylight_ingest::location::File::parse(path).unwrap()).unwrap(), "load_images made the photo's row");
        let set = develop::handle(&cat, &storylight_bus::Message::backend(develop::TOPIC, json!({ "path": path, "after": { "exposure": 0.5 } })));
        assert!(set.is_ok(), "{set:?}");
        let run_it = |payload: Value| -> Result<Value, String> {
            let m = msg(payload);
            let ctx = Ctx { cat: &cat, msg: &m, bus: storylight_bus::bus() };
            match run(&ctx)? {
                Run::Ops(change) => crate::commands::apply_change(&cat, RUN, &m.id, change).map(|d| d.reply),
                Run::Done(v) => Ok(v),
                Run::OpsInto(..) => unreachable!("only develop.set folds a change into a step"),
            }
        };
        let r1 = run_it(json!({ "path": path, "spots": [circle(0.2)] })).unwrap();
        assert_eq!(r1["spots"], 1);
        let r2 = run_it(json!({ "path": path, "spots": [circle(0.4), circle(0.6)] })).unwrap();
        assert_eq!(r2["spots"], 3);
        assert_eq!(spots_of(&cat, path).unwrap().len(), 3);
        let bad = run_it(json!({ "path": path, "spots": [{ "kind": "circle", "cx": 5.0, "cy": 0.5, "r": 0.01 }] })).unwrap_err();
        assert!(bad.starts_with("Not changed:"), "{bad}");
        assert_eq!(spots_of(&cat, path).unwrap().len(), 3, "a refused call changes nothing");
        let cleared = run_it(json!({ "path": path, "spots": [], "mode": "set" })).unwrap();
        assert_eq!(cleared["spots"], 0);
        assert!(spots_of(&cat, path).unwrap().is_empty());
        // each call was one step: undo brings back the three, again the first call's one, again the edit before any spot
        let undo = || super::super::history::step(&cat, super::super::history::LIBRARY, false, storylight_catalog::Actor::User).unwrap();
        undo();
        assert_eq!(spots_of(&cat, path).unwrap().len(), 3, "one undo undoes the clear, all of it");
        undo();
        assert_eq!(spots_of(&cat, path).unwrap().len(), 1, "one undo takes the second call's two spots, not one of them");
        undo();
        assert!(spots_of(&cat, path).unwrap().is_empty(), "and the first call's");
        assert_eq!(develop::as_shown(&cat.develop_get(path).unwrap().unwrap().0, true).0["exposure"], json!(0.5), "the exposure set before them is still there");
        let _ = std::fs::remove_dir_all(&d);
    }
}
