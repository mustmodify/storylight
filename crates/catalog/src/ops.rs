//! `Op` — one change to the catalog, as data (docs/design/commands-and-ops.md §3.1).
//!
//! An Op says what to write; [`Op::apply`] writes it and hands back the Op that
//! reverses it, built from what it read before writing. The history stores a
//! change as its forward Op and that inverse, so undo is "apply the inverse" and
//! redo is "apply the forward Op" — one code path for every kind of change.
//!
//! An Op reads and writes the catalog and nothing else: no bus, no UI, no files.
//!
//! The state check older code did by hand for each kind (a stack must still look
//! as the step left it) is generic here: applying an Op returns the inverse of
//! what it did, and that must have the same effect as the Op the history holds
//! for the other direction ([`Op::same_effect`]); if it does not, something
//! changed the state outside the history and the step is a conflict.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A photo's path text, parsed once where the history applies it (a stored key parses to itself: the golden and form tests in ingest::location).
fn place(path: &str) -> Result<storylight_ingest::location::File> {
    storylight_ingest::location::File::parse(path).map_err(|e| anyhow::anyhow!("{path}: {e}"))
}

use crate::{pathkey, Actor, ChangeKey, CatalogTx, Element, StackSnap, SeqId};

/// The `last_change` fields the undo conflict check runs under.
pub const FLAG: &str = "flag";
pub const SHORTLIST: &str = "shortlist";
pub const STACK: &str = "stack";
pub const ORDER: &str = "order";
pub const NAME: &str = "name";
pub const COVER: &str = "cover";
pub const CAPTION: &str = "caption";
pub const TAGS: &str = "tags";
pub const SCORE: &str = "score";
pub const COLLECTION: &str = "collection";
pub const PRIVACY: &str = "privacy";
pub const STATUS: &str = "status";

/// The most a hand score can be, in hundredths: the best-of-stack scores run 0 to 4, and a photo scored by hand may sit a
/// little above the best the measurement gives (#710).
pub const MAX_HAND_SCORE: u16 = 430;
pub const LABEL: &str = "label";
pub const LABELNAME: &str = "labelname";
pub const DEVELOP: &str = "develop";
pub const HDR: &str = "hdr";

/// A stack's own name, set alongside the grouping's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackName {
    pub uuid: String,
    pub name: Option<String>,
}

/// A hand correction of one tag on one photo (#691): the user added a tag the analysis does not give, or removed one
/// it does. No correction is `None` in [`Op::SetTag`]: the analysis's own word stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagEdit {
    Add,
    Remove,
}

impl TagEdit {
    pub fn as_str(self) -> &'static str {
        match self {
            TagEdit::Add => "add",
            TagEdit::Remove => "remove",
        }
    }

    pub fn parse(s: &str) -> Option<TagEdit> {
        match s {
            "add" => Some(TagEdit::Add),
            "remove" => Some(TagEdit::Remove),
            _ => None,
        }
    }
}

/// One change to the catalog. See the module docs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// A photo's pick/reject flag (1, -1, 0).
    SetFlag { path: String, flag: i8 },
    /// A photo's colour label (#111), by slot; `None` clears it.
    SetLabel { path: String, slot: Option<u8> },
    /// The name of a colour label slot (#665), 1 to 5: what the sidecars of the photos carrying it say as `xmp:Label`.
    SetLabelName { slot: u8, name: String },
    /// A photo's caption (#529); `None` clears it.
    SetCaption { path: String, caption: Option<String> },
    /// One hand correction of one tag on a photo (#691); `None` clears it, back to the analysis's word.
    SetTag { path: String, tag: String, edit: Option<TagEdit> },
    /// A photo's hand score (#710), in hundredths (0 to [`MAX_HAND_SCORE`]); `None` clears it, back to the measured one.
    SetScore { path: String, score: Option<u16> },
    /// A photo on (or off) its collection's shortlist (#839), the photos to publish; independent of stacks and flags.
    SetShortlist { path: String, on: bool },
    /// Register a folder as a collection (#55), or bring a removed one back; nothing when it is already there. The
    /// inverse removes it again (a row this made stays, hidden: nothing is deleted).
    AddCollection { path: String, name: String, source: String },
    /// Rename a collection (#55).
    RenameCollection { path: String, name: String },
    /// Remove a collection from the library (`true`) or bring it back (`false`) (#55): the catalog forgets it, nothing is
    /// deleted, no file is touched.
    SetCollectionRemoved { path: String, removed: bool },
    /// A grouping's stored name, and the name of the stack it sits in.
    SetName { scope: String, key: String, name: Option<String>, stack: Option<StackName> },
    /// A collection's own Archived and Sensitive flags (#707); they exclude each other.
    SetCollectionPrivacy { path: String, archived: bool, sensitive: bool },
    /// A collection's status (#922), by the status's id; `None` clears it.
    SetCollectionStatus { path: String, status: Option<i64> },
    /// A collection's pinned cover frame.
    SetCover { collection: String, cover: Option<String> },
    /// Put these stacks back exactly as recorded, delete the stacks in `remove`
    /// (uuids), and return the files in `ungroup` to "grouping has not handled
    /// this yet". `ungroup` is an instruction, not state: applying never
    /// reports one, so [`Op::same_effect`] leaves it out.
    SetStacks { collection: String, stacks: Vec<StackSnap>, remove: Vec<String>, ungroup: Vec<String> },
    /// The positions of a collection's top-level elements, exactly as given.
    SetOrder { collection: String, positions: Vec<(Element, Option<i64>)> },
    /// Some of a photo's develop settings (only the keys listed). A `null`
    /// value removes the key.
    SetDevelop { path: String, keys: Map<String, Value> },
    /// The regions of an HDR merge's mosaic (#626 4c-2), as their text: the user's choices, Refine and
    /// Recombine. The tiles and their statistics never change, so an edit's record stays small.
    SetHdrRegions { merge: String, regions: String },
    /// Move the rows of `files` (bare filenames) from collection `from` to collection `to`, with everything the catalog keys by
    /// their path (#55); the files on disk are moved by the caller (the app), which also checks that undoing is safe. `to_name`
    /// registers `to` (or brings it back) under that name when it is not there; `hide_from` removes `from` from the library
    /// afterwards. The inverse is the move back: it hides `to` when this made it and brings `from` back when this hid it.
    ///
    /// `guard` is what the moved files looked like where they landed (name, size, time); the app's undo refuses when one has
    /// changed. It is a record, not state: `same_effect` leaves it out, and the inverse carries it.
    MoveFiles {
        from: String,
        to: String,
        files: Vec<String>,
        to_name: Option<String>,
        hide_from: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        guard: Vec<FileGuard>,
        /// The photos of `from` the Filter hides and so stay (#1178): a stack all of whose shown photos leave keeps its name.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hidden: Vec<String>,
        /// The stacks to give `to`, as an undo of the move records them; `None` for a move, which works them out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arrange: Option<Box<crate::Arrangement>>,
    },
    /// Remove these photos (bare filenames) of a collection from the catalog, files untouched (#859): their rows and everything kept for
    /// them go and they are put on the collection's excluded list so the background walk does not add them again. The inverse is
    /// [`Op::RestoreFiles`], which carries everything that went.
    ///
    /// `exclude` (the default) puts them on the excluded list, so the background walk leaves a file that is still in the folder alone; a
    /// delete from disk (#859) does not: the files are gone from the folder and a copy put back later is simply new.
    RemoveFiles { collection: String, files: Vec<String>, #[serde(default = "yes")] exclude: bool },
    /// Files Storylight moved out of a collection into its hidden holding folder, or back (#859, "Delete from disk"): `dir` is the
    /// holding folder of this deletion, `files` (names with their sidecars; size and time as held) are in it (`held`) or back in the
    /// collection. The catalog holds nothing about them, so applying changes nothing and returns the same record with `held` flipped;
    /// the app moves the files before or after the history steps, as it does for a move.
    SetHeld { collection: String, dir: String, files: Vec<FileGuard>, held: bool },
    /// The Import screen's manual merges and splits of events (#1048 4d), as a scope holds them: the whole list of merge sets and of splits, in their order. Applying
    /// stores these and returns the same op holding what was there, so an undo restores the earlier lists exactly (content and order).
    /// `source` is the card or folder key the Import screen made the edit for (#1057), so its Ctrl+Z finds its own steps; an older row has none.
    SetEventEdits { scope: String, merges: Vec<Vec<String>>, splits: Vec<(String, String)>, #[serde(default)] source: String },
    /// Put back what a [`Op::RemoveFiles`] took, exactly as it was. The inverse is the removal again.
    RestoreFiles { collection: String, removed: Box<crate::Removed> },
    /// Files Claude exported (#55): `files` (`name` is the full path; size and time as written) are on disk (`present`), or an
    /// undo has sent them to the Recycle Bin. The catalog holds nothing about them, so applying changes nothing and returns the
    /// same record with `present` flipped; the app checks the files before the history steps and moves them after.
    SetExported { files: Vec<FileGuard>, present: bool, #[serde(default)] receipts: Vec<crate::receipts::ExportReceipt> },
    /// Copy what a person put on photos moved outside the app to where they are now (#1157). The inverse writes back what was there;
    /// `keep_times` is false for it, so an undo counts as a new edit.
    CarryEdits { items: Vec<crate::CarryItem>, keep_times: bool },
    /// Several changes, applied in order; the inverse undoes them in reverse.
    Batch { ops: Vec<Op> },
}

fn yes() -> bool {
    true
}

/// One moved file as it landed, for [`Op::MoveFiles`]: an undo only moves a file that is still this one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileGuard {
    pub name: String,
    pub size: u64,
    pub mtime_ms: i64,
}

/// Who applies an Op: the flag write carries them (not yet persisted).
#[derive(Debug, Clone, Copy)]
pub struct By {
    pub actor: Actor,
    pub seq: SeqId,
}

/// An Op that cannot be applied because something it names has gone (a photo
/// moved away, a stack member left the collection). The history drops the entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub paths: Vec<String>,
}

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cannot apply: changed since ({})", self.paths.join(", "))
    }
}

impl std::error::Error for Conflict {}

/// What an applied Op changed, for the facts that get published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlagChange {
    pub path: String,
    pub before: i8,
    pub after: i8,
}

/// Which stacks an Op added, changed or removed (uuids). A rename or a reorder
/// names none: the collection's stacks changed, but not which.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackKinds {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

impl StackKinds {
    fn merge(&mut self, other: StackKinds) {
        for (mine, theirs) in [
            (&mut self.added, other.added),
            (&mut self.changed, other.changed),
            (&mut self.removed, other.removed),
        ] {
            for u in theirs {
                if !mine.contains(&u) {
                    mine.push(u);
                }
            }
        }
    }
}

