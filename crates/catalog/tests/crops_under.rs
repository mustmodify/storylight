//! The shape part of the develop edits under a collection (#875): a crop or an odd number of quarter turns is listed,
//! a colour-only edit, a straighten and a half turn are not; a sibling folder with the same start is not either.

use storylight_catalog::Catalog;

#[test]
fn only_the_edits_that_change_the_shape_are_listed_and_only_under_the_folder() {
    let d = std::env::temp_dir().join(format!("storylight-crops-under-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let (cat, _) = Catalog::open_at(&d.join("t.slcat"), None).unwrap();
    for c in ["E:/Photos/Shoot", "E:/Photos/Shoot2"] {
        cat.collection_add(c, "c", "import").unwrap();
    }
    cat.develop_set("E:/Photos/Shoot/crop.cr3", r#"{"crop_left":0.25,"crop_right":0.25}"#).unwrap();
    cat.develop_set("E:/Photos/Shoot/turn.cr3", r#"{"rotate_quarters":1}"#).unwrap();
    cat.develop_set("E:/Photos/Shoot/back.cr3", r#"{"rotate_quarters":-1}"#).unwrap();
    cat.develop_set("E:/Photos/Shoot/half.cr3", r#"{"rotate_quarters":2,"straighten":3.0}"#).unwrap();
    cat.develop_set("E:/Photos/Shoot/colour.cr3", r#"{"exposure":0.5}"#).unwrap();
    cat.develop_set("E:/Photos/Shoot2/other.cr3", r#"{"crop_top":0.3}"#).unwrap();
    let got = cat.crops_under("E:/Photos/Shoot").unwrap();
    assert_eq!(got.keys().cloned().collect::<Vec<_>>(), vec!["e:/photos/shoot/back.cr3", "e:/photos/shoot/crop.cr3", "e:/photos/shoot/turn.cr3"]);
    assert_eq!(got["e:/photos/shoot/crop.cr3"], [0.25, 0.0, 0.25, 0.0, 0.0]);
    assert_eq!(got["e:/photos/shoot/back.cr3"][4], 3.0, "-1 quarter turn is 3");
    assert!(cat.crops_under("E:/Photos/Nothing").unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&d);
}
