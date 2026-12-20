//! A develop edit the app cannot read is kept, not overwritten, by the next write (#267, audit DEV-17): every write of an edit
//! (a slider gesture, undo, redo, the plain save) stashes the old row under `meta` `develop_corrupt_backup:<path>` when it is
//! not JSON, or when it is JSON that does not fit an edit (a null for a number, a float for a whole turn), as the app says.

use storylight_catalog::Catalog;

const IMG: &str = r"E:\Photography\2026\Backup\IMG_0001.CR3";

fn open(tag: &str) -> Catalog {
    let dir = std::env::temp_dir().join(format!("storylight-develop-backup-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap().0
}

fn backup(cat: &Catalog) -> Option<String> {
    cat.meta_get(&format!("develop_corrupt_backup:{}", storylight_catalog::canon(IMG))).unwrap()
}

/// What "an edit the app can read" means here: a JSON object whose `exposure` is a number (the app installs the real check,
/// a parse as its `DevelopEdit`).
fn fits(s: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(s).ok().and_then(|v| v.get("exposure").map(|e| e.is_number())).unwrap_or(false)
}

#[test]
fn a_write_inside_a_transaction_keeps_a_row_it_cannot_read() {
    storylight_catalog::set_develop_validator(fits);
    let cat = open("tx");
    cat.develop_set(IMG, r#"{"exposure":0.5}"#).unwrap();
    // a gesture writes through the transaction
    cat.transaction(|tx| tx.develop_write(&storylight_ingest::location::File::parse(IMG).unwrap(), r#"{"exposure":0.6}"#)).unwrap();
    assert_eq!(backup(&cat), None, "a row the app reads is not backed up");

    // a row that is not JSON at all (a crash), then a gesture
    cat.transaction(|tx| tx.develop_write(&storylight_ingest::location::File::parse(IMG).unwrap(), "{not json")).unwrap();
    assert_eq!(backup(&cat), None, "the good row it replaced was no problem");
    cat.transaction(|tx| tx.develop_write(&storylight_ingest::location::File::parse(IMG).unwrap(), r#"{"exposure":0.7}"#)).unwrap();
    assert_eq!(backup(&cat).as_deref(), Some("{not json"), "an unparseable row is kept before the next write replaces it");

    // JSON of the wrong shape (a null for a number), then undo
    cat.transaction(|tx| tx.develop_write(&storylight_ingest::location::File::parse(IMG).unwrap(), r#"{"exposure":null,"contrast":3}"#)).unwrap();
    cat.transaction(|tx| tx.develop_write(&storylight_ingest::location::File::parse(IMG).unwrap(), r#"{"exposure":0.1}"#)).unwrap();
    assert_eq!(backup(&cat).as_deref(), Some(r#"{"exposure":null,"contrast":3}"#), "a mistyped row is kept too");
}

#[test]
fn the_plain_save_keeps_a_mistyped_row_as_well() {
    storylight_catalog::set_develop_validator(fits);
    let cat = open("save");
    cat.develop_set(IMG, r#"{"exposure":"loud"}"#).unwrap();
    cat.develop_set(IMG, r#"{"exposure":0.2}"#).unwrap();
    // the first save also stamped the lens choice into the row, so compare the field that made it unreadable
    let kept: serde_json::Value = serde_json::from_str(&backup(&cat).expect("the unreadable row was kept")).unwrap();
    assert_eq!(kept["exposure"], "loud");
}
