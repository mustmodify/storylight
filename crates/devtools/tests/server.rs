//! The standalone server (`storylight-dev-mcp`, docs/design/dev-mcp.md), run as
//! a real process with no app and no catalog: the handshake, the tools, how it
//! finds the repo, and several processes racing on one store.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

const EXE: &str = env!("CARGO_BIN_EXE_storylight-dev-mcp");

/// One running server, spoken to a line at a time.
struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    out: BufReader<ChildStdout>,
    next_id: i64,
}

impl Server {
    fn start(cwd: &Path) -> Server {
        let mut child = Command::new(EXE)
            .current_dir(cwd)
            .env_remove("STORYLIGHT_REPO")
            .env_remove("STORYLIGHT_DEV_WORKTREE_ROOT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the server starts");
        let stdin = child.stdin.take();
        let out = BufReader::new(child.stdout.take().unwrap());
        Server { child, stdin, out, next_id: 1 }
    }

    fn send(&mut self, v: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{v}").unwrap();
        stdin.flush().unwrap();
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        let n = self.out.read_line(&mut line).expect("a reply line");
        assert!(n > 0, "the server closed its output");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"))
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let r = self.read();
        assert_eq!(r["id"], json!(id), "the reply answers this request: {r}");
        r
    }

    /// A tool call: (reply text, is it a tool error).
    fn call(&mut self, name: &str, args: Value) -> (String, bool) {
        let r = self.rpc("tools/call", json!({"name": name, "arguments": args}));
        assert!(r.get("error").is_none(), "{name} got a protocol error: {r}");
        let res = &r["result"];
        (res["content"][0]["text"].as_str().unwrap_or("").to_string(), res["isError"] == json!(true))
    }

    fn ok(&mut self, name: &str, args: Value) -> String {
        let (t, e) = self.call(name, args);
        assert!(!e, "{name} failed: {t}");
        t
    }

