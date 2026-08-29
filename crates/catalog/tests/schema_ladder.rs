//! Tests for the migration ladder (CODE-REVIEW-FINDINGS.md #12).
//!
//! The properties here are the ones whose absence caused the original bug: a
//! version that is actually read, stamped only on success, never lowered, and
//! never applied twice.

use rusqlite::Connection;
use storylight_catalog::{schema, Catalog};

fn tmpdir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-schema-test-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn version_of(db: &std::path::Path) -> i64 {
    let conn = Connection::open(db).unwrap();
    conn.query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| {
        r.get::<_, String>(0)
    })
    .unwrap()
    .parse()
    .unwrap()
}

#[test]
fn a_fresh_catalog_lands_on_the_current_version() {
    let db = tmpdir("fresh").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    drop(cat);
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);
}

#[test]
fn reopening_is_a_no_op_and_never_lowers_the_version() {
    let db = tmpdir("reopen").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    cat.meta_set("probe", "e:/photography").unwrap();
    drop(cat);
    let first = version_of(&db);

    // The original bug: a second open re-stamped the version to "1".
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    let kept: String = cat.meta_get("probe").unwrap().unwrap_or_default();
    drop(cat);

    assert_eq!(version_of(&db), first, "reopening must not change the schema version");
    assert_eq!(kept, "e:/photography", "reopening must not disturb data");
}

#[test]
fn a_catalog_from_a_newer_build_is_refused_not_downgraded() {
    let db = tmpdir("newer").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    drop(cat);

    // Pretend a future Storylight wrote it.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO meta(key,value) VALUES('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [(schema::CURRENT_VERSION + 5).to_string()],
        )
        .unwrap();
    }

    let err = match Catalog::open_at(&db, None, None) {
        Ok(_) => panic!("must refuse a catalog from a newer build"),
        Err(e) => e,
    };
    let msg = format!("{err:#}");
    assert!(msg.contains("newer version"), "unhelpful message: {msg}");
    // And it must be left exactly as found, not written to.
    assert_eq!(version_of(&db), schema::CURRENT_VERSION + 5);
}

