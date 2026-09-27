use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// Run a git command from the crate dir; None on any failure or empty output.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

/// The models that ship with the app (Tech Lead's ruling on E1): small, permissively licensed, and behind a feature
/// (Sky, plants, ... masks) that should not wait on a download. File, bytes and sha256 are crates/vision/MODELS.md's.
const BUNDLED: &[(&str, u64, &str)] = &[
    ("efficientvit_seg_b1_ade20k_512x768.onnx", 19_312_501, "55e80a37036985a8573e6909a6f25c04028934fba8b764134a3d8ebd7e838030"),
    ("efficientvit_seg_b1_ade20k_768x512.onnx", 19_312_501, "f55ad3f8de6ab359111448fca0cb669147f60cac44c1ade28f1064003f81bb9d"),
];
/// Their licence text and attribution, kept in git, copied beside them.
const BUNDLED_NOTICES: &[&str] = &["efficientvit-seg-APACHE-2.0.txt", "efficientvit-seg-NOTICE.txt"];

fn sha256_of(path: &std::path::Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Put the bundled models in `<target>/<profile>/models`, where the app looks first (a `models` folder next to the
/// program), after checking each against its sha256: a file with another hash fails the build, loudly. A
/// development checkout has them in `models/` at the repo root (`crates/vision/fetch-models.ps1` and
/// `export-seg-models.py` make them), or the main checkout's, when this is a worktree. When they are nowhere the
/// build goes on with a warning, since most builds and tests never use them; `STORYLIGHT_BUNDLE_MODELS=1` (a
/// build made to be given to someone) makes it an error. Nothing is fetched.
fn bundle_models() {
    println!("cargo:rerun-if-env-changed=STORYLIGHT_BUNDLE_MODELS");
    let strict = std::env::var("STORYLIGHT_BUNDLE_MODELS").is_ok_and(|v| v == "1");
    let Some(out) = std::env::var_os("OUT_DIR") else { return };
    // OUT_DIR is <target>/<profile>/build/<package>-<hash>/out
    let Some(profile) = std::path::Path::new(&out).ancestors().nth(3).map(|p| p.to_path_buf()) else { return };
    let dest = profile.join("models");

    let mut sources = vec![std::path::PathBuf::from("../../models")];
    if let Some(common) = git(&["rev-parse", "--git-common-dir"]) {
        if let Ok(c) = std::path::Path::new(&common).canonicalize() {
            if let Some(root) = c.parent() {
                sources.push(root.join("models"));
            }
        }
    }
    let mut missing = Vec::new();
    for (name, bytes, sha) in BUNDLED {
        let Some(src) = sources.iter().map(|d| d.join(name)).find(|p| p.is_file()) else {
            missing.push(*name);
            continue;
        };
        println!("cargo:rerun-if-changed={}", src.display());
        let got = sha256_of(&src).unwrap_or_else(|e| panic!("reading {}: {e}", src.display()));
        let len = std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
        if got != *sha || len != *bytes {
            panic!(
                "{} is not the model the app bundles: {len} bytes, sha256 {got}; expected {bytes} bytes, {sha} (crates/vision/MODELS.md). Re-run crates/vision/export-seg-models.py from the pinned .pt, or fetch the right file.",
                src.display()
            );
        }
        std::fs::create_dir_all(&dest).expect("creating the models folder beside the program");
        let to = dest.join(name);
        if std::fs::metadata(&to).map(|m| m.len() != *bytes).unwrap_or(true) || sha256_of(&to).map(|h| h != *sha).unwrap_or(true) {
            std::fs::copy(&src, &to).unwrap_or_else(|e| panic!("copying {} to {}: {e}", src.display(), to.display()));
        }
    }
    if !missing.is_empty() {
        let why = format!("the bundled models are not in models/ at the repo root or the main checkout's: {} (the AI masks will say the model is not installed)", missing.join(", "));
        if strict {
            panic!("{why}");
        }
        println!("cargo:warning={why}");
        return;
    }
    for n in BUNDLED_NOTICES {
        let from = std::path::Path::new("../../crates/vision/licenses").join(n);
        println!("cargo:rerun-if-changed={}", from.display());
        std::fs::copy(&from, dest.join(n)).unwrap_or_else(|e| panic!("copying {}: {e}", from.display()));
    }
}

fn main() {
    bundle_models();
    // Build identity for the System-Health dropdown, so it's obvious which build
    // is running (worktree branch vs the main checkout — the two exes are easy to
    // confuse).
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let hash = git(&["rev-parse", "--short=9", "HEAD"]).unwrap_or_else(|| "?".into());
    let dirty = git(&["status", "--porcelain"]).map(|s| !s.is_empty()).unwrap_or(false);
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    println!("cargo:rustc-env=SL_BUILD_BRANCH={branch}");
    println!("cargo:rustc-env=SL_BUILD_HASH={hash}{}", if dirty { "+" } else { "" });
    println!("cargo:rustc-env=SL_BUILD_EPOCH={epoch}");
    // The stamp is true when this script reruns on every change that makes a new exe:
    // a source change, and a commit or checkout (the exe is the same code but it names
    // another commit). Cargo's default package scan covers only the first, and it is
    // switched off as soon as any rerun-if-changed is printed (tauri_build prints its
    // own), so both are listed here (#401).
    for dir in ["src", "build.rs", "Cargo.toml", "tauri.conf.json", "../../ui", "../../crates"] {
        println!("cargo:rerun-if-changed={dir}");
    }
    // What HEAD is and where it points: a commit moves the branch's ref (loose or packed),
    // a checkout moves HEAD. In a worktree these live in its git dir, which git names.
    let mut watch = vec!["HEAD".to_string(), "packed-refs".to_string()];
    if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watch.push(r);
    }
    for w in watch {
        if let Some(path) = git(&["rev-parse", "--git-path", &w]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }

    tauri_build::build()
}
