//! A recycled file has to leave its collection (#314): its stack, its row, and the
//! collection's cover if it was the cover. Left in the catalog it stayed as a tile
//! with no picture until the next rescan.

use storylight_catalog::{Catalog, NewDraftStack};

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-forget-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("catalog.slcat")
}

fn files(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

const COLL: &str = "e:/photography/shoot";

fn seeded(name: &str) -> Catalog {
    let (cat, _) = Catalog::open_at(&tmp(name), None).unwrap();
    cat.collection_add(COLL, "Shoot", "import").unwrap();
    cat.replace_draft_stacks(
        COLL,
        &[
            NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3", "c.cr3"]) },
            NewDraftStack { name: None, files: files(&["d.cr3"]) },
        ],
    )
    .unwrap();
    cat
}

#[test]
fn a_recycled_file_leaves_its_stack_and_its_collection() {
    let cat = seeded("stack");
    let path = |f: &str| format!("{COLL}/{f}");
    assert!(cat.photo_exists(&storylight_ingest::location::File::parse(&path("a.cr3")).unwrap()).unwrap());

    cat.photo_forget(&storylight_ingest::location::File::parse(&path("a.cr3")).unwrap()).unwrap();

    let stacks = cat.stacks_of(COLL).unwrap();
    assert_eq!(stacks.len(), 2);
    assert_eq!(stacks[0].files, files(&["b.cr3", "c.cr3"]), "the stack keeps the others");
    assert!(!cat.photo_exists(&storylight_ingest::location::File::parse(&path("a.cr3")).unwrap()).unwrap(), "its row is gone");
    let still_listed: Vec<String> = cat.images_of(COLL).unwrap().into_iter().map(|i| i.filename).collect();
    assert!(!still_listed.contains(&"a.cr3".to_string()), "and the collection no longer lists it: {still_listed:?}");
    assert!(still_listed.contains(&"b.cr3".to_string()));
}

#[test]
fn forgetting_the_only_member_drops_the_stack() {
    let cat = seeded("alone");
    cat.photo_forget(&storylight_ingest::location::File::parse(&format!("{COLL}/d.cr3")).unwrap()).unwrap();
    let stacks = cat.stacks_of(COLL).unwrap();
    assert_eq!(stacks.len(), 1, "the stack of one went with its file");
    assert_eq!(stacks[0].files, files(&["a.cr3", "b.cr3", "c.cr3"]));
}

#[test]
fn a_recycled_cover_is_unpinned_and_an_unknown_path_is_no_error() {
    let cat = seeded("cover");
    cat.collection_set_cover(COLL, Some(&format!("{COLL}/b.cr3"))).unwrap();
    cat.photo_forget(&storylight_ingest::location::File::parse(&format!("{COLL}/a.cr3")).unwrap()).unwrap();
    let cover = |c: &Catalog| c.collections().unwrap().into_iter().find(|(p, ..)| p == COLL).and_then(|(_, _, _, cv)| cv);
    assert!(cover(&cat).is_some(), "another file's cover stays");
    cat.photo_forget(&storylight_ingest::location::File::parse(&format!("{COLL}/b.cr3")).unwrap()).unwrap();
    assert_eq!(cover(&cat), None, "the cover that was recycled is cleared");
    cat.photo_forget(&storylight_ingest::location::File::parse(&format!("{COLL}/never-there.cr3")).unwrap()).unwrap();
}
