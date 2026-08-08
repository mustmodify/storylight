//! Tauri command surface for the import screen.
//!
//! All persistent state lives in the ingest ledger (`%APPDATA%\Storylight`).
//! Nothing here ever writes to a source card except `delete_from_card`, which
//! the UI only offers after a verified import.

use std::path::PathBuf;

use base64::Engine;
use storylight_ingest as ing;
use tauri::Emitter;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[tauri::command]
pub fn ingest_devices() -> Vec<ing::Device> {
    ing::list_devices()
}

#[tauri::command]
pub fn ingest_settings() -> ing::Settings {
    ing::load_ledger().settings
}

#[tauri::command]
pub fn ingest_save_settings(settings: ing::Settings) -> Result<(), String> {
    let mut l = ing::load_ledger();
    l.settings = settings;
    ing::save_ledger(&l).map_err(err)
}

/// Scan a card: group by time gap, then re-apply stored merges, names, and
/// import records so the screen looks the way the user left it.
#[tauri::command]
pub fn ingest_scan(root: String, volume_id: String) -> Result<Vec<ing::Group>, String> {
    let ledger = ing::load_ledger();
    let groups = ing::scan(&root, &volume_id, ledger.settings.gap_secs).map_err(err)?;
    // Splits first: a split can create the event a later merge refers to.
    let groups = ing::apply_splits(groups, &ledger, &volume_id);
    let mut groups = ing::apply_merges(groups, &ledger, &volume_id);
    ing::decorate(&mut groups, &ledger);
    Ok(groups)
}

#[tauri::command]
pub fn ingest_set_name(key: String, name: String) -> Result<(), String> {
    let mut l = ing::load_ledger();
    if name.trim().is_empty() {
        l.names.remove(&key);
    } else {
        l.names.insert(key, name.trim().to_string());
    }
    ing::save_ledger(&l).map_err(err)
}

#[tauri::command]
pub fn ingest_merge(
    root: String,
    volume_id: String,
    keys: Vec<String>,
) -> Result<Vec<ing::Group>, String> {
    let mut l = ing::load_ledger();
    ing::record_merge(&mut l, &keys);
    ing::save_ledger(&l).map_err(err)?;
    ingest_scan(root, volume_id)
}

#[tauri::command]
pub fn ingest_unmerge(
    root: String,
    volume_id: String,
    key: String,
) -> Result<Vec<ing::Group>, String> {
    let mut l = ing::load_ledger();
    ing::forget_merge(&mut l, &key);
    ing::save_ledger(&l).map_err(err)?;
    ingest_scan(root, volume_id)
}

/// Split an event before `filename`, so one shoot that the hour rule welded
/// together can be pulled apart without lowering the threshold everywhere.
#[tauri::command]
pub fn ingest_split(
    root: String,
    volume_id: String,
    key: String,
    filename: String,
) -> Result<Vec<ing::Group>, String> {
    let mut l = ing::load_ledger();
    ing::record_split(&mut l, &key, &filename);
    ing::save_ledger(&l).map_err(err)?;
    ingest_scan(root, volume_id)
}

/// Undo manual merges/splits for one event.
#[tauri::command]
pub fn ingest_forget_edits(
    root: String,
    volume_id: String,
    key: String,
) -> Result<Vec<ing::Group>, String> {
    let mut l = ing::load_ledger();
    ing::forget_edits(&mut l, &key);
    ing::save_ledger(&l).map_err(err)?;
    ingest_scan(root, volume_id)
}

/// Point an import record at a folder that has moved. The delete-from-card
/// guard refuses while the recorded destination is missing, so without this a
/// moved collection is stuck.
#[tauri::command]
pub fn ingest_relink(key: String, new_path: String) -> Result<(), String> {
    let p = PathBuf::from(&new_path);
    if !p.is_dir() {
        return Err(format!("Not a folder: {new_path}"));
    }
    let mut l = ing::load_ledger();
    let rec = l
        .imports
        .get_mut(&key)
        .ok_or("No import record for this event.")?;
    rec.destination = new_path;
    ing::save_ledger(&l).map_err(err)
}

/// Thumbnails as data URIs. Called in batches by the UI so a 500-frame group
/// streams in rather than blocking on one huge payload.
#[tauri::command]
pub fn ingest_thumbs(paths: Vec<String>, max_px: u32) -> Vec<Option<String>> {
    use rayon::prelude::*;
    let t0 = std::time::Instant::now();
    let n = paths.len();
    let out: Vec<Option<String>> = paths
        .par_iter()
        .map(|p| {
            ing::thumbnail_cached(p, max_px).ok().map(|bytes| {
                format!(
                    "data:image/jpeg;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(bytes)
                )
            })
        })
        .collect();
    // Thumbnails stream in small batches, so this fires constantly — only note a
    // batch that runs pathologically slow (cold disk, oversized files), to keep
    // the log quiet during normal scrolling.
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    if ms > 1500.0 {
        crate::applog::warn(
            "perf",
            &format!("ingest_thumbs slow — {n} thumbs in {ms:.0} ms ({:.0} ms/thumb)", ms / n.max(1) as f64),
        );
    }
    out
}

/// Where a group would land, given its name and the folder template.
#[tauri::command]
pub fn ingest_destination(name: String, start: String) -> String {
    let l = ing::load_ledger();
    ing::destination_for(&l.settings, &name, &start)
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
    key: String,
    name: String,
    start: String,
    content_hash: String,
    shots: Vec<ing::Shot>,
    override_dest: Option<String>,
    extra_copy: bool,
) -> Result<ImportResult, String> {
    let ledger = ing::load_ledger();
    if ledger.settings.library_root.trim().is_empty() && override_dest.is_none() {
        return Err("No library folder set — choose one with the settings cog first.".into());
    }
    let dest: PathBuf = match &override_dest {
        Some(d) => PathBuf::from(d),
        None => ing::destination_for(&ledger.settings, &name, &start),
    };
    let verify = ledger.settings.verify_after_copy;

    let app2 = app.clone();
    let key2 = key.clone();
    let dest2 = dest.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        ing::import_group(&key2, &shots, &dest2, verify, |p| {
            let _ = app2.emit("ingest://progress", p);
        })
    })
    .await
    .map_err(err)?
    .map_err(err)?;

    let mut ledger = ing::load_ledger();
    let record = if extra_copy {
        // Keep the original record; note the additional copy.
        let mut rec = ledger.imports.get(&key).cloned().ok_or_else(|| {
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
            copies: ledger
                .imports
                .get(&key)
                .map(|r| r.copies.clone())
                .unwrap_or_default(),
        }
    };
    ledger.imports.insert(key, record.clone());
    ing::save_ledger(&ledger).map_err(err)?;

    Ok(ImportResult { outcome, record })
}

/// Permanently remove a group's frames from the card. Refuses unless a verified
/// import of exactly this content exists — removable media has no Recycle Bin.
#[tauri::command]
pub fn ingest_delete_from_card(
    key: String,
    content_hash: String,
    shots: Vec<ing::Shot>,
) -> Result<usize, String> {
    let ledger = ing::load_ledger();
    let rec = ledger
        .imports
        .get(&key)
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

#[tauri::command]
pub fn ingest_reveal(path: String) -> Result<(), String> {
    std::process::Command::new("explorer")
        .arg(path.replace('/', "\\"))
        .spawn()
        .map(|_| ())
        .map_err(err)
}
