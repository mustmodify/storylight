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

    /// `"lis" AND "sunr"`: each term as an FTS5 string, so nothing in it is query syntax.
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
            let mut hits = Self::search_kind(&conn, kind, &terms, room * 4)?;
            // a word start before a mid-word match; the SQL order (relevance, newest) is kept inside each class
            hits.sort_by_key(|(_, hay)| !terms.all().all(|t| at_word_start(hay, t)));
            out.extend(hits.into_iter().take(room).map(|(h, _)| h));
        }
        Ok(out)
    }

    /// Up to `fetch` candidates of one kind, best first by relevance then newest, with the lower-cased text each one matched on.
    fn search_kind(conn: &rusqlite::Connection, kind: SearchKind, terms: &Terms, fetch: usize) -> Result<Vec<(SearchHit, String)>> {
        let (fts, columns, select, from, order_id) = match kind {
            SearchKind::Collection => (
                "collections_fts",
                "c.name",
                "SELECT c.name, c.path, c.path, NULL, lower(c.name)",
                "FROM collections c",
                "c.id",
            ),
            SearchKind::Stack => (
                "stacks_fts",
                "p.name",
                "SELECT p.name, c.path, c.path, \
                        (SELECT ph.filename FROM entries e JOIN photos ph ON ph.id = e.child_id \
                         WHERE e.parent_kind='stack' AND e.parent_id=p.id AND e.child_kind='photo' \
                         ORDER BY e.position, e.rowid LIMIT 1), lower(p.name)",
                "FROM stacks p JOIN collections c ON c.id = p.collection_id",
                "p.id",
            ),
            SearchKind::Photo => (
                "photos_fts",
                "ph.filename || ' ' || ifnull(ph.caption, '') || ' ' || ifnull(ph.tags, '')",
                "SELECT ph.filename, ph.path, c.path, NULL, lower(ph.filename || ' ' || ifnull(ph.caption, '') || ' ' || ifnull(ph.tags, ''))",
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
        if !terms.long.is_empty() {
            sql.push_str(&format!(" JOIN {fts} ON {fts}.rowid = {order_id}"));
            wheres.push(format!("{fts} MATCH ?{}", args.len() + 1));
            args.push(terms.match_expr());
            order = format!("bm25({fts}), {order_id} DESC");
        }
        for t in &terms.short {
            wheres.push(format!("instr(lower({columns}), ?{}) > 0", args.len() + 1));
            args.push(t.clone());
        }
        sql.push_str(&format!(" WHERE {} ORDER BY {order} LIMIT {fetch}", wheres.join(" AND ")));
        let mut st = conn.prepare_cached(&sql)?;
        let rows = st.query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok((SearchHit { kind, name: r.get(0)?, path: r.get(1)?, collection: r.get(2)?, member: r.get(3)? }, r.get::<_, String>(4)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_split_on_whitespace_drop_quotes_and_sort_by_length() {
        let t = Terms::of("  Lis \"SUNR\"  a  \"\" ");
        assert_eq!(t.long, vec!["lis", "sunr"]);
        assert_eq!(t.short, vec!["a"]);
        assert_eq!(t.match_expr(), "\"lis\" AND \"sunr\"");
        assert!(Terms::of(" \" \" ").is_empty());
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
