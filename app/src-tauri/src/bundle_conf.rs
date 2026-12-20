//! The installer's contract (#1086), checked statically: nothing here builds, downloads or launches anything.
//!
//! The per-user installer is Tauri's NSIS bundle, switched on by a SEPARATE config (`tauri.bundle.conf.json`, merged over `tauri.conf.json` only by the build
//! script's `bundle` target), so an ordinary build never asks for the bundle's resources.
//! `bundle` builds the app only: build the relay first (the build script, `build --release -p storylight-mcp`), or the bundler stops on the missing file.
//! These tests hold what the two files and the bundle's contents must be:
//! per-user (no admin), one version, exactly the exe, `DirectML.dll`, the MCP relay, the three licence notices and the icon; no model, no lensfun
//! data, no photo, no catalog.

#![cfg(test)]

use serde_json::Value;

const BASE: &str = include_str!("../tauri.conf.json");
const BUNDLE: &str = include_str!("../tauri.bundle.conf.json");

/// What the installer puts beside the exe: the runtime library it loads, the relay "Set up Storylight for Claude Code" registers there, and the notices
/// that travel with the binaries.
const BESIDE_EXE: [&str; 5] = ["DirectML.dll", "storylight-mcp.exe", "LICENSE", "NOTICE", "THIRD-PARTY.md"];

/// What a file list (the bundler's staging folder, or a listing of the setup exe) must and must not hold. Returns what is wrong, empty when it is right.
pub(crate) fn check_listing(files: &[String]) -> Vec<String> {
    let mut bad = Vec::new();
    let lower: Vec<String> = files.iter().map(|f| storylight_ingest::pathkey::slashes(f).to_ascii_lowercase()).collect();
    for need in std::iter::once("storylight.exe").chain(BESIDE_EXE).map(str::to_ascii_lowercase) {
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

    /// #1086: an installer's file list holds the exe and what goes beside it and no model, lensfun data, photo or user data.
    #[test]
    fn the_listing_check_wants_every_shipped_file_and_refuses_models_photos_and_user_data() {
        let ok: Vec<String> = ["Storylight.exe", "icon.ico", "uninstall.exe"].iter().chain(BESIDE_EXE.iter()).map(|s| s.to_string()).collect();
        assert!(check_listing(&ok).is_empty(), "{:?}", check_listing(&ok));
        let without = vec!["storylight.exe".to_string()];
        assert_eq!(check_listing(&without), ["missing directml.dll", "missing storylight-mcp.exe", "missing license", "missing notice", "missing third-party.md"]);
        for bad in ["models/clip.onnx", "lensfun/db/canon.xml", "x/IMG_0001.CR3", "catalog.slcat", "a/catalog-backups/c.slcat", "w.safetensors"] {
            let mut list = ok.clone();
            list.push(bad.to_string());
            assert!(!check_listing(&list).is_empty(), "{bad} was let through");
        }
    }

    /// #1086: the installer is per-user (no admin), NSIS only, and carries exactly the files of `BESIDE_EXE` beside the exe.
    #[test]
    fn the_bundle_config_is_a_per_user_nsis_installer_with_exactly_the_named_files_beside_the_exe() {
        let b = json(BUNDLE);
        let bundle = &b["bundle"];
        assert_eq!(bundle["active"], true);
        assert_eq!(bundle["targets"], serde_json::json!(["nsis"]), "NSIS only: MSI installs per machine");
        assert_eq!(bundle["windows"]["nsis"]["installMode"], "currentUser", "per user: no admin, %LOCALAPPDATA%\\Programs");
        let res = bundle["resources"].as_object().expect("resources is a map from source to destination");
        let mut dests: Vec<&str> = res.values().filter_map(Value::as_str).collect();
        dests.sort_unstable();
        let mut want = BESIDE_EXE.to_vec();
        want.sort_unstable();
        assert_eq!(dests, want, "no model, no lensfun, nothing else");
        for (src, dest) in res {
            assert_eq!(Some(storylight_ingest::pathkey::file_name(src)), dest.as_str(), "each file keeps its name");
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

    /// #1086 (run after the bundle target has built one: `-- --ignored`): what the generated installer script really installs.
    #[test]
    #[ignore = "needs a built bundle (build.ps1 bundle); checks what it made"]
    fn a_built_bundle_installs_every_shipped_file_and_nothing_it_must_not_and_is_per_user() {
        let nsi = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/nsis/x64/installer.nsi");
        let script = std::fs::read_to_string(&nsi).unwrap_or_else(|e| panic!("run the bundle target first: {}: {e}", nsi.display()));
        // `File "${MAINBINARYSRCPATH}"` is the exe; every other payload line is `File /a "/oname=<name>" "<source>"`.
        let mut files = Vec::new();
        for line in script.lines().map(str::trim).filter(|l| l.starts_with("File ")) {
            if line.contains("${MAINBINARYSRCPATH}") {
                files.push("storylight.exe".to_string());
            } else if let Some(name) = line.split("/oname=").nth(1).and_then(|r| r.split('"').next()) {
                files.push(name.to_string());
            }
        }
        assert!(check_listing(&files).is_empty(), "{files:?}: {:?}", check_listing(&files));
        assert!(script.contains("!define INSTALLMODE \"currentUser\""), "the installer must not ask for admin");
    }
}
