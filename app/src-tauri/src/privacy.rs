//! Collection privacy in the app (#707 S3a): which collections each collection-set-view lists, the unlock window, and the commands that set
//! the flags and the password.
//!
//! The flags and the password hash live in the catalog (`storylight_catalog::privacy`). What lives here is the part that must never be
//! stored: the unlock window, held in memory only, so a restart locks everything. The password-bearing operations (set, unlock, clear) are
//! Tauri commands, not bus requests, so a password never reaches the bus log or the undo history.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use storylight_catalog::privacy::CollectionPrivacy;
use storylight_ingest as ing;
use storylight_library as lib;

use crate::CatalogState;

/// The unlock windows, by the canonical path of the folder that owns the lock. Memory only (never persisted).
#[derive(Default, Clone)]
pub struct PrivacyState {
    unlocked: Arc<Mutex<HashMap<String, Instant>>>,
}

impl PrivacyState {
    /// Open the lock owned by `owner` until `now` + `minutes`.
    pub fn unlock(&self, owner: &str, minutes: u32, now: Instant) {
        self.unlocked.lock().unwrap().insert(ing::pathkey::canon(owner), now + Duration::from_secs(u64::from(minutes) * 60));
    }

    pub fn relock(&self, owner: &str) {
        self.unlocked.lock().unwrap().remove(&ing::pathkey::canon(owner));
    }

    /// How long the lock owned by `owner` stays open; `None` when it is locked (never opened, relocked or expired).
    pub fn remaining(&self, owner: &str, now: Instant) -> Option<Duration> {
        let mut map = self.unlocked.lock().unwrap();
        let key = ing::pathkey::canon(owner);
        match map.get(&key) {
            Some(until) if *until > now => Some(*until - now),
            Some(_) => {
                map.remove(&key);
                None
            }
            None => None,
        }
    }

    /// Can Storylight show what is inside this collection right now: it is not locked, or its lock is open.
    pub fn is_open(&self, p: &CollectionPrivacy, now: Instant) -> bool {
        match (&p.locked, &p.lock_owner) {
            (true, Some(owner)) => self.remaining(owner, now).is_some(),
            (true, None) => false,
            _ => true,
        }
    }
}

/// Is `path` (a collection or a photo in one) inside a locked collection whose window is not open? `roots` are the collections that own a lock
/// (`Catalog::locked_roots`); anything at or under one is locked with it. The pictures' protocols (`thumb`, `rendered`, `preview`) refuse by this.
pub fn refused_by(roots: &[String], path: &str, state: &PrivacyState, now: Instant) -> bool {
    roots.iter().any(|r| (ing::pathkey::canon(path) == ing::pathkey::canon(r) || ing::pathkey::is_under(path, r)) && state.remaining(r, now).is_none())
}

/// The `path` a picture address names (`thumb://localhost/?path=..&px=..`).
pub fn path_of_uri(uri: &str) -> Option<String> {
    let url = tauri::Url::parse(uri).ok()?;
    url.query_pairs().find(|(k, _)| k == "path").map(|(_, v)| v.into_owned())
}

/// Must this picture address be refused: it names a photo in a locked collection that is not open. A catalog that cannot be read refuses too.
/// Runs on the async runtime, not the window's thread; the query is one small read, and returns nothing at all when nothing is locked.
pub fn uri_refused(app: &tauri::AppHandle, uri: &str) -> bool {
    use tauri::Manager;
    let Some(path) = path_of_uri(uri) else { return false };
    let Some(cat) = crate::CATALOG.get() else { return false };
    let roots = match cat.locked_roots() {
        Ok(r) => r,
        Err(_) => return true,
    };
    !roots.is_empty() && refused_by(&roots, &path, &app.state::<PrivacyState>(), Instant::now())
}

/// The collection-set-view a collection with this privacy is listed in: "sensitive", "archived" or "library".
pub fn set_of(p: &CollectionPrivacy) -> &'static str {
    SETS.iter().copied().find(|s| in_set(s, p)).unwrap_or("library")
}

/// The three collection-set-views.
pub const SETS: [&str; 3] = ["library", "archived", "sensitive"];

/// Is a collection with this privacy listed in `set`? Library: neither Archived nor Sensitive. Archived: Archived (Sensitive wins, and
/// the catalog's `archived` is already false then). Sensitive: Sensitive.
pub fn in_set(set: &str, p: &CollectionPrivacy) -> bool {
    match set {
        "archived" => p.archived && !p.sensitive,
        "sensitive" => p.sensitive,
        _ => !p.archived && !p.sensitive,
    }
}

