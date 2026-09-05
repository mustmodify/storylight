//! A grouping's stored key is "<collection dir>|<anchor file>". The dir part used
//! to be the ASCII-lowercase of whatever string the scan was handed, so the same
//! folder could be named, merged or split under several spellings (#214 / #509).
//! Opening the catalog moves every such key to the canonical dir, keeping a copy
//! of what it changed.

use std::path::PathBuf;
use storylight_catalog::Catalog;

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-rekey-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn db(dir: &std::path::Path) -> PathBuf {
    dir.join("catalog.slcat")
}

/// The catalog, closed again: raw SQL below sees exactly what a rebuilt exe would find.
fn seeded_with_old_spellings(dir: &std::path::Path) {
    let (cat, _) = Catalog::open_at(&db(dir), None, None).unwrap();
    drop(cat);
    let c = rusqlite::Connection::open(db(dir)).unwrap();
    // A store the new exe has never opened: the one-time history step has not run.
    c.execute("DELETE FROM meta WHERE key='grouping_keys_history_rekeyed'", []).unwrap();
    // The same grouping named twice (two spellings): the later write must win.
    c.execute(
        "INSERT INTO names(scope,key,name,updated_at) VALUES('grouping', 'e:\\photography\\shoot|IMG_1.CR3', 'Old name', 100)",
        [],
    )
    .unwrap();
    c.execute(
        "INSERT INTO names(scope,key,name,updated_at) VALUES('grouping', 'e:/photography/shoot|IMG_1.CR3', 'New name', 200)",
        [],
    )
    .unwrap();
    c.execute("INSERT INTO names(scope,key,name) VALUES('grouping', 'e:\\photography\\other\\|IMG_2.CR3', 'Other')", []).unwrap();
    // An event name is not a grouping key and is left alone.
    c.execute("INSERT INTO names(scope,key,name) VALUES('event', 'VOL1|IMG_9.CR3|1700000000', 'Event')", []).unwrap();
    c.execute(
        "INSERT INTO merges(scope,keys) VALUES('grouping', '[\"e:\\\\photography\\\\shoot|IMG_1.CR3\",\"e:\\\\photography\\\\shoot|IMG_5.CR3\"]')",
        [],
    )
    .unwrap();
    c.execute("INSERT INTO splits(scope,key,filename) VALUES('grouping', 'e:\\photography\\shoot|IMG_1.CR3', 'IMG_3.CR3')", []).unwrap();
    c.execute("INSERT INTO last_change(path,field,msg_id) VALUES('name:e:\\photography\\shoot|IMG_1.CR3', 'name', 'm-old')", []).unwrap();
    c.execute(
        "INSERT INTO history(scope,msg_id,topic,actor,label,changes) VALUES('library','m-old','pile/name','user','Name a pile',
         '{\"key\":\"e:\\\\photography\\\\shoot|IMG_1.CR3\",\"before\":null,\"after\":\"Old name\",\"pile\":null,\"prev_msg\":null}')",
        [],
    )
    .unwrap();
}

fn names(dir: &std::path::Path) -> Vec<(String, String)> {
    let c = rusqlite::Connection::open(db(dir)).unwrap();
    let mut st = c.prepare("SELECT key, name FROM names WHERE scope='grouping' ORDER BY key").unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
}

fn backups(dir: &std::path::Path) -> Vec<(String, String)> {
    let c = rusqlite::Connection::open(db(dir)).unwrap();
    let mut st = c.prepare("SELECT key, value FROM meta WHERE key LIKE 'grouping_keys_backup_%' ORDER BY key").unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
}

