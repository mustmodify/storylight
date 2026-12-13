//! Synchronize (#686): every folder under the library root that holds media becomes a collection, and its files
//! photo rows, with no decode. Again is safe; what is gone from the disk is noted (`missing_since`), never deleted.

mod common;
use common::tmpdir;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use storylight_catalog::{Actor, Catalog, SeqId, SyncReport};

fn touch(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(name), b"x").unwrap();
}

/// root/2026/a (2 photos), root/2026/a/b (1), root/2026/c (1 + _scratch/ with 1), root/empty.
fn tree() -> PathBuf {
    let root = tmpdir("sync-tree");
    let y = root.join("2026");
    touch(&y.join("a"), "1.cr3");
    touch(&y.join("a"), "2.cr3");
    touch(&y.join("a").join("b"), "3.cr3");
    touch(&y.join("c"), "4.cr3");
    touch(&y.join("c").join("_scratch"), "5.cr3");
    std::fs::create_dir_all(root.join("empty")).unwrap();
    root
}

fn catalog() -> Catalog {
    Catalog::open_at(&tmpdir("sync-cat").join("catalog.slcat"), None).unwrap().0
}

fn sync(cat: &Catalog, root: &Path) -> SyncReport {
    cat.sync_library(&root.to_string_lossy(), &AtomicBool::new(false), &mut |_, _| {}).unwrap()
}

fn paths(cat: &Catalog) -> Vec<String> {
    let mut v: Vec<String> = cat.collections().unwrap().into_iter().map(|c| c.0.to_lowercase()).collect();
    v.sort();
    v
}

fn key(root: &Path, rel: &str) -> String {
    format!("{}/{}", root.to_string_lossy().replace('\\', "/"), rel).to_lowercase()
}

#[test]
fn folders_with_media_become_collections_and_their_files_photo_rows() {
    let root = tree();
    let cat = catalog();
    let r = sync(&cat, &root);
    assert_eq!((r.new_folders, r.new_photos), (3, 4), "{r:?}");
    assert_eq!(paths(&cat), vec![key(&root, "2026/a"), key(&root, "2026/a/b"), key(&root, "2026/c")], "a, a/b and c; not _scratch, empty or the year");
    for f in ["2026/a/1.cr3", "2026/a/2.cr3", "2026/a/b/3.cr3", "2026/c/4.cr3"] {
        assert!(cat.photo_id_of(&storylight_ingest::location::File::parse(&root.join(f).to_string_lossy()).unwrap()).unwrap().is_some(), "{f}");
    }
    assert!(cat.photo_id_of(&storylight_ingest::location::File::parse(&root.join("2026/c/_scratch/5.cr3").to_string_lossy()).unwrap()).unwrap().is_none());
}

#[test]
fn again_reports_nothing_new_and_leaves_a_flag_alone() {
    let root = tree();
    let cat = catalog();
    sync(&cat, &root);
    let one = root.join("2026/a/1.cr3").to_string_lossy().to_string();
    cat.set_flag(&storylight_ingest::location::File::parse(&one).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    let r = sync(&cat, &root);
    assert_eq!((r.new_folders, r.new_photos, r.missing_folders, r.missing_photos), (0, 0, 0, 0), "{r:?}");
    assert_eq!(cat.flags_under(&root.join("2026/a").to_string_lossy()).unwrap().len(), 1, "the pick is still there");
}

#[test]
fn a_folder_that_goes_is_noted_missing_not_deleted_and_clears_when_it_returns() {
    let root = tree();
    let cat = catalog();
    sync(&cat, &root);
    let c = root.join("2026/c");
    let moved = tmpdir("sync-away").join("c");
    std::fs::rename(&c, &moved).unwrap();
    let r = sync(&cat, &root);
    assert_eq!((r.missing_folders, r.missing_photos), (1, 1), "{r:?}");
    assert_eq!(cat.collections_missing().unwrap().iter().map(|p| p.to_lowercase()).collect::<Vec<_>>(), vec![key(&root, "2026/c")]);
    assert!(paths(&cat).contains(&key(&root, "2026/c")), "the collection stays");
    assert!(cat.photo_id_of(&storylight_ingest::location::File::parse(&c.join("4.cr3").to_string_lossy()).unwrap()).unwrap().is_some(), "and so does its photo row");
    std::fs::rename(&moved, &c).unwrap();
    let r = sync(&cat, &root);
    assert_eq!((r.missing_folders, r.missing_photos), (0, 0), "{r:?}");
    assert!(cat.collections_missing().unwrap().is_empty(), "found again");
}

#[test]
fn a_file_that_goes_is_counted_and_its_row_stays() {
    let root = tree();
    let cat = catalog();
    sync(&cat, &root);
    std::fs::remove_file(root.join("2026/a/2.cr3")).unwrap();
    let r = sync(&cat, &root);
    assert_eq!((r.new_photos, r.missing_photos), (0, 1), "{r:?}");
    assert!(cat.photo_id_of(&storylight_ingest::location::File::parse(&root.join("2026/a/2.cr3").to_string_lossy()).unwrap()).unwrap().is_some());
}

#[test]
fn new_files_in_a_known_folder_are_added() {
    let root = tree();
    let cat = catalog();
    sync(&cat, &root);
    touch(&root.join("2026/a"), "9.cr3");
    touch(&root.join("2027/z"), "1.cr3");
    let r = sync(&cat, &root);
    assert_eq!((r.new_folders, r.new_photos), (1, 2), "{r:?}");
}

#[test]
fn a_root_that_is_not_there_is_an_error_not_a_wave_of_missing_folders() {
    let root = tree();
    let cat = catalog();
    sync(&cat, &root);
    let gone = root.join("nope");
    let e = cat.sync_library(&gone.to_string_lossy(), &AtomicBool::new(false), &mut |_, _| {});
    assert!(e.is_err());
    assert!(cat.collections_missing().unwrap().is_empty());
}

#[cfg(windows)]
#[test]
fn a_junction_inside_the_tree_is_not_followed() {
    let root = tree();
    let outside = tmpdir("sync-outside");
    touch(&outside.join("deep"), "o.cr3");
    let link = root.join("2026").join("link");
    let st = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&outside).output().unwrap();
    assert!(st.status.success(), "{}", String::from_utf8_lossy(&st.stdout));
    let cat = catalog();
    let r = sync(&cat, &root);
    assert_eq!((r.new_folders, r.new_photos), (3, 4), "the junction's target is not walked: {r:?}");
    let _ = std::fs::remove_dir(&link);
}

#[test]
fn a_cancel_leaves_whole_folders_and_the_next_run_finishes() {
    let root = tree();
    let cat = catalog();
    let cancel = AtomicBool::new(false);
    let r = cat
        .sync_library(&root.to_string_lossy(), &cancel, &mut |done, total| {
            assert_eq!(total, 3);
            if done == 1 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .unwrap();
    assert!(r.cancelled);
    assert_eq!(r.new_folders, 1, "{r:?}");
    let first = cat.collections().unwrap();
    assert_eq!(first.len(), 1);
    let have = cat.photo_summary_in(&first[0].0).unwrap().photos as u32;
    assert_eq!(have, r.new_photos, "the folder came whole");
    let r2 = sync(&cat, &root);
    assert!(!r2.cancelled);
    assert_eq!((r2.new_folders, r2.new_photos + have), (2, 4), "{r2:?}");
}
