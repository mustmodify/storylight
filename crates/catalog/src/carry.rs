//! Edits and flags following a photo moved outside the app (#1157 slice 3, JW 476a: "exactly one identical file with the old one
//! gone; any doubt, nothing"). This finds the pairs and writes them; the app records the write as one history step.
//!
//! What the person put on the old photo is COPIED to the new one; the old row and its edits stay, hidden, as `missing.rs` leaves them.
//! Planning reads the catalog and, only where the name matches and no key is remembered, one file; nothing here lists a folder.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::*;

/// The edit of one photo, as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Develop {
    pub params: String,
    pub version: i64,
    pub edited_at: f64,
}

/// One Auto run of a photo: its columns as they are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CarriedRun {
    pub at: i64,
    pub auto_version: i64,
    pub source: String,
    pub options: String,
    pub strength: f64,
    pub proposal: String,
    pub reading: f64,
    pub texture: Option<String>,
}

/// Everything a person (or an agent for them) has put on one photo.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Personal {
    pub flag: i64,
    pub label: Option<i64>,
    pub label_clear: bool,
    pub caption: Option<String>,
    pub develop: Option<Develop>,
    pub tags: Vec<(String, String)>,
    pub score: Option<i64>,
    pub shortlisted: bool,
    /// The single photo's own name (#1174).
    #[serde(default)]
    pub name: Option<String>,
    /// The record of what Auto did: it travels with the edit and is not compared.
    pub autos: Vec<CarriedRun>,
    pub edited_at: f64,
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()))
}

/// A mask raster's id without the photo it was copied for: `r` and twenty hex digits of its content, then `-<photo>` for a copy.
fn raster_base(id: &str) -> Option<&str> {
    let (base, photo) = id.split_once('-').unwrap_or((id, "0"));
    let content = base.strip_prefix('r')?;
    (content.len() == 20 && content.bytes().all(|b| b.is_ascii_hexdigit()) && !photo.is_empty() && photo.bytes().all(|b| b.is_ascii_digit())).then_some(base)
}

/// Every string in `v`, to read or to change.
fn strings(v: &mut Value, f: &mut dyn FnMut(&mut String) -> Result<()>) -> Result<()> {
    match v {
        Value::String(s) => f(s)?,
        Value::Array(a) => a.iter_mut().try_for_each(|x| strings(x, f))?,
        Value::Object(o) => o.values_mut().try_for_each(|x| strings(x, f))?,
        _ => {}
    }
    Ok(())
}

/// The same edit, a mask's copy of a raster being that raster.
fn same_params(a: &str, b: &str) -> bool {
    let plain = |text: &str| {
        let mut v = json(text);
        let _ = strings(&mut v, &mut |s| {
            if let Some(base) = raster_base(s) {
                *s = base.to_string();
            }
            Ok(())
        });
        v
    };
    plain(a) == plain(b)
}

fn same_develop(a: &Option<Develop>, b: &Option<Develop>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same_params(&a.params, &b.params),
        (None, None) => true,
        _ => false,
    }
}

impl Personal {
    pub fn is_empty(&self) -> bool {
        self.flag == 0 && self.label.is_none() && self.caption.is_none() && self.develop.is_none() && self.tags.is_empty() && self.score.is_none() && !self.shortlisted && self.name.is_none()
    }

    /// The same to the person: what is shown, not when it was done.
    pub fn same(&self, o: &Personal) -> bool {
        self.flag == o.flag && self.label == o.label && self.caption == o.caption && same_develop(&self.develop, &o.develop) && self.tags == o.tags && self.score == o.score && self.shortlisted == o.shortlisted && self.name == o.name
    }

    /// Nothing here says anything `old` does not: a value that is set is `old`'s value.
    fn adds_nothing_to(&self, old: &Personal) -> bool {
        (self.flag == 0 || self.flag == old.flag)
            && (self.label.is_none() || self.label == old.label)
            && (self.caption.is_none() || self.caption == old.caption)
            && (self.develop.is_none() || same_develop(&self.develop, &old.develop))
            && self.tags.iter().all(|t| old.tags.contains(t))
            && (self.score.is_none() || self.score == old.score)
            && (!self.shortlisted || old.shortlisted)
            && (self.name.is_none() || self.name == old.name)
    }
}

