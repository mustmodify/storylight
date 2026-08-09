//! Storylight catalog — the app's persistent state, in one WAL-mode SQLite
//! database (`%APPDATA%\Storylight\catalog.slcat`).
//!
//! Replaces the JSON ingest ledger, which was parsed and pretty-rewritten in
//! full on every keystroke and silently zeroed itself on any parse error. WAL
//! gives crash-safe single-row writes and readers that never block the writer
//! (the anti-Lightroom-lock-file property).
//!
//! Shared record types (`ImportRecord`, `GroupingPile`, `Settings`) stay
//! defined in `storylight-ingest`; this crate stores and retrieves them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use storylight_ingest as ing;

mod migrate;
pub mod xmp;

/// A nameable color label (JW requirement): the color is the swatch, the name
/// is the meaning ("Good", "Come back to this"). Per-catalog; seeded from
/// app-level defaults on catalog creation.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct Label {
    pub slot: u8,
    pub color: String,
    pub name: String,
}

fn default_labels() -> Vec<Label> {
    let mk = |slot, color: &str, name: &str| Label { slot, color: color.into(), name: name.into() };
    vec![
        mk(1, "red", "Reject-ish"),
        mk(2, "yellow", "Maybe"),
        mk(3, "green", "Good"),
        mk(4, "blue", "Come back to this"),
        mk(5, "purple", "Special"),
    ]
}

pub fn appdata_dir() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Storylight")
}

