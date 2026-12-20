//! The tags column and the photo queries over the index (#697): what `photo_search` stands on.

use storylight_catalog::{Catalog, ExifRow, SearchKind};

fn open(name: &str) -> Catalog {
    let d = std::env::temp_dir().join(format!("storylight-search-tags-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Catalog::open_at(&d.join("catalog.slcat"), None).unwrap().0
}

const A: &str = "e:/photography/2026/a";
const B: &str = "e:/photography/2026/b";

fn two_collections(name: &str) -> Catalog {
    let cat = open(name);
    cat.collection_add(A, "A", "import").unwrap();
    cat.collection_add(B, "B", "import").unwrap();
    cat.photo_add(&[(format!("{A}/one.CR3"), 1), (format!("{A}/two.CR3"), 2), (format!("{B}/three.CR3"), 3)]).unwrap();
    cat
}

fn tag(cat: &Catalog, path: &str, line: &str) {
    cat.set_photo_tags(&[(path.to_string(), line.to_string())]).unwrap();
}

#[test]
fn a_photos_tags_are_searchable_as_soon_as_they_are_set_and_not_after_they_change() {
    let cat = two_collections("live");
    tag(&cat, &format!("{A}/one.cr3"), "daylight bird low-light");
    let hits = cat.search("bird", 20).unwrap();
    assert!(hits.iter().any(|h| h.kind == SearchKind::Photo && h.path.ends_with("one.cr3")), "{hits:?}");
    tag(&cat, &format!("{A}/one.cr3"), "daylight tall");
    assert!(cat.search("bird", 20).unwrap().is_empty(), "the old tags are out of the index");
}

#[test]
fn setting_the_same_tags_again_changes_nothing() {
    let cat = two_collections("same");
    let row = (format!("{A}/one.cr3"), "daylight bird".to_string());
    assert_eq!(cat.set_photo_tags(&[row.clone()]).unwrap(), 1);
    assert_eq!(cat.set_photo_tags(&[row.clone()]).unwrap(), 0, "unchanged: no write");
    assert_eq!(cat.set_photo_tags(&[(format!("{A}/nosuch.cr3"), "x".into())]).unwrap(), 0, "no such photo");
}

#[test]
fn a_tag_is_found_as_a_whole_word_in_one_collection_or_all() {
    let cat = two_collections("withtag");
    tag(&cat, &format!("{A}/one.cr3"), "daylight bird");
    tag(&cat, &format!("{A}/two.cr3"), "daylight birdie"); // not the tag "bird"
    tag(&cat, &format!("{B}/three.cr3"), "night bird");
    let in_a = cat.photos_with_tag(A, "bird").unwrap();
    assert_eq!(in_a.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), vec![format!("{A}/one.cr3")], "whole word only, one collection");
    assert_eq!(in_a[0].1, vec!["daylight", "bird"]);
    assert_eq!(cat.photos_with_tag("", "bird").unwrap().len(), 2, "the whole catalog");
    assert_eq!(cat.photos_with_tag("", "ox").unwrap().len(), 0, "a two-letter tag takes the short path and finds none");
    tag(&cat, &format!("{B}/three.cr3"), "ox");
    assert_eq!(cat.photos_with_tag("", "ox").unwrap().len(), 1);
}

#[test]
fn captions_are_searched_in_their_own_column_and_text_over_everything() {
    let cat = two_collections("text");
    cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&format!("{A}/one.cr3")).unwrap(), Some("A witch at the cauldron, misty morning"))).unwrap();
    cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&format!("{B}/three.cr3")).unwrap(), Some("Foggy harbour"))).unwrap();
    tag(&cat, &format!("{A}/two.cr3"), "misty-ish");
    let in_caption = cat.photos_matching(A, "morning misty", Some("caption"), 50).unwrap();
    assert_eq!(in_caption.len(), 1, "any order, in the caption only: {in_caption:?}");
    assert_eq!(in_caption[0].1.as_deref(), Some("A witch at the cauldron, misty morning"));
    assert_eq!(cat.photos_matching("", "misty", Some("caption"), 50).unwrap().len(), 1, "two.cr3 has misty in its tags, not its caption");
    assert_eq!(cat.photos_matching("", "misty", None, 50).unwrap().len(), 2, "text over caption and tags");
    assert_eq!(cat.photos_matching(B, "misty", None, 50).unwrap().len(), 0, "scoped to B");
    assert_eq!(cat.photos_matching("", "ONE.cr3", None, 50).unwrap().len(), 1, "and the filename");
    assert!(cat.photos_matching("", "\"-*:(", None, 50).is_ok(), "no query syntax");
}