#[test]
fn v3_converts_every_stored_path_and_keeps_the_rows() {
    let dir = tmpdir("v3");
    let db = dir.join("catalog.slcat");

    // Build a catalog the way the pre-ladder code left one: v1 schema, stamped
    // "1", with Windows-native backslashed keys.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE collections (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE COLLATE NOCASE,
              name TEXT NOT NULL, source TEXT NOT NULL DEFAULT 'registered', created_at INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE labels (slot INTEGER PRIMARY KEY, color TEXT NOT NULL, name TEXT NOT NULL);
            CREATE TABLE photos (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE COLLATE NOCASE,
              collection_id INTEGER, filename TEXT NOT NULL, mtime INTEGER, size INTEGER,
              flag INTEGER NOT NULL DEFAULT 0, label_slot INTEGER, updated_at INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE imports (key TEXT PRIMARY KEY, destination TEXT NOT NULL, imported_at TEXT NOT NULL,
              file_count INTEGER NOT NULL, verified INTEGER NOT NULL, content_hash TEXT NOT NULL,
              copies TEXT NOT NULL DEFAULT '[]');
            CREATE TABLE names (scope TEXT NOT NULL, key TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY (scope, key));
            CREATE TABLE merges (id INTEGER PRIMARY KEY, scope TEXT NOT NULL, keys TEXT NOT NULL);
            CREATE TABLE splits (scope TEXT NOT NULL, key TEXT NOT NULL, filename TEXT NOT NULL,
              PRIMARY KEY (scope, key, filename));
            CREATE TABLE piles (id INTEGER PRIMARY KEY, collection_id INTEGER NOT NULL, name TEXT,
              created_at INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE pile_members (pile_id INTEGER NOT NULL, filename TEXT NOT NULL, PRIMARY KEY (pile_id, filename));
            CREATE TABLE recents (kind TEXT NOT NULL, path TEXT NOT NULL COLLATE NOCASE,
              viewed_at INTEGER NOT NULL, PRIMARY KEY (kind, path));
            CREATE TABLE develop_edits (path TEXT PRIMARY KEY COLLATE NOCASE, params TEXT NOT NULL,
              params_version INTEGER NOT NULL DEFAULT 1, updated_at INTEGER NOT NULL,
              xmp_dirty INTEGER NOT NULL DEFAULT 1);
            INSERT INTO meta(key,value) VALUES('schema_version','1');
            INSERT INTO collections(id,path,name) VALUES(1,'E:\Photos\Shoot','Shoot');
            INSERT INTO photos(id,path,collection_id,filename) VALUES
              (1,'e:\photos\shoot\a.cr3',1,'a.cr3'),
              (2,'e:\photos\shoot\b.cr3',1,'b.cr3');
            INSERT INTO recents(kind,path,viewed_at) VALUES('photo','e:\photos\shoot\a.cr3',1);
            INSERT INTO develop_edits(path,params,updated_at) VALUES('e:\photos\shoot\a.cr3','{}',1);
            INSERT INTO names(scope,key,name) VALUES('grouping','e:\photos\shoot\a.cr3','Set A');
            INSERT INTO piles(id,collection_id,name) VALUES(1,1,'Set A');
            INSERT INTO pile_members(pile_id,filename) VALUES(1,'a.cr3');
            INSERT INTO imports(key,destination,imported_at,file_count,verified,content_hash)
              VALUES('k','E:\Photos\Shoot','2026-01-01',2,1,'h');
            "#,
        )
        .unwrap();
        // merges.keys is a JSON array, so its backslashes are doubled.
        conn.execute(
            r#"INSERT INTO merges(id,scope,keys) VALUES(1,'grouping',?1)"#,
            [r#"["e:\\photos\\shoot\\a.cr3"]"#],
        )
        .unwrap();
    }

    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);

    for (table, column) in [
        ("photos", "path"),
        ("develop_edits", "path"),
        ("recents", "path"),
        ("collections", "path"),
        ("imports", "destination"),
        ("names", "key"),
        ("merges", "keys"),
    ] {
        let n: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {table} WHERE {column} LIKE '%\\%' ESCAPE '#'"), [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(n, 0, "{table}.{column} still holds a backslash");
    }

    // Nothing dropped.
    let photos: i64 = conn.query_row("SELECT count(*) FROM photos", [], |r| r.get(0)).unwrap();
    assert_eq!(photos, 2);

    // v14: the pile's member is an entry under it; the photo in no pile has no
    // entry (not grouped yet, so the next scan groups it); the pile itself sits
    // under its collection; pile_members is gone.
    let entries: Vec<(String, i64, String, i64, Option<i64>)> = {
        let mut st = conn
            .prepare("SELECT parent_kind, parent_id, child_kind, child_id, position FROM entries ORDER BY child_kind, child_id")
            .unwrap();
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap();
        v.collect::<rusqlite::Result<_>>().unwrap()
    };
    assert_eq!(
        entries,
        [
            ("pile".to_string(), 1, "photo".to_string(), 1, Some(0)),
            ("collection".to_string(), 1, "pile".to_string(), 1, None),
        ]
    );
    let gone: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE name='pile_members'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(gone, 0, "pile_members is replaced by entries");

    // Keys are lowercased; a location keeps its case.
    let p: String =
        conn.query_row("SELECT path FROM photos WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_eq!(p, "e:/photos/shoot/a.cr3");
    let c: String =
        conn.query_row("SELECT path FROM collections WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_eq!(c, "E:/Photos/Shoot");

    // And v4 gave everything an id.
    for table in ["collections", "piles", "photos"] {
        let missing: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {table} WHERE uuid IS NULL"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(missing, 0, "{table} has rows without a uuid");
    }
}

#[test]
fn v4_ids_are_distinct() {
    let db = tmpdir("uuids").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    for i in 0..5 {
        cat.collection_add(&format!("e:/photos/shoot{i}"), &format!("Shoot {i}"), "registered")
            .unwrap();
    }
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    let total: i64 = conn.query_row("SELECT count(*) FROM collections", [], |r| r.get(0)).unwrap();
    let distinct: i64 =
        conn.query_row("SELECT count(DISTINCT uuid) FROM collections", [], |r| r.get(0)).unwrap();
    assert_eq!(total, distinct, "uuids must be unique");
    assert!(total >= 5);
}

/// CODE-REVIEW-FINDINGS.md #15: relinking a moved collection used to update
/// only `collections.path`, stranding every flag and develop edit under the
/// old folder — from the user's side, all their culling vanished.
#[test]
fn relink_moves_photos_and_edits_with_the_collection() {
    let db = tmpdir("relink").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();

    cat.collection_add(r"E:\Photos\Shoot", "Shoot", "registered").unwrap();
    cat.set_flag(r"E:\Photos\Shoot\a.cr3", 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    cat.set_flag(r"E:\Photos\Shoot\sub\b.cr3", -1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    cat.develop_set(r"E:\Photos\Shoot\a.cr3", "{\"exposure\":1.0}").unwrap();
    cat.record_recent("photo", r"E:\Photos\Shoot\a.cr3", 20).unwrap();

    // A neighbouring collection must not be dragged along (the #8 boundary).
    cat.collection_add(r"E:\Photos\Shoot2", "Shoot2", "registered").unwrap();
    cat.set_flag(r"E:\Photos\Shoot2\z.cr3", 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();

    cat.collection_relink(r"E:\Photos\Shoot", r"F:\Archive\Shoot").unwrap();

    let moved = cat.flags_under(r"F:\Archive\Shoot").unwrap();
    assert_eq!(moved.len(), 2, "both flags follow the collection");
    assert_eq!(moved["f:/archive/shoot/a.cr3"], 1);
    assert_eq!(moved["f:/archive/shoot/sub/b.cr3"], -1, "subfolders keep their tail");
    assert!(cat.flags_under(r"E:\Photos\Shoot").unwrap().is_empty(), "nothing left behind");

    assert!(cat.develop_get(r"F:\Archive\Shoot\a.cr3").unwrap().is_some(), "edit follows too");

    let neighbour = cat.flags_under(r"E:\Photos\Shoot2").unwrap();
    assert_eq!(neighbour.len(), 1, "the sibling collection is untouched");
}
