//! Tauri command surface for the import screen.
//!
//! All persistent state lives in the SQLite catalog
//! (`%APPDATA%\Storylight\catalog.slcat`, see `storylight-catalog`).
//! Nothing here ever writes to a source card (the delete is the row `ingest.card.delete.run`, commands/card_delete.rs),
//! which the UI only offers after a verified import and which removes only
//! the photos whose identical copy is found in the imported folder.

use std::path::{Path, PathBuf};

use storylight_ingest as ing;
use tauri::Emitter;

use crate::CatalogState;

/// Scope tag for event-level names / merges / splits in the catalog.
pub(crate) const SCOPE: &str = "event";

/// Held while a merge / split / forget reads and rewrites the event
/// edits. Those commands are async (they rescan the card, too slow for the
/// main thread), so two quick ones could otherwise interleave and lose one.
pub(crate) static EVENT_EDITS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[tauri::command(async)]
pub fn ingest_devices() -> Vec<ing::Device> {
    ing::list_devices()
}

#[tauri::command(async)]
pub fn ingest_settings(cat: tauri::State<'_, CatalogState>) -> Result<ing::Settings, String> {
    // A Result because Tauri wants one from an async command that borrows State.
    Ok(cat.0.settings())
}

/// Scan a card: group by time gap, then re-apply stored merges, names, and
/// import records so the screen looks the way the user left it.
#[tauri::command]
pub async fn ingest_scan(
    cat: tauri::State<'_, CatalogState>,
    root: String,
    volume_id: String,
) -> Result<Vec<ing::Group>, String> {
    let cat = cat.0.clone();
    crate::tasks::blocking(move || ingest_scan_now(&cat, &root, &volume_id)).await
}

/// The blocking scan behind `ingest_scan` (a card's folder read), run on the blocking pool (#260).
pub(crate) fn ingest_scan_now(cat: &storylight_catalog::Catalog, root: &str, volume_id: &str) -> Result<Vec<ing::Group>, String> {
    let settings = cat.settings();
    let groups = ing::scan(root, volume_id, settings.gap_secs).map_err(err)?;
    let splits = cat.splits(SCOPE).map_err(err)?;
    let merges = cat.merges(SCOPE).map_err(err)?;
    let names = cat.names(SCOPE).map_err(err)?;
    let imports = cat.imports().map_err(err)?;
    // An event the clocks moved an hour wears the key it was stored under (#796), before anything is looked up by key.
    let stored: std::collections::BTreeSet<String> = imports
        .keys()
        .chain(names.keys())
        .chain(merges.iter().flatten())
        .chain(splits.iter().map(|(k, _)| k))
        .cloned()
        .collect();
    let import_hashes: std::collections::BTreeMap<String, String> = imports.iter().map(|(k, r)| (k.clone(), r.content_hash.clone())).collect();
    let groups = ing::adopt_stored_keys(groups, &stored, &import_hashes);
    // Splits first: a split can create the event a later merge refers to.
    let groups = ing::apply_splits(groups, &splits, volume_id);
    let mut groups = ing::apply_merges(groups, &merges, volume_id, &names);
    ing::decorate(&mut groups, &names, &imports);
    Ok(groups)
}

// ------------------------------------------------------------ never import the same photo twice (#795)

/// A card file whose bytes are already in the library: where (Lightroom's "photos already imported").
#[derive(serde::Serialize, Clone, Debug, PartialEq)]
pub struct DuplicateOf {
    /// The card file, as the shot named it.
    pub path: String,
    /// The library file with the same content.
    pub library_path: String,
    /// The collection that holds it (its name); empty when that collection is Locked and shut (the page says only "Already in your library
    /// (in a locked collection)": no name, no path, Tech Lead 1920).
    pub collection: String,
    pub in_locked: bool,
}

/// When the background key chore was last fed the library's unkeyed photos (it is a scan of the photo table, so not on every card scan).
static KEYS_QUEUED_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Which of these card files are already somewhere in the library, by CONTENT (size plus a hash of the first and last 256 KB, ingest
/// `contentkey`), so a renamed copy, a copy in another folder and a folder added by hand all match, and two different photos cannot.
///
/// Cheap by construction: the catalog's remembered keys give the sizes in the library, and only a card file whose size is among them is
/// read (512 KB); most raws are ruled out by size alone, with no read at all. A match must still exist on disk and lie in a collection (the
/// remembered keys also hold files a cache keyed that are not in the library, a card's thumbnails for one). A library photo with no
/// remembered key cannot match yet: it is queued for the background key chore and the screen says nothing about it (no false "new").
fn duplicates_now(cat: &storylight_catalog::Catalog, state: &crate::privacy::PrivacyState, shots: &[ing::Shot]) -> Result<Vec<DuplicateOf>, String> {
    queue_unkeyed_library_photos(cat);
    let locked_roots = cat.locked_roots().map_err(err)?;
    let now = std::time::Instant::now();
    let index = cat.library_key_index().map_err(err)?;
    if index.sizes.is_empty() {
        return Ok(Vec::new());
    }
    let collections: Vec<(String, String)> = cat.collections().map_err(err)?.into_iter().map(|(path, name, ..)| (path, name)).collect();
    let holder = |path: &str| -> Option<&str> {
        collections
            .iter()
            .filter(|(c, _)| ing::pathkey::is_under(path, c))
            .max_by_key(|(c, _)| c.len())
            .map(|(_, name)| name.as_str())
    };
    let mut out = Vec::new();
    for shot in shots {
        if !index.sizes.contains(&shot.size) {
            continue; // no photo in the library has this size: nothing to read
        }
        let Ok(key) = ing::contentkey::content_key(Path::new(&shot.path)) else { continue };
        let Some(paths) = index.by_key.get(&key) else { continue };
        let me = ing::pathkey::canon(&shot.path);
        let found = paths.iter().find(|p| **p != me && std::path::Path::new(p.as_str()).is_file() && holder(p).is_some());
        if let Some(lib) = found {
            // a copy inside a shut Locked collection is still a duplicate (greyed, skipped) but says nothing of where
            if crate::privacy::refused_by(&locked_roots, lib, state, now) {
                out.push(DuplicateOf { path: shot.path.clone(), library_path: String::new(), collection: String::new(), in_locked: true });
            } else {
                out.push(DuplicateOf { path: shot.path.clone(), library_path: lib.clone(), collection: holder(lib).unwrap_or_default().to_string(), in_locked: false });
            }
        }
    }
    Ok(out)
}

/// Feed the background key chore the library photos that have no remembered key (at most 5,000 each time, and not more often than every five
/// minutes), so the next card scan can match them. Never reads a file here.
fn queue_unkeyed_library_photos(cat: &storylight_catalog::Catalog) {
    let mut at = KEYS_QUEUED_AT.lock().unwrap_or_else(|e| e.into_inner());
    if at.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(300)) {
        return;
    }
    *at = Some(std::time::Instant::now());
    drop(at);
    let missing = cat.photos_without_key(5000).unwrap_or_default();
    // how big the chore is on a real catalog (Tech Lead 1920): one line in the log
    crate::applog::sys(&format!("import duplicates: {} library photos have no content key yet and were queued for the key chore", missing.len()));
    for p in &missing {
        ing::contentkey::queue(Path::new(p));
    }
}

/// The card files of `shots` that are already in the library (#795). The page asks after the events are drawn, so the card scan itself is no
/// slower; a file in the answer is shown greyed and left out of the import unless the user says "Import duplicates anyway" for its set.
#[tauri::command]
pub async fn ingest_duplicates(
    cat: tauri::State<'_, CatalogState>,
    state: tauri::State<'_, crate::privacy::PrivacyState>,
    shots: Vec<ing::Shot>,
) -> Result<Vec<DuplicateOf>, String> {
    let cat = cat.0.clone();
    let state = state.inner().clone();
    crate::tasks::blocking(move || duplicates_now(&cat, &state, &shots)).await
}

/// Name (or, with an empty name, unname) an event at import. Run by the
/// `ingest.name.set` request (`ui_writes`), in the order the UI sent it.
pub(crate) fn set_event_name(cat: &storylight_catalog::Catalog, key: &str, name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    cat.set_name(SCOPE, key, (!trimmed.is_empty()).then_some(trimmed)).map_err(err)?;
    if trimmed.is_empty() {
        // A merged event carries the name of any member (`apply_merges`), so unnaming it clears the members' names too, or the
        // name would come straight back from the one that was not cleared.
        for set in cat.merges(SCOPE).map_err(err)?.iter().filter(|set| set.iter().any(|k| k == key)) {
            for member in set {
                cat.set_name(SCOPE, member, None).map_err(err)?;
            }
        }
    }
    // An imported event's name is also its collection's display name — keep
    // the collections row in step so a rename shows up in the library.
    if let Some(rec) = cat.import_get(key).map_err(err)? {
        let display = if trimmed.is_empty() {
            ing::pathkey::display_name(&rec.destination)
        } else {
            trimmed.to_string()
        };
        cat.collection_rename(&rec.destination, &display).map_err(err)?;
    }
    Ok(())
}

// Merge, split, reset an event's merges and splits, and relink an import record are the rows in commands/event_edits.rs (#1048 4d).

/// The files on the card at `root` that an import leaves behind (#295): shown above the events and in the
/// Delete from card question.
#[tauri::command(async)]
pub fn ingest_skipped(root: String) -> Vec<ing::SkippedFile> {
    ing::scan_skipped(&root)
}

/// Where a group would land, given its name and the folder template.
#[tauri::command(async)]
pub fn ingest_destination(
    cat: tauri::State<'_, CatalogState>,
    name: String,
    start: String,
) -> String {
    ing::destination_for(&cat.0.settings(), &name, &start)
        .to_string_lossy()
        .into_owned()
}

/// One place an import may land (#1096, R17): a folder the settings list that is not Read-only, with what the last import into it used.
#[derive(serde::Serialize, Clone, Debug)]
pub struct ImportPlace {
    pub path: String,
    pub name: String,
    /// The subfolder the last import into it used (empty: none yet), and whether the "Into subfolder" box was on.
    pub subfolder: String,
    pub on: bool,
}

/// The places an import may land and the one the last import used (the Options step starts on its tile).
#[derive(serde::Serialize, Clone, Debug)]
pub struct ImportPlaces {
    pub places: Vec<ImportPlace>,
    pub last_root: String,
}

fn import_places_of(settings: &ing::Settings) -> ImportPlaces {
    let places = storylight_catalog::roots_in(settings)
        .into_iter()
        .filter(|r| r.kind == storylight_catalog::RootKind::Library)
        .map(|r| {
            let last = ing::dest::last_for(settings, &r.path);
            ImportPlace { subfolder: last.map(|l| l.subfolder.clone()).unwrap_or_default(), on: last.map(|l| l.on).unwrap_or(true), path: r.path, name: r.name }
        })
        .collect::<Vec<_>>();
    let last_root = places.iter().find(|p| ing::pathkey::canon(&p.path) == ing::pathkey::canon(&settings.import_last_root)).map(|p| p.path.clone()).unwrap_or_default();
    ImportPlaces { places, last_root }
}

/// The folders of Sensitive, Locked or Archived collections, as the Welcome page hides them: their names never show in the card's choices.
fn hidden_collections(cat: &storylight_catalog::Catalog) -> std::collections::HashSet<String> {
    cat.collection_privacy_all().map(|all| crate::privacy::hidden_from_home(&all)).unwrap_or_default()
}

/// `subs` (paths below `root`, `/` between levels) without the ones that are, or are inside, a hidden collection.
fn without_hidden(root: &str, subs: Vec<String>, hidden: &std::collections::HashSet<String>) -> Vec<String> {
    if hidden.is_empty() {
        return subs;
    }
    subs.into_iter().filter(|s| s.is_empty() || !crate::privacy::is_hidden(&ing::location::join_name(root, s), hidden)).collect()
}

/// The places an import may land (R17), each with its last subfolder (R18; one that is inside a hidden collection is not offered).
#[tauri::command(async)]
pub fn import_places(cat: tauri::State<'_, CatalogState>) -> ImportPlaces {
    let mut places = import_places_of(&cat.0.settings());
    let hidden = hidden_collections(&cat.0);
    for p in &mut places.places {
        if without_hidden(&p.path, vec![p.subfolder.clone()], &hidden).is_empty() {
            p.subfolder.clear();
        }
    }
    places
}

/// The folders already in a place, one and two levels down, with the one the last import used (R19's suggestions). Bounded, and run off
/// the page's thread: a place on a slow drive can take a while to answer.
#[tauri::command(async)]
pub fn import_subfolders(cat: tauri::State<'_, CatalogState>, root: String) -> Vec<String> {
    let mut out = ing::dest::subfolders(&root);
    if let Some(l) = ing::dest::last_for(&cat.0.settings(), &root) {
        if !l.subfolder.is_empty() && !out.contains(&l.subfolder) {
            out.insert(0, l.subfolder.clone());
        }
    }
    without_hidden(&root, out, &hidden_collections(&cat.0))
}

/// Where an import of `name` goes in `root` below `sub` (when `sub_on`), and what of that exists already (R19): the full path under the box.
#[tauri::command(async)]
pub fn import_dest_resolve(root: String, sub_on: bool, sub: String, name: String) -> Result<ing::dest::Resolved, String> {
    ing::dest::resolve(&root, sub_on, &sub, &name)
}

#[derive(serde::Serialize, Clone)]
pub struct ImportResult {
    pub outcome: ing::ImportOutcome,
    pub record: ing::ImportRecord,
}

/// Group keys with an import (or extra copy) running. A second import of the
/// same group while one runs would copy the same files to the same place
/// twice and interleave its progress with the first's ('imports restarting').
static IMPORTING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// What a second import of a running group is refused with (ui/main.js
/// matches "already importing").
pub const ALREADY_IMPORTING: &str = "This event is already importing.";

/// Holds a key in [`IMPORTING`] until dropped (the import finished, failed or
/// panicked).
pub(crate) struct ImportingKey(String);

impl ImportingKey {
    pub(crate) fn take(key: &str) -> Option<ImportingKey> {
        let mut k = IMPORTING.lock().unwrap_or_else(|e| e.into_inner());
        if k.iter().any(|x| x == key) {
            return None;
        }
        k.push(key.to_string());
        Some(ImportingKey(key.to_string()))
    }
}

impl Drop for ImportingKey {
    fn drop(&mut self) {
        IMPORTING.lock().unwrap_or_else(|e| e.into_inner()).retain(|x| x != &self.0);
    }
}

