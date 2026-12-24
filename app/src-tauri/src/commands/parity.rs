//! The parity test of #1048 step 6, JW's standing rule (2026-12-05): anything that changes the catalog or a photo's files is a row of `COMMANDS` and goes
//! through the one entry point (`commands::execute`, `change.rs`'s two doors). This test fails on any other write, bar the NAMED exemptions below, each with its
//! reason and its category (CODING.md 6c: scans, analysis, seeding, import, view state, the lock window, logs and run records; each added by a Tech Lead ruling).
//!
//! Three checks, none of them a guess about what a name means:
//!  1. Tauri handlers (`handlers::HANDLERS`, Dev-1's inventory): one that writes the catalog or the photo files is a named exemption.
//!  2. Source: a call of a catalog write method outside `app/src-tauri/src/commands/` is a named exemption. The write methods are READ from every file of the catalog
//!     crate that has an `impl Catalog` (a `pub fn` whose body goes through the writer or a transaction, or calls such a method), so a new one is found without anyone
//!     listing it. Each exemption pins HOW MANY call lines it covers, so a second call (in the same file) is looked at too.
//!  3. Source: a file-system write outside `commands/`, or a call of one of our own photo-file writers (the recycle bin, the sidecar writer, the importer's copy and
//!     card delete), is a named exemption, with its count.
//! Test code is not scanned: each `#[cfg(test)]` ITEM (a `mod` to its closing brace, or the one item after the attribute) is skipped, and the code around it is read.
//! An exemption that no longer matches anything fails too, so the list cannot rot. The planted tests at the end show each blind spot is closed.
//!
//! Categories: `EXEMPT` are real exemptions of the rule (a Tech Lead ruling each); `OUTSIDE_THE_RULE` are not exemptions at all (a door onto rows, a row's own lane step
//! or callee, a read, a cache, a derived file). `the_real_exemptions_are_counted` pins how many real ones there are, so the count is readable and a new one is looked at.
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
    ("library_scan", "scan", "reading a collection's folder into the catalog"),
    ("library_seed_sidecars", "seeding", "the first read of a folder's sidecars"),
    ("library_exif", "analysis", "reading each photo's header"),
    ("library_image_stats", "analysis", "measuring each photo"),
];

