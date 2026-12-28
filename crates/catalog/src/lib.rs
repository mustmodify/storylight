//! Storylight catalog — the app's persistent state, in one WAL-mode SQLite
//! database (`%APPDATA%\Storylight\catalog.slcat`).
//!
//! Replaces the JSON ingest ledger, which was parsed and pretty-rewritten in
//! full on every keystroke and silently zeroed itself on any parse error. WAL
//! gives crash-safe single-row writes and readers that never block the writer
//! (the anti-Lightroom-lock-file property).
//!
//! Shared record types (`ImportRecord`, `GroupingStack`, `Settings`) stay
//! defined in `storylight-ingest`; this crate stores and retrieves them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use storylight_ingest as ing;

pub mod backup;
mod search;
pub mod privacy;
pub mod statuses;
pub mod receipts;
use statuses::NEW_IMPORT_STATUS;
pub use statuses::{CollectionStatus, StatusEdit, STATUS_COLORS, STATUS_NAME_MAX};
mod carry;
mod missing;
mod sync;
mod media_resources;
pub use media_resources::{is_read_only_in, media_resource_of, media_resources, refuse_read_only_write, validate_folders, library_walk_rules, walk_rules_for, WalkRules};

/// The folder list, kept in a file beside the catalog for a rebuild.
const BREADCRUMB: &str = "media-resources.json";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[derive(Default)]
struct Breadcrumb {
    folders: Vec<ing::MediaResource>,
    import_destination: String,
}

/// The setting "Apply lens corrections to new photos" (#688), true when it was never saved.
fn lens_default(conn: &Connection) -> bool {
    conn.query_row("SELECT value FROM settings WHERE key='app'", [], |r| r.get::<_, String>(0))
        .optional()
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<ing::Settings>(&s).ok())
        .map_or(true, |s| s.lens_correction_default)
}

/// The edit to store (#688): the first time a photo gets an edit, the lens-correction setting is written into it
/// as the photo's own choice (`lens_correction`), so a later change of the setting leaves the photo as it was. With
/// `carry` (a whole edit replaced by a caller that does not know the field, the Develop screen's save) the photo's
/// stored choice is kept when the new edit names none. Anything that is not a JSON object is stored as it came.
fn lens_snapshot(existing: Option<&str>, new_json: &str, setting: bool, carry: bool) -> String {
    use serde_json::Value;
    let Ok(Value::Object(mut new)) = serde_json::from_str::<Value>(new_json) else {
        return new_json.to_string();
    };
    if new.get("lens_correction").is_some_and(|v| !v.is_null()) {
        return new_json.to_string();
    }
    let kept = existing
        .and_then(|e| serde_json::from_str::<Value>(e).ok())
        .and_then(|e| e.get("lens_correction").filter(|v| !v.is_null()).cloned());
    let value = match (carry, kept) {
        (true, Some(v)) => v,
        _ if existing.is_none() => Value::Bool(setting),
        _ => return new_json.to_string(),
    };
    new.insert("lens_correction".into(), value);
    serde_json::to_string(&Value::Object(new)).unwrap_or_else(|_| new_json.to_string())
}
pub use sync::SyncReport;
pub mod change_key;
mod move_stacks;
pub use move_stacks::{Arrangement, PlacedStack};
pub mod ops;
mod remove;
pub use remove::{Removed, RemovedListed, RemovedPhoto, RemovedRow};
pub mod timing;
pub mod writer;
pub mod xmp;

pub use change_key::ChangeKey;
pub use carry::{CarriedRun, CarryItem, CarryPlan, CarryStack, Develop, MovedBack, Personal};
pub use ops::{Conflict, Fact, FlagChange, Op, StackKinds, StackName, PrevMsg, TagEdit, MAX_HAND_SCORE};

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
        mk(1, "red", "Red"),
        mk(2, "yellow", "Yellow"),
        mk(3, "green", "Green"),
        mk(4, "blue", "Blue"),
        mk(5, "purple", "Purple"),
    ]
}

/// The slot of a colour label by Lightroom's word for it (Red=1 ... Purple=5), whatever the case.
pub fn color_word_slot(word: &str) -> Option<u8> {
    ["red", "yellow", "green", "blue", "purple"].iter().position(|w| w.eq_ignore_ascii_case(word.trim())).map(|i| i as u8 + 1)
}

/// The most characters a colour label's name may have (#665).
pub const LABEL_NAME_MAX: usize = 40;

/// The catalog's folder: `%APPDATA%\Storylight`. Under a test it is a temp folder of the test's own (#1053 part 2), so a test that reaches the default catalog opens
/// a scratch one, never the person's.
pub fn appdata_dir() -> PathBuf {
    storylight_ingest::localdata::roaming_dir().join("Storylight")
}

/// The person's own catalog folder even under a test: for `Catalog::open_default_real` alone.
fn real_appdata_dir() -> PathBuf {
    storylight_ingest::localdata::roaming_dir_for_real_catalog().join("Storylight")
}

/// How deep a library walk goes below its start folder.
const WALK_MAX_DEPTH: usize = 16;

pub fn catalog_path() -> PathBuf {
    appdata_dir().join("catalog.slcat")
}

/// Every table carries `created_at` and `updated_at` in unix **seconds**,
/// stamped by the database itself — any write touches `updated_at`, with no
/// exceptions (`schema::v5_timestamps`).
///
/// `photos` and `develop_edits` also carry **`edited_at`**: `REAL` unix
/// seconds with a fractional part, bumped only when a *content* column
/// changes. That is the version token the XMP sidecar drain compares — see
/// `schema::v6_edited_at` for why the two jobs need two columns.
const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta      (key TEXT PRIMARY KEY, value TEXT NOT NULL,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS settings  (key TEXT PRIMARY KEY, value TEXT NOT NULL,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS collections (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE COLLATE NOCASE,
  name TEXT NOT NULL,
  source TEXT NOT NULL DEFAULT 'registered' CHECK (source IN ('import','registered')),
  cover_path TEXT,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS labels (
  slot INTEGER PRIMARY KEY CHECK (slot BETWEEN 1 AND 8),
  color TEXT NOT NULL,
  name TEXT NOT NULL,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS photos (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE COLLATE NOCASE,
  collection_id INTEGER REFERENCES collections(id) ON DELETE SET NULL,
  filename TEXT NOT NULL,
  mtime INTEGER, size INTEGER,
  -- EXIF capture time in unix seconds, read by the Load pass. NULL until an
  -- image has been loaded (falls back to mtime for ordering/date display).
  captured_at INTEGER,
  flag INTEGER NOT NULL DEFAULT 0 CHECK (flag IN (-1,0,1,2)),
  label_slot INTEGER REFERENCES labels(slot) ON DELETE SET NULL,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
  edited_at REAL NOT NULL DEFAULT (unixepoch('subsec')),
  xmp_dirty INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS idx_photos_collection ON photos(collection_id);
CREATE TABLE IF NOT EXISTS imports (key TEXT PRIMARY KEY, destination TEXT NOT NULL,
  imported_at TEXT NOT NULL, file_count INTEGER NOT NULL, verified INTEGER NOT NULL,
  content_hash TEXT NOT NULL, copies TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS names (scope TEXT NOT NULL CHECK (scope IN ('event','grouping')),
  key TEXT NOT NULL, name TEXT NOT NULL,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
  PRIMARY KEY (scope, key));
CREATE TABLE IF NOT EXISTS merges (id INTEGER PRIMARY KEY, scope TEXT NOT NULL, keys TEXT NOT NULL,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS splits (scope TEXT NOT NULL, key TEXT NOT NULL, filename TEXT NOT NULL,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
  PRIMARY KEY (scope, key, filename));
CREATE TABLE IF NOT EXISTS piles (id INTEGER PRIMARY KEY,
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  name TEXT,
  -- 1 = a draft (the clustering algorithm's suggestion: persisted so a
  -- collection isn't re-clustered on every open, but disposable — a re-cluster
  -- may replace it). 0 = kept (user-curated: named, merged, split, or carved;
  -- never overwritten by clustering).
  draft INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS pile_members (pile_id INTEGER NOT NULL REFERENCES piles(id) ON DELETE CASCADE,
  filename TEXT NOT NULL,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
  PRIMARY KEY (pile_id, filename));
CREATE TABLE IF NOT EXISTS recents (kind TEXT NOT NULL CHECK (kind IN ('collection','photo')),
  path TEXT NOT NULL COLLATE NOCASE, viewed_at INTEGER NOT NULL,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
  PRIMARY KEY (kind, path));
CREATE TABLE IF NOT EXISTS develop_edits (
  path TEXT PRIMARY KEY COLLATE NOCASE,
  params TEXT NOT NULL,
  params_version INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
  edited_at REAL NOT NULL DEFAULT (unixepoch('subsec')),
  xmp_dirty INTEGER NOT NULL DEFAULT 1);
"#;

/// What a [`Catalog::search`] hit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchKind {
    Collection,
    Stack,
    Photo,
}

/// How many of a stack's photos a search hit names for its picture.
pub const HIT_MEMBERS: usize = 4;

/// One hit of [`Catalog::search`]: `name` is what matched (a collection or stack
/// name, or a filename); `path` is the photo's path, or the collection's for the
/// other two; `collection` is always the collection to open.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SearchHit {
    pub kind: SearchKind,
    pub name: String,
    pub path: String,
    pub collection: String,
    /// For a stack: the filename of its first frame, which opens it. None otherwise.
    pub member: Option<String>,
    /// For a stack: the filenames its palette square is drawn from (#1186), at most [`HIT_MEMBERS`], in stack order with any DNG last. Empty
    /// otherwise. Not serialized: the app sends paths, and none from a Sensitive or Locked collection.
    #[serde(skip)]
    pub members: Vec<String>,
    /// Found by a loose (typo) match, not an exact one (#697).
    pub fuzzy: bool,
    /// What its palette tile shows (#754, #943), read in the same query, so there is no call per tile: a collection's cover, first
    /// date and counts; a stack's first frame, that frame's date and its member count; a photo's own picture and date (one photo).
    pub facts: Option<CollectionHitFacts>,
}

/// A collection hit's tile facts: its cover (the chosen one, else its first photo), the capture time of its earliest photo,
/// and how many photos and stacks it holds (both 0 for a collection never opened: nothing is catalogued in it yet).
#[derive(Debug, Clone, serde::Serialize)]
pub struct CollectionHitFacts {
    pub cover: Option<String>,
    pub first_at: Option<i64>,
    pub photos: i64,
    pub stacks: i64,
}

/// One stack, resolved for display: members as both bare filenames and
/// absolute paths.
#[derive(Debug, Clone, serde::Serialize)]
pub struct StackDetail {
    pub id: i64,
    /// The stable public id — what a caller outside this catalog should use.
    pub uuid: String,
    pub name: Option<String>,
    pub collection_name: String,
    pub files: Vec<String>,
    pub paths: Vec<String>,
}

/// A stack as stored, for reading a collection back without re-clustering.
#[derive(Debug, Clone, serde::Serialize)]
pub struct StoredStack {
    /// The stable public id — the handle `update_stack_images` addresses.
    pub uuid: String,
    pub name: Option<String>,
    /// True for a clustering suggestion (disposable), false for a kept stack.
    pub draft: bool,
    /// Member filenames (bare, relative to the collection folder).
    pub files: Vec<String>,
}

/// A draft stack to persist (from a clustering pass).
#[derive(Debug, Clone)]
pub struct NewDraftStack {
    pub name: Option<String>,
    pub files: Vec<String>,
}

/// Draft stacks to join into one (#1031): the stacks as the caller saw them (uuid and files, in the caller's order of the earlier stack first) and the files of the
/// joined stack in capture order. The first stack's uuid survives.
#[derive(Debug, Clone)]
pub struct DraftMerge {
    pub stacks: Vec<(String, Vec<String>)>,
    pub files: Vec<String>,
}

/// One image's stored metadata, for showing a collection without a fresh pass.
#[derive(Debug, Clone, serde::Serialize)]
pub struct StoredImage {
    /// Canonical (lowercased, forward-slashed) path.
    pub path: String,
    pub filename: String,
    /// EXIF capture time, unix seconds — `None` until the Load pass has run.
    pub captured_at: Option<i64>,
    /// The file's mtime, unix seconds, as the last scan saw it — what thumbnails
    /// are versioned by. `None` until a scan has noted it.
    pub mtime: Option<i64>,
}

/// What the Load pass writes for one image.
#[derive(Debug, Clone)]
pub struct LoadedImage {
    pub path: String,
    pub captured_at: Option<i64>,
}

/// What the EXIF pass writes for one image (v10). `model` and `captured_at` are
/// the hot columns; `exif_json` is the full serialized `ExifFacts` blob. All
/// non-content — writing them never touches `edited_at` or the sidecar.
#[derive(Debug, Clone)]
pub struct ExifRow {
    pub path: String,
    pub model: Option<String>,
    pub exif_json: Option<String>,
    pub captured_at: Option<i64>,
    /// Display-oriented dimensions (v12); `height > width` = portrait.
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// The row an HDR merge's mosaic is kept in (schema v17): see `Catalog::hdr_mosaic_get`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HdrMosaicRow {
    /// What never changes after the merge, as text.
    pub meta: String,
    /// The regions and the user's choices, as text: what an edit changes.
    pub regions: String,
    /// The tile of every working pixel, u16 little endian.
    pub label: Vec<u8>,
}

/// An AI mask's raster (schema v18): see `Catalog::mask_raster_get`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskRasterRow {
    pub w: u32,
    pub h: u32,
    /// One byte per pixel, row by row, over the EXIF-oriented picture.
    pub alpha: Vec<u8>,
    /// What made it, as text.
    pub source: String,
}

/// One photo's catalog row, minus its edits ([`Catalog::photo_record`]).
#[derive(Debug, Clone, PartialEq)]
pub struct PhotoRecord {
    pub flag: i8,
    pub label: Option<String>,
    pub captured_at: Option<i64>,
    /// The `photos.exif` JSON blob (camera facts), as stored.
    pub exif_json: Option<String>,
    /// The `photos.stats` JSON blob (the image-stats pass's develop-state
    /// measures), as stored.
    pub stats_json: Option<String>,
    pub decode_error: Option<String>,
}

/// What the image-stats pass writes for one image (v11): the develop-state
/// analysis JSON blob. Non-content, like ExifRow.
#[derive(Debug, Clone)]
pub struct StatsRow {
    pub path: String,
    pub stats_json: String,
}

/// The meta key a folder's sidecar seed leaves its signature under (`seed_signature`).
const SEED_GATE_PREFIX: &str = "sidecar_seed:";

/// What a seed from sidecars changed ([`Catalog::seed_dir_from_sidecars`]).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Seeded {
    /// Rows whose flag or label a sidecar changed.
    pub rows: usize,
    /// Develop edits a sidecar replaced.
    pub edits: usize,
    /// The flags among those rows that really changed value, for the `photo.flag.changed` fact.
    pub flag_changes: Vec<FlagChange>,
    /// The id the seed put in the history guard of each of those flags (`sidecar-<uuid>`), the
    /// `by` of that fact.
    pub by: String,
    /// Sidecars it read and parsed. 0 when the folder's sidecars and rows were as the last seed left them (#94).
    pub parsed: usize,
}

impl Seeded {
    /// (rows, edits).
    pub fn counts(&self) -> (usize, usize) {
        (self.rows, self.edits)
    }
}

/// Who is behind a change — part of the context most mutations carry (alongside
/// the collection and a [`SeqId`]). Its oldest job is the polarity behind the
/// `draft` flag: only the `Algorithm` makes drafts (disposable on re-cluster);
/// everything else is a real, kept stack. `Assistant` is an MCP write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Actor {
    User,
    Algorithm,
    Import,
    Assistant,
}

impl Actor {
    fn draft(self) -> i64 {
        matches!(self, Actor::Algorithm) as i64
    }
}

/// A correlation id for a chain of related commands/tasks — a **v4 GUID**, the
/// same id shape the catalog already uses for collections and stacks. **In-memory
/// only** (design §5 — a sequence can't be trusted across a restart, so it is
/// never persisted); the fan-out/completion and cancellation layers (§5/§6) key
/// on it. A GUID rather than a counter because minting is **async and
/// unco-ordinated** — many sources, no shared atomic — and an id that recurs
/// across runs (a counter restarting at 1) would be ambiguous the moment one is
/// logged. Minted fresh whenever a mutation is not already part of a sequence, so
/// every change is attributable to one (see [`SeqId::or_new`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SeqId(uuid::Uuid);

impl SeqId {
    /// A fresh, globally-unique sequence id.
    pub fn next() -> Self {
        SeqId(uuid::Uuid::new_v4())
    }

    /// Parse a sequence id a caller handed back (e.g. an MCP `sequence_id`) so
    /// related changes chain onto the same sequence. `None` if it isn't a GUID.
    pub fn parse(s: &str) -> Option<SeqId> {
        uuid::Uuid::parse_str(s).ok().map(SeqId)
    }

    /// Reuse a chain's id, or mint one when a call arrives without a sequence —
    /// the rule that "any method that might chain and isn't handed a sequence id
    /// creates one" (README / task-system §5). Chain **roots** call
    /// `or_new(None)`; links pass the sequence they were given.
    pub fn or_new(seq: Option<SeqId>) -> Self {
        seq.unwrap_or_else(SeqId::next)
    }
}

impl std::fmt::Display for SeqId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What a loose photo's file name is marked with in its own name's key (`names`, scope `grouping`): Windows allows `*` in no file name (#1162).
pub const LOOSE: char = '*';

/// The key a single photo's own name is stored under: `<collection dir>|*<file>`.
pub(crate) fn own_name_key(dir: &str, file: &str) -> String {
    format!("{}|{LOOSE}{file}", pathkey::canon(dir))
}

/// How many undoable changes each history scope keeps (newest win). Not a JW
/// decision — a bound so the table cannot grow forever; raise it freely.
pub const HISTORY_CAP: i64 = 500;

/// One undoable change, as a receiver records it (schema v13).
#[derive(Debug, Clone)]
pub struct NewHistory {
    /// `library`, or later `image:<canonical path>` for Develop.
    pub scope: String,
    /// The id of the request message that made the change.
    pub msg_id: String,
    /// The command that made it (`photo.flag.set`); filtering and display only.
    pub topic: String,
    /// `user`, `assistant`, … (see [`Actor`]).
    pub actor: String,
    /// A short human summary: "Pick 3 frames".
    pub label: String,
    /// The change, and the change that reverses it ([`Op`] as JSON).
    pub op: String,
    pub inverse: String,
    /// JSON `[PrevMsg]`: per target, the message that last changed it before
    /// this one, so an undo can put those ids back.
    pub prev: String,
}

/// One stack's full state, as an undo record keeps it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StackSnap {
    pub uuid: String,
    pub name: Option<String>,
    pub draft: bool,
    pub files: Vec<String>,
}

/// What a photo's own history scope begins with; the rest is the photo's canonical path.
pub const PHOTO_SCOPE: &str = "image:";

const HISTORY_SELECT: &str = "SELECT id, scope, msg_id, topic, actor, label, op, inverse, prev, undone, created_at FROM history";

/// The library's steps that changed the edit of the photo `key` names, newest first.
fn library_develop_steps(conn: &rusqlite::Connection, key: &ChangeKey) -> Result<Vec<HistoryEntry>> {
    // only rows that name the photo are read out and parsed: a run over a whole shoot is a big row
    let named = serde_json::to_string(key.as_str())?;
    let mut st = conn.prepare(&format!("{HISTORY_SELECT} WHERE scope='library' AND instr(prev, ?1) > 0 ORDER BY created_at DESC, id DESC"))?;
    let all = st.query_map([named], HistoryEntry::from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(all.into_iter().filter(|e| e.prev.iter().any(|p| p.key == *key && p.field == ops::DEVELOP)).collect())
}

/// A recorded history entry.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HistoryEntry {
    pub id: i64,
    pub scope: String,
    pub msg_id: String,
    pub topic: String,
    pub actor: String,
    pub label: String,
    pub op: Op,
    #[serde(skip)]
    pub inverse: Op,
    #[serde(skip)]
    pub prev: Vec<PrevMsg>,
    pub undone: bool,
    pub created_at: f64,
}

/// A JSON column, parsed.
fn json_col<T: serde::de::DeserializeOwned>(r: &rusqlite::Row, i: usize) -> rusqlite::Result<T> {
    let text: String = r.get(i)?;
    serde_json::from_str(&text)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e)))
}

impl HistoryEntry {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<HistoryEntry> {
        Ok(HistoryEntry {
            id: r.get(0)?,
            scope: r.get(1)?,
            msg_id: r.get(2)?,
            topic: r.get(3)?,
            actor: r.get(4)?,
            label: r.get(5)?,
            op: json_col(r, 6)?,
            inverse: json_col(r, 7)?,
            prev: json_col(r, 8)?,
            undone: r.get::<_, i64>(9)? != 0,
            created_at: r.get(10)?,
        })
    }
}

pub mod schema;
mod checkpoint;
pub use ing::pathkey;
pub use ing::pathkey::{canon, dir_prefix};


/// How long any connection waits on a lock before giving up (see `busy_timeout`).
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Read connections in the pool. WAL allows many concurrent readers; a handful
/// covers the foreground plus the scan ticker plus in-flight `thumb://` decodes
/// without opening one per query.
const READ_POOL_SIZE: usize = 4;

/// A write transaction with invariant-preserving methods. Handed to a closure
/// by [`Catalog::transaction`]; one operation composes several of these and owns
/// the commit boundary, while the SQL and the stamping stay here in the catalog.
pub struct CatalogTx<'c> {
    tx: rusqlite::Transaction<'c>,
}