/// The events whose copy is running now (#252): a page that was reloaded mid-import asks, instead of finding
/// out by clicking Finish import and matching the refusal's text.
fn importing_keys() -> Vec<String> {
    IMPORTING.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[tauri::command(async)]
pub fn ingest_importing() -> Vec<String> {
    importing_keys()
}

/// The record a finished (non-extra) import leaves: what was copied or already
/// there, `verified` as the outcome says. A fresh copy is not verified until
/// its verify job has run ([`finish_verify`]).
fn import_record_for(
    outcome: &ing::ImportOutcome,
    content_hash: String,
    copies: Vec<String>,
    imported_at: String,
) -> ing::ImportRecord {
    ing::ImportRecord {
        destination: outcome.destination.clone(),
        imported_at,
        file_count: outcome.copied + outcome.skipped,
        verified: outcome.verified,
        content_hash,
        copies,
    }
}

/// The verify of an import's fresh copies, to run after its record is written.
struct VerifyJob {
    key: String,
    /// The folder the copies are in (the event's folder, or an extra copy's).
    destination: String,
    extra_copy: bool,
    /// The record as the import left it: the verify only marks that record, not
    /// one a newer import has since written.
    written: ing::ImportRecord,
    /// A file of the import failed. The verify still checks the other copies
    /// and reports a bad one, but it never marks the record verified.
    had_failures: bool,
    /// The fresh copies to verify.
    files: Vec<ing::CopiedFile>,
}

/// Write the record a finished import leaves, and hand back the job that
/// verifies its fresh copies, when there is one: the setting is on and files
/// were copied (also when others failed: the copies that landed are checked all
/// the same). The record is written first and says "not verified" when files
/// were copied, so the import is complete before the verify begins.
fn finish_import(
    cat: &storylight_catalog::Catalog,
    key: &str,
    content_hash: String,
    outcome: &ing::ImportOutcome,
    extra_copy: bool,
    verify_after_copy: bool,
    imported_at: String,
) -> Result<(ing::ImportRecord, Option<VerifyJob>), String> {
    let record = if extra_copy {
        // Keep the original record; note the additional copy.
        let mut rec = cat.import_get(key).map_err(err)?.ok_or_else(|| {
            "Cannot make another copy before the first import succeeds.".to_string()
        })?;
        // Only a copy that worked is a copy, and once per folder, however its path is spelled (#290): a
        // backup that failed after 300 of 1,800 files must not read "1 extra copy" from then on. When a
        // verify will run on the fresh files, the copy is noted when that verify passes ([`finish_verify`]),
        // not before: a copy that fails its check is no backup either.
        let spelled = |p: &str| ing::pathkey::canon(p);
        let verify_pending = verify_after_copy && !outcome.copied_files.is_empty();
        if outcome.failures.is_empty() && !verify_pending && !rec.copies.iter().any(|c| spelled(c) == spelled(&outcome.destination)) {
            rec.copies.push(outcome.destination.clone());
        }
        rec
    } else {
        let copies = cat.import_get(key).map_err(err)?.map(|r| r.copies).unwrap_or_default();
        import_record_for(outcome, content_hash, copies, imported_at)
    };
    cat.import_put(key, &record).map_err(err)?;
    crate::exif_queue::seed_from_catalog(); // #724: the new photos' camera info is read without anyone opening the folder
    // Nothing to verify when no file was copied: the ones found there were
    // compared with the source.
    let job = (verify_after_copy && !outcome.copied_files.is_empty()).then(|| VerifyJob {
        key: key.to_string(),
        destination: outcome.destination.clone(),
        extra_copy,
        written: record.clone(),
        had_failures: !outcome.failures.is_empty(),
        files: outcome.copied_files.clone(),
    });
    Ok((record, job))
}

/// Whether a finished verify may mark the import record verified: only a report
/// that hashed at least one copy and found none bad (a copy moved away since is
/// not bad, but a verify that reached none read nothing), for a primary import
/// (an extra copy never changes the primary record) that had no failed file.
/// Whether the record is still the one the import wrote is the catalog's to
/// say, in the same statement that marks it ([`finish_verify`]).
fn may_mark_verified(job: &VerifyJob, report: &ing::VerifyReport) -> bool {
    !job.extra_copy && !job.had_failures && report.checked > 0 && report.bad.is_empty()
}

/// The `ingest://verified` event: which event's copies were verified, which
/// files were not what came off the card (`bad`) and which were moved or
/// removed since the copy and so not checked (`moved`).
fn verified_event(key: &str, destination: &str, report: &ing::VerifyReport) -> serde_json::Value {
    serde_json::json!({
        "key": key,
        "destination": destination,
        "ok": report.bad.is_empty(),
        "checked": report.checked,
        "bad": report.bad.iter().map(|b| b.dest.as_str()).collect::<Vec<_>>(),
        // each bad file's name, in the same order (the page names them without splitting a path, #1070 A3)
        "bad_leaves": report.bad.iter().map(|b| storylight_ingest::place::Place::file_text(&b.dest).map(|p| p.leaf).unwrap_or_else(|| b.dest.clone())).collect::<Vec<_>>(),
        "moved": report.moved,
    })
}

/// The copy step of an import: each file hashed as it comes off the card, copied,
/// its size and header checked, and published. It never verifies the copies
/// itself, whatever the setting says: the fresh ones come back in
/// `copied_files` for the `verify` chore ([`start_verify`]), unverified.
fn copy_step<F: FnMut(ing::ImportProgress), P: FnMut(), L: FnMut(ing::Landed)>(
    key: &str,
    shots: &[ing::Shot],
    dest: &std::path::Path,
    on_progress: F,
    pace: P,
    on_landed: L,
) -> anyhow::Result<ing::ImportOutcome> {
    copy_step_named(key, shots, None, dest, on_progress, pace, on_landed)
}

/// [`copy_step`] with the copies given new names (an import with Rename images, #794): `names[i]` is the name of `shots[i]`'s copy.
fn copy_step_named<F: FnMut(ing::ImportProgress), P: FnMut(), L: FnMut(ing::Landed)>(
    key: &str,
    shots: &[ing::Shot],
    names: Option<&[String]>,
    dest: &std::path::Path,
    on_progress: F,
    pace: P,
    on_landed: L,
) -> anyhow::Result<ing::ImportOutcome> {
    // the timeline's Copying lane (#817): the copy as bars a quarter second long, not one a file
    let mut chunks = storylight_flight::Chunked::new("import.copy", "copy");
    let mut on_progress = on_progress;
    let on_progress = move |p: ing::ImportProgress| {
        chunks.tick();
        on_progress(p);
    };
    match names {
        Some(names) => ing::import_group_landing_named(key, shots, names, dest, false, on_progress, pace, on_landed),
        None => ing::import_group_landing(key, shots, dest, false, on_progress, pace, on_landed),
    }
}

/// What an import writes before its first byte (#559, import-flow.md section
/// 3.1; the row `ingest.import.run` makes the folder off the command lane, then sends the lane this as one step, [`import_begin`]), so the Library can open the collection while the copy runs: the folder
/// exists, the record says "started" and, for a primary import, the folder is a
/// collection already, named after the event. An extra copy (another folder) is
/// none of that: it creates no collection and leaves the record alone.
///
/// The record is written as started (not verified) before anything is copied, so
/// an import that dies part-way (the app closed, the machine slept, a crash)
/// still shows as "imported, NOT verified" with Finish import, instead of looking
/// never imported while half its files sit in the folder. A second event into the
/// same folder (the destination override) finds the collection there:
/// `collection_add` dedupes by path.
fn write_started(cat: &storylight_catalog::Catalog, key: &str, name: &str, content_hash: &str, dest: &std::path::Path) -> Result<(), String> {
    let destination = dest.to_string_lossy().into_owned();
    let prev = cat.import_get(key).map_err(err)?;
    let started = ing::ImportRecord {
        destination: destination.clone(),
        // Empty until it finishes: that is what marks it unfinished.
        imported_at: String::new(),
        file_count: prev.as_ref().map(|r| r.file_count).unwrap_or(0),
        verified: false,
        content_hash: content_hash.to_string(),
        copies: prev.map(|r| r.copies).unwrap_or_default(),
    };
    cat.import_put(key, &started).map_err(err)?;
    // Named after the event (the folder's name if it has none).
    let display = if name.trim().is_empty() { ing::pathkey::display_name(&destination) } else { name.trim().to_string() };
    cat.collection_add(&destination, &display, "import").map_err(err)?;
    Ok(())
}

/// The tests' way to set an import up: the folder, then [`write_started`] (the row does the first off the lane and the second as its lane step).
#[cfg(test)]
fn prepare_import(cat: &storylight_catalog::Catalog, key: &str, name: &str, content_hash: &str, dest: &std::path::Path, extra_copy: bool) -> Result<(), String> {
    if extra_copy {
        return Ok(());
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;
    write_started(cat, key, name, content_hash, dest)
}

/// Tell the Tasks panel how many of the import's files are done (#293): the import task used to be
/// started without ever hearing about its files, so the panel sat at 0 / N until it ended. Only the
/// copy's own count is the task's: the compare of a file already at the destination reports 0, and a
/// verify pass counts its own files.
fn note_import_progress(task: u64, p: &ing::ImportProgress) {
    if matches!(p.phase.as_str(), "copy" | "done") {
        crate::tasks::progress(task, p.done);
    }
}

/// The copy of an import and what follows it: the files copied and checked, the
/// landed ones recorded and announced in 250 ms batches (primary imports), the
/// record written, the new frames queued for analysis, the verify started.
async fn run_import(
    app: tauri::AppHandle,
    cat: std::sync::Arc<storylight_catalog::Catalog>,
    key: String,
    name: String,
    content_hash: String,
    shots: Vec<ing::Shot>,
    names: Option<Vec<String>>,
    dest: PathBuf,
    extra_copy: bool,
    verify_after_copy: bool,
) -> Result<ImportResult, String> {
    let app2 = app.clone();
    let key2 = key.clone();
    let dest2 = dest.clone();
    let cat2 = cat.clone();
    let total_shots = shots.len();
    let import_label = if name.trim().is_empty() {
        "Import".to_string()
    } else {
        format!("Import {}", name.trim())
    };
    // The analysis of the new photos starts as they land (#226), and ends with the copy.
    let landing = (!extra_copy).then(|| crate::work::begin_landing_analysis(&dest.to_string_lossy()));
    let landing_in = landing.clone();
    let outcome = crate::tasks::run_job_task(
        crate::tasks::Spec {
            kind: "import",
            label: import_label,
            resource: crate::tasks::Resource::Io,
            // The user asked for this import, so it's an action: never held at
            // red like a chore. It slows down instead (pace, below). JW 2026-08-23.
            class: crate::tasks::Class::Action,
            total: total_shots,
            writes_disk: false,
        },
        move |task| {
            // The job ends once the files are copied and checked; the verify of
            // the copies is a job of its own, after the record is written (below).
            // Landed files go to the catalog and the bus in batches; an extra copy
            // is in no collection, so announces nothing.
            let batcher = landing_in.map(|landing| {
                std::cell::RefCell::new(crate::landing::Batcher::new(
                    crate::landing::AndThen(crate::landing::CatalogSink(cat2), move |paths: &[String]| landing.add(paths)),
                    &dest2.to_string_lossy(),
                    crate::landing::BATCH_EVERY,
                    std::time::Instant::now(),
                ))
            });
            let outcome = copy_step_named(
                &key2,
                &shots,
                names.as_deref(),
                &dest2,
                |p| {
                    note_import_progress(task, &p);
                    let _ = app2.emit("ingest://progress", p);
                    // A file that landed a moment ago goes out as the next starts.
                    if let Some(b) = &batcher {
                        b.borrow_mut().tick(std::time::Instant::now());
                    }
                },
                crate::tasks::pace,
                |landed| {
                    // Only what the Library reads gets a catalog row: a video, an HIF or a voice memo
                    // is copied along with the event and is not a photo to list (and to badge as undecodable).
                    if !ing::is_media_path(std::path::Path::new(&landed.path)) {
                        return;
                    }
                    if let Some(b) = &batcher {
                        b.borrow_mut().landed(landed, std::time::Instant::now());
                    }
                },
            )
            .map_err(|e| anyhow::anyhow!(e.to_string()));
            // Whatever landed before an error is announced too.
            if let Some(b) = &batcher {
                b.borrow_mut().flush(std::time::Instant::now());
            }
            outcome
        },
    )
    .await;
    // A failed import closes the pass on this drop, without a listing.
    let outcome = outcome?;

    let (record, verify_job) = finish_import(
        &cat,
        &key,
        content_hash,
        &outcome,
        extra_copy,
        verify_after_copy,
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    )?;
    if !extra_copy {
        // Sidecars that rode along with the files (an LR-managed folder, or a
        // re-import) seed flags/edits for photos we know nothing about yet.
        crate::library_cmds::seed_sidecars(&cat, &record.destination);
        // The new frames are measured once each (thumbnail, sharpness, stats; #165) so the
        // first open of this collection reads instead of decoding. Each batch of landed
        // photos was queued at the Background lane as its rows were committed, while the
        // copied bytes were in the OS file cache (#226); the folder is listed once more
        // here for what never came through a batch, and the pass ends when the last is
        // measured. A chore, not part of the import.
        if let Some(landing) = landing {
            tauri::async_runtime::spawn_blocking(move || landing.end(true));
        }
    }
    // Last, once the record is written and the rest is set going. The job runs
    // on its own task and takes no lock the next import needs: it does not hold
    // this group's import key, and `Io` is not an admitted resource (see
    // `tasks::acquire`), so the next import, an action, starts at once.
    if let Some(job) = verify_job {
        let event = if name.trim().is_empty() { crate::applog::base(&job.destination).to_string() } else { name.trim().to_string() };
        start_verify(app.clone(), cat.clone(), job, event);
    }

    Ok(ImportResult { outcome, record })
}

// ---- #1074: `ingest.import.run`, the import as a row (principle 5: one entry point for what writes the catalog and the photo files) ----

/// The row: start an import of one group. Its reply is `{destination, extra_copy}` at once, for a primary import and for an extra copy alike; the copy goes on as a
/// task and every import ends on `ingest://done` (`{key, destination, extra_copy, outcome, record}` or `{key, destination, extra_copy, error}`).
pub const IMPORT_RUN: &str = "ingest.import.run";

/// The lane step of the row: the catalog writes an import makes before its first byte (the record "started", the collection, the planned names), as one quick step
/// on the command lane. Not a command. The row itself runs OFF the lane, because what comes before it reads the disk (the room on the volume, making the folder)
/// and a network drive can stall there (#1048).
pub const IMPORT_BEGIN: &str = "ingest.import.begin";

const IMPORT_LANE_TURN: std::time::Duration = std::time::Duration::from_secs(300);

/// The tokens of requests whose lane step the row gave up waiting for: when the lane gets to such a step later it does nothing, so an import the page was told
/// had failed does not write its record and collection afterwards.
static GAVE_UP: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
static NEXT_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn gave_up(token: u64) {
    GAVE_UP.lock().unwrap_or_else(|e| e.into_inner()).push(token);
}

/// Whether the step of `token` was given up on (and forget it).
fn was_given_up(token: u64) -> bool {
    let mut g = GAVE_UP.lock().unwrap_or_else(|e| e.into_inner());
    let n = g.len();
    g.retain(|t| *t != token);
    g.len() != n
}

/// What the row asks of the disk before its first byte; the app's own is [`RealDisk`], a test hands in its own.
pub(crate) trait ImportDisk {
    fn space(&self, dir: &std::path::Path) -> Option<storylight_ingest::diskfree::DiskSpace>;
    fn make_dir(&self, dir: &std::path::Path) -> std::io::Result<()>;
}

pub(crate) struct RealDisk;

/// Test only: how long the real disk's questions stall, as a network drive that does not answer would.
#[cfg(test)]
pub(crate) static STALL_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl ImportDisk for RealDisk {
    fn space(&self, dir: &std::path::Path) -> Option<storylight_ingest::diskfree::DiskSpace> {
        storylight_ingest::diskfree::disk_space(dir)
    }
    fn make_dir(&self, dir: &std::path::Path) -> std::io::Result<()> {
        #[cfg(test)]
        std::thread::sleep(std::time::Duration::from_millis(STALL_MS.load(std::sync::atomic::Ordering::SeqCst)));
        std::fs::create_dir_all(dir)
    }
}

/// An import that has passed its checks and written its first records: what the copy needs.
pub(crate) struct Prepared {
    running: ImportingKey,
    key: String,
    name: String,
    content_hash: String,
    shots: Vec<ing::Shot>,
    names: Option<Vec<String>>,
    dest: PathBuf,
    extra_copy: bool,
    verify: bool,
    auto_color: bool,
    auto_wb: bool,
}

/// `ingest.import.run`: `{ key, name, start, content_hash, shots, dest?, extra_copy, force_verify?, rename?, auto_color?, auto_wb? }`.
pub fn import_run(c: &crate::commands::Ctx) -> Result<crate::commands::Run, String> {
    let p = import_prepare(c, &RealDisk)?;
    let cat = crate::commands::arc_of(c.cat).ok_or("the catalog is not ready")?;
    let reply = import_launch(p, cat)?;
    Ok(crate::commands::Run::Done(reply))
}

/// Everything before the copy: the checks, the folder, the lane step. Nothing is started, no folder made, no collection added, when a check refuses.
pub(crate) fn import_prepare(c: &crate::commands::Ctx, disk: &dyn ImportDisk) -> Result<Prepared, String> {
    import_prepare_within(c, disk, IMPORT_LANE_TURN)
}

/// [`import_prepare`] with the lane's turn given (a test shortens it).
pub(crate) fn import_prepare_within(c: &crate::commands::Ctx, disk: &dyn ImportDisk, lane_turn: std::time::Duration) -> Result<Prepared, String> {
    let p = &c.msg.payload;
    let text = |k: &str| p.get(k).and_then(serde_json::Value::as_str).map(str::to_string);
    let flag = |k: &str| p.get(k).and_then(serde_json::Value::as_bool);
    let key = text("key").ok_or("key is required")?;
    let name = text("name").unwrap_or_default();
    let start = text("start").unwrap_or_default();
    let content_hash = text("content_hash").unwrap_or_default();
    let shots: Vec<ing::Shot> = serde_json::from_value(p.get("shots").cloned().unwrap_or_else(|| serde_json::json!([]))).map_err(|e| format!("shots: {e}"))?;
    let override_dest = text("dest");
    let extra_copy = flag("extra_copy").unwrap_or(false);
    let Some(running) = ImportingKey::take(&key) else {
        return Err(ALREADY_IMPORTING.into());
    };
    let settings = c.cat.settings();
    if settings.library_root.trim().is_empty() && override_dest.is_none() {
        return Err("No library folder set — choose one with the settings cog first.".into());
    }
    let dest: PathBuf = match &override_dest {
        Some(d) => PathBuf::from(d),
        None => ing::destination_for(&settings, &name, &start),
    };
    let rename = text("rename");
    let typed_base = if extra_copy { None } else { rename.as_deref().filter(|t| !t.trim().is_empty()).map(ing::check_rename_base).transpose()? };
    // Room first (#424): an import that would not fit, with the margin left free, starts nothing: no folder, no merge, no copy.
    storylight_ingest::diskfree::check_import_space(&shots, &dest, typed_base.is_some(), |d| disk.space(d))?;
    if !extra_copy {
        disk.make_dir(&dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;
    }
    let token = NEXT_TOKEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let step = serde_json::json!({ "token": token, "key": key, "name": name, "content_hash": content_hash, "dest": dest.to_string_lossy(), "extra_copy": extra_copy, "rename": typed_base, "shots": shots });
    let reply = c.bus.call(storylight_bus::Message::backend(IMPORT_BEGIN, step), lane_turn).map_err(|e| {
        gave_up(token); // a step still queued on the lane does nothing when it is served
        e
    })?;
    let names: Option<Vec<String>> = serde_json::from_value(reply.get("names").cloned().unwrap_or(serde_json::Value::Null)).map_err(|e| format!("names: {e}"))?;
    Ok(Prepared {
        running,
        key,
        name,
        content_hash,
        shots,
        names,
        dest,
        extra_copy,
        verify: verify_wanted(settings.verify_after_copy, flag("force_verify")),
        auto_color: flag("auto_color").unwrap_or(false),
        auto_wb: flag("auto_wb").unwrap_or(false),
    })
}

/// [`IMPORT_BEGIN`], served on the command lane: the record written as started (not verified), the folder a collection named after the event, the names planned.
/// An extra copy is none of that (it makes no collection and leaves the record alone). Answers `{ names }`.
pub fn import_begin(cat: &storylight_catalog::Catalog, m: &storylight_bus::Message) -> Result<serde_json::Value, String> {
    let p = &m.payload;
    if p.get("token").and_then(serde_json::Value::as_u64).is_some_and(was_given_up) {
        return Err("The import gave up waiting for the library and was not started.".into());
    }
    let text = |k: &str| p.get(k).and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    let (key, name, content_hash, dest) = (text("key"), text("name"), text("content_hash"), PathBuf::from(text("dest")));
    if p.get("extra_copy").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        return Ok(serde_json::json!({ "names": null }));
    }
    let shots: Vec<ing::Shot> = serde_json::from_value(p.get("shots").cloned().unwrap_or_else(|| serde_json::json!([]))).map_err(|e| format!("shots: {e}"))?;
    let typed = p.get("rename").and_then(serde_json::Value::as_str);
    write_started(cat, &key, &name, &content_hash, &dest)?;
    let names = plan_import_rename(cat, &key, &shots, typed, &dest)?;
    Ok(serde_json::json!({ "names": names }))
}

/// The copy, set going as the task it is; the row answers now. Every import ends on `ingest://done`.
fn import_launch(p: Prepared, cat: std::sync::Arc<storylight_catalog::Catalog>) -> Result<serde_json::Value, String> {
    let app = crate::tasks::app().cloned().ok_or("the app is not ready")?;
    let destination = p.dest.to_string_lossy().into_owned();
    let reply = serde_json::json!({ "destination": destination, "extra_copy": p.extra_copy });
    let Prepared { running, key, name, content_hash, shots, names, dest, extra_copy, verify, auto_color, auto_wb } = p;
    let (done_key, done_destination) = (key.clone(), destination.clone());
    let app2 = app.clone();
    let copy = tauri::async_runtime::spawn(async move {
        let _running = running; // held until the import has ended
        let label = name.clone();
        let event = match run_import(app, cat, key.clone(), name, content_hash, shots, names, dest, extra_copy, verify).await {
            Ok(done) => {
                // Auto color correction (#794 S4): after the copy, as background work, on the photos this run copied.
                if !extra_copy && (auto_color || auto_wb) {
                    start_auto_after_import(&label, auto_targets(&done.outcome.copied_files), auto_color, auto_wb);
                }
                serde_json::json!({ "key": key, "destination": destination, "extra_copy": extra_copy, "outcome": done.outcome, "record": done.record })
            }
            Err(e) => {
                crate::applog::warn("proc", &format!("import of {destination} failed: {e}"));
                serde_json::json!({ "key": key, "destination": destination, "extra_copy": extra_copy, "error": e })
            }
        };
        event
    });
    // A copy that panicked still ends the import for the page (the extra copy depends on this event as much as a primary import does).
    tauri::async_runtime::spawn(async move {
        let event = copy.await.unwrap_or_else(|e| {
            crate::applog::warn("proc", &format!("import of {done_destination} stopped: {e}"));
            serde_json::json!({ "key": done_key, "destination": done_destination, "extra_copy": extra_copy, "error": format!("The import stopped unexpectedly: {e}") })
        });
        let _ = app2.emit("ingest://done", event);
    });
    Ok(reply)
}

/// The names an import gives its copies (#794): `None` when its copies keep the card's names. An import that renamed before keeps its
/// base and every name it gave (a file the record names keeps that name; a new one continues from the highest number in the folder),
/// so Finish import and Import N new go on where it left off; otherwise `typed` starts one. The result is kept on the record.
fn plan_import_rename(
    cat: &storylight_catalog::Catalog,
    key: &str,
    shots: &[ing::Shot],
    typed: Option<&str>,
    dest: &std::path::Path,
) -> Result<Option<Vec<String>>, String> {
    let prior = cat.import_rename_get(key).map_err(err)?;
    let base = match (&prior, typed) {
        (Some(p), _) => p.base.clone(),
        (None, Some(t)) => t.to_string(),
        (None, None) => return Ok(None),
    };
    let known = prior.map(|p| p.names).unwrap_or_default();
    let names = ing::plan_renames(shots, &base, dest, &known);
    let mut all = known;
    for (s, n) in shots.iter().zip(&names) {
        all.insert(ing::card_key(s), n.clone());
    }
    cat.import_rename_put(key, &ing::RenameRecord { base, names: all }).map_err(err)?;
    Ok(Some(names))
}

/// The photos Auto color correction is applied to after an import: the files this run freshly copied that the Library lists as photos
/// (a video, an HIF or a voice memo is copied along and is not one), in the order they were copied. A file found already in the folder
/// is not here: an earlier import already had its Auto, or chose not to.
fn auto_targets(copied: &[ing::CopiedFile]) -> Vec<String> {
    copied.iter().filter(|c| ing::is_media_path(std::path::Path::new(&c.dest))).map(|c| c.dest.clone()).collect()
}

/// What the Auto pass over an import's photos declares about itself. The person asked for it when they started the import ("auto color on import"), so
/// it is part of that import: an action, slowed under pressure and never parked (JW 2026-08-23: "If I ask for an import, it's user-initiated. Better do it
/// slowly but not as a chore", #968).
fn auto_after_import_spec(label: &str, total: usize) -> crate::tasks::Spec {
    crate::tasks::Spec {
        kind: "auto",
        label: format!("Auto color on {total} photos of {}", if label.trim().is_empty() { "the import" } else { label.trim() }),
        resource: crate::tasks::Resource::GpuDecode,
        class: crate::tasks::Class::Action,
        total,
        writes_disk: false,
    }
}

/// Auto color correction after an import (#794 S4): as a background chore (paced and held at red like the other chores) that starts once
/// the copy has ended, Auto is read for each photo and put on all of them as ONE history step ("Auto on import: <name>, N photos"), so
/// one Undo takes it off the import and the history is not buried. A photo that already has an edit is skipped (its edit wins). It only
/// sets the library's edit rows: the files, the originals and the copies, are never changed.
fn start_auto_after_import(label: &str, paths: Vec<String>, color: bool, wb: bool) {
    if paths.is_empty() {
        return;
    }
    let total = paths.len();
    let spec = auto_after_import_spec(label, total);
    let name = label.to_string();
    // These photos are waiting for their Auto from now to the end of the task, however it ends (#995); announced now, so an open photo says so.
    let waiting = crate::auto_pending::Pending::begin(&paths);
    crate::tasks::spawn_job_task(spec, move |task| {
        let _waiting = waiting;
        let cancel = storylight_pipeline::CancelFlag::default();
        crate::tasks::register_cancel(task, cancel.clone());
        crate::tasks::progress(task, 0);
        let mut tick = |i: usize| {
            crate::tasks::pace(); // slower under pressure, never parked: the person asked for it with the import (#968)
            crate::tasks::progress(task, i);
        };
        match crate::commands::auto::apply_to_import(&name, paths, color, wb, &cancel, &mut tick) {
            Ok((applied, skipped)) if skipped == 0 => Ok(format!("Auto color applied to {applied} photos")),
            Ok((applied, skipped)) => Ok(format!("Auto color applied to {applied} photos; {skipped} left as they were (edited, or not readable)")),
            Err(e) if e == "cancelled" => Err(anyhow::Error::new(storylight_pipeline::Cancelled)),
            Err(e) => Err(anyhow::anyhow!(e)),
        }
    });
}

/// What the Rename images field shows under it: the first and last names, or why the text is refused.
#[derive(serde::Serialize, Default)]
pub struct RenamePreview {
    pub error: Option<String>,
    pub first: String,
    pub last: String,
    pub count: usize,
}

/// The preview of a rename (#794): the names the files of `shots` would get, in capture order, from 1.
#[tauri::command(async)]
pub fn ingest_rename_preview(base: String, shots: Vec<ing::Shot>) -> RenamePreview {
    let base = match ing::check_rename_base(&base) {
        Ok(b) => b,
        Err(error) => return RenamePreview { error: Some(error), ..Default::default() },
    };
    let names = ing::plan_renames(&shots, &base, std::path::Path::new(""), &Default::default());
    let mut order: Vec<usize> = (0..shots.len()).collect();
    order.sort_by(|&a, &b| shots[a].epoch.cmp(&shots[b].epoch).then(shots[a].filename.cmp(&shots[b].filename)));
    RenamePreview {
        error: None,
        first: order.first().map(|&i| names[i].clone()).unwrap_or_default(),
        last: order.last().map(|&i| names[i].clone()).unwrap_or_default(),
        count: shots.len(),
    }
}

/// Whether an import's fresh copies are verified: the setting says so, or this import asks for it (#794: an import that is to delete
/// the card's originals afterwards is verified whatever the setting).
fn verify_wanted(setting: bool, force: Option<bool>) -> bool {
    setting || force.unwrap_or(false)
}

/// Run `f` on a plain thread of its own at the lowest OS priority, like the
/// library's chore pools, and give back what it returns (a panic in `f` unwinds
/// on the caller). The lowering ends with the thread, so the caller, a pooled
/// blocking thread, is never left lowered.
pub(crate) fn on_lowest_priority_thread<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        s.spawn(move || {
            storylight_library::lowest_current_thread_priority();
            // The copies' verify reads every file back: background I/O, so a photo the user
            // opens meanwhile is not queued behind it (#469 MSG-48).
            storylight_library::background_current_thread();
            f()
        })
        .join()
    })
    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// The hashing of the `verify` chore: [`ing::verify_copies`] on a thread of its
