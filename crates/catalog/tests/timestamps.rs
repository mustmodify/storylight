//! Tests for the v5 timestamp convention: every table carries `created_at`
//! and `updated_at`, and the database maintains them rather than the caller.
//!
//! The properties worth protecting are that a stamp appears without anyone
//! asking, that `created_at` is written exactly once, and — the subtle one —
//! that a bookkeeping write is not mistaken for a modification, because two
//! of these columns are version tokens the XMP sidecar drain compares.

use rusqlite::Connection;
use storylight_catalog::{schema, Catalog};

fn tmpdir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-stamp-test-{name}"));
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

/// Every table in the catalog. Spelled out rather than read from
/// `sqlite_master` so a table added without timestamps fails this test
/// instead of quietly escaping it.
const ALL_TABLES: &[&str] = &[
    "meta",
    "settings",
    "collections",
    "labels",
    "photos",
    "imports",
    "names",
    "merges",
    "splits",
    "piles",
    "pile_members",
    "recents",
    "develop_edits",
];

/// The v1-shaped catalog the pre-ladder code left behind: no `created_at`
/// except on the two tables that had one, and rows carrying timestamps of
/// their own under other names.
const LEGACY_SCHEMA: &str = r#"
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
INSERT INTO collections(id,path,name) VALUES(1,'e:/photos/shoot','Shoot');
INSERT INTO photos(id,path,collection_id,filename,updated_at) VALUES
  (1,'e:/photos/shoot/a.cr3',1,'a.cr3',777);
INSERT INTO recents(kind,path,viewed_at) VALUES('photo','e:/photos/shoot/a.cr3',12345);
INSERT INTO develop_edits(path,params,updated_at) VALUES('e:/photos/shoot/a.cr3','{}',999000);
INSERT INTO names(scope,key,name) VALUES('grouping','e:/photos/shoot/a.cr3','Set A');
INSERT INTO imports(key,destination,imported_at,file_count,verified,content_hash)
  VALUES('k','e:/photos/shoot','2026-01-01 12:00:00',2,1,'h');
"#;