/// (file under app/src-tauri/src, catalog write method, text the call line must contain ("" for any), how many call lines, category, reason): calls outside `commands/`.
const EXEMPT_CATALOG: &[CatalogEx] = &[
    ("devtools.rs", "meta_set", "", 1, "row-callee", "the dev settings row's lane step (dev.settings.write)"),
    ("ui_writes.rs", "meta_set", "meta_set(\"keymap\"", 1, "row-callee", "the keymap.set row's lane step"),
    ("ui_writes.rs", "meta_set", "meta_set(\"ui_location\"", 1, "view-state", "the screen the person was on (ui.location.set)"),
    ("ui_writes.rs", "save_settings", "", 1, "row-callee", "the ingest.settings.set row's lane step"),
    ("ui_writes.rs", "record_recent", "", 2, "view-state", "recent.collection.add and recent.photo.add: the recent lists (closed group, Tech Lead)"),
    ("export.rs", "transaction", "", 1, "read", "reads a photo's flag for the export's filename: no write"),
    ("ingest_cmds.rs", "set_name", "", 2, "row-callee", "ingest.name.set"),
    ("ingest_cmds.rs", "collection_rename", "", 1, "import", "the import's destination takes the event's name"),
    ("ingest_cmds.rs", "import_put", "", 2, "import", "the import's record"),
    ("ingest_cmds.rs", "collection_add", "", 1, "import", "the import's new collection"),
    ("ingest_cmds.rs", "import_rename_put", "", 1, "import", "the import's rename record"),
    ("ingest_cmds.rs", "set_verify_failed", "", 1, "import", "the import's verification marks"),
    ("ingest_cmds.rs", "set_verify_sources", "", 1, "import", "the import's verification sources"),
    ("ingest_cmds.rs", "import_add_copy", "", 1, "import", "the import's extra copy"),
    ("ingest_cmds.rs", "import_mark_verified", "", 1, "import", "the import's verified mark"),
    ("ingest_cmds.rs", "replace_verify_failed", "", 1, "import", "the import's verification marks"),
    ("landing.rs", "photo_add", "", 1, "import", "an import's photos land in the catalog"),
    ("library_cmds.rs", "seed_dir_from_sidecars", "", 1, "seeding", "the first read of a folder's sidecars"),
    ("library_cmds.rs", "replace_draft_stacks", "", 1, "analysis", "the scan's grouping: replaces this collection's DRAFT stacks only; kept stacks are untouched (catalog doc and test)"),
    ("library_cmds.rs", "merge_draft_stacks", "", 1, "analysis", "the subject-merge pass: only DRAFT, unnamed stacks that are unchanged since it looked; any other merge is dropped whole"),
    // grow_stacks_made_mid_scan: the one stack pass that DOES touch a stack the person made (JW 2026-08-29, in the code): a stack made while the scan ran takes in the ungrouped
    // photos the scan clustered with it; stacks that existed when the scan started never grow. Recorded with the person as the actor when the stack was kept.
    ("library_cmds.rs", "update_stack", "", 1, "scan", "grow_stacks_made_mid_scan, the ONE named case that touches a stack the person made (Tech Lead): a stack made while the scan ran takes in the photos the scan clustered with it; per the code comment of JW 2026-10-04, stacking from the partial results is a head start, not a final say. Any other pass that touches a stack the person made becomes a row"),
    ("library_cmds.rs", "transaction", "", 1, "scan", "the same function: re-reads and writes in one transaction"),
    ("library_cmds.rs", "meta_set", "", 1, "analysis", "the mark that the subject-merge pass ran"),
    ("missing.rs", "note_listing", "", 1, "analysis", "what a listing of a folder did not find: nothing of the person's, remade by the next listing (#1157, Tech Lead)"),
    ("missing.rs", "forget_missing", "", 1, "analysis", "drops that record when the folder cannot be listed; remade by the next listing (#1157, Tech Lead)"),
    ("library_cmds.rs", "restore_exif_capture_times", "", 1, "scan", "puts back the capture times the grouping scan overwrote"),
    ("mcp.rs", "transaction", "", 1, "read", "reads the next history entry to name it: no write"),
    // the scan's own writes (a folder read into the catalog: photos, capture times, the draft grouping)
    ("library_cmds.rs", "add_draft_stacks", "", 1, "scan", "the scan's grouping: adds DRAFT stacks"),
    ("library_cmds.rs", "place_loose", "", 1, "scan", "the scan's grouping: the photos no stack took"),
    ("library_cmds.rs", "load_images", "", 1, "scan", "the scan's reading of a folder into photos"),
    ("library_cmds.rs", "set_mtimes", "", 1, "scan", "the scan's file times"),
    ("library_cmds.rs", "walk_register", "", 1, "scan", "the scan's walk of a folder (registers collections and photos)"),
    ("library_cmds.rs", "set_exif_rows", "", 1, "analysis", "the EXIF pass: each photo's header read into the catalog"),
    ("main.rs", "prune_excluded_collections", "", 1, "scan", "startup: drops collections the walk rules now exclude (Tech Lead 4331 (f))"),
    ("main.rs", "set_decode_error", "", 1, "analysis", "marks a photo that could not be decoded (what the analysis found)"),
    ("main.rs", "content_key", "", 1, "analysis", "the content-key provider: a hash of a file's bytes, cached"),
    ("main.rs", "meta_take", "", 2, "log", "reads and clears the note a startup re-key left (a run record)"),
    ("main.rs", "checkpoint_truncate", "", 1, "cache", "database maintenance: folds the write-ahead log into the file; no content changes"),
    ("privacy.rs", "set_collection_lock", "", 2, "row-callee", "collection.lock.set and collection.lock.remove: the lock rows' lane steps (the token carries the hash)"),
    ("tag_index.rs", "set_photo_tags", "", 2, "analysis", "rebuilds the tags column (the search index) from the photos' tags"),
    ("tag_index.rs", "tag_rules_done", "", 2, "analysis", "marks which tag rules the index was built with"),
    ("work.rs", "set_stats_rows", "", 1, "analysis", "the image-statistics pass"),
];

