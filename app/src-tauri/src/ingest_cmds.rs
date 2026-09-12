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

/// Copy a group into the library, verifying every file, then record it.
/// Refuses while the same group is already importing.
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
    let verify = settings.verify_after_copy;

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
            ing::import_group(
                &key2,
                &shots,
                &dest2,
                verify,
                |p| {
                    let _ = app2.emit("ingest://progress", p);
                },
                crate::tasks::pace,
            )
            .map_err(|e| anyhow::anyhow!(e.to_string()))
        },
    )
    .await?;

    let record = if extra_copy {
        // Keep the original record; note the additional copy.
        let mut rec = cat.0.import_get(&key).map_err(err)?.ok_or_else(|| {
            "Cannot make another copy before the first import succeeds.".to_string()
        })?;
        rec.copies.push(outcome.destination.clone());
        rec
    } else {
        ing::ImportRecord {
            destination: outcome.destination.clone(),
            imported_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            file_count: outcome.copied + outcome.skipped,
            verified: outcome.verified,
            content_hash,
            copies: cat
                .0
                .import_get(&key)
                .map_err(err)?
                .map(|r| r.copies)
                .unwrap_or_default(),
        }
    };
    cat.0.import_put(&key, &record).map_err(err)?;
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

    Ok(ImportResult { outcome, record })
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
