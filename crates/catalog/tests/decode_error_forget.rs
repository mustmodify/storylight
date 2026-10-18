//! A recycled file's decode error is forgotten with an empty reason (LIB-84): that is no error, so a restored file is probed again
//! instead of staying "known bad" for ever.

use storylight_catalog::Catalog;

#[test]
fn an_empty_decode_error_is_none_so_a_restored_file_is_probed_again() {
    let d = std::env::temp_dir().join(format!("storylight-decode-forget-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let (cat, _) = Catalog::open_at(&d.join("t.slcat"), None, None).unwrap();
    cat.collection_add("E:/Photos/Shoot", "c", "import").unwrap();
    let p = "E:/Photos/Shoot/a.cr3";
    cat.set_decode_error(p, "bad header").unwrap();
    assert_eq!(cat.decode_error(p).unwrap().as_deref(), Some("bad header"));
    cat.set_decode_error(p, "").unwrap(); // the recycle "forget"
    assert_eq!(cat.decode_error(p).unwrap(), None, "an empty reason is no error");
    assert!(cat.decode_errors_all().unwrap().is_empty(), "and the list agrees");
    let _ = std::fs::remove_dir_all(&d);
}
