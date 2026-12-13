//! Dev mode in the app: the settings (`dev_mode` and `repo` kept in the catalog's `meta`; `max_builds` and `worktree_root` ONLY in the dev store, #1062;
//! all four shown in Settings > Advanced) and the `<dev>` tab's read of the dev store. The store
//! and the dev tools themselves are `crates/devtools` (`storylight-devtools`).
//! The tools are NOT served from here: they are the standalone server
//! `storylight-dev-mcp`, which works while the app is closed (docs/design/dev-mcp.md).
//! Dev mode now means only "show the `<dev>` tab"; the places and worktree
//! folder settings are written into the store, where every server reads them.

use serde_json::Value;

use storylight_catalog::Catalog;

pub use storylight_devtools::{DevSettings, SettingsView};

const META_KEY: &str = "dev_settings";

/// The stored settings: the defaults when none were ever saved, an ERROR when the row cannot be read or parsed. Reading a failure as
/// "the defaults" made `dev_settings_get` unable to fail, so the Settings screen's guard (an unread form is not saved over the stored
/// settings) never fired and a save after one failed read wiped the repo, worktree folder and build places (DVT-18).
/// The catalog's row holds `dev_mode` and `repo` only (#1062): `max_builds` and `worktree_root` are the store's (see `storylight_devtools::view`), so a row
/// saved by an older build, which still has them, is read with those two ignored.
pub fn settings(cat: &Catalog) -> Result<DevSettings, String> {
    match cat.meta_get(META_KEY).map_err(|e| format!("the developer settings could not be read: {e}"))? {
        None => Ok(DevSettings::default().normalised()),
        Some(j) => serde_json::from_str::<DevSettings>(&j)
            .map(|s| DevSettings { max_builds: DevSettings::default().max_builds, worktree_root: String::new(), ..s }.normalised())
            .map_err(|e| format!("the stored developer settings could not be read: {e}")),
    }
}

/// Save the settings: in the catalog (the tab, the repo folder), and the two
/// that the servers read (`max_builds`, `worktree_root`) into the dev store. The
/// store write is skipped when there is no repo to put it in yet (the settings
/// view then says why); a write that fails is an error.
pub fn save_settings(cat: &Catalog, s: &DevSettings) -> Result<(), String> {
    save_catalog_half(cat, s)?;
    save_store_half(s)
}

/// The catalog write of a save: the settings row. One write, for the command lane (`dev.settings.write`).
pub fn save_catalog_half(cat: &Catalog, s: &DevSettings) -> Result<(), String> {
    let s = s.normalised();
    // only what the app needs to find the store: the other two settings are the store's alone (#1062)
    let j = serde_json::to_string(&serde_json::json!({ "dev_mode": s.dev_mode, "repo": s.repo })).map_err(|e| e.to_string())?;
    cat.meta_set(META_KEY, &j).map_err(|e| e.to_string())
}

/// The rest of a save, which reads the disk (a git lookup) and writes the dev store's own file: off the lane.
pub fn save_store_half(s: &DevSettings) -> Result<(), String> {
    let s = s.normalised();
    // under a test the resolver refuses the real dev store (storylight_devtools::resolve, #1053), so no test writes it
    if storylight_devtools::resolve(&s).is_ok() {
        storylight_devtools::save_store_settings(&s)?;
    }
    crate::timing::configure(&s);
    Ok(())
}

/// What the dev tab shows (see `storylight_devtools::overview`); refused while
/// dev mode is off.
pub fn overview(cat: &Catalog, status: &str, query: &str, priority: &str) -> Result<Value, String> {
    let s = settings(cat)?;
    if !s.dev_mode {
        return Err("The dev tab needs dev mode, and dev mode is off. Turn it on in Settings > Advanced (Developer mode).".into());
    }
    storylight_devtools::overview(&s, status, query, priority)
}

