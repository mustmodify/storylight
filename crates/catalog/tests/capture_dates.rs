//! TODO #165(a): the grouping scan's file-mtime guess must never replace a real
//! EXIF capture time, and rows it already overwrote are put back from what the
//! EXIF pass stored.

use storylight_catalog::{Catalog, ExifRow, LoadedImage};

const COLL: &str = "e:/photography/shoot";
const EXIF_TIME: i64 = 1_700_000_000; // the shutter
const MTIME: i64 = 1_759_000_000; // the day the folder was copied

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-dates-test-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("catalog.slcat")
}

fn exif_row(file: &str, json: &str, col: Option<i64>) -> ExifRow {
    ExifRow {
        path: format!("{COLL}/{file}"),
        model: Some("Canon EOS R5".into()),
        exif_json: Some(json.into()),
        captured_at: col,
        width: Some(8192),
        height: Some(5464),
    }
}

fn captured(cat: &Catalog, file: &str) -> Option<i64> {
    cat.images_of(COLL).unwrap().into_iter().find(|i| i.filename == file).unwrap().captured_at
}

fn scan_load(cat: &Catalog, files: &[&str]) {
    let imgs: Vec<LoadedImage> = files
        .iter()
        .map(|f| LoadedImage { path: format!("{COLL}/{f}"), captured_at: Some(MTIME) })
        .collect();
    cat.load_images(&imgs).unwrap();
}

#[test]
fn the_scan_never_overwrites_an_exif_capture_time() {
    let (cat, _) = Catalog::open_at(&tmp("keep"), None, None).unwrap();
    cat.collection_add(COLL, "Shoot", "import").unwrap();
    let json = format!(r#"{{"model":"Canon EOS R5","captured_at":{EXIF_TIME}}}"#);
    cat.set_exif_rows(&[
        exif_row("a.cr3", &json, Some(EXIF_TIME)),
        // EXIF pass ran but the file had no DateTimeOriginal.
        exif_row("b.cr3", r#"{"model":"Canon EOS R5","captured_at":null}"#, None),
        // A malformed blob must read as "no EXIF time", not fail the batch.
        exif_row("c.cr3", "not json", None),
    ])
    .unwrap();

    // The grouping scan persists its mtime guess for every frame, plus one the
    // EXIF pass has never seen.
    scan_load(&cat, &["a.cr3", "b.cr3", "c.cr3", "d.jpg"]);

    assert_eq!(captured(&cat, "a.cr3"), Some(EXIF_TIME), "the scan overwrote the EXIF time");
    assert_eq!(captured(&cat, "b.cr3"), Some(MTIME), "no EXIF time: mtime is the best guess");
    assert_eq!(captured(&cat, "c.cr3"), Some(MTIME));
    assert_eq!(captured(&cat, "d.jpg"), Some(MTIME));
}

#[test]
fn rows_the_scan_already_overwrote_are_restored() {
    let (cat, _) = Catalog::open_at(&tmp("restore"), None, None).unwrap();
    cat.collection_add(COLL, "Shoot", "import").unwrap();
    cat.collection_add("e:/photography/other", "Other", "import").unwrap();
    let json = format!(r#"{{"captured_at":{EXIF_TIME}}}"#);
    // The damage as it exists in catalogs today: the EXIF time is in the blob,
    // but the column holds the scan's mtime.
    cat.set_exif_rows(&[exif_row("a.cr3", &json, Some(MTIME)), exif_row("b.cr3", "{}", Some(MTIME))])
        .unwrap();
    let other = ExifRow { path: "e:/photography/other/z.cr3".into(), ..exif_row("z.cr3", &json, Some(MTIME)) };
    cat.set_exif_rows(&[other]).unwrap();

    assert_eq!(cat.restore_exif_capture_times(COLL).unwrap(), 1);
    assert_eq!(captured(&cat, "a.cr3"), Some(EXIF_TIME));
    assert_eq!(captured(&cat, "b.cr3"), Some(MTIME), "no EXIF time in the blob: left alone");
    // Scoped to the directory: the other collection is untouched until its turn.
    let z = cat.images_of("e:/photography/other").unwrap();
    assert_eq!(z[0].captured_at, Some(MTIME));

    // Idempotent.
    assert_eq!(cat.restore_exif_capture_times(COLL).unwrap(), 0);
}
