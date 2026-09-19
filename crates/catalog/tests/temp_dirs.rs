//! The shared temp-folder helper hands every caller a folder of its own (DVT-9).

mod common;

#[test]
fn two_callers_with_the_same_name_get_different_empty_folders() {
    let (a, b) = (common::tmpdir("same"), common::tmpdir("same"));
    assert_ne!(a, b, "the same name is not the same folder");
    std::fs::write(a.join("mark"), b"x").unwrap();
    assert!(!b.join("mark").exists(), "one caller's files are not the other's");
    assert_eq!(std::fs::read_dir(&b).unwrap().count(), 0, "a new folder is empty");
    assert!(a.file_name().unwrap().to_string_lossy().contains(&std::process::id().to_string()), "the process id is in the name");
}

#[test]
fn a_catalog_path_sits_in_a_folder_of_its_own() {
    let (a, b) = (common::tmp("cat"), common::tmp("cat"));
    assert_ne!(a.parent(), b.parent());
    assert!(a.file_name().unwrap() == "catalog.slcat" && a.parent().unwrap().is_dir());
}
