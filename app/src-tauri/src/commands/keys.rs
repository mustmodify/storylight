//! The keys (#1092): ONE home for every default key. A row's own keys are its `bindings` (commands/list.rs); the keys of actions that are no row (moving
//! between photos, going back, the palette's own key) are [`PAGE_KEYS`]. [`defaults`] is both, which the page reads (`keymap_defaults`) instead of keeping a
//! table of its own, and which `keymap.set` checks the person's changes against: a key already held by another action is refused there, naming the holder,
//! whoever asks (the Settings screen, an agent, a pasted keymap).

use serde_json::{json, Map, Value};

use super::list::COMMANDS;

/// The actions with no row of their own: (action, label, default keys). Keys are `KeyboardEvent.key` values, matched case-insensitively; a combo is
/// "ctrl+shift+c".
pub const PAGE_KEYS: &[(&str, &str, &[&str])] = &[
    ("keepNext", "Keep and next", &["k"]),
    // JW (#1073): Y, K and N each set their flag and always move on
    ("pickNext", "Pick and next", &["y"]),
    ("rejectNext", "Reject and next", &["n"]),
    ("next", "Next frame", &["ArrowRight", "ArrowDown"]),
    ("prev", "Previous frame", &["ArrowLeft", "ArrowUp"]),
    ("edit", "Open in Develop", &["Enter", "e"]),
    ("back", "Back", &["Escape"]),
    ("stack", "Open or close the stack", &[]),
    ("winnow", "Winnow the stack", &["w"]),
    // #1098: the latched zoom at the frame under the pointer, as a double-click
    ("winnowZoom", "Winnow: zoom every photo", &["z"]),
    ("nextStack", "Next stack", &["ctrl+ArrowRight"]),
    ("prevStack", "Previous stack", &["ctrl+ArrowLeft"]),
    ("photoCopy", "Copy photo to clipboard", &["ctrl+c"]),
    // the command palette opens on its key (#1092: it was typed into the page's code, invisible to the keymap)
    ("openPalette", "Open the command palette", &["/"]),
];

/// Every action's default keys: `(action, label, keys)`, the rows' bindings first.
pub fn defaults() -> Vec<(&'static str, &'static str, Vec<&'static str>)> {
    let mut out: Vec<(&str, &str, Vec<&str>)> = COMMANDS.iter().flat_map(|c| c.bindings.iter().map(|b| (b.action, b.label, b.keys.to_vec()))).collect();
    out.extend(PAGE_KEYS.iter().map(|(a, l, k)| (*a, *l, k.to_vec())));
    out
}

/// `keymap_defaults`: what the page seeds its keymap from, `[{ action, label, keys, command? }]`.
pub fn defaults_json() -> Value {
    let mut out: Vec<Value> = COMMANDS
        .iter()
        .flat_map(|c| c.bindings.iter().map(move |b| json!({ "action": b.action, "label": b.label, "keys": b.keys, "params": serde_json::from_str::<Value>(b.params).unwrap_or(Value::Null), "command": c.id })))
        .collect();
    out.extend(PAGE_KEYS.iter().map(|(a, l, k)| json!({ "action": a, "label": l, "keys": k, "command": null })));
    Value::Array(out)
}

/// How a key is compared: the page spells a combo in lower case, a single letter in lower case, a named key as `KeyboardEvent.key` does.
fn canon(k: &str) -> String {
    k.to_lowercase()
}

/// The keys each action holds once `overrides` (`{ action: [keys] }`) lie over the defaults.
fn effective(overrides: &Map<String, Value>) -> Vec<(String, String, Vec<String>)> {
    let mut out: Vec<(String, String, Vec<String>)> = defaults().into_iter().map(|(a, l, k)| (a.to_string(), l.to_string(), k.iter().map(|s| s.to_string()).collect())).collect();
    for (action, keys) in overrides {
        let keys: Vec<String> = keys.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        match out.iter_mut().find(|(a, _, _)| a == action) {
            Some(row) => row.2 = keys,
            None => out.push((action.clone(), action.clone(), keys)),
        }
    }
    out
}

/// Every (key, first holder, second holder) in the keymap `overrides` makes.
fn clashes(overrides: &Map<String, Value>) -> Vec<(String, String, String)> {
    let all = effective(overrides);
    let mut held: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for (i, (_, _, keys)) in all.iter().enumerate() {
        let mut mine = std::collections::HashSet::new();
        for k in keys {
            let key = canon(k);
            if !mine.insert(key.clone()) {
                out.push((k.clone(), all[i].1.clone(), all[i].1.clone()));
            } else if let Some(&j) = held.get(&key) {
                out.push((k.clone(), all[j].1.clone(), all[i].1.clone()));
            } else {
                held.insert(key, i);
            }
        }
    }
    out
}

