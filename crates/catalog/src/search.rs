//! The palette's "elsewhere" search and Claude's text search (#528, #697).
//!
//! Trigram FTS5 tables (schema v23/v24, kept current by triggers) hold collection names, stack names, and each photo's filename,
//! caption and tags. A search splits the text into terms; every term must match, in any order. A term of three or more
//! characters is a MATCH on the trigram index (so "lis" finds "Lisbon" and "5811" finds `_T1A5811.CR3`); one or two characters
//! can't use it and filter the rows the others found with `instr`. Hits come collections first, then stacks, then photos; within
//! a kind a match at the start of a word comes before one in the middle of a word.

use super::*;

/// A user's text split into the terms of a search.
struct Terms {
    /// Lower-cased terms of 3+ characters: MATCHed on the trigram index.
    long: Vec<String>,
    /// Lower-cased terms of 1-2 characters: `instr` filters.
    short: Vec<String>,
}

impl Terms {
    fn of(text: &str) -> Terms {
        let mut t = Terms { long: Vec::new(), short: Vec::new() };
        for raw in text.split_whitespace() {
            // quotes are not part of a word, and FTS5 reads them as syntax
            let term: String = raw.chars().filter(|c| *c != '"').collect::<String>().to_lowercase();
            match term.chars().count() {
                0 => {}
                1 | 2 => t.short.push(term),
                _ => t.long.push(term),
            }
        }
        t
    }

    fn is_empty(&self) -> bool {
        self.long.is_empty() && self.short.is_empty()
    }

    /// `"lon" AND "sunr"`: each term as an FTS5 string, so nothing in it is query syntax.
    fn match_expr(&self) -> String {
        self.long.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(" AND ")
    }

    fn all(&self) -> impl Iterator<Item = &String> {
        self.long.iter().chain(self.short.iter())
    }
}

/// Does `needle` occur in `hay` at the start of a word (the start, or after a character that is not a letter or digit)?
fn at_word_start(hay: &str, needle: &str) -> bool {
    hay.match_indices(needle).any(|(i, _)| hay[..i].chars().next_back().map_or(true, |c| !c.is_alphanumeric()))
}

impl Catalog {
    /// The palette's "elsewhere" search (#528, #697): at most `limit` hits for `text` over collection names, stack names, photo
    /// filenames, captions and tags, collections first, then stacks, then photos. Case-insensitive, every word must match
    /// (any order), a word may be part of a longer one ("lis" finds Lisbon). Never reads an analysis record. Blank text
    /// matches nothing; no character in `text` is query syntax.
    pub fn search(&self, text: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let terms = Terms::of(text);
        if terms.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.reader();
        let mut out = Self::search_terms(&conn, &terms, limit)?;
        if out.len() < limit {
            self.add_loose_hits(&conn, &terms, limit, &mut out)?;
        }
        Ok(out)
    }

    /// The exact search for `terms`: collections, then stacks, then photos, a word start before a mid-word match.
    fn search_terms(conn: &rusqlite::Connection, terms: &Terms, limit: usize) -> Result<Vec<SearchHit>> {
        let mut out = Vec::new();
        for kind in [SearchKind::Collection, SearchKind::Stack, SearchKind::Photo] {
            let room = limit - out.len();
            if room == 0 {
                break;
            }
            // Photos need a trigram term: a photo table is too big to scan for one or two characters.
            if kind == SearchKind::Photo && terms.long.is_empty() {
                break;
            }
            let mut hits = Self::search_kind(conn, kind, terms, room * 4)?;
            // a word start before a mid-word match; the SQL order (relevance, newest) is kept inside each class
            hits.sort_by_key(|(_, hay)| !terms.all().all(|t| at_word_start(hay, t)));
            out.extend(hits.into_iter().take(room).map(|(h, _)| h));
        }
        Ok(out)
    }

    /// Typos (#697): a term of 4+ characters that is not a word of the vocabulary is tried as the words within one or two
    /// letters of it, and what those find is added below the exact hits, marked `fuzzy`.
    fn add_loose_hits(&self, conn: &rusqlite::Connection, terms: &Terms, limit: usize, out: &mut Vec<SearchHit>) -> Result<()> {
        let words = self.vocabulary_words(conn)?;
        let mut tried = 0;
        for (i, term) in terms.long.iter().enumerate() {
            for word in near_words(&words, term) {
                if tried >= MAX_LOOSE_QUERIES || out.len() >= limit {
                    return Ok(());
                }
                tried += 1;
                let mut swapped = Terms { long: terms.long.clone(), short: terms.short.clone() };
                swapped.long[i] = word;
                for mut hit in Self::search_terms(conn, &swapped, limit - out.len())? {
                    if !out.iter().any(|h| h.kind == hit.kind && h.path == hit.path && h.name == hit.name) {
                        hit.fuzzy = true;
                        out.push(hit);
                    }
                }
            }
        }
        Ok(())
    }

