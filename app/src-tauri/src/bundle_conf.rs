//! The installer's contract (#1086), checked statically: nothing here builds, downloads or launches anything.
//!
//! The per-machine installer (#1122, JW 456: one admin prompt, into Program Files) is Tauri's NSIS bundle, switched on by a SEPARATE config (`tauri.bundle.conf.json`, merged over `tauri.conf.json` only by the build
//! script's `bundle` target), so an ordinary build never asks for the bundle's resources.
//! `bundle` builds the app only: build the relay first (the build script, `build --release -p storylight-mcp`), or the bundler stops on the missing file. DXC's two DLLs are staged the same way, by `node tools/dxc/stage.js <folder>` (#1129).
//! These tests hold what the two files and the bundle's contents must be:
//! per-machine, one version, exactly the exe, `DirectML.dll`, DXC's two DLLs, the MCP relay, the three licence notices and the icon; no model, no lensfun
//! data, no photo, no catalog. v1 installed per user into `%LOCALAPPDATA%\Storylight`, which is also the data folder, so the installer hook
//! (`nsis/hooks.nsh`) takes away v1's program by name and nothing else.

#![cfg(test)]

use serde_json::Value;

#[path = "bundle_needs.rs"]
mod bundle_needs;

const BASE: &str = include_str!("../tauri.conf.json");
const BUNDLE: &str = include_str!("../tauri.bundle.conf.json");
/// The upgrade from v1's per-user install (#1122).
const HOOKS: &str = include_str!("../nsis/hooks.nsh");

