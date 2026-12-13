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
    let (cat, _) = Catalog::open_at(&tmp(name), None).unwrap();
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
    cat.set_flag(&storylight_ingest::location::File::parse("e:/photography/2026/zoo/img_0001.cr3").unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    cat.photo_add(&rows(&[("IMG_0001.CR3", 1000), ("IMG_0002.CR3", 1010)])).unwrap();
    assert_eq!(cat.images_of(COLL).unwrap().len(), 2, "one row per photo");
    assert_eq!(cat.photo_flag_label("e:/photography/2026/zoo/img_0001.cr3").unwrap().0, 1, "the flag survived");
}

/// #261: a decode failure is recorded for a photo of a registered collection, and makes no row for a path
/// outside one (a card file, a stray folder): it would show up as a phantom frame and a badge nobody can explain.
#[test]
fn a_decode_error_makes_a_row_only_inside_a_registered_collection() {
    let cat = seeded("decode-error");
    let inside = format!("{COLL}/img_0001.cr3");
    let outside = "f:/dcim/100canon/img_9999.cr3";
    cat.set_decode_error(&inside, "corrupt raw header").unwrap();
    cat.set_decode_error(outside, "corrupt raw header").unwrap();
    assert_eq!(cat.decode_error(&inside).unwrap().as_deref(), Some("corrupt raw header"));
    assert_eq!(cat.decode_error(outside).unwrap(), None, "no row, so nothing to badge");
    assert!(cat.decode_errors_all().unwrap().keys().all(|p| !p.contains("dcim")));
    // A row that is already there is still marked, wherever it is.
    cat.photo_add(&[(outside.to_string(), 5)]).unwrap();
    cat.set_decode_error(outside, "corrupt raw header").unwrap();
    assert_eq!(cat.decode_error(outside).unwrap().as_deref(), Some("corrupt raw header"));
}