/// The bounds and the case-blind form of the key a photo's own name is under: the folder is lower case in the key, the file as it was named.
fn own_name_range(path: &str) -> [String; 3] {
    let (dir, file) = split(path);
    let key = own_name_key(dir, file);
    let folder = &key[..key.len() - file.len() - 1];
    [format!("{folder}{LOOSE}"), format!("{folder}+"), key.to_ascii_lowercase()]
}

const OWN_NAME: &str = "scope='grouping' AND key>=?1 AND key<?2 AND lower(key)=?3";

fn read_personal(conn: &Connection, path: &str) -> Result<Personal> {
    let mut out = Personal::default();
    let row = conn
        .query_row("SELECT flag, label_slot, label_clear, caption, edited_at FROM photos WHERE path=?1", [path], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0, r.get(3)?, r.get::<_, Option<f64>>(4)?))
        })
        .optional()?;
    if let Some((flag, label, clear, caption, edited_at)) = row {
        (out.flag, out.label, out.label_clear, out.caption, out.edited_at) = (flag, label, clear, caption, edited_at.unwrap_or(0.0));
    }
    out.develop = conn
        .query_row("SELECT params, params_version, edited_at FROM develop_edits WHERE path=?1", [path], |r| Ok(Develop { params: r.get(0)?, version: r.get(1)?, edited_at: r.get(2)? }))
        .optional()?;
    let mut tags = conn.prepare_cached("SELECT tag, edit FROM tag_edits WHERE path=?1 ORDER BY tag")?;
    out.tags = tags.query_map([path], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    out.score = conn.query_row("SELECT score FROM score_edits WHERE path=?1", [path], |r| r.get(0)).optional()?;
    out.shortlisted = conn.query_row("SELECT 1 FROM shortlist WHERE path=?1", [path], |_| Ok(())).optional()?.is_some();
    let mut autos = conn.prepare_cached("SELECT at, auto_version, source, options, strength, proposal, reading, texture FROM auto_runs WHERE path=?1 ORDER BY at, id")?;
    out.autos = autos
        .query_map([path], |r| {
            Ok(CarriedRun { at: r.get(0)?, auto_version: r.get(1)?, source: r.get(2)?, options: r.get(3)?, strength: r.get(4)?, proposal: r.get(5)?, reading: r.get(6)?, texture: r.get(7)? })
        })?
        .collect::<rusqlite::Result<_>>()?;
    out.name = conn.query_row(&format!("SELECT name FROM names WHERE {OWN_NAME} LIMIT 1"), own_name_range(path), |r| r.get(0)).optional()?;
    // an emptied caption or edit is kept as such so the sidecar is told; to the person there is none
    out.caption = out.caption.filter(|c| !c.is_empty());
    out.develop = out.develop.filter(|d| !json(&d.params).as_object().is_some_and(|m| m.is_empty()));
    Ok(out)
}

/// One photo's write: `to` holds `was` before and `now` after. `from` is where the values came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CarryItem {
    pub from: String,
    pub to: String,
    pub was: Personal,
    pub now: Personal,
}

/// A kept stack whose every member moved to one new folder, to be made there.
#[derive(Debug, Clone, PartialEq)]
pub struct CarryStack {
    pub collection: String,
    pub stack: StackSnap,
    record: String,
}

/// A photo back where it was, with edits on both sides: said once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedBack {
    /// The meta key that remembers it was said.
    pub record: String,
    pub folder: String,
    pub other: String,
    /// Neither folder is Locked or Sensitive, so the notice may name them.
    pub named: bool,
}

/// What one pass found to do.
#[derive(Debug, Default)]
pub struct CarryPlan {
    pub items: Vec<CarryItem>,
    pub stacks: Vec<CarryStack>,
    /// Photos edited differently in their two places: nothing is changed, and the person is told how many.
    pub differing: usize,
    pub back: Vec<MovedBack>,
}

impl CarryPlan {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.stacks.is_empty()
    }
}

/// The record of what was copied between two places, the same whichever way round they are asked. It outlives an undo, so an undone
/// copy is not made again.
fn record_key(a: &str, b: &str) -> String {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    format!("carried:{a}|{b}")
}