/// Which of `paths` a set lists at its top level: members of the set with no ancestor that is also a member (that ancestor's own page shows
/// them). A Sensitive collection inside a Library folder is therefore a top-level row of the Sensitive set, and still inside its parent.
pub fn top_of_set(set: &str, paths: &[String], privs: &[CollectionPrivacy]) -> Vec<bool> {
    let member: Vec<bool> = privs.iter().map(|p| in_set(set, p)).collect();
    (0..paths.len())
        .map(|i| member[i] && !(0..paths.len()).any(|j| j != i && member[j] && ing::pathkey::is_under(&paths[i], &paths[j])))
        .collect()
}

/// Is a child collection listed when its parent is opened? Only when it is in the parent's own set: a Sensitive or Archived child of a
/// Library folder shows in its own set and not under the folder (JW: "kept off the Library views"); the children of an Archived folder
/// are Archived with it, so they still show there.
pub fn child_listed_with(parent: &CollectionPrivacy, child: &CollectionPrivacy) -> bool {
    set_of(parent) == set_of(child)
}

/// The canonical paths Welcome must leave out: Archived, Sensitive and Locked collections (their stacks and photos too).
pub fn hidden_from_home(all: &HashMap<String, CollectionPrivacy>) -> HashSet<String> {
    all.iter().filter(|(_, p)| p.archived || p.sensitive || p.locked).map(|(k, _)| k.clone()).collect()
}

/// Is `path` (a collection or a file) inside one of the hidden collections.
pub fn is_hidden(path: &str, hidden: &HashSet<String>) -> bool {
    hidden.iter().any(|h| ing::pathkey::canon(path) == *h || ing::pathkey::is_under(path, h))
}

// ------------------------------------------------------------------ Claude (the MCP tools), #707 item 8

/// The message a tool call is refused with when it touches a Locked collection that is not unlocked in Storylight: one sentence naming the
/// collection, no hint of what is inside.
pub fn locked_message(name: &str) -> String {
    format!("{name} is locked. Unlock it in Storylight to let Claude work in it.")
}

/// Every string in a tool call's arguments, however deep (a `params` that is itself JSON text is read too).
fn string_leaves<'a>(v: &'a serde_json::Value, out: &mut Vec<std::borrow::Cow<'a, str>>) {
    match v {
        serde_json::Value::String(s) => {
            out.push(std::borrow::Cow::Borrowed(s));
            let t = s.trim_start();
            if t.starts_with('{') || t.starts_with('[') {
                if let Ok(inner) = serde_json::from_str::<serde_json::Value>(s) {
                    let mut nested = Vec::new();
                    string_leaves(&inner, &mut nested);
                    out.extend(nested.into_iter().map(|c| std::borrow::Cow::Owned(c.into_owned())));
                }
            }
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| string_leaves(x, out)),
        serde_json::Value::Object(m) => m.values().for_each(|x| string_leaves(x, out)),
        _ => {}
    }
}

/// The collections (path, name) that are locked and shut now: at or under a lock whose window is not open. A catalog that cannot be read
/// says so as `Err`, and the caller refuses.
pub fn shut_collections(cat: &storylight_catalog::Catalog, state: &PrivacyState, now: Instant) -> Result<Vec<(String, String)>, String> {
    let roots = cat.locked_roots().map_err(|e| e.to_string())?;
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    let rows = cat.collections_with_ids().map_err(|e| e.to_string())?;
    Ok(rows.into_iter().filter(|(_, path, _)| refused_by(&roots, path, state, now)).map(|(_, path, name)| (path, name)).collect())
}

