//! The words of the describe-the-photo model, as the person keeps them (#790 step 2): an EDITABLE tag list and a search by free text.
//!
//! All of it works only where the image-text model's TEXT side is installed too (`clip_b32_text_int8.onnx` and `clip_b32_tokenizer.json` beside the
//! image model; [`words_available`]). Without them nothing here does anything: no error, no log line, and the baked words of [`crate::describe`] keep
//! making the tags exactly as before.
//!
//! - **The list** is kept in the catalog (the meta row `describe_words`, written by the command `describe.words.set`; #1064) and held in memory here
//!   ([`set_current`], filled when the catalog opens and on every save): each entry a tag NAME (lower case, hyphens), the CUT its margin
//!   must reach to make the tag (none: the word is kept for search and the editor, not a tag), and extra phrasings averaged with the three templates
//!   ("a photo of {w}", "a photograph of {w}", "{w}"). No list yet is the default list, which is the baked table's words with the
//!   cuts of the 16-of-20 eye check (board 1973). The JSON file the list used to be (`describe-words.json`) is read once by [`legacy_file_list`] to
//!   move a person's list into the catalog, and never written or deleted.
//! - **The word set** is that list encoded once by the text tower (about 2.5 ms a phrase) and kept until the list changes; a photo's tags are the
//!   words whose margin over the neutral prompt reaches the cut (`clip::margin`, as for the baked table, so the default list gives the same tags).
//! - **Search** embeds a typed phrase the same way and ranks the photos by cosine against their STORED image embeddings: no photo is decoded or
//!   measured again.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use storylight_vision::clip::{self, DIM};
use storylight_vision::clip_text::ClipText;

use crate::describe::Embedding;

/// The file the list used to be kept in, in the local data folder: read once to migrate, never written.
pub const WORDS_FILE: &str = "describe-words.json";
/// How a word's text embedding is made: the mean of these with `{}` replaced, then the extra phrasings.
pub const TEMPLATES: [&str; 3] = ["a photo of {}", "a photograph of {}", "{}"];
/// What a margin is measured against.
pub const NEUTRAL_PHRASES: [&str; 4] = ["a photo", "a picture", "a photograph", "an image"];
/// The longest list, a word's longest name and phrasing, and the most phrasings.
pub const MAX_WORDS: usize = 200;
const MAX_NAME: usize = 40;
const MAX_PHRASE: usize = 80;
const MAX_PHRASES: usize = 8;
/// The highest cut a word may have (margins are 100 times a cosine difference: a few at most).
pub const MAX_CUT: f32 = 20.0;

/// One word of the list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TagWord {
    /// The tag's name: lower case letters, digits and hyphens. The text model reads it with the hyphens as spaces.
    pub word: String,
    /// The margin a photo must reach to get the tag; `None`: not a tag (the word is kept for the editor and the search).
    #[serde(default)]
    pub cut: Option<f32>,
    /// More ways of saying it, averaged in with the templates.
    #[serde(default)]
    pub phrases: Vec<String>,
}

/// The list as it is before the person edits it: the baked table's eight words; the cuts that passed the eye check make tags, the others wait.
pub fn default_words() -> Vec<TagWord> {
    let w = |word: &str, cut: Option<f32>, phrases: &[&str]| TagWord { word: word.into(), cut, phrases: phrases.iter().map(|p| p.to_string()).collect() };
    vec![
        w("waterfall", Some(2.0), &[]),
        w("river", Some(2.0), &[]),
        w("sunset", Some(1.5), &[]),
        w("sunray", None, &["sun rays through trees", "god rays", "sunbeams"]),
        w("mountain", None, &[]),
        w("clouds", Some(1.5), &[]),
        w("butterfly", None, &[]),
        w("trees", None, &[]),
        // The scene words of #120, measured on 461 frames (<research>\120): each cut is where about 16 of 20 or better are right by eye. Macro,
        // silhouette and golden hour had no honest cut and are not here; 'night' is the camera-fact tag already.
        w("outdoor", Some(1.3), &["an outdoor photo", "a photo taken outdoors", "a photo of the outdoors"]),
        w("indoor", Some(1.3), &["an indoor photo", "a photo taken inside a room", "a photo of the inside of a building"]),
        w("backlit", Some(1.8), &["a backlit photo", "a photo with the sun behind the subject", "a photo shot into the light"]),
        w("studio", Some(2.0), &["a studio photo", "a portrait in a photography studio with studio lighting", "a photo with a plain studio backdrop"]),
    ]
}

