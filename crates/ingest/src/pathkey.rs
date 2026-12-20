//! One portable spelling for every path the catalog stores or compares.
//!
//! **The canonical form is lowercased with forward slashes**:
//! `e:/photography/2026/shoot/img.cr3`. Convert on the way *in* with [`canon`],
//! and back to native separators only when showing a path to a human, with
//! [`display`].
//!
//! ## Why forward slashes
//!
//! A backslash is a path separator on exactly one platform and an escape
//! character nearly everywhere else, so a backslashed key has to be escaped
//! again at every layer it crosses — SQL literals, JSON payloads, JS regexes,
//! and any URL it appears in. Each of those is a separate chance to get the
//! escaping wrong, and the format cannot survive a port or a web surface at
//! all. Forward slashes cost nothing to adopt: **Windows file APIs accept them
//! natively**, so no Win32 or `std` file call needs a converted path. The exceptions are
//! what is not a file API: the shell (opening Explorer on a path), `\\?\` extended-length
//! paths, and command lines handed to other programs, which want native separators
//! (see `display`).
//!
//! ## Why ASCII lowercasing
//!
//! Not an oversight: SQLite's `lower()` and `COLLATE NOCASE` are ASCII-only,
//! and these keys are compared by SQL as often as by Rust. Full-Unicode
//! folding in Rust would silently disagree with every query — which is exactly
//! what CODE-REVIEW-FINDINGS.md #7 was: `to_lowercase()` in one place and
//! `to_ascii_lowercase()`/`lower()` in another, so a path like `…/Übung/…`
//! produced two diverging rows for one file.
//!
//! ## Never lowercase or join a path inline
//!
//! Call [`canon`]. Building a key by hand is how #7 happened, and building a
//! match prefix by hand is how #8 happened: `…/Concert` matched `…/Concert2`,
//! so flags bled between sibling collections and "Reset" on one wiped the
//! other's stacks. [`dir_prefix`] owns the separator rule now.
//!
//! Stored keys are migrated to this form by schema v3 (see `schema.rs`).

/// The canonical key form: forward slashes, ASCII-lowercased, no trailing
/// separator (so `x/y` and `x/y/` are one key).
pub fn canon(path: &str) -> String {
    // a drive or share path is read by the location module (#1070 A1); everything else keeps the text rules below
    if let Some(key) = crate::location::canon_if_windows_place(path) {
        return key;
    }
    let swapped = path.replace('\\', "/");
    let trimmed = swapped.trim_end_matches('/');
    // A bare drive root ("e:") must keep its separator to remain a valid path.
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        return format!("{}/", trimmed.to_ascii_lowercase());
    }
    trimmed.to_ascii_lowercase()
}

/// A grouping's key, "<collection dir>|<anchor file>", with the dir canonical
/// and the file name as it is. Windows paths cannot contain `|`, so the last one
/// splits the key. Anything without a `|` is returned unchanged.
pub fn canon_grouping_key(key: &str) -> String {
    match key.rsplit_once('|') {
        Some((dir, file)) => format!("{}|{}", canon(dir), file),
        None => key.to_string(),
    }
}

/// Like [`canon`] but preserving case — for paths that are a *location* shown
/// to the user (a collection's folder, an import destination) rather than a
/// key matched against other keys.
pub fn canon_keep_case(path: &str) -> String {
    if let Some(key) = crate::location::keep_case_if_windows_place(path) {
        return key;
    }
    let swapped = path.replace('\\', "/");
    let trimmed = swapped.trim_end_matches('/');
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        return format!("{trimmed}/");
    }
    trimmed.to_string()
}

/// Join a canonical directory and a file name into a canonical path.
///
/// Deliberately not `Path::join`, which would reintroduce a native separator
/// on Windows and put a backslash back into a key.
pub fn join(dir: &str, name: &str) -> String {
    format!("{}/{}", canon_keep_case(dir).trim_end_matches('/'), name.trim_start_matches('/'))
}

