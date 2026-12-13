//! `ingest.card.delete.run`: permanently remove a group's frames from the card (#1048 step 6, Tech Lead 4331 (e)).
//!
//! It is a row, not an import exemption, because it deletes photos: `Effects` says it writes the photo files, it is the person's alone (`mcp: None`, so `command_run`
//! refuses it, and a request that names the assistant as its actor is refused here too), and it can't be undone (a card has no Recycle Bin: the page's confirmation
//! says so). It runs OFF the command lane, on its own thread, because it reads every card file and its copy.
//!
//! It refuses unless a verified import of this event exists, and then removes only the frames that are on a card and have an identical copy in the imported folder,
//! reporting the rest. The record's content hash is not compared: it is a hash of the card's filenames, so it changes once any frame has been deleted, which would make
//! a partial delete impossible to finish; the per-file check (size and blake3, in `storylight_ingest`) is the real guard. A path that is not under a card's `DCIM`
//! is reported in `not_on_card` and never touched, so a library file cannot be deleted by this row.
//!
//! `partial` (#132) is for an import that is not verified as a whole, because one file failed to copy or its verify never finished: only then is an unverified record
//! let through, and the per-file check is what decides, so a card file with no identical copy stays. It is the caller's explicit word (a confirmation that named the
//! count); without it an unverified import is refused as always. `dry_run` (the handler `ingest_delete_preview`) counts what a delete would do and does nothing.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use storylight_catalog::Catalog;
use storylight_ingest as ing;

use crate::commands::{Ctx, Run};

pub const ID: &str = "ingest.card.delete.run";

/// What a delete from the card needs, worked out from the import's record before anything on a card is touched.
pub struct Prepared {
    pub dest: PathBuf,
    /// For an import that renamed its copies: the name each card file's copy carries.
    pub names: Option<Vec<String>>,
    pub volume_id: String,
}

/// Whether an import record lets a delete from the card begin: a verified one always; an unverified one only for a `partial` delete.
pub fn delete_gate(verified: bool, partial: bool) -> Result<(), String> {
    if verified || partial {
        Ok(())
    } else {
        Err("Import was not verified — refusing to delete the originals.".into())
    }
}

/// The refusals that need only the catalog: no record of this event, an unverified import, a missing imported folder.
pub fn prepare(cat: &Catalog, key: &str, shots: &[ing::Shot], partial: bool) -> Result<Prepared, String> {
    let rec = cat.import_get(key).map_err(|e| e.to_string())?.ok_or("This event has not been imported yet.")?;
    delete_gate(rec.verified, partial)?;
    let dest = PathBuf::from(&rec.destination);
    if !dest.is_dir() {
        return Err(format!("Imported folder is missing: {}. Refusing to delete the originals.", rec.destination));
    }
    // An import that renamed its copies is matched through its record: each card file's copy carries the name the record gave it.
    let names: Option<Vec<String>> = cat
        .import_rename_get(key)
        .map_err(|e| e.to_string())?
        .map(|rn| shots.iter().map(|s| rn.names.get(&ing::card_key(s)).cloned().unwrap_or_else(|| s.filename.clone())).collect());
    Ok(Prepared { dest, names, volume_id: key.split('|').next().unwrap_or_default().to_string() })
}

/// The pass over the card: the card must be attached and the imported folder must not be on its drive, then every card file is checked against its copy (and removed,
/// unless `dry_run`). `card` is the card's `DCIM` (found by the volume id), `same_drive` says whether a folder is on the card's drive.
pub fn pass(
    card: Option<PathBuf>,
    same_drive: &dyn Fn(&Path, &[PathBuf]) -> bool,
    p: &Prepared,
    shots: &[ing::Shot],
    dry_run: bool,
    progress: impl FnMut(usize),
) -> Result<ing::CardDelete, String> {
    let Some(card) = card else {
        return Err("The card this event came from is not attached. Insert it and rescan.".into());
    };
    let roots = vec![card];
    if same_drive(&p.dest, &roots) {
        return Err(format!("The imported folder {} is on the same drive as the card. A copy on the card is not a copy; refusing to delete.", p.dest.display()));
    }
    let r = if dry_run {
        ing::plan_delete_from_card_progress(shots, p.names.as_deref(), &p.dest, &roots, progress)
    } else {
        ing::delete_verified_from_card_progress(shots, p.names.as_deref(), &p.dest, &roots, progress)
    };
    match r.refused.clone() {
        Some(why) => Err(why),
        None => Ok(r),
    }
}