impl CatalogTx<'_> {
    /// Set (or clear, with 0) the flag on one photo path, within this
    /// transaction. Canonicalises the path, stamps `edited_at`, and marks the
    /// sidecar dirty — the same invariants as any flag write.
    ///
    /// `actor`/`seq` are the mutation's origin (who, and which chain). They are
    /// **carried, not yet persisted**: there is no per-flag audit column and
    /// sequences are in-memory (§5). The seam exists so the completion/attribution
    /// layer and the `photo.flag.set` bus event can name them without another signature
    /// change; today the caller is what forwards them onto the bus.
    pub fn set_flag(&self, path: &ing::location::File, flag: i8, actor: Actor, seq: SeqId) -> Result<()> {
        let _ = (actor, seq); // origin carried for the event/completion layer; see doc
        let key = path.key();
        let filename = Path::new(&key)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| key.clone());
        let coll = Catalog::collection_for_photo(&self.tx, &key);
        self.tx.execute(
            "INSERT INTO photos(path, collection_id, filename, flag, edited_at, xmp_dirty)
             VALUES(?1, ?2, ?3, ?4, unixepoch('subsec'), 1)
             ON CONFLICT(path) DO UPDATE SET flag=excluded.flag,
               edited_at=max(unixepoch('subsec'), edited_at + 0.001), xmp_dirty=1",
            params![key, coll, filename, flag.clamp(-1, 2)],
        )?;
        Ok(())
    }

    /// The flag currently on one photo (0 when unflagged or unknown).
    pub fn flag_of(&self, path: &ing::location::File) -> Result<i8> {
        Ok(self
            .tx
            .query_row("SELECT flag FROM photos WHERE path=?1", [path.key()], |r| r.get(0))
            .optional()?
            .unwrap_or(0))
    }

    /// The colour label slot on one photo (None when it has none or is unknown).
    pub fn label_of(&self, path: &ing::location::File) -> Result<Option<u8>> {
        Ok(self
            .tx
            .query_row("SELECT label_slot FROM photos WHERE path=?1", [path.key()], |r| r.get::<_, Option<u8>>(0))
            .optional()?
            .flatten())
    }

    /// Set (or, with None, clear) a photo's colour label (#111). The slot must be one the catalog has, and the
    /// photo must exist: a label never makes a row (a phantom frame). Clearing remembers that it was cleared here
    /// (`label_clear`), which tells the sidecar drain to remove the `xmp:Label` it wrote; setting forgets it.
    pub fn set_label(&self, path: &ing::location::File, slot: Option<u8>) -> Result<()> {
        if let Some(s) = slot {
            let known = self.tx.query_row("SELECT 1 FROM labels WHERE slot=?1", [s], |r| r.get::<_, i64>(0)).optional()?.is_some();
            if !known {
                anyhow::bail!("there is no colour label in slot {s}");
            }
        }
        self.tx.execute(
            "UPDATE photos SET label_slot=?2, label_clear=?3, xmp_dirty=1 WHERE path=?1",
            params![path.key(), slot, slot.is_none() as i64],
        )?;
        Ok(())
    }

    /// The name of colour label slot `slot` (None when the catalog has no such slot).
    pub fn label_name_of(&self, slot: u8) -> Result<Option<String>> {
        Ok(self.tx.query_row("SELECT name FROM labels WHERE slot=?1", [slot], |r| r.get::<_, String>(0)).optional()?)
    }

    /// Name a colour label slot (#665). The name is what the sidecar writes as `xmp:Label` for every photo carrying the
    /// slot, so those photos are marked for a sidecar write again (and their stamp moves, so a write already in flight
    /// does not mark them clean). Refused, with the reason, when the name is empty, longer than [`LABEL_NAME_MAX`], has a
    /// control character, or is another slot's name (whatever the case: Lightroom matches the words that way).
    pub fn set_label_name(&self, slot: u8, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            anyhow::bail!("a label needs a name: it is empty");
        }
        if name.chars().count() > LABEL_NAME_MAX {
            anyhow::bail!("a label name is at most {LABEL_NAME_MAX} characters");
        }
        if name.chars().any(char::is_control) {
            anyhow::bail!("a label name cannot hold a control character");
        }
        if self.label_name_of(slot)?.is_none() {
            anyhow::bail!("there is no colour label in slot {slot}");
        }
        let clash: Option<String> = self
            .tx
            .query_row("SELECT name FROM labels WHERE slot != ?1 AND lower(name) = lower(?2)", params![slot, name], |r| r.get(0))
            .optional()?;
        if let Some(other) = clash {
            anyhow::bail!("another label is already called {other}");
        }
        self.tx.execute("UPDATE labels SET name=?2, updated_at=unixepoch() WHERE slot=?1", params![slot, name])?;
        self.tx.execute("UPDATE photos SET xmp_dirty=1, edited_at=max(unixepoch('subsec'), edited_at + 0.001) WHERE label_slot=?1", [slot])?;
        Ok(())
    }

    /// The caption on one photo (None when it has none, was cleared, or is unknown). In the column,
    /// NULL means Storylight never had a say (a sidecar's description is left alone) and `''` means
    /// the caption was cleared here (the sidecar's is removed): both read as no caption.
    /// A scope's merge sets, in recorded order (the Import screen's manual merges, #1048 4d).
    pub fn event_merges(&self, scope: &str) -> Result<Vec<Vec<String>>> {
        let mut st = self.tx.prepare("SELECT keys FROM merges WHERE scope=?1 ORDER BY id")?;
        let rows = st.query_map([scope], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().filter_map(|s| serde_json::from_str(&s).ok()).collect())
    }

    /// A scope's manual splits, in recorded order.
    pub fn event_splits(&self, scope: &str) -> Result<Vec<(String, String)>> {
        let mut st = self.tx.prepare("SELECT key, filename FROM splits WHERE scope=?1 ORDER BY rowid")?;
        let rows = st.query_map([scope], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Replace a scope's merge sets and splits wholesale, in the order given.
    pub fn set_event_edits(&self, scope: &str, merges: &[Vec<String>], splits: &[(String, String)]) -> Result<()> {
        self.tx.execute("DELETE FROM merges WHERE scope=?1", [scope])?;
        for set in merges {
            self.tx.execute("INSERT INTO merges(scope, keys) VALUES(?1, ?2)", params![scope, serde_json::to_string(set)?])?;
        }
        self.tx.execute("DELETE FROM splits WHERE scope=?1", [scope])?;
        for (key, filename) in splits {
            self.tx.execute("INSERT OR IGNORE INTO splits(scope,key,filename) VALUES(?1,?2,?3)", params![scope, key, filename])?;
        }
        Ok(())
    }

    pub fn caption_of(&self, path: &ing::location::File) -> Result<Option<String>> {
        Ok(self
            .tx
            .query_row("SELECT caption FROM photos WHERE path=?1", [path.key()], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten()
            .filter(|c| !c.is_empty()))
    }

    /// Set (or, with None, clear: stores `''`, which tells the sidecar drain to remove its description) a
    /// photo's caption. The photo must exist: a caption never makes a row (a phantom frame). Marks the sidecar for the drain; the `photos_edited` trigger stamps
    /// `edited_at`.
    pub fn set_caption(&self, path: &ing::location::File, caption: Option<&str>) -> Result<()> {
        self.tx.execute(
            "UPDATE photos SET caption=?2, xmp_dirty=1 WHERE path=?1",
            params![path.key(), caption.unwrap_or("")],
        )?;
        Ok(())
    }

    /// A collection's name and whether it is removed (#55), if the catalog has a row for `path`.
    pub fn collection_state(&self, path: &str) -> Result<Option<(String, bool)>> {
        Ok(self
            .tx
            .query_row(
                "SELECT name, removed_at IS NOT NULL FROM collections WHERE path=?1 COLLATE NOCASE",
                params![pathkey::canon_keep_case(path)],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()?)
    }

    /// Register a collection that is new (a row that exists is left as it is); false when it already existed.
    pub fn collection_insert(&self, path: &str, name: &str, source: &str) -> Result<bool> {
        let n = self.tx.execute(
            "INSERT INTO collections(path,name,source) VALUES(?1,?2,?3) ON CONFLICT(path) DO NOTHING",
            params![pathkey::canon_keep_case(path), name, source],
        )?;
        if n > 0 && source == "import" {
            self.tx.execute(NEW_IMPORT_STATUS, params![pathkey::canon_keep_case(path)])?; // #922: a new import starts at the first status
        }
        Ok(n > 0)
    }

    /// Remove a collection from the library without losing anything in it (`true`), or bring it back (`false`).
    pub fn collection_set_removed(&self, path: &str, removed: bool) -> Result<()> {
        self.tx.execute(
            "UPDATE collections SET removed_at = CASE WHEN ?2 THEN unixepoch() ELSE NULL END WHERE path=?1 COLLATE NOCASE",
            params![pathkey::canon_keep_case(path), removed],
        )?;
        Ok(())
    }

    /// Rename the collection row at `path`.
    pub fn collection_set_name(&self, path: &str, name: &str) -> Result<()> {
        self.tx.execute(
            "UPDATE collections SET name=?2 WHERE path=?1 COLLATE NOCASE",
            params![pathkey::canon_keep_case(path), name],
        )?;
        Ok(())
    }

    /// Move the rows of `files` (bare filenames) from collection `from` to collection `to`, with everything the catalog
    /// keys by their path (#55). Both must be registered; a photo row already at a new path is a conflict. The files on disk
    /// are the caller's.
    /// The user has acted on these collections (#89): a collection the library walk or a rebuild registered by itself
    /// (`walked` = 1) is theirs from now on, so the mark goes. Paths are collection folders, any spelling.
    pub fn collections_acted_on(&self, paths: &[String]) -> Result<()> {
        for p in paths {
            self.tx.execute("UPDATE collections SET walked=0 WHERE walked=1 AND path=?1 COLLATE NOCASE", [pathkey::canon_keep_case(p)])?;
        }
        Ok(())
    }

    ///
    /// `named` are the photos whose stack's name goes with them (#1178); [`Op::MoveFiles`] handles the stacks themselves.
    pub fn move_photos(&self, from: &str, to: &str, files: &[String], named: &[String]) -> Result<()> {
        let (from, to) = (pathkey::canon_keep_case(from), pathkey::canon_keep_case(to));
        let dest_id: i64 = self
            .tx
            .query_row("SELECT id FROM collections WHERE path=?1 COLLATE NOCASE", [&to], |r| r.get(0))
            .optional()?
            .context("the destination collection is not registered")?;
        Catalog::rekey_photos_tx(&self.tx, &from, &to, dest_id, files, named)
    }

    /// Is the photo on its collection's shortlist (#839)?
    pub fn shortlisted(&self, path: &ing::location::File) -> Result<bool> {
        Ok(self.tx.query_row("SELECT 1 FROM shortlist WHERE path=?1", params![path.key()], |_| Ok(())).optional()?.is_some())
    }

    /// Put a photo on its collection's shortlist, or take it off (#839). Catalog only: nothing reaches the sidecar.
    pub fn set_shortlisted(&self, path: &ing::location::File, on: bool) -> Result<()> {
        if on {
            self.tx.execute("INSERT OR IGNORE INTO shortlist(path) VALUES (?1)", params![path.key()])?;
        } else {
            self.tx.execute("DELETE FROM shortlist WHERE path=?1", params![path.key()])?;
        }
        Ok(())
    }

    /// A photo's hand score (#710), in hundredths, if it has one.
    pub fn score_of(&self, path: &ing::location::File) -> Result<Option<u16>> {
        Ok(self
            .tx
            .query_row("SELECT score FROM score_edits WHERE path=?1", params![path.key()], |r| r.get::<_, i64>(0))
            .optional()?
            .map(|s| s as u16))
    }

    /// Set (or, with None, clear) a photo's hand score (#710). The photo must exist (the Op checks it): a score never
    /// makes a row. Catalog only: nothing reaches the sidecar, and a re-measure leaves it alone.
    pub fn set_score(&self, path: &ing::location::File, score: Option<u16>) -> Result<()> {
        match score {
            Some(s) => self.tx.execute(
                "INSERT INTO score_edits(path, score) VALUES (?1, ?2)
                 ON CONFLICT(path) DO UPDATE SET score=excluded.score, at=unixepoch('subsec')",
                params![path.key(), s as i64],
            )?,
            None => self.tx.execute("DELETE FROM score_edits WHERE path=?1", params![path.key()])?,
        };
        Ok(())
    }

    /// The hand correction of `tag` on one photo (#691), if there is one.
    pub fn tag_edit_of(&self, path: &ing::location::File, tag: &str) -> Result<Option<TagEdit>> {
        Ok(self
            .tx
            .query_row("SELECT edit FROM tag_edits WHERE path=?1 AND tag=?2", params![path.key(), tag], |r| r.get::<_, String>(0))
            .optional()?
            .and_then(|e| TagEdit::parse(&e)))
    }

    /// Set (or, with None, clear) a photo's correction of `tag` (#691). The photo must exist (the Op checks it): a
    /// correction never makes a row. It touches nothing else, the sidecar included: corrections live in the catalog only.
    pub fn set_tag_edit(&self, path: &ing::location::File, tag: &str, edit: Option<TagEdit>) -> Result<()> {
        match edit {
            Some(e) => self.tx.execute(
                "INSERT INTO tag_edits(path, tag, edit) VALUES (?1, ?2, ?3)
                 ON CONFLICT(path, tag) DO UPDATE SET edit=excluded.edit, at=unixepoch('subsec')",
                params![path.key(), tag, e.as_str()],
            )?,
            None => self.tx.execute("DELETE FROM tag_edits WHERE path=?1 AND tag=?2", params![path.key(), tag])?,
        };
        Ok(())
    }

    /// The members (bare filenames) of collection `coll` that have no photo
    /// row, i.e. are no longer there. Restoring a stack that names one would
    /// create a row, and a phantom frame, for a file that is gone.
    pub fn members_missing<'a>(&self, coll: i64, files: impl IntoIterator<Item = &'a String>) -> Result<Vec<String>> {
        let mut missing = Vec::new();
        for f in files {
            if photo_id_if_any(&self.tx, coll, f)?.is_none() {
                missing.push(f.clone());
            }
        }
        Ok(missing)
    }

    /// Is there a photo row at `path`? Undo checks it, so that reversing a flag
    /// never creates a row (and a phantom frame) for a photo that is not there.
    pub fn photo_exists(&self, path: &ing::location::File) -> Result<bool> {
        Ok(self
            .tx
            .query_row("SELECT 1 FROM photos WHERE path=?1", [path.key()], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some())
    }

    /// The stored display-oriented size of one photo, `None` when none is stored yet (the camera-data pass has not reached it). The paste of spots compares shapes (#913).
    pub fn photo_dims(&self, path: &ing::location::File) -> Result<Option<(u32, u32)>> {
        Ok(self
            .tx
            .query_row("SELECT width, height FROM photos WHERE path=?1 AND width > 0 AND height > 0", [path.key()], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)))
            .optional()?)
    }

    /// Record that message `msg_id` is the last thing to change `field`
    /// (`"flag"`, later `"develop"`) on this photo — the undo conflict check.
    pub fn set_last_change(&self, key: &ChangeKey, field: &str, msg_id: &str) -> Result<()> {
        self.tx.execute(
            "INSERT INTO last_change(path, field, msg_id) VALUES(?1, ?2, ?3)
             ON CONFLICT(path, field) DO UPDATE SET msg_id=excluded.msg_id",
            params![key.as_str(), field, msg_id],
        )?;
        Ok(())
    }

    /// The id of the last message that changed `field` on this photo, if any
    /// message did since the history began (a sidecar or import write clears it).
    pub fn last_change(&self, key: &ChangeKey, field: &str) -> Result<Option<String>> {
        Ok(self
            .tx
            .query_row(
                "SELECT msg_id FROM last_change WHERE path=?1 AND field=?2",
                params![key.as_str(), field],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Append an undoable change to `entry.scope`'s history. A new change ends
    /// any redo: the scope's undone entries are discarded, as in every editor.
    /// Keeps the newest [`HISTORY_CAP`] entries per scope.
    pub fn history_push(&self, entry: &NewHistory) -> Result<i64> {
        self.tx.execute("DELETE FROM history WHERE scope=?1 AND undone=1", [&entry.scope])?;
        self.tx.execute(
            // Each step is later than every one before it, even two in one millisecond or with the clock set back: a photo's undo orders its own
            // steps and the library's by this time (#1141)
            "INSERT INTO history(scope, msg_id, topic, actor, label, op, inverse, prev, created_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
               max(unixepoch('subsec'), COALESCE((SELECT max(created_at) FROM (SELECT created_at FROM history ORDER BY id DESC LIMIT 32)), 0) + 0.001))",
            params![entry.scope, entry.msg_id, entry.topic, entry.actor, entry.label, entry.op, entry.inverse, entry.prev],
        )?;
        let id = self.tx.last_insert_rowid();
        self.tx.execute(
            "DELETE FROM history WHERE scope=?1 AND id <= (
               SELECT id FROM history WHERE scope=?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
            params![entry.scope, HISTORY_CAP],
        )?;
        Ok(id)
    }

    /// The entry Ctrl+Z would undo in `scope`: the newest one still applied.
    /// A photo's scope answers with the newest change to the photo's edit wherever it is recorded (#1141).
    pub fn history_undo_next(&self, scope: &str) -> Result<Option<HistoryEntry>> {
        if let Some(path) = scope.strip_prefix(PHOTO_SCOPE) {
            return self.history_photo_next(scope, path, false);
        }
        self.history_one("WHERE scope=?1 AND undone=0 ORDER BY id DESC LIMIT 1", scope)
    }

    /// The entry Ctrl+Shift+Z would redo in `scope`: the most recently undone,
    /// which is the oldest of the undone ones.
    pub fn history_redo_next(&self, scope: &str) -> Result<Option<HistoryEntry>> {
        if let Some(path) = scope.strip_prefix(PHOTO_SCOPE) {
            return self.history_photo_next(scope, path, true);
        }
        self.history_one("WHERE scope=?1 AND undone=1 ORDER BY id ASC LIMIT 1", scope)
    }

    /// The next step of a photo's undo (or redo): from its own history, or a library step that changed its edit (Auto, a look, a mask, a
    /// paste: every `develop.set` with `paths`). A library step is redo-able only while the photo is still as the undo left it.
    fn history_photo_next(&self, scope: &str, path: &str, redo: bool) -> Result<Option<HistoryEntry>> {
        let order = if redo { "created_at ASC, id ASC" } else { "created_at DESC, id DESC" };
        let undone = redo as i64;
        let own = self.history_one(&format!("WHERE scope=?1 AND undone={undone} ORDER BY {order} LIMIT 1"), scope)?;
        let key = ChangeKey::photo_text(path);
        let mut shared = None;
        for e in library_develop_steps(&self.tx, &key)?.into_iter().filter(|e| e.undone == redo) {
            if redo {
                let now = self.last_change(&key, ops::DEVELOP)?;
                if e.prev.iter().any(|p| p.key == key && p.field == ops::DEVELOP && p.msg != now) {
                    continue;
                }
            }
            // newest first: the first is the undo's, the last the redo's
            shared = Some(e);
            if !redo {
                break;
            }
        }
        Ok(match (own, shared) {
            (Some(a), Some(b)) => {
                let a_later = (a.created_at, a.id) > (b.created_at, b.id);
                Some(if a_later != redo { a } else { b })
            }
            (a, b) => a.or(b),
        })
    }

    /// Give a photo's history its own part of the library step `id` (#1141): the whole row moves when the step changed only this photo; else the
    /// library's row keeps the other photos and a new row holds this one's, at the same time in the order. No other row changes, and no id.
    pub fn history_split_photo(&self, id: i64, scope: &str) -> Result<()> {
        let Some(path) = scope.strip_prefix(PHOTO_SCOPE) else { anyhow::bail!("{scope} is not a photo's history") };
        let Some(e) = self.tx.query_row(&format!("{HISTORY_SELECT} WHERE id=?1"), [id], HistoryEntry::from_row).optional()? else {
            return Ok(());
        };
        let key = ChangeKey::photo_text(path);
        let (mine, rest) = e.op.split_develop(path);
        let (mine_inverse, rest_inverse) = e.inverse.split_develop(path);
        if rest.is_empty() && rest_inverse.is_empty() {
            self.tx.execute("UPDATE history SET scope=?2 WHERE id=?1", params![id, scope])?;
            return Ok(());
        }
        let (mine_prev, rest_prev): (Vec<PrevMsg>, Vec<PrevMsg>) = e.prev.iter().cloned().partition(|p| p.key == key && p.field == ops::DEVELOP);
        self.history_rewrite(id, &rest, &rest_inverse, &rest_prev)?;
        self.tx.execute(
            "INSERT INTO history(scope, msg_id, topic, actor, label, op, inverse, prev, undone, created_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                scope,
                e.msg_id,
                e.topic,
                e.actor,
                format!("{} (this photo)", e.label),
                serde_json::to_string(&mine)?,
                serde_json::to_string(&mine_inverse)?,
                serde_json::to_string(&mine_prev)?,
                e.undone as i64,
                e.created_at
            ],
        )?;
        Ok(())
    }

    /// Replace what a step holds: a split (above), or a later pass folded into the step it belongs to.
    pub fn history_rewrite(&self, id: i64, op: &Op, inverse: &Op, prev: &[PrevMsg]) -> Result<()> {
        self.tx.execute(
            "UPDATE history SET op=?2, inverse=?3, prev=?4 WHERE id=?1",
            params![id, serde_json::to_string(op)?, serde_json::to_string(inverse)?, serde_json::to_string(prev)?],
        )?;
        Ok(())
    }

    /// End any redo in `scope`, as a new change does.
    pub fn history_end_redo(&self, scope: &str) -> Result<()> {
        self.tx.execute("DELETE FROM history WHERE scope=?1 AND undone=1", [scope])?;
        Ok(())
    }

    fn history_one(&self, tail: &str, scope: &str) -> Result<Option<HistoryEntry>> {
        let sql = format!(
            "SELECT id, scope, msg_id, topic, actor, label, op, inverse, prev, undone, created_at FROM history {tail}"
        );
        Ok(self.tx.query_row(&sql, [scope], HistoryEntry::from_row).optional()?)
    }

    /// Mark an entry undone (on the redo history) or re-applied.
    pub fn history_set_state(&self, id: i64, undone: bool) -> Result<()> {
        self.tx.execute("UPDATE history SET undone=?2 WHERE id=?1", params![id, undone as i64])?;
        Ok(())
    }

    /// Forget which message last changed `field` on this photo — an undo back to
    /// before any recorded change.
    pub fn clear_last_change(&self, key: &ChangeKey, field: &str) -> Result<()> {
        self.tx.execute(
            "DELETE FROM last_change WHERE path=?1 AND field=?2",
            params![key.as_str(), field],
        )?;
        Ok(())
    }

    /// Drop an entry that can never apply again (something else changed a photo
    /// it touches since).
    pub fn history_remove(&self, id: i64) -> Result<()> {
        self.tx.execute("DELETE FROM history WHERE id=?1", [id])?;
        Ok(())
    }

    /// Replace this collection's **draft** stacks (kept stacks untouched) with a
    /// fresh clustering result — a full re-cluster. `collection_path` must
    /// already be canonical.
    pub fn replace_draft_stacks(&self, collection_path: &str, stacks: &[NewDraftStack]) -> Result<()> {
        let coll = self.collection_id(collection_path)?;
        // The old drafts' photos go back to not grouped, so the new clustering
        // can take them (deleting the stacks alone would leave them loose).
        self.tx.execute(
            "DELETE FROM entries WHERE child_kind='photo' AND parent_kind='stack'
               AND parent_id IN (SELECT id FROM stacks WHERE collection_id=?1 AND draft=1)",
            [coll],
        )?;
        self.tx
            .execute("DELETE FROM stacks WHERE collection_id=?1 AND draft=1", [coll])?;
        self.insert_draft_stacks(coll, stacks)
    }

    /// The swap of [`Catalog::replace_draft_stacks`]: drop the collection's old drafts and make
    /// the staged ones, set-based. A photo that already has an entry (a kept stack, a
    /// placement the user made while the staging ran) is not taken, and a draft left with
    /// no photo is not made; positions are the photo's place among the stack's remaining members.
    fn swap_in_staged_drafts(&self, coll: i64, stage: &str) -> Result<()> {
        self.tx.execute(
            "DELETE FROM entries WHERE child_kind='photo' AND parent_kind='stack'
               AND parent_id IN (SELECT id FROM stacks WHERE collection_id=?1 AND draft=1)",
            [coll],
        )?;
        self.tx.execute("DELETE FROM stacks WHERE collection_id=?1 AND draft=1", [coll])?;
        let base: i64 = self.tx.query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM stacks", [], |r| r.get(0))?;
        // The uuid is given here, not left to the table's AFTER INSERT trigger: that is one
        // more statement for every stack, inside the one transaction a press waits behind.
        self.tx.execute(
            &format!(
                "INSERT INTO stacks(id, collection_id, name, draft, uuid)
                 SELECT ?2 + idx, ?1, name, 1, {} FROM
                   (SELECT DISTINCT s.idx AS idx, s.name AS name FROM {stage} s
                     WHERE NOT EXISTS (SELECT 1 FROM entries e WHERE e.child_kind='photo' AND e.child_id=s.photo_id)
                     ORDER BY s.idx)",
                schema::UUID_EXPR
            ),
            params![coll, base],
        )?;
        self.tx.execute(
            &format!(
                "INSERT INTO entries(parent_kind, parent_id, child_kind, child_id, position)
                 SELECT 'stack', ?1 + idx, 'photo', photo_id, n FROM
                   (SELECT s.idx AS idx, s.photo_id AS photo_id,
                           row_number() OVER (PARTITION BY s.idx ORDER BY s.pos) - 1 AS n
                      FROM {stage} s
                     WHERE NOT EXISTS (SELECT 1 FROM entries e WHERE e.child_kind='photo' AND e.child_id=s.photo_id))
                 WHERE true
                 ON CONFLICT(child_kind, child_id) DO NOTHING"
            ),
            params![base],
        )?;
        Ok(())
    }

    /// Add draft stacks without disturbing existing ones — the **incremental**
    /// cluster: only newly-ungrouped images are clustered, and their stacks are
    /// appended, leaving every existing stack (kept or draft) intact.
    /// `collection_path` must be canonical.
    pub fn add_draft_stacks(&self, collection_path: &str, stacks: &[NewDraftStack]) -> Result<()> {
        let coll = self.collection_id(collection_path)?;
        self.insert_draft_stacks(coll, stacks)
    }

    fn collection_id(&self, collection_path: &str) -> Result<i64> {
        self.tx
            .query_row("SELECT id FROM collections WHERE path=?1", [collection_path], |r| r.get(0))
            .context("collection not registered")
    }

    /// Grouping's own write: a draft only takes photos that have no entry,
    /// checked in this transaction, so a photo the user placed a moment ago
    /// (stacked, dragged out) is never taken back by the scan.
    fn insert_draft_stacks(&self, coll: i64, stacks: &[NewDraftStack]) -> Result<()> {
        for p in stacks {
            let files = self.without_entry(coll, &p.files)?;
            if files.is_empty() {
                continue;
            }
            self.tx.execute(
                "INSERT INTO stacks(collection_id, name, draft) VALUES(?1, ?2, 1)",
                params![coll, p.name],
            )?;
            let stack_id = self.tx.last_insert_rowid();
            set_members(&self.tx, stack_id, &files)?;
        }
        Ok(())
    }

    /// The one stack-membership write, enforcing **exclusive membership**: an
    /// image is in at most one stack. Setting a stack's `images` pulls those
    /// filenames out of every other stack in the same collection, so a merge is
    /// just "this stack = the union" and a drag-in is "this stack = its files +
    /// the dragged one" — the source loses them automatically. Any other stack
    /// left empty is deleted; any image left in no stack is unstacked (not deleted).
    ///
    /// `uuid` names an existing stack (`None` to create); `images` are its members
    /// (`None` deletes the stack); `actor` sets kept (`User`) vs draft
    /// (`Algorithm`); `collection` is required only to create (must be canonical).
    /// Returns the stack's uuid, or `None` when it deleted one.
    pub fn update_stack(
        &self,
        uuid: Option<&str>,
        images: Option<&[String]>,
        actor: Actor,
        collection: Option<&str>,
    ) -> Result<Option<String>> {
        match (uuid, images) {
            // Delete: its members become unstacked. A stack set to no members is deleted too: an empty stack is not kept (LIB-90).
            (Some(u), None) | (Some(u), Some([])) => {
                if let Some(id) =
                    self.tx.query_row("SELECT id FROM stacks WHERE uuid=?1", [u], |r| r.get::<_, i64>(0)).optional()?
                {
                    loosen_stack(&self.tx, id)?;
                }
                self.tx.execute("DELETE FROM stacks WHERE uuid=?1", [u])?;
                Ok(None)
            }
            // Replace an existing stack's members.
            (Some(u), Some(files)) => {
                let (id, coll): (i64, i64) = self
                    .tx
                    .query_row("SELECT id, collection_id FROM stacks WHERE uuid=?1", [u], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })
                    .with_context(|| format!("stack {u} not found"))?;
                self.tx.execute("UPDATE stacks SET draft=?2 WHERE id=?1", params![id, actor.draft()])?;
                self.set_members(id, files)?;
                self.delete_emptied(coll, id)?;
                Ok(Some(u.to_string()))
            }
            // A stack made from no files would be an empty one.
            (None, Some([])) => anyhow::bail!("update_stack: a stack needs at least one image"),
            // Create a new stack.
            (None, Some(files)) => {
                let cp = collection.context("update_stack: creating a stack needs a collection")?;
                let coll: i64 = self
                    .tx
                    .query_row("SELECT id FROM collections WHERE path=?1", [cp], |r| r.get(0))
                    .context("collection not registered")?;
                self.tx.execute(
                    "INSERT INTO stacks(collection_id, name, draft) VALUES(?1, NULL, ?2)",
                    params![coll, actor.draft()],
                )?;
                let id = self.tx.last_insert_rowid();
                self.set_members(id, files)?;
                self.delete_emptied(coll, id)?;
                Ok(Some(self.tx.query_row("SELECT uuid FROM stacks WHERE id=?1", [id], |r| r.get(0))?))
            }
            (None, None) => anyhow::bail!("update_stack: neither a stack to change nor images to set"),
        }
    }

    fn set_members(&self, stack_id: i64, files: &[String]) -> Result<()> {
        set_members(&self.tx, stack_id, files)
    }


    /// Which of `files` (in collection `coll`) have no entry: grouping hasn't
    /// handled them yet.
    pub fn without_entry(&self, coll: i64, files: &[String]) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for f in files {
            let entered = match photo_id_if_any(&self.tx, coll, f)? {
                Some(id) => self
                    .tx
                    .query_row("SELECT 1 FROM entries WHERE child_kind='photo' AND child_id=?1", [id], |_| Ok(()))
                    .optional()?
                    .is_some(),
                None => false,
            };
            if !entered {
                out.push(f.clone());
            }
        }
        Ok(out)
    }

    /// Take `files` (in collection `coll`) back to having no entry, so the
    /// next grouping scan groups them: how an undo returns photos a stack edit
    /// took before grouping had handled them.
    pub fn clear_entries(&self, coll: i64, files: &[String]) -> Result<()> {
        for f in files {
            if let Some(id) = photo_id_if_any(&self.tx, coll, f)? {
                self.tx.execute("DELETE FROM entries WHERE child_kind='photo' AND child_id=?1", [id])?;
            }
        }
        Ok(())
    }

    /// The positions of collection `coll`'s stacks and loose photos (see
    /// [`Element`]), sorted by element.
    pub fn positions(&self, coll: i64) -> Result<Vec<(Element, Option<i64>)>> {
        positions_in(&self.tx, coll)
    }

    /// Set positions exactly as given (an undo puts back `None`s too).
    pub fn set_positions(&self, coll: i64, items: &[(Element, Option<i64>)]) -> Result<()> {
        set_positions_in(&self.tx, coll, items)
    }

    /// Place `order`'s elements in that order, spaced so a later insert has
    /// room. Elements not listed keep their position.
    pub fn set_order(&self, coll: i64, order: &[Element]) -> Result<()> {
        let current = positions_in(&self.tx, coll)?;
        let items = order_positions(&current, order);
        // Only what moved is written (#384): an unchanged position would still rewrite its row and fire the stamp trigger.
        let now: std::collections::HashMap<&Element, &Option<i64>> = current.iter().map(|(el, p)| (el, p)).collect();
        let moved: Vec<(Element, Option<i64>)> = items.into_iter().filter(|(el, p)| now.get(el) != Some(&p)).collect();
        set_positions_in(&self.tx, coll, &moved)
    }

    /// The id of a registered collection, by canonical path (keep-case).
    pub fn collection_row(&self, collection_path: &str) -> Result<i64> {
        self.collection_id(collection_path)
    }

    /// One photo's stored develop edit (the params JSON), if it has one.
    pub fn develop_params(&self, path: &ing::location::File) -> Result<Option<String>> {
        Ok(self
            .tx
            .query_row("SELECT params FROM develop_edits WHERE path=?1", [path.key()], |r| r.get(0))
            .optional()?)
    }

    /// The setting "Apply lens corrections to new photos" (#688), for a change that gives a photo its first edit.
    pub fn lens_correction_default(&self) -> bool {
        lens_default(&self.tx)
    }

    /// Store one photo's develop edit and mark its sidecar dirty — the same
    /// write as [`Catalog::develop_set`], inside this transaction.
    pub fn develop_write(&self, path: &ing::location::File, params_json: &str) -> Result<()> {
        // A row the app cannot read is kept before this write replaces it (#267): the gestures and undo write through here,
        // and by the time `develop_set` ran the row was already gone.
        let old: Option<String> = self.tx.query_row("SELECT params FROM develop_edits WHERE path=?1", [path.key()], |r| r.get(0)).optional()?;
        if let Some(old) = old.filter(|o| !develop_row_readable(o)) {
            self.tx.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![format!("develop_corrupt_backup:{}", path.key()), old],
            )?;
        }
        self.tx.execute(
            "INSERT INTO develop_edits(path, params, params_version, edited_at, xmp_dirty)
             VALUES(?1, ?2, 1, unixepoch('subsec'), 1)
             ON CONFLICT(path) DO UPDATE SET params=excluded.params,
               edited_at=max(unixepoch('subsec'), edited_at + 0.001), xmp_dirty=1",
            params![path.key(), params_json],
        )?;
        Ok(())
    }

    /// An HDR merge's whole mosaic row, read inside the transaction (an edit builds its change from it).
    pub fn hdr_mosaic(&self, merge: &str) -> Result<Option<HdrMosaicRow>> {
        Ok(self
            .tx
            .query_row("SELECT meta, regions, label FROM hdr_mosaics WHERE merge=?1", [merge], |r| {
                Ok(HdrMosaicRow { meta: r.get(0)?, regions: r.get(1)?, label: r.get(2)? })
            })
            .optional()?)
    }

    /// The regions text of an HDR merge's mosaic (#626 4c-2), if the merge has one.
    pub fn hdr_regions_of(&self, merge: &str) -> Result<Option<String>> {
        Ok(self.tx.query_row("SELECT regions FROM hdr_mosaics WHERE merge=?1", [merge], |r| r.get(0)).optional()?)
    }

    /// Replace the regions text of a merge's mosaic. Returns how many rows changed (0: the merge has none).
    pub fn set_hdr_regions(&self, merge: &str, regions: &str) -> Result<usize> {
        Ok(self.tx.execute("UPDATE hdr_mosaics SET regions=?2, updated_at=unixepoch() WHERE merge=?1", params![merge, regions])?)
    }

    /// A collection's pinned cover frame, if one is pinned.
    pub fn cover_of(&self, collection_path: &str) -> Result<Option<String>> {
        Ok(self
            .tx
            .query_row(
                "SELECT cover_path FROM collections WHERE path=?1 COLLATE NOCASE",
                [pathkey::canon_keep_case(collection_path)],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Pin (or, with `None`, unpin) a collection's cover frame.
    pub fn set_cover(&self, collection_path: &str, cover_path: Option<&str>) -> Result<()> {
        self.tx.execute(
            "UPDATE collections SET cover_path=?2 WHERE path=?1 COLLATE NOCASE",
            params![pathkey::canon_keep_case(collection_path), cover_path],
        )?;
        Ok(())
    }

    /// A grouping's stored name (the `names` table), if any.
    pub fn name_of(&self, scope: &str, key: &str) -> Result<Option<String>> {
        Ok(self
            .tx
            .query_row("SELECT name FROM names WHERE scope=?1 AND key=?2", params![scope, key], |r| r.get(0))
            .optional()?)
    }

    /// Set (or, with `None`, remove) a grouping's stored name.
    pub fn set_name(&self, scope: &str, key: &str, name: Option<&str>) -> Result<()> {
        match name {
            Some(n) => self.tx.execute(
                "INSERT INTO names(scope,key,name) VALUES(?1,?2,?3)
                 ON CONFLICT(scope,key) DO UPDATE SET name=excluded.name",
                params![scope, key, n],
            )?,
            None => self.tx.execute("DELETE FROM names WHERE scope=?1 AND key=?2", params![scope, key])?,
        };
        Ok(())
    }

    /// The stack in a collection that holds `member`, as (uuid, name).
    pub fn stack_by_member(&self, collection_path: &str, member: &str) -> Result<Option<(String, Option<String>)>> {
        let Some(coll) = self
            .tx
            .query_row(
                "SELECT id FROM collections WHERE path=?1",
                [pathkey::canon_keep_case(collection_path)],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let Some(photo) = photo_id_if_any(&self.tx, coll, member)? else { return Ok(None) };
        Ok(self
            .tx
            .query_row(
                "SELECT p.uuid, p.name FROM entries e JOIN stacks p ON p.id = e.parent_id
                 WHERE e.child_kind='photo' AND e.child_id=?1 AND e.parent_kind='stack'",
                [photo],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Set a stack's own name by uuid (what the home screen shows).
    pub fn stack_set_name(&self, uuid: &str, name: Option<&str>) -> Result<()> {
        self.tx.execute("UPDATE stacks SET name=?2 WHERE uuid=?1", params![uuid, name])?;
        Ok(())
    }

    /// One stack as it stands now — what an undo record keeps — or `None` if no
    /// stack has that uuid.
    pub fn stack_snap(&self, uuid: &str) -> Result<Option<StackSnap>> {
        let head: Option<(i64, Option<String>, i64)> = self
            .tx
            .query_row("SELECT id, name, draft FROM stacks WHERE uuid=?1", [uuid], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let Some((id, name, draft)) = head else { return Ok(None) };
        let files = members_of(&self.tx, id)?;
        Ok(Some(StackSnap { uuid: uuid.to_string(), name, draft: draft != 0, files }))
    }

    /// The uuids of every stack in collection `coll`.
    pub fn stack_uuids(&self, coll: i64) -> Result<Vec<String>> {
        let mut st = self.tx.prepare("SELECT uuid FROM stacks WHERE collection_id=?1 ORDER BY id")?;
        let v = st.query_map([coll], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    /// The uuids of every stack in collection `coll` that holds any of `files` —
    /// the stacks a membership write can take frames from.
    pub fn stacks_holding(&self, coll: i64, files: &[String]) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for f in files {
            let Some(photo) = photo_id_if_any(&self.tx, coll, f)? else { continue };
            let u: Option<String> = self
                .tx
                .query_row(
                    "SELECT p.uuid FROM entries e JOIN stacks p ON p.id = e.parent_id
                     WHERE e.child_kind='photo' AND e.child_id=?1 AND e.parent_kind='stack'",
                    [photo],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(u) = u {
                if !out.contains(&u) {
                    out.push(u);
                }
            }
        }
        Ok(out)
    }

    /// Put a set of stacks back exactly as `snaps` records them (same uuids,
    /// members, draft flag; a deleted stack is recreated with its name), and
    /// delete the stacks in `remove`. Exclusive membership still holds: a
    /// restored frame leaves any other stack, and a stack emptied that way goes.
    /// This is how an undo or redo of a stack edit is applied.
    pub fn restore_stacks(&self, coll: i64, snaps: &[StackSnap], remove: &[String]) -> Result<()> {
        for u in remove {
            if let Some(id) = self
                .tx
                .query_row("SELECT id FROM stacks WHERE uuid=?1 AND collection_id=?2", params![u, coll], |r| {
                    r.get::<_, i64>(0)
                })
                .optional()?
            {
                loosen_stack(&self.tx, id)?;
            }
            self.tx.execute("DELETE FROM stacks WHERE uuid=?1 AND collection_id=?2", params![u, coll])?;
        }
        for s in snaps {
            let id: Option<i64> = self
                .tx
                .query_row("SELECT id FROM stacks WHERE uuid=?1", [&s.uuid], |r| r.get(0))
                .optional()?;
            let id = match id {
                Some(id) => {
                    self.tx.execute("UPDATE stacks SET draft=?2 WHERE id=?1", params![id, s.draft as i64])?;
                    id
                }
                None => {
                    self.tx.execute(
                        "INSERT INTO stacks(collection_id, uuid, name, draft) VALUES(?1, ?2, ?3, ?4)",
                        params![coll, s.uuid, s.name, s.draft as i64],
                    )?;
                    self.tx.last_insert_rowid()
                }
            };
            self.set_members(id, &s.files)?;
        }
        // Stacks emptied by the restore (not ones the snapshot itself holds).
        delete_emptied_stacks(&self.tx, coll, None)
    }

    /// Delete stacks of `coll` (except `keep`) that have no members left — a
    /// source fully absorbed by a merge or drag-out.
    fn delete_emptied(&self, coll: i64, keep: i64) -> Result<()> {
        delete_emptied_stacks(&self.tx, coll, Some(keep))
    }

    /// Record one image's loaded metadata (the Load pass). Creates the photo row
    /// if new; on an existing row updates only `captured_at`, so a prior flag,
    /// label, or develop edit — and the `edited_at` version token — are
    /// untouched (`captured_at` is deliberately not a `content` column, v6).
    ///
    /// The caller's `captured_at` is the grouping scan's capture time: the EXIF
    /// time its fingerprint read, or the file's mtime when the header has none. It
    /// never replaces a real EXIF capture time the EXIF pass has stored: when the
    /// EXIF pass has stored one in `exif` (see [`exif_captured_at`]), that wins
    /// (TODO #165(a): the scan used to write its mtime guess over it on every open,
    /// undoing #60).
    /// A path a move took a photo from, whose file is not back (#486). The writers of a scan, which upsert rows, leave such a
    /// path alone, so a move that runs during a first-open scan keeps its rows moved. Asked inside the writer's transaction, and
    /// the move's catalog step comes after its disk step, so a row a writer makes before it is re-keyed by the move, and one it
    /// would make after is for a file that is gone. The path is remembered for a while (the scan's own time), not for good, and
    /// a file that is there again is not "gone".
    fn gone_from_its_folder(key: &str) -> bool {
        let moved = MOVED_AWAY.lock().unwrap_or_else(|e| e.into_inner());
        moved.contains_key(key) && !Path::new(key).exists()
    }

    pub fn load_image(&self, path: &str, captured_at: Option<i64>) -> Result<()> {
        self.load_image_cached(path, captured_at, &mut std::collections::HashMap::new())
    }

    /// [`CatalogTx::load_image`] for a batch: `folders` remembers which collection each folder is, so the lookup (which cannot use
    /// the path index) runs once per folder instead of once per photo (#384). A row that already says what the scan would write
    /// is not touched: rewriting it rewrote its EXIF and stats blobs and then, through the stamp trigger, wrote it again.
    pub fn load_image_cached(
        &self,
        path: &str,
        captured_at: Option<i64>,
        folders: &mut std::collections::HashMap<String, Option<i64>>,
    ) -> Result<()> {
        let key = pathkey::canon(path);
        if Self::gone_from_its_folder(&key) {
            return Ok(()); // a move took the file while this scan was reading it: no row at the old path (#486)
        }
        let filename = Path::new(&key)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| key.clone());
        let folder = pathkey::parent(&key).map(str::to_string).unwrap_or_default();
        let coll = *folders.entry(folder).or_insert_with(|| Catalog::collection_for_photo(&self.tx, &key));
        let capture = exif_captured_at("photos.exif");
        self.tx.execute(
            &format!(
                "INSERT INTO photos(path, collection_id, filename, captured_at, edited_at)
                 VALUES(?1, ?2, ?3, ?4, 0)
                 ON CONFLICT(path) DO UPDATE SET
                   collection_id=COALESCE(photos.collection_id, excluded.collection_id),
                   captured_at=COALESCE({capture}, excluded.captured_at)
                 WHERE photos.collection_id IS NULL
                    OR photos.captured_at IS NOT COALESCE({capture}, excluded.captured_at)"
            ),
            params![key, coll, filename, captured_at],
        )?;
        Ok(())
    }

    /// Record one image's EXIF facts (the EXIF pass, v10). Creates the photo row
    /// if new; on an existing row updates only `camera_model`, `exif`, and
    /// `captured_at` — all non-content, so a prior flag, label, or develop edit
    /// (and `edited_at`) are untouched. `captured_at` here is the real EXIF time,
    /// upgrading the mtime-based value the scan wrote.
    pub fn set_exif(
        &self,
        path: &str,
        model: Option<&str>,
        exif_json: Option<&str>,
        captured_at: Option<i64>,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<()> {
        let key = pathkey::canon(path);
        if Self::gone_from_its_folder(&key) {
            return Ok(()); // a move took the file while this scan was reading it: no row at the old path (#486)
        }
        let filename = Path::new(&key)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| key.clone());
        let coll = Catalog::collection_for_photo(&self.tx, &key);
        self.tx.execute(
            "INSERT INTO photos(path, collection_id, filename, camera_model, exif, captured_at, width, height, edited_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)
             ON CONFLICT(path) DO UPDATE SET
               camera_model=excluded.camera_model,
               exif=excluded.exif,
               captured_at=COALESCE(excluded.captured_at, photos.captured_at),
               width=COALESCE(excluded.width, photos.width),
               height=COALESCE(excluded.height, photos.height)",
            params![key, coll, filename, model, exif_json, captured_at, width, height],
        )?;
        Ok(())
    }

    /// Record one image's develop-state stats (the image-stats pass, v11).
    /// Creates the photo row if new; updates only `stats` (non-content).
    pub fn set_stats(&self, path: &ing::location::File, stats_json: &str) -> Result<()> {
        let key = path.key();
        if Self::gone_from_its_folder(&key) {
            return Ok(()); // a move took the file while this scan was reading it: no row at the old path (#486)
        }
        let filename = Path::new(&key)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| key.clone());
        let coll = Catalog::collection_for_photo(&self.tx, &key);
        self.tx.execute(
            "INSERT INTO photos(path, collection_id, filename, stats, edited_at)
             VALUES(?1, ?2, ?3, ?4, 0)
             ON CONFLICT(path) DO UPDATE SET stats=excluded.stats",
            params![key, coll, filename, stats_json],
        )?;
        Ok(())
    }
}

/// Photos a move took from these paths, and when ([`CatalogTx::gone_from_its_folder`]). Process-wide: the move and the scan that
/// races it are in one process, and the entries go after [`MOVED_AWAY_FOR`].
static MOVED_AWAY: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> = std::sync::LazyLock::new(Default::default);
const MOVED_AWAY_FOR: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// The `meta` key the damage note is kept under ([`Catalog::damage_note`]).
const DAMAGE_KEY: &str = "catalog_damage_note";

/// What a damaged-and-rebuilt catalog tells the user (#87): why it was judged damaged, where the damaged copy was set aside, and when.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DamageNote {
    pub why: String,
    /// The damaged file, kept: `catalog.slcat.corrupt-<timestamp>`. Never deleted.
    pub aside: String,
    pub at: String,
}

impl DamageNote {
    /// The words shown to the user, on Welcome and Library alike and in the MCP's screen_get, so they cannot drift.
    pub fn text(&self) -> String {
        format!(
            "Storylight's catalog was damaged, so it was set aside and rebuilt from your photos and their sidecars. Flags, ratings and edits saved in sidecars are back. Stacks you made by hand, names and anything only in the catalog may be missing. The damaged copy is kept: {}.",
            self.aside
        )
    }
}

pub struct Catalog {
    /// The single **write** connection. WAL allows exactly one writer, so
    /// serializing writes on this mutex is correct (and is the depth-1 write
    /// lane the task design calls for). Reads must NOT use this — they use
    /// [`Catalog::reader`], or they serialize against every other read (#42).
    conn: Mutex<Connection>,
    /// Who let the write connection go last (#1014): what a slow wait for it names.
    last_held: timing::LastHolder,
    /// A small pool of read-only connections. One shared connection would
    /// discard WAL's many-readers property by serializing reads against reads —
    /// the measured top risk. These are opened `READ_ONLY`, so a write that
    /// wrongly reaches for a read connection fails loudly instead of silently
    /// escaping the write lane.
    readers: ReadPool,
    /// Path the DB lives at, for backups.
    db_path: PathBuf,
    /// Transactions committed through [`Catalog::transaction`], for the tests and probes
    /// that check how a bulk write is cut up.
    committed: std::sync::atomic::AtomicU64,
    /// The WAL checkpoint thread's shared state, and the thread (joined when the catalog drops).
    checkpointer: std::sync::Arc<checkpoint::Checkpointer>,
    checkpoint_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The words people name things with, for typo matching in [`Catalog::search`] (#697); built on first use.
    vocabulary: Mutex<Option<search::Vocabulary>>,
}

/// The write connection, held. Letting it go tells the checkpoint thread that a write may
/// have grown the log (#595).
struct WriterGuard<'a> {
    guard: std::sync::MutexGuard<'a, Connection>,
    checkpointer: &'a checkpoint::Checkpointer,
    last_held: &'a timing::LastHolder,
    /// The flight recorder's span (#763): how long the write connection was held.
    _held: storylight_flight::Guard,
    /// Who took the writer and where (#1014); the last holder to let go is what a slow wait names.
    hold: timing::Hold,
    /// A hold over 100 ms is reported when this drops, after the lock is let go (it is the last field).
    report: timing::HoldReport,
}

impl std::ops::Deref for WriterGuard<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.guard
    }
}

impl std::ops::DerefMut for WriterGuard<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.guard
    }
}

impl Drop for WriterGuard<'_> {
    fn drop(&mut self) {
        self.checkpointer.note_write();
        self.report = self.hold.release(self.last_held);
    }
}

impl Drop for Catalog {
    fn drop(&mut self) {
        self.checkpointer.stop();
        if let Some(h) = self.checkpoint_thread.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = h.join();
        }
    }
}

/// Rows a bulk writer commits in one transaction, sized so one chunk holds the writer
/// about 10 ms (measured at 4000 photos by `examples/writer_hold_bulk.rs`, #387; the
/// longest flag press behind a chunk, release build): capture times 7 ms at 100 rows,
/// mtimes 5 ms at 250, loose placement 8 ms at 100; EXIF and stats rows are heavier
/// (about 200 us a row with their JSON), so 40; a draft stack of five photos is about
/// 2.5 ms to stage and 2.5 ms to add.
const LOAD_CHUNK: usize = 100;
const MTIME_CHUNK: usize = 250;
const EXIF_CHUNK: usize = 40;
const STATS_CHUNK: usize = 40;
const LOOSE_CHUNK: usize = 100;
/// Draft stacks staged in one transaction by [`Catalog::replace_draft_stacks`].
const STAGE_CHUNK: usize = 15;
/// Draft stacks appended in one transaction by [`Catalog::add_draft_stacks`].
const ADD_CHUNK: usize = 12;
/// How long a bulk write lets go of the writer between chunks.
const CHUNK_PAUSE: std::time::Duration = std::time::Duration::from_millis(2);

/// A fixed pool of read-only SQLite connections, handed out one at a time and
/// returned on drop. Blocks only when every connection is checked out at once.
struct ReadPool {
    idle: Mutex<Vec<Connection>>,
    available: Condvar,
}

impl ReadPool {
    fn open(db_path: &Path, size: usize) -> Result<ReadPool> {
        let mut conns = Vec::with_capacity(size);
        for _ in 0..size {
            let conn = Connection::open_with_flags(
                db_path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .with_context(|| format!("open read connection at {}", db_path.display()))?;
            conn.busy_timeout(BUSY_TIMEOUT)?;
            conns.push(conn);
        }
        Ok(ReadPool { idle: Mutex::new(conns), available: Condvar::new() })
    }

    fn get(&self) -> ReadHandle<'_> {
        let mut idle = self.idle.lock().expect("read pool poisoned");
        loop {
            if let Some(conn) = idle.pop() {
                return ReadHandle { pool: self, conn: Some(conn) };
            }
            idle = self.available.wait(idle).expect("read pool poisoned");
        }
    }
}

/// A checked-out read connection; derefs to `Connection` so call sites read
/// exactly as they did against the old single connection. Returned to the pool
/// when dropped.
struct ReadHandle<'a> {
    pool: &'a ReadPool,
    conn: Option<Connection>,
}

impl std::ops::Deref for ReadHandle<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("read handle used after return")
    }
}

impl Drop for ReadHandle<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            if let Ok(mut idle) = self.pool.idle.lock() {
                idle.push(conn);
                self.pool.available.notify_one();
            }
        }
    }
}

/// `edited_at` stamps captured alongside a `sidecar_state()` read, so
/// `sidecar_mark_clean()` can clear the dirty bit only for rows that still
/// have the same stamp — a flag/edit change that lands mid-write bumps
/// `edited_at` and is correctly left dirty for the next drain.
#[derive(Debug, Default, Clone, Copy)]
pub struct SidecarStamps {
    pub photo_edited_at: Option<f64>,
    pub develop_edited_at: Option<f64>,
}

/// What the app says an edit it can read looks like (a parse as its `DevelopEdit`), installed once at startup: the catalog
/// does not know that type. Until it is installed any JSON is readable.
static DEVELOP_VALIDATOR: std::sync::OnceLock<fn(&str) -> bool> = std::sync::OnceLock::new();

/// Install the check that a stored develop edit is one the app can read (#267): a row that fails it, like one that is not
/// JSON at all, is stashed under `meta` `develop_corrupt_backup:<path>` by the next write instead of being overwritten.
pub fn set_develop_validator(check: fn(&str) -> bool) {
    let _ = DEVELOP_VALIDATOR.set(check);
}

fn develop_row_readable(s: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(s).is_ok() && DEVELOP_VALIDATOR.get().map_or(true, |check| check(s))
}

