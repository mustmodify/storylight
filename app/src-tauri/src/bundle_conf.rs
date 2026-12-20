//! The installer's contract (#1086), checked statically: nothing here builds, downloads or launches anything.
//!
//! The per-user installer is Tauri's NSIS bundle, switched on by a SEPARATE config (`tauri.bundle.conf.json`, merged over `tauri.conf.json` only by the build
//! script's `bundle` target), so an ordinary build never asks for the bundle's resources. These tests hold what the two files and the bundle's contents must be:
//! per-user (no admin), one version, exactly the exe and `DirectML.dll` and the icon, no model, no lensfun data, no photo, no catalog.

#![cfg(test)]

use serde_json::Value;

const BASE: &str = include_str!("../tauri.conf.json");
const BUNDLE: &str = include_str!("../tauri.bundle.conf.json");

/// What a file list (the bundler's staging folder, or a listing of the setup exe) must and must not hold. Returns what is wrong, empty when it is right.
pub(crate) fn check_listing(files: &[String]) -> Vec<String> {
    let mut bad = Vec::new();
    let lower: Vec<String> = files.iter().map(|f| storylight_ingest::pathkey::slashes(f).to_ascii_lowercase()).collect();
    for need in ["storylight.exe", "directml.dll"] {
        if !lower.iter().any(|f| storylight_ingest::pathkey::file_name(f) == need) {
            bad.push(format!("missing {need}"));
        }
    }
    for f in &lower {
        let name = storylight_ingest::pathkey::file_name(f);
        let ext = name.rsplit('.').next().unwrap_or("");
        let model = matches!(ext, "onnx" | "ort" | "pt" | "safetensors" | "gguf") || f.contains("/models/");
        let lensfun = f.contains("lensfun");
        let photo = matches!(ext, "cr2" | "cr3" | "dng" | "nef" | "arw" | "raf" | "orf" | "rw2" | "jpg" | "jpeg" | "heic" | "tif" | "tiff" | "xmp");
        let user_data = matches!(ext, "slcat" | "db" | "sqlite" | "slcat-wal" | "slcat-shm") || f.contains("catalog-backups");
        if model {
            bad.push(format!("a model is in the installer: {f}"));
        }
        if lensfun {
            bad.push(format!("lensfun data is in the installer: {f}"));
        }
        if photo {
            bad.push(format!("a photo is in the installer: {f}"));
        }
        if user_data {
            bad.push(format!("user data is in the installer: {f}"));
        }
    }
    bad
}

fn json(s: &str) -> Value {
    serde_json::from_str(s).expect("valid json")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1086: an installer's file list holds the exe and DirectML.dll and no model, lensfun data, photo or user data.
    #[test]
    fn the_listing_check_wants_the_exe_and_directml_and_refuses_models_photos_and_user_data() {
        let ok: Vec<String> = ["Storylight.exe", "DirectML.dll", "icon.ico", "uninstall.exe"].iter().map(|s| s.to_string()).collect();
        assert!(check_listing(&ok).is_empty(), "{:?}", check_listing(&ok));
        let without = vec!["storylight.exe".to_string()];
        assert_eq!(check_listing(&without), ["missing directml.dll"]);
        for bad in ["models/clip.onnx", "lensfun/db/canon.xml", "x/IMG_0001.CR3", "catalog.slcat", "a/catalog-backups/c.slcat", "w.safetensors"] {
            let mut list = ok.clone();
            list.push(bad.to_string());
            assert!(!check_listing(&list).is_empty(), "{bad} was let through");
        }
    }

    /// #1086: the installer is per-user (no admin), NSIS only, and carries exactly DirectML.dll beside the exe.
    #[test]
    fn the_bundle_config_is_a_per_user_nsis_installer_with_only_directml_beside_the_exe() {
        let b = json(BUNDLE);
        let bundle = &b["bundle"];
        assert_eq!(bundle["active"], true);
        assert_eq!(bundle["targets"], serde_json::json!(["nsis"]), "NSIS only: MSI installs per machine");
        assert_eq!(bundle["windows"]["nsis"]["installMode"], "currentUser", "per user: no admin, %LOCALAPPDATA%\\Programs");
        let res = bundle["resources"].as_object().expect("resources is a map from source to destination");
        let dests: Vec<&str> = res.values().filter_map(Value::as_str).collect();
        assert_eq!(dests, ["DirectML.dll"], "the one runtime file the exe loads beside it (#175): no model, no lensfun, nothing else");
        for src in res.keys() {
            assert!(src.ends_with("DirectML.dll") && !src.to_ascii_lowercase().contains("model") && !src.to_ascii_lowercase().contains("lensfun"), "{src}");
        }
        let icons: Vec<&str> = bundle["icon"].as_array().expect("icons").iter().filter_map(Value::as_str).collect();
        assert!(!icons.is_empty() && icons.iter().all(|i| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(i).exists()), "{icons:?}");
    }

    /// #1086: an ordinary build is untouched (the base config keeps the bundle off), the product name and identifier are not overridden, and the installer
    /// and the exe carry one version: the package's.
    #[test]
    fn the_base_config_keeps_the_bundle_off_and_one_version_everywhere() {
        let base = json(BASE);
        assert_eq!(base["bundle"]["active"], false, "only the bundle target switches it on (the merge config)");
        assert_eq!(base["version"], env!("CARGO_PKG_VERSION"), "tauri.conf.json's version is the package's: the exe's and the installer's");
        let b = json(BUNDLE);
        assert!(b.get("version").is_none() && b.get("productName").is_none() && b.get("identifier").is_none(), "the merge config adds the bundle only; the identity stays in one file");
    }

    /// #1086 (run after the bundle target has built one: `-- --ignored`): the real staging folder and the generated installer script.
    #[test]
    #[ignore = "needs a built bundle (build.ps1 bundle); checks what it made"]
    fn a_built_bundle_holds_the_exe_and_directml_and_nothing_it_must_not_and_installs_per_user() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/bundle/nsis");
        let mut files = Vec::new();
        let mut script = String::new();
        fn walk(dir: &std::path::Path, out: &mut Vec<String>, nsi: &mut String) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out, nsi);
                } else {
                    if p.extension().is_some_and(|x| x == "nsi") {
                        nsi.push_str(&std::fs::read_to_string(&p).unwrap_or_default());
                    } else if !p.extension().is_some_and(|x| x == "exe") || p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("storylight.exe")) {
                        out.push(p.to_string_lossy().into_owned());
                    }
                }
            }
        }
        walk(&root, &mut files, &mut script);
        assert!(!files.is_empty() && !script.is_empty(), "no bundle under {}: run the bundle target first", root.display());
        assert!(check_listing(&files).is_empty(), "{:?}", check_listing(&files));
        assert!(script.contains("RequestExecutionLevel user"), "the installer must not ask for admin");
        assert!(!script.contains("HKLM") || script.contains("!define INSTALLMODE_CURRENTUSER") || !script.contains("WriteRegStr HKLM"), "no machine-wide registry writes");
    }
}