    fn close(mut self) -> std::process::ExitStatus {
        drop(self.stdin.take());
        self.child.wait().expect("the server exits")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn sh(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// A scratch git repo `<root>/repo` with a `main` commit (and the schema file
/// main is read for), worktrees going under `<root>/repo-wt`. The folder is
/// named after the test plus the process id (CONTRIBUTING 7).
struct Repo {
    root: PathBuf,
    repo: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Repo {
        let root = std::env::temp_dir().join(format!("sl-devmcp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join("crates/catalog/src")).unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("crates/catalog/src/schema.rs"), "pub const CURRENT_VERSION: i64 = 14;\n").unwrap();
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "-q", "-m", "init"]);
        Repo { root, repo }
    }

    /// A worktree `<root>/repo-wt/<name>` on branch `wt/<name>`: (path, branch).
    fn worktree(&self, name: &str) -> (String, String) {
        let p = self.root.join("repo-wt").join(name);
        let branch = format!("wt/{name}");
        sh(&self.repo, &["worktree", "add", "-q", &p.to_string_lossy(), "-b", &branch, "main"]);
        (p.to_string_lossy().into_owned(), branch)
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn it_answers_the_handshake_and_lists_the_dev_tools_with_no_app_and_no_catalog() {
    let repo = Repo::new("handshake");
    let mut s = Server::start(&repo.repo);
    let init = s.rpc("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}));
    assert_eq!(init["result"]["protocolVersion"], json!("2025-06-18"), "echoes the client's protocol version: {init}");
    assert!(init["result"]["capabilities"]["tools"].is_object(), "{init}");
    assert_eq!(init["result"]["serverInfo"]["name"], json!("storylight-dev"));
    let version = init["result"]["serverInfo"]["version"].as_str().unwrap();
    assert!(version.contains("built"), "the version carries the build stamp so a stale copy shows: {version}");
    // ... and the git sha it was built from (#567): "0.1.0 (a1b2c3d+dirty, built ...)".
    let git = version.split_once(" (").and_then(|(_, rest)| rest.split_once(", built ")).map(|(g, _)| g);
    let sha = git.map(|g| g.strip_suffix("+dirty").unwrap_or(g));
    assert!(
        sha.is_some_and(|s| s == "unknown sha" || (s.len() >= 7 && s.len() <= 40 && s.chars().all(|c| c.is_ascii_hexdigit()))),
        "the version names the git sha or says it is unknown: {version}"
    );
    assert_eq!(s.rpc("ping", json!({}))["result"], json!({}));
    let list = s.rpc("tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), 17, "{names:?}");
    for n in &names {
        assert!(storylight_devtools::serve::is_tool_name_shape(n), "{n} is not noun-first, verb-last: {names:?}");
    }
    for t in list["result"]["tools"].as_array().unwrap() {
        assert!(t["inputSchema"].is_object() && t["description"].as_str().is_some_and(|d| !d.is_empty()), "{t}");
    }
    let unknown = s.rpc("tools/call", json!({"name": "collection_list", "arguments": {}}));
    assert_eq!(unknown["error"]["code"], json!(-32602), "an app tool is not this server's: {unknown}");
}

#[test]
fn a_todo_added_through_one_call_is_listed_by_the_next_and_the_store_is_in_the_repos_git_dir() {
    let repo = Repo::new("todo");
    let mut s = Server::start(&repo.repo);
    let added = s.ok("todo_add", json!({"text": "**HIGH: try the server**\n\nbody", "section": "Test"}));
    assert!(added.contains("Added todo #"), "{added}");
    let listed = s.ok("todo_list", json!({"status": "open"}));
    assert!(listed.contains("try the server"), "{listed}");
    assert!(repo.repo.join(".git/storylight-dev.sqlite").exists(), "the store lives in the repo's .git");
}

#[test]
fn a_session_in_a_worktree_reaches_mains_store() {
    let repo = Repo::new("worktree");
    let (wt, _) = repo.worktree("x");
    let mut from_main = Server::start(&repo.repo);
    let mut from_wt = Server::start(Path::new(&wt));
    from_main.ok("todo_add", json!({"text": "**MED: seen from the worktree**"}));
    let listed = from_wt.ok("todo_list", json!({"status": "open"}));
    assert!(listed.contains("seen from the worktree"), "{listed}");
}

#[test]
fn a_line_that_starts_with_a_byte_order_mark_is_still_answered() {
    let repo = Repo::new("bom");
    let mut s = Server::start(&repo.repo);
    let stdin = s.stdin.as_mut().unwrap();
    writeln!(stdin, "\u{feff}{}", json!({"jsonrpc": "2.0", "id": 7, "method": "ping"})).unwrap();
    stdin.flush().unwrap();
    let r = s.read();
    assert_eq!(r["id"], json!(7), "{r}");
    assert_eq!(r["result"], json!({}), "{r}");
}

#[test]
fn outside_any_repo_every_call_says_how_to_point_it_at_one() {
    let dir = std::env::temp_dir().join(format!("sl-devmcp-norepo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Server::start(&dir);
    // The handshake still works, or Claude Code would mark the server dead for the session.
    assert!(s.rpc("initialize", json!({"protocolVersion": "2025-06-18"}))["result"].is_object());
    let (t, is_err) = s.call("todo_list", json!({}));
    assert!(is_err, "{t}");
    assert!(t.contains("--repo") && t.contains("STORYLIGHT_REPO"), "{t}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn it_exits_cleanly_when_stdin_closes() {
    let repo = Repo::new("eof");
    let mut s = Server::start(&repo.repo);
    s.rpc("ping", json!({}));
    assert!(s.close().success());
}

/// How many rounds of the race to run (the plan asks for 20 in a loop).
fn rounds() -> usize {
    std::env::var("STORYLIGHT_RACE_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(5)
}

/// Run `f(i, server)` for 8 server processes at once, each on its own thread
/// but released together, and return the results in order.
fn at_once<T: Send + 'static>(repo: &Path, f: impl Fn(usize, &mut Server) -> T + Send + Sync + 'static) -> Vec<T> {
    let f = std::sync::Arc::new(f);
    let start_together = std::sync::Arc::new(std::sync::Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let (f, start_together, repo) = (f.clone(), start_together.clone(), repo.to_path_buf());
            std::thread::spawn(move || {
                let mut s = Server::start(&repo);
                s.rpc("initialize", json!({"protocolVersion": "2025-06-18"}));
                start_together.wait();
                f(i, &mut s)
            })
        })
        .collect();
    handles.into_iter().map(|h| h.join().unwrap()).collect()
}

#[test]
fn eight_processes_claiming_one_todo_at_once_get_exactly_one_winner_and_never_a_locked_database() {
    let repo = Repo::new("race");
    // The store and its schema exist before the race (the first call creates it).
    let mut first = Server::start(&repo.repo);
    for round in 0..rounds() {
        let todo = {
            let t = first.ok("todo_add", json!({"text": format!("**MED: race {round}**")}));
            t.split('#').nth(1).and_then(|s| s.split(':').next()).and_then(|n| n.parse::<i64>().ok()).expect("a todo id")
        };
        let trees: Vec<(String, String)> = (0..8).map(|i| repo.worktree(&format!("r{round}w{i}"))).collect();
        let results = at_once(&repo.repo, move |i, s| {
            let (wt, branch) = &trees[i];
            s.call("claim_add", json!({"todo_id": todo, "agent": format!("agent-{round}-{i}"), "worktree_path": wt, "branch": branch}))
        });
        let winners = results.iter().filter(|(_, e)| !*e).count();
        assert_eq!(winners, 1, "round {round}: exactly one claim wins: {results:?}");
        for (t, e) in &results {
            assert!(!t.contains("locked") && !t.contains("busy"), "round {round}: a call hit a locked database: {t}");
            if *e {
                assert!(t.contains("claim"), "round {round}: a loser is told why: {t}");
            }
        }
    }
}

#[test]
fn eight_processes_asking_for_the_build_lease_at_once_leave_exactly_one_holding() {
    let repo = Repo::new("lease");
    let mut first = Server::start(&repo.repo);
    first.ok("build_lease_list", json!({})); // creates the store
    for round in 0..rounds() {
        let results = at_once(&repo.repo, move |i, s| {
            s.call(
                "build_lease_add",
                json!({"agent": format!("lease-{round}-{i}"), "worktree_path": "C:/x", "command": "cargo test", "estimate_min": 10}),
            )
        });
        for (t, e) in &results {
            assert!(!*e, "round {round}: {t}");
            assert!(!t.contains("locked"), "round {round}: {t}");
        }
        let listed = first.ok("build_lease_list", json!({}));
        let this_round: Vec<&str> = listed.lines().filter(|l| l.contains(&format!("lease-{round}-"))).collect();
        assert_eq!(this_round.len(), 8, "{listed}");
        let holding_now = listed.lines().filter(|l| l.contains("| holding |")).count();
        assert_eq!(holding_now, 1, "round {round}: with one place exactly one lease holds: {listed}");
        // Free the place for the next round: release whoever holds it, and every waiter.
        for l in listed.lines().filter(|l| l.contains("lease-")) {
            let id: i64 = l.split(" | ").next().unwrap().trim().parse().unwrap();
            let agent = l.split(" | ").nth(1).unwrap().trim().to_string();
            first.call("build_lease_set", json!({"id": id, "agent": agent, "state": "released"}));
        }
    }
}

/// Spawn-to-first-reply time, p50 and p95 over 50 starts (docs/design/dev-mcp.md
/// section 5). Run by hand: `cargo test -p storylight-devtools --test server startup -- --ignored --nocapture`.
#[test]
#[ignore]
fn startup_time_to_the_first_initialize_reply() {
    let repo = Repo::new("startup");
    let mut ms: Vec<f64> = (0..50)
        .map(|_| {
            let t = std::time::Instant::now();
            let mut s = Server::start(&repo.repo);
            s.rpc("initialize", json!({"protocolVersion": "2025-06-18"}));
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    ms.sort_by(|a, b| a.total_cmp(b));
    println!("storylight-dev-mcp spawn to initialize reply: p50 {:.1} ms, p95 {:.1} ms (50 runs)", ms[24], ms[47]);
    // The relay is the bar for "starts instantly" when it has been built.
    let relay = std::env::var_os("STORYLIGHT_RELAY")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/storylight-mcp.exe"));
    if relay.exists() {
        let mut r: Vec<f64> = (0..50)
            .map(|_| {
                let t = std::time::Instant::now();
                let mut c = Command::new(&relay).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
                let mut stdin = c.stdin.take().unwrap();
                writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}})).unwrap();
                let mut line = String::new();
                BufReader::new(c.stdout.take().unwrap()).read_line(&mut line).unwrap();
                let el = t.elapsed().as_secs_f64() * 1000.0;
                let _ = c.kill();
                let _ = c.wait();
                el
            })
            .collect();
        r.sort_by(|a, b| a.total_cmp(b));
        println!("storylight-mcp relay baseline: p50 {:.1} ms, p95 {:.1} ms (50 runs)", r[24], r[47]);
    }
}

/// The first tool call on a fresh store creates it (schema, then the one-time
/// import of the old TODO list), which is the slowest call the server makes.
#[test]
#[ignore]
fn first_call_on_a_fresh_store_and_a_call_on_a_warm_one() {
    let mut first: Vec<f64> = Vec::new();
    let mut warm: Vec<f64> = Vec::new();
    for i in 0..10 {
        let repo = Repo::new(&format!("firstcall{i}"));
        let mut s = Server::start(&repo.repo);
        s.rpc("initialize", json!({"protocolVersion": "2025-06-18"}));
        let t = std::time::Instant::now();
        s.ok("todo_list", json!({"status": "open"}));
        first.push(t.elapsed().as_secs_f64() * 1000.0);
        let t = std::time::Instant::now();
        s.ok("todo_list", json!({"status": "open"}));
        warm.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    first.sort_by(|a, b| a.total_cmp(b));
    warm.sort_by(|a, b| a.total_cmp(b));
    println!("first todo_list on a fresh store: median {:.1} ms, worst {:.1} ms (10 runs); a second call: median {:.1} ms, worst {:.1} ms", first[5], first[9], warm[5], warm[9]);
}
