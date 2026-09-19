//! `develop.set` — one Develop gesture on one photo (a slider drag, a click, a
//! crop drag, a group Reset), recorded in that photo's own history.
//!
//! JW (2026-08-23): one history per image for Develop, kept across restarts
//! (this absorbs TODO #81). The UI still saves live during a drag with the
//! debounced `develop_save`; at the end of each gesture it sends this request
//! with the state before and after. The receiver writes the "after" edit and
//! records **only the settings that gesture changed**. Undo puts back just
//! those. The check is photo-wide: an undo applies only while the photo's last
//! recorded change is that step (history.rs `step`), so a newer step blocks an
//! older one until it is undone or dropped. The colour profile (saved without an
//! undo step) is not recorded, so it never blocks an undo, and an undo never
//! puts it back.
//!
//! Request payload: `{ "path", "before": {edit}, "after": {edit}, "actor"? }`.
//! Every change, including an undo or redo, publishes [`CHANGED`]
//! `{ path, edit }` with the photo's whole edit, which Develop applies.

use serde_json::{json, Map, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Catalog, Op};

use super::{flag, history};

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

/// An edit with every setting that changes nothing set to one fixed value, so
/// two edits that make the same picture compare equal.
fn in_effect(mut e: crate::DevelopEdit, is_raw: bool) -> Value {
    let sharpen = crate::sharpen_amount_for(&e, is_raw);
    e.noise_color = Some(crate::noise_color_for(&e, is_raw));
    e.sharpen_amount = Some(sharpen);
    if sharpen > 0.0 {
        e.sharpen_radius = Some(e.sharpen_radius.unwrap_or(1.0));
    } else {
        e.sharpen_radius = None;
        e.sharpen_masking = 0.0;
    }
    if e.vignette_amount == 0.0 {
        (e.vignette_midpoint, e.vignette_feather, e.vignette_roundness) = (0.0, 0.0, 0.0);
    }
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

pub fn handle(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path is required")?;
    let before = edit_from(&msg.payload, "before", true)?;
    let after = edit_from(&msg.payload, "after", false)?;
    let actor = flag::actor_of(&msg.payload);
    let keys = set(cat, &msg.id, path, &before, &after, actor).map_err(|e| e.to_string())?;
    Ok(json!({ "path": path, "changed": keys }))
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
    let keys: Vec<String> = after.keys().filter(|k| before.get(*k) != after.get(*k)).cloned().collect();
    cat.transaction(|tx| {
        tx.develop_write(path, &serde_json::to_string(after)?)?;
        if keys.is_empty() {
            return Ok(());
        }
        // A setting the "before" edit does not have is put back by removing it (null).
        let pick = |m: &Map<String, Value>| -> Map<String, Value> {
            keys.iter().map(|k| (k.clone(), m.get(k).cloned().unwrap_or(Value::Null))).collect()
        };
        let canon = pathkey::canon(path);
        let forward = Op::SetDevelop { path: canon.clone(), keys: pick(after) };
        let inverse = Op::SetDevelop { path: canon, keys: pick(before) };
        history::record(
            tx,
            &history::Entry { scope: &scope(path), msg_id, topic: TOPIC, actor, label: label(&keys) },
            &forward,
            &inverse,
        )?;
        Ok(())
    })?;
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
    let shown: Vec<String> = keys.iter().take(2).map(|k| nice(k)).collect();
    match keys.len() {
        0 => "Develop edit".into(),
        1 | 2 => shown.join(", "),
        n => format!("{} + {} more", shown.join(", "), n - 2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stored edit counts as an edit only when it changes the picture from
    /// what Develop shows for an untouched photo of that kind. Develop saves
    /// the whole panel on every save (ui/develop.js), so a row can say a lot and
    /// change nothing; every case reports its own result, so one run shows all
    /// the wrong ones.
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
        let cat = Catalog::open_at(&d.join("c.slcat"), None, None).unwrap().0;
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
