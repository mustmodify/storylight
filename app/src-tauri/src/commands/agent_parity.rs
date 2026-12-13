//! Parity between the person and the agent (#1048 step 7, JW 248: "agents should be able to 'press' all the buttons I can press and vice-versa").
//!
//! Two tests, both over the rows of `COMMANDS` that CHANGE THE LIBRARY (their `Effects` write the catalog or the photo files; a read, a toggle of the view and a lookup are
//! outside the rule):
//!  1. Agent -> person: every such row has a way for the person to press it: the page sends its topic (`Bus.request("<id>"...)`, any use of the id in `ui/`), or one of its
//!     bindings has a key. A row that has none is on `NO_BUTTON` with its reason (an agent-specific row, ruled).
//!  2. Person -> agent: every such row is offered to agents (`mcp` is `Some`, so `command_list` shows it and `command_run` runs it), or is on `PERSON_ONLY` (a Tech Lead
//!     ruling each: the lock rows, whose password never goes over the bus; a developer tool) or `NOT_OFFERED_YET` (a gap that has no ruling yet: 'not offered' is not a
//!     decision, it is a to-do, and the list is pinned so that a new row cannot join it unseen).
//! A stale entry (the row is not in that state any more) fails, so the lists cannot rot. This is the same shape as `parity.rs` (step 6), which keeps the writes that are
//! not rows out of the code.
//!
//! "The page sends it" means the id appears in a file under `ui/`: it does not prove a visible control reaches it; the ui-smoke checks that press the controls do.

use std::path::Path;

use super::list::COMMANDS;
use super::{CommandSpec, Store};

/// (row, reason): rows that change the library and have no button on purpose (agent-specific; Tech Lead).
const NO_BUTTON: &[(&str, &str)] = &[];

/// (row, reason): rows the person can press and agents cannot, BY RULING.
const PERSON_ONLY: &[(&str, &str)] = &[
    ("collection.lock.set", "password-bearing (Tech Lead 4082): the password never goes over the bus, the person's page holds the token"),
    ("collection.lock.remove", "password-bearing (Tech Lead 4082): the password never goes over the bus, the person's page holds the token"),
    ("ingest.card.delete.run", "deletes photo files: never offered (hard rule 1, Tech Lead 4349)"),
];

/// (row, why it is here): rows the person can press and agents cannot, with NO ruling yet. Each is a to-do for the Tech Lead: offer it (an agent face, `mcp: Some`), or rule
/// it person-only with a reason. Pinned, so a new row cannot join it unseen.
const NOT_OFFERED_YET: &[&str] = &[
    "ingest.import.run", // #1077 (LOW, JW 323) gives it an agent face
    "label.name.set",
    "photo.remove.run",
    "photo.restore.run",
    "photo.delete.run",
    "collection.privacy.set",
    "collection.statuses.set",
    "auto.runs.remove",
    "develop.auto.strength.set",
    "develop.mask.flatten.run",
    "catalog.damage.close",
    "library.verify.remove",
    "dev.settings.set",
    "describe.words.set",
    "hdr.output.render",
    "hdr.region.set",
    "ingest.event.merge.run",
    "ingest.event.split.run",
    "ingest.event.edits.reset",
    "ingest.event.folder.set",
    "keymap.set",
    "ingest.settings.set",
    "ingest.name.set",
];

fn changes_the_library(c: &CommandSpec) -> bool {
    c.effects.writes.contains(&Store::Catalog) || c.effects.writes.contains(&Store::PhotoFiles)
}

/// Everything under `ui/` (the page's scripts), as one text.
fn page_source() -> String {
    fn walk(dir: &Path, out: &mut String) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "js") {
                out.push_str(&std::fs::read_to_string(&p).unwrap());
                out.push('\n');
            }
        }
    }
    let mut s = String::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui"), &mut s);
    s
}

fn has_a_button(c: &CommandSpec, page: &str) -> bool {
    page.contains(&format!("\"{}\"", c.id)) || page.contains(&format!("'{}'", c.id)) || c.bindings.iter().any(|b| !b.keys.is_empty())
}

/// #1074 (JW 327: "The sliders and the MCP tools to do the same thing should use the same command"): one command per action. Each pair here WAS two rows, a page-only
/// one and the row an agent has; the first is gone and the page sends the survivor. (`page_only_id`, `surviving_id`). A new pair is added with its removal, never a
/// duplicate kept: the old id may not be a row, may not be sent by the page, and the survivor is offered to agents.
const ONE_COMMAND_PER_ACTION: &[(&str, &str)] = &[("develop.edit.set", "develop.set")];