/// Does this tool call touch a Locked collection that is not unlocked in Storylight? Looks at every string in the arguments: a collection id,
/// a stack id, a photo or collection path, a command's parameters. `Some(message)` refuses the whole call (no partial result), naming the
/// collection that is locked. No tool takes a password, and nothing here ever opens a lock.
pub fn mcp_refusal(cat: &storylight_catalog::Catalog, state: &PrivacyState, args: Option<&serde_json::Value>, now: Instant) -> Option<String> {
    let roots = match cat.locked_roots() {
        Ok(r) => r,
        Err(_) => return Some("Storylight could not check which collections are locked, so this call was refused.".into()),
    };
    if roots.is_empty() {
        return None;
    }
    let shut: Vec<&String> = roots.iter().filter(|r| state.remaining(r, now).is_none()).collect();
    if shut.is_empty() {
        return None;
    }
    let rows = cat.collections_with_ids().unwrap_or_default();
    let mut leaves = Vec::new();
    string_leaves(args?, &mut leaves);
    for leaf in &leaves {
        let mut candidates: Vec<String> = vec![leaf.to_string()];
        if let Some((_, path, _)) = rows.iter().find(|(uuid, ..)| uuid == leaf.as_ref()) {
            candidates.push(path.clone());
        } else if leaf.len() == 36 && leaf.matches('-').count() == 4 {
            if let Ok(Some(stack)) = cat.stack_by_uuid(leaf) {
                candidates.extend(stack.paths.first().cloned());
            }
        }
        for c in &candidates {
            if let Some(root) = shut.iter().find(|r| ing::pathkey::canon(c) == ing::pathkey::canon(r) || ing::pathkey::is_under(c, r)) {
                let name = rows.iter().find(|(_, p, _)| ing::pathkey::canon(p) == ing::pathkey::canon(root)).map(|(_, _, n)| n.clone()).unwrap_or_else(|| ing::pathkey::display_name(root));
                return Some(locked_message(&name));
            }
        }
    }
    None
}

/// Where a history step is, as far as the privacy of Claude's tools is concerned.
#[derive(Debug, PartialEq, Eq)]
pub enum StepPlace {
    /// Nothing locked is shut, or the step is in collections that are open or not locked.
    Free,
    /// The step is in this shut Locked collection (its name).
    Shut(String),
    /// A collection is shut and the step's collection cannot be told from its row. Treated as shut (the safe side, JW's rule 8d).
    Unknown,
}

