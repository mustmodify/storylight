//! #724: which collections still need their camera-info pass. A collection that holds a raw with no stored camera info
//! (its pass never ran) is listed; one whose raws all have it, one with only JPEGs, and one whose raw failed to decode are not.

mod common;
use common::tmp;

use storylight_catalog::{Catalog, ExifRow};

fn row(path: &str) -> ExifRow {
    ExifRow { path: path.into(), model: Some("EOS R5".into()), exif_json: Some("{\"model\":\"EOS R5\"}".into()), captured_at: Some(1000), width: Some(100), height: Some(80) }
}

#[test]
fn a_collection_with_a_raw_lacking_camera_info_is_listed_once_and_the_others_are_not() {
    let (cat, _) = Catalog::open_at(&tmp("camera-info-queue"), None, None).unwrap();
    for (path, name) in [("e:/p/never", "Never"), ("e:/p/done", "Done"), ("e:/p/jpegs", "Jpegs"), ("e:/p/broken", "Broken"), ("e:/p/mixed", "Mixed")] {
        cat.collection_add(path, name, "registered").unwrap();
    }
    let rows = |dir: &str, names: &[&str]| names.iter().map(|n| (format!("E:/P/{dir}/{n}"), 1000)).collect::<Vec<_>>();
    cat.photo_add(&rows("never", &["a.CR3", "b.CR3"])).unwrap(); // two raws, none read: listed (once)
    cat.photo_add(&rows("done", &["a.CR3"])).unwrap();
    cat.set_exif_rows(&[row("e:/p/done/a.cr3")]).unwrap(); // read: not listed
    cat.photo_add(&rows("jpegs", &["a.JPG", "b.JPG"])).unwrap(); // JPEGs are never read: not listed
    cat.photo_add(&rows("broken", &["a.CR3"])).unwrap();
    cat.set_decode_error("e:/p/broken/a.cr3", "bad header").unwrap(); // failed to decode: not retried every start
    cat.photo_add(&rows("mixed", &["a.CR3", "b.JPG"])).unwrap(); // one raw unread among JPEGs: listed
    let got = cat.collections_lacking_camera_info().unwrap();
    assert_eq!(got, vec!["e:/p/never".to_string(), "e:/p/mixed".to_string()], "in collection order, each once");
}