/// One run of Auto on one photo, as the record keeps it (#864, schema v35): what Auto measured (`reading`), proposed (`proposal`, the eight
/// values at full strength, JSON), how it was asked (`source`: button, drawer, utilities, import or tool; `options`, `strength`) and what Auto
/// Texture decided (`texture`, JSON, none when it did not run).
#[derive(Clone, Debug, PartialEq)]
pub struct AutoRun {
    pub path: String,
    pub at: i64,
    pub auto_version: i64,
    pub source: String,
    pub options: String,
    pub strength: f64,
    pub proposal: String,
    pub reading: f64,
    pub texture: Option<String>,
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
        Self::open_at(&catalog_path(), Some(&dir.join("label-defaults.json")))
    }

    /// The person's real catalog, even from a test or an example: the two catalog examples that act on it on purpose (`add_collection`, `decode_errors`) call this.
    /// A source scan (`localdata` tests in storylight-ingest) pins the name to them.
    pub fn open_default_real() -> Result<(Self, Option<String>)> {
        let dir = real_appdata_dir();
        std::fs::create_dir_all(&dir).ok();
        Self::open_at(&dir.join("catalog.slcat"), Some(&dir.join("label-defaults.json")))
    }

    /// Open a COPY of a catalog for a tool or a probe: refuses the live catalog (`catalog_path()`), because opening migrates
    /// and writes, and the app may be running. Copy `catalog.slcat` (`VACUUM INTO` is the safe way) and pass that.
    pub fn open_copy(db_path: &Path) -> Result<(Self, Option<String>)> {
        Self::open_copy_unless(db_path, &catalog_path())
    }

    /// [`Catalog::open_copy`] against any "live" path (the test uses a stand-in, so it never touches the real catalog).
    fn open_copy_unless(db_path: &Path, live: &Path) -> Result<(Self, Option<String>)> {
        let same = |a: &Path, b: &Path| match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => pathkey::canon(&a.to_string_lossy()) == pathkey::canon(&b.to_string_lossy()),
        };
        if same(db_path, live) {
            anyhow::bail!(
                "{} is the live catalog: opening it migrates and writes. Make a copy (sqlite3 \"VACUUM INTO 'copy.slcat'\") and pass that",
                db_path.display()
            );
        }
        Self::open_at(db_path, None)
    }

    /// The time each step of the last open took, in order, drained: the app logs them after the open (#946: the 7 s open was one step, `quick_check`).
    pub fn take_open_steps() -> Vec<(&'static str, f64)> {
        std::mem::take(&mut *OPEN_STEPS.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Testable core of `open_default`. `label_defaults` is the app-level
    /// default label names file (seeded with built-ins when absent).
    pub fn open_at(db_path: &Path, label_defaults: Option<&Path>) -> Result<(Self, Option<String>)> {
        let mut recovery = None;
        let mut step = std::time::Instant::now();
        let mut damaged: Option<DamageNote> = None;

        // A corrupt catalog is set aside, never silently zeroed (the old
        // ledger's failure mode). The sidecars + a library walk re-seed most of
        // what a fresh catalog can't know.
        // Only a verdict of damage sets it aside (#388): a catalog that could not be checked (locked, unreadable, a disk
        // error) stops the start with that error and is left exactly as it is. The set-aside takes the -wal and -shm along
        // (a WAL left beside a fresh catalog would be replayed into it), and a set-aside that fails stops the start too.
        if db_path.exists() {
            // The messages carry their cause: the app shows `to_string()` of this error in its start-up dialog, and an anyhow
            // context alone would show only its outer line.
            let verdict = Self::integrity_verdict(db_path).map_err(|e| {
                anyhow::anyhow!(
                    "Storylight could not check its catalog at {} ({e:#}). The catalog has not been changed. If another copy of Storylight is running, close it; otherwise restart the computer or check that the drive is working.",
                    db_path.display()
                )
            })?;
            note_open_step("first-page check", &mut step);
            if let Some(why) = verdict {
                // The marker goes down BEFORE the first move, carrying the name the set-aside will use (#965). A kill anywhere in the set-aside then
                // leaves the marker and the catalog in place, and the next open judges it damaged whatever the catalog shows on its own (it may have
                // lost only its log) and redoes the set-aside under the SAME name, so the catalog and its -wal and -shm end up side by side.
                let (marked_why, marked_aside) = read_failed_check_marker(db_path);
                let had_marker = marked_why.is_some();
                let aside = marked_aside.filter(|a| !a.exists()).unwrap_or_else(|| db_path.with_extension(format!("slcat.corrupt-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"))));
                let ts = aside.file_name().and_then(|n| n.to_str()).and_then(|n| n.rsplit_once(".corrupt-")).map(|(_, ts)| ts.to_string()).unwrap_or_default();
                let _ = Self::record_failed_check(db_path, &format!("{}\naside={}", marked_why.as_deref().unwrap_or(&why).trim(), aside.display()));
                if let Err((e, restored)) = Self::set_aside(db_path, &aside) {
                    if restored && !had_marker {
                        let _ = std::fs::remove_file(failed_check_marker(db_path)); // nothing moved and nothing was marked before: leave it as it was
                    }
                    return Err(anyhow::anyhow!(
                        "Storylight's catalog at {} is damaged ({why}) and could not be set aside ({e:#}). Nothing was deleted. Close anything that has the file open and start again.",
                        db_path.display()
                    ));
                }
                let _ = std::fs::remove_file(failed_check_marker(db_path)); // the marker's work is done; the set-aside copy is kept
                recovery = Some(format!("catalog failed its integrity check ({why}); set aside as {} and rebuilt fresh", aside.display()));
                damaged = Some(DamageNote { why, aside: aside.to_string_lossy().into_owned(), at: ts });
            }
        }

        Self::set_aside_strays(db_path);
        let conn = Connection::open(db_path)
            .with_context(|| format!("open catalog at {}", db_path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // The automatic checkpoint runs inside the commit that crosses it, with the writer
        // held (20-45 ms behind a flag press at the default 1000 pages): here it is only a
        // safety net, and the checkpoint thread does the work (checkpoint.rs, #595).
        conn.pragma_update(None, "wal_autocheckpoint", checkpoint::SAFETY_PAGES)?;
        conn.pragma_update(None, "journal_size_limit", checkpoint::JOURNAL_LIMIT)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // Wait, don't fail, on a lock. The app's own connections (the writer and the
        // read pool), a second Storylight started by mistake, and the dev tools and
        // examples that open the file share it, and without a timeout a write
        // collision returns SQLITE_BUSY immediately instead of waiting its short turn.
        conn.busy_timeout(BUSY_TIMEOUT)?;

        // Numbered migration ladder: reads the recorded version, applies only
        // the steps this catalog has not seen, stamps each after it commits,
        // and refuses a catalog from a newer build (finding #12).
        let mut conn = conn;
        note_open_step("pragmas", &mut step);
        schema::migrate(&mut conn, db_path)?;
        note_open_step("migrate", &mut step);
        // The files an older build left beside the catalog (.bak1-3, .pre-v<N>) go into catalog-backups\ (#88).
        let adopted = backup::adopt_old(db_path, chrono::Local::now().naive_local());
        if adopted > 0 {
            eprintln!("catalog backups: moved {adopted} older backup file(s) into {}", backup::dir_of(db_path).display());
        }

        // The read pool opens after the write connection has established WAL +
        // the -shm file, so the read-only connections can attach to it.
        note_open_step("backups", &mut step);
        let readers = ReadPool::open(db_path, READ_POOL_SIZE)?;
        note_open_step("read pool", &mut step);
        let checkpointer = std::sync::Arc::new(checkpoint::Checkpointer::new(db_path));
        let thread = {
            let cp = checkpointer.clone();
            storylight_threads::spawn_named("storylight-checkpoint", storylight_threads::Kind::Infrastructure, storylight_threads::Prio::Normal, move || cp.run(BUSY_TIMEOUT))
                .expect("spawn the checkpoint thread")
        };
        let cat = Self {
            conn: Mutex::new(conn),
            last_held: Default::default(),
            readers,
            db_path: db_path.to_path_buf(),
            committed: Default::default(),
            checkpointer,
            checkpoint_thread: Mutex::new(Some(thread)),
            vocabulary: Mutex::new(None),
        };

        // Seed labels (from the app-level defaults file) on a fresh catalog.
        cat.seed_labels(label_defaults)?;

        // Grouping keys move to the canonical dir spelling (#214 / #509). A failure
        // rolls the step back and must not stop the catalog opening: it is noted
        // for the startup log and tried again on the next open.
        if let Err(e) = cat.rekey_grouping_keys() {
            let _ = cat.meta_set("grouping_keys_rekey_error", &format!("{e:#}"));
        }

        // A rebuilt-after-corruption catalog re-registers collections by
        // walking the library root (breadcrumb file, since the DB can no
        // longer tell us).
        if recovery.is_some() {
            cat.rebuild_collections_from_breadcrumb();
        }
        // The user is told, on every screen, until they dismiss it (#87): the fact is kept in the new catalog's meta, not only logged.
        if let Some(note) = &damaged {
            if let Ok(json) = serde_json::to_string(note) {
                let _ = cat.meta_set(DAMAGE_KEY, &json);
            }
        }

        Ok((cat, recovery))
    }

    /// The note a damaged-and-rebuilt catalog left for the user (#87), until they dismiss it. None for a catalog that was never damaged
    /// or whose note was dismissed.
    pub fn damage_note(&self) -> Result<Option<DamageNote>> {
        Ok(self.meta_get(DAMAGE_KEY)?.and_then(|j| serde_json::from_str(&j).ok()))
    }

    /// Dismiss the damage note for good. The damaged copy itself is never touched.
    pub fn dismiss_damage_note(&self) -> Result<()> {
        self.meta_take(DAMAGE_KEY)?;
        Ok(())
    }

    /// Make every stored grouping key canonical.
    ///
    /// A grouping key is "<dir>|<anchor file>" with `dir` in `pathkey::canon`
    /// form. It is stored in `names`, `merges` and `splits` (scope 'grouping'), in
    /// `last_change` as "name:<key>". This rewrites the rows whose dir is not
    /// canonical; it runs on every open, is a no-op when nothing is stale, and so
    /// also catches an older exe still writing another spelling. History entries
    /// are not re-keyed: the history was not carried across the schema v15 change
    /// (JW: nothing is sacred before release), so none holds an old spelling.
    ///
    /// Before any row changes, every row it will rewrite or delete is saved in a
    /// meta row `grouping_keys_backup_<ms>`. When one grouping carries different
    /// names under several spellings, the most recently updated wins; each is
    /// recorded in the copy and in meta `grouping_keys_collisions` for the log.
    /// All of it is one transaction: on an error nothing changes.
    pub fn rekey_grouping_keys(&self) -> Result<()> {
        use serde_json::json;
        let canon = pathkey::canon_grouping_key;
        let mut conn = self.writer();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?; // #630

        // What would change, read first so the copy can be made before any write.
        let names: Vec<(String, String, f64)> = tx
            .prepare("SELECT key, name, updated_at FROM names WHERE scope='grouping'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, f64>(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let stale_names: Vec<&(String, String, f64)> = names.iter().filter(|(k, ..)| canon(k) != *k).collect();

        let merges: Vec<(i64, String)> = tx
            .prepare("SELECT id, keys FROM merges WHERE scope='grouping'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let stale_merges: Vec<(i64, String, Vec<String>)> = merges
            .into_iter()
            .filter_map(|(id, json)| {
                let keys: Vec<String> = serde_json::from_str(&json).ok()?;
                keys.iter().any(|k| canon(k) != *k).then_some((id, json, keys))
            })
            .collect();

        let splits: Vec<(String, String)> = tx
            .prepare("SELECT key, filename FROM splits WHERE scope='grouping'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let stale_splits: Vec<&(String, String)> = splits.iter().filter(|(k, _)| canon(k) != *k).collect();

        let changes: Vec<(String, String, String)> = tx
            .prepare("SELECT path, field, msg_id FROM last_change WHERE field='name' AND path LIKE 'name:%'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let stale_changes: Vec<&(String, String, String)> =
            changes.iter().filter(|(p, ..)| format!("name:{}", canon(&p["name:".len()..])) != *p).collect();

        if stale_names.is_empty()
            && stale_merges.is_empty()
            && stale_splits.is_empty()
            && stale_changes.is_empty()
        {
            tx.commit()?;
            return Ok(());
        }

        // The copy first: the rows exactly as they are.
        let backup = json!({
            "names": stale_names.iter().map(|(k, n, u)| json!({"key": k, "name": n, "updated_at": u})).collect::<Vec<_>>(),
            "merges": stale_merges.iter().map(|(id, j, _)| json!({"id": id, "keys": j})).collect::<Vec<_>>(),
            "splits": stale_splits.iter().map(|(k, f)| json!({"key": k, "filename": f})).collect::<Vec<_>>(),
            "last_change": stale_changes.iter().map(|(p, f, m)| json!({"path": p, "field": f, "msg_id": m})).collect::<Vec<_>>(),
        });
        // (collisions are found below, so the copy is written after the loop that
        // finds them but before any row changes: see `collisions` / `write_backup`.)

        // Two spellings of one grouping with different names: the most recently
        // updated wins; every one is recorded, in the copy and in a note the app logs.
        let mut collisions: Vec<String> = Vec::new();
        let mut by_key: std::collections::BTreeMap<String, Vec<&(String, String, f64)>> = std::collections::BTreeMap::new();
        for row in &names {
            by_key.entry(canon(&row.0)).or_default().push(row);
        }
        // The copy goes in before any row changes. Its collisions are worked out first.
        for (target, rows) in &by_key {
            if rows.iter().all(|(k, ..)| k == target) {
                continue;
            }
            let winner = rows.iter().max_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal)).unwrap();
            if rows.iter().any(|r| r.1 != winner.1) {
                for r in rows {
                    collisions.push(format!("{:?} was named {:?} (updated {}); kept {:?} for {:?}", r.0, r.1, r.2, winner.1, target));
                }
            }
        }
        let mut backup = backup;
        // Every row of every group that gets rewritten: the canonical row that
        // loses is deleted too, so it is copied as a row, not only noted.
        backup["names"] = json!(by_key
            .iter()
            .filter(|(target, rows)| rows.iter().any(|(k, ..)| k != *target))
            .flat_map(|(_, rows)| rows.iter())
            .map(|(k, n, u)| json!({"key": k, "name": n, "updated_at": u}))
            .collect::<Vec<_>>());
        backup["collisions"] = json!(collisions);
        let stamp = chrono::Utc::now().timestamp_millis();
        tx.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
            params![format!("grouping_keys_backup_{stamp}"), backup.to_string()],
        )?;
        if !collisions.is_empty() {
            tx.execute(
                "INSERT INTO meta(key,value) VALUES('grouping_keys_collisions', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = value || char(10) || excluded.value",
                [collisions.join("\n")],
            )?;
        }
        for (target, rows) in by_key {
            if rows.iter().all(|(k, ..)| *k == target) {
                continue; // nothing stale in this group
            }
            let winner = rows.iter().max_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal)).unwrap();
            for (k, ..) in &rows {
                tx.execute("DELETE FROM names WHERE scope='grouping' AND key=?1", [k])?;
            }
            tx.execute(
                "INSERT INTO names(scope,key,name,updated_at) VALUES('grouping',?1,?2,?3)",
                params![target, winner.1, winner.2],
            )?;
        }

        for (id, _, keys) in &stale_merges {
            let mut mapped: Vec<String> = Vec::new();
            for k in keys {
                let k = canon(k);
                if !mapped.contains(&k) {
                    mapped.push(k);
                }
            }
            tx.execute("UPDATE merges SET keys=?2 WHERE id=?1", params![id, serde_json::to_string(&mapped)?])?;
        }
        for (key, filename) in &stale_splits {
            tx.execute("DELETE FROM splits WHERE scope='grouping' AND key=?1 AND filename=?2", params![key, filename])?;
            tx.execute(
                "INSERT OR IGNORE INTO splits(scope,key,filename) VALUES('grouping',?1,?2)",
                params![canon(key), filename],
            )?;
        }
        for (path, field, msg_id) in &stale_changes {
            let target = format!("name:{}", canon(&path["name:".len()..]));
            tx.execute("DELETE FROM last_change WHERE path=?1 AND field=?2", params![path, field])?;
            // Both spellings carried a guard: the newer message is not knowable, keep what is there.
            tx.execute("INSERT OR IGNORE INTO last_change(path,field,msg_id) VALUES(?1,?2,?3)", params![target, field, msg_id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The verdict at OPEN (#949): only what is found without reading the file. A catalog a check left a marker for on the last launch
    /// ([`Catalog::record_failed_check`]) is damaged; a file SQLite will not read its first page of is damaged (`NotADatabase`, `Corrupt`);
    /// one that could not be read for another reason (locked, a disk error) is `Err`. The whole-file `quick_check` is NOT run here: it
    /// took 7.4 s on a 319 MB catalog and held the splash back; it runs after the launch ([`Catalog::background_check`]).
    /// `Ok(None)`: no sign of damage. `Ok(Some(why))`: damaged.
    fn integrity_verdict(db_path: &Path) -> Result<Option<String>> {
        use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
        let damaged = |e: &rusqlite::Error| matches!(e, rusqlite::Error::SqliteFailure(f, _) if matches!(f.code, DatabaseCorrupt | NotADatabase));
        let marked = read_failed_check_marker(db_path).0;
        let conn = Connection::open(db_path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        match conn.query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0)) {
            Ok(_) => Ok(marked.map(|why| format!("found on the last launch: {}", why.trim()))),
            Err(e) if damaged(&e) => Ok(Some(e.to_string())),
            Err(e) => Err(e.into()),
        }
    }

    /// The whole-file check (#949), for a thread after the launch: `PRAGMA quick_check` on a connection of its own (`quick_check`, not
    /// `integrity_check`, finding #24: it skips the index cross-verification and still finds the structural damage the rebuild acts on).
    /// `Ok(None)`: sound. `Ok(Some(why))`: damaged. Reads the whole file: seconds on a large catalog, so never on the launch path.
    pub fn background_check(db_path: &Path) -> Result<Option<String>> {
        use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
        let damaged = |e: &rusqlite::Error| matches!(e, rusqlite::Error::SqliteFailure(f, _) if matches!(f.code, DatabaseCorrupt | NotADatabase));
        let conn = Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        match conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)) {
            Ok(v) if v == "ok" => Ok(None),
            Ok(v) => Ok(Some(format!("quick_check: {v}"))),
            Err(e) if damaged(&e) => Ok(Some(e.to_string())),
            Err(e) => Err(e.into()),
        }
    }

    /// A background check found damage: leave a marker beside the catalog, so the NEXT open sets it aside and rebuilds, as an open that
    /// found the damage itself would (the live catalog cannot be moved while it is open). The marker is a small text file with the verdict;
    /// the open removes it once the damaged catalog is set aside. Nothing is deleted here.
    pub fn record_failed_check(db_path: &Path, why: &str) -> std::io::Result<()> {
        std::fs::write(failed_check_marker(db_path), why)
    }

    /// Move the damaged catalog and its -wal and -shm to `aside` (and `aside-wal`, `aside-shm`). Nothing is deleted; if the
    /// catalog itself cannot be moved nothing has changed.
    /// On failure the error says whether everything moved so far was put back (then nothing has changed).
    fn set_aside(db_path: &Path, aside: &Path) -> std::result::Result<(), (anyhow::Error, bool)> {
        let beside = |p: &Path, suffix: &str| {
            let mut s = p.as_os_str().to_owned();
            s.push(suffix);
            PathBuf::from(s)
        };
        // The log and the shared-memory file go FIRST, the catalog last (#965): a kill between the moves then leaves the catalog in place, and
        // the failed-check marker the caller wrote first makes the next open redo the set-aside under the same name (the catalog may pass its
        // check alone, having lost only its log). The other order left a log beside NO catalog, which a fresh catalog's open could replay.
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        for suffix in ["-wal", "-shm"] {
            let from = beside(db_path, suffix);
            if from.exists() {
                let to = Self::free_name(&beside(aside, suffix));
                if let Err(e) = std::fs::rename(&from, &to) {
                    let restored = Self::move_back(&moved);
                    return Err((anyhow::Error::new(e).context(format!("move {}", from.display())), restored));
                }
                moved.push((from, to));
            }
        }
        let aside = Self::free_name(aside);
        if let Err(e) = std::fs::rename(db_path, &aside) {
            let restored = Self::move_back(&moved); // the catalog could not be moved: put its log back, so nothing has changed
            return Err((anyhow::Error::new(e).context(format!("move {} to {}", db_path.display(), aside.display())), restored));
        }
        Ok(())
    }

    /// `path` if nothing is there, else `path.2`, `path.3`, ...: a set-aside never replaces what is already under a name (on Windows a rename
    /// replaces its target, and a redo may find the first try's log under the very name it wants; #965).
    fn free_name(path: &Path) -> PathBuf {
        if !path.exists() {
            return path.to_path_buf();
        }
        (2..)
            .map(|n| {
                let mut s = path.as_os_str().to_owned();
                s.push(format!(".{n}"));
                PathBuf::from(s)
            })
            .find(|p| !p.exists())
            .expect("an unused name")
    }

    /// Put files moved by [`Self::set_aside`] back where they were (best effort: a failure leaves them where they are, and nothing is deleted).
    /// Returns whether every one went back.
    fn move_back(moved: &[(PathBuf, PathBuf)]) -> bool {
        moved.iter().rev().fold(true, |all, (from, to)| std::fs::rename(to, from).is_ok() && all)
    }

    /// A -wal or -shm beside a catalog that is not there (a kill during an older build's set-aside, or a copied-away catalog) would be replayed into
    /// the fresh catalog the open is about to make. They are moved aside under a name that says so, never deleted (#965).
    fn set_aside_strays(db_path: &Path) {
        if db_path.exists() {
            return;
        }
        let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
        for suffix in ["-wal", "-shm"] {
            let mut s = db_path.as_os_str().to_owned();
            s.push(suffix);
            let from = PathBuf::from(s);
            if from.exists() {
                let mut to = from.as_os_str().to_owned();
                to.push(format!(".stray-{ts}"));
                if let Err(e) = std::fs::rename(&from, PathBuf::from(&to)) {
                    eprintln!("catalog: could not set aside the stray {}: {e}", from.display());
                }
            }
        }
    }

    #[cfg(test)]
    fn last_holder(&self) -> Option<timing::Holder> {
        self.last_held.get()
    }

    /// The write connection. Every INSERT/UPDATE/DELETE and every transaction
    /// goes through here; the mutex serializes writers (WAL permits only one).
    #[track_caller]
    fn writer(&self) -> WriterGuard<'_> {
        let site = std::panic::Location::caller();
        let asked = timing::requested();
        let line = timing::WriterWait::join();
        let waiting_since = std::time::Instant::now();
        let guard = self.lock_conn();
        drop(line);
        timing::note_wait(waiting_since.elapsed(), &self.last_held); // #1005
        timing::acquired(asked);
        WriterGuard {
            guard,
            checkpointer: &self.checkpointer,
            last_held: &self.last_held,
            _held: storylight_flight::span("catalog.write", "catalog"),
            hold: timing::Hold::begin(site),
            report: timing::HoldReport::none(site),
        }
    }

    /// The write connection's guard, recovered if a panic inside a transaction
    /// poisoned the mutex: refusing every later write would spread one bug to
    /// picks, edits and stacks until a restart (#389). A `Transaction` rolls back as
    /// the panic unwinds, but a raw BEGIN (or a panic before the `Transaction`
    /// exists) would leave the connection inside an open transaction that the next
    /// writer joins, so recovery rolls back whatever is still open.
    pub(crate) fn lock_conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| {
            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!("catalog: a panic in a transaction poisoned the write lock; recovered, and anything left open on it rolled back");
            }
            let conn = poisoned.into_inner();
            if !conn.is_autocommit() {
                let _ = conn.execute_batch("ROLLBACK");
            }
            conn
        })
    }

    /// A pooled read-only connection. Every pure-SELECT method uses this so
    /// reads run concurrently (WAL) instead of serializing on the write mutex.
    /// Read-modify-write methods stay on [`Catalog::writer`] — do NOT route a
    /// write through here (the connection is read-only and will reject it).
    fn reader(&self) -> ReadHandle<'_> {
        self.readers.get()
    }

    // ------------------------------------------------------------------ meta

    pub fn meta_get(&self, key: &str) -> Result<Option<String>> {
        // A reader, not the write lock: the keymap, the last location and the MCP tools list read meta, and none should wait behind a
        // long write transaction (CAT-17).
        Ok(self
            .reader()
            .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
            .optional()?)
    }

    /// Read a meta value and remove it: for a note meant to be reported once.
    pub fn meta_take(&self, key: &str) -> Result<Option<String>> {
        let conn = self.writer();
        let v: Option<String> =
            conn.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0)).optional()?;
        if v.is_some() {
            conn.execute("DELETE FROM meta WHERE key=?1", [key])?;
        }
        Ok(v)
    }

    /// Every meta entry whose key starts with `prefix`: `(key, value)`, by key.
    pub fn meta_prefixed(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        // A read: on a reader connection, never the writer (#1014 1b: it held the writer 311 ms at startup, and an early flag press waited behind it).
        // It sees what `meta_set` committed; nothing here reads a write of its own that is still open.
        let conn = self.reader();
        let mut st = conn.prepare("SELECT key, value FROM meta WHERE substr(key, 1, length(?1)) = ?1 ORDER BY key")?;
        let rows = st.query_map([prefix], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The meta key a collection's grouping parameters (the Similarity slider) are kept under: by the collection's uuid, so a
    /// renamed or moved folder keeps its value (#304).
    fn stacking_params_key(&self, collection_path: &str) -> Result<Option<String>> {
        let uuid: Option<String> = self
            .reader()
            .query_row("SELECT uuid FROM collections WHERE path=?1", [pathkey::canon_keep_case(collection_path)], |r| r.get(0))
            .optional()?;
        Ok(uuid.map(|u| format!("similarity:{u}")))
    }

    /// The grouping parameters (`max_distance`, `gap_secs`) chosen for this collection, or `None` when none was chosen (the
    /// defaults apply).
    pub fn stacking_params_get(&self, collection_path: &str) -> Result<Option<(u32, i64)>> {
        let Some(key) = self.stacking_params_key(collection_path)? else { return Ok(None) };
        Ok(self.meta_get(&key)?.and_then(|v| {
            let v: serde_json::Value = serde_json::from_str(&v).ok()?;
            Some((u32::try_from(v.get("max_distance")?.as_u64()?).ok()?, v.get("gap_secs")?.as_i64()?))
        }))
    }

    /// Remember the grouping parameters chosen for this collection. A collection that is not registered keeps nothing.
    pub fn stacking_params_set(&self, collection_path: &str, max_distance: u32, gap_secs: i64) -> Result<()> {
        let Some(key) = self.stacking_params_key(collection_path)? else { return Ok(()) };
        self.meta_set(&key, &serde_json::json!({ "max_distance": max_distance, "gap_secs": gap_secs }).to_string())
    }

    /// The content key of the file at `path` (#50, [`ing::contentkey`]), remembered beside the file's modified time and size, so a
    /// normal call is one lookup and a file whose stamp changed pays the ~12 ms to hash its ends again. `fresh` is true when this call
    /// computed it (the first time for the file, or after its stamp changed): the moment a cache adopts the entries it holds under
    /// the file's older key.
    pub fn content_key(&self, path: &Path) -> Result<ContentKey> {
        let md = std::fs::metadata(path).with_context(|| format!("stat {}", path.display()))?;
        let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        let slot = format!("content_key:{}", pathkey::canon(&path.to_string_lossy()));
        let stamp = format!("{mtime}:{}:", md.len());
        if let Some(stored) = self.meta_get(&slot)? {
            if let Some(key) = stored.strip_prefix(&stamp) {
                return Ok(ContentKey { key: key.to_string(), fresh: false });
            }
        }
        let key = ing::contentkey::content_key(path).with_context(|| format!("read {}", path.display()))?;
        self.meta_set(&slot, &format!("{stamp}{key}"))?;
        Ok(ContentKey { key, fresh: true })
    }

    /// The content key of `path` if it is remembered and the file is as it was stamped; never reads the file's contents (#50).
    pub fn content_key_peek(&self, path: &Path) -> Option<String> {
        let md = std::fs::metadata(path).ok()?;
        let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        let stored = self.meta_get(&format!("content_key:{}", pathkey::canon(&path.to_string_lossy()))).ok()??;
        stored.strip_prefix(&format!("{mtime}:{}:", md.len())).map(str::to_string)
    }

    /// Every content key the catalog remembers (#795), read on a reader: `content key -> the paths that have it` and the set of sizes among
    /// them (a key starts with its size in hex). Entries are whatever was ever keyed, library photos AND any other file a cache keyed (a
    /// card's, for its thumbnails): the caller keeps only what lies in a collection. The sizes let a card file whose size is not here be ruled
    /// out without reading it.
    pub fn library_key_index(&self) -> Result<LibraryKeys> {
        let conn = self.reader();
        // "content_key:" up to the next character (';' follows ':'): an index range, not a scan of the meta table
        let mut st = conn.prepare("SELECT key, value FROM meta WHERE key >= 'content_key:' AND key < 'content_key;'")?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = LibraryKeys::default();
        for (slot, value) in rows {
            let Some(path) = slot.strip_prefix("content_key:") else { continue };
            // "<mtime>:<size>:<key>"
            let Some(key) = value.splitn(3, ':').nth(2) else { continue };
            if let Some(size) = key.split('-').next().and_then(|h| u64::from_str_radix(h, 16).ok()) {
                out.sizes.insert(size);
            }
            out.by_key.entry(key.to_string()).or_default().push(path.to_string());
        }
        Ok(out)
    }

    /// The paths of photos in the catalog that have no remembered content key, at most `limit` (#795): the Import screen queues them for the
    /// background key chore, so a card file can be matched against them later.
    pub fn photos_without_key(&self, limit: usize) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut st = conn.prepare(
            "SELECT p.path FROM photos p WHERE NOT EXISTS (SELECT 1 FROM meta m WHERE m.key = 'content_key:' || lower(replace(p.path, char(92), '/'))) LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        self.writer().execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------- settings

    pub fn settings(&self) -> ing::Settings {
        // Defaults when there is nothing stored; and when something is stored but cannot be read, the defaults AND a line in the
        // log, so a reset library root is not a mystery (CAT-41).
        let stored = match self.reader().query_row("SELECT value FROM settings WHERE key='app'", [], |r| r.get::<_, String>(0)).optional() {
            Ok(v) => v,
            Err(e) => {
                eprintln!("settings: could not read the stored settings ({e}); using the defaults");
                return ing::Settings::default();
            }
        };
        let Some(json) = stored else { return ing::Settings::default() };
        Self::parse_settings(&json)
    }

    /// The stored blob as settings. One that does not parse whole is read field by field (a field of the wrong type, say a folder list written by another
    /// build, costs only that field), so the library root, the Overflow places and every other setting that can be read survive (#896: this runs on the
    /// real settings at the first launch of a build that adds the folder list); only a blob that is not a JSON object reads as the defaults.
    fn parse_settings(json: &str) -> ing::Settings {
        let Ok(blob @ serde_json::Value::Object(_)) = serde_json::from_str::<serde_json::Value>(json) else {
            eprintln!("settings: the stored settings are not an object; using the defaults");
            return ing::Settings::default();
        };
        let first = match ing::Settings::from_stored(&blob) {
            Ok(s) => return s,
            Err(e) => e,
        };
        let (mut good, mut bad) = (serde_json::Map::new(), Vec::new());
        for (k, v) in blob.as_object().into_iter().flatten() {
            if ing::Settings::stored_field_reads(k, v) {
                good.insert(k.clone(), v.clone());
            } else {
                bad.push(k.as_str());
            }
        }
        eprintln!("settings: the stored settings do not parse whole ({first}); kept every field that reads, defaulted: {}", bad.join(", "));
        ing::Settings::from_stored(&serde_json::Value::Object(good)).unwrap_or_default()
    }

    pub fn save_settings(&self, s: &ing::Settings) -> Result<()> {
        // the list is what is stored; the keys older builds read go beside it (#1137)
        let s = &s.clone().normalized();
        let json = serde_json::to_string(&s.to_stored()?)?;
        self.writer().execute(
            "INSERT INTO settings(key,value) VALUES('app',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [json],
        )?;
        // Breadcrumb: the DB must never be the only place that knows where the photos live (it's what a corruption rebuild starts from). Written when
        // the list is empty too, so an old list cannot come back. Whole or not at all: a temp file renamed into place (CAT-23). A failure is logged,
        // not fatal: the breadcrumb is a backup of the setting, not the setting.
        if let Some(dir) = self.db_path.parent() {
            let (tmp, to) = (dir.join(format!("{BREADCRUMB}.tmp")), dir.join(BREADCRUMB));
            let crumb = Breadcrumb { folders: s.list().to_vec(), import_destination: s.import_destination.clone() };
            let written = serde_json::to_string(&crumb).map_err(std::io::Error::from).and_then(|j| std::fs::write(&tmp, j)).and_then(|_| std::fs::rename(&tmp, &to));
            if let Err(e) = written {
                eprintln!("settings: could not write the folder-list breadcrumb {}: {e}", to.display());
            }
        }
        Ok(())
    }

    // ----------------------------------------------------------- collections

    /// Every collection the catalog knows: (path, name, source), insertion order.
    pub fn collections(&self) -> Result<Vec<(String, String, String, Option<String>)>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT path, name, source, cover_path FROM collections WHERE removed_at IS NULL ORDER BY id")?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The collections that hold a raw photo whose camera info (the EXIF the library reads when a collection is opened) was
    /// never stored: the paths a startup or an import should queue for their camera-info pass (#724). Raws only (a JPEG's
    /// facts are not read, by design), and not a photo that failed to decode (it would be tried again every start for
    /// nothing). In collection order, each once.
    pub fn collections_lacking_camera_info(&self) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut st = conn.prepare(
            "SELECT c.path, p.filename FROM photos p JOIN collections c ON c.id = p.collection_id
             WHERE p.exif IS NULL AND p.decode_error IS NULL ORDER BY c.id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out: Vec<String> = Vec::new();
        for (path, filename) in rows {
            if ing::is_raw_path(Path::new(&filename)) && !out.contains(&path) {
                out.push(path);
            }
        }
        Ok(out)
    }

    /// Pin (or, with `None`, clear) the frame a collection's tile shows —
    /// otherwise it's the earliest-modified frame in the folder, recomputed
    /// live on every describe. Matched by path (NOCASE, like the table's own
    /// unique constraint), not id, since callers work in paths throughout.
    pub fn collection_set_cover(&self, path: &str, cover_path: Option<&str>) -> Result<()> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon_keep_case(path);
        self.writer().execute(
            "UPDATE collections SET cover_path=?2 WHERE path=?1 COLLATE NOCASE",
            params![path, cover_path],
        )?;
        Ok(())
    }

    /// Register a collection if its path is new (NOCASE); returns its id.
    pub fn collection_add(&self, path: &str, name: &str, source: &str) -> Result<i64> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon_keep_case(path);
        let conn = self.writer();
        let n = conn.execute(
            "INSERT INTO collections(path,name,source) VALUES(?1,?2,?3)
             ON CONFLICT(path) DO NOTHING",
            params![path, name, source],
        )?;
        if n > 0 && source == "import" {
            conn.execute(NEW_IMPORT_STATUS, params![path])?; // #922: a new import starts at the first status
        }
        let id: i64 =
            conn.query_row("SELECT id FROM collections WHERE path=?1", [path], |r| r.get(0))?;
        Ok(id)
    }


    /// Rename the collection row at `path`, if any.
    pub fn collection_rename(&self, path: &str, name: &str) -> Result<()> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon_keep_case(path);
        self.writer()
            .execute("UPDATE collections SET name=?2 WHERE path=?1", params![path, name])?;
        Ok(())
    }

    /// Point an import at the folder its photos were moved to, and move the collection and everything
    /// keyed by its paths with it, in ONE transaction (#276): the import record, the collection, its
    /// photos, edits and recents, the cover, and the last-change marks. Refused, with nothing changed, when
    /// the new folder is already a collection or already has photo rows or edits (a row there used to be
    /// skipped by `UPDATE OR IGNORE`, stranding the old row with its flag under a folder that is gone).
    /// The edit stamps do not move with the path: a relink is not an edit, so a sidecar written before it
    /// still looks current to the seed.
    pub fn relink_import(&self, key: &str, new_path: &str) -> Result<()> {
        let rec = self.import_get(key)?.ok_or_else(|| anyhow::anyhow!("No import record for this event."))?;
        let old_path = pathkey::canon_keep_case(&rec.destination);
        let new_path_kept = pathkey::canon_keep_case(new_path);
        let old_prefix = pathkey::dir_prefix(&old_path);
        let new_prefix = pathkey::dir_prefix(&new_path_kept);

        let mut conn = self.writer();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?; // reads, then writes (#634)
        if old_prefix.as_str() != new_prefix.as_str() {
            let taken: bool = tx
                .query_row("SELECT 1 FROM collections WHERE path=?1 COLLATE NOCASE", [&new_path_kept], |_| Ok(true))
                .optional()?
                .unwrap_or(false);
            anyhow::ensure!(!taken, "{new_path} is already a collection in Storylight; remove it there first, or choose another folder.");
            let mut rows = 0i64;
            for table in ["photos", "develop_edits"] {
                rows += tx.query_row(
                    &format!("SELECT count(*) FROM {table} WHERE substr(path, 1, length(?1)) = ?1"),
                    [new_prefix.as_str()],
                    |r| r.get::<_, i64>(0),
                )?;
            }
            anyhow::ensure!(rows == 0, "{new_path} already has {rows} photo or edit rows in Storylight; relinking would strand the old ones. Remove them first, or choose another folder.");
        }
        let n = tx.execute("UPDATE imports SET destination=?2 WHERE key=?1", params![key, new_path])?;
        anyhow::ensure!(n == 1, "No import record for this event.");
        tx.execute("UPDATE collections SET path=?2 WHERE path=?1", params![old_path, new_path_kept])?;
        // The collection's own recents row is its folder, not a file under it: the prefix below misses it.
        tx.execute(
            "UPDATE OR IGNORE recents SET path=?2 WHERE kind='collection' AND path=?1 COLLATE NOCASE",
            params![old_path, new_path_kept],
        )?;
        // Re-root every path-keyed row. `substr` past the old prefix keeps the rest of the path
        // (subfolders and filename). The edit stamps are put back after: the path column is content, so
        // moving it would bump them.
        tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS relink_stamps(tbl TEXT NOT NULL, path TEXT NOT NULL, edited_at REAL, PRIMARY KEY(tbl, path)); DELETE FROM relink_stamps;")?;
        for table in ["photos", "develop_edits"] {
            tx.execute(
                &format!(
                    "INSERT INTO relink_stamps SELECT '{table}', ?2 || substr(path, length(?1) + 1), edited_at FROM {table}
                     WHERE substr(path, 1, length(?1)) = ?1"
                ),
                params![old_prefix.as_str(), new_prefix.as_str()],
            )?;
        }
        for (table, column) in [("photos", "path"), ("develop_edits", "path"), ("recents", "path"), ("last_change", "path"), ("tag_edits", "path"), ("score_edits", "path"), ("shortlist", "path"), ("auto_runs", "path")] {
            tx.execute(
                &format!(
                    "UPDATE OR IGNORE {table} SET {column} = ?2 || substr({column}, length(?1) + 1)
                     WHERE substr({column}, 1, length(?1)) = ?1"
                ),
                // NOT canon()'d again: `dir_prefix` already carries the trailing separator that stops this
                // from also re-rooting a sibling collection whose name starts the same way (finding #8).
                params![old_prefix.as_str(), new_prefix.as_str()],
            )?;
        }
        for table in ["photos", "develop_edits"] {
            tx.execute(
                &format!(
                    "UPDATE {table} SET edited_at = (SELECT s.edited_at FROM relink_stamps s WHERE s.tbl='{table}' AND s.path={table}.path)
                     WHERE path IN (SELECT path FROM relink_stamps WHERE tbl='{table}')"
                ),
                [],
            )?;
        }
        tx.execute_batch("DROP TABLE relink_stamps;")?;
        tx.execute(
            "UPDATE collections SET cover_path = ?2 || substr(cover_path, length(?1) + 1)
             WHERE lower(replace(substr(cover_path, 1, length(?1)), char(92), '/')) = ?1",
            params![old_prefix.as_str(), new_prefix.as_str()],
        )?;
        // What still names the old folder (#660): the grouping names (`<collection dir>|<anchor file>`), the last-change
        // marks of names, covers and orders (`name:`, `cover:`, `order:` + the same), and the history's own text, whose
        // JSON holds photo and collection paths and whose `image:<path>` scope is a photo's Develop history.
        let reroot = PathReroot::new(&old_path, &new_path_kept);
        let names: Vec<(String, String, String)> = {
            let mut st = tx.prepare("SELECT scope, key, name FROM names WHERE instr(lower(key), ?1) > 0")?;
            let rows = st.query_map([reroot.old_canon.as_str()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for (scope, key, name) in names {
            if let Some(new_key) = reroot.string(&key) {
                tx.execute("DELETE FROM names WHERE scope=?1 AND key=?2", params![scope, key])?;
                tx.execute(
                    "INSERT INTO names(scope, key, name) VALUES(?1, ?2, ?3) ON CONFLICT(scope, key) DO UPDATE SET name=excluded.name",
                    params![scope, new_key, name],
                )?;
            }
        }
        let marks: Vec<(String, String)> = {
            let mut st = tx.prepare(
                "SELECT path, field FROM last_change WHERE (path LIKE 'name:%' OR path LIKE 'order:%' OR path LIKE 'cover:%') AND instr(lower(path), ?1) > 0",
            )?;
            let rows = st.query_map([reroot.old_canon.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for (path, field) in marks {
            if let Some(new_path) = reroot.string(&path) {
                tx.execute("UPDATE OR IGNORE last_change SET path=?3 WHERE path=?1 AND field=?2", params![path, field, new_path])?;
            }
        }
        let entries: Vec<(i64, String, String, String, String)> = {
            let mut st = tx.prepare(
                "SELECT id, scope, op, inverse, prev FROM history
                 WHERE instr(lower(scope), ?1) > 0 OR instr(lower(op), ?1) > 0 OR instr(lower(inverse), ?1) > 0 OR instr(lower(prev), ?1) > 0",
            )?;
            let rows = st.query_map([reroot.old_canon.as_str()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for (id, scope, op, inverse, prev) in entries {
            let scope = reroot.string(&scope).unwrap_or(scope);
            tx.execute(
                "UPDATE history SET scope=?2, op=?3, inverse=?4, prev=?5 WHERE id=?1",
                params![id, scope, reroot.json_text(&op), reroot.json_text(&inverse), reroot.json_text(&prev)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The collection that is `photo_path`'s own folder (case-insensitive; a
    /// drive-root collection is stored with its trailing '/').
    fn collection_for_photo(conn: &Connection, photo_path: &str) -> Option<i64> {
        let folder = pathkey::parent(&pathkey::canon(photo_path))?.to_string();
        conn.query_row("SELECT id FROM collections WHERE rtrim(lower(path), '/') = ?1", [folder], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    // ------------------------------------------------------------------ flags

    /// Pick/reject flags for photos under `dir`, keyed by lowercased absolute
    /// path (the shape the UI's flagMap expects).
    /// Record that a decoder could not read this file, so we neither retry
    /// the (expensive, panicking) decode nor leave the user staring at a
    /// placeholder with no explanation. Creates the photo row, if the file is in a registered collection and has
    /// never been seen — a thumbnail request can arrive before any scan.
    pub fn set_decode_error(&self, path: &str, reason: &str) -> Result<()> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon(path);
        let key = pathkey::canon(path);
        if CatalogTx::gone_from_its_folder(&key) {
            return Ok(()); // a move took the file: no row at the old path (#486)
        }
        let filename = std::path::Path::new(path)
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        let conn = self.writer();
        // A row is made only for a photo of a registered collection (#261): a card file or a stray folder would
        // become a phantom frame with a badge nobody can explain. One that is already there is still marked.
        if Self::collection_for_photo(&conn, &key).is_some() {
            conn.execute(
                "INSERT INTO photos(path, filename, decode_error, edited_at) VALUES(?1, ?2, ?3, 0)
                 ON CONFLICT(path) DO UPDATE SET decode_error=excluded.decode_error",
                params![key, filename, reason],
            )?;
        } else {
            conn.execute("UPDATE photos SET decode_error=?2 WHERE path=?1", params![key, reason])?;
        }
        Ok(())
    }

    /// The recorded decode failure for one file, if any.
    pub fn decode_error(&self, path: &str) -> Result<Option<String>> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon(path);
        Ok(self
            .reader()
            .query_row(
                "SELECT decode_error FROM photos WHERE path=?1",
                [pathkey::canon(path)],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            // an empty reason is the recycle's "forget" (set_decode_error with ""): no error, so a restored file is probed again
            .filter(|why| !why.is_empty()))
    }

    /// Every file in the catalog the decoder has refused. Home shows tiles
    /// from many collections at once, so it can't scope the query to one.
    pub fn decode_errors_all(&self) -> Result<BTreeMap<String, String>> {
        let conn = self.reader();
        let mut st = conn
            .prepare("SELECT path, decode_error FROM photos WHERE decode_error IS NOT NULL AND decode_error != ''")?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().map(|(p, e)| (pathkey::canon(&p), e)).collect())
    }

    /// Every file under `dir` the decoder has refused, as lowercased paths.
    /// The UI marks these tiles rather than showing an empty placeholder.
    pub fn decode_errors_under(&self, dir: &str) -> Result<BTreeMap<String, String>> {
        let prefix = pathkey::dir_prefix(dir);
        let Some(upper) = prefix_upper(&prefix) else {
            return Ok(BTreeMap::new());
        };
        let conn = self.reader();
        // A range on the UNIQUE(path) index, as `images_of` reads it, not a scan of every photo of the catalog.
        let mut st = conn.prepare(
            "SELECT path, decode_error FROM photos
             WHERE path >= ?1 AND path < ?2
               AND decode_error IS NOT NULL AND decode_error != ''",
        )?;
        let rows = st
            .query_map([prefix.as_str(), upper.as_str()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().map(|(p, e)| (pathkey::canon(&p), e)).collect())
    }

    /// Remember that these copies failed the background verify (#565): `(path, reason)` for each. Only a
    /// photo the catalog already has is marked (the landed files have rows); no row is made for a path it has
    /// never seen. Returns how many were marked. Not an edit: `edited_at` and the sidecar are left alone.
    pub fn set_verify_failed(&self, rows: &[(String, String)]) -> Result<usize> {
        let conn = self.writer();
        let mut marked = 0;
        for (path, reason) in rows {
            marked += conn.execute("UPDATE photos SET verify_failed=?2 WHERE path=?1", params![pathkey::canon(path), reason])?;
        }
        Ok(marked)
    }

    /// Dismiss a photo's failed-copy mark.
    pub fn clear_verify_failed(&self, path: &ing::location::File) -> Result<()> {
        self.writer().execute("UPDATE photos SET verify_failed=NULL, verify_source=NULL WHERE path=?1", [path.key()])?;
        Ok(())
    }

    /// Remember which card file each marked copy was made from (#661): `(path, source)`, the source being the card file's key, size and
    /// hash. Only a photo that has a mark takes one.
    pub fn set_verify_sources(&self, rows: &[(String, String)]) -> Result<usize> {
        let conn = self.writer();
        let mut n = 0;
        for (path, source) in rows {
            n += conn.execute("UPDATE photos SET verify_source=?2 WHERE path=?1 AND verify_failed IS NOT NULL", params![pathkey::canon(path), source])?;
        }
        Ok(n)
    }

    /// A clean copy of the card file `source` now sits in `folder` (#661): clear the failed-copy mark of every copy in that folder that was
    /// made from the same card file (the same key, size and hash). Another photo with the same name has another source and keeps its mark.
    /// Returns the path and file name of each cleared. The files are untouched, and so are `edited_at` and the sidecar.
    pub fn replace_verify_failed(&self, folder: &str, source: &str) -> Result<Vec<(String, String)>> {
        let conn = self.writer();
        let folder = pathkey::canon(folder);
        let mut st = conn.prepare("SELECT path, filename FROM photos WHERE verify_source=?1 AND verify_failed IS NOT NULL")?;
        let found = st.query_map([source], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        drop(st);
        let mut cleared = Vec::new();
        for (path, filename) in found {
            let path = pathkey::canon(&path);
            if pathkey::parent(&path) != Some(pathkey::trim_trailing(&folder)) {
                continue;
            }
            conn.execute("UPDATE photos SET verify_failed=NULL, verify_source=NULL WHERE path=?1", [&path])?;
            cleared.push((path, filename));
        }
        Ok(cleared)
    }

    /// The photos under `dir` whose copy failed the verify, by canonical path, with the reason.
    pub fn verify_failed_under(&self, dir: &str) -> Result<BTreeMap<String, String>> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        let mut st = conn.prepare(
            "SELECT path, verify_failed FROM photos
             WHERE verify_failed IS NOT NULL AND substr(lower(path), 1, length(?1)) = ?1",
        )?;
        let rows = st
            .query_map([prefix.as_str()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().map(|(p, e)| (pathkey::canon(&p), e)).collect())
    }

    /// Every photo in the catalog whose copy failed the verify (Home shows tiles from many collections).
    pub fn verify_failed_all(&self) -> Result<BTreeMap<String, String>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT path, verify_failed FROM photos WHERE verify_failed IS NOT NULL")?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().map(|(p, e)| (pathkey::canon(&p), e)).collect())
    }

    /// The captions of the photos under `dir` (the whole catalog when `dir` is empty), by canonical
    /// path; only photos that have one (#529).
    pub fn captions_under(&self, dir: &str) -> Result<BTreeMap<String, String>> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        let mut out = BTreeMap::new();
        let mut st = conn.prepare("SELECT path, caption FROM photos WHERE caption IS NOT NULL AND caption != '' AND path >= ?1 AND path < ?2")?;
        let (lo, hi) = match prefix_upper(&prefix) {
            Some(upper) if !dir.trim().is_empty() => (prefix.as_str().to_string(), upper),
            _ => (String::new(), String::from("\u{10ffff}")),
        };
        for row in st.query_map([lo.as_str(), hi.as_str()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (p, c) = row?;
            out.insert(p, c);
        }
        Ok(out)
    }

    /// The photos on a shortlist under `dir` (the whole catalog when `dir` is empty), by canonical path (#839). A collection's
    /// shortlist is the photos under its folder, as its flags are.
    pub fn shortlist_under(&self, dir: &str) -> Result<std::collections::BTreeSet<String>> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        let mut st = conn.prepare("SELECT path FROM shortlist WHERE path >= ?1 AND path < ?2")?;
        let (lo, hi) = match prefix_upper(&prefix) {
            Some(upper) if !dir.trim().is_empty() => (prefix.as_str().to_string(), upper),
            _ => (String::new(), String::from("\u{10ffff}")),
        };
        let mut out = std::collections::BTreeSet::new();
        for row in st.query_map([lo.as_str(), hi.as_str()], |r| r.get::<_, String>(0))? {
            out.insert(row?);
        }
        Ok(out)
    }

    /// The hand scores of the photos under `dir` (the whole catalog when `dir` is empty), by canonical path, in
    /// hundredths (#710).
    pub fn scores_under(&self, dir: &str) -> Result<BTreeMap<String, u16>> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        let mut st = conn.prepare("SELECT path, score FROM score_edits WHERE path >= ?1 AND path < ?2")?;
        let (lo, hi) = match prefix_upper(&prefix) {
            Some(upper) if !dir.trim().is_empty() => (prefix.as_str().to_string(), upper),
            _ => (String::new(), String::from("\u{10ffff}")),
        };
        let mut out = BTreeMap::new();
        for row in st.query_map([lo.as_str(), hi.as_str()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (p, s) = row?;
            out.insert(p, s as u16);
        }
        Ok(out)
    }

    /// One photo's hand corrections of its tags (#691), by tag.
    pub fn tag_edits_of(&self, path: &ing::location::File) -> Result<BTreeMap<String, TagEdit>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT tag, edit FROM tag_edits WHERE path=?1")?;
        let mut out = BTreeMap::new();
        for row in st.query_map([path.key()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (t, e) = row?;
            if let Some(e) = TagEdit::parse(&e) {
                out.insert(t, e);
            }
        }
        Ok(out)
    }

    /// The hand corrections of the tags of the photos under `dir` (the whole catalog when `dir` is empty), by
    /// canonical path, then tag (#691).
    pub fn tag_edits_under(&self, dir: &str) -> Result<BTreeMap<String, BTreeMap<String, TagEdit>>> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        let mut out: BTreeMap<String, BTreeMap<String, TagEdit>> = BTreeMap::new();
        let mut st = conn.prepare("SELECT path, tag, edit FROM tag_edits WHERE path >= ?1 AND path < ?2")?;
        let (lo, hi) = match prefix_upper(&prefix) {
            Some(upper) if !dir.trim().is_empty() => (prefix.as_str().to_string(), upper),
            _ => (String::new(), String::from("\u{10ffff}")),
        };
        for row in st.query_map([lo.as_str(), hi.as_str()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
            let (p, t, e) = row?;
            if let Some(e) = TagEdit::parse(&e) {
                out.entry(p).or_default().insert(t, e);
            }
        }
        Ok(out)
    }

    /// The colour labels of the photos under `dir`, keyed by canonical path, as the colour word (red ... purple).
    pub fn labels_under(&self, dir: &str) -> Result<BTreeMap<String, String>> {
        const WORDS: [&str; 5] = ["red", "yellow", "green", "blue", "purple"];
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        let mut st = conn.prepare("SELECT path, label_slot FROM photos WHERE label_slot IS NOT NULL AND path >= ?1 AND path < ?2")?;
        let (lo, hi) = (prefix.clone(), prefix_upper(&prefix).unwrap_or_else(|| "\u{10FFFF}".to_string()));
        let rows = st
            .query_map([lo.as_str(), hi.as_str()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(p, slot)| WORDS.get((slot - 1).max(0) as usize).map(|w| (pathkey::canon(&p), w.to_string())))
            .collect())
    }

    pub fn flags_under(&self, dir: &str) -> Result<BTreeMap<String, i8>> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        // A sargable prefix range on the UNIQUE(path) index, not a
        // `substr(lower(path))` scan of every row (finding #23). Paths are stored
        // canonical (lowercased, forward-slashed), so `[prefix, prefix_upper)`
        // on `path` selects exactly this directory subtree — a sibling dir like
        // `…/y2/` sorts at or past the upper bound and is excluded.
        let row = |r: &rusqlite::Row| -> rusqlite::Result<(String, i8)> {
            Ok((r.get(0)?, r.get(1)?))
        };
        let rows: Vec<(String, i8)> = match prefix_upper(&prefix) {
            Some(upper) => {
                let mut st = conn.prepare(
                    "SELECT path, flag FROM photos WHERE flag != 0 AND path >= ?1 AND path < ?2",
                )?;
                let v = st
                    .query_map([prefix.as_str(), upper.as_str()], row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                v
            }
            // Empty prefix (no directory to scope to): every flagged photo.
            None => {
                let mut st = conn.prepare("SELECT path, flag FROM photos WHERE flag != 0")?;
                let v = st.query_map([], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
                v
            }
        };
        Ok(rows.into_iter().map(|(p, f)| (pathkey::canon(&p), f)).collect())
    }

    /// Stored, display-oriented pixel dimensions for photos under a collection
    /// folder, keyed by canonical path (#141). The EXIF pass writes these
    /// (schema v12) with the rotation already applied, so `height > width` means
    /// portrait and no caller has to re-consult the orientation tag.
    ///
    /// Exists so the UI can stop *probing* aspect ratios — loading a thumbnail
    /// off-DOM just to read `naturalWidth` — which cost a visible reflow on
    /// every drawer open and every Welcome render. Same sargable prefix range as
    /// [`Self::flags_under`]; rows with no dimensions yet are simply absent, and
    /// callers keep their old fallback for those.
    pub fn dims_under(&self, dir: &str) -> Result<BTreeMap<String, (u32, u32)>> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        let row = |r: &rusqlite::Row| -> rusqlite::Result<(String, u32, u32)> {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        };
        const COLS: &str = "SELECT path, width, height FROM photos \
                            WHERE width IS NOT NULL AND height IS NOT NULL AND width > 0 AND height > 0";
        let rows: Vec<(String, u32, u32)> = match prefix_upper(&prefix) {
            // Bound to a local before the block ends: the prepared statement is
            // a temporary, and the `MappedRows` borrowing it must be collected
            // and dropped while it is still alive.
            Some(upper) => {
                let mut st = conn.prepare(&format!("{COLS} AND path >= ?1 AND path < ?2"))?;
                let v = st.query_map([prefix.as_str(), upper.as_str()], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
                v
            }
            None => {
                let mut st = conn.prepare(COLS)?;
                let v = st.query_map([], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
                v
            }
        };
        Ok(rows.into_iter().map(|(p, w, h)| (pathkey::canon(&p), (w, h))).collect())
    }

    /// The shape-changing part of the stored develop edits of the photos under `dir` (#875), keyed by canonical path, as
    /// `[crop_left, crop_top, crop_right, crop_bottom, quarter_turns]`: the four insets are fractions of the upright photo,
    /// the turns are 0..3 on top of the camera's orientation. Only photos whose edit changes the SHAPE are listed (a crop
    /// of more than half a percent on a side, or an odd number of quarter turns); the caller combines it with
    /// [`Self::dims_under`] to get the shape the photo shows.
    pub fn crops_under(&self, dir: &str) -> Result<BTreeMap<String, [f32; 5]>> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        let (lo, hi) = match prefix_upper(&prefix) {
            Some(upper) if !dir.trim().is_empty() => (prefix.as_str().to_string(), upper),
            _ => (String::new(), String::from("\u{10ffff}")),
        };
        let mut st = conn.prepare("SELECT path, params FROM develop_edits WHERE path >= ?1 AND path < ?2")?;
        let rows = st
            .query_map([lo.as_str(), hi.as_str()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = BTreeMap::new();
        for (p, json) in rows {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else { continue };
            let f = |k: &str| v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0).clamp(0.0, 0.9) as f32;
            let turns = v.get("rotate_quarters").and_then(|x| x.as_i64()).unwrap_or(0).rem_euclid(4) as f32;
            let c = [f("crop_left"), f("crop_top"), f("crop_right"), f("crop_bottom"), turns];
            if c[..4].iter().any(|x| *x > 0.005) || (turns as i32) % 2 == 1 {
                out.insert(pathkey::canon(&p), c);
            }
        }
        Ok(out)
    }

    /// The stored display-oriented dimensions of exactly these photos (#1050: the Export screen's size estimate). A photo with none stored yet (the EXIF
    /// pass has not reached it) is simply absent. One prepared read; the keys are the canonical paths.
    pub fn dims_of(&self, paths: &[String]) -> Result<BTreeMap<String, (u32, u32)>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT width, height FROM photos WHERE path = ?1 AND width > 0 AND height > 0")?;
        let mut out = BTreeMap::new();
        for p in paths {
            let key = pathkey::canon(p);
            if let Some(wh) = st.query_row([key.as_str()], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?))).ok() {
                out.insert(key, wh);
            }
        }
        Ok(out)
    }

    /// Is a collection mostly portrait? `(portrait, landscape)` counts from the
    /// stored display-oriented dimensions (#141).
    ///
    /// The Welcome grid used to answer this by loading up to six of the
    /// collection's thumbnails off-DOM on every render just to read their
    /// `naturalWidth` — real image decodes, for a layout decision, on a screen
    /// that is meant to paint instantly. One aggregate replaces all of them.
    /// `(0, 0)` means the EXIF pass has not reached this folder; callers should
    /// keep whatever default they had.
    pub fn orientation_counts_under(&self, dir: &str) -> Result<(u32, u32)> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        const COLS: &str = "SELECT \
             SUM(CASE WHEN height > width THEN 1 ELSE 0 END), \
             SUM(CASE WHEN width >= height THEN 1 ELSE 0 END) \
             FROM photos WHERE width > 0 AND height > 0";
        let row = |r: &rusqlite::Row| -> rusqlite::Result<(Option<u32>, Option<u32>)> {
            Ok((r.get(0)?, r.get(1)?))
        };
        let (p, l) = match prefix_upper(&prefix) {
            Some(upper) => conn.query_row(
                &format!("{COLS} AND path >= ?1 AND path < ?2"),
                [prefix.as_str(), upper.as_str()],
                row,
            )?,
            None => conn.query_row(COLS, [], row)?,
        };
        let (mut p, mut l) = (p.unwrap_or(0), l.unwrap_or(0));
        // #925: a photo is counted by the shape it SHOWS, not the camera's: a crop and the quarter turns of its edit move it between the two
        let crops = self.crops_under(dir)?;
        if !crops.is_empty() {
            for (path, (w, h)) in self.dims_under(dir)? {
                let Some(c) = crops.get(&path) else { continue };
                let raw_portrait = h > w;
                let (mut sw, mut sh) = (w as f32, h as f32);
                if (c[4] as i32) % 2 == 1 {
                    std::mem::swap(&mut sw, &mut sh);
                }
                sw *= 1.0 - c[0] - c[2];
                sh *= 1.0 - c[1] - c[3];
                let shown_portrait = sh > sw;
                if raw_portrait && !shown_portrait {
                    p = p.saturating_sub(1);
                    l += 1;
                } else if !raw_portrait && shown_portrait {
                    l = l.saturating_sub(1);
                    p += 1;
                }
            }
        }
        Ok((p, l))
    }

    /// Set (or clear, with 0) the flag on one photo path. One UPSERT.
    /// `actor`/`seq` are the mutation origin (see [`CatalogTx::set_flag`]).
    pub fn set_flag(&self, path: &ing::location::File, flag: i8, actor: Actor, seq: SeqId) -> Result<()> {
        self.transaction(|tx| tx.set_flag(path, flag, actor, seq))
    }

    /// A scope's history, newest first: what is applied (undoable) and, marked
    /// `undone`, what could be redone. A photo's list has the library's steps on its edit too, as its undo does (#1141).
    pub fn history_list(&self, scope: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
        let conn = self.reader();
        if let Some(path) = scope.strip_prefix(PHOTO_SCOPE) {
            let mut st = conn.prepare(&format!("{HISTORY_SELECT} WHERE scope=?1"))?;
            let mut v = st.query_map([scope], HistoryEntry::from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            v.extend(library_develop_steps(&conn, &ChangeKey::photo_text(path))?);
            v.sort_by(|a, b| b.created_at.total_cmp(&a.created_at).then(b.id.cmp(&a.id)));
            v.truncate(limit);
            return Ok(v);
        }
        let mut st = conn.prepare(
            "SELECT id, scope, msg_id, topic, actor, label, op, inverse, prev, undone, created_at
             FROM history WHERE scope=?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let v = st
            .query_map(params![scope, limit as i64], HistoryEntry::from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    /// The changes of `scope`'s applied steps that name something, newest first (#1162). Only those rows are read and parsed:
    /// this is asked on every open of some collections, and a step over a whole shoot is a big row (500 of them took 100 ms).
    pub fn history_naming(&self, scope: &str) -> Result<Vec<Op>> {
        let conn = self.reader();
        let mut st = conn.prepare(r#"SELECT op FROM history WHERE scope=?1 AND undone=0 AND instr(op, '"op":"set_name"') > 0 ORDER BY id DESC"#)?;
        let rows = st.query_map([scope], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        rows.iter().map(|op| Ok(serde_json::from_str(op)?)).collect()
    }

    /// The mosaic of an HDR merge (#626 4c-2): the row the merge made, if it has one.
    pub fn hdr_mosaic_get(&self, merge: &str) -> Result<Option<HdrMosaicRow>> {
        Ok(self
            .reader()
            .query_row("SELECT meta, regions, label FROM hdr_mosaics WHERE merge=?1", [merge], |r| {
                Ok(HdrMosaicRow { meta: r.get(0)?, regions: r.get(1)?, label: r.get(2)? })
            })
            .optional()?)
    }

    /// The merges that have a mosaic, newest first (#1075: an agent finds one by a file's path).
    pub fn hdr_mosaic_ids(&self) -> Result<Vec<String>> {
        let reader = self.reader();
        let mut st = reader.prepare("SELECT merge FROM hdr_mosaics ORDER BY rowid DESC")?;
        let ids = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(ids)
    }

    /// Keep the mosaic a merge made. Making the same merge again (redo) replaces it.
    pub fn hdr_mosaic_put(&self, merge: &str, meta: &str, regions: &str, label: &[u8]) -> Result<()> {
        self.transaction(|tx| {
            tx.tx.execute(
                "INSERT INTO hdr_mosaics(merge, meta, regions, label) VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(merge) DO UPDATE SET meta=excluded.meta, regions=excluded.regions, label=excluded.label, updated_at=unixepoch()",
                params![merge, meta, regions, label],
            )?;
            Ok(())
        })
    }

    /// Drop a merge's mosaic (its undo takes the file out too). Fine when there is none.
    pub fn hdr_mosaic_delete(&self, merge: &str) -> Result<()> {
        self.transaction(|tx| {
            tx.tx.execute("DELETE FROM hdr_mosaics WHERE merge=?1", [merge])?;
            Ok(())
        })
    }

    /// The photo row's id at `path` (what rows that belong to a photo, like its mask rasters, point at).
    pub fn photo_id_of(&self, path: &ing::location::File) -> Result<Option<i64>> {
        Ok(self
            .reader()
            .query_row("SELECT id FROM photos WHERE path=?1", [path.key()], |r| r.get::<_, i64>(0))
            .optional()?)
    }

    /// An AI mask's raster (#151) by the id its edit holds.
    pub fn mask_raster_get(&self, id: &str) -> Result<Option<MaskRasterRow>> {
        Ok(self
            .reader()
            .query_row("SELECT w, h, alpha, source FROM mask_rasters WHERE id=?1", [id], |r| {
                Ok(MaskRasterRow { w: r.get(0)?, h: r.get(1)?, alpha: r.get(2)?, source: r.get(3)? })
            })
            .optional()?)
    }

    /// Keep a raster a model made for a photo. A raster is written once: the same id again is the same
    /// raster (a redo), so an existing row is left as it is.
    pub fn mask_raster_put(&self, id: &str, photo_id: i64, w: u32, h: u32, alpha: &[u8], source: &str) -> Result<()> {
        anyhow::ensure!(alpha.len() as u64 == w as u64 * h as u64, "a {w} x {h} raster has {} bytes", w as u64 * h as u64);
        self.transaction(|tx| {
            tx.tx.execute(
                "INSERT OR IGNORE INTO mask_rasters(id, photo_id, w, h, alpha, source) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, photo_id, w, h, alpha, source],
            )?;
            Ok(())
        })
    }

    /// Drop a raster (nothing refers to it any more). Fine when there is none.
    pub fn mask_raster_delete(&self, id: &str) -> Result<()> {
        self.transaction(|tx| {
            tx.tx.execute("DELETE FROM mask_rasters WHERE id=?1", [id])?;
            Ok(())
        })
    }

    /// Run several writes in one transaction. The closure gets a [`CatalogTx`]
    /// exposing invariant-preserving write methods; it commits on `Ok`, rolls
    /// back on `Err` (or panic). The write mutex is held for the whole closure —
    /// which *is* the depth-1 catalog-write serialization the task design wants —
    /// so the closure only ever sees `&CatalogTx`, never `&Catalog`, making a
    /// re-entrant-lock deadlock unrepresentable.
    #[track_caller]
    pub fn transaction<T>(&self, f: impl FnOnce(&CatalogTx) -> Result<T>) -> Result<T> {
        let mut conn = self.writer();
        // The three phases are timed (#1051) and left for the writer guard's report when it lets go (a hold over 100 ms names them): the wait at BEGIN
        // for another connection's write lock, the closure, and the commit (SQLite runs the WAL autocheckpoint inside it).
        let t0 = std::time::Instant::now();
        // IMMEDIATE: take the write lock at BEGIN, where the busy timeout waits for it. A
        // deferred transaction takes it at its first write, and when that comes after a read
        // SQLite gives up at once (BUSY, no waiting) rather than risk a deadlock (#630).
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        let (begin, t1) = (ms(t0.elapsed()), std::time::Instant::now());
        let ctx = CatalogTx { tx };
        let out = f(&ctx);
        let (body, t2) = (ms(t1.elapsed()), std::time::Instant::now());
        let out = match out {
            Ok(out) => out,
            Err(e) => {
                timing::set_phases(timing::Phases { begin_ms: begin, body_ms: body, commit_ms: 0.0 });
                return Err(e);
            }
        };
        let committed = ctx.tx.commit();
        timing::set_phases(timing::Phases { begin_ms: begin, body_ms: body, commit_ms: ms(t2.elapsed()) });
        committed?;
        self.committed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(out)
    }

    /// Set the write connection's WAL auto-checkpoint threshold, in pages (0 turns it off).
    /// SQLite runs the checkpoint inside whichever commit crosses it, with the writer held.
    pub fn set_wal_autocheckpoint(&self, pages: i64) -> Result<()> {
        self.writer().pragma_update(None, "wal_autocheckpoint", pages)?;
        Ok(())
    }

    /// Checkpoint the log completely and cut the file back, on a clean exit. Waits for readers
    /// (up to the busy timeout), so only the exit calls it.
    pub fn checkpoint_truncate(&self) -> Result<()> {
        self.writer().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0))?;
        Ok(())
    }

    /// How many transactions [`Catalog::transaction`] has committed.
    pub fn transactions(&self) -> u64 {
        self.committed.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Commit `rows` a chunk at a time, one transaction per chunk, and let go of the writer
    /// for [`CHUNK_PAUSE`] between chunks (#387). A background pass storing a whole
    /// collection in one transaction held the one writer for 60-500 ms at 4000 photos, and
    /// a flag press or an edit waited all of it. The lock is not fair: without the pause the
    /// same thread takes it straight back, so a waiter would still wait for every chunk.
    /// A chunk that fails ends the write; the earlier chunks stay committed, which is fine
    /// for rows that arrive a few at a time anyway (EXIF, stats, capture times, loose
    /// placement).
    #[track_caller]
    fn in_chunks<T>(&self, rows: &[T], size: usize, mut write: impl FnMut(&CatalogTx, &T) -> Result<()>) -> Result<()> {
        for (i, chunk) in rows.chunks(size.max(1)).enumerate() {
            if i > 0 {
                std::thread::sleep(CHUNK_PAUSE);
            }
            self.transaction(|tx| chunk.iter().try_for_each(|r| write(tx, r)))?;
        }
        Ok(())
    }

    // -------------------------------------------------------------- stacks (v7)

    /// Every stack of a collection — draft and kept — with its members, so a
    /// collection can be shown without re-clustering. Empty when the collection
    /// has never been scanned (no stacks persisted yet).
    pub fn stacks_of(&self, collection_path: &str) -> Result<Vec<StoredStack>> {
        let collection_path = pathkey::canon_keep_case(collection_path);
        let conn = self.reader();
        let coll: Option<i64> = conn
            .query_row("SELECT id FROM collections WHERE path=?1", [&collection_path], |r| r.get(0))
            .optional()?;
        let Some(coll) = coll else { return Ok(vec![]) };
        let mut st = conn.prepare(
            "SELECT id, uuid, name, draft FROM stacks WHERE collection_id=?1 ORDER BY id",
        )?;
        let heads: Vec<(i64, String, Option<String>, i64)> = st
            .query_map([coll], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(heads.len());
        for (id, uuid, name, draft) in heads {
            let files = members_of(&conn, id)?;
            out.push(StoredStack { uuid, name, draft: draft != 0, files });
        }
        Ok(out)
    }

    /// Persist a clustering result, replacing this collection's draft stacks and
    /// leaving kept stacks alone (a full re-cluster). Staged in chunks, swapped in by one
    /// short transaction: a reader never sees half of it (#387).
    pub fn replace_draft_stacks(&self, collection_path: &str, stacks: &[NewDraftStack]) -> Result<()> {
        // A whole collection's drafts in one transaction held the writer for 400-500 ms at
        // 4000 photos (#387), and a press waited all of it. The new set is staged in
        // chunks into a temp table (this connection only: no reader sees it), then one
        // short transaction swaps it in, so a reader sees the old set whole or the new
        // set whole.
        static STAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let collection_path = pathkey::canon_keep_case(collection_path);
        let coll: i64 = self
            .reader()
            .query_row("SELECT id FROM collections WHERE path=?1", [&collection_path], |r| r.get(0))
            .context("collection not registered")?;
        // A table of its own for each call, dropped at the end: dropping is quick, deleting
        // thousands of rows from a shared one was not.
        let stage = format!("temp.draft_stage_{}", STAGE.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        self.transaction(|tx| {
            tx.tx.execute_batch(&format!(
                "CREATE TEMP TABLE {} (idx INTEGER NOT NULL, name TEXT, pos INTEGER NOT NULL, photo_id INTEGER NOT NULL)",
                stage.trim_start_matches("temp.")
            ))?;
            Ok(())
        })?;
        let indexed: Vec<(usize, &NewDraftStack)> = stacks.iter().enumerate().collect();
        let staged = self.in_chunks(&indexed, STAGE_CHUNK, |tx, (idx, stack)| {
            for (pos, file) in stack.files.iter().enumerate() {
                let Some(id) = photo_id(&tx.tx, coll, file)? else { continue }; // a removed photo is in no stack (#859)
                tx.tx.execute(
                    &format!("INSERT INTO {stage}(idx, name, pos, photo_id) VALUES(?1, ?2, ?3, ?4)"),
                    params![*idx as i64, stack.name, pos as i64, id],
                )?;
            }
            Ok(())
        });
        let swapped = staged.and_then(|()| self.transaction(|tx| tx.swap_in_staged_drafts(coll, &stage)));
        let _ = self.transaction(|tx| Ok(tx.tx.execute_batch(&format!("DROP TABLE {stage}"))?));
        swapped
    }

    /// Append draft stacks for newly-ungrouped images without touching existing
    /// stacks (the incremental cluster). A chunk of stacks a transaction (#387).
    pub fn add_draft_stacks(&self, collection_path: &str, stacks: &[NewDraftStack]) -> Result<()> {
        let collection_path = pathkey::canon_keep_case(collection_path);
        let coll: i64 = self
            .reader()
            .query_row("SELECT id FROM collections WHERE path=?1", [&collection_path], |r| r.get(0))
            .context("collection not registered")?;
        self.in_chunks(stacks, ADD_CHUNK, |tx, stack| tx.insert_draft_stacks(coll, std::slice::from_ref(stack)))
    }

    /// Join draft stacks (the subject merge, #1031), one short transaction for each merge, so a press waits behind one join and never behind all of them. Each merge is
    /// re-checked inside its own transaction: every stack must still be there, still a draft, unnamed, and hold the same files as when the merge was worked out; if
    /// anything changed (the user kept, named, split or dragged from one) that merge is dropped whole and nothing of it is written. Returns how many merges were made.
    pub fn merge_draft_stacks(&self, merges: &[DraftMerge]) -> Result<usize> {
        let mut made = 0;
        for m in merges {
            let Some((first, _)) = m.stacks.first() else { continue };
            let same = |now: &[String], then: &[String]| {
                let key = |v: &[String]| -> std::collections::BTreeSet<String> { v.iter().map(|f| f.to_ascii_lowercase()).collect() };
                key(now) == key(then)
            };
            made += self.transaction(|tx| {
                let mut intact = m.stacks.len() >= 2;
                for (uuid, then) in &m.stacks {
                    match tx.stack_snap(uuid)? {
                        Some(now) if now.draft && now.name.is_none() && same(&now.files, then) => {}
                        _ => {
                            intact = false;
                            break;
                        }
                    }
                }
                if !intact {
                    return Ok(0);
                }
                tx.update_stack(Some(first), Some(&m.files), Actor::Algorithm, None)?;
                Ok(1)
            })?;
        }
        Ok(made)
    }

    /// Record photos the grouping scan handled but left out of every stack as
    /// loose photos of the collection, so they count as grouped. A photo that
    /// already has an entry keeps it. A chunk of files a transaction (#387).
    pub fn place_loose(&self, collection_path: &str, files: &[String]) -> Result<()> {
        let collection_path = pathkey::canon_keep_case(collection_path);
        let coll: i64 = self
            .reader()
            .query_row("SELECT id FROM collections WHERE path=?1", [&collection_path], |r| r.get(0))
            .context("collection not registered")?;
        self.in_chunks(files, LOOSE_CHUNK, |tx, f| {
            let Some(id) = photo_id(&tx.tx, coll, f)? else { return Ok(()) }; // removed from Storylight (#859): no row, no place
            tx.tx.execute(
                "INSERT OR IGNORE INTO entries(parent_kind, parent_id, child_kind, child_id)
                 VALUES('collection', ?1, 'photo', ?2)",
                params![coll, id],
            )?;
            Ok(())
        })
    }

    /// The positions of a collection's stacks and loose photos, `None` where
    /// never placed. Empty for an unregistered collection.
    pub fn positions_of(&self, collection_path: &str) -> Result<Vec<(Element, Option<i64>)>> {
        let conn = self.reader();
        let coll: Option<i64> = conn
            .query_row(
                "SELECT id FROM collections WHERE path=?1",
                [pathkey::canon_keep_case(collection_path)],
                |r| r.get(0),
            )
            .optional()?;
        match coll {
            Some(c) => positions_in(&conn, c),
            None => Ok(vec![]),
        }
    }

    /// The collection's photos that have an entry, lowercased filenames: the
    /// ones grouping has handled (in a stack, or loose). The incremental scan
    /// groups only the others.
    pub fn entered_files(&self, collection_path: &str) -> Result<std::collections::HashSet<String>> {
        let conn = self.reader();
        let mut st = conn.prepare(
            "SELECT lower(ph.filename) FROM photos ph
             JOIN collections c ON c.id = ph.collection_id
             JOIN entries e ON e.child_kind = 'photo' AND e.child_id = ph.id
             WHERE c.path = ?1",
        )?;
        let v = st
            .query_map([pathkey::canon_keep_case(collection_path)], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    /// Apply a membership patch by stack uuid: `Some(files)` replaces a stack's
    /// members, `None` deletes the stack. Frames left in no stack become unstacked.
    /// The whole patch is one transaction (all-or-nothing).
    pub fn update_stack_images(&self, patch: &[(String, Option<Vec<String>>)]) -> Result<()> {
        self.transaction(|tx| {
            for (uuid, files) in patch {
                tx.update_stack(Some(uuid), files.as_deref(), Actor::User, None)?;
            }
            Ok(())
        })
    }

    /// One stack-membership write in its own transaction (create / replace /
    /// delete). Exclusive membership means a merge, a drag between stacks, a
    /// carve, and a drag-to-unstack are all this one call — see
    /// [`CatalogTx::update_stack`]. `collection` is canonicalised here.
    pub fn update_stack(
        &self,
        uuid: Option<&str>,
        images: Option<&[String]>,
        actor: Actor,
        collection: Option<&str>,
    ) -> Result<Option<String>> {
        let cp = collection.map(pathkey::canon_keep_case);
        self.transaction(|tx| tx.update_stack(uuid, images, actor, cp.as_deref()))
    }

    // ------------------------------------------------------ image metadata (v8)

    /// Every image the catalog knows directly in a collection folder (not in its
    /// subfolders, which are collections of their own), with its stored capture
    /// time. `captured_at` comes from the grouping scan (`load_images`, via
    /// `persist_and_read`: EXIF, mtime when the header has none) and is replaced by
    /// the EXIF pass's once it has stored it (`set_exif_rows`); `None` means
    /// neither has run for that image. Keyed by path prefix, so it includes rows whose
    /// `collection_id` was never linked (e.g. flagged before the first load).
    pub fn images_of(&self, collection_path: &str) -> Result<Vec<StoredImage>> {
        let prefix = pathkey::dir_prefix(collection_path);
        let Some(upper) = prefix_upper(&prefix) else {
            return Ok(Vec::new());
        };
        let conn = self.reader();
        // The folder's own photos only: a sargable range on the UNIQUE(path)
        // index, then no further `/` in what follows the prefix. (A subfolder
        // is its own collection, and its photos are not tiles of this one.)
        let mut st = conn.prepare(
            "SELECT path, filename, captured_at, mtime FROM photos
             WHERE path >= ?1 AND path < ?2 AND instr(substr(path, ?3), '/') = 0",
        )?;
        let rows = st
            // substr counts characters, not bytes.
            .query_map(params![prefix.as_str(), &upper, prefix.as_str().chars().count() as i64 + 1], |r| {
                Ok(StoredImage { path: r.get(0)?, filename: r.get(1)?, captured_at: r.get(2)?, mtime: r.get(3)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().map(|mut s| { s.path = pathkey::canon(&s.path); s }).collect())
    }

    /// Store loaded metadata for a batch of images in one transaction (the Load
    /// pass). Updates only `captured_at` on rows that already exist.
    pub fn load_images(&self, images: &[LoadedImage]) -> Result<()> {
        let mut folders = std::collections::HashMap::new();
        self.in_chunks(images, LOAD_CHUNK, |tx, img| tx.load_image_cached(&img.path, img.captured_at, &mut folders))
    }

    /// Photos that have just landed in a collection (an import's files), as
    /// `(path, mtime)` in one transaction: the row is created if new, with the
    /// mtime as its capture time until the EXIF pass finds the real one, and the
    /// mtime stored beside it, exactly what the Library scan writes
    /// ([`Self::load_images`] and [`Self::set_mtimes`]). Idempotent: a photo that
    /// is already there keeps its flag, label and EXIF capture time (#559).
    pub fn photo_add(&self, rows: &[(String, i64)]) -> Result<()> {
        self.transaction(|tx| {
            for (path, mtime) in rows {
                // an explicit import of a file brings a removed photo back (#859): only the background walk honours the excluded list
                tx.clear_exclusion_of_path(&pathkey::canon(path))?;
                tx.load_image(path, Some(*mtime))?;
                tx.tx.execute("UPDATE photos SET mtime = ?2 WHERE path = ?1", params![pathkey::canon(path), mtime])?;
            }
            Ok(())
        })
    }

    /// Note the files' mtimes (path, unix seconds) on rows that already exist: the
    /// scan's, so a reopened collection can version its thumbnails by them. A file whose mtime
    /// changed loses its recorded decode failure: it is a different file now (replaced, re-copied,
    /// repaired), so it is tried again (#261); the same goes for a failed-copy mark (#565).
    pub fn set_mtimes(&self, rows: &[(String, i64)]) -> Result<()> {
        self.in_chunks(rows, MTIME_CHUNK, |tx, (path, mtime)| {
            tx.tx.execute(
                "UPDATE photos SET decode_error = CASE WHEN mtime IS NOT ?2 THEN NULL ELSE decode_error END, verify_failed = CASE WHEN mtime IS NOT ?2 THEN NULL ELSE verify_failed END, mtime = ?2 WHERE path = ?1",
                params![pathkey::canon(path), mtime],
            )?;
            Ok(())
        })
    }

    /// Store EXIF facts for a batch of images in one transaction (the EXIF pass,
    /// v10). One lock, one commit — same discipline as `load_images`.
    pub fn set_exif_rows(&self, rows: &[ExifRow]) -> Result<()> {
        self.in_chunks(rows, EXIF_CHUNK, |tx, r| {
            tx.set_exif(&r.path, r.model.as_deref(), r.exif_json.as_deref(), r.captured_at, r.width, r.height)
        })
    }

    /// Store develop-state stats for a batch of images in one transaction (the
    /// image-stats pass, v11).
    pub fn set_stats_rows(&self, rows: &[StatsRow]) -> Result<()> {
        self.in_chunks(rows, STATS_CHUNK, |tx, r| tx.set_stats(&ing::location::File::parse(&r.path)?, &r.stats_json))
    }

    /// Of the images under `dir` (a collection folder), the canonical paths that
    /// have no stored EXIF yet — the work list for an incremental EXIF pass, so a
    /// re-open re-reads only files added since. A row with a NULL `exif` counts as
    /// missing; a row not in `photos` at all is discovered by the caller from the
    /// scan's frame list (this only prunes already-done ones).
    pub fn paths_with_exif(&self, dir: &str) -> Result<std::collections::HashSet<String>> {
        self.paths_with_nonnull(dir, "exif IS NOT NULL")
    }

    /// The skip list for the EXIF pass (v12+): canonical paths that already
    /// have stored dimensions (skip these). Skipping on `width` rather than `exif`
    /// is what backfills dimensions for images indexed before v12 — their `exif`
    /// is present but `width` is null, so they get re-read once.
    ///
    /// A photo also has to carry the in-camera multiple-exposure fact (#716), which an EXIF read stores whether it is on or
    /// not: one indexed before then is read once more, headers only, and is skipped from then on. The same goes for a size stored
    /// as the sensor plane's (#1190): a read since says `picture_size`, and the old size stays until the new one is written.
    pub fn paths_with_dims(&self, dir: &str) -> Result<std::collections::HashSet<String>> {
        self.paths_with_nonnull(dir, "width IS NOT NULL AND exif LIKE '%\"picture_size\"%'")
    }


    /// Canonical paths under `dir` where `cond` holds. `cond` is a fixed internal SQL condition (never user input),
    /// interpolated into the SQL.
    fn paths_with_nonnull(&self, dir: &str, cond: &str) -> Result<std::collections::HashSet<String>> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        // Sargable prefix range on UNIQUE(path), like `flags_under` (finding #23).
        let rows: Vec<String> = match prefix_upper(&prefix) {
            Some(upper) => {
                let mut st = conn.prepare(&format!(
                    "SELECT path FROM photos WHERE {cond} AND path >= ?1 AND path < ?2"
                ))?;
                let v = st
                    .query_map([prefix.as_str(), upper.as_str()], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                v
            }
            None => {
                let mut st = conn.prepare(&format!("SELECT path FROM photos WHERE {cond}"))?;
                let v = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                v
            }
        };
        Ok(rows.into_iter().map(|p| pathkey::canon(&p)).collect())
    }

    /// Every photo whose stored camera facts say it is an in-camera multiple exposure (#716), canonical paths.
    pub fn multi_exposure_paths(&self) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT path FROM photos WHERE exif LIKE '%\"multi_exposure\":true%'")?;
        let v = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v.into_iter().map(|p| pathkey::canon(&p)).collect())
    }

    /// The stored analysis blobs for each photo under `dir` that has either — as
    /// `(canonical path, exif_json, stats_json)`. Feeds tag search / per-photo
    /// info; the caller derives tags from the blobs (one derivation, in Rust). An
    /// empty `dir` means the whole catalog (dir_prefix("") is "/", whose range
    /// excludes every real path, so it's skipped).
    #[allow(clippy::type_complexity)]
    /// The stored EXIF of every photo directly in `dir` that has one (a nested folder's rows are not read), as `(path, exif)`: [`Self::analysis_under`] without the statistics, which are large and
    /// which a count has no use for (#1113).
    pub fn exif_under(&self, dir: &str) -> Result<Vec<(String, String)>> {
        let prefix = pathkey::dir_prefix(dir);
        let Some(upper) = prefix_upper(&prefix) else { return Ok(Vec::new()) };
        let conn = self.reader();
        let mut st = conn.prepare_cached(
            "SELECT path, exif FROM photos WHERE exif IS NOT NULL AND path >= ?1 AND path < ?2 AND instr(substr(path, ?3), '/') = 0 ORDER BY path",
        )?;
        let rows = st.query_map(params![prefix.as_str(), &upper, prefix.as_str().chars().count() as i64 + 1], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn analysis_under(
        &self,
        dir: &str,
    ) -> Result<Vec<(String, Option<String>, Option<String>)>> {
        let conn = self.reader();
        let row = |r: &rusqlite::Row| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?))
        };
        let bounds = (!dir.trim().is_empty())
            .then(|| pathkey::dir_prefix(dir))
            .and_then(|p| prefix_upper(&p).map(|u| (p, u)));
        let rows: Vec<(String, Option<String>, Option<String>)> = match bounds {
            Some((prefix, upper)) => {
                let mut st = conn.prepare(
                    "SELECT path, exif, stats FROM photos \
                     WHERE (exif IS NOT NULL OR stats IS NOT NULL) AND path >= ?1 AND path < ?2 ORDER BY path",
                )?;
                let v = st.query_map([prefix.as_str(), upper.as_str()], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
                v
            }
            None => {
                let mut st = conn.prepare(
                    "SELECT path, exif, stats FROM photos WHERE (exif IS NOT NULL OR stats IS NOT NULL) ORDER BY path",
                )?;
                let v = st.query_map([], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
                v
            }
        };
        Ok(rows.into_iter().map(|(p, e, s)| (pathkey::canon(&p), e, s)).collect())
    }

    /// Put back the real EXIF capture time on photos under `dir` whose
    /// `captured_at` was overwritten by the grouping scan's old file-mtime guess
    /// (TODO #165(a); the scan reads the EXIF time itself now). Reads only what the EXIF pass already stored in `exif`,
    /// with no file access, so it is cheap and idempotent. Run after the EXIF
    /// pass. Returns how many rows changed.
    pub fn restore_exif_capture_times(&self, dir: &str) -> Result<usize> {
        let prefix = pathkey::dir_prefix(dir);
        let real = exif_captured_at("exif");
        self.transaction(|tx| {
            let n = match prefix_upper(&prefix) {
                Some(upper) => tx.tx.execute(
                    &format!(
                        "UPDATE photos SET captured_at={real} \
                         WHERE path >= ?1 AND path < ?2 \
                           AND {real} IS NOT NULL AND captured_at IS NOT {real}"
                    ),
                    [prefix.as_str(), upper.as_str()],
                )?,
                None => tx.tx.execute(
                    &format!(
                        "UPDATE photos SET captured_at={real} \
                         WHERE {real} IS NOT NULL AND captured_at IS NOT {real}"
                    ),
                    [],
                )?,
            };
            Ok(n)
        })
    }

    /// Earliest and latest EXIF capture time (unix seconds) among photos under
    /// `dir` — the real date range for a collection (#60), when the EXIF pass has
    /// run. `None` if no photo there has a stored `captured_at` yet (caller falls
    /// back to the mtime-based range).
    pub fn captured_range_under(&self, dir: &str) -> Result<Option<(i64, i64)>> {
        let prefix = pathkey::dir_prefix(dir);
        let conn = self.reader();
        let (lo, hi): (Option<i64>, Option<i64>) = match prefix_upper(&prefix) {
            Some(upper) => conn.query_row(
                "SELECT MIN(captured_at), MAX(captured_at) FROM photos \
                 WHERE captured_at IS NOT NULL AND path >= ?1 AND path < ?2",
                [prefix.as_str(), upper.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?,
            None => conn.query_row(
                "SELECT MIN(captured_at), MAX(captured_at) FROM photos WHERE captured_at IS NOT NULL",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?,
        };
        Ok(lo.zip(hi))
    }

    /// Every given folder's direct photo count and newest capture time (subfolders included) in ONE read of the photos table, grouped by folder
    /// and rolled up here: Welcome used to ask a query per collection (#1059). Answers in the order of `dirs`.
    pub fn folder_stats_for(&self, dirs: &[String]) -> Result<Vec<FolderStat>> {
        // The folder of each row is its path without the file name (the stored `filename` is the path's own last part).
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT substr(path, 1, length(path) - length(filename)), COUNT(*), MAX(captured_at) FROM photos GROUP BY 1",
        )?;
        let mut by_folder: std::collections::BTreeMap<String, (usize, Option<i64>)> = std::collections::BTreeMap::new();
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?)))?;
        for row in rows {
            let (dir, n, newest) = row?;
            by_folder.insert(dir, (n as usize, newest));
        }
        Ok(dirs
            .iter()
            .map(|d| {
                let prefix = pathkey::dir_prefix(d);
                let photos = by_folder.get(prefix.as_str()).map_or(0, |(n, _)| *n);
                let under: Box<dyn Iterator<Item = (&String, &(usize, Option<i64>))>> = match prefix_upper(&prefix) {
                    Some(upper) => Box::new(by_folder.range(prefix.as_str().to_string()..upper)),
                    None => Box::new(by_folder.iter()),
                };
                FolderStat { photos, newest: under.filter_map(|(_, (_, hi))| *hi).max() }
            })
            .collect())
    }

    /// What the catalog knows about the photos directly in `dir` (not its
    /// subfolders): how many, how many the index pass has read EXIF for, and
    /// the EXIF capture range. Catalog-only, so all zeros for a folder that has
    /// never been opened.
    pub fn photo_summary_in(&self, dir: &str) -> Result<PhotoSummary> {
        let prefix = pathkey::dir_prefix(dir);
        let Some(upper) = prefix_upper(&prefix) else {
            return Ok(PhotoSummary::default());
        };
        // `instr(..., '/') = 0` on the remainder keeps only direct children.
        let (photos, indexed, lo, hi, bad): (i64, i64, Option<i64>, Option<i64>, i64) =
            self.reader().query_row(
                "SELECT COUNT(*), COUNT(exif), MIN(captured_at), MAX(captured_at), \
                        COALESCE(SUM(decode_error IS NOT NULL AND decode_error != ''), 0) FROM photos \
                 WHERE path >= ?1 AND path < ?2 AND instr(substr(path, ?3), '/') = 0",
                // substr counts characters, not bytes.
                params![prefix.as_str(), &upper, prefix.as_str().chars().count() as i64 + 1],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
        Ok(PhotoSummary { photos: photos as usize, indexed: indexed as usize, captured: lo.zip(hi), undecodable: bad as usize })
    }

    /// The earliest photo directly in `dir` by capture time (else by path): a collection's cover when none is pinned, read from the catalog alone (#870:
    /// an offline collection's tile).
    pub fn first_photo_in(&self, dir: &str) -> Result<Option<String>> {
        let prefix = pathkey::dir_prefix(dir);
        let Some(upper) = prefix_upper(&prefix) else { return Ok(None) };
        Ok(self
            .reader()
            .query_row(
                "SELECT path FROM photos WHERE path >= ?1 AND path < ?2 AND instr(substr(path, ?3), '/') = 0 \
                 ORDER BY captured_at IS NULL, captured_at, path LIMIT 1",
                params![prefix.as_str(), &upper, prefix.as_str().chars().count() as i64 + 1],
                |r| r.get::<_, String>(0),
            )
            .optional()?)
    }

    /// Stacks (stacks of two or more frames) and single-frame stacks in a
    /// collection, by its public id.
    pub fn stack_counts(&self, collection_uuid: &str) -> Result<(usize, usize)> {
        let (stacks, singles): (i64, i64) = self.reader().query_row(
            "SELECT COALESCE(SUM(n > 1), 0), COALESCE(SUM(n = 1), 0) FROM ( \
               SELECT COUNT(e.child_id) AS n FROM stacks p \
               JOIN collections c ON c.id = p.collection_id \
               LEFT JOIN entries e ON e.parent_kind = 'stack' AND e.parent_id = p.id \
               WHERE c.uuid = ?1 GROUP BY p.id)",
            [collection_uuid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((stacks as usize, singles as usize))
    }

    // ---------------------------------------------------------------- imports

    pub fn imports(&self) -> Result<BTreeMap<String, ing::ImportRecord>> {
        let conn = self.reader();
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
        // Keyed lookup on the `imports` primary key, not a full-table read then
        // `.remove()` (finding #22).
        let conn = self.reader();
        let rec = conn
            .query_row(
                "SELECT destination, imported_at, file_count, verified, content_hash, copies
                 FROM imports WHERE key=?1",
                [key],
                |r| {
                    let copies: String = r.get(5)?;
                    Ok(ing::ImportRecord {
                        destination: r.get(0)?,
                        imported_at: r.get(1)?,
                        file_count: r.get::<_, i64>(2)? as usize,
                        verified: r.get(3)?,
                        content_hash: r.get(4)?,
                        copies: serde_json::from_str(&copies).unwrap_or_default(),
                    })
                },
            )
            .optional()?;
        Ok(rec)
    }

    /// The names an import gave its copies (#794), or `None` for an import whose copies kept the card's names.
    pub fn import_rename_get(&self, key: &str) -> Result<Option<ing::RenameRecord>> {
        let text: Option<String> = self.reader().query_row("SELECT rename FROM imports WHERE key=?1", [key], |r| r.get(0)).optional()?;
        match text.as_deref() {
            None | Some("") => Ok(None),
            Some(json) => Ok(serde_json::from_str(json).ok()),
        }
    }

    /// Keep the names an import gave its copies on its record (it must exist: a primary import writes it as started before any copy).
    /// `import_put` leaves this column alone, so a record written again (finish, verify, import new) keeps its names.
    pub fn import_rename_put(&self, key: &str, rec: &ing::RenameRecord) -> Result<()> {
        self.writer().execute("UPDATE imports SET rename=?2 WHERE key=?1", params![key, serde_json::to_string(rec)?])?;
        Ok(())
    }

    pub fn import_put(&self, key: &str, rec: &ing::ImportRecord) -> Result<()> {
        self.writer().execute(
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

    /// Mark an import verified: one conditional UPDATE, with no read first, so
    /// only the flag is written and a field another writer changed meanwhile
    /// (an extra copy, the count) is left as it is. It marks the record only if
    /// it is still the one the verify began with: the same event, destination
    /// and finish time, finished (an unfinished record has an empty one) and not
    /// already verified. True when a row changed.
    pub fn import_mark_verified(&self, key: &str, destination: &str, imported_at: &str) -> Result<bool> {
        let changed = self.writer().execute(
            "UPDATE imports SET verified=1
             WHERE key=?1 AND destination=?2 AND imported_at=?3 AND imported_at<>'' AND verified=0",
            params![key, destination, imported_at],
        )?;
        Ok(changed > 0)
    }

    /// Note an extra copy of an import's event (#290), once per folder however its path is spelled. A
    /// read and a write in one transaction, so a copy another import added meanwhile is kept. False when
    /// there is no record for `key` or the folder is already listed.
    pub fn import_add_copy(&self, key: &str, folder: &str) -> Result<bool> {
        let mut conn = self.writer();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?; // reads, then writes (#634)
        let Some(json) = tx.query_row("SELECT copies FROM imports WHERE key=?1", [key], |r| r.get::<_, String>(0)).optional()? else {
            return Ok(false);
        };
        let mut copies: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
        if copies.iter().any(|c| pathkey::canon(c) == pathkey::canon(folder)) {
            return Ok(false);
        }
        copies.push(folder.to_string());
        tx.execute("UPDATE imports SET copies=?2 WHERE key=?1", params![key, serde_json::to_string(&copies)?])?;
        tx.commit()?;
        Ok(true)
    }

    // ------------------------------------------------------------------ names

    pub fn names(&self, scope: &str) -> Result<BTreeMap<String, String>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT key, name FROM names WHERE scope=?1")?;
        let rows = st
            .query_map([scope], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().collect())
    }

    /// Set (Some) or remove (None) a name in a scope.
    pub fn set_name(&self, scope: &str, key: &str, name: Option<&str>) -> Result<()> {
        match name {
            Some(n) => self.writer().execute(
                "INSERT INTO names(scope,key,name) VALUES(?1,?2,?3)
                 ON CONFLICT(scope,key) DO UPDATE SET name=excluded.name",
                params![scope, key, n],
            )?,
            None => self
                .writer()
                .execute("DELETE FROM names WHERE scope=?1 AND key=?2", params![scope, key])?,
        };
        Ok(())
    }

    // --------------------------------------------------------- merges/splits

    /// Merge sets for a scope, in recorded order. Keys are opaque strings.
    pub fn merges(&self, scope: &str) -> Result<Vec<Vec<String>>> {
        let conn = self.reader();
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
        let mut conn = self.writer();
        let tx = conn.transaction()?; // deferred: the first statement is a write (#634)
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
        let conn = self.reader();
        let mut st =
            conn.prepare("SELECT key, filename FROM splits WHERE scope=?1 ORDER BY rowid")?;
        let rows = st
            .query_map([scope], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn set_splits(&self, scope: &str, list: &[(String, String)]) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction()?; // deferred: the first statement is a write (#634)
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

    // ------------------------------------------------------------------ stacks

    /// All stacks, in creation order (oldest first — parity with the ledger's
    /// vector, which callers reverse for newest-first).
    /// Collections with their row ids. The rest of the app addresses
    /// collections by path; the MCP surface addresses them by id, because an
    /// id survives a rename and is far less awkward to pass around than a
    /// Windows path.
    pub fn collections_with_ids(&self) -> Result<Vec<(String, String, String)>> {
        let conn = self.reader();
        let mut st =
            conn.prepare("SELECT uuid, path, name FROM collections WHERE removed_at IS NULL ORDER BY id")?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Resolve a public collection id to the internal row id.
    pub fn collection_row_for_uuid(&self, uuid: &str) -> Result<Option<i64>> {
        Ok(self
            .reader()
            .query_row("SELECT id FROM collections WHERE uuid=?1", [uuid], |r| r.get(0))
            .optional()?)
    }

    /// The kept stacks of one collection, by collection id, each with its own
    /// id and members.
    ///
    /// Returns draft and kept stacks alike (since v7 both are stored rows; the
    /// `draft` column tells them apart but is not read here).
    pub fn stacks_with_ids(
        &self,
        collection_id: i64,
    ) -> Result<Vec<(String, Option<String>, Vec<String>)>> {
        let conn = self.reader();
        let mut st = conn
            .prepare("SELECT id, uuid, name FROM stacks WHERE collection_id=?1 ORDER BY id")?;
        let heads = st
            .query_map([collection_id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(heads.len());
        for (id, uuid, name) in heads {
            let files = members_of(&conn, id)?;
            out.push((uuid, name, files));
        }
        Ok(out)
    }

    /// One stack by id, with the absolute paths of its members — resolved
    /// against its collection's folder, since stack membership is stored by
    /// filename so it survives the collection moving.
    pub fn stack_by_uuid(&self, stack_uuid: &str) -> Result<Option<StackDetail>> {
        let conn = self.reader();
        let head = conn
            .query_row(
                "SELECT p.name, c.path, c.name, p.id FROM stacks p
                 JOIN collections c ON c.id = p.collection_id WHERE p.uuid=?1",
                [stack_uuid],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((name, coll_path, coll_name, stack_id)) = head else { return Ok(None) };
        let files = members_of(&conn, stack_id)?;
        Ok(Some(StackDetail {
            id: stack_id,
            uuid: stack_uuid.to_string(),
            name,
            collection_name: coll_name,
            paths: files.iter().map(|f| pathkey::join(&coll_path, f)).collect(),
            files,
        }))
    }

    pub fn stacks_all(&self) -> Result<Vec<ing::GroupingStack>> {
        self.stacks_query(None)
    }

    /// When the photo's flag/label last changed (the sidecar freshness stamp).
    pub fn photo_edited_at(&self, path: &ing::location::File) -> Result<f64> {
        Ok(self
            .reader()
            .query_row("SELECT edited_at FROM photos WHERE path=?1", [path.key()], |r| r.get(0))?)
    }

    /// A file that has been recycled leaves its collection (#314), in one
    /// transaction: out of its stack (a stack it empties goes too), its entry and
    /// photo row deleted (flag, label, capture time, decode note), and the
    /// collection's cover cleared if it was this file. Develop edits and history
    /// keyed by the path are left as they are. A path the catalog does not know is
    /// not an error.
    pub fn photo_forget(&self, path: &ing::location::File) -> Result<()> {
        let key = path.key();
        let mut conn = self.writer();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?; // reads, then writes (#634)
        let row: Option<(i64, i64, String)> = tx
            .query_row("SELECT id, collection_id, filename FROM photos WHERE path=?1", [&key], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let Some((id, coll, filename)) = row else { return Ok(()) };
        Self::detach_files_tx(&tx, coll, std::slice::from_ref(&filename))?;
        tx.execute("DELETE FROM entries WHERE child_kind='photo' AND child_id=?1", [id])?;
        tx.execute("DELETE FROM photos WHERE id=?1", [id])?;
        tx.execute(
            "UPDATE collections SET cover_path=NULL WHERE id=?1 AND lower(replace(cover_path, char(92), '/'))=?2",
            params![coll, key],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Is there a photo row at `path`? (Undo uses it to refuse to create one.)
    pub fn photo_exists(&self, path: &ing::location::File) -> Result<bool> {
        Ok(self
            .reader()
            .query_row("SELECT 1 FROM photos WHERE path=?1", [path.key()], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some())
    }

    /// Every KEPT stack of every collection, oldest first: what Home shows. Drafts
    /// are left out because every scan adds new ones, so the newest stacks of the
    /// catalog are always drafts and would crowd out the ones the user made (#300).
    pub fn kept_stacks_all(&self) -> Result<Vec<ing::GroupingStack>> {
        self.stacks_query_where(None, true)
    }

    /// The KEPT stacks of one collection (user-curated: named, merged, split,
    /// carved), which a scan applies over a fresh clustering. Drafts are left
    /// out on purpose: they are the previous clustering's suggestion, and the
    /// scan re-derives and re-saves them.
    pub fn kept_stacks_for(&self, collection: &str) -> Result<Vec<ing::GroupingStack>> {
        let all = self.stacks_query_where(Some(collection), true)?;
        Ok(all)
    }

    /// Register `dest_path` as a collection and move `files` (bare filenames)
    /// from `source_path` into it, with everything the catalog keyed by their
    /// path: the photo rows (flag, label, capture time), develop edits and
    /// recents, re-keyed from the old path to the new one. They leave the
    /// source's stacks (a move the user makes is [`Op::MoveFiles`], which takes the stacks along); in the new collection they have no entry, so it is
    /// grouped fresh when opened. One transaction: a clash (a photo row
    /// already at a new path) fails the whole move and changes nothing.
    /// Returns the new collection's id. Moving the files on disk is the
    /// caller's job, before this.
    pub fn collection_adopt_files(
        &self,
        source_path: &str,
        dest_path: &str,
        name: &str,
        files: &[String],
    ) -> Result<i64> {
        let source_path = pathkey::canon_keep_case(source_path);
        let dest_path = pathkey::canon_keep_case(dest_path);
        let mut conn = self.writer();
        let tx = conn.transaction()?; // deferred: the first statement is a write (#634)
        tx.execute(
            "INSERT INTO collections(path,name,source) VALUES(?1,?2,'registered')
             ON CONFLICT(path) DO NOTHING",
            params![dest_path, name],
        )?;
        let dest_id: i64 = tx.query_row("SELECT id FROM collections WHERE path=?1", [&dest_path], |r| r.get(0))?;
        Self::rekey_photos_tx(&tx, &source_path, &dest_path, dest_id, files, &[])?;
        tx.commit()?;
        Ok(dest_id)
    }

    /// The photos' rows and everything keyed by their path, moved from `source_path` to `dest_path` (already a row, `dest_id`).
    /// Shared by [`Catalog::collection_adopt_files`] and [`CatalogTx::move_photos`] (#55). A photo row already at a new path
    /// fails the whole thing: the caller's transaction rolls back.
    fn rekey_photos_tx(tx: &rusqlite::Transaction, source_path: &str, dest_path: &str, dest_id: i64, files: &[String], named: &[String]) -> Result<()> {
        let src_id: Option<i64> = tx
            .query_row("SELECT id FROM collections WHERE path=?1", [&source_path], |r| r.get(0))
            .optional()?;
        if let Some(src) = src_id {
            Self::detach_files_tx(tx, src, files)?;
        }
        for f in files {
            let old = pathkey::canon(&pathkey::join(&source_path, f));
            let new = pathkey::canon(&pathkey::join(&dest_path, f));
            {
                // The old path is where a scan writer must not make a row again; a photo coming back (an undo) is no longer away.
                let mut moved = MOVED_AWAY.lock().unwrap_or_else(|e| e.into_inner());
                let now = std::time::Instant::now();
                moved.retain(|_, at| now.duration_since(*at) < MOVED_AWAY_FOR);
                moved.remove(&new);
                moved.insert(old.clone(), now);
            }
            let photo: Option<(i64, Option<f64>)> = tx
                .query_row("SELECT id, edited_at FROM photos WHERE path=?1", [&old], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if let Some((id, edited_at)) = photo {
                tx.execute(
                    "UPDATE photos SET path=?2, collection_id=?3, filename=?4 WHERE id=?1",
                    params![id, new, dest_id, f],
                )?;
                // A move is not an edit. The photos_edited trigger stamps "now" on
                // any path change; put the old stamp back (its column list does not
                // include edited_at, so this does not fire it again), or a pending
                // Lightroom change in the sidecar we carried would lose its
                // freshness check and be overwritten.
                if let Some(edited_at) = edited_at {
                    tx.execute("UPDATE photos SET edited_at=?2 WHERE id=?1", params![id, edited_at])?;
                }
                // The sidecar is written again at the new place from what the catalog holds (the photo's own sidecar went
                // with it, or stayed with a photo that owns it too): marked dirty, with no copies made (#486).
                tx.execute("UPDATE photos SET xmp_dirty=1 WHERE id=?1", [id])?;
                tx.execute("DELETE FROM entries WHERE child_kind='photo' AND child_id=?1", [id])?;
            }
            tx.execute("UPDATE develop_edits SET path=?2, xmp_dirty=1 WHERE path=?1", params![old, new])?;
            tx.execute("UPDATE OR IGNORE tag_edits SET path=?2 WHERE path=?1", params![old, new])?;
            tx.execute("UPDATE OR IGNORE score_edits SET path=?2 WHERE path=?1", params![old, new])?;
            tx.execute("UPDATE OR IGNORE shortlist SET path=?2 WHERE path=?1", params![old, new])?;
            tx.execute("UPDATE auto_runs SET path=?2 WHERE path=?1", params![old, new])?;
            tx.execute("UPDATE recents SET path=?2 WHERE kind='photo' AND path=?1", params![old, new])?;
            // Undo bookkeeping follows the photo: the conflict check, the library
            // history entries that name its path, and its Develop history scope.
            // Left behind, an undo would write to the old path.
            tx.execute("UPDATE OR IGNORE last_change SET path=?2 WHERE path=?1", params![old, new])?;
            // Matched as whole JSON strings (quoted), so `img_1.tif` never touches
            // `img_1.tiff`; and the Develop scope by its exact name.
            let (q_old, q_new) = (format!("\"{old}\""), format!("\"{new}\""));
            tx.execute(
                "UPDATE history SET scope=?2, op=replace(op, ?3, ?4), inverse=replace(inverse, ?3, ?4),
                   prev=replace(prev, ?3, ?4) WHERE scope=?1",
                params![format!("image:{old}"), format!("image:{new}"), q_old, q_new],
            )?;
            // Its own name too (#1174), with that name's conflict mark and the steps that gave it, so they still undo.
            let (own_old, own_new) = (own_name_key(source_path, f), own_name_key(dest_path, f));
            let (mark_old, mark_new) = (ChangeKey::name(&own_old), ChangeKey::name(&own_new));
            tx.execute("UPDATE OR REPLACE names SET key=?2 WHERE scope='grouping' AND key=?1", params![own_old, own_new])?;
            tx.execute("UPDATE OR IGNORE last_change SET path=?2 WHERE path=?1", params![mark_old.as_str(), mark_new.as_str()])?;
            let mut words = vec![
                (q_old, q_new),
                (format!("\"{own_old}\""), format!("\"{own_new}\"")),
                (format!("\"{}\"", mark_old.as_str()), format!("\"{}\"", mark_new.as_str())),
            ];
            // A stack's name is stored under its anchor photo too (#1178): it goes when the stack's name does.
            if named.contains(f) {
                let key = |dir: &str| format!("{}|{f}", pathkey::canon(dir));
                let (old, new) = (key(source_path), key(dest_path));
                let (mark_old, mark_new) = (ChangeKey::name(&old), ChangeKey::name(&new));
                tx.execute("UPDATE OR REPLACE names SET key=?2 WHERE scope='grouping' AND key=?1", params![old, new])?;
                tx.execute("UPDATE OR IGNORE last_change SET path=?2 WHERE path=?1", params![mark_old.as_str(), mark_new.as_str()])?;
                words.push((format!("\"{old}\""), format!("\"{new}\"")));
                words.push((format!("\"{}\"", mark_old.as_str()), format!("\"{}\"", mark_new.as_str())));
            }
            for (q_old, q_new) in words {
                tx.execute(
                    "UPDATE history SET op=replace(op, ?1, ?2), inverse=replace(inverse, ?1, ?2), prev=replace(prev, ?1, ?2)
                     WHERE scope='library' AND (instr(op, ?1) > 0 OR instr(inverse, ?1) > 0 OR instr(prev, ?1) > 0)",
                    params![q_old, q_new],
                )?;
            }
            // The source's cover must not name a photo that is no longer there.
            if let Some(src) = src_id {
                tx.execute(
                    "UPDATE collections SET cover_path=NULL
                     WHERE id=?1 AND lower(replace(cover_path, char(92), '/'))=?2",
                    params![src, old],
                )?;
            }
        }
        Ok(())
    }

    /// Stacks of one collection (lowercased path key), creation order.
    pub fn stacks_for(&self, collection: &str) -> Result<Vec<ing::GroupingStack>> {
        self.stacks_query(Some(collection))
    }

    fn stacks_query(&self, collection: Option<&str>) -> Result<Vec<ing::GroupingStack>> {
        self.stacks_query_where(collection, false)
    }

    fn stacks_query_where(&self, collection: Option<&str>, kept_only: bool) -> Result<Vec<ing::GroupingStack>> {
        let conn = self.reader();
        let mut st = conn.prepare(
            "SELECT p.id, lower(c.path), p.name FROM stacks p
             JOIN collections c ON c.id = p.collection_id
             WHERE (?1 IS NULL OR lower(c.path) = lower(?1)) AND (?2 = 0 OR p.draft = 0)
             ORDER BY p.id",
        )?;
        let heads = st
            .query_map(params![collection, kept_only as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(heads.len());
        for (id, coll, name) in heads {
            let files = members_of(&conn, id)?;
            out.push(ing::GroupingStack { collection: coll, files, name });
        }
        Ok(out)
    }

    /// Create a stack in the collection at `collection_path` (any case). The
    /// files are first detached from any existing stack of that collection —
    /// a file lives in one stack — and emptied stacks are dropped.
    pub fn stack_create(
        &self,
        collection_path: &str,
        files: &[String],
        name: Option<&str>,
    ) -> Result<()> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let collection_path = &pathkey::canon_keep_case(collection_path);
        let mut conn = self.writer();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?; // reads, then writes (#634)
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
            "INSERT INTO stacks(collection_id, name) VALUES(?1, ?2)",
            params![coll, name.filter(|n| !n.trim().is_empty())],
        )?;
        let stack_id = tx.last_insert_rowid();
        set_members(&tx, stack_id, files)?;
        tx.commit()?;
        Ok(())
    }

    /// Remove `files` from every stack of the collection, dropping emptied
    /// stacks (drag-out / new-collection detach).
    pub fn stack_detach_files(&self, collection_path: &str, files: &[String]) -> Result<()> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let collection_path = &pathkey::canon_keep_case(collection_path);
        let mut conn = self.writer();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?; // reads, then writes (#634)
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
        // Detached photos stay in the collection as loose photos.
        for f in files {
            let Some(photo) = photo_id_if_any(tx, coll, f)? else { continue };
            let pos = top_position_of_photo(tx, photo)?;
            tx.execute(
                "UPDATE entries SET parent_kind='collection', parent_id=?2, position=?3
                 WHERE child_kind='photo' AND child_id=?1 AND parent_kind='stack'",
                params![photo, coll, pos],
            )?;
        }
        delete_emptied_stacks(tx, coll, None)
    }

    /// Delete every stack of the collection containing any of `files`.
    pub fn stack_dissolve_containing(&self, collection_path: &str, files: &[String]) -> Result<()> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let collection_path = &pathkey::canon_keep_case(collection_path);
        let conn = self.writer();
        let Some(coll) = conn
            .query_row("SELECT id FROM collections WHERE path=?1", [collection_path], |r| r.get::<_, i64>(0))
            .optional()?
        else {
            return Ok(());
        };
        for f in files {
            let Some(photo) = photo_id_if_any(&conn, coll, f)? else { continue };
            let stack: Option<i64> = conn
                .query_row(
                    "SELECT parent_id FROM entries WHERE child_kind='photo' AND child_id=?1 AND parent_kind='stack'",
                    [photo],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(stack) = stack {
                loosen_stack(&conn, stack)?;
                conn.execute("DELETE FROM stacks WHERE id=?1", [stack])?;
            }
        }
        Ok(())
    }

    /// Delete all stacks of a collection (reset-groupings).
    /// Undo every structural decision the user made about one collection —
    /// merges, splits and kept stacks — as a single unit.
    ///
    /// This was three independent commits (CODE-REVIEW-FINDINGS.md #13), so a
    /// crash or error part-way left half-reset state the old single-file save
    /// could never have produced: stacks gone but merges still applied, or the
    /// reverse. One user gesture, one transaction.
    pub fn reset_collection_structure(&self, collection_path: &str, scope: &str) -> Result<()> {
        let prefix = pathkey::dir_prefix(collection_path);
        let mut conn = self.writer();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?; // reads, then writes (#634)

        // Merge sets are opaque JSON arrays of keys, so they are filtered in
        // Rust rather than SQL.
        let sets: Vec<(i64, String)> = {
            let mut st = tx.prepare("SELECT id, keys FROM merges WHERE scope=?1")?;
            let rows = st
                .query_map([scope], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for (id, keys) in sets {
            let touches = serde_json::from_str::<Vec<String>>(&keys)
                .map(|ks| ks.iter().any(|k| pathkey::canon(k).starts_with(prefix.as_str())))
                .unwrap_or(false);
            if touches {
                tx.execute("DELETE FROM merges WHERE id=?1", [id])?;
            }
        }

        tx.execute(
            "DELETE FROM splits WHERE scope=?1 AND substr(lower(key), 1, length(?2)) = ?2",
            params![scope, prefix.as_str()],
        )?;
        // Regrouping from scratch: no stacks, and no photo counts as placed, so
        // the next scan groups every photo again.
        let coll: Option<i64> = tx
            .query_row(
                "SELECT id FROM collections WHERE path=?1",
                [pathkey::canon_keep_case(collection_path)],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(coll) = coll {
            tx.execute("DELETE FROM stacks WHERE collection_id=?1", [coll])?;
            tx.execute(
                "DELETE FROM entries WHERE child_kind='photo'
                   AND child_id IN (SELECT id FROM photos WHERE collection_id=?1)",
                [coll],
            )?;
            tx.execute("DELETE FROM entries WHERE parent_kind='collection' AND parent_id=?1", [coll])?;
        }
        tx.commit()?;
        Ok(())
    }


    /// Name (or clear the name of) the stack of `collection_path` that contains
    /// `member` — the grouping-rename write-through that keeps Home stack names
    /// in sync.
    pub fn stack_set_name_by_member(
        &self,
        collection_path: &str,
        member: &str,
        name: Option<&str>,
    ) -> Result<()> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let collection_path = &pathkey::canon_keep_case(collection_path);
        let conn = self.writer();
        let Some(coll) = conn
            .query_row("SELECT id FROM collections WHERE path=?1", [collection_path], |r| r.get::<_, i64>(0))
            .optional()?
        else {
            return Ok(());
        };
        let Some(photo) = photo_id_if_any(&conn, coll, member)? else { return Ok(()) };
        conn.execute(
            "UPDATE stacks SET name=?2 WHERE id IN
               (SELECT parent_id FROM entries
                WHERE child_kind='photo' AND child_id=?1 AND parent_kind='stack')",
            params![photo, name],
        )?;
        Ok(())
    }

    // ---------------------------------------------------------------- recents

    /// Most-recent paths of a kind, newest first.
    pub fn recents(&self, kind: &str, limit: usize) -> Result<Vec<String>> {
        let conn = self.reader();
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
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon(path);
        let conn = self.writer();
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

    // ------------------------------------------------------------ Auto's record (#864)

    /// Keep one row per photo of one run of Auto (see schema v35). Not part of any change in the history: an undo of Auto does not take it away.
    pub fn auto_runs_add(&self, rows: &[AutoRun]) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction()?; // deferred: it only inserts, it reads nothing first (#634)
        for r in rows {
            tx.execute(
                "INSERT INTO auto_runs(path, at, auto_version, source, options, strength, proposal, reading, texture) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![pathkey::canon(&r.path), r.at, r.auto_version, r.source, r.options, r.strength, r.proposal, r.reading, r.texture],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// How many runs are kept.
    pub fn auto_runs_count(&self) -> Result<i64> {
        Ok(self.reader().query_row("SELECT count(*) FROM auto_runs", [], |r| r.get(0))?)
    }

    /// The newest `limit` runs, newest first; `path` limits them to one photo's.
    pub fn auto_runs_list(&self, path: Option<&str>, limit: usize) -> Result<Vec<AutoRun>> {
        let conn = self.reader();
        let mut st = conn.prepare(
            "SELECT path, at, auto_version, source, options, strength, proposal, reading, texture FROM auto_runs
             WHERE (?1 IS NULL OR path = ?1) ORDER BY at DESC, id DESC LIMIT ?2",
        )?;
        let key = path.map(pathkey::canon);
        let rows = st
            .query_map(params![key, limit as i64], |r| {
                Ok(AutoRun { path: r.get(0)?, at: r.get(1)?, auto_version: r.get(2)?, source: r.get(3)?, options: r.get(4)?, strength: r.get(5)?, proposal: r.get(6)?, reading: r.get(7)?, texture: r.get(8)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Delete every kept run (the Settings button, after its confirmation). Returns how many went.
    pub fn auto_runs_delete_all(&self) -> Result<usize> {
        Ok(self.writer().execute("DELETE FROM auto_runs", [])?)
    }

    // ---------------------------------------------------------------- labels

    fn seed_labels(&self, defaults_file: Option<&Path>) -> Result<()> {
        let conn = self.writer();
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
        let conn = self.reader();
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
        self.writer()
            .execute("UPDATE labels SET name=?2 WHERE slot=?1", params![slot, name])?;
        Ok(())
    }

    // --------------------------------------------------------- develop edits

    /// The stored develop edit for a photo, as (params JSON, version).
    pub fn develop_get(&self, path: &str) -> Result<Option<(String, i64)>> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon(path);
        Ok(self
            .reader()
            .query_row(
                "SELECT params, params_version FROM develop_edits WHERE path=?1",
                [path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Store a develop edit and mark its sidecar dirty. If the row being
    /// replaced holds unparseable JSON (corrupt — from a prior crash or bug,
    /// never written by us intentionally), it is stashed in `meta` first
    /// instead of being silently overwritten and lost.
    pub fn develop_set(&self, path: &str, params_json: &str) -> Result<()> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon(path);
        let conn = self.writer();
        let existing: Option<String> = conn
            .query_row("SELECT params FROM develop_edits WHERE path=?1", [path], |r| r.get(0))
            .optional()?;
        let params_json = &lens_snapshot(existing.as_deref(), params_json, lens_default(&conn), true);
        if let Some(prev) = &existing {
            if !develop_row_readable(prev) {
                conn.execute(
                    "INSERT INTO meta(key,value) VALUES(?1,?2)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    params![format!("develop_corrupt_backup:{}", pathkey::canon(path)), prev],
                )?;
            }
        }
        conn.execute(
            "INSERT INTO develop_edits(path, params, params_version, edited_at, xmp_dirty)
             VALUES(?1, ?2, 1, unixepoch('subsec'), 1)
             ON CONFLICT(path) DO UPDATE SET params=excluded.params,
               edited_at=max(unixepoch('subsec'), edited_at + 0.001), xmp_dirty=1",
            params![path, params_json],
        )?;
        Ok(())
    }

    /// Flag + label for one photo (for the sidecar writer).
    pub fn photo_flag_label(&self, path: &str) -> Result<(i8, Option<String>)> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon(path);
        Ok(self
            .reader()
            .query_row(
                "SELECT p.flag, l.name FROM photos p
                 LEFT JOIN labels l ON l.slot = p.label_slot
                 WHERE p.path = ?1",
                [pathkey::canon(path)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((0, None)))
    }

    /// What the catalog holds about one photo besides its edits: the flag, the
    /// colour label's name, the capture time, the stored camera-facts blob and
    /// any decode error. `None` for a path the catalog has no row for.
    pub fn photo_record(&self, path: &ing::location::File) -> Result<Option<PhotoRecord>> {
        Ok(self
            .reader()
            .query_row(
                "SELECT p.flag, l.name, p.captured_at, p.exif, p.decode_error, p.stats
                 FROM photos p LEFT JOIN labels l ON l.slot = p.label_slot
                 WHERE p.path = ?1",
                [path.key()],
                |r| {
                    Ok(PhotoRecord {
                        flag: r.get(0)?,
                        label: r.get(1)?,
                        captured_at: r.get(2)?,
                        exif_json: r.get(3)?,
                        decode_error: r.get::<_, Option<String>>(4)?.filter(|e| !e.is_empty()),
                        stats_json: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    // ------------------------------------------------------------- sidecars

    /// Every photo whose sidecar is stale (a flag change or a develop edit),
    /// deduped case-insensitively.
    pub fn sidecar_dirty(&self) -> Result<Vec<String>> {
        let conn = self.reader();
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
            .filter(|p| seen.insert(pathkey::canon(p)))
            .collect())
    }

    /// Everything the sidecar of one photo should carry right now, plus the
    /// `edited_at` stamps read just before the state — pass these back to
    /// `sidecar_mark_clean` so a change landing mid-write isn't marked clean
    /// out from under it.
    pub fn sidecar_state(&self, path: &str) -> Result<(xmp::SidecarState, SidecarStamps)> {
        self.sidecar_state_hooked(path, || {})
    }

    /// [`Self::sidecar_state`] with `between` run once between its two reads (the stamps and the state),
    /// so a test can make a change land exactly there (#265). Not for the app.
    ///
    /// The stamps are read FIRST. The reads are separate snapshots, so a change can land between them:
    /// read in this order it leaves a state newer than its stamps, and `sidecar_mark_clean` (which wants the
    /// stamp to still match) leaves the row dirty for one more write. Read the other way round, the old
    /// state came with the new stamp: the old flag went to the sidecar and the newer one was marked clean
    /// and never written.
    #[doc(hidden)]
    pub fn sidecar_state_hooked(&self, path: &str, between: impl FnOnce()) -> Result<(xmp::SidecarState, SidecarStamps)> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon(path);
        let (photo_edited_at, develop_edited_at) = {
            let conn = self.reader();
            let photo_edited_at: Option<f64> = conn
                .query_row(
                    "SELECT edited_at FROM photos WHERE path=?1",
                    [pathkey::canon(path)],
                    |r| r.get(0),
                )
                .optional()?;
            let develop_edited_at: Option<f64> = conn
                .query_row(
                    "SELECT edited_at FROM develop_edits WHERE path=?1",
                    [path],
                    |r| r.get(0),
                )
                .optional()?;
            (photo_edited_at, develop_edited_at)
        };
        between();
        let (flag, label) = self.photo_flag_label(path)?;
        let dev = self.develop_get(path)?;
        let caption: Option<String> = self
            .reader()
            .query_row("SELECT caption FROM photos WHERE path=?1", [pathkey::canon(path)], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten();
        // Three states, like the caption: no label of ours leaves the sidecar's alone, one cleared here removes the
        // `xmp:Label` we wrote (`Some("")`), one set here is written.
        let cleared: bool = self
            .reader()
            .query_row("SELECT label_clear FROM photos WHERE path=?1", [pathkey::canon(path)], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some_and(|c| c != 0);
        let label = match label {
            None if cleared => Some(String::new()),
            other => other,
        };
        // The file's own orientation, read from its header, only for an edit that has geometry to write (#332): a crop and a
        // rotation are written in the camera's frame. A file that is not there (a card out) leaves it unknown.
        let exif_orientation = dev
            .as_ref()
            .filter(|(j, _)| ["crop_left", "crop_top", "crop_right", "crop_bottom", "straighten", "rotate_quarters", "flip_h", "flip_v"].iter().any(|k| j.contains(k)))
            .and_then(|_| Some(Path::new(path)).filter(|p| p.is_file()).map(|p| ing::orientation_of(p)));
        Ok((
            xmp::SidecarState {
                flag,
                label,
                params_json: dev.as_ref().map(|(j, _)| j.clone()),
                params_version: dev.map(|(_, v)| v).unwrap_or(1),
                caption,
                exif_orientation,
            },
            SidecarStamps { photo_edited_at, develop_edited_at },
        ))
    }

    /// Clear the dirty marks after a successful sidecar write — but only the
    /// rows that still carry the `edited_at` stamp they had when the state
    /// was read. A flag/edit change that landed while the write was in
    /// flight bumps `edited_at` and stays dirty for the next drain instead
    /// of being silently cleared.
    pub fn sidecar_mark_clean(&self, path: &str, stamps: &SidecarStamps) -> Result<()> {
        // Canonical form at the boundary: callers pass whatever the OS or the
        // UI handed them, and every stored path is canonical (see pathkey).
        let path = &pathkey::canon(path);
        let conn = self.writer();
        if let Some(edited) = stamps.develop_edited_at {
            conn.execute(
                "UPDATE develop_edits SET xmp_dirty=0 WHERE path=?1 AND edited_at=?2",
                params![path, edited],
            )?;
        }
        if let Some(edited) = stamps.photo_edited_at {
            conn.execute(
                "UPDATE photos SET xmp_dirty=0 WHERE path=?1 AND edited_at=?2",
                params![pathkey::canon(path), edited],
            )?;
        }
        // The sidecar as WE left it (#333): the seed tells a later change by someone else from our own write by this.
        if let Some(stamp) = xmp::sidecar_stamp(Path::new(path)) {
            conn.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![sidecar_stamp_key(path), stamp],
            )?;
        }
        Ok(())
    }

    /// Seed flags and develop edits from XMP sidecars found next to the media
    /// files in `dir` — only where the catalog has no fresher row (fresher =
    /// the DB row changed after the sidecar file did). Seeded rows are marked
    /// clean, since their content CAME from the sidecar. Returns
    /// what it changed, [`Seeded`].
    pub fn seed_dir_from_sidecars(&self, dir: &Path) -> Result<Seeded> {
        let Ok(rd) = std::fs::read_dir(dir) else { return Ok(Seeded::default()) };
        // Phase 1, with NO lock held (#215): list, stat and XML-parse every
        // sidecar. The window's own commands (the recents, the saved location, a
        // develop save) wait on the single writer lock, so holding it across
        // this file work froze the window for as long as the directory took to
        // read (hundreds of ms warm, seconds on a cold cache or a USB stick).
        struct Found {
            media: PathBuf,
            key: String,
            side_ms: i64,
            stamp: Option<String>,
            read: xmp::SidecarRead,
        }
        // Stat every sidecar first (cheap), then parse only when the folder is not as the last seed left it (#94).
        let mut stats: Vec<(PathBuf, i64)> = Vec::new();
        for entry in rd.filter_map(|e| e.ok()) {
            let media = entry.path();
            if !media.is_file() || !ing::is_media_path(&media) {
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
            stats.push((media, side_ms));
        }
        if stats.is_empty() {
            return Ok(Seeded::default());
        }
        let dir_key = pathkey::canon(&dir.to_string_lossy());
        let gate_key = format!("{SEED_GATE_PREFIX}{dir_key}");
        let before = self.seed_signature(&stats, &dir_key);
        if self.reader().query_row("SELECT value FROM meta WHERE key=?1", [&gate_key], |r| r.get::<_, String>(0)).optional()?.as_deref()
            == Some(before.as_str())
        {
            return Ok(Seeded::default());
        }
        let mut found: Vec<Found> = Vec::new();
        for (media, side_ms) in stats.iter().cloned() {
            #[cfg(test)]
            seed_hook::at_sidecar_read(self);
            let Some(read) = xmp::read_sidecar(&media) else { continue };
            let path = pathkey::from_path(&media);
            let key = pathkey::canon(&path);
            let stamp = xmp::sidecar_stamp(&media);
            found.push(Found { media, key, side_ms, stamp, read });
        }
        let parsed = found.len();
        // Phase 2: one transaction for the whole directory (findings #21/#86),
        // holding the lock only for the freshness checks and the writes. The first
        // open of a sidecar'd collection used to autocommit up to two writes per
        // photo (a separate fsync each, plus a fresh writer-mutex lock), which made a
        // fully-culled 4000-frame folder take tens of seconds to open. The per-photo
        // freshness checks are unchanged, so nothing is seeded that wasn't before.
        // (A sidecar rewritten between phase 1 and the commit is read at its
        // earlier content; the window is the length of this transaction.)
        let mut flags = 0usize;
        let mut edits = 0usize;
        let mut flag_changes: Vec<FlagChange> = Vec::new();
        // One id for the whole seed: the history guard of every flag it changes, and the `by` of the
        // fact the app publishes for them.
        let by = format!("sidecar-{}", uuid::Uuid::new_v4());
        let mut conn = self.writer();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?; // reads, then writes (#634)
        for Found { media, key, side_ms, stamp, read } in found {
            // When the row was last edited, before this photo's flag or label is seeded (which
            // re-stamps it): the caption below asks the same freshness question.
            let edited_before: Option<(f64, Option<String>)> = tx
                .query_row("SELECT edited_at, caption FROM photos WHERE path=?1", [&key], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if read.flag.is_some() || read.label.is_some() {
                // edited_at is REAL seconds, so this compares at the sidecar's
                // own millisecond resolution rather than rounding both to the
                // second (which used to discard a sidecar written in the same
                // second as a drain). Ties still go to the DB.
                let row: Option<(f64, i64, Option<i64>)> = tx
                    .query_row(
                        "SELECT edited_at, flag, label_slot FROM photos WHERE path=?1",
                        [&key],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                if row.as_ref().map_or(true, |(secs, ..)| *secs < side_ms as f64 / 1000.0) {
                    let filename = media
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let coll = Self::collection_for_photo(&tx, &key);
                    let flag = read.flag.map(|f| f.clamp(-1, 2)).unwrap_or(0);
                    let slot: Option<u8> = match &read.label {
                        Some(name) => match tx
                            .query_row("SELECT slot FROM labels WHERE name=?1", [name], |r| r.get(0))
                            .optional()?
                        {
                            Some(s) => Some(s),
                            // Lightroom's own colour word lands whatever the slots were renamed to (XMP-14).
                            None => color_word_slot(name),
                        },
                        None => None,
                    };
                    // A sidecar that says what the row already says is not news
                    // (Storylight's own drain wrote it): seeding it would re-stamp
                    // the row and put a fresh id in last_change, and the history
                    // would then refuse every undo of these photos (#209).
                    let same = row.as_ref().is_some_and(|(_, f, l)| {
                        (read.flag.is_none() || *f == i64::from(flag))
                            && (read.label.is_none() || *l == slot.map(i64::from))
                    });
                    if !same {
                        tx.execute(
                            "INSERT INTO photos(path, collection_id, filename, flag, label_slot, edited_at, xmp_dirty)
                             VALUES(?1, ?2, ?3, ?4, ?5, unixepoch('subsec'), 0)
                             ON CONFLICT(path) DO UPDATE SET
                               flag=CASE WHEN ?6 THEN excluded.flag ELSE photos.flag END,
                               label_slot=CASE WHEN ?7 THEN excluded.label_slot ELSE photos.label_slot END,
                               label_clear=CASE WHEN ?7 THEN 0 ELSE photos.label_clear END,
                               edited_at=unixepoch('subsec'), xmp_dirty=0",
                            params![key, coll, filename, flag, slot, read.flag.is_some(), read.label.is_some()],
                        )?;
                        // The sidecar just changed this flag behind the history's
                        // back, so no undo or redo may overwrite it. A fresh id (one
                        // for the whole seed), not a delete: a redo expecting "no
                        // earlier message" must not match a photo the sidecar just
                        // changed.
                        if read.flag.is_some() {
                            tx.execute(
                                "INSERT INTO last_change(path, field, msg_id) VALUES(?1, 'flag', ?2)
                                 ON CONFLICT(path, field) DO UPDATE SET msg_id=excluded.msg_id",
                                params![key, by],
                            )?;
                            let before = row.as_ref().map_or(0, |(_, f, _)| *f as i8);
                            if before != flag {
                                flag_changes.push(FlagChange { path: key.clone(), before, after: flag });
                            }
                        }
                        flags += 1;
                    }
                }
            }
            // The caption (#529): `dc:description`, where the catalog has no fresher row. A sidecar newer
            // than the row that has none takes the caption away (it was removed in Lightroom); one
            // that says what the row already says is not news.
            if edited_before.as_ref().map_or(true, |(secs, _)| *secs < side_ms as f64 / 1000.0) {
                let had = edited_before.as_ref().and_then(|(_, c)| c.clone()).filter(|c| !c.is_empty());
                if read.caption != had && (read.caption.is_some() || had.is_some()) {
                    let filename = media.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let coll = Self::collection_for_photo(&tx, &key);
                    tx.execute(
                        "INSERT INTO photos(path, collection_id, filename, caption, edited_at, xmp_dirty)
                         VALUES(?1, ?2, ?3, ?4, unixepoch('subsec'), 0)
                         ON CONFLICT(path) DO UPDATE SET caption=excluded.caption,
                           edited_at=unixepoch('subsec'), xmp_dirty=0",
                        params![key, coll, filename, read.caption.as_deref().unwrap_or("")],
                    )?;
                    flags += 1;
                }
            }
            // Someone else changed the crop since our write (#333). Our `storylight:Params` is in the sidecar, so the reader prefers it
            // over `crs:`, and a crop made in Lightroom afterwards was ignored and then written over. It counts as an outside edit
            // only when BOTH hold: the sidecar is not as we left it (its time and size are not the stamp recorded when we wrote it:
            // our own write-behind always makes the sidecar newer, so newer proves nothing), and its crop is not what our params
            // project to. Then Lightroom's geometry wins; its sliders are not looked at. With no stamp of ours (a sidecar from before
            // this was recorded) the current one is taken as the baseline and nothing is imported.
            if let (Some(ours), Some(crs_geo), Some(now)) = (&read.params_json, &read.crs_geometry, &stamp) {
                let skey = sidecar_stamp_key(&key);
                let recorded: Option<String> = tx.query_row("SELECT value FROM meta WHERE key=?1", [&skey], |r| r.get(0)).optional()?;
                let remember = |tx: &rusqlite::Transaction| -> Result<()> {
                    tx.execute(
                        "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                        params![skey, now],
                    )?;
                    Ok(())
                };
                match recorded {
                    None => remember(&tx)?,
                    Some(r) if &r == now => {}
                    Some(_) => {
                        let pending: Option<i64> = tx
                            .query_row("SELECT xmp_dirty FROM develop_edits WHERE path=?1", [&key], |r| r.get(0))
                            .optional()?;
                        // An edit of ours not yet written to the sidecar stands: the next drain overwrites the sidecar and re-stamps it.
                        if let Some(0) = pending {
                            if media.is_file() {
                                let exif = ing::orientation_of(&media);
                                if !xmp::geometry_matches(ours, exif, read.orientation, crs_geo) {
                                    let geometry = xmp::geometry_from_sidecar(crs_geo, read.orientation, exif);
                                    let merged = xmp::replace_geometry(ours, &geometry);
                                    tx.execute(
                                        "UPDATE develop_edits SET params=?2, edited_at=unixepoch('subsec'), xmp_dirty=0 WHERE path=?1",
                                        params![key, merged],
                                    )?;
                                    edits += 1;
                                }
                            }
                            remember(&tx)?;
                        }
                    }
                }
            }
            // Lightroom's crop, straighten, rotation and flips (#329), for a photo that has no edit of ours at all. Only the
            // geometry: Lightroom's slider values were chosen against Adobe's rendering and stay unimported (xmp.rs, `crs_params`).
            // The crop is in the camera's frame, so the file's own orientation is needed to put it where the user sees it.
            if read.params_json.is_none() {
                if let Some(crs) = &read.crs_params {
                    let has_edit: bool = tx
                        .query_row("SELECT 1 FROM develop_edits WHERE path=?1", [&key], |_| Ok(true))
                        .optional()?
                        .is_some();
                    if !has_edit && media.is_file() {
                        let geometry = xmp::geometry_from_sidecar(crs, read.orientation, ing::orientation_of(&media));
                        if !geometry.is_empty() {
                            let json = serde_json::Value::Object(geometry).to_string();
                            tx.execute(
                                "INSERT INTO develop_edits(path, params, params_version, edited_at, xmp_dirty)
                                 VALUES(?1, ?2, 1, unixepoch('subsec'), 0)
                                 ON CONFLICT(path) DO NOTHING",
                                params![key, json],
                            )?;
                            edits += 1;
                        }
                    }
                }
            }
            if let Some(json) = read.params_json {
                let row: Option<(f64, String, i64)> = tx
                    .query_row(
                        "SELECT edited_at, params, params_version FROM develop_edits WHERE path=?1",
                        [&key],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                // The same edit as the row holds (compared as JSON, not text): not news.
                let same = row.as_ref().is_some_and(|(_, params, version)| {
                    *version == read.params_version.unwrap_or(1)
                        && matches!(
                            (serde_json::from_str::<serde_json::Value>(params), serde_json::from_str::<serde_json::Value>(&json)),
                            (Ok(a), Ok(b)) if a == b
                        )
                });
                if !same && row.as_ref().map_or(true, |(secs, ..)| *secs < side_ms as f64 / 1000.0) {
                    tx.execute(
                        "INSERT INTO develop_edits(path, params, params_version, edited_at, xmp_dirty)
                         VALUES(?1, ?2, ?3, unixepoch('subsec'), 0)
                         ON CONFLICT(path) DO UPDATE SET params=excluded.params,
                           params_version=excluded.params_version,
                           edited_at=unixepoch('subsec'), xmp_dirty=0",
                        params![key, json, read.params_version.unwrap_or(1)],
                    )?;
                    edits += 1;
                }
            }
        }
        tx.commit()?;
        drop(conn);
        // Remember the folder as this seed left it; the next open with nothing new in it parses nothing. Taken after
        // the commit, since the seed itself adds rows.
        let after = self.seed_signature(&stats, &dir_key);
        let _ = self.meta_set(&gate_key, &after);
        Ok(Seeded { rows: flags, edits, flag_changes, by, parsed })
    }

    /// What a seed of `dir_key` compares to skip itself (#94): the sidecars (how many, the newest time, the sum of
    /// their times, so a copy in with an old time still shows) and how many photo rows and develop edits the catalog
    /// holds under the folder (so a forgotten photo is seeded again). Equal to what the last seed stored means
    /// nothing in or under the folder changed that could change what a seed does: a row only gets fresher, and the
    /// freshness check is the same as it was.
    fn seed_signature(&self, stats: &[(PathBuf, i64)], dir_key: &str) -> String {
        let lo = pathkey::dir_prefix(dir_key);
        let lo = lo.as_str();
        let hi = format!("{}0", &lo[..lo.len() - 1]); // '0' is the character after '/'
        let count = |table: &str| -> i64 {
            self.reader()
                .query_row(&format!("SELECT count(*) FROM {table} WHERE path >= ?1 AND path < ?2"), [lo, hi.as_str()], |r| r.get(0))
                .unwrap_or(-1)
        };
        let newest = stats.iter().map(|s| s.1).max().unwrap_or(0);
        let sum = stats.iter().fold(0i64, |a, s| a.wrapping_add(s.1));
        format!("{}:{newest}:{sum}:{}:{}", stats.len(), count("photos"), count("develop_edits"))
    }

    // ---------------------------------------------------------------- backup

    /// Take a backup into `catalog-backups\` next to the catalog (see [`backup`]): a checked, settled copy named by the time
    /// and `why`, then retention. On a read connection, not the writer: the copy is a snapshot under WAL, so a flag pressed
    /// meanwhile is written at once instead of waiting for the whole copy. Returns the new file; on a failure nothing older
    /// is touched (#385, #88).
    pub fn backup(&self, why: backup::Why) -> Result<PathBuf> {
        backup::make(&self.reader(), &self.db_path, why, chrono::Local::now().naive_local())
    }

    /// How old the newest backup is (by its name), or None when there is none yet or its time is ahead of the clock.
    pub fn newest_backup_age(&self) -> Option<Duration> {
        backup::newest_age(&self.db_path, chrono::Local::now().naive_local())
    }

    /// Remove collection rows that today's rules would never have created.
    ///
    /// The exclusions in [`Self::is_excluded_dir`] stop the scan making new
    /// junk, but 33 scratch directories were registered before they existed
    /// and nothing removes a collection once registered. Deliberately narrow:
    ///
    /// - **`source='registered'` only.** An `import` row records that
    ///   Storylight copied files somewhere and verified them; that is history,
    ///   not a guess, and is never deleted by a cleanup.
    /// - **No kept stacks.** A stack is a user decision. If one exists, someone
    ///   worked in that folder and it is not junk whatever its name.
    ///
    /// Flags and develop edits are keyed by path, not by collection, so they
    /// are untouched either way — and `photos.collection_id` is
    /// `ON DELETE SET NULL`, so nothing cascades into a photo.
    ///
    /// Returns the names removed, for the log.
    pub fn prune_excluded_collections(&self) -> Result<Vec<String>> {
        let conn = self.writer();
        let rows: Vec<(i64, String, String)> = conn
            .prepare("SELECT id, path, name FROM collections WHERE source='registered'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        // Only the folders below the library root count: the scan skips an excluded folder it finds below the root,
        // and a root that itself sits under `_Archive` or `.photos` is the user's choice, not junk (#301). With no
        // root set, the whole path is tested as before.
        // (#870: below the root a folder is in, which may be an Overflow place)
        let settings = self.settings();
        let mut removed = Vec::new();
        for (id, path, name) in rows {
            let canon = pathkey::canon(&path);
            let root = media_resources::media_resource_of(&settings, &path).map(|r| pathkey::canon(&r.path)).unwrap_or_default();
            let below = Self::below_root(&canon, &root);
            let excluded = Path::new(below)
                .components()
                .any(|c| Self::is_excluded_dir(&c.as_os_str().to_string_lossy()));
            if !excluded {
                continue;
            }
            // Kept stacks only: drafts are the grouping pass's disposable
            // suggestion, written on first open, and cascade away with the row.
            let kept: i64 = conn.query_row(
                "SELECT count(*) FROM stacks WHERE collection_id=?1 AND draft=0",
                [id],
                |r| r.get(0),
            )?;
            if kept > 0 {
                continue;
            }
            conn.execute("DELETE FROM collections WHERE id=?1", [id])?;
            removed.push(name);
        }
        Ok(removed)
    }

    /// `path` (canonical) without the library `root` (canonical) at its front, when it lies under it; else `path` whole.
    fn below_root<'a>(path: &'a str, root: &str) -> &'a str {
        let root = pathkey::trim_trailing(root);
        if root.is_empty() {
            return path;
        }
        match path.strip_prefix(root) {
            Some("") => "", // the root itself: nothing below it to test
            Some(rest) if rest.starts_with('/') => rest.trim_start_matches('/'),
            _ => path,
        }
    }

    /// Best-effort re-registration of collections after a corruption rebuild: the folder list comes back from its breadcrumb, and the folder imports
    /// go into is walked. The other folders are NOT walked: reading a drive is the user's to start (#870).
    fn rebuild_collections_from_breadcrumb(&self) {
        let Some(dir) = self.db_path.parent() else { return };
        let mut s = self.settings();
        if s.list().is_empty() {
            let crumb = std::fs::read_to_string(dir.join(BREADCRUMB)).ok().and_then(|j| serde_json::from_str::<Breadcrumb>(&j).ok());
            let (folders, import_destination) = match crumb {
                Some(c) => (c.folders, c.import_destination),
                None => (Self::folders_from_old_breadcrumbs(dir), String::new()),
            };
            if !folders.is_empty() {
                s.folders = Some(folders);
                s.import_destination = import_destination;
                let _ = self.save_settings(&s);
                s = self.settings();
            }
        }
        let root = s.default_import_path().to_string();
        if root.is_empty() {
            return;
        }
        // Marked walked (#89): the rebuild found these folders, the user did not choose them, and nothing after it tells them apart
        // otherwise. The mark clears the first time the user acts on a collection ([`ops::Op::apply_recorded`]).
        let _ = self.walk_register(Path::new(&root), true, false, &|| false);
    }

    /// The list the two breadcrumb files of builds before #1137 spell: the library root's one line, then the read-in-place folders.
    fn folders_from_old_breadcrumbs(dir: &Path) -> Vec<ing::MediaResource> {
        let root = std::fs::read_to_string(dir.join("library-root.txt")).unwrap_or_default();
        let others = std::fs::read_to_string(dir.join("overflow-roots.json")).ok().and_then(|j| serde_json::from_str::<Vec<ing::MediaResource>>(&j).ok()).unwrap_or_default();
        let root = Some(root.trim()).filter(|r| !r.is_empty()).map(ing::MediaResource::at);
        root.into_iter().chain(others).collect()
    }

    /// Directories the scan must not turn into collections.
    ///
    /// The rule is "a folder with media in it is a collection", which is right
    /// for a shoot and wrong for everything that merely happens to contain a
    /// file. On 2026-08-09 the library held 33 `Temporary Folder <GUID>`
    /// directories under a `TempParent` — another tool's interrupted-import
    /// leftovers, one truncated CR3 each — plus Storylight's own
    /// `_contact-sheets` output, all registered as collections and all
    /// unopenable. They crowded out the real shoots.
    ///
    /// Leading `_` and `.` cover app output and hidden directories generally,
    /// which is why they are here rather than a `_contact-sheets` special case.
    fn is_excluded_dir(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        name.starts_with('_')
            || name.starts_with('.')
            || lower == "tempparent"
            || lower.starts_with("temporary folder")
    }

    /// Register every folder under `root` that holds photos as a collection (marked `walked` when `mark_walked`), and
    /// return the ones that were new (#324). A folder already in the catalog (even one the user removed) is left exactly as it is. A folder
    /// below `root` whose name starts with `_` or `.`, or is a scratch folder, is skipped with everything inside it
    /// ([`Catalog::is_excluded_dir`], the rule the startup prune uses); `root` itself is not tested. `include_root`
    /// registers `root` too when it holds photos directly. Only the listing of folders is read: no sidecar, no
    /// thumbnail. `cancelled` is asked before each folder; what was registered by then stays.
    pub fn walk_register(&self, root: &Path, mark_walked: bool, include_root: bool, cancelled: &dyn Fn() -> bool) -> Result<Vec<String>> {
        self.walk_register_with(root, mark_walked, include_root, cancelled, &WalkRules::default())
    }

    /// [`Self::walk_register`] with an Overflow root's rules (#870): the folders in `rules.exclude` are not entered, and a collection found in or
    /// under a `rules.sensitive` folder is registered SENSITIVE in the same statement that creates it, so there is no moment it could show.
    pub fn walk_register_with(&self, root: &Path, mark_walked: bool, include_root: bool, cancelled: &dyn Fn() -> bool, rules: &WalkRules) -> Result<Vec<String>> {
        let mut added = Vec::new();
        self.walk_dir(root, 0, mark_walked, include_root, cancelled, rules, &mut added)?;
        Ok(added)
    }

    /// The collections the library walk registered by itself (`walked` = 1), canonical paths: what #89 and #61 read to
    /// tell a walked folder from a deliberate one.
    pub fn walked_collections(&self) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT path FROM collections WHERE walked=1 AND removed_at IS NULL ORDER BY id")?;
        let rows = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(rows)
    }

    fn walk_dir(&self, dir: &Path, depth: usize, mark_walked: bool, include_root: bool, cancelled: &dyn Fn() -> bool, rules: &WalkRules, added: &mut Vec<String>) -> Result<()> {
        if depth > WALK_MAX_DEPTH || cancelled() {
            return Ok(());
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return Ok(()) };
        let mut has_media = false;
        let mut subdirs = Vec::new();
        for e in rd.filter_map(|e| e.ok()) {
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                // (a symlink or junction is not a directory here, so the walk cannot loop)
                // Excluded at the parent, so the walk never descends into one: a scratch directory's children are scratch too.
                if e.file_name().to_str().is_some_and(Self::is_excluded_dir) || rules.excludes(&e.path()) {
                    continue;
                }
                subdirs.push(e.path());
            } else if kind.is_file() && ing::is_media_path(&e.path()) {
                has_media = true;
            }
        }
        if has_media && (depth > 0 || include_root) {
            let canon = pathkey::canon_keep_case(&pathkey::from_path(dir));
            let known: i64 = self.reader().query_row("SELECT count(*) FROM collections WHERE path=?1", [&canon], |r| r.get(0))?;
            if known == 0 {
                let name = dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if rules.is_sensitive(&canon) {
                    // one statement: the row is born Sensitive (#707), walked or not, so it is never visible in between
                    self.writer().execute(
                        "INSERT INTO collections(path,name,source,sensitive,walked) VALUES(?1,?2,'registered',1,?3) ON CONFLICT(path) DO NOTHING",
                        params![&canon, &name, mark_walked as i64],
                    )?;
                } else {
                    self.collection_add(&canon, &name, "registered")?;
                    if mark_walked {
                        self.writer().execute("UPDATE collections SET walked=1 WHERE path=?1", [&canon])?;
                    }
                }
                added.push(canon);
            }
        }
        for s in subdirs {
            self.walk_dir(&s, depth + 1, mark_walked, include_root, cancelled, rules, added)?;
        }
        Ok(())
    }
}

/// One collection's numbers for Welcome, from [`Catalog::folder_stats_for`] (#1059).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct FolderStat {
    /// Photos directly in the folder (what [`Catalog::photo_summary_in`] counts).
    pub photos: usize,
    /// The newest capture time among photos under the folder, subfolders included (what [`Catalog::captured_range_under`] says).
    pub newest: Option<i64>,
}

/// The catalog's count of one folder's photos — see [`Catalog::photo_summary_in`].
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PhotoSummary {
    pub photos: usize,
    /// Photos the index pass has stored EXIF for (which is what tags come from).
    pub indexed: usize,
    /// Earliest and latest EXIF capture time, unix seconds.
    pub captured: Option<(i64, i64)>,
    /// Photos with a stored decode error (a file the decoder could not read): a folder where this equals `photos` holds nothing that can be
    /// shown (#90).
    pub undecodable: usize,
}

// ------------------------------------------------------- the entries tree (v14)
//
// Stack membership is `entries` rows: a photo under a stack, positioned. These
// are the only writers of photo entries outside the migration.

/// The photo row for `filename` in collection `coll`, created if the catalog
/// has never seen it. `filename` keeps the case the caller gave (the scan's
/// own spelling), which is what stack members are compared by.
fn photo_id(conn: &rusqlite::Connection, coll: i64, filename: &str) -> Result<Option<i64>> {
    let coll_path: String = conn.query_row("SELECT path FROM collections WHERE id=?1", [coll], |r| r.get(0))?;
    let key = pathkey::canon(&pathkey::join(&coll_path, filename));
    conn.execute(
        "INSERT INTO photos(path, collection_id, filename, edited_at) VALUES(?1, ?2, ?3, 0)
         ON CONFLICT(path) DO UPDATE SET
           collection_id=COALESCE(photos.collection_id, excluded.collection_id),
           filename=excluded.filename
         WHERE photos.collection_id IS NULL OR photos.filename IS NOT excluded.filename",
        params![key, coll, filename],
    )?;
    // None: the insert was skipped because the photo was removed from Storylight (#859, the `excluded` trigger); callers leave it out
    Ok(conn.query_row("SELECT id FROM photos WHERE path=?1", [&key], |r| r.get(0)).optional()?)
}

/// The photo row for `filename` in collection `coll`, if there is one.
fn photo_id_if_any(conn: &rusqlite::Connection, coll: i64, filename: &str) -> Result<Option<i64>> {
    let coll_path: String = conn.query_row("SELECT path FROM collections WHERE id=?1", [coll], |r| r.get(0))?;
    let key = pathkey::canon(&pathkey::join(&coll_path, filename));
    Ok(conn.query_row("SELECT id FROM photos WHERE path=?1", [&key], |r| r.get(0)).optional()?)
}

/// Make `files` exactly the members of `stack_id`, in that order. A photo has
/// one entry, so moving it here takes it out of any other stack (exclusive
/// membership). A former member not in `files` stays in the collection as a
/// loose photo: removing it was deliberate, so grouping leaves it be.
pub(crate) fn set_members(conn: &rusqlite::Connection, stack_id: i64, files: &[String]) -> Result<()> {
    let coll: i64 = conn.query_row("SELECT collection_id FROM stacks WHERE id=?1", [stack_id], |r| r.get(0))?;
    let mut ids = Vec::with_capacity(files.len());
    for f in files {
        if let Some(id) = photo_id(conn, coll, f)? {
            ids.push(id); // (a removed photo is left out of the stack, #859)
        }
    }
    // A stack with no place yet takes the earliest place its photos had, so a
    // stack made where the user dropped stays there (not at the end).
    let own = stack_position(conn, stack_id)?;
    let mut hint: Option<i64> = None;
    if own.is_none() {
        for id in &ids {
            if let Some(p) = top_position_of_photo(conn, *id)? {
                hint = Some(hint.map_or(p, |h| h.min(p)));
            }
        }
    }
    // Members leaving: loose under the collection.
    let keep: std::collections::HashSet<i64> = ids.iter().copied().collect();
    let current: Vec<i64> = {
        let mut st = conn.prepare(
            "SELECT child_id FROM entries WHERE parent_kind='stack' AND parent_id=?1 AND child_kind='photo'",
        )?;
        let v = st.query_map([stack_id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        v
    };
    for old in current.into_iter().filter(|id| !keep.contains(id)) {
        conn.execute(
            "UPDATE entries SET parent_kind='collection', parent_id=?2, position=?3
             WHERE child_kind='photo' AND child_id=?1",
            params![old, coll, own],
        )?;
    }
    for (pos, id) in ids.iter().enumerate() {
        conn.execute(
            "INSERT INTO entries(parent_kind, parent_id, child_kind, child_id, position)
             VALUES('stack', ?1, 'photo', ?2, ?3)
             ON CONFLICT(child_kind, child_id) DO UPDATE SET
               parent_kind='stack', parent_id=excluded.parent_id, position=excluded.position",
            params![stack_id, id, pos as i64],
        )?;
    }
    if let Some(p) = hint {
        conn.execute(
            "UPDATE entries SET position=?2 WHERE child_kind='stack' AND child_id=?1 AND position IS NULL",
            params![stack_id, p],
        )?;
    }
    Ok(())
}

/// Where a stack sits among its collection's elements (`None` = unplaced).
fn stack_position(conn: &rusqlite::Connection, stack_id: i64) -> Result<Option<i64>> {
    Ok(conn
        .query_row("SELECT position FROM entries WHERE child_kind='stack' AND child_id=?1", [stack_id], |r| r.get(0))
        .optional()?
        .flatten())
}

/// Where a photo sits among its collection's elements: its own position when
/// loose, its stack's when in one.
fn top_position_of_photo(conn: &rusqlite::Connection, photo: i64) -> Result<Option<i64>> {
    let row: Option<(String, i64, Option<i64>)> = conn
        .query_row(
            "SELECT parent_kind, parent_id, position FROM entries WHERE child_kind='photo' AND child_id=?1",
            [photo],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match row {
        Some((k, stack, _)) if k == "stack" => stack_position(conn, stack),
        Some((_, _, pos)) => Ok(pos),
        None => Ok(None),
    }
}

/// Before a stack is deleted, its photos become loose where it was, so a
/// dissolve leaves them in its place rather than at the end of the grid: in
/// the stack's own order, one apart from the stack's slot up, so no two tie
/// (the stack's neighbours are [`ORDER_GAP`] away).
fn loosen_stack(conn: &rusqlite::Connection, stack_id: i64) -> Result<()> {
    let pos = stack_position(conn, stack_id)?;
    let members: Vec<i64> = {
        let mut st = conn.prepare(
            "SELECT child_id FROM entries WHERE parent_kind='stack' AND parent_id=?1 AND child_kind='photo'
             ORDER BY position, rowid",
        )?;
        let v = st.query_map([stack_id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        v
    };
    for (i, photo) in members.iter().enumerate() {
        let at = pos.map(|p| p + (i as i64).min(ORDER_GAP - 1));
        conn.execute(
            "UPDATE entries SET parent_kind='collection',
               parent_id=(SELECT collection_id FROM stacks WHERE id=?1), position=?3
             WHERE child_kind='photo' AND child_id=?2",
            params![stack_id, photo, at],
        )?;
    }
    Ok(())
}

/// The spacing between positions [`CatalogTx::set_order`] writes, so a later
/// insert between two neighbours fits without renumbering.
pub const ORDER_GAP: i64 = 1024;

/// A top-level element of a collection: a stack, by uuid, or a loose photo, by
/// filename. Serialised as `{"stack": uuid}` / `{"photo": filename}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Element {
    Stack(String),
    Photo(String),
}

/// The positions that placing `order` gives a collection whose elements stand at
/// `current`: the listed elements in that order, spaced so a later insert has
/// room, then the placed elements the list left out, after them in their own
/// order (so no two positions tie). Pure: nothing is read or written.
pub fn order_positions(current: &[(Element, Option<i64>)], order: &[Element]) -> Vec<(Element, Option<i64>)> {
    let mut items: Vec<(Element, Option<i64>)> =
        order.iter().enumerate().map(|(i, el)| (el.clone(), Some((i as i64 + 1) * ORDER_GAP))).collect();
    let listed: std::collections::HashSet<&Element> = order.iter().collect();
    let mut rest: Vec<(i64, Element)> = current
        .iter()
        .filter_map(|(el, p)| p.filter(|_| !listed.contains(el)).map(|p| (p, el.clone())))
        .collect();
    rest.sort();
    let n = items.len() as i64;
    items.extend(rest.into_iter().enumerate().map(|(i, (_, el))| (el, Some((n + i as i64 + 1) * ORDER_GAP))));
    items
}

/// The positions of a collection's top-level elements (its stacks and loose
/// photos), `None` where never placed. Sorted by element, so two readings of
/// the same state compare equal.
fn positions_in(conn: &rusqlite::Connection, coll: i64) -> Result<Vec<(Element, Option<i64>)>> {
    let mut st = conn.prepare_cached(
        "SELECT e.child_kind, p.uuid, ph.filename, e.position FROM entries e
         LEFT JOIN stacks p ON e.child_kind = 'stack' AND p.id = e.child_id
         LEFT JOIN photos ph ON e.child_kind = 'photo' AND ph.id = e.child_id
         WHERE e.parent_kind = 'collection' AND e.parent_id = ?1",
    )?;
    let rows = st.query_map([coll], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?, r.get(3)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (kind, uuid, filename, pos) = row?;
        let el = match (kind.as_str(), uuid, filename) {
            ("stack", Some(u), _) => Element::Stack(u),
            ("photo", _, Some(f)) => Element::Photo(f),
            _ => continue,
        };
        out.push((el, pos));
    }
    out.sort();
    Ok(out)
}

/// Set the position of each listed top-level element of `coll`. An element
/// that isn't one (a photo inside a stack, or one grouping hasn't handled) is
/// left alone: no entry is made for it.
fn set_positions_in(conn: &rusqlite::Connection, coll: i64, items: &[(Element, Option<i64>)]) -> Result<()> {
    for (el, pos) in items {
        match el {
            Element::Stack(u) => {
                conn.execute(
                    "UPDATE entries SET position = ?3
                     WHERE child_kind = 'stack' AND parent_kind = 'collection' AND parent_id = ?2
                       AND child_id = (SELECT id FROM stacks WHERE uuid = ?1)",
                    params![u, coll, pos],
                )?;
            }
            Element::Photo(f) => {
                if let Some(id) = photo_id_if_any(conn, coll, f)? {
                    conn.execute(
                        "UPDATE entries SET position = ?3
                         WHERE child_kind = 'photo' AND child_id = ?1
                           AND parent_kind = 'collection' AND parent_id = ?2",
                        params![id, coll, pos],
                    )?;
                }
            }
        }
    }
    Ok(())
}

/// A stack's member filenames, in their order.
fn members_of(conn: &rusqlite::Connection, stack_id: i64) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "SELECT ph.filename FROM entries e JOIN photos ph ON ph.id = e.child_id
         WHERE e.parent_kind='stack' AND e.parent_id=?1 AND e.child_kind='photo'
         ORDER BY e.position, e.rowid",
    )?;
    let v = st.query_map([stack_id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}

/// Delete the stacks of `coll` (other than `keep`) with no members left.
fn delete_emptied_stacks(conn: &rusqlite::Connection, coll: i64, keep: Option<i64>) -> Result<()> {
    conn.execute(
        "DELETE FROM stacks WHERE collection_id=?1 AND id IS NOT ?2
           AND id NOT IN (SELECT parent_id FROM entries WHERE parent_kind='stack')",
        params![coll, keep],
    )?;
    Ok(())
}

/// The exclusive upper bound of a prefix range: the prefix with its final char
/// (always the trailing `/`) bumped by one, so `col >= prefix AND col <
/// prefix_upper` matches exactly the rows whose value starts with `prefix`.
/// `None` only for a final char with no successor code point, where the caller
/// falls back to an unscoped query.
/// A relink's way of saying where a path string goes: the old folder's name for anything that starts with it, in the
/// forms the catalog keeps paths in (a photo's path, a collection, a grouping key `dir|file`, and those after the
/// `image:`, `order:`, `cover:` and `name:` of a scope or a last-change key).
struct PathReroot {
    old_canon: String,
    new_canon: String,
    new_kept: String,
}

impl PathReroot {
    fn new(old: &str, new_kept: &str) -> Self {
        let trim = |s: String| pathkey::trim_trailing(&s).to_string();
        PathReroot { old_canon: trim(pathkey::canon(old)), new_canon: trim(pathkey::canon(new_kept)), new_kept: trim(pathkey::slashes(new_kept)) }
    }

    /// `s` with the old folder replaced, or `None` when it does not start with it (as a whole folder: a sibling whose name
    /// starts the same way is not it).
    fn string(&self, s: &str) -> Option<String> {
        let t = pathkey::slashes(s);
        for lead in ["", "image:", "order:", "cover:", "name:"] {
            if t.len() < lead.len() || !t.is_char_boundary(lead.len()) || !t[..lead.len()].eq_ignore_ascii_case(lead) {
                continue;
            }
            let rest = &t[lead.len()..];
            let n = self.old_canon.len();
            if rest.len() < n || !rest.is_char_boundary(n) || rest[..n].to_lowercase() != self.old_canon {
                continue;
            }
            let after = &rest[n..];
            if !(after.is_empty() || after.starts_with('/') || after.starts_with('|')) {
                continue;
            }
            // lower case where it was (a photo's or a grouping's key), as the user typed it where it was (a collection)
            let new = if rest[..n] == self.old_canon { &self.new_canon } else { &self.new_kept };
            return Some(format!("{}{new}{after}", &t[..lead.len()]));
        }
        None
    }

    fn walk(&self, v: &mut serde_json::Value) {
        match v {
            serde_json::Value::String(s) => {
                if let Some(n) = self.string(s) {
                    *s = n;
                }
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| self.walk(x)),
            serde_json::Value::Object(o) => o.values_mut().for_each(|x| self.walk(x)),
            _ => {}
        }
    }

    /// A JSON column's text with every path in it re-rooted; text that is not JSON is left as it was.
    fn json_text(&self, text: &str) -> String {
        match serde_json::from_str::<serde_json::Value>(text) {
            Ok(mut v) => {
                self.walk(&mut v);
                v.to_string()
            }
            Err(_) => text.to_string(),
        }
    }
}

fn prefix_upper(prefix: &pathkey::DirPrefix) -> Option<String> {
    let prefix = prefix.as_str();
    let last = prefix.chars().next_back()?;
    let next = char::from_u32(last as u32 + 1)?;
    let mut s = prefix[..prefix.len() - last.len_utf8()].to_string();
    s.push(next);
    Some(s)
}

/// SQL for the real EXIF capture time the EXIF pass stored inside the JSON
/// column `col` (`ExifFacts.captured_at`, unix seconds), or NULL. `json_valid`
/// first, so one malformed blob reads as "no EXIF time" instead of failing the
/// whole statement (and the transaction around it).
/// The content keys the catalog remembers ([`Catalog::library_key_index`]).
#[derive(Debug, Default, Clone)]
pub struct LibraryKeys {
    pub by_key: std::collections::HashMap<String, Vec<String>>,
    pub sizes: std::collections::HashSet<u64>,
}

/// A file's content key and whether this call had to compute it ([`Catalog::content_key`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentKey {
    pub key: String,
    pub fresh: bool,
}

/// The `meta` key that holds the stamp (modified time and size) our own last write left on the sidecar of `media_key`.
pub(crate) fn sidecar_stamp_key(media_key: &str) -> String {
    format!("sidecar_stamp:{}", pathkey::canon(&xmp::sidecar_path(Path::new(media_key)).to_string_lossy()))
}

fn exif_captured_at(col: &str) -> String {
    format!("(CASE WHEN json_valid({col}) THEN json_extract({col}, '$.captured_at') END)")
}

/// Test hook: runs just before each sidecar is read in `seed_dir_from_sidecars`.
#[cfg(test)]
pub(crate) mod seed_hook {
    use super::Catalog;
    pub(crate) static AT_READ: std::sync::Mutex<Option<fn(&Catalog)>> = std::sync::Mutex::new(None);

    pub(crate) fn at_sidecar_read(c: &Catalog) {
        let hook = *AT_READ.lock().unwrap();
        if let Some(f) = hook {
            f(c);
        }
    }
}

#[cfg(test)]
mod open_copy_tests {
    use super::*;

    /// #1053 part 2 (incident 4152, the 11-21 case): under a test the default catalog is a scratch one in the test's own temp folder, never the person's
    /// `%APPDATA%\Storylight\catalog.slcat`; the real one is reached only by `open_default_real`.
    #[test]
    fn under_test_the_default_catalog_is_a_scratch_one() {
        let temp = std::env::temp_dir();
        assert!(appdata_dir().starts_with(&temp), "{}", appdata_dir().display());
        assert!(catalog_path().starts_with(&temp), "{}", catalog_path().display());
        let (cat, _) = Catalog::open_default().unwrap();
        drop(cat);
        assert!(catalog_path().is_file(), "the scratch catalog was made where the test can see it");
    }

    /// A tool opens a copy of a catalog, never the live one (#756). The "live" path here is a stand-in file in a
    /// temp folder, so the test cannot touch the real catalog whatever it does.
    #[test]
    fn the_live_catalog_is_refused_and_a_copy_opens() {
        let dir = std::env::temp_dir().join(format!("sl-open-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let live = dir.join("live.slcat");
        let (cat, _) = Catalog::open_at(&live, None).unwrap();
        drop(cat);

        let err = Catalog::open_copy_unless(&live, &live).err().expect("the live catalog is refused");
        assert!(err.to_string().contains("live catalog"), "{err}");
        let slashes = std::path::PathBuf::from(live.to_string_lossy().replace('\\', "/"));
        assert!(Catalog::open_copy_unless(&slashes, &live).is_err(), "a forward-slash spelling of the live path");
        let dotted = dir.join(".").join("live.slcat");
        assert!(Catalog::open_copy_unless(&dotted, &live).is_err(), "a ./ spelling of the live path");

        let copy = dir.join("copy.slcat");
        let (cat, _) = Catalog::open_copy_unless(&copy, &live).expect("a copy opens");
        drop(cat);
        assert!(copy.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn history_naming_gives_the_applied_naming_steps_newest_first() {
        let root = std::env::temp_dir().join(format!("sl-history-naming-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (cat, _) = super::Catalog::open_at(&root.join("c.slcat"), None).unwrap();
        let name = |k: &str| super::Op::SetName { scope: "grouping".into(), key: k.into(), name: None, stack: None };
        let flag = super::Op::SetFlag { path: "c:/shoot/a.cr3".into(), flag: 1 };
        let ids: Vec<i64> = cat
            .transaction(|tx| {
                [name("c:/shoot|a.cr3"), flag.clone(), super::Op::Batch { ops: vec![flag.clone(), name("c:/shoot|b.cr3")] }, name("c:/shoot|c.cr3")]
                    .iter()
                    .enumerate()
                    .map(|(i, op)| {
                        let json = serde_json::to_string(op)?;
                        tx.history_push(&super::NewHistory { scope: "library".into(), msg_id: format!("m{i}"), topic: "t".into(), actor: "user".into(), label: "l".into(), op: json.clone(), inverse: json, prev: "[]".into() })
                    })
                    .collect()
            })
            .unwrap();
        cat.transaction(|tx| tx.history_set_state(ids[3], true)).unwrap();
        let got = cat.history_naming("library").unwrap();
        assert_eq!(got, vec![super::Op::Batch { ops: vec![flag, name("c:/shoot|b.cr3")] }, name("c:/shoot|a.cr3")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1141: a photo's undo orders its own steps and the library's by time, so a clock set back between two pushes must not put the second before the first.
    #[test]
    fn a_step_pushed_after_the_clock_went_back_is_still_the_later_one() {
        let dir = std::env::temp_dir().join(format!("sl-history-clock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = super::Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let entry = |scope: &str, msg: &str| super::NewHistory {
            scope: scope.into(),
            msg_id: msg.into(),
            topic: "develop.set".into(),
            actor: "user".into(),
            label: msg.into(),
            op: r#"{"op":"batch","ops":[]}"#.into(),
            inverse: r#"{"op":"batch","ops":[]}"#.into(),
            prev: "[]".into(),
        };
        cat.transaction(|tx| {
            let first = tx.history_push(&entry("image:c:/a.cr3", "first"))?;
            // the first was stamped by a clock an hour ahead of the one the second is pushed under
            tx.tx.execute("UPDATE history SET created_at = created_at + 3600 WHERE id=?1", [first])?;
            tx.history_push(&entry("library", "second"))?;
            Ok(())
        })
        .unwrap();
        let at = |scope: &str| cat.history_list(scope, 1).unwrap()[0].created_at;
        assert!(at("library") > at("image:c:/a.cr3"), "pushed second, ordered second");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1070 A2b-1: the relink's folder strings come out as the hand-written version made them, for the corpus the env var `SL_PATH_CORPUS` names
    /// (one path per line, CSV first column) and for the awkward shapes: a drive root, a share, trailing slashes, backslashes, mixed case.
    #[test]
    fn the_reroot_keeps_the_forms_the_hand_written_code_made() {
        fn hand_written(old: &str, new_kept: &str) -> (String, String, String) {
            let trim = |s: String| s.trim_end_matches('/').to_string();
            (trim(storylight_ingest::pathkey::canon(old)), trim(storylight_ingest::pathkey::canon(new_kept)), trim(new_kept.replace('\\', "/")))
        }
        let mut pairs: Vec<(String, String)> = [
            (r"D:\Shoots\A", r"F:\Archive\A"),
            (r"D:\Shoots\A\", r"F:\Archive\A\"),
            ("d:/shoots/a/", "F:/Archive/A"),
            (r"D:\", r"F:\"),
            ("D:/", "F:/"),
            (r"\\server\share\Shoots", r"\\other\share\Shoots"),
            ("/home/n/Shoots", "/mnt/n/Shoots/"),
            (r"D:\Shoots\Ünï\Café", r"D:\Shoots\Ünï\Café2"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        if let Ok(p) = std::env::var("SL_PATH_CORPUS") {
            for l in std::fs::read_to_string(p).unwrap_or_default().lines().skip(1) {
                if let Some(path) = l.split(',').next().map(|x| x.trim_matches('"')).filter(|x| !x.is_empty()) {
                    let dir = path.rsplit_once(['/', '\\']).map(|(d, _)| d).unwrap_or(path);
                    pairs.push((dir.to_string(), format!("{dir}-moved")));
                }
            }
        }
        for (old, new_kept) in &pairs {
            let r = super::PathReroot::new(old, new_kept);
            let (a, b, c) = hand_written(old, new_kept);
            assert_eq!((r.old_canon.as_str(), r.new_canon.as_str(), r.new_kept.as_str()), (a.as_str(), b.as_str(), c.as_str()), "{old} -> {new_kept}");
        }
    }

    use super::{pathkey, prefix_upper};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// #965: the set-aside never REPLACES a file that is already under a name it wants (on Windows a rename replaces its target): a redo finds the
    /// first try's log under the aside name, and a log made since beside the catalog; the first stays byte for byte and the new one goes to a free name.
    #[test]
    fn the_set_aside_never_replaces_a_file_already_under_the_aside_name() {
        let d = std::env::temp_dir().join(format!("sl-set-aside-no-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (db, aside) = (d.join("c.slcat"), d.join("c.slcat.corrupt-1"));
        std::fs::write(&db, b"the catalog").unwrap();
        std::fs::write(d.join("c.slcat-wal"), b"a log made since").unwrap();
        std::fs::write(d.join("c.slcat.corrupt-1-wal"), b"the first try's log").unwrap();
        std::fs::write(&aside, b"an earlier catalog").unwrap();
        super::Catalog::set_aside(&db, &aside).map_err(|e| e.0).unwrap();
        let read = |n: &str| std::fs::read(d.join(n)).ok();
        assert_eq!(read("c.slcat.corrupt-1-wal").as_deref(), Some(&b"the first try's log"[..]), "the first try's log is untouched");
        assert_eq!(read("c.slcat.corrupt-1").as_deref(), Some(&b"an earlier catalog"[..]), "and so is a catalog already under the name");
        let mut moved: Vec<Vec<u8>> = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("c.slcat.corrupt-1")).map(|e| std::fs::read(e.path()).unwrap()).collect();
        moved.sort();
        for want in [&b"the catalog"[..], &b"a log made since"[..], &b"the first try's log"[..], &b"an earlier catalog"[..]] {
            assert!(moved.iter().any(|m| m == want), "{:?} survives under some set-aside name", String::from_utf8_lossy(want));
        }
        assert!(!db.exists() && !d.join("c.slcat-wal").exists(), "both moved off the live names");
        let _ = std::fs::remove_dir_all(&d);
    }

    static LOCK_HELD_AT_READ: AtomicUsize = AtomicUsize::new(0);
    static LOCK_FREE_AT_READ: AtomicUsize = AtomicUsize::new(0);

    /// #763: with the flight recorder on, the write connection held is a span, so a long hold (and the writes queued behind it) shows in a trace.
    #[test]
    fn holding_the_write_connection_is_a_flight_recorder_span() {
        let _recorder = storylight_flight::test_lock();
        storylight_flight::set_enabled(true);
        let dir = std::env::temp_dir().join(format!("sl-flight-writer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = super::Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let from = storylight_flight::now_us();
        {
            let w = cat.writer();
            std::thread::sleep(std::time::Duration::from_millis(25));
            drop(w);
        }
        // MINE, and the LONGEST of mine: this thread holds the writer more than once in the window (a 47 us span shorter than the hold was
        // found first in 2 of 48 runs under 16 copies at once, Dev-3 2026-10-25). With the recorder on, the other catalog tests running beside this one record their own "catalog.write" spans too (a shorter
        // one picked by name alone failed this test once in parallel, Dev-3 2026-10-25).
        let me = storylight_flight::this_thread();
        let held = storylight_flight::between(from, storylight_flight::now_us()).into_iter().filter(|s| s.name == "catalog.write" && s.tid == me).max_by_key(|s| s.dur_us).expect("the hold is a span");
        assert_eq!(held.cat, "catalog");
        assert!(held.dur_us >= 25_000, "{} us", held.dur_us);
        drop(cat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #215. Seeding a directory from its sidecars listed, stat'ed and XML-parsed
    /// every sidecar while holding the single writer lock, and the window's own
    /// commands (the recents, the saved location, a develop save) wait on that
    /// lock: opening a Lightroom-culled collection froze the window until the
    /// whole directory was read. The files are now read with no lock held; only
    /// the short transaction that compares and writes takes it.
    #[test]
    fn the_writer_lock_is_not_held_while_sidecars_are_read() {
        let dir = std::env::temp_dir().join(format!("sl-seed-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let shoot = dir.join("shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        let (cat, _) = super::Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        for i in 1..=3 {
            let media = shoot.join(format!("IMG_000{i}.CR3"));
            std::fs::write(&media, b"raw").unwrap();
            super::xmp::write_sidecar(&media, &super::xmp::SidecarState { flag: 1, label: None, params_json: None, params_version: 1, caption: None, exif_orientation: None }).unwrap();
        }
        LOCK_HELD_AT_READ.store(0, Ordering::SeqCst);
        LOCK_FREE_AT_READ.store(0, Ordering::SeqCst);
        *super::seed_hook::AT_READ.lock().unwrap() = Some(|c| {
            // A different thread would block on the writer lock here if it were held.
            if c.conn.try_lock().is_ok() {
                LOCK_FREE_AT_READ.fetch_add(1, Ordering::SeqCst);
            } else {
                LOCK_HELD_AT_READ.fetch_add(1, Ordering::SeqCst);
            }
        });
        let seeded = cat.seed_dir_from_sidecars(&shoot);
        *super::seed_hook::AT_READ.lock().unwrap() = None;
        let (flags, _) = seeded.unwrap().counts();
        assert_eq!(flags, 3, "the three picks are still seeded");
        assert_eq!(LOCK_HELD_AT_READ.load(Ordering::SeqCst), 0, "a sidecar was read while the writer lock was held");
        assert_eq!(LOCK_FREE_AT_READ.load(Ordering::SeqCst), 3, "every sidecar was read with the lock free");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prefix_range_bounds_a_directory_subtree() {
        let dir = pathkey::dir_prefix("E:/Photography/2026/Long Hike");
        let prefix = dir.as_str();
        assert_eq!(prefix, "e:/photography/2026/long hike/");
        let upper = prefix_upper(&dir).unwrap();
        // The trailing '/' (0x2F) bumps to '0' (0x30).
        assert_eq!(upper, "e:/photography/2026/long hike0");
        // A frame in the directory is inside [prefix, upper).
        let inside = "e:/photography/2026/long hike/_t1a7902.cr3";
        assert!(inside >= prefix && inside < upper.as_str());
        // A sibling whose name extends past the '/' ("…fallsz/") sorts at or past
        // the upper bound — the case the +1 increment exists to exclude.
        let after = "e:/photography/2026/long hikez/_t1a0001.cr3";
        assert!(after >= prefix && !(after < upper.as_str()));
        // A sibling that sorts before ("…falls 2/", space < '/') is below prefix.
        let before = "e:/photography/2026/long hike 2/_t1a0001.cr3";
        assert!(before < prefix);
    }

    #[test]
    fn the_whole_catalog_prefix_still_has_a_range() {
        // dir_prefix("") is "/", never empty, so it bounds to "0".
        assert_eq!(prefix_upper(&pathkey::dir_prefix("")).as_deref(), Some("0"));
    }

    /// #389: a panic that leaves the write connection inside a transaction (a raw
    /// BEGIN, or a panic before a `Transaction` exists to roll back on drop) must not
    /// leave the next writer joining it: recovering the poisoned lock rolls back.
    #[test]
    fn a_poisoned_lock_is_recovered_outside_any_open_transaction() {
        let dir = std::env::temp_dir().join(format!("sl-poison-open-tx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = super::Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let lost = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let w = cat.writer();
            w.execute_batch("BEGIN IMMEDIATE").unwrap();
            w.execute("INSERT INTO photos(path, filename, flag) VALUES('c:/x/a.cr3', 'a.cr3', 1)", []).unwrap();
            panic!("a bug between BEGIN and COMMIT");
        }));
        assert!(lost.is_err());
        assert!(cat.writer().is_autocommit(), "no transaction left open on the recovered connection");
        let n: i64 = cat.writer().query_row("SELECT COUNT(*) FROM photos WHERE path='c:/x/a.cr3'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "the half-done write was rolled back, not joined by the next writer");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A collection of `n` photos registered in a fresh catalog (c:/bench/shoot/IMG_00000.cr3 ...).
    fn bulk_catalog(test: &str, n: usize) -> (std::sync::Arc<super::Catalog>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("sl-bulk-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = super::Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        cat.collection_add("c:/bench/shoot", "shoot", "registered").unwrap();
        let rows: Vec<super::StatsRow> =
            (0..n).map(|i| super::StatsRow { path: format!("c:/bench/shoot/img_{i:05}.cr3"), stats_json: "{}".into() }).collect();
        cat.set_stats_rows(&rows).unwrap();
        (std::sync::Arc::new(cat), dir)
    }

    /// #387: each bulk writer commits a chunk of rows at a time and lets the writer go
    /// between chunks, so a flag press waits for one chunk (about 10 ms), not the whole
    /// collection (60-500 ms measured at 4000 photos). Counted in transactions, not time.
    #[test]
    fn the_bulk_writers_commit_in_chunks() {
        let n = 1050;
        let (cat, dir) = bulk_catalog("chunks", n);
        let path = |i: usize| format!("c:/bench/shoot/img_{i:05}.cr3");
        let used = |f: &dyn Fn()| {
            let before = cat.transactions();
            f();
            cat.transactions() - before
        };
        let imgs: Vec<super::LoadedImage> = (0..n).map(|i| super::LoadedImage { path: path(i), captured_at: Some(1_700_000_000 + i as i64) }).collect();
        assert_eq!(used(&|| cat.load_images(&imgs).unwrap()), 11, "load_images: 100 a transaction");
        let mt: Vec<(String, i64)> = (0..n).map(|i| (path(i), 1_600_000_000 + i as i64)).collect();
        assert_eq!(used(&|| cat.set_mtimes(&mt).unwrap()), 5, "set_mtimes: 250 a transaction");
        let ex: Vec<super::ExifRow> = (0..n)
            .map(|i| super::ExifRow { path: path(i), model: Some("m".into()), exif_json: Some("{}".into()), captured_at: Some(1_700_000_000 + i as i64), width: Some(4), height: Some(3) })
            .collect();
        assert_eq!(used(&|| cat.set_exif_rows(&ex).unwrap()), 27, "set_exif_rows: 40 a transaction");
        let st: Vec<super::StatsRow> = (0..n).map(|i| super::StatsRow { path: path(i), stats_json: "{\"v\":2}".into() }).collect();
        assert_eq!(used(&|| cat.set_stats_rows(&st).unwrap()), 27, "set_stats_rows: 40 a transaction");
        let loose: Vec<String> = (0..n).map(|i| format!("img_{i:05}.cr3")).collect();
        assert_eq!(used(&|| cat.place_loose("c:/bench/shoot", &loose).unwrap()), 11, "place_loose: 100 a transaction");
        assert_eq!(used(&|| cat.set_stats_rows(&[]).unwrap()), 0, "nothing to write takes no transaction");

        // Chunked, every row still arrives.
        let stored = cat.images_of("c:/bench/shoot").unwrap();
        assert_eq!(stored.len(), n);
        assert!(stored.iter().all(|s| s.mtime == Some(1_600_000_000 + s.path.trim_start_matches("c:/bench/shoot/img_").trim_end_matches(".cr3").parse::<i64>().unwrap())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #716: the EXIF pass skips a photo only once its stored camera facts say whether it is a multiple exposure; one
    /// read before that fact existed is read once more, and the catalog lists the blended ones.
    #[test]
    fn a_size_from_before_the_picture_rule_is_read_again_and_stays_until_then() {
        let (cat, dir) = bulk_catalog("oldsize", 2);
        let path = |i: usize| format!("c:/bench/shoot/img_{i:05}.cr3");
        let row = |i: usize, json: &str, w: Option<u32>, h: Option<u32>| super::ExifRow { path: path(i), model: Some("m".into()), exif_json: Some(json.into()), captured_at: Some(1_700_000_000), width: w, height: h };
        cat.set_exif_rows(&[row(0, r#"{"multi_exposure":false}"#, Some(8352), Some(5586)), row(1, r#"{"multi_exposure":false,"picture_size":true}"#, Some(8192), Some(5464))]).unwrap();
        let skip = cat.paths_with_dims("c:/bench/shoot").unwrap();
        assert!(!skip.contains(&path(0)) && skip.contains(&path(1)), "the sensor-plane size is read again, the picture's is not");
        assert_eq!(cat.dims_under("c:/bench/shoot").unwrap().get(&path(0)), Some(&(8352, 5586)), "never without a size meanwhile");
        cat.set_exif_rows(&[row(0, r#"{"multi_exposure":false,"picture_size":true}"#, None, None)]).unwrap();
        assert_eq!(cat.dims_under("c:/bench/shoot").unwrap().get(&path(0)), Some(&(8352, 5586)), "a read with no size keeps the old one");
        cat.set_exif_rows(&[row(0, r#"{"multi_exposure":false,"picture_size":true}"#, Some(8192), Some(5464))]).unwrap();
        assert_eq!(cat.dims_under("c:/bench/shoot").unwrap().get(&path(0)), Some(&(8192, 5464)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_exif_skip_list_waits_for_the_multiple_exposure_fact() {
        let (cat, dir) = bulk_catalog("multiexp", 3);
        let path = |i: usize| format!("c:/bench/shoot/img_{i:05}.cr3");
        let row = |i: usize, json: &str| super::ExifRow { path: path(i), model: Some("m".into()), exif_json: Some(json.into()), captured_at: Some(1_700_000_000), width: Some(4), height: Some(3) };
        cat.set_exif_rows(&[
            row(0, r#"{"iso":100}"#),
            row(1, r#"{"iso":100,"multi_exposure":false,"picture_size":true}"#),
            row(2, r#"{"iso":100,"multi_exposure":true,"picture_size":true}"#),
        ])
        .unwrap();
        let skip = cat.paths_with_dims("c:/bench/shoot").unwrap();
        assert!(!skip.contains(&path(0)), "read before the fact existed: read again");
        assert!(skip.contains(&path(1)) && skip.contains(&path(2)), "the fact is stored either way: skipped");
        assert_eq!(cat.multi_exposure_paths().unwrap(), vec![path(2)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1050: the dimensions of exactly the asked photos, by canonical path; one with none stored is absent.
    #[test]
    fn dims_of_reads_the_stored_dimensions_of_the_asked_photos_only() {
        let (cat, dir) = bulk_catalog("dimsof", 3);
        let path = |i: usize| format!("c:/bench/shoot/img_{i:05}.cr3");
        let row = |i: usize, w: Option<u32>, h: Option<u32>| super::ExifRow { path: path(i), model: Some("m".into()), exif_json: Some("{}".into()), captured_at: Some(1_700_000_000), width: w, height: h };
        cat.set_exif_rows(&[row(0, Some(6000), Some(4000)), row(1, Some(4000), Some(6000)), row(2, None, None)]).unwrap();
        let got = cat.dims_of(&[path(0), path(1), path(2), "c:/nowhere/x.cr3".into()]).unwrap();
        assert_eq!(got.len(), 2, "the photo with no dimensions and the unknown path are absent: {got:?}");
        assert_eq!(got[&path(0)], (6000, 4000));
        assert_eq!(got[&path(1)], (4000, 6000), "display-oriented: a portrait stays a portrait");
        assert!(cat.dims_of(&[]).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #387: replacing a collection's draft stacks writes the new set in chunks without
    /// showing it, then swaps it in with one short transaction, so a reader (the grid
    /// opening, a sheet, an undo) sees the old set whole or the new set whole, never half.
    #[test]
    fn replace_draft_stacks_is_never_seen_half_done() {
        let n = 3000;
        let (cat, dir) = bulk_catalog("replace", n);
        let names = |lo: usize, hi: usize| -> Vec<String> { (lo..hi).map(|i| format!("img_{i:05}.cr3")).collect() };
        let stacks_of_5 = |offset: usize| -> Vec<super::NewDraftStack> {
            (0..n / 5).map(|k| super::NewDraftStack { name: Some(format!("g{offset}-{k}")), files: names(k * 5, k * 5 + 5) }).collect()
        };
        cat.replace_draft_stacks("c:/bench/shoot", &stacks_of_5(0)).unwrap();
        let old = cat.stacks_of("c:/bench/shoot").unwrap();
        assert_eq!(old.len(), n / 5);

        let before = cat.transactions();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let (cat, done) = (cat.clone(), done.clone());
            let new = stacks_of_5(1);
            std::thread::spawn(move || {
                // `done` is set whatever the replace did: a writer that failed must end the
                // reader's loop below (and fail at the join), not leave it spinning (#630).
                let r = cat.replace_draft_stacks("c:/bench/shoot", &new);
                done.store(true, std::sync::atomic::Ordering::SeqCst);
                r.unwrap();
            })
        };
        let mut seen_old = 0;
        while !done.load(std::sync::atomic::Ordering::SeqCst) {
            let now = cat.stacks_of("c:/bench/shoot").unwrap();
            assert_eq!(now.len(), n / 5, "never a half set");
            let first = now[0].name.clone().unwrap();
            let prefix = if first.starts_with("g0-") { seen_old += 1; "g0-" } else { "g1-" };
            assert!(now.iter().all(|p| p.name.as_deref().unwrap().starts_with(prefix)), "one set whole, not a mix");
        }
        writer.join().unwrap();
        assert!(seen_old > 0, "a read between the chunks got the old set");
        let chunks = (n / 5 + 14) / 15;
        assert_eq!(cat.transactions() - before, chunks as u64 + 3, "stage table, one transaction a chunk, the swap, the clean-up");
        let after = cat.stacks_of("c:/bench/shoot").unwrap();
        assert_eq!(after.len(), n / 5);
        assert!(after.iter().enumerate().all(|(k, p)| p.draft && p.name.as_deref() == Some(format!("g1-{k}").as_str()) && p.files == names(k * 5, k * 5 + 5)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The swap keeps what the old replace kept: a photo a kept stack or a placement already
    /// holds is not taken, and a draft left with no photo is not made.
    #[test]
    fn replace_draft_stacks_leaves_placed_photos_alone() {
        let (cat, dir) = bulk_catalog("replace-placed", 12);
        let f = |i: usize| format!("img_{i:05}.cr3");
        cat.replace_draft_stacks("c:/bench/shoot", &[super::NewDraftStack { name: None, files: vec![f(0), f(1), f(2)] }]).unwrap();
        // The user stacks images 1, 2 and 3 into a kept stack.
        cat.update_stack(None, Some(&[f(1), f(2), f(3)]), super::Actor::User, Some("c:/bench/shoot")).unwrap();
        cat.replace_draft_stacks(
            "c:/bench/shoot",
            &[
                super::NewDraftStack { name: Some("a".into()), files: vec![f(0), f(1), f(4)] },
                super::NewDraftStack { name: Some("b".into()), files: vec![f(2), f(3)] },
                super::NewDraftStack { name: Some("c".into()), files: vec![f(5), f(6)] },
            ],
        )
        .unwrap();
        let stacks = cat.stacks_of("c:/bench/shoot").unwrap();
        let drafts: Vec<(Option<String>, Vec<String>)> = stacks.iter().filter(|p| p.draft).map(|p| (p.name.clone(), p.files.clone())).collect();
        assert_eq!(
            drafts,
            [(Some("a".into()), vec![f(0), f(4)]), (Some("c".into()), vec![f(5), f(6)])],
            "1 stays in the kept stack, and b (both members placed) is not made"
        );
        assert!(stacks.iter().any(|p| !p.draft && p.files.len() == 3), "the kept stack is untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1031: the subject merge joins draft stacks and re-checks inside its write: a stack the user kept, named or changed between working the merge out and writing it
    /// makes that merge drop whole (nothing of it written), the others still go.
    #[test]
    fn merge_draft_stacks_joins_and_never_overwrites_a_hand_edit() {
        let (cat, dir) = bulk_catalog("merge-drafts", 12);
        let c = "c:/bench/shoot";
        let f = |i: usize| format!("img_{i:05}.cr3");
        let mk = |files: &[usize]| super::NewDraftStack { name: None, files: files.iter().map(|i| f(*i)).collect() };
        cat.replace_draft_stacks(c, &[mk(&[0, 1]), mk(&[2, 3]), mk(&[4, 5]), mk(&[6, 7]), mk(&[8, 9])]).unwrap();
        let st = cat.stacks_of(c).unwrap();
        let pair = |a: usize, b: usize| super::DraftMerge {
            stacks: vec![(st[a].uuid.clone(), st[a].files.clone()), (st[b].uuid.clone(), st[b].files.clone())],
            files: st[a].files.iter().chain(st[b].files.iter()).cloned().collect(),
        };
        let plan = [pair(0, 1), pair(2, 3)];
        // between the work and the write: the user names stack 2 and drags a photo out of stack 3 into a kept stack
        cat.transaction(|tx| tx.stack_set_name(&st[2].uuid, Some("my birds"))).unwrap();
        cat.update_stack(None, Some(&[f(7)]), super::Actor::User, Some(c)).unwrap();
        assert_eq!(cat.merge_draft_stacks(&plan).unwrap(), 1, "only the untouched merge is made");
        let now = cat.stacks_of(c).unwrap();
        assert!(now.iter().any(|s| s.uuid == st[0].uuid && s.files == vec![f(0), f(1), f(2), f(3)]), "0 and 1 joined under the earlier uuid");
        assert!(!now.iter().any(|s| s.uuid == st[1].uuid), "the later one is gone");
        let named = now.iter().find(|s| s.uuid == st[2].uuid).unwrap();
        assert_eq!((named.name.as_deref(), named.files.clone()), (Some("my birds"), vec![f(4), f(5)]), "the named stack is as the user left it");
        assert!(now.iter().any(|s| s.uuid == st[3].uuid && s.files == vec![f(6)]), "the stack the user took a photo from is as it is now");
        assert!(now.iter().any(|s| !s.draft && s.files == vec![f(7)]), "and the kept one stands");
        assert!(now.iter().all(|s| s.draft || s.files == vec![f(7)]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1031: how long the writer is held by one join of the subject merge in a 300-stack collection (Alderbrook has 290 stacks and 7 joins; here 100 joins): the
    /// number is printed (run with --nocapture) and bounded.
    #[test]
    fn merge_draft_stacks_holds_the_writer_for_a_few_milliseconds() {
        let (cat, dir) = bulk_catalog("merge-hold", 600);
        let c = "c:/bench/shoot";
        let f = |i: usize| format!("img_{i:05}.cr3");
        let drafts: Vec<super::NewDraftStack> = (0..300).map(|k| super::NewDraftStack { name: None, files: vec![f(2 * k), f(2 * k + 1)] }).collect();
        cat.replace_draft_stacks(c, &drafts).unwrap();
        let st = cat.stacks_of(c).unwrap();
        let plan: Vec<super::DraftMerge> = (0..100)
            .map(|k| {
                let (a, b) = (&st[3 * k], &st[3 * k + 1]);
                super::DraftMerge { stacks: vec![(a.uuid.clone(), a.files.clone()), (b.uuid.clone(), b.files.clone())], files: a.files.iter().chain(b.files.iter()).cloned().collect() }
            })
            .collect();
        let mut holds: Vec<f64> = Vec::new();
        let t = std::time::Instant::now();
        for m in &plan {
            let one = std::time::Instant::now();
            assert_eq!(cat.merge_draft_stacks(std::slice::from_ref(m)).unwrap(), 1);
            holds.push(one.elapsed().as_secs_f64() * 1000.0);
        }
        holds.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let (median, longest) = (holds[holds.len() / 2], holds[holds.len() - 1]);
        println!("merge_draft_stacks: 100 joins of 300 stacks: {:.1} ms in all, a join held the writer {median:.1} ms (median), {longest:.1} ms (longest)", t.elapsed().as_secs_f64() * 1000.0);
        // the median, not the longest: one slow join on a loaded machine (other tests, other builds) is not what is measured
        assert!(median < 50.0, "{median} ms");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #913 3c: the paste of spots reads each target's size inside its change. One primary-key read each: the time for 1,000 targets is printed (--nocapture) and bounded.
    #[test]
    fn photo_dims_is_one_cheap_read_and_none_without_a_stored_size() {
        let (cat, dir) = bulk_catalog("dims-hold", 1000);
        let path = |i: usize| format!("c:/bench/shoot/img_{i:05}.cr3");
        cat.transaction(|tx| tx.set_exif(&path(0), None, None, None, Some(6000), Some(4000))).unwrap();
        let t = std::time::Instant::now();
        let dims = cat.transaction(|tx| (0..1000).map(|i| tx.photo_dims(&storylight_ingest::location::File::parse(&path(i)).unwrap())).collect::<anyhow::Result<Vec<_>>>()).unwrap();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        println!("photo_dims: 1000 reads in one transaction held the writer {ms:.1} ms");
        assert_eq!(dims[0], Some((6000, 4000)));
        assert!(dims[1..].iter().all(|d| d.is_none()), "no size stored: None");
        assert!(ms < 50.0, "{ms} ms");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #384: a photo row that already says what the scan would write is left alone. Rewriting it rewrote its EXIF and stats
    /// blobs, and the stamp trigger then wrote it a second time to bump `updated_at`: a reopen of a 4000-photo collection did all
    /// that for nothing. The proof is the stamp: a row that was written would have `updated_at` moved on.
    #[test]
    fn loading_images_that_are_already_as_loaded_does_not_rewrite_their_rows() {
        let (cat, dir) = bulk_catalog("noop-load", 50);
        let path = |i: usize| format!("c:/bench/shoot/img_{i:05}.cr3");
        let imgs: Vec<super::LoadedImage> = (0..50).map(|i| super::LoadedImage { path: path(i), captured_at: Some(1_700_000_000 + i as i64) }).collect();
        cat.load_images(&imgs).unwrap();
        let stamp = |i: usize| -> i64 { cat.lock_conn().query_row("SELECT updated_at FROM photos WHERE path=?1", [path(i)], |r| r.get(0)).unwrap() };
        cat.lock_conn().execute("UPDATE photos SET updated_at = 5", []).unwrap();
        cat.load_images(&imgs).unwrap();
        assert!((0..50).all(|i| stamp(i) == 5), "nothing changed: no row was written");
        let mut changed = imgs.clone();
        changed[7].captured_at = Some(1_800_000_000);
        cat.load_images(&changed).unwrap();
        assert_ne!(stamp(7), 5, "a photo whose capture time changed is written");
        assert_eq!(stamp(8), 5, "and only that one");
        let at: i64 = cat.lock_conn().query_row("SELECT captured_at FROM photos WHERE path=?1", [path(7)], |r| r.get(0)).unwrap();
        assert_eq!(at, 1_800_000_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Appending draft stacks (the incremental cluster) goes a chunk of stacks at a time too.
    #[test]
    fn add_draft_stacks_commits_in_chunks() {
        let (cat, dir) = bulk_catalog("add-drafts", 650);
        let stacks: Vec<super::NewDraftStack> =
            (0..130).map(|k| super::NewDraftStack { name: None, files: (k * 5..k * 5 + 5).map(|i| format!("img_{i:05}.cr3")).collect() }).collect();
        let before = cat.transactions();
        cat.add_draft_stacks("c:/bench/shoot", &stacks).unwrap();
        assert_eq!(cat.transactions() - before, 11, "130 stacks: 12 a transaction");
        assert_eq!(cat.stacks_of("c:/bench/shoot").unwrap().len(), 130);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Poll `f` until it holds. The limit only ends a test that can never pass, so it is long: a loaded machine (other builds, a link)
    /// stalls a test for seconds, and a short one made `settle` fail with "never happened" under load (#735, #632).
    fn eventually(what: &str, mut f: impl FnMut() -> bool) {
        let t = std::time::Instant::now();
        while !f() {
            assert!(t.elapsed() < std::time::Duration::from_secs(120), "never happened: {what}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Wait until the checkpoint thread has nothing left from earlier writes. The writes the caller made are all announced
    /// (`note_write` runs as each write call lets the connection go, before the call returns), so a thread that is idle, with no wake
    /// pending and none being worked on, has taken them all: that is a proof, not a guess, and it needs no stretch of quiet to
    /// confirm it. A checkpoint in flight is not idle, however still the counts are while it runs (#659).
    fn settle(cat: &super::Catalog) {
        eventually("the thread settled", || cat.checkpointer.is_idle());
    }

    /// #659: `settle` does not return while the thread is inside a checkpoint, even one that holds every count still while `settle` looks
    /// (the thread is held until a helper lets it go, a little after `settle` has begun), and a write that arrived meanwhile has counted
    /// its wake by the time it does. A `settle` that returned early would see the hold still on; how long the helper waits changes only
    /// how sharp that is, never whether a good `settle` passes (#632).
    #[test]
    fn settle_waits_for_a_checkpoint_in_flight() {
        let (cat, dir) = bulk_catalog("cp-settle", 1000);
        settle(&cat);
        cat.checkpointer.hold_inside_checkpoints();
        grow_the_log(&cat, 1000);
        eventually("the thread is inside its checkpoint", || cat.checkpointer.is_paused());
        // a write while it is stuck: its wake is pending, and counts only when the checkpoint ends
        cat.set_flag(&storylight_ingest::location::File::parse("c:/bench/shoot/img_00001.cr3").unwrap(), 1, super::Actor::User, super::SeqId::next()).unwrap();
        let let_go = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let helper = {
            let (cat, let_go) = (cat.clone(), let_go.clone());
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(400));
                let_go.store(true, std::sync::atomic::Ordering::SeqCst);
                cat.checkpointer.release();
            })
        };
        settle(&cat);
        assert!(let_go.load(std::sync::atomic::Ordering::SeqCst), "settle returned while the thread was still held inside its checkpoint");
        assert!(cat.checkpointer.is_idle(), "settled with the thread still working");
        helper.join().unwrap();
        // Nothing moves after settle returned: a count changes only with a write, and there is none.
        let cp = &cat.checkpointer;
        let (runs, wakes, notes) = (cp.runs(), cp.wakes(), cp.notes());
        for _ in 0..50 {
            assert_eq!((cp.runs(), cp.wakes(), cp.notes()), (runs, wakes, notes), "nothing moved after settle returned");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Enough chunked stats writes to push the log well past the checkpoint threshold.
    fn grow_the_log(cat: &super::Catalog, n: usize) {
        let rows: Vec<super::StatsRow> = (0..n)
            .map(|i| super::StatsRow { path: format!("c:/bench/shoot/img_{i:05}.cr3"), stats_json: format!("{{\"pad\":\"{}\"}}", "x".repeat(430)) })
            .collect();
        cat.set_stats_rows(&rows).unwrap();
    }

    /// #595: the checkpoint thread copies the log back once it passes the threshold, so it
    /// does not sit at its largest until the app closes.
    #[test]
    fn the_checkpoint_thread_backfills_a_log_past_the_threshold() {
        let (cat, dir) = bulk_catalog("cp-backfill", 4000);
        grow_the_log(&cat, 4000);
        eventually("a background checkpoint ran", || cat.checkpointer.runs() > 0);
        // A write after the burst wakes it once more; then every frame of the log is in the database.
        cat.meta_set("k", "v").unwrap();
        eventually("every frame backfilled", || {
            let (_busy, log, done): (i64, i64, i64) = cat
                .writer()
                .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap();
            log == done
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Event-driven: nothing wakes the thread while nothing is written. Stated without a clock (#735, #632): once the thread is idle
    /// (no wake pending, none being worked on) every write announced so far has been taken, so from then on a wake needs a NEW
    /// announcement and a checkpoint needs a wake. The test looks for as long as it likes, reading the catalog meanwhile, and holds
    /// `wakes` to `notes` and `runs` to `wakes`; a machine that is slow only makes it look at fewer moments, never wrongly, and a
    /// thread that woke by itself (a poll, a timer) breaks the first line whatever the load.
    #[test]
    fn an_idle_catalog_does_no_checkpoint_work() {
        let (cat, dir) = bulk_catalog("cp-idle", 1000);
        grow_the_log(&cat, 1000);
        settle(&cat);
        let cp = &cat.checkpointer;
        // The baseline, taken while idle; idle again after reading it, so no wake slipped in between the reads.
        let (runs0, wakes0, notes0) = loop {
            let (r, w, n) = (cp.runs(), cp.wakes(), cp.notes());
            if cp.is_idle() && (cp.runs(), cp.wakes(), cp.notes()) == (r, w, n) {
                break (r, w, n);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        for _ in 0..100 {
            // Reads do not wake it (only the writer's guard does).
            let _ = cat.labels().unwrap();
            let _ = cat.photo_exists(&storylight_ingest::location::File::parse("c:/bench/shoot/img_00001.cr3").unwrap()).unwrap();
            // Read in this order: a run follows its wake and a wake follows a note, so each count is read before the one it is held to.
            let (runs, wakes, notes) = (cp.runs(), cp.wakes(), cp.notes());
            assert!(runs - runs0 <= wakes - wakes0, "a checkpoint ran without a wake: {runs0}->{runs} runs, {wakes0}->{wakes} wakes");
            assert!(wakes - wakes0 <= notes - notes0, "the thread woke without a write to wake it: {wakes0}->{wakes} wakes, {notes0}->{notes} writes announced");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_checkpoint_thread_ends_when_the_catalog_drops() {
        let (cat, dir) = bulk_catalog("cp-drop", 10);
        let cp = cat.checkpointer.clone();
        assert!(!cp.ended());
        drop(std::sync::Arc::try_unwrap(cat).ok().expect("the only owner"));
        assert!(cp.ended(), "dropping the catalog joined the thread");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #630: a write that finds the database write-locked by another connection waits for it
    /// (the busy timeout) instead of failing at once with "database is locked", even when the
    /// transaction has read first. A bulk setup under load hit that failure after 0.5-2.5 s.
    #[test]
    fn a_write_waits_for_another_connections_write_lock_instead_of_failing() {
        let (cat, dir) = bulk_catalog("busy-wait", 10);
        let other = rusqlite::Connection::open(dir.join("t.slcat")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            other.execute_batch("COMMIT").unwrap();
        });
        let t = std::time::Instant::now();
        let r = cat.transaction(|tx| {
            let n: i64 = tx.tx.query_row("SELECT count(*) FROM photos", [], |r| r.get(0))?;
            tx.tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('t630', ?1)", [n.to_string()])?;
            Ok(n)
        });
        release.join().unwrap();
        assert_eq!(r.expect("the write waited for the other connection's lock"), 10);
        assert!(t.elapsed() >= std::time::Duration::from_millis(300), "it really did wait: {:?}", t.elapsed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Run `f` while another connection holds the write lock for 400 ms. Returns what `f`
    /// returned and how long it took.
    fn while_the_write_lock_is_held<T>(dir: &std::path::Path, f: impl FnOnce() -> T) -> (T, std::time::Duration) {
        let other = rusqlite::Connection::open(dir.join("t.slcat")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            other.execute_batch("COMMIT").unwrap();
        });
        let t = std::time::Instant::now();
        let out = f();
        let took = t.elapsed();
        release.join().unwrap();
        (out, took)
    }

    /// #634: the write transactions that read before they write wait for the lock too.
    #[test]
    fn the_stack_and_photo_writes_wait_for_the_write_lock_instead_of_failing() {
        let (cat, dir) = bulk_catalog("busy-wait-2", 6);
        let files = |lo: usize, hi: usize| -> Vec<String> { (lo..hi).map(|i| format!("img_{i:05}.cr3")).collect() };
        let waited = |took: std::time::Duration| assert!(took >= std::time::Duration::from_millis(300), "it really did wait: {took:?}");

        let (r, took) = while_the_write_lock_is_held(&dir, || cat.stack_create("c:/bench/shoot", &files(0, 2), Some("pair")));
        r.expect("stack_create waited for the lock");
        waited(took);

        let (r, took) = while_the_write_lock_is_held(&dir, || cat.stack_detach_files("c:/bench/shoot", &files(0, 1)));
        r.expect("stack_detach_files waited for the lock");
        waited(took);

        let (r, took) = while_the_write_lock_is_held(&dir, || cat.photo_forget(&storylight_ingest::location::File::parse("c:/bench/shoot/img_00003.cr3").unwrap()));
        r.expect("photo_forget waited for the lock");
        waited(took);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #634: a write transaction on the writer connection is IMMEDIATE when it reads before it
    /// writes (a deferred one gets BUSY at once, without waiting). The ones that begin with a
    /// write say so on the same line; a new one has to choose.
    #[test]
    fn every_deferred_write_transaction_says_why() {
        let src = include_str!("lib.rs");
        let production = src.split("\n#[cfg(test)]\nmod tests").next().unwrap();
        let bad: Vec<String> = production
            .lines()
            .enumerate()
            .filter(|(_, l)| l.contains("conn.transaction()?") && !l.contains("// deferred:"))
            .map(|(i, l)| format!("line {}: {}", i + 1, l.trim()))
            .collect();
        assert!(bad.is_empty(), "begin these IMMEDIATE, or say '// deferred: <why>': {bad:#?}");
    }

    /// A checkpoint in progress does not hold the write connection: with the thread stuck
    /// inside its first checkpoint, writes still go through.
    #[test]
    fn a_checkpoint_in_progress_does_not_hold_the_writer() {
        let (cat, dir) = bulk_catalog("cp-free", 4000);
        // Let the setup's own writes settle, then make the next checkpoint one the test ends: it holds the thread inside until
        // `release`, however long that takes on a loaded machine (#632; it was a timed pause that a slow run could outlast).
        settle(&cat);
        cat.checkpointer.hold_inside_checkpoints();
        grow_the_log(&cat, 4000);
        // Wait for the hold itself, not for a wake count: a wake from the setup's writes can
        // still be in flight when the hold is set and reach it first, and the count of the
        // wake this test caused would then never move.
        eventually("the thread is inside its checkpoint", || cat.checkpointer.is_paused());
        // The count is read only once the thread is known to be inside the hold: from here it is stuck, so the count cannot
        // move until the test lets it go.
        let runs = cat.checkpointer.runs();
        // The press goes on its own thread: a press that waited for the checkpoint would wait for ever (nothing ends the hold but
        // this test), so the test waits for it a long time and names the failure instead of hanging.
        let (done, pressed) = std::sync::mpsc::channel();
        let presser = {
            let cat = cat.clone();
            std::thread::spawn(move || {
                let r = cat.set_flag(&storylight_ingest::location::File::parse("c:/bench/shoot/img_00001.cr3").unwrap(), 1, super::Actor::User, super::SeqId::next());
                let _ = done.send(r.is_ok());
            })
        };
        let went_through = pressed.recv_timeout(std::time::Duration::from_secs(60));
        let still_inside = cat.checkpointer.is_paused() && cat.checkpointer.runs() == runs;
        cat.checkpointer.release();
        presser.join().unwrap();
        assert_eq!(went_through, Ok(true), "the press did not get through while the thread was inside its checkpoint (it waited for it, or failed)");
        assert!(still_inside, "the thread was inside its checkpoint the whole time the press went through");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A press made while a long bulk write is running commits before the write is over.
    #[test]
    fn a_flag_press_gets_in_between_the_chunks_of_a_bulk_write() {
        let n = 6000;
        let (cat, dir) = bulk_catalog("between", n);
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let (cat, done) = (cat.clone(), done.clone());
            std::thread::spawn(move || {
                let imgs: Vec<super::LoadedImage> =
                    (0..n).map(|i| super::LoadedImage { path: format!("c:/bench/shoot/img_{i:05}.cr3"), captured_at: Some(i as i64) }).collect();
                cat.load_images(&imgs).unwrap();
                done.store(true, std::sync::atomic::Ordering::SeqCst);
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(15));
        cat.set_flag(&storylight_ingest::location::File::parse("c:/bench/shoot/img_00001.cr3").unwrap(), 1, super::Actor::User, super::SeqId::next()).unwrap();
        let finished_first = done.load(std::sync::atomic::Ordering::SeqCst);
        writer.join().unwrap();
        assert!(!finished_first, "the press waited for the whole write instead of getting in between its chunks");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The writer-wait stamps: from the first request for the writer to the
    /// first time it was held, whatever the command does with it after.
    #[test]
    fn writer_wait_is_from_the_first_request_to_the_first_acquisition() {
        let dir = std::env::temp_dir().join(format!("sl-writer-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = super::Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let cat = std::sync::Arc::new(cat);
        // One thread holds the writer for 50 ms.
        let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
        let holder = {
            let cat = cat.clone();
            std::thread::spawn(move || {
                let _w = cat.writer();
                held_tx.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(50));
            })
        };
        held_rx.recv().unwrap();
        super::timing::begin();
        let _ = cat.meta_take("x"); // takes the writer, waits for the holder
        let _ = cat.meta_take("y"); // a second acquisition: not the first
        let e = super::timing::take();
        holder.join().unwrap();
        let names: Vec<&str> = e.iter().map(|x| x.0).collect();
        assert_eq!(names, ["writer_requested", "writer_acquired"], "the first acquisition only");
        let (asked, got) = (e[0].1, e[1].1);
        assert!(got - asked >= 0.040, "the wait is the 50 ms the holder kept it: {}", got - asked);
        assert!(asked > 1.0e9, "a unix-seconds stamp: {asked}");
        assert!(super::timing::take().is_empty(), "take closes the slot");

        // No slot open: nothing is stamped, and nothing fails.
        let _ = cat.meta_take("z");
        assert!(super::timing::take().is_empty());
    }
}

/// Whether a backup taken at startup is due: none yet, or the newest older than `max` (a clock that ran backwards
/// reads as due too, rather than trusting a date in the future).
pub fn backup_due(newest_age: Option<Duration>, max: Duration) -> bool {
    newest_age.map_or(true, |age| age >= max)
}

#[cfg(test)]
mod backup_tests {
    use super::*;

    /// #385: the exit backup misses a kill, a crash or a shutdown, so startup takes one when the newest is a day old.
    #[test]
    fn a_startup_backup_is_due_when_there_is_none_or_the_newest_is_a_day_old() {
        let day = Duration::from_secs(24 * 3600);
        assert!(backup_due(None, day), "no backup yet");
        assert!(backup_due(Some(day), day) && backup_due(Some(day * 9), day));
        assert!(!backup_due(Some(day - Duration::from_secs(1)), day), "a fresh one is left alone");
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// #385: the copy is taken on a read connection, so it neither waits for the writer nor makes a flag press wait:
    /// with the write connection held by another thread the backup still completes.
    #[test]
    fn a_backup_does_not_need_the_writer() {
        let d = scratch("nowriter");
        let (cat, _) = Catalog::open_at(&d.join("catalog.slcat"), None).unwrap();
        let cat = std::sync::Arc::new(cat);
        let held = cat.lock_conn();
        let c = cat.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(c.backup(backup::Why::Exit).map_err(|e| e.to_string())).unwrap());
        let got = rx.recv_timeout(Duration::from_secs(10)).expect("the backup finished while the writer was held");
        drop(held);
        let made = got.unwrap();
        assert!(made.exists() && made.starts_with(d.join(backup::DIR_NAME)), "{made:?}");
        drop(cat);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #385: a file that is not a catalog (cut off, or garbage) is refused, so it never replaces a good backup.
    #[test]
    fn a_backup_that_is_not_a_catalog_is_refused() {
        let d = scratch("whole");
        let junk = d.join("junk");
        std::fs::write(&junk, b"not a database at all, just bytes that are long enough to look like a page").unwrap();
        assert!(backup::verify(&junk).is_err());
        let empty_db = d.join("empty.db");
        rusqlite::Connection::open(&empty_db).unwrap().execute_batch("CREATE TABLE other(x)").unwrap();
        assert!(backup::verify(&empty_db).unwrap_err().to_string().contains("missing"), "a database without a catalog's tables");
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// The steps of the last `open_at`, with their milliseconds ([`Catalog::take_open_steps`]).
static OPEN_STEPS: Mutex<Vec<(&'static str, f64)>> = Mutex::new(Vec::new());

/// Record how long the step that just ended took, and start timing the next.
fn note_open_step(name: &'static str, since: &mut std::time::Instant) {
    OPEN_STEPS.lock().unwrap_or_else(|e| e.into_inner()).push((name, since.elapsed().as_secs_f64() * 1000.0));
    *since = std::time::Instant::now();
}

/// The marker a failed background check leaves beside the catalog ([`Catalog::record_failed_check`]).
/// The failed-check marker's text: the reason (None when there is no marker) and, when a set-aside was started, the name it chose (the line
/// `aside=<path>`).
fn read_failed_check_marker(db_path: &Path) -> (Option<String>, Option<PathBuf>) {
    let Ok(text) = std::fs::read_to_string(failed_check_marker(db_path)) else { return (None, None) };
    let aside = text.lines().find_map(|l| l.strip_prefix("aside=")).map(|p| PathBuf::from(p.trim()));
    let why = text.lines().filter(|l| !l.starts_with("aside=")).collect::<Vec<_>>().join("\n");
    (Some(why), aside)
}

fn failed_check_marker(db_path: &Path) -> PathBuf {
    let mut s = db_path.as_os_str().to_owned();
    s.push(".check-failed");
    PathBuf::from(s)
}

#[cfg(test)]
mod slow_write_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    static SEEN: Mutex<Vec<timing::SlowWrite>> = Mutex::new(Vec::new());

    /// #1005: a thread that waits over 100 ms for the writer is reported through the hook, with its own name; one that gets the lock at once
    /// is not. The hook is the process's, set only here.
    #[test]
    fn a_slow_wait_for_the_writer_is_reported_with_the_waiting_threads_name() {
        timing::set_slow_write_hook(|s| SEEN.lock().unwrap().push(s.clone()));
        let dir = std::env::temp_dir().join(format!("sl-slow-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("c.slcat"), None).unwrap();
        let cat = Arc::new(cat);
        let _ = cat.writer(); // no wait: nothing is reported
        assert!(SEEN.lock().unwrap().iter().all(|s| s.thread != "slow-writer-waiter"));
        let held = cat.writer();
        let c2 = cat.clone();
        // The waiter says it is about to ask; the 250 ms count from then, so a thread that is slow to start (a loaded machine) still waits the whole time.
        let (asking, about_to_ask) = std::sync::mpsc::channel();
        let waiter = std::thread::Builder::new().name("slow-writer-waiter".into()).spawn(move || { asking.send(()).unwrap(); let _g = c2.writer(); }).unwrap();
        about_to_ask.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(250));
        drop(held);
        waiter.join().unwrap();
        let seen = SEEN.lock().unwrap().clone();
        let mine: Vec<_> = seen.iter().filter(|s| s.thread == "slow-writer-waiter").collect();
        assert_eq!(mine.len(), 1, "{seen:?}");
        assert!(mine[0].waited_ms >= 200.0, "{:?}", mine[0]);
        drop(cat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    static HELD: Mutex<Vec<timing::SlowHold>> = Mutex::new(Vec::new());

    fn open_tmp(tag: &str) -> (Arc<Catalog>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("sl-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("c.slcat"), None).unwrap();
        (Arc::new(cat), dir)
    }

    /// #1014: a slow wait names the LAST holder (its thread, the call site and how long it held), read after the hand-over; a hold over 100 ms
    /// is reported once through the hold hook, after the writer is let go, and a short one is not. The hooks are the process's, set only here.
    #[test]
    fn a_slow_wait_names_the_last_holder_and_a_slow_hold_is_reported() {
        timing::set_slow_write_hook(|s| SEEN.lock().unwrap().push(s.clone()));
        timing::set_slow_hold_hook(|s| HELD.lock().unwrap().push(s.clone()));
        let (cat, dir) = open_tmp("holder");
        let (c1, c2) = (cat.clone(), cat.clone());
        let (taken, has_it) = std::sync::mpsc::channel();
        let (go, let_go) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::Builder::new()
            .name("holder-1014".into())
            .spawn(move || {
                let _g = c1.writer();
                taken.send(()).unwrap();
                let_go.recv().unwrap();
            })
            .unwrap();
        has_it.recv().unwrap();
        let (asking, about_to_ask) = std::sync::mpsc::channel();
        let waiter = std::thread::Builder::new().name("waiter-1014".into()).spawn(move || { asking.send(()).unwrap(); let _g = c2.writer(); }).unwrap();
        about_to_ask.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(250));
        go.send(()).unwrap();
        holder.join().unwrap();
        waiter.join().unwrap();
        let seen = SEEN.lock().unwrap().clone();
        let mine: Vec<_> = seen.iter().filter(|s| s.thread == "waiter-1014").collect();
        assert_eq!(mine.len(), 1, "{seen:?}");
        let last = mine[0].last_holder.as_ref().expect("a wait over 100 ms names the last holder");
        assert_eq!(last.thread, "holder-1014", "{last:?}");
        assert!(last.site.starts_with("lib.rs:"), "{last:?}");
        assert!(last.held_ms >= 200.0, "it held while the waiter waited: {last:?}");
        let held = HELD.lock().unwrap().clone();
        let mine: Vec<_> = held.iter().filter(|h| h.thread == "holder-1014").collect();
        assert_eq!(mine.len(), 1, "one slow hold, reported once: {held:?}");
        assert!(mine[0].held_ms >= 200.0 && mine[0].site == last.site, "{:?} vs {last:?}", mine[0]);
        assert!(held.iter().all(|h| h.thread != "waiter-1014"), "the waiter's own hold was short: {held:?}");
        drop(cat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1155: the last holder is each catalog's own, so another catalog's writer (a test running beside this one) is never named in its wait.
    #[test]
    fn the_last_holder_is_each_catalogs_own() {
        let (a, a_dir) = open_tmp("own-a");
        let (b, b_dir) = open_tmp("own-b");
        for (cat, name) in [(a.clone(), "holder-of-a"), (b.clone(), "holder-of-b")] {
            std::thread::Builder::new().name(name.into()).spawn(move || drop(cat.writer())).unwrap().join().unwrap();
        }
        assert_eq!(a.last_holder().expect("a was held").thread, "holder-of-a");
        assert_eq!(b.last_holder().expect("b was held").thread, "holder-of-b");
        drop((a, b));
        let _ = std::fs::remove_dir_all(&a_dir);
        let _ = std::fs::remove_dir_all(&b_dir);
    }

    /// #1051: a transaction names where its time went: the wait at BEGIN IMMEDIATE for another connection's lock, the closure, and the commit; and a bare
    /// hold of the writer right after it on the same thread reports zeros, not that transaction's phases.
    #[test]
    fn a_transaction_times_its_begin_body_and_commit_and_a_bare_hold_after_it_reports_none() {
        use super::timing::{Phases, MY_LAST_PHASES};
        let dir = std::env::temp_dir().join(format!("sl-phases-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.slcat");
        let (cat, _) = super::Catalog::open_at(&file, None).unwrap();
        // the closure's time is the body
        cat.transaction(|_| {
            std::thread::sleep(std::time::Duration::from_millis(150));
            Ok(())
        })
        .unwrap();
        let p = MY_LAST_PHASES.with(|c| c.get()).expect("the hold was let go");
        assert!(p.body_ms >= 150.0 && p.begin_ms < 100.0 && p.commit_ms < 100.0, "{p:?}");
        // a bare hold right after it, on the same thread: zeros
        let _ = cat.meta_take("never-set");
        assert_eq!(MY_LAST_PHASES.with(|c| c.get()), Some(Phases::default()), "a hold that was not a transaction reports no phases");
        // another connection holds the write lock: the wait is the begin
        let other = rusqlite::Connection::open(&file).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (go, gone) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            gone.recv().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            other.execute_batch("COMMIT").unwrap();
        });
        go.send(()).unwrap();
        cat.transaction(|_| Ok(())).unwrap();
        holder.join().unwrap();
        let p = MY_LAST_PHASES.with(|c| c.get()).unwrap();
        assert!(p.begin_ms >= 100.0 && p.body_ms < 100.0, "the wait at BEGIN is named: {p:?}");
        drop(cat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1014 step 1b: a plain read of the meta table does not take the writer. JW's log showed `holder=startup site=lib.rs:2171` holding it 311 ms for
    /// `meta_prefixed`, which an early flag press would have waited behind. With the writer held by another thread the read returns at once; it
    /// reads a committed row (`meta_set` is durable before it returns, so the reader pool sees it); and a note written and taken again is gone.
    #[test]
    fn meta_prefixed_does_not_wait_for_the_writer() {
        let (cat, dir) = open_tmp("meta-read");
        cat.meta_set("pending-reset:a", "one").unwrap();
        cat.meta_set("pending-reset:b", "two").unwrap();
        cat.meta_set("other", "x").unwrap();
        let c1 = cat.clone();
        let (taken, has_it) = std::sync::mpsc::channel();
        let (go, let_go) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::Builder::new()
            .name("holder-1014b".into())
            .spawn(move || {
                let _g = c1.writer();
                taken.send(()).unwrap();
                let_go.recv().unwrap();
            })
            .unwrap();
        has_it.recv().unwrap();
        let (done, answered) = std::sync::mpsc::channel();
        let c2 = cat.clone();
        let reader = std::thread::Builder::new().name("reader-1014b".into()).spawn(move || done.send(c2.meta_prefixed("pending-reset:").unwrap()).unwrap()).unwrap();
        let got = answered.recv_timeout(std::time::Duration::from_secs(2));
        go.send(()).unwrap(); // let the writer go either way, so the threads end
        holder.join().unwrap();
        reader.join().unwrap();
        let rows = got.expect("meta_prefixed answered while another thread held the writer");
        assert_eq!(rows, vec![("pending-reset:a".to_string(), "one".to_string()), ("pending-reset:b".to_string(), "two".to_string())]);
        assert_eq!(cat.meta_take("pending-reset:a").unwrap().as_deref(), Some("one"));
        assert_eq!(cat.meta_prefixed("pending-reset:").unwrap(), vec![("pending-reset:b".to_string(), "two".to_string())], "a taken note is gone");
        drop(cat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1014: the site a hold reports is the catalog method that asked for the writer, also when the write went through `in_chunks` or
    /// `transaction`, not the helper inside them.
    #[test]
    fn a_chunked_write_reports_the_catalog_method_not_the_chunk_helper() {
        let (cat, dir) = open_tmp("site");
        let src = include_str!("lib.rs");
        let line_after = |needle: &str| src.lines().position(|l| l.contains(needle)).expect(needle) as u32 + 2;
        cat.set_stats_rows(&[StatsRow { path: "e:/a.cr3".into(), stats_json: "{}".into() }]).unwrap();
        let site = || timing::MY_LAST_SITE.with(|c| c.get()).expect("a write was made on this thread");
        let site_str = |l: &std::panic::Location<'_>| format!("{}:{}", l.file().rsplit(['/', '\\']).next().unwrap(), l.line());
        assert_eq!(site_str(site()), format!("lib.rs:{}", line_after("pub fn set_stats_rows")), "set_stats_rows, not in_chunks");
        cat.transaction(|_| Ok(())).unwrap();
        let here = site_str(site());
        assert!(here.starts_with("lib.rs:") && here != format!("lib.rs:{}", line_after("pub fn set_stats_rows")), "the transaction's own caller, this test: {here}");
        drop(cat);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