/// The settings screen's view: the stored settings and what they resolve to.
pub fn view(cat: &Catalog) -> Result<SettingsView, String> {
    Ok(storylight_devtools::view(&settings(cat)?))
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
            let (cat, _) = Catalog::open_at(&root.join("t.slcat"), None).unwrap();
            Scratch { root, ctx: McpCtx { catalog: Arc::new(cat), screen: Default::default(), privacy: Default::default() } }
        }
        fn set(&self, dev_mode: bool, max_builds: u32) {
            // Saving the settings turns the process-wide flight recorder on or off (timing::configure). The recorder's own tests hold this lock
            // for the whole test and expect it on, so this waits for them (#810: a test of the recorder failed when this ran beside it).
            let _recorder = storylight_flight::test_lock();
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
        fn rpc(&self, method: &str, params: Value) -> Value {
            respond(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}), &self.ctx).unwrap()
        }
        fn listed(&self) -> Vec<String> {
            let r = self.rpc("tools/list", json!({}));
            r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn the_app_serves_no_dev_tool_whether_dev_mode_is_on_or_off() {
        let w = Scratch::new("no-dev-tools");
        for on in [false, true] {
            w.set(on, 1);
            let names = w.listed();
            let dev_names: Vec<String> = storylight_devtools::serve::tools().as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
            assert_eq!(dev_names.len(), 17);
            assert!(names.iter().all(|n| !dev_names.contains(n)), "dev mode {on}: no dev tool is listed: {names:?}");
            assert!(names.iter().any(|n| n == "collection_list"), "the app's own tools are still listed");
            let r = w.rpc("tools/call", json!({"name": "todo_list", "arguments": {}}));
            assert_eq!(r["error"]["code"], json!(-32602), "dev mode {on}: a dev tool call is an unknown tool here, not served: {r}");
        }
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
        let s = settings(&w.ctx.catalog).unwrap();
        assert!(s.dev_mode);
        assert_eq!(view(&w.ctx.catalog).unwrap().settings.max_builds, storylight_devtools::MAX_BUILDS_CAP, "never more than the cap, however high it is asked (the screen reads the store)");
        assert!(s.repo.ends_with("repo"), "{}", s.repo);
        w.set(false, 0);
        assert!(!settings(&w.ctx.catalog).unwrap().dev_mode);
        assert_eq!(view(&w.ctx.catalog).unwrap().settings.max_builds, 1, "at least one build place");
    }

    /// #1062: max_builds and worktree_root have ONE home, the dev store. What Settings shows is the store's, and a save changes the store's, which is what the
    /// build lease reads. (JW's Settings showed 2 while the store said 3, after a test wrote the store: incident 4152.)
    #[test]
    fn settings_shows_the_stores_build_places_and_the_catalog_keeps_no_copy() {
        let w = Scratch::new("one-home");
        w.set(true, 2);
        // the store gets another value behind the app's back (what a test's write did): the screen shows the store's
        let repo = w.root.join("repo").to_string_lossy().into_owned();
        storylight_devtools::save_store_settings(&DevSettings { dev_mode: true, repo: repo.clone(), max_builds: 3, worktree_root: w.root.join("wt").to_string_lossy().into_owned() }).unwrap();
        assert_eq!(view(&w.ctx.catalog).unwrap().settings.max_builds, 3, "a store value of 3 shows 3 in Settings");
        let leases = |w: &Scratch| storylight_devtools::call(&settings(&w.ctx.catalog).unwrap(), "build_lease_list", None).unwrap().to_string();
        assert!(leases(&w).contains("of 3 place"), "and the lease list agrees: {}", leases(&w));
        // saving 2 from the field changes what the lease list reports
        w.set(true, 2);
        assert_eq!(view(&w.ctx.catalog).unwrap().settings.max_builds, 2);
        assert!(leases(&w).contains("of 2 place"), "{}", leases(&w));
        // the catalog's row has no copy of either
        let row: Value = serde_json::from_str(&w.ctx.catalog.meta_get(META_KEY).unwrap().unwrap()).unwrap();
        assert!(row.get("max_builds").is_none() && row.get("worktree_root").is_none() && row["dev_mode"] == json!(true), "{row}");
        // a row an older build saved, with both, is read with both ignored: the store's value shows
        w.ctx.catalog.meta_set(META_KEY, &json!({ "dev_mode": true, "repo": repo, "max_builds": 1, "worktree_root": "C:/old/place" }).to_string()).unwrap();
        let s = settings(&w.ctx.catalog).unwrap();
        assert!(s.dev_mode && s.worktree_root.is_empty(), "the old worktree_root is ignored: {s:?}");
        let v = view(&w.ctx.catalog).unwrap().settings;
        assert_eq!(v.max_builds, 2, "the old max_builds is ignored: the store's shows");
        assert_eq!(v.worktree_root, w.root.join("wt").to_string_lossy(), "and so is the old worktree_root");
    }

    /// #1062 / #1053: reading the settings through the new path never reaches the real dev store under a test: with no repo named, the view refuses it.
    #[test]
    fn reading_the_settings_under_a_test_still_refuses_the_real_store() {
        let w = Scratch::new("refuse-real");
        let v = view(&w.ctx.catalog).unwrap(); // nothing saved: no repo named
        assert!(v.paths.is_none() && v.problem.as_deref().is_some_and(|p| p.contains("real dev store")), "{:?}", v.problem);
        assert_eq!(v.settings.max_builds, 1, "the defaults, not a value read from anywhere");
    }

    /// DVT-18: no row is the defaults; a row that cannot be parsed is an error, so the Settings screen leaves its form unsaved instead of
    /// overwriting the stored repo, worktree folder and build places with blanks.
    #[test]
    fn unreadable_stored_settings_are_an_error_not_the_defaults() {
        let w = Scratch::new("unreadable");
        let fresh = settings(&w.ctx.catalog).unwrap();
        assert!(!fresh.dev_mode && fresh.max_builds >= 1, "never saved: the defaults");
        w.ctx.catalog.meta_set(META_KEY, "{not json").unwrap();
        let e = settings(&w.ctx.catalog).unwrap_err();
        assert!(e.contains("could not be read"), "{e}");
        assert!(view(&w.ctx.catalog).is_err(), "and the view the screen reads says so too");
        assert!(overview(&w.ctx.catalog, "active", "", "").is_err());
    }

    #[test]
    fn saving_the_settings_puts_the_places_and_the_worktree_folder_in_the_store_for_the_servers() {
        let w = Scratch::new("to-store");
        w.set(true, 2);
        let db = w.root.join("repo/.git/storylight-dev.sqlite");
        assert!(db.exists(), "the save created the store");
        let value = |k: &str| storylight_devtools::store_value(&db, k);
        assert_eq!(value("max_builds"), Some("2".to_string()));
        assert_eq!(value("worktree_root"), Some(w.root.join("wt").to_string_lossy().into_owned()));
        // And a settings save with no repo to write into still saves.
        // (this save too turns the process-wide recorder off, with no repo to find a store in: under the recorder's lock like `set` above, #810)
        let _recorder = storylight_flight::test_lock();
        save_settings(&w.ctx.catalog, &DevSettings { dev_mode: true, repo: w.root.join("nope").to_string_lossy().into_owned(), ..Default::default() }).unwrap();
        assert!(settings(&w.ctx.catalog).unwrap().dev_mode);
    }
}
