//! What may and may not be unregistered by the excluded-collections cleanup.
//!
//! This deletes rows from the user's catalog, so the guards matter more than
//! the happy path: an import record is history and a stack is a user decision,
//! and neither is junk however scratch-looking the folder name.

mod common;
use common::{tmpdir};

use rusqlite::Connection;
use storylight_catalog::Catalog;

fn names(db: &std::path::Path) -> Vec<String> {
    let conn = Connection::open(db).unwrap();
    let mut st = conn.prepare("SELECT name FROM collections ORDER BY name").unwrap();
    let v = st
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    v
}

#[test]
fn scratch_directories_and_app_output_are_unregistered() {
    let db = tmpdir("junk").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();

    cat.collection_add("e:/photos/shoot", "Shoot", "registered").unwrap();
    cat.collection_add(
        "e:/photos/shoot/tempparent/temporary folder 05B87573-FF6D",
        "Temporary Folder 05B87573-FF6D",
        "registered",
    )
    .unwrap();
    cat.collection_add("e:/photos/shoot/_contact-sheets", "_contact-sheets", "registered")
        .unwrap();
    cat.collection_add("e:/photos/shoot/.hidden", ".hidden", "registered").unwrap();

    let removed = cat.prune_excluded_collections().unwrap();
    drop(cat);

    assert_eq!(removed.len(), 3, "removed: {removed:?}");
    assert_eq!(names(&db), vec!["Shoot".to_string()]);
}

/// An `import` row records that Storylight copied files somewhere and verified
/// them. That is history, not a guess about what a folder is.
#[test]
fn an_import_is_never_unregistered() {
    let db = tmpdir("import").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.collection_add("e:/photos/_odd name", "_odd name", "import").unwrap();

    let removed = cat.prune_excluded_collections().unwrap();
    drop(cat);

    assert!(removed.is_empty(), "an import row must survive: {removed:?}");
    assert_eq!(names(&db), vec!["_odd name".to_string()]);
}

/// A kept stack means someone worked in that folder, whatever it is called.
#[test]
fn a_folder_with_a_kept_stack_is_never_unregistered() {
    let db = tmpdir("stacks").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.collection_add("e:/photos/_scratch", "_scratch", "registered").unwrap();

    // Give it one kept stack, the way naming a draft does.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO stacks(collection_id, name)
             SELECT id, 'Keepers' FROM collections WHERE name='_scratch'",
            [],
        )
        .unwrap();
    }

    let (cat2, _) = Catalog::open_at(&db, None).unwrap();
    let removed = cat2.prune_excluded_collections().unwrap();
    drop(cat);
    drop(cat2);

    assert!(removed.is_empty(), "a folder with a stack must survive: {removed:?}");
    assert_eq!(names(&db), vec!["_scratch".to_string()]);
}

/// Draft stacks are the grouping pass's disposable suggestion, written the first
/// time a folder is opened. They aren't a user decision, so they don't save a
/// scratch folder: the 'Temporary Folder' left over from 2026-09 had been opened
/// once and so survived every prune.
#[test]
fn draft_stacks_alone_do_not_keep_a_scratch_folder() {
    let db = tmpdir("drafts").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    let scratch = "e:/photos/shoot/tempparent/temporary folder b39d9bc2";
    cat.collection_add(scratch, "temporary folder b39d9bc2", "registered").unwrap();
    cat.replace_draft_stacks(
        scratch,
        &[storylight_catalog::NewDraftStack { name: None, files: vec!["a.cr3".into()] }],
    )
    .unwrap();

    let removed = cat.prune_excluded_collections().unwrap();
    drop(cat);

    assert_eq!(removed, vec!["temporary folder b39d9bc2".to_string()]);
    assert!(names(&db).is_empty());
}

#[test]
fn an_ordinary_collection_is_left_alone() {
    let db = tmpdir("ordinary").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.collection_add("e:/photography/2025/safari", "Safari", "registered").unwrap();
    cat.collection_add("e:/photography/2025/safari/butterflies", "Butterflies", "registered")
        .unwrap();

    let removed = cat.prune_excluded_collections().unwrap();
    drop(cat);

    assert!(removed.is_empty(), "{removed:?}");
    assert_eq!(names(&db), vec!["Butterflies".to_string(), "Safari".to_string()]);
}

/// #301: a library root that sits under an underscore or dot folder is the user's choice. Only the folders below the
/// root decide, so every collection under it survives; a scratch folder below the root still goes.
#[test]
fn a_library_root_under_an_underscore_folder_does_not_lose_its_collections() {
    let db = tmpdir("rootunder").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    let mut s = cat.settings();
    s.folders = Some(vec![storylight_ingest::MediaResource::at("D:\\_Archive\\.photos")]);
    cat.save_settings(&s).unwrap();

    cat.collection_add("d:/_archive/.photos/2025/safari", "Safari", "registered").unwrap();
    cat.collection_add("d:/_archive/.photos/2025/safari/butterflies", "Butterflies", "registered").unwrap();
    cat.collection_add("d:/_archive/.photos/2025/safari/_contact-sheets", "_contact-sheets", "registered").unwrap();
    // outside the root, the whole path is tested as it always was
    cat.collection_add("e:/_scratch/shoot", "Scratch shoot", "registered").unwrap();

    let removed = cat.prune_excluded_collections().unwrap();
    drop(cat);

    let mut removed = removed;
    removed.sort();
    assert_eq!(removed, vec!["Scratch shoot".to_string(), "_contact-sheets".to_string()], "{removed:?}");
    assert_eq!(names(&db), vec!["Butterflies".to_string(), "Safari".to_string()]);
}

/// #301, the edge: a collection that IS the library root has nothing below it to test, so it is kept even when the
/// root sits under an underscore folder.
#[test]
fn a_collection_that_is_the_library_root_is_kept() {
    let db = tmpdir("rootself").join("catalog.slcat").to_path_buf();
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    let mut s = cat.settings();
    s.folders = Some(vec![storylight_ingest::MediaResource::at("D:/_Archive/Photography")]);
    cat.save_settings(&s).unwrap();
    cat.collection_add("d:/_archive/photography", "Photography", "registered").unwrap();
    cat.collection_add("d:/_archive/photography/2025/trip", "Trip", "registered").unwrap();

    let removed = cat.prune_excluded_collections().unwrap();
    drop(cat);

    assert!(removed.is_empty(), "{removed:?}");
    assert_eq!(names(&db), vec!["Photography".to_string(), "Trip".to_string()]);
}