#[test]
fn a_removed_duplicate_is_not_a_row_and_the_page_does_not_send_it_and_its_survivor_is_offered_to_agents() {
    let page = page_source();
    for (gone, survivor) in ONE_COMMAND_PER_ACTION {
        assert!(COMMANDS.iter().all(|c| c.id != *gone), "{gone} is a row again: the action is {survivor}\x27s");
        assert!(!page.contains(&format!("\"{gone}\"")) && !page.contains(&format!("'{gone}'")), "the page sends {gone}: send {survivor}");
        let c = COMMANDS.iter().find(|c| c.id == *survivor).unwrap_or_else(|| panic!("{survivor} is not a row"));
        assert!(c.mcp.is_some(), "{survivor} is the agents\x27 command for the action");
    }
}

/// #1074: the page's own Tauri commands (`#[tauri::command]`) are a second door beside the rows (JW 6c: what changes the catalog or a photo file has ONE entry point, a row). Measured
/// 12-17: 73 of them; the writes moved into rows in #1048 but one: `ingest_import`, which writes through the helper it calls. This pins it: a Tauri command that calls a catalog
/// write or writes, moves or removes a file, in its own body OR in the body of a function it calls by name (one level down), is listed here with the reason, or it fails. A write
/// two levels down is not seen by this text scan: the call chain is the thing to read in review.
/// (file, Tauri fn, reason). The list may only get shorter.
const TAURI_DOOR_WRITERS: &[(&str, &str, &str)] = &[("ingest_cmds.rs", "ingest_import", "the import entry is a Tauri command, not a row; becoming ingest.import.run (#1074)")];

#[test]
fn a_tauri_command_does_not_write_the_catalog_or_a_file_in_its_own_body_or_one_call_down() {
    const WRITES: &[&str] = &[
        ".transaction(", ".photo_add(", ".photo_forget(", ".collection_add(", ".collection_rename(", ".collection_insert(", ".record_recent(", ".meta_set(", ".develop_set(",
        ".develop_write(", ".save_settings(", ".mask_raster_put(", "fs::write(", "fs::remove_file(", "fs::remove_dir_all(", "fs::remove_dir(", "fs::rename(", "fs::copy(",
        "fs::create_dir_all(", "File::create(", ".set_flag(", ".set_label(", ".set_caption(", ".set_score(", ".set_shortlisted(", ".set_tag_edit(", ".set_stats(",
        ".set_last_change(", ".clear_last_change(", ".collection_set_", ".set_decode_error(", ".clear_verify_failed(", ".sidecar_mark_clean(", ".collection_remove(", ".photo_remove(",
    ];
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    /// The text of the fn that starts at line `j`, by its braces.
    fn body_from(lines: &[&str], j: usize, end: usize) -> (String, usize) {
        let (mut depth, mut started, mut body) = (0i64, false, String::new());
        let mut k = j;
        while k < end {
            for ch in lines[k].chars() {
                match ch {
                    '{' => {
                        depth += 1;
                        started = true;
                    }
                    '}' => depth -= 1,
                    _ => {}
                }
            }
            body.push_str(lines[k]);
            body.push('\n');
            if started && depth == 0 {
                break;
            }
            if !started && lines[k].trim_end().ends_with(';') {
                break;
            }
            k += 1;
        }
        (body, k)
    }
    let mut files = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let mut fns: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    let mut tauri: Vec<(String, String, String)> = Vec::new(); // (file, name, body)
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
        let lines: Vec<&str> = text.lines().collect();
        // the test module is the first `#[cfg(test)]` that is followed by a `mod`
        let end = (0..lines.len()).find(|&i| lines[i] == "#[cfg(test)]" && lines.get(i + 1).is_some_and(|l| l.trim_start().starts_with("mod ") || l.trim_start().starts_with("pub mod "))).unwrap_or(lines.len());
        let file = f.file_name().unwrap().to_string_lossy().to_string();
        for i in 0..end {
            let t = lines[i].trim_start();
            let Some(at) = t.find("fn ") else { continue };
            let head = &t[..at];
            if !(head.is_empty() || head == "pub " || head.starts_with("pub(") || head == "async " || head == "pub async " || head.starts_with("pub(crate) ")) {
                continue;
            }
            let Some(name) = t[at + 3..].split(['(', '<']).next().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) else { continue };
            let (body, _) = body_from(&lines, i, end);
            let is_tauri = (1..=2).any(|b| i >= b && lines[i - b].trim_start().starts_with("#[tauri::command"));
            if is_tauri {
                tauri.push((file.clone(), name.clone(), body.clone()));
            }
            fns.entry(name).or_default().push(body);
        }
    }
    assert!(tauri.len() > 50, "the scan found only {} Tauri commands", tauri.len());
    let mut found = Vec::new();
    for (file, name, body) in &tauri {
        let listed = TAURI_DOOR_WRITERS.iter().any(|(fl, n, why)| fl == file && n == name && !why.is_empty());
        let mut hit: Option<String> = WRITES.iter().find(|w| body.contains(**w)).map(|w| format!("calls {w}"));
        if hit.is_none() {
            let calls: std::collections::BTreeSet<&str> = body
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .filter(|w| !w.is_empty() && fns.contains_key(*w) && *w != name.as_str())
                .collect();
            'calls: for c in calls {
                // only a call of a function by its name (`helper(` or `path::helper(`), not a method of that name (`x.set(`): a method name is shared by too many types to follow
                let needle = format!("{c}(");
                let called = body.match_indices(&needle).any(|(at, _)| !body[..at].ends_with(|ch: char| ch == '.' || ch.is_ascii_alphanumeric() || ch == '_'));
                if !called {
                    continue;
                }
                for helper in &fns[c] {
                    if let Some(w) = WRITES.iter().find(|w| helper.contains(**w)) {
                        hit = Some(format!("calls {c}, which calls {w}"));
                        break 'calls;
                    }
                }
            }
        }
        match (hit, listed) {
            (Some(h), false) => found.push(format!("{file}: {name} {h}")),
            (None, true) => panic!("{file}: {name} is listed in TAURI_DOOR_WRITERS but no longer writes: remove it from the list"),
            _ => {}
        }
    }
    assert!(found.is_empty(), "Tauri commands that write (a second door; make it a row, or list it in TAURI_DOOR_WRITERS with the Tech Lead's ruling): {found:?}");
    for (fl, n, why) in TAURI_DOOR_WRITERS {
        assert!(!why.is_empty() && tauri.iter().any(|(f, m, _)| f == fl && m == n), "{fl} {n}: a listed Tauri writer needs its reason and must be a Tauri command");
    }
}

