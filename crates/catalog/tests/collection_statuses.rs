//! #922: collection statuses in the catalog (schema v36): a v35 catalog opens, keeps its collections with NO status and gains the default list; a
//! fresh catalog has the three defaults in JW's order; a new import starts at the first status and a registered folder at none; setting a status is
//! an Op that undoes; editing the list renames, recolours, adds, removes and reorders, and a removed status moves its collections.

mod common;
use common::{tmp, version_of};

use rusqlite::Connection;
use storylight_catalog::ops::By;
use storylight_catalog::{schema, Actor, Catalog, Fact, Op, SeqId, StatusEdit};

fn by() -> By {
    By { actor: Actor::User, seq: SeqId::next() }
}

fn names(cat: &Catalog) -> Vec<(String, String)> {
    cat.collection_statuses().unwrap().into_iter().map(|s| (s.name, s.color)).collect()
}

fn edit(id: Option<i64>, name: &str, color: &str) -> StatusEdit {
    StatusEdit { id, name: name.into(), color: color.into() }
}

#[test]
fn a_fresh_catalog_has_the_three_default_statuses_in_order() {
    let (cat, _) = Catalog::open_at(&tmp("status-fresh"), None).unwrap();
    assert_eq!(
        names(&cat),
        vec![("Unprocessed".to_string(), "orange".to_string()), ("To post".to_string(), "blue".to_string()), ("Done and posted".to_string(), "green".to_string())]
    );
    assert!(cat.collection_status_map().unwrap().is_empty(), "nobody has one");
}

#[test]
fn a_v35_catalog_opens_with_its_collections_unchanged_and_none_given_a_status() {
    let db = tmp("status-migrate");
    {
        let mut conn = Connection::open(&db).unwrap();
        schema::migrate_to(&mut conn, &db, 35).unwrap();
        conn.execute_batch("INSERT INTO collections(id, path, name, source) VALUES(1, 'e:/photography/shoot', 'Shoot', 'import');").unwrap();
    }
    assert_eq!(version_of(&db), 35);
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);
    assert!(schema::CURRENT_VERSION >= 36, "statuses arrived with schema 36");
    assert_eq!(cat.collection_statuses().unwrap().len(), 3, "the defaults are there");
    assert!(cat.collection_status_map().unwrap().is_empty(), "an existing collection keeps no status: nothing is guessed");
}

#[test]
fn a_new_import_starts_at_the_first_status_and_a_registered_folder_at_none() {
    let (cat, _) = Catalog::open_at(&tmp("status-import"), None).unwrap();
    cat.collection_add("e:/photography/imported", "Imported", "import").unwrap();
    cat.collection_add("e:/photography/walked", "Walked", "registered").unwrap();
    let map = cat.collection_status_map().unwrap();
    let first = cat.collection_statuses().unwrap()[0].id;
    assert_eq!(map.get("e:/photography/imported"), Some(&first));
    assert!(!map.contains_key("e:/photography/walked"));
    // adding the same import again does not reset a status the user changed
    let second = cat.collection_statuses().unwrap()[1].id;
    cat.transaction(|tx| Op::SetCollectionStatus { path: "e:/photography/imported".into(), status: Some(second) }.apply(tx, &by())).unwrap();
    cat.collection_add("e:/photography/imported", "Imported", "import").unwrap();
    assert_eq!(cat.collection_status_map().unwrap().get("e:/photography/imported"), Some(&second));
}

#[test]
fn setting_a_status_is_an_op_that_undoes_and_a_repeat_is_nothing() {
    let (cat, _) = Catalog::open_at(&tmp("status-op"), None).unwrap();
    cat.collection_add("e:/photography/shoot", "Shoot", "registered").unwrap();
    let list = cat.collection_statuses().unwrap();
    let set = |s: Option<i64>| Op::SetCollectionStatus { path: "e:/photography/shoot".into(), status: s };
    let back = cat.transaction(|tx| set(Some(list[1].id)).apply(tx, &by())).unwrap();
    assert_eq!(back, set(None), "the inverse puts back what was there: none");
    assert_eq!(cat.collection_status_map().unwrap().get("e:/photography/shoot"), Some(&list[1].id));
    let again = cat.transaction(|tx| set(Some(list[1].id)).apply(tx, &by())).unwrap();
    assert!(again.is_empty(), "the same status again changes nothing");
    let facts = cat.transaction(|tx| {
        let inv = set(Some(list[2].id)).apply(tx, &by())?;
        set(Some(list[2].id)).facts(&inv, tx)
    })
    .unwrap();
    assert_eq!(facts, vec![Fact::Status { path: "e:/photography/shoot".into(), status: Some(list[2].id) }]);
    assert!(cat.transaction(|tx| Op::SetCollectionStatus { path: "e:/nowhere".into(), status: None }.apply(tx, &by())).is_err(), "no such collection");
    cat.transaction(|tx| back.apply(tx, &by())).unwrap();
    assert!(cat.collection_status_map().unwrap().is_empty(), "cleared");
}