#[test]
fn collections_with_photos_that_have_facts_but_no_tags_yet_are_listed_for_the_refill() {
    let cat = two_collections("untagged");
    assert!(cat.collections_with_untagged().unwrap().is_empty(), "nothing measured: nothing to tag");
    cat.set_exif_rows(&[ExifRow { path: format!("{A}/one.cr3"), model: Some("R5".into()), exif_json: Some("{}".into()), captured_at: None, width: Some(10), height: Some(8) }]).unwrap();
    assert_eq!(cat.collections_with_untagged().unwrap(), vec![A.to_string()]);
    tag(&cat, &format!("{A}/one.cr3"), "");
    assert!(cat.collections_with_untagged().unwrap().is_empty(), "an empty line is tagged (it has no tags)");
}

/// #530: a tag search over a 10k-photo catalog (measured; the bar is 20 ms).
#[test]
fn tag_search_over_ten_thousand_photos_is_fast() {
    let cat = open("tenk");
    let words = ["daylight", "low-light", "bird", "tall", "night", "smiling", "sky", "flower", "beach", "portrait"];
    for c in 0..100usize {
        let dir = format!("e:/photography/2026/c{c:03}");
        cat.collection_add(&dir, &format!("C{c}"), "import").unwrap();
        let photos: Vec<(String, i64)> = (0..100usize).map(|i| (format!("{dir}/img{i:04}.CR3"), (c * 100 + i) as i64)).collect();
        cat.photo_add(&photos).unwrap();
        let rows: Vec<(String, String)> = (0..100usize)
            .map(|i| (format!("{dir}/img{i:04}.cr3"), format!("{} {} {}", words[(c + i) % 10], words[(c * 3 + i * 7) % 10], words[(i / 3) % 10])))
            .collect();
        cat.set_photo_tags(&rows).unwrap();
    }
    cat.photos_with_tag("", "flower").unwrap();
    let t = std::time::Instant::now();
    let n = cat.photos_with_tag("", "flower").unwrap().len();
    let whole = t.elapsed();
    let t = std::time::Instant::now();
    let m = cat.photos_with_tag("e:/photography/2026/c050", "flower").unwrap().len();
    let one = t.elapsed();
    eprintln!("TAGBENCH whole catalog: {n} hits in {whole:?}; one collection: {m} hits in {one:?}");
    assert!(n > 1000);
    assert!(whole < std::time::Duration::from_millis(20), "the bar is 20 ms for the whole catalog: {whole:?}");
    assert!(one < std::time::Duration::from_millis(20), "and for one collection: {one:?}");
}

#[test]
fn the_tags_are_stale_until_the_rules_version_is_recorded_and_again_when_it_changes() {
    let cat = two_collections("rules");
    assert!(cat.tag_rules_stale(1).unwrap(), "nothing recorded: the lines predate the version");
    cat.tag_rules_done(1).unwrap();
    assert!(!cat.tag_rules_stale(1).unwrap());
    assert!(cat.tag_rules_stale(2).unwrap(), "new rules: the lines are rewritten");
    cat.tag_rules_done(2).unwrap();
    assert!(!cat.tag_rules_stale(2).unwrap());
    // collections that a rewrite visits: the ones with facts, tagged or not
    assert!(cat.collection_paths_with_facts().unwrap().is_empty());
    cat.set_exif_rows(&[ExifRow { path: format!("{A}/one.cr3"), model: Some("R5".into()), exif_json: Some("{}".into()), captured_at: None, width: Some(10), height: Some(8) }]).unwrap();
    tag(&cat, &format!("{A}/one.cr3"), "daylight");
    assert_eq!(cat.collection_paths_with_facts().unwrap(), vec![A.to_string()], "a tagged collection is still rewritten");
}