/// Something that is now true because an Op applied.
#[derive(Debug, Clone, PartialEq)]
pub enum Fact {
    /// Flags, before → after.
    Flags(Vec<FlagChange>),
    /// The stacks (or their order or names) of this collection, and which of
    /// them were added, changed or removed.
    Stacks { collection: String, kinds: StackKinds },
    /// This collection's pinned cover, now `cover`.
    Cover { collection: String, cover: Option<String> },
    /// This photo's whole develop edit, now `edit`.
    Develop { path: String, edit: Map<String, Value> },
    /// This HDR merge's regions changed (an edit, an undo or a redo).
    HdrRegions { merge: String },
    /// This photo's caption, now `caption`.
    Caption { path: String, caption: Option<String> },
    /// This photo's colour label, now `slot` (None: no label).
    Label { path: String, slot: Option<u8> },
    /// Colour label slot `slot` is now called `name` (#665).
    LabelName { slot: u8, name: String },
    /// This photo's correction of `tag`, now `edit` (None: no correction).
    Tag { path: String, tag: String, edit: Option<TagEdit> },
    /// This photo's hand score, now `score` in hundredths (None: the measured score stands).
    Score { path: String, score: Option<u16> },
    /// This photo is now on its collection's shortlist (`on`), or off it (#839).
    Shortlist { path: String, on: bool },
    /// This collection's own Archived and Sensitive flags are now these (#707).
    Privacy { path: String, archived: bool, sensitive: bool },
    /// This collection's status is now `status` (None: no status) (#922).
    Status { path: String, status: Option<i64> },
    /// This collection changed (#55): added, renamed, removed or brought back; `removed` is what it is now.
    Collection { path: String, name: String, removed: bool },
    /// These photos (bare filenames) are now in collection `to`, no longer in `from` (#55).
    Moved { from: String, to: String, files: Vec<String> },
    /// These photos (bare filenames) were removed from the catalog (`back` false) or put back by an undo (`back` true) (#859).
    Removed { collection: String, files: Vec<String>, back: bool },
    /// The Import screen's merges and splits in this scope changed (an undo or a redo of an event edit, #1048 4d): the card's events group differently now.
    EventEdits { scope: String },
}

/// The message id a target had before a change, so an undo can put it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrevMsg {
    pub key: ChangeKey,
    pub field: String,
    pub msg: Option<String>,
}

/// The current state of each uuid that still exists, sorted by uuid so two
/// snapshots of the same stacks compare equal.
pub fn snaps(tx: &CatalogTx, uuids: &[String]) -> Result<Vec<StackSnap>> {
    let mut out = Vec::new();
    for u in uuids {
        if let Some(s) = tx.stack_snap(u)? {
            out.push(s);
        }
    }
    out.sort_by(|a, b| a.uuid.cmp(&b.uuid));
    Ok(out)
}

impl Op {
    /// The Op that does nothing.
    pub fn none() -> Op {
        Op::Batch { ops: Vec::new() }
    }

    /// Does this Op change nothing? (A flag already set, an empty Batch.)
    pub fn is_empty(&self) -> bool {
        matches!(self, Op::Batch { ops } if ops.iter().all(Op::is_empty))
    }

    /// A Batch of `ops`, with the empty ones left out.
    pub fn batch(ops: Vec<Op>) -> Op {
        Op::Batch { ops: ops.into_iter().filter(|o| !o.is_empty()).collect() }
    }

    /// This Op in two: the edit of the photo at `path` (a canonical path), and everything else; each a Batch, empty when there is none (#1141).
    pub fn split_develop(&self, path: &str) -> (Op, Op) {
        let (mine, rest): (Vec<&Op>, Vec<&Op>) =
            self.flat().into_iter().partition(|o| matches!(o, Op::SetDevelop { path: p, .. } if pathkey::canon(p) == pathkey::canon(path)));
        let batch = |ops: Vec<&Op>| Op::batch(ops.into_iter().cloned().collect());
        (batch(mine), batch(rest))
    }

    /// Every non-Batch Op inside, in order.
    pub fn flat(&self) -> Vec<&Op> {
        match self {
            Op::Batch { ops } => ops.iter().flat_map(Op::flat).collect(),
            other => vec![other],
        }
    }

    /// Perform the change and return the Op that reverses it. An Op that
    /// changes nothing returns [`Op::none`] and writes nothing.
    pub fn apply(&self, tx: &CatalogTx, by: &By) -> Result<Op> {
        match self {
            Op::SetFlag { path, flag } => {
                let before = tx.flag_of(&place(path)?)?;
                if before == *flag {
                    return Ok(Op::none());
                }
                tx.set_flag(&place(path)?, *flag, by.actor, by.seq)?;
                Ok(Op::SetFlag { path: path.clone(), flag: before })
            }
            Op::SetLabel { path, slot } => {
                let file = place(path)?;
                let before = tx.label_of(&file)?;
                if before == *slot {
                    return Ok(Op::none());
                }
                tx.set_label(&file, *slot)?;
                Ok(Op::SetLabel { path: path.clone(), slot: before })
            }
            Op::SetLabelName { slot, name } => {
                let Some(before) = tx.label_name_of(*slot)? else { anyhow::bail!("there is no colour label in slot {slot}") };
                if before == name.trim() {
                    return Ok(Op::none());
                }
                tx.set_label_name(*slot, name)?;
                Ok(Op::SetLabelName { slot: *slot, name: before })
            }
            Op::SetCaption { path, caption } => {
                let file = place(path)?;
                let before = tx.caption_of(&file)?;
                if before == *caption {
                    return Ok(Op::none());
                }
                tx.set_caption(&file, caption.as_deref())?;
                Ok(Op::SetCaption { path: path.clone(), caption: before })
            }
            Op::AddCollection { path, name, source } => {
                anyhow::ensure!(!name.trim().is_empty(), "a collection needs a name");
                match tx.collection_state(path)? {
                    None => {
                        tx.collection_insert(path, name, source)?;
                        Ok(Op::SetCollectionRemoved { path: path.clone(), removed: true })
                    }
                    Some((_, true)) => {
                        tx.collection_set_removed(path, false)?;
                        Ok(Op::SetCollectionRemoved { path: path.clone(), removed: true })
                    }
                    Some((_, false)) => Ok(Op::none()),
                }
            }
            Op::RenameCollection { path, name } => {
                anyhow::ensure!(!name.trim().is_empty(), "a collection needs a name");
                let Some((before, _)) = tx.collection_state(path)? else { anyhow::bail!("no collection at {path}") };
                if before == *name {
                    return Ok(Op::none());
                }
                tx.collection_set_name(path, name)?;
                Ok(Op::RenameCollection { path: path.clone(), name: before })
            }
            Op::SetCollectionRemoved { path, removed } => {
                let Some((_, was)) = tx.collection_state(path)? else { anyhow::bail!("no collection at {path}") };
                if was == *removed {
                    return Ok(Op::none());
                }
                tx.collection_set_removed(path, *removed)?;
                Ok(Op::SetCollectionRemoved { path: path.clone(), removed: was })
            }
            Op::SetShortlist { path, on } => {
                let file = place(path)?;
                let before = tx.shortlisted(&file)?;
                if before == *on {
                    return Ok(Op::none());
                }
                tx.set_shortlisted(&file, *on)?;
                Ok(Op::SetShortlist { path: path.clone(), on: before })
            }
            Op::SetScore { path, score } => {
                anyhow::ensure!(score.map_or(true, |s| s <= MAX_HAND_SCORE), "a score is 0 to {}.{:02}", MAX_HAND_SCORE / 100, MAX_HAND_SCORE % 100);
                let file = place(path)?;
                let before = tx.score_of(&file)?;
                if before == *score {
                    return Ok(Op::none());
                }
                tx.set_score(&file, *score)?;
                Ok(Op::SetScore { path: path.clone(), score: before })
            }
            Op::SetTag { path, tag, edit } => {
                let file = place(path)?;
                let before = tx.tag_edit_of(&file, tag)?;
                if before == *edit {
                    return Ok(Op::none());
                }
                tx.set_tag_edit(&file, tag, *edit)?;
                Ok(Op::SetTag { path: path.clone(), tag: tag.clone(), edit: before })
            }
            Op::SetName { scope, key, name, stack } => {
                let before = tx.name_of(scope, key)?;
                let stack_before = match stack {
                    Some(p) => tx.stack_snap(&p.uuid)?.map(|s| StackName { uuid: p.uuid.clone(), name: s.name }),
                    None => None,
                };
                let stack_same = match (stack, &stack_before) {
                    (Some(want), Some(now)) => want.name == now.name,
                    _ => true,
                };
                if before == *name && stack_same {
                    return Ok(Op::none());
                }
                tx.set_name(scope, key, name.as_deref())?;
                if let (Some(want), Some(_)) = (stack, &stack_before) {
                    tx.stack_set_name(&want.uuid, want.name.as_deref())?;
                }
                Ok(Op::SetName { scope: scope.clone(), key: key.clone(), name: before, stack: stack_before })
            }
            Op::SetHdrRegions { merge, regions } => {
                // A merge with no mosaic (undone and deleted, or never made) cannot be edited: that is a conflict.
                let Some(before) = tx.hdr_regions_of(merge)? else {
                    return Err(Conflict { paths: vec![ChangeKey::hdr(merge).to_string()] }.into());
                };
                if before == *regions {
                    return Ok(Op::none());
                }
                tx.set_hdr_regions(merge, regions)?;
                Ok(Op::SetHdrRegions { merge: merge.clone(), regions: before })
            }
            Op::SetCollectionPrivacy { path, archived, sensitive } => {
                let Some((was_archived, was_sensitive)) = tx.collection_own_flags(path)? else { anyhow::bail!("no collection at {path}") };
                if was_archived == *archived && was_sensitive == *sensitive {
                    return Ok(Op::none());
                }
                tx.set_collection_flags(path, *archived, *sensitive)?;
                Ok(Op::SetCollectionPrivacy { path: path.clone(), archived: was_archived, sensitive: was_sensitive })
            }
            Op::SetCollectionStatus { path, status } => {
                let Some(was) = tx.collection_status_of(path)? else { anyhow::bail!("no collection at {path}") };
                // An older step naming a status the list no longer has (it was removed in Settings since) is a Conflict, like a cover that moved.
                if let Some(id) = status {
                    if !tx.status_exists(*id)? {
                        return Err(Conflict { paths: vec![pathkey::canon(path)] }.into());
                    }
                }
                if was == *status {
                    return Ok(Op::none());
                }
                tx.set_collection_status(path, *status)?;
                Ok(Op::SetCollectionStatus { path: path.clone(), status: was })
            }
            Op::SetCover { collection, cover } => {
                // A cover is a photo of its own collection. An older cover step whose photo has since moved to another
                // collection (the history is rewritten to the photo's new path) must not point this one at it: that is a Conflict (#486).
                if let Some(c) = cover {
                    let home = pathkey::canon(collection);
                    if pathkey::parent(&pathkey::canon(c)) != Some(home.as_str()) {
                        return Err(Conflict { paths: vec![pathkey::canon(c)] }.into());
                    }
                }
                let before = tx.cover_of(collection)?;
                if before == *cover {
                    return Ok(Op::none());
                }
                tx.set_cover(collection, cover.as_deref())?;
                Ok(Op::SetCover { collection: collection.clone(), cover: before })
            }
            Op::SetStacks { collection, stacks, remove, ungroup } => {
                let coll = tx.collection_row(collection)?;
                // A member that is no longer in the collection cannot be put
                // back: that would create a row for a file that is gone.
                let gone = tx.members_missing(coll, stacks.iter().flat_map(|p| p.files.iter()))?;
                if !gone.is_empty() {
                    return Err(Conflict { paths: gone }.into());
                }
                let mut touched: Vec<String> = stacks.iter().map(|p| p.uuid.clone()).collect();
                touched.extend(remove.iter().cloned());
                touched.sort();
                touched.dedup();
                let prior = snaps(tx, &touched)?;
                tx.restore_stacks(coll, stacks, remove)?;
                tx.clear_entries(coll, ungroup)?;
                let mut created: Vec<String> =
                    stacks.iter().filter(|p| !prior.iter().any(|q| q.uuid == p.uuid)).map(|p| p.uuid.clone()).collect();
                created.sort();
                Ok(Op::SetStacks { collection: collection.clone(), stacks: prior, remove: created, ungroup: Vec::new() })
            }
            Op::SetOrder { collection, positions } => {
                let coll = tx.collection_row(collection)?;
                let before = tx.positions(coll)?;
                if positions_map(&before) == positions_map(positions) {
                    return Ok(Op::none());
                }
                tx.set_positions(coll, positions)?;
                Ok(Op::SetOrder { collection: collection.clone(), positions: before })
            }
            Op::SetDevelop { path, keys } => {
                let mut current: Map<String, Value> = match tx.develop_params(&place(path)?)? {
                    Some(j) => match serde_json::from_str::<Value>(&j) {
                        Ok(Value::Object(m)) => m,
                        _ => Map::new(),
                    },
                    None => Map::new(),
                };
                let mut before = Map::new();
                for (k, v) in keys {
                    before.insert(k.clone(), current.get(k).cloned().unwrap_or(Value::Null));
                    if v.is_null() {
                        current.remove(k);
                    } else {
                        current.insert(k.clone(), v.clone());
                    }
                }
                if before == *keys {
                    return Ok(Op::none());
                }
                tx.develop_write(&place(path)?, &serde_json::to_string(&current)?)?;
                Ok(Op::SetDevelop { path: path.clone(), keys: before })
            }
            Op::SetExported { files, present, receipts } => {
                // the files are the app's to check and move; the receipts are the catalog's: back with a redo, away with an undo
                if *present {
                    tx.export_receipts_add(receipts)?;
                } else {
                    tx.export_receipts_remove(receipts)?;
                }
                Ok(Op::SetExported { files: files.clone(), present: !present, receipts: receipts.clone() })
            }
            Op::MoveFiles { from, to, files, to_name, hide_from, guard, hidden, arrange } => {
                if files.is_empty() {
                    return Ok(Op::none());
                }
                let Some((from_name, _)) = tx.collection_state(from)? else {
                    return Err(Conflict { paths: vec![pathkey::canon(from)] }.into());
                };
                let to_state = tx.collection_state(to)?;
                let mut created = false;
                if !matches!(to_state, Some((_, false))) {
                    let Some(name) = to_name else {
                        return Err(Conflict { paths: vec![pathkey::canon(to)] }.into());
                    };
                    if to_state.is_some() {
                        tx.collection_set_removed(to, false)?;
                        tx.collection_set_name(to, name)?;
                    } else {
                        tx.collection_insert(to, name, "registered")?;
                    }
                    created = true;
                }
                // The stacks are read before the photos leave them (#1178).
                let (give, before) = match arrange {
                    Some(a) => {
                        tx.move_photos(from, to, files, files)?;
                        ((**a).clone(), None)
                    }
                    None => {
                        let (plan, before) = tx.plan_move_stacks(from, to, files, hidden)?;
                        tx.move_photos(from, to, files, &plan.named)?;
                        tx.split_left_stacks(&plan)?;
                        (plan.give, Some(Box::new(before)))
                    }
                };
                tx.arrange(to, &give)?;
                let hidden_name = if *hide_from {
                    tx.collection_set_removed(from, true)?;
                    Some(from_name)
                } else {
                    None
                };
                Ok(Op::MoveFiles { from: to.clone(), to: from.clone(), files: files.clone(), to_name: hidden_name, hide_from: created, guard: guard.clone(), hidden: hidden.clone(), arrange: before })
            }
            Op::SetEventEdits { scope, merges, splits, source } => {
                let (before_merges, before_splits) = (tx.event_merges(scope)?, tx.event_splits(scope)?);
                if before_merges == *merges && before_splits == *splits {
                    return Ok(Op::none());
                }
                tx.set_event_edits(scope, merges, splits)?;
                Ok(Op::SetEventEdits { scope: scope.clone(), merges: before_merges, splits: before_splits, source: source.clone() })
            }
            Op::SetHeld { collection, dir, files, held } => {
                Ok(Op::SetHeld { collection: collection.clone(), dir: dir.clone(), files: files.clone(), held: !held })
            }
            Op::RemoveFiles { collection, files, exclude } => {
                if files.is_empty() {
                    return Ok(Op::none());
                }
                let coll = tx.collection_row(collection)?;
                let removed = tx.remove_photos(coll, files, *exclude)?;
                if removed.photos.is_empty() {
                    return Ok(Op::none());
                }
                Ok(Op::RestoreFiles { collection: collection.clone(), removed: Box::new(removed) })
            }
            Op::RestoreFiles { collection, removed } => {
                let coll = tx.collection_row(collection)?;
                tx.restore_photos(coll, removed)?;
                Ok(Op::RemoveFiles { collection: collection.clone(), files: removed.files(), exclude: removed.exclude })
            }
            Op::CarryEdits { items, keep_times } => {
                let mut back = Vec::new();
                for item in items {
                    if tx.carry_apply(item, *keep_times)? {
                        back.push(crate::CarryItem { from: item.from.clone(), to: item.to.clone(), was: item.now.clone(), now: item.was.clone() });
                    }
                }
                Ok(if back.is_empty() { Op::none() } else { Op::CarryEdits { items: back, keep_times: !keep_times } })
            }
            Op::Batch { ops } => {
                let mut inverse = Vec::with_capacity(ops.len());
                for op in ops {
                    let inv = op.apply(tx, by)?;
                    if !inv.is_empty() {
                        inverse.push(inv);
                    }
                }
                inverse.reverse();
                Ok(Op::Batch { ops: inverse })
            }
        }
    }

