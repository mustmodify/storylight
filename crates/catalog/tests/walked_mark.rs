//! #89: a collection the library walk or a rebuild registered by itself carries the `walked` mark, and it is the user's the
//! first time they act on it (a background pass acting on it does not count).

use storylight_catalog::ops::By;
use storylight_catalog::{pathkey, Actor, Catalog, Op, SeqId};

fn world(name: &str) -> (Catalog, std::path::PathBuf, [String; 2]) {
    let base = std::env::temp_dir().join(format!("storylight-walked-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("library");
    for d in ["ShootA", "ShootB"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
        std::fs::write(root.join(d).join("a.cr3"), b"raw").unwrap();
    }
    let (cat, _) = Catalog::open_at(&base.join("c.slcat"), None).unwrap();
    cat.walk_register(&root, true, true, &|| false).unwrap();
    let canon = |d: &str| pathkey::canon(&root.join(d).to_string_lossy());
    (cat, root.clone(), [canon("ShootA"), canon("ShootB")])
}

fn walked(cat: &Catalog) -> Vec<String> {
    let mut v: Vec<String> = cat.walked_collections().unwrap().iter().map(|p| pathkey::canon(p)).collect();
    v.sort();
    v
}

fn apply(cat: &Catalog, actor: Actor, op: Op) {
    cat.transaction(|tx| op.apply_recorded(tx, &By { actor, seq: SeqId::next() })).unwrap();
}

#[test]
fn a_walked_collection_becomes_the_users_when_they_act_on_it() {
    let (cat, _root, [a, b]) = world("acts");
    assert_eq!(walked(&cat), vec![a.clone(), b.clone()], "both were found by the walk");
    // a background pass is not the user
    apply(&cat, Actor::Algorithm, Op::SetFlag { path: format!("{a}/a.cr3"), flag: 1 });
    assert_eq!(walked(&cat), vec![a.clone(), b.clone()], "an algorithm's flag leaves the mark");
    // the user flags a photo in A: A is theirs, B is still only found
    apply(&cat, Actor::User, Op::SetFlag { path: format!("{a}/a.cr3"), flag: -1 });
    assert_eq!(walked(&cat), vec![b.clone()], "A's mark is gone");
    // Claude's change for them counts too, and so does a collection-level one
    apply(&cat, Actor::Assistant, Op::SetCover { collection: b.clone(), cover: Some(format!("{b}/a.cr3")) });
    assert!(walked(&cat).is_empty(), "B's mark is gone");
}
