//! The Import screen's manual merges and splits as one undoable step (#1048 4d): the inverse of forgetting them puts back exactly what was there, in order.

mod common;
use common::tmp;

use storylight_catalog::{ops::By, Actor, Catalog, Op, SeqId};

fn by() -> By {
    By { actor: Actor::User, seq: SeqId::next() }
}

fn keys(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn set(scope: &str, merges: &[&[&str]], splits: &[(&str, &str)]) -> Op {
    Op::SetEventEdits {
        scope: scope.into(),
        merges: merges.iter().map(|m| keys(m)).collect(),
        splits: splits.iter().map(|(k, f)| (k.to_string(), f.to_string())).collect(),
        source: String::new(),
    }
}

/// Forgetting is a step whose inverse restores the merge sets and the splits exactly: the same sets, the same order, the same split rows; another scope is not touched;
/// the inverse of the inverse is the forget again; an op that changes nothing records nothing.
#[test]
fn the_inverse_of_forgetting_restores_the_edits_exactly() {
    let (cat, _) = Catalog::open_at(&tmp("event-edits"), None).unwrap();
    let scope = "import";
    let merges: Vec<Vec<String>> = vec![keys(&["k3", "k1"]), keys(&["k9", "k8", "k7"]), keys(&["k5", "k6"])];
    let splits = vec![("k2".to_string(), "IMG_0007.CR3".to_string()), ("k2".to_string(), "IMG_0003.CR3".to_string()), ("k4".to_string(), "IMG_0001.CR3".to_string())];
    cat.set_merges(scope, &merges).unwrap();
    cat.set_splits(scope, &splits).unwrap();
    cat.set_merges("other", &[keys(&["z1", "z2"])]).unwrap();

    // forget what involves k8 and k2, as the row does
    let (kept_merges, kept_splits): (Vec<_>, Vec<_>) = (merges.iter().filter(|m| !m.contains(&"k8".to_string())).cloned().collect(), splits.iter().filter(|(k, _)| k != "k2").cloned().collect());
    let forget = Op::SetEventEdits { scope: scope.into(), merges: kept_merges.clone(), splits: kept_splits.clone(), source: String::new() };
    let undo = cat.transaction(|tx| forget.apply(tx, &by())).unwrap();
    assert_eq!((cat.merges(scope).unwrap(), cat.splits(scope).unwrap()), (kept_merges.clone(), kept_splits.clone()), "forgotten");
    assert_eq!(cat.merges("other").unwrap(), vec![keys(&["z1", "z2"])], "another scope is untouched");

    let redo = cat.transaction(|tx| undo.apply(tx, &by())).unwrap();
    assert_eq!(cat.merges(scope).unwrap(), merges, "the merge sets are back, the same sets in the same order, the keys in each set in their order");
    assert_eq!(cat.splits(scope).unwrap(), splits, "the splits are back in their order");
    assert_eq!(cat.merges("other").unwrap(), vec![keys(&["z1", "z2"])]);

    cat.transaction(|tx| redo.apply(tx, &by())).unwrap();
    assert_eq!((cat.merges(scope).unwrap(), cat.splits(scope).unwrap()), (kept_merges, kept_splits), "and forgotten again");

    cat.transaction(|tx| set("import", &[], &[]).apply(tx, &by())).unwrap(); // cleared
    let nothing = cat.transaction(|tx| set("import", &[], &[]).apply(tx, &by())).unwrap();
    assert!(nothing.is_empty(), "an op that changes nothing returns the empty op, so no history step is recorded");
}
