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
    // No rerun-if-changed on purpose: cargo's default package scan re-runs this
    // script whenever a source file changes — i.e. on every build that actually
    // produces a new exe — keeping branch + timestamp fresh. (A no-op rebuild
    // with zero changes keeps the old stamp, but the exe is identical anyway.)

    tauri_build::build()
}
