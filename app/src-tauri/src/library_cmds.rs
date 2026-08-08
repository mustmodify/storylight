//! Tauri commands for the library view: catalog → collection → grouping → image.

use storylight_ingest as ing;
use storylight_library as lib;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Every collection Storylight knows about — currently everything imported.
#[tauri::command]
pub fn library_collections() -> Vec<lib::Collection> {
    lib::collections_from_ledger(&ing::load_ledger())
}

#[tauri::command]
pub fn library_describe(path: String) -> Result<lib::Collection, String> {
    lib::describe_folder(&path).map_err(err)
}

/// Read one collection and cluster it into groupings, applying any stored
/// names, merges and splits.
#[tauri::command]
pub fn library_scan(
    path: String,
    params: Option<lib::GroupingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let ledger = ing::load_ledger();
    let mut groupings =
        lib::scan_collection(&path, params.unwrap_or_default()).map_err(err)?;

    // Splits first: a split can create the anchor a later merge refers to.
    for (key, filename) in &ledger.grouping_splits {
        if key.starts_with(&path.to_ascii_lowercase()) {
            groupings = lib::split_grouping(groupings, key, filename, &path);
        }
    }
    for set in &ledger.grouping_merges {
        let present: Vec<String> = groupings
            .iter()
            .filter(|g| set.contains(&g.key))
            .map(|g| g.key.clone())
            .collect();
        if present.len() > 1 {
            groupings = lib::merge_groupings(groupings, &present, &path);
        }
    }
    lib::decorate(&mut groupings, &ledger.grouping_names);
    Ok(groupings)
}

#[tauri::command]
pub fn library_name_grouping(key: String, name: String) -> Result<(), String> {
    let mut l = ing::load_ledger();
    if name.trim().is_empty() {
        l.grouping_names.remove(&key);
    } else {
        l.grouping_names.insert(key, name.trim().to_string());
    }
    ing::save_ledger(&l).map_err(err)
}

#[tauri::command]
pub fn library_merge_groupings(
    path: String,
    keys: Vec<String>,
    params: Option<lib::GroupingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let mut l = ing::load_ledger();
    let mut combined = keys.clone();
    l.grouping_merges.retain(|set| {
        if set.iter().any(|k| keys.contains(k)) {
            combined.extend(set.iter().cloned());
            false
        } else {
            true
        }
    });
    combined.sort();
    combined.dedup();
    l.grouping_merges.push(combined);
    ing::save_ledger(&l).map_err(err)?;
    library_scan(path, params)
}

#[tauri::command]
pub fn library_split_grouping(
    path: String,
    key: String,
    filename: String,
    params: Option<lib::GroupingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let mut l = ing::load_ledger();
    // A split inside a merged set means the user no longer wants that merge.
    l.grouping_merges.retain(|set| !set.contains(&key));
    if !l
        .grouping_splits
        .iter()
        .any(|(k, f)| k == &key && f == &filename)
    {
        l.grouping_splits.push((key.clone(), filename.clone()));
    }
    ing::save_ledger(&l).map_err(err)?;
    library_scan(path, params)
}

/// Undo any manual merges/splits for one collection, returning to what
/// similarity detection produced on its own.
#[tauri::command]
pub fn library_reset_groupings(
    path: String,
    params: Option<lib::GroupingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let prefix = path.to_ascii_lowercase();
    let mut l = ing::load_ledger();
    l.grouping_merges
        .retain(|set| !set.iter().any(|k| k.starts_with(&prefix)));
    l.grouping_splits.retain(|(k, _)| !k.starts_with(&prefix));
    ing::save_ledger(&l).map_err(err)?;
    library_scan(path, params)
}