/// (file, file-system call, how many call lines, category, reason): writes to the disk outside `commands/`, and calls of our own photo-file writers.
const EXEMPT_FILES: &[FileEx] = &[
    ("applog.rs", "fs::remove_file(", 1, "log", "the old log files"),
    ("rollup.rs", "fs::write(", 1, "log", "the rollup's own file"),
    ("rollup.rs", "fs::rename(", 1, "log", "the rollup's own file"),
    ("rollup.rs", "fs::remove_file(", 3, "log", "the rollup's own file"),
    ("fills_job.rs", "fs::write(", 1, "cache", "the fills cache"),
    ("fills_job.rs", "fs::rename(", 1, "cache", "the fills cache"),
    ("fills_job.rs", "fs::remove_file(", 2, "cache", "the fills cache"),
    ("library_cmds.rs", "fs::remove_dir(", 1, "row-callee", "a row's own cleanup: removes the new folder it just made when a move failed (empty, no photo in it)"),
    ("mcp.rs", "fs::write(", 1, "derived", "the agent's render and report files (not a photo)"),
    ("mcp.rs", "fs::remove_file(", 1, "derived", "its own half-written render"),
    ("applog.rs", "OpenOptions::new(", 3, "log", "the log files"),
    ("page_storage.rs", "fs::copy(", 1, "derived", "the page's own settings carried to the new identifier's folder (#1119): not the library, not a photo"),
    ("page_storage.rs", "fs::rename(", 1, "derived", "puts that copy in place"),
    ("page_storage.rs", "fs::remove_dir_all(", 2, "derived", "its own half-made copy"),
    ("mcp.rs", "OpenOptions::new(", 1, "derived", "the agent's render files (not a photo)"),
    ("main.rs", "drain_shared(", 1, "row-callee", "at exit: writes the sidecars (.xmp) the flag and develop rows left pending, through the sidecar writer"),
    ("main.rs", "fs::write(", 1, "derived", "a backup of Claude's own config file (~/.claude.json) before the MCP server is registered: not the library, not a photo"),
    ("ingest_cmds.rs", "import_group", 2, "import", "the importer's copy of a card into the library (run_import, started by the row ingest.import.run)"),
];

/// What a file-write check looks for: the file-system calls, and our own writers of photo files (the recycle bin, the sidecar writer, the importer's copy and card delete).
const FILE_CALLS: &[&str] = &[
    "fs::remove_file(", "fs::remove_dir(", "fs::remove_dir_all(", "fs::rename(", "fs::copy(", "fs::write(", "OpenOptions::new(", "File::create(",
    "recycle(", "write_sidecar(", "copy_verified(", "delete_verified_from_card", "import_group", "drain_shared(",
];

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------
// Reading source: comments out, test items out. (A small lexer: strings, raw strings, char literals and block comments are handled, so a brace inside one is not counted.)

enum Str {
    No,
    Normal,
    Raw(usize),
}

