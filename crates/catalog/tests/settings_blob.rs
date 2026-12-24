//! The stored settings blob (CAT-41, CAT-23): a field that is missing or cannot be read costs only that field.

use rusqlite::Connection;
use storylight_catalog::Catalog;

fn tmpdir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("sl-settings-blob-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A blob written by an older build (a few keys) keeps those keys and defaults the rest, instead of resetting the lot.
#[test]
fn a_blob_with_few_keys_keeps_them_and_defaults_the_rest() {
    let dir = tmpdir("few");
    let db = dir.join("catalog.slcat");
    drop(Catalog::open_at(&db, None).unwrap());
    Connection::open(&db)
        .unwrap()
        .execute("INSERT INTO settings(key,value) VALUES('app', ?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [r#"{"library_root":"E:/Photography","gap_secs":777}"#])
        .unwrap();
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    let s = cat.settings();
    assert_eq!((s.default_import_path(), s.gap_secs), ("E:/Photography", 777), "what the blob has is kept");
    assert_eq!(s.folder_template, storylight_ingest::Settings::default().folder_template, "what it lacks is the default");
}

/// A blob that is not JSON at all reads as the defaults (and says so on stderr), and saving settings writes the breadcrumb whole.
#[test]
fn an_unreadable_blob_reads_as_defaults_and_a_save_writes_the_breadcrumb_whole() {
    let dir = tmpdir("bad");
    let db = dir.join("catalog.slcat");
    drop(Catalog::open_at(&db, None).unwrap());
    Connection::open(&db).unwrap().execute("INSERT INTO settings(key,value) VALUES('app','{not json') ON CONFLICT(key) DO UPDATE SET value=excluded.value", []).unwrap();
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    assert_eq!(cat.settings().gap_secs, storylight_ingest::Settings::default().gap_secs);
    let mut s = cat.settings();
    s.folders = Some(vec![storylight_ingest::MediaResource::at("E:/Lib")]);
    cat.save_settings(&s).unwrap();
    assert!(std::fs::read_to_string(dir.join("media-resources.json")).unwrap().contains("E:/Lib"));
    assert!(!dir.join("media-resources.json.tmp").exists(), "no temp file is left behind");
}

/// #896 (JW: the entries migrated from Overflow come over with Read-only OFF): a settings blob from before the folder list, with an Overflow place, reads as a
/// list of writable folders; the place is written to like the library; a place marked Read-only stays read in place.
#[test]
fn an_overflow_place_in_an_old_blob_comes_over_as_a_writable_folder_named_by_its_folder() {
    let dir = tmpdir("migrate");
    let db = dir.join("catalog.slcat");
    drop(Catalog::open_at(&db, None).unwrap());
    let blob = r#"{"library_root":"E:/Photography","gap_secs":3600,"overflow":[{"path":"M:/media","name":"Overflow","exclude":["M:/media/2026"],"sensitive":["M:/media/Private"]},{"path":"N:/ro","name":"Overflow","read_only":true}]}"#;
    Connection::open(&db).unwrap().execute("INSERT INTO settings(key,value) VALUES('app', ?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [blob]).unwrap();
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    let s = cat.settings();
    let list = s.folders.clone().expect("a list");
    assert_eq!(list.iter().map(|f| (f.name.as_str(), f.read_only)).collect::<Vec<_>>(), [("Photography", false), ("media", false), ("ro", true)], "named by their folders; only the one marked Read-only is");
    assert_eq!((list[1].exclude.clone(), list[1].sensitive.clone()), (vec!["M:/media/2026".to_string()], vec!["M:/media/Private".to_string()]), "its rules came with it");
    assert_eq!(s.import_destination, "E:/Photography", "imports still go where they went");
    assert!(!cat.media_resource_of("M:/media/1999/Trip/a.cr3").unwrap().read_only, "the migrated folder is written to like the library");
    assert!(cat.media_resource_of("N:/ro/x.cr3").unwrap().read_only, "a Read-only one is read in place");
    assert!(!cat.is_read_only("M:/media/x") && cat.is_read_only("N:/ro/x"));
    // saving writes the list, with the keys older builds read beside it, and a second read changes nothing
    cat.save_settings(&s).unwrap();
    let again = cat.settings();
    assert_eq!(again.folders, s.folders);
    let stored: String = Connection::open(&db).unwrap().query_row("SELECT value FROM settings WHERE key='app'", [], |r| r.get(0)).unwrap();
    let stored: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!((stored["library_root"].as_str(), stored["library_more"].as_array().unwrap().len(), stored["overflow"].as_array().unwrap().len()), (Some("E:/Photography"), 1, 1));
}

/// #896: the stored settings are read on JW's real catalog at the first launch of the build with the folder list. A blob that does not parse whole (a field of
/// the wrong type) loses only that field: the library root, the Overflow places and everything else that reads survive; the settings are never reset to blank.
#[test]
fn a_blob_with_one_field_of_the_wrong_type_keeps_the_library_root_and_every_other_field() {
    let dir = tmpdir("wrongtype");
    let db = dir.join("catalog.slcat");
    drop(Catalog::open_at(&db, None).unwrap());
    let blob = r#"{"library_root":"E:/Photography","gap_secs":777,"overflow":[{"path":"M:/media"}],"folders":"not a list","import_destination":42,"unlock_minutes":"ten"}"#;
    Connection::open(&db).unwrap().execute("INSERT INTO settings(key,value) VALUES('app', ?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [blob]).unwrap();
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    let s = cat.settings();
    assert_eq!((s.default_import_path(), s.gap_secs, s.other_folders().count()), ("E:/Photography", 777, 1), "the library root and what else reads are kept (the old place comes over as a writable folder): {s:?}");
    assert_eq!(s.unlock_minutes, storylight_ingest::Settings::default().unlock_minutes, "only the unreadable field is the default");
    assert_eq!(s.folders.as_ref().map(|l| l.len()), Some(2), "and the list is built from what was kept");
    // a blob that is not an object at all is still the defaults
    Connection::open(&db).unwrap().execute("UPDATE settings SET value='[1,2]' WHERE key='app'", []).unwrap();
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    assert!(cat.settings().list().is_empty());
}
