//! Tests for the migration ladder (CODE-REVIEW-FINDINGS.md #12).
//!
//! The properties here are the ones whose absence caused the original bug: a
//! version that is actually read, stamped only on success, never lowered, and
//! never applied twice.

mod common;
use common::{tmpdir, version_of};

use rusqlite::Connection;
use storylight_catalog::{schema, Catalog};

/// The v1 schema the pre-ladder code left behind.
const V1_SCHEMA: &str = r#"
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
"#;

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

/// CAT-43: a schema_version that is present but not a number is a damaged file and is said so; it is not read as "no version" (0),
/// which would run the whole ladder over a catalog that is already migrated.
#[test]
fn a_schema_version_that_is_not_a_number_is_refused_by_name() {
    let db = tmpdir("badversion").join("catalog.slcat");
    drop(Catalog::open_at(&db, None, None).unwrap());
    Connection::open(&db).unwrap().execute("UPDATE meta SET value='twenty' WHERE key='schema_version'", []).unwrap();
    let err = match Catalog::open_at(&db, None, None) {
        Ok(_) => panic!("must refuse a damaged schema_version"),
        Err(e) => e,
    };
    let msg = format!("{err:#}");
    assert!(msg.contains("schema_version") && msg.contains("not a number"), "{msg}");
}

