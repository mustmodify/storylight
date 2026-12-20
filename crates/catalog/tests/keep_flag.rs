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
    drop(conn);
    // This build's base schema text already says (-1,0,1,2), so a catalog made by the ladder up to 36 would not need the rebuild at all. What a
    // real v36 file has is the old text: put it back (stored text only; a new connection reads it, so a Keep is refused until the step has run).
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch("PRAGMA writable_schema=ON;").unwrap();
    let n = conn.execute("UPDATE sqlite_master SET sql = replace(sql, 'flag IN (-1,0,1,2)', 'flag IN (-1,0,1)') WHERE type='table' AND name='photos'", []).unwrap();
    assert_eq!(n, 1);
    conn.execute_batch("PRAGMA writable_schema=OFF;").unwrap();
    drop(conn);
    let check: String = Connection::open(&db).unwrap().query_row("SELECT sql FROM sqlite_master WHERE name='photos'", [], |r| r.get(0)).unwrap();
    assert!(check.contains("flag IN (-1,0,1)") && !check.contains("(-1,0,1,2)"), "the fixture has the v36 CHECK text: {check}");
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
    // the search index still finds a photo by its name and its caption, and an edit of the caption still reaches it (photos_fts_au is back)
    let hits = |q: &str| -> i64 { conn.query_row("SELECT count(*) FROM photos_fts WHERE photos_fts MATCH ?1", [q], |r| r.get(0)).unwrap() };
    assert_eq!(hits("\"c.cr3\""), 1, "found by filename after the rebuild");
    conn.execute("UPDATE photos SET caption='a heron at dawn' WHERE id=3", []).unwrap();
    assert_eq!(hits("heron"), 1, "the update trigger fires on the new table");
    conn.execute("INSERT INTO photos_fts(photos_fts) VALUES('integrity-check')", []).unwrap();
    conn.execute("DELETE FROM photos WHERE id=2", []).unwrap();
    let rasters: i64 = conn.query_row("SELECT count(*) FROM mask_rasters", [], |r| r.get(0)).unwrap();
    assert_eq!(rasters, 0, "the cascade still works on the new table");
}

/// The second open is a no-op, and a catalog that already has a row pointing at a photo that is gone still migrates (the orphan stays: the step
/// neither fixes nor fails on what was there before it).
/// A photos table whose CHECK is spelled some other way is not rebuilt on a guess: the open stops with the stored text, the catalog is left as it
/// was (still version 36, rows and all) and is not set aside, because the failed step was never a damaged file (Dev-3's skeptic note on #1073 A).
#[test]
fn an_unexpected_check_spelling_stops_the_open_with_the_stored_text_and_changes_nothing() {
    let db = v36_catalog("keep-odd-check");
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("PRAGMA writable_schema=ON;").unwrap();
        let n = conn.execute("UPDATE sqlite_master SET sql = replace(sql, 'flag IN (-1,0,1)', 'flag IN (-1, 0, 1)') WHERE type='table' AND name='photos'", []).unwrap();
        assert_eq!(n, 1);
        conn.execute_batch("PRAGMA writable_schema=OFF;").unwrap();
    }
    let err = match Catalog::open_at(&db, None) {
        Ok(_) => {
            let c = Connection::open(&db).unwrap();
            let sql: String = c.query_row("SELECT sql FROM sqlite_master WHERE name='photos'", [], |r| r.get(0)).unwrap();
            panic!("an unexpected CHECK spelling must stop the open; version {} and the stored text {sql}", version_of(&db))
        }
        Err(e) => format!("{e:#}"),
    };
    assert!(err.contains("flag IN (-1, 0, 1)"), "the message carries the stored text: {err}");
    assert_eq!(version_of(&db), 36, "the step was not stamped");
    let conn = Connection::open(&db).unwrap();
    let rows: i64 = conn.query_row("SELECT count(*) FROM photos", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 3, "every photo is still there");
    let aside = std::fs::read_dir(db.parent().unwrap()).unwrap().filter_map(|e| e.ok()).any(|e| { let n = e.file_name().to_string_lossy().to_string(); n.contains("keep-odd-check") && n.contains(".corrupt-") });
    assert!(!aside, "a refused migration is not a damaged catalog and is not set aside");
}

#[test]
fn an_old_orphan_does_not_fail_the_step_and_a_second_open_changes_nothing() {
    let db = v36_catalog("keep-orphan");
    {
        let conn = Connection::open(&db).unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute("INSERT INTO mask_rasters(id, photo_id, w, h, alpha) VALUES('orphan', 999, 1, 1, x'00')", []).unwrap();
    }
    drop(Catalog::open_at(&db, None).unwrap());
    let objects = |db: &std::path::Path| photos_objects(&Connection::open(db).unwrap());
    let after_first = objects(&db);
    drop(Catalog::open_at(&db, None).unwrap());
    assert_eq!(objects(&db), after_first, "the second open leaves the table as it was");
    let conn = Connection::open(&db).unwrap();
    let kept: i64 = conn.query_row("SELECT count(*) FROM mask_rasters WHERE id='orphan'", [], |r| r.get(0)).unwrap();
    assert_eq!(kept, 1, "the old orphan is still there");
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);
}

