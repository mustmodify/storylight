//! #688: a photo's first stored edit takes the lens-correction setting as its own choice, so changing the setting
//! later leaves edited photos as they were; the Develop screen's whole-edit saves keep that choice.

mod common;
use common::tmp;

use serde_json::Value;
use storylight_catalog::Catalog;

fn stored(cat: &Catalog, path: &str) -> Value {
    serde_json::from_str(&cat.develop_get(path).unwrap().expect("a stored edit").0).unwrap()
}

fn setting(cat: &Catalog, on: bool) {
    let mut s = cat.settings();
    s.lens_correction_default = on;
    cat.save_settings(&s).unwrap();
}

#[test]
fn the_first_edit_snapshots_the_setting_and_a_later_change_of_it_does_not_touch_the_photo() {
    let (cat, _) = Catalog::open_at(&tmp("lens-snapshot"), None).unwrap();
    assert!(cat.settings().lens_correction_default, "on unless turned off");
    cat.develop_set("e:/p/a.cr3", r#"{"exposure":0.5}"#).unwrap();
    assert_eq!(stored(&cat, "e:/p/a.cr3")["lens_correction"], Value::Bool(true));

    setting(&cat, false);
    cat.develop_set("e:/p/b.cr3", r#"{"exposure":0.5}"#).unwrap();
    assert_eq!(stored(&cat, "e:/p/b.cr3")["lens_correction"], Value::Bool(false), "the setting at the first edit");
    cat.develop_set("e:/p/a.cr3", r#"{"exposure":0.7}"#).unwrap();
    assert_eq!(stored(&cat, "e:/p/a.cr3")["lens_correction"], Value::Bool(true), "an edited photo keeps what it showed");
    assert_eq!(stored(&cat, "e:/p/a.cr3")["exposure"], 0.7);
}

#[test]
fn a_whole_edit_that_names_a_choice_keeps_it_and_one_that_names_none_keeps_the_stored_one() {
    let (cat, _) = Catalog::open_at(&tmp("lens-carry"), None).unwrap();
    cat.develop_set("e:/p/a.cr3", r#"{"lens_correction":false,"exposure":0.1}"#).unwrap();
    assert_eq!(stored(&cat, "e:/p/a.cr3")["lens_correction"], Value::Bool(false), "an explicit choice is stored as given");
    cat.develop_set("e:/p/a.cr3", r#"{"lens_correction":null,"exposure":0.2}"#).unwrap();
    assert_eq!(stored(&cat, "e:/p/a.cr3")["lens_correction"], Value::Bool(false), "the screen's save does not know the field");
    cat.develop_set("e:/p/a.cr3", r#"{"lens_correction":true,"exposure":0.2}"#).unwrap();
    assert_eq!(stored(&cat, "e:/p/a.cr3")["lens_correction"], Value::Bool(true), "flipping it in Develop");
}

#[test]
fn a_change_made_through_a_transaction_is_stored_as_given_so_its_undo_is_exact() {
    let (cat, _) = Catalog::open_at(&tmp("lens-tx"), None).unwrap();
    cat.transaction(|tx| {
        assert!(tx.lens_correction_default());
        tx.develop_write(&storylight_ingest::location::File::parse("e:/p/a.cr3").unwrap(), r#"{"exposure":0.5}"#)
    })
    .unwrap();
    assert!(stored(&cat, "e:/p/a.cr3").get("lens_correction").is_none(), "the change itself names the choice, when it means to");
}
