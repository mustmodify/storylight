//! `Catalog::walk_register` (#324): the photo-holding folders under a root become collections, once.

mod common;
use common::tmpdir;
use storylight_catalog::Catalog;

/// A tree: two shoots (one with a nested one), a scratch folder with a shoot inside, an empty folder.
fn tree(name: &str) -> std::path::PathBuf {
    let root = tmpdir(name).join("lib");
    for (dir, file) in [("ShootA", "a.cr3"), ("ShootB", "b.cr3"), ("ShootB/Nested", "c.cr3"), ("_scratch", "d.cr3"), ("_scratch/Inner", "e.cr3"), (".hidden", "f.cr3")] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
        std::fs::write(root.join(dir).join(file), b"raw").unwrap();
    }
    std::fs::create_dir_all(root.join("Empty")).unwrap();
    root
}

/// (name, walked) of every collection.
fn sources(cat: &Catalog) -> Vec<(String, bool)> {
    let walked = cat.walked_collections().unwrap();
    let mut v: Vec<(String, bool)> = cat.collections().unwrap().into_iter().map(|c| (c.1, walked.contains(&c.0))).collect();
    v.sort();
    v
}

#[test]
fn the_photo_folders_become_collections_marked_walk_and_the_scratch_ones_do_not() {
    let root = tree("walk");
    let (cat, _) = Catalog::open_at(&root.parent().unwrap().join("c.slcat"), None, None).unwrap();
    let added = cat.walk_register(&root, true, true, &|| false).unwrap();
    assert_eq!(added.len(), 3, "{added:?}");
    assert_eq!(
        sources(&cat),
        vec![("Nested".into(), true), ("ShootA".into(), true), ("ShootB".into(), true)],
        "_scratch, its Inner, .hidden and the empty folder are not collections"
    );
    // again: nothing new
    assert!(cat.walk_register(&root, true, true, &|| false).unwrap().is_empty());
}

#[test]
fn a_folder_already_registered_keeps_its_source_and_the_root_is_registered_only_when_asked_and_holding_photos() {
    let root = tree("known");
    let (cat, _) = Catalog::open_at(&root.parent().unwrap().join("c.slcat"), None, None).unwrap();
    cat.collection_add(&root.join("ShootA").to_string_lossy(), "ShootA", "registered").unwrap();
    let added = cat.walk_register(&root, true, true, &|| false).unwrap();
    assert_eq!(added.len(), 2, "ShootA was already there: {added:?}");
    assert!(sources(&cat).contains(&("ShootA".into(), false)), "it keeps its own mark: not walked");
    // a root that holds photos itself is registered with include_root, not without
    std::fs::write(root.join("top.cr3"), b"raw").unwrap();
    let (cat2, _) = Catalog::open_at(&root.parent().unwrap().join("c2.slcat"), None, None).unwrap();
    assert_eq!(cat2.walk_register(&root, true, false, &|| false).unwrap().len(), 3);
    assert_eq!(cat2.walk_register(&root, true, true, &|| false).unwrap().len(), 1, "now the root itself");
}

#[test]
fn a_cancelled_walk_keeps_what_it_registered() {
    let root = tree("cancel");
    let (cat, _) = Catalog::open_at(&root.parent().unwrap().join("c.slcat"), None, None).unwrap();
    // cancelled before the first folder: nothing
    assert!(cat.walk_register(&root, true, true, &|| true).unwrap().is_empty());
    // cancelled after two folders have been asked about: what was registered by then stays
    let asked = std::cell::Cell::new(0);
    let added = cat.walk_register(&root, true, true, &|| { asked.set(asked.get() + 1); asked.get() > 2 }).unwrap();
    assert!(added.len() < 3, "{added:?}");
    assert_eq!(sources(&cat).len(), added.len());
}