/// Each line of `text` as `(code, skeleton)`: `code` has comments removed and strings kept; `skeleton` is the same with the inside of strings and chars dropped, so
/// braces and semicolons in it are real ones.
fn lex(text: &str) -> Vec<(String, String)> {
    let mut st = Str::No;
    let mut block = 0usize;
    let mut out = Vec::new();
    for line in text.replace("\r\n", "\n").lines() {
        let c: Vec<char> = line.chars().collect();
        let n = c.len();
        let (mut code, mut skel) = (String::new(), String::new());
        let mut i = 0;
        while i < n {
            if block > 0 {
                if c[i] == '/' && i + 1 < n && c[i + 1] == '*' {
                    block += 1;
                    i += 2;
                } else if c[i] == '*' && i + 1 < n && c[i + 1] == '/' {
                    block -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            match st {
                Str::Normal => {
                    code.push(c[i]);
                    if c[i] == '\\' && i + 1 < n {
                        code.push(c[i + 1]);
                        i += 2;
                        continue;
                    }
                    if c[i] == '"' {
                        st = Str::No;
                        skel.push('"');
                    }
                    i += 1;
                }
                Str::Raw(h) => {
                    code.push(c[i]);
                    if c[i] == '"' && (1..=h).all(|k| i + k < n && c[i + k] == '#') {
                        for k in 1..=h {
                            code.push(c[i + k]);
                        }
                        st = Str::No;
                        skel.push('"');
                        i += 1 + h;
                    } else {
                        i += 1;
                    }
                }
                Str::No => {
                    if c[i] == '/' && i + 1 < n && c[i + 1] == '/' {
                        break;
                    }
                    if c[i] == '/' && i + 1 < n && c[i + 1] == '*' {
                        block = 1;
                        i += 2;
                        continue;
                    }
                    if c[i] == '"' {
                        st = Str::Normal;
                        code.push('"');
                        skel.push('"');
                        i += 1;
                    } else if c[i] == 'r' && (i == 0 || !(c[i - 1].is_alphanumeric() || c[i - 1] == '_')) && {
                        let mut k = i + 1;
                        while k < n && c[k] == '#' {
                            k += 1;
                        }
                        k < n && c[k] == '"'
                    } {
                        let mut h = 0;
                        while c[i + 1 + h] == '#' {
                            h += 1;
                        }
                        for k in 0..h + 2 {
                            code.push(c[i + k]);
                        }
                        skel.push('"');
                        st = Str::Raw(h);
                        i += h + 2;
                    } else if c[i] == '\'' {
                        if i + 1 < n && c[i + 1] == '\\' {
                            let end = (i + 2..n).find(|&k| c[k] == '\'').unwrap_or(n - 1);
                            for k in i..=end {
                                code.push(c[k]);
                            }
                            skel.push('\'');
                            i = end + 1;
                        } else if i + 2 < n && c[i + 2] == '\'' {
                            for k in i..i + 3 {
                                code.push(c[k]);
                            }
                            skel.push('\'');
                            i += 3;
                        } else {
                            code.push('\'');
                            skel.push('\'');
                            i += 1;
                        }
                    } else {
                        code.push(c[i]);
                        skel.push(c[i]);
                        i += 1;
                    }
                }
            }
        }
        out.push((code, skel));
    }
    out
}

/// The production code lines of a source text: comments removed and every `#[cfg(test)]` item skipped (a `mod` or `fn` through its closing brace, a `use` or `const`
/// through its `;`), with the code before and AFTER it kept.
fn production_lines(text: &str) -> Vec<String> {
    let lines = lex(text);
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].0.trim_start().starts_with("#[cfg(test)]") {
            let mut j = i + 1;
            while j < lines.len() && lines[j].0.trim_start().starts_with("#[") {
                j += 1;
            }
            let (mut depth, mut seen) = (0i32, false);
            let mut k = j;
            'item: while k < lines.len() {
                for ch in lines[k].1.chars() {
                    match ch {
                        '{' => {
                            depth += 1;
                            seen = true;
                        }
                        '}' => {
                            depth -= 1;
                            if seen && depth <= 0 {
                                break 'item;
                            }
                        }
                        ';' if depth == 0 && !seen => break 'item,
                        _ => {}
                    }
                }
                k += 1;
            }
            i = k + 1;
            continue;
        }
        out.push(lines[i].0.clone());
        i += 1;
    }
    out
}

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

/// The production lines of every source file outside `commands/`, by path under `src/`.
fn outside_commands() -> Vec<(String, Vec<String>)> {
    let root = src_dir();
    let mut files = Vec::new();
    walk(&root, &mut files);
    let mut out = Vec::new();
    for f in files {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy();
        let rel = storylight_catalog::pathkey::slashes(&rel);
        if rel.starts_with("commands/") {
            continue;
        }
        out.push((rel, production_lines(&std::fs::read_to_string(&f).unwrap())));
    }
    out
}

