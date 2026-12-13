//! #1073 slice A: the Keep flag in the catalog (schema v37). `photos.flag` allows 2 (Keep) beside -1, 0 and 1, which means rebuilding the
//! `photos` table (a CHECK cannot be altered). The rebuild must lose nothing: the rows, the rows that hang off a photo (mask rasters are
//! deleted with their photo, so a careless DROP would take them), every trigger and every index, and the file must stay sound.

mod common;
use common::{tmp, version_of};

use rusqlite::Connection;
use std::collections::BTreeSet;
use storylight_catalog::{schema, Actor, Catalog, SeqId};

/// Every trigger and index on `photos`, as the catalog stores them (name and text).
fn photos_objects(conn: &Connection) -> BTreeSet<(String, String)> {
    let mut st = conn
        .prepare("SELECT name, sql FROM sqlite_master WHERE tbl_name='photos' AND type IN ('trigger','index') AND sql IS NOT NULL")
        .unwrap();
    st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap().map(|r| r.unwrap()).collect()
}

fn v36_catalog(name: &str) -> std::path::PathBuf {
    let db = tmp(name);
    let mut conn = Connection::open(&db).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    schema::migrate_to(&mut conn, &db, 36).unwrap();
    conn.execute_batch(
        "INSERT INTO collections(id, path, name, source) VALUES(1, 'e:/shoot', 'Shoot', 'import');
         INSERT INTO photos(id, path, collection_id, filename, flag) VALUES(1, 'e:/shoot/a.cr3', 1, 'a.cr3', 1);
         INSERT INTO photos(id, path, collection_id, filename, flag) VALUES(2, 'e:/shoot/b.cr3', 1, 'b.cr3', -1);
         INSERT INTO photos(id, path, collection_id, filename, flag) VALUES(3, 'e:/shoot/c.cr3', 1, 'c.cr3', 0);
         INSERT INTO mask_rasters(id, photo_id, w, h, alpha) VALUES('m1', 2, 1, 1, x'ff');",
    )
    .unwrap();
    db
}

#[test]
fn a_v36_catalog_opens_with_every_photo_raster_trigger_and_index_kept() {
    let db = v36_catalog("keep-migrate");
    let before = {
        let conn = Connection::open(&db).unwrap();
        photos_objects(&conn)
    };
    assert!(before.len() >= 5, "the photos table has triggers and an index to lose: {before:?}");
    assert_eq!(version_of(&db), 36);

    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    drop(cat);
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);
    assert!(schema::CURRENT_VERSION >= 37, "Keep arrived with schema 37");

    let conn = Connection::open(&db).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(photos_objects(&conn), before, "every trigger and index is back, with the same text");
    let rows: Vec<(i64, i64)> = conn
        .prepare("SELECT id, flag FROM photos ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(rows, vec![(1, 1), (2, -1), (3, 0)], "the rows and their flags are as they were (an old 0 now reads as undecided)");
    let rasters: i64 = conn.query_row("SELECT count(*) FROM mask_rasters", [], |r| r.get(0)).unwrap();
    assert_eq!(rasters, 1, "a raster hangs off its photo by a cascade: the rebuild must not have taken it");
    let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(check, "ok");
    let broken: i64 = conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
    assert_eq!(broken, 0, "no row points at a photo that is gone");
    // the stored words: 2 is allowed, 3 is not, and a delete still cascades to the raster
    conn.execute("UPDATE photos SET flag=2 WHERE id=3", []).unwrap();
    assert!(conn.execute("UPDATE photos SET flag=3 WHERE id=3", []).is_err(), "only -1, 0, 1 and 2 are flags");
    conn.execute("DELETE FROM photos WHERE id=2", []).unwrap();
    let rasters: i64 = conn.query_row("SELECT count(*) FROM mask_rasters", [], |r| r.get(0)).unwrap();
    assert_eq!(rasters, 0, "the cascade still works on the new table");
}

#[test]
fn a_keep_is_stored_and_listed_as_2_and_a_value_that_is_no_flag_is_held_to_the_nearest() {
    let (cat, _) = Catalog::open_at(&tmp("keep-store"), None).unwrap();
    let by = || (Actor::User, SeqId::next());
    let (a, s) = by();
    cat.set_flag("e:/shoot/k.cr3", 2, a, s).unwrap();
    assert_eq!(cat.flags_under("e:/shoot").unwrap().get("e:/shoot/k.cr3"), Some(&2), "a Keep is not clamped to a pick");
    let (a, s) = by();
    cat.set_flag("e:/shoot/k.cr3", 5, a, s).unwrap();
    assert_eq!(cat.flags_under("e:/shoot").unwrap().get("e:/shoot/k.cr3"), Some(&2), "a value that is no flag is held to the nearest one, never stored");
}

/// How long the rebuild holds the open, at 100k and at 300k photos (`STORYLIGHT_KEEP_ROWS` to choose): a number for the board, not a gate.
#[test]
#[ignore = "a timing: run by hand with --ignored --nocapture"]
fn the_rebuild_time_at_many_photos() {
    let rows: i64 = std::env::var("STORYLIGHT_KEEP_ROWS").ok().and_then(|v| v.parse().ok()).unwrap_or(100_000);
    let db = tmp("keep-time");
    {
        let mut conn = Connection::open(&db).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        schema::migrate_to(&mut conn, &db, 36).unwrap();
        conn.execute_batch("INSERT INTO collections(id, path, name, source) VALUES(1, 'e:/shoot', 'Shoot', 'import');").unwrap();
        let tx = conn.transaction().unwrap();
        {
            let mut st = tx.prepare("INSERT INTO photos(path, collection_id, filename, flag, caption, tags) VALUES(?1, 1, ?2, ?3, 'a caption of some length', 'tag one, tag two')").unwrap();
            for i in 0..rows {
                st.execute(rusqlite::params![format!("e:/shoot/img_{i:07}.cr3"), format!("img_{i:07}.cr3"), (i % 3) - 1]).unwrap();
            }
        }
        tx.commit().unwrap();
    }
    let size = std::fs::metadata(&db).unwrap().len();
    let t = std::time::Instant::now();
    let mut conn = Connection::open(&db).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    schema::migrate(&mut conn, &db).unwrap();
    println!("KEEPTIME rows={rows} file={} MB migrate(backup+rebuild)={:?}", size / 1_000_000, t.elapsed());
    let n: i64 = conn.query_row("SELECT count(*) FROM photos", [], |r| r.get(0)).unwrap();
    assert_eq!(n, rows);
}