/// The content key in a remembered `<mtime>:<size>:<key>`, and the size the key starts with.
fn key_of(stored: &str) -> Option<&str> {
    stored.splitn(3, ':').nth(2)
}

fn size_of_key(key: &str) -> Option<u64> {
    key.split('-').next().and_then(|h| u64::from_str_radix(h, 16).ok())
}

fn split(path: &str) -> (&str, &str) {
    (pathkey::parent(path).unwrap_or_default(), pathkey::file_name(path))
}

/// A sidecar beside the new file that says something other than the old photo does: a change made since, by Lightroom or by hand,
/// that has not been read into the catalog yet.
fn sidecar_disagrees(cat: &Catalog, media: &str, old: &Personal) -> bool {
    let Some(read) = xmp::read_sidecar(Path::new(media)) else { return false };
    let flag = read.flag.map(|f| f.clamp(-1, 2) as i64).unwrap_or(0);
    if flag != 0 && flag != old.flag {
        return true;
    }
    if let Some(name) = read.label.as_deref().filter(|n| !n.is_empty()) {
        let slot: Option<i64> = cat.reader().query_row("SELECT slot FROM labels WHERE name=?1", [name], |r| r.get(0)).optional().ok().flatten();
        if slot.or_else(|| color_word_slot(name).map(i64::from)) != old.label {
            return true;
        }
    }
    if read.caption.as_deref().is_some_and(|c| !c.is_empty() && Some(c) != old.caption.as_deref()) {
        return true;
    }
    // Only an edit that is not ours to begin with can differ here without the file having been edited elsewhere.
    match (read.params_json.as_deref(), &old.develop) {
        (Some(p), Some(d)) => !read.foreign && !same_params(p, &d.params),
        (Some(_), None) => true,
        _ => false,
    }
}

struct Planner<'a> {
    cat: &'a Catalog,
    offline: &'a dyn Fn(&str) -> bool,
    offline_dirs: HashMap<String, bool>,
    missing: HashSet<String>,
    /// content key -> the catalog's photos that have it.
    by_key: HashMap<String, Vec<String>>,
    key: HashMap<String, String>,
    by_name: HashMap<String, Vec<String>>,
}

impl Planner<'_> {
    fn offline(&mut self, dir: &str) -> bool {
        let offline = self.offline;
        *self.offline_dirs.entry(dir.to_string()).or_insert_with(|| offline(dir))
    }

    /// The one photo `old` can have moved to, or None when there is none or any doubt.
    fn target(&mut self, old: &str) -> Result<Option<String>> {
        let Some(key) = self.key.get(old).cloned() else { return Ok(None) };
        let name = split(old).1.to_string();
        // A file of the same name whose key was never taken may be another copy.
        for other in self.by_name.get(&name).cloned().unwrap_or_default() {
            if other == old || self.key.contains_key(&other) {
                continue;
            }
            let dir = split(&other).0.to_string();
            let there = !self.offline(&dir);
            let md = there.then(|| std::fs::metadata(&other).ok()).flatten();
            match md {
                Some(md) => {
                    if size_of_key(&key) == Some(md.len()) {
                        let found = self.cat.content_key(Path::new(&other))?.key;
                        self.by_key.entry(found.clone()).or_default().push(other.clone());
                        self.key.insert(other.clone(), found);
                    }
                }
                // It cannot be read: only what the catalog already knows can say it is another photo.
                None => {
                    if !self.known_different(old, &other, &key)? {
                        return Ok(None);
                    }
                }
            }
        }
        let others: Vec<&String> = self.by_key.get(&key).into_iter().flatten().filter(|p| *p != old).collect();
        let [only] = others.as_slice() else { return Ok(None) };
        let only = (*only).clone();
        if split(&only).1 != name || self.missing.contains(&only) || self.offline(split(&only).0) || !Path::new(&only).is_file() {
            return Ok(None);
        }
        Ok(Some(only))
    }

    fn known_different(&self, old: &str, other: &str, key: &str) -> Result<bool> {
        let facts = |p: &str| -> Result<(Option<i64>, Option<i64>)> {
            Ok(self.cat.reader().query_row("SELECT size, captured_at FROM photos WHERE path=?1", [p], |r| Ok((r.get(0)?, r.get(1)?))).optional()?.unwrap_or_default())
        };
        let (size, taken) = facts(other)?;
        if size.is_some_and(|s| size_of_key(key) != Some(s as u64)) {
            return Ok(true);
        }
        Ok(matches!((facts(old)?.1, taken), (Some(a), Some(b)) if a != b))
    }
}

