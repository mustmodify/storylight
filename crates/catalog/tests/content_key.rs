//! The catalog remembers a file's content key beside its stamp (#50).

use std::sync::atomic::Ordering;
use storylight_catalog::Catalog;
use storylight_ingest::contentkey::HASHED;

fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("sl-ckey-cat-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A file is hashed once; a second call is a lookup; a copy (another path, a new modified time) has the same key; a file whose
/// size changes is hashed again and keyed differently.
#[test]
fn a_content_key_is_hashed_once_remembered_and_the_same_for_a_copy() {
    let d = dir("once");
    let (cat, _) = Catalog::open_at(&d.join("catalog.slcat"), None, None).unwrap();
    let data: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect();
    let a = d.join("A.CR3");
    std::fs::write(&a, &data).unwrap();

    let before = HASHED.load(Ordering::Relaxed);
    let first = cat.content_key(&a).unwrap();
    assert!(first.fresh);
    let second = cat.content_key(&a).unwrap();
    assert!(!second.fresh && second.key == first.key, "the second call is a lookup");
    assert_eq!(HASHED.load(Ordering::Relaxed) - before, 1, "the file was hashed once");

    let b = d.join("copy.CR3");
    std::fs::write(&b, &data).unwrap();
    std::fs::File::options().write(true).open(&b).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(7200)).unwrap();
    let copy = cat.content_key(&b).unwrap();
    assert!(copy.fresh && copy.key == first.key, "a copy with another modified time is the same key, found by its content");

    // The spelling of the path does not make another slot.
    let upper = std::path::PathBuf::from(a.to_string_lossy().to_uppercase());
    if upper.exists() {
        assert!(!cat.content_key(&upper).unwrap().fresh, "one slot per file, whatever the spelling");
    }

    std::fs::write(&a, [data.clone(), vec![9, 9]].concat()).unwrap();
    let changed = cat.content_key(&a).unwrap();
    assert!(changed.fresh && changed.key != first.key, "a changed file is hashed again and keyed differently");
    assert!(cat.content_key(&d.join("missing.CR3")).is_err());
    let _ = std::fs::remove_dir_all(&d);
}
