//! The places photos live (#870): the library root, and the read-in-place "Overflow" roots beside it.
//!
//! `root_of(path)` answers which one a photo or folder belongs to. Every rule that differs between the two asks it: Delete's holding folder is on
//! the photo's own root, the sidecar writer and the writes that would put a file in the folder (move to a new collection, HDR merge) leave an
//! Overflow photo alone, and the walk enters an Overflow root with its own exclude and sensitive rules.
//!
//! Pure over the settings (`root_of_in`) so the tests need no catalog and no drive: a temp-dir pair stands in for E: and M:.

use std::path::Path;

use storylight_ingest as ing;
use storylight_ingest::pathkey;
use storylight_ingest::{OverflowRoot, Settings};

use crate::Catalog;

/// Which kind of place a path is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootKind {
    /// `settings.library_root`: imports land here, the app writes sidecars, Delete holds files here.
    Library,
    /// A read-in-place root: nothing is written there but Delete's holding folder.
    Overflow,
}

/// A root, as the settings spell it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootRef {
    pub kind: RootKind,
    /// The folder, as saved (`M:\media`): what a holding folder or a message is built from.
    pub path: String,
    /// What the Library calls it ("Library" for the library root).
    pub name: String,
}

fn is_in(path: &str, root: &str) -> bool {
    let (p, r) = (pathkey::canon(path), pathkey::canon(root));
    !r.is_empty() && (p == r || pathkey::is_under(path, root))
}

/// The root a path is in, by the longest root that holds it: an Overflow folder is never also "the library", and a root nested in another (a
/// misconfiguration the settings refuse) would still answer with the inner one. None for a path in no root (a collection added by hand elsewhere).
pub fn root_of_in(settings: &Settings, path: &str) -> Option<RootRef> {
    let mut best: Option<(usize, RootRef)> = None;
    let mut consider = |r: RootRef| {
        if is_in(path, &r.path) {
            let len = pathkey::canon(&r.path).len();
            if best.as_ref().is_none_or(|(l, _)| len > *l) {
                best = Some((len, r));
            }
        }
    };
    if !settings.library_root.trim().is_empty() {
        consider(RootRef { kind: RootKind::Library, path: settings.library_root.trim().to_string(), name: "Library".into() });
    }
    for o in &settings.overflow {
        if !o.path.trim().is_empty() {
            consider(RootRef { kind: RootKind::Overflow, path: o.path.trim().to_string(), name: if o.name.trim().is_empty() { "Overflow".into() } else { o.name.trim().to_string() } });
        }
    }
    best.map(|(_, r)| r)
}

/// Every root the settings name: the library first, then each Overflow place.
pub fn roots_in(settings: &Settings) -> Vec<RootRef> {
    let mut out = Vec::new();
    if !settings.library_root.trim().is_empty() {
        out.push(RootRef { kind: RootKind::Library, path: settings.library_root.trim().to_string(), name: "Library".into() });
    }
    for o in &settings.overflow {
        if !o.path.trim().is_empty() {
            out.push(RootRef { kind: RootKind::Overflow, path: o.path.trim().to_string(), name: if o.name.trim().is_empty() { "Overflow".into() } else { o.name.trim().to_string() } });
        }
    }
    out
}

/// Is this path in an Overflow root?
pub fn is_overflow_in(settings: &Settings, path: &str) -> bool {
    root_of_in(settings, path).is_some_and(|r| r.kind == RootKind::Overflow)
}

/// The refusal for a write that would put a file in an Overflow photo's folder (move to a new collection, HDR merge): the message says what it
/// would write to. `Ok` for a path in the library or in no root.
pub fn refuse_overflow_write(settings: &Settings, path: &str) -> Result<(), String> {
    match root_of_in(settings, path) {
        Some(r) if r.kind == RootKind::Overflow => {
            let drive: String = pathkey::display(&r.path).chars().take(2).collect();
            Err(format!("Overflow photos are read in place; this would write to {drive}"))
        }
        _ => Ok(()),
    }
}

/// What the walk of an Overflow root skips and marks (#870).
#[derive(Clone, Debug, Default)]
pub struct WalkRules {
    /// Folders the walk does not enter, as canonical keys (a folder and everything below it).
    pub exclude: Vec<String>,
    /// Folders whose collections, and the collections below them, are registered Sensitive as the walk finds them (canonical keys).
    pub sensitive: Vec<String>,
}

impl WalkRules {
    pub fn excludes(&self, dir: &Path) -> bool {
        let k = pathkey::canon(&pathkey::from_path(dir));
        self.exclude.iter().any(|e| &k == e)
    }