    /// The vocabulary, built from the catalog on first use and again when a name changed (`search_gen`) or it is
    /// older than [`VOCABULARY_MAX_AGE`] (a caption or tag changes no counter: that would cost a write per photo).
    fn vocabulary_words(&self, conn: &rusqlite::Connection) -> Result<std::sync::Arc<Vec<String>>> {
        let gen: i64 = conn.query_row("SELECT gen FROM search_gen WHERE id = 1", [], |r| r.get(0))?;
        let mut slot = self.vocabulary.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = slot.as_ref() {
            if v.gen == gen && v.built.elapsed() < VOCABULARY_MAX_AGE {
                return Ok(v.words.clone());
            }
        }
        let mut set = std::collections::BTreeSet::new();
        for sql in [
            "SELECT name FROM collections",
            "SELECT name FROM stacks WHERE name IS NOT NULL",
            "SELECT DISTINCT caption FROM photos WHERE caption IS NOT NULL",
            "SELECT DISTINCT tags FROM photos WHERE tags IS NOT NULL",
        ] {
            let mut st = conn.prepare_cached(sql)?;
            for text in st.query_map([], |r| r.get::<_, String>(0))? {
                for w in words_of(&text?) {
                    set.insert(w);
                }
            }
        }
        let words = std::sync::Arc::new(set.into_iter().collect::<Vec<_>>());
        *slot = Some(Vocabulary { gen, built: std::time::Instant::now(), words: words.clone() });
        Ok(words)
    }

