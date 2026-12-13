//! The step that renamed pile to stack (#590, schema v16): a catalog an earlier build wrote
//! keeps its kept stacks, their members, its flags and its undo.

mod common;
use common::{tmp, version_of};

use rusqlite::Connection;
use storylight_catalog::ops::By;
use storylight_catalog::{schema, Actor, Catalog, SeqId};

const COLL: &str = "e:/photography/shoot";

/// A catalog as the build before the rename left it: the ladder up to v15 (the
/// old steps still spell the old word), a kept stack of two frames with a pick, and
/// one undoable change that made the stack. Returns the stack's uuid.
fn old_catalog(db: &std::path::Path) -> String {
    let mut conn = Connection::open(db).unwrap();
    schema::migrate_to(&mut conn, db, 15).unwrap();
    conn.execute_batch(
        r#"
        INSERT INTO collections(id, path, name, source) VALUES(1, 'e:/photography/shoot', 'Shoot', 'import');
        INSERT INTO photos(id, path, collection_id, filename, flag) VALUES
          (1, 'e:/photography/shoot/a.cr3', 1, 'a.cr3', 1),
          (2, 'e:/photography/shoot/b.cr3', 1, 'b.cr3', 0),
          (3, 'e:/photography/shoot/c.cr3', 1, 'c.cr3', 0);
        INSERT INTO piles(id, collection_id, name, draft) VALUES(1, 1, 'Keepers', 0);
        INSERT OR REPLACE INTO entries(parent_kind, parent_id, child_kind, child_id, position) VALUES
          ('pile', 1, 'photo', 1, 0), ('pile', 1, 'photo', 2, 1);
        "#,
    )
    .unwrap();
    let uuid: String = conn.query_row("SELECT uuid FROM piles WHERE id=1", [], |r| r.get(0)).unwrap();
    let snap = |draft: bool, files: &str| {
        format!(r#"{{"uuid":"{uuid}","name":"Keepers","draft":{draft},"files":[{files}]}}"#)
    };
    let op = format!(
        r#"{{"op":"set_piles","collection":"{COLL}","piles":[{}],"remove":[],"ungroup":[]}}"#,
        snap(false, r#""a.cr3","b.cr3""#)
    );
    let inverse = format!(r#"{{"op":"set_piles","collection":"{COLL}","piles":[],"remove":["{uuid}"],"ungroup":[]}}"#);
    let prev = format!(r#"[{{"key":"pile:{uuid}","field":"pile","msg":null}}]"#);
    conn.execute(
        "INSERT INTO history(scope, msg_id, topic, actor, label, op, inverse, prev)
         VALUES('library', 'm1', 'pile.set', 'user', 'Make a pile', ?1, ?2, ?3)",
        rusqlite::params![op, inverse, prev],
    )
    .unwrap();
    conn.execute("INSERT INTO last_change(path, field, msg_id) VALUES(?1, 'pile', 'm1')", [format!("pile:{uuid}")])
        .unwrap();
    uuid
}

#[test]
fn a_catalog_from_before_the_rename_keeps_its_stacks_and_its_undo() {
    let db = tmp("rename");
    let uuid = old_catalog(&db);
    assert_eq!(version_of(&db), 15);

    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);

    // The stack, its name, its kept state and its members; the pick.
    let stacks = cat.stacks_of(COLL).unwrap();
    assert_eq!(stacks.len(), 1);
    assert_eq!((stacks[0].uuid.as_str(), stacks[0].name.as_deref(), stacks[0].draft), (uuid.as_str(), Some("Keepers"), false));
    assert_eq!(stacks[0].files, vec!["a.cr3".to_string(), "b.cr3".to_string()]);
    let flag = cat.transaction(|tx| tx.flag_of(&storylight_ingest::location::File::parse("e:/photography/shoot/a.cr3").unwrap())).unwrap();
    assert_eq!(flag, 1);

    // New writes pass the rebuilt constraints and the recreated triggers (a new stack
    // gets its entry, a uuid and its stamps).
    cat.transaction(|tx| {
        tx.update_stack(None, Some(&["c.cr3".to_string()]), Actor::User, Some(COLL))?;
        Ok(())
    })
    .unwrap();
    assert_eq!(cat.stacks_of(COLL).unwrap().len(), 2);

    // The undo row reads under the new words, and undoing it takes the stack away.
    let entry = cat.transaction(|tx| tx.history_undo_next("library")).unwrap().expect("the undo row survives");
    assert_eq!((entry.topic.as_str(), entry.label.as_str()), ("stack.set", "Make a stack"));
    cat.transaction(|tx| {
        entry.inverse.apply(tx, &By { actor: Actor::User, seq: SeqId::next() })?;
        Ok(())
    })
    .unwrap();
    let left = cat.stacks_of(COLL).unwrap();
    assert!(left.iter().all(|s| s.uuid != uuid), "undoing the change removed the stack");
    assert_eq!(left.len(), 1);

    // Nothing in the catalog spells the old word any more.
    drop(cat);
    let conn = Connection::open(&db).unwrap();
    let old: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE sql LIKE '%pile%' OR name LIKE '%pile%'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(old, 0, "no table, index or trigger keeps the old word");
    let marks: i64 = conn
        .query_row("SELECT count(*) FROM last_change WHERE path LIKE 'pile:%' OR field='pile'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(marks, 0);
}
