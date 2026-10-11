//! #706: the dev profile keeps only line tables for our crates and no debug info for dependencies. A panic's backtrace
//! must still name our file and line, which is all anyone reads it for.

use std::process::Command;

#[inline(never)]
fn explode() {
    panic!("on purpose");
}

#[test]
fn a_panic_backtrace_still_names_our_file_and_line() {
    if std::env::var("SL_PANIC_CHILD").is_ok() {
        explode();
        return;
    }
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_panic_backtrace_still_names_our_file_and_line", "--nocapture", "--test-threads=1"])
        .env("SL_PANIC_CHILD", "1")
        .env("RUST_BACKTRACE", "1")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("on purpose"), "the child panicked: {err}");
    assert!(err.contains("backtrace_lines.rs:"), "the backtrace names this file and a line: {err}");
}
