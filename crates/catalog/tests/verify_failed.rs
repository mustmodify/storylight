//! A copy that failed the background verify is remembered on its photo (#565, schema v20), so the Library
//! can badge it until the user dismisses it or the file changes.

mod common;
use common::tmpdir;

use storylight_catalog::{Actor, Catalog, SeqId};

fn catalog() -> Catalog {
    Catalog::open_at(&tmpdir("verify-failed").join("catalog.slcat"), None).unwrap().0
}

#[test]
fn the_schema_has_the_verify_failed_column() {
    assert!(storylight_catalog::schema::CURRENT_VERSION >= 20);
}

#[test]
fn a_failed_copy_is_remembered_listed_and_dismissed() {
    let cat = catalog();
    cat.collection_add(r"E:\Photos\Shoot", "Shoot", "import").unwrap();
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\b.cr3").unwrap(), 0, Actor::User, SeqId::next()).unwrap();
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photos\Other\c.cr3").unwrap(), 1, Actor::User, SeqId::next()).unwrap();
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

    cat.clear_verify_failed(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap()).unwrap();
    assert!(cat.verify_failed_all().unwrap().is_empty(), "Dismiss clears it");
}

/// A verify note is not an edit: a sidecar written before it still looks current to the seed.
#[test]
fn marking_a_copy_is_not_an_edit() {
    let cat = catalog();
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    let before = cat.photo_edited_at(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    cat.set_verify_failed(&[("E:/Photos/Shoot/a.cr3".into(), "differs".into())]).unwrap();
    assert_eq!(cat.photo_edited_at(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap()).unwrap(), before);
    cat.clear_verify_failed(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap()).unwrap();
    assert_eq!(cat.photo_edited_at(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap()).unwrap(), before);
}

/// The mark belongs to the file as it was copied: a new mtime (replaced or repaired) forgets it, the same one keeps it.
#[test]
fn a_changed_file_forgets_the_mark() {
    let cat = catalog();
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    let path = "e:/photos/shoot/a.cr3";
    cat.set_mtimes(&[(path.into(), 100)]).unwrap();
    cat.set_verify_failed(&[(path.into(), "differs".into())]).unwrap();
    cat.set_mtimes(&[(path.into(), 100)]).unwrap();
    assert_eq!(cat.verify_failed_all().unwrap().len(), 1, "the same file keeps its mark");
    cat.set_mtimes(&[(path.into(), 200)]).unwrap();
    assert!(cat.verify_failed_all().unwrap().is_empty(), "a changed file is a different file");
}
/// #661: a clean re-copy of the same card file clears the mark of the bad copy it replaced, once, in the same folder only.
#[test]
fn a_replaced_copys_mark_is_cleared_by_the_same_card_file_only() {
    let cat = catalog();
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    cat.set_verify_failed(&[("E:/Photos/Shoot/a.cr3".into(), "differs".into())]).unwrap();
    assert_eq!(cat.set_verify_sources(&[("E:/Photos/Shoot/a.cr3".into(), "100CANON/a.cr3\t10\th1".into())]).unwrap(), 1);
    assert!(cat.replace_verify_failed("E:/Photos/Shoot", "101CANON/a.cr3\t10\th2").unwrap().is_empty(), "another card file");
    assert!(cat.replace_verify_failed("E:/Photos/Other", "100CANON/a.cr3\t10\th1").unwrap().is_empty(), "another folder");
    assert_eq!(cat.verify_failed_all().unwrap().len(), 1, "still marked");
    assert_eq!(cat.replace_verify_failed("e:/photos/shoot/", "100CANON/a.cr3\t10\th1").unwrap(), vec![("e:/photos/shoot/a.cr3".to_string(), "a.cr3".to_string())], "any case, any slash");
    assert!(cat.verify_failed_all().unwrap().is_empty());
    assert!(cat.replace_verify_failed("E:/Photos/Shoot", "100CANON/a.cr3\t10\th1").unwrap().is_empty(), "nothing left to clear");
    // a mark made before the source was kept (no source) is only dismissed
    cat.set_verify_failed(&[("E:/Photos/Shoot/a.cr3".into(), "differs".into())]).unwrap();
    assert!(cat.replace_verify_failed("E:/Photos/Shoot", "100CANON/a.cr3\t10\th1").unwrap().is_empty());
    assert_eq!(cat.verify_failed_all().unwrap().len(), 1);
}
