//! Catalog accessor tests against a fresh catalog in a scratch folder.

use std::path::PathBuf;

use storylight_catalog::Catalog;
use storylight_ingest as ing;

fn scratch_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "storylight-catalog-test-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn open_fresh(dir: &PathBuf) -> Catalog {
    let (cat, recovery) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
    assert!(recovery.is_none());
    cat
}

#[test]
fn accessors_round_trip() {
    let dir = scratch_dir("accessors");
    let cat = open_fresh(&dir);
    // A concert collection with one stack, "Finale", of two photos.
    cat.collection_add(r"E:\Photography\2026\Concert", "Concert", "import").unwrap();
    cat.stack_create(r"E:\Photography\2026\Concert", &["IMG_0042.CR3".into(), "IMG_0043.CR3".into()], Some("Finale")).unwrap();
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photography\2026\Concert\IMG_0042.CR3").unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();

    // set_flag UPSERT + clear.
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photography\2026\Concert\IMG_0060.CR3").unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    let flags = cat.flags_under(r"e:/photography/2026/concert").unwrap();
    assert_eq!(flags[r"e:/photography/2026/concert/img_0060.cr3"], 1);
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photography\2026\Concert\IMG_0060.CR3").unwrap(), 0, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    assert!(!cat
        .flags_under(r"e:/photography/2026/concert")
        .unwrap()
        .contains_key(r"e:/photography/2026/concert/img_0060.cr3"));

    // Stack create detaches from existing stacks; rename-by-member writes through.
    cat.stack_create(
        r"E:\Photography\2026\Concert",
        &["IMG_0043.CR3".into(), "IMG_0070.CR3".into()],
        None,
    )
    .unwrap();
    let stacks = cat.stacks_for(r"e:/photography/2026/concert").unwrap();
    assert_eq!(stacks.len(), 2);
    assert_eq!(stacks[0].files, vec!["IMG_0042.CR3".to_string()], "0043 detached from Finale");
    cat.stack_set_name_by_member(r"E:\Photography\2026\Concert", "IMG_0070.CR3", Some("Encore"))
        .unwrap();
    assert_eq!(
        cat.stacks_for(r"e:/photography/2026/concert").unwrap()[1].name.as_deref(),
        Some("Encore")
    );

    // Dissolve by member.
    cat.stack_dissolve_containing(r"E:\Photography\2026\Concert", &["IMG_0070.CR3".into()])
        .unwrap();
    assert_eq!(cat.stacks_for(r"e:/photography/2026/concert").unwrap().len(), 1);

    // Recents cap + ordering.
    for i in 0..25 {
        cat.record_recent("collection", &format!(r"E:\c{i}"), 20).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let r = cat.recents("collection", 50).unwrap();
    assert_eq!(r.len(), 20);
    assert_eq!(r[0], "e:/c24");

    // Develop edits + the unified sidecar dirty queue (the set_flag calls
    // above already dirtied img_0060).
    cat.develop_set(r"E:\Photography\2026\Concert\IMG_0042.CR3", r#"{"exposure":0.5}"#)
        .unwrap();
    let (json, ver) = cat
        .develop_get(r"e:/photography/2026/concert/img_0042.cr3") // NOCASE lookup
        .unwrap()
        .unwrap();
    assert_eq!(ver, 1);
    assert!(json.contains("0.5"));
    let dirty = cat.sidecar_dirty().unwrap();
    assert!(dirty.iter().any(|p| p.to_lowercase().contains("img_0042")));
    assert!(dirty.iter().any(|p| p.to_lowercase().contains("img_0060")));
    for p in &dirty {
        let (_, stamps) = cat.sidecar_state(p).unwrap();
        cat.sidecar_mark_clean(p, &stamps).unwrap();
    }
    assert!(cat.sidecar_dirty().unwrap().is_empty());
    // The gathered sidecar state joins flag and edit.
    let (s, _) = cat.sidecar_state(r"E:\Photography\2026\Concert\IMG_0042.CR3").unwrap();
    assert_eq!(s.flag, 1);
    assert!(s.params_json.unwrap().contains("0.5"));

    // Flag + label for the sidecar writer (label unset → None).
    let (flag, label) = cat
        .photo_flag_label(r"E:\Photography\2026\Concert\IMG_0042.CR3")
        .unwrap();
    assert_eq!(flag, 1);
    assert_eq!(label, None);

    // A backup lands in catalog-backups\.
    let made = cat.backup(storylight_catalog::backup::Why::Exit).unwrap();
    assert!(made.exists() && made.starts_with(dir.join("catalog-backups")), "{made:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// #385, #88: a backup that fails leaves the earlier ones as they were.
#[test]
fn a_failed_backup_keeps_every_earlier_one() {
    use storylight_catalog::backup::Why;
    let dir = scratch_dir("backup-keeps");
    let cat = open_fresh(&dir);
    let (a, b) = (cat.backup(Why::Exit).unwrap(), cat.backup(Why::Startup).unwrap());
    let (ba, bb) = (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
    // The new copy cannot be made (its working name is taken by a folder): the backup fails, and nothing was touched.
    std::fs::create_dir(dir.join("catalog-backups").join("new.tmp")).unwrap();
    assert!(cat.backup(Why::Exit).is_err(), "the backup could not be made");
    assert_eq!(std::fs::read(&a).unwrap(), ba, "the first untouched");
    assert_eq!(std::fs::read(&b).unwrap(), bb, "the second untouched");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #383: an edit read from a sidecar is stored under the canonical (lowercased) key,
/// like every other path key (a keep-case row is invisible to a path-prefix rewrite, which matches the lowercased prefix byte for byte).
#[test]
fn seeded_edits_are_stored_under_the_canonical_key() {
    let dir = scratch_dir("seed-key");
    let cat = open_fresh(&dir);
    let shoot = dir.join("Shoot Mixed");
    std::fs::create_dir_all(&shoot).unwrap();
    let media = shoot.join("IMG_0100.CR3");
    std::fs::write(&media, b"raw bytes").unwrap();
    storylight_catalog::xmp::write_sidecar(
        &media,
        &storylight_catalog::xmp::SidecarState {
            flag: 0,
            label: None,
            params_json: Some(r#"{"exposure":1.25}"#.into()),
            params_version: 1,
            caption: None,
            exif_orientation: None,
        },
    )
    .unwrap();
    let (_, edits) = cat.seed_dir_from_sidecars(&shoot).unwrap().counts();
    assert_eq!(edits, 1);

    // The column as stored, not through develop_get (which canonicalises its argument).
    let raw = rusqlite::Connection::open(dir.join("catalog.slcat")).unwrap();
    let stored: String = raw
        .query_row("SELECT path FROM develop_edits WHERE params LIKE '%1.25%'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, storylight_catalog::canon(&media.to_string_lossy()), "the stored key is the canonical one");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn seeds_from_sidecars_unless_db_is_fresher() {
    let dir = scratch_dir("seed");
    let cat = open_fresh(&dir);

    // A fake collection folder with one "raw" and a Storylight sidecar.
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let media = shoot.join("IMG_0100.CR3");
    std::fs::write(&media, b"raw bytes").unwrap();
    storylight_catalog::xmp::write_sidecar(
        &media,
        &storylight_catalog::xmp::SidecarState {
            flag: -1,
            label: None,
            params_json: Some(r#"{"exposure":1.25}"#.into()),
            params_version: 1,
            caption: None,
            exif_orientation: None,
        },
    )
    .unwrap();

    let (flags, edits) = cat.seed_dir_from_sidecars(&shoot).unwrap().counts();
    assert_eq!((flags, edits), (1, 1));
    let flags = cat.flags_under(&shoot.to_string_lossy()).unwrap();
    assert_eq!(flags.values().next(), Some(&-1));
    let (json, _) = cat.develop_get(&media.to_string_lossy()).unwrap().unwrap();
    assert!(json.contains("1.25"));
    // Seeded rows are clean — their content CAME from the sidecar. (The
    // fixture ledger's own migrated flags are dirty by design — they need a
    // first sidecar write too — so check the seeded path specifically.)
    let media_key = media.to_string_lossy().to_ascii_lowercase();
    assert!(
        !cat.sidecar_dirty().unwrap().iter().any(|p| p.to_ascii_lowercase() == media_key),
        "seeded row must not be dirty"
    );

    // The DB row is now fresher than the sidecar file: re-seeding must not
    // clobber a newer in-app change.
    cat.set_flag(&storylight_ingest::location::File::parse(&media.to_string_lossy()).unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    let (flags2, edits2) = cat.seed_dir_from_sidecars(&shoot).unwrap().counts();
    assert_eq!((flags2, edits2), (0, 0));
    let flags = cat.flags_under(&shoot.to_string_lossy()).unwrap();
    assert_eq!(flags.values().next(), Some(&1), "in-app flag survives re-seed");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_catalog_set_aside_and_rebuilt() {
    let dir = scratch_dir("corrupt");
    let cat = open_fresh(&dir);
    drop(cat);

    // A fake library root the rebuild can walk: root/2026/Shoot with one raw.
    let root = dir.join("library-root");
    let shoot = root.join("2026").join("Shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    std::fs::write(shoot.join("IMG_0001.CR3"), b"not a real raw").unwrap();
    std::fs::write(dir.join("library-root.txt"), root.to_string_lossy().as_bytes()).unwrap();

    // Truncate the DB mid-file: integrity_check must fail. First fold the write-ahead log into the file, or the content may still be
    // in the -wal and the truncated main file is not damaged at all.
    let db = dir.join("catalog.slcat");
    rusqlite::Connection::open(&db).unwrap().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    let bytes = std::fs::read(&db).unwrap();
    std::fs::write(&db, &bytes[..bytes.len() / 3]).unwrap();

    let (cat, recovery) = Catalog::open_at(&db, None).unwrap();
    assert!(recovery.is_some(), "recovery note expected");
    assert!(
        std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains("corrupt-")),
        "corrupt file set aside"
    );
    // The rebuild re-registered the shoot folder from the breadcrumb walk and
    // restored the library root setting.
    let colls = cat.collections().unwrap();
    assert_eq!(colls.len(), 1, "rebuilt from breadcrumb: {colls:?}");
    assert!(colls[0].0.ends_with("Shoot"));
    assert_eq!(cat.settings().default_import_path(), root.to_string_lossy());
    assert_eq!(cat.walked_collections().unwrap().len(), 1, "a folder the rebuild registered carries the found-not-chosen mark (#89)");

    let _ = std::fs::remove_dir_all(&dir);
}

/// #859: a photo removed from Storylight stays removed when its sidecar (still on disk) carries a pick and an edit: the sidecar sync does
/// not bring it back; an explicit import does.
#[test]
fn a_removed_photos_sidecar_does_not_bring_it_back() {
    let dir = scratch_dir("removed-sidecar");
    let cat = open_fresh(&dir);
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let shoot_s = shoot.to_string_lossy().into_owned();
    cat.collection_add(&shoot_s, "Shoot", "registered").unwrap();
    let media = shoot.join("IMG_0200.CR3");
    std::fs::write(&media, b"raw bytes").unwrap();
    storylight_catalog::xmp::write_sidecar(
        &media,
        &storylight_catalog::xmp::SidecarState { flag: 1, label: None, params_json: Some(r#"{"exposure":0.5}"#.into()), params_version: 1, caption: None, exif_orientation: None },
    )
    .unwrap();
    cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!(cat.flags_under(&shoot_s).unwrap().len(), 1, "seeded once");
    let by = storylight_catalog::ops::By { actor: storylight_catalog::Actor::User, seq: storylight_catalog::SeqId::next() };
    cat.transaction(|tx| storylight_catalog::Op::RemoveFiles { collection: storylight_catalog::pathkey::canon_keep_case(&shoot_s), files: vec!["IMG_0200.CR3".into()], exclude: true }.apply(tx, &by)).unwrap();
    assert!(cat.flags_under(&shoot_s).unwrap().is_empty(), "removed");
    // the sidecar is still there, newer than nothing: a sync must not re-add the photo or its edit
    cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert!(cat.flags_under(&shoot_s).unwrap().is_empty(), "the sidecar's pick does not bring it back");
    assert!(cat.develop_get(&media.to_string_lossy()).unwrap().is_none(), "nor its edit");
    // an explicit import does
    cat.photo_add(&[(media.to_string_lossy().into_owned(), 1_700_000_000)]).unwrap();
    assert!(cat.excluded_files(&shoot_s).unwrap().is_empty(), "an explicit import clears the exclusion");
    // (the row is fresher than the sidecar, as after any import: the pick is not re-read, but the photo is a photo again)
    cat.set_flag(&storylight_ingest::location::File::parse(&media.to_string_lossy()).unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    assert_eq!(cat.flags_under(&shoot_s).unwrap().len(), 1, "it takes a flag again: it is back");
}


/// #859 slice 4: "Bring back" lists the removed photos, and brings back exactly the ones asked for with a FORCED re-read of their sidecars: the
/// pick and the edit the .xmp carries are there again even though the new row is fresher than the sidecar (an import alone does not read them).
#[test]
fn bring_back_reads_the_sidecar_again_for_exactly_those_files() {
    let dir = scratch_dir("bring-back");
    let cat = open_fresh(&dir);
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let shoot_s = shoot.to_string_lossy().into_owned();
    cat.collection_add(&shoot_s, "Shoot", "registered").unwrap();
    let state = || storylight_catalog::xmp::SidecarState { flag: 1, label: None, params_json: Some(r#"{"exposure":0.5}"#.into()), params_version: 1, caption: None, exif_orientation: None };
    for n in ["IMG_0300.CR3", "IMG_0301.CR3", "IMG_0302.CR3"] {
        std::fs::write(shoot.join(n), b"raw bytes").unwrap();
        storylight_catalog::xmp::write_sidecar(&shoot.join(n), &state()).unwrap();
    }
    cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!(cat.flags_under(&shoot_s).unwrap().len(), 3, "seeded");
    let by = storylight_catalog::ops::By { actor: storylight_catalog::Actor::User, seq: storylight_catalog::SeqId::next() };
    let all: Vec<String> = ["IMG_0300.CR3", "IMG_0301.CR3", "IMG_0302.CR3"].iter().map(|s| s.to_string()).collect();
    cat.transaction(|tx| storylight_catalog::Op::RemoveFiles { collection: storylight_catalog::pathkey::canon_keep_case(&shoot_s), files: all.clone(), exclude: true }.apply(tx, &by)).unwrap();
    let listed = cat.removed_list().unwrap();
    assert_eq!(listed.len(), 3, "all three are listed");
    assert!(listed.iter().all(|r| r.collection_name == "Shoot" && r.removed_at > 0));
    // one file is gone from the folder, one name was never removed
    std::fs::remove_file(shoot.join("IMG_0302.CR3")).unwrap();
    let back = cat.bring_back(&shoot_s, &["IMG_0300.CR3".into(), "IMG_0302.CR3".into(), "NOT_THERE.CR3".into()]).unwrap();
    assert_eq!(back, vec!["IMG_0300.CR3".to_string()], "only a listed file that is still on disk comes back");
    let flags = cat.flags_under(&shoot_s).unwrap();
    assert_eq!(flags.len(), 1, "exactly that one is a photo again: {flags:?}");
    assert_eq!(*flags.values().next().unwrap(), 1, "its pick came back from the .xmp although the new row is fresher than the sidecar");
    assert!(cat.develop_get(&shoot.join("IMG_0300.CR3").to_string_lossy()).unwrap().is_some(), "and so did its edit");
    assert_eq!(cat.excluded_files(&shoot_s).unwrap().len(), 2, "the others stay removed");
    assert!(cat.develop_get(&shoot.join("IMG_0301.CR3").to_string_lossy()).unwrap().is_none(), "and keep no edit");
    assert_eq!(cat.removed_list().unwrap().len(), 2, "the list shrinks");
}