/// What the installer puts beside the exe: the libraries it loads (DirectML; Microsoft's shader compiler, #1129, staged by `tools/dxc/stage.js`), the relay "Set up Storylight for Claude Code" registers there, and the notices
/// that travel with the binaries.
const BESIDE_EXE: [&str; 7] = ["DirectML.dll", "dxcompiler.dll", "dxil.dll", "storylight-mcp.exe", "LICENSE", "NOTICE", "THIRD-PARTY.md"];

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
        assert_eq!(check_listing(&without), ["missing directml.dll", "missing dxcompiler.dll", "missing dxil.dll", "missing storylight-mcp.exe", "missing license", "missing notice", "missing third-party.md"]);
        for bad in ["models/clip.onnx", "lensfun/db/canon.xml", "x/IMG_0001.CR3", "catalog.slcat", "a/catalog-backups/c.slcat", "w.safetensors"] {
            let mut list = ok.clone();
            list.push(bad.to_string());
            assert!(!check_listing(&list).is_empty(), "{bad} was let through");
        }
    }

    /// #1129: `bundle` without DXC staged fails with a line naming stage.js; an ordinary build asks for nothing.
    #[test]
    fn a_bundle_without_the_staged_compiler_is_refused_and_says_what_to_run() {
        use super::bundle_needs::{bundle_cannot_be_built as cannot, STAGED_DXC};
        let why = cannot(Some(BUNDLE), &|_| false).expect("refused");
        assert!(why.contains("tools/dxc/stage.js") && why.contains("dxcompiler.dll") && why.contains("dxil.dll"), "{why}");
        assert!(cannot(Some(BUNDLE), &|f| f.ends_with("dxil.dll")).is_some_and(|w| w.contains("dxcompiler.dll")), "one missing is enough");
        assert_eq!(cannot(Some(BUNDLE), &|_| true), None);
        assert_eq!(cannot(None, &|_| false), None, "an ordinary build");
        assert!(STAGED_DXC.iter().all(|f| BUNDLE.contains(f)), "the files asked for are the ones the installer carries");
    }

    /// #1086, #1122: the installer is per-machine (Program Files, one admin prompt), NSIS only, and carries exactly the files of `BESIDE_EXE` beside the exe.
    #[test]
    fn the_bundle_config_is_a_per_machine_nsis_installer_with_exactly_the_named_files_beside_the_exe() {
        let b = json(BUNDLE);
        let bundle = &b["bundle"];
        assert_eq!(bundle["active"], true);
        assert_eq!(bundle["targets"], serde_json::json!(["nsis"]), "NSIS only: MSI installs per machine");
        assert_eq!(bundle["windows"]["nsis"]["installMode"], "perMachine", "Program Files: apart from the data in %LOCALAPPDATA%\\Storylight");
        assert_eq!(bundle["windows"]["nsis"]["installerHooks"], "nsis/hooks.nsh", "the upgrade from v1");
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

    /// The hook's lines that are not blank and not comments.
    fn hook_code() -> Vec<&'static str> {
        HOOKS.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with(';')).collect()
    }

    fn starting<'a>(code: &[&'a str], word: &str) -> Vec<&'a str> {
        code.iter().copied().filter(|l| l.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(word))).collect()
    }

    /// #1122: the upgrade from v1 removes by exact name the program files the installer carries (read from the bundle config, so a file added later is taken too), the
    /// exe, the uninstaller and the two shortcuts, and nothing else: the folder also holds the caches, the logs and `bin\`.
    #[test]
    fn the_upgrade_from_v1_removes_only_what_the_installer_put_there() {
        let code = hook_code();
        let mut removed: Vec<&str> = code.iter().filter_map(|l| l.strip_prefix("!insertmacro StorylightRemoveOld ")).collect();
        removed.sort_unstable();
        let bundle = json(BUNDLE);
        let shipped = bundle["bundle"]["resources"].as_object().expect("resources").values().filter_map(Value::as_str);
        let mut want: Vec<String> = ["storylight.exe", "uninstall.exe"].into_iter().chain(shipped).map(|f| format!(r#""$LOCALAPPDATA\Storylight\{f}""#)).collect();
        want.extend([r#""$SMPROGRAMS\${PRODUCTNAME}.lnk""#.to_string(), r#""$DESKTOP\${PRODUCTNAME}.lnk""#.to_string()]);
        want.sort_unstable();
        assert_eq!(removed, want);
        assert!(removed.iter().all(|p| !p.contains(['*', '?'])), "exact names only");
        assert_eq!(starting(&code, "Delete"), [r#"Delete "${path}""#], "one Delete, inside the macro, which says what it did");
        for never in ["RMDir", "Exec", "ExecWait", "ExecShell", "ExecShellWait", "Rename", "CopyFiles", "Abort", "Quit"] {
            assert!(starting(&code, never).is_empty(), "the hook runs elevated, after the new copy is in, in a folder of the person's data: {never}");
        }
    }

    /// #1122: in the registry only v1's uninstall entry and an autostart value pointing at v1's exe go; a new copy put INTO the old folder is left alone; a file that
    /// stays is named to the person and in the install log.
    #[test]
    fn the_upgrade_from_v1_guards_the_registry_the_new_copy_and_says_what_it_could_not_remove() {
        let code = hook_code();
        assert_eq!(starting(&code, "DeleteRegKey"), [r#"DeleteRegKey HKCU "${UNINSTKEY}""#]);
        assert_eq!(starting(&code, "DeleteRegValue"), [r#"DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}""#]);
        let text = code.join("\n");
        assert!(text.contains(r#"${If} $INSTDIR != "$LOCALAPPDATA\Storylight""#), "installing over the old folder must not delete the new files");
        for said in ["DetailPrint \"Removed", "DetailPrint \"Could not remove", "MessageBox"] {
            assert!(text.contains(said), "{said}");
        }
    }

    /// #1086 (run after the bundle target has built one: `-- --ignored`): what the generated installer script really installs.
    #[test]
    #[ignore = "needs a built bundle (build.ps1 bundle); checks what it made"]
    fn a_built_bundle_installs_every_shipped_file_and_nothing_it_must_not_and_is_per_machine() {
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
        assert!(script.contains("!define INSTALLMODE \"perMachine\""), "the installer must install for the machine");
        assert!(script.contains("hooks.nsh"), "the upgrade from v1 is not in the installer");
    }
}