pub fn catalog_path() -> PathBuf {
    appdata_dir().join("catalog.slcat")
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta      (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS settings  (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS collections (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE COLLATE NOCASE,
  name TEXT NOT NULL,
  source TEXT NOT NULL DEFAULT 'registered' CHECK (source IN ('import','registered')),
  created_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS labels (
  slot INTEGER PRIMARY KEY CHECK (slot BETWEEN 1 AND 8),
  color TEXT NOT NULL,
  name TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS photos (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE COLLATE NOCASE,
  collection_id INTEGER REFERENCES collections(id) ON DELETE SET NULL,
  filename TEXT NOT NULL,
  mtime INTEGER, size INTEGER,
  flag INTEGER NOT NULL DEFAULT 0 CHECK (flag IN (-1,0,1)),
  label_slot INTEGER REFERENCES labels(slot) ON DELETE SET NULL,
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
  xmp_dirty INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS idx_photos_collection ON photos(collection_id);
CREATE TABLE IF NOT EXISTS imports (key TEXT PRIMARY KEY, destination TEXT NOT NULL,
  imported_at TEXT NOT NULL, file_count INTEGER NOT NULL, verified INTEGER NOT NULL,
  content_hash TEXT NOT NULL, copies TEXT NOT NULL DEFAULT '[]');
CREATE TABLE IF NOT EXISTS names (scope TEXT NOT NULL CHECK (scope IN ('event','grouping')),
  key TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY (scope, key));
CREATE TABLE IF NOT EXISTS merges (id INTEGER PRIMARY KEY, scope TEXT NOT NULL, keys TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS splits (scope TEXT NOT NULL, key TEXT NOT NULL, filename TEXT NOT NULL,
  PRIMARY KEY (scope, key, filename));
CREATE TABLE IF NOT EXISTS piles (id INTEGER PRIMARY KEY,
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  name TEXT, created_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS pile_members (pile_id INTEGER NOT NULL REFERENCES piles(id) ON DELETE CASCADE,
  filename TEXT NOT NULL, PRIMARY KEY (pile_id, filename));
CREATE TABLE IF NOT EXISTS recents (kind TEXT NOT NULL CHECK (kind IN ('collection','photo')),
  path TEXT NOT NULL COLLATE NOCASE, viewed_at INTEGER NOT NULL, PRIMARY KEY (kind, path));
CREATE TABLE IF NOT EXISTS develop_edits (
  path TEXT PRIMARY KEY COLLATE NOCASE,
  params TEXT NOT NULL,
  params_version INTEGER NOT NULL DEFAULT 1,
  updated_at INTEGER NOT NULL,
  xmp_dirty INTEGER NOT NULL DEFAULT 1);
"#;

pub struct Catalog {
    conn: Mutex<Connection>,
    /// Path the DB lives at, for backups.
    db_path: PathBuf,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Catalog {
    /// Open (creating and migrating if needed) the default catalog. On a
    /// corrupt database, sets it aside as `.corrupt-<timestamp>` and starts
    /// fresh, rebuilding what it can; the returned `recovery` note says so.
    pub fn open_default() -> Result<(Self, Option<String>)> {
        let dir = appdata_dir();
        std::fs::create_dir_all(&dir).ok();
        Self::open_at(
            &catalog_path(),
            Some(&ing::ledger_path()),
            Some(&dir.join("label-defaults.json")),
        )
    }

    /// Testable core of `open_default`. `ledger_json` is the JSON ledger to
    /// migrate from if the catalog is new; `label_defaults` the app-level
    /// default label names file (seeded with built-ins when absent).
    pub fn open_at(
        db_path: &Path,
        ledger_json: Option<&Path>,
        label_defaults: Option<&Path>,
    ) -> Result<(Self, Option<String>)> {
        let mut recovery = None;

        // A corrupt catalog is set aside, never silently zeroed (the old
        // ledger's failure mode). The sidecars + a library walk re-seed most of
        // what a fresh catalog can't know.
        if db_path.exists() {
            if let Err(e) = Self::integrity_ok(db_path) {
                let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
                let aside = db_path.with_extension(format!("slcat.corrupt-{ts}"));
                let _ = std::fs::rename(db_path, &aside);
                for suffix in ["-wal", "-shm"] {
                    let mut s = db_path.as_os_str().to_owned();
                    s.push(suffix);
                    let _ = std::fs::remove_file(PathBuf::from(s));
                }
                recovery = Some(format!(
                    "catalog failed integrity_check ({e}); set aside as {} and rebuilt fresh",
                    aside.display()
                ));
            }
        }

        let conn = Connection::open(db_path)
            .with_context(|| format!("open catalog at {}", db_path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        // In-place upgrade for catalogs created before photos.xmp_dirty.
        let has_dirty: bool = conn
            .query_row(
                "SELECT 1 FROM pragma_table_info('photos') WHERE name='xmp_dirty'",
                [],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !has_dirty {
            conn.execute("ALTER TABLE photos ADD COLUMN xmp_dirty INTEGER NOT NULL DEFAULT 0", [])?;
        }

        let cat = Self { conn: Mutex::new(conn), db_path: db_path.to_path_buf() };

        // Seed labels (from the app-level defaults file) on a fresh catalog.
        cat.seed_labels(label_defaults)?;

        // Migrate from the JSON ledger when it is still present and this
        // catalog has not recorded a migration. A crash mid-migration rolls the
        // transaction back and leaves the JSON in place, so this retries.
        if let Some(ledger) = ledger_json {
            if ledger.exists() && cat.meta_get("migrated_from")?.is_none() {
                migrate::migrate_from_ledger(&cat, ledger)?;
            }
            // Crash-after-commit-before-rename: complete the rename.
            if ledger.exists() && cat.meta_get("migrated_from")?.is_some() {
                let done = ledger.with_extension("json.migrated");
                let _ = std::fs::rename(ledger, done);
            }
        }

        // A rebuilt-after-corruption catalog re-registers collections by
        // walking the library root (breadcrumb file, since the DB can no
        // longer tell us).
        if recovery.is_some() {
            cat.rebuild_collections_from_breadcrumb();
        }

        cat.meta_set("schema_version", "1")?;
        Ok((cat, recovery))
    }

    fn integrity_ok(db_path: &Path) -> Result<()> {
        let conn = Connection::open(db_path)?;
        let verdict: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        anyhow::ensure!(verdict == "ok", "integrity_check: {verdict}");
        Ok(())
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().expect("catalog mutex poisoned")
    }

    // ------------------------------------------------------------------ meta

    pub fn meta_get(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------- settings

    pub fn settings(&self) -> ing::Settings {
        self.conn()
            .query_row("SELECT value FROM settings WHERE key='app'", [], |r| r.get::<_, String>(0))
            .optional()
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, s: &ing::Settings) -> Result<()> {
        let json = serde_json::to_string(s)?;
        self.conn().execute(
            "INSERT INTO settings(key,value) VALUES('app',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [json],
        )?;
        // Breadcrumb: the DB must never be the only place that knows where the
        // library lives (it's what a corruption rebuild starts from).
        if !s.library_root.trim().is_empty() {
            if let Some(dir) = self.db_path.parent() {
                let _ = std::fs::write(dir.join("library-root.txt"), &s.library_root);
            }
        }
        Ok(())
    }

    // ----------------------------------------------------------- collections

    /// Every collection the catalog knows: (path, name, source), insertion order.
    pub fn collections(&self) -> Result<Vec<(String, String, String)>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT path, name, source FROM collections ORDER BY id")?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Register a collection if its path is new (NOCASE); returns its id.
    pub fn collection_add(&self, path: &str, name: &str, source: &str) -> Result<i64> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO collections(path,name,source) VALUES(?1,?2,?3)
             ON CONFLICT(path) DO NOTHING",
            params![path, name, source],
        )?;
        let id: i64 =
            conn.query_row("SELECT id FROM collections WHERE path=?1", [path], |r| r.get(0))?;
        Ok(id)
    }

    pub fn collection_id_for_path(&self, path: &str) -> Result<Option<i64>> {
        Ok(self
            .conn()
            .query_row("SELECT id FROM collections WHERE path=?1", [path], |r| r.get(0))
            .optional()?)
    }

    /// Rename the collection row at `path`, if any.
    pub fn collection_rename(&self, path: &str, name: &str) -> Result<()> {
        self.conn()
            .execute("UPDATE collections SET name=?2 WHERE path=?1", params![path, name])?;
        Ok(())
    }

    /// Point a collection row at a moved folder.
    pub fn collection_relink(&self, old_path: &str, new_path: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE collections SET path=?2 WHERE path=?1",
            params![old_path, new_path],
        )?;
        Ok(())
    }

    /// The collection whose path is the longest prefix of `photo_path`
    /// (case-insensitive, at a path-separator boundary).
    fn collection_for_photo(conn: &Connection, photo_path: &str) -> Option<i64> {
        conn.query_row(
            "SELECT id FROM collections
             WHERE substr(lower(?1), 1, length(path) + 1) = lower(path) || '\\'
             ORDER BY length(path) DESC LIMIT 1",
            [photo_path],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    // ------------------------------------------------------------------ flags

    /// Pick/reject flags for photos under `dir`, keyed by lowercased absolute
    /// path (the shape the UI's flagMap expects).
    pub fn flags_under(&self, dir: &str) -> Result<BTreeMap<String, i8>> {
        let prefix = dir.to_lowercase();
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT path, flag FROM photos
             WHERE flag != 0 AND substr(lower(path), 1, length(?1)) = ?1",
        )?;
        let rows = st
            .query_map([&prefix], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i8>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().map(|(p, f)| (p.to_lowercase(), f)).collect())
    }

    /// Set (or clear, with 0) the flag on one photo path. One UPSERT.
    pub fn set_flag(&self, path: &str, flag: i8) -> Result<()> {
        let key = path.to_lowercase();
        let filename = Path::new(&key)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| key.clone());
        let conn = self.conn();
        let coll = Self::collection_for_photo(&conn, &key);
        conn.execute(
            "INSERT INTO photos(path, collection_id, filename, flag, updated_at, xmp_dirty)
             VALUES(?1, ?2, ?3, ?4, unixepoch(), 1)
             ON CONFLICT(path) DO UPDATE SET flag=excluded.flag, updated_at=unixepoch(),
               xmp_dirty=1",
            params![key, coll, filename, flag.clamp(-1, 1)],
        )?;
        Ok(())
    }

    // ---------------------------------------------------------------- imports

    pub fn imports(&self) -> Result<BTreeMap<String, ing::ImportRecord>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT key, destination, imported_at, file_count, verified, content_hash, copies
             FROM imports",
        )?;
        let rows = st
            .query_map([], |r| {
                let copies: String = r.get(6)?;
                Ok((
                    r.get::<_, String>(0)?,
                    ing::ImportRecord {
                        destination: r.get(1)?,
                        imported_at: r.get(2)?,
                        file_count: r.get::<_, i64>(3)? as usize,
                        verified: r.get(4)?,
                        content_hash: r.get(5)?,
                        copies: serde_json::from_str(&copies).unwrap_or_default(),
                    },
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().collect())
    }

    pub fn import_get(&self, key: &str) -> Result<Option<ing::ImportRecord>> {
        Ok(self.imports()?.remove(key))
    }

    pub fn import_put(&self, key: &str, rec: &ing::ImportRecord) -> Result<()> {
        self.conn().execute(
            "INSERT INTO imports(key, destination, imported_at, file_count, verified, content_hash, copies)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(key) DO UPDATE SET destination=excluded.destination,
               imported_at=excluded.imported_at, file_count=excluded.file_count,
               verified=excluded.verified, content_hash=excluded.content_hash,
               copies=excluded.copies",
            params![
                key,
                rec.destination,
                rec.imported_at,
                rec.file_count as i64,
                rec.verified,
                rec.content_hash,
                serde_json::to_string(&rec.copies)?
            ],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------ names

    pub fn names(&self, scope: &str) -> Result<BTreeMap<String, String>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT key, name FROM names WHERE scope=?1")?;
        let rows = st
            .query_map([scope], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().collect())
    }

    /// Set (Some) or remove (None) a name in a scope.
    pub fn set_name(&self, scope: &str, key: &str, name: Option<&str>) -> Result<()> {
        match name {
            Some(n) => self.conn().execute(
                "INSERT INTO names(scope,key,name) VALUES(?1,?2,?3)
                 ON CONFLICT(scope,key) DO UPDATE SET name=excluded.name",
                params![scope, key, n],
            )?,
            None => self
                .conn()
                .execute("DELETE FROM names WHERE scope=?1 AND key=?2", params![scope, key])?,
        };
        Ok(())
    }

    // --------------------------------------------------------- merges/splits

    /// Merge sets for a scope, in recorded order. Keys are opaque strings.
    pub fn merges(&self, scope: &str) -> Result<Vec<Vec<String>>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT keys FROM merges WHERE scope=?1 ORDER BY id")?;
        let rows = st
            .query_map([scope], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|s| serde_json::from_str(&s).ok())
            .collect())
    }

    /// Replace a scope's merge sets wholesale (the record/forget helpers work
    /// on the fetched Vec, then store it back).
    pub fn set_merges(&self, scope: &str, sets: &[Vec<String>]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM merges WHERE scope=?1", [scope])?;
        for set in sets {
            tx.execute(
                "INSERT INTO merges(scope, keys) VALUES(?1, ?2)",
                params![scope, serde_json::to_string(set)?],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Splits for a scope, in recorded order.
    pub fn splits(&self, scope: &str) -> Result<Vec<(String, String)>> {
        let conn = self.conn();
        let mut st =
            conn.prepare("SELECT key, filename FROM splits WHERE scope=?1 ORDER BY rowid")?;
        let rows = st
            .query_map([scope], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn set_splits(&self, scope: &str, list: &[(String, String)]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM splits WHERE scope=?1", [scope])?;
        for (key, filename) in list {
            tx.execute(
                "INSERT OR IGNORE INTO splits(scope,key,filename) VALUES(?1,?2,?3)",
                params![scope, key, filename],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------------ piles

    /// All piles, in creation order (oldest first — parity with the ledger's
    /// vector, which callers reverse for newest-first).
    pub fn piles_all(&self) -> Result<Vec<ing::GroupingPile>> {
        self.piles_query(None)
    }

    /// Piles of one collection (lowercased path key), creation order.
    pub fn piles_for(&self, collection: &str) -> Result<Vec<ing::GroupingPile>> {
        self.piles_query(Some(collection))
    }

    fn piles_query(&self, collection: Option<&str>) -> Result<Vec<ing::GroupingPile>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT p.id, lower(c.path), p.name FROM piles p
             JOIN collections c ON c.id = p.collection_id
             WHERE ?1 IS NULL OR lower(c.path) = lower(?1)
             ORDER BY p.id",
        )?;
        let heads = st
            .query_map(params![collection], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut mem = conn.prepare(
            "SELECT filename FROM pile_members WHERE pile_id=?1 ORDER BY rowid",
        )?;
        let mut out = Vec::with_capacity(heads.len());
        for (id, coll, name) in heads {
            let files = mem
                .query_map([id], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            out.push(ing::GroupingPile { collection: coll, files, name });
        }
        Ok(out)
    }

    /// Create a pile in the collection at `collection_path` (any case). The
    /// files are first detached from any existing pile of that collection —
    /// a file lives in one pile — and emptied piles are dropped.
    pub fn pile_create(
        &self,
        collection_path: &str,
        files: &[String],
        name: Option<&str>,
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let coll: i64 = tx
            .query_row(
                "SELECT id FROM collections WHERE path=?1",
                [collection_path],
                |r| r.get(0),
            )
            .optional()?
            .context("collection not registered")?;
        Self::detach_files_tx(&tx, coll, files)?;
        tx.execute(
            "INSERT INTO piles(collection_id, name) VALUES(?1, ?2)",
            params![coll, name.filter(|n| !n.trim().is_empty())],
        )?;
        let pile_id = tx.last_insert_rowid();
        for f in files {
            tx.execute(
                "INSERT OR IGNORE INTO pile_members(pile_id, filename) VALUES(?1, ?2)",
                params![pile_id, f],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Remove `files` from every pile of the collection, dropping emptied
    /// piles (drag-out / new-collection detach).
    pub fn pile_detach_files(&self, collection_path: &str, files: &[String]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        if let Some(coll) = tx
            .query_row("SELECT id FROM collections WHERE path=?1", [collection_path], |r| r.get(0))
            .optional()?
        {
            Self::detach_files_tx(&tx, coll, files)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn detach_files_tx(tx: &rusqlite::Transaction, coll: i64, files: &[String]) -> Result<()> {
        for f in files {
            tx.execute(
                "DELETE FROM pile_members WHERE filename=?1 AND pile_id IN
                   (SELECT id FROM piles WHERE collection_id=?2)",
                params![f, coll],
            )?;
        }
        tx.execute(
            "DELETE FROM piles WHERE collection_id=?1 AND id NOT IN
               (SELECT DISTINCT pile_id FROM pile_members)",
            [coll],
        )?;
        Ok(())
    }

    /// Delete every pile of the collection containing any of `files`.
    pub fn pile_dissolve_containing(&self, collection_path: &str, files: &[String]) -> Result<()> {
        let conn = self.conn();
        for f in files {
            conn.execute(
                "DELETE FROM piles WHERE collection_id IN
                   (SELECT id FROM collections WHERE path=?1)
                 AND id IN (SELECT pile_id FROM pile_members WHERE filename=?2)",
                params![collection_path, f],
            )?;
        }
        Ok(())
    }

    /// Delete all piles of a collection (reset-groupings).
    pub fn piles_delete_for(&self, collection_path: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM piles WHERE collection_id IN
               (SELECT id FROM collections WHERE path=?1)",
            [collection_path],
        )?;
        Ok(())
    }

    /// Name (or clear the name of) the pile of `collection_path` that contains
    /// `member` — the grouping-rename write-through that keeps Home pile names
    /// in sync.
    pub fn pile_set_name_by_member(
        &self,
        collection_path: &str,
        member: &str,
        name: Option<&str>,
    ) -> Result<()> {
        self.conn().execute(
            "UPDATE piles SET name=?3 WHERE collection_id IN
               (SELECT id FROM collections WHERE path=?1)
             AND id IN (SELECT pile_id FROM pile_members WHERE filename=?2)",
            params![collection_path, member, name],
        )?;
        Ok(())
    }

    // ---------------------------------------------------------------- recents

    /// Most-recent paths of a kind, newest first.
    pub fn recents(&self, kind: &str, limit: usize) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT path FROM recents WHERE kind=?1 ORDER BY viewed_at DESC LIMIT ?2",
        )?;
        let rows = st
            .query_map(params![kind, limit as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Record a view now, keeping at most `cap` entries of this kind.
    pub fn record_recent(&self, kind: &str, path: &str, cap: usize) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO recents(kind, path, viewed_at) VALUES(?1, ?2, ?3)
             ON CONFLICT(kind, path) DO UPDATE SET viewed_at=excluded.viewed_at",
            params![kind, path, now_ms()],
        )?;
        conn.execute(
            "DELETE FROM recents WHERE kind=?1 AND path NOT IN
               (SELECT path FROM recents WHERE kind=?1 ORDER BY viewed_at DESC LIMIT ?2)",
            params![kind, cap as i64],
        )?;
        Ok(())
    }

    // ---------------------------------------------------------------- labels

    fn seed_labels(&self, defaults_file: Option<&Path>) -> Result<()> {
        let conn = self.conn();
        let have: i64 = conn.query_row("SELECT count(*) FROM labels", [], |r| r.get(0))?;
        if have > 0 {
            return Ok(());
        }
        let defaults = match defaults_file {
            Some(f) if f.exists() => std::fs::read_to_string(f)
                .ok()
                .and_then(|t| serde_json::from_str::<Vec<Label>>(&t).ok())
                .unwrap_or_else(default_labels),
            Some(f) => {
                // First run: write the built-ins out so the user (or a later
                // settings UI) can edit the app-level defaults.
                let d = default_labels();
                if let Ok(json) = serde_json::to_string_pretty(&d) {
                    let _ = std::fs::write(f, json);
                }
                d
            }
            None => default_labels(),
        };
        for l in defaults {
            conn.execute(
                "INSERT OR IGNORE INTO labels(slot, color, name) VALUES(?1,?2,?3)",
                params![l.slot, l.color, l.name],
            )?;
        }
        Ok(())
    }

    pub fn labels(&self) -> Result<Vec<Label>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT slot, color, name FROM labels ORDER BY slot")?;
        let rows = st
            .query_map([], |r| {
                Ok(Label { slot: r.get(0)?, color: r.get(1)?, name: r.get(2)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Rename a label slot in THIS catalog (never touches the app defaults,
    /// never touches photos — they reference the slot).
    pub fn label_rename(&self, slot: u8, name: &str) -> Result<()> {
        self.conn()
            .execute("UPDATE labels SET name=?2 WHERE slot=?1", params![slot, name])?;
        Ok(())
    }

    // --------------------------------------------------------- develop edits

    /// The stored develop edit for a photo, as (params JSON, version).
    pub fn develop_get(&self, path: &str) -> Result<Option<(String, i64)>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT params, params_version FROM develop_edits WHERE path=?1",
                [path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Store a develop edit and mark its sidecar dirty.
    pub fn develop_set(&self, path: &str, params_json: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO develop_edits(path, params, params_version, updated_at, xmp_dirty)
             VALUES(?1, ?2, 1, ?3, 1)
             ON CONFLICT(path) DO UPDATE SET params=excluded.params,
               updated_at=excluded.updated_at, xmp_dirty=1",
            params![path, params_json, now_ms()],
        )?;
        Ok(())
    }

    /// Flag + label for one photo (for the sidecar writer).
    pub fn photo_flag_label(&self, path: &str) -> Result<(i8, Option<String>)> {
        Ok(self
            .conn()
            .query_row(
                "SELECT p.flag, l.name FROM photos p
                 LEFT JOIN labels l ON l.slot = p.label_slot
                 WHERE p.path = ?1",
                [path.to_lowercase()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((0, None)))
    }

    // ------------------------------------------------------------- sidecars

    /// Every photo whose sidecar is stale (a flag change or a develop edit),
    /// deduped case-insensitively.
    pub fn sidecar_dirty(&self) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT path FROM develop_edits WHERE xmp_dirty != 0
             UNION SELECT path FROM photos WHERE xmp_dirty != 0",
        )?;
        let rows = st
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut seen = std::collections::HashSet::new();
        Ok(rows
            .into_iter()
            .filter(|p| seen.insert(p.to_lowercase()))
            .collect())
    }

    /// Everything the sidecar of one photo should carry right now.
    pub fn sidecar_state(&self, path: &str) -> Result<xmp::SidecarState> {
        let (flag, label) = self.photo_flag_label(path)?;
        let dev = self.develop_get(path)?;
        Ok(xmp::SidecarState {
            flag,
            label,
            params_json: dev.as_ref().map(|(j, _)| j.clone()),
            params_version: dev.map(|(_, v)| v).unwrap_or(1),
        })
    }

    /// Clear the dirty marks after a successful sidecar write.
    pub fn sidecar_mark_clean(&self, path: &str) -> Result<()> {
        let conn = self.conn();
        conn.execute("UPDATE develop_edits SET xmp_dirty=0 WHERE path=?1", [path])?;
        conn.execute(
            "UPDATE photos SET xmp_dirty=0 WHERE path=?1",
            [path.to_lowercase()],
        )?;
        Ok(())
    }

    /// Seed flags and develop edits from XMP sidecars found next to the media
    /// files in `dir` — only where the catalog has no fresher row (fresher =
    /// the DB row changed after the sidecar file did). Seeded rows are marked
    /// clean, since their content CAME from the sidecar. Returns
    /// (flags seeded, edits seeded).
    pub fn seed_dir_from_sidecars(&self, dir: &Path) -> Result<(usize, usize)> {
        let mut flags = 0usize;
        let mut edits = 0usize;
        let Ok(rd) = std::fs::read_dir(dir) else { return Ok((0, 0)) };
        for entry in rd.filter_map(|e| e.ok()) {
            let media = entry.path();
            let is_media = media.is_file()
                && media
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| {
                        let x = x.to_ascii_lowercase();
                        x != "xmp"
                            && (ing::RAW_EXTS.contains(&x.as_str())
                                || ing::IMG_EXTS.contains(&x.as_str()))
                    })
                    .unwrap_or(false);
            if !is_media {
                continue;
            }
            let side = xmp::sidecar_path(&media);
            let Ok(md) = std::fs::metadata(&side) else { continue };
            let side_ms = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let Some(read) = xmp::read_sidecar(&media) else { continue };
            let path = media.to_string_lossy().into_owned();
            let key = path.to_lowercase();

            if let Some(flag) = read.flag {
                let conn = self.conn();
                // photos.updated_at is whole seconds — compare at that
                // granularity, ties going to the DB, so an in-app change made
                // in the same second as a sidecar write is never clobbered.
                let row_secs: Option<i64> = conn
                    .query_row(
                        "SELECT updated_at FROM photos WHERE path=?1",
                        [&key],
                        |r| r.get(0),
                    )
                    .optional()?;
                if row_secs.map_or(true, |secs| secs < side_ms / 1000) {
                    let filename = media
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let coll = Self::collection_for_photo(&conn, &key);
                    conn.execute(
                        "INSERT INTO photos(path, collection_id, filename, flag, updated_at, xmp_dirty)
                         VALUES(?1, ?2, ?3, ?4, unixepoch(), 0)
                         ON CONFLICT(path) DO UPDATE SET flag=excluded.flag,
                           updated_at=unixepoch(), xmp_dirty=0",
                        params![key, coll, filename, flag.clamp(-1, 1)],
                    )?;
                    flags += 1;
                }
            }
            if let Some(json) = read.params_json {
                let conn = self.conn();
                let row_ms: Option<i64> = conn
                    .query_row(
                        "SELECT updated_at FROM develop_edits WHERE path=?1",
                        [&path],
                        |r| r.get(0),
                    )
                    .optional()?;
                if row_ms.map_or(true, |ms| ms < side_ms) {
                    conn.execute(
                        "INSERT INTO develop_edits(path, params, params_version, updated_at, xmp_dirty)
                         VALUES(?1, ?2, ?3, ?4, 0)
                         ON CONFLICT(path) DO UPDATE SET params=excluded.params,
                           params_version=excluded.params_version,
                           updated_at=excluded.updated_at, xmp_dirty=0",
                        params![path, json, read.params_version.unwrap_or(1), now_ms()],
                    )?;
                    edits += 1;
                }
            }
        }
        Ok((flags, edits))
    }

    // ---------------------------------------------------------------- backup

    /// Rotating backup (`.bak1` newest … `.bak3` oldest) via VACUUM INTO.
    pub fn backup_rotate(&self) -> Result<()> {
        let base = self.db_path.as_os_str().to_string_lossy().into_owned();
        let bak = |n: usize| PathBuf::from(format!("{base}.bak{n}"));
        let _ = std::fs::remove_file(bak(3));
        let _ = std::fs::rename(bak(2), bak(3));
        let _ = std::fs::rename(bak(1), bak(2));
        self.conn().execute(
            "VACUUM INTO ?1",
            [bak(1).to_string_lossy().into_owned()],
        )?;
        Ok(())
    }

    /// Best-effort re-registration of collections by walking the library root
    /// (from the breadcrumb file) after a corruption rebuild.
    fn rebuild_collections_from_breadcrumb(&self) {
        let Some(dir) = self.db_path.parent() else { return };
        let Ok(root) = std::fs::read_to_string(dir.join("library-root.txt")) else { return };
        let root = root.trim().to_string();
        if root.is_empty() {
            return;
        }
        // Restore the settings root too, so the app is usable immediately.
        let mut s = self.settings();
        if s.library_root.trim().is_empty() {
            s.library_root = root.clone();
            let _ = self.save_settings(&s);
        }
        self.register_media_dirs(Path::new(&root), 0);
    }

    fn register_media_dirs(&self, dir: &Path, depth: usize) {
        if depth > 4 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut has_media = false;
        let mut subdirs = Vec::new();
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path();
            if p.is_dir() {
                subdirs.push(p);
            } else if p
                .extension()
                .and_then(|x| x.to_str())
                .map(|x| {
                    let x = x.to_ascii_lowercase();
                    ing::RAW_EXTS.contains(&x.as_str()) || ing::IMG_EXTS.contains(&x.as_str())
                })
                .unwrap_or(false)
            {
                has_media = true;
            }
        }
        if has_media && depth > 0 {
            let name = dir
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let _ = self.collection_add(&dir.to_string_lossy(), &name, "registered");
        }
        for s in subdirs {
            self.register_media_dirs(&s, depth + 1);
        }
    }
}