/// Is this top-level line the head of `impl Catalog {` (also `impl crate::Catalog`, `impl<'a> Catalog<'a>`), and not `impl CatalogTx` or `impl X for Catalog`?
fn impl_catalog(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("impl") else { return false };
    let mut rest = rest.trim_start();
    if rest.starts_with('<') {
        rest = rest.split_once('>').map_or("", |x| x.1).trim_start();
    }
    let rest = rest.strip_prefix("crate::").unwrap_or(rest);
    rest.strip_prefix("Catalog").is_some_and(|after| !after.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}


/// Every method of the `impl Catalog` blocks in one catalog source file: (name, public, body).
fn catalog_fns(text: &str) -> Vec<(String, bool, String)> {
    let mut in_catalog = false;
    let mut fns: Vec<(String, bool, String)> = Vec::new();
    for l in production_lines(text) {
        if !l.starts_with(' ') && !l.is_empty() {
            if l.starts_with("impl") {
                in_catalog = impl_catalog(&l);
            } else if l.starts_with('}') {
                in_catalog = false;
            }
            continue;
        }
        if !in_catalog {
            continue;
        }
        let head = l.strip_prefix("    ").filter(|r| !r.starts_with(' ')).and_then(|r| {
            let public = r.starts_with("pub fn ") || r.starts_with("pub(crate) fn ");
            let r = r.strip_prefix("pub(crate) ").or_else(|| r.strip_prefix("pub ")).unwrap_or(r);
            let r = r.strip_prefix("async ").unwrap_or(r);
            let name = r.strip_prefix("fn ")?;
            Some((name.split(|c: char| !(c.is_alphanumeric() || c == '_')).next()?.to_string(), public))
        });
        match head {
            Some((name, public)) => fns.push((name, public, format!("{l}\n"))),
            None => {
                if let Some(last) = fns.last_mut() {
                    last.2.push_str(&l);
                    last.2.push('\n');
                }
            }
        }
    }
    fns
}

/// The public methods of `Catalog` that write, over the texts of every catalog source file: the body goes through the writer or opens a transaction, or calls a method
/// that does (so a thin wrapper such as `sync_library` is found too).
fn write_methods_of(texts: &[String]) -> BTreeSet<String> {
    let fns: Vec<(String, bool, String)> = texts.iter().flat_map(|t| catalog_fns(t)).collect();
    let mut writes: BTreeSet<String> = fns.iter().filter(|f| f.2.contains("self.writer()") || f.2.contains("self.transaction(")).map(|f| f.0.clone()).collect();
    loop {
        let before = writes.len();
        for f in &fns {
            if !writes.contains(&f.0) && writes.iter().any(|w| f.2.contains(&format!("self.{w}("))) {
                writes.insert(f.0.clone());
            }
        }
        if writes.len() == before {
            break;
        }
    }
    let public: BTreeSet<&String> = fns.iter().filter(|f| f.1).map(|f| &f.0).collect();
    writes.into_iter().filter(|w| public.contains(w)).collect()
}

/// The catalog crate's source files that have an `impl Catalog` (privacy, remove, search, statuses, sync, roots and lib.rs today).
fn catalog_write_methods() -> BTreeSet<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/catalog/src");
    let mut texts = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().extension().is_some_and(|x| x == "rs") {
            let t = std::fs::read_to_string(e.path()).unwrap();
            if production_lines(&t).iter().any(|l| impl_catalog(l)) {
                texts.push(t);
            }
        }
    }
    write_methods_of(&texts)
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------
// Matching calls against the named exemptions.

