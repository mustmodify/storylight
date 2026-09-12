//! Marking an import verified (#558) is one conditional UPDATE of its row. It
//! reads nothing first, so it cannot write back a stale copy of the row over
//! what another writer changed meanwhile, and it only touches the record the
//! verify was started for.

use storylight_catalog::Catalog;
use storylight_ingest as ing;

const KEY: &str = "VOL1|IMG_0001.CR3|1700000000";
const DEST: &str = r"E:\Photography\2026\Concert";
const WHEN: &str = "2026-10-24 12:00:00";

/// A catalog in a fresh folder named after the test and the process.
fn catalog(tag: &str) -> Catalog {
    let d = std::env::temp_dir().join(format!("storylight-import-verified-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Catalog::open_at(&d.join("catalog.slcat"), None, None).unwrap().0
}

fn record(destination: &str, imported_at: &str) -> ing::ImportRecord {
    ing::ImportRecord {
        destination: destination.into(),
        imported_at: imported_at.into(),
        file_count: 678,
        verified: false,
        content_hash: "abc123".into(),
        copies: vec![],
    }
}

#[test]
fn marking_sets_the_flag_of_the_record_and_nothing_else() {
    let cat = catalog("mark");
    cat.import_put(KEY, &record(DEST, WHEN)).unwrap();
    // Another writer changes the row after the verify began: an extra copy, a new count.
    let mut later = record(DEST, WHEN);
    later.file_count = 700;
    later.content_hash = "newer".into();
    later.copies = vec![r"F:\Backup\Concert".into()];
    cat.import_put(KEY, &later).unwrap();

    assert!(cat.import_mark_verified(KEY, DEST, WHEN).unwrap(), "the record the verify began with is marked");
    let got = cat.import_get(KEY).unwrap().expect("a record");
    assert!(got.verified);
    assert_eq!(
        (got.destination.as_str(), got.imported_at.as_str(), got.file_count, got.content_hash.as_str(), got.copies),
        (DEST, WHEN, 700, "newer", vec![r"F:\Backup\Concert".to_string()]),
        "everything but the flag is the row's own"
    );
    assert!(!cat.import_mark_verified(KEY, DEST, WHEN).unwrap(), "already verified: no row changed");
}

#[test]
fn a_record_the_verify_did_not_begin_with_is_left_alone() {
    // Each of these is a newer import's record, or one that is not finished.
    for (what, stored, key) in [
        ("still copying", record(DEST, ""), KEY),
        ("finished at another time", record(DEST, "2026-10-24 13:00:00"), KEY),
        ("elsewhere", record(r"E:\Photography\2026\Other", WHEN), KEY),
        ("another event", record(DEST, WHEN), "VOL1|IMG_0999.CR3|1700000000"),
    ] {
        let cat = catalog(&what.replace(' ', "-"));
        cat.import_put(key, &stored).unwrap();
        assert!(!cat.import_mark_verified(KEY, DEST, WHEN).unwrap(), "{what}");
        assert!(!cat.import_get(key).unwrap().expect("a record").verified, "{what}");
    }
    // An unfinished import has no finish time to match, even an empty one.
    let cat = catalog("unfinished");
    cat.import_put(KEY, &record(DEST, "")).unwrap();
    assert!(!cat.import_mark_verified(KEY, DEST, "").unwrap());
    assert!(!cat.import_get(KEY).unwrap().expect("a record").verified);
    // No record at all.
    assert!(!catalog("none").import_mark_verified(KEY, DEST, WHEN).unwrap());
}
