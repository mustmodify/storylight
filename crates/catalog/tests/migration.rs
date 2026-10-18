//! Migration + accessor tests against a fixture ledger shaped like the real
//! one (same struct, synthetic data).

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

fn fixture_ledger() -> ing::Ledger {
    let mut l = ing::Ledger::default();
    l.settings.library_root = r"E:\Photography".into();
    l.names.insert("VOL1|IMG_0001.CR3|1700000000".into(), "Concert Night".into());
    l.imports.insert(
        "VOL1|IMG_0001.CR3|1700000000".into(),
        ing::ImportRecord {
            destination: r"E:\Photography\2026\Concert".into(),
            imported_at: "2026-08-01 20:00:00".into(),
            file_count: 678,
            verified: true,
            content_hash: "abc123".into(),
            copies: vec![r"F:\Backup\Concert".into()],
        },
    );
    l.collections.push(ing::RegisteredCollection {
        path: r"E:\Photography\2026\Safari".into(),
        name: "Safari".into(),
    });
    // A registered collection that duplicates an import destination (NOCASE).
    l.collections.push(ing::RegisteredCollection {
        path: r"e:/photography/2026/concert".into(),
        name: "concert-dupe".into(),
    });
    l.grouping_names
        .insert(r"e:/photography/2026/concert|IMG_0042.CR3".into(), "Finale".into());
    l.merges.push(vec!["k1".into(), "k2".into()]);
    l.grouping_merges.push(vec!["g1".into(), "g2".into(), "g3".into()]);
    l.splits.push(("k3".into(), "IMG_0100.CR3".into()));
    l.grouping_splits.push(("g4".into(), "IMG_0200.CR3".into()));
    l.grouping_stacks.push(ing::GroupingStack {
        collection: r"e:/photography/2026/concert".into(),
        files: vec!["IMG_0042.CR3".into(), "IMG_0043.CR3".into()],
        name: Some("Finale".into()),
    });
    // Orphan stack: collection not in imports or registered.
    l.grouping_stacks.push(ing::GroupingStack {
        collection: r"e:/photography/2026/gone".into(),
        files: vec!["IMG_9999.CR3".into()],
        name: None,
    });
    l.recent_collections = vec![
        r"E:\Photography\2026\Concert".into(),
        r"E:\Photography\2026\Safari".into(),
    ];
    l.recent_photos = vec![r"E:\Photography\2026\Concert\IMG_0042.CR3".into()];
    l.flags
        .insert(r"e:/photography/2026/concert/img_0042.cr3".into(), 1);
    l.flags
        .insert(r"e:/photography/2026/concert/img_0050.cr3".into(), -1);
    l.flags.insert(r"c:\elsewhere\loose.cr3".into(), 1);
    l
}

fn open_migrated(dir: &PathBuf) -> Catalog {
    let ledger_path = dir.join("ingest-ledger.json");
    std::fs::write(&ledger_path, serde_json::to_string_pretty(&fixture_ledger()).unwrap())
        .unwrap();
    let (cat, recovery) =
        Catalog::open_at(&dir.join("catalog.slcat"), Some(&ledger_path), None).unwrap();
    assert!(recovery.is_none());
    assert!(!ledger_path.exists(), "ledger renamed after migration");
    assert!(dir.join("ingest-ledger.json.migrated").exists());
    cat
}

