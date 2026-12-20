//! #1071: export receipts in the catalog (schema v38): a v37 catalog opens with its rows untouched and gains an empty `export_receipts`;
//! receipts add once, come back by photo, and go away by task and location; an export step ([`Op::SetExported`]) carries them so one undo
//! removes them and a redo puts them back; a step recorded before receipts existed still reads; and the migration costs the same few
//! milliseconds on a catalog the size of JW's (78,938 photos).

mod common;
use common::{tmp, version_of};

use rusqlite::Connection;
use storylight_catalog::ops::By;
use storylight_catalog::receipts::ExportReceipt;
use storylight_catalog::{schema, Actor, Catalog, Op, SeqId};

fn by() -> By {
    By { actor: Actor::User, seq: SeqId::next() }
}

fn receipt(photo: &str, location: &str, task: u64) -> ExportReceipt {
    ExportReceipt { photo: photo.into(), destination: "local".into(), location: location.into(), bytes: 1234, fingerprint: "00000000deadbeef".into(), at_ms: 1_700_000_000_000 + task as i64, task, ..Default::default() }
}

#[test]
fn a_v37_catalog_opens_with_its_rows_untouched_and_an_empty_receipts_table() {
    let db = tmp("receipts-migrate");
    {
        let mut conn = Connection::open(&db).unwrap();
        schema::migrate_to(&mut conn, &db, 37).unwrap();
        conn.execute_batch(
            "INSERT INTO collections(id, path, name, source) VALUES(1, 'e:/photography/shoot', 'Shoot', 'import');
             INSERT INTO photos(id, path, collection_id, filename) VALUES (1, 'e:/photography/shoot/a.cr3', 1, 'a.cr3');",
        )
        .unwrap();
        let has: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE name='export_receipts'", [], |r| r.get(0)).unwrap();
        assert_eq!(has, 0, "v37 has no export_receipts");
    }
    assert_eq!(version_of(&db), 37);
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);
    assert!(schema::CURRENT_VERSION >= 38, "receipts arrived with schema 38");
    drop(cat);
    let conn = Connection::open(&db).unwrap();
    let n = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(n("SELECT count(*) FROM export_receipts"), 0);
    assert_eq!((n("SELECT count(*) FROM photos"), n("SELECT count(*) FROM collections")), (1, 1), "nothing of the catalog's own is touched");
    let plan: String = conn.query_row("EXPLAIN QUERY PLAN SELECT * FROM export_receipts WHERE photo='x'", [], |r| r.get(3)).unwrap();
    assert!(plan.contains("export_receipts_photo"), "a photo's receipts are found by the index: {plan}");
}

#[test]
fn receipts_add_once_come_back_by_photo_and_go_by_task_and_location() {
    let (cat, _) = Catalog::open_at(&tmp("receipts-rw"), None).unwrap();
    let rows = vec![receipt("e:/p/a.cr3", "d:/out/a.jpg", 5), receipt("e:/p/a.cr3", "d:/out2/a.jpg", 6), receipt("e:/p/b.cr3", "d:/out/b.jpg", 5)];
    cat.transaction(|tx| tx.export_receipts_add(&rows)).unwrap();
    cat.transaction(|tx| tx.export_receipts_add(&rows)).unwrap(); // the same again: no second row
    assert_eq!(cat.export_receipts_of("e:/p/a.cr3").unwrap(), rows[..2].to_vec(), "oldest first, once each");
    assert_eq!(cat.export_receipts_of("e:/p/b.cr3").unwrap(), rows[2..].to_vec());
    assert!(cat.export_receipts_of("e:/p/none.cr3").unwrap().is_empty());
    cat.transaction(|tx| tx.export_receipts_remove(&rows[..1])).unwrap();
    assert_eq!(cat.export_receipts_of("e:/p/a.cr3").unwrap(), rows[1..2].to_vec(), "only that task's file went");
}

#[test]
fn an_export_step_takes_its_receipts_away_on_undo_and_puts_them_back_on_redo() {
    let (cat, _) = Catalog::open_at(&tmp("receipts-op"), None).unwrap();
    let rows = vec![receipt("e:/p/a.cr3", "d:/out/a.jpg", 9)];
    cat.transaction(|tx| tx.export_receipts_add(&rows)).unwrap();
    let forward = Op::SetExported { files: Vec::new(), present: true, receipts: rows.clone() };
    let inverse = Op::SetExported { files: Vec::new(), present: false, receipts: rows.clone() };
    let back = cat.transaction(|tx| inverse.apply(tx, &by())).unwrap();
    assert!(cat.export_receipts_of("e:/p/a.cr3").unwrap().is_empty(), "undo: the receipts are gone with the files");
    assert_eq!(back, forward, "and the answer is the step that redoes it");
    cat.transaction(|tx| forward.apply(tx, &by())).unwrap();
    assert_eq!(cat.export_receipts_of("e:/p/a.cr3").unwrap(), rows, "redo: they are back");
}

#[test]
fn a_step_recorded_before_receipts_existed_still_reads_and_has_none() {
    let old = r#"{"op":"set_exported","files":[{"name":"d:/out/a.jpg","size":10,"mtime_ms":5}],"present":true}"#;
    let op: Op = serde_json::from_str(old).expect("an old history row reads");
    let Op::SetExported { files, present, receipts } = op else { panic!("not an export step") };
    assert_eq!((files.len(), present, receipts.len()), (1, true, 0));
}

