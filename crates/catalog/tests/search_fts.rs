//! Full-text search (#697): word order free, prefixes and mid-word matches, over collection names, stack names, filenames and
//! captions, kept current by triggers. The older, simpler contract is in `search.rs`.

use storylight_catalog::{Catalog, SearchKind};

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-search-fts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("catalog.slcat")
}

fn open(name: &str) -> Catalog {
    Catalog::open_at(&tmp(name), None).unwrap().0
}

const LISBON: &str = "e:/photography/2026/lisbon";

fn with_lisbon(name: &str) -> Catalog {
    let cat = open(name);
    cat.collection_add(LISBON, "Sunrise with Lisbon August 15,2026", "import").unwrap();
    cat.collection_add("e:/photography/2026/zoo", "Zoo day", "import").unwrap();
    cat.photo_add(&[(format!("{LISBON}/_T1A5811.CR3"), 1000), (format!("{LISBON}/_T1A5812.CR3"), 1001)]).unwrap();
    cat
}

fn names(cat: &Catalog, text: &str) -> Vec<(SearchKind, String)> {
    cat.search(text, 20).unwrap().into_iter().map(|h| (h.kind, h.name)).collect()
}

fn finds_lisbon(cat: &Catalog, text: &str) -> bool {
    names(cat, text).contains(&(SearchKind::Collection, "Sunrise with Lisbon August 15,2026".to_string()))
}

#[test]
fn a_prefix_any_word_order_and_any_case_find_the_collection() {
    let cat = with_lisbon("lisbon");
    for text in ["lis", "lisbon sunrise", "LISBON", "sunr lisb", "aug 15", "Sunrise  Lisbon"] {
        assert!(finds_lisbon(&cat, text), "{text:?}: {:?}", names(&cat, text));
    }
    assert!(!finds_lisbon(&cat, "lisbon zoo"), "every word must match");
    assert!(!finds_lisbon(&cat, "paris"));
}

#[test]
fn a_frame_number_inside_a_filename_is_found_and_a_common_word_is_capped() {
    let cat = with_lisbon("number");
    let hits = names(&cat, "5811");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].0, SearchKind::Photo);
    let many: Vec<_> = (0..40).map(|i| (format!("{LISBON}/more{i:03}.CR3"), 2000 + i)).collect();
    cat.photo_add(&many).unwrap();
    assert_eq!(cat.search("cr3", 8).unwrap().len(), 8, "capped at the limit");
}

#[test]
fn one_and_two_characters_use_the_short_path_and_never_error() {
    let cat = with_lisbon("short");
    let hits = names(&cat, "z");
    assert!(hits.contains(&(SearchKind::Collection, "Zoo day".to_string())), "{hits:?}");
    assert!(hits.iter().all(|(k, _)| *k != SearchKind::Photo), "a photo needs three characters: {hits:?}");
    assert!(finds_lisbon(&cat, "lo su"), "short and short");
    assert!(finds_lisbon(&cat, "lisbon s"), "a long term and a short one");
}

#[test]
fn syntax_characters_are_text_not_query_syntax() {
    let cat = with_lisbon("syntax");
    for text in ["\"", "\"lisbon", "-lisbon", "lisbon:", "lis*", "a OR b", "NEAR(", "(((", "x\"y", "^", "'", "lis AND", "%", "_", "\\"] {
        cat.search(text, 20).unwrap_or_else(|e| panic!("{text:?} is an error: {e}"));
    }
    assert!(finds_lisbon(&cat, "\"lisbon\""), "quotes around a word are dropped, not syntax");
}

#[test]
fn a_caption_a_rename_and_a_delete_are_searchable_at_once_without_a_rebuild() {
    let cat = with_lisbon("live");
    let photo = format!("{LISBON}/_t1a5811.cr3");
    cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&photo).unwrap(), Some("Tower Bridge at the blue hour"))).unwrap();
    assert!(names(&cat, "bridge blue").iter().any(|(k, _)| *k == SearchKind::Photo), "the caption");
    cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&photo).unwrap(), Some("Big Ben"))).unwrap();
    assert!(names(&cat, "bridge").is_empty(), "the old caption is gone from the index");
    assert!(!names(&cat, "big ben").is_empty());
    cat.collection_rename(LISBON, "Paris in the spring").unwrap();
    assert!(names(&cat, "paris").iter().any(|(k, _)| *k == SearchKind::Collection), "the new name");
    assert!(!finds_lisbon(&cat, "lisbon"), "not the old one");
    cat.photo_forget(&storylight_ingest::location::File::parse(&photo).unwrap()).unwrap();
    assert!(names(&cat, "5811").is_empty(), "a photo that was forgotten is not found");
}

