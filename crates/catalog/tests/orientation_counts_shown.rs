//! #925: Welcome's "mostly portrait" vote counts each photo by the shape it SHOWS (its edit's crop and quarter turns), not the camera's.

mod common;
use common::tmp;

use storylight_catalog::{Catalog, ExifRow, LoadedImage};

const COLL: &str = "e:/photography/shoot";

fn row(file: &str, w: u32, h: u32) -> ExifRow {
    ExifRow { path: format!("{COLL}/{file}"), model: None, exif_json: Some("{}".into()), captured_at: None, width: Some(w), height: Some(h) }
}

#[test]
fn a_turn_or_a_crop_moves_a_photo_between_portrait_and_landscape() {
    let (cat, _) = Catalog::open_at(&tmp("orient-shown"), None).unwrap();
    cat.collection_add(COLL, "Shoot", "import").unwrap();
    let names = ["p1.cr3", "p2.cr3", "p3.cr3", "l1.cr3"];
    let imgs: Vec<LoadedImage> = names.iter().map(|f| LoadedImage { path: format!("{COLL}/{f}"), captured_at: Some(1) }).collect();
    cat.load_images(&imgs).unwrap();
    cat.set_exif_rows(&[row("p1.cr3", 4000, 6000), row("p2.cr3", 4000, 6000), row("p3.cr3", 4000, 6000), row("l1.cr3", 6000, 4000)]).unwrap();
    assert_eq!(cat.orientation_counts_under(COLL).unwrap(), (3, 1));
    cat.develop_set(&format!("{COLL}/p1.cr3"), r#"{"rotate_quarters":1}"#).unwrap(); // turned: landscape
    cat.develop_set(&format!("{COLL}/p2.cr3"), r#"{"crop_top":0.4,"crop_bottom":0.4}"#).unwrap(); // cut to a band: landscape
    cat.develop_set(&format!("{COLL}/l1.cr3"), r#"{"rotate_quarters":3}"#).unwrap(); // turned: portrait
    cat.develop_set(&format!("{COLL}/p3.cr3"), r#"{"exposure":0.5}"#).unwrap(); // colour only: unchanged
    assert_eq!(cat.orientation_counts_under(COLL).unwrap(), (2, 2));
}
