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
    drop(Catalog::open_at(&db, None, None).unwrap());
    Connection::open(&db)
        .unwrap()
        .execute("INSERT INTO settings(key,value) VALUES('app', ?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [r#"{"library_root":"E:/Photography","gap_secs":777}"#])
        .unwrap();
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    let s = cat.settings();
    assert_eq!((s.library_root.as_str(), s.gap_secs), ("E:/Photography", 777), "what the blob has is kept");
    assert_eq!(s.folder_template, storylight_ingest::Settings::default().folder_template, "what it lacks is the default");
}

/// A blob that is not JSON at all reads as the defaults (and says so on stderr), and saving settings writes the breadcrumb whole.
#[test]
fn an_unreadable_blob_reads_as_defaults_and_a_save_writes_the_breadcrumb_whole() {
    let dir = tmpdir("bad");
    let db = dir.join("catalog.slcat");
    drop(Catalog::open_at(&db, None, None).unwrap());
    Connection::open(&db).unwrap().execute("INSERT INTO settings(key,value) VALUES('app','{not json') ON CONFLICT(key) DO UPDATE SET value=excluded.value", []).unwrap();
    let (cat, _) = Catalog::open_at(&db, None, None).unwrap();
    assert_eq!(cat.settings().gap_secs, storylight_ingest::Settings::default().gap_secs);
    let mut s = cat.settings();
    s.library_root = "E:/Lib".into();
    cat.save_settings(&s).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("library-root.txt")).unwrap(), "E:/Lib");
    assert!(!dir.join("library-root.txt.tmp").exists(), "no temp file is left behind");
}
