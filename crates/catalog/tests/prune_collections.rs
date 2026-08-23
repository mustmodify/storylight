//! What may and may not be unregistered by the excluded-collections cleanup.
//!
//! This deletes rows from the user's catalog, so the guards matter more than
//! the happy path: an import record is history and a pile is a user decision,
//! and neither is junk however scratch-looking the folder name.

use rusqlite::Connection;
use storylight_catalog::Catalog;

fn tmpdir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-prune-test-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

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
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();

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
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    cat.collection_add("e:/photos/_odd name", "_odd name", "import").unwrap();

    let removed = cat.prune_excluded_collections().unwrap();
    drop(cat);

    assert!(removed.is_empty(), "an import row must survive: {removed:?}");
    assert_eq!(names(&db), vec!["_odd name".to_string()]);
}

/// A kept pile means someone worked in that folder, whatever it is called.
#[test]
fn a_folder_with_a_kept_pile_is_never_unregistered() {
    let db = tmpdir("piles").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    cat.collection_add("e:/photos/_scratch", "_scratch", "registered").unwrap();

    // Give it one kept pile, the way naming a draft does.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO piles(collection_id, name)
             SELECT id, 'Keepers' FROM collections WHERE name='_scratch'",
            [],
        )
        .unwrap();
    }

    let (cat2, _) = Catalog::open_at(&db, None, None).unwrap();
    let removed = cat2.prune_excluded_collections().unwrap();
    drop(cat);
    drop(cat2);

    assert!(removed.is_empty(), "a folder with a pile must survive: {removed:?}");
    assert_eq!(names(&db), vec!["_scratch".to_string()]);
}

/// Draft piles are the grouping pass's disposable suggestion, written the first
/// time a folder is opened. They aren't a user decision, so they don't save a
/// scratch folder: the 'Temporary Folder' left over from 2026-09 had been opened
/// once and so survived every prune.
#[test]
fn draft_piles_alone_do_not_keep_a_scratch_folder() {
    let db = tmpdir("drafts").join("catalog.slcat");
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    let scratch = "e:/photos/shoot/tempparent/temporary folder b39d9bc2";
    cat.collection_add(scratch, "temporary folder b39d9bc2", "registered").unwrap();
    cat.replace_draft_piles(
        scratch,
        &[storylight_catalog::NewDraftPile { name: None, files: vec!["a.cr3".into()] }],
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
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    cat.collection_add("e:/photography/2025/safari", "Safari", "registered").unwrap();
    cat.collection_add("e:/photography/2025/safari/butterflies", "Butterflies", "registered")
        .unwrap();

    let removed = cat.prune_excluded_collections().unwrap();
    drop(cat);

    assert!(removed.is_empty(), "{removed:?}");
    assert_eq!(names(&db), vec!["Butterflies".to_string(), "Safari".to_string()]);
}
