//! A copy that failed the background verify is remembered on its photo (#565, schema v20), so the Library
//! can badge it until the user dismisses it or the file changes.

mod common;
use common::tmpdir;

use storylight_catalog::{Actor, Catalog, SeqId};

fn catalog() -> Catalog {
    Catalog::open_at(&tmpdir("verify-failed").join("catalog.slcat"), None, None).unwrap().0
}

#[test]
fn the_schema_has_the_verify_failed_column() {
    assert!(storylight_catalog::schema::CURRENT_VERSION >= 20);
}

#[test]
fn a_failed_copy_is_remembered_listed_and_dismissed() {
    let cat = catalog();
    cat.collection_add(r"E:\Photos\Shoot", "Shoot", "import").unwrap();
    cat.set_flag(r"E:\Photos\Shoot\a.cr3", 1, Actor::User, SeqId::next()).unwrap();
    cat.set_flag(r"E:\Photos\Shoot\b.cr3", 0, Actor::User, SeqId::next()).unwrap();
    cat.set_flag(r"E:\Photos\Other\c.cr3", 1, Actor::User, SeqId::next()).unwrap();
    assert!(cat.verify_failed_all().unwrap().is_empty());

    let n = cat
        .set_verify_failed(&[
            ("E:/Photos/Shoot/a.cr3".into(), "differs from what came off the card (100 bytes, was 200)".into()),
            ("E:/Photos/Elsewhere/none.cr3".into(), "a file with no photo row".into()),
        ])
        .unwrap();
    assert_eq!(n, 1, "only a photo the catalog has is marked; no row is made for a stranger");

    let under = cat.verify_failed_under(r"E:\Photos\Shoot").unwrap();
    assert_eq!(under.len(), 1);
    assert!(under["e:/photos/shoot/a.cr3"].contains("100 bytes"));
    assert!(cat.verify_failed_under(r"E:\Photos\Other").unwrap().is_empty(), "scoped to the collection");
    assert_eq!(cat.verify_failed_all().unwrap().len(), 1);

    cat.clear_verify_failed(r"E:\Photos\Shoot\a.cr3").unwrap();
    assert!(cat.verify_failed_all().unwrap().is_empty(), "Dismiss clears it");
}

/// A verify note is not an edit: a sidecar written before it still looks current to the seed.
#[test]
fn marking_a_copy_is_not_an_edit() {
    let cat = catalog();
    cat.set_flag(r"E:\Photos\Shoot\a.cr3", 1, Actor::User, SeqId::next()).unwrap();
    let before = cat.photo_edited_at(r"E:\Photos\Shoot\a.cr3").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    cat.set_verify_failed(&[("E:/Photos/Shoot/a.cr3".into(), "differs".into())]).unwrap();
    assert_eq!(cat.photo_edited_at(r"E:\Photos\Shoot\a.cr3").unwrap(), before);
    cat.clear_verify_failed(r"E:\Photos\Shoot\a.cr3").unwrap();
    assert_eq!(cat.photo_edited_at(r"E:\Photos\Shoot\a.cr3").unwrap(), before);
}

/// The mark belongs to the file as it was copied: a new mtime (replaced or repaired) forgets it, the same one keeps it.
#[test]
fn a_changed_file_forgets_the_mark() {
    let cat = catalog();
    cat.set_flag(r"E:\Photos\Shoot\a.cr3", 1, Actor::User, SeqId::next()).unwrap();
    let path = "e:/photos/shoot/a.cr3";
    cat.set_mtimes(&[(path.into(), 100)]).unwrap();
    cat.set_verify_failed(&[(path.into(), "differs".into())]).unwrap();
    cat.set_mtimes(&[(path.into(), 100)]).unwrap();
    assert_eq!(cat.verify_failed_all().unwrap().len(), 1, "the same file keeps its mark");
    cat.set_mtimes(&[(path.into(), 200)]).unwrap();
    assert!(cat.verify_failed_all().unwrap().is_empty(), "a changed file is a different file");
}
