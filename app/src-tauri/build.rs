#[path = "src/bundle_needs.rs"]
mod bundle_needs;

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

fn main() {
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

    // the installer must never be made without DXC by accident: stop here, saying what to run (#1129)
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    let config = std::env::var("TAURI_CONFIG").ok();
    if config.is_some() {
        for f in bundle_needs::STAGED_DXC {
            println!("cargo:rerun-if-changed={f}");
        }
    }
    if let Some(why) = bundle_needs::bundle_cannot_be_built(config.as_deref(), &|f| std::path::Path::new(f).is_file()) {
        panic!("{why}");
    }

    tauri_build::build()
}
