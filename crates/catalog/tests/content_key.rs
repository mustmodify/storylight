//! The catalog remembers a file's content key beside its stamp (#50).

use storylight_catalog::Catalog;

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
    let (cat, _) = Catalog::open_at(&d.join("catalog.slcat"), None).unwrap();
    let data: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect();
    let a = d.join("A.CR3");
    std::fs::write(&a, &data).unwrap();

    // the calling thread's count: another test of this binary hashes on its own thread at the same time
    let before = storylight_ingest::contentkey::hashed_here();
    let first = cat.content_key(&a).unwrap();
    assert!(first.fresh);
    let second = cat.content_key(&a).unwrap();
    assert!(!second.fresh && second.key == first.key, "the second call is a lookup");
    assert_eq!(storylight_ingest::contentkey::hashed_here() - before, 1, "the file was hashed once");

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

/// `content_key_peek` answers only from what is remembered and never reads the file: nothing before the key is computed, the key
/// after, nothing again once the file's stamp changes.
#[test]
fn a_peek_never_hashes_and_knows_only_what_is_remembered() {
    let d = dir("peek");
    let (cat, _) = Catalog::open_at(&d.join("catalog.slcat"), None).unwrap();
    let a = d.join("P.CR3");
    std::fs::write(&a, vec![5u8; 700_000]).unwrap();
    let before = storylight_ingest::contentkey::hashed_here();
    assert_eq!(cat.content_key_peek(&a), None, "nothing is remembered yet");
    assert_eq!(storylight_ingest::contentkey::hashed_here(), before, "a peek reads nothing");
    let key = cat.content_key(&a).unwrap().key;
    assert_eq!(cat.content_key_peek(&a), Some(key), "remembered");
    std::fs::write(&a, vec![6u8; 700_001]).unwrap();
    assert_eq!(cat.content_key_peek(&a), None, "the file's stamp changed: forgotten until it is hashed again");
    let _ = std::fs::remove_dir_all(&d);
}