/// The whole delete (or, for `dry_run`, the check), as a task the Tasks panel shows. A refusal, or a delete that did not do what it was asked, ends the task as that and
/// never as "done" (#487 5). Progress is per card file, not 0/N for the whole run. Not while this group is still copying: the record may be about to change.
pub async fn task(cat: &Catalog, key: String, shots: Vec<ing::Shot>, partial: bool, dry_run: bool) -> Result<ing::CardDelete, String> {
    let Some(_running) = crate::ingest_cmds::ImportingKey::take(&key) else {
        return Err("This event is still importing, or its photos are still being checked for deletion.".into());
    };
    let prepared = prepare(cat, &key, &shots, partial)?;
    let total = shots.len();
    // The probing (a lookup of every lettered drive, a canonicalize) runs inside the task, off the async workers; a refusal comes back as `refused`.
    crate::tasks::run_job_task_noting(
        crate::tasks::Spec {
            kind: if dry_run { "check-card-delete" } else { "delete-from-card" },
            label: if dry_run { "Checking which photos can be deleted from the card" } else { "Checking copies, then deleting from the card" }.to_string(),
            resource: crate::tasks::Resource::Io,
            class: crate::tasks::Class::Action,
            total,
            writes_disk: false,
        },
        move |task| {
            // The card this event was imported from, found by the volume id in its key. If it is not attached (or a different card is), there is nothing to delete.
            let progress = |n| crate::tasks::progress(task, n);
            pass(ing::card_dcim_for_volume(&prepared.volume_id), &ing::on_card_volume, &prepared, &shots, dry_run, progress).map_err(|why| anyhow::anyhow!(why))
        },
        move |r| if dry_run { plan_note(r) } else { delete_note(r) },
    )
    .await
}

/// What a finished check says (the plan, nothing deleted): how many would go and how many would stay.
pub fn plan_note(r: &ing::CardDelete) -> String {
    let kept = r.missing.len() + r.unreadable.len() + r.not_on_card.len();
    format!("{} on the card have an identical copy, {} would stay", r.deleted, kept)
}

/// What a finished delete-from-card task says, in numbers: the Tasks panel shows it instead of a bare "done".
pub fn delete_note(r: &ing::CardDelete) -> String {
    let mut s = format!("{} deleted from the card", r.deleted);
    for (n, what) in [
        (r.missing.len(), "kept for want of an identical copy"),
        (r.unreadable.len(), "kept because they could not be read"),
        (r.failed.len(), "had a copy but could not be removed"),
        (r.not_on_card.len(), "not on the card"),
    ] {
        if n > 0 {
            s.push_str(&format!(", {n} {what}"));
        }
    }
    s
}

