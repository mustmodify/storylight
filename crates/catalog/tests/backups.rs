//! Catalog backups (#88): the folder, the checks, retention over ten days, the migration copy and the one-time move.
//! Temp catalogs only.

use chrono::NaiveDateTime;
use std::path::{Path, PathBuf};
use storylight_catalog::backup::{self, Why};
use storylight_catalog::Catalog;

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-backups-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn at(s: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

const IMG: &str = r"E:\Photography\2026\Backup\IMG_0001.CR3";

/// A write still in the WAL is in the copy: it is a snapshot of the whole catalog.
#[test]
fn a_backup_includes_a_write_still_in_the_wal() {
    let d = scratch("wal");
    let (cat, _) = Catalog::open_at(&d.join("catalog.slcat"), None, None).unwrap();
    cat.develop_set(IMG, r#"{"exposure":0.5}"#).unwrap();
    let file = cat.backup(Why::Exit).unwrap();
    let copy = rusqlite::Connection::open_with_flags(&file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let n: i64 = copy.query_row("SELECT count(*) FROM develop_edits", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1, "the backup holds the edit");
    let _ = std::fs::remove_dir_all(&d);
}

/// A copy that is cut off or damaged fails the check and is never given a name; the old ones stay.
#[test]
fn a_damaged_copy_fails_the_check_and_leaves_the_old_ones() {
    let d = scratch("damaged");
    let (cat, _) = Catalog::open_at(&d.join("catalog.slcat"), None, None).unwrap();
    let good = cat.backup(Why::Exit).unwrap();
    // a truncated copy of a real backup does not verify
    let bytes = std::fs::read(&good).unwrap();
    let cut = d.join("cut.slcat");
    std::fs::write(&cut, &bytes[..bytes.len() / 3]).unwrap();
    assert!(backup::verify(&cut).is_err(), "a copy cut to a third is refused");
    std::fs::write(&cut, b"this is not a database, only text long enough to look like a page of one").unwrap();
    assert!(backup::verify(&cut).is_err(), "garbage is refused");
    assert!(backup::verify(&good).is_ok());
    // a backup that cannot be made (its working name is taken by a folder) fails, leaves no new file, touches nothing old
    let dir = backup::dir_of(&d.join("catalog.slcat"));
    std::fs::create_dir(dir.join("new.tmp")).unwrap();
    assert!(cat.backup(Why::Startup).is_err());
    let _ = std::fs::remove_dir(dir.join("new.tmp"));
    assert_eq!(backup::list(&dir).len(), 1, "only the good one");
    assert_eq!(std::fs::read(&good).unwrap(), bytes);
    let _ = std::fs::remove_dir_all(&d);
}

/// Ten days with a startup and two exits a day, and a migration copy every other day: exactly the set the plan keeps.
#[test]
fn ten_days_of_backups_keep_the_planned_set() {
    let d = scratch("ten-days");
    let db = d.join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    drop(cat);
    let conn = rusqlite::Connection::open(&db).unwrap();
    let mut last = at("2026-10-01 00:00:00");
    for day in 1..=10 {
        for (h, why) in [(9, Why::Startup), (13, Why::Exit), (18, Why::Exit)] {
            last = at(&format!("2026-10-{day:02} {h:02}:00:00"));
            backup::make(&conn, &db, why, last).unwrap();
        }
        if day % 2 == 0 {
            backup::make(&conn, &db, Why::Pre(18 + day / 2), at(&format!("2026-10-{day:02} 07:00:00"))).unwrap();
        }
    }
    let got: Vec<String> = names(&backup::dir_of(&db));
    let mut want = vec![
        "catalog-2026-10-10-180000-exit.slcat".to_string(),
        "catalog-2026-10-10-130000-exit.slcat".into(),
        "catalog-2026-10-10-090000-startup.slcat".into(),
    ];
    for d in 4..=9 {
        want.push(format!("catalog-2026-10-{d:02}-180000-exit.slcat"));
    }
    // the pre-migration copies were made on Oct 2, 4, 6, 8 and 10 as v19..v23: the last three
    for (day, v) in [(6, 21), (8, 22), (10, 23)] {
        want.push(format!("catalog-2026-10-{day:02}-070000-pre-v{v}.slcat"));
    }
    want.sort();
    assert_eq!(got, want);
    let _ = last;
    let _ = std::fs::remove_dir_all(&d);
}

/// A catalog at an older schema version, opened: the copy before the migration lands in catalog-backups\.
#[test]
fn the_migration_copy_goes_into_the_folder() {
    let d = scratch("migration");
    let db = d.join("catalog.slcat");
    {
        let mut conn = rusqlite::Connection::open(&db).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        storylight_catalog::schema::migrate_to(&mut conn, &db, storylight_catalog::schema::CURRENT_VERSION - 1).unwrap();
    }
    let (_cat, _) = Catalog::open_at(&db, None, None).unwrap();
    let found = backup::list(&backup::dir_of(&db));
    let pre: Vec<_> = found.iter().filter(|b| b.why == Why::Pre(storylight_catalog::schema::CURRENT_VERSION)).collect();
    assert_eq!(pre.len(), 1, "{found:?}");
    assert!(backup::verify(&pre[0].path).is_ok(), "and it is a whole catalog");
    assert!(!d.join(format!("catalog.slcat.pre-v{}", storylight_catalog::schema::CURRENT_VERSION)).exists(), "none beside the catalog");
    let _ = std::fs::remove_dir_all(&d);
}

/// The files an older build left beside the catalog move into the folder under the new names; the migration copies beyond
/// the last three are pruned, and a stray -wal of one is deleted.
#[test]
fn the_old_files_move_into_the_folder_once_and_are_pruned() {
    let d = scratch("adopt");
    for n in ["bak1", "bak2", "bak3", "pre-v10", "pre-v11", "pre-v12", "pre-v13", "pre-v14", "pre-v14-wal", "pre-v14-shm"] {
        std::fs::write(d.join(format!("catalog.slcat.{n}")), format!("old {n}")).unwrap();
    }
    std::fs::write(d.join("catalog.slcat.corrupt-20260901-181738"), b"set aside").unwrap();
    let db = d.join("catalog.slcat");
    let (_cat, _) = Catalog::open_at(&db, None, None).unwrap();
    let left: Vec<String> = names(&d).into_iter().filter(|n| n.starts_with("catalog.slcat.")).collect();
    assert_eq!(left, vec!["catalog.slcat.corrupt-20260901-181738".to_string()], "only the set-aside catalog stays beside it");
    let found = backup::list(&backup::dir_of(&db));
    let pre: Vec<i64> = found.iter().filter_map(|b| if let Why::Pre(n) = b.why { Some(n) } else { None }).collect();
    assert_eq!(pre, vec![14, 13, 12], "the last three migration copies");
    assert_eq!(found.iter().filter(|b| b.why == Why::Exit).count(), 3, "the three generations, as exit copies");
    for b in &found {
        let text = std::fs::read_to_string(&b.path).unwrap();
        assert!(text.starts_with("old "), "the moved file's own content: {text}");
    }
    let _ = std::fs::remove_dir_all(&d);
}
