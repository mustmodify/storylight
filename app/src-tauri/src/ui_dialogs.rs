//! Checks that the UI's dialogs can run.
//!
//! The dialog plugin only runs a command its capability allows
//! (capabilities/default.json), and `window.confirm` is not a real dialog
//! here: the plugin replaces it with a call to a command this plugin version
//! doesn't have. That call returns a Promise, which is truthy, so a guard like
//! `if (!confirm(..)) return` used to go ahead without asking. The UI asks
//! through `askUser` (ui/main.js) instead.

#[cfg(test)]
mod tests {
    use std::path::Path;

    fn ui_sources() -> Vec<(String, String)> {
        let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
        std::fs::read_dir(&ui)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "js"))
            .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap()))
            .collect()
    }

    /// The plugin commands each dialog API calls, and the permission that
    /// allows it (tauri-plugin-dialog's guest JS).
    const API: &[(&str, &str)] = &[
        ("open", "dialog:allow-open"),
        ("save", "dialog:allow-save"),
        ("message", "dialog:allow-message"),
        ("ask", "dialog:allow-message"),
        ("confirm", "dialog:allow-message"),
    ];

    /// What `dialog:default` grants (its permissions/default.toml).
    const DEFAULT: &[&str] = &["dialog:allow-message", "dialog:allow-save", "dialog:allow-open"];

    #[test]
    fn every_dialog_the_ui_uses_is_allowed() {
        let cap = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities/default.json")).unwrap();
        let cap: serde_json::Value = serde_json::from_str(&cap).unwrap();
        let granted: Vec<String> = cap["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str().map(str::to_string))
            .flat_map(|p| if p == "dialog:default" { DEFAULT.iter().map(|s| s.to_string()).collect() } else { vec![p] })
            .collect();
        let mut missing = Vec::new();
        for (file, text) in ui_sources() {
            for (api, perm) in API {
                let used = text.contains(&format!("__TAURI__.dialog.{api}("))
                    || (text.contains("window.__TAURI__.dialog") && text.contains(&format!("{{ {api} }}")))
                    || text.contains(&format!("const {{ {api} }} = window.__TAURI__.dialog"));
                if used && !granted.iter().any(|g| g == perm) {
                    missing.push(format!("{file} uses dialog.{api}, which needs {perm}"));
                }
            }
        }
        assert!(missing.is_empty(), "add to capabilities/default.json: {missing:?}");
    }

    #[test]
    fn nothing_calls_window_confirm() {
        let mut bad = Vec::new();
        for (file, text) in ui_sources() {
            for (i, line) in text.lines().enumerate() {
                let t = line.trim_start();
                if t.starts_with("//") || t.starts_with("window.confirm =") {
                    continue;
                }
                // `confirm(` not preceded by a letter, digit, `_` or `.`.
                let hit = line.match_indices("confirm(").any(|(at, _)| {
                    line[..at].chars().last().is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'))
                });
                if hit {
                    bad.push(format!("{file}:{}: {}", i + 1, t));
                }
            }
        }
        assert!(bad.is_empty(), "window.confirm doesn't ask here (it answers yes); use askUser: {bad:?}");
    }

    #[test]
    fn the_scan_sees_a_bare_confirm() {
        let line = "  if (!confirm(`Delete?`)) return;";
        let hit = line.match_indices("confirm(").any(|(at, _)| {
            line[..at].chars().last().is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'))
        });
        assert!(hit);
        let line = "return (await window.__TAURI__.dialog.confirm(message)) === true;";
        let hit = line.match_indices("confirm(").any(|(at, _)| {
            line[..at].chars().last().is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'))
        });
        assert!(!hit);
    }
}