#[test]
fn v3_converts_every_stored_path_and_keeps_the_rows() {
    let dir = tmpdir("v3");
    let db = dir.join("catalog.slcat");

    // Build a catalog the way the pre-ladder code left one: v1 schema, stamped
    // "1", with Windows-native backslashed keys.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(V1_SCHEMA).unwrap();
        conn.execute_batch(
            r#"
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

    // v14: the stack's member is an entry under it; the photo in no stack has no
    // entry (not grouped yet, so the next scan groups it); the stack itself sits
    // under its collection; stack_members is gone.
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
            ("stack".to_string(), 1, "photo".to_string(), 1, Some(0)),
            ("collection".to_string(), 1, "stack".to_string(), 1, None),
        ]
    );
    let gone: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE name='stack_members'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(gone, 0, "stack_members is replaced by entries");

    // Keys are lowercased; a location keeps its case.
    let p: String =
        conn.query_row("SELECT path FROM photos WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_eq!(p, "e:/photos/shoot/a.cr3");
    let c: String =
        conn.query_row("SELECT path FROM collections WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_eq!(c, "E:/Photos/Shoot");

    // And v4 gave everything an id.
    for table in ["collections", "stacks", "photos"] {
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

/// v14 moves stack membership into `entries` (JW's tree). The awkward rows the
/// old table allowed: a photo in two stacks (one spelling differing in case),
/// a member with no photos row, and a photo with no collection_id. The newest
/// stack wins a tie (kept stacks first), the loser is counted and, emptied,
/// removed; and none of it bumps `edited_at`, which sidecar seeding compares
/// with a sidecar's mtime (review of 921155d #1).
#[test]
fn v14_moves_memberships_into_entries_without_touching_edited_at() {
    let dir = tmpdir("v14");
    let db = dir.join("catalog.slcat");
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(V1_SCHEMA).unwrap();
        conn.execute_batch(
            r#"
            INSERT INTO meta(key,value) VALUES('schema_version','1');
            INSERT INTO collections(id,path,name) VALUES(1,'E:/Photos/Shoot','Shoot');
            INSERT INTO photos(id,path,collection_id,filename,updated_at) VALUES
              (1,'e:/photos/shoot/a.cr3',1,'a.cr3',100),
              (3,'e:/photos/shoot/c.cr3',NULL,'c.cr3',300);
            INSERT INTO piles(id,collection_id,name) VALUES(1,1,'Old'),(2,1,'New');
            INSERT INTO pile_members(pile_id,filename) VALUES
              (1,'a.cr3'),
              (2,'A.CR3'),(2,'c.cr3'),(2,'gone.cr3');
            "#,
        )
        .unwrap();
    }
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    drop(cat);
    let conn = Connection::open(&db).unwrap();

    let entries: Vec<(String, i64, String, String, Option<i64>)> = {
        let mut st = conn
            .prepare(
                "SELECT e.parent_kind, e.parent_id, e.child_kind,
                        COALESCE(ph.path, CAST(e.child_id AS TEXT)), e.position
                 FROM entries e LEFT JOIN photos ph ON e.child_kind='photo' AND ph.id=e.child_id
                 ORDER BY e.child_kind, e.position, e.child_id",
            )
            .unwrap();
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap();
        v.collect::<rusqlite::Result<_>>().unwrap()
    };
    let photo = |path: &str, pos: i64| ("stack".to_string(), 2, "photo".to_string(), path.to_string(), Some(pos));
    assert_eq!(
        entries,
        [
            photo("e:/photos/shoot/a.cr3", 0),
            photo("e:/photos/shoot/c.cr3", 1),
            photo("e:/photos/shoot/gone.cr3", 2),
            ("collection".to_string(), 1, "stack".to_string(), "2".to_string(), None),
        ],
        "the newer stack keeps a.cr3; the old one, emptied, is gone"
    );
    let stacks: i64 = conn.query_row("SELECT count(*) FROM stacks", [], |r| r.get(0)).unwrap();
    assert_eq!(stacks, 1);
    let dropped: String = conn
        .query_row("SELECT value FROM meta WHERE key='v14_dropped_memberships'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(dropped, "1");

    let c3: Option<i64> =
        conn.query_row("SELECT collection_id FROM photos WHERE id=3", [], |r| r.get(0)).unwrap();
    assert_eq!(c3, Some(1), "the photo with no collection_id gets its folder's");
    for (id, was) in [(1, 100.0), (3, 300.0)] {
        let edited: f64 = conn.query_row("SELECT edited_at FROM photos WHERE id=?1", [id], |r| r.get(0)).unwrap();
        assert_eq!(edited, was, "photo {id}: v14 leaves edited_at alone");
    }
}

/// Every table's columns (name, type, NOT NULL, default, primary key) and every index and trigger name, as one sorted list
/// of lines, so two catalogs can be compared (#386).
fn shape_of(db: &std::path::Path) -> Vec<String> {
    let conn = Connection::open(db).unwrap();
    let mut out = Vec::new();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    for t in tables {
        let mut q = conn.prepare(&format!("PRAGMA table_info('{t}')")).unwrap();
        let cols = q
            .query_map([], |r| {
                Ok(format!(
                    "table {t}.{} {} notnull={} default={:?} pk={}",
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?
                ))
            })
            .unwrap();
        out.extend(cols.map(|c| c.unwrap()));
    }
    for (kind, name) in conn
        .prepare("SELECT type, name FROM sqlite_master WHERE type IN ('index', 'trigger') AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
    {
        out.push(format!("{kind} {name}"));
    }
    out.sort();
    out
}

/// A catalog migrated from the v1 shape and a fresh one must come out the same (#386): the base `SCHEMA` text has gained
/// columns and defaults since v1 shipped, and the next column added there without a migration passes the fresh-catalog
/// tests and fails on an upgraded user's catalog (v9 was exactly that).
#[test]
fn a_catalog_migrated_from_v1_has_the_shape_of_a_fresh_one() {
    let fresh_db = tmpdir("shape-fresh").join("catalog.slcat");
    drop(Catalog::open_at(&fresh_db, None, None).unwrap());
    let old_db = tmpdir("shape-v1").join("catalog.slcat");
    {
        let conn = Connection::open(&old_db).unwrap();
        conn.execute_batch(V1_SCHEMA).unwrap();
        conn.execute_batch("INSERT INTO meta(key,value) VALUES('schema_version','1');").unwrap();
    }
    drop(Catalog::open_at(&old_db, None, None).unwrap());
    assert_eq!(version_of(&old_db), schema::CURRENT_VERSION);
    // The known difference (measured 2026-10-11; #386 closed on it 2026-10-11, Tech Lead and Code Reviewer): the base text gave every
    // table `created_at` and `updated_at` as NOT NULL with a `unixepoch()` default (and photos `edited_at`), which the v1 shape never had
    // and no migration adds, because SQLite cannot add such a column in place; removing the difference would rebuild about a dozen tables
    // for a catalog nobody has (pre-release, no back-compat). Accepted. Everything else must match, so a new column or index that only
    // the base text gets fails here.
    //
    // Also accepted, and not a difference in the result: the base text still creates `pile_members`, which v14 drops again, so a fresh
    // catalog makes the table and drops it. Taking it out of the text needs a guard in v14 (an existing arm, which is never edited), for
    // no change in what either catalog ends up with.
    let known = |l: &&String| l.contains(".created_at ") || l.contains(".updated_at ") || l.contains(".edited_at ");
    let (fresh, old) = (shape_of(&fresh_db), shape_of(&old_db));
    let only_fresh: Vec<&String> = fresh.iter().filter(|l| !old.contains(l)).filter(|l| !known(l)).collect();
    let only_old: Vec<&String> = old.iter().filter(|l| !fresh.contains(l)).filter(|l| !known(l)).collect();
    assert!(only_fresh.is_empty() && only_old.is_empty(), "fresh only: {only_fresh:#?}\nmigrated only: {only_old:#?}");
}