#[test]
fn every_row_that_changes_the_library_has_a_button_or_is_named_agent_specific() {
    let page = page_source();
    let writers: Vec<&CommandSpec> = COMMANDS.iter().filter(|c| changes_the_library(c)).collect();
    assert!(writers.len() > 20, "the scan of COMMANDS found only {} rows that change the library", writers.len());
    let none: Vec<&str> = writers.iter().filter(|c| !has_a_button(c, &page)).map(|c| c.id).filter(|id| !NO_BUTTON.iter().any(|(n, _)| n == id)).collect();
    assert!(none.is_empty(), "rows that change the library and have no button, key or page sender: {none:?}. The person must be able to press what an agent can (JW 248): give it a button, \
        or name it in NO_BUTTON with the Tech Lead's ruling that it is agent-specific.");
    for (id, why) in NO_BUTTON {
        let c = COMMANDS.iter().find(|c| c.id == *id).unwrap_or_else(|| panic!("NO_BUTTON names {id}, which is not a row"));
        assert!(!has_a_button(c, &page) && changes_the_library(c) && !why.is_empty(), "{id} is on NO_BUTTON but has a button or no longer changes the library");
    }
}

#[test]
fn every_row_that_changes_the_library_is_offered_to_agents_or_is_named() {
    let writers: Vec<&CommandSpec> = COMMANDS.iter().filter(|c| changes_the_library(c)).collect();
    let hidden: Vec<&str> = writers.iter().filter(|c| c.mcp.is_none()).map(|c| c.id).collect();
    let named = |id: &str| PERSON_ONLY.iter().any(|(n, _)| *n == id) || NOT_OFFERED_YET.contains(&id);
    let new: Vec<&&str> = hidden.iter().filter(|id| !named(id)).collect();
    assert!(new.is_empty(), "rows that change the library and are not offered to agents (mcp: None) and not named: {new:?}. An agent must be able to press what the person can \
        (JW 248): give the row an agent face, or name it in PERSON_ONLY with a ruling.");
    // a stale entry: the row is gone, is offered now, or no longer changes the library
    let stale: Vec<&str> = PERSON_ONLY.iter().map(|(n, _)| *n).chain(NOT_OFFERED_YET.iter().copied()).filter(|id| !hidden.contains(id)).collect();
    assert!(stale.is_empty(), "named as not offered to agents, but offered, not a row, or no longer changing the library: {stale:?}");
    for (id, why) in PERSON_ONLY {
        assert!(!why.is_empty() && !NOT_OFFERED_YET.contains(id), "{id}");
    }
    assert_eq!(NOT_OFFERED_YET.len(), 23, "the list of rows with no ruling changed: a row joined it (a new one needs a ruling), or one was offered or ruled: update the count");
}

#[test]
fn every_row_offered_to_agents_is_listed_to_them_and_one_that_is_not_is_refused() {
    // `command_list` and `command_run` both filter on `mcp.is_some()` (mcp.rs); the rows that write and are offered are exactly the complement of the two lists above.
    let offered = COMMANDS.iter().filter(|c| changes_the_library(c) && c.mcp.is_some()).count();
    let hidden = COMMANDS.iter().filter(|c| changes_the_library(c) && c.mcp.is_none()).count();
    assert_eq!(hidden, PERSON_ONLY.len() + NOT_OFFERED_YET.len());
    assert!(offered > 20, "{offered} rows that change the library are offered to agents");
}
