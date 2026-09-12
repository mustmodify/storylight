//! Tauri command surface for the import screen.
//!
//! All persistent state lives in the SQLite catalog
//! (`%APPDATA%\Storylight\catalog.slcat`, see `storylight-catalog`).
//! Nothing here ever writes to a source card except `ingest_delete_from_card`,
//! which the UI only offers after a verified import and which removes only
//! the photos whose identical copy is found in the imported folder.

use std::path::PathBuf;

use storylight_ingest as ing;
use tauri::Emitter;

use crate::CatalogState;

/// Scope tag for event-level names / merges / splits in the catalog.
const SCOPE: &str = "event";

/// Held while a merge / unmerge / split / forget reads and rewrites the event
/// edits. Those commands are async (they rescan the card, too slow for the
/// main thread), so two quick ones could otherwise interleave and lose one.
static EVENT_EDITS: std::sync::Mutex<()> = std::sync::Mutex::new(());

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

#[tauri::command]
pub fn ingest_save_settings(
    cat: tauri::State<'_, CatalogState>,
    settings: ing::Settings,
) -> Result<(), String> {
    cat.0.save_settings(&settings).map_err(err)
}

/// Scan a card: group by time gap, then re-apply stored merges, names, and
/// import records so the screen looks the way the user left it.
#[tauri::command(async)]
pub fn ingest_scan(
    cat: tauri::State<'_, CatalogState>,
    root: String,
    volume_id: String,
) -> Result<Vec<ing::Group>, String> {
    let settings = cat.0.settings();
    let groups = ing::scan(&root, &volume_id, settings.gap_secs).map_err(err)?;
    // Splits first: a split can create the event a later merge refers to.
    let splits = cat.0.splits(SCOPE).map_err(err)?;
    let merges = cat.0.merges(SCOPE).map_err(err)?;
    let groups = ing::apply_splits(groups, &splits, &volume_id);
    let mut groups = ing::apply_merges(groups, &merges, &volume_id);
    let names = cat.0.names(SCOPE).map_err(err)?;
    let imports = cat.0.imports().map_err(err)?;
    ing::decorate(&mut groups, &names, &imports);
    Ok(groups)
}

#[tauri::command]
pub fn ingest_set_name(
    cat: tauri::State<'_, CatalogState>,
    key: String,
    name: String,
) -> Result<(), String> {
    let trimmed = name.trim();
    cat.0
        .set_name(SCOPE, &key, (!trimmed.is_empty()).then_some(trimmed))
        .map_err(err)?;
    // An imported event's name is also its collection's display name — keep
    // the collections row in step so a rename shows up in the library.
    if let Some(rec) = cat.0.import_get(&key).map_err(err)? {
        let display = if trimmed.is_empty() {
            ing::pathkey::display_name(&rec.destination)
        } else {
            trimmed.to_string()
        };
        cat.0.collection_rename(&rec.destination, &display).map_err(err)?;
    }
    Ok(())
}

#[tauri::command(async)]
pub fn ingest_merge(
    cat: tauri::State<'_, CatalogState>,
    root: String,
    volume_id: String,
    keys: Vec<String>,
) -> Result<Vec<ing::Group>, String> {
    let _edit = EVENT_EDITS.lock().unwrap_or_else(|e| e.into_inner());
    let mut merges = cat.0.merges(SCOPE).map_err(err)?;
    ing::record_merge(&mut merges, &keys);
    cat.0.set_merges(SCOPE, &merges).map_err(err)?;
    ingest_scan(cat, root, volume_id)
}

#[tauri::command(async)]
pub fn ingest_unmerge(
    cat: tauri::State<'_, CatalogState>,
    root: String,
    volume_id: String,
    key: String,
) -> Result<Vec<ing::Group>, String> {
    let _edit = EVENT_EDITS.lock().unwrap_or_else(|e| e.into_inner());
    let mut merges = cat.0.merges(SCOPE).map_err(err)?;
    ing::forget_merge(&mut merges, &key);
    cat.0.set_merges(SCOPE, &merges).map_err(err)?;
    ingest_scan(cat, root, volume_id)
}