#[test]
fn migrates_every_concern() {
    let dir = scratch_dir("migrate");
    let cat = open_migrated(&dir);

    // Settings survive.
    assert_eq!(cat.settings().library_root, r"E:\Photography");
    // Breadcrumb written.
    assert_eq!(
        std::fs::read_to_string(dir.join("library-root.txt")).unwrap(),
        r"E:\Photography"
    );

    // Collections: import + registered, deduped NOCASE (concert-dupe lost).
    let colls = cat.collections().unwrap();
    assert_eq!(colls.len(), 2);
    assert!(colls
        .iter()
        .any(|(p, n, s, _)| p.contains("Concert") && n == "Concert Night" && s == "import"));
    assert!(colls.iter().any(|(p, _, s, _)| p.contains("Safari") && s == "registered"));

    // Imports round-trip, copies included.
    let imports = cat.imports().unwrap();
    let rec = &imports["VOL1|IMG_0001.CR3|1700000000"];
    assert_eq!(rec.file_count, 678);
    assert!(rec.verified);
    assert_eq!(rec.copies, vec![r"F:\Backup\Concert".to_string()]);

    // Names in both scopes.
    assert_eq!(cat.names("event").unwrap().len(), 1);
    assert_eq!(
        cat.names("grouping").unwrap()[r"e:/photography/2026/concert|IMG_0042.CR3"],
        "Finale"
    );

    // Merges/splits verbatim per scope.
    assert_eq!(cat.merges("event").unwrap(), vec![vec!["k1".to_string(), "k2".to_string()]]);
    assert_eq!(cat.merges("grouping").unwrap().len(), 1);
    assert_eq!(cat.splits("event").unwrap(), vec![("k3".into(), "IMG_0100.CR3".into())]);
    assert_eq!(cat.splits("grouping").unwrap().len(), 1);

    // Stacks: the orphan was skipped, the real one kept files + name.
    let stacks = cat.stacks_all().unwrap();
    assert_eq!(stacks.len(), 1);
    assert_eq!(stacks[0].name.as_deref(), Some("Finale"));
    assert_eq!(stacks[0].files.len(), 2);
    assert_eq!(stacks[0].collection, r"e:/photography/2026/concert");

    // Flags: prefix query, lowercased keys; the loose flag is outside.
    let flags = cat.flags_under(r"E:\Photography\2026\Concert").unwrap();
    assert_eq!(flags.len(), 2);
    assert_eq!(flags[r"e:/photography/2026/concert/img_0042.cr3"], 1);
    assert_eq!(flags[r"e:/photography/2026/concert/img_0050.cr3"], -1);

    // Recents keep their order.
    assert_eq!(
        cat.recents("collection", 10).unwrap(),
        vec![
            "e:/photography/2026/concert".to_string(),
            "e:/photography/2026/safari".to_string()
        ]
    );
    assert_eq!(cat.recents("photo", 10).unwrap().len(), 1);

    // Labels seeded from built-ins (no defaults file passed).
    assert!(cat.labels().unwrap().len() >= 5);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migration_runs_once() {
    let dir = scratch_dir("once");
    let cat = open_migrated(&dir);
    cat.set_flag(r"E:\Photography\2026\Concert\IMG_0042.CR3", 0, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    drop(cat);

    // Put a NEW ledger where the old one was: it must be ignored (migrated_from
    // is recorded), not slurped over the live catalog.
    let ledger_path = dir.join("ingest-ledger.json");
    std::fs::write(&ledger_path, serde_json::to_string(&fixture_ledger()).unwrap()).unwrap();
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), Some(&ledger_path), None).unwrap();
    let flags = cat.flags_under(r"E:\Photography\2026\Concert").unwrap();
    assert_eq!(flags.len(), 1, "cleared flag stays cleared; stray ledger not re-migrated");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn accessors_round_trip() {
    let dir = scratch_dir("accessors");
    let cat = open_migrated(&dir);

    // set_flag UPSERT + clear.
    cat.set_flag(r"E:\Photography\2026\Concert\IMG_0060.CR3", 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    let flags = cat.flags_under(r"e:/photography/2026/concert").unwrap();
    assert_eq!(flags[r"e:/photography/2026/concert/img_0060.cr3"], 1);
    cat.set_flag(r"E:\Photography\2026\Concert\IMG_0060.CR3", 0, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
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
    let cat = open_migrated(&dir);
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
/// like every other path key. A keep-case row is invisible to `collection_relink`,
/// which matches the lowercased prefix byte for byte, so the seeded edit stayed
/// behind under the dead path.
#[test]
fn seeded_edits_are_stored_under_the_canonical_key() {
    let dir = scratch_dir("seed-key");
    let cat = open_migrated(&dir);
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
    let cat = open_migrated(&dir);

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
    cat.set_flag(&media.to_string_lossy(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    let (flags2, edits2) = cat.seed_dir_from_sidecars(&shoot).unwrap().counts();
    assert_eq!((flags2, edits2), (0, 0));
    let flags = cat.flags_under(&shoot.to_string_lossy()).unwrap();
    assert_eq!(flags.values().next(), Some(&1), "in-app flag survives re-seed");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_catalog_set_aside_and_rebuilt() {
    let dir = scratch_dir("corrupt");
    let cat = open_migrated(&dir);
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

    let (cat, recovery) = Catalog::open_at(&db, None, None).unwrap();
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
    assert_eq!(cat.settings().library_root, root.to_string_lossy());

    let _ = std::fs::remove_dir_all(&dir);
}
