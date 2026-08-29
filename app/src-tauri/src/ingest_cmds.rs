//! Tauri command surface for the import screen.
//!
//! All persistent state lives in the SQLite catalog
//! (`%APPDATA%\Storylight\catalog.slcat`, see `storylight-catalog`).
//! Nothing here ever writes to a source card except `delete_from_card`, which
//! the UI only offers after a verified import.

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
#[tauri::command]
pub fn ingest_relink(
    cat: tauri::State<'_, CatalogState>,
    key: String,
    new_path: String,
) -> Result<(), String> {
    let p = PathBuf::from(&new_path);
    if !p.is_dir() {
        return Err(format!("Not a folder: {new_path}"));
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

/// Copy a group into the library, verifying every file, then record it.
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

    let app2 = app.clone();
    let key2 = key.clone();
    let dest2 = dest.clone();
    let total_shots = shots.len();
    let import_label = if name.trim().is_empty() {
        "Import".to_string()
    } else {
        format!("Import {}", name.trim())
    };
    let outcome = crate::tasks::run_blocking(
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
            let n = crate::tasks::run_blocking(
                crate::tasks::Spec {
                    kind: "analysis",
                    label: format!("Analyzing new photos {label}"),
                    resource: crate::tasks::Resource::IndexCpu,
                    class: crate::tasks::Class::Chore,
                    total: 0,
                },
                move || Ok(storylight_library::analyse_folder(&dir)),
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
/// import of exactly this content exists — removable media has no Recycle Bin.
#[tauri::command(async)]
pub fn ingest_delete_from_card(
    cat: tauri::State<'_, CatalogState>,
    key: String,
    content_hash: String,
    shots: Vec<ing::Shot>,
) -> Result<usize, String> {
    let rec = cat
        .0
        .import_get(&key)
        .map_err(err)?
        .ok_or("This event has not been imported yet.")?;
    if !rec.verified {
        return Err("Import was not verified — refusing to delete the originals.".into());
    }
    if rec.content_hash != content_hash {
        return Err("The card has changed since the import — rescan and re-import first.".into());
    }
    if !PathBuf::from(&rec.destination).is_dir() {
        return Err(format!(
            "Imported folder is missing: {}. Refusing to delete the originals.",
            rec.destination
        ));
    }
    ing::delete_from_card(&shots).map_err(err)
}

#[tauri::command(async)]
pub fn ingest_reveal(path: String) -> Result<(), String> {
    std::process::Command::new("explorer")
        .arg(path.replace('/', "\\"))
        .spawn()
        .map(|_| ())
        .map_err(err)
}
