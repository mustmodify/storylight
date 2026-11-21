//! #864: the record of Auto's runs in the catalog (schema v35): a v34 catalog opens, keeps everything and gains the table; a run is kept once per
//! photo, listed newest first, follows its photo when the folder moves, and goes only when the user deletes them all.

mod common;
use common::{tmp, version_of};

use rusqlite::Connection;
use storylight_catalog::{schema, AutoRun, Catalog};

fn run(path: &str, at: i64, source: &str) -> AutoRun {
    AutoRun {
        path: path.into(),
        at,
        auto_version: 1,
        source: source.into(),
        options: r#"{"sliders":true,"texture":false,"pooled":false}"#.into(),
        strength: 100.0,
        proposal: r#"{"exposure":0.4,"contrast":12}"#.into(),
        reading: -0.75,
        texture: None,
    }
}

#[test]
fn a_v34_catalog_opens_keeps_its_photos_and_gains_the_record() {
    let db = tmp("auto-runs-migrate");
    {
        let mut conn = Connection::open(&db).unwrap();
        schema::migrate_to(&mut conn, &db, 34).unwrap();
        conn.execute_batch(
            "INSERT INTO collections(id, path, name, source) VALUES(1, 'e:/photography/shoot', 'Shoot', 'import');
             INSERT INTO photos(id, path, collection_id, filename) VALUES (1, 'e:/photography/shoot/a.cr3', 1, 'a.cr3');",
        )
        .unwrap();
        let has: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE name='auto_runs'", [], |r| r.get(0)).unwrap();
        assert_eq!(has, 0, "v34 has no auto_runs");
    }
    assert_eq!(version_of(&db), 34);
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);
    assert!(schema::CURRENT_VERSION >= 35, "the record arrived with schema 35");
    assert_eq!(cat.auto_runs_count().unwrap(), 0);
    let photos: i64 = Connection::open(&db).unwrap().query_row("SELECT count(*) FROM photos", [], |r| r.get(0)).unwrap();
    assert_eq!(photos, 1, "the photo is still there");
}

#[test]
fn runs_are_kept_one_row_each_listed_newest_first_and_never_overwritten() {
    let db = tmp("auto-runs-keep");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.auto_runs_add(&[run("E:/Shoot/a.CR3", 1000, "drawer"), run("E:/Shoot/b.cr3", 1000, "drawer")]).unwrap();
    cat.auto_runs_add(&[run("e:/shoot/A.cr3", 2000, "button")]).unwrap();
    assert_eq!(cat.auto_runs_count().unwrap(), 3, "a re-run adds a row and overwrites none");
    let all = cat.auto_runs_list(None, 10).unwrap();
    assert_eq!(all.iter().map(|r| r.at).collect::<Vec<_>>(), vec![2000, 1000, 1000], "newest first");
    assert_eq!(all[0].source, "button");
    assert_eq!(all[0].path, storylight_catalog::pathkey::canon("E:/Shoot/a.CR3"), "keyed by the same canonical key the develop settings use");
    let mine = cat.auto_runs_list(Some("E:/SHOOT/a.cr3"), 10).unwrap();
    assert_eq!(mine.len(), 2, "the photo's own runs, whatever the spelling of its path");
    assert_eq!(cat.auto_runs_list(None, 1).unwrap().len(), 1, "the limit");
    assert_eq!(all[0].texture, None);
    assert_eq!(all[0].reading, -0.75);
}

#[test]
fn a_run_follows_its_photo_when_the_folder_moves() {
    let db = tmp("auto-runs-move");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.auto_runs_add(&[run("E:/Old/a.cr3", 5, "tool"), run("E:/Other/b.cr3", 6, "tool")]).unwrap();
    cat.collection_relink("E:/Old", "M:/New").unwrap();
    let moved = cat.auto_runs_list(Some("M:/New/a.cr3"), 10).unwrap();
    assert_eq!(moved.len(), 1, "the run is under the new folder");
    assert!(cat.auto_runs_list(Some("E:/Old/a.cr3"), 10).unwrap().is_empty(), "and no longer under the old");
    assert_eq!(cat.auto_runs_list(Some("E:/Other/b.cr3"), 10).unwrap().len(), 1, "a photo in another folder stays");
}

#[test]
fn only_the_user_deletes_the_runs_and_deleting_none_is_fine() {
    let db = tmp("auto-runs-delete");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.auto_runs_add(&[run("E:/Old/a.cr3", 5, "tool")]).unwrap();
    assert_eq!(cat.auto_runs_delete_all().unwrap(), 1);
    assert_eq!(cat.auto_runs_count().unwrap(), 0);
    assert_eq!(cat.auto_runs_delete_all().unwrap(), 0);
}
