//! Removing photos from the catalog and bringing them back (#859).
//!
//! "Remove from Storylight" leaves the files alone: the photo rows and everything the catalog keeps for them go, the photos are put on
//! the collection's `excluded` list so the BACKGROUND folder walk does not add them again (a trigger on `photos` skips such an
//! insert), and one undo step puts it all back as it was. Everything that goes is recorded, row by row, in [`Removed`], which the
//! inverse [`crate::Op`] carries; the history stores it with the step.
//!
//! What a photo's removal takes with it: its `photos` row (flag, label, caption and the rest), its Develop edit, hand tag and score
//! corrections, its shortlist entry, its `recents` line, its place among the collection's loose photos, and the collection's cover if
//! it was this photo. A stack that held it keeps its other members; one left with fewer than two becomes loose photos (the stack row
//! goes), and undo restores the stacks exactly as they were ([`StackSnap`]).

use anyhow::{bail, Result};
use rusqlite::{params, types::ValueRef, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{pathkey, CatalogTx, StackSnap};

/// The tables that hold a photo's data by its path (`path` column), besides `photos` itself.
const BY_PATH: &[&str] = &["develop_edits", "tag_edits", "score_edits", "shortlist"];

fn yes() -> bool {
    true
}

/// One row of one table, as JSON (column name to value; a BLOB is `{"$blob": "<hex>"}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemovedRow {
    pub table: String,
    pub row: Map<String, Value>,
}

/// One removed photo: its filename and every row that went with it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemovedPhoto {
    pub filename: String,
    pub rows: Vec<RemovedRow>,
    /// It was the collection's pinned cover.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cover: bool,
}

/// Everything a removal took, enough to put it back exactly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Removed {
    /// The photos went onto the excluded list (a removal from Storylight); false for a delete from disk, whose files left the folder.
    #[serde(default = "yes")]
    pub exclude: bool,
    pub photos: Vec<RemovedPhoto>,
    /// The stacks that held any of the photos, as they were before.
    pub stacks: Vec<StackSnap>,
}

impl Removed {
    /// The bare filenames removed.
    pub fn files(&self) -> Vec<String> {
        self.photos.iter().map(|p| p.filename.clone()).collect()
    }
}

fn value_of(v: ValueRef) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => {
            let mut m = Map::new();
            m.insert("$blob".into(), Value::String(b.iter().map(|x| format!("{x:02x}")).collect()));
            Value::Object(m)
        }
    }
}