impl Catalog {
    /// What there is to carry, over the whole catalog. `offline` says a folder's drive is not there. Reads only, but for the content
    /// keys it has to take; run it on a worker.
    pub fn plan_carry(&self, offline: &dyn Fn(&str) -> bool) -> Result<CarryPlan> {
        let mut plan = CarryPlan::default();
        let noted: Vec<(String, String)> = {
            let conn = self.reader();
            // "missing:" up to the next character: an index range, not a scan of the meta table
            let mut st = conn.prepare("SELECT key, value FROM meta WHERE key >= 'missing:' AND key < 'missing;'")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        if noted.is_empty() {
            return Ok(plan);
        }
        let mut missing: Vec<String> = Vec::new();
        for (slot, value) in &noted {
            let dir = slot.trim_start_matches("missing:");
            let names: Vec<String> = serde_json::from_str(value).unwrap_or_default();
            missing.extend(names.iter().map(|n| pathkey::canon(&pathkey::join(dir, n))));
        }
        let mut p = Planner {
            cat: self,
            offline,
            offline_dirs: HashMap::new(),
            missing: missing.iter().cloned().collect(),
            by_key: HashMap::new(),
            key: HashMap::new(),
            by_name: HashMap::new(),
        };
        let paths: Vec<String> = {
            let conn = self.reader();
            let mut st = conn.prepare("SELECT path FROM photos")?;
            let rows = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        let held: HashSet<String> = paths.iter().map(|x| pathkey::canon(x)).collect();
        for path in &held {
            p.by_name.entry(split(path).1.to_string()).or_default().push(path.clone());
        }
        for (path, stored) in self.remembered_keys()? {
            // a card's file, or any other thing a cache keyed, is not a copy in the library
            if let (true, Some(key)) = (held.contains(&path), key_of(&stored)) {
                p.by_key.entry(key.to_string()).or_default().push(path.clone());
                p.key.insert(path, key.to_string());
            }
        }
        missing.sort();

        let privacy = self.collection_privacy_all()?;
        // Kept stacks of the folders that lost something: their members have something to carry even with no edit.
        let mut stacks: Vec<(String, StoredStack)> = Vec::new();
        let mut in_stack: HashSet<String> = HashSet::new();
        for (slot, _) in &noted {
            let dir = slot.trim_start_matches("missing:").to_string();
            for s in self.stacks_of(&dir)?.into_iter().filter(|s| !s.draft) {
                in_stack.extend(s.files.iter().map(|f| pathkey::canon(&pathkey::join(&dir, f))));
                stacks.push((dir.clone(), s));
            }
        }

        // old path -> new path, for every member that has one, written this pass or before
        let mut moved: HashMap<String, String> = HashMap::new();
        for old in &missing {
            if !held.contains(old) || p.offline(split(old).0) {
                continue;
            }
            let was = read_personal(&self.reader(), old)?;
            if was.is_empty() && !in_stack.contains(old) {
                continue;
            }
            let Some(new) = p.target(old)? else { continue };
            // Nothing leaves a lock or a Sensitive folder: nobody clicked anything.
            let (Some(a), Some(b)) = (privacy.get(split(old).0), privacy.get(split(&new).0)) else { continue };
            let may_write = !(a.locked && (!b.locked || a.lock_owner != b.lock_owner)) && !(a.sensitive && !b.sensitive);
            let there = read_personal(&self.reader(), &new)?;
            let record: Option<Personal> = self.meta_get(&record_key(old, &new))?.and_then(|v| serde_json::from_str(&v).ok());
            let write = match &record {
                // Copied before. Edits made where it now is come back, if the other side is as the copy left it.
                Some(copied) => {
                    let (here_changed, there_changed) = (!was.same(copied), !there.same(copied));
                    // Newer edits stay behind: both sides changed, or the privacy rule keeps them where they were made.
                    if here_changed && !was.same(&there) && ((there_changed && !there.is_empty()) || (!there_changed && !may_write)) {
                        plan.differing += 1;
                        // `new` is where it is back, `old` where the other edits were made; a shut or Sensitive folder is never named
                        let named = !(a.locked || a.sensitive || b.locked || b.sensitive);
                        plan.back.push(MovedBack { record: format!("carried-said:{}", record_key(old, &new)), folder: split(&new).0.to_string(), other: split(old).0.to_string(), named });
                        continue;
                    }
                    here_changed && !there_changed
                }
                None => {
                    if !there.adds_nothing_to(&was) || sidecar_disagrees(self, &new, &was) {
                        continue;
                    }
                    !there.same(&was)
                }
            };
            if !may_write {
                continue;
            }
            moved.insert(old.clone(), new.clone());
            if write {
                plan.items.push(CarryItem { from: old.clone(), to: new, was: there, now: was });
            }
        }

        for (dir, s) in stacks {
            let olds: Vec<String> = s.files.iter().map(|f| pathkey::canon(&pathkey::join(&dir, f))).collect();
            let Some(news) = olds.iter().map(|o| moved.get(o)).collect::<Option<Vec<_>>>() else { continue };
            let Some(to) = news.first().map(|n| split(n).0.to_string()) else { continue };
            if news.iter().any(|n| split(n).0 != to) {
                continue;
            }
            let record = format!("carried-stack:{}|{to}", s.uuid);
            if self.meta_get(&record)?.is_some() {
                continue;
            }
            // the names as the new folder's rows spell them
            let images = self.images_of(&to)?;
            let files: Vec<String> = news.iter().filter_map(|n| images.iter().find(|i| pathkey::canon(&i.path) == **n).map(|i| i.filename.clone())).collect();
            let taken = self.stacks_of(&to)?.iter().filter(|x| !x.draft).any(|x| x.files.iter().any(|f| files.iter().any(|g| g.eq_ignore_ascii_case(f))));
            if files.len() != news.len() || taken {
                continue;
            }
            let stack = StackSnap { uuid: uuid::Uuid::new_v4().to_string(), name: s.name.clone(), draft: false, files };
            plan.stacks.push(CarryStack { collection: to, stack, record });
        }
        Ok(plan)
    }

    fn remembered_keys(&self) -> Result<Vec<(String, String)>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT substr(key, 13), value FROM meta WHERE key >= 'content_key:' AND key < 'content_key;'")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

impl CatalogTx<'_> {
    /// `params` with every mask raster it names owned by photo `id`: a raster goes when its photo's row goes, so a copy of the edit
    /// needs rows of its own. The new id is the content's and the photo's, so doing this again finds it.
    fn own_rasters(&self, params: &str, id: i64) -> Result<String> {
        let mut v = json(params);
        let mut changed = false;
        strings(&mut v, &mut |s| {
            let owner: Option<i64> = self.tx.query_row("SELECT photo_id FROM mask_rasters WHERE id=?1", [s.as_str()], |r| r.get(0)).optional()?;
            if owner.is_none_or(|o| o == id) {
                return Ok(());
            }
            let base = raster_base(s).unwrap_or(s).to_string();
            let mine: Option<i64> = self.tx.query_row("SELECT photo_id FROM mask_rasters WHERE id=?1", [&base], |r| r.get(0)).optional()?;
            let new = if mine == Some(id) { base } else { format!("{base}-{id}") };
            self.tx.execute(
                "INSERT OR IGNORE INTO mask_rasters(id, photo_id, w, h, alpha, source, created_at) SELECT ?2, ?3, w, h, alpha, source, created_at FROM mask_rasters WHERE id=?1",
                params![s.as_str(), new, id],
            )?;
            *s = new;
            changed = true;
            Ok(())
        })?;
        Ok(if changed { v.to_string() } else { params.to_string() })
    }

    /// Write `item`'s values onto `item.to`, which must still hold `item.was`. False when it holds `item.now` already. `keep_times`
    /// keeps the times of the edits (a copy is not a new edit); without it (an undo) they are stamped now, so an older sidecar is not
    /// read back over them.
    pub(crate) fn carry_apply(&self, item: &CarryItem, keep_times: bool) -> Result<bool> {
        let path = item.to.as_str();
        let id: Option<i64> = self.tx.query_row("SELECT id FROM photos WHERE path=?1", [path], |r| r.get(0)).optional()?;
        let Some(id) = id else { return Err(Conflict { paths: vec![path.to_string()] }.into()) };
        let current = read_personal(&self.tx, path)?;
        if current.same(&item.now) {
            return Ok(false);
        }
        if !current.same(&item.was) {
            return Err(Conflict { paths: vec![path.to_string()] }.into());
        }
        let now = &item.now;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        let at = |t: f64| if keep_times { t } else { stamp };
        // Taking a value away says so (a cleared label, an empty caption, an empty edit): the sidecar drain removes it, where a mere
        // NULL would leave the copied value in the sidecar for the next seed to read back.
        let cleared = now.label.is_none() && (now.label_clear || current.label.is_some() || current.label_clear);
        let caption = now.caption.clone().or_else(|| current.caption.is_some().then(String::new));
        self.tx.execute("UPDATE photos SET flag=?2, label_slot=?3, label_clear=?4, caption=?5, xmp_dirty=1 WHERE id=?1", params![id, now.flag, now.label, cleared, caption])?;
        // after, or the trigger's own stamp would stand
        self.tx.execute("UPDATE photos SET edited_at=?2 WHERE id=?1", params![id, at(now.edited_at)])?;
        match &now.develop {
            Some(d) => {
                self.tx.execute(
                    "INSERT INTO develop_edits(path, params, params_version, edited_at, xmp_dirty) VALUES(?1, ?2, ?3, ?4, 1)
                     ON CONFLICT(path) DO UPDATE SET params=excluded.params, params_version=excluded.params_version, edited_at=excluded.edited_at, xmp_dirty=1",
                    params![path, self.own_rasters(&d.params, id)?, d.version, at(d.edited_at)],
                )?;
            }
            None => {
                self.tx.execute("UPDATE develop_edits SET params='{}', edited_at=?2, xmp_dirty=1 WHERE path=?1", params![path, stamp])?;
            }
        }
        for t in ["tag_edits", "score_edits", "shortlist", "auto_runs"] {
            self.tx.execute(&format!("DELETE FROM {t} WHERE path=?1"), [path])?;
        }
        for (tag, edit) in &now.tags {
            self.tx.execute("INSERT INTO tag_edits(path, tag, edit) VALUES(?1, ?2, ?3)", params![path, tag, edit])?;
        }
        if let Some(score) = now.score {
            self.tx.execute("INSERT INTO score_edits(path, score) VALUES(?1, ?2)", params![path, score])?;
        }
        if now.shortlisted {
            self.tx.execute("INSERT INTO shortlist(path) VALUES(?1)", [path])?;
        }
        if now.name != current.name {
            self.tx.execute(&format!("DELETE FROM names WHERE {OWN_NAME}"), own_name_range(path))?;
            if let Some(name) = &now.name {
                // under the file's name as the row spells it, as a rename in the app would write it
                let file: String = self.tx.query_row("SELECT filename FROM photos WHERE id=?1", [id], |r| r.get(0))?;
                self.tx.execute("INSERT INTO names(scope, key, name) VALUES('grouping', ?1, ?2)", params![own_name_key(split(path).0, &file), name])?;
            }
        }
        for a in &now.autos {
            self.tx.execute(
                "INSERT INTO auto_runs(path, at, auto_version, source, options, strength, proposal, reading, texture) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![path, a.at, a.auto_version, a.source, a.options, a.strength, a.proposal, a.reading, a.texture],
            )?;
        }
        Ok(true)
    }

    /// Remember what `plan` copied, in the same transaction as the writes.
    pub fn note_carried(&self, plan: &CarryPlan) -> Result<()> {
        for b in &plan.back {
            self.tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES(?1, '1')", [&b.record])?;
        }
        const SET: &str = "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value";
        for item in &plan.items {
            self.tx.execute(SET, params![record_key(&item.from, &item.to), serde_json::to_string(&item.now)?])?;
        }
        for s in &plan.stacks {
            self.tx.execute(SET, params![s.record, "1"])?;
        }
        Ok(())
    }
}