/// Split an event before `filename`, so one shoot that the hour rule welded
/// together can be pulled apart without lowering the threshold everywhere.
#[tauri::command(async)]
pub fn ingest_split(
    cat: tauri::State<'_, CatalogState>,
    root: String,
    volume_id: String,
    key: String,
    filename: String,
) -> Result<Vec<ing::Group>, String> {
    let _edit = EVENT_EDITS.lock().unwrap_or_else(|e| e.into_inner());
    let mut merges = cat.0.merges(SCOPE).map_err(err)?;
    let mut splits = cat.0.splits(SCOPE).map_err(err)?;
    ing::record_split(&mut merges, &mut splits, &key, &filename);
    cat.0.set_merges(SCOPE, &merges).map_err(err)?;
    cat.0.set_splits(SCOPE, &splits).map_err(err)?;
    ingest_scan(cat, root, volume_id)
}

/// Undo manual merges/splits for one event.
#[tauri::command(async)]
pub fn ingest_forget_edits(
    cat: tauri::State<'_, CatalogState>,
    root: String,
    volume_id: String,
    key: String,
) -> Result<Vec<ing::Group>, String> {
    let _edit = EVENT_EDITS.lock().unwrap_or_else(|e| e.into_inner());
    let mut merges = cat.0.merges(SCOPE).map_err(err)?;
    let mut splits = cat.0.splits(SCOPE).map_err(err)?;
    ing::forget_edits(&mut merges, &mut splits, &key);
    cat.0.set_merges(SCOPE, &merges).map_err(err)?;
    cat.0.set_splits(SCOPE, &splits).map_err(err)?;
    ingest_scan(cat, root, volume_id)
}

/// Point an import record at a folder that has moved. The delete-from-card
/// guard refuses while the recorded destination is missing, so without this a
/// moved collection is stuck.
#[tauri::command(async)]
pub fn ingest_relink(
    cat: tauri::State<'_, CatalogState>,
    key: String,
    new_path: String,
) -> Result<(), String> {
    let p = PathBuf::from(&new_path);
    if !p.is_dir() {
        return Err(format!("Not a folder: {new_path}"));
    }
    // A folder on this event's own card is not a place photos are kept: pointing
    // the record there would make the card's files look like their own copies.
    // (Any other drive is fine, even one that holds an old DCIM folder.)
    if let Some(card) = ing::card_dcim_for_volume(key.split('|').next().unwrap_or_default()) {
        if ing::on_card_volume(&p, &[card]) {
            return Err(format!("{new_path} is on the card this event came from; choose a folder on your library drive."));
        }
    }
    let mut rec = cat
        .0
        .import_get(&key)
        .map_err(err)?
        .ok_or("No import record for this event.")?;
    let old = rec.destination.clone();
    rec.destination = new_path.clone();
    cat.0.import_put(&key, &rec).map_err(err)?;
    cat.0.collection_relink(&old, &new_path).map_err(err)?;
    Ok(())
}

/// Where a group would land, given its name and the folder template.
#[tauri::command]
pub fn ingest_destination(
    cat: tauri::State<'_, CatalogState>,
    name: String,
    start: String,
) -> String {
    ing::destination_for(&cat.0.settings(), &name, &start)
        .to_string_lossy()
        .into_owned()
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
struct ImportingKey(String);

impl ImportingKey {
    fn take(key: &str) -> Option<ImportingKey> {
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
        rec.copies.push(outcome.destination.clone());
        rec
    } else {
        let copies = cat.import_get(key).map_err(err)?.map(|r| r.copies).unwrap_or_default();
        import_record_for(outcome, content_hash, copies, imported_at)
    };
    cat.import_put(key, &record).map_err(err)?;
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
        "moved": report.moved,
    })
}

/// The copy step of an import: each file hashed as it comes off the card, copied,
/// its size and header checked, and published. It never verifies the copies
/// itself, whatever the setting says: the fresh ones come back in
/// `copied_files` for the `verify` chore ([`start_verify`]), unverified.
fn copy_step<F: FnMut(ing::ImportProgress), P: FnMut()>(
    key: &str,
    shots: &[ing::Shot],
    dest: &std::path::Path,
    on_progress: F,
    pace: P,
) -> anyhow::Result<ing::ImportOutcome> {
    ing::import_group(key, shots, dest, false, on_progress, pace)
}