    pub fn is_sensitive(&self, canon_dir: &str) -> bool {
        let k = pathkey::canon(canon_dir);
        self.sensitive.iter().any(|s| &k == s || k.starts_with(&format!("{}/", s.trim_end_matches('/'))))
    }
}

/// The rules for walking one Overflow root: its own excludes, plus every top-level year folder (four digits) that the library root ALSO has, which
/// is an E/M duplicate to skip ("any year folder that E also has"). Reads one folder listing of the root; call it at walk time, never at load.
pub fn walk_rules_for(settings: &Settings, o: &OverflowRoot) -> WalkRules {
    let mut exclude: Vec<String> = o.exclude.iter().filter(|e| !e.trim().is_empty()).map(|e| pathkey::canon(e)).collect();
    if !settings.library_root.trim().is_empty() {
        if let Ok(rd) = std::fs::read_dir(o.path.trim()) {
            for e in rd.filter_map(|e| e.ok()) {
                let name = e.file_name().to_string_lossy().into_owned();
                let is_year = name.len() == 4 && name.chars().all(|c| c.is_ascii_digit());
                if is_year && e.file_type().is_ok_and(|t| t.is_dir()) && Path::new(settings.library_root.trim()).join(&name).is_dir() {
                    exclude.push(pathkey::canon(&pathkey::from_path(&e.path())));
                }
            }
        }
    }
    exclude.sort();
    exclude.dedup();
    WalkRules { exclude, sensitive: o.sensitive.iter().filter(|s| !s.trim().is_empty()).map(|s| pathkey::canon(s)).collect() }
}

impl Catalog {
    /// The root a path is in, by the settings now in force.
    pub fn root_of(&self, path: &str) -> Option<RootRef> {
        root_of_in(&self.settings(), path)
    }

    /// Is this path in a read-in-place root?
    pub fn is_overflow(&self, path: &str) -> bool {
        is_overflow_in(&self.settings(), path)
    }
}

/// A drive-letter path (`M:\media`, `M:/media`) or a share (`\\host\share`).
fn is_full_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) || p.starts_with("\\\\") || p.starts_with("//")
}

