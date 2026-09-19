//! Photos that land during an import get their rows at once (#559): created
//! with the file's mtime, idempotent, and never undoing what the user did to a
//! photo meanwhile.

use storylight_catalog::{Actor, Catalog, SeqId};

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-photoadd-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("catalog.slcat")
}

const COLL: &str = "e:/photography/2026/zoo";

fn seeded(name: &str) -> Catalog {
    let (cat, _) = Catalog::open_at(&tmp(name), None, None).unwrap();
    cat.collection_add(COLL, "Zoo", "import").unwrap();
    cat
}

fn rows(names: &[(&str, i64)]) -> Vec<(String, i64)> {
    names.iter().map(|(n, t)| (format!("E:/Photography/2026/Zoo/{n}"), *t)).collect()
}

#[test]
fn landed_photos_get_rows_with_their_mtime_in_one_call() {
    let cat = seeded("rows");
    cat.photo_add(&rows(&[("IMG_0001.CR3", 1000), ("IMG_0002.CR3", 1010)])).unwrap();
    let mut listed = cat.images_of(COLL).unwrap();
    listed.sort_by(|a, b| a.filename.cmp(&b.filename));
    let got: Vec<(String, Option<i64>, Option<i64>)> = listed.iter().map(|i| (i.filename.clone(), i.captured_at, i.mtime)).collect();
    assert_eq!(
        got,
        vec![
            ("img_0001.cr3".to_string(), Some(1000), Some(1000)),
            ("img_0002.cr3".to_string(), Some(1010), Some(1010))
        ],
        "the mtime is the capture time until EXIF says otherwise, and is stored beside it"
    );
}

#[test]
fn adding_again_changes_nothing_and_keeps_a_flag_set_meanwhile() {
    let cat = seeded("again");
    cat.photo_add(&rows(&[("IMG_0001.CR3", 1000)])).unwrap();
    // The user picks the photo while the import is still running.
    cat.set_flag("e:/photography/2026/zoo/img_0001.cr3", 1, Actor::User, SeqId::next()).unwrap();
    cat.photo_add(&rows(&[("IMG_0001.CR3", 1000), ("IMG_0002.CR3", 1010)])).unwrap();
    assert_eq!(cat.images_of(COLL).unwrap().len(), 2, "one row per photo");
    assert_eq!(cat.photo_flag_label("e:/photography/2026/zoo/img_0001.cr3").unwrap().0, 1, "the flag survived");
}