    /// [`Op::apply`], and also the Op that is the change *as made*: the parts of
    /// a Batch that changed something. Photos already at the flag, a name already
    /// set, are left out, so what the history records (and `targets` stamps) is
    /// only what this step changed. Both are empty when nothing changed.
    pub fn apply_recorded(&self, tx: &CatalogTx, by: &By) -> Result<(Op, Op)> {
        let made = self.recorded(tx, by)?;
        // A person's change (or Claude's, for them) in a collection the walk or a rebuild registered makes it theirs (#89).
        if !made.1.is_empty() && matches!(by.actor, Actor::User | Actor::Assistant) {
            tx.collections_acted_on(&self.touched_collections())?;
        }
        Ok(made)
    }

    /// The collection folders this Op changes something in: a photo's folder, or the collection it names.
    pub fn touched_collections(&self) -> Vec<String> {
        let home = |p: &str| pathkey::parent(&pathkey::canon(p)).map(str::to_string);
        let mut out: Vec<String> = Vec::new();
        for op in self.flat() {
            match op {
                Op::SetFlag { path, .. } | Op::SetCaption { path, .. } | Op::SetLabel { path, .. } | Op::SetTag { path, .. } | Op::SetScore { path, .. } | Op::SetShortlist { path, .. } | Op::SetDevelop { path, .. } => out.extend(home(path)),
                Op::AddCollection { path, .. } | Op::RenameCollection { path, .. } | Op::SetCollectionRemoved { path, .. } | Op::SetCollectionPrivacy { path, .. } | Op::SetCollectionStatus { path, .. } => out.push(path.clone()),
                Op::SetCover { collection, .. } | Op::SetOrder { collection, .. } | Op::SetStacks { collection, .. } | Op::SetHeld { collection, .. } | Op::RemoveFiles { collection, .. } | Op::RestoreFiles { collection, .. } => out.push(collection.clone()),
                Op::MoveFiles { from, to, .. } => out.extend([from.clone(), to.clone()]),
                Op::CarryEdits { items, .. } => out.extend(items.iter().filter_map(|i| home(&i.to))),
                _ => {}
            }
        }
        out.sort();
        out.dedup();
        out
    }

    fn recorded(&self, tx: &CatalogTx, by: &By) -> Result<(Op, Op)> {
        match self {
            Op::Batch { ops } => {
                let (mut forward, mut inverse) = (Vec::new(), Vec::new());
                for op in ops {
                    let (f, i) = op.recorded(tx, by)?;
                    if !i.is_empty() {
                        forward.push(f);
                        inverse.push(i);
                    }
                }
                inverse.reverse();
                Ok((Op::Batch { ops: forward }, Op::Batch { ops: inverse }))
            }
            leaf => {
                let inverse = leaf.apply(tx, by)?;
                if inverse.is_empty() {
                    Ok((Op::none(), Op::none()))
                } else {
                    Ok((leaf.clone(), inverse))
                }
            }
        }
    }