/// Refuse a keymap (`json`: the person's overrides) that puts a key on two actions, when the change is new: a clash the stored keymap already had does not
/// stop an unrelated rebind. The reason names the key and the action that has it.
pub fn check(stored: Option<&str>, json: &str) -> Result<(), String> {
    let parse = |t: &str| -> Result<Map<String, Value>, String> { serde_json::from_str::<Value>(t).map_err(|e| format!("the keymap is not JSON: {e}"))?.as_object().cloned().ok_or_else(|| "the keymap is an object of action: [keys]".to_string()) };
    let new = parse(json)?;
    let old = stored.and_then(|t| parse(t).ok()).unwrap_or_default();
    let had: std::collections::HashSet<(String, String, String)> = clashes(&old).into_iter().collect();
    match clashes(&new).into_iter().find(|c| !had.contains(c)) {
        Some((key, first, second)) if first == second => Err(format!("{second} has \"{key}\" twice.")),
        Some((key, first, second)) => Err(format!("\"{key}\" is already {first} (it cannot also be {second}). Choose another key.")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_default_key_is_held_by_two_actions() {
        assert_eq!(clashes(&Map::new()), vec![]);
    }

    #[test]
    fn the_palette_and_before_have_their_keys_in_the_one_table() {
        let all = defaults();
        assert!(all.iter().any(|(a, _, k)| *a == "openPalette" && k == &vec!["/"]));
        assert!(all.iter().any(|(a, _, k)| *a == "developBefore" && k == &vec!["\\"]));
    }

    #[test]
    fn a_key_another_action_holds_is_refused_with_the_holder_named() {
        let e = check(None, r#"{"pick":["/"]}"#).unwrap_err();
        assert!(e.contains('/') && e.contains("Open the command palette"), "{e}");
        // case does not hide a clash, and a key moved off its action frees it
        assert!(check(None, r#"{"pick":["X"]}"#).is_err());
        assert!(check(None, r#"{"reject":["F4"],"pick":["x"]}"#).is_ok());
        assert!(check(None, r#"{"openPalette":["F2"]}"#).is_ok());
        assert!(check(None, r#"{"pick":["p","p"]}"#).unwrap_err().contains("twice"));
        assert!(check(None, "[1]").is_err());
    }

    #[test]
    fn a_clash_the_stored_keymap_already_had_does_not_block_another_change() {
        let stored = r#"{"pick":["x"]}"#; // an old keymap: Pick on Reject's key
        assert!(check(Some(stored), r#"{"pick":["x"],"red":["F5"]}"#).is_ok());
        assert!(check(Some(stored), r#"{"pick":["x"],"red":["u"]}"#).is_err());
    }

    /// #1092: `keymap.set` refuses a key another action holds, naming the holder, and the stored keymap stays as it was; a free key is stored.
    #[test]
    fn the_keymap_row_refuses_a_held_key_and_keeps_the_keymap() {
        let d = std::env::temp_dir().join(format!("sl-keys1092-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let set = |json: &str| {
            let m = storylight_bus::Message::backend("keymap.set", json!({ "json": json }));
            crate::commands::execute(crate::commands::find("keymap.set").unwrap(), &cat, storylight_bus::bus(), &m)
        };
        assert!(set(r#"{"pick":["F4"]}"#).is_ok());
        assert_eq!(cat.meta_get("keymap").unwrap().as_deref(), Some(r#"{"pick":["F4"]}"#));
        let e = set(r#"{"pick":["F4"],"reject":["/"]}"#).unwrap_err();
        assert!(e.contains('/') && e.contains("Open the command palette"), "{e}");
        let e = set(r#"{"red":["\\"]}"#).unwrap_err();
        assert!(e.contains("Show before"), "{e}");
        assert_eq!(cat.meta_get("keymap").unwrap().as_deref(), Some(r#"{"pick":["F4"]}"#), "a refused keymap changes nothing");
        // Pick moved off P frees it for another action
        assert!(set(r#"{"pick":["F4"],"red":["p"]}"#).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #1092: the empty edit the page sends while Before shows (`{}`) is the edit `develop_photo_as(.., false)` (an agent's `original: true`) renders with.
    #[test]
    fn the_empty_edit_of_before_is_the_edit_of_the_original() {
        let page: crate::DevelopEdit = serde_json::from_value(json!({})).unwrap();
        let original = crate::DevelopEdit::default();
        assert_eq!(serde_json::to_string(&page).unwrap(), serde_json::to_string(&original).unwrap());
    }
}
