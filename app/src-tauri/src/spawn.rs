//! Thread starts: the helper is in the leaf crate `storylight-threads` (#983 D2b); this module re-exports it for the app and holds the guard.

pub use storylight_threads::{spawn_named, Kind, Place, Prio};

#[cfg(test)]
mod tests {
    /// The source of a file with its test modules cut out (brace-matched), so a raw thread start inside a test does not count.
    fn without_test_modules(src: &str) -> String {
        let mut out = String::new();
        let mut rest = src;
        while let Some(at) = [rest.find("#[cfg(test)]"), rest.find("#[cfg(all(test")].into_iter().flatten().min() {
            out.push_str(&rest[..at]);
            let after = &rest[at..];
            // A test module or fn at the left margin ends at the next line that is just a closing brace; an indented one (a method) is
            // brace-matched. (Brace counting alone is fooled by a brace in a string or a character.)
            let at_margin = at == 0 || rest.as_bytes()[at - 1] == b'\n';
            let end = if at_margin {
                after.find("\n}\n").map(|i| i + 3).unwrap_or(after.len())
            } else {
                let Some(open) = after.find('{') else { return out };
                let mut depth = 0i32;
                let mut end = after.len();
                for (i, c) in after[open..].char_indices() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                end = open + i + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                end
            };
            rest = &after[end..];
        }
        out.push_str(rest);
        out
    }

    /// D2b's guard: no raw `thread::spawn` or `thread::Builder` in non-test code of the app or any crate outside the tools: every thread of ours says what it is.
    #[test]
    fn no_raw_thread_start_outside_the_tools() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut dirs = vec![root.join("app/src-tauri/src")];
        for c in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
            // costharness: a measuring program (probes that start load threads); devtools and mcp-proxy: programs of their own, not the app.
            if ["costharness", "devtools", "mcp-proxy", "threads"].contains(&c.file_name().to_string_lossy().as_ref()) {
                continue;
            }
            dirs.push(c.path().join("src"));
        }
        let mut offenders = Vec::new();
        let mut stack = dirs;
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let rel = p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                    let rel = rel.trim_start_matches("./").to_string();
                    if rel == "app/src-tauri/src/spawn.rs" {
                        continue;
                    }
                    let code: String = without_test_modules(&std::fs::read_to_string(&p).unwrap()).lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
                    if code.contains("thread::spawn") || code.contains("thread::Builder") {
                        offenders.push(rel);
                    }
                }
            }
        }
        offenders.sort();
        assert!(offenders.is_empty(), "raw thread starts in: {offenders:?}");
    }
}