fn sql_of(v: &Value) -> Result<rusqlite::types::Value> {
    use rusqlite::types::Value as S;
    Ok(match v {
        Value::Null => S::Null,
        Value::Bool(b) => S::Integer(*b as i64),
        Value::Number(n) => match n.as_i64() {
            Some(i) => S::Integer(i),
            None => S::Real(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => S::Text(s.clone()),
        Value::Object(o) => match o.get("$blob").and_then(Value::as_str) {
            Some(hex) if hex.len() % 2 == 0 => {
                let mut out = Vec::with_capacity(hex.len() / 2);
                for i in (0..hex.len()).step_by(2) {
                    out.push(u8::from_str_radix(&hex[i..i + 2], 16)?);
                }
                S::Blob(out)
            }
            _ => bail!("a removed row holds a value that is not a column value"),
        },
        Value::Array(_) => bail!("a removed row holds a list"),
    })
}

impl CatalogTx<'_> {
    /// The rows of `table` where `where_sql` (with `args`) holds, each as column name to value.
    fn rows_json(&self, table: &str, where_sql: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Map<String, Value>>> {
        let mut st = self.tx.prepare(&format!("SELECT * FROM {table} WHERE {where_sql}"))?;
        let cols: Vec<String> = st.column_names().iter().map(|c| c.to_string()).collect();
        let rows = st
            .query_map(args, |r| {
                let mut m = Map::new();
                for (i, c) in cols.iter().enumerate() {
                    m.insert(c.clone(), value_of(r.get_ref(i)?));
                }
                Ok(m)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Insert one row recorded by [`CatalogTx::rows_json`].
    fn insert_row(&self, table: &str, row: &Map<String, Value>) -> Result<()> {
        let cols: Vec<&String> = row.keys().collect();
        let sql = format!(
            "INSERT OR REPLACE INTO {table}({}) VALUES({})",
            cols.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(","),
            (1..=cols.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(",")
        );
        let vals = cols.iter().map(|c| sql_of(&row[*c])).collect::<Result<Vec<_>>>()?;
        self.tx.execute(&sql, rusqlite::params_from_iter(vals.iter()))?;
        Ok(())
    }

    /// Remove `files` (bare filenames) of collection `coll` from the catalog and put them on its excluded list. Photos that are not
    /// in the collection are skipped. Returns what went, to be put back by [`CatalogTx::restore_photos`].
    pub fn remove_photos(&self, coll: i64, files: &[String], exclude: bool) -> Result<Removed> {
        let cover: Option<String> = self.tx.query_row("SELECT cover_path FROM collections WHERE id=?1", [coll], |r| r.get(0))?;
        let cover_key = cover.map(|c| pathkey::canon(&c));
        // the stacks that hold any of them, before anything changes
        let held = self.stacks_holding(coll, files)?;
        let mut before = Vec::new();
        for u in &held {
            if let Some(s) = self.stack_snap(u)? {
                before.push(s);
            }
        }
        let mut removed = Vec::new();
        for f in files {
            let Some(id) = crate::photo_id_if_any(&self.tx, coll, f)? else { continue };
            let path: String = self.tx.query_row("SELECT path FROM photos WHERE id=?1", [id], |r| r.get(0))?;
            let mut rows = Vec::new();
            for row in self.rows_json("photos", "id=?1", &[&id])? {
                rows.push(RemovedRow { table: "photos".into(), row });
            }
            for t in BY_PATH {
                for row in self.rows_json(t, "path=?1", &[&path])? {
                    rows.push(RemovedRow { table: (*t).into(), row });
                }
            }
            for row in self.rows_json("recents", "kind='photo' AND path=?1", &[&path])? {
                rows.push(RemovedRow { table: "recents".into(), row });
            }
            // the remembered content key (#795): the import's duplicate skip reads these, and a removed photo must not count as "already imported"
            let ckey = format!("content_key:{}", pathkey::canon(&path));
            for row in self.rows_json("meta", "key=?1", &[&ckey])? {
                rows.push(RemovedRow { table: "meta".into(), row });
            }
            // a loose photo's place among the collection's elements (a stack member's is the stack's, restored with the stacks)
            for row in self.rows_json("entries", "child_kind='photo' AND child_id=?1 AND parent_kind='collection'", &[&id])? {
                rows.push(RemovedRow { table: "entries".into(), row });
            }
            let is_cover = cover_key.as_deref() == Some(pathkey::canon(&path).as_str());
            removed.push(RemovedPhoto { filename: f.clone(), rows, cover: is_cover });
            // now take it out
            for t in BY_PATH {
                self.tx.execute(&format!("DELETE FROM {t} WHERE path=?1"), [&path])?;
            }
            self.tx.execute("DELETE FROM recents WHERE kind='photo' AND path=?1", [&path])?;
            self.tx.execute("DELETE FROM meta WHERE key=?1", [&ckey])?;
            self.tx.execute("DELETE FROM entries WHERE child_kind='photo' AND child_id=?1", [id])?;
            self.tx.execute("DELETE FROM photos WHERE id=?1", [id])?;
            if exclude {
                self.tx.execute(
                    "INSERT OR REPLACE INTO excluded(path, collection_id, filename) VALUES(?1, ?2, ?3)",
                    params![path, coll, f],
                )?;
            }
            if is_cover {
                self.tx.execute("UPDATE collections SET cover_path=NULL WHERE id=?1", [coll])?;
            }
        }
        // the stacks that held them: the others stay together, one left with fewer than two becomes loose photos
        let gone: std::collections::BTreeSet<&String> = removed.iter().map(|p| &p.filename).collect();
        let mut keep = Vec::new();
        let mut dissolve = Vec::new();
        for s in &before {
            let rest: Vec<String> = s.files.iter().filter(|f| !gone.contains(f)).cloned().collect();
            if rest.len() >= 2 {
                keep.push(StackSnap { uuid: s.uuid.clone(), name: s.name.clone(), draft: s.draft, files: rest });
            } else {
                dissolve.push(s.uuid.clone());
            }
        }
        self.restore_stacks(coll, &keep, &dissolve)?;
        Ok(Removed { exclude, photos: removed, stacks: before })
    }

    /// Put back what [`CatalogTx::remove_photos`] took: the excluded entries go, the rows come back as they were (the same ids), and
    /// the stacks as they were. Refuses (nothing changed) when a photo with the same name is back in the collection.
    pub fn restore_photos(&self, coll: i64, removed: &Removed) -> Result<()> {
        let mut paths = Vec::new();
        for p in &removed.photos {
            let Some(photo_row) = p.rows.iter().find(|r| r.table == "photos") else { bail!("a removed photo has no row") };
            let path = photo_row.row.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
            let taken: Option<i64> = self.tx.query_row("SELECT id FROM photos WHERE path=?1", [&path], |r| r.get(0)).optional()?;
            let id_taken: Option<i64> = match photo_row.row.get("id").and_then(Value::as_i64) {
                Some(id) => self.tx.query_row("SELECT id FROM photos WHERE id=?1", [id], |r| r.get(0)).optional()?,
                None => None,
            };
            if taken.is_some() || id_taken.is_some() {
                return Err(crate::ops::Conflict { paths: vec![path] }.into());
            }
            paths.push(path);
        }
        for path in &paths {
            self.tx.execute("DELETE FROM excluded WHERE path=?1", [path])?;
        }
        for p in &removed.photos {
            // the photos row first (the others name it), then the rest
            for r in p.rows.iter().filter(|r| r.table == "photos") {
                self.insert_row("photos", &r.row)?;
            }
            for r in p.rows.iter().filter(|r| r.table != "photos") {
                // (a loose photo's place among the elements is one of these rows; a stack member's comes with the stacks below)
                if r.table == "meta" {
                    if let Some(k) = r.row.get("key").and_then(Value::as_str) {
                        self.tx.execute("DELETE FROM meta WHERE key=?1", [k])?; // recomputed meanwhile: the recorded one stands
                    }
                }
                self.insert_row(&r.table, &r.row)?;
            }
            if p.cover {
                if let Some(photo_row) = p.rows.iter().find(|r| r.table == "photos") {
                    let path = photo_row.row.get("path").and_then(Value::as_str).unwrap_or_default();
                    self.tx.execute("UPDATE collections SET cover_path=?2 WHERE id=?1", params![coll, path])?;
                }
            }
        }
        self.restore_stacks(coll, &removed.stacks, &[])
    }
}

impl CatalogTx<'_> {
    /// An EXPLICIT creation of the file brings a removed photo back: take `filename` of collection row `coll` off the excluded list (#859).
    /// Only a person's own act does this (an import, an HDR merge registering its new output); the sidecar sync and the folder walk
    /// leave the list alone.
    pub fn clear_exclusion(&self, coll: i64, filename: &str) -> Result<()> {
        let coll_path: String = self.tx.query_row("SELECT path FROM collections WHERE id=?1", [coll], |r| r.get(0))?;
        let path = pathkey::canon(&pathkey::join(&coll_path, filename));
        self.clear_exclusion_of_path(&path)
    }

    /// [`CatalogTx::clear_exclusion`] for a canonical photo path. The folder's sidecar seed is remembered as done while the folder is as
    /// the last seed left it, so the gate is forgotten too: the file's sidecar is read again on the next seed.
    pub(crate) fn clear_exclusion_of_path(&self, path: &str) -> Result<()> {
        self.tx.execute("DELETE FROM excluded WHERE path=?1", [path])?;
        if let Some(dir) = pathkey::parent(path) {
            self.tx.execute("DELETE FROM meta WHERE key=?1", [format!("{}{}", crate::SEED_GATE_PREFIX, pathkey::canon(dir))])?;
        }
        Ok(())
    }
}

/// One photo on the excluded list, for the Settings list "Removed from Storylight".
#[derive(Debug, Clone, Serialize)]
pub struct RemovedListed {
    pub collection: String,
    pub collection_name: String,
    pub filename: String,
    /// Unix seconds.
    pub removed_at: i64,
}

impl crate::Catalog {
    /// Every photo removed from Storylight (a Delete from disk is not listed: its files are gone), newest first.
    pub fn removed_list(&self) -> Result<Vec<RemovedListed>> {
        let conn = self.reader();
        let mut st = conn.prepare(
            "SELECT c.path, c.name, e.filename, e.removed_at FROM excluded e JOIN collections c ON c.id = e.collection_id
             ORDER BY e.removed_at DESC, e.filename",
        )?;
        let v = st
            .query_map([], |r| Ok(RemovedListed { collection: r.get(0)?, collection_name: r.get(1)?, filename: r.get(2)?, removed_at: r.get(3)? }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    /// Bring removed photos back (the Settings list's "Bring back"): each of `files` that is on the excluded list and still on disk leaves it and
    /// is a photo again, and its `.xmp` sidecar is read again FORCED: the row's freshness stamp and the folder's seed gate are both ignored for
    /// exactly these files, so the pick, label, caption and edit the sidecar carries come back (what the Settings text promises). Returns the
    /// names brought back; one that is not on the list or no longer in the folder is left out.
    pub fn bring_back(&self, collection_path: &str, files: &[String]) -> Result<Vec<String>> {
        let dir = std::path::Path::new(collection_path);
        let listed = self.excluded_files(collection_path)?;
        let (mut rows, mut back) = (Vec::new(), Vec::new());
        for f in files {
            if !listed.contains(&f.to_lowercase()) {
                continue;
            }
            let p = dir.join(f);
            let Ok(m) = std::fs::metadata(&p) else { continue };
            if !m.is_file() {
                continue;
            }
            let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
            rows.push((pathkey::from_path(&p), mtime));
            back.push(f.clone());
        }
        if rows.is_empty() {
            return Ok(back);
        }
        // the explicit creation: off the list, the folder's seed gate forgotten, a photo row again
        self.photo_add(&rows)?;
        // the forced re-read of exactly these files: the new row looks fresher than the sidecar and the sidecar's stamp looks seen
        self.transaction(|tx| {
            for (path, _) in &rows {
                let key = pathkey::canon(path);
                tx.tx.execute("UPDATE photos SET edited_at = 0 WHERE path = ?1", [&key])?;
                tx.tx.execute("DELETE FROM meta WHERE key = ?1", [crate::sidecar_stamp_key(&key)])?;
            }
            Ok(())
        })?;
        self.seed_dir_from_sidecars(dir)?;
        Ok(back)
    }

    /// The filenames (lowercased) removed from Storylight in the collection at `collection_path`, and still on disk: the folder scan leaves
    /// them out, so they are not listed, grouped or stacked again (#859).
    pub fn excluded_files(&self, collection_path: &str) -> Result<std::collections::HashSet<String>> {
        let key = pathkey::canon_keep_case(collection_path);
        let conn = self.reader();
        let mut st = conn.prepare(
            "SELECT lower(e.filename) FROM excluded e JOIN collections c ON c.id = e.collection_id WHERE c.path = ?1",
        )?;
        let v = st.query_map([&key], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
        Ok(v)
    }
}