/// Why a list is refused, or `Ok` with the words tidied (names trimmed and lower-cased, spaces to hyphens, empty phrasings dropped).
pub fn check_words(list: &[TagWord]) -> Result<Vec<TagWord>, String> {
    if list.is_empty() || list.len() > MAX_WORDS {
        return Err(format!("the list has {} words: it needs 1 to {MAX_WORDS}", list.len()));
    }
    let mut out: Vec<TagWord> = Vec::with_capacity(list.len());
    for w in list {
        let name = w.word.trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join("-");
        if name.is_empty() || name.chars().count() > MAX_NAME || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return Err(format!("“{}” is not a tag name: use lower case letters, digits and hyphens, up to {MAX_NAME}", w.word.trim()));
        }
        if out.iter().any(|o| o.word == name) {
            return Err(format!("“{name}” is in the list twice"));
        }
        if let Some(c) = w.cut {
            if !c.is_finite() || !(0.0..=MAX_CUT).contains(&c) {
                return Err(format!("{name}: the cut must be a number from 0 to {MAX_CUT}"));
            }
        }
        let phrases: Vec<String> = w.phrases.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
        if phrases.len() > MAX_PHRASES || phrases.iter().any(|p| p.chars().count() > MAX_PHRASE) {
            return Err(format!("{name}: at most {MAX_PHRASES} other phrasings, each up to {MAX_PHRASE} letters"));
        }
        out.push(TagWord { word: name, cut: w.cut, phrases });
    }
    Ok(out)
}

fn words_path() -> PathBuf {
    storylight_ingest::localdata::local_data_dir().join(WORDS_FILE)
}

/// The list the old file holds, when there is one and it is a good list (the app's data-dir resolver, which a test redirects). Read only: the file is
/// left as it is.
pub fn legacy_file_list() -> Option<Vec<TagWord>> {
    std::fs::read_to_string(words_path()).ok().and_then(|t| serde_json::from_str::<Vec<TagWord>>(&t).ok()).and_then(|l| check_words(&l).ok())
}

/// The list in force, held in memory: the app fills it when the catalog opens (from the catalog's row) and on every save. A process-wide value, so a
/// test that sets it holds [`TEST_LOCK`] for the whole test (or builds its own set and never touches it).
static CURRENT: std::sync::RwLock<Option<Vec<TagWord>>> = std::sync::RwLock::new(None);

/// Put `list` in force (already checked), or the default list again with `None`. The next use encodes it.
pub fn set_current(list: Option<Vec<TagWord>>) {
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = list;
}

/// The list in force: the one the app set, or the default one.
pub fn load_words() -> Vec<TagWord> {
    CURRENT.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(default_words)
}