    /// The `(key, field)` pairs JW's `last_change` check runs on: the photo
    /// path for flags and develop, `stack:<uuid>`, `name:<key>`, `order:<coll>`,
    /// `cover:<coll>`. A Batch is the union.
    pub fn targets(&self) -> Vec<(ChangeKey, &'static str)> {
        let mut out: Vec<(ChangeKey, &'static str)> = Vec::new();
        let mut add = |t: (ChangeKey, &'static str)| {
            if !out.contains(&t) {
                out.push(t);
            }
        };
        for op in self.flat() {
            match op {
                Op::SetFlag { path, .. } => add((ChangeKey::photo_text(path), FLAG)),
                Op::SetCaption { path, .. } => add((ChangeKey::photo_text(path), CAPTION)),
                Op::SetTag { path, .. } => add((ChangeKey::photo_text(path), TAGS)),
                Op::SetScore { path, .. } => add((ChangeKey::photo_text(path), SCORE)),
                Op::SetShortlist { path, .. } => add((ChangeKey::photo_text(path), SHORTLIST)),
                Op::AddCollection { path, .. } | Op::RenameCollection { path, .. } | Op::SetCollectionRemoved { path, .. } => {
                    add((ChangeKey::collection(path), COLLECTION))
                }
                Op::SetLabel { path, .. } => add((ChangeKey::photo_text(path), LABEL)),
                Op::SetLabelName { slot, .. } => add((ChangeKey::label_name(*slot), LABELNAME)),
                Op::SetName { key, .. } => add((ChangeKey::name(key), NAME)),
                Op::SetCollectionPrivacy { path, .. } => add((ChangeKey::collection(path), PRIVACY)),
                Op::SetCollectionStatus { path, .. } => add((ChangeKey::collection(path), STATUS)),
                Op::SetCover { collection, .. } => add((ChangeKey::cover(collection), COVER)),
                Op::SetHdrRegions { merge, .. } => add((ChangeKey::hdr(merge), HDR)),
                Op::SetStacks { stacks, remove, .. } => {
                    let mut uuids: Vec<&String> = stacks.iter().map(|p| &p.uuid).chain(remove).collect();
                    uuids.sort();
                    for u in uuids {
                        add((ChangeKey::stack(u), STACK));
                    }
                }
                Op::SetOrder { collection, .. } => add((ChangeKey::order(collection), ORDER)),
                Op::SetDevelop { path, .. } => add((ChangeKey::photo_text(path), DEVELOP)),
                // Not tracked by `last_change`: the photos' rows follow the move, and the app checks the files.
                Op::MoveFiles { .. } | Op::RemoveFiles { .. } | Op::RestoreFiles { .. } | Op::SetHeld { .. } | Op::SetExported { .. } | Op::SetEventEdits { .. } | Op::CarryEdits { .. } | Op::Batch { .. } => {}
            }
        }
        out
    }

    /// The photo paths that must still exist for this Op to apply: writing a
    /// flag to a photo that is gone would create a row (a phantom frame).
    pub fn photos(&self) -> Vec<&str> {
        self.flat()
            .into_iter()
            .filter_map(|op| match op {
                Op::SetFlag { path, .. } | Op::SetCaption { path, .. } | Op::SetLabel { path, .. } | Op::SetTag { path, .. } | Op::SetScore { path, .. } | Op::SetShortlist { path, .. } => Some(path.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Do two Ops have the same effect? Not `==`: a stack list in another order,
    /// or snapshots taken at another moment, are the same stacks.
    pub fn same_effect(&self, other: &Op) -> bool {
        let (mut a, mut b) = (self.flat(), other.flat());
        a.retain(|o| !o.is_empty());
        b.retain(|o| !o.is_empty());
        if a.len() != b.len() {
            return false;
        }
        a.sort_by_key(|o| o.sort_key());
        b.sort_by_key(|o| o.sort_key());
        a.iter().zip(&b).all(|(x, y)| x.same_leaf(y))
    }

    fn sort_key(&self) -> String {
        let tag = if let Op::SetTag { tag, .. } = self { tag.as_str() } else { "" };
        self.targets().first().map(|(k, f)| format!("{f}\u{0}{k}\u{0}{tag}")).unwrap_or_default()
    }

    fn same_leaf(&self, other: &Op) -> bool {
        match (self, other) {
            (Op::SetFlag { path: p, flag: f }, Op::SetFlag { path: q, flag: g }) => {
                pathkey::canon(p) == pathkey::canon(q) && f == g
            }
            // The stack's own name follows the grouping's name; it is not a
            // separate state check (a regroup replaces the stack, not the name).
            (Op::SetCaption { path: p, caption: c }, Op::SetCaption { path: q, caption: d }) => {
                pathkey::canon(p) == pathkey::canon(q) && c == d
            }
            (Op::SetScore { path: p, score: a }, Op::SetScore { path: q, score: b }) => pathkey::canon(p) == pathkey::canon(q) && a == b,
            (Op::SetShortlist { path: p, on: a }, Op::SetShortlist { path: q, on: b }) => pathkey::canon(p) == pathkey::canon(q) && a == b,
            (Op::SetEventEdits { scope: s, merges: m, splits: p, .. }, Op::SetEventEdits { scope: t, merges: n, splits: q, .. }) => s == t && m == n && p == q,
            (Op::AddCollection { path: p, name: a, .. }, Op::AddCollection { path: q, name: b, .. }) => pathkey::canon(p) == pathkey::canon(q) && a == b,
            (Op::RenameCollection { path: p, name: a }, Op::RenameCollection { path: q, name: b }) => pathkey::canon(p) == pathkey::canon(q) && a == b,
            (Op::SetCollectionRemoved { path: p, removed: a }, Op::SetCollectionRemoved { path: q, removed: b }) => pathkey::canon(p) == pathkey::canon(q) && a == b,
            // Adding a collection and bringing it back are one state change: the inverse of the add's inverse is the add (#55).
            (Op::AddCollection { path: p, .. }, Op::SetCollectionRemoved { path: q, removed: false })
            | (Op::SetCollectionRemoved { path: q, removed: false }, Op::AddCollection { path: p, .. }) => pathkey::canon(p) == pathkey::canon(q),
            (Op::MoveFiles { from: a, to: b, files: f, to_name: n, hide_from: h, .. }, Op::MoveFiles { from: c, to: d, files: g, to_name: m, hide_from: i, .. }) => {
                pathkey::canon(a) == pathkey::canon(c) && pathkey::canon(b) == pathkey::canon(d) && as_set(f) == as_set(g) && n == m && h == i
            }
            (Op::RemoveFiles { collection: a, files: f, exclude: x }, Op::RemoveFiles { collection: b, files: g, exclude: y }) => pathkey::canon(a) == pathkey::canon(b) && as_set(f) == as_set(g) && x == y,
            (Op::SetHeld { collection: a, dir: d, files: f, held: h }, Op::SetHeld { collection: b, dir: e, files: g, held: i }) => {
                pathkey::canon(a) == pathkey::canon(b) && pathkey::canon(d) == pathkey::canon(e) && h == i && f.iter().map(|x| x.name.as_str()).collect::<BTreeSet<_>>() == g.iter().map(|x| x.name.as_str()).collect::<BTreeSet<_>>()
            }
            (Op::RestoreFiles { collection: a, removed: f }, Op::RestoreFiles { collection: b, removed: g }) => {
                pathkey::canon(a) == pathkey::canon(b) && as_set(&f.files()) == as_set(&g.files())
            }
            (Op::SetExported { files: f, present: a, .. }, Op::SetExported { files: g, present: b, .. }) => {
                a == b && f.iter().map(|x| pathkey::canon(&x.name)).collect::<BTreeSet<_>>() == g.iter().map(|x| pathkey::canon(&x.name)).collect::<BTreeSet<_>>()
            }
            (Op::CarryEdits { items: a, .. }, Op::CarryEdits { items: b, .. }) => {
                a.len() == b.len() && a.iter().all(|x| b.iter().any(|y| x.to == y.to && x.was.same(&y.was) && x.now.same(&y.now)))
            }
            (Op::SetTag { path: p, tag: t, edit: e }, Op::SetTag { path: q, tag: u, edit: f }) => {
                pathkey::canon(p) == pathkey::canon(q) && t == u && e == f
            }
            (Op::SetLabel { path: p, slot: a }, Op::SetLabel { path: q, slot: b }) => {
                pathkey::canon(p) == pathkey::canon(q) && a == b
            }
            (Op::SetLabelName { slot: a, name: n }, Op::SetLabelName { slot: b, name: m }) => a == b && n.trim() == m.trim(),
            (Op::SetName { scope: s, key: k, name: n, .. }, Op::SetName { scope: t, key: l, name: m, .. }) => {
                s == t && k == l && n == m
            }
            (Op::SetCollectionPrivacy { path: p, archived: a, sensitive: s }, Op::SetCollectionPrivacy { path: q, archived: b, sensitive: t }) => {
                pathkey::canon(p) == pathkey::canon(q) && a == b && s == t
            }
            (Op::SetCollectionStatus { path: p, status: a }, Op::SetCollectionStatus { path: q, status: b }) => pathkey::canon(p) == pathkey::canon(q) && a == b,
            (Op::SetCover { collection: c, cover: v }, Op::SetCover { collection: d, cover: w }) => {
                pathkey::canon(c) == pathkey::canon(d) && v == w
            }
            (Op::SetHdrRegions { merge: m, regions: r }, Op::SetHdrRegions { merge: n, regions: t }) => m == n && r == t,
            (
                Op::SetStacks { collection: c, stacks: p, remove: r, .. },
                Op::SetStacks { collection: d, stacks: q, remove: s, .. },
            ) => pathkey::canon(c) == pathkey::canon(d) && stack_set(p) == stack_set(q) && as_set(r) == as_set(s),
            (Op::SetOrder { collection: c, positions: p }, Op::SetOrder { collection: d, positions: q }) => {
                pathkey::canon(c) == pathkey::canon(d) && positions_map(p) == positions_map(q)
            }
            (Op::SetDevelop { path: p, keys: k }, Op::SetDevelop { path: q, keys: l }) => {
                pathkey::canon(p) == pathkey::canon(q) && k == l
            }
            _ => false,
        }
    }

    /// What is now true, once `self` has applied and returned `back`. Read
    /// inside the transaction, so the develop edit is the stored one.
    pub fn facts(&self, back: &Op, tx: &CatalogTx) -> Result<Vec<Fact>> {
        let back_flags: BTreeMap<String, i8> = back
            .flat()
            .into_iter()
            .filter_map(|o| match o {
                Op::SetFlag { path, flag } => Some((pathkey::canon(path), *flag)),
                _ => None,
            })
            .collect();
        let mut flags: Vec<FlagChange> = Vec::new();
        let mut out: Vec<Fact> = Vec::new();
        let stacks_of = |out: &mut Vec<Fact>, c: &str, k: StackKinds| {
            for f in out.iter_mut() {
                if let Fact::Stacks { collection, kinds } = f {
                    if collection == c {
                        kinds.merge(k);
                        return;
                    }
                }
            }
            out.push(Fact::Stacks { collection: c.to_string(), kinds: k });
        };
        let mut flags_at: Option<usize> = None;
        for op in self.flat() {
            match op {
                Op::SetFlag { path, flag } => {
                    let key = pathkey::canon(path);
                    if let Some(before) = back_flags.get(&key) {
                        flags.push(FlagChange { path: key, before: *before, after: *flag });
                        flags_at.get_or_insert(out.len());
                    }
                }
                Op::SetName { key, .. } => {
                    let dir = key.rsplit_once('|').map(|(d, _)| d).unwrap_or("");
                    stacks_of(&mut out, dir, StackKinds::default());
                }
                Op::SetOrder { collection, .. } => stacks_of(&mut out, collection, StackKinds::default()),
                Op::SetStacks { collection, stacks, remove, .. } => {
                    // `back` is the inverse of what this applied: its `remove`
                    // lists the stacks that did not exist before, and its
                    // `stacks` the ones that did.
                    let (existed, created): (Vec<&str>, Vec<&str>) = match back.flat().into_iter().find_map(|o| match o {
                        Op::SetStacks { collection: c, stacks, remove, .. } if pathkey::canon(c) == pathkey::canon(collection) => {
                            Some((stacks.iter().map(|p| p.uuid.as_str()).collect(), remove.iter().map(String::as_str).collect()))
                        }
                        _ => None,
                    }) {
                        Some(x) => x,
                        None => (Vec::new(), Vec::new()),
                    };
                    let kinds = StackKinds {
                        added: created.iter().map(|u| u.to_string()).collect(),
                        changed: stacks
                            .iter()
                            .filter(|p| !created.contains(&p.uuid.as_str()))
                            .map(|p| p.uuid.clone())
                            .collect(),
                        removed: remove.iter().filter(|u| existed.contains(&u.as_str())).cloned().collect(),
                    };
                    stacks_of(&mut out, collection, kinds);
                }
                Op::SetCollectionPrivacy { path, .. } => {
                    let (archived, sensitive) = tx.collection_own_flags(path)?.unwrap_or_default();
                    out.push(Fact::Privacy { path: pathkey::canon(path), archived, sensitive });
                }
                Op::SetCollectionStatus { path, .. } => {
                    let status = tx.collection_status_of(path)?.flatten();
                    out.push(Fact::Status { path: pathkey::canon(path), status });
                }
                Op::SetCover { collection, cover } => {
                    out.push(Fact::Cover { collection: collection.clone(), cover: cover.clone() })
                }
                Op::SetHdrRegions { merge, .. } => out.push(Fact::HdrRegions { merge: merge.clone() }),
                Op::SetCaption { path, caption } => out.push(Fact::Caption { path: pathkey::canon(path), caption: caption.clone() }),
                Op::SetLabel { path, slot } => out.push(Fact::Label { path: pathkey::canon(path), slot: *slot }),
                Op::SetLabelName { slot, name } => out.push(Fact::LabelName { slot: *slot, name: name.trim().to_string() }),
                Op::SetTag { path, tag, edit } => out.push(Fact::Tag { path: pathkey::canon(path), tag: tag.clone(), edit: *edit }),
                Op::SetScore { path, score } => out.push(Fact::Score { path: pathkey::canon(path), score: *score }),
                Op::SetShortlist { path, on } => out.push(Fact::Shortlist { path: pathkey::canon(path), on: *on }),
                Op::AddCollection { path, .. } | Op::RenameCollection { path, .. } | Op::SetCollectionRemoved { path, .. } => {
                    let (name, removed) = tx.collection_state(path)?.unwrap_or_default();
                    out.push(Fact::Collection { path: pathkey::canon(path), name, removed });
                }
                Op::SetDevelop { path, .. } => {
                    let edit = match tx.develop_params(&place(path)?)? {
                        Some(j) => match serde_json::from_str::<Value>(&j) {
                            Ok(Value::Object(m)) => m,
                            _ => Map::new(),
                        },
                        None => Map::new(),
                    };
                    out.push(Fact::Develop { path: pathkey::canon(path), edit });
                }
                Op::MoveFiles { from, to, files, .. } => {
                    out.push(Fact::Moved { from: pathkey::canon(from), to: pathkey::canon(to), files: files.clone() });
                    for c in [from, to] {
                        let (name, removed) = tx.collection_state(c)?.unwrap_or_default();
                        out.push(Fact::Collection { path: pathkey::canon(c), name, removed });
                        // The move clears a cover that was one of the moved photos: say what it is now, so a tile that shows it repaints (#486).
                        out.push(Fact::Cover { collection: pathkey::canon(c), cover: tx.cover_of(c)? });
                    }
                }
                Op::SetHeld { .. } => {}
                Op::SetEventEdits { scope, .. } => out.push(Fact::EventEdits { scope: scope.clone() }),
                Op::RemoveFiles { collection, files, .. } => {
                    out.push(Fact::Removed { collection: pathkey::canon(collection), files: files.clone(), back: false });
                }
                Op::RestoreFiles { collection, removed } => {
                    out.push(Fact::Removed { collection: pathkey::canon(collection), files: removed.files(), back: true });
                }
                Op::CarryEdits { items, .. } => {
                    for i in items {
                        let (path, f) = (i.to.clone(), place(&i.to)?);
                        flags.push(FlagChange { path: path.clone(), before: i.now.flag as i8, after: tx.flag_of(&f)? });
                        flags_at.get_or_insert(out.len());
                        out.push(Fact::Label { path: path.clone(), slot: tx.label_of(&f)? });
                        out.push(Fact::Caption { path: path.clone(), caption: tx.caption_of(&f)? });
                        out.push(Fact::Score { path: path.clone(), score: tx.score_of(&f)? });
                        out.push(Fact::Shortlist { path: path.clone(), on: tx.shortlisted(&f)? });
                        for tag in i.was.tags.iter().chain(&i.now.tags).map(|t| &t.0).collect::<BTreeSet<_>>() {
                            out.push(Fact::Tag { path: path.clone(), tag: tag.clone(), edit: tx.tag_edit_of(&f, tag)? });
                        }
                        let edit = tx.develop_params(&f)?.and_then(|j| serde_json::from_str::<Map<String, Value>>(&j).ok()).unwrap_or_default();
                        out.push(Fact::Develop { path, edit });
                    }
                }
                Op::SetExported { .. } | Op::Batch { .. } => {}
            }
        }
        if let Some(at) = flags_at {
            out.insert(at, Fact::Flags(flags));
        }
        Ok(out)
    }
}

fn positions_map(p: &[(Element, Option<i64>)]) -> BTreeMap<Element, Option<i64>> {
    p.iter().cloned().collect()
}

fn as_set(v: &[String]) -> BTreeSet<&str> {
    v.iter().map(String::as_str).collect()
}

/// Stacks by `(uuid, name, draft, files as a set)` — never a timestamp.
fn stack_set(p: &[StackSnap]) -> BTreeSet<(&str, Option<&str>, bool, BTreeSet<&str>)> {
    p.iter().map(|s| (s.uuid.as_str(), s.name.as_deref(), s.draft, as_set(&s.files))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fl(text: &str) -> storylight_ingest::location::File {
        storylight_ingest::location::File::parse(text).unwrap()
    }
    use crate::Catalog;

    fn cat(tag: &str) -> Catalog {
        let d = std::env::temp_dir().join(format!("storylight-ops-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Catalog::open_at(&d.join("catalog.slcat"), None).unwrap().0
    }

    fn by() -> By {
        By { actor: Actor::User, seq: SeqId::next() }
    }

    const COLL: &str = "C:/shoot";
    const A: &str = "c:/shoot/a.cr3";
    const B: &str = "c:/shoot/b.cr3";
    const C: &str = "c:/shoot/c.cr3";

    /// A collection of three photos with two kept stacks ("p1" holds a and b).
    fn with_stacks(tag: &str) -> Catalog {
        let c = cat(tag);
        c.collection_add(COLL, "Shoot", "registered").unwrap();
        c.transaction(|tx| {
            for p in [A, B, C] {
                tx.set_flag(&fl(p), 0, Actor::User, SeqId::next())?;
            }
            Ok(())
        })
        .unwrap();
        let coll = c.transaction(|tx| tx.collection_row(COLL)).unwrap();
        c.transaction(|tx| {
            tx.restore_stacks(
                coll,
                &[StackSnap { uuid: "p1".into(), name: Some("One".into()), draft: false, files: vec!["a.cr3".into(), "b.cr3".into()] }],
                &[],
            )
        })
        .unwrap();
        c
    }

    /// One Op of every kind, built against `with_stacks`, with the state it will change.
    fn every_kind() -> Vec<Op> {
        let mut develop = Map::new();
        develop.insert("exposure".into(), serde_json::json!(0.5));
        vec![
            Op::SetFlag { path: A.into(), flag: 1 },
            Op::SetName {
                scope: "grouping".into(),
                key: "c:/shoot|a.cr3".into(),
                name: Some("Sunset".into()),
                stack: Some(StackName { uuid: "p1".into(), name: Some("Sunset".into()) }),
            },
            Op::SetCover { collection: COLL.into(), cover: Some(B.into()) },
            Op::SetStacks {
                collection: COLL.into(),
                stacks: vec![StackSnap { uuid: "p2".into(), name: None, draft: false, files: vec!["c.cr3".into()] }],
                remove: vec![],
                ungroup: vec![],
            },
            Op::SetOrder {
                collection: COLL.into(),
                positions: vec![(Element::Stack("p1".into()), Some(5000))],
            },
            Op::SetDevelop { path: A.into(), keys: develop },
            Op::SetTag { path: A.into(), tag: "bird".into(), edit: Some(TagEdit::Add) },
        ]
    }

    /// For each kind: applying it returns an inverse, applying the inverse
    /// returns the Op again, and the state is back where it started.
    #[test]
    fn every_op_kind_round_trips() {
        for op in every_kind() {
            let c = with_stacks("roundtrip");
            let (inv, back, third) = c
                .transaction(|tx| {
                    let inv = op.apply(tx, &by())?;
                    assert!(!inv.is_empty(), "{op:?} changed nothing");
                    let back = inv.apply(tx, &by())?;
                    let third = back.apply(tx, &by())?;
                    Ok((inv, back, third))
                })
                .unwrap();
            assert!(back.same_effect(&op), "applying the inverse of {op:?} gave {back:?}");
            assert!(third.same_effect(&inv), "and applying that again gave {third:?}, not {inv:?}");
        }
    }

    #[test]
    fn applying_an_op_and_then_its_inverse_leaves_the_state_as_it_was() {
        let c = with_stacks("restores");
        let read = |c: &Catalog| {
            c.transaction(|tx| {
                let coll = tx.collection_row(COLL)?;
                Ok((
                    tx.flag_of(&fl(A))?,
                    tx.name_of("grouping", "c:/shoot|a.cr3")?,
                    tx.cover_of(COLL)?,
                    snaps(tx, &tx.stack_uuids(coll)?)?,
                    // Stacks only: removing a stack makes its photos loose entries, which
                    // the stack edit's `ungroup` (not the Op's own inverse) undoes.
                    tx.positions(coll)?.into_iter().filter(|(e, _)| matches!(e, Element::Stack(_))).collect::<Vec<_>>(),
                    tx.develop_params(&fl(A))?.unwrap_or_else(|| "{}".into()),
                ))
            })
            .unwrap()
        };
        let start = read(&c);
        let batch = Op::batch(every_kind());
        let inv = c.transaction(|tx| batch.apply(tx, &by())).unwrap();
        assert_ne!(read(&c), start, "the batch changed something");
        c.transaction(|tx| inv.apply(tx, &by())).unwrap();
        assert_eq!(read(&c), start, "the inverse of a batch puts everything back");
    }

    /// #529: a caption goes on, comes off, round-trips through its inverse, and is no-op when unchanged;
    /// the Op needs the photo to exist, and the fact says what the caption is now.
    #[test]
    fn a_caption_round_trips_and_needs_its_photo() {
        let c = with_stacks("caption");
        let set = |text: Option<&str>| Op::SetCaption { path: A.into(), caption: text.map(str::to_string) };
        c.transaction(|tx| {
            assert_eq!(tx.caption_of(&fl(A))?, None);
            let inv = set(Some("misty morning")).apply(tx, &by())?;
            assert_eq!(tx.caption_of(&fl(A))?.as_deref(), Some("misty morning"));
            assert_eq!(inv, set(None), "the inverse is the caption it replaced");
            assert!(set(Some("misty morning")).apply(tx, &by())?.is_empty(), "the same caption is no change");
            let facts = set(Some("misty morning")).facts(&inv, tx)?;
            assert_eq!(facts, vec![Fact::Caption { path: A.into(), caption: Some("misty morning".into()) }]);
            inv.apply(tx, &by())?;
            assert_eq!(tx.caption_of(&fl(A))?, None, "undone");
            Ok(())
        })
        .unwrap();
        assert_eq!(set(Some("x")).photos(), vec![A], "it must not create a phantom frame");
        assert!(set(Some("x")).same_effect(&set(Some("x"))) && !set(Some("x")).same_effect(&set(Some("y"))));
        assert_eq!(set(None).targets(), vec![(ChangeKey::photo_text(A), CAPTION)]);
    }

    /// #55: adding, renaming and removing a collection each round-trip through their inverse, undo gives back exactly what
    /// was there, a removed collection leaves every listing and comes back whole, and nothing but the row changes.
    #[test]
    fn collections_can_be_added_renamed_removed_and_undone() {
        let c = with_stacks("collection-ops");
        const P: &str = "e:/photos/new-shoot";
        c.transaction(|tx| {
            // add a folder that is new
            let add = Op::AddCollection { path: P.into(), name: "New shoot".into(), source: "registered".into() };
            let inv = add.apply(tx, &by())?;
            assert_eq!(tx.collection_state(P)?, Some(("New shoot".into(), false)));
            assert_eq!(inv, Op::SetCollectionRemoved { path: P.into(), removed: true }, "the inverse removes it again");
            assert!(add.apply(tx, &by())?.is_empty(), "adding what is there is no change");
            // rename
            let ren = Op::RenameCollection { path: P.into(), name: "Renamed".into() };
            let back = ren.apply(tx, &by())?;
            assert_eq!(back, Op::RenameCollection { path: P.into(), name: "New shoot".into() });
            assert!(ren.apply(tx, &by())?.is_empty());
            assert!(Op::RenameCollection { path: P.into(), name: "  ".into() }.apply(tx, &by()).is_err(), "no empty name");
            assert!(Op::RenameCollection { path: "e:/nowhere".into(), name: "x".into() }.apply(tx, &by()).is_err(), "no such collection");
            back.apply(tx, &by())?;
            // remove: gone from the listings, the row (and so everything under it) stays
            let rm = Op::SetCollectionRemoved { path: P.into(), removed: true };
            let restore = rm.apply(tx, &by())?;
            assert_eq!(restore, Op::SetCollectionRemoved { path: P.into(), removed: false });
            assert_eq!(tx.collection_state(P)?, Some(("New shoot".into(), true)), "the row is still there");
            assert!(rm.apply(tx, &by())?.is_empty());
            // adding it again brings it back
            let readd = add.apply(tx, &by())?;
            assert_eq!(tx.collection_state(P)?, Some(("New shoot".into(), false)));
            assert_eq!(readd, Op::SetCollectionRemoved { path: P.into(), removed: true });
            let facts = add.facts(&Op::none(), tx)?;
            assert_eq!(facts, vec![Fact::Collection { path: P.into(), name: "New shoot".into(), removed: false }]);
            Ok(())
        })
        .unwrap();
        assert!(c.collections().unwrap().iter().any(|x| x.0 == "e:/photos/new-shoot"), "listed while present");
        c.transaction(|tx| Op::SetCollectionRemoved { path: P.into(), removed: true }.apply(tx, &by()).map(|_| ())).unwrap();
        assert!(!c.collections().unwrap().iter().any(|x| x.0 == "e:/photos/new-shoot"), "not listed once removed");
        assert!(!c.collections_with_ids().unwrap().iter().any(|x| x.1 == "e:/photos/new-shoot"));
        let op = Op::RenameCollection { path: P.into(), name: "A".into() };
        assert!(op.photos().is_empty(), "a collection op names no photo");
        assert_eq!(op.targets(), vec![(ChangeKey::collection(P), COLLECTION)]);
    }

    /// #710: a hand score goes on, round-trips through its inverse, is a no-op when unchanged, needs its photo, and is
    /// refused above the top of the scale.
    #[test]
    fn a_hand_score_round_trips_and_needs_its_photo() {
        let c = with_stacks("hand-score");
        let set = |score: Option<u16>| Op::SetScore { path: A.into(), score };
        c.transaction(|tx| {
            assert_eq!(tx.score_of(&fl(A))?, None);
            let inv = set(Some(124)).apply(tx, &by())?;
            assert_eq!(tx.score_of(&fl(A))?, Some(124));
            assert_eq!(inv, set(None), "the inverse is the measured score back");
            assert!(set(Some(124)).apply(tx, &by())?.is_empty(), "the same score is no change");
            let again = set(Some(300)).apply(tx, &by())?;
            assert_eq!(again, set(Some(124)), "a new score remembers the one it replaced");
            assert_eq!(set(Some(0)).apply(tx, &by())?, set(Some(300)), "0 is a score, not 'none'");
            assert_eq!(tx.score_of(&fl(A))?, Some(0));
            set(Some(300)).apply(tx, &by())?;
            again.apply(tx, &by())?;
            inv.apply(tx, &by())?;
            assert_eq!(tx.score_of(&fl(A))?, None, "undone");
            assert!(set(Some(MAX_HAND_SCORE + 1)).apply(tx, &by()).is_err(), "above the scale is refused");
            assert_eq!(tx.score_of(&fl(A))?, None, "and changed nothing");
            Ok(())
        })
        .unwrap();
        assert_eq!(set(Some(100)).photos(), vec![A], "it must not create a phantom frame");
        assert_eq!(set(Some(100)).targets(), vec![(ChangeKey::photo_text(A), SCORE)]);
        assert!(!set(Some(100)).same_effect(&set(Some(200))));
        assert!(set(Some(100)).same_effect(&set(Some(100))));
    }

    /// #691: a tag correction goes on, round-trips through its inverse, is a no-op when unchanged, needs its photo,
    /// and each tag of a photo is its own state (two corrections on one photo are two Ops that compare apart).
    #[test]
    fn a_tag_correction_round_trips_and_needs_its_photo() {
        let c = with_stacks("tag-edit");
        let set = |tag: &str, edit: Option<TagEdit>| Op::SetTag { path: A.into(), tag: tag.into(), edit };
        c.transaction(|tx| {
            assert_eq!(tx.tag_edit_of(&fl(A), "bird")?, None);
            let inv = set("bird", Some(TagEdit::Add)).apply(tx, &by())?;
            assert_eq!(tx.tag_edit_of(&fl(A), "bird")?, Some(TagEdit::Add));
            assert_eq!(inv, set("bird", None), "the inverse is the correction it replaced");
            assert!(set("bird", Some(TagEdit::Add)).apply(tx, &by())?.is_empty(), "the same correction is no change");
            let flip = set("bird", Some(TagEdit::Remove)).apply(tx, &by())?;
            assert_eq!(flip, set("bird", Some(TagEdit::Add)), "a removal replaces an addition and remembers it");
            assert_eq!(tx.tag_edit_of(&fl(A), "bear")?, None, "other tags are their own state");
            let facts = set("bird", Some(TagEdit::Remove)).facts(&flip, tx)?;
            assert_eq!(facts, vec![Fact::Tag { path: A.into(), tag: "bird".into(), edit: Some(TagEdit::Remove) }]);
            flip.apply(tx, &by())?;
            inv.apply(tx, &by())?;
            assert_eq!(tx.tag_edit_of(&fl(A), "bird")?, None, "undone");
            Ok(())
        })
        .unwrap();
        assert_eq!(set("x", Some(TagEdit::Add)).photos(), vec![A], "it must not create a phantom frame");
        assert!(!set("x", Some(TagEdit::Add)).same_effect(&set("x", Some(TagEdit::Remove))));
        let two = Op::batch(vec![set("a", Some(TagEdit::Add)), set("b", Some(TagEdit::Add))]);
        let two_rev = Op::batch(vec![set("b", Some(TagEdit::Add)), set("a", Some(TagEdit::Add))]);
        assert!(two.same_effect(&two_rev), "two tags on one photo compare whatever the order");
        assert_eq!(two.targets(), vec![(ChangeKey::photo_text(A), TAGS)], "one last_change field per photo: tags");
    }

    #[test]
    fn a_no_op_returns_an_empty_batch() {
        let c = with_stacks("noop");
        c.transaction(|tx| {
            tx.set_flag(&fl(A), 1, Actor::User, SeqId::next())?;
            let inv = Op::SetFlag { path: A.into(), flag: 1 }.apply(tx, &by())?;
            assert!(inv.is_empty(), "a flag already set changes nothing: {inv:?}");
            assert_eq!(inv, Op::none());
            let inv = Op::batch(vec![Op::SetFlag { path: A.into(), flag: 1 }]).apply(tx, &by())?;
            assert!(inv.is_empty(), "{inv:?}");
            Ok(())
        })
        .unwrap();
    }

    /// #55: a move re-keys the photos' rows and their edits to the other collection; its inverse is the move back, applying
    /// the inverse returns the move (so the history's state check holds), and a collection the move made is hidden by undo and
    /// brought back by redo. A name clash at the destination fails the whole move.
    #[test]
    fn moving_photos_round_trips_and_a_new_collection_comes_and_goes_with_it() {
        let c = cat("move");
        c.collection_add(COLL, "Shoot", "registered").unwrap();
        let (dest, a_new, b_new) = ("C:/keepers", "c:/keepers/a.cr3", "c:/keepers/b.cr3");
        c.transaction(|tx| {
            for p in [A, B, C] {
                tx.set_flag(&fl(p), 1, Actor::User, SeqId::next())?;
            }
            Op::SetScore { path: A.into(), score: Some(300) }.apply(tx, &by())?;
            Ok(())
        })
        .unwrap();
        let names = |c: &Catalog| c.collections().unwrap().into_iter().map(|x| x.1).collect::<Vec<_>>();
        let flag = |c: &Catalog, p: &str| c.transaction(|tx| tx.flag_of(&fl(p))).unwrap();
        let go = Op::MoveFiles { from: COLL.into(), to: dest.into(), files: vec!["a.cr3".into(), "b.cr3".into()], to_name: Some("Keepers".into()), hide_from: false, guard: vec![], hidden: vec![], arrange: None };

        let back = c.transaction(|tx| go.apply(tx, &by())).unwrap();
        assert!(!c.photo_exists(&fl(A)).unwrap() && !c.photo_exists(&fl(B)).unwrap(), "the rows left the old paths");
        assert!(c.photo_exists(&fl(C)).unwrap() && c.photo_exists(&fl(a_new)).unwrap() && c.photo_exists(&fl(b_new)).unwrap());
        assert_eq!(flag(&c, a_new), 1, "the flag came along");
        assert_eq!(c.transaction(|tx| tx.score_of(&fl(a_new))).unwrap(), Some(300), "so did the hand score");
        assert_eq!(names(&c), vec!["Shoot", "Keepers"], "the destination was registered");

        // the inverse is the move back, and applying it returns the move: the state check of an undo
        let again = c.transaction(|tx| back.apply(tx, &by())).unwrap();
        assert!(again.same_effect(&go), "{again:?} vs {go:?}");
        assert!(c.photo_exists(&fl(A)).unwrap() && c.photo_exists(&fl(B)).unwrap() && !c.photo_exists(&fl(a_new)).unwrap());
        assert_eq!(flag(&c, A), 1);
        assert_eq!(c.transaction(|tx| tx.score_of(&fl(A))).unwrap(), Some(300));
        assert_eq!(names(&c), vec!["Shoot"], "undo hid the collection the move made");
        // redo
        c.transaction(|tx| again.apply(tx, &by())).unwrap();
        assert_eq!(names(&c), vec!["Shoot", "Keepers"], "redo brought it back");
        assert!(c.photo_exists(&fl(b_new)).unwrap());
        c.transaction(|tx| back.apply(tx, &by())).unwrap();

        // a photo row already at a new path fails the whole move and changes nothing
        c.transaction(|tx| tx.set_flag(&fl(b_new), -1, Actor::User, SeqId::next())).unwrap();
        let both = Op::MoveFiles { from: COLL.into(), to: dest.into(), files: vec!["a.cr3".into(), "b.cr3".into()], to_name: None, hide_from: false, guard: vec![], hidden: vec![], arrange: None };
        assert!(c.transaction(|tx| both.apply(tx, &by())).is_err(), "a name clash is refused");
        assert!(c.photo_exists(&fl(A)).unwrap() && c.photo_exists(&fl(B)).unwrap() && !c.photo_exists(&fl(a_new)).unwrap(), "nothing moved");
        // a destination that is not there, with no name to register it under, is a conflict; so is a source that is not
        let nowhere = Op::MoveFiles { from: COLL.into(), to: "C:/nowhere".into(), files: vec!["c.cr3".into()], to_name: None, hide_from: false, guard: vec![], hidden: vec![], arrange: None };
        assert!(c.transaction(|tx| nowhere.apply(tx, &by())).unwrap_err().downcast_ref::<Conflict>().is_some());
        let lost = Op::MoveFiles { from: "C:/lost".into(), to: dest.into(), files: vec!["c.cr3".into()], to_name: None, hide_from: false, guard: vec![], hidden: vec![], arrange: None };
        assert!(c.transaction(|tx| lost.apply(tx, &by())).unwrap_err().downcast_ref::<Conflict>().is_some());
        // no files is no change
        let empty = Op::MoveFiles { from: COLL.into(), to: dest.into(), files: vec![], to_name: None, hide_from: false, guard: vec![], hidden: vec![], arrange: None };
        assert!(c.transaction(|tx| empty.apply(tx, &by())).unwrap().is_empty());
    }

    /// What gets recorded is what changed: a photo already at the flag is not
    /// part of the step, so undoing it does not touch (or stamp) that photo.
    #[test]
    fn apply_recorded_keeps_only_what_changed() {
        let c = with_stacks("recorded");
        c.transaction(|tx| tx.set_flag(&fl(A), 1, Actor::User, SeqId::next())).unwrap();
        let op = Op::batch(vec![
            Op::SetFlag { path: A.into(), flag: 1 }, // already a pick
            Op::SetFlag { path: B.into(), flag: 1 },
        ]);
        let (forward, inverse) = c.transaction(|tx| op.apply_recorded(tx, &by())).unwrap();
        assert_eq!(forward, Op::Batch { ops: vec![Op::SetFlag { path: B.into(), flag: 1 }] });
        assert_eq!(inverse, Op::Batch { ops: vec![Op::SetFlag { path: B.into(), flag: 0 }] });
        assert_eq!(forward.targets(), vec![(ChangeKey::photo_text(B), "flag")], "only the changed photo is stamped");
        // Nothing changed: nothing to record.
        let (f, i) = c.transaction(|tx| op.apply_recorded(tx, &by())).unwrap();
        assert!(f.is_empty() && i.is_empty());
    }

    #[test]
    fn batch_inverse_is_reversed_order() {
        let c = with_stacks("batch");
        let op = Op::batch(vec![
            Op::SetFlag { path: A.into(), flag: 1 },
            Op::SetFlag { path: B.into(), flag: -1 },
            Op::SetFlag { path: C.into(), flag: 1 },
        ]);
        let inv = c.transaction(|tx| op.apply(tx, &by())).unwrap();
        let Op::Batch { ops } = &inv else { panic!("{inv:?}") };
        let paths: Vec<&str> = ops
            .iter()
            .map(|o| match o {
                Op::SetFlag { path, .. } => path.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(paths, vec![C, B, A], "undo walks back through the changes last-first");
    }

    /// The conflict rule keys on these exact strings; a change to one would
    /// silently stop old history entries from guarding anything.
    #[test]
    fn targets_cover_every_key_the_old_arms_checked() {
        assert_eq!(Op::SetFlag { path: A.into(), flag: 1 }.targets(), vec![(ChangeKey::photo_text(A), "flag")]);
        assert_eq!(
            Op::SetName { scope: "grouping".into(), key: "c:/shoot|a.cr3".into(), name: None, stack: None }.targets(),
            vec![(ChangeKey::name("c:/shoot|a.cr3"), "name")]
        );
        assert_eq!(
            Op::SetCover { collection: r"C:\Shoot\".into(), cover: None }.targets(),
            vec![(ChangeKey::cover(r"C:\Shoot\"), "cover")]
        );
        assert_eq!(
            Op::SetOrder { collection: "C:/Shoot".into(), positions: vec![] }.targets(),
            vec![(ChangeKey::order("C:/Shoot"), "order")]
        );
        assert_eq!(Op::SetDevelop { path: A.into(), keys: Map::new() }.targets(), vec![(ChangeKey::photo_text(A), "develop")]);
        let snap = |u: &str| StackSnap { uuid: u.into(), name: None, draft: false, files: vec![] };
        assert_eq!(
            Op::SetStacks { collection: COLL.into(), stacks: vec![snap("b"), snap("a")], remove: vec!["c".into(), "a".into()], ungroup: vec![] }
                .targets(),
            vec![(ChangeKey::stack("a"), "stack"), (ChangeKey::stack("b"), "stack"), (ChangeKey::stack("c"), "stack")]
        );
        let batch = Op::batch(vec![Op::SetFlag { path: A.into(), flag: 1 }, Op::SetFlag { path: A.into(), flag: 0 }, Op::SetFlag { path: B.into(), flag: 1 }]);
        assert_eq!(batch.targets().len(), 2, "a Batch is the union, each target once");
    }

    #[test]
    fn same_effect_ignores_order_and_nothing_else() {
        let snap = |files: &[&str]| StackSnap {
            uuid: "p".into(),
            name: Some("n".into()),
            draft: false,
            files: files.iter().map(|s| s.to_string()).collect(),
        };
        let stacks = |files: &[&str]| Op::SetStacks { collection: COLL.into(), stacks: vec![snap(files)], remove: vec![], ungroup: vec![] };
        assert!(stacks(&["a", "b"]).same_effect(&stacks(&["b", "a"])), "member order is not state");
        assert!(!stacks(&["a", "b"]).same_effect(&stacks(&["a"])));
        let flags = |ps: &[(&str, i8)]| Op::batch(ps.iter().map(|(p, f)| Op::SetFlag { path: p.to_string(), flag: *f }).collect());
        assert!(flags(&[(A, 1), (B, 1)]).same_effect(&flags(&[(B, 1), (A, 1)])), "a batch compares by target");
        assert!(!flags(&[(A, 1), (B, 1)]).same_effect(&flags(&[(A, 1), (B, -1)])));
        assert!(!flags(&[(A, 1)]).same_effect(&Op::SetCover { collection: COLL.into(), cover: None }));
    }

    /// A stack fact says which stacks came, changed and went, not only that
    /// something did, so a screen can tell a rename from a dissolve.
    #[test]
    fn a_stack_op_says_which_stacks_were_added_changed_and_removed() {
        let c = with_stacks("stack-kinds");
        let facts = |op: &Op| {
            c.transaction(|tx| {
                let back = op.apply(tx, &by())?;
                op.facts(&back, tx)
            })
            .unwrap()
        };
        let kinds_of = |f: Vec<Fact>| match f.into_iter().next() {
            Some(Fact::Stacks { kinds, .. }) => kinds,
            other => panic!("expected a stack fact, got {other:?}"),
        };
        let snap = |u: &str, files: &[&str]| StackSnap {
            uuid: u.into(),
            name: None,
            draft: false,
            files: files.iter().map(|s| s.to_string()).collect(),
        };
        // p1 shrinks to {a}, a new p2 takes {b, c}.
        let k = kinds_of(facts(&Op::SetStacks {
            collection: COLL.into(),
            stacks: vec![snap("p1", &["a.cr3"]), snap("p2", &["b.cr3", "c.cr3"])],
            remove: vec![],
            ungroup: vec![],
        }));
        assert_eq!((k.added, k.changed, k.removed), (vec!["p2".to_string()], vec!["p1".to_string()], vec![]));
        // p1 goes; "p9" never existed, so it is not reported as removed.
        let k = kinds_of(facts(&Op::SetStacks {
            collection: COLL.into(),
            stacks: vec![],
            remove: vec!["p1".into(), "p9".into()],
            ungroup: vec![],
        }));
        assert_eq!((k.added, k.changed, k.removed), (vec![], vec![], vec!["p1".to_string()]));
        // A rename names no stack: the collection's stacks changed, not which.
        let k = kinds_of(facts(&Op::SetName {
            scope: "grouping".into(),
            key: "c:/shoot|b.cr3".into(),
            name: Some("x".into()),
            stack: None,
        }));
        assert_eq!(k, StackKinds::default());
    }

    /// A stack edit made, the catalog closed and reopened, the stack untouched:
    /// undoing it must not report a conflict (timestamps and row order are not state).
    #[test]
    fn an_untouched_stack_round_trips_after_a_reload_with_no_false_conflict() {
        let d = std::env::temp_dir().join(format!("storylight-ops-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("catalog.slcat");
        let forward = Op::SetStacks {
            collection: COLL.into(),
            stacks: vec![StackSnap { uuid: "p9".into(), name: Some("Nine".into()), draft: false, files: vec!["a.cr3".into(), "b.cr3".into()] }],
            remove: vec![],
            ungroup: vec![],
        };
        let inverse = {
            let c = Catalog::open_at(&path, None).unwrap().0;
            c.collection_add(COLL, "Shoot", "registered").unwrap();
            c.transaction(|tx| {
                for p in [A, B] {
                    tx.set_flag(&fl(p), 0, Actor::User, SeqId::next())?;
                }
                Ok(())
            })
            .unwrap();
            c.transaction(|tx| forward.apply(tx, &by())).unwrap()
        };
        let c = Catalog::open_at(&path, None).unwrap().0;
        let back = c.transaction(|tx| inverse.apply(tx, &by())).unwrap();
        assert!(back.same_effect(&forward), "{back:?} vs {forward:?}");
    }

    // --- #859: remove photos from the catalog -------------------------------------------------------------------------

    fn rows(c: &Catalog, sql: &str, p: &str) -> i64 {
        c.transaction(|tx| Ok(tx.tx.query_row(sql, [p], |r| r.get::<_, i64>(0))?)).unwrap()
    }

    fn remove(files: &[&str]) -> Op {
        Op::RemoveFiles { collection: COLL.into(), files: files.iter().map(|f| f.to_string()).collect(), exclude: true }
    }

    #[test]
    fn a_removed_photo_leaves_the_catalog_stays_out_of_the_scan_and_comes_back_on_undo() {
        let c = with_stacks("remove-loose");
        // c.cr3 is a loose photo with a flag, an edit and a hand score
        c.transaction(|tx| {
            Op::SetFlag { path: C.into(), flag: 1 }.apply(tx, &by())?;
            let mut keys = Map::new();
            keys.insert("exposure".into(), serde_json::json!(0.7));
            Op::SetDevelop { path: C.into(), keys }.apply(tx, &by())?;
            Op::SetScore { path: C.into(), score: Some(250) }.apply(tx, &by())?;
            Op::SetShortlist { path: C.into(), on: true }.apply(tx, &by())?;
            Ok(())
        })
        .unwrap();
        let inverse = c.transaction(|tx| remove(&["c.cr3"]).apply(tx, &by())).unwrap();
        assert!(matches!(inverse, Op::RestoreFiles { .. }), "the inverse puts it all back");
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", C), 0, "its row is gone");
        assert_eq!(rows(&c, "SELECT count(*) FROM develop_edits WHERE path=?1", C), 0, "and its edit");
        assert_eq!(rows(&c, "SELECT count(*) FROM score_edits WHERE path=?1", C), 0, "and its hand score");
        assert_eq!(rows(&c, "SELECT count(*) FROM shortlist WHERE path=?1", C), 0, "and its shortlist entry");
        assert_eq!(rows(&c, "SELECT count(*) FROM excluded WHERE path=?1", C), 1, "it is on the excluded list");
        // the background scan (and every other insert of the path) is skipped
        c.transaction(|tx| tx.load_image(C, Some(1_700_000_000))).unwrap();
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", C), 0, "a rescan does not add it back");
        // the other photos are untouched
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", A), 1);
        // undo: everything as it was
        let back = c.transaction(|tx| inverse.apply(tx, &by())).unwrap();
        assert!(back.same_effect(&remove(&["c.cr3"])));
        assert_eq!(c.transaction(|tx| tx.flag_of(&fl(C))).unwrap(), 1, "the flag is back");
        assert!(c.transaction(|tx| tx.develop_params(&fl(C))).unwrap().is_some_and(|j| j.contains("0.7")), "and the edit");
        assert_eq!(rows(&c, "SELECT count(*) FROM score_edits WHERE path=?1", C), 1);
        assert_eq!(rows(&c, "SELECT count(*) FROM shortlist WHERE path=?1", C), 1);
        assert_eq!(rows(&c, "SELECT count(*) FROM excluded WHERE path=?1", C), 0, "it is off the excluded list");
        // redo and undo again: still exact
        c.transaction(|tx| back.apply(tx, &by())).unwrap();
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", C), 0);
    }

    #[test]
    fn a_stack_left_with_one_photo_becomes_loose_and_undo_restores_the_stack() {
        let c = with_stacks("remove-stack");
        let inverse = c.transaction(|tx| remove(&["a.cr3"]).apply(tx, &by())).unwrap();
        let coll = c.transaction(|tx| tx.collection_row(COLL)).unwrap();
        assert!(c.transaction(|tx| tx.stack_snap("p1")).unwrap().is_none(), "the stack of two is no stack of one");
        assert_eq!(rows(&c, "SELECT count(*) FROM entries e JOIN photos p ON p.id = e.child_id WHERE e.child_kind='photo' AND e.parent_kind='collection' AND p.path=?1", B), 1, "b is a loose photo");
        let _ = coll;
        c.transaction(|tx| inverse.apply(tx, &by())).unwrap();
        let s = c.transaction(|tx| tx.stack_snap("p1")).unwrap().expect("the stack is back");
        assert_eq!(s.files, vec!["a.cr3".to_string(), "b.cr3".to_string()], "with both members, in their order");
        assert_eq!(s.name.as_deref(), Some("One"), "and its name");
    }

    #[test]
    fn a_bigger_stack_keeps_its_other_members() {
        let c = with_stacks("remove-big");
        // c joins the stack
        let coll = c.transaction(|tx| tx.collection_row(COLL)).unwrap();
        c.transaction(|tx| {
            tx.restore_stacks(coll, &[StackSnap { uuid: "p1".into(), name: Some("One".into()), draft: false, files: vec!["a.cr3".into(), "b.cr3".into(), "c.cr3".into()] }], &[])
        })
        .unwrap();
        let inverse = c.transaction(|tx| remove(&["b.cr3"]).apply(tx, &by())).unwrap();
        let s = c.transaction(|tx| tx.stack_snap("p1")).unwrap().expect("still a stack");
        assert_eq!(s.files, vec!["a.cr3".to_string(), "c.cr3".to_string()]);
        c.transaction(|tx| inverse.apply(tx, &by())).unwrap();
        let s = c.transaction(|tx| tx.stack_snap("p1")).unwrap().unwrap();
        assert_eq!(s.files, vec!["a.cr3".to_string(), "b.cr3".to_string(), "c.cr3".to_string()]);
    }

    #[test]
    fn removing_what_is_not_there_changes_nothing_and_an_undo_refuses_when_the_name_is_taken() {
        let c = with_stacks("remove-none");
        let none = c.transaction(|tx| remove(&["nope.cr3"]).apply(tx, &by())).unwrap();
        assert!(none.is_empty(), "no such photo, no change");
        let inverse = c.transaction(|tx| remove(&["c.cr3"]).apply(tx, &by())).unwrap();
        // the same path is registered again by hand (an explicit import clears the exclusion first)
        c.transaction(|tx| {
            tx.tx.execute("DELETE FROM excluded WHERE path=?1", [C])?;
            tx.set_flag(&fl(C), 0, Actor::User, SeqId::next())?;
            Ok(())
        })
        .unwrap();
        let err = c.transaction(|tx| inverse.apply(tx, &by()));
        assert!(err.is_err(), "undo refuses when a photo of that name is there again");
    }

    #[test]
    fn a_removed_photo_is_not_already_imported_and_an_explicit_import_brings_it_back() {
        let c = with_stacks("remove-reimport");
        // the duplicate skip (#795) reads the remembered content keys
        c.transaction(|tx| {
            tx.tx.execute("INSERT INTO meta(key, value) VALUES(?1, 'k')", ["content_key:c:/shoot/c.cr3"])?;
            Ok(())
        })
        .unwrap();
        let inverse = c.transaction(|tx| remove(&["c.cr3"]).apply(tx, &by())).unwrap();
        assert_eq!(rows(&c, "SELECT count(*) FROM meta WHERE key=?1", "content_key:c:/shoot/c.cr3"), 0, "a removed photo's content key is forgotten: it does not count as imported");
        // an explicit import of the same file lands it again and clears the exclusion
        c.photo_add(&[(C.to_string(), 1_700_000_000)]).unwrap();
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", C), 1, "an explicit import brings it back");
        assert_eq!(rows(&c, "SELECT count(*) FROM excluded WHERE path=?1", C), 0, "and it is off the excluded list");
        let _ = inverse;
        // undo of a removal, when nothing came back, restores the key
        let c2 = with_stacks("remove-key-undo");
        c2.transaction(|tx| {
            tx.tx.execute("INSERT INTO meta(key, value) VALUES(?1, 'k')", ["content_key:c:/shoot/c.cr3"])?;
            Ok(())
        })
        .unwrap();
        let inv = c2.transaction(|tx| remove(&["c.cr3"]).apply(tx, &by())).unwrap();
        c2.transaction(|tx| inv.apply(tx, &by())).unwrap();
        assert_eq!(rows(&c2, "SELECT count(*) FROM meta WHERE key=?1", "content_key:c:/shoot/c.cr3"), 1, "undo restores it");
    }

    #[test]
    fn every_way_of_adding_a_photo_copes_with_an_excluded_one() {
        // the scan's stack writers get a file list that still names a removed photo: they leave it out and carry on (no error, no stale id)
        let c = with_stacks("remove-writers");
        c.transaction(|tx| remove(&["c.cr3"]).apply(tx, &by())).unwrap();
        c.add_draft_stacks(COLL, &[crate::NewDraftStack { name: None, files: vec!["c.cr3".into(), "d.cr3".into(), "e.cr3".into()] }]).unwrap();
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", C), 0, "the removed photo is not added by the stack writer");
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", "c:/shoot/d.cr3"), 1, "the others are");
        c.place_loose(COLL, &["c.cr3".to_string(), "f.cr3".to_string()]).unwrap();
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", C), 0);
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", "c:/shoot/f.cr3"), 1, "place_loose adds the others");
        // a flag written on the path (how a sidecar's pick reaches the catalog) does NOT bring it back; only an explicit creation does
        c.transaction(|tx| tx.set_flag(&fl(C), 1, Actor::User, SeqId::next())).unwrap();
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", C), 0, "a flag on it leaves it removed");
        // an HDR merge registering its new output clears the exclusion first, then flags/stacks it
        let coll = c.transaction(|tx| tx.collection_row(COLL)).unwrap();
        c.transaction(|tx| {
            tx.clear_exclusion(coll, "c.cr3")?;
            tx.set_flag(&fl(C), 1, Actor::User, SeqId::next())
        })
        .unwrap();
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", C), 1, "after clear_exclusion the file registers");
        assert_eq!(rows(&c, "SELECT count(*) FROM excluded WHERE path=?1", C), 0);
    }

    #[test]
    fn the_excluded_list_survives_a_restart() {
        let tag = "remove-restart";
        let c = with_stacks(tag);
        c.transaction(|tx| remove(&["c.cr3"]).apply(tx, &by())).unwrap();
        drop(c);
        let path = std::env::temp_dir().join(format!("storylight-ops-test-{tag}-{}", std::process::id())).join("catalog.slcat");
        let c = Catalog::open_at(&path, None).unwrap().0;
        assert_eq!(rows(&c, "SELECT count(*) FROM excluded WHERE path=?1", C), 1);
        c.transaction(|tx| tx.load_image(C, Some(1))).unwrap();
        assert_eq!(rows(&c, "SELECT count(*) FROM photos WHERE path=?1", C), 0, "still not re-added after a restart");
    }
}
