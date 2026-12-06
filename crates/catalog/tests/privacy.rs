//! Collection privacy (#707): Archived, Sensitive and Locked are the collection's own flags, they inherit down the folder tree, Archived and
//! Sensitive exclude each other, and the catalog holds the hash of a password, never the password.

use storylight_catalog::Catalog;
use storylight_ingest::password;

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-privacy-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("catalog.slcat")
}

const PARENT: &str = "e:/photography/2025/private";
const CHILD: &str = "e:/photography/2025/private/zebra";
const OTHER: &str = "e:/photography/2025/safari";

fn seeded_at(name: &str) -> (Catalog, std::path::PathBuf) {
    let path = tmp(name);
    let (cat, _) = Catalog::open_at(&path, None).unwrap();
    for (p, n) in [(PARENT, "Private"), (CHILD, "Zebra"), (OTHER, "Safari")] {
        cat.collection_add(p, n, "registered").unwrap();
    }
    (cat, path)
}

fn seeded(name: &str) -> Catalog {
    seeded_at(name).0
}

#[test]
fn a_new_collection_has_no_privacy() {
    let cat = seeded("none");
    assert_eq!(cat.collection_privacy(PARENT).unwrap(), Default::default());
}

#[test]
fn archived_and_sensitive_exclude_each_other() {
    let cat = seeded("xor");
    assert!(cat.set_collection_privacy(PARENT, true, true).is_err(), "both is refused");
    cat.set_collection_privacy(PARENT, true, false).unwrap();
    assert!(cat.collection_privacy(PARENT).unwrap().archived);
    // ticking the other one means passing the first as off
    cat.set_collection_privacy(PARENT, false, true).unwrap();
    let p = cat.collection_privacy(PARENT).unwrap();
    assert!(p.sensitive && !p.archived);
}

#[test]
fn the_database_itself_refuses_both() {
    // a write that skips the accessor (a later bug, an old build) is still stopped by the trigger
    let (cat, path) = seeded_at("trigger");
    cat.set_collection_privacy(PARENT, true, false).unwrap();
    drop(cat);
    let conn = rusqlite::Connection::open(&path).unwrap();
    let err = conn.execute("UPDATE collections SET sensitive=1 WHERE path='e:/photography/2025/private'", []);
    assert!(err.is_err(), "the trigger refuses an Archived collection that is also Sensitive");
}

#[test]
fn flags_inherit_down_the_folder_tree_and_a_sibling_is_untouched() {
    let cat = seeded("inherit");
    cat.set_collection_privacy(PARENT, true, false).unwrap();
    let child = cat.collection_privacy(CHILD).unwrap();
    assert!(child.archived, "the child is archived through its parent");
    assert!(!child.own_archived, "...without a flag of its own");
    assert_eq!(child.archived_from.as_deref(), Some(PARENT));
    assert!(!cat.collection_privacy(OTHER).unwrap().archived, "a sibling folder is not covered");
    assert!(!cat.collection_privacy_all().unwrap().is_empty());
}

#[test]
fn a_child_cannot_undo_an_inherited_flag_but_can_add_its_own() {
    let cat = seeded("child");
    cat.set_collection_privacy(PARENT, true, false).unwrap();
    // the child asks for "not archived": its own flag is off, the inherited one stays
    cat.set_collection_privacy(CHILD, false, false).unwrap();
    assert!(cat.collection_privacy(CHILD).unwrap().archived, "still archived through the parent");
    // the child can add Sensitive of its own
    assert!(cat.set_collection_privacy(CHILD, false, true).is_ok());
    let c = cat.collection_privacy(CHILD).unwrap();
    assert!(c.sensitive && !c.archived, "Sensitive wins over an inherited Archived: no collection is both");
}

#[test]
fn a_collection_sensitive_through_its_parent_cannot_also_be_archived() {
    let cat = seeded("conflict");
    cat.set_collection_privacy(PARENT, false, true).unwrap();
    let err = cat.set_collection_privacy(CHILD, true, false).unwrap_err().to_string();
    assert!(err.contains("Sensitive") && err.contains(PARENT), "{err}");
}

