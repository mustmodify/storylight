//! Opening a catalog that is damaged, or only cannot be checked (#388). Temp catalogs only; nobody's real catalog is touched.

use std::path::{Path, PathBuf};
use storylight_catalog::Catalog;

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-open-recovery-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

const GARBAGE: &[u8] = b"this is not a database, it is a long enough run of bytes for sqlite to call it a file that is not a database at all";

/// A file SQLite calls damaged is set aside byte for byte (nothing deleted) and a fresh catalog takes its place. (SQLite itself
/// settles a stray -wal when the check connection closes, so a WAL is not part of this test.)
#[test]
fn a_damaged_catalog_is_set_aside_and_a_fresh_one_opens() {
    let d = scratch("damaged");
    let db = d.join("catalog.slcat");
    std::fs::write(&db, GARBAGE).unwrap();
    let (_cat, recovery) = Catalog::open_at(&db, None).unwrap();
    let note = recovery.expect("the recovery note says so");
    assert!(note.contains("set aside"), "{note}");
    let all = names(&d);
    let aside = all.iter().find(|n| n.starts_with("catalog.slcat.corrupt-")).expect("the damaged file is kept").clone();
    assert_eq!(std::fs::read(d.join(&aside)).unwrap(), GARBAGE, "byte for byte");
    assert!(all.iter().any(|n| n == "catalog.slcat"), "and a fresh catalog opened in its place: {all:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// A catalog that cannot be checked is not a damaged one: the start stops with the error and nothing is moved.
#[test]
fn a_catalog_that_cannot_be_read_is_left_alone_and_the_start_stops() {
    let d = scratch("unreadable");
    let db = d.join("catalog.slcat");
    std::fs::create_dir_all(&db).unwrap(); // SQLite cannot open a folder as a database
    let r = Catalog::open_at(&db, None);
    let msg = r.err().expect("no fresh catalog on top of something that could not be checked").to_string();
    assert!(msg.contains("could not check its catalog") && msg.contains("catalog.slcat") && msg.contains("has not been changed"), "a plain message with the place: {msg}");
    assert_eq!(names(&d), vec!["catalog.slcat".to_string()], "nothing was moved or made");
    assert!(db.is_dir());
    let _ = std::fs::remove_dir_all(&d);
}

/// A damaged catalog that cannot be moved aside stops the start too, and is not touched (no fresh catalog over it).
#[cfg(windows)]
#[test]
fn a_set_aside_that_fails_stops_the_start_and_deletes_nothing() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = scratch("rename-fails");
    let db = d.join("catalog.slcat");
    std::fs::write(&db, GARBAGE).unwrap();
    // open without FILE_SHARE_DELETE: SQLite can still read and write the file, but nobody can rename it
    let _held = std::fs::OpenOptions::new().read(true).write(true).share_mode(1 | 2).open(&db).unwrap();
    let r = Catalog::open_at(&db, None);
    let e = r.err().expect("the start stops").to_string();
    assert!(e.contains("could not be set aside"), "{e}");
    drop(_held);
    assert_eq!(std::fs::read(&db).unwrap(), GARBAGE, "the damaged file stays where it was");
    assert_eq!(names(&d), vec!["catalog.slcat".to_string()], "and nothing else was made");
    let _ = std::fs::remove_dir_all(&d);
}

/// #87: a damaged catalog leaves a note the user is shown until they dismiss it: where the damaged copy is, in words, kept in the NEW
/// catalog so it survives a restart. A sound catalog leaves none. Dismissing clears it for good and never touches the damaged file.
#[test]
fn a_damaged_catalog_leaves_a_note_that_stays_until_dismissed() {
    let d = scratch("note");
    let db = d.join("catalog.slcat");
    std::fs::write(&db, GARBAGE).unwrap();
    let aside_path;
    {
        let (cat, _) = Catalog::open_at(&db, None).unwrap();
        let note = cat.damage_note().unwrap().expect("the note is stored when the catalog was rebuilt");
        let all = names(&d);
        let aside = all.iter().find(|n| n.starts_with("catalog.slcat.corrupt-")).expect("the damaged copy").clone();
        aside_path = d.join(&aside);
        assert_eq!(note.aside, aside_path.to_string_lossy(), "the note names the damaged copy");
        assert!(!note.why.is_empty() && !note.at.is_empty());
        let text = note.text();
        assert!(text.starts_with("Storylight's catalog was damaged, so it was set aside and rebuilt from your photos and their sidecars."), "{text}");
        assert!(text.contains("may be missing") && text.ends_with(&format!("The damaged copy is kept: {}.", note.aside)), "{text}");
    }
    {
        // restarted: still there (it is in the catalog, not only in this run), and not made again
        let (cat, recovery) = Catalog::open_at(&db, None).unwrap();
        assert!(recovery.is_none(), "the second open found a sound catalog");
        assert!(cat.damage_note().unwrap().is_some(), "the note stays until it is dismissed");
        cat.dismiss_damage_note().unwrap();
        assert!(cat.damage_note().unwrap().is_none(), "dismissed");
    }
    {
        let (cat, _) = Catalog::open_at(&db, None).unwrap();
        assert!(cat.damage_note().unwrap().is_none(), "dismissed for good: a restart does not bring it back");
    }
    assert_eq!(std::fs::read(&aside_path).unwrap(), GARBAGE, "dismissing never touches the damaged copy");
    let _ = std::fs::remove_dir_all(&d);
}

/// A catalog that was never damaged shows nothing.
#[test]
fn a_sound_catalog_leaves_no_note() {
    let d = scratch("sound");
    let db = d.join("catalog.slcat");
    let (cat, recovery) = Catalog::open_at(&db, None).unwrap();
    assert!(recovery.is_none());
    assert!(cat.damage_note().unwrap().is_none());
    let _ = std::fs::remove_dir_all(&d);
}

/// A catalog made, closed, then damaged away from its first page: SQLite still reads page 1, so only the whole-file check sees it.
fn damaged_inside(tag: &str) -> (PathBuf, PathBuf) {
    let d = scratch(tag);
    let db = d.join("catalog.slcat");
    {
        let (cat, _) = Catalog::open_at(&db, None).unwrap();
        drop(cat);
    }
    let mut bytes = std::fs::read(&db).unwrap();
    let page = 4096usize;
    assert!(bytes.len() > page * 6, "the catalog has pages to damage");
    // a table page well inside the file: its cell pointers are garbage, so quick_check finds it and page 1 is untouched
    let at = (bytes.len() / page - 2) * page;
    for b in &mut bytes[at..at + page] {
        *b = 0xFF;
    }
    std::fs::write(&db, &bytes).unwrap();
    (d, db)
}

/// #949: opening does no whole-file check (it took 7.4 s on a 319 MB catalog): damage inside the file does not stop or change the open, and
/// the check that runs after the launch finds it.
#[test]
fn open_does_no_whole_file_check_and_the_background_check_finds_the_damage() {
    let (d, db) = damaged_inside("open-no-check");
    let (_cat, recovery) = Catalog::open_at(&db, None).expect("the open does not look inside the file");
    assert!(recovery.is_none(), "nothing was set aside at the open: {recovery:?}");
    assert!(names(&d).iter().all(|n| !n.contains("corrupt-")), "no set-aside: {:?}", names(&d));
    let why = Catalog::background_check(&db).unwrap().expect("the background check sees the damage");
    assert!(!why.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

/// #949: a failed background check leaves a marker, and the NEXT open sets the catalog aside and rebuilds, the same handler as an open that
/// found the damage itself; the set-aside copy is kept and the marker is gone.
#[test]
fn a_failed_background_check_makes_the_next_open_set_the_catalog_aside() {
    let d = scratch("marker");
    let db = d.join("catalog.slcat");
    {
        let (cat, _) = Catalog::open_at(&db, None).unwrap();
        drop(cat);
    }
    let before = std::fs::read(&db).unwrap();
    Catalog::record_failed_check(&db, "quick_check: row 7 missing from index").unwrap();
    assert!(names(&d).iter().any(|n| n.ends_with(".check-failed")));
    let (_cat, recovery) = Catalog::open_at(&db, None).unwrap();
    let note = recovery.expect("the marker is a verdict of damage");
    assert!(note.contains("set aside") && note.contains("row 7 missing from index"), "{note}");
    let all = names(&d);
    let aside = all.iter().find(|n| n.starts_with("catalog.slcat.corrupt-")).expect("the damaged catalog is kept").clone();
    assert_eq!(std::fs::read(d.join(&aside)).unwrap().len(), before.len(), "the set-aside copy is the catalog that was marked, whole");
    assert!(all.iter().all(|n| !n.ends_with(".check-failed")), "the marker is gone: {all:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// #965: a kill between the set-aside's moves must not let the damaged catalog's write-ahead log leak into the fresh one. The set-aside used to
/// move the catalog first and its -wal second; a kill between the two left a -wal beside NO catalog, and the next open made a fresh catalog and
/// SQLite replayed that log into it. Now a -wal or -shm beside a missing catalog is set aside (not deleted) before the fresh catalog opens.
#[test]
fn a_log_left_beside_a_missing_catalog_is_not_replayed_into_the_fresh_one() {
    let d = scratch("stray-wal");
    let db = d.join("catalog.slcat");
    let wal = d.join("catalog.slcat-wal");
    // a real log: write a collection and copy the log while the catalog is still open (a close would fold it into the catalog and remove it)
    let snapshot = d.join("wal-snapshot");
    {
        let (cat, _) = Catalog::open_at(&db, None).unwrap();
        cat.collection_add("C:/photos/old-shoot", "Old shoot", "registered").unwrap();
        std::fs::copy(&wal, &snapshot).expect("the open catalog has a log");
    }
    // the state a kill between the moves leaves: no catalog, the old log beside the path
    for f in [&db, &wal, &d.join("catalog.slcat-shm")] {
        let _ = std::fs::remove_file(f);
    }
    std::fs::copy(&snapshot, &wal).unwrap();
    let stray = std::fs::read(&wal).unwrap();
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    assert!(cat.collections_with_ids().unwrap().is_empty(), "nothing of the old catalog's log was replayed into the fresh one");
    let all = names(&d);
    assert!(
        all.iter().any(|n| n.contains("catalog.slcat-wal.stray-") && std::fs::read(d.join(n)).map(|b| b == stray).unwrap_or(false)),
        "the stray log is kept, byte for byte, under a name that says what it is: {all:?}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// #965: the other half-state of a kill during the set-aside, now that the log moves first: the damaged catalog is still in place and its -wal and
/// -shm are already set aside. The next open judges it damaged again, sets it aside again (byte for byte), and opens a fresh one; the files moved
/// earlier stay where they went.
#[test]
fn a_damaged_catalog_whose_log_was_already_moved_is_judged_again_and_set_aside() {
    let d = scratch("half-moved");
    let db = d.join("catalog.slcat");
    std::fs::write(&db, GARBAGE).unwrap();
    std::fs::write(d.join("catalog.slcat.corrupt-19990101-000000-wal"), b"moved earlier").unwrap();
    let (cat, recovery) = Catalog::open_at(&db, None).unwrap();
    assert!(recovery.expect("judged damaged again").contains("set aside"));
    assert!(cat.collections_with_ids().unwrap().is_empty());
    let all = names(&d);
    let aside = all.iter().find(|n| n.starts_with("catalog.slcat.corrupt-") && !n.ends_with("-wal")).expect("the damaged catalog is set aside").clone();
    assert_eq!(std::fs::read(d.join(&aside)).unwrap(), GARBAGE, "byte for byte");
    assert!(all.iter().any(|n| n == "catalog.slcat.corrupt-19990101-000000-wal"), "what moved earlier is untouched: {all:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// #965: a kill after the set-aside moved the -wal but before it moved the catalog. The catalog is in place without its log and may pass the open's
/// check on its own, so the set-aside first leaves the failed-check marker, with the name it will use; the next open finds the marker, judges the
/// catalog damaged whatever it shows alone, and redoes the set-aside under the SAME name, so the catalog and its log end up side by side.
#[test]
fn a_set_aside_killed_after_the_log_moved_is_redone_under_the_same_name() {
    let d = scratch("redo-same-name");
    let db = d.join("catalog.slcat");
    {
        let (cat, _) = Catalog::open_at(&db, None).unwrap();
        cat.collection_add("C:/photos/shoot", "Shoot", "registered").unwrap();
        cat.checkpoint_truncate().unwrap();
    } // a sound catalog: it passes the check on its own
    let original = std::fs::read(&db).unwrap();
    let aside = d.join("catalog.slcat.corrupt-20000101-000000");
    // the state of a kill after the log moved: the marker (with the intended name), the catalog in place, the log already under the name
    std::fs::write(d.join("catalog.slcat.check-failed"), format!("checking failed\naside={}", aside.display())).unwrap();
    std::fs::write(d.join("catalog.slcat.corrupt-20000101-000000-wal"), b"its log").unwrap();
    let (cat, recovery) = Catalog::open_at(&db, None).unwrap();
    assert!(recovery.expect("the marker makes it damaged").contains("set aside"));
    assert!(cat.collections_with_ids().unwrap().is_empty(), "a fresh catalog opened");
    let all = names(&d);
    assert_eq!(std::fs::read(&aside).unwrap(), original, "the catalog went aside under the name the marker carried: {all:?}");
    assert_eq!(std::fs::read(d.join("catalog.slcat.corrupt-20000101-000000-wal")).unwrap(), b"its log", "its log is beside it");
    assert!(!all.iter().any(|n| n.starts_with("catalog.slcat.corrupt-") && !n.contains("20000101-000000")), "no second set of set-aside files: {all:?}");
    assert!(!all.iter().any(|n| n.ends_with(".check-failed")), "the marker's work is done: {all:?}");
    let _ = std::fs::remove_dir_all(&d);
}
