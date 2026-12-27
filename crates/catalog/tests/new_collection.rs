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
    let (cat, _) = Catalog::open_at(&tmp(name), None).unwrap();
    cat.collection_add(SRC, "Shoot", "import").unwrap();
    cat.replace_draft_stacks(SRC, &[NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3", "c.cr3"]) }]).unwrap();
    cat.set_flag(&storylight_ingest::location::File::parse(&format!("{SRC}/a.cr3")).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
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
    cat.set_flag(&storylight_ingest::location::File::parse(&format!("{DST}/a.cr3")).unwrap(), -1, Actor::User, SeqId::next()).unwrap();
    let r = cat.collection_adopt_files(SRC, DST, "Moved", &files(&["b.cr3", "a.cr3"]));
    assert!(r.is_err(), "a clash must fail the whole move");
    assert_eq!(cat.photo_flag_label(&format!("{SRC}/a.cr3")).unwrap().0, 1, "the source is untouched");
    assert_eq!(cat.stacks_of(SRC).unwrap()[0].files, files(&["a.cr3", "b.cr3", "c.cr3"]));
}

#[test]
fn a_scan_reads_only_kept_stacks_as_authoritative() {
    let (cat, _) = Catalog::open_at(&tmp("kept"), None).unwrap();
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
        tx.set_last_change(&storylight_catalog::ChangeKey::photo_text(&old), "flag", "m1")?;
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
        assert_eq!(tx.last_change(&storylight_catalog::ChangeKey::photo_text(&new), "flag")?.as_deref(), Some("m1"), "the conflict check follows the photo");
        assert_eq!(tx.last_change(&storylight_catalog::ChangeKey::photo_text(&old), "flag")?, None);
        Ok(())
    })
    .unwrap();
    let lib = cat.history_list("library", 10).unwrap();
    let (op, inverse) = (serde_json::to_string(&lib[0].op).unwrap(), serde_json::to_string(&lib[0].inverse).unwrap());
    assert!(op.contains(&new) && !op.contains(&old), "{op}");
    assert!(inverse.contains(&new) && !inverse.contains(&old), "{inverse}");
    assert_eq!(lib[0].prev[0].key.as_str(), new, "the entry's own record of what it touched follows the photo");
    assert_eq!(cat.history_list(&format!("image:{new}"), 10).unwrap().len(), 1, "Develop history moved scope");
    assert!(cat.history_list(&format!("image:{old}"), 10).unwrap().is_empty());
}