/// "Auto-tag images" (Settings > Images & Analysis, #1064): off, no describe tag is made. The app sets it from the settings at start and on every save.
static AUTO_TAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_auto_tag(on: bool) {
    AUTO_TAG.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn auto_tag() -> bool {
    AUTO_TAG.load(std::sync::atomic::Ordering::Relaxed)
}

/// One test at a time may set the list or the switch (they are process-wide).
#[cfg(test)]
pub static TEST_LOCK: Mutex<()> = Mutex::new(());

/// The words, encoded: one unit vector each and the neutral one.
pub struct WordSet {
    pub words: Vec<TagWord>,
    vectors: Vec<Vec<f32>>,
    neutral: Vec<f32>,
}

impl WordSet {
    /// A set from vectors already made (what the tests use, and `encode` ends with).
    pub fn from_vectors(words: Vec<TagWord>, vectors: Vec<Vec<f32>>, neutral: Vec<f32>) -> WordSet {
        assert_eq!(words.len(), vectors.len());
        WordSet { words, vectors, neutral }
    }

    /// Encode `words` with the text tower.
    pub fn encode(words: &[TagWord], text: &mut ClipText) -> anyhow::Result<WordSet> {
        let mut vectors = Vec::with_capacity(words.len());
        for w in words {
            let spoken = w.word.replace('-', " ");
            let mut phrases: Vec<String> = TEMPLATES.iter().map(|t| t.replace("{}", &spoken)).collect();
            phrases.extend(w.phrases.iter().cloned());
            vectors.push(text.embed_all(&phrases)?);
        }
        let neutral = text.embed_all(&NEUTRAL_PHRASES.iter().map(|s| s.to_string()).collect::<Vec<_>>())?;
        Ok(WordSet { words: words.to_vec(), vectors, neutral })
    }

    /// The margin of every word for a photo (empty when its embedding is not the current model's).
    pub fn margins(&self, e: &Embedding) -> Vec<(&str, f32)> {
        if !e.is_current() {
            return Vec::new();
        }
        self.words.iter().zip(&self.vectors).map(|(w, v)| (w.word.as_str(), clip::margin(&e.v, v, &self.neutral))).collect()
    }

    /// The tags of a photo: the words with a cut whose margin reaches it, in the order of the list.
    pub fn tags(&self, e: &Embedding) -> Vec<String> {
        self.margins(e).into_iter().zip(&self.words).filter(|((_, m), w)| w.cut.is_some_and(|c| *m >= c)).map(|((n, _), _)| n.to_string()).collect()
    }
}

// ------------------------------------------------------------------ availability and the session

/// Whether the text side is installed beside the image model: both of the image-text model's files and the text model and its tokenizer.
pub fn words_available() -> bool {
    #[cfg(test)]
    {
        return tests::TEXT_PRESENT.load(std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(not(test))]
    {
        crate::describe::model_present() && model_files().is_some()
    }
}

#[cfg(not(test))]
fn model_files() -> Option<(PathBuf, PathBuf)> {
    use storylight_vision::clip_text::{TEXT_FILE, TOKENIZER_FILE};
    let model = crate::subjects::models_dir_for(TEXT_FILE).ok()?.join(TEXT_FILE);
    let tok = crate::subjects::models_dir_for(TOKENIZER_FILE).ok()?.join(TOKENIZER_FILE);
    Some((model, tok))
}

struct Session {
    text: Option<ClipText>,
    /// The list (as JSON) the cached set was made from, and the set; `failed` is the list that could not be encoded, so it is not tried again.
    key: String,
    set: Option<Arc<WordSet>>,
    failed: Option<String>,
}

static SESSION: Mutex<Session> = Mutex::new(Session { text: None, key: String::new(), set: None, failed: None });

/// A closure's use of the text session (opened on first use). `None` when the text side is not installed or will not open.
fn with_text<T>(f: impl FnOnce(&mut Session) -> Option<T>) -> Option<T> {
    if !words_available() {
        return None;
    }
    let mut s = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut s)
}

#[cfg(not(test))]
fn open_text() -> Option<ClipText> {
    let (model, tok) = model_files()?;
    std::panic::catch_unwind(|| ClipText::open(&model, &tok)).ok()?.ok()
}

#[cfg(test)]
fn open_text() -> Option<ClipText> {
    None // no model in a test: the set is injected (`tests::set_for_test`)
}

/// The word set of the list in force, encoded once and kept until the list changes. `None` when the text side is not installed (or cannot be opened),
/// and then the baked words make the tags.
pub fn current_set() -> Option<Arc<WordSet>> {
    with_text(|s| {
        let words = load_words();
        let key = serde_json::to_string(&words).unwrap_or_default();
        if s.key == key {
            if let Some(set) = &s.set {
                return Some(set.clone());
            }
        }
        if s.failed.as_deref() == Some(key.as_str()) {
            return None;
        }
        if s.text.is_none() {
            s.text = open_text();
        }
        let encoded = s.text.as_mut().and_then(|t| WordSet::encode(&words, t).ok());
        match encoded {
            Some(set) => {
                let set = Arc::new(set);
                s.key = key;
                s.set = Some(set.clone());
                Some(set)
            }
            None => {
                s.failed = Some(key);
                None
            }
        }
    })
}

/// A photo's describe tags: the word set's when the text side is installed, else the baked words' (the shipped behaviour).
pub fn described_tags(e: &Embedding) -> Vec<String> {
    if !auto_tag() {
        return Vec::new(); // "Auto-tag images" is off: no automatic tag is made
    }
    match current_set() {
        Some(set) => set.tags(e),
        None => crate::describe::tags_of(e),
    }
}

/// The unit embedding of a typed phrase, for search. `None` when the text side is not installed.
pub fn embed_query(text: &str) -> Option<Result<Vec<f32>, String>> {
    with_text(|s| {
        if s.text.is_none() {
            s.text = open_text();
        }
        Some(s.text.as_mut().map(|t| t.embed(text).map_err(|e| format!("{e:#}"))).unwrap_or_else(|| Err("the text model could not be opened".into())))
    })
}

// ------------------------------------------------------------------ search

/// A photo and how well it fits a phrase: 100 times the cosine of its image embedding and the phrase's, minus the same for the neutral prompt.
#[derive(Clone, Debug, PartialEq)]
pub struct WordHit {
    pub path: String,
    pub score: f32,
}

/// The photos that fit `query` best: their STORED embeddings against its vector, best first, at most `n`, and only those closer than the neutral prompt.
pub fn rank(query: &[f32], neutral: &[f32], photos: impl IntoIterator<Item = (String, Vec<i8>)>, n: usize) -> Vec<WordHit> {
    let mut hits: Vec<WordHit> = photos
        .into_iter()
        .filter(|(_, v)| v.len() == DIM)
        .map(|(path, v)| WordHit { path, score: clip::margin(&v, query, neutral) })
        .filter(|h| h.score > 0.0)
        .collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
    hits.truncate(n);
    hits
}

/// The threads a search's record reads run on (#1196). Never rayon's global pool: the raw decoders run there, and one file per photo of a large
/// library held them for as long as the reads took (JW's Develop sat blank 72 s).
fn read_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| rayon::ThreadPoolBuilder::new().num_threads(4).thread_name(|i| format!("sl-words-{i}")).build().expect("the search's read pool"))
}

