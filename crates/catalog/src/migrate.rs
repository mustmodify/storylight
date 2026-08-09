//! One-shot migration from the JSON ingest ledger into the catalog.
//!
//! Runs inside a single transaction; the ledger file is renamed to
//! `ingest-ledger.json.migrated` only AFTER the commit, so a crash at any
//! point leaves the JSON intact and the next open retries. Never re-runs once
//! `meta.migrated_from` is recorded.

use crate::pathkey;

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{params, OptionalExtension};
use storylight_ingest as ing;

use crate::Catalog;

#[derive(Default, Debug)]
pub struct MigrationStats {
    pub collections: usize,
    pub imports: usize,
    pub names: usize,
    pub merges: usize,
    pub splits: usize,
    pub piles: usize,
    pub piles_skipped: usize,
    pub flags: usize,
    pub recents: usize,
}

pub fn migrate_from_ledger(cat: &Catalog, ledger_path: &Path) -> Result<Option<MigrationStats>> {
    let text = std::fs::read_to_string(ledger_path)
        .with_context(|| format!("read {}", ledger_path.display()))?;
    let ledger: ing::Ledger = match serde_json::from_str(&text) {
        Ok(l) => l,
        Err(e) => {
            // The old loader silently zeroed state here. We instead keep the
            // file untouched, record the failure, and start with an empty
            // catalog — the user's JSON is still there to recover by hand.
            cat.meta_set("migrate_error", &format!("{e}"))?;
            return Ok(None);
        }
    };

    let mut stats = MigrationStats::default();
    {
        let mut conn = cat.conn.lock().expect("catalog mutex poisoned");
        let tx = conn.transaction()?;

        // Settings.
        tx.execute(
            "INSERT INTO settings(key,value) VALUES('app',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [serde_json::to_string(&ledger.settings)?],
        )?;

        // Collections: import destinations first, then registered folders;
        // the UNIQUE NOCASE path constraint dedupes. An import's display name
        // is its event name when one was given (what the library shows today).
        for (key, rec) in &ledger.imports {
            let name = ledger.names.get(key).cloned().unwrap_or_else(|| {
                Path::new(&rec.destination)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| rec.destination.clone())
            });
            stats.collections += tx.execute(
                "INSERT INTO collections(path,name,source) VALUES(?1,?2,'import')
                 ON CONFLICT(path) DO NOTHING",
                params![pathkey::canon_keep_case(&rec.destination), name],
            )?;
        }
        for rc in &ledger.collections {
            stats.collections += tx.execute(
                "INSERT INTO collections(path,name,source) VALUES(?1,?2,'registered')
                 ON CONFLICT(path) DO NOTHING",
                params![pathkey::canon_keep_case(&rc.path), rc.name],
            )?;
        }

        // Imports.
        for (key, rec) in &ledger.imports {
            tx.execute(
                "INSERT OR IGNORE INTO imports(key,destination,imported_at,file_count,verified,content_hash,copies)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    key,
                    pathkey::canon_keep_case(&rec.destination),
                    rec.imported_at,
                    rec.file_count as i64,
                    rec.verified,
                    rec.content_hash,
                    serde_json::to_string(&rec.copies)?
                ],
            )?;
            stats.imports += 1;
        }

        // Names, both scopes.
        for (scope, map) in [("event", &ledger.names), ("grouping", &ledger.grouping_names)] {
            for (key, name) in map {
                tx.execute(
                    "INSERT OR IGNORE INTO names(scope,key,name) VALUES(?1,?2,?3)",
                    params![scope, pathkey::canon_keep_case(key), name],
                )?;
                stats.names += 1;
            }
        }

        // Merges and splits: keys migrate verbatim as opaque strings.
        for (scope, sets) in [("event", &ledger.merges), ("grouping", &ledger.grouping_merges)] {
            for set in sets.iter() {
                tx.execute(
                    "INSERT INTO merges(scope,keys) VALUES(?1,?2)",
                    params![
                        scope,
                        serde_json::to_string(
                            &set.iter().map(|k| pathkey::canon_keep_case(k)).collect::<Vec<_>>()
                        )?
                    ],
                )?;
                stats.merges += 1;
            }
        }
        for (scope, list) in [("event", &ledger.splits), ("grouping", &ledger.grouping_splits)] {
            for (key, filename) in list.iter() {
                tx.execute(
                    "INSERT OR IGNORE INTO splits(scope,key,filename) VALUES(?1,?2,?3)",
                    params![scope, pathkey::canon_keep_case(key), filename],
                )?;
                stats.splits += 1;
            }
        }

        // Piles: resolve the collection by NOCASE path (pile.collection is a
        // lowercased path); skip orphans whose collection is unknown.
        for pile in &ledger.grouping_piles {
            let coll: Option<i64> = tx
                .query_row(
                    "SELECT id FROM collections WHERE lower(path)=lower(?1)",
                    [pathkey::canon(&pile.collection)],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(coll) = coll else {
                stats.piles_skipped += 1;
                continue;
            };
            tx.execute(
                "INSERT INTO piles(collection_id,name) VALUES(?1,?2)",
                params![coll, pile.name],
            )?;
            let pid = tx.last_insert_rowid();
            for f in &pile.files {
                tx.execute(
                    "INSERT OR IGNORE INTO pile_members(pile_id,filename) VALUES(?1,?2)",
                    params![pid, f],
                )?;
            }
            stats.piles += 1;
        }

        // Photos from flags (keys are lowercased absolute paths).
        for (path, flag) in &ledger.flags {
            let filename = Path::new(path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            let coll = Catalog::collection_for_photo(&tx, &pathkey::canon(path));
            // xmp_dirty=1: a migrated flag has no sidecar yet, and the
            // sidecar is the safety net this culling data needs going
            // forward (a corrupt-catalog rebuild re-seeds from sidecars).
            tx.execute(
                "INSERT INTO photos(path,collection_id,filename,flag,xmp_dirty) VALUES(?1,?2,?3,?4,1)
                 ON CONFLICT(path) DO UPDATE SET flag=excluded.flag, xmp_dirty=1",
                params![pathkey::canon(path), coll, filename, (*flag).clamp(-1, 1) as i64],
            )?;
            stats.flags += 1;
        }

        // Recents: synthesize descending viewed_at from list order (newest
        // first in the ledger).
        let now = crate::now_ms();
        for (kind, list) in [
            ("collection", &ledger.recent_collections),
            ("photo", &ledger.recent_photos),
        ] {
            for (i, path) in list.iter().enumerate() {
                tx.execute(
                    "INSERT OR IGNORE INTO recents(kind,path,viewed_at) VALUES(?1,?2,?3)",
                    params![kind, pathkey::canon(path), now - i as i64],
                )?;
                stats.recents += 1;
            }
        }

        tx.execute(
            "INSERT INTO meta(key,value) VALUES('migrated_from',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [ledger_path.to_string_lossy().into_owned()],
        )?;
        tx.commit()?;
    }

    // Breadcrumb for the corruption-rebuild path (save_settings normally
    // writes it; migration bypassed save_settings inside the transaction).
    if !ledger.settings.library_root.trim().is_empty() {
        if let Some(dir) = cat.db_path.parent() {
            let _ = std::fs::write(dir.join("library-root.txt"), &ledger.settings.library_root);
        }
    }

    // Rename LAST: a crash before this point left the JSON intact and the
    // migration retries; from here the catalog is the single source of truth.
    let done = ledger_path.with_extension("json.migrated");
    std::fs::rename(ledger_path, &done)
        .with_context(|| format!("rename ledger to {}", done.display()))?;

    Ok(Some(stats))
}
