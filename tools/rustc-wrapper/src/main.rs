//! The rustc wrapper (#709 B): cargo's `rustc-wrapper`.
//!
//! The repo's `.cargo/config.toml` points `build.rustc-wrapper` here, so cargo runs every rustc call as
//! `rustc-wrapper.exe rustc <args>`, whoever started cargo (a session, a subagent, a script, an editor). The rustc wrapper passes a
//! compile on to `sccache rustc <args>` only when `build.ps1` is running: `STORYLIGHT_BUILD_RUN` names a run file
//! `run\<token>.json`, beside this exe, that build.ps1 wrote with its own process id, and that process is alive.
//! Anything else fails with the message below. Calls that compile nothing (`-vV`, `--print ...`, no source file)
//! pass, so `cargo metadata`, `cargo fmt` and tooling that asks rustc questions still work.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

const REFUSAL: &str = "Builds go through C:\\ProgramData\\StorylightBuild\\build.ps1 (JW, #709). Direct cargo is refused; \
see CONTRIBUTING section 0.";

/// A compile has a Rust source file among its arguments and does not just print information.
fn is_compile(args: &[OsString]) -> bool {
    let mut has_source = false;
    for a in args {
        let s = a.to_string_lossy();
        if s == "-vV" || s == "-V" || s == "--version" || s.starts_with("--print") {
            return false;
        }
        if s.ends_with(".rs") && !s.starts_with('-') {
            has_source = true;
        }
    }
    has_source
}

/// A token is what build.ps1 puts in the environment: letters, digits and dashes only, so it cannot name a path.
fn token_ok(t: &str) -> bool {
    !t.is_empty() && t.len() <= 64 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The process id in a run file: `"pid": 1234`.
fn pid_in(json: &str) -> Option<u32> {
    let at = json.find("\"pid\"")?;
    let rest = json[at + 5..].trim_start().strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn GetExitCodeProcess(h: isize, code: *mut u32) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }
    const QUERY_LIMITED: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: plain Win32 calls on a handle this function opens and closes.
    unsafe {
        let h = OpenProcess(QUERY_LIMITED, 0, pid);
        if h == 0 {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0 && code == STILL_ACTIVE;
        CloseHandle(h);
        ok
    }
}

#[cfg(not(windows))]
fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Whether the run file for `token` in `run_dir` names a live process.
fn run_is_live(run_dir: &Path, token: &str) -> bool {
    if !token_ok(token) {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(run_dir.join(format!("{token}.json"))) else { return false };
    pid_in(&text).is_some_and(alive)
}

fn run_dir() -> PathBuf {
    // `STORYLIGHT_WRAPPER_RUN_DIR` is for the rustc wrapper's own tests; the installed wrapper reads the run folder beside itself.
    if let Some(d) = std::env::var_os("STORYLIGHT_WRAPPER_RUN_DIR") {
        return PathBuf::from(d);
    }
    std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("run"))).unwrap_or_else(|| PathBuf::from("run"))
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        eprintln!("storylight-rustc-wrapper: cargo's rustc wrapper, not meant to be run by hand.");
        exit(2);
    }
    if is_compile(&args) {
        let token = std::env::var("STORYLIGHT_BUILD_RUN").unwrap_or_default();
        if !run_is_live(&run_dir(), &token) {
            eprintln!("error: {REFUSAL}");
            exit(1);
        }
    }
    // `args` is `rustc <args>`: sccache takes the same shape. STORYLIGHT_WRAPPER_NEXT lets a test stand in for it.
    let next = std::env::var_os("STORYLIGHT_WRAPPER_NEXT").unwrap_or_else(|| OsString::from("sccache"));
    match Command::new(&next).args(&args).status() {
        Ok(s) => exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("storylight-rustc-wrapper: could not run {}: {e}", next.to_string_lossy());
            exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_compile_has_a_source_file_and_a_question_does_not() {
        assert!(is_compile(&a(&["rustc", "--crate-name", "x", "src/lib.rs", "--edition=2021"])));
        assert!(!is_compile(&a(&["rustc", "-vV"])));
        assert!(!is_compile(&a(&["rustc", "-", "--crate-name", "___", "--print=file-names"])));
        assert!(!is_compile(&a(&["rustc", "--print", "cfg"])));
        assert!(!is_compile(&a(&["rustc", "--version"])));
    }

    #[test]
    fn a_token_cannot_name_a_path() {
        assert!(token_ok("3f2a-91bc"));
        assert!(!token_ok(""));
        assert!(!token_ok("..\\x"));
        assert!(!token_ok("a/b"));
        assert!(!token_ok(&"a".repeat(65)));
    }

    #[test]
    fn the_pid_is_read_from_the_run_file() {
        assert_eq!(pid_in(r#"{"pid": 4242, "agent": "Dev-2"}"#), Some(4242));
        assert_eq!(pid_in(r#"{"agent":"x"}"#), None);
    }

    #[test]
    fn a_run_file_for_a_live_process_passes_and_a_dead_one_or_none_does_not() {
        let dir = std::env::temp_dir().join(format!("sl-wrapper-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("live-1.json"), format!("{{\"pid\": {}}}", std::process::id())).unwrap();
        std::fs::write(dir.join("dead-1.json"), "{\"pid\": 4294967290}").unwrap();
        assert!(run_is_live(&dir, "live-1"));
        assert!(!run_is_live(&dir, "dead-1"), "no such process");
        assert!(!run_is_live(&dir, "missing-1"), "no run file");
        assert!(!run_is_live(&dir, ""), "no token");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