/// What a settings change to the Overflow list is refused for (validation in the settings write): a path that overlaps the library root or
/// another Overflow place (a photo would belong to two roots), a relative path, or an exclude or sensitive folder outside its own root. An
/// Overflow folder that is not there (an unplugged drive) is NOT refused: it is saved, and reads as offline.
pub fn validate_overflow(s: &Settings) -> Result<(), String> {
    let mut seen: Vec<(String, String)> = Vec::new();
    for (i, o) in s.overflow.iter().enumerate() {
        let p = o.path.trim();
        if p.is_empty() {
            return Err(format!("overflow: place {} has no folder", i + 1));
        }
        if !is_full_path(p) {
            return Err(format!("overflow: {p} is not a full path (like M:\\media)"));
        }
        let key = pathkey::canon(p);
        if !s.library_root.trim().is_empty() && (is_in(p, &s.library_root) || is_in(&s.library_root, p)) {
            return Err(format!("overflow: {p} and the library folder overlap: a photo can be in only one"));
        }
        for (other, _) in &seen {
            if is_in(p, other) || is_in(other, p) {
                return Err(format!("overflow: {p} overlaps another overflow folder"));
            }
        }
        for (what, list) in [("exclude", &o.exclude), ("sensitive", &o.sensitive)] {
            for f in list.iter().filter(|f| !f.trim().is_empty()) {
                if !is_in(f, p) || pathkey::canon(f) == key {
                    return Err(format!("overflow: {what} folder {f} is not below {p}"));
                }
            }
        }
        seen.push((key, o.name.clone()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(lib: &str, overflow: &[(&str, &[&str], &[&str])]) -> Settings {
        Settings {
            library_root: lib.into(),
            overflow: overflow
                .iter()
                .map(|(p, ex, se)| OverflowRoot { path: (*p).into(), name: "Overflow".into(), exclude: ex.iter().map(|s| s.to_string()).collect(), sensitive: se.iter().map(|s| s.to_string()).collect() })
                .collect(),
            ..Settings::default()
        }
    }

    #[test]
    fn a_path_belongs_to_the_root_that_holds_it_and_only_to_a_whole_folder_of_it() {
        let s = settings("E:/Photography", &[("M:/media", &[], &[])]);
        assert_eq!(root_of_in(&s, "E:/Photography/2026/a.cr3").unwrap().kind, RootKind::Library);
        assert_eq!(root_of_in(&s, "e:/photography").unwrap().kind, RootKind::Library, "the root itself, whatever the case");
        assert_eq!(root_of_in(&s, "M:\\media\\1999\\Trip\\b.cr3").unwrap().kind, RootKind::Overflow);
        assert_eq!(root_of_in(&s, "M:/media").unwrap().name, "Overflow");
        assert!(root_of_in(&s, "M:/media2/c.cr3").is_none(), "a sibling that starts the same is not inside");
        assert!(root_of_in(&s, "D:/elsewhere/d.cr3").is_none());
        assert!(is_overflow_in(&s, "m:/MEDIA/x") && !is_overflow_in(&s, "E:/Photography/x"));
    }

    #[test]
    fn with_no_library_root_or_no_overflow_everything_still_answers() {
        assert!(root_of_in(&Settings::default(), "E:/a/b.cr3").is_none());
        let s = settings("", &[("M:/media", &[], &[])]);
        assert!(is_overflow_in(&s, "M:/media/x.cr3") && root_of_in(&s, "E:/x.cr3").is_none());
        assert_eq!(roots_in(&s).len(), 1);
    }

    #[test]
    fn a_write_into_an_overflow_folder_is_refused_in_plain_words_and_the_library_is_not() {
        let s = settings("E:/Photography", &[("M:/media", &[], &[])]);
        assert_eq!(refuse_overflow_write(&s, "M:/media/1999/Trip").unwrap_err(), "Overflow photos are read in place; this would write to M:");
        assert!(refuse_overflow_write(&s, "E:/Photography/2026/x").is_ok());
        assert!(refuse_overflow_write(&s, "D:/elsewhere").is_ok(), "a collection in no root is the user's own business");
    }

    #[test]
    fn the_walk_rules_skip_the_excluded_folders_and_the_years_the_library_has_and_mark_the_sensitive_ones() {
        let base = std::env::temp_dir().join(format!("sl-overflow-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (lib, m) = (base.join("E"), base.join("M").join("media"));
        for d in [lib.join("2025"), lib.join("2026"), m.join("2024"), m.join("2025"), m.join("2026"), m.join("Nudes Etc"), m.join("1999")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let o = OverflowRoot { path: m.to_string_lossy().into_owned(), name: "Overflow".into(), exclude: vec![m.join("2026").to_string_lossy().into_owned()], sensitive: vec![m.join("Nudes Etc").to_string_lossy().into_owned()] };
        let s = Settings { library_root: lib.to_string_lossy().into_owned(), overflow: vec![o.clone()], ..Settings::default() };
        let rules = walk_rules_for(&s, &o);
        assert!(rules.excludes(&m.join("2026")), "the named exclude");
        assert!(rules.excludes(&m.join("2025")), "a year the library has too: an E/M duplicate");
        assert!(!rules.excludes(&m.join("2024")) && !rules.excludes(&m.join("1999")) && !rules.excludes(&m.join("Nudes Etc")), "what only M has is walked");
        let nudes = pathkey::canon(&pathkey::from_path(&m.join("Nudes Etc")));
        assert!(rules.is_sensitive(&nudes) && rules.is_sensitive(&format!("{nudes}/sub/deeper")), "itself and everything under it");
        assert!(!rules.is_sensitive(&pathkey::canon(&pathkey::from_path(&m.join("1999")))) && !rules.is_sensitive(&format!("{nudes}2")), "not a sibling that starts the same");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_settings_refuse_overlapping_or_misplaced_overflow_but_not_a_drive_that_is_not_there() {
        let ok = settings("E:/Photography", &[("M:/media", &["M:/media/2026"], &["M:/media/Nudes Etc"])]);
        assert!(validate_overflow(&ok).is_ok(), "an unplugged drive is saved, not refused");
        assert!(validate_overflow(&settings("E:/Photography", &[("E:/Photography/overflow", &[], &[])])).unwrap_err().contains("overlap"));
        assert!(validate_overflow(&settings("E:/Photography/x", &[("E:/Photography", &[], &[])])).unwrap_err().contains("overlap"));
        assert!(validate_overflow(&settings("E:/P", &[("M:/a", &[], &[]), ("M:/a/b", &[], &[])])).unwrap_err().contains("another overflow"));
        assert!(validate_overflow(&settings("E:/P", &[("M:/media", &["D:/other"], &[])])).unwrap_err().contains("not below"));
        assert!(validate_overflow(&settings("E:/P", &[("media", &[], &[])])).unwrap_err().contains("full path"));
        assert!(validate_overflow(&settings("E:/P", &[("", &[], &[])])).unwrap_err().contains("no folder"));
    }
}