#[test]
fn every_table_has_both_stamps() {
    let db = tmpdir("columns").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    for t in ALL_TABLES {
        for column in ["created_at", "updated_at"] {
            let present: i64 = conn
                .query_row(
                    "SELECT count(*) FROM pragma_table_info(?1) WHERE name=?2",
                    rusqlite::params![t, column],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(present, 1, "{t} has no {column}");
        }
    }
}

#[test]
fn an_insert_is_stamped_and_only_a_real_update_bumps_it() {
    let db = tmpdir("stamps").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    cat.collection_add("e:/photos/shoot", "Shoot", "registered").unwrap();
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    let (created, updated) = stamps(&conn, "SELECT created_at, updated_at FROM collections WHERE id=1");
    assert!(created > 0, "an insert must stamp created_at");
    assert_eq!(created, updated, "an untouched row's stamps match");

    // Backdate both, so the bump is visible without depending on the clock
    // ticking over a whole second mid-test.
    conn.execute("UPDATE collections SET created_at=1000, updated_at=1000 WHERE id=1", []).unwrap();
    conn.execute("UPDATE collections SET name='Renamed' WHERE id=1", []).unwrap();

    let (created, updated) = stamps(&conn, "SELECT created_at, updated_at FROM collections WHERE id=1");
    assert_eq!(created, 1000, "created_at is written once and never again");
    assert!(updated > 1000, "an update must bump updated_at (got {updated})");
}

#[test]
fn a_writer_can_still_set_updated_at_itself() {
    let db = tmpdir("explicit").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    cat.collection_add("e:/photos/shoot", "Shoot", "registered").unwrap();
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    conn.execute("UPDATE collections SET name='Renamed', updated_at=4242 WHERE id=1", []).unwrap();
    let updated: i64 =
        conn.query_row("SELECT updated_at FROM collections WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_eq!(updated, 4242, "an explicit stamp wins over the trigger");
}

/// The sidecar drain reads `photos.updated_at`, writes the XMP, then clears
/// `xmp_dirty` only if the stamp still matches what it read — and the
/// reconcile pass compares that stamp against the sidecar's mtime to decide
/// which side is newer. If clearing the dirty bit bumped the stamp, a
/// bookkeeping write would read as an edit and the catalog would win
/// conflicts it should lose.
#[test]
fn clearing_the_dirty_bit_is_not_a_modification() {
    let db = tmpdir("bookkeeping").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    cat.set_flag("e:/photos/shoot/a.cr3", 1).unwrap();
    cat.develop_set("e:/photos/shoot/a.cr3", "{}").unwrap();
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    for t in ["photos", "develop_edits"] {
        conn.execute(
            &format!("UPDATE {t} SET updated_at=1000 WHERE path='e:/photos/shoot/a.cr3'"),
            [],
        )
        .unwrap();
        conn.execute(
            &format!("UPDATE {t} SET xmp_dirty=0 WHERE path='e:/photos/shoot/a.cr3'"),
            [],
        )
        .unwrap();
        let updated: i64 = conn
            .query_row(
                &format!("SELECT updated_at FROM {t} WHERE path='e:/photos/shoot/a.cr3'"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(updated, 1000, "clearing {t}.xmp_dirty must not bump updated_at");
    }

    // ...but an actual edit to the same row still does.
    conn.execute("UPDATE photos SET flag=-1 WHERE path='e:/photos/shoot/a.cr3'", []).unwrap();
    let updated: i64 = conn
        .query_row("SELECT updated_at FROM photos WHERE path='e:/photos/shoot/a.cr3'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(updated > 1000, "a flag change is a modification");
}

/// `develop_edits.updated_at` is the one column in milliseconds; the trigger
/// has to respect that or the drain's exact comparison breaks.
#[test]
fn develop_edits_stays_in_milliseconds() {
    let db = tmpdir("millis").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    cat.develop_set("e:/photos/shoot/a.cr3", "{}").unwrap();
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    conn.execute("UPDATE develop_edits SET updated_at=1000", []).unwrap();
    conn.execute(r#"UPDATE develop_edits SET params='{"exposure":1.0}'"#, []).unwrap();

    let (millis, secs) = stamps(&conn, "SELECT updated_at, unixepoch() FROM develop_edits");
    assert!(
        millis > (secs - 5) * 1000 && millis < (secs + 5) * 1000,
        "expected ~{}ms, got {millis}",
        secs * 1000
    );
}

#[test]
fn a_legacy_catalog_is_backfilled_from_the_stamps_it_already_had() {
    let db = tmpdir("backfill").join("catalog.slcat");
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(LEGACY_SCHEMA).unwrap();
    }

    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);

    // No row anywhere is left without both stamps.
    for t in ALL_TABLES {
        let null: i64 = conn
            .query_row(
                &format!("SELECT count(*) FROM {t} WHERE created_at IS NULL OR updated_at IS NULL"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(null, 0, "{t} has rows with a NULL stamp after migrating");
    }

    // A timestamp the table already had beats "now" as a created_at.
    // 2026-01-01 12:00:00 read as UTC.
    let imported: i64 =
        conn.query_row("SELECT created_at FROM imports WHERE key='k'", [], |r| r.get(0)).unwrap();
    assert_eq!(imported, 1767268800, "imports.created_at comes from imported_at");
    let viewed: i64 = conn
        .query_row("SELECT created_at FROM recents WHERE kind='photo'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(viewed, 12345, "recents.created_at comes from viewed_at");

    // An existing updated_at is never overwritten — including the one that is
    // in milliseconds and would be mangled by a seconds stamp.
    let photo: i64 =
        conn.query_row("SELECT updated_at FROM photos WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_eq!(photo, 777, "photos.updated_at is left as it was");
    let edit: i64 =
        conn.query_row("SELECT updated_at FROM develop_edits", [], |r| r.get(0)).unwrap();
    assert_eq!(edit, 999000, "develop_edits.updated_at is left as it was");
}

fn stamps(conn: &Connection, sql: &str) -> (i64, i64) {
    conn.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
}
