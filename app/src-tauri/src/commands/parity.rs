//! The parity test of #1048 step 6, JW's standing rule (2026-12-05): anything that changes the catalog or a photo's files is a row of `COMMANDS` and goes
//! through the one entry point (`commands::execute`, `change.rs`'s two doors). This test fails on any other write, bar the NAMED exemptions below, each with its
//! reason and its category (CODING.md 6c: scans, analysis, seeding, import, view state, the lock window, logs and run records; each added by a Tech Lead ruling).
//!
//! Three checks, none of them a guess about what a name means:
//!  1. Tauri handlers (`handlers::HANDLERS`, Dev-1's inventory): one that writes the catalog or the photo files is a named exemption.
//!  2. Source: a call of a catalog write method (a `pub fn` of `Catalog` that goes through its writer or its transaction, read from the catalog crate itself, so a new
//!     write method is found without anyone listing it) outside `app/src-tauri/src/commands/` is a named exemption. Test modules are not scanned.
//!  3. Source: a file-system write outside `commands/` is a named exemption.
//! An exemption that no longer matches anything fails too, so the list cannot rot. An exemption is per file and method; a second call of the same method in the same
//! file is not seen (the file is the unit that was ruled on).
//!
//! `collection_unlock` and `collection_relock` ("lock window: memory only") write nothing durable: the table says `Store::Window` and the test pins it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::{handlers, Store};

/// The named exemptions of CODING.md 6c: a write to the library that the rule lets stand, each by the Tech Lead's ruling.
const EXEMPT: &[&str] = &["import", "scan", "analysis", "seeding", "view-state", "log"];
/// NOT exemptions: things the rule is not about, listed so the test can tell them from a write it must stop. A door to rows, a row's own lane step or callee, a read that
/// opens a transaction, a cache, a file the agent derives (not a photo). Nothing here changes the library on its own.
const OUTSIDE_THE_RULE: &[&str] = &["door", "row-callee", "read", "cache", "derived"];

fn known(category: &str) -> bool {
    EXEMPT.contains(&category) || OUTSIDE_THE_RULE.contains(&category)
}

/// (handler, category, reason): Tauri handlers that write the catalog or the photo files.
const EXEMPT_HANDLERS: &[(&str, &str, &str)] = &[
    ("bus_publish", "door", "the page's door onto the bus: the row of the request it carries states the exact facts"),
    ("bus_request", "door", "the page's door onto COMMANDS rows"),
    ("ingest_import", "import", "copying a card into the library"),
    ("ingest_delete_from_card", "import", "the card's own files after a verified import"),
    ("library_scan", "scan", "reading a collection's folder into the catalog"),
    ("library_seed_sidecars", "seeding", "the first read of a folder's sidecars"),
    ("library_exif", "analysis", "reading each photo's header"),
    ("library_image_stats", "analysis", "measuring each photo"),
];

/// (file under app/src-tauri/src, catalog write method, text the call line must contain ("" for any), category, reason): calls outside `commands/`.
const EXEMPT_CATALOG: &[(&str, &str, &str, &str, &str)] = &[
    ("devtools.rs", "meta_set", "", "row-callee", "the dev settings row's lane step (dev.settings.write)"),
    ("ui_writes.rs", "develop_set", "", "row-callee", "the lane step of develop.edit.set"),
    ("ui_writes.rs", "meta_set", "meta_set(\"keymap\"", "row-callee", "the keymap.set row's lane step"),
    ("ui_writes.rs", "meta_set", "meta_set(\"ui_location\"", "view-state", "the screen the person was on (ui.location.set)"),
    ("ui_writes.rs", "save_settings", "", "row-callee", "the ingest.settings.set row's lane step"),
    ("ui_writes.rs", "record_recent", "", "view-state", "recent.collection.add and recent.photo.add: the recent lists (closed group, Tech Lead)"),
    ("export.rs", "transaction", "", "read", "reads a photo's flag for the export's filename: no write"),
    ("ingest_cmds.rs", "set_name", "", "row-callee", "ingest.name.set"),
    ("ingest_cmds.rs", "collection_rename", "", "import", "the import's destination takes the event's name"),
    ("ingest_cmds.rs", "import_put", "", "import", "the import's record"),
    ("ingest_cmds.rs", "collection_add", "", "import", "the import's new collection"),
    ("ingest_cmds.rs", "import_rename_put", "", "import", "the import's rename record"),
    ("ingest_cmds.rs", "set_verify_failed", "", "import", "the import's verification marks"),
    ("ingest_cmds.rs", "set_verify_sources", "", "import", "the import's verification sources"),
    ("ingest_cmds.rs", "import_add_copy", "", "import", "the import's extra copy"),
    ("ingest_cmds.rs", "import_mark_verified", "", "import", "the import's verified mark"),
    ("ingest_cmds.rs", "replace_verify_failed", "", "import", "the import's verification marks"),
    ("landing.rs", "photo_add", "", "import", "an import's photos land in the catalog"),
    ("library_cmds.rs", "seed_dir_from_sidecars", "", "seeding", "the first read of a folder's sidecars"),
    ("library_cmds.rs", "replace_draft_stacks", "", "analysis", "the scan's grouping: replaces this collection's DRAFT stacks only; kept stacks are untouched (catalog doc and test)"),
    ("library_cmds.rs", "merge_draft_stacks", "", "analysis", "the subject-merge pass: only DRAFT, unnamed stacks that are unchanged since it looked; any other merge is dropped whole"),
    // grow_stacks_made_mid_scan: the one stack pass that DOES touch a stack the person made (JW 2026-08-29, in the code): a stack made while the scan ran takes in the ungrouped
    // photos the scan clustered with it; stacks that existed when the scan started never grow. Recorded with the person as the actor when the stack was kept.
    ("library_cmds.rs", "update_stack", "", "scan", "grow_stacks_made_mid_scan: TOUCHES A STACK THE PERSON MADE while the scan ran (JW 2026-10-04); the Tech Lead rules whether it stays"),
    ("library_cmds.rs", "transaction", "", "scan", "the same function: re-reads and writes in one transaction"),
    ("library_cmds.rs", "meta_set", "", "analysis", "the mark that the subject-merge pass ran"),
    ("library_cmds.rs", "restore_exif_capture_times", "", "scan", "puts back the capture times the grouping scan overwrote"),
    ("mcp.rs", "transaction", "", "read", "reads the next history entry to name it: no write"),
];