/// (file, method, text the call line must contain ("" for any), how many call lines, category, reason)
type CatalogEx = (&'static str, &'static str, &'static str, usize, &'static str, &'static str);
/// (file, call, how many call lines, category, reason)
type FileEx = (&'static str, &'static str, usize, &'static str, &'static str);

#[derive(Default, Debug)]
struct Problems {
    /// a call no exemption covers
    new: Vec<String>,
    /// an exemption no call matches
    stale: Vec<String>,
    /// an exemption whose count of call lines is not the pinned one
    counts: Vec<String>,
}

impl Problems {
    fn none(&self) -> bool {
        self.new.is_empty() && self.stale.is_empty() && self.counts.is_empty()
    }
}

fn catalog_problems(files: &[(String, Vec<String>)], methods: &BTreeSet<String>, table: &[CatalogEx]) -> Problems {
    let mut p = Problems::default();
    let mut found = vec![0usize; table.len()];
    for (file, lines) in files {
        for l in lines {
            for m in methods {
                if !l.contains(&format!(".{m}(")) {
                    continue;
                }
                match table.iter().position(|(f, em, needle, ..)| f == file && em == m && l.contains(needle)) {
                    Some(i) => found[i] += 1,
                    None => p.new.push(format!("{file}: {m}: {}", l.trim())),
                }
            }
        }
    }
    for (i, (f, m, needle, n, ..)) in table.iter().enumerate() {
        if found[i] == 0 {
            p.stale.push(format!("{f} {m} {needle}"));
        } else if found[i] != *n {
            p.counts.push(format!("({f}, {m}, {needle}): pinned {n}, found {}", found[i]));
        }
    }
    p
}

fn calls_in(line: &str, call: &str) -> bool {
    let name = call.trim_end_matches('(');
    line.contains(call) && !line.contains(&format!("fn {name}"))
}

fn file_problems(files: &[(String, Vec<String>)], calls: &[&str], table: &[FileEx]) -> Problems {
    let mut p = Problems::default();
    let mut found = vec![0usize; table.len()];
    for (file, lines) in files {
        for l in lines {
            for call in calls {
                if !calls_in(l, call) {
                    continue;
                }
                match table.iter().position(|(f, c, ..)| f == file && c == call) {
                    Some(i) => found[i] += 1,
                    None => p.new.push(format!("{file}: {call}: {}", l.trim())),
                }
            }
        }
    }
    for (i, (f, c, n, ..)) in table.iter().enumerate() {
        if found[i] == 0 {
            p.stale.push(format!("{f} {c}"));
        } else if found[i] != *n {
            p.counts.push(format!("({f}, {c}): pinned {n}, found {}", found[i]));
        }
    }
    p
}

fn say(what: &str, p: &Problems) -> String {
    format!("{what}\n  not a named exemption: {:#?}\n  exemptions that match no call: {:?}\n  call counts that differ: {:#?}\nMake the change a COMMANDS row (a lane step for the write, CODING.md 6c); a new exemption or a new count needs the Tech Lead's ruling.", p.new, p.stale, p.counts)
}

#[test]
fn the_catalog_write_methods_are_found() {
    let w = catalog_write_methods();
    // lib.rs, and one from each other file that has an `impl Catalog`
    for known in [
        "transaction", "save_settings", "meta_set", "develop_set", "collection_add", "import_put", "set_collection_lock", "set_collection_privacy", "bring_back", "set_photo_tags",
        "collection_statuses_replace", "sync_library_with", "sync_library",
    ] {
        assert!(w.contains(known), "the scan of crates/catalog/src lost {known}: {w:?}");
    }
    assert!(!w.contains("settings") && !w.contains("history_list") && !w.contains("search") && !w.contains("collection_lock"), "reads are not writes: {w:?}");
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
    let p = catalog_problems(&outside_commands(), &catalog_write_methods(), EXEMPT_CATALOG);
    assert!(p.none(), "{}", say("catalog writes outside commands/:", &p));
    for (_, _, _, _, cat, why) in EXEMPT_CATALOG {
        assert!(known(cat) && !why.is_empty(), "{cat} {why}");
    }
}

#[test]
fn a_file_write_outside_commands_is_a_named_exemption() {
    let p = file_problems(&outside_commands(), FILE_CALLS, EXEMPT_FILES);
    assert!(p.none(), "{}", say("file writes outside commands/:", &p));
    for (_, _, _, cat, why) in EXEMPT_FILES {
        assert!(known(cat) && !why.is_empty(), "{cat} {why}");
    }
}

/// The real exemptions (not the things outside the rule), counted in all three tables. A new one changes this number: that is the moment to look at it.
const REAL_EXEMPTIONS: usize = 44; // 43 until the import became a row (#1074 S2); 42 + the folder's missing-file record (#1157, Tech Lead)

#[test]
fn the_real_exemptions_are_counted() {
    let real = |c: &str| EXEMPT.contains(&c);
    let n = EXEMPT_HANDLERS.iter().filter(|e| real(e.1)).count() + EXEMPT_CATALOG.iter().filter(|e| real(e.4)).count() + EXEMPT_FILES.iter().filter(|e| real(e.3)).count();
    assert_eq!(n, REAL_EXEMPTIONS, "the number of REAL exemptions changed ({n}): that needs the Tech Lead's ruling, then this number");
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------
// The blind spots, planted: each of these failed on the first version of this test.

fn planted(file: &str, text: &str) -> Vec<(String, Vec<String>)> {
    vec![(file.to_string(), production_lines(text))]
}

#[test]
fn a_write_after_a_test_only_item_is_still_read_and_the_test_item_is_not() {
    let text = r#"
fn before() { cat.meta_set("a"); }
#[cfg(test)]
fn test_helper() {
    let s = "}";
    cat.photo_add();
}
fn after_helper() { cat.import_put(); }
#[cfg(test)]
use std::fs::{self, File};
fn after_use() { cat.save_settings(); }
#[cfg(test)]
mod tests {
    fn t() { cat.collection_add(); } // }
    const BRACE: char = '{';
}
fn after_the_tests() { cat.develop_set(); }
"#;
    let joined = production_lines(text).join("\n");
    for kept in ["meta_set", "import_put", "save_settings", "develop_set"] {
        assert!(joined.contains(kept), "{kept} is production code and must be read: {joined}");
    }
    for skipped in ["photo_add", "collection_add"] {
        assert!(!joined.contains(skipped), "{skipped} is in a test item and must not be read");
    }
}

#[test]
fn a_catalog_write_in_any_impl_catalog_file_is_found_and_a_thin_wrapper_too() {
    let other = r#"
impl Catalog {
    pub fn plant_lock(&self, p: &str) -> Result<()> {
        self.writer().execute("x", [])?;
        Ok(())
    }
    pub fn plant_wrapper(&self) -> Result<()> {
        self.plant_lock("a")
    }
    pub fn plant_read(&self) -> Result<()> {
        Ok(())
    }
    fn plant_private(&self) { self.transaction(|tx| Ok(())); }
}
impl CatalogTx<'_> {
    pub fn plant_tx_method(&self) { self.transaction(|tx| Ok(())); }
}
#[cfg(test)]
mod tests {
    impl Catalog {
        pub fn plant_in_tests(&self) { self.writer(); }
    }
}
"#;
    let w = write_methods_of(&[other.to_string()]);
    assert!(w.contains("plant_lock") && w.contains("plant_wrapper"), "{w:?}");
    assert!(!w.contains("plant_read") && !w.contains("plant_private") && !w.contains("plant_tx_method") && !w.contains("plant_in_tests"), "{w:?}");
    // and the real catalog crate has methods outside lib.rs
    let real = catalog_write_methods();
    assert!(real.contains("set_collection_lock") && real.contains("bring_back"), "{real:?}");
}

#[test]
fn a_planted_catalog_write_a_second_call_and_a_stale_entry_each_fail() {
    let methods: BTreeSet<String> = ["transaction", "meta_set", "set_photo_tags"].iter().map(|s| s.to_string()).collect();
    let table: &[CatalogEx] = &[("a.rs", "meta_set", "", 1, "analysis", "x"), ("gone.rs", "transaction", "", 1, "read", "x")];
    // a new write the table does not name
    let p = catalog_problems(&planted("b.rs", "fn f() { cat.set_photo_tags(&rows); }"), &methods, table);
    assert!(p.new.len() == 1 && p.new[0].contains("set_photo_tags"), "{p:?}");
    // a second call of an exempt method in an exempt file (the count is pinned)
    let p = catalog_problems(&planted("a.rs", "fn f() { cat.meta_set(\"k\", v); }\nfn g() { cat.meta_set(\"j\", v); }"), &methods, table);
    assert!(p.new.is_empty() && p.counts.len() == 1, "{p:?}");
    // an entry no call matches
    assert!(p.stale.iter().any(|s| s.contains("gone.rs")), "{p:?}");
    // the catch-all `transaction` is pinned too: one more call of it in an exempt file fails
    let t: &[CatalogEx] = &[("m.rs", "transaction", "", 1, "read", "x")];
    let p = catalog_problems(&planted("m.rs", "fn f() { c.transaction(|tx| a); }\nfn g() { c.transaction(|tx| b); }"), &methods, t);
    assert_eq!(p.counts.len(), 1, "{p:?}");
}

#[test]
fn our_own_photo_file_writers_are_calls_that_fail_unless_named() {
    for call in ["recycle(", "write_sidecar(", "copy_verified(", "delete_verified_from_card", "import_group"] {
        assert!(FILE_CALLS.contains(&call), "{call} is a writer of photo files and must be scanned");
    }
    let text = "fn f() { xmp::write_sidecar(&m, &s); recycle(&p); ing::copy_verified(a, b); ing::delete_verified_from_card_progress(a); ing::import_group_landing(a); }\nfn recycle(p: &Path) {}";
    let p = file_problems(&planted("z.rs", text), FILE_CALLS, &[]);
    assert_eq!(p.new.len(), 5, "the five calls are found and the definition of recycle is not: {p:?}");
    // and a plain fs write
    let p = file_problems(&planted("z.rs", "fn f() { std::fs::write(p, b); }"), FILE_CALLS, &[]);
    assert_eq!(p.new.len(), 1, "{p:?}");
}
