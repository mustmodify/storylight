//! "New collection from N photos" moves files between folders, so everything
//! the catalog keyed by their path has to move with them, in one transaction;
//! and the source's stored draft stacks must survive being read back for a scan.

use storylight_catalog::{Actor, Catalog, NewDraftStack, NewHistory, SeqId};

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-newcoll-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("catalog.slcat")
}

fn files(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

const SRC: &str = "e:/photography/shoot";
const DST: &str = "e:/photography/2026/moved";

fn seeded(name: &str) -> Catalog {
    let (cat, _) = Catalog::open_at(&tmp(name), None, None).unwrap();
    cat.collection_add(SRC, "Shoot", "import").unwrap();
    cat.replace_draft_stacks(SRC, &[NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3", "c.cr3"]) }]).unwrap();
    cat.set_flag(&format!("{SRC}/a.cr3"), 1, Actor::User, SeqId::next()).unwrap();
    cat.develop_set(&format!("{SRC}/a.cr3"), r#"{"exposure":0.5}"#).unwrap();
    cat.record_recent("photo", &format!("{SRC}/a.cr3"), 20).unwrap();
    cat
}

#[test]
fn adopting_files_carries_their_flags_edits_and_recents() {
    let cat = seeded("carry");
    cat.collection_adopt_files(SRC, DST, "Moved", &files(&["a.cr3", "b.cr3"])).unwrap();

    assert_eq!(cat.photo_flag_label(&format!("{DST}/a.cr3")).unwrap().0, 1, "the pick moved with the photo");
    assert_eq!(cat.photo_flag_label(&format!("{SRC}/a.cr3")).unwrap().0, 0, "...and is gone from the old path");
    let (json, _) = cat.develop_get(&format!("{DST}/a.cr3")).unwrap().expect("the edit moved");
    assert!(json.contains("0.5"));
    assert!(cat.develop_get(&format!("{SRC}/a.cr3")).unwrap().is_none(), "no edit left under the old path");
    let recents = cat.recents("photo", 10).unwrap();
    assert!(recents.contains(&format!("{DST}/a.cr3")), "{recents:?}");
    assert!(!recents.contains(&format!("{SRC}/a.cr3")), "{recents:?}");
}

#[test]
fn adopting_files_leaves_the_rest_of_the_source_and_groups_the_new_folder_fresh() {
    let cat = seeded("rest");
    cat.collection_adopt_files(SRC, DST, "Moved", &files(&["a.cr3", "b.cr3"])).unwrap();

    let stacks = cat.stacks_of(SRC).unwrap();
    assert_eq!(stacks.len(), 1);
    assert_eq!(stacks[0].files, files(&["c.cr3"]), "the moved frames left the source's stack");
    assert!(cat.entered_files(DST).unwrap().is_empty(), "the new folder is ungrouped, so it is clustered on open");
    assert!(cat.entered_files(SRC).unwrap().contains("c.cr3"));
}

#[test]
fn adopting_is_all_or_nothing() {
    let cat = seeded("atomic");
    // The destination already has a photo row under a moved name.
    cat.set_flag(&format!("{DST}/a.cr3"), -1, Actor::User, SeqId::next()).unwrap();
    let r = cat.collection_adopt_files(SRC, DST, "Moved", &files(&["b.cr3", "a.cr3"]));
    assert!(r.is_err(), "a clash must fail the whole move");
    assert_eq!(cat.photo_flag_label(&format!("{SRC}/a.cr3")).unwrap().0, 1, "the source is untouched");
    assert_eq!(cat.stacks_of(SRC).unwrap()[0].files, files(&["a.cr3", "b.cr3", "c.cr3"]));
}

#[test]
fn a_scan_reads_only_kept_stacks_as_authoritative() {
    let (cat, _) = Catalog::open_at(&tmp("kept"), None, None).unwrap();
    cat.collection_add(SRC, "Shoot", "import").unwrap();
    cat.replace_draft_stacks(SRC, &[NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3"]) }]).unwrap();
    cat.stack_create(SRC, &files(&["c.cr3", "d.cr3"]), Some("Kept")).unwrap();

    let kept = cat.kept_stacks_for(SRC).unwrap();
    assert_eq!(kept.len(), 1, "drafts are the clustering's suggestion, not stored state to re-apply");
    assert_eq!(kept[0].files, files(&["c.cr3", "d.cr3"]));
}

#[test]
fn adopting_rekeys_the_undo_bookkeeping() {
    let cat = seeded("undo");
    let old = format!("{SRC}/a.cr3");
    let new = format!("{DST}/a.cr3");
    cat.transaction(|tx| {
        tx.set_last_change(&old, "flag", "m1")?;
        tx.history_push(&NewHistory {
            scope: "library".into(),
            msg_id: "m1".into(),
            topic: "photo.flag.set".into(),
            actor: "user".into(),
            label: "Pick".into(),
            op: format!(r#"{{"op":"set_flag","path":"{old}","flag":1}}"#),
            inverse: format!(r#"{{"op":"set_flag","path":"{old}","flag":0}}"#),
            prev: format!(r#"[{{"key":"{old}","field":"flag","msg":null}}]"#),
        })?;
        tx.history_push(&NewHistory {
            scope: format!("image:{old}"),
            msg_id: "m2".into(),
            topic: "develop.set".into(),
            actor: "user".into(),
            label: "Exposure".into(),
            op: r#"{"op":"batch","ops":[]}"#.into(),
            inverse: r#"{"op":"batch","ops":[]}"#.into(),
            prev: "[]".into(),
        })?;
        Ok(())
    })
    .unwrap();

    cat.collection_adopt_files(SRC, DST, "Moved", &files(&["a.cr3"])).unwrap();

    cat.transaction(|tx| {
        assert_eq!(tx.last_change(&new, "flag")?.as_deref(), Some("m1"), "the conflict check follows the photo");
        assert_eq!(tx.last_change(&old, "flag")?, None);
        Ok(())
    })
    .unwrap();
    let lib = cat.history_list("library", 10).unwrap();
    let (op, inverse) = (serde_json::to_string(&lib[0].op).unwrap(), serde_json::to_string(&lib[0].inverse).unwrap());
    assert!(op.contains(&new) && !op.contains(&old), "{op}");
    assert!(inverse.contains(&new) && !inverse.contains(&old), "{inverse}");
    assert_eq!(lib[0].prev[0].key, new, "the entry's own record of what it touched follows the photo");
    assert_eq!(cat.history_list(&format!("image:{new}"), 10).unwrap().len(), 1, "Develop history moved scope");
    assert!(cat.history_list(&format!("image:{old}"), 10).unwrap().is_empty());
}

#[test]
fn adopting_does_not_restamp_the_edit_time_or_leave_a_stale_cover() {
    let cat = seeded("stamp");
    let old = format!("{SRC}/a.cr3");
    cat.transaction(|tx| tx.set_cover(SRC, Some(&old))).unwrap();
    let before = cat.photo_edited_at(&old).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    cat.collection_adopt_files(SRC, DST, "Moved", &files(&["a.cr3"])).unwrap();
    let after = cat.photo_edited_at(&format!("{DST}/a.cr3")).unwrap();
    assert_eq!(before, after, "a move is not an edit: a pending sidecar change must still win its freshness check");
    assert_eq!(cat.transaction(|tx| tx.cover_of(SRC)).unwrap(), None, "the source's cover was a moved photo");
}
