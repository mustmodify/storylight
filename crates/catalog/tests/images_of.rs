//! `images_of` is a collection's OWN photos: a folder's direct children, not its
//! subfolders' (#213).

mod common;
use common::{tmp};

use storylight_catalog::{Catalog, LoadedImage};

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

/// The scan notes each file's mtime next to its capture time (HDR WP2: the
/// capture time no longer changes when a file is edited, so the UI versions
/// thumbnails by the mtime, and a reopened collection must still have it).
#[test]
fn the_files_mtime_is_kept_beside_its_capture_time() {
    let (cat, _) = Catalog::open_at(&tmp("mtime"), None, None).unwrap();
    cat.collection_add("e:/photography/shoot", "Shoot", "registered").unwrap();
    load(&cat, &["e:/photography/shoot/a.cr3", "e:/photography/shoot/b.cr3"]);
    let mtime_of = |name: &str| {
        cat.images_of("e:/photography/shoot").unwrap().into_iter().find(|i| i.filename == name).unwrap().mtime
    };
    assert_eq!(mtime_of("a.cr3"), None, "unknown until a scan notes it");

    cat.set_mtimes(&[("E:/Photography/Shoot/a.CR3".into(), 777)]).unwrap();
    assert_eq!(mtime_of("a.cr3"), Some(777), "any spelling of the path finds the row");
    assert_eq!(mtime_of("b.cr3"), None);

    cat.set_mtimes(&[("e:/photography/shoot/a.cr3".into(), 888)]).unwrap();
    assert_eq!(mtime_of("a.cr3"), Some(888), "an edited file's new mtime replaces the old");
}

/// #261: a recorded decode failure belongs to the file as it was. When the scan finds a new mtime the
/// failure is dropped (the file was replaced or repaired, so it is tried again); the same mtime keeps it.
#[test]
fn a_decode_failure_is_forgotten_when_the_files_mtime_changes() {
    let (cat, _) = Catalog::open_at(&tmp("decodeerr"), None, None).unwrap();
    cat.collection_add("e:/photography/shoot", "Shoot", "registered").unwrap();
    load(&cat, &["e:/photography/shoot/a.cr3"]);
    let path = "e:/photography/shoot/a.cr3";
    cat.set_mtimes(&[(path.into(), 100)]).unwrap();
    cat.set_decode_error(path, "corrupt raw header").unwrap();
    cat.set_mtimes(&[(path.into(), 100)]).unwrap();
    assert_eq!(cat.decode_error(path).unwrap().as_deref(), Some("corrupt raw header"), "the same file keeps its mark");
    cat.set_mtimes(&[(path.into(), 200)]).unwrap();
    assert_eq!(cat.decode_error(path).unwrap(), None, "a changed file is tried again");
}
