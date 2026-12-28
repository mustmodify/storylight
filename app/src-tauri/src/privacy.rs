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

/// The listed folders (the library folder and every folder in Settings), in the canonical spelling: never a parent in the Library's nesting (#1128).
/// But a locked one (its own lock or an inherited one, open or not) stays a parent: it is one closed card, and what is in it, names and number,
/// takes the password.
pub fn listed_folders(settings: &ing::Settings, privacy: &HashMap<String, CollectionPrivacy>) -> HashSet<String> {
    storylight_catalog::media_resources(settings).iter().map(|r| ing::pathkey::canon(&r.path)).filter(|p| !privacy.get(p).is_some_and(|p| p.locked)).collect()
}

/// Which of `paths` a set lists at its top level: members of the set whose nearest member ancestor is none, or a listed folder (`listed`: its own
/// card holds only the photos directly in it). Any other member ancestor's own page shows them. A Sensitive collection inside a Library folder is
/// therefore a top-level row of the Sensitive set, and still inside its parent. Privacy is not decided here: what a collection inherits is in
/// `privs` wherever it is drawn.
pub fn top_of_set(set: &str, paths: &[String], privs: &[CollectionPrivacy], listed: &HashSet<String>) -> Vec<bool> {
    let member: Vec<bool> = privs.iter().map(|p| in_set(set, p)).collect();
    (0..paths.len())
        .map(|i| {
            member[i]
                && (0..paths.len())
                    .filter(|&j| j != i && member[j] && ing::pathkey::is_under(&paths[i], &paths[j]))
                    .max_by_key(|&j| paths[j].len())
                    .map_or(true, |j| listed.contains(&ing::pathkey::canon(&paths[j])))
        })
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
    /// The hit's collection folder, in the platform's form and its last part (#1070 A3: a second location, so prefixed). `name` stays the hit's own.
    pub collection_shown: String,
    pub collection_leaf: String,
    /// A stack hit's first frame, as a path (the collection folder joined with `member` by the location module): the page draws its thumbnail and never joins one.
    pub member_path: Option<String>,
    /// The paths a stack hit's square is drawn from (#1186), at most four. None of these three, `member_path` or a cover, leaves here for a hit
    /// in a Sensitive or Locked collection: its row is text.
    pub member_paths: Vec<String>,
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
            let place = ing::place::Place::folder_text(&hit.collection);
            let (collection_shown, collection_leaf) = match place {
                Some(pl) => (pl.shown, pl.leaf),
                None => (hit.collection.clone(), hit.collection.clone()),
            };
            let folder = ing::location::Folder::parse(&hit.collection).ok();
            let joined = |m: &str| folder.as_ref().map(|f| f.file(m).key_keep_case());
            let mut member_path = hit.member.as_deref().and_then(joined);
            let mut member_paths: Vec<String> = hit.members.iter().filter_map(|m| joined(m)).collect();
            if p.sensitive || p.locked {
                (member_path, member_paths) = (None, Vec::new());
                if let Some(facts) = hit.facts.as_mut() {
                    facts.cover = None;
                }
            }
            Some(PrivacyHit { hit, collection_shown, collection_leaf, member_path, member_paths, sensitive: p.sensitive, locked: p.locked })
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
    /// The last part of that folder (#1070 A3: a second location, so `<field>_leaf`).
    pub archived_from_leaf: Option<String>,
    pub sensitive_from: Option<String>,
    pub sensitive_from_leaf: Option<String>,
    pub lock_owner: Option<String>,
    pub unlocked_secs: Option<u64>,
}