#[test]
fn a_stack_is_found_by_any_word_of_its_name_and_names_a_frame_to_open() {
    let cat = with_lisbon("stack");
    cat.stack_create(LISBON, &["_t1a5811.cr3".to_string()], Some("Tower Bridge opening")).unwrap();
    let hits = cat.search("bridge tower", 20).unwrap();
    let stack = hits.iter().find(|h| h.kind == SearchKind::Stack).expect("the stack");
    assert_eq!(stack.collection, LISBON);
    assert_eq!(stack.member.as_deref(), Some("_t1a5811.cr3"));
}

#[test]
fn collections_come_before_stacks_before_photos_and_a_word_start_before_a_mid_word_match() {
    let cat = open("rank");
    cat.collection_add("e:/p/a", "Reunion", "import").unwrap(); // "union" is mid-word
    cat.collection_add("e:/p/b", "Union Square", "import").unwrap(); // "union" starts a word
    cat.photo_add(&[("e:/p/a/union1.cr3".to_string(), 1)]).unwrap();
    cat.stack_create("e:/p/a", &["union1.cr3".to_string()], Some("Union stack")).unwrap();
    let hits = names(&cat, "union");
    let kinds: Vec<SearchKind> = hits.iter().map(|h| h.0).collect();
    assert_eq!(kinds, vec![SearchKind::Collection, SearchKind::Collection, SearchKind::Stack, SearchKind::Photo], "{hits:?}");
    assert_eq!(hits[0].1, "Union Square", "the word start first");
    assert_eq!(hits[1].1, "Reunion");
}

fn fuzzy_names(cat: &Catalog, text: &str) -> Vec<(String, bool)> {
    cat.search(text, 20).unwrap().into_iter().map(|h| (h.name, h.fuzzy)).collect()
}

#[test]
fn a_typo_finds_the_word_below_the_exact_hits_and_says_it_is_loose() {
    let cat = with_lisbon("typo");
    cat.collection_add("e:/photography/2026/beach", "Sunrse Beach", "import").unwrap(); // the typo is in the name itself
    let hits = fuzzy_names(&cat, "sunrse");
    let pos = |n: &str| hits.iter().position(|(h, _)| h == n);
    assert_eq!(hits[0], ("Sunrse Beach".to_string(), false), "the exact hit first: {hits:?}");
    let loose = pos("Sunrise with Lisbon August 15,2026").expect("sunrise is found by the typo");
    assert!(loose > 0 && hits[loose].1, "below the exact one, marked loose: {hits:?}");
    assert!(fuzzy_names(&cat, "lisbn").iter().any(|(n, f)| n.contains("Lisbon") && *f), "a letter missing");
    assert!(fuzzy_names(&cat, "lsibon").iter().any(|(n, f)| n.contains("Lisbon") && *f), "two letters swapped");
    assert!(fuzzy_names(&cat, "suunr").iter().any(|(n, _)| n.contains("Sunrise")), "a typo in the prefix of a word");
}

#[test]
fn a_loose_match_is_not_made_for_a_short_word_or_a_word_that_is_already_there() {
    let cat = with_lisbon("noloose");
    assert!(fuzzy_names(&cat, "zoa").is_empty(), "three characters are too few to guess at");
    assert!(fuzzy_names(&cat, "lisb").iter().all(|(_, f)| !f), "a prefix of a real word is exact, not loose");
    assert!(fuzzy_names(&cat, "paris").is_empty(), "nothing is within reach of paris");
    // a loose word must still agree with the other words of the search
    assert!(fuzzy_names(&cat, "lisbn zoo").is_empty(), "lisbn finds Lisbon, but Lisbon is not in the Zoo collection");
}

#[test]
fn a_captions_words_are_in_the_vocabulary_and_a_new_caption_is_picked_up() {
    let cat = with_lisbon("vocab");
    let photo = format!("{LISBON}/_t1a5811.cr3");
    cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&photo).unwrap(), Some("Misty cauldron morning"))).unwrap();
    assert!(fuzzy_names(&cat, "cauldrn").iter().any(|(_, f)| *f), "a caption word is searched loosely too");
}