/// Canonical, case-preserving form of a `Path` — the single conversion point
/// from the filesystem's own type into the string form everything else uses.
///
/// Use this instead of `to_string_lossy()` for anything that will be stored,
/// compared, sent to the UI, or put in a URL. `to_string_lossy()` yields the
/// platform's native separators, which is precisely what this module exists to
/// keep out of those places.
pub fn from_path(p: &std::path::Path) -> String {
    canon_keep_case(&p.to_string_lossy())
}

/// Canonical *key* form of a `Path`: [`from_path`] plus ASCII lowercasing.
pub fn key_from_path(p: &std::path::Path) -> String {
    canon(&p.to_string_lossy())
}

/// The canonical form of a directory used as a match prefix: [`canon`] plus
/// exactly one trailing separator.
///
/// The separator is the entire point — it is what stops `…/Concert` from
/// matching `…/Concert2`. Every "everything under this folder" query must
/// build its prefix here rather than appending a separator itself.
pub fn dir_prefix(dir: &str) -> DirPrefix {
    let c = canon(dir);
    DirPrefix(if c.ends_with('/') { c } else { format!("{c}/") })
}

/// A folder as a match prefix, made only by [`dir_prefix`]. Its own type, not a
/// `String`, so it can't be passed to [`canon`] or the other path functions,
/// which would strip the trailing separator and let `…/Concert` match
/// `…/Concert2`. Use [`DirPrefix::as_str`] where the text itself is needed (a
/// SQL parameter, `starts_with`).
///
/// ```compile_fail
/// use storylight_ingest::pathkey::{canon, dir_prefix};
/// canon(&dir_prefix("e:/photos/concert")); // a prefix can't be re-canonicalised
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirPrefix(String);

