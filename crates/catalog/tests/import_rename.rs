//! The names an import gave its copies (#794, schema v30) are kept on the import's record: written once, read back, and left alone by
//! the writes that follow (finish, verify, import new), so a card file's copy is found by its new name afterwards.

use std::collections::BTreeMap;
use storylight_catalog::Catalog;
use storylight_ingest as ing;

const KEY: &str = "VOL1|IMG_0001.CR3|1700000000";

fn catalog(tag: &str) -> Catalog {
    let d = std::env::temp_dir().join(format!("storylight-import-rename-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Catalog::open_at(&d.join("catalog.slcat"), None).unwrap().0
}

fn record(count: usize) -> ing::ImportRecord {
    ing::ImportRecord { destination: r"E:\Photography\Trip".into(), imported_at: "".into(), file_count: count, verified: false, content_hash: "h".into(), copies: vec![] }
}

#[test]
fn an_import_without_renaming_has_no_names_and_one_that_renamed_gets_them_back() {
    let cat = catalog("round");
    assert!(cat.import_rename_get(KEY).unwrap().is_none(), "no record at all");
    cat.import_put(KEY, &record(2)).unwrap();
    assert!(cat.import_rename_get(KEY).unwrap().is_none(), "a record whose copies kept the card's names");
    let names: BTreeMap<String, String> = [("100CANON/IMG_0001.CR3".to_string(), "trip-1.CR3".to_string())].into();
    let rn = ing::RenameRecord { base: "trip".into(), names };
    cat.import_rename_put(KEY, &rn).unwrap();
    assert_eq!(cat.import_rename_get(KEY).unwrap(), Some(rn.clone()));
    // the record is written again as the import goes on (finish, verify, import new): the names stay
    cat.import_put(KEY, &record(5)).unwrap();
    assert_eq!(cat.import_rename_get(KEY).unwrap(), Some(rn), "import_put leaves the names alone");
    assert_eq!(cat.import_get(KEY).unwrap().unwrap().file_count, 5);
}

#[test]
fn names_for_an_event_that_has_no_record_are_not_made_up() {
    let cat = catalog("none");
    cat.import_rename_put("nothing|here|1", &ing::RenameRecord { base: "x".into(), names: BTreeMap::new() }).unwrap();
    assert!(cat.import_rename_get("nothing|here|1").unwrap().is_none(), "no row, so nothing was kept");
}