/// own at the lowest OS priority ([`on_lowest_priority_thread`]). `each` runs
/// ahead of every file, on that thread.
fn verify_job_copies(files: &[ing::CopiedFile], each: impl FnMut(usize, &ing::CopiedFile) + Send) -> ing::VerifyReport {
    on_lowest_priority_thread(|| ing::verify_copies(files, each))
}

/// The `ingest://verify-progress` event: the verify of the copies in
/// `destination` (event `key`) is about to hash file `done` (0-based) of
/// `total`, named `current`.
fn verify_progress_event(key: &str, destination: &str, done: usize, total: usize, current: &str) -> serde_json::Value {
    serde_json::json!({ "key": key, "destination": destination, "done": done, "total": total, "current": current })
}

/// [`verify_job_copies`] over a job's files. `announce` is given the
/// `ingest://verify-progress` event ahead of every file; `each` runs after it
/// with the file's index (the chore reports its task progress and takes its
/// health throttle there).
fn verify_job_report(job: &VerifyJob, mut announce: impl FnMut(serde_json::Value) + Send, mut each: impl FnMut(usize) + Send) -> ing::VerifyReport {
    let total = job.files.len();
    let mut chunks = storylight_flight::Chunked::new("import.verify", "copy"); // the timeline's Copying lane (#817)
    verify_job_copies(&job.files, |i, file| {
        chunks.tick();
        announce(verify_progress_event(&job.key, &job.destination, i, total, &file.name));
        each(i);
    })
}