impl DirPrefix {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DirPrefix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether `path` sits under `dir`, on a separator boundary.
pub fn is_under(path: &str, dir: &str) -> bool {
    canon(path).starts_with(dir_prefix(dir).as_str())
}

/// Native separators, for showing a path to a human. The only place the
/// platform's own spelling is reintroduced.
pub fn display(path: &str) -> String {
    if cfg!(windows) {
        path.replace('/', "\\")
    } else {
        path.to_string()
    }
}

/// The name to show for a folder: its last component, falling back to the
/// whole path when there isn't one (a drive root).
///
/// Four call sites open-coded this same `file_name().map(...).unwrap_or_else(...)`
/// dance (CODE-REVIEW-FINDINGS.md #29), each converting through `to_string_lossy`
/// and so each capable of drifting on separator handling.
pub fn display_name(path: &str) -> String {
    let canonical = canon_keep_case(path);
    let f = file_name(&canonical);
    if f.is_empty() {
        path.to_string()
    } else {
        f.to_string()
    }
}

/// A canonical path or key without its trailing separators (a bare drive root `e:/` becomes `e:`): the text form a "starts with this folder, then a
/// separator" test wants. The one place that trims them.
pub fn trim_trailing(path: &str) -> &str {
    path.trim_end_matches('/')
}

/// `s` with its backslashes made forward slashes and nothing else: for a string that only has a path inside it (a scope key such as `image:E:\\x`), where
/// [`canon`] would fold what it must not.
pub fn slashes(s: &str) -> String {
    s.replace('\\', "/")
}

/// `s` with its forward slashes made backslashes and nothing else: a path in the form the Windows shell wants (Explorer, file operations), made from the
/// catalog's forward-slash text. The one place that does it.
pub fn native(s: &str) -> String {
    s.replace('/', "\\")
}

/// The file name portion of a canonical path.
pub fn file_name(path: &str) -> &str {
    let p = path.trim_end_matches('/');
    match p.rfind('/') {
        Some(i) => &p[i + 1..],
        None => p,
    }
}

/// The parent directory of a canonical path, or `None` at a root.
pub fn parent(path: &str) -> Option<&str> {
    let p = path.trim_end_matches('/');
    let i = p.rfind('/')?;
    Some(&p[..i])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1070 bench (run by hand: --ignored --nocapture): what `canon` costs per path through the location module, against the text rules it replaced for drive and share
    /// paths. Paths are the corpus the env var `SL_PATH_CORPUS` points at (one per line, CSV first column) or a built-in set.
    #[test]
    #[ignore]
    fn bench_canon_through_the_module_against_the_text_rules() {
        fn old_rules(path: &str) -> String {
            let swapped = path.replace('\\', "/");
            let trimmed = swapped.trim_end_matches('/');
            if trimmed.len() == 2 && trimmed.ends_with(':') {
                return format!("{}/", trimmed.to_ascii_lowercase());
            }
            trimmed.to_ascii_lowercase()
        }
        let mut paths: Vec<String> = match std::env::var("SL_PATH_CORPUS") {
            Ok(p) => std::fs::read_to_string(p).unwrap_or_default().lines().skip(1).filter_map(|l| l.split(',').next()).map(|s| s.trim_matches('"').to_string()).filter(|s| !s.is_empty()).collect(),
            Err(_) => Vec::new(),
        };
        if paths.is_empty() {
            paths = (0..300).map(|i| format!(r"D:\Shoots\2024\Set {i}\IMG_{i:04}.CR3")).collect();
        }
        let rounds = 200;
        let time = |f: &dyn Fn(&str) -> String| {
            let t = std::time::Instant::now();
            let mut n = 0usize;
            for _ in 0..rounds {
                for p in &paths {
                    n += f(std::hint::black_box(p)).len();
                }
            }
            std::hint::black_box(n);
            t.elapsed().as_nanos() as f64 / (rounds * paths.len()) as f64
        };
        for p in &paths {
            assert_eq!(canon(p), old_rules(p), "keys must agree: {p}");
        }
        let (old1, new1) = (time(&old_rules), time(&canon));
        let (old2, new2) = (time(&old_rules), time(&canon));
        println!("canon bench over {} paths: old text rules {:.0} / {:.0} ns, through the module {:.0} / {:.0} ns per path", paths.len(), old1, old2, new1, new2);
    }

    /// #1070 A2: no hand-written slash handling outside the location module and the text rules in this file. The crates converted so far are scanned (ingest, the
    /// cli and the catalog); a crate joins the list when its slice lands. Exempt: `devtools`, the lean dev-tool crate that compares build worktree paths (not photo paths) and
    /// would otherwise pull ingest in. Test code (items under `#[cfg(test)]`) may spell a path the other way on purpose.
    #[test]
    fn no_hand_written_slash_swaps_in_converted_crates() {
        fn code_outside_tests(src: &str) -> Vec<(usize, &str)> {
            let mut out = Vec::new();
            let mut skip_depth: Option<i32> = None;
            let mut pending = false;
            for (i, line) in src.lines().enumerate() {
                let t = line.trim();
                if skip_depth.is_none() && t.starts_with("#[cfg(test)]") {
                    pending = true;
                    continue;
                }
                if pending || skip_depth.is_some() {
                    let d = skip_depth.unwrap_or(0) + line.matches('{').count() as i32 - line.matches('}').count() as i32;
                    if pending && !line.contains('{') && t.ends_with(';') {
                        pending = false; // a one-line item (use ...;)
                        continue;
                    }
                    if pending && !line.contains('{') {
                        continue; // more attributes or the item's head
                    }
                    pending = false;
                    skip_depth = if d <= 0 { None } else { Some(d) };
                    continue;
                }
                out.push((i + 1, line));
            }
            out
        }
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        walk(&here.join("src"), &mut files);
        walk(&here.join("../cli/src"), &mut files);
        walk(&here.join("../catalog/src"), &mut files);
        walk(&here.join("../../app/src-tauri/src"), &mut files);
        let mut found = Vec::new();
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            if name == "pathkey.rs" || name == "location.rs" {
                continue; // the one home of the text rules
            }
            let src = std::fs::read_to_string(&f).unwrap();
            for (n, line) in code_outside_tests(&src) {
                let swaps = line.contains(".replace('\\\\', \"/\")")
                    || line.contains(".replace(\"\\\\\", \"/\")")
                    || line.contains(".replace('/', \"\\\\\")")
                    || line.contains("['/', '\\\\']")
                    || line.contains(".trim_end_matches('/')")
                    || line.contains(".rsplit_once('/')")
                    || line.contains(".rsplit('/')");
                if swaps {
                    found.push(format!("{name}:{n}: {}", line.trim()));
                }
            }
        }
        assert!(found.is_empty(), "hand-written slash handling (use ingest::location / pathkey):\n{}", found.join("\n"));
    }