#[test]
fn opening_moves_every_grouping_key_to_the_canonical_dir_and_keeps_a_copy() {
    let dir = scratch("open");
    seeded_with_old_spellings(&dir);
    let (cat, _) = Catalog::open_at(&db(&dir), None, None).unwrap();

    assert_eq!(
        names(&dir),
        vec![
            ("e:/photography/other|IMG_2.CR3".to_string(), "Other".to_string()),
            ("e:/photography/shoot|IMG_1.CR3".to_string(), "New name".to_string()),
        ],
        "one name per grouping, the most recently written wins, a trailing slash is gone"
    );
    let event: i64 = rusqlite::Connection::open(db(&dir))
        .unwrap()
        .query_row("SELECT COUNT(*) FROM names WHERE scope='event' AND key='VOL1|IMG_9.CR3|1700000000'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(event, 1, "event names are untouched");

    assert_eq!(
        cat.merges("grouping").unwrap(),
        vec![vec!["e:/photography/shoot|IMG_1.CR3".to_string(), "e:/photography/shoot|IMG_5.CR3".to_string()]]
    );
    assert_eq!(cat.splits("grouping").unwrap(), vec![("e:/photography/shoot|IMG_1.CR3".to_string(), "IMG_3.CR3".to_string())]);
    let lc = cat.transaction(|tx| tx.last_change("name:e:/photography/shoot|IMG_1.CR3", "name")).unwrap();
    assert_eq!(lc.as_deref(), Some("m-old"), "the undo guard follows the key");

    // The history entry a Ctrl+Z would use now names the canonical key.
    let entry = cat.transaction(|tx| tx.history_undo_next("library")).unwrap().expect("the rename is still in the history");
    assert!(entry.changes.contains("e:/photography/shoot|IMG_1.CR3"), "{}", entry.changes);
    assert!(!entry.changes.contains("\\\\"), "{}", entry.changes);

    // The copy holds the rows as they were, losing name included.
    let b = backups(&dir);
    assert_eq!(b.len(), 1, "one safety copy: {b:?}");
    assert!(b[0].1.contains("Old name") && b[0].1.contains("photography\\\\shoot"), "{}", b[0].1);

    // A second open has nothing to do and makes no second copy.
    drop(cat);
    let (cat, _) = Catalog::open_at(&db(&dir), None, None).unwrap();
    assert_eq!(backups(&dir).len(), 1);
    drop(cat);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_straggler_writing_an_old_spelling_is_moved_on_the_next_open() {
    let dir = scratch("straggler");
    seeded_with_old_spellings(&dir);
    drop(Catalog::open_at(&db(&dir), None, None).unwrap());
    // An older exe, still running, names another pile under the old spelling.
    let c = rusqlite::Connection::open(db(&dir)).unwrap();
    c.execute("INSERT INTO names(scope,key,name) VALUES('grouping', 'e:\\photography\\late|IMG_7.CR3', 'Late')", []).unwrap();
    drop(c);
    drop(Catalog::open_at(&db(&dir), None, None).unwrap());
    assert!(
        names(&dir).contains(&("e:/photography/late|IMG_7.CR3".to_string(), "Late".to_string())),
        "{:?}",
        names(&dir)
    );
    assert_eq!(backups(&dir).len(), 2, "the straggler's row is copied before it moves too");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_copy_holds_every_row_of_a_rewritten_group_including_the_canonical_loser() {
    let dir = scratch("copy");
    drop(Catalog::open_at(&db(&dir), None, None).unwrap());
    let c = rusqlite::Connection::open(db(&dir)).unwrap();
    // The canonical row is OLDER than the stale one, so it loses and is deleted.
    c.execute("INSERT INTO names(scope,key,name,updated_at) VALUES('grouping', 'e:/photography/shoot|IMG_1.CR3', 'Canonical loser', 100)", []).unwrap();
    c.execute("INSERT INTO names(scope,key,name,updated_at) VALUES('grouping', 'e:\\photography\\shoot|IMG_1.CR3', 'Stale winner', 200)", []).unwrap();
    drop(c);
    drop(Catalog::open_at(&db(&dir), None, None).unwrap());
    assert_eq!(names(&dir), vec![("e:/photography/shoot|IMG_1.CR3".to_string(), "Stale winner".to_string())]);
    let b = backups(&dir);
    assert_eq!(b.len(), 1);
    assert!(b[0].1.contains("Canonical loser"), "the row that was deleted is in the copy as a row: {}", b[0].1);
    let v: serde_json::Value = serde_json::from_str(&b[0].1).unwrap();
    assert!(
        v["names"].as_array().unwrap().iter().any(|n| n["key"] == "e:/photography/shoot|IMG_1.CR3" && n["name"] == "Canonical loser"),
        "as a names row, not only as a string in the collisions: {}",
        b[0].1
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_merge_whose_spellings_collapse_lists_each_key_once() {
    let dir = scratch("merge-dedupe");
    drop(Catalog::open_at(&db(&dir), None, None).unwrap());
    let c = rusqlite::Connection::open(db(&dir)).unwrap();
    c.execute(
        "INSERT INTO merges(scope,keys) VALUES('grouping', '[\"e:\\\\photography\\\\shoot|IMG_1.CR3\",\"e:/photography/shoot|IMG_1.CR3\",\"e:/photography/shoot|IMG_5.CR3\"]')",
        [],
    )
    .unwrap();
    drop(c);
    let (cat, _) = Catalog::open_at(&db(&dir), None, None).unwrap();
    assert_eq!(
        cat.merges("grouping").unwrap(),
        vec![vec!["e:/photography/shoot|IMG_1.CR3".to_string(), "e:/photography/shoot|IMG_5.CR3".to_string()]]
    );
    drop(cat);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failing_rekey_does_not_stop_the_catalog_opening_and_is_tried_again() {
    let dir = scratch("failing");
    seeded_with_old_spellings(&dir);
    // A row the re-key cannot write: the rewritten names are refused.
    let c = rusqlite::Connection::open(db(&dir)).unwrap();
    c.execute_batch(
        "CREATE TRIGGER refuse_canonical_names BEFORE INSERT ON names WHEN NEW.key LIKE 'e:/%'
         BEGIN SELECT RAISE(ABORT, 'forced failure'); END;
         INSERT INTO merges(scope,keys) VALUES('grouping', 'this is not json');",
    )
    .unwrap();
    drop(c);

    let (cat, _) = Catalog::open_at(&db(&dir), None, None).expect("the catalog opens anyway");
    assert_eq!(names(&dir).len(), 3, "nothing was rewritten: the whole step rolled back: {:?}", names(&dir));
    assert!(backups(&dir).is_empty(), "...including its copy");
    let note = cat.meta_take("grouping_keys_rekey_error").unwrap().expect("the failure is noted for the log");
    assert!(note.contains("forced failure"), "{note}");
    drop(cat);

    // Next open, without the obstacle: it works.
    let c = rusqlite::Connection::open(db(&dir)).unwrap();
    c.execute_batch("DROP TRIGGER refuse_canonical_names;").unwrap();
    drop(c);
    drop(Catalog::open_at(&db(&dir), None, None).unwrap());
    assert_eq!(names(&dir).len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// How long the one-time history pass takes on a store with many renames.
#[test]
fn the_history_pass_over_a_thousand_renames_is_quick() {
    let dir = scratch("timing");
    drop(Catalog::open_at(&db(&dir), None, None).unwrap());
    let mut c = rusqlite::Connection::open(db(&dir)).unwrap();
    c.execute("DELETE FROM meta WHERE key='grouping_keys_history_rekeyed'", []).unwrap();
    let tx = c.transaction().unwrap();
    for i in 0..1000 {
        tx.execute(
            "INSERT INTO history(scope,msg_id,topic,actor,label,changes) VALUES('library', ?1, 'pile/name', 'user', 'Rename', ?2)",
            rusqlite::params![
                format!("m{i}"),
                format!("{{\"key\":\"e:\\\\photography\\\\shoot{i}|IMG_{i}.CR3\",\"before\":null,\"after\":\"N{i}\",\"pile\":null,\"prev_msg\":null}}")
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(c);
    let t = std::time::Instant::now();
    drop(Catalog::open_at(&db(&dir), None, None).unwrap());
    let took = t.elapsed();
    let t = std::time::Instant::now();
    drop(Catalog::open_at(&db(&dir), None, None).unwrap());
    eprintln!("open with the history pass over 1000 renames: {took:?}; the same open once it is done: {:?}", t.elapsed());
    assert!(took < std::time::Duration::from_secs(2), "{took:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
