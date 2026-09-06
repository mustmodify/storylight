//! Dev mode in the app: the settings (kept in the catalog's `meta`, shown in
//! Settings > Advanced) and the gate. The store and the `dev_` tools themselves
//! are `crates/devtools` (`storylight-devtools`), which has no catalog and no
//! Tauri; this file only reads the setting, refuses while dev mode is off, and
//! hands the rest over. See docs/design/dev-mcp.md for where this is going (the
//! tools move to a standalone server, and this gate goes with them).

use serde_json::Value;

use storylight_catalog::Catalog;

pub use storylight_devtools::{DevSettings, SettingsView};

const META_KEY: &str = "dev_settings";

pub fn settings(cat: &Catalog) -> DevSettings {
    cat.meta_get(META_KEY)
        .ok()
        .flatten()
        .and_then(|j| serde_json::from_str::<DevSettings>(&j).ok())
        .unwrap_or_default()
        .normalised()
}

pub fn save_settings(cat: &Catalog, s: &DevSettings) -> Result<(), String> {
    let j = serde_json::to_string(&s.normalised()).map_err(|e| e.to_string())?;
    cat.meta_set(META_KEY, &j).map_err(|e| e.to_string())
}

pub fn enabled(cat: &Catalog) -> bool {
    settings(cat).dev_mode
}

/// Whether a tool is one of the dev-mode tools.
pub fn is_dev_tool(name: &str) -> bool {
    name.starts_with("dev_")
}

/// Answer one `dev_` tool call, or refuse it while dev mode is off.
pub fn call(cat: &Catalog, name: &str, args: Option<&Value>) -> Result<Value, String> {
    let s = settings(cat);
    if !s.dev_mode {
        return Err(format!(
            "{name} is a dev-mode tool and dev mode is off. Turn it on in Storylight's Settings > Advanced (Developer mode), then restart this Claude session to see the dev_ tools."
        ));
    }
    storylight_devtools::call(&s, name, args)
}

/// What the dev tab shows (see `storylight_devtools::overview`); refused while
/// dev mode is off.
pub fn overview(cat: &Catalog, status: &str, query: &str, priority: &str) -> Result<Value, String> {
    let s = settings(cat);
    if !s.dev_mode {
        return Err("The dev tab needs dev mode, and dev mode is off. Turn it on in Settings > Advanced (Developer mode).".into());
    }
    storylight_devtools::overview(&s, status, query, priority)
}

/// The settings screen's view: the stored settings and what they resolve to.
pub fn view(cat: &Catalog) -> SettingsView {
    storylight_devtools::view(&settings(cat))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::{respond, McpCtx};
    use serde_json::json;
    use std::sync::Arc;

    /// A catalog in a scratch folder (named after the test plus the process id,
    /// CONTRIBUTING 7) beside a git repo the settings can point at.
    struct Scratch {
        root: std::path::PathBuf,
        ctx: McpCtx,
    }

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let root = std::env::temp_dir().join(format!("sl-devshim-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("repo")).unwrap();
            let git = std::process::Command::new("git")
                .arg("-C")
                .arg(root.join("repo"))
                .args(["init", "-q", "-b", "main"])
                .output()
                .expect("git runs");
            assert!(git.status.success());
            let (cat, _) = Catalog::open_at(&root.join("t.slcat"), None, None).unwrap();
            Scratch { root, ctx: McpCtx { catalog: Arc::new(cat), screen: Default::default() } }
        }
        fn set(&self, dev_mode: bool, max_builds: u32) {
            save_settings(
                &self.ctx.catalog,
                &DevSettings {
                    dev_mode,
                    repo: self.root.join("repo").to_string_lossy().into_owned(),
                    worktree_root: self.root.join("wt").to_string_lossy().into_owned(),
                    max_builds,
                },
            )
            .unwrap();
        }
        fn listed(&self) -> Vec<String> {
            let r = respond(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), &self.ctx).unwrap();
            r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
        }
        fn call(&self, name: &str) -> (String, bool) {
            let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}});
            let r = respond(&msg, &self.ctx).unwrap();
            assert!(r.get("error").is_none(), "{name} got a protocol error: {r}");
            let res = &r["result"];
            (res["content"][0]["text"].as_str().unwrap_or("").to_string(), res["isError"] == json!(true))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn dev_tools_are_hidden_and_refused_while_dev_mode_is_off() {
        let w = Scratch::new("hidden");
        w.set(false, 1);
        assert!(w.listed().iter().all(|n| !n.starts_with("dev_")), "dev mode off lists no dev_ tool");
        assert!(w.listed().iter().any(|n| n == "list_collections"));
        let (t, e) = w.call("dev_list_todo");
        assert!(e && t.contains("dev mode is off"), "{t}");
        assert!(!w.root.join("repo/.git/storylight-dev.sqlite").exists(), "nothing is created while off");

        w.set(true, 1);
        let names = w.listed();
        for t in ["dev_add_todo", "dev_list_todo", "dev_update_todo", "dev_create_claim", "dev_update_claim",
                  "dev_add_status", "dev_list_status", "dev_create_build_lease", "dev_update_build_lease", "dev_list_build_lease"] {
            assert!(names.iter().any(|n| n == t), "{t} is listed in dev mode");
        }
        // The app still serves them through the crate: a call reaches the store.
        let (t, e) = w.call("dev_list_todo");
        assert!(!e, "{t}");
        assert!(w.root.join("repo/.git/storylight-dev.sqlite").exists(), "the store lives in the repo's .git");
    }

    #[test]
    fn overview_is_refused_while_dev_mode_is_off() {
        let w = Scratch::new("ov-off");
        w.set(false, 1);
        let e = overview(&w.ctx.catalog, "active", "", "").unwrap_err();
        assert!(e.contains("dev mode is off"), "{e}");
    }

    #[test]
    fn settings_round_trip_through_the_catalog_and_max_builds_is_capped() {
        let w = Scratch::new("settings");
        w.set(true, 9);
        let s = settings(&w.ctx.catalog);
        assert!(s.dev_mode);
        assert_eq!(s.max_builds, storylight_devtools::MAX_BUILDS_CAP, "never more than the cap, however high it is asked");
        assert!(s.repo.ends_with("repo"), "{}", s.repo);
        assert!(enabled(&w.ctx.catalog));
        w.set(false, 0);
        assert!(!enabled(&w.ctx.catalog));
        assert_eq!(settings(&w.ctx.catalog).max_builds, 1, "at least one build place");
    }
}
