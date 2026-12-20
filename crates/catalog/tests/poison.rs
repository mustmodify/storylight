//! #389: a panic inside a transaction must not make every later catalog write panic.

use std::panic::{catch_unwind, AssertUnwindSafe};
use storylight_catalog::{Actor, Catalog, SeqId};

#[test]
fn a_panic_in_a_transaction_does_not_poison_later_writes() {
    let dir = std::env::temp_dir().join(format!("storylight-catalog-poison-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();

    let lost = catch_unwind(AssertUnwindSafe(|| {
        let _ = cat.transaction(|tx| {
            tx.set_flag(&storylight_ingest::location::File::parse("C:/shoot/a.cr3").unwrap(), 1, Actor::User, SeqId::next())?;
            panic!("a bug inside a transaction");
            #[allow(unreachable_code)]
            Ok(())
        });
    }));
    assert!(lost.is_err(), "the closure panicked");

    // The write lock is usable again, and the panicked transaction left nothing behind.
    cat.set_flag(&storylight_ingest::location::File::parse("C:/shoot/b.cr3").unwrap(), -1, Actor::User, SeqId::next()).expect("a later write works");
    let flag = |p: &str| cat.transaction(|tx| tx.flag_of(&storylight_ingest::location::File::parse(p).unwrap())).unwrap();
    assert_eq!(flag("C:/shoot/b.cr3"), -1);
    assert_eq!(flag("C:/shoot/a.cr3"), 0, "the panicked transaction was rolled back");
    let _ = std::fs::remove_dir_all(&dir);
}
