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
    /// The folder, as saved (`D:\photos`): what a holding folder or a message is built from.
    pub path: String,
    /// What the Library calls it ("Library" for the library root).
    pub name: String,
}

fn is_in(path: &str, root: &str) -> bool {
    let (p, r) = (pathkey::canon(path), pathkey::canon(root));
    !r.is_empty() && (p == r || pathkey::is_under(path, root))
}

/// The roots the settings name, the folder imports go into first: `library_root`, then the other writable folders, then each Read-only (read-in-place) one, each named by its folder's name (#896; before the
/// list the place was "Library" and "Overflow"; a name a place was given is kept). Always from those two fields, so code that edits them is not out of step.
fn listed(settings: &Settings) -> Vec<RootRef> {
    let mut out = Vec::new();
    if !settings.library_root.trim().is_empty() {
        out.push(RootRef { kind: RootKind::Library, path: settings.library_root.trim().to_string(), name: pathkey::display_name(settings.library_root.trim()) });
    }
    for (o, kind) in settings.library_more.iter().map(|o| (o, RootKind::Library)).chain(settings.overflow.iter().map(|o| (o, RootKind::Overflow))) {
        if !o.path.trim().is_empty() {
            let n = o.name.trim();
            let name = if n.is_empty() || n == "Overflow" { pathkey::display_name(o.path.trim()) } else { n.to_string() };
            out.push(RootRef { kind, path: o.path.trim().to_string(), name });
        }
    }
    out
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
    for r in listed(settings) {
        consider(r);
    }
    best.map(|(_, r)| r)
}

/// Every folder the settings list: the writable one first, then each read-in-place one.
pub fn roots_in(settings: &Settings) -> Vec<RootRef> {
    listed(settings)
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
            Err(format!("Photos in {} are read in place; this would write to {drive}", r.name))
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
        self.sensitive.iter().any(|s| &k == s || k.starts_with(&format!("{}/", pathkey::trim_trailing(s))))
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

/// The rules for Synchronize of the folder imports go into (#898): its own excludes and Sensitive folders, kept with it as `library_exclude` and
/// `library_sensitive`. No duplicate-year rule: this is the folder the other folders are measured against.
pub fn library_walk_rules(settings: &Settings) -> WalkRules {
    WalkRules {
        exclude: settings.library_exclude.iter().filter(|e| !e.trim().is_empty()).map(|e| pathkey::canon(e)).collect(),
        sensitive: settings.library_sensitive.iter().filter(|e| !e.trim().is_empty()).map(|e| pathkey::canon(e)).collect(),
    }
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

/// A drive-letter path (`D:\photos`, `D:/photos`) or a share (`\\host\share`).
fn is_full_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) || p.starts_with("\\\\") || p.starts_with("//")
}

