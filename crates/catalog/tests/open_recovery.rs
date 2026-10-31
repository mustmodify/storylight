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