#[test]
fn a_step_naming_a_status_that_was_removed_since_is_a_conflict() {
    let (cat, _) = Catalog::open_at(&tmp("status-conflict"), None).unwrap();
    cat.collection_add("e:/photography/shoot", "Shoot", "registered").unwrap();
    let list = cat.collection_statuses().unwrap();
    let gone = list[2].id;
    cat.collection_statuses_replace(&[edit(Some(list[0].id), "Unprocessed", "orange"), edit(Some(list[1].id), "To post", "blue")], None).unwrap();
    let e = cat.transaction(|tx| Op::SetCollectionStatus { path: "e:/photography/shoot".into(), status: Some(gone) }.apply(tx, &by())).unwrap_err();
    assert!(e.downcast_ref::<storylight_catalog::Conflict>().is_some(), "{e}");
}

#[test]
fn the_list_is_renamed_recoloured_reordered_added_and_removed_in_one_edit() {
    let (cat, _) = Catalog::open_at(&tmp("status-edit"), None).unwrap();
    cat.collection_add("e:/p/a", "A", "import").unwrap(); // Unprocessed
    cat.collection_add("e:/p/b", "B", "registered").unwrap();
    let l = cat.collection_statuses().unwrap();
    cat.transaction(|tx| Op::SetCollectionStatus { path: "e:/p/b".into(), status: Some(l[2].id) }.apply(tx, &by())).unwrap(); // Done and posted

    // rename + recolour + reorder + add; swapping two names in one edit is fine
    cat.collection_statuses_replace(
        &[edit(Some(l[2].id), "Posted", "purple"), edit(Some(l[0].id), "To post", "orange"), edit(Some(l[1].id), "Unprocessed", "blue"), edit(None, "On hold", "grey")],
        None,
    )
    .unwrap();
    let now = cat.collection_statuses().unwrap();
    assert_eq!(names(&cat).iter().map(|n| n.0.as_str()).collect::<Vec<_>>(), ["Posted", "To post", "Unprocessed", "On hold"]);
    assert_eq!(now[0].id, l[2].id, "a status keeps its id through a rename and a move");
    assert_eq!(cat.collection_status_map().unwrap().get("e:/p/b"), Some(&l[2].id), "the collection still has it");

    // removing a used status: its collections go where the caller says
    let counts = cat.collection_status_counts().unwrap();
    assert_eq!(counts.get(&l[2].id), Some(&1));
    cat.collection_statuses_replace(&[edit(Some(l[0].id), "To post", "orange"), edit(Some(l[1].id), "Unprocessed", "blue")], Some(l[1].id)).unwrap();
    assert_eq!(cat.collection_status_map().unwrap().get("e:/p/b"), Some(&l[1].id), "moved to the status chosen");
    cat.collection_statuses_replace(&[edit(Some(l[0].id), "To post", "orange")], None).unwrap();
    let map = cat.collection_status_map().unwrap();
    assert!(!map.contains_key("e:/p/b"), "or to none");
    assert_eq!(map.get("e:/p/a"), Some(&l[0].id), "a collection whose status stays keeps it");
}

#[test]
fn a_bad_list_is_refused_with_a_reason_and_nothing_changes() {
    let (cat, _) = Catalog::open_at(&tmp("status-refused"), None).unwrap();
    let l = cat.collection_statuses().unwrap();
    let keep = |e: StatusEdit| edit(Some(l[0].id), &e.name, &e.color);
    let refused = |edits: Vec<StatusEdit>, on: Option<i64>| cat.collection_statuses_replace(&edits, on).unwrap_err().to_string();
    assert!(refused(vec![keep(edit(None, "  ", "blue"))], None).contains("empty"));
    assert!(refused(vec![keep(edit(None, &"x".repeat(41), "blue"))], None).contains("at most"));
    assert!(refused(vec![keep(edit(None, "Fine", "pink"))], None).contains("not one of the status colours"));
    assert!(refused(vec![keep(edit(None, "A", "blue")), edit(None, "a", "green")], None).contains("two statuses"), "whatever the case");
    assert!(refused(vec![edit(Some(999), "A", "blue")], None).contains("no status 999"));
    assert!(refused(vec![keep(edit(None, "A", "blue"))], Some(l[1].id)).contains("only move to a status that stays"));
    assert_eq!(names(&cat).len(), 3, "nothing was changed");
}