#[test]
fn a_keep_is_stored_and_listed_as_2_and_a_value_that_is_no_flag_is_held_to_the_nearest() {
    let (cat, _) = Catalog::open_at(&tmp("keep-store"), None).unwrap();
    let by = || (Actor::User, SeqId::next());
    let (a, s) = by();
    cat.set_flag(&storylight_ingest::location::File::parse("e:/shoot/k.cr3").unwrap(), 2, a, s).unwrap();
    assert_eq!(cat.flags_under("e:/shoot").unwrap().get("e:/shoot/k.cr3"), Some(&2), "a Keep is not clamped to a pick");
    let (a, s) = by();
    cat.set_flag(&storylight_ingest::location::File::parse("e:/shoot/k.cr3").unwrap(), 5, a, s).unwrap();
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
        // the old CHECK text, as in v36_catalog: without it the step finds nothing to rebuild and the number is only the backup
        conn.execute_batch("PRAGMA writable_schema=ON;").unwrap();
        conn.execute("UPDATE sqlite_master SET sql = replace(sql, 'flag IN (-1,0,1,2)', 'flag IN (-1,0,1)') WHERE type='table' AND name='photos'", []).unwrap();
        conn.execute_batch("PRAGMA writable_schema=OFF;").unwrap();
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

/// A rehearsal of v37 on a COPY of a real catalog (`STORYLIGHT_KEEP_COPY` names the copy; it is migrated in place, so never the live file):
/// the photo count, every table's row count before and after, integrity, foreign keys and the time. Run by hand.
#[test]
#[ignore = "a rehearsal on a copy of a real catalog: run by hand with STORYLIGHT_KEEP_COPY"]
fn rehearse_the_rebuild_on_a_copy() {
    let Ok(path) = std::env::var("STORYLIGHT_KEEP_COPY") else { panic!("STORYLIGHT_KEEP_COPY is not set") };
    let db = std::path::PathBuf::from(path);
    let counts = |conn: &Connection| -> Vec<(String, i64)> {
        let names: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '%\\_fts\\_%' ESCAPE '\\' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        names.into_iter().filter_map(|n| conn.query_row(&format!("SELECT count(*) FROM \"{n}\""), [], |r| r.get::<_, i64>(0)).ok().map(|c| (n, c))).collect()
    };
    let mut conn = Connection::open(&db).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    let before = counts(&conn);
    let objects_before = photos_objects(&conn);
    let orphans_before: i64 = conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
    let flags_before: Vec<(i64, i64)> = conn.prepare("SELECT flag, count(*) FROM photos GROUP BY flag ORDER BY flag").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
    // the backup the ladder takes first is a VACUUM INTO of the whole file: time one on its own, to tell it from the rebuild
    let side = db.with_extension("vacuum-timing");
    let _ = std::fs::remove_file(&side);
    let t = std::time::Instant::now();
    conn.execute("VACUUM INTO ?1", [side.to_string_lossy().as_ref()]).unwrap();
    let backup_alone = t.elapsed();
    let _ = std::fs::remove_file(&side);
    let t = std::time::Instant::now();
    schema::migrate(&mut conn, &db).unwrap();
    let took = t.elapsed();
    println!("REHEARSAL a VACUUM INTO of the same file alone: {backup_alone:?}");
    let after = counts(&conn);
    let keys_on: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
    let orphans_after: i64 = conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    let flags_after: Vec<(i64, i64)> = conn.prepare("SELECT flag, count(*) FROM photos GROUP BY flag ORDER BY flag").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
    println!("REHEARSAL photos={} migrate(backup+rebuild)={took:?} keys_on_after={keys_on} orphans {orphans_before}->{orphans_after} integrity={integrity}", before.iter().find(|c| c.0 == "photos").map_or(0, |c| c.1));
    println!("REHEARSAL flags before {flags_before:?} after {flags_after:?}");
    println!("REHEARSAL tables equal: {} ({} tables); photos objects equal: {}", before == after, before.len(), photos_objects(&conn) == objects_before);
    for (b, a) in before.iter().zip(after.iter()) {
        if b != a {
            println!("REHEARSAL DIFF {b:?} -> {a:?}");
        }
    }
    assert_eq!(before, after);
    assert_eq!(integrity, "ok");
    assert!(orphans_after <= orphans_before);
}

/// A catalog walked up from the first versions has no CHECK on `photos.flag` at all (only a table made from the later full text has one), so it already takes a 2:
/// v37 has nothing to rebuild and must stamp 37, not stop (Dev-1 found the schema ladder tests failing on this after merging #1073).
#[test]
fn a_photos_table_with_no_flag_check_opens_at_37_untouched_and_takes_a_keep() {
    let db = v36_catalog("keep-no-check");
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("PRAGMA writable_schema=ON;").unwrap();
        let n = conn.execute("UPDATE sqlite_master SET sql = replace(sql, ' CHECK (flag IN (-1,0,1))', '') WHERE type='table' AND name='photos'", []).unwrap();
        assert_eq!(n, 1);
        conn.execute_batch("PRAGMA writable_schema=OFF;").unwrap();
    }
    let before = {
        let conn = Connection::open(&db).unwrap();
        let sql: String = conn.query_row("SELECT sql FROM sqlite_master WHERE name='photos'", [], |r| r.get(0)).unwrap();
        assert!(!sql.contains("flag IN ("), "the fixture has no flag CHECK: {sql}");
        (sql, photos_objects(&conn))
    };
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    drop(cat);
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);
    let conn = Connection::open(&db).unwrap();
    let sql: String = conn.query_row("SELECT sql FROM sqlite_master WHERE name='photos'", [], |r| r.get(0)).unwrap();
    assert_eq!((sql, photos_objects(&conn)), before, "the table is not rebuilt: its text, triggers and indexes are as they were");
    conn.execute("UPDATE photos SET flag=2 WHERE id=3", []).unwrap();
    let n: i64 = conn.query_row("SELECT count(*) FROM photos", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 3);
}
