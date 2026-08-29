//! The commands still allowed to run on the window's thread, and a test that
//! fails on any other.
//!
//! JW's rule (CONTRIBUTING §6b): no synchronous work on the window's thread.
//! In Tauri v2 a plain `#[tauri::command] fn` runs there, so every command is
//! `async fn` or `#[tauri::command(async)]` unless it is listed here with its
//! reason. Adding to this list needs a reason a reviewer can check.

/// (command, why it is still synchronous)
const ALLOWED: &[(&str, &str)] = &[
    // Order is the point, and the work is only a hand-off.
    ("bus_publish", "hands a message to the bus in the order the UI sent it"),
    ("bus_request", "queues a request in the order the UI sent it (P then X); the reply is awaited by the async bus_await"),
    ("library_pause_background", "publishes pause/resume in order; reordered, a scan could stay paused"),
    ("set_viewport_cursor", "one atomic store"),
    // Trivial.
    ("set_window_title", "Tauri forwards the title to the window"),
    ("tasks_list", "copies a small in-memory list"),
    ("startup_error", "reads a OnceLock"),
    ("quit_app", "asks the app to exit"),
    ("build_info", "returns constants"),
    ("ui_screen_report", "stores a string in memory"),
    ("prefetch_decode", "checks the cache and spawns decode threads; the decodes run off this thread"),
    ("clear_decode_cache", "empties a three-entry cache"),
    // The viewport. They share one lock on the main thread today; TODO #166(a)
    // moves them to a render thread.
    ("set_viewport_rect", "viewport: TODO #166(a)"),
    ("open_preview", "viewport: TODO #166(a)"),
    ("set_params", "viewport: TODO #166(a)"),
    ("set_crop_tool", "viewport: TODO #166(a)"),
    ("set_zoom_panes", "viewport: TODO #166(a)"),
    ("histogram", "viewport: TODO #166(a); ~96 ms on the window thread"),
    // Small catalog reads whose callers don't guard against a late reply yet:
    // async, an old reply could overwrite a newer one. TODO #166(d).
    ("ingest_settings", "catalog read, unguarded caller: TODO #166(d)"),
    ("ingest_destination", "catalog read, unguarded caller: TODO #166(d)"),
    ("library_flags", "catalog read: TODO #166(d)"),
    ("library_dims", "catalog read: TODO #166(d)"),
    ("keymap_get", "catalog read: TODO #166(d)"),
    ("ui_location_get", "catalog read: TODO #166(d)"),
    // Writes whose order matters (the last edit must win); they need a
    // sequenced queue before going async. TODO #166(d).
    ("develop_save", "catalog write, order matters: TODO #166(d)"),
    ("ingest_save_settings", "catalog write, order matters: TODO #166(d)"),
    ("ingest_set_name", "catalog write, order matters: TODO #166(d)"),
    ("ingest_relink", "catalog write, order matters: TODO #166(d)"),
    ("record_recent_collection", "catalog write, order matters: TODO #166(d)"),
    ("record_recent_photo", "catalog write, order matters: TODO #166(d)"),
    ("keymap_set", "catalog write, order matters: TODO #166(d)"),
    ("ui_location_set", "catalog write, order matters: TODO #166(d)"),
    ("log_ui", "appends one line to the log, in order: TODO #166(d)"),
];

/// Every `#[tauri::command]` in `src` that is a plain `fn`, by name.
fn sync_commands(sources: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for text in sources {
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if l.trim() != "#[tauri::command]" {
                continue;
            }
            // The fn line, past any further attributes or doc comments.
            let Some(f) = lines[i + 1..].iter().map(|s| s.trim()).find(|s| !s.starts_with('#') && !s.starts_with("//")) else {
                continue;
            };
            if f.contains("async fn") {
                continue;
            }
            if let Some(rest) = f.split("fn ").nth(1) {
                let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                found.push(name);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources() -> Vec<String> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "rs"))
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect()
    }

    #[test]
    fn no_unlisted_command_runs_on_the_window_thread() {
        let unlisted: Vec<String> = sync_commands(&sources())
            .into_iter()
            .filter(|n| !ALLOWED.iter().any(|(a, _)| a == n))
            .collect();
        assert!(
            unlisted.is_empty(),
            "synchronous commands run on the window thread (CONTRIBUTING 6b): {unlisted:?}. \
             Make them async (`async fn` + spawn_blocking, or #[tauri::command(async)]), \
             or add them to ALLOWED in sync_commands.rs with a reason a reviewer can check."
        );
    }

    #[test]
    fn the_list_has_no_stale_entries() {
        let sync = sync_commands(&sources());
        let stale: Vec<&str> = ALLOWED.iter().map(|(a, _)| *a).filter(|a| !sync.iter().any(|n| n == a)).collect();
        assert!(stale.is_empty(), "listed but no longer a synchronous command; remove: {stale:?}");
    }

    #[test]
    fn the_scan_sees_sync_and_skips_async() {
        let src = "#[tauri::command]\n/// doc\nfn a(x: u8) {}\n#[tauri::command]\nasync fn b() {}\n#[tauri::command(async)]\nfn c() {}\n#[tauri::command]\npub fn d() {}\n";
        assert_eq!(sync_commands(&[src.to_string()]), vec!["a", "d"]);
    }
}