#[test]
fn adopting_does_not_restamp_the_edit_time_or_leave_a_stale_cover() {
    let cat = seeded("stamp");
    let old = format!("{SRC}/a.cr3");
    cat.transaction(|tx| tx.set_cover(SRC, Some(&old))).unwrap();
    let before = cat.photo_edited_at(&storylight_ingest::location::File::parse(&old).unwrap()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    cat.collection_adopt_files(SRC, DST, "Moved", &files(&["a.cr3"])).unwrap();
    let after = cat.photo_edited_at(&storylight_ingest::location::File::parse(&format!("{DST}/a.cr3")).unwrap()).unwrap();
    assert_eq!(before, after, "a move is not an edit: a pending sidecar change must still win its freshness check");
    assert_eq!(cat.transaction(|tx| tx.cover_of(SRC)).unwrap(), None, "the source's cover was a moved photo");
}

// ---- #486: what writers and undo do after a move ----

/// #486 (1): the background writers of a first-open scan (load_images, set_exif, set_stats, set_decode_error) must not
/// make a photo row again at the path a move just took the file from.
#[test]
fn a_scan_writer_does_not_recreate_a_row_for_a_file_a_move_took_away() {
    use storylight_catalog::{ExifRow, LoadedImage, StatsRow};
    let (cat, _) = Catalog::open_at(&tmp("scanrace"), None).unwrap();
    let root = std::env::temp_dir().join(format!("storylight-newcoll-race-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (src, dst) = (root.join("shoot"), root.join("moved"));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dst).unwrap();
    std::fs::write(src.join("a.cr3"), b"a").unwrap();
    std::fs::write(src.join("b.cr3"), b"b").unwrap();
    let (s, d) = (src.to_string_lossy().replace('\\', "/"), dst.to_string_lossy().replace('\\', "/"));
    cat.collection_add(&s, "Shoot", "registered").unwrap();
    let old = format!("{s}/a.cr3");
    cat.load_images(&[LoadedImage { path: old.clone(), captured_at: Some(1) }]).unwrap();
    assert!(cat.photo_exists(&storylight_ingest::location::File::parse(&old).unwrap()).unwrap());
    // the move: the file goes on disk, then the catalog re-keys the row
    std::fs::rename(src.join("a.cr3"), dst.join("a.cr3")).unwrap();
    cat.collection_adopt_files(&s, &d, "Moved", &files(&["a.cr3"])).unwrap();
    assert!(!cat.photo_exists(&storylight_ingest::location::File::parse(&old).unwrap()).unwrap() && cat.photo_exists(&storylight_ingest::location::File::parse(&format!("{d}/a.cr3")).unwrap()).unwrap());
    // the scan's writers arrive late, for the path the file was at
    cat.load_images(&[LoadedImage { path: old.clone(), captured_at: Some(2) }]).unwrap();
    assert!(!cat.photo_exists(&storylight_ingest::location::File::parse(&old).unwrap()).unwrap(), "load_images made the row again");
    cat.set_exif_rows(&[ExifRow { path: old.clone(), model: Some("R5".into()), exif_json: Some("{}".into()), captured_at: Some(3), width: Some(1), height: Some(1) }]).unwrap();
    assert!(!cat.photo_exists(&storylight_ingest::location::File::parse(&old).unwrap()).unwrap(), "set_exif made the row again");
    cat.set_stats_rows(&[StatsRow { path: old.clone(), stats_json: "{}".into() }]).unwrap();
    assert!(!cat.photo_exists(&storylight_ingest::location::File::parse(&old).unwrap()).unwrap(), "set_stats made the row again");
    cat.set_decode_error(&old, "bad").unwrap();
    assert!(!cat.photo_exists(&storylight_ingest::location::File::parse(&old).unwrap()).unwrap(), "set_decode_error made the row again");
    // a file that is there still gets its row, and a path in a folder that is not there keeps the old behaviour
    cat.load_images(&[LoadedImage { path: format!("{s}/b.cr3"), captured_at: Some(2) }]).unwrap();
    assert!(cat.photo_exists(&storylight_ingest::location::File::parse(&format!("{s}/b.cr3")).unwrap()).unwrap(), "a file that is there gets its row");
    let _ = std::fs::remove_dir_all(&root);
}

/// #486 (7): a cover undo that would point a collection at a photo of another collection is a Conflict, and a move that
/// clears the source's cover says so (a Cover fact), so the Home tile repaints.
#[test]
fn a_cover_cannot_point_at_a_photo_of_another_collection_and_a_move_that_clears_one_says_so() {
    use storylight_catalog::ops::By;
    use storylight_catalog::{Conflict, Fact, Op};
    let cat = seeded("cover");
    let by = By { actor: Actor::User, seq: SeqId::next() };
    let apply = |op: &Op| cat.transaction(|tx| op.apply_recorded(tx, &by));
    // a cover in the collection is fine
    apply(&Op::SetCover { collection: SRC.into(), cover: Some(format!("{SRC}/a.cr3")) }).unwrap();
    // the undo of a later cover change whose "before" was a.cr3, after a.cr3 moved out: it names a photo of DST
    let e = apply(&Op::SetCover { collection: SRC.into(), cover: Some(format!("{DST}/a.cr3")) }).unwrap_err();
    assert!(e.downcast_ref::<Conflict>().is_some(), "a cover in another collection must be a Conflict, got {e:#}");
    // a move of the cover photo clears the cover and publishes that
    let go = Op::MoveFiles { from: SRC.into(), to: DST.into(), files: files(&["a.cr3"]), to_name: Some("Moved".into()), hide_from: false, guard: vec![], hidden: vec![], arrange: None };
    let facts = cat
        .transaction(|tx| {
            let (fwd, back) = go.apply_recorded(tx, &by)?;
            fwd.facts(&back, tx)
        })
        .unwrap();
    assert!(
        facts.iter().any(|f| matches!(f, Fact::Cover { collection, cover } if collection.eq_ignore_ascii_case(SRC) && cover.is_none())),
        "the cleared cover is announced: {facts:?}"
    );
    assert!(cat.transaction(|tx| tx.cover_of(SRC)).unwrap().is_none());
}

/// #486 (10), a measurement, not a check: how long a 1,000-photo move holds the writer when the library history is full (500 steps,
/// one of them a bulk pick naming all 1,000 photos).
#[test]
#[ignore = "measurement"]
fn measure_a_thousand_frame_move() {
    let (cat, _) = Catalog::open_at(&tmp("measure1000"), None).unwrap();
    cat.collection_add(SRC, "Shoot", "import").unwrap();
    let names: Vec<String> = (0..1000).map(|i| format!("img_{i:04}.cr3")).collect();
    let path = |n: &str| format!("{SRC}/{n}");
    cat.transaction(|tx| {
        for n in &names {
            tx.set_flag(&storylight_ingest::location::File::parse(&path(n)).unwrap(), 1, Actor::User, SeqId::next())?;
        }
        let all = |on: i32| names.iter().map(|n| format!(r#"{{"op":"set_flag","path":"{}","flag":{on}}}"#, path(n))).collect::<Vec<_>>().join(",");
        tx.history_push(&NewHistory {
            scope: "library".into(),
            msg_id: "bulk".into(),
            topic: "photo.flag.set".into(),
            actor: "user".into(),
            label: "Pick 1000".into(),
            op: format!(r#"{{"op":"batch","ops":[{}]}}"#, all(1)),
            inverse: format!(r#"{{"op":"batch","ops":[{}]}}"#, all(0)),
            prev: "[]".into(),
        })?;
        for i in 0..499 {
            let n = &names[i];
            tx.history_push(&NewHistory {
                scope: "library".into(),
                msg_id: format!("m{i}"),
                topic: "photo.flag.set".into(),
                actor: "user".into(),
                label: "Pick".into(),
                op: format!(r#"{{"op":"set_flag","path":"{}","flag":1}}"#, path(n)),
                inverse: format!(r#"{{"op":"set_flag","path":"{}","flag":0}}"#, path(n)),
                prev: "[]".into(),
            })?;
        }
        Ok(())
    })
    .unwrap();
    let bytes: usize = cat.history_list("library", 1000).unwrap().len();
    let t = std::time::Instant::now();
    cat.collection_adopt_files(SRC, DST, "Moved", &names).unwrap();
    eprintln!("MEASURE 1000-frame adopt: {:?} with {bytes} library steps", t.elapsed());
}

/// #486: a moved photo's sidecar is written again from the catalog at its new place: its row (and its edit) are marked dirty, and
/// the edit stamp a move must not change stays as it was.
#[test]
fn a_moved_photo_is_marked_for_its_sidecar_at_the_new_place() {
    let cat = seeded("dirty");
    let (old, new) = (format!("{SRC}/a.cr3"), format!("{DST}/a.cr3"));
    let (_, stamps) = cat.sidecar_state(&old).unwrap();
    cat.sidecar_mark_clean(&old, &stamps).unwrap();
    assert!(cat.sidecar_dirty().unwrap().is_empty(), "clean before the move");
    let before = cat.photo_edited_at(&storylight_ingest::location::File::parse(&old).unwrap()).unwrap();
    cat.collection_adopt_files(SRC, DST, "Moved", &files(&["a.cr3"])).unwrap();
    let dirty = cat.sidecar_dirty().unwrap();
    assert!(dirty.iter().any(|p| p.eq_ignore_ascii_case(&new)) && !dirty.iter().any(|p| p.eq_ignore_ascii_case(&old)), "{dirty:?}");
    assert_eq!(cat.photo_edited_at(&storylight_ingest::location::File::parse(&new).unwrap()).unwrap(), before, "a move is not an edit");
}

/// #1174: a single photo's own name (a `names` row under `<folder>|*<file>`) moves with it, with its conflict mark and the step that gave it, so it still undoes.
#[test]
fn adopting_carries_a_photos_own_name() {
    let cat = seeded("ownname");
    let (old, new) = (format!("{SRC}|*a.cr3"), format!("{DST}|*a.cr3"));
    cat.set_name("grouping", &old, Some("Monarch")).unwrap();
    let step = |name: &str| format!(r#"{{"op":"set_name","scope":"grouping","key":"{old}","name":{name},"stack":null}}"#);
    cat.transaction(|tx| {
        tx.set_last_change(&storylight_catalog::ChangeKey::name(&old), "name", "m1")?;
        tx.history_push(&NewHistory {
            scope: "library".into(),
            msg_id: "m1".into(),
            topic: "stack.name.set".into(),
            actor: "user".into(),
            label: "Rename".into(),
            op: step("\"Monarch\""),
            inverse: step("null"),
            prev: format!(r#"[{{"key":"name:{old}","field":"name","msg":null}}]"#),
        })?;
        Ok(())
    })
    .unwrap();

    cat.collection_adopt_files(SRC, DST, "Moved", &files(&["a.cr3"])).unwrap();

    let names = cat.names("grouping").unwrap();
    assert_eq!(names.get(&new).map(String::as_str), Some("Monarch"), "{names:?}");
    assert!(!names.contains_key(&old), "{names:?}");
    cat.transaction(|tx| {
        assert_eq!(tx.last_change(&storylight_catalog::ChangeKey::name(&new), "name")?.as_deref(), Some("m1"));
        Ok(())
    })
    .unwrap();
    let lib = cat.history_list("library", 10).unwrap();
    let kept = format!("{} {}", serde_json::to_string(&lib[0].op).unwrap(), serde_json::to_string(&lib[0].inverse).unwrap());
    assert!(kept.matches(&new).count() == 2 && !kept.contains(&old), "{kept}");
    assert_eq!(lib[0].prev[0].key.as_str(), format!("name:{new}"));
}