    #[test]
    fn trim_trailing_and_slashes_are_the_plain_text_rules() {
        assert_eq!(trim_trailing("e:/photos/"), "e:/photos");
        assert_eq!(trim_trailing("e:/"), "e:");
        assert_eq!(trim_trailing("e:/a"), "e:/a");
        assert_eq!(slashes(r"image:E:\x\Y"), "image:E:/x/Y");
        assert_eq!(native("d:/Shoots/A/x.cr3"), r"d:\Shoots\A\x.cr3");
        assert_eq!(native(r"d:\a/b"), r"d:\a\b");
    }

    #[test]
    fn canon_is_portable_ascii_folded_and_trimmed() {
        assert_eq!(canon(r"E:\Photos\Shoot"), "e:/photos/shoot");
        assert_eq!(canon(r"E:\Photos\Shoot\"), "e:/photos/shoot");
        assert_eq!(canon("E:/Photos/Shoot"), "e:/photos/shoot");
        assert_eq!(canon("E:"), "e:/");
        // Non-ASCII is left alone, matching SQLite's lower().
        assert_eq!(canon(r"E:\Übung"), "e:/Übung");
    }

    #[test]
    fn a_grouping_key_has_a_canonical_dir_and_keeps_its_file_name() {
        assert_eq!(canon_grouping_key(r"E:\Photos\Shoot\|IMG_0001.CR3"), "e:/photos/shoot|IMG_0001.CR3");
        assert_eq!(canon_grouping_key("e:/photos/shoot|IMG_0001.CR3"), "e:/photos/shoot|IMG_0001.CR3");
        assert_eq!(canon_grouping_key("no separator"), "no separator");
    }

    #[test]
    fn a_mixed_separator_path_canonicalises_the_same_either_way() {
        assert_eq!(canon(r"E:\Photos/Shoot\a.CR3"), canon("E:/Photos/Shoot/a.cr3"));
    }

    #[test]
    fn prefix_matching_respects_the_separator_boundary() {
        // The exact shape of finding #8.
        assert!(is_under(r"E:\Photos\Concert\a.cr3", r"E:\Photos\Concert"));
        assert!(!is_under(r"E:\Photos\Concert2\a.cr3", r"E:\Photos\Concert"));
        assert!(is_under("E:/Photos/Concert/a.cr3", r"E:\Photos\Concert\"));
    }

    #[test]
    fn a_directory_is_not_under_itself() {
        assert!(!is_under(r"E:\Photos\Concert", r"E:\Photos\Concert"));
    }

    #[test]
    fn join_never_reintroduces_a_backslash() {
        assert_eq!(join("E:/Photos/Shoot", "a.CR3"), "E:/Photos/Shoot/a.CR3");
        assert_eq!(join(r"E:\Photos\Shoot\", "a.CR3"), "E:/Photos/Shoot/a.CR3");
        assert_eq!(join("E:/", "a.CR3"), "E:/a.CR3", "a drive root: one separator");
        assert!(!join(r"E:\Photos", "a.CR3").contains('\\'));
    }

    #[test]
    fn display_is_the_only_place_native_separators_come_back() {
        let shown = display("e:/photos/shoot/a.cr3");
        if cfg!(windows) {
            assert_eq!(shown, r"e:\photos\shoot\a.cr3");
        } else {
            assert_eq!(shown, "e:/photos/shoot/a.cr3");
        }
    }

    #[test]
    fn file_name_and_parent_work_on_canonical_paths() {
        assert_eq!(file_name("e:/photos/shoot/a.cr3"), "a.cr3");
        assert_eq!(parent("e:/photos/shoot/a.cr3"), Some("e:/photos/shoot"));
        assert_eq!(parent("e:/"), None);
    }
}