/// What a change to the list of folders is refused for (#896, validation in the settings write): a folder with no path, a path that is not a full path,
/// two folders that overlap (a photo would be in two), an exclude or sensitive folder outside its own folder, and an import destination that is not
/// inside one of the listed folders. A folder that is not there (an unplugged drive) is NOT refused: it is saved, and reads as offline.
pub fn validate_folders(s: &Settings) -> Result<(), String> {
    // the screen's list (or, before it, the library root and the read-in-place places) is the list
    let n = s.clone().from_folder_list();
    let list = n.folders.clone().unwrap_or_default();
    let raw_empty = s.folders.as_ref().is_some_and(|l| l.iter().any(|f| f.path.trim().is_empty()));
    if raw_empty {
        let at = s.folders.as_ref().map_or(0, |l| l.iter().position(|f| f.path.trim().is_empty()).unwrap_or(0));
        return Err(format!("folders: folder {} has no path", at + 1));
    }
    let mut seen: Vec<String> = Vec::new();
    for f in &list {
        let p = f.path.trim();
        if !is_full_path(p) {
            return Err(format!("folders: {p} is not a full path (like D:/photos)"));
        }
        let key = pathkey::canon(p);
        for other in &seen {
            if is_in(p, other) || is_in(other, p) {
                return Err(format!("folders: {p} and {} overlap: a photo can be in only one folder", pathkey::display(other)));
            }
        }
        for (what, l) in [("exclude", &f.exclude), ("sensitive", &f.sensitive)] {
            for x in l.iter().filter(|x| !x.trim().is_empty()) {
                if !is_in(x, p) || pathkey::canon(x) == key {
                    return Err(format!("folders: {what} folder {x} is not below {p}"));
                }
            }
        }
        seen.push(key);
    }
    // the destination as sent: `from_folder_list` has put it inside the library root, so only the original says it was elsewhere
    let dest = s.import_destination.trim();
    // only the screen's own list says where imports go; a caller editing the library root has normalizing put the destination inside it
    if s.folders.is_some() && !list.is_empty() && !dest.is_empty() {
        let raw: Vec<&storylight_ingest::OverflowRoot> = s.folders.as_ref().map_or_else(|| list.iter().collect(), |l| l.iter().collect());
        let holder = raw.iter().find(|f| is_full_path(dest) && is_in(dest, &f.path));
        match holder {
            None => return Err(format!("import_destination: the import folder {dest} is not inside one of the listed folders")),
            Some(f) if f.read_only => return Err(format!("import_destination: {dest} is in a Read-only folder; imports cannot go there")),
            _ => {}
        }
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
                .map(|(p, ex, se)| OverflowRoot { path: (*p).into(), name: "Overflow".into(), read_only: true, exclude: ex.iter().map(|s| s.to_string()).collect(), sensitive: se.iter().map(|s| s.to_string()).collect() })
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
        assert_eq!(root_of_in(&s, "M:/media").unwrap().name, "media", "named by its folder (#896)");
        assert_eq!(root_of_in(&s, "E:/Photography").unwrap().name, "Photography");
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
        assert_eq!(refuse_overflow_write(&s, "M:/media/1999/Trip").unwrap_err(), "Photos in media are read in place; this would write to M:");
        assert!(refuse_overflow_write(&s, "E:/Photography/2026/x").is_ok());
        assert!(refuse_overflow_write(&s, "D:/elsewhere").is_ok(), "a collection in no root is the user's own business");
    }

    #[test]
    fn the_walk_rules_skip_the_excluded_folders_and_the_years_the_library_has_and_mark_the_sensitive_ones() {
        let base = std::env::temp_dir().join(format!("sl-overflow-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (lib, m) = (base.join("E"), base.join("M").join("media"));
        for d in [lib.join("2025"), lib.join("2026"), m.join("2024"), m.join("2025"), m.join("2026"), m.join("Private"), m.join("1999")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let o = OverflowRoot { path: m.to_string_lossy().into_owned(), name: "Overflow".into(), read_only: true, exclude: vec![m.join("2026").to_string_lossy().into_owned()], sensitive: vec![m.join("Private").to_string_lossy().into_owned()] };
        let s = Settings { library_root: lib.to_string_lossy().into_owned(), overflow: vec![o.clone()], ..Settings::default() };
        let rules = walk_rules_for(&s, &o);
        assert!(rules.excludes(&m.join("2026")), "the named exclude");
        assert!(rules.excludes(&m.join("2025")), "a year the library has too: an E/M duplicate");
        assert!(!rules.excludes(&m.join("2024")) && !rules.excludes(&m.join("1999")) && !rules.excludes(&m.join("Private")), "what only M has is walked");
        let hidden_dir = pathkey::canon(&pathkey::from_path(&m.join("Private")));
        assert!(rules.is_sensitive(&hidden_dir) && rules.is_sensitive(&format!("{hidden_dir}/sub/deeper")), "itself and everything under it");
        assert!(!rules.is_sensitive(&pathkey::canon(&pathkey::from_path(&m.join("1999")))) && !rules.is_sensitive(&format!("{hidden_dir}2")), "not a sibling that starts the same");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_settings_refuse_overlapping_or_misplaced_folders_but_not_a_drive_that_is_not_there() {
        let ok = settings("E:/Photography", &[("M:/media", &["M:/media/2026"], &["M:/media/Private"])]);
        assert!(validate_folders(&ok).is_ok(), "an unplugged drive is saved, not refused");
        assert!(validate_folders(&settings("E:/Photography", &[("E:/Photography/overflow", &[], &[])])).unwrap_err().contains("overlap"));
        assert!(validate_folders(&settings("E:/Photography/x", &[("E:/Photography", &[], &[])])).unwrap_err().contains("overlap"));
        assert!(validate_folders(&settings("E:/P", &[("M:/a", &[], &[]), ("M:/a/b", &[], &[])])).unwrap_err().contains("overlap"));
        assert!(validate_folders(&settings("E:/P", &[("M:/media", &["D:/other"], &[])])).unwrap_err().contains("not below"));
        assert!(validate_folders(&settings("E:/P", &[("media", &[], &[])])).unwrap_err().contains("full path"));
        assert!(validate_folders(&settings("E:/P", &[("", &[], &[])])).is_ok(), "an empty old overflow entry is dropped by the migration, as it always was");
    }

    /// #896: the import folder cannot be in a Read-only folder.
    #[test]
    fn the_import_folder_cannot_be_in_a_read_only_folder() {
        let f = |p: &str, ro: bool| OverflowRoot { path: p.into(), read_only: ro, ..OverflowRoot::default() };
        let list = |fs: Vec<OverflowRoot>, dest: &str| Settings { folders: Some(fs), import_destination: dest.into(), ..Settings::default() };
        assert!(validate_folders(&list(vec![f("E:/Photography", false), f("M:/media", false)], "M:/media/Imports")).is_ok(), "a writable folder on another drive holds imports");
        let e = validate_folders(&list(vec![f("E:/Photography", false), f("M:/media", true)], "M:/media/Imports")).unwrap_err();
        assert!(e.starts_with("import_destination:") && e.contains("Read-only"), "{e}");
        assert!(validate_folders(&list(vec![f("E:/Photography", false), f("M:/media", true)], "E:/Photography")).is_ok(), "the other folder being read-only is no harm");
    }

    /// #896: the list itself: an empty path is refused, and the import folder has to be inside a listed folder.
    #[test]
    fn the_folder_list_is_validated_and_the_import_folder_must_be_inside_a_listed_folder() {
        let folder = |p: &str| OverflowRoot { path: p.into(), ..OverflowRoot::default() };
        let list = |fs: Vec<OverflowRoot>, dest: &str| Settings { folders: Some(fs), import_destination: dest.into(), ..Settings::default() };
        assert!(validate_folders(&list(vec![folder("E:/Photography"), folder("M:/media")], "E:/Photography/Imports")).is_ok(), "a folder under a listed one");
        assert!(validate_folders(&list(vec![folder("E:/Photography"), folder("M:/media")], "M:/media")).is_ok(), "the listed folder itself, on another drive");
        assert!(validate_folders(&list(vec![folder("E:/Photography")], "D:/elsewhere")).unwrap_err().contains("import folder"), "outside every listed folder");
        assert!(validate_folders(&list(vec![folder("E:/Photography"), folder("")], "")).unwrap_err().contains("no path"));
        assert!(validate_folders(&list(vec![folder("E:/Photography"), folder("e:/photography/2026")], "")).unwrap_err().contains("overlap"), "a folder inside another, whatever the spelling");
        assert!(validate_folders(&list(vec![], "")).is_ok(), "no folders is a library not set up yet, not an error");
    }
}
