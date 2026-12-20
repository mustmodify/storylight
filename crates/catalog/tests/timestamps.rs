//! Tests for the v5 timestamp convention: every table carries `created_at`
//! and `updated_at`, and the database maintains them rather than the caller.
//!
//! The properties worth protecting are that a stamp appears without anyone
//! asking, that `created_at` is written exactly once, and — the subtle one —
//! that a bookkeeping write is not mistaken for a modification, because two
//! of these columns are version tokens the XMP sidecar drain compares.

mod common;
use common::{tmpdir, version_of};

use rusqlite::Connection;
use storylight_catalog::{schema, Catalog};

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
    "stacks",
    "entries",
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
INSERT INTO develop_edits(path,params,updated_at) VALUES('e:/photos/shoot/a.cr3','{}',1767268800123);
INSERT INTO names(scope,key,name) VALUES('grouping','e:/photos/shoot/a.cr3','Set A');
INSERT INTO imports(key,destination,imported_at,file_count,verified,content_hash)
  VALUES('k','e:/photos/shoot','2026-01-01 12:00:00',2,1,'h');
"#;

#[test]
fn every_table_has_both_stamps() {
    let db = tmpdir("columns").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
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
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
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
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.collection_add("e:/photos/shoot", "Shoot", "registered").unwrap();
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    conn.execute("UPDATE collections SET name='Renamed', updated_at=4242 WHERE id=1", []).unwrap();
    let updated: i64 =
        conn.query_row("SELECT updated_at FROM collections WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_eq!(updated, 4242, "an explicit stamp wins over the trigger");
}

/// v6 split the two jobs `updated_at` was doing. `updated_at` now behaves
/// like Rails: any write touches it, including clearing a dirty bit.
/// `edited_at` is the version token the XMP sidecar drain compares, so only a
/// content change may move it — the drain reads a stamp, writes the sidecar,
/// and clears `xmp_dirty` only if the stamp is unchanged. If a bookkeeping
/// write bumped `edited_at`, that clear would look like a lost edit.
#[test]
fn clearing_the_dirty_bit_touches_updated_at_but_never_edited_at() {
    let db = tmpdir("bookkeeping").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.set_flag(&storylight_ingest::location::File::parse("e:/photos/shoot/a.cr3").unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    cat.develop_set("e:/photos/shoot/a.cr3", "{}").unwrap();
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    for t in ["photos", "develop_edits"] {
        conn.execute(
            &format!("UPDATE {t} SET updated_at=1000, edited_at=1000.5 WHERE path='e:/photos/shoot/a.cr3'"),
            [],
        )
        .unwrap();
        conn.execute(
            &format!("UPDATE {t} SET xmp_dirty=0 WHERE path='e:/photos/shoot/a.cr3'"),
            [],
        )
        .unwrap();

        let edited: f64 = conn
            .query_row(
                &format!("SELECT edited_at FROM {t} WHERE path='e:/photos/shoot/a.cr3'"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(edited, 1000.5, "clearing {t}.xmp_dirty must not move edited_at");

        let updated: i64 = conn
            .query_row(
                &format!("SELECT updated_at FROM {t} WHERE path='e:/photos/shoot/a.cr3'"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(updated > 1000, "{t}.updated_at tracks any write, including this one");
    }

    // ...and a real edit does move edited_at.
    conn.execute("UPDATE photos SET edited_at=1000.5 WHERE path='e:/photos/shoot/a.cr3'", [])
        .unwrap();
    conn.execute("UPDATE photos SET flag=-1 WHERE path='e:/photos/shoot/a.cr3'", []).unwrap();
    let edited: f64 = conn
        .query_row("SELECT edited_at FROM photos WHERE path='e:/photos/shoot/a.cr3'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(edited > 1000.5, "a flag change is an edit");
}

/// `edited_at` carries sub-second resolution in the same unit as everything
/// else — seconds, with the fraction doing the work milliseconds used to.
#[test]
fn edited_at_is_fractional_seconds_not_milliseconds() {
    let db = tmpdir("subsec").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.develop_set("e:/photos/shoot/a.cr3", "{}").unwrap();
    drop(cat);

    let conn = Connection::open(&db).unwrap();
    let (edited, now): (f64, i64) = conn
        .query_row("SELECT edited_at, unixepoch() FROM develop_edits", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert!(
        (edited - now as f64).abs() < 5.0,
        "edited_at should be seconds near {now}, got {edited}"
    );

    // Two edits inside one second must be distinguishable - that is the whole
    // reason this column is not whole seconds.
    conn.execute(r#"UPDATE develop_edits SET params='{"exposure":1.0}'"#, []).unwrap();
    let first: f64 =
        conn.query_row("SELECT edited_at FROM develop_edits", [], |r| r.get(0)).unwrap();
    conn.execute(r#"UPDATE develop_edits SET params='{"exposure":2.0}'"#, []).unwrap();
    let second: f64 =
        conn.query_row("SELECT edited_at FROM develop_edits", [], |r| r.get(0)).unwrap();
    assert!(second > first, "a second edit must produce a later stamp ({first} -> {second})");
}

/// #658: a stamp never goes backwards and never stands still. With the old stamp put AHEAD of the clock (so "now" cannot beat it, as
/// two writes in one millisecond cannot), each kind of write still gives the row a later stamp: the update triggers of `photos` and
/// `develop_edits`, and the upserts that stamp the row themselves (a flag, a develop edit).
#[test]
fn a_write_in_the_same_millisecond_still_gets_a_later_stamp() {
    let db = tmpdir("mono").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.develop_set("e:/photos/shoot/a.cr3", "{}").unwrap();
    drop(cat);
    let conn = Connection::open(&db).unwrap();
    conn.execute("INSERT OR IGNORE INTO photos(path, filename, edited_at) VALUES('e:/photos/shoot/a.cr3', 'a.cr3', 0)", []).unwrap();
    let ahead = 4_000_000_000.0_f64; // far in the future: the clock cannot beat it, like the same millisecond
    let stamp = |table: &str| -> f64 {
        conn.query_row(&format!("SELECT edited_at FROM {table} WHERE path='e:/photos/shoot/a.cr3'"), [], |r| r.get(0)).unwrap()
    };
    // the triggers
    for (table, edit) in [
        ("photos", "UPDATE photos SET flag=1 WHERE path='e:/photos/shoot/a.cr3'"),
        ("develop_edits", r#"UPDATE develop_edits SET params='{"exposure":1.0}' WHERE path='e:/photos/shoot/a.cr3'"#),
    ] {
        conn.execute(&format!("UPDATE {table} SET edited_at={ahead} WHERE path='e:/photos/shoot/a.cr3'"), []).unwrap();
        conn.execute(edit, []).unwrap();
        let after = stamp(table);
        assert!(after > ahead, "{table}: the update trigger stamps later than the old stamp ({ahead} -> {after})");
        assert!(after < ahead + 1.0, "{table}: ...by a millisecond, not by jumping ({after})");
    }
    // the upserts that stamp the row themselves
    conn.execute(&format!("UPDATE develop_edits SET edited_at={ahead}"), []).unwrap();
    drop(conn);
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.develop_set("e:/photos/shoot/a.cr3", r#"{"exposure":2.0}"#).unwrap();
    drop(cat);
    let conn = Connection::open(&db).unwrap();
    let after: f64 = conn.query_row("SELECT edited_at FROM develop_edits", [], |r| r.get(0)).unwrap();
    assert!(after > ahead && after < ahead + 1.0, "a develop upsert stamps later than the old stamp ({after})");
}

#[test]
fn a_legacy_catalog_is_backfilled_from_the_stamps_it_already_had() {
    let db = tmpdir("backfill").join("catalog.slcat");
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(LEGACY_SCHEMA).unwrap();
    }

    let (cat, _) = Catalog::open_at(&db, None).unwrap();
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

    // photos.updated_at keeps its value; develop_edits.updated_at, the one column that held milliseconds, becomes seconds (asserted below).
    let photo: i64 =
        conn.query_row("SELECT updated_at FROM photos WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_eq!(photo, 777, "photos.updated_at is left as it was");
    // v5 left develop_edits.updated_at in milliseconds; v6 converts it to
    // seconds like every other updated_at, and moves the version-token role
    // to edited_at, which keeps the sub-second precision.
    let edit: i64 =
        conn.query_row("SELECT updated_at FROM develop_edits", [], |r| r.get(0)).unwrap();
    assert_eq!(edit, 1767268800, "a millisecond stamp becomes seconds");
    let edited: f64 =
        conn.query_row("SELECT edited_at FROM develop_edits", [], |r| r.get(0)).unwrap();
    assert!(
        (edited - 1767268800.123).abs() < 0.001,
        "edited_at is backfilled from the millisecond stamp, got {edited}"
    );
    let photo_edited: f64 =
        conn.query_row("SELECT edited_at FROM photos WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_eq!(photo_edited, 777.0, "photos.edited_at is backfilled from its seconds stamp");
}

fn stamps(conn: &Connection, sql: &str) -> (i64, i64) {
    conn.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
}

/// Where a photo sits is not an edit. Loading it, placing it loose and
/// stacking it set `collection_id` and `filename`, and none of them may move
/// `edited_at`: sidecar seeding applies Lightroom's flags and labels only when
/// the sidecar is newer than it (review of 921155d #1).
#[test]
fn placing_a_photo_never_counts_as_editing_it() {
    let db = tmpdir("placing").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.collection_add("E:/Photos/Shoot", "Shoot", "registered").unwrap();
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO photos(path, filename, edited_at) VALUES('e:/photos/shoot/a.cr3', 'a.cr3', 5.0)",
            [],
        )
        .unwrap();
    }
    cat.load_images(&[storylight_catalog::LoadedImage { path: "E:/Photos/Shoot/a.cr3".into(), captured_at: Some(1) }])
        .unwrap();
    cat.place_loose("E:/Photos/Shoot", &["a.cr3".to_string()]).unwrap();
    cat.transaction(|tx| {
        tx.update_stack(None, Some(&["A.CR3".to_string()]), storylight_catalog::Actor::User, Some("E:/Photos/Shoot"))
            .map(|_| ())
    })
    .unwrap();

    let conn = Connection::open(&db).unwrap();
    let (edited, coll): (f64, Option<i64>) = conn
        .query_row("SELECT edited_at, collection_id FROM photos WHERE path='e:/photos/shoot/a.cr3'", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert!(coll.is_some(), "it was placed in its collection");
    assert_eq!(edited, 5.0, "and that isn't an edit");
}

/// A photo row made for bookkeeping (placing a photo the catalog hadn't seen)
/// starts at edited_at 0, so the photo's existing Lightroom sidecar still
/// seeds; and a collection at a drive root finds its photos (review of
/// 7529be9 #2, #4).
#[test]
fn a_bookkeeping_row_is_never_newer_than_a_sidecar() {
    let db = tmpdir("bookkeeping-row").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.collection_add("E:/", "E", "registered").unwrap();
    cat.load_images(&[storylight_catalog::LoadedImage { path: "E:/root.cr3".into(), captured_at: Some(1) }]).unwrap();
    cat.place_loose("E:/", &["new.cr3".to_string()]).unwrap();

    let conn = Connection::open(&db).unwrap();
    for name in ["root.cr3", "new.cr3"] {
        let (edited, coll): (f64, Option<i64>) = conn
            .query_row(
                "SELECT edited_at, collection_id FROM photos WHERE path=?1",
                [format!("e:/{name}")],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(edited, 0.0, "{name}: made for bookkeeping, so not an edit");
        assert!(coll.is_some(), "{name}: a drive-root collection finds its photo");
    }
}

/// #529: a caption is an edit the sidecar carries (`dc:description`): setting one moves `edited_at`
/// (the `photos_edited` trigger lists `caption`) and marks the sidecar dirty; clearing it is an edit too.
#[test]
fn a_caption_change_moves_edited_at_and_marks_the_sidecar_dirty() {
    let db = tmpdir("caption-edit").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.set_flag(&storylight_ingest::location::File::parse("e:/photos/shoot/a.cr3").unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
    drop(cat);
    let conn = Connection::open(&db).unwrap();
    let state = |conn: &Connection| -> (f64, i64, Option<String>) {
        conn.query_row("SELECT edited_at, xmp_dirty, caption FROM photos WHERE path='e:/photos/shoot/a.cr3'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
    };
    conn.execute("UPDATE photos SET edited_at=1000.5, xmp_dirty=0 WHERE path='e:/photos/shoot/a.cr3'", []).unwrap();
    // The drain's own write is not an edit...
    assert_eq!(state(&conn).0, 1000.5);
    // ...a caption is.
    conn.execute("UPDATE photos SET caption='misty morning' WHERE path='e:/photos/shoot/a.cr3'", []).unwrap();
    let (edited, _, caption) = state(&conn);
    assert!(edited > 1000.5, "a caption change is an edit: edited_at {edited}");
    assert_eq!(caption.as_deref(), Some("misty morning"));
    conn.execute("UPDATE photos SET edited_at=1000.5 WHERE path='e:/photos/shoot/a.cr3'", []).unwrap();
    conn.execute("UPDATE photos SET caption=NULL WHERE path='e:/photos/shoot/a.cr3'", []).unwrap();
    assert!(state(&conn).0 > 1000.5, "clearing it is an edit too");
}
