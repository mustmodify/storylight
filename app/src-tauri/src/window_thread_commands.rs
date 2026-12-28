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
    ("bus_request", "queues a request in the order the UI sent it (P then X); nothing waits for the reply"),
    ("library_pause_background", "publishes pause/resume in order; reordered, a scan could stay paused"),
    ("set_viewport_cursor", "atomic stores, a send to the pointer's own thread and a posted message; nothing waits"),
    // The viewport: each sends one message to the render thread (render.rs),
    // in the order the UI sent them, and returns; the thread does the drawing.
    ("set_viewport_rect", "sends to the render thread in order (the last rectangle must win)"),
    ("set_viewport_cutout", "SetWindowRgn must run on the window's own thread (a call from another thread is sent to it and can hang while it is busy); ordered with set_viewport_rect"),
    ("set_crop_tool", "sends to the render thread in order (an open queued ahead closes the tool)"),
    ("set_zoom_panes", "sends to the render thread in order (the last zoom must win)"),
    ("set_mask_overlay", "sends to the render thread in order (the last choice must win)"),
    ("set_band_overlay", "sends to the render thread in order (the last choice must win)"),
    ("set_spot_guides", "sends to the render thread in order (the last list must win)"),
    ("set_mask_overlay_style", "sends to the render thread in order (the last choice must win)"),
    ("set_viewport_surround", "parses seven characters and sends to the render thread in order (the last colour must win)"),
    // Trivial.
    ("set_window_title", "Tauri forwards the title to the window"),
    ("tasks_list", "copies a small in-memory list"),
    ("quit_app", "asks the app to exit"),
    ("close_ready", "sets a flag and asks the window to close"),
    ("build_info", "returns constants"),
    ("ui_screen_report", "stores a string in memory"),
];

/// Every `#[tauri::command]` / `#[tauri::command(...)]` that is a plain `fn`
/// without `async` among its attribute's arguments, by name. An attribute that
/// spans lines, or is followed by a blank line or a comment, is still read; one
/// whose `fn` is not found within [`SCAN_LINES`] lines is an error here, not a
/// command quietly left unchecked.
fn window_thread_commands(sources: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for text in sources {
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            let Some(attr) = l.trim().strip_prefix("#[tauri::command") else { continue };
            // The attribute up to its closing bracket, which may be lines away.
            let mut attr_text = attr.to_string();
            let mut last = i;
            while !attr_text.contains(']') {
                last += 1;
                match lines.get(last).filter(|_| last - i <= SCAN_LINES) {
                    Some(next) => {
                        attr_text.push(' ');
                        attr_text.push_str(next.trim());
                    }
                    None => panic!("window_thread_commands: no closing `]` within {SCAN_LINES} lines of `{}`", l.trim()),
                }
            }
            let close = attr_text.find(']').expect("checked above");
            // `#[tauri::command(async)]`, or `(rename_all = "..", async)`.
            if attr_text[..close].contains("async") {
                continue;
            }
            // The fn: the rest of the attribute's last line, or the next line that holds one
            // (not a comment, blank, or another attribute line).
            let rest = attr_text[close + 1..].trim();
            let f = if rest.contains("fn ") {
                rest
            } else {
                match lines[last + 1..].iter().take(SCAN_LINES).map(|s| s.trim()).find(|s| s.contains("fn ") && !s.starts_with("//")) {
                    Some(f) => f,
                    None => panic!("window_thread_commands: no `fn` within {SCAN_LINES} lines after `{}`", l.trim()),
                }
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

/// How far from a `#[tauri::command]` line its closing bracket and its `fn` may be.
const SCAN_LINES: usize = 12;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `.rs` file under `src`, subfolders included.
    fn sources() -> Vec<String> {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()) {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(std::fs::read_to_string(&p).unwrap());
                }
            }
        }
        let mut out = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
        out
    }

    /// DVT-22: a command is found whatever sits between its attribute and its `fn`: a blank
    /// line, a comment, a second attribute, an attribute spread over lines; an attribute with
    /// no `fn` after it is an error, not a skip.
    #[test]
    fn the_scanner_reads_commands_the_way_they_are_really_written() {
        let src = r#"
@@]

fn after_a_blank_line(x: u32) {}

@@(
    rename_all = "camelCase"
)]
// a comment between
fn after_a_multiline_attribute() {}

@@]
#[allow(clippy::too_many_arguments)]
fn after_another_attribute() {}

@@(
    async
)]
fn not_sync() {}

@@]
async fn also_not_sync() {}
"#
        // The attribute is spelled @@ here: this file is scanned for commands too, and the sample is not one.
        .replace("@@", &format!("#[{}", "tauri::command"));
        let found = window_thread_commands(&[src.to_string()]);
        assert_eq!(found, ["after_a_blank_line", "after_a_multiline_attribute", "after_another_attribute"]);
        let lonely = std::panic::catch_unwind(|| window_thread_commands(&["#[tauri::command]\n\n\n// nothing follows\n".to_string()]));
        assert!(lonely.is_err(), "an attribute with no fn after it is an error");
    }

    #[test]
    fn no_unlisted_command_runs_on_the_window_thread() {
        let unlisted: Vec<String> = window_thread_commands(&sources())
            .into_iter()
            .filter(|n| !ALLOWED.iter().any(|(a, _)| a == n))
            .collect();
        assert!(
            unlisted.is_empty(),
            "synchronous commands run on the window thread (CONTRIBUTING 6b): {unlisted:?}. \
             Make them async (`async fn` + spawn_blocking, or #[tauri::command(async)]), \
             or add them to ALLOWED in window_thread_commands.rs with a reason a reviewer can check."
        );
    }

    #[test]
    fn the_list_has_no_stale_entries() {
        let sync = window_thread_commands(&sources());
        let stale: Vec<&str> = ALLOWED.iter().map(|(a, _)| *a).filter(|a| !sync.iter().any(|n| n == a)).collect();
        assert!(stale.is_empty(), "listed but no longer a synchronous command; remove: {stale:?}");
    }

    #[test]
    fn the_scan_sees_sync_and_skips_async() {
        // One line, so this fixture's own text never starts a line with the
        // attribute and the scan of the real sources doesn't count it.
        let src = "#[tauri::command]\n/// doc\nfn a(x: u8) {}\n#[tauri::command]\nasync fn b() {}\n#[tauri::command(async)]\nfn c() {}\n#[tauri::command]\npub fn d() {}\n#[tauri::command(rename_all = \"snake_case\")]\nfn e() {}\n#[tauri::command(rename_all = \"snake_case\", async)]\nfn f() {}\n#[tauri::command] pub fn g() {}\n";
        assert_eq!(window_thread_commands(&[src.to_string()]), vec!["a", "d", "e", "g"]);
    }
}
