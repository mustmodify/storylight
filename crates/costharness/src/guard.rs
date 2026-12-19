//! The one rule that keeps the harness off JW's real data (#980, AGENTS.md hard rules): it refuses to start if any folder it will WRITE to
//! (its output, its scratch, the cache and catalog it makes) is, is under, or holds the real Storylight folders in AppData (the real
//! catalog lives in one). Paths are RESOLVED first: our shells see a part-redirected AppData, so a name that looks harmless can land there.

use std::path::{Component, Path, PathBuf};

/// The real folders: `Storylight` under the roaming and the local AppData, both as the environment names them and as the user's profile
/// does (the two differ in a redirected shell).
pub fn real_roots() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for var in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(b) = std::env::var_os(var) {
            v.push(PathBuf::from(b).join("Storylight"));
        }
    }
    if let Some(p) = std::env::var_os("USERPROFILE") {
        let p = PathBuf::from(p).join("AppData");
        v.push(p.join("Roaming").join("Storylight"));
        v.push(p.join("Local").join("Storylight"));
    }
    v
}

/// `p` as a comparable list of lowercase components: made absolute, `.` and `..` folded, the deepest part that exists resolved through
/// links, the `\\?\` prefix dropped.
pub fn resolved(p: &Path) -> Vec<String> {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    // fold . and .. by name first (a path that does not exist cannot be canonicalised)
    let mut folded = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                folded.pop();
            }
            other => folded.push(other.as_os_str()),
        }
    }
    // then the longest part that exists is resolved through links and junctions, and the rest is appended
    let mut existing = folded.clone();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let canon = loop {
        if let Ok(c) = existing.canonicalize() {
            break c;
        }
        match (existing.file_name().map(|n| n.to_os_string()), existing.parent().map(Path::to_path_buf)) {
            (Some(n), Some(parent)) => {
                rest.push(n);
                existing = parent;
            }
            _ => break folded.clone(),
        }
    };
    let mut full = canon;
    for n in rest.into_iter().rev() {
        full.push(n);
    }
    let mut out = Vec::new();
    for c in full.components() {
        match c {
            Component::Prefix(p) => {
                use std::path::Prefix::*;
                out.push(match p.kind() {
                    Disk(d) | VerbatimDisk(d) => format!("{}:", (d as char).to_ascii_lowercase()),
                    _ => p.as_os_str().to_string_lossy().to_lowercase(),
                });
            }
            Component::Normal(s) => out.push(s.to_string_lossy().to_lowercase()),
            _ => {}
        }
    }
    out
}

/// Err(why) if any of `paths` is, is under, or contains one of `roots`.
pub fn check_writable(paths: &[&Path], roots: &[PathBuf]) -> Result<(), String> {
    let roots: Vec<(&PathBuf, Vec<String>)> = roots.iter().map(|r| (r, resolved(r))).collect();
    for p in paths {
        let rp = resolved(p);
        for (root, rr) in &roots {
            if rp.starts_with(rr) || rr.starts_with(&rp) {
                return Err(format!(
                    "refusing to write to {}: it is, is under, or holds the real Storylight folder {} (the catalog and caches live there)",
                    p.display(),
                    root.display()
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> Vec<PathBuf> {
        vec![PathBuf::from(r"C:\Users\alex\AppData\Roaming\Storylight")]
    }

    #[test]
    fn a_folder_under_the_real_one_is_refused() {
        let p = PathBuf::from(r"C:\Users\alex\AppData\Roaming\Storylight\cache\x");
        let e = check_writable(&[p.as_path()], &root()).unwrap_err();
        assert!(e.contains("Storylight"), "{e}");
    }

    #[test]
    fn the_real_folder_itself_and_a_parent_that_holds_it_are_refused() {
        for p in [r"C:\Users\alex\AppData\Roaming\Storylight", r"C:\Users\alex\AppData\Roaming", r"C:\Users\alex"] {
            assert!(check_writable(&[Path::new(p)], &root()).is_err(), "{p}");
        }
    }

    #[test]
    fn case_and_dot_dot_do_not_get_past_it() {
        assert!(check_writable(&[Path::new(r"c:\users\ALEX\appdata\roaming\STORYLIGHT\x")], &root()).is_err());
        assert!(check_writable(&[Path::new(r"C:\Users\alex\Documents\..\AppData\Roaming\Storylight\y")], &root()).is_err());
        assert!(check_writable(&[Path::new(r"\\?\C:\Users\alex\AppData\Roaming\Storylight\z")], &root()).is_err());
    }

    #[test]
    fn a_sibling_with_the_same_start_is_not_the_folder() {
        assert!(check_writable(&[Path::new(r"C:\Users\alex\AppData\Roaming\StorylightOld\x")], &root()).is_ok());
        assert!(check_writable(&[Path::new(r"E:\research\980\2026-12-11")], &root()).is_ok());
    }

    #[test]
    fn every_path_is_checked_and_the_bad_one_is_named() {
        let good = Path::new(r"E:\research\980");
        let bad = Path::new(r"C:\Users\alex\AppData\Roaming\Storylight\catalog");
        let e = check_writable(&[good, bad], &root()).unwrap_err();
        assert!(e.contains("catalog"), "{e}");
    }

    #[test]
    fn a_relative_path_is_made_absolute_first() {
        let cwd = std::env::current_dir().unwrap();
        let roots = vec![cwd.join("inner")];
        assert!(check_writable(&[Path::new("inner/x")], &roots).is_err());
        assert!(check_writable(&[Path::new("other/x")], &roots).is_ok());
    }

    #[test]
    fn the_real_roots_include_the_profile_form_even_when_the_environment_is_redirected() {
        let r = real_roots();
        if std::env::var_os("USERPROFILE").is_some() {
            assert!(r.iter().any(|p| p.ends_with(r"AppData\Roaming\Storylight")));
            assert!(r.iter().any(|p| p.ends_with(r"AppData\Local\Storylight")));
        }
    }
}