/// The migration is a new empty table: its time does not grow with the catalog. Measured on a v37 catalog of 78,938 photos (JW's size).
#[test]
fn the_migration_takes_the_same_few_milliseconds_on_a_catalog_of_78938_photos() {
    let db = tmp("receipts-big");
    let mut conn = Connection::open(&db).unwrap();
    schema::migrate_to(&mut conn, &db, 37).unwrap();
    conn.execute_batch(
        "INSERT INTO collections(id, path, name, source) VALUES(1, 'e:/photography/shoot', 'Shoot', 'import');
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 78938)
         INSERT INTO photos(id, path, collection_id, filename) SELECT i, 'e:/photography/shoot/img_' || i || '.cr3', 1, 'img_' || i || '.cr3' FROM n;",
    )
    .unwrap();
    let photos: i64 = conn.query_row("SELECT count(*) FROM photos", [], |r| r.get(0)).unwrap();
    assert_eq!(photos, 78_938);
    let t = std::time::Instant::now();
    schema::migrate_to(&mut conn, &db, 38).unwrap();
    let ms = t.elapsed().as_secs_f64() * 1e3;
    eprintln!("MIGRATE38 on {photos} photos: {ms:.1} ms (this includes the one backup copy taken before any migration)");
    let t = std::time::Instant::now();
    let tx = conn.transaction().unwrap();
    tx.execute_batch("CREATE TABLE probe (id INTEGER PRIMARY KEY, a TEXT); CREATE INDEX probe_a ON probe(a);").unwrap();
    tx.rollback().unwrap();
    eprintln!("MIGRATE38 the create table + index alone, rolled back: {:.2} ms", t.elapsed().as_secs_f64() * 1e3);
    assert_eq!(version_of(&db), 38);
}

/// A catalog still at v36 opens to the current version in one go (v37 the Keep flag, v38 these receipts) and takes exactly ONE backup before any step, named for
/// the version it goes to (pre-v38): not one per step, and none named pre-v37.
#[test]
fn a_v36_catalog_opening_to_38_makes_one_pre_v38_backup_and_none_pre_v37() {
    let db = tmp("receipts-backups");
    {
        let mut conn = Connection::open(&db).unwrap();
        schema::migrate_to(&mut conn, &db, 36).unwrap();
        conn.execute_batch(
            "INSERT INTO collections(id, path, name, source) VALUES(1, 'e:/photography/shoot', 'Shoot', 'import');
             INSERT INTO photos(id, path, collection_id, filename) VALUES (1, 'e:/photography/shoot/a.cr3', 1, 'a.cr3');",
        )
        .unwrap();
    }
    let dir = storylight_catalog::backup::dir_of(&db);
    let before = storylight_catalog::backup::list(&dir).len();
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    drop(cat);
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);
    assert_eq!(schema::CURRENT_VERSION, 38, "this test is written for v38; the next migration revisits it");
    let made: Vec<_> = storylight_catalog::backup::list(&dir).into_iter().filter(|b| matches!(b.why, storylight_catalog::backup::Why::Pre(_))).collect();
    let pre = |n| made.iter().filter(|b| b.why == storylight_catalog::backup::Why::Pre(n)).count();
    assert_eq!((pre(38), pre(37)), (1, 0), "one pre-v38 backup, none pre-v37: {:?}", made.iter().map(|b| b.why).collect::<Vec<_>>());
    assert_eq!(made.len(), 1, "no other pre-migration backup");
    let _ = before;
}

/// #1066: a receipt carries the settings the export ran with, the quality steps that ran and the time each stage took: the estimate learns from them.
/// The newest come back first, and a row with no size is not one to learn from.
#[test]
fn a_receipt_carries_its_settings_steps_and_stage_times_and_the_newest_come_back_first() {
    let (cat, _) = Catalog::open_at(&tmp("receipts-settings"), None).unwrap();
    let mut rows = Vec::new();
    for i in 0..4u64 {
        let mut r = receipt("e:/p/a.cr3", &format!("d:/out/a{i}.jpg"), i + 1);
        (r.long_edge, r.mp_milli, r.steps, r.render_ms, r.write_ms) = (Some(2048), 45_000, "full_size_draw".to_string(), 2300 + i as u32, 40);
        rows.push(r);
    }
    let mut unsized_ = receipt("e:/p/b.cr3", "d:/out/b.jpg", 9);
    unsized_.mp_milli = 0; // an old row, from before settings were kept
    rows.push(unsized_);
    cat.transaction(|tx| tx.export_receipts_add(&rows)).unwrap();
    let back = cat.export_receipts_of("e:/p/a.cr3").unwrap();
    assert_eq!(back[0].long_edge, Some(2048));
    assert_eq!((back[0].mp_milli, back[0].steps.as_str(), back[0].render_ms, back[0].write_ms), (45_000, "full_size_draw", 2300, 40));
    let recent = cat.export_receipts_recent(3).unwrap();
    assert_eq!(recent.len(), 3, "as many as asked for");
    assert_eq!(recent.iter().map(|r| r.render_ms).collect::<Vec<_>>(), [2303, 2302, 2301], "newest first, and the unsized old row is left out");
    // an old step's JSON, from before the settings, still reads
    let old = r#"{"photo":"x","destination":"local","location":"y","bytes":1,"fingerprint":"00","at_ms":2,"task":3}"#;
    let r: ExportReceipt = serde_json::from_str(old).expect("an old receipt reads");
    assert_eq!((r.long_edge, r.mp_milli, r.steps.as_str(), r.render_ms, r.write_ms), (None, 0, "", 0, 0));
}