/// The last part of a folder, as the screen names it (the text itself when it is no place).
fn folder_leaf(text: &str) -> String {
    ing::place::Place::folder_text(text).map(|p| p.leaf).unwrap_or_else(|| text.to_string())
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
        archived_from_leaf: p.archived_from.as_deref().map(folder_leaf),
        sensitive_from: p.sensitive_from.clone(),
        sensitive_from_leaf: p.sensitive_from.as_deref().map(folder_leaf),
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

// ---------------------------------------------------------------- locking and unlocking as rows (#1048 3b)
//
// Setting and removing a lock are command rows (`collection.lock.set`, `collection.lock.remove`), the closed exempt group "password-bearing": no history step
// (undo would hand back a lock's hash), no tool of their own. The password still never reaches the bus: the page gives it to a Tauri command (`collection_lock_prepare`,
// `collection_lock_remove_prepare`) that checks it, and answers a ONE-USE TOKEN (32 random hex digits, good for a minute, for that collection and that one change; for a
// lock it holds the new hash, which the row writes). The row's message carries the token and the path, nothing typed. An agent has no password, so it holds no token and the
// row refuses it.

/// The row that sets a lock: `{path, token}`.
pub const LOCK_SET: &str = "collection.lock.set";
/// The row that takes a lock off: `{path, token}`.
pub const LOCK_REMOVE: &str = "collection.lock.remove";

/// How long a token lasts.
const TOKEN_LIFE: Duration = Duration::from_secs(60);

enum Grant {
    Set { hash: String },
    Remove,
}

struct Token {
    id: String,
    path: String,
    grant: Grant,
    state: PrivacyState,
    expires: Instant,
}

static TOKENS: Mutex<Vec<Token>> = Mutex::new(Vec::new());

fn issue(path: &str, grant: Grant, state: &PrivacyState) -> Result<String, String> {
    let id = ing::password::random_token()?;
    let now = Instant::now();
    let mut v = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
    v.retain(|t| t.expires > now);
    v.push(Token { id: id.clone(), path: ing::pathkey::canon(path), grant, state: state.clone(), expires: now + TOKEN_LIFE });
    Ok(id)
}

/// Spend the token the message carries: gone whether or not it fits, so a wrong guess cannot be retried. Fits only for this collection, this kind of change and a minute.
fn take(msg: &storylight_bus::Message, set: bool) -> Result<(String, Grant, PrivacyState), String> {
    const REFUSED: &str = "That lock step has expired or was not asked for. Do it again from the collection's Privacy settings.";
    let path = msg.payload.get("path").and_then(|v| v.as_str()).filter(|p| !p.trim().is_empty()).ok_or("path is required (the collection's folder)")?;
    let id = msg.payload.get("token").and_then(|v| v.as_str()).ok_or(REFUSED)?;
    let mut v = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
    v.retain(|t| t.expires > Instant::now() || t.id == id); // an unspent token does not outlive its minute (the one asked for is judged below)
    let at = v.iter().position(|t| t.id == id).ok_or(REFUSED)?;
    let t = v.remove(at);
    let fits = t.expires > Instant::now() && t.path == ing::pathkey::canon(path) && matches!((&t.grant, set), (Grant::Set { .. }, true) | (Grant::Remove, false));
    if fits {
        Ok((path.to_string(), t.grant, t.state))
    } else {
        Err(REFUSED.into())
    }
}

/// Check what a lock needs (switched on, a password, typed twice the same), hash it, and answer the one-use token for `collection.lock.set`. Runs in the page's own command, off the bus.
#[tauri::command(async)]
pub fn collection_lock_prepare(cat: tauri::State<'_, CatalogState>, state: tauri::State<'_, PrivacyState>, path: String, password: String, again: String) -> Result<String, String> {
    prepare_lock(&cat.0, &state, &path, &password, &again)
}

/// [`collection_lock_prepare`] on a catalog handle.
fn prepare_lock(cat: &storylight_catalog::Catalog, state: &PrivacyState, path: &str, password: &str, again: &str) -> Result<String, String> {
    if !cat.settings().allow_locked {
        return Err("Locked is switched off in Settings > Organize > Privacy.".into());
    }
    if let Some((owner, _)) = cat.collection_lock(path).map_err(err)? {
        return Err(if ing::pathkey::canon(&owner).eq_ignore_ascii_case(&ing::pathkey::canon(path)) {
            "This collection is already locked. Take the lock off first.".to_string()
        } else {
            format!("This collection is locked through {}.", ing::pathkey::display_name(&owner))
        });
    }
    if password.is_empty() {
        return Err("Type a password.".into());
    }
    if password != again {
        return Err("The two passwords are not the same.".into());
    }
    let hash = ing::password::hash(password)?;
    issue(path, Grant::Set { hash }, state)
}

/// Check the password of the lock on `path` and answer the one-use token for `collection.lock.remove`.
#[tauri::command(async)]
pub fn collection_lock_remove_prepare(cat: tauri::State<'_, CatalogState>, state: tauri::State<'_, PrivacyState>, path: String, password: String) -> Result<String, String> {
    prepare_remove(&cat.0, &state, &path, &password)
}

/// [`collection_lock_remove_prepare`] on a catalog handle. A collection with no lock gets no token: there is nothing to take off, and a token no password was checked for would
/// take off a lock set meanwhile.
fn prepare_remove(cat: &storylight_catalog::Catalog, state: &PrivacyState, path: &str, password: &str) -> Result<String, String> {
    let Some((owner, hash)) = cat.collection_lock(path).map_err(err)? else {
        return Err("This collection is not locked.".into());
    };
    check_password(password, &hash)?;
    if !ing::pathkey::canon(&owner).eq_ignore_ascii_case(&ing::pathkey::canon(path)) {
        return Err(format!("This collection is locked through {}. Unlock the lock there.", ing::pathkey::display_name(&owner)));
    }
    issue(path, Grant::Remove, state)
}

/// `collection.lock.set`: write the hash the token holds; the collection opens for the unlock window at once (the person is in it). One catalog write, on the lane.
pub fn lock_set_run(cat: &storylight_catalog::Catalog, msg: &storylight_bus::Message) -> Result<serde_json::Value, String> {
    let (path, grant, state) = take(msg, true)?;
    let Grant::Set { hash } = grant else { return Err("not a lock step".into()) };
    cat.set_collection_lock(&path, Some(&hash)).map_err(err)?;
    let p = cat.collection_privacy(&path).map_err(err)?;
    if let Some(owner) = &p.lock_owner {
        state.unlock(owner, cat.settings().unlock_minutes, Instant::now());
    }
    changed_in(cat, &state, &path)
}

/// `collection.lock.remove`: take the lock off (the token says its password was right) and shut the window.
pub fn lock_remove_run(cat: &storylight_catalog::Catalog, msg: &storylight_bus::Message) -> Result<serde_json::Value, String> {
    let (path, _grant, state) = take(msg, false)?;
    let Some((owner, _)) = cat.collection_lock(&path).map_err(err)? else {
        return changed_in(cat, &state, &path);
    };
    cat.set_collection_lock(&path, None).map_err(err)?;
    state.relock(&owner);
    changed_in(cat, &state, &path)
}

/// [`changed`] for a catalog handle, answered as the JSON a row returns.
fn changed_in(cat: &storylight_catalog::Catalog, state: &PrivacyState, path: &str) -> Result<serde_json::Value, String> {
    let p = cat.collection_privacy(path).map_err(err)?;
    let i = info(&p, state, Instant::now());
    announce(path, &i);
    serde_json::to_value(&i).map_err(err)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_catalog(name: &str) -> (storylight_catalog::Catalog, String) {
        let d = std::env::temp_dir().join(format!("sl-priv-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Secret")).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let path = ing::pathkey::canon_keep_case(&d.join("Secret").to_string_lossy());
        cat.collection_add(&path, "Secret", "registered").unwrap();
        (cat, path)
    }

    fn msg(topic: &str, path: &str, token: Option<&str>) -> storylight_bus::Message {
        let mut p = serde_json::json!({ "path": path });
        if let Some(t) = token {
            p["token"] = serde_json::json!(t);
        }
        storylight_bus::Message::backend(topic, p)
    }

    /// #1048 3b: the lock rows are command rows, no history step and no tool of their own; their messages carry a token and a path.
    #[test]
    fn the_lock_rows_are_rows_with_no_history_step_and_no_tool() {
        for id in [LOCK_SET, LOCK_REMOVE] {
            let spec = crate::commands::list::find(id).unwrap_or_else(|| panic!("{id} is a row"));
            assert_eq!(spec.effects.undo, crate::commands::Undo::Not, "{id}: undo would hand back a lock's hash");
            assert!(spec.mcp.is_none(), "{id}: an agent has no password, so no tool");
            assert!(spec.params.contains("token") && !spec.params.contains("password"), "{id}: the token, never the password");
        }
    }

    /// A token sets the lock once: the hash it holds is stored, the collection opens for the unlock window, and the token is spent.
    #[test]
    fn a_token_sets_a_lock_once_and_opens_the_window() {
        let (cat, path) = scratch_catalog("set");
        let state = PrivacyState::default();
        let hash = ing::password::hash_with("pw", 1000).unwrap();
        let tok = issue(&path, Grant::Set { hash: hash.clone() }, &state).unwrap();
        let out = lock_set_run(&cat, &msg(LOCK_SET, &path, Some(&tok))).unwrap();
        assert_eq!(out["locked"], true, "{out}");
        assert_eq!(cat.collection_lock(&path).unwrap().unwrap().1, hash);
        assert!(state.remaining(&path, Instant::now()).is_some(), "open for the unlock window");
        let again = lock_set_run(&cat, &msg(LOCK_SET, &path, Some(&tok))).unwrap_err();
        assert!(again.contains("expired or was not asked for"), "{again}");
    }

    /// No token, a made-up one, one for another collection or another kind of change: refused, and a token that was tried is spent.
    #[test]
    fn a_lock_row_without_its_own_token_is_refused() {
        let (cat, path) = scratch_catalog("refuse");
        let state = PrivacyState::default();
        let hash = ing::password::hash_with("pw", 1000).unwrap();
        assert!(lock_set_run(&cat, &msg(LOCK_SET, &path, None)).is_err(), "no token");
        assert!(lock_set_run(&cat, &msg(LOCK_SET, &path, Some("0123456789abcdef0123456789abcdef"))).is_err(), "a made-up token");
        let other = issue("c:/elsewhere", Grant::Set { hash: hash.clone() }, &state).unwrap();
        assert!(lock_set_run(&cat, &msg(LOCK_SET, &path, Some(&other))).is_err(), "a token for another collection");
        let remove_kind = issue(&path, Grant::Remove, &state).unwrap();
        assert!(lock_set_run(&cat, &msg(LOCK_SET, &path, Some(&remove_kind))).is_err(), "a token for taking a lock off does not set one");
        assert!(lock_remove_run(&cat, &msg(LOCK_REMOVE, &path, Some(&remove_kind))).is_err(), "and it was spent by the wrong try");
        assert!(cat.collection_lock(&path).unwrap().is_none(), "nothing was locked");
        let late = issue(&path, Grant::Set { hash }, &state).unwrap();
        TOKENS.lock().unwrap().iter_mut().find(|t| t.id == late).unwrap().expires = Instant::now() - Duration::from_secs(1);
        assert!(lock_set_run(&cat, &msg(LOCK_SET, &path, Some(&late))).is_err(), "an expired token");
        assert!(cat.collection_lock(&path).unwrap().is_none());
    }

    /// #1048 3b follow-up (FPA 4182): no Remove token without a lock; no new password over a collection that already owns a lock; an expired token is pruned when any token is taken.
    #[test]
    fn prepare_issues_no_remove_token_without_a_lock_and_no_lock_over_a_lock() {
        let (cat, path) = scratch_catalog("prepare");
        let st = PrivacyState::default();
        let mut s = cat.settings();
        s.allow_locked = true;
        cat.save_settings(&s).unwrap();
        let before = TOKENS.lock().unwrap().len();
        assert_eq!(prepare_remove(&cat, &st, &path, "pw").unwrap_err(), "This collection is not locked.");
        assert_eq!(TOKENS.lock().unwrap().len(), before, "no token was issued");
        let tok = prepare_lock(&cat, &st, &path, "pw", "pw").unwrap();
        lock_set_run(&cat, &msg(LOCK_SET, &path, Some(&tok))).unwrap();
        let again = prepare_lock(&cat, &st, &path, "other", "other").unwrap_err();
        assert_eq!(again, "This collection is already locked. Take the lock off first.");
        assert!(prepare_remove(&cat, &st, &path, "wrong").is_err(), "the password is still checked");
        let rm = prepare_remove(&cat, &st, &path, "pw").unwrap();
        lock_remove_run(&cat, &msg(LOCK_REMOVE, &path, Some(&rm))).unwrap();
        assert!(cat.collection_lock(&path).unwrap().is_none());
    }

    /// Taking one token prunes the other tokens whose minute has passed.
    #[test]
    fn taking_a_token_prunes_the_expired_ones() {
        let state = PrivacyState::default();
        let old = issue("c:/prune/a", Grant::Remove, &state).unwrap();
        let fresh = issue("c:/prune/b", Grant::Remove, &state).unwrap();
        TOKENS.lock().unwrap().iter_mut().find(|t| t.id == old).unwrap().expires = Instant::now() - Duration::from_secs(1);
        let _ = take(&msg(LOCK_REMOVE, "c:/prune/b", Some(&fresh)), false);
        assert!(!TOKENS.lock().unwrap().iter().any(|t| t.id == old), "the expired one is gone");
    }

    /// A remove token takes the lock off and shuts the window; a collection that has no lock answers its privacy as it is.
    #[test]
    fn a_remove_token_takes_the_lock_off() {
        let (cat, path) = scratch_catalog("remove");
        let state = PrivacyState::default();
        cat.set_collection_lock(&path, Some(&ing::password::hash_with("pw", 1000).unwrap())).unwrap();
        state.unlock(&path, 10, Instant::now());
        let tok = issue(&path, Grant::Remove, &state).unwrap();
        let out = lock_remove_run(&cat, &msg(LOCK_REMOVE, &path, Some(&tok))).unwrap();
        assert_eq!(out["locked"], false, "{out}");
        assert!(cat.collection_lock(&path).unwrap().is_none());
        assert!(state.remaining(&path, Instant::now()).is_none(), "the window is shut");
        let tok = issue(&path, Grant::Remove, &state).unwrap();
        assert_eq!(lock_remove_run(&cat, &msg(LOCK_REMOVE, &path, Some(&tok))).unwrap()["locked"], false, "no lock: nothing to do, no error");
    }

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
        assert_eq!(top_of_set("library", &paths, &privs, &HashSet::new()), vec![true, false, false, false, false], "the Library lists a; a/c is inside it");
        assert_eq!(top_of_set("sensitive", &paths, &privs, &HashSet::new()), vec![false, true, false, false, false], "a/b is a row of Sensitive though a is not");
        assert_eq!(top_of_set("archived", &paths, &privs, &HashSet::new()), vec![false, false, false, true, true]);
        // a whole Archived folder lists once
        let nest: Vec<String> = ["c:/x", "c:/x/y"].iter().map(|s| s.to_string()).collect();
        assert_eq!(top_of_set("archived", &nest, &[p(true, false), p(true, false)], &HashSet::new()), vec![true, false]);
    }

    #[test]
    fn a_library_folder_lists_only_its_plain_children_and_the_sensitive_set_lists_the_sensitive_one() {
        let paths: Vec<String> = ["c:/trip", "c:/trip/day1", "c:/trip/private", "c:/trip/old"].iter().map(|s| s.to_string()).collect();
        let privs = vec![p(false, false), p(false, false), p(false, true), p(true, false)];
        let shown: Vec<&str> = (1..4).filter(|&i| child_listed_with(&privs[0], &privs[i])).map(|i| paths[i].as_str()).collect();
        assert_eq!(shown, vec!["c:/trip/day1"], "only the plain child shows under the Library folder");
        assert_eq!(top_of_set("sensitive", &paths, &privs, &HashSet::new()), vec![false, false, true, false], "the Sensitive set lists the child");
        assert_eq!(top_of_set("archived", &paths, &privs, &HashSet::new()), vec![false, false, false, true]);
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
            member: (kind == SearchKind::Stack).then(|| "a.cr3".to_string()),
            members: if kind == SearchKind::Stack { vec!["a.cr3".to_string(), "b.cr3".to_string()] } else { Vec::new() },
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
        // #1186: no picture's path leaves for a Sensitive or Locked hit, open lock or not, a stack's or a collection's
        for h in open.iter().filter(|h| h.sensitive || h.locked) {
            assert!(h.member_path.is_none() && h.member_paths.is_empty() && h.hit.facts.as_ref().is_some_and(|f| f.cover.is_none()), "{}", h.hit.name);
        }
        assert_eq!(open.iter().filter(|h| h.sensitive || h.locked).count(), 4);
        let plain = filter_hits(vec![hit(SearchKind::Stack, "plain stack", "c:/plain")], &privs, &st, t0);
        assert_eq!(plain[0].member_paths, ["c:/plain/a.cr3", "c:/plain/b.cr3"]);
        assert!(serde_json::to_value(&plain[0]).unwrap().get("members").is_none(), "names are not sent beside the paths");
        let json = serde_json::to_value(&shut[1]).unwrap();
        assert_eq!(json["sensitive"], true);
        assert_eq!(json["name"], "beach.cr3", "the hit's own fields stay flat");
        assert!(json.get("member_path").is_some(), "a hit carries member_path (null unless a stack hit)");
        assert!(json["collection_leaf"].is_string() && json["collection_shown"].is_string(), "a hit says its collection folder's shown form and leaf (Tech Lead 4610)");
    }

    #[test]
    fn a_locked_tile_has_no_cover_until_it_is_open() {
        let c = lib::Collection { path: "c:/a".into(), shown: "c:/a".into(), leaf: "a".into(), name: "a".into(), count: 3, total_bytes: 9, start: String::new(), end: String::new(), present: true, offline: false, cover: Some("c:/a/1.jpg".into()), unread: false };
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
