//! Stamps the build time (`DEVMCP_BUILT`) and the git commit it was built from
//! (`DEVMCP_GIT_SHA`, `DEVMCP_GIT_DIRTY`) into the server's version, so an
//! installed copy that is older than the source is visible in its handshake, and
//! so is which commit it is (#567). `serve::git_label` words them.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What `git` prints for `args` in this crate's folder, or None if git is missing,
/// this is not a checkout, or it failed. A build never fails for want of git.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).current_dir(env!("CARGO_MANIFEST_DIR")).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    // Rebuilt whenever the sources change, so the stamp is when they last did.
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=tools.json");

    let sha = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_default();
    // `git status` ignores what .gitignore ignores (target/), so a build's own output
    // is not "dirty". The answer is as of the last time this script ran: when the
    // sources of this crate change, or HEAD moves (below).
    let dirty = git(&["status", "--porcelain"]).is_some_and(|s| !s.is_empty());
    println!("cargo:rustc-env=DEVMCP_GIT_SHA={sha}");
    println!("cargo:rustc-env=DEVMCP_GIT_DIRTY={}", u8::from(dirty));
    // Rerun when HEAD moves. In a linked worktree HEAD is under the main repo's
    // .git/worktrees/<name>, while the branch it names lives in the common dir
    // (or, after a pack, in packed-refs).
    let abs = |p: String| {
        let p = PathBuf::from(p);
        if p.is_absolute() { p } else { Path::new(env!("CARGO_MANIFEST_DIR")).join(p) }
    };
    if let (Some(gitdir), Some(common)) = (git(&["rev-parse", "--git-dir"]), git(&["rev-parse", "--git-common-dir"])) {
        let (gitdir, common) = (abs(gitdir), abs(common));
        let head = gitdir.join("HEAD");
        println!("cargo:rerun-if-changed={}", head.display());
        if let Some(branch) = std::fs::read_to_string(&head).ok().and_then(|h| h.trim().strip_prefix("ref: ").map(str::to_string)) {
            let r = common.join(&branch);
            // A missing path would make cargo rerun on every build.
            if r.exists() {
                println!("cargo:rerun-if-changed={}", r.display());
            }
        }
        let packed = common.join("packed-refs");
        if packed.exists() {
            println!("cargo:rerun-if-changed={}", packed.display());
        }
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    println!("cargo:rustc-env=DEVMCP_BUILT={}", utc(secs));
}

/// `YYYY-MM-DD HH:MM UTC` from unix seconds (civil-from-days, no dependency).
fn utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rem / 3600, rem % 3600 / 60)
}