    /// Up to `fetch` candidates of one kind, best first by relevance then newest, with the lower-cased text each one matched on.
    fn search_kind(conn: &rusqlite::Connection, kind: SearchKind, terms: &Terms, fetch: usize) -> Result<Vec<(SearchHit, String)>> {
        let (fts, columns, select, from, order_id) = match kind {
            SearchKind::Collection => (
                "collections_fts",
                "c.name",
                "SELECT c.name, c.path, c.path, NULL, lower(c.name), \
                        COALESCE(c.cover_path, (SELECT ph.path FROM photos ph WHERE ph.collection_id = c.id ORDER BY ph.captured_at, ph.id LIMIT 1)), \
                        (SELECT MIN(ph.captured_at) FROM photos ph WHERE ph.collection_id = c.id), \
                        (SELECT COUNT(*) FROM photos ph WHERE ph.collection_id = c.id), \
                        (SELECT COUNT(*) FROM stacks s WHERE s.collection_id = c.id), NULL",
                "FROM collections c",
                "c.id",
            ),
            SearchKind::Stack => (
                "stacks_fts",
                "p.name",
                "SELECT p.name, c.path, c.path, \
                        (SELECT ph.filename FROM entries e JOIN photos ph ON ph.id = e.child_id \
                         WHERE e.parent_kind='stack' AND e.parent_id=p.id AND e.child_kind='photo' \
                         ORDER BY e.position, e.rowid LIMIT 1), lower(p.name),                         (SELECT ph.path FROM entries e JOIN photos ph ON ph.id = e.child_id                          WHERE e.parent_kind='stack' AND e.parent_id=p.id AND e.child_kind='photo'                          ORDER BY e.position, e.rowid LIMIT 1),                         (SELECT ph.captured_at FROM entries e JOIN photos ph ON ph.id = e.child_id                          WHERE e.parent_kind='stack' AND e.parent_id=p.id AND e.child_kind='photo'                          ORDER BY e.position, e.rowid LIMIT 1),                         (SELECT COUNT(*) FROM entries e WHERE e.parent_kind='stack' AND e.parent_id=p.id AND e.child_kind='photo'), 0, \
                        (SELECT group_concat(f, '/') FROM (SELECT ph.filename AS f FROM entries e JOIN photos ph ON ph.id = e.child_id \
                         WHERE e.parent_kind='stack' AND e.parent_id=p.id AND e.child_kind='photo' \
                         ORDER BY lower(ph.filename) LIKE '%.dng', e.position, e.rowid LIMIT 4))",
                "FROM stacks p JOIN collections c ON c.id = p.collection_id",
                "p.id",
            ),
            SearchKind::Photo => (
                "photos_fts",
                "ph.filename || ' ' || ifnull(ph.caption, '') || ' ' || ifnull(ph.tags, '')",
                "SELECT ph.filename, ph.path, c.path, NULL, lower(ph.filename || ' ' || ifnull(ph.caption, '') || ' ' || ifnull(ph.tags, '')), ph.path, ph.captured_at, 1, 0, NULL",
                "FROM photos ph JOIN collections c ON c.id = ph.collection_id",
                "ph.id",
            ),
        };
        let alias = match kind {
            SearchKind::Collection => "c",
            SearchKind::Stack => "p",
            SearchKind::Photo => "ph",
        };
        let mut sql = format!("{select} {from}");
        let mut args: Vec<String> = Vec::new();
        let mut wheres: Vec<String> = Vec::new();
        let mut order = format!("{alias}.id DESC");
        if !terms.long.is_empty() && kind == SearchKind::Photo && terms.short.is_empty() {
            // Photos come newest first and relevance would sort every match of a common word ("cr3": 20 ms on 11k photos),
            // so the index is asked for only the newest `fetch` rowids, which it returns in order.
            wheres.push(format!("ph.id IN (SELECT rowid FROM photos_fts WHERE photos_fts MATCH ?1 ORDER BY rowid DESC LIMIT {fetch})"));
            args.push(terms.match_expr());
        } else if !terms.long.is_empty() {
            sql.push_str(&format!(" JOIN {fts} ON {fts}.rowid = {order_id}"));
            wheres.push(format!("{fts} MATCH ?{}", args.len() + 1));
            args.push(terms.match_expr());
            // Relevance ranks the few hundred collections and stacks; for photos it would sort every match of a common
            // word like "cr3" (20 ms on 11k photos), so they come newest first (the index returns rowids in order).
            order = if kind == SearchKind::Photo { format!("{order_id} DESC") } else { format!("bm25({fts}), {order_id} DESC") };
        }
        // a removed collection (#55) and what is in it are not found
        wheres.push("c.removed_at IS NULL".to_string());
        for t in &terms.short {
            wheres.push(format!("instr(lower({columns}), ?{}) > 0", args.len() + 1));
            args.push(t.clone());
        }
        sql.push_str(&format!(" WHERE {} ORDER BY {order} LIMIT {fetch}", wheres.join(" AND ")));
        let mut st = conn.prepare_cached(&sql)?;
        let rows = st.query_map(rusqlite::params_from_iter(args.iter()), |r| {
            // every kind carries its tile facts (#754, #943): a photo is its own cover, date and one photo; a stack its first frame's, and its members
            // '/' cannot be in a filename
            let members: Vec<String> = r.get::<_, Option<String>>(9)?.map(|m| m.split('/').map(str::to_string).collect()).unwrap_or_default();
            let facts = Some(CollectionHitFacts { cover: r.get(5)?, first_at: r.get(6)?, photos: r.get(7)?, stacks: r.get(8)? });
            Ok((SearchHit { kind, name: r.get(0)?, path: r.get(1)?, collection: r.get(2)?, member: r.get(3)?, members, fuzzy: false, facts }, r.get::<_, String>(4)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

/// The tags column and the photo queries over the index (#697): what Claude's `photo_search` stands on.
impl Catalog {
    /// Store each photo's tags line (its tags, space-separated; empty for a photo with none) in `photos.tags`, where the
    /// index picks it up by trigger. Only a row whose line differs is written. Returns how many were. Paths are canonicalised.
    pub fn set_photo_tags(&self, rows: &[(String, String)]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        self.transaction(|tx| {
            let mut st = tx.tx.prepare_cached("UPDATE photos SET tags = ?2 WHERE path = ?1 AND tags IS NOT ?2")?;
            let mut changed = 0;
            for (path, line) in rows {
                changed += st.execute(params![pathkey::canon(path), line])?;
            }
            Ok(changed)
        })
    }

    /// Whether the stored tags lines were written by other rules than `rules` (#530): true when none is recorded, or another version is.
    /// Photos with no line yet are the refill's, not this.
    pub fn tag_rules_stale(&self, rules: u32) -> Result<bool> {
        Ok(self.meta_get(TAG_RULES_KEY)?.as_deref() != Some(rules.to_string().as_str()))
    }

    /// Record that every stored tags line now follows `rules`.
    pub fn tag_rules_done(&self, rules: u32) -> Result<()> {
        self.meta_set(TAG_RULES_KEY, &rules.to_string())
    }

    /// Collections with a photo that has facts (EXIF or stats): what a rules change rewrites.
    pub fn collection_paths_with_facts(&self) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut st = conn.prepare(
            "SELECT DISTINCT c.path FROM photos ph JOIN collections c ON c.id = ph.collection_id \
             WHERE ph.exif IS NOT NULL OR ph.stats IS NOT NULL ORDER BY c.path",
        )?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Collections with a photo that has facts (EXIF or stats) and no tags line yet: what the background refill works through.
    pub fn collections_with_untagged(&self) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut st = conn.prepare(
            "SELECT DISTINCT c.path FROM photos ph JOIN collections c ON c.id = ph.collection_id \
             WHERE ph.tags IS NULL AND (ph.exif IS NOT NULL OR ph.stats IS NOT NULL) ORDER BY c.path",
        )?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Photos under `dir` (the whole catalog when blank) that carry `tag`: path and its tags. Whole words of the tags line,
    /// so "bird" is not "birdie". Newest first.
    pub fn photos_with_tag(&self, dir: &str, tag: &str) -> Result<Vec<(String, Vec<String>)>> {
        let tag = tag.trim().to_lowercase();
        if tag.is_empty() {
            return Ok(Vec::new());
        }
        let rows = self.photo_rows_matching(dir, &tag, Some("tags"), usize::MAX / 2)?;
        Ok(rows
            .into_iter()
            .filter_map(|(path, _, tags)| {
                let tags: Vec<String> = tags.unwrap_or_default().split(' ').filter(|t| !t.is_empty()).map(String::from).collect();
                tags.contains(&tag).then_some((path, tags))
            })
            .collect())
    }

    /// Photos under `dir` (the whole catalog when blank) whose `column` ("caption", "tags", "filename"; `None` for all three)
    /// has every word of `text`, in any order, a word part of a longer one. Path and caption, newest first, at most `limit`.
    pub fn photos_matching(&self, dir: &str, text: &str, column: Option<&str>, limit: usize) -> Result<Vec<(String, Option<String>)>> {
        Ok(self.photo_rows_matching(dir, text, column, limit)?.into_iter().map(|(p, c, _)| (p, c)).collect())
    }

    fn photo_rows_matching(&self, dir: &str, text: &str, column: Option<&str>, limit: usize) -> Result<Vec<(String, Option<String>, Option<String>)>> {
        let terms = Terms::of(text);
        if terms.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let (fts_column, text_expr) = match column {
            Some("caption") => (Some("caption"), "lower(ifnull(ph.caption, ''))"),
            Some("tags") => (Some("tags"), "lower(ifnull(ph.tags, ''))"),
            Some("filename") => (Some("filename"), "lower(ph.filename)"),
            None => (None, "lower(ph.filename || ' ' || ifnull(ph.caption, '') || ' ' || ifnull(ph.tags, ''))"),
            Some(other) => anyhow::bail!("no such column to search: {other}"),
        };
        let mut wheres: Vec<String> = Vec::new();
        let mut args: Vec<String> = Vec::new();
        if !dir.trim().is_empty() {
            let prefix = pathkey::dir_prefix(dir);
            if let Some(upper) = prefix_upper(&prefix) {
                wheres.push(format!("ph.path >= ?{} AND ph.path < ?{}", args.len() + 1, args.len() + 2));
                args.push(prefix.as_str().to_string());
                args.push(upper);
            }
        }
        if !terms.long.is_empty() {
            let expr = terms
                .long
                .iter()
                .map(|t| match fts_column {
                    Some(c) => format!("{c}:\"{t}\""),
                    None => format!("\"{t}\""),
                })
                .collect::<Vec<_>>()
                .join(" AND ");
            wheres.push(format!("ph.id IN (SELECT rowid FROM photos_fts WHERE photos_fts MATCH ?{})", args.len() + 1));
            args.push(expr);
        }
        for t in &terms.short {
            wheres.push(format!("instr({text_expr}, ?{}) > 0", args.len() + 1));
            args.push(t.clone());
        }
        let sql = format!(
            "SELECT ph.path, ph.caption, ph.tags FROM photos ph WHERE {} ORDER BY ph.id DESC LIMIT {}",
            if wheres.is_empty() { "1".to_string() } else { wheres.join(" AND ") },
            limit.min(i64::MAX as usize / 2)
        );
        let conn = self.reader();
        let mut st = conn.prepare_cached(&sql)?;
        let rows = st
            .query_map(rusqlite::params_from_iter(args.iter()), |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

/// The meta key holding the version of the tag rules the stored tags lines follow.
const TAG_RULES_KEY: &str = "tag_rules";
/// How many loose (typo) searches one search may run.
const MAX_LOOSE_QUERIES: usize = 8;
/// A vocabulary this old is built again, so a caption or tag written since is in it.
const VOCABULARY_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(30);

/// The words typos are matched against: those of collection and stack names, captions and tags (not filenames).
pub(crate) struct Vocabulary {
    gen: i64,
    built: std::time::Instant,
    words: std::sync::Arc<Vec<String>>,
}

/// Accented Latin letters as the plain letter, as the trigram index also folds them.
fn fold(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
        'ñ' | 'ń' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
        'ý' | 'ÿ' => 'y',
        'š' | 'ś' => 's',
        'ž' | 'ź' | 'ż' => 'z',
        c => c,
    }
}

fn fold_chars(s: &str) -> Vec<char> {
    s.to_lowercase().chars().map(fold).collect()
}

/// The lower-cased, accent-folded words of 3+ characters in `text`.
fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(|w| fold_chars(w).into_iter().collect::<String>())
        .filter(|w| w.chars().count() >= 3)
        .collect()
}

/// Optimal string alignment distance (insert, delete, replace, swap two neighbours), or more than `max` for "too far".
fn distance(a: &[char], b: &[char], max: usize) -> usize {
    if a.len().abs_diff(b.len()) > max {
        return max + 1;
    }
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=m {
        d[0][j] = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = (a[i - 1] != b[j - 1]) as usize;
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[n][m]
}

/// The vocabulary words `term` is one or two letters away from, closest first, at most five. A term of 4-7 characters
/// allows one slip, 8 or more two; the slip may be in the first letters of a longer word ("suunr" reaches "sunrise"). A
/// term is never offered itself or a word it starts, and a term under 4 characters is too short to guess at.
fn near_words(words: &[String], term: &str) -> Vec<String> {
    let t = fold_chars(term);
    if t.len() < 4 {
        return Vec::new();
    }
    let k = if t.len() <= 7 { 1 } else { 2 };
    let mut found: Vec<(usize, &String)> = Vec::new();
    for w in words {
        let wc: Vec<char> = w.chars().collect();
        let mut best = distance(&t, &wc, k);
        for p in t.len().saturating_sub(1)..=t.len() + 1 {
            if p > 0 && p <= wc.len() {
                best = best.min(distance(&t, &wc[..p], k));
            }
        }
        if best == 0 {
            continue; // the word itself, or the start of one: the exact search has it
        }
        if best <= k {
            found.push((best, w));
        }
    }
    found.sort();
    found.into_iter().take(5).map(|(_, w)| w.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_split_on_whitespace_drop_quotes_and_sort_by_length() {
        let t = Terms::of("  Lon \"SUNR\"  a  \"\" ");
        assert_eq!(t.long, vec!["lon", "sunr"]);
        assert_eq!(t.short, vec!["a"]);
        assert_eq!(t.match_expr(), "\"lon\" AND \"sunr\"");
        assert!(Terms::of(" \" \" ").is_empty());
    }

    #[test]
    fn distance_counts_a_slip_as_one_and_a_swap_as_one() {
        let d = |a: &str, b: &str| distance(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>(), 3);
        assert_eq!((d("lisbon", "lisbon"), d("lisbn", "lisbon"), d("libson", "lisbon"), d("lxsbon", "lisbon")), (0, 1, 1, 1));
        assert!(d("paris", "lisbon") > 2);
    }

    #[test]
    fn near_words_are_close_ones_only_and_never_for_a_real_word_or_a_short_one() {
        let w: Vec<String> = ["lisbon", "sunrise", "zoo", "august"].iter().map(|s| s.to_string()).collect();
        assert_eq!(near_words(&w, "lisbn"), vec!["lisbon"]);
        assert_eq!(near_words(&w, "suunr"), vec!["sunrise"], "a slip in the first letters of a longer word");
        assert!(near_words(&w, "lond").is_empty(), "the start of a word is exact, not a typo");
        assert!(near_words(&w, "zoa").is_empty(), "too short");
        assert!(near_words(&w, "paris").is_empty());
        assert_eq!(words_of("Caf\u{e9} au lait, 5811 e"), vec!["cafe", "lait", "5811"]);
    }

    #[test]
    fn a_word_start_is_the_start_or_after_a_non_alphanumeric() {
        assert!(at_word_start("sunrise with lisbon", "lis"));
        assert!(at_word_start("lisbon", "lis"));
        assert!(at_word_start("img_5811.cr3", "5811"), "after an underscore");
        assert!(!at_word_start("reunion", "union"));
        assert!(!at_word_start("_t1a5811.cr3", "5811"), "inside a token");
    }
}
