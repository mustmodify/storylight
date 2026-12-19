//! The palette's "elsewhere" search (#528, docs/design/command-palette.md §3,
//! test 15): one read over catalog columns only.

use storylight_catalog::{Catalog, LoadedImage, SearchKind};

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-search-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("catalog.slcat")
}

fn open(name: &str) -> Catalog {
    Catalog::open_at(&tmp(name), None).unwrap().0
}

fn photo(coll: &str, n: &str) -> (String, i64) {
    (format!("{coll}/{n}"), 1000)
}

#[test]
fn it_matches_filenames_collection_names_and_stack_names() {
    let cat = open("kinds");
    cat.collection_add("e:/photography/2026/zoo", "Zoo day", "import").unwrap();
    cat.collection_add("e:/photography/2026/harbour", "Harbour", "import").unwrap();
    cat.photo_add(&[photo("e:/photography/2026/zoo", "_T1A5811.CR3"), photo("e:/photography/2026/harbour", "IMG_0001.CR3")])
        .unwrap();
    cat.stack_create("e:/photography/2026/harbour", &["img_0001.cr3".to_string()], Some("Zoo trip ferry")).unwrap();

    let hits = cat.search("zoo", 20).unwrap();
    let kinds: Vec<(SearchKind, &str)> = hits.iter().map(|h| (h.kind, h.name.as_str())).collect();
    assert!(kinds.contains(&(SearchKind::Collection, "Zoo day")), "{kinds:?}");
    assert!(kinds.contains(&(SearchKind::Stack, "Zoo trip ferry")), "{kinds:?}");

    let stack = hits.iter().find(|h| h.kind == SearchKind::Stack).unwrap();
    assert_eq!(stack.collection, "e:/photography/2026/harbour");
    assert_eq!(stack.member.as_deref(), Some("img_0001.cr3"), "a stack hit names a frame of the stack, so the UI can open it");
    assert!(hits.iter().filter(|h| h.kind != SearchKind::Stack).all(|h| h.member.is_none()));

    let hits = cat.search("5811", 20).unwrap();
    assert_eq!(hits.len(), 1, "the stem finds the photo: {hits:?}");
    assert_eq!(hits[0].kind, SearchKind::Photo);
    assert_eq!(hits[0].collection, "e:/photography/2026/zoo", "it says which collection the photo is in");
    assert!(hits[0].path.ends_with("_t1a5811.cr3"), "{}", hits[0].path);
}

#[test]
fn a_stack_hit_names_its_collection_and_wildcards_are_literal() {
    let cat = open("literal");
    cat.collection_add("e:/p/a", "A", "import").unwrap();
    cat.photo_add(&[photo("e:/p/a", "x_1.CR3"), photo("e:/p/a", "xy1.CR3")]).unwrap();
    assert_eq!(cat.search("x_1", 20).unwrap().len(), 1, "an underscore is not a wildcard");
    assert!(cat.search("%", 20).unwrap().is_empty(), "nor is a percent sign");
    assert!(cat.search("   ", 20).unwrap().is_empty(), "blank text matches nothing");
}

#[test]
fn it_is_capped_by_limit() {
    let cat = open("cap");
    cat.collection_add("e:/p/a", "A", "import").unwrap();
    let rows: Vec<_> = (0..50).map(|i| photo("e:/p/a", &format!("shot{i:03}.CR3"))).collect();
    cat.photo_add(&rows).unwrap();
    assert_eq!(cat.search("shot", 8).unwrap().len(), 8);
    assert_eq!(cat.search("shot", 0).unwrap().len(), 0);
}

#[test]
fn it_never_reads_analysis_records() {
    let cat = open("analysis");
    cat.collection_add("e:/p/a", "A", "import").unwrap();
    cat.photo_add(&[photo("e:/p/a", "one.CR3")]).unwrap();
    // The auto-tags live in per-photo records on disk, not in the catalog (§3).
    // A tag word that is in no catalog column must find nothing, and must not
    // need a record folder to exist.
    assert!(cat.search("sunset", 20).unwrap().is_empty());
}

#[test]
fn it_answers_in_under_50_ms_on_ten_thousand_photos() {
    let cat = open("speed");
    let mut rows = Vec::new();
    for c in 0..200 {
        let dir = format!("e:/photography/2026/shoot{c:03}");
        cat.collection_add(&dir, &format!("Shoot {c:03}"), "import").unwrap();
        for p in 0..50 {
            rows.push((format!("{dir}/IMG_{c:03}{p:03}.CR3"), 1000 + p));
        }
    }
    cat.photo_add(&rows).unwrap();
    assert_eq!(rows.len(), 10_000);
    // Warm the connection, then time the median of a few runs: a loaded machine
    // can stall one run, not most of them.
    let _ = cat.search("img_1", 20).unwrap();
    let mut times = Vec::new();
    for text in ["img_1", "shoot 17", "099", "nomatch"] {
        let t = std::time::Instant::now();
        let _ = cat.search(text, 20).unwrap();
        times.push(t.elapsed());
    }
    times.sort();
    let median = times[times.len() / 2];
    assert!(median < std::time::Duration::from_millis(50), "median {median:?} of {times:?}");
}