/// The paths a history row speaks of: every string in its operation and its scope, a `develop:` prefix and a `dir|anchor` key split apart.
fn step_paths(entry: &storylight_catalog::HistoryEntry) -> Vec<String> {
    let mut leaves = Vec::new();
    let op = serde_json::to_value(&entry.op).unwrap_or_default();
    string_leaves(&op, &mut leaves);
    let scope = serde_json::Value::String(entry.scope.clone());
    string_leaves(&scope, &mut leaves);
    let mut out = Vec::new();
    for l in leaves {
        for part in l.split('|') {
            let part = part.trim();
            let part = match part.split_once(':') {
                Some((head, rest)) if head.len() > 1 && head.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && (rest.starts_with('/') || rest.starts_with('\\') || rest.chars().nth(1) == Some(':')) => rest,
                _ => part,
            };
            // a path: a drive letter, or rooted
            let b = part.as_bytes();
            let looks = (b.len() > 2 && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')) || part.starts_with('/') || part.starts_with("\\\\");
            if looks {
                out.push(part.to_string());
            }
        }
    }
    out
}

/// Is this history step inside a shut Locked collection (or can it not be told while one is shut)? The row's operation names the photos or
/// the collection it acts on; none of them is a path only for the few steps with no target at all.
pub fn step_place(cat: &storylight_catalog::Catalog, state: &PrivacyState, entry: &storylight_catalog::HistoryEntry, now: Instant) -> StepPlace {
    let shut = match shut_collections(cat, state, now) {
        Ok(s) if s.is_empty() => return StepPlace::Free,
        Ok(s) => s,
        Err(_) => return StepPlace::Unknown,
    };
    let paths = step_paths(entry);
    if paths.is_empty() {
        return StepPlace::Unknown;
    }
    for p in &paths {
        if let Some((_, name)) = shut.iter().find(|(root, _)| ing::pathkey::canon(p) == ing::pathkey::canon(root) || ing::pathkey::is_under(p, root)) {
            return StepPlace::Shut(name.clone());
        }
    }
    StepPlace::Free
}

/// The message Claude's undo or redo is refused with when the step cannot be touched.
pub const UNKNOWN_STEP: &str = "A collection is locked, and Storylight can't tell which collection that step is in. Unlock it in Storylight to let Claude undo or redo.";

/// "locked", "unlocked in Storylight for N more minutes", "archived", "sensitive", joined: what `collection_list` says about a collection.
pub fn access_words(p: &CollectionPrivacy, state: &PrivacyState, now: Instant) -> String {
    let mut w: Vec<String> = Vec::new();
    if p.locked {
        match p.lock_owner.as_deref().and_then(|o| state.remaining(o, now)) {
            Some(left) => {
                let mins = (left.as_secs() + 59) / 60;
                w.push(format!("unlocked in Storylight for {mins} more minute{}", if mins == 1 { "" } else { "s" }));
            }
            None => w.push("locked".into()),
        }
    }
    if p.archived {
        w.push("archived".into());
    }
    if p.sensitive {
        w.push("sensitive".into());
    }
    if w.is_empty() { "-".into() } else { w.join(", ") }
}

/// A search hit and the privacy of the collection it is in (#707 S5).
#[derive(Serialize, Clone, Debug)]
pub struct PrivacyHit {
    #[serde(flatten)]
    pub hit: storylight_catalog::SearchHit,
    /// In a Sensitive collection: the page hides it behind "Other Results" and "This content is marked sensitive."
    pub sensitive: bool,
    /// In a Locked collection (open now, or only its name is here).
    pub locked: bool,
}

/// What a search may show of each hit. A hit inside a Locked collection that is not open is dropped, except the collection's own row, which
/// keeps its name and loses its facts (cover, counts, dates): no filename, stack name or number from inside a shut lock. Everything else
/// passes, with its collection's Sensitive / Locked marks so the page can sort it.
pub fn filter_hits(hits: Vec<storylight_catalog::SearchHit>, privs: &HashMap<String, CollectionPrivacy>, state: &PrivacyState, now: Instant) -> Vec<PrivacyHit> {
    hits.into_iter()
        .filter_map(|mut hit| {
            let p = privs.get(&ing::pathkey::canon(&hit.collection)).cloned().unwrap_or_default();
            if p.locked && !state.is_open(&p, now) {
                if hit.kind != storylight_catalog::SearchKind::Collection {
                    return None;
                }
                hit.facts = None;
            }
            Some(PrivacyHit { hit, sensitive: p.sensitive, locked: p.locked })
        })
        .collect()
}

/// A collection tile: the library crate's description plus its privacy.
#[derive(Serialize, Clone, Debug)]
pub struct CollectionTile {
    #[serde(flatten)]
    pub c: lib::Collection,
    pub archived: bool,
    pub sensitive: bool,
    pub locked: bool,
    /// Seconds left of the unlock window; `None` when the collection is not locked, or is locked now.
    pub unlocked_secs: Option<u64>,
    /// In an Overflow place (#870): the Library page's "Overflow" place lists it, its "Library" place does not (#884).
    pub overflow: bool,
    /// The listed folder (Settings > Organize > Folders) that holds it, as the settings spell it; empty for a collection in none (#896): the Library page
    /// shows one place per listed folder.
    pub place: String,
}

/// The tile for `c`. A Locked collection that is not open shows no cover.
pub fn tile(mut c: lib::Collection, p: &CollectionPrivacy, state: &PrivacyState, now: Instant) -> CollectionTile {
    let left = if p.locked { p.lock_owner.as_deref().and_then(|o| state.remaining(o, now)) } else { None };
    if p.locked && left.is_none() {
        c.cover = None;
    }
    CollectionTile { c, archived: p.archived, sensitive: p.sensitive, locked: p.locked, unlocked_secs: left.map(|d| d.as_secs()), overflow: false, place: String::new() }
}

/// What the UI needs to draw a collection's Utilities card.
#[derive(Serialize, Clone, Debug)]
pub struct PrivacyInfo {
    pub archived: bool,
    pub sensitive: bool,
    pub locked: bool,
    pub own_archived: bool,
    pub own_sensitive: bool,
    pub own_locked: bool,
    pub archived_from: Option<String>,
    pub sensitive_from: Option<String>,
    pub lock_owner: Option<String>,
    pub unlocked_secs: Option<u64>,
}

fn info(p: &CollectionPrivacy, state: &PrivacyState, now: Instant) -> PrivacyInfo {
    let left = if p.locked { p.lock_owner.as_deref().and_then(|o| state.remaining(o, now)) } else { None };
    PrivacyInfo {
        archived: p.archived,
        sensitive: p.sensitive,
        locked: p.locked,
        own_archived: p.own_archived,
        own_sensitive: p.own_sensitive,
        own_locked: p.own_locked,
        archived_from: p.archived_from.clone(),
        sensitive_from: p.sensitive_from.clone(),
        lock_owner: p.lock_owner.clone(),
        unlocked_secs: left.map(|d| d.as_secs()),
    }
}

/// The message for a wrong password; the same whichever collection it was.
const WRONG: &str = "That password doesn't match";

/// The bus topic for a privacy change (flags, lock, unlock, relock). Its payload never carries a password: the collection, its flags and
/// when the unlock window ends.
pub const CHANGED: &str = "collection.privacy.changed";

fn announce(path: &str, i: &PrivacyInfo) {
    crate::bus_bridge::publish(
        CHANGED,
        serde_json::json!({ "path": path, "archived": i.archived, "sensitive": i.sensitive, "locked": i.locked, "unlocked_secs": i.unlocked_secs }),
    );
}

/// The one place a typed password meets a stored hash. The error is the same plain sentence every time: no count, no hint, nothing typed.
fn check_password(password: &str, hash: &str) -> Result<(), String> {
    if ing::password::verify(password, hash) {
        Ok(())
    } else {
        Err(WRONG.into())
    }
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[tauri::command(async)]
pub fn collection_privacy_get(cat: tauri::State<'_, CatalogState>, state: tauri::State<'_, PrivacyState>, path: String) -> Result<PrivacyInfo, String> {
    let p = cat.0.collection_privacy(&path).map_err(err)?;
    Ok(info(&p, &state, Instant::now()))
}

fn collection_privacy_get_now(cat: &CatalogState, state: &PrivacyState, path: &str) -> Result<PrivacyInfo, String> {
    let p = cat.0.collection_privacy(path).map_err(err)?;
    Ok(info(&p, state, Instant::now()))
}

/// [`collection_privacy_get_now`] after a change: also tells the bus.
fn changed(cat: &CatalogState, state: &PrivacyState, path: &str) -> Result<PrivacyInfo, String> {
    let i = collection_privacy_get_now(cat, state, path)?;
    announce(path, &i);
    Ok(i)
}

/// Lock a collection with its own password, typed twice. The collection opens for the unlock window at once (the user is in it).
#[tauri::command(async)]
pub fn collection_lock_set(cat: tauri::State<'_, CatalogState>, state: tauri::State<'_, PrivacyState>, path: String, password: String, again: String) -> Result<PrivacyInfo, String> {
    let s = cat.0.settings();
    if !s.allow_locked {
        return Err("Locked is switched off in Settings > Organize > Privacy.".into());
    }
    if password.is_empty() {
        return Err("Type a password.".into());
    }
    if password != again {
        return Err("The two passwords are not the same.".into());
    }
    let hash = ing::password::hash(&password)?;
    cat.0.set_collection_lock(&path, Some(&hash)).map_err(err)?;
    let p = cat.0.collection_privacy(&path).map_err(err)?;
    if let Some(owner) = &p.lock_owner {
        state.unlock(owner, s.unlock_minutes, Instant::now());
    }
    changed(&cat, &state, &path)
}

/// Open a locked collection (or the folder above it that owns the lock) for the unlock window.
#[tauri::command(async)]
pub fn collection_unlock(cat: tauri::State<'_, CatalogState>, state: tauri::State<'_, PrivacyState>, path: String, password: String) -> Result<PrivacyInfo, String> {
    let Some((owner, hash)) = cat.0.collection_lock(&path).map_err(err)? else {
        return collection_privacy_get_now(&cat, &state, &path);
    };
    check_password(&password, &hash)?;
    state.unlock(&owner, cat.0.settings().unlock_minutes, Instant::now());
    changed(&cat, &state, &path)
}

/// Lock it again now.
#[tauri::command(async)]
pub fn collection_relock(cat: tauri::State<'_, CatalogState>, state: tauri::State<'_, PrivacyState>, path: String) -> Result<PrivacyInfo, String> {
    if let Some((owner, _)) = cat.0.collection_lock(&path).map_err(err)? {
        state.relock(&owner);
    }
    changed(&cat, &state, &path)
}

/// Take the lock off: asks the password once. No recovery exists for a forgotten one.
#[tauri::command(async)]
pub fn collection_lock_clear(cat: tauri::State<'_, CatalogState>, state: tauri::State<'_, PrivacyState>, path: String, password: String) -> Result<PrivacyInfo, String> {
    let Some((owner, hash)) = cat.0.collection_lock(&path).map_err(err)? else {
        return collection_privacy_get_now(&cat, &state, &path);
    };
    check_password(&password, &hash)?;
    if !ing::pathkey::canon(&owner).eq_ignore_ascii_case(&ing::pathkey::canon(&path)) {
        return Err(format!("This collection is locked through {}. Unlock the lock there.", ing::pathkey::display_name(&owner)));
    }
    cat.0.set_collection_lock(&path, None).map_err(err)?;
    state.relock(&owner);
    changed(&cat, &state, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(archived: bool, sensitive: bool) -> CollectionPrivacy {
        CollectionPrivacy { archived, sensitive, ..Default::default() }
    }

    fn locked(owner: &str) -> CollectionPrivacy {
        CollectionPrivacy { locked: true, own_locked: true, lock_owner: Some(owner.into()), ..Default::default() }
    }

    #[test]
    fn the_unlock_window_opens_expires_and_relocks_in_memory_only() {
        let st = PrivacyState::default();
        let t0 = Instant::now();
        let lk = locked("c:/a");
        assert!(!st.is_open(&lk, t0), "locked until opened");
        st.unlock("C:/A", 10, t0);
        assert!(st.is_open(&lk, t0 + Duration::from_secs(599)), "open inside the window, whatever the path's case");
        assert_eq!(st.remaining("c:/a", t0 + Duration::from_secs(60)).unwrap().as_secs(), 540);
        assert!(!st.is_open(&lk, t0 + Duration::from_secs(601)), "locked again once it expires");
        st.unlock("c:/a", 1, t0);
        st.relock("c:/a");
        assert!(!st.is_open(&lk, t0), "relock closes it at once");
        assert!(st.is_open(&p(false, false), t0) && st.is_open(&p(true, false), t0), "an unlocked collection is always open");
    }

    #[test]
    fn each_set_lists_its_members_and_only_the_top_of_a_nest() {
        let paths: Vec<String> = ["c:/a", "c:/a/b", "c:/a/c", "c:/d", "c:/e"].iter().map(|s| s.to_string()).collect();
        // a: Library; a/b: Sensitive inside it; a/c: Library; d: Archived; e: Archived with nothing inside
        let privs = vec![p(false, false), p(false, true), p(false, false), p(true, false), p(true, false)];
        assert_eq!(top_of_set("library", &paths, &privs), vec![true, false, false, false, false], "the Library lists a; a/c is inside it");
        assert_eq!(top_of_set("sensitive", &paths, &privs), vec![false, true, false, false, false], "a/b is a row of Sensitive though a is not");
        assert_eq!(top_of_set("archived", &paths, &privs), vec![false, false, false, true, true]);
        // a whole Archived folder lists once
        let nest: Vec<String> = ["c:/x", "c:/x/y"].iter().map(|s| s.to_string()).collect();
        assert_eq!(top_of_set("archived", &nest, &[p(true, false), p(true, false)]), vec![true, false]);
    }

    #[test]
    fn a_library_folder_lists_only_its_plain_children_and_the_sensitive_set_lists_the_sensitive_one() {
        let paths: Vec<String> = ["c:/trip", "c:/trip/day1", "c:/trip/private", "c:/trip/old"].iter().map(|s| s.to_string()).collect();
        let privs = vec![p(false, false), p(false, false), p(false, true), p(true, false)];
        let shown: Vec<&str> = (1..4).filter(|&i| child_listed_with(&privs[0], &privs[i])).map(|i| paths[i].as_str()).collect();
        assert_eq!(shown, vec!["c:/trip/day1"], "only the plain child shows under the Library folder");
        assert_eq!(top_of_set("sensitive", &paths, &privs), vec![false, false, true, false], "the Sensitive set lists the child");
        assert_eq!(top_of_set("archived", &paths, &privs), vec![false, false, false, true]);
        // opened from the Sensitive set, a Sensitive folder lists its (inherited-Sensitive) children
        assert!(child_listed_with(&p(false, true), &p(false, true)));
    }

    #[test]
    fn welcome_leaves_out_archived_sensitive_and_locked_with_what_is_inside() {
        let mut all = HashMap::new();
        all.insert("c:/lib".to_string(), p(false, false));
        all.insert("c:/arc".to_string(), p(true, false));
        all.insert("c:/sen".to_string(), p(false, true));
        all.insert("c:/lok".to_string(), locked("c:/lok"));
        let hidden = hidden_from_home(&all);
        assert!(!is_hidden("c:/lib/a.jpg", &hidden));
        assert!(!is_hidden("c:/library2/a.jpg", &hidden), "a sibling with the same prefix is not inside");
        for d in ["c:/arc", "c:/sen", "c:/lok"] {
            assert!(is_hidden(d, &hidden), "{d}");
            assert!(is_hidden(&format!("{d}/deep/a.jpg"), &hidden), "{d} photo");
        }
    }

    #[test]
    fn a_wrong_password_gets_one_plain_sentence_that_never_carries_what_was_typed() {
        let hash = ing::password::hash_with("correct horse", 1000).unwrap();
        assert!(check_password("correct horse", &hash).is_ok());
        for typed in ["wrong", "hunter2 secret", "correct hors", ""] {
            let e = check_password(typed, &hash).unwrap_err();
            assert_eq!(e, "That password doesn't match", "the same sentence every time");
            assert!(typed.is_empty() || !e.contains(typed), "{e} must not contain {typed}");
        }
        // a stored string that is not ours fails the same way
        assert_eq!(check_password("x", "garbage").unwrap_err(), WRONG);
    }

    #[test]
    fn a_history_step_is_placed_by_the_paths_in_its_row() {
        use storylight_catalog::{HistoryEntry, Op};
        let cat_dir = std::env::temp_dir().join(format!("sl-priv-step-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cat_dir);
        std::fs::create_dir_all(&cat_dir).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&cat_dir.join("c.slcat"), None).unwrap().0;
        let (secret, open) = (cat_dir.join("Secret"), cat_dir.join("Open"));
        for d in [&secret, &open] {
            std::fs::create_dir_all(d).unwrap();
            cat.collection_add(&ing::pathkey::canon_keep_case(&d.to_string_lossy()), "x", "registered").unwrap();
        }
        let secret_path = ing::pathkey::canon_keep_case(&secret.to_string_lossy());
        cat.set_collection_lock(&secret_path, Some(&ing::password::hash_with("pw", 1000).unwrap())).unwrap();
        let entry = |op: Op, scope: &str| HistoryEntry { id: 1, scope: scope.into(), msg_id: "m".into(), topic: "t".into(), actor: "assistant".into(), label: "L".into(), op: op.clone(), inverse: op, prev: Vec::new(), undone: false, created_at: 0.0 };
        let in_secret = entry(Op::SetFlag { path: format!("{}/a.cr3", ing::pathkey::canon(&secret.to_string_lossy())), flag: 1 }, "library");
        let in_open = entry(Op::SetFlag { path: format!("{}/a.cr3", ing::pathkey::canon(&open.to_string_lossy())), flag: 1 }, "library");
        let develop = entry(Op::SetCaption { path: "x".into(), caption: None }, &format!("develop:{}/b.cr3", ing::pathkey::canon(&secret.to_string_lossy())));
        let untargeted = entry(Op::SetCaption { path: "x".into(), caption: None }, "library");
        let st = PrivacyState::default();
        let t0 = Instant::now();
        assert_eq!(step_place(&cat, &st, &in_secret, t0), StepPlace::Shut("x".into()), "a flag on a photo in the shut collection");
        assert_eq!(step_place(&cat, &st, &develop, t0), StepPlace::Shut("x".into()), "a Develop step is placed by its scope");
        assert_eq!(step_place(&cat, &st, &in_open, t0), StepPlace::Free, "a step elsewhere is unaffected");
        assert_eq!(step_place(&cat, &st, &untargeted, t0), StepPlace::Unknown, "a step with no path, while a lock is shut, is treated as shut");
        st.unlock(&secret_path, 10, t0);
        assert_eq!(step_place(&cat, &st, &in_secret, t0), StepPlace::Free, "unlocked: free");
        assert_eq!(step_place(&cat, &st, &untargeted, t0), StepPlace::Free, "...and an untargeted step is free when nothing is shut");
        let _ = std::fs::remove_dir_all(&cat_dir);
    }

    #[test]
    fn a_picture_in_a_locked_collection_is_refused_until_its_window_is_open_and_other_pictures_never_are() {
        let st = PrivacyState::default();
        let t0 = Instant::now();
        let roots = vec!["E:/Photos/Secret".to_string()];
        assert!(refused_by(&roots, "E:/Photos/Secret/a.cr3", &st, t0), "locked, never opened");
        assert!(refused_by(&roots, "e:\\photos\\secret\\deep\\b.cr3", &st, t0), "any case, any slash, any depth");
        assert!(refused_by(&roots, "E:/Photos/Secret", &st, t0), "the collection itself");
        assert!(!refused_by(&roots, "E:/Photos/Secret2/a.cr3", &st, t0), "a sibling with the same prefix is not inside");
        assert!(!refused_by(&roots, "E:/Photos/Open/a.cr3", &st, t0));
        assert!(!refused_by(&[], "E:/Photos/Secret/a.cr3", &st, t0), "nothing locked");
        st.unlock("E:/Photos/Secret", 10, t0);
        assert!(!refused_by(&roots, "E:/Photos/Secret/a.cr3", &st, t0 + Duration::from_secs(60)), "open inside the window");
        assert!(refused_by(&roots, "E:/Photos/Secret/a.cr3", &st, t0 + Duration::from_secs(601)), "refused again when it ends");
        st.unlock("E:/Photos/Secret", 10, t0);
        st.relock("E:/Photos/Secret");
        assert!(refused_by(&roots, "E:/Photos/Secret/a.cr3", &st, t0), "and when it is locked now");
        assert_eq!(path_of_uri("thumb://localhost/?path=E%3A%5CPhotos%5Ca.cr3&px=320").as_deref(), Some("E:\\Photos\\a.cr3"));
        assert_eq!(path_of_uri("thumb://localhost/?px=320"), None);
    }

    #[test]
    fn search_hides_what_is_inside_a_shut_lock_and_marks_sensitive_hits() {
        use storylight_catalog::{CollectionHitFacts, SearchHit, SearchKind};
        let hit = |kind, name: &str, collection: &str| SearchHit {
            kind,
            name: name.into(),
            path: format!("{collection}/{name}"),
            collection: collection.into(),
            member: None,
            fuzzy: false,
            facts: Some(CollectionHitFacts { cover: Some("c:/x/cover.jpg".into()), first_at: Some(1), photos: 9, stacks: 3 }),
        };
        let mut privs = HashMap::new();
        privs.insert("c:/lock".to_string(), locked("c:/lock"));
        privs.insert("c:/sens".to_string(), p(false, true));
        privs.insert("c:/arch".to_string(), p(true, false));
        let hits = vec![
            hit(SearchKind::Collection, "Lock", "c:/lock"),
            hit(SearchKind::Photo, "secret.cr3", "c:/lock"),
            hit(SearchKind::Stack, "secret stack", "c:/lock"),
            hit(SearchKind::Photo, "beach.cr3", "c:/sens"),
            hit(SearchKind::Photo, "old.cr3", "c:/arch"),
            hit(SearchKind::Photo, "plain.cr3", "c:/plain"),
        ];
        let st = PrivacyState::default();
        let t0 = Instant::now();
        let shut = filter_hits(hits.clone(), &privs, &st, t0);
        let names: Vec<&str> = shut.iter().map(|h| h.hit.name.as_str()).collect();
        assert_eq!(names, ["Lock", "beach.cr3", "old.cr3", "plain.cr3"], "nothing from inside the shut lock but its own name");
        assert!(shut[0].locked && shut[0].hit.facts.is_none(), "the collection row keeps its name and loses cover and counts");
        assert!(shut[1].sensitive && !shut[1].locked && shut[1].hit.facts.is_some(), "a Sensitive hit is marked");
        assert!(!shut[2].sensitive && !shut[3].sensitive, "Archived and plain hits are plain: fully searchable");
        st.unlock("c:/lock", 10, t0);
        let open = filter_hits(hits, &privs, &st, t0 + Duration::from_secs(5));
        assert_eq!(open.len(), 6, "open for its window: everything is found");
        assert!(open[0].hit.facts.is_some() && open[1].locked);
        let json = serde_json::to_value(&shut[1]).unwrap();
        assert_eq!(json["sensitive"], true);
        assert_eq!(json["name"], "beach.cr3", "the hit's own fields stay flat");
    }

    #[test]
    fn a_locked_tile_has_no_cover_until_it_is_open() {
        let c = lib::Collection { path: "c:/a".into(), name: "a".into(), count: 3, total_bytes: 9, start: String::new(), end: String::new(), present: true, offline: false, cover: Some("c:/a/1.jpg".into()), unread: false };
        let st = PrivacyState::default();
        let t0 = Instant::now();
        let lk = locked("c:/a");
        let shut = tile(c.clone(), &lk, &st, t0);
        assert!(shut.locked && shut.c.cover.is_none() && shut.unlocked_secs.is_none());
        st.unlock("c:/a", 5, t0);
        let open = tile(c.clone(), &lk, &st, t0);
        assert!(open.c.cover.is_some() && open.unlocked_secs == Some(300));
        assert!(tile(c, &p(false, true), &st, t0).c.cover.is_some(), "Sensitive keeps its cover (S4 blurs it)");
    }
}