/// `ingest.card.delete.run { key, shots, partial? }`: the report of what was deleted and what stayed. Runs on its own thread (off the lane), so waiting for the task here holds
/// no other command and neither UI thread; the page asks with a long give-up, because a full card takes minutes.
pub fn run(c: &Ctx) -> Result<Run, String> {
    if super::actor_of(&c.msg.payload) == storylight_catalog::Actor::Assistant {
        return Err("Deleting from a card is the person's own action; an agent cannot run it.".into());
    }
    let key = c.msg.payload.get("key").and_then(Value::as_str).ok_or("key is required: the event")?.to_string();
    let shots: Vec<ing::Shot> = serde_json::from_value(c.msg.payload.get("shots").cloned().ok_or("shots is required: the card files")?).map_err(|e| format!("shots: {e}"))?;
    let partial = c.msg.payload.get("partial").and_then(Value::as_bool).unwrap_or(false);
    let report = tauri::async_runtime::block_on(task(c.cat, key, shots, partial, false))?;
    Ok(Run::Done(json!(report)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-carddel-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn shot(path: &Path) -> ing::Shot {
        ing::Shot { path: path.to_string_lossy().into_owned(), filename: path.file_name().unwrap().to_string_lossy().into_owned(), captured: "2026-12-14 10:00:00".into(), epoch: 1, size: 4, is_raw: true }
    }

    fn record(dest: &Path, verified: bool) -> ing::ImportRecord {
        ing::ImportRecord { destination: dest.to_string_lossy().into_owned(), imported_at: "2026-12-14 10:00:00".into(), file_count: 1, verified, content_hash: "h".into(), copies: vec![] }
    }

    const KEY: &str = "vol1|IMG_0001.CR3|1";

    /// #132: a verified import lets a delete from the card begin; an unverified one only for a partial delete (the caller's explicit word, after a confirmation that
    /// named the count), and the per-file check then keeps every card file with no identical copy.
    #[test]
    fn an_unverified_import_is_refused_unless_the_delete_is_partial() {
        assert!(delete_gate(true, false).is_ok());
        assert!(delete_gate(true, true).is_ok());
        assert!(delete_gate(false, false).unwrap_err().contains("not verified"), "refused as always");
        assert!(delete_gate(false, true).is_ok(), "a partial delete is let through; the per-file check decides");
    }

    #[test]
    fn the_catalog_refusals_come_before_anything_on_the_card_is_touched() {
        let dir = scratch("prepare");
        let lib = dir.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        let cat = Catalog::open_at(&dir.join("c.slcat"), None).unwrap().0;
        assert!(prepare(&cat, KEY, &[], false).err().unwrap().contains("not been imported"), "no record: refused");
        cat.import_put(KEY, &record(&lib, false)).unwrap();
        assert!(prepare(&cat, KEY, &[], false).err().unwrap().contains("not verified"), "an unverified import is refused");
        assert!(prepare(&cat, KEY, &[], true).is_ok(), "...unless the person said partial");
        cat.import_put(KEY, &record(&lib, true)).unwrap();
        assert!(prepare(&cat, KEY, &[], false).is_ok(), "a verified one passes");
        cat.import_put(KEY, &record(&dir.join("gone"), true)).unwrap();
        assert!(prepare(&cat, KEY, &[], false).err().unwrap().contains("missing"), "a missing imported folder is refused");
        std::fs::remove_dir_all(dir).ok();
    }

    /// The card's files go only when an identical copy is in the imported folder; one with no copy stays, and a path that is not on the card (a library file) is never
    /// touched.
    #[test]
    fn only_a_card_file_with_an_identical_copy_is_deleted_and_never_a_library_file() {
        let dir = scratch("pass");
        let (card, lib) = (dir.join("card").join("DCIM").join("100CANON"), dir.join("lib"));
        std::fs::create_dir_all(&card).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        let (copied, alone, other) = (card.join("IMG_0001.CR3"), card.join("IMG_0002.CR3"), lib.join("IMG_0099.CR3"));
        std::fs::write(&copied, b"aaaa").unwrap();
        std::fs::write(lib.join("IMG_0001.CR3"), b"aaaa").unwrap();
        std::fs::write(&alone, b"bbbb").unwrap();
        std::fs::write(&other, b"cccc").unwrap();
        let shots = [shot(&copied), shot(&alone), shot(&other)];
        let p = Prepared { dest: lib.clone(), names: None, volume_id: "vol1".into() };
        let dcim = dir.join("card").join("DCIM");
        // a dry run changes nothing
        let plan = pass(Some(dcim.clone()), &|_, _| false, &p, &shots, true, |_| {}).unwrap();
        assert_eq!(plan.deleted, 1);
        assert!(copied.exists(), "a plan deletes nothing");
        // the person's delete
        let r = pass(Some(dcim.clone()), &|_, _| false, &p, &shots, false, |_| {}).unwrap();
        assert_eq!(r.deleted, 1, "{r:?}");
        assert!(!copied.exists(), "the card file with an identical copy is gone");
        assert!(alone.exists() && r.missing == vec!["IMG_0002.CR3".to_string()], "a file with no copy stays: {r:?}");
        assert!(other.exists() && r.not_on_card == vec!["IMG_0099.CR3".to_string()], "a path outside the card is refused and never touched: {r:?}");
        assert!(lib.join("IMG_0001.CR3").exists(), "the library's copy is never touched");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn no_card_or_a_folder_on_the_cards_drive_is_refused_and_nothing_is_deleted() {
        let dir = scratch("refuse");
        let (card, lib) = (dir.join("card").join("DCIM"), dir.join("lib"));
        std::fs::create_dir_all(&card).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        let f = card.join("IMG_0001.CR3");
        std::fs::write(&f, b"aaaa").unwrap();
        std::fs::write(lib.join("IMG_0001.CR3"), b"aaaa").unwrap();
        let p = Prepared { dest: lib, names: None, volume_id: "vol1".into() };
        assert!(pass(None, &|_, _| false, &p, &[shot(&f)], false, |_| {}).err().unwrap().contains("not attached"));
        assert!(pass(Some(card.clone()), &|_, _| true, &p, &[shot(&f)], false, |_| {}).err().unwrap().contains("same drive"));
        // the real check: a temp folder is on the same drive as a temp card
        assert!(pass(Some(card), &ing::on_card_volume, &p, &[shot(&f)], false, |_| {}).is_err(), "the real drive check refuses a copy on the card's own drive");
        assert!(f.exists(), "nothing was deleted");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_plan_note_says_how_many_would_go_and_how_many_would_stay() {
        let r = ing::CardDelete { deleted: 5, missing: vec!["a".into()], unreadable: vec![ing::UnreadableFile { filename: "b".into(), why: "locked".into() }], not_on_card: vec!["c".into()], ..Default::default() };
        assert_eq!(plan_note(&r), "5 on the card have an identical copy, 3 would stay");
    }

    /// The row is the person's alone: not offered over MCP, writes the photo files, cannot be undone, runs off the lane; and the old Tauri handler is gone.
    #[test]
    fn the_row_is_the_persons_alone_and_runs_off_the_lane() {
        let spec = crate::commands::find(ID).expect("the row exists");
        assert_eq!(spec.id, ID);
        assert!(spec.mcp.is_none(), "an agent is never offered the card delete");
        assert!(spec.effects.writes.contains(&crate::commands::Store::PhotoFiles) && spec.effects.undo == crate::commands::Undo::Not, "it writes photo files and cannot be undone");
        assert!(crate::commands::list::OFF_LANE.contains(&ID), "it reads every card file: off the lane");
        assert!(!crate::commands::handlers::HANDLERS.iter().any(|(n, _)| *n == "ingest_delete_from_card"), "one path: the Tauri handler is gone");
    }

    /// Through `run()`, past every refusal that needs only the catalog: a verified record, an existing folder, and a volume no drive has. It exercises the task, the wait
    /// on it and the way back to the caller (the part no other test runs): the answer is the card's own refusal, and nothing was touched.
    #[test]
    fn run_goes_through_the_task_and_answers_that_the_card_is_not_attached() {
        let dir = scratch("run");
        let lib = dir.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        let cat = Catalog::open_at(&dir.join("c.slcat"), None).unwrap().0;
        let key = "no-such-volume-zz-7f3a|IMG_0001.CR3|1";
        cat.import_put(key, &record(&lib, true)).unwrap();
        let bus = storylight_bus::bus();
        let msg = storylight_bus::Message::backend(ID, json!({ "key": key, "shots": [] }));
        let e = run(&Ctx { cat: &cat, msg: &msg, bus }).err().expect("a refusal");
        assert!(e.contains("The card this event came from is not attached"), "{e}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_request_naming_the_assistant_is_refused_before_anything_is_read() {
        let dir = scratch("actor");
        let cat = Catalog::open_at(&dir.join("c.slcat"), None).unwrap().0;
        let bus = storylight_bus::bus();
        let msg = storylight_bus::Message::backend(ID, json!({ "key": KEY, "shots": [], "actor": "assistant" }));
        let e = run(&Ctx { cat: &cat, msg: &msg, bus: &bus }).err().unwrap();
        assert!(e.contains("person's own"), "{e}");
        let msg = storylight_bus::Message::backend(ID, json!({ "shots": [] }));
        assert!(run(&Ctx { cat: &cat, msg: &msg, bus: &bus }).err().unwrap().contains("key is required"));
        std::fs::remove_dir_all(dir).ok();
    }
}