#[test]
fn a_lock_stores_a_hash_not_the_password() {
    let (cat, path) = seeded_at("lock");
    let hash = password::hash_with("hunter2 hunter2", 1_000).unwrap();
    cat.set_collection_lock(PARENT, Some(&hash)).unwrap();
    let p = cat.collection_privacy(PARENT).unwrap();
    assert!(p.locked && p.own_locked);
    let (owner, stored) = cat.collection_lock(PARENT).unwrap().unwrap();
    assert_eq!(owner, PARENT);
    assert!(password::verify("hunter2 hunter2", &stored), "the right password opens it");
    assert!(!password::verify("hunter2 hunter3", &stored), "a wrong one does not");
    assert!(!stored.contains("hunter2"), "the password is not in what the catalog holds");
    drop(cat);
    // nor anywhere in the catalog's files (the database and its write-ahead log)
    for file in [path.clone(), path.with_extension("slcat-wal")] {
        if let Ok(bytes) = std::fs::read(&file) {
            assert!(!bytes.windows(7).any(|w| w == b"hunter2"), "the password is not in {}", file.display());
        }
    }
}

#[test]
fn a_child_of_a_locked_folder_is_locked_and_unlocks_with_the_parents_password() {
    let cat = seeded("locked-child");
    let hash = password::hash_with("parent pw", 1_000).unwrap();
    cat.set_collection_lock(PARENT, Some(&hash)).unwrap();
    let child = cat.collection_privacy(CHILD).unwrap();
    assert!(child.locked && !child.own_locked);
    assert_eq!(child.lock_owner.as_deref(), Some(PARENT));
    let (owner, stored) = cat.collection_lock(CHILD).unwrap().unwrap();
    assert_eq!(owner, PARENT, "the parent's password is the one that is asked");
    assert!(password::verify("parent pw", &stored));
    assert!(!cat.collection_privacy(OTHER).unwrap().locked);
    // the child cannot be given a lock of its own while the parent's holds
    let other = password::hash_with("child pw", 1_000).unwrap();
    assert!(cat.set_collection_lock(CHILD, Some(&other)).is_err());
}

#[test]
fn taking_a_lock_off_unlocks_the_tree() {
    let cat = seeded("unlock");
    let hash = password::hash_with("pw", 1_000).unwrap();
    cat.set_collection_lock(PARENT, Some(&hash)).unwrap();
    cat.set_collection_lock(PARENT, None).unwrap();
    assert!(!cat.collection_privacy(PARENT).unwrap().locked);
    assert!(!cat.collection_privacy(CHILD).unwrap().locked);
    assert!(cat.collection_lock(CHILD).unwrap().is_none());
}

#[test]
fn a_catalog_from_before_the_flags_opens_with_none() {
    // the ladder adds the columns to a catalog that had none: every existing collection starts with no privacy
    let path = tmp("migrate");
    {
        let (cat, _) = Catalog::open_at(&path, None).unwrap();
        cat.collection_add(PARENT, "Private", "registered").unwrap();
    }
    let (cat, _) = Catalog::open_at(&path, None).unwrap();
    assert_eq!(cat.collection_privacy(PARENT).unwrap(), Default::default());
}

/// FPA 4182 (3): a collection that already owns a lock is not given another hash (no new password without the old one being taken off first).
#[test]
fn a_lock_is_not_overwritten_by_another_hash() {
    let cat = seeded("overwrite");
    let first = password::hash_with("first", 1_000).unwrap();
    let second = password::hash_with("second", 1_000).unwrap();
    cat.set_collection_lock(PARENT, Some(&first)).unwrap();
    let e = cat.set_collection_lock(PARENT, Some(&second)).unwrap_err().to_string();
    assert!(e.contains("already locked"), "{e}");
    assert_eq!(cat.collection_lock(PARENT).unwrap().unwrap().1, first, "the stored hash is the first");
    cat.set_collection_lock(PARENT, None).unwrap();
    cat.set_collection_lock(PARENT, Some(&second)).unwrap();
}
