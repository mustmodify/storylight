//! `images_of` is a collection's OWN photos: a folder's direct children, not its
//! subfolders' (#213). It used to return the whole subtree, so a parent
//! collection grew a broken tile for every photo in a child collection.

use storylight_catalog::{Catalog, LoadedImage};

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-imagesof-test-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("catalog.slcat")
}

fn load(cat: &Catalog, paths: &[&str]) {
    let imgs: Vec<LoadedImage> =
        paths.iter().map(|p| LoadedImage { path: (*p).into(), captured_at: Some(100) }).collect();
    cat.load_images(&imgs).unwrap();
}

fn names(cat: &Catalog, dir: &str) -> Vec<String> {
    let mut v: Vec<String> = cat.images_of(dir).unwrap().into_iter().map(|i| i.path).collect();
    v.sort();
    v
}

#[test]
fn a_parent_collection_lists_only_its_own_photos() {
    let (cat, _) = Catalog::open_at(&tmp("own"), None, None).unwrap();
    cat.collection_add("e:/photography/2025/safari", "Safari", "registered").unwrap();
    cat.collection_add("e:/photography/2025/safari/butterflies", "Butterflies", "registered").unwrap();
    load(
        &cat,
        &[
            "e:/photography/2025/safari/a.cr3",
            "e:/photography/2025/safari/b.cr3",
            // a child's photo, with a filename the parent also has
            "e:/photography/2025/safari/butterflies/a.cr3",
            "e:/photography/2025/safari/butterflies/c.cr3",
            // a sibling whose name merely starts with the same letters
            "e:/photography/2025/safari2/d.cr3",
        ],
    );

    let parent = ["e:/photography/2025/safari/a.cr3", "e:/photography/2025/safari/b.cr3"];
    assert_eq!(names(&cat, "e:/photography/2025/safari"), parent, "no subfolder photos, no sibling-prefix photos");
    assert_eq!(names(&cat, r"E:\Photography\2025\Safari\"), parent, "the spelling of the folder does not matter");
    assert_eq!(
        names(&cat, "e:/photography/2025/safari/butterflies"),
        ["e:/photography/2025/safari/butterflies/a.cr3", "e:/photography/2025/safari/butterflies/c.cr3"],
        "the child still lists its own"
    );
    assert!(names(&cat, "e:/photography/never-opened").is_empty());
}