/// Copy a group into the library, then record it. Each file is hashed as it
/// comes off the card and its size and header are checked before it is
/// published; when the setting is on, a background job verifies the fresh
/// copies afterwards ([`start_verify`]). Refuses while the same group is already
/// importing.
/// `extra_copy` targets a second destination without touching the import record's
/// primary destination (the "Make Another Copy" path).
#[tauri::command]
pub async fn ingest_import(
    app: tauri::AppHandle,
    cat: tauri::State<'_, CatalogState>,
    key: String,
    name: String,
    start: String,
    content_hash: String,
    shots: Vec<ing::Shot>,
    override_dest: Option<String>,
    extra_copy: bool,
) -> Result<ImportResult, String> {
    let Some(_running) = ImportingKey::take(&key) else {
        return Err(ALREADY_IMPORTING.into());
    };
    // Deliberately two reads (before/after the long copy) so a name typed
    // during the copy isn't clobbered by stale state.
    let settings = cat.0.settings();
    if settings.library_root.trim().is_empty() && override_dest.is_none() {
        return Err("No library folder set — choose one with the settings cog first.".into());
    }
    let dest: PathBuf = match &override_dest {
        Some(d) => PathBuf::from(d),
        None => ing::destination_for(&settings, &name, &start),
    };
    // Recorded as started (not verified) before anything is copied, so an
    // import that dies part-way (the app closed, the machine slept, a crash)
    // still shows as "imported, NOT verified" with Finish import, instead of
    // looking never imported while half its files sit in the folder.
    if !extra_copy {
        let prev = cat.0.import_get(&key).map_err(err)?;
        let started = ing::ImportRecord {
            destination: dest.to_string_lossy().into_owned(),
            // Empty until it finishes: that is what marks it unfinished.
            imported_at: String::new(),
            file_count: prev.as_ref().map(|r| r.file_count).unwrap_or(0),
            verified: false,
            content_hash: content_hash.clone(),
            copies: prev.map(|r| r.copies).unwrap_or_default(),
        };
        cat.0.import_put(&key, &started).map_err(err)?;
    }

    let app2 = app.clone();
    let key2 = key.clone();
    let dest2 = dest.clone();
    let total_shots = shots.len();
    let import_label = if name.trim().is_empty() {
        "Import".to_string()
    } else {
        format!("Import {}", name.trim())
    };
    let outcome = crate::tasks::run_job(
        crate::tasks::Spec {
            kind: "import",
            label: import_label,
            resource: crate::tasks::Resource::Io,
            // The user asked for this import, so it's an action: never held at
            // red like a chore. It slows down instead (pace, below). JW 2026-08-23.
            class: crate::tasks::Class::Action,
            total: total_shots,
        },
        move || {
            // The command returns once the files are copied and checked; the
            // verify of the copies is a job of its own, after the record is
            // written (below).
            copy_step(
                &key2,
                &shots,
                &dest2,
                |p| {
                    let _ = app2.emit("ingest://progress", p);
                },
                crate::tasks::pace,
            )
            .map_err(|e| anyhow::anyhow!(e.to_string()))
        },
    )
    .await?;

    let (record, verify_job) = finish_import(
        &cat.0,
        &key,
        content_hash,
        &outcome,
        extra_copy,
        settings.verify_after_copy,
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    )?;
    if !extra_copy {
        // The freshly imported folder is a collection; name it after the event
        // (falling back to the current name if the row already exists — the
        // catalog dedupes by path).
        let display = if name.trim().is_empty() {
            ing::pathkey::display_name(&record.destination)
        } else {
            name.trim().to_string()
        };
        cat.0
            .collection_add(&record.destination, &display, "import")
            .map_err(err)?;
        // Sidecars that rode along with the files (an LR-managed folder, or a
        // re-import) seed flags/edits for photos we know nothing about yet.
        crate::library_cmds::seed_sidecars(&cat.0, &record.destination);
        // While the copied bytes are still in the OS file cache, measure the
        // new frames once each (thumbnail, sharpness, stats; #165), so the
        // first open of this collection reads instead of decoding. A chore,
        // not part of the import: the import is done when this starts.
        let dir = record.destination.clone();
        tauri::async_runtime::spawn(async move {
            let label = crate::applog::base(&dir).to_string();
            let t0 = std::time::Instant::now();
            let n = crate::tasks::run_job_task(
                crate::tasks::Spec {
                    kind: "analysis",
                    label: format!("Analyzing new photos {label}"),
                    resource: crate::tasks::Resource::IndexCpu,
                    class: crate::tasks::Class::Chore,
                    total: 0,
                },
                move |task| {
                    // The pass counts its frames (#223); the health throttle runs
                    // ahead of each frame (#381), progress after.
                    let total = |n: usize| crate::tasks::set_total(task, n);
                    let throttle = || crate::tasks::throttle_for_item(crate::tasks::Resource::IndexCpu, task);
                    let progress = |n: usize| crate::tasks::progress(task, n);
                    Ok(storylight_library::analyse_folder_with(&dir, &storylight_library::FrameHooks { total: &total, before: &throttle, after: &progress }))
                },
            )
            .await;
            match n {
                Ok(n) => crate::applog::proc(&format!(
                    "post-import analysis DONE: {label} - {n} frames in {:.0} ms",
                    t0.elapsed().as_secs_f64() * 1000.0
                )),
                Err(e) => crate::applog::warn("proc", &format!("post-import analysis failed: {e}")),
            }
        });
    }
    // Last, once the record is written and the rest is set going. The job runs
    // on its own task and takes no lock the next import needs: it does not hold
    // this group's import key, and `Io` is not an admitted resource (see
    // `tasks::acquire`), so the next import, an action, starts at once.
    if let Some(job) = verify_job {
        let event = if name.trim().is_empty() { crate::applog::base(&job.destination).to_string() } else { name.trim().to_string() };
        start_verify(app.clone(), cat.0.clone(), job, event);
    }

    Ok(ImportResult { outcome, record })
}

