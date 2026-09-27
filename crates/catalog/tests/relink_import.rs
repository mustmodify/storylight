//! Relinking an import to a moved folder (#276): the import record, the collection and every path-keyed
//! row move together or not at all, and nothing is left under the old folder.

mod common;
use common::tmpdir;

use storylight_catalog::{Actor, Catalog, SeqId};
use storylight_ingest::ImportRecord;

const OLD: &str = r"E:\Photos\Shoot";
const NEW: &str = r"F:\Archive\Shoot";
const KEY: &str = "card1|2026-10-01";

fn record(destination: &str) -> ImportRecord {
    ImportRecord { destination: destination.into(), imported_at: "2026-10-01T10:00:00Z".into(), file_count: 2, verified: true, content_hash: "h".into(), copies: vec![] }
}

/// A catalog with the collection at OLD: a picked a.cr3, a rejected sub/b.cr3, an edit, a cover and a recent.
fn shoot() -> Catalog {
    let (cat, _) = Catalog::open_at(&tmpdir("relink-import").join("catalog.slcat"), None, None).unwrap();
    cat.collection_add(OLD, "Shoot", "registered").unwrap();
    cat.set_flag(r"E:\Photos\Shoot\a.cr3", 1, Actor::User, SeqId::next()).unwrap();
    cat.set_flag(r"E:\Photos\Shoot\sub\b.cr3", -1, Actor::User, SeqId::next()).unwrap();
    cat.develop_set(r"E:\Photos\Shoot\a.cr3", "{\"exposure\":1.0}").unwrap();
    cat.collection_set_cover(OLD, Some("e:/photos/shoot/a.cr3")).unwrap();
    cat.record_recent("collection", OLD, 20).unwrap();
    cat.import_put(KEY, &record(OLD)).unwrap();
    cat
}

/// Collection paths come back in the catalog's own spelling (forward slashes, case as given).
fn same_folder(a: &str, b: &str) -> bool {
    a.replace('\\', "/").eq_ignore_ascii_case(&b.replace('\\', "/"))
}

fn untouched(cat: &Catalog) {
    assert_eq!(cat.import_get(KEY).unwrap().unwrap().destination, OLD, "the import still says the old folder");
    assert_eq!(cat.flags_under(OLD).unwrap().len(), 2, "the flags are where they were");
    assert!(cat.develop_get(r"E:\Photos\Shoot\a.cr3").unwrap().is_some());
    assert!(cat.collections().unwrap().iter().any(|c| same_folder(&c.0, OLD)), "the collection too");
}

/// The new folder is already a collection (the user added it first): the relink is refused as a whole.
/// It used to commit the import's new destination and then fail on the collection's UNIQUE path, leaving
/// the import pointing at the new folder and everything else at the old.
#[test]
fn a_folder_that_is_already_a_collection_is_refused_and_nothing_moves() {
    let cat = shoot();
    cat.collection_add(NEW, "Shoot (archive)", "registered").unwrap();
    let e = cat.relink_import(KEY, NEW).unwrap_err().to_string();
    assert!(e.contains("already"), "{e}");
    untouched(&cat);
}

/// Rows already at the new path would have been skipped by UPDATE OR IGNORE, stranding the old rows (with
/// their picks and edits) under a folder that is gone. Refused instead, so nothing is lost.
#[test]
fn rows_already_under_the_new_folder_refuse_the_relink() {
    let cat = shoot();
    cat.set_flag(r"F:\Archive\Shoot\a.cr3", 1, Actor::User, SeqId::next()).unwrap();
    let e = cat.relink_import(KEY, NEW).unwrap_err().to_string();
    assert!(e.contains("already"), "{e}");
    untouched(&cat);
}

/// The whole move: import, collection, flags, edits, cover, recents and last-change follow; the stamps stay.
#[test]
fn a_relink_moves_everything_that_names_the_folder_and_keeps_the_edit_stamps() {
    let cat = shoot();
    let before = cat.photo_edited_at(r"E:\Photos\Shoot\a.cr3").unwrap();
    let change_before = cat.transaction(|tx| tx.last_change("e:/photos/shoot/a.cr3", "flag")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));

    cat.relink_import(KEY, NEW).unwrap();

    assert_eq!(cat.import_get(KEY).unwrap().unwrap().destination, NEW);
    let moved = cat.flags_under(NEW).unwrap();
    assert_eq!(moved["f:/archive/shoot/a.cr3"], 1);
    assert_eq!(moved["f:/archive/shoot/sub/b.cr3"], -1);
    assert!(cat.flags_under(OLD).unwrap().is_empty(), "nothing left under the old folder");
    assert!(cat.develop_get(r"F:\Archive\Shoot\a.cr3").unwrap().is_some());
    let colls = cat.collections().unwrap();
    let c = colls.iter().find(|c| same_folder(&c.0, NEW)).expect("the collection moved");
    assert_eq!(c.3.as_deref().map(str::to_lowercase), Some("f:/archive/shoot/a.cr3".into()), "the cover follows");
    assert_eq!(cat.recents("collection", 10).unwrap().iter().map(|p| p.to_lowercase()).collect::<Vec<_>>(), vec![NEW.replace('\\', "/").to_lowercase()], "the collection's own recent row follows");
    assert_eq!(cat.transaction(|tx| tx.last_change("f:/archive/shoot/a.cr3", "flag")).unwrap(), change_before, "the last change of a flag follows");
    assert_eq!(cat.photo_edited_at(r"F:\Archive\Shoot\a.cr3").unwrap(), before, "a move is not an edit: a sidecar written before it still looks current");
}