/// The current model's stored embedding of each photo that has one (its analysis record read from disk). No further record is read once `stop`
/// says yes; what was read by then comes back.
pub fn embeddings_of(paths: &[String], stop: &(dyn Fn() -> bool + Sync)) -> Vec<(String, Vec<i8>)> {
    embeddings_read(paths, stop, &|p| {
        let e = crate::analysis::stored(Path::new(p))?.clip?;
        e.is_current().then_some(e.v)
    })
}

/// The reading loop of [`embeddings_of`], with the reader passed in so a test can hold it.
fn embeddings_read(paths: &[String], stop: &(dyn Fn() -> bool + Sync), read: &(dyn Fn(&str) -> Option<Vec<i8>> + Sync)) -> Vec<(String, Vec<i8>)> {
    read_pool().install(|| paths.par_iter().filter_map(|p| if stop() { None } else { Some((p.clone(), read(p)?)) }).collect())
}

/// Search the photos at `paths` by a typed phrase: the best `n`, or `None` when the text side is not installed. `Err` when the phrase cannot be embedded.
pub fn search_words(text: &str, paths: &[String], n: usize, stop: &(dyn Fn() -> bool + Sync)) -> Option<Result<Vec<WordHit>, String>> {
    let q = match embed_query(text)? {
        Ok(q) => q,
        Err(e) => return Some(Err(e)),
    };
    let neutral = with_text(|s| {
        if let Some(set) = &s.set {
            return Some(set.neutral.clone());
        }
        s.text.as_mut().and_then(|t| t.embed_all(&NEUTRAL_PHRASES.iter().map(|x| x.to_string()).collect::<Vec<_>>()).ok())
    })?;
    Some(Ok(rank(&q, &neutral, embeddings_of(paths, stop), n)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use storylight_vision::clip_words::{NEUTRAL, VECTORS, WORDS};

    /// A test's way to say the text side is installed (it is off otherwise, so no developer's models folder changes what the tests do).
    pub(crate) static TEXT_PRESENT: AtomicBool = AtomicBool::new(false);

    fn baked_set(list: Vec<TagWord>) -> WordSet {
        let vectors = list.iter().map(|w| VECTORS[WORDS.iter().position(|b| *b == w.word).unwrap()].to_vec()).collect();
        WordSet::from_vectors(list, vectors, NEUTRAL.to_vec())
    }

    fn photo_of(word: &str) -> Embedding {
        let i = WORDS.iter().position(|w| *w == word).unwrap();
        Embedding { model: crate::describe::MODEL.into(), v: clip::quantize(&VECTORS[i]) }
    }

    /// Writes the baked rows of the scene words (#120): each default word's three templates and its phrasings through the text tower, as the app's word
    /// set encodes them, in the format of `clip_words.rs`. By hand, with the model on this machine:
    /// `cargo test -p storylight-library emit_baked_scene_rows -- --ignored --nocapture` (STORYLIGHT_CLIP_DIR, else <research>\790\clip32).
    #[test]
    #[ignore = "writes baked vectors; needs the CLIP text model"]
    fn emit_baked_scene_rows() {
        let dir = std::env::var("STORYLIGHT_CLIP_DIR").unwrap_or_else(|_| r"<research>\790\clip32".into());
        let (model, tok) = (std::path::Path::new(&dir).join("onnx").join("text_model_int8.onnx"), std::path::Path::new(&dir).join("tokenizer.json"));
        if !model.is_file() || !tok.is_file() {
            eprintln!("no model at {dir}; nothing to write");
            return;
        }
        let mut text = ClipText::open(&model, &tok).unwrap();
        let (mut rows, mut names) = (String::new(), Vec::<String>::new());
        for w in default_words().into_iter().skip(WORDS.len().min(8)).filter(|w| ["outdoor", "indoor", "backlit", "studio"].contains(&w.word.as_str())) {
            let mut phrases: Vec<String> = TEMPLATES.iter().map(|t| t.replace("{}", &w.word.replace('-', " "))).collect();
            phrases.extend(w.phrases.iter().cloned());
            let v = text.embed_all(&phrases).unwrap();
            rows.push_str(&format!("    [{}],
", v.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(", ")));
            names.push(w.word.clone());
        }
        // The rows in the order of the default list, and the words, for `clip_words.rs`; written beside the model so a run is a file, not a screen.
        let out = std::path::Path::new(&dir).join("scene_rows.txt");
        std::fs::write(&out, format!("{}
{rows}", names.join(","))).unwrap();
        println!("wrote {} ({} rows: {})", out.display(), names.len(), names.join(", "));
    }

    #[test]
    fn the_default_list_is_the_baked_words_and_gives_the_baked_tags() {
        let list = default_words();
        assert_eq!(list.iter().map(|w| w.word.as_str()).collect::<Vec<_>>(), WORDS, "the baked table's eight words, in its order");
        assert!(check_words(&list).is_ok());
        let set = baked_set(list);
        for word in WORDS {
            let e = photo_of(word);
            assert_eq!(set.tags(&e), crate::describe::tags_of(&e), "{word}: the same tags as the baked cuts give");
        }
        assert!(set.tags(&photo_of("sunray")).is_empty(), "a word with no cut is no tag");
    }

    #[test]
    fn a_word_the_person_gives_a_cut_makes_a_tag_and_a_higher_cut_takes_it_away() {
        let mut list = default_words();
        list.iter_mut().find(|w| w.word == "butterfly").unwrap().cut = Some(1.0);
        let e = photo_of("butterfly");
        assert_eq!(baked_set(list.clone()).tags(&e), ["butterfly"]);
        list.iter_mut().find(|w| w.word == "butterfly").unwrap().cut = Some(19.0);
        assert!(baked_set(list).tags(&e).is_empty());
        let mut old = photo_of("waterfall");
        old.model = "an-older-model".into();
        assert!(baked_set(default_words()).tags(&old).is_empty(), "another model's embedding says nothing");
    }

    #[test]
    fn a_list_is_checked_and_tidied() {
        let w = |name: &str, cut: Option<f32>, phrases: &[&str]| TagWord { word: name.into(), cut, phrases: phrases.iter().map(|p| p.to_string()).collect() };
        let ok = check_words(&[w("  Golden Hour ", Some(2.5), &["  sun low over the sea ", "", "  "])]).unwrap();
        assert_eq!(ok, [w("golden-hour", Some(2.5), &["sun low over the sea"])], "lower case, spaces to hyphens, empty phrasings dropped");
        for (bad, why) in [
            (vec![], "empty"),
            (vec![w("", None, &[])], "no name"),
            (vec![w("Ünï", None, &[])], "not a tag name"),
            (vec![w("a", None, &[]), w("A", None, &[])], "twice"),
            (vec![w("a", Some(-1.0), &[])], "cut"),
            (vec![w("a", Some(f32::NAN), &[])], "cut"),
            (vec![w("a", Some(99.0), &[])], "cut"),
            (vec![w("a", None, &["x"; 9])], "phrasings"),
        ] {
            assert!(check_words(&bad).is_err_and(|e| !e.is_empty()), "{why}");
        }
    }

    #[test]
    fn the_list_in_force_is_the_one_set_or_the_default_and_the_old_file_is_only_read() {
        let _one = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // The analysis tests hold the one redirect for the whole run (a second would wait forever), so this test shares it: the old file is in the
        // redirected data folder, never JW's own.
        let _cache = crate::analysis::tests::cache();
        set_current(None);
        assert_eq!(load_words(), default_words(), "nothing set: the default list");
        let mine = vec![TagWord { word: "beach".into(), cut: Some(3.0), phrases: vec!["sand and surf".into()] }, TagWord { word: "fog".into(), cut: None, phrases: vec![] }];
        set_current(Some(mine.clone()));
        assert_eq!(load_words(), mine, "what was set is in force");
        set_current(None);
        assert_eq!(load_words(), default_words(), "and None puts the default list back");
        let path = words_path();
        assert!(path.starts_with(std::env::temp_dir()), "the file is in the redirected folder, never JW's own: {}", path.display());
        let _ = std::fs::remove_file(&path);
        assert_eq!(legacy_file_list(), None, "no file: nothing to migrate");
        let json = serde_json::to_string_pretty(&mine).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &json).unwrap();
        assert_eq!(legacy_file_list(), Some(mine), "a good file is read");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), json, "and left exactly as it was");
        std::fs::write(&path, "not json at all").unwrap();
        assert_eq!(legacy_file_list(), None, "an unreadable file is nothing to migrate, with no error");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn with_auto_tag_off_no_describe_tag_is_made() {
        let _one = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let e = photo_of("waterfall");
        set_auto_tag(false);
        assert!(described_tags(&e).is_empty(), "off: none");
        set_auto_tag(true);
        assert_eq!(described_tags(&e), crate::describe::tags_of(&e), "on: the baked tags stand without the text side");
    }

    #[test]
    fn without_the_text_side_nothing_is_available_and_the_baked_tags_stand() {
        assert!(!words_available());
        assert!(current_set().is_none() && embed_query("a waterfall").is_none() && search_words("a waterfall", &[], 5, &|| false).is_none());
        let e = photo_of("waterfall");
        assert_eq!(described_tags(&e), crate::describe::tags_of(&e));
    }

    #[test]
    fn a_search_ranks_by_the_stored_embeddings_and_drops_what_is_no_closer_than_the_neutral_prompt() {
        let wf = VECTORS[0].to_vec();
        let q = clip::unit(wf.clone());
        let neutral = NEUTRAL.to_vec();
        let photos = vec![
            ("river.jpg".to_string(), clip::quantize(&VECTORS[1])),
            ("fall.jpg".to_string(), clip::quantize(&wf)),
            ("neutral.jpg".to_string(), clip::quantize(&neutral)),
            ("short.jpg".to_string(), vec![1i8; 10]),
        ];
        let hits = rank(&q, &neutral, photos.clone(), 10);
        assert_eq!(hits.first().map(|h| h.path.as_str()), Some("fall.jpg"), "the photo that is the phrase comes first");
        assert!(hits.iter().all(|h| h.score > 0.0) && !hits.iter().any(|h| h.path == "neutral.jpg" || h.path == "short.jpg"), "{hits:?}");
        assert_eq!(rank(&q, &neutral, photos, 1).len(), 1, "at most n");
    }

    /// #1196: a search held in the middle of its reads holds nothing the raw decoders need: work on rayon's global pool (theirs) still finishes.
    #[test]
    fn a_held_search_leaves_the_global_pool_to_the_decoders() {
        use rayon::prelude::*;
        let paths: Vec<String> = (0..rayon::current_num_threads() * 8).map(|i| format!("p{i}")).collect();
        let held = (std::sync::Mutex::new((0usize, false)), std::sync::Condvar::new()); // reads waiting, let go
        let (tx, rx) = std::sync::mpsc::channel();
        let finished = std::thread::scope(|s| {
            s.spawn(|| {
                embeddings_read(&paths, &|| false, &|_| {
                    let mut g = held.0.lock().unwrap();
                    g.0 += 1;
                    held.1.notify_all();
                    while !g.1 {
                        g = held.1.wait(g).unwrap();
                    }
                    None
                })
            });
            drop(held.1.wait_while(held.0.lock().unwrap(), |g| g.0 == 0).unwrap());
            std::thread::sleep(std::time::Duration::from_millis(200)); // every thread the reads may take is taken
            rayon::spawn(move || {
                let _ = tx.send((0..1000u64).into_par_iter().sum::<u64>());
            });
            let finished = rx.recv_timeout(std::time::Duration::from_secs(10));
            held.0.lock().unwrap().1 = true;
            held.1.notify_all();
            finished
        });
        assert_eq!(finished.expect("the decoders' pool was held by the search's reads"), 499_500);
    }

    /// #1196: a stopped search reads no further record.
    #[test]
    fn a_stopped_search_reads_no_more_records() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let paths: Vec<String> = (0..1000).map(|i| format!("p{i}")).collect();
        let (stopped, read) = (AtomicBool::new(false), AtomicUsize::new(0));
        embeddings_read(&paths, &|| stopped.load(Ordering::SeqCst), &|_| {
            read.fetch_add(1, Ordering::SeqCst);
            stopped.store(true, Ordering::SeqCst);
            None
        });
        assert!((1..=8).contains(&read.load(Ordering::SeqCst)), "{} read", read.load(Ordering::SeqCst));
    }
}