/// #529: the palette's search finds a photo by its caption, as it finds one by filename; a caption's
/// `%` and `_` are literal like any search text.
#[test]
fn it_matches_a_photos_caption() {
    let cat = open("caption");
    cat.collection_add("e:/photography/2026/witchy", "Witchy", "import").unwrap();
    cat.photo_add(&[photo("e:/photography/2026/witchy", "_T1A0001.CR3"), photo("e:/photography/2026/witchy", "_T1A0002.CR3")]).unwrap();
    cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse("e:/photography/2026/witchy/_t1a0001.cr3").unwrap(), Some("Em at the cauldron, misty morning"))).unwrap();
    let hits = cat.search("misty", 20).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!((hits[0].kind, hits[0].name.as_str()), (SearchKind::Photo, "_t1a0001.cr3"), "the hit is the photo, named by its file");
    assert!(cat.search("CAULDRON", 20).unwrap().iter().any(|h| h.path.ends_with("_t1a0001.cr3")), "case-insensitive");
    assert!(cat.search("100%", 20).unwrap().is_empty(), "a percent sign is not a wildcard");
    assert_eq!(cat.captions_under("e:/photography/2026/witchy").unwrap().len(), 1);
    assert_eq!(cat.captions_under("e:/photography/2026/other").unwrap().len(), 0);
}

#[test]
fn a_collection_hit_carries_what_its_palette_tile_shows() {
    let cat = open("tile");
    cat.collection_add("e:/p/witchy", "Witchy Vibe Test Shoot 1", "import").unwrap();
    cat.collection_add("e:/p/never", "Witchy never opened", "import").unwrap();
    cat.photo_add(&[photo("e:/p/witchy", "b.CR3"), photo("e:/p/witchy", "a.CR3"), photo("e:/p/witchy", "c.CR3")]).unwrap();
    cat.load_images(&[
        LoadedImage { path: "e:/p/witchy/b.cr3".into(), captured_at: Some(2_000) },
        LoadedImage { path: "e:/p/witchy/a.cr3".into(), captured_at: Some(1_000) },
        LoadedImage { path: "e:/p/witchy/c.cr3".into(), captured_at: Some(3_000) },
    ])
    .unwrap();
    cat.stack_create("e:/p/witchy", &["a.cr3".to_string(), "b.cr3".to_string()], Some("pair")).unwrap();

    let hits = cat.search("witchy", 20).unwrap();
    let opened = hits.iter().find(|h| h.kind == SearchKind::Collection && h.name == "Witchy Vibe Test Shoot 1").expect("the collection is found");
    let f = opened.facts.as_ref().expect("a collection hit has its tile facts");
    assert_eq!((f.photos, f.stacks, f.first_at), (3, 1, Some(1_000)), "{f:?}");
    assert_eq!(f.cover.as_deref(), Some("e:/p/witchy/a.cr3"), "with no chosen cover it is the earliest photo");

    cat.collection_set_cover("e:/p/witchy", Some("e:/p/witchy/c.cr3")).unwrap();
    let hits = cat.search("witchy", 20).unwrap();
    let f = hits.iter().find(|h| h.name == "Witchy Vibe Test Shoot 1").unwrap().facts.clone().unwrap();
    assert_eq!(f.cover.as_deref(), Some("e:/p/witchy/c.cr3"), "a chosen cover wins");

    let never = hits.iter().find(|h| h.name == "Witchy never opened").unwrap().facts.clone().unwrap();
    assert_eq!((never.photos, never.stacks, never.first_at, never.cover), (0, 0, None, None), "a collection never opened has nothing catalogued");
    // #943: a stack and a photo hit carry tile facts too: the stack its first frame, that frame's date and its member count; the photo itself
    let stack = cat.search("pair", 20).unwrap().into_iter().find(|h| h.kind == SearchKind::Stack).expect("the stack is found");
    let f = stack.facts.expect("a stack hit has its tile facts");
    assert_eq!((f.photos, f.stacks, f.first_at, f.cover.as_deref()), (2, 0, Some(1_000), Some("e:/p/witchy/a.cr3")), "{f:?}");
    let photo = cat.search("c.cr3", 20).unwrap().into_iter().find(|h| h.kind == SearchKind::Photo).expect("the photo is found");
    let f = photo.facts.expect("a photo hit has its tile facts");
    assert_eq!((f.photos, f.stacks, f.first_at, f.cover.as_deref()), (1, 0, Some(3_000), Some("e:/p/witchy/c.cr3")), "{f:?}");
}
