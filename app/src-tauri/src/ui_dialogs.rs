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

    /// The names a destructure of the dialog API takes: `const { open, save } = window.__TAURI__.dialog`
    /// gives `open` and `save` (a rename, `open: pick`, still names `open`). SHL-56: the check used to
    /// recognise only a destructure of one name.
    pub(super) fn destructured_dialog_names(text: &str) -> Vec<String> {
        let mut names = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find("= window.__TAURI__.dialog") {
            let head = &rest[..at];
            if let (Some(open), Some(close)) = (head.rfind('{'), head.rfind('}')) {
                if open < close && head[close..].trim() == "}" {
                    for part in head[open + 1..close].split(',') {
                        let name = part.split(':').next().unwrap_or("").trim();
                        if !name.is_empty() {
                            names.push(name.to_string());
                        }
                    }
                }
            }
            rest = &rest[at + 1..];
        }
        names
    }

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
            let destructured = destructured_dialog_names(&text);
            for (api, perm) in API {
                let used = text.contains(&format!("__TAURI__.dialog.{api}(")) || destructured.iter().any(|n| n == api);
                if used && !granted.iter().any(|g| g == perm) {
                    missing.push(format!("{file} uses dialog.{api}, which needs {perm}"));
                }
            }
        }
        assert!(missing.is_empty(), "add to capabilities/default.json: {missing:?}");
    }

    /// SHL-56: a destructure of several names is read name by name (it used to match only one name).
    #[test]
    fn a_destructure_of_several_dialog_names_is_seen_name_by_name() {
        let names = destructured_dialog_names("const { open, save: pick, message } = window.__TAURI__.dialog;\nconst { ask } = window.__TAURI__.dialog;");
        assert_eq!(names, vec!["open", "save", "message", "ask"]);
        assert!(destructured_dialog_names("const x = window.__TAURI__.dialog.confirm;").is_empty());
        assert!(destructured_dialog_names("const { a } = other; const y = window.__TAURI__.dialog").is_empty(), "the brace must belong to this destructure");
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