/// What the verify of an import's copies declares about itself: part of the import the person asked for ("If I ask for an import, it's user-initiated.
/// Better do it slowly but not as a chore", DECISIONS 2026-08-23), so an action: paced under pressure, never parked (#968).
fn verify_spec(event: &str, total: usize) -> crate::tasks::Spec {
    crate::tasks::Spec { kind: "verify", label: format!("Verifying {event}"), resource: crate::tasks::Resource::Io, class: crate::tasks::Class::Action, total, writes_disk: false }
}

/// Verify an import's fresh copies as a background chore: one file at a time on
/// a thread of its own at the lowest OS priority ([`verify_job_copies`]),
/// held at red and trickled at orange like the other chores, and waiting on no
/// import. `ingest://verify-progress` names each file ahead of its hashing
/// ([`verify_job_report`]). When it ends the record is marked verified if at
/// least one copy was hashed and none was bad ([`finish_verify`]) and
/// `ingest://verified` says how it went. A bad copy is left where it is.
fn start_verify(app: tauri::AppHandle, cat: std::sync::Arc<storylight_catalog::Catalog>, job: VerifyJob, event: String) {
    tauri::async_runtime::spawn(async move {
        let t0 = std::time::Instant::now();
        let total = job.files.len();
        let announce_to = app.clone();
        let done = crate::tasks::run_job_task(
            verify_spec(&event, total),
            move |task| {
                // The health throttle runs ahead of each file (#381), progress after.
                let report = verify_job_report(
                    &job,
                    |p| {
                        let _ = announce_to.emit("ingest://verify-progress", p);
                    },
                    |i| {
                        crate::tasks::progress(task, i);
                        crate::tasks::pace(); // verify only reads; slower under pressure, never parked: part of the import the person asked for (#968)
                    },
                );
                crate::tasks::progress(task, total);
                Ok(finish_verify(&cat, &job, &report))
            },
        )
        .await;
        match done {
            Ok(payload) => {
                crate::applog::proc(&format!("verify DONE: {event} - {total} files in {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0));
                let _ = app.emit("ingest://verified", payload);
            }
            Err(e) => crate::applog::warn("proc", &format!("verify failed: {event}: {e}")),
        }
    });
}

/// The first ten of `items` joined with "; ", and how many more there are.
fn listed(items: Vec<String>) -> String {
    let more = items.len().saturating_sub(10);
    let shown = items.into_iter().take(10).collect::<Vec<_>>().join("; ");
    if more > 0 { format!("{shown}; and {more} more") } else { shown }
}

/// Record how a verify ended: mark the import record when at least one copy was
/// hashed and none was bad, say in the log what was bad and what was moved away,
/// and return the `ingest://verified` event. A copy moved or removed since the
/// import is not bad: deleting from the card re-hashes every card file against
/// its copy and keeps any file that has none.
fn finish_verify(cat: &storylight_catalog::Catalog, job: &VerifyJob, report: &ing::VerifyReport) -> serde_json::Value {
    if !report.bad.is_empty() {
        let bad = report.bad.iter().map(|b| format!("{} ({})", b.dest, b.reason)).collect();
        crate::applog::warn(
            "proc",
            &format!("verify: {} of {} copies failed the check against what came off the card: {}", report.bad.len(), report.checked, listed(bad)),
        );
        // Each bad copy is badged in the Library until the user dismisses it (#565).
        let marks: Vec<(String, String)> = report.bad.iter().map(|b| (b.dest.clone(), b.reason.clone())).collect();
        if let Err(e) = cat.set_verify_failed(&marks) {
            crate::applog::warn("proc", &format!("verify: could not mark the bad copies on their photos: {e}"));
        }
        // ...with the card file each was made from, so a clean re-copy of that same file can clear it (#661).
        let sources: Vec<(String, String)> = report.bad.iter().filter_map(|b| job.files.iter().find(|f| f.dest == b.dest).map(|f| (b.dest.clone(), source_of(f)))).collect();
        if let Err(e) = cat.set_verify_sources(&sources) {
            crate::applog::warn("proc", &format!("verify: could not note which card files the bad copies came from: {e}"));
        }
    }
    if !report.moved.is_empty() {
        crate::applog::warn(
            "proc",
            &format!("verify: {} copies moved or removed since the copy, not checked: {}", report.moved.len(), listed(report.moved.clone())),
        );
    }
    let replaced = clear_replaced_marks(cat, job, report);
    // An extra copy counts once its verify passed: every file hashed clean, and none failed to copy (#290).
    if job.extra_copy && !job.had_failures && report.checked > 0 && report.bad.is_empty() {
        if let Err(e) = cat.import_add_copy(&job.key, &job.destination) {
            crate::applog::warn("proc", &format!("verify: could not note the extra copy {} on {}: {e}", job.destination, job.key));
        }
    }
    if may_mark_verified(job, report) {
        // One conditional UPDATE, not a read and a rewrite of the whole row:
        // the verify holds no import key, so an extra copy, a relink or a new
        // import may write the row at any moment. It marks the record only if
        // it is still the one the import wrote.
        if let Err(e) = cat.import_mark_verified(&job.key, &job.written.destination, &job.written.imported_at) {
            crate::applog::warn("proc", &format!("verify: could not mark {} verified: {e}", job.key));
        }
    }
    let mut event = verified_event(&job.key, &job.destination, report);
    event["replaced"] = serde_json::json!(replaced.iter().map(|(old, new)| serde_json::json!({ "old": old, "new": new })).collect::<Vec<_>>());
    event
}

/// What identifies the card file a copy was made from: its key (folder on the card and name), size and the hash taken as it came off (#661).
fn source_of(f: &ing::CopiedFile) -> String {
    format!("{}\t{}\t{}", f.source, f.size, f.hash)
}

/// A clean re-copy of a card file that had a bad copy clears that copy's failed-copy mark (#661). Copy again puts a differing file under a
/// numbered name (`IMG_0001-2.CR3`, or `colors-7-2.CR3` after a rename) and leaves the bad one where it is, so its amber mark stayed until
/// the user dismissed it. A mark goes only when the clean copy is of the SAME card file as the bad one (the same key, size and hash): the
/// `IMG_0001` of 100CANON and the `IMG_0001` of 101CANON are two photos, and the second's clean copy at `IMG_0001-2` clears nothing of the
/// first. The bad file itself is never touched. Returns `(old name, new name)` for each mark cleared, so the row can say "replaced by".
fn clear_replaced_marks(cat: &storylight_catalog::Catalog, job: &VerifyJob, report: &ing::VerifyReport) -> Vec<(String, String)> {
    let same = |a: &str, b: &str| storylight_ingest::pathkey::canon(a) == storylight_ingest::pathkey::canon(b);
    let mut cleared = Vec::new();
    for f in &job.files {
        if report.bad.iter().any(|b| same(&b.dest, &f.dest)) || report.moved.iter().any(|m| same(m, &f.dest)) {
            continue; // not a clean copy
        }
        let dest = std::path::Path::new(&f.dest);
        let (Some(folder), Some(landed)) = (dest.parent().and_then(|d| d.to_str()), dest.file_name().and_then(|n| n.to_str())) else { continue };
        match cat.replace_verify_failed(folder, &source_of(f)) {
            Ok(paths) => {
                for (old_path, old_name) in paths {
                    if !same(&old_path, &f.dest) {
                        cleared.push((old_name, landed.to_string()));
                    }
                }
            }
            Err(e) => crate::applog::warn("proc", &format!("verify: could not clear a failed-copy mark for {}: {e}", f.dest)),
        }
    }
    if !cleared.is_empty() {
        crate::applog::proc(&format!("verify: {} failed-copy marks cleared, replaced by a clean copy: {}", cleared.len(), listed(cleared.iter().map(|(o, n)| format!("{o} by {n}")).collect())));
    }
    cleared
}

/// What a delete from the card would do right now, counted and NOT done (#132): the same refusals and the same per-file check
/// (size and blake3 against the copy), read only. The Delete-from-card confirmation names its count from this.
#[tauri::command]
pub async fn ingest_delete_preview(
    cat: tauri::State<'_, CatalogState>,
    key: String,
    shots: Vec<ing::Shot>,
) -> Result<ing::CardDelete, String> {
    crate::commands::card_delete::task(&cat.0, key, shots, true, true).await
}

#[tauri::command(async)]
pub fn ingest_reveal(path: String) -> Result<(), String> {
    std::process::Command::new("explorer")
        .arg(storylight_catalog::pathkey::native(&path))
        .spawn()
        .map(|_| ())
        .map_err(err)
}

#[cfg(test)]
mod importing_tests {
    use super::*;

    /// One import per group at a time; the key frees when the import ends,
    /// however it ends.
    #[test]
    fn a_group_imports_once_at_a_time() {
        let a = ImportingKey::take("smoke|a|1").expect("free");
        assert!(ImportingKey::take("smoke|a|1").is_none(), "a second import of the same group is refused");
        let b = ImportingKey::take("smoke|b|1");
        assert!(b.is_some(), "another group isn't held up");
        drop(a);
        assert!(ImportingKey::take("smoke|a|1").is_some(), "free again once the first ends");
        let r = std::panic::catch_unwind(|| {
            let _k = ImportingKey::take("smoke|c|1").unwrap();
            panic!("import panicked");
        });
        assert!(r.is_err());
        assert!(ImportingKey::take("smoke|c|1").is_some(), "a panicking import frees its key");
    }
}

#[cfg(test)]
mod priority_tests {
    use super::copy_step_tests::raf_card;
    use super::*;

    /// The calling thread's OS priority (Windows only: elsewhere there is none to read).
    #[cfg(windows)]
    fn priority() -> i32 {
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
        // SAFETY: GetCurrentThread is a pseudo-handle to the calling thread.
        unsafe { GetThreadPriority(GetCurrentThread()) }
    }

    #[cfg(not(windows))]
    fn priority() -> i32 {
        0
    }

    /// The `verify` chore's hashing, as `start_verify` runs it, goes through a
    /// thread of its own at the lowest OS priority, in background mode: every file is hashed there,
    /// and the thread that called for it (a pooled blocking thread in the app)
    /// is left as it was.
    #[test]
    fn the_verify_chore_hashes_every_file_on_a_thread_of_its_own_at_the_lowest_priority() {
        let d = std::env::temp_dir().join(format!("sl-verify-priority-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let shots = raf_card(&d.join("card"));
        let out = copy_step("smoke|DSCF0000.RAF|1", &shots, &d.join("dest"), |_| {}, || {}, |_| {}).unwrap();
        assert_eq!(out.copied_files.len(), 3, "{:?}", out.failures);

        let (caller, before) = (std::thread::current().id(), priority());
        let mut seen = Vec::new();
        let report = verify_job_copies(&out.copied_files, |_, _| {
            seen.push((std::thread::current().id(), priority(), storylight_library::in_background_mode()))
        });
        assert_eq!((report.checked, report.bad.len(), seen.len()), (3, 0, 3), "{report:?}");
        for (id, inside, in_background) in seen {
            assert_ne!(id, caller, "its own thread, not the caller's");
            #[cfg(windows)]
            {
                use windows::Win32::System::Threading::THREAD_PRIORITY_NORMAL;
                assert_eq!(before, THREAD_PRIORITY_NORMAL.0, "a test thread starts at normal priority");
                // In background mode (the lowest CPU priority, and it also lowers the thread's I/O priority, #469 MSG-48). The
                // OS's own reading of the thread's memory priority says so, at any process class (the CPU reading is relative
                // to the class: an Idle-class test run reads 0 for it, #1007).
                assert!(in_background, "the hashing thread is in background mode (its memory priority is lowered)");
            }
            let _ = (inside, in_background);
        }
        assert_eq!(priority(), before, "the caller's own priority is not lowered");
        std::fs::remove_dir_all(d).ok();
    }

    /// A panic inside the thread still unwinds on the caller, where the task
    /// records it.
    #[test]
    fn a_panic_on_the_lowest_priority_thread_unwinds_on_the_caller() {
        assert!(std::panic::catch_unwind(|| on_lowest_priority_thread(|| panic!("verify panicked"))).is_err());
    }
}

#[cfg(test)]
mod copy_step_tests {
    use super::*;

    /// A card folder of three RAF files (a 16-byte signature, then picture data).
    pub(super) fn raf_card(card: &std::path::Path) -> Vec<ing::Shot> {
        std::fs::create_dir_all(card).unwrap();
        (0..3u8)
            .map(|i| {
                let name = format!("DSCF000{i}.RAF");
                let bytes = [b"FUJIFILMCCD-RAW ".as_slice(), &[i + 1; 2000]].concat();
                std::fs::write(card.join(&name), &bytes).unwrap();
                ing::Shot {
                    path: card.join(&name).to_string_lossy().into_owned(),
                    filename: name,
                    captured: String::new(),
                    epoch: 0,
                    size: bytes.len() as u64,
                    is_raw: true,
                }
            })
            .collect()
    }

    /// The import's own copy step never runs the verify, whatever the setting
    /// says: the fresh copies come back for the chore, unverified, with no
    /// per-file "verify" phase and nothing counted as verified.
    #[test]
    fn the_copy_step_leaves_the_verify_to_the_chore() {
        let d = std::env::temp_dir().join(format!("sl-copystep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let shots = raf_card(&d.join("card"));
        let mut events = Vec::new();
        let out = copy_step("smoke|DSCF0000.RAF|1", &shots, &d.join("dest"), |p| events.push(p), || {}, |_| {}).unwrap();
        assert_eq!((out.copied, out.failures.len(), out.copied_files.len()), (3, 0, 3), "{:?}", out.failures);
        assert!(!out.verified, "a fresh copy is not verified by the copy that made it");
        assert!(events.iter().all(|p| p.phase != "verify"), "no verify pass inside the import: {events:?}");
        assert!(events.iter().all(|p| p.bytes_verified == 0), "no fresh copy counted as verified: {events:?}");
        std::fs::remove_dir_all(d).ok();
    }
}

#[cfg(test)]
mod verify_tests {
    use super::copy_step_tests::raf_card;
    use super::*;
    use storylight_catalog::Catalog;

    const KEY: &str = "smoke|IMG_0001.CR3|1";
    const DEST: &str = "E:/Photography/2026/Shoot";
    const WHEN: &str = "2026-10-24 12:00:00";

    /// A fresh folder named after the test and the process.
    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-verify-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A catalog in a fresh folder.
    fn catalog(tag: &str) -> (Catalog, PathBuf) {
        let d = scratch(tag);
        (Catalog::open_at(&d.join("c.slcat"), None).unwrap().0, d)
    }

    fn copied(name: &str) -> ing::CopiedFile {
        ing::CopiedFile { name: name.into(), dest: format!("{DEST}/{name}"), size: 10, hash: "00".into(), source: format!("100CANON/{name}") }
    }

    /// What `import_group` returned: `fresh` files copied, `skipped` found there.
    fn outcome(fresh: &[&str], skipped: usize, failures: &[&str], verified: bool) -> ing::ImportOutcome {
        ing::ImportOutcome {
            destination: DEST.into(),
            copied: fresh.len(),
            skipped,
            verified,
            failures: failures.iter().map(|f| f.to_string()).collect(),
            warnings: Vec::new(),
            copied_files: fresh.iter().map(|n| copied(n)).collect(),
        }
    }

    fn report(checked: usize, bad: &[&str], moved: &[&str]) -> ing::VerifyReport {
        ing::VerifyReport {
            checked,
            bad: bad.iter().map(|n| ing::BadCopy { dest: format!("{DEST}/{n}"), reason: "differs".into() }).collect(),
            moved: moved.iter().map(|n| format!("{DEST}/{n}")).collect(),
        }
    }

    fn record(destination: &str, imported_at: &str) -> ing::ImportRecord {
        ing::ImportRecord {
            destination: destination.into(),
            imported_at: imported_at.into(),
            file_count: 2,
            verified: false,
            content_hash: "hash".into(),
            copies: vec![],
        }
    }

    fn stored(cat: &Catalog) -> ing::ImportRecord {
        cat.import_get(KEY).unwrap().expect("a record")
    }

    /// Three real files copied by the import's copy step, and the verify job
    /// the app would start for them (the setting on). Returns the job and the
    /// folder the copies are in.
    fn imported(tag: &str, cat: &Catalog) -> (VerifyJob, PathBuf) {
        let d = scratch(tag);
        let shots = raf_card(&d.join("card"));
        let dest = d.join("dest");
        let out = copy_step(KEY, &shots, &dest, |_| {}, || {}, |_| {}).unwrap();
        let (_, job) = finish_import(cat, KEY, "hash".into(), &out, false, true, WHEN.into()).unwrap();
        (job.expect("fresh copies with the setting on get a verify job"), dest)
    }

    #[test]
    fn the_record_is_written_before_a_verify_job_is_handed_back_and_only_its_end_marks_it() {
        let (cat, dir) = catalog("order");
        let out = outcome(&["IMG_0001.CR3", "IMG_0002.CR3"], 1, &[], false);
        let (record, job) = finish_import(&cat, KEY, "hash".into(), &out, false, true, WHEN.into()).unwrap();

        // The import is complete (record finished, files counted) and not verified yet...
        let job = job.expect("fresh copies with the setting on get a verify job");
        let s = stored(&cat);
        assert_eq!((s.destination.as_str(), s.imported_at.as_str(), s.file_count, s.verified), (DEST, WHEN, 3, false));
        assert_eq!(record.imported_at, WHEN);
        assert_eq!((job.files.clone(), job.extra_copy, job.had_failures, job.written.imported_at.as_str()), (out.copied_files.clone(), false, false, WHEN));

        // ...until the verify itself ends clean.
        let event = finish_verify(&cat, &job, &report(2, &[], &[]));
        assert!(stored(&cat).verified);
        assert_eq!((event["key"].as_str(), event["ok"].as_bool(), event["checked"].as_u64()), (Some(KEY), Some(true), Some(2)));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn with_the_setting_off_no_job_starts_and_fresh_copies_stay_unverified() {
        let (cat, dir) = catalog("off");
        let (_, job) = finish_import(&cat, KEY, "hash".into(), &outcome(&["IMG_0001.CR3"], 0, &[], false), false, false, WHEN.into()).unwrap();
        assert!(job.is_none(), "setting off: no verify job");
        assert!(!stored(&cat).verified, "so the record stays unverified and Delete from card stays unavailable");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn no_job_when_nothing_was_copied() {
        let (cat, dir) = catalog("none");
        // Everything was already there and compared with the source: verified, nothing to verify.
        let (_, job) = finish_import(&cat, KEY, "hash".into(), &outcome(&[], 4, &[], true), false, true, WHEN.into()).unwrap();
        assert!(job.is_none());
        assert!(stored(&cat).verified);
        std::fs::remove_dir_all(dir).ok();
    }

    /// #290: "Make another copy" is recorded only when it worked, and once per folder. A backup that failed
    /// after 300 of 1,800 files used to read "1 extra copy" from then on, a false record of a backup.
    #[test]
    fn an_extra_copy_is_recorded_only_when_it_worked_and_once_per_folder() {
        let (cat, dir) = catalog("extra-copies");
        finish_import(&cat, KEY, "hash".into(), &outcome(&["IMG_0001.CR3"], 0, &[], false), false, false, WHEN.into()).unwrap();
        let to = |dest: &str, failures: &[&str]| {
            let mut o = outcome(&["IMG_0001.CR3"], 0, failures, false);
            o.destination = dest.into();
            o
        };
        // A copy that failed part-way is not a copy.
        finish_import(&cat, KEY, "hash".into(), &to("F:/Backup/Shoot", &["IMG_0002.CR3: disk full"]), true, false, WHEN.into()).unwrap();
        assert!(stored(&cat).copies.is_empty(), "a failed backup is not recorded: {:?}", stored(&cat).copies);
        // One that worked is.
        finish_import(&cat, KEY, "hash".into(), &to("F:/Backup/Shoot", &[]), true, false, WHEN.into()).unwrap();
        assert_eq!(stored(&cat).copies, vec!["F:/Backup/Shoot".to_string()]);
        // The same folder again, spelled another way, is the same copy.
        finish_import(&cat, KEY, "hash".into(), &to(r"f:\backup\shoot\", &[]), true, false, WHEN.into()).unwrap();
        assert_eq!(stored(&cat).copies.len(), 1, "{:?}", stored(&cat).copies);
        // A second folder is a second copy.
        finish_import(&cat, KEY, "hash".into(), &to("G:/Other/Shoot", &[]), true, false, WHEN.into()).unwrap();
        assert_eq!(stored(&cat).copies.len(), 2);
        std::fs::remove_dir_all(dir).ok();
    }

    /// One file failing does not leave the event's other copies unchecked: the
    /// job still runs and still names a bad copy, but the import is not verified.
    #[test]
    fn a_failed_file_does_not_stop_the_verify_of_the_other_copies() {
        let (cat, dir) = catalog("failed");
        let failed = outcome(&["IMG_0001.CR3"], 0, &["IMG_0002.CR3: no free name left for this photo"], false);
        let (_, job) = finish_import(&cat, KEY, "hash".into(), &failed, false, true, WHEN.into()).unwrap();
        let job = job.expect("the copy that landed is verified although another file failed");
        assert!(job.had_failures);
        assert_eq!(job.files.len(), 1);
        assert!(!stored(&cat).verified);

        let event = finish_verify(&cat, &job, &report(1, &["IMG_0001.CR3"], &[]));
        assert_eq!(event["ok"].as_bool(), Some(false));
        assert_eq!(event["bad"], serde_json::json!([format!("{DEST}/IMG_0001.CR3")]));
        assert_eq!(event["bad_leaves"], serde_json::json!(["IMG_0001.CR3"]), "the fact names each bad file");
        std::fs::remove_dir_all(dir).ok();
    }

    /// #565: a copy that failed the verify is marked on its photo, for the Library's badge; the others are not.
    #[test]
    fn a_bad_copy_is_marked_on_its_photo() {
        let (cat, dir) = catalog("mark-bad");
        for name in ["IMG_0001.CR3", "IMG_0002.CR3"] {
            cat.set_flag(&storylight_ingest::location::File::parse(&format!("{DEST}/{name}")).unwrap(), 0, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
        }
        let out = outcome(&["IMG_0001.CR3", "IMG_0002.CR3"], 0, &[], false);
        let (_, job) = finish_import(&cat, KEY, "hash".into(), &out, false, true, WHEN.into()).unwrap();
        finish_verify(&cat, &job.unwrap(), &report(2, &["IMG_0001.CR3"], &[]));
        let marked = cat.verify_failed_all().unwrap();
        assert_eq!(marked.keys().cloned().collect::<Vec<_>>(), vec!["e:/photography/2026/shoot/img_0001.cr3".to_string()]);
        assert!(marked.values().all(|why| why.contains("differs")), "{marked:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    /// #661: a clean re-copy of the SAME card file clears the mark on the bad copy it replaces, and says so; another photo with the same
    /// name does not, a first copy does not, and the bad file stays.
    #[test]
    fn a_clean_recopy_of_the_same_card_file_clears_the_bad_copys_mark_and_says_so() {
        let (cat, dir) = catalog("recopy");
        for name in ["IMG_0001.CR3", "IMG_0001-2.CR3", "colors-7.CR3", "colors-7-2.CR3", "IMG_0005.CR3", "IMG_0005-2.CR3"] {
            cat.set_flag(&storylight_ingest::location::File::parse(&format!("{DEST}/{name}")).unwrap(), 0, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
        }
        let written = record(DEST, WHEN);
        cat.import_put(KEY, &written).unwrap();
        let file = |source: &str, hash: &str, landed: &str| ing::CopiedFile { name: "IMG.CR3".into(), dest: format!("{DEST}/{landed}"), size: 10, hash: hash.into(), source: source.into() };
        let job = |files: Vec<ing::CopiedFile>| VerifyJob { key: KEY.into(), destination: DEST.into(), extra_copy: false, written: written.clone(), had_failures: false, files };
        let bad = |names: &[&str]| report(names.len() + 1, names, &[]);
        // the first import: three copies come out bad (a plain name, a renamed one, one that will be re-copied wrong again)
        finish_verify(&cat, &job(vec![file("100CANON/IMG_0001.CR3", "h1", "IMG_0001.CR3"), file("100CANON/IMG_0007.CR3", "h7", "colors-7.CR3"), file("100CANON/IMG_0005.CR3", "h5", "IMG_0005.CR3")]), &bad(&["IMG_0001.CR3", "colors-7.CR3", "IMG_0005.CR3"]));
        assert_eq!(cat.verify_failed_all().unwrap().len(), 3);

        // Copy again: IMG_0001 of 101CANON, ANOTHER photo with the same name, lands clean at IMG_0001-2: the mark stays
        let event = finish_verify(&cat, &job(vec![file("101CANON/IMG_0001.CR3", "h1b", "IMG_0001-2.CR3")]), &report(1, &[], &[]));
        assert_eq!(cat.verify_failed_all().unwrap().len(), 3, "another photo's clean copy clears nothing");
        assert_eq!(event["replaced"], serde_json::json!([]));

        // the same card file of the renamed import, clean at colors-7-2; and IMG_0001 itself, clean at IMG_0001-2 this time; IMG_0005 bad again
        let event = finish_verify(
            &cat,
            &job(vec![file("100CANON/IMG_0007.CR3", "h7", "colors-7-2.CR3"), file("100CANON/IMG_0001.CR3", "h1", "IMG_0001-2.CR3"), file("100CANON/IMG_0005.CR3", "h5", "IMG_0005-2.CR3")]),
            &report(3, &["IMG_0005-2.CR3"], &[]),
        );
        let marked: Vec<String> = cat.verify_failed_all().unwrap().keys().cloned().collect();
        assert!(!marked.iter().any(|p| p.ends_with("/colors-7.cr3") || p.ends_with("/img_0001.cr3")), "the same card files' marks go: {marked:?}");
        assert!(marked.iter().any(|p| p.ends_with("/img_0005.cr3")), "IMG_0005's stays, its re-copy failed too: {marked:?}");
        assert!(marked.iter().any(|p| p.ends_with("/img_0005-2.cr3")), "and the new bad copy is marked: {marked:?}");
        let mut replaced: Vec<String> = event["replaced"].as_array().unwrap().iter().map(|r| format!("{} by {}", r["old"].as_str().unwrap(), r["new"].as_str().unwrap())).collect();
        replaced.sort();
        assert_eq!(replaced.iter().map(|r| r.to_lowercase()).collect::<Vec<_>>(), vec!["colors-7.cr3 by colors-7-2.cr3".to_string(), "img_0001.cr3 by img_0001-2.cr3".to_string()], "the old name as the catalog holds it, the new as it landed");

        // a clean copy of the same card file lands at the plain name: it replaces the bad re-copy beside it, and is not reported as replacing its own path
        let event = finish_verify(&cat, &job(vec![file("100CANON/IMG_0005.CR3", "h5", "IMG_0005.CR3")]), &report(1, &[], &[]));
        assert_eq!(event["replaced"].as_array().map(|r| r.len()), Some(1), "{event}");
        assert!(event["replaced"][0]["old"].as_str().is_some_and(|o| o.eq_ignore_ascii_case("IMG_0005-2.CR3")), "{event}");
        let marked: Vec<String> = cat.verify_failed_all().unwrap().keys().cloned().collect();
        assert!(marked.is_empty(), "both copies of that card file are clean now, so neither keeps a mark: {marked:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    /// A card file that is itself broken (here 0 bytes) is copied as it is and
    /// warned about, not failed: the import has no failed file, the verify job
    /// hashes its copy with the others, and the record is marked verified, so
    /// Finish import has nothing left to copy and Delete from card is offered.
    #[test]
    fn a_broken_card_file_is_warned_about_and_the_event_still_verifies() {
        let (cat, dir) = catalog("broken-card");
        let files = scratch("broken-card-files");
        let mut shots = raf_card(&files.join("card"));
        let empty = files.join("card").join("DSCF0009.RAF");
        std::fs::write(&empty, b"").unwrap();
        shots.push(ing::Shot {
            path: empty.to_string_lossy().into_owned(),
            filename: "DSCF0009.RAF".into(),
            captured: String::new(),
            epoch: 0,
            size: 0,
            is_raw: true,
        });
        let out = copy_step(KEY, &shots, &files.join("dest"), |_| {}, || {}, |_| {}).unwrap();
        assert_eq!((out.copied, out.failures.len(), out.warnings.len()), (4, 0, 1), "{out:?}");

        let (record, job) = finish_import(&cat, KEY, "hash".into(), &out, false, true, WHEN.into()).unwrap();
        assert_eq!(record.file_count, 4, "every file of the event is recorded");
        let job = job.expect("fresh copies with the setting on get a verify job");
        assert!(!job.had_failures, "a warning is not a failed file");

        // What the command returns to the screen: the done card reads the warning from it.
        let sent = serde_json::to_value(ImportResult { outcome: out.clone(), record: record.clone() }).unwrap();
        assert!(sent["outcome"]["warnings"][0].as_str().is_some_and(|w| w.starts_with("DSCF0009.RAF: ")), "{sent}");
        assert_eq!(sent["outcome"]["warnings"].as_array().map(|w| w.len()), Some(1), "{sent}");
        assert_eq!(sent["outcome"]["failures"], serde_json::json!([]), "{sent}");

        let event = finish_verify(&cat, &job, &verify_job_copies(&job.files, |_, _| {}));
        assert!(stored(&cat).verified, "the broken file's copy was hashed like the others");
        assert_eq!((event["ok"].as_bool(), event["checked"].as_u64()), (Some(true), Some(4)));
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(files).ok();
    }

    #[test]
    fn a_verify_whose_import_had_a_failed_file_never_marks_the_record() {
        let (cat, dir) = catalog("never");
        let written = record(DEST, WHEN);
        cat.import_put(KEY, &written).unwrap();
        let job = |had_failures| VerifyJob {
            key: KEY.into(),
            destination: DEST.into(),
            extra_copy: false,
            written: written.clone(),
            had_failures,
            files: vec![copied("IMG_0001.CR3")],
        };
        let event = finish_verify(&cat, &job(true), &report(1, &[], &[]));
        assert!(!stored(&cat).verified, "every copy is good, but another file of the import failed");
        assert_eq!(event["ok"].as_bool(), Some(true), "the copies themselves are reported as they are");
        finish_verify(&cat, &job(false), &report(1, &[], &[]));
        assert!(stored(&cat).verified, "the same job without a failed file marks it");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_bad_copy_leaves_the_record_unverified_and_the_event_names_it() {
        let (cat, dir) = catalog("bad");
        let out = outcome(&["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0003.CR3"], 0, &[], false);
        let (_, job) = finish_import(&cat, KEY, "hash".into(), &out, false, true, WHEN.into()).unwrap();
        let event = finish_verify(&cat, &job.unwrap(), &report(3, &["IMG_0002.CR3"], &[]));
        assert!(!stored(&cat).verified);
        assert_eq!(event["ok"].as_bool(), Some(false));
        assert_eq!(event["checked"].as_u64(), Some(3));
        assert_eq!(event["bad"], serde_json::json!([format!("{DEST}/IMG_0002.CR3")]));
        assert_eq!(event["moved"], serde_json::json!([]));
        assert_eq!(event["destination"].as_str(), Some(DEST));
        std::fs::remove_dir_all(dir).ok();
    }

    /// A fresh copy the user moved away since the import (Move to new
    /// collection, recycling an undecodable file) is not a bad copy; one that is
    /// still there and differs is. Real files, from the copy step to the record.
    #[test]
    fn a_copy_moved_away_does_not_keep_the_record_from_being_verified_but_a_changed_one_does() {
        let (cat, dir) = catalog("moved");
        let (job, dest) = imported("moved-files", &cat);
        std::fs::remove_file(dest.join("DSCF0001.RAF")).unwrap();
        let event = finish_verify(&cat, &job, &ing::verify_copies(&job.files, |_, _| {}));
        assert!(stored(&cat).verified, "a copy that is gone is not a bad copy");
        assert_eq!((event["ok"].as_bool(), event["checked"].as_u64()), (Some(true), Some(2)));
        assert_eq!(event["moved"], serde_json::json!([dest.join("DSCF0001.RAF").to_string_lossy()]));
        assert_eq!(event["bad"], serde_json::json!([]));

        let (cat2, dir2) = catalog("changed");
        let (job, dest) = imported("changed-files", &cat2);
        let mut bytes = std::fs::read(dest.join("DSCF0001.RAF")).unwrap();
        bytes[100] ^= 1;
        std::fs::write(dest.join("DSCF0001.RAF"), bytes).unwrap();
        let event = finish_verify(&cat2, &job, &ing::verify_copies(&job.files, |_, _| {}));
        assert!(!stored(&cat2).verified, "a copy that is there and differs is bad");
        assert_eq!((event["ok"].as_bool(), event["checked"].as_u64()), (Some(false), Some(3)));
        assert_eq!(event["bad"], serde_json::json!([dest.join("DSCF0001.RAF").to_string_lossy()]));
        assert_eq!(event["moved"], serde_json::json!([]));
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(dir2).ok();
    }

    /// Every fresh copy gone when the verify reaches it (the library drive
    /// unplugged, the folder renamed, the whole event moved): none is bad, but
    /// none was read either, so the record is not marked and the event says
    /// nothing was checked.
    #[test]
    fn a_verify_that_read_no_copy_leaves_the_record_unverified() {
        let (cat, dir) = catalog("allgone");
        let (job, _) = imported("allgone-files", &cat);
        for f in &job.files {
            std::fs::remove_file(&f.dest).unwrap();
        }
        let event = finish_verify(&cat, &job, &ing::verify_copies(&job.files, |_, _| {}));
        assert!(!stored(&cat).verified, "nothing was hashed, so nothing is verified");
        assert_eq!((event["ok"].as_bool(), event["checked"].as_u64()), (Some(true), Some(0)));
        assert_eq!(event["bad"], serde_json::json!([]));
        assert_eq!(event["moved"].as_array().map(|m| m.len()), Some(3));
        std::fs::remove_dir_all(dir).ok();
    }

    /// The chore tells the screen which file it is about to hash, as
    /// `ingest://verify-progress`: the event, the folder, the file's 0-based
    /// number and how many there are, and its name, ahead of each file in turn
    /// (the Import screen's "verifying file N of M").
    #[test]
    fn the_verify_chore_announces_each_file_ahead_of_hashing_it() {
        let (cat, dir) = catalog("announce");
        let (job, dest) = imported("announce-files", &cat);
        let (mut events, mut each) = (Vec::new(), Vec::new());
        let report = verify_job_report(&job, |e| events.push(e), |i| each.push(i));
        assert_eq!((report.checked, each), (3, vec![0, 1, 2]));
        let want: Vec<serde_json::Value> = (0..3)
            .map(|i| serde_json::json!({
                "key": KEY,
                "destination": dest.to_string_lossy(),
                "done": i,
                "total": 3,
                "current": format!("DSCF000{i}.RAF"),
            }))
            .collect();
        assert_eq!(events, want);
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(dest.parent().unwrap()).ok();
    }

    /// The mark is one conditional UPDATE of the row: whatever else changed in
    /// it since the import wrote it is kept, and a record a newer import has
    /// replaced (still copying, finished later, elsewhere) is not touched.
    #[test]
    fn the_mark_keeps_the_rest_of_the_row_and_skips_a_record_a_newer_import_replaced() {
        let (cat, dir) = catalog("newer");
        let out = outcome(&["IMG_0001.CR3", "IMG_0002.CR3"], 0, &[], false);
        let (_, job) = finish_import(&cat, KEY, "hash".into(), &out, false, true, WHEN.into()).unwrap();
        let job = job.unwrap();
        let clean = report(2, &[], &[]);

        // An extra copy was added after the import wrote its record.
        let mut now = stored(&cat);
        now.copies.push("F:/Backup/Shoot".into());
        cat.import_put(KEY, &now).unwrap();
        finish_verify(&cat, &job, &clean);
        let s = stored(&cat);
        assert!(s.verified);
        assert_eq!(s.copies, vec!["F:/Backup/Shoot".to_string()]);

        for newer in [record(DEST, ""), record(DEST, "2026-10-24 13:00:00"), record("E:/Photography/2026/Other", WHEN)] {
            cat.import_put(KEY, &newer).unwrap();
            finish_verify(&cat, &job, &clean);
            let s = stored(&cat);
            assert!(!s.verified, "{newer:?}");
            assert_eq!((s.destination, s.imported_at), (newer.destination, newer.imported_at));
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// #290: with a verify to run, an extra copy is noted only when the verify passes: one that fails its check,
    /// or had a file fail to copy, is no backup, and a clean one is noted once.
    #[test]
    fn an_extra_copy_counts_only_when_its_verify_passes() {
        let (cat, dir) = catalog("extra-verify");
        finish_import(&cat, KEY, "hash".into(), &outcome(&["IMG_0001.CR3", "IMG_0002.CR3"], 0, &[], false), false, false, WHEN.into()).unwrap();
        let backup = |dest: &str| {
            let mut o = outcome(&["IMG_0001.CR3", "IMG_0002.CR3"], 0, &[], false);
            o.destination = dest.into();
            o
        };
        // A copy whose verify found a bad file.
        let (_, job) = finish_import(&cat, KEY, "x".into(), &backup("F:/Backup/Shoot"), true, true, WHEN.into()).unwrap();
        finish_verify(&cat, &job.unwrap(), &report(2, &["IMG_0001.CR3"], &[]));
        assert!(stored(&cat).copies.is_empty(), "a backup that fails its check is not one: {:?}", stored(&cat).copies);
        // The same folder, copied again and clean.
        let (_, job) = finish_import(&cat, KEY, "x".into(), &backup("F:/Backup/Shoot"), true, true, WHEN.into()).unwrap();
        let job = job.unwrap();
        finish_verify(&cat, &job, &report(2, &[], &[]));
        assert_eq!(stored(&cat).copies, vec!["F:/Backup/Shoot".to_string()]);
        // Verified twice is still one copy.
        finish_verify(&cat, &job, &report(2, &[], &[]));
        assert_eq!(stored(&cat).copies.len(), 1);
        // One whose verify reached nothing (every file moved away) is not noted either.
        let (_, job) = finish_import(&cat, KEY, "x".into(), &backup("G:/Other/Shoot"), true, true, WHEN.into()).unwrap();
        finish_verify(&cat, &job.unwrap(), &report(0, &[], &["IMG_0001.CR3", "IMG_0002.CR3"]));
        assert_eq!(stored(&cat).copies.len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_extra_copy_never_changes_the_primary_record() {
        let (cat, dir) = catalog("extra");
        let (primary, _) = finish_import(&cat, KEY, "hash".into(), &outcome(&["IMG_0001.CR3"], 0, &[], false), false, false, WHEN.into()).unwrap();
        assert!(!primary.verified);

        let mut extra = outcome(&["IMG_0001.CR3"], 0, &[], false);
        extra.destination = "F:/Backup/Shoot".into();
        let (record, job) = finish_import(&cat, KEY, "ignored".into(), &extra, true, true, "2026-10-24 13:00:00".into()).unwrap();
        let job = job.expect("an extra copy is verified too");
        assert!(job.extra_copy);
        assert_eq!((record.destination.as_str(), record.imported_at.as_str(), record.copies.clone()), (DEST, WHEN, Vec::<String>::new()), "not counted until its verify passes");

        let event = finish_verify(&cat, &job, &report(1, &[], &[]));
        assert_eq!(event["ok"].as_bool(), Some(true), "the event still says how the extra copy went");
        assert_eq!(event["destination"].as_str(), Some("F:/Backup/Shoot"));
        let s = stored(&cat);
        assert!(!s.verified, "a clean extra copy does not verify the primary import (and it is counted now that it passed)");
        assert_eq!((s.destination.as_str(), s.imported_at.as_str(), s.copies), (DEST, WHEN, vec!["F:/Backup/Shoot".to_string()]));
        std::fs::remove_dir_all(dir).ok();
    }
}

#[cfg(test)]
mod prepare_tests {
    //! An import opens its collection before the first byte and announces each
    //! file as it lands (#559).
    use super::copy_step_tests::raf_card;
    use super::*;
    use std::time::{Duration, Instant};
    use storylight_catalog::Catalog;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-prepare-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn catalog(root: &std::path::Path) -> std::sync::Arc<Catalog> {
        std::sync::Arc::new(Catalog::open_at(&root.join("c.slcat"), None).unwrap().0)
    }

    fn collection_names(cat: &Catalog) -> Vec<String> {
        cat.collections().unwrap().into_iter().map(|(_, name, ..)| name).collect()
    }

    /// #297: an import whose folder cannot be made (the drive is unplugged, the root is unwritable, the path
    /// has a typo) leaves nothing behind: no "started" record pointing at the dead path with only Finish
    /// import to offer, no collection. The record is written after the folder exists (#559), and a record
    /// from an earlier import of the event is left as it was.
    #[test]
    fn an_import_that_cannot_make_its_folder_leaves_no_record_and_keeps_the_old_one() {
        let root = scratch("deadfolder");
        let cat = catalog(&root);
        // A folder cannot be made under a file: the same failure as an unplugged drive or a bad path.
        let blocker = root.join("not-a-folder");
        std::fs::write(&blocker, b"x").unwrap();
        let dead = blocker.join("Zoo");

        let err = prepare_import(&cat, "k1", "Zoo", "hash", &dead, false).unwrap_err();
        assert!(err.contains("cannot create"), "{err}");
        assert!(cat.import_get("k1").unwrap().is_none(), "no record for an import that never began");
        assert!(collection_names(&cat).is_empty(), "and no empty collection");

        // An event imported before keeps its record when a later try fails the same way.
        let good = root.join("library").join("Zoo");
        prepare_import(&cat, "k2", "Zoo", "hash", &good, false).unwrap();
        let before = cat.import_get("k2").unwrap().unwrap().destination;
        assert!(prepare_import(&cat, "k2", "Zoo", "hash", &dead, false).is_err());
        assert_eq!(cat.import_get("k2").unwrap().unwrap().destination, before, "the earlier record is as it was");
        assert_eq!(collection_names(&cat), vec!["Zoo"]);
        std::fs::remove_dir_all(root).ok();
    }

    /// #252: the keys of the copies running now are listed, and gone when the import ends.
    #[test]
    fn a_running_import_is_listed_until_it_ends() {
        let key = "listed|IMG_0001.CR3|1";
        assert!(!importing_keys().iter().any(|k| k == key));
        let running = ImportingKey::take(key).expect("not running yet");
        assert!(importing_keys().iter().any(|k| k == key), "listed while it runs");
        assert!(ImportingKey::take(key).is_none(), "and a second one is refused");
        drop(running);
        assert!(!importing_keys().iter().any(|k| k == key), "gone when it ends");
    }

    /// #293: the import's files are the task's progress in the Tasks panel.
    #[test]
    fn the_tasks_panel_counts_the_files_an_import_has_copied() {
        let spec = crate::tasks::Spec {
            kind: "import",
            label: "Import Zoo".into(),
            resource: crate::tasks::Resource::Io,
            class: crate::tasks::Class::Action,
            total: 3,
            writes_disk: false,
        };
        let active = crate::tasks::Active::start(&spec);
        let id = active.id();
        let done = || crate::tasks::list().into_iter().find(|t| t.id == id).map(|t| t.done).unwrap();
        let progress = |phase: &str, done: usize, total: usize| ing::ImportProgress {
            key: "k".into(),
            phase: phase.into(),
            done,
            total,
            current: String::new(),
            bytes_done: 0,
            bytes_verified: 0,
            bytes_total: 0,
        };
        assert_eq!(done(), 0);
        note_import_progress(id, &progress("copy", 1, 3));
        assert_eq!(done(), 1, "one file copied");
        note_import_progress(id, &progress("verify", 0, 3));
        assert_eq!(done(), 1, "comparing a file already there does not move it back");
        note_import_progress(id, &progress("copy", 2, 3));
        assert_eq!(done(), 2);
        note_import_progress(id, &progress("done", 3, 3));
        assert_eq!(done(), 3);
        active.finish("done");
    }

    /// #289: renaming an event while it imports. The collection (and the record) exist from the first byte
    /// (#559), so `ingest.name.set` reaches the collection row; it used to find none until the copy ended, and
    /// `collection_add` then wrote the name the import had started with.
    #[test]
    fn an_event_renamed_during_the_import_renames_its_collection() {
        let root = scratch("rename");
        let cat = catalog(&root);
        let dest = root.join("library").join("2026-10-29 beach");
        prepare_import(&cat, "k1", "Sunst", "hash", &dest, false).unwrap();
        assert_eq!(collection_names(&cat), vec!["Sunst"]);
        // The user fixes the name while the copy runs.
        set_event_name(&cat, "k1", "Sunset").unwrap();
        assert_eq!(collection_names(&cat), vec!["Sunset"], "the Library shows the new name");
        // The copy ends: the record is written, and the name stays.
        let outcome = ing::ImportOutcome {
            destination: dest.to_string_lossy().into_owned(),
            copied: 0,
            skipped: 0,
            verified: false,
            failures: Vec::new(),
            warnings: Vec::new(),
            copied_files: Vec::new(),
        };
        finish_import(&cat, "k1", "hash".into(), &outcome, false, false, "2026-10-29T10:00:00Z".into()).unwrap();
        assert_eq!(collection_names(&cat), vec!["Sunset"], "finishing does not bring the old name back");
        // Unnaming goes back to the folder's name.
        set_event_name(&cat, "k1", "").unwrap();
        assert_eq!(collection_names(&cat), vec!["2026-10-29 beach"]);
        std::fs::remove_dir_all(root).ok();
    }

    /// IMP-38: unnaming a merged event also clears the names stored under its other members' keys, or the carried name would return.
    #[test]
    fn unnaming_a_merged_event_clears_its_members_names_too() {
        let root = scratch("unname-merged");
        let cat = catalog(&root);
        cat.set_merges(SCOPE, &[vec!["a".to_string(), "b".to_string()]]).unwrap();
        set_event_name(&cat, "b", "Sunset").unwrap();
        set_event_name(&cat, "a", "Dawn").unwrap();
        set_event_name(&cat, "a", "").unwrap();
        assert!(cat.names(SCOPE).unwrap().is_empty(), "{:?}", cat.names(SCOPE).unwrap());
        // a name for an event that is in no merge only touches itself
        set_event_name(&cat, "c", "Zoo").unwrap();
        set_event_name(&cat, "d", "Park").unwrap();
        set_event_name(&cat, "c", "").unwrap();
        assert_eq!(cat.names(SCOPE).unwrap().get("d").map(String::as_str), Some("Park"));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn the_collection_row_exists_before_the_first_file_is_copied() {
        let root = scratch("before");
        let cat = catalog(&root);
        let dest = root.join("library").join("Zoo");
        prepare_import(&cat, "k1", "Zoo", "hash", &dest, false).unwrap();
        // Nothing has been copied, and the Library can already open it.
        assert!(dest.is_dir() && std::fs::read_dir(&dest).unwrap().count() == 0);
        assert_eq!(collection_names(&cat), vec!["Zoo"]);
        let rec = cat.import_get("k1").unwrap().expect("the record is written as started");
        assert_eq!(rec.imported_at, "", "empty until the import finishes: that is what marks it unfinished");

        // And it is still there, and readable, while a slow copy is half way.
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let (reached_tx, reached_rx) = std::sync::mpsc::channel::<()>();
        let shots = raf_card(&root.join("card"));
        let dest2 = dest.clone();
        let copier = std::thread::spawn(move || {
            ing::set_copy_workers_for_tests(Some(1)); // this test reads "one file has landed" when the second is about to start (#288: three at once would not have)
            copy_step("k1", &shots, &dest2, |_| {}, move || {
                // before each file: the first goes through, the second waits for the gate
                static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                if CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                    reached_tx.send(()).unwrap();
                    gate_rx.recv().unwrap();
                }
            }, |_| {})
            .unwrap()
        });
        reached_rx.recv_timeout(Duration::from_secs(10)).expect("the copy reached its second file");
        assert_eq!(collection_names(&cat), vec!["Zoo"], "the collection is readable while the copy runs");
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 1, "one file has landed, two to go");
        gate_tx.send(()).unwrap();
        let out = copier.join().unwrap();
        assert_eq!(out.copied, 3);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn an_extra_copy_makes_no_collection_and_leaves_the_record_alone() {
        let root = scratch("extra");
        let cat = catalog(&root);
        prepare_import(&cat, "k1", "Zoo", "hash", &root.join("library").join("Zoo"), false).unwrap();
        let before = cat.import_get("k1").unwrap();
        prepare_import(&cat, "k1", "Zoo", "other-hash", &root.join("backup"), true).unwrap();
        assert_eq!(collection_names(&cat), vec!["Zoo"], "no second collection");
        assert_eq!(cat.import_get("k1").unwrap().map(|r| (r.destination, r.content_hash)), before.map(|r| (r.destination, r.content_hash)));
        assert!(!root.join("backup").exists(), "the copy job makes that folder, not the preparation");
        std::fs::remove_dir_all(root).ok();
    }

    /// Each file that lands gets its photos row at once, in the order they landed,
    /// and a flag set on one of them meanwhile is still there when the import ends.
    #[test]
    fn each_landed_file_gets_a_row_and_a_flag_set_during_the_import_survives_it() {
        let root = scratch("rows");
        let cat = catalog(&root);
        let dest = root.join("library").join("Zoo");
        prepare_import(&cat, "k1", "Zoo", "hash", &dest, false).unwrap();
        let shots = raf_card(&root.join("card"));
        let dest_str = dest.to_string_lossy().into_owned();
        // A batch per file (no waiting), so the test needs no clock.
        let batcher = std::cell::RefCell::new(crate::landing::Batcher::new(
            crate::landing::CatalogSink(cat.clone()),
            &dest_str,
            Duration::ZERO,
            Instant::now(),
        ));
        let mut flagged = None;
        let out = copy_step("k1", &shots, &dest, |_| {}, || {}, |landed| {
            let first = flagged.is_none();
            batcher.borrow_mut().landed(landed.clone(), Instant::now());
            if first {
                // The user picks the first photo while the others are still copying.
                cat.set_flag(&storylight_ingest::location::File::parse(&landed.path).unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
                flagged = Some(landed.path);
            }
        })
        .unwrap();
        batcher.borrow_mut().flush(Instant::now());
        assert_eq!(out.copied, 3);
        let listed: Vec<String> = cat.images_of(&dest_str).unwrap().into_iter().map(|i| i.filename).collect();
        assert_eq!(listed.len(), 3, "a row for every landed file: {listed:?}");
        assert_eq!(cat.photo_flag_label(&flagged.unwrap()).unwrap().0, 1, "the flag survived the rows written after it");
        std::fs::remove_dir_all(root).ok();
    }

    /// #817 S6: an import's copy is Copying spans on the timeline (a bar every quarter second, not one a file).
    #[test]
    fn an_import_makes_copying_spans_for_the_timeline() {
        let _lock = storylight_flight::test_lock();
        let was = storylight_flight::enabled();
        storylight_flight::set_enabled(true);
        let me = storylight_flight::this_thread();
        let t0 = storylight_flight::now_us();
        let root = scratch("flight-copy");
        let cat = catalog(&root);
        let dest = root.join("library").join("Zoo");
        prepare_import(&cat, "kf", "Zoo", "hash", &dest, false).unwrap();
        let shots = raf_card(&root.join("card"));
        let out = copy_step("kf", &shots, &dest, |_| {}, || {}, |_| {}).unwrap();
        let spans: Vec<_> = storylight_flight::between(t0, storylight_flight::now_us()).into_iter().filter(|s| s.tid == me && s.cat == "copy").collect();
        storylight_flight::set_enabled(was);
        assert_eq!(out.copied, 3);
        assert!(!spans.is_empty() && spans.len() <= 2, "the copy is a span or two on the Copying lane, not one a file: {spans:?}");
        std::fs::remove_dir_all(root).ok();
    }

    /// A second event can still go into the same folder (the destination
    /// override): it is the same collection, and it grows.
    #[test]
    fn a_second_event_into_the_same_folder_grows_the_same_collection() {
        let root = scratch("second");
        let cat = catalog(&root);
        let dest = root.join("library").join("Zoo");
        let dest_str = dest.to_string_lossy().into_owned();
        for (key, card) in [("k1", "card1"), ("k2", "card2")] {
            prepare_import(&cat, key, "Zoo", "hash", &dest, false).unwrap();
            let shots = raf_card(&root.join(card));
            // Same names on both cards: the second event's files take numbered names.
            let batcher = std::cell::RefCell::new(crate::landing::Batcher::new(
                crate::landing::CatalogSink(cat.clone()),
                &dest_str,
                Duration::ZERO,
                Instant::now(),
            ));
            let mut shots = shots;
            if key == "k2" {
                for (i, s) in shots.iter_mut().enumerate() {
                    let bytes = [b"FUJIFILMCCD-RAW ".as_slice(), &[100 + i as u8; 2500]].concat();
                    std::fs::write(&s.path, &bytes).unwrap();
                    s.size = bytes.len() as u64;
                }
            }
            copy_step(key, &shots, &dest, |_| {}, || {}, |l| batcher.borrow_mut().landed(l, Instant::now())).unwrap();
            batcher.borrow_mut().flush(Instant::now());
        }
        assert_eq!(collection_names(&cat), vec!["Zoo"], "one collection, not two");
        assert_eq!(cat.images_of(&dest_str).unwrap().len(), 6, "it grew by the second event's files");
        std::fs::remove_dir_all(root).ok();
    }
}

#[cfg(test)]
mod verify_wanted_tests {
    use super::verify_wanted;

    /// #794: the setting alone, or an import that asks for it, verifies; neither does not.
    #[test]
    fn an_import_that_asks_is_verified_whatever_the_setting() {
        assert!(!verify_wanted(false, None));
        assert!(!verify_wanted(false, Some(false)));
        assert!(verify_wanted(true, None), "the setting");
        assert!(verify_wanted(true, Some(false)), "the setting is not switched off by an import");
        assert!(verify_wanted(false, Some(true)), "an import that deletes from the card afterwards");
    }
}

#[cfg(test)]
mod duplicate_tests {
    use super::*;

    fn bytes(n: usize, seed: u8) -> Vec<u8> {
        (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
    }

    fn shot(path: &std::path::Path) -> ing::Shot {
        ing::Shot {
            path: path.to_string_lossy().into_owned(),
            filename: path.file_name().unwrap().to_string_lossy().into_owned(),
            captured: String::new(),
            epoch: 0,
            size: std::fs::metadata(path).unwrap().len(),
            is_raw: true,
        }
    }

    /// #795: a card file is a duplicate when its BYTES are already in a library collection, whatever it is called or where the copy lies;
    /// a different file of the same size is not; a size the library does not have is not even read; a library file that is gone matches
    /// nothing; and a key remembered for a file that is not in a collection (a card's own thumbnail) is not the library.
    #[test]
    fn the_same_bytes_anywhere_in_the_library_are_a_duplicate_and_nothing_else_is() {
        let root = std::env::temp_dir().join(format!("sl-dups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (trips, other, card) = (root.join("Library").join("Trips"), root.join("Library").join("Other"), root.join("card").join("100CANON"));
        for d in [&trips, &other, &card] {
            std::fs::create_dir_all(d).unwrap();
        }
        let cat = storylight_catalog::Catalog::open_at(&root.join("c.slcat"), None).unwrap().0;
        for (d, name) in [(&trips, "Trips"), (&other, "Other")] {
            cat.collection_add(&ing::pathkey::canon_keep_case(&d.to_string_lossy()), name, "registered").unwrap();
        }
        // the library: one photo in Trips, remembered by key, as the thumbnail cache and the key chore do
        let orig = trips.join("orig.cr3");
        std::fs::write(&orig, bytes(700_000, 1)).unwrap();
        cat.content_key(&orig).unwrap();
        // the card: the same bytes renamed, the same size with other bytes, a size the library has not got
        let (a, b, c) = (card.join("IMG_0001.CR3"), card.join("IMG_0002.CR3"), card.join("IMG_0003.CR3"));
        std::fs::write(&a, bytes(700_000, 1)).unwrap();
        std::fs::write(&b, bytes(700_000, 2)).unwrap();
        std::fs::write(&c, bytes(123_456, 1)).unwrap();
        let shots = [shot(&a), shot(&b), shot(&c)];

        let st = crate::privacy::PrivacyState::default();
        let before = ing::contentkey::hashed_here();
        let found = duplicates_now(&cat, &st, &shots).unwrap();
        let reads = ing::contentkey::hashed_here() - before;
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path, shots[0].path, "the renamed copy is the duplicate");
        assert_eq!(found[0].collection, "Trips");
        assert!(found[0].library_path.ends_with("trips/orig.cr3"), "{}", found[0].library_path);
        assert_eq!(reads, 2, "A and B have a size the library has, so they are read; C is ruled out by its size alone, reading nothing");

        // the same file in ANOTHER collection of the library (added by hand, sets combined differently) matches too
        let moved = other.join("whatever.cr3");
        std::fs::rename(&orig, &moved).unwrap();
        std::fs::write(&moved, bytes(700_000, 1)).unwrap();
        cat.content_key(&moved).unwrap();
        let found = duplicates_now(&cat, &st, &shots).unwrap();
        assert!(found.iter().any(|d| d.path == shots[0].path && d.collection == "Other"), "{found:?}");

        // the copy lies in a Locked collection that is shut: still a duplicate, but no name and no path; open, it names the collection again
        let other_path = ing::pathkey::canon_keep_case(&other.to_string_lossy());
        cat.set_collection_lock(&other_path, Some(&ing::password::hash_with("pw", 1000).unwrap())).unwrap();
        let shut = duplicates_now(&cat, &st, &shots).unwrap();
        assert!(shut.iter().any(|d| d.path == shots[0].path && d.in_locked && d.collection.is_empty() && d.library_path.is_empty()), "{shut:?}");
        st.unlock(&other_path, 10, std::time::Instant::now());
        let open = duplicates_now(&cat, &st, &shots).unwrap();
        assert!(open.iter().any(|d| d.path == shots[0].path && !d.in_locked && d.collection == "Other"), "{open:?}");
        cat.set_collection_lock(&other_path, None).unwrap();

        // a library file that is gone matches nothing (the remembered key is stale)
        std::fs::remove_file(&moved).unwrap();
        assert!(duplicates_now(&cat, &st, &shots).unwrap().is_empty(), "a file that is no longer there is not a copy");

        // a key remembered for a card file (its thumbnail) is not the library: a second card file with those bytes is new
        cat.content_key(&b).unwrap();
        let b2 = card.join("IMG_0004.CR3");
        std::fs::write(&b2, bytes(700_000, 2)).unwrap();
        assert!(duplicates_now(&cat, &st, &[shot(&b2)]).unwrap().is_empty(), "the card's own entries are not in a collection");

        // an empty library, or no shots, answers at once
        assert!(duplicates_now(&cat, &st, &[]).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod auto_after_import_tests {
    use super::auto_targets;
    use storylight_ingest as ing;

    fn copied(dest: &str) -> ing::CopiedFile {
        ing::CopiedFile { name: "x".into(), dest: dest.into(), size: 1, hash: String::new(), source: String::new() }
    }

    /// #794 S4: Auto color goes on the photos the run copied, in the order copied; a video or a voice memo that rode along is not one.
    #[test]
    fn auto_goes_on_the_copied_photos_only() {
        let files = vec![copied("E:/lib/Trip/trip-1.CR3"), copied("E:/lib/Trip/trip-1.JPG"), copied("E:/lib/Trip/clip.MP4"), copied("E:/lib/Trip/note.WAV"), copied("E:/lib/Trip/trip-2.CR3")];
        assert_eq!(auto_targets(&files), vec!["E:/lib/Trip/trip-1.CR3", "E:/lib/Trip/trip-1.JPG", "E:/lib/Trip/trip-2.CR3"]);
        assert!(auto_targets(&[]).is_empty());
    }
}

#[cfg(test)]
mod import_places_tests {
    use super::import_places_of;
    use storylight_ingest as ing;

    fn folder(path: &str, read_only: bool) -> ing::OverflowRoot {
        ing::OverflowRoot { path: path.into(), read_only, ..Default::default() }
    }

    /// #1096 R17/R18: a tile per folder an import may land in (never a Read-only one), each with what the last import into it used, and the
    /// collection the last import went into.
    /// The card's suggestions never show the name of a folder that is (or is inside) a hidden collection: Sensitive, Locked or Archived.
    #[test]
    fn a_hidden_collections_folder_is_not_suggested() {
        let hidden: std::collections::HashSet<String> = [ing::pathkey::canon("D:/Zorbland/Wisp")].into_iter().collect();
        let subs = vec!["2026".to_string(), "Wisp".to_string(), "Wisp/Inner".to_string(), "2026/Tarn".to_string(), "Wispy".to_string()];
        assert_eq!(super::without_hidden("D:/Zorbland", subs.clone(), &hidden), vec!["2026", "2026/Tarn", "Wispy"], "the folder and what is inside it go; a name that only starts the same stays");
        assert_eq!(super::without_hidden("D:\\Zorbland\\", subs.clone(), &hidden).len(), 3, "however the collection's folder is spelled");
        assert_eq!(super::without_hidden("D:/Zorbland", subs.clone(), &Default::default()), subs, "nothing hidden: nothing dropped");
    }

    #[test]
    fn the_places_are_the_writable_folders_each_with_its_own_last_subfolder() {
        let s = ing::Settings {
            folders: Some(vec![folder("D:/Zorbland", false), folder("E:/Plinth", false), folder("N:/Old", true)]),
            import_last: vec![ing::dest::ImportLast { root: "E:/Plinth".into(), subfolder: "2025/Tarn".into(), on: false }],
            import_last_root: "E:/Plinth".into(),
            ..Default::default()
        }
        .from_folder_list();
        let got = import_places_of(&s);
        let names: Vec<_> = got.places.iter().map(|p| (p.path.as_str(), p.subfolder.as_str(), p.on)).collect();
        assert_eq!(names, vec![("D:/Zorbland", "", true), ("E:/Plinth", "2025/Tarn", false)], "no Read-only folder, each with its own last subfolder");
        assert_eq!(got.last_root, "E:/Plinth");
        assert_eq!(import_places_of(&ing::Settings::default()).places.len(), 0);
    }
}

/// #1074: the import as a row. The copy itself (`run_import`) needs the running app's handle and is not run here; these tests cover everything the row does before it:
/// its place off the command lane, its checks, its one lane step and what that step writes.
#[cfg(test)]
mod import_row_tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use storylight_catalog::Catalog;

    /// `STALL_MS` is one global: the tests that set it take turns.
    static TURN: Mutex<()> = Mutex::new(());

    fn lanes(name: &str) -> (&'static storylight_bus::Bus, Arc<Catalog>, Vec<storylight_bus::Receiver>, PathBuf) {
        let root = std::env::temp_dir().join(format!("sl-import-row-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("c.slcat"), None).unwrap().0);
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let lanes = crate::commands::init_on(bus, cat.clone());
        (bus, cat, lanes, root)
    }

    fn shot(size: u64) -> serde_json::Value {
        json!({ "path": "x:/card/a.cr3", "filename": "a.cr3", "captured": "2026-12-01 10:00:00", "epoch": 1, "size": size, "is_raw": true })
    }

    fn request(bus: &storylight_bus::Bus, key: &str, dest: &std::path::Path, extra: serde_json::Value) -> Result<serde_json::Value, String> {
        let mut p = json!({ "key": key, "name": "Birds", "start": "2026-12-01", "content_hash": "h", "shots": [shot(10)], "dest": dest.to_string_lossy(), "extra_copy": false });
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        bus.call(storylight_bus::Message::backend(IMPORT_RUN, p), Duration::from_secs(20))
    }

    #[test]
    fn the_import_is_a_row_off_the_lane_and_its_lane_step_is_not_a_command() {
        assert!(crate::commands::find(IMPORT_RUN).is_some(), "ingest.import.run is a row");
        assert!(crate::commands::list::OFF_LANE.contains(&IMPORT_RUN), "its checks read the disk: off the lane");
        assert!(crate::commands::find(IMPORT_BEGIN).is_none() && !crate::commands::list::OFF_LANE.contains(&IMPORT_BEGIN), "the lane step is not a command");
        let spec = crate::commands::find(IMPORT_RUN).unwrap();
        assert_eq!(spec.effects.undo, crate::commands::Undo::Not, "an import is exempt from the history (a copy of new files)");
    }

    #[test]
    fn a_request_writes_the_started_record_and_the_collection_and_no_history_step() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        STALL_MS.store(0, Ordering::SeqCst);
        let (bus, cat, _lanes, root) = lanes("begin");
        let dest = root.join("Birds");
        // no running app in a test: the row stops at the copy, after everything it writes first
        let e = request(bus, "row|begin|1", &dest, json!({})).unwrap_err();
        assert_eq!(e, "the app is not ready", "{e}");
        assert!(dest.is_dir(), "the folder exists");
        let rec = cat.import_get("row|begin|1").unwrap().expect("the record is written, as started");
        assert!(rec.imported_at.is_empty() && !rec.verified, "{rec:?}");
        assert!(cat.collections_with_ids().unwrap().iter().any(|(_, p, n)| n == "Birds" && p.contains("Birds")), "the folder is a collection named after the event");
        assert!(cat.history_list("library", 50).unwrap().is_empty(), "an import records no history step");
        assert!(ImportingKey::take("row|begin|1").is_some(), "the key is free again once the row has ended");
    }

    #[test]
    fn an_extra_copy_makes_no_collection_and_leaves_the_record_alone() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        STALL_MS.store(0, Ordering::SeqCst);
        let (bus, cat, _lanes, root) = lanes("extra");
        let dest = root.join("Second");
        let e = request(bus, "row|extra|1", &dest, json!({ "extra_copy": true })).unwrap_err();
        assert_eq!(e, "the app is not ready", "{e}");
        assert!(!dest.exists(), "the copy makes the extra folder itself");
        assert!(cat.import_get("row|extra|1").unwrap().is_none());
        assert!(cat.collections_with_ids().unwrap().is_empty());
    }

    struct Full;
    impl ImportDisk for Full {
        fn space(&self, _: &std::path::Path) -> Option<storylight_ingest::diskfree::DiskSpace> {
            Some(storylight_ingest::diskfree::DiskSpace { avail: 5, total: 1000 })
        }
        fn make_dir(&self, dir: &std::path::Path) -> std::io::Result<()> {
            std::fs::create_dir_all(dir)
        }
    }

    #[test]
    fn a_refused_rename_or_no_room_starts_nothing() {
        let (bus, cat, _lanes, root) = lanes("refused");
        let run = |disk: &dyn ImportDisk, extra: serde_json::Value, key: &str, dest: &std::path::Path| {
            let mut p = json!({ "key": key, "name": "Birds", "start": "2026-12-01", "content_hash": "h", "shots": [shot(500)], "dest": dest.to_string_lossy() });
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let msg = storylight_bus::Message::backend(IMPORT_RUN, p);
            import_prepare(&crate::commands::Ctx { cat: &cat, msg: &msg, bus }, disk).map(|_| ())
        };
        let dest = root.join("Room");
        let e = run(&Full, json!({}), "row|room|1", &dest).unwrap_err();
        assert!(e.to_lowercase().contains("room") || e.to_lowercase().contains("free") || e.to_lowercase().contains("space"), "{e}");
        let bad = root.join("Name");
        let e = run(&RealDisk, json!({ "rename": "a/b" }), "row|name|1", &bad).unwrap_err();
        assert!(!e.is_empty());
        for d in [&dest, &bad] {
            assert!(!d.exists(), "no folder");
        }
        assert!(cat.collections_with_ids().unwrap().is_empty() && cat.import_get("row|room|1").unwrap().is_none() && cat.import_get("row|name|1").unwrap().is_none(), "no collection, no record");
        assert!(ImportingKey::take("row|room|1").is_some() && ImportingKey::take("row|name|1").is_some(), "a refused import frees its key");
    }

    #[test]
    fn a_second_request_with_the_same_key_is_refused_and_a_stalled_disk_does_not_hold_up_another_row() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (bus, cat, _lanes, root) = lanes("stall");
        let photo = "c:/shoot/stall1074.cr3";
        cat.photo_add(&[(photo.into(), 1)]).unwrap();
        STALL_MS.store(1500, Ordering::SeqCst);
        let first = {
            let dest = root.join("Slow");
            std::thread::spawn(move || request(bus, "row|stall|1", &dest, json!({})))
        };
        std::thread::sleep(Duration::from_millis(200)); // the first is now in its stalled make_dir
        let t = Instant::now();
        bus.call(storylight_bus::Message::backend("photo.flag.set", json!({ "paths": [photo], "flag": "pick" })), Duration::from_secs(10)).unwrap();
        let quick = t.elapsed();
        STALL_MS.store(0, Ordering::SeqCst);
        assert!(quick < Duration::from_millis(700), "another row was answered in {quick:?} while the import's disk stalled for 1500 ms");
        assert_eq!(first.join().unwrap().unwrap_err(), "the app is not ready");
    }

    /// The lane\'s turn ran out: the row says so, and the step, served late, writes nothing.
    #[test]
    fn a_lane_step_the_row_gave_up_on_writes_nothing_when_it_is_served_late() {
        let (bus, cat, _lanes, root) = lanes("gaveup");
        // a bus nobody serves the step on: the call fails, as a turn that ran out does
        let dead: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let dest = root.join("Late");
        let msg = storylight_bus::Message::backend(IMPORT_RUN, json!({ "key": "row|gaveup|1", "name": "Birds", "content_hash": "h", "shots": [], "dest": dest.to_string_lossy() }));
        let e = import_prepare_within(&crate::commands::Ctx { cat: &cat, msg: &msg, bus: dead }, &RealDisk, Duration::from_millis(50)).err().expect("the step could not be served");
        assert!(!e.is_empty());
        let token = GAVE_UP.lock().unwrap().last().copied().expect("the row noted it gave up");
        // the lane gets to the step later
        let late = storylight_bus::Message::backend(IMPORT_BEGIN, json!({ "token": token, "key": "row|gaveup|1", "name": "Birds", "content_hash": "h", "dest": dest.to_string_lossy(), "extra_copy": false, "shots": [] }));
        let e = import_begin(&cat, &late).unwrap_err();
        assert!(e.contains("gave up"), "{e}");
        assert!(cat.import_get("row|gaveup|1").unwrap().is_none() && cat.collections_with_ids().unwrap().is_empty(), "nothing was written");
        let _ = bus;
    }

    #[test]
    fn a_second_request_with_the_key_of_a_running_import_is_refused_and_starts_nothing() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        STALL_MS.store(0, Ordering::SeqCst);
        let (bus, cat, _lanes, root) = lanes("samekey");
        let running = ImportingKey::take("row|samekey|1").expect("free"); // the copy of the first request holds it until the import ends
        let dest = root.join("Twice");
        assert_eq!(request(bus, "row|samekey|1", &dest, json!({})).unwrap_err(), ALREADY_IMPORTING);
        assert!(!dest.exists() && cat.import_get("row|samekey|1").unwrap().is_none(), "nothing was started");
        drop(running);
    }
}

#[cfg(test)]
mod chore_968_tests {
    use super::*;

    /// #968: the Auto pass of an import the person asked for is an action, not a chore.
    #[test]
    fn the_auto_pass_of_an_import_is_an_action_not_a_chore() {
        let spec = auto_after_import_spec("Dad's Christmas Party", 21);
        assert!(spec.class == crate::tasks::Class::Action, "asked for with the import, so not held at red");
        assert_eq!((spec.kind, spec.total), ("auto", 21));
        assert!(spec.label.contains("Dad's Christmas Party"));
    }

    /// #968: so is the verify of the copies.
    #[test]
    fn the_verify_of_an_import_is_an_action_not_a_chore() {
        let spec = verify_spec("Dad's Christmas Party", 21);
        assert!(spec.class == crate::tasks::Class::Action, "part of the import asked for, so not held at red");
        assert_eq!((spec.kind, spec.total, spec.label.as_str()), ("verify", 21, "Verifying Dad's Christmas Party"));
    }
}