/// Run `f` on a plain thread of its own at the lowest OS priority, like the
/// library's chore pools, and give back what it returns (a panic in `f` unwinds
/// on the caller). The lowering ends with the thread, so the caller, a pooled
/// blocking thread, is never left lowered.
fn on_lowest_priority_thread<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        s.spawn(move || {
            storylight_library::lowest_current_thread_priority();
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
    verify_job_copies(&job.files, |i, file| {
        announce(verify_progress_event(&job.key, &job.destination, i, total, &file.name));
        each(i);
    })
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
            crate::tasks::Spec {
                kind: "verify",
                label: format!("Verifying {event}"),
                resource: crate::tasks::Resource::Io,
                class: crate::tasks::Class::Chore,
                total,
            },
            move |task| {
                // The health throttle runs ahead of each file (#381), progress after.
                let report = verify_job_report(
                    &job,
                    |p| {
                        let _ = announce_to.emit("ingest://verify-progress", p);
                    },
                    |i| {
                        crate::tasks::progress(task, i);
                        crate::tasks::throttle_for_item(crate::tasks::Resource::Io, task);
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
    }
    if !report.moved.is_empty() {
        crate::applog::warn(
            "proc",
            &format!("verify: {} copies moved or removed since the copy, not checked: {}", report.moved.len(), listed(report.moved.clone())),
        );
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
    verified_event(&job.key, &job.destination, report)
}

/// Permanently remove a group's frames from the card. Refuses unless a verified
/// import of this event exists — removable media has no Recycle Bin — and then
/// removes only the frames that are on a card and have an identical copy in the
/// imported folder, reporting the rest. The record's content hash is not
/// compared: it is a hash of the card's filenames, so it changes once any frame
/// has been deleted, which would make a partial delete impossible to finish; the
/// per-file check is the real guard. Runs as a task, because it reads every
/// card file and its copy.
#[tauri::command]
pub async fn ingest_delete_from_card(
    cat: tauri::State<'_, CatalogState>,
    key: String,
    shots: Vec<ing::Shot>,
) -> Result<ing::CardDelete, String> {
    // Not while this group is still copying: the record may be about to change.
    let Some(_running) = ImportingKey::take(&key) else {
        return Err("This event is still importing, or its photos are still being checked for deletion.".into());
    };
    let rec = cat
        .0
        .import_get(&key)
        .map_err(err)?
        .ok_or("This event has not been imported yet.")?;
    if !rec.verified {
        return Err("Import was not verified — refusing to delete the originals.".into());
    }
    let dest = PathBuf::from(&rec.destination);
    if !dest.is_dir() {
        return Err(format!(
            "Imported folder is missing: {}. Refusing to delete the originals.",
            rec.destination
        ));
    }
    let total = shots.len();
    // The probing (a lookup of every lettered drive, a canonicalize) runs inside
    // the task, off the async workers; a refusal comes back as `refused`.
    let volume_id = key.split('|').next().unwrap_or_default().to_string();
    let report = crate::tasks::run_job(
        crate::tasks::Spec {
            kind: "delete-from-card",
            label: "Checking copies, then deleting from the card".to_string(),
            resource: crate::tasks::Resource::Io,
            class: crate::tasks::Class::Action,
            total,
        },
        move || {
            // The card this event was imported from, found by the volume id in
            // its key. If it is not attached (or a different card is), there is
            // nothing to delete.
            let refuse = |why: String| Ok(ing::CardDelete { refused: Some(why), ..Default::default() });
            let Some(card) = ing::card_dcim_for_volume(&volume_id) else {
                return refuse("The card this event came from is not attached. Insert it and rescan.".into());
            };
            let roots = vec![card];
            if ing::on_card_volume(&dest, &roots) {
                return refuse(format!(
                    "The imported folder {} is on the same drive as the card. A copy on the card is not a copy; refusing to delete.",
                    dest.display()
                ));
            }
            Ok(ing::delete_verified_from_card(&shots, &dest, &roots))
        },
    )
    .await?;
    if let Some(why) = report.refused.clone() {
        return Err(why);
    }
    Ok(report)
}

#[tauri::command(async)]
pub fn ingest_reveal(path: String) -> Result<(), String> {
    std::process::Command::new("explorer")
        .arg(path.replace('/', "\\"))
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
    /// thread of its own at the lowest OS priority: every file is hashed there,
    /// and the thread that called for it (a pooled blocking thread in the app)
    /// is left as it was.
    #[test]
    fn the_verify_chore_hashes_every_file_on_a_thread_of_its_own_at_the_lowest_priority() {
        let d = std::env::temp_dir().join(format!("sl-verify-priority-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let shots = raf_card(&d.join("card"));
        let out = copy_step("smoke|DSCF0000.RAF|1", &shots, &d.join("dest"), |_| {}, || {}).unwrap();
        assert_eq!(out.copied_files.len(), 3, "{:?}", out.failures);

        let (caller, before) = (std::thread::current().id(), priority());
        let mut seen = Vec::new();
        let report = verify_job_copies(&out.copied_files, |_, _| seen.push((std::thread::current().id(), priority())));
        assert_eq!((report.checked, report.bad.len(), seen.len()), (3, 0, 3), "{report:?}");
        for (id, inside) in seen {
            assert_ne!(id, caller, "its own thread, not the caller's");
            #[cfg(windows)]
            {
                use windows::Win32::System::Threading::{THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL};
                assert_eq!(before, THREAD_PRIORITY_NORMAL.0, "a test thread starts at normal priority");
                assert_eq!(inside, THREAD_PRIORITY_LOWEST.0, "the hashing runs at the lowest priority");
            }
            let _ = inside;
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
        let out = copy_step("smoke|DSCF0000.RAF|1", &shots, &d.join("dest"), |p| events.push(p), || {}).unwrap();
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
        (Catalog::open_at(&d.join("c.slcat"), None, None).unwrap().0, d)
    }

    fn copied(name: &str) -> ing::CopiedFile {
        ing::CopiedFile { name: name.into(), dest: format!("{DEST}/{name}"), size: 10, hash: "00".into() }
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
        let out = copy_step(KEY, &shots, &dest, |_| {}, || {}).unwrap();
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
        let out = copy_step(KEY, &shots, &files.join("dest"), |_| {}, || {}).unwrap();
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
        assert_eq!((record.destination.as_str(), record.imported_at.as_str(), record.copies.clone()), (DEST, WHEN, vec!["F:/Backup/Shoot".to_string()]));

        let event = finish_verify(&cat, &job, &report(1, &[], &[]));
        assert_eq!(event["ok"].as_bool(), Some(true), "the event still says how the extra copy went");
        assert_eq!(event["destination"].as_str(), Some("F:/Backup/Shoot"));
        let s = stored(&cat);
        assert!(!s.verified, "a clean extra copy does not verify the primary import");
        assert_eq!((s.destination.as_str(), s.imported_at.as_str(), s.copies), (DEST, WHEN, vec!["F:/Backup/Shoot".to_string()]));
        std::fs::remove_dir_all(dir).ok();
    }
}