/// (file, file-system call, category, reason): writes to the disk outside `commands/`.
const EXEMPT_FILES: &[(&str, &str, &str, &str)] = &[
    ("applog.rs", "fs::remove_file(", "log", "the old log files"),
    ("rollup.rs", "fs::write(", "log", "the rollup's own file"),
    ("rollup.rs", "fs::rename(", "log", "the rollup's own file"),
    ("rollup.rs", "fs::remove_file(", "log", "the rollup's own file"),
    ("fills_job.rs", "fs::write(", "cache", "the fills cache"),
    ("fills_job.rs", "fs::rename(", "cache", "the fills cache"),
    ("fills_job.rs", "fs::remove_file(", "cache", "the fills cache"),
    ("library_cmds.rs", "fs::remove_dir(", "row-callee", "a row's own cleanup: removes the new folder it just made when a move failed (empty, no photo in it)"),
    ("mcp.rs", "fs::write(", "derived", "the agent's render and report files (not a photo)"),
    ("mcp.rs", "fs::remove_file(", "derived", "its own half-written render"),
    ("applog.rs", "OpenOptions::new(", "log", "the log files"),
    ("mcp.rs", "OpenOptions::new(", "derived", "the agent's render files (not a photo)"),
];

const FILE_CALLS: &[&str] = &["fs::remove_file(", "fs::remove_dir(", "fs::remove_dir_all(", "fs::rename(", "fs::copy(", "fs::write(", "OpenOptions::new(", "File::create("];

fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The non-test lines of every source file outside `commands/`, by path under `src/`: code only (comments and the test module are not scanned).
fn outside_commands() -> Vec<(String, Vec<String>)> {
    let root = src_dir();
    let mut files = Vec::new();
    walk(&root, &mut files);
    let mut out = Vec::new();
    for f in files {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        if rel.starts_with("commands/") {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
        // the test module (`#[cfg(test)]` then `mod`) ends the code; a test-only item before it (a helper) does not
        let all: Vec<&str> = text.lines().collect();
        let end = (0..all.len()).find(|&i| all[i].starts_with("#[cfg(test)]") && all.get(i + 1).is_some_and(|n| n.starts_with("mod "))).unwrap_or(all.len());
        let code: Vec<String> = all[..end].iter().filter(|l| !l.trim_start().starts_with("//")).map(|l| l.to_string()).collect();
        out.push((rel, code));
    }
    out
}

/// The `pub fn`s of `Catalog` (crates/catalog/src/lib.rs) that write: the body goes through the writer or opens a transaction.
fn catalog_write_methods() -> BTreeSet<String> {
    let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/catalog/src/lib.rs");
    let text = std::fs::read_to_string(lib).unwrap().replace("\r\n", "\n");
    let lines: Vec<&str> = text.lines().collect();
    let head = |l: &str| -> Option<(String, bool)> {
        let rest = l.strip_prefix("    ")?;
        if rest.starts_with(' ') {
            return None;
        }
        let public = rest.starts_with("pub fn ") || rest.starts_with("pub(crate) fn ");
        let rest = rest.strip_prefix("pub(crate) ").or_else(|| rest.strip_prefix("pub ")).unwrap_or(rest);
        let rest = rest.strip_prefix("async ").unwrap_or(rest);
        let name = rest.strip_prefix("fn ")?;
        Some((name.split(|c: char| !(c.is_alphanumeric() || c == '_')).next()?.to_string(), public))
    };
    let heads: Vec<(usize, String, bool)> = lines.iter().enumerate().filter_map(|(i, l)| head(l).map(|(n, p)| (i, n, p))).collect();
    let mut out = BTreeSet::new();
    for (k, (start, name, public)) in heads.iter().enumerate() {
        let end = heads.get(k + 1).map(|h| h.0).unwrap_or(lines.len());
        let body = lines[*start..end].join("\n");
        if *public && (body.contains("self.writer()") || body.contains("self.transaction(")) {
            out.insert(name.clone());
        }
    }
    out
}

#[test]
fn the_catalog_write_methods_are_found() {
    let w = catalog_write_methods();
    for known in ["transaction", "save_settings", "meta_set", "develop_set", "collection_add", "import_put"] {
        assert!(w.contains(known), "the scan of crates/catalog/src/lib.rs lost {known}: {w:?}");
    }
    assert!(!w.contains("settings") && !w.contains("history_list"), "reads are not writes: {w:?}");
}

#[test]
fn a_tauri_handler_that_writes_the_catalog_or_photos_is_a_named_exemption() {
    let writes = |e: &super::Effects| e.writes.contains(&Store::Catalog) || e.writes.contains(&Store::PhotoFiles);
    let found: BTreeSet<&str> = handlers::HANDLERS.iter().filter(|(_, e)| writes(e)).map(|(n, _)| *n).collect();
    let named: BTreeSet<&str> = EXEMPT_HANDLERS.iter().map(|(n, ..)| *n).collect();
    let new: Vec<_> = found.difference(&named).collect();
    assert!(new.is_empty(), "Tauri handlers that write the catalog or the photo files and are not a named exemption: {new:?}. A change to the library is a COMMANDS row \
        (CODING.md 6c, JW 2026-12-14); a new exemption needs the Tech Lead's ruling.");
    let stale: Vec<_> = named.difference(&found).collect();
    assert!(stale.is_empty(), "exemptions for handlers that no longer write the library: {stale:?}");
    for (_, cat, why) in EXEMPT_HANDLERS {
        assert!(known(cat) && !why.is_empty(), "{cat} {why}");
    }
    for lock in ["collection_unlock", "collection_relock"] {
        let e = handlers::HANDLERS.iter().find(|(n, _)| *n == lock).unwrap_or_else(|| panic!("{lock}")).1;
        assert_eq!(e.writes, [Store::Window], "{lock}: the lock window is memory only");
    }
}

#[test]
fn a_catalog_write_outside_commands_is_a_named_exemption() {
    let methods = catalog_write_methods();
    // every call line is matched to an entry (same file and method, and the needle in the line); a line no entry matches is new, an entry no line matches is stale
    let mut new: Vec<(String, String)> = Vec::new();
    let mut used = vec![false; EXEMPT_CATALOG.len()];
    for (file, lines) in outside_commands() {
        for l in &lines {
            for m in &methods {
                if !l.contains(&format!(".{m}(")) {
                    continue;
                }
                let mut hit = false;
                for (i, (f, em, needle, ..)) in EXEMPT_CATALOG.iter().enumerate() {
                    if *f == file && em == m && l.contains(needle) {
                        used[i] = true;
                        hit = true;
                    }
                }
                if !hit {
                    new.push((file.clone(), format!("{m}: {}", l.trim())));
                }
            }
        }
    }
    assert!(new.is_empty(), "catalog writes outside commands/ that are not a named exemption: {new:?}. Make the change a COMMANDS row (a lane step for the write, CODING.md 6c); \
        a new exemption needs the Tech Lead's ruling.");
    let stale: Vec<_> = EXEMPT_CATALOG.iter().zip(&used).filter(|(_, u)| !**u).map(|(e, _)| (e.0, e.1, e.2)).collect();
    assert!(stale.is_empty(), "exemptions that match no call any more: {stale:?}");
    for (_, _, _, cat, why) in EXEMPT_CATALOG {
        assert!(known(cat) && !why.is_empty(), "{cat} {why}");
    }
}

#[test]
fn a_file_write_outside_commands_is_a_named_exemption() {
    let mut found: BTreeSet<(String, String)> = BTreeSet::new();
    for (file, lines) in outside_commands() {
        for l in &lines {
            for call in FILE_CALLS {
                if l.contains(call) {
                    found.insert((file.clone(), call.to_string()));
                }
            }
        }
    }
    let named: BTreeSet<(String, String)> = EXEMPT_FILES.iter().map(|(f, c, ..)| (f.to_string(), c.to_string())).collect();
    let new: Vec<_> = found.difference(&named).collect();
    assert!(new.is_empty(), "file-system writes outside commands/ that are not a named exemption: {new:?}. A change to a photo's files is a COMMANDS row (CODING.md 6c); \
        a log, a cache or a derived file may be named here with the Tech Lead's ruling.");
    let stale: Vec<_> = named.difference(&found).collect();
    assert!(stale.is_empty(), "exemptions that match no call any more: {stale:?}");
}
