//! Relinking an import to a moved folder (#276): the import record, the collection and every path-keyed
//! row move together or not at all, and nothing is left under the old folder.

mod common;
use common::tmpdir;

use storylight_catalog::{Actor, Catalog, ChangeKey, SeqId};
use storylight_ingest::ImportRecord;

const OLD: &str = r"E:\Photos\Shoot";
const NEW: &str = r"F:\Archive\Shoot";
const KEY: &str = "card1|2026-10-01";

fn record(destination: &str) -> ImportRecord {
    ImportRecord { destination: destination.into(), imported_at: "2026-10-01T10:00:00Z".into(), file_count: 2, verified: true, content_hash: "h".into(), copies: vec![] }
}

/// A catalog with the collection at OLD: a picked a.cr3, a rejected sub/b.cr3, an edit, a cover and a recent.
fn shoot() -> Catalog {
    let (cat, _) = Catalog::open_at(&tmpdir("relink-import").join("catalog.slcat"), None).unwrap();
    cat.collection_add(OLD, "Shoot", "registered").unwrap();
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    cat.set_flag(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\sub\b.cr3").unwrap(), -1, Actor::User, SeqId::next()).unwrap();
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
    cat.set_flag(&storylight_ingest::location::File::parse(r"F:\Archive\Shoot\a.cr3").unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    let e = cat.relink_import(KEY, NEW).unwrap_err().to_string();
    assert!(e.contains("already"), "{e}");
    untouched(&cat);
}

/// The whole move: import, collection, flags, edits, cover, recents and last-change follow; the stamps stay.
#[test]
fn a_relink_moves_everything_that_names_the_folder_and_keeps_the_edit_stamps() {
    let cat = shoot();
    let before = cat.photo_edited_at(&storylight_ingest::location::File::parse(r"E:\Photos\Shoot\a.cr3").unwrap()).unwrap();
    let change_before = cat.transaction(|tx| tx.last_change(&storylight_catalog::ChangeKey::photo_text("e:/photos/shoot/a.cr3"), "flag")).unwrap();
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
    assert_eq!(cat.transaction(|tx| tx.last_change(&storylight_catalog::ChangeKey::photo_text("f:/archive/shoot/a.cr3"), "flag")).unwrap(), change_before, "the last change of a flag follows");
    assert_eq!(cat.photo_edited_at(&storylight_ingest::location::File::parse(r"F:\Archive\Shoot\a.cr3").unwrap()).unwrap(), before, "a move is not an edit: a sidecar written before it still looks current");
}

/// What still named the old folder after a relink (#660): the history's paths, the grouping names' keys and the
/// last-change marks of names, covers and orders. An undo of a change made before the move failed or made a row back
/// at the old path; a name stayed under the key of a folder that was gone.
#[test]
fn a_relink_re_roots_the_history_the_grouping_names_and_the_last_change_keys() {
    use storylight_catalog::ops::{COVER, FLAG, NAME, ORDER};
    use storylight_catalog::{NewHistory, Op, PrevMsg};
    let cat = shoot();
    cat.set_name("grouping", "e:/photos/shoot|a.cr3", Some("Sunset")).unwrap();
    let flag = Op::SetFlag { path: "e:/photos/shoot/a.cr3".into(), flag: 1 };
    let unflag = Op::SetFlag { path: "e:/photos/shoot/a.cr3".into(), flag: 0 };
    let cover = Op::SetCover { collection: OLD.replace('\\', "/"), cover: Some("e:/photos/shoot/a.cr3".into()) };
    let named = Op::SetName { scope: "grouping".into(), key: "e:/photos/shoot|a.cr3".into(), name: Some("Sunset".into()), stack: None };
    let prev = |key: ChangeKey, field: &str| vec![PrevMsg { key, field: field.into(), msg: Some("m0".into()) }];
    let push = |scope: &str, msg: &str, op: &Op, inverse: &Op, prev: Vec<PrevMsg>| {
        cat.transaction(|tx| {
            tx.history_push(&NewHistory {
                scope: scope.into(),
                msg_id: msg.into(),
                topic: "t".into(),
                actor: "user".into(),
                label: "l".into(),
                op: serde_json::to_string(op)?,
                inverse: serde_json::to_string(inverse)?,
                prev: serde_json::to_string(&prev)?,
            })?;
            Ok(())
        })
        .unwrap();
    };
    push("library", "m-flag", &flag, &unflag, prev(ChangeKey::photo_text("e:/photos/shoot/a.cr3"), FLAG));
    push("library", "m-cover", &cover, &cover, prev(ChangeKey::cover(OLD), COVER));
    push("library", "m-name", &named, &named, prev(ChangeKey::name("e:/photos/shoot|a.cr3"), NAME));
    push("image:e:/photos/shoot/a.cr3", "m-dev", &flag, &unflag, vec![]);
    cat.transaction(|tx| {
        tx.set_last_change(&ChangeKey::order(OLD), ORDER, "m-ord")?;
        tx.set_last_change(&ChangeKey::name("e:/photos/shoot|a.cr3"), NAME, "m-name")?;
        tx.set_last_change(&ChangeKey::cover(OLD), COVER, "m-cover")?;
        Ok(())
    })
    .unwrap();

    cat.relink_import(KEY, NEW).unwrap();

    let top = |scope: &str| cat.transaction(|tx| tx.history_undo_next(scope)).unwrap().expect("the entry is still there");
    let moved = top("library"); // the newest library entry: the name
    assert_eq!(moved.op, Op::SetName { scope: "grouping".into(), key: "f:/archive/shoot|a.cr3".into(), name: Some("Sunset".into()), stack: None }, "the name's key in the history");
    assert_eq!(moved.prev[0].key, ChangeKey::name("f:/archive/shoot|a.cr3"));
    let all = cat.history_list("library", 10).unwrap();
    let flag_entry = all.iter().find(|e| e.msg_id == "m-flag").unwrap();
    assert_eq!(flag_entry.op, Op::SetFlag { path: "f:/archive/shoot/a.cr3".into(), flag: 1 }, "a flag's path in the history");
    let cover_entry = all.iter().find(|e| e.msg_id == "m-cover").unwrap();
    assert!(matches!(&cover_entry.op, Op::SetCover { collection, cover: Some(c) } if same_folder(collection, NEW) && c == "f:/archive/shoot/a.cr3"), "{:?}", cover_entry.op);
    // a photo's own Develop history is its scope: it moves too, or its undo is unreachable
    assert!(cat.transaction(|tx| tx.history_undo_next("image:f:/archive/shoot/a.cr3")).unwrap().is_some(), "the photo's own scope follows");
    assert!(cat.transaction(|tx| tx.history_undo_next("image:e:/photos/shoot/a.cr3")).unwrap().is_none(), "nothing under the old scope");
    // the grouping's name and the last-change marks
    assert_eq!(cat.names("grouping").unwrap().get("f:/archive/shoot|a.cr3").map(String::as_str), Some("Sunset"), "the name follows its folder");
    assert_eq!(cat.names("grouping").unwrap().get("e:/photos/shoot|a.cr3").cloned(), None, "nothing under the old key");
    let change = |k: ChangeKey, f: &str| cat.transaction(|tx| tx.last_change(&k, f)).unwrap();
    assert_eq!(change(ChangeKey::order(NEW), ORDER).as_deref(), Some("m-ord"), "the order's last change");
    assert_eq!(change(ChangeKey::cover(NEW), COVER).as_deref(), Some("m-cover"), "the cover's");
    assert_eq!(change(ChangeKey::name("f:/archive/shoot|a.cr3"), NAME).as_deref(), Some("m-name"), "the name's");
    assert_eq!(change(ChangeKey::order(OLD), ORDER), None, "nothing under the old order key");
}
