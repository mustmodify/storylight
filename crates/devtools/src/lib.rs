//! The dev store and the dev MCP tools the Claude sessions building Storylight
//! use to share work: todos, claims on them, status updates, the build lease and
//! schema-number claims.
//!
//! The tools are served by the standalone program `storylight-dev-mcp`
//! (`src/bin`, [`serve`]), not by the app, so they work while the app is closed;
//! the app only shows the `<dev>` tab ([`overview`]) and saves two settings into
//! the store ([`save_store_settings`]). The data is not in the photo catalog: it
//! is a small SQLite file of its own, `storylight-dev.sqlite` in the repo's
//! shared git directory (`<repo>\.git\`), so catalog migrations and backups
//! never carry it, every worktree of the repo reaches the same file, and
//! `git clean` can't delete it. docs/design/dev-mcp.md has the design.
//!
//! The rules the tools enforce are JW's (2026-08-29): a claim is its own
//! resource whose state goes `active` -> `done` | `released` and nowhere else;
//! an agent holds at most 2 active claims; no claim on `main`; a claim names an
//! existing git worktree under the worktree root whose checked-out branch is
//! the claimed branch; at most 3 claims on one branch, ever. The build lease is
//! advisory (the app runs no builds): at most `max_builds` leases hold at once,
//! the rest wait first-in first-out, a holding lease lapses at its estimate or
//! when its agent goes [`HOLD_IDLE_SECS`] without checking in, whichever comes
//! first (`expired`), and a waiting lease whose agent goes [`WAIT_TIMEOUT_SECS`]
//! without checking in ends `timed_out` and is never promoted.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub mod serve;

/// The hard cap on `max_builds` (JW: default 1, never more than 3).
pub const MAX_BUILDS_CAP: u32 = 3;
const MAX_ACTIVE_CLAIMS_PER_AGENT: i64 = 2;
const MAX_CLAIMS_PER_BRANCH: i64 = 3;
const DB_FILE: &str = "storylight-dev.sqlite";
/// How long a waiting build lease keeps its place in the queue after its
/// agent last checked in (JW, 2026-09-12: 15 minutes; it was an hour). Checking
/// in is any dev-tool call naming the agent as its caller (see [`caller`]), or
/// a step of `storylight-dev-mcp lease-wait`, which an agent can leave running
/// in the background.
pub const WAIT_TIMEOUT_SECS: i64 = 15 * 60;
/// How long a holding build lease survives with no check-in from its agent, if
/// its estimate has not run out first. A session that died mid-run frees its
/// place in this time instead of at an estimate of up to four hours; one that
/// is still running calls any dev tool with its name (a renewal, a status) to
/// keep it.
pub const HOLD_IDLE_SECS: i64 = 15 * 60;

/// The longest a lease may hold, counted from when it started holding (JW,
/// 2026-09-12: "do set a time limit on leases"; numbers from Dev-2's data on 284
/// leases: median hold 3.5 min, p90 16.5). The lease's `cold` flag picks which.
/// They are the defaults of the store's `max_hold_warm_min` and
/// `max_hold_cold_min` (minutes; the dev tab shows them).
pub const DEFAULT_HOLD_WARM_MIN: i64 = 20;
pub const DEFAULT_HOLD_COLD_MIN: i64 = 40;

/// What `lease-run` exits with when it stopped its command at the hold cap
/// (the same code `timeout` uses).
pub const LEASE_CAP_EXIT: i32 = 124;

/// What `lease-run` exits with when it stopped its command because the lease yielded to JW's build (#721).
pub const LEASE_YIELD_EXIT: i32 = 125;

/// The dev-mode settings, stored as one JSON row in the catalog's `meta`.
/// Empty paths mean "work it out" (see [`resolve`]).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct DevSettings {
    pub dev_mode: bool,
    /// The Storylight git checkout (any worktree of it will do). Empty: the
    /// checkout the exe runs from.
    pub repo: String,
    /// Where worktrees must live. Empty: `<main checkout>-wt` beside it, which
    /// by default is `<main checkout>-wt`.
    pub worktree_root: String,
    /// How many build leases may hold at once: 1..=3.
    pub max_builds: u32,
}

impl Default for DevSettings {
    fn default() -> Self {
        Self { dev_mode: false, repo: String::new(), worktree_root: String::new(), max_builds: 1 }
    }
}

impl DevSettings {
    /// The settings as stored must stay in range: `max_builds` is 1..=3, and
    /// the folder fields carry no stray spaces.
    pub fn normalised(&self) -> DevSettings {
        let mut s = self.clone();
        s.max_builds = s.max_builds.clamp(1, MAX_BUILDS_CAP);
        s.repo = s.repo.trim().to_string();
        s.worktree_root = s.worktree_root.trim().to_string();
        s
    }
}

/// Where everything is, once the settings' empty fields are worked out.
#[derive(Clone, Debug, Serialize)]
pub struct Paths {
    /// A directory git can run in for this repo.
    pub repo: PathBuf,
    /// The repo's shared `.git` directory (the same from every worktree).
    pub git_dir: PathBuf,
    pub worktree_root: PathBuf,
    pub db: PathBuf,
}

/// How long one git call may take before it is killed. Every dev tool call
/// resolves the repo through git, so a hung git would hang every session's
/// tools (audit lead U15).
const GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Run `cmd` to completion, or kill it after `limit` and say so. Both pipes are
/// drained on threads so a chatty child cannot block on a full pipe.
fn output_within(mut cmd: std::process::Command, limit: std::time::Duration, what: &str) -> Result<std::process::Output, String> {
    use std::io::Read;
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("could not run {what}: {e}"))?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(std::process::Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() });
            }
            Ok(None) if start.elapsed() >= limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{what} timed out after {} s and was stopped", limit.as_secs_f32()));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(e) => return Err(format!("could not wait for {what}: {e}")),
        }
    }
}

/// Run git in `dir` with no console window (the app is a GUI process).
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = output_within(cmd, GIT_TIMEOUT, &format!("git {}", args.join(" ")))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The checkout this exe runs from: the nearest ancestor of the exe holding
/// a `.git` (a directory in the main checkout, a file in a worktree).
fn exe_checkout() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().skip(1).find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

/// Whether this is a test run: the crate's own tests, or an exe cargo put in a `deps\` or `examples\` folder (the test binaries of every crate and the examples).
/// The same rule as `storylight_ingest::localdata::running_under_test` (this crate does not depend on ingest).
fn under_test() -> bool {
    cfg!(test)
        || std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().and_then(|p| p.file_name()).map(|n| n == "deps" || n == "examples"))
            .unwrap_or(false)
}

/// Under a test the dev store is never the checkout's own (`.git/storylight-dev.sqlite`: the build lease cap, the todos, the board live in it): it has to be in the
/// temp folder, in a scratch repo the test made. Incident 4152: a test with no repo named found the checkout from its exe and wrote the real store.
fn refuse_real_store_under_test(git_dir: &Path) -> Result<(), String> {
    if !under_test() {
        return Ok(());
    }
    let temp = std::env::temp_dir().canonicalize().unwrap_or_else(|_| std::env::temp_dir());
    let here = git_dir.canonicalize().unwrap_or_else(|_| git_dir.to_path_buf());
    if here.starts_with(&temp) {
        Ok(())
    } else {
        Err(format!("a test cannot reach the real dev store ({}): name a scratch repo under the temp folder", git_dir.display()))
    }
}

pub fn resolve(s: &DevSettings) -> Result<Paths, String> {
    let repo = if s.repo.is_empty() {
        exe_checkout().ok_or(
            "Dev mode has no repo: this exe is not inside a git checkout. Set the repo folder in Settings > Advanced.",
        )?
    } else {
        PathBuf::from(&s.repo)
    };
    if !repo.is_dir() {
        return Err(format!("The dev-mode repo folder {} does not exist. Fix it in Settings > Advanced.", repo.display()));
    }
    let git_dir = PathBuf::from(
        git(&repo, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?.trim(),
    );
    let db = git_dir.join(DB_FILE);
    refuse_real_store_under_test(&git_dir)?;
    let worktree_root = if !s.worktree_root.is_empty() {
        PathBuf::from(&s.worktree_root)
    } else if let Some(saved) = store_value(&db, "worktree_root") {
        // What the app saved in the store, so every server reads the same one.
        PathBuf::from(saved)
    } else {
        // `<main checkout>-wt`, beside the main checkout.
        let main = git_dir.parent().ok_or("the repo's git directory has no parent")?;
        let name = main.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        main.with_file_name(format!("{name}-wt"))
    };
    Ok(Paths { repo, git_dir, worktree_root, db })
}

/// A value from the store's `meta` table, read without creating or migrating
/// anything: `None` when there is no store, no such key, or an empty value.
pub fn store_value(db: &Path, key: &str) -> Option<String> {
    if !db.exists() {
        return None;
    }
    let conn = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).ok()?;
    conn.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get::<_, String>(0))
        .optional()
        .ok()
        .flatten()
        .filter(|v| !v.trim().is_empty())
}

/// One build or test run the dev tools made, from the lease store: who ran what, and when (Unix seconds; `end` is None while it is still
/// running). The event log's readers use it to say whether a slow moment was beside a build (#821): merged when READING, never stored
/// per event, and never writing to the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildRun {
    pub who: String,
    pub command: String,
    pub start: i64,
    pub end: Option<i64>,
}

/// The runs that overlap `[from, to]` (Unix seconds), oldest first, read-only. EMPTY, at the cost of one `exists` check, when there is no
/// store (a machine nobody builds on), the store is unreadable, or it has no `lease_runs` table: "no store" reads as "no builds".
pub fn build_runs(db: &Path, from: i64, to: i64) -> Vec<BuildRun> {
    if !db.exists() {
        return Vec::new();
    }
    let Ok(conn) = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else { return Vec::new() };
    let _ = conn.busy_timeout(std::time::Duration::from_secs(2));
    let Ok(mut st) = conn.prepare(
        "SELECT COALESCE(l.agent, '?'), r.command, r.started_at, r.ended_at
         FROM lease_runs r LEFT JOIN leases l ON l.id = r.lease_id
         WHERE r.started_at <= ?2 AND COALESCE(r.ended_at, ?2) >= ?1
         ORDER BY r.started_at",
    ) else {
        return Vec::new();
    };
    let rows = st.query_map(params![from, to], |r| Ok(BuildRun { who: r.get(0)?, command: r.get(1)?, start: r.get(2)?, end: r.get(3)? }));
    match rows {
        Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
        Err(_) => Vec::new(),
    }
}

/// Was a build or test running at `at` (Unix seconds)? A run still going counts until `now`.
pub fn build_running_at(runs: &[BuildRun], at: i64, now: i64) -> bool {
    runs.iter().any(|r| r.start <= at && at <= r.end.unwrap_or(now))
}

/// Write the settings the app and every server share into the store's `meta`
/// (`max_builds`, and `worktree_root` unless empty, which removes it), creating
/// the store if the first dev tool has not yet. The app calls this when its
/// Settings are saved; the tools read them back with each call.
pub fn save_store_settings(s: &DevSettings) -> Result<(), String> {
    let s = s.normalised();
    let paths = resolve(&s)?;
    let conn = open(&paths.db)?;
    let tx = immediate(&conn)?;
    let put = |k: &str, v: &str| {
        tx.execute("INSERT INTO meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![k, v])
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    put("max_builds", &s.max_builds.to_string())?;
    if s.worktree_root.is_empty() {
        tx.execute("DELETE FROM meta WHERE key='worktree_root'", []).map_err(|e| e.to_string())?;
    } else {
        put("worktree_root", &s.worktree_root)?;
    }
    tx.commit().map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ free disk space

/// A build lease is refused below this much free space on the build's drive: 2026-09-20 C: hit 0
/// bytes free in the middle of a build (LNK1180, "no space on device") with 24 to 98 GB targets
/// of landed worktrees still on it (#633). A cold build writes 10 to 25 GB.
pub const LEASE_MIN_FREE_BYTES: u64 = 20 * 1024 * 1024 * 1024;

#[cfg(test)]
thread_local! {
    /// What the drive reports in a test: plenty, unless a test says otherwise.
    static FREE_OVERRIDE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn set_free_bytes(v: Option<u64>) {
    FREE_OVERRIDE.with(|f| f.set(v));
}

#[cfg(windows)]
mod disk {
    extern "system" {
        pub fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
}

/// Bytes free to this user on the drive holding `path` (its nearest existing folder), or None when
/// it cannot be read (then nothing is refused: a broken check must not stop the builds).
fn free_bytes(path: &str) -> Option<u64> {
    #[cfg(test)]
    {
        if let Some(v) = FREE_OVERRIDE.with(|f| f.get()) {
            return Some(v);
        }
        let _ = path;
        return Some(u64::MAX);
    }
    #[cfg(not(test))]
    disk_free_bytes(path)
}

/// The drive's real free bytes (what [`free_bytes`] answers outside a test).
fn disk_free_bytes(path: &str) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let mut p = std::path::PathBuf::from(path);
        while !p.exists() {
            if !p.pop() {
                return None;
            }
        }
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut avail = 0u64;
        let ok = unsafe { disk::GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(avail)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

// ------------------------------------------------------------------ clock

#[cfg(test)]
thread_local! {
    /// Seconds added to the clock, so a test can let a lease lapse.
    static SHIFT: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub fn advance_clock(secs: i64) {
    SHIFT.with(|s| s.set(s.get() + secs));
}

fn now() -> i64 {
    let real = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    #[cfg(test)]
    let real = real + SHIFT.with(|s| s.get());
    real
}

fn hhmm(secs: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(secs, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "-".into())
}

// ------------------------------------------------------------------ store

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS todos (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    text       TEXT NOT NULL,
    section    TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    dropped_at INTEGER
);
CREATE TABLE IF NOT EXISTS sections (name TEXT PRIMARY KEY, note TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS claims (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    todo_id       INTEGER NOT NULL REFERENCES todos(id),
    agent         TEXT NOT NULL,
    worktree_path TEXT NOT NULL,
    branch        TEXT NOT NULL,
    state         TEXT NOT NULL CHECK (state IN ('active','done','released')),
    created_at    INTEGER NOT NULL,
    ended_at      INTEGER
);
CREATE INDEX IF NOT EXISTS claims_todo ON claims(todo_id);
CREATE TABLE IF NOT EXISTS status (
    id    INTEGER PRIMARY KEY AUTOINCREMENT,
    agent TEXT NOT NULL,
    text  TEXT NOT NULL,
    at    INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS schema_claims (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    number     INTEGER NOT NULL,
    agent      TEXT NOT NULL,
    todo_id    INTEGER,
    state      TEXT NOT NULL CHECK (state IN ('claimed','landed','released')),
    claimed_at INTEGER NOT NULL,
    ended_at   INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS schema_claims_live ON schema_claims(number) WHERE state IN ('claimed','landed');
-- Command timing (docs/design/command-timing.md): one row per request, one per
-- log event (a name and its stamp, unix seconds with fractions). Spans and hops are
-- pairs of events, worked out when read, never stored.
CREATE TABLE IF NOT EXISTS commands (
    id           TEXT PRIMARY KEY,
    command      TEXT NOT NULL,
    origin       TEXT NOT NULL,
    initiated_at REAL NOT NULL,
    ok           INTEGER NOT NULL,
    size         INTEGER,
    lane         TEXT,
    ahead        INTEGER,
    focused      INTEGER,
    visible      INTEGER,
    idle_s       REAL,
    tasks        TEXT
);
CREATE TABLE IF NOT EXISTS stamps (
    id    TEXT NOT NULL REFERENCES commands(id),
    log_event TEXT NOT NULL,
    at    REAL NOT NULL,
    PRIMARY KEY (id, log_event)
);
CREATE INDEX IF NOT EXISTS commands_by_command ON commands(command, initiated_at);
-- How many messages were waiting in each queue (#765): one row per queue per health tick that had anything in it (a queue with
-- nothing waiting writes nothing, so a gap is a zero). `peak` is the most there were since the previous tick.
CREATE TABLE IF NOT EXISTS queue_samples (
    at    REAL NOT NULL,
    queue TEXT NOT NULL,
    depth INTEGER NOT NULL,
    peak  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS queue_samples_by_time ON queue_samples(at);
-- Web page long frames (#762): a frame the page took over 50 ms to produce, as the browser's long-animation-frame record says
-- (or a long task where that is not offered). `scripts` is the browser's own attribution, a JSON list.
CREATE TABLE IF NOT EXISTS long_frames (
    at          REAL NOT NULL,
    duration_ms REAL NOT NULL,
    blocking_ms REAL NOT NULL,
    render_ms   REAL NOT NULL,
    culprit     TEXT NOT NULL,
    scripts     TEXT NOT NULL,
    focused     INTEGER,
    visible     INTEGER,
    idle_s      REAL,
    tasks       TEXT
);
CREATE INDEX IF NOT EXISTS long_frames_by_time ON long_frames(at);
-- Key presses and clicks the page was slow to answer (#762 O2b), from the browser's Event Timing: one row per interaction (a key's
-- down and up are one). `delay_ms` is the wait before the page's handler began, `processing_ms` the handlers, `duration_ms` the
-- whole time to the next paint. Only interactions over 16 ms are reported by the browser. `page` and `interaction` are the key.
CREATE TABLE IF NOT EXISTS inputs (
    page          INTEGER NOT NULL,
    interaction   INTEGER NOT NULL,
    at            REAL NOT NULL,
    kind          TEXT NOT NULL,
    delay_ms      REAL NOT NULL,
    processing_ms REAL NOT NULL,
    duration_ms   REAL NOT NULL,
    focused       INTEGER,
    visible       INTEGER,
    idle_s        REAL,
    tasks         TEXT,
    PRIMARY KEY (page, interaction)
);
CREATE INDEX IF NOT EXISTS inputs_by_time ON inputs(at);
-- JW's open questions (#569), one row each. AUTOINCREMENT: a number is never
-- handed out twice, even after a drop.
CREATE TABLE IF NOT EXISTS questions (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    kind           TEXT NOT NULL CHECK (kind IN ('do','decide')),
    todo_id        INTEGER,
    text           TEXT NOT NULL,
    recommendation TEXT,
    status         TEXT NOT NULL CHECK (status IN ('open','answered','dropped')),
    answer         TEXT,
    asked_by       TEXT NOT NULL,
    answered_by    TEXT,
    created        INTEGER NOT NULL,
    answered_at    INTEGER
);
";

/// The build leases. `seen_at` is when the agent last checked in.
const LEASES_TABLE: &str = "
CREATE TABLE IF NOT EXISTS leases (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    agent         TEXT NOT NULL,
    worktree_path TEXT NOT NULL,
    command       TEXT NOT NULL,
    estimate_min  INTEGER NOT NULL,
    state         TEXT NOT NULL CHECK (state IN ('waiting','holding','released','expired','timed_out')),
    created_at    INTEGER NOT NULL,
    started_at    INTEGER,
    expires_at    INTEGER,
    ended_at      INTEGER,
    seen_at       INTEGER,
    cold          INTEGER NOT NULL DEFAULT 1,
    capped        INTEGER NOT NULL DEFAULT 0
);
";

/// The cold-alone rule kept by the store itself, so no server can break it,
/// whatever its version (#556, #587, #606): a cold lease does not start holding
/// while any other lease holds, and no lease starts holding while a cold one
/// does. `RAISE(IGNORE)` skips that row's update without an error, so a server
/// from before the rule just promotes nothing and its tools keep working;
/// `promote` of this version never tries. Seen 2026-09-13: a `lease-wait` from an
/// exe older than the rule admitted a second cold lease, twice. The first
/// version of the rule (`two_cold_never_hold_together`, only cold beside cold)
/// is dropped when this one is made.
const COLD_ALONE_TRIGGER: &str = "
DROP TRIGGER IF EXISTS two_cold_never_hold_together;
CREATE TRIGGER IF NOT EXISTS cold_holds_alone
BEFORE UPDATE OF state ON leases
WHEN NEW.state = 'holding' AND OLD.state <> 'holding'
 AND ((NEW.cold = 1 AND EXISTS (SELECT 1 FROM leases WHERE state = 'holding' AND id <> NEW.id))
   OR EXISTS (SELECT 1 FROM leases WHERE state = 'holding' AND cold = 1 AND id <> NEW.id))
BEGIN
    SELECT RAISE(IGNORE);
END;
";

/// Each command `lease-run` ran under a lease: its command line and wall time
/// (so the next tuning of the hold caps uses measured build times, not
/// estimates). A row with no `ended_at` is a run in progress: `tick` leaves the
/// cap to `lease-run` while one exists, because freeing the place under a build
/// that is still running would let a third cargo start beside two (2026-08-23).
const LEASE_RUNS_TABLE: &str = "
CREATE TABLE IF NOT EXISTS lease_runs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    lease_id   INTEGER NOT NULL,
    command    TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER,
    exit_code  INTEGER,
    capped     INTEGER NOT NULL DEFAULT 0
);
";

/// A store whose `leases` table lacks `column` gets it (`cold` defaults to
/// cold, the safe side; `capped` to not capped), so its rows keep working.
/// A store made before #765 has no `lane` and `ahead` on its commands: add them (the old rows keep NULL).
fn add_commands_column(conn: &Connection, column: &str, ddl: &str) -> Result<(), String> {
    add_column(conn, "commands", column, ddl)
}

/// A store made before a column existed gets it (the old rows keep NULL).
fn add_column(conn: &Connection, table: &str, column: &str, ddl: &str) -> Result<(), String> {
    let mut st = conn.prepare(&format!("PRAGMA table_info({table})")).map_err(|e| e.to_string())?;
    let names: Vec<String> = st.query_map([], |r| r.get::<_, String>(1)).map_err(|e| e.to_string())?.filter_map(|r| r.ok()).collect();
    if names.iter().any(|n| n == column) {
        return Ok(());
    }
    // Another session may add it between the look and the ALTER: that is fine.
    match conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {ddl};")) {
        Err(e) if !e.to_string().contains("duplicate column") => Err(e.to_string()),
        _ => Ok(()),
    }
}

fn add_lease_column(conn: &Connection, column: &str, ddl: &str) -> Result<(), String> {
    let has = |c: &Connection| -> Result<bool, String> {
        let sql: String = c
            .query_row("SELECT sql FROM sqlite_master WHERE type='table' AND name='leases'", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        Ok(sql.contains(column))
    };
    if has(conn)? {
        return Ok(());
    }
    let tx = immediate(conn)?;
    if has(&tx)? {
        return Ok(()); // another session added it first
    }
    tx.execute_batch(&format!("ALTER TABLE leases ADD COLUMN {column} {ddl};"))
        .map_err(|e| format!("adding the {column} column to the build-lease table: {e}"))?;
    tx.commit().map_err(|e| e.to_string())
}

/// A store made before `timed_out` existed has a `leases` table whose CHECK
/// refuses it and no `seen_at`: rebuild the table once, keeping its rows.
fn upgrade_leases(conn: &Connection) -> Result<(), String> {
    let current = |c: &Connection| -> Result<bool, String> {
        let sql: String = c
            .query_row("SELECT sql FROM sqlite_master WHERE type='table' AND name='leases'", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        Ok(sql.contains("timed_out"))
    };
    if current(conn)? {
        return Ok(());
    }
    let tx = immediate(conn)?;
    if current(&tx)? {
        return Ok(()); // another session upgraded it first
    }
    tx.execute_batch(&format!(
        "{}
         INSERT INTO leases_new(id, agent, worktree_path, command, estimate_min, state, created_at, started_at, expires_at, ended_at, seen_at)
           SELECT id, agent, worktree_path, command, estimate_min, state, created_at, started_at, expires_at, ended_at, created_at FROM leases;
         DROP TABLE leases;
         ALTER TABLE leases_new RENAME TO leases;",
        LEASES_TABLE.replace("leases (", "leases_new (")
    ))
    .map_err(|e| format!("upgrading the build-lease table: {e}"))?;
    tx.commit().map_err(|e| e.to_string())
}

pub mod timings;
// ------------------------------------------------------------------ timings

/// One log event of a request, as stored: its name and its stamp.
#[derive(Debug, Clone, PartialEq)]
pub struct StampRow {
    pub log_event: String,
    pub at: f64,
}

/// The context a measurement was taken in (#762 O3): was the window focused and visible, how long had the user been idle before
/// the input, and which background tasks were running (their kinds, comma-joined; empty = none). Each is `None` when unknown (a
/// request an MCP tool made has no window).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Context {
    pub focused: Option<bool>,
    pub visible: Option<bool>,
    pub idle_s: Option<f64>,
    pub tasks: Option<String>,
}

/// One request and its events, as the collector hands them over.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandRow {
    /// Where the window and the user were when it began (#762 O3).
    pub ctx: Context,
    pub id: String,
    pub command: String,
    pub origin: String,
    pub initiated_at: f64,
    pub ok: bool,
    pub size: Option<i64>,
    /// The request lane it waited in, and how many were ahead of it there (#765).
    pub lane: String,
    pub ahead: i64,
    pub stamps: Vec<StampRow>,
}

/// Write finished requests into the dev store at `db`, in one transaction. A
/// request already there (same id) is replaced.
pub fn write_timings(db: &Path, rows: &[CommandRow]) -> Result<(), String> {
    if rows.is_empty() {
        return Ok(());
    }
    let mut conn = open(db)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for r in rows {
        tx.execute("DELETE FROM stamps WHERE id=?1", [&r.id]).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR REPLACE INTO commands(id, command, origin, initiated_at, ok, size, lane, ahead, focused, visible, idle_s, tasks) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            rusqlite::params![r.id, r.command, r.origin, r.initiated_at, r.ok as i64, r.size, r.lane, r.ahead, r.ctx.focused, r.ctx.visible, r.ctx.idle_s, r.ctx.tasks],
        )
        .map_err(|e| e.to_string())?;
        for st in &r.stamps {
            tx.execute(
                "INSERT OR REPLACE INTO stamps(id, log_event, at) VALUES (?1,?2,?3)",
                rusqlite::params![r.id, st.log_event, st.at],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())
}

/// One queue's depth at one health tick (#765).
#[derive(Debug, Clone, PartialEq)]
pub struct QueueSample {
    pub at: f64,
    pub queue: String,
    pub depth: i64,
    pub peak: i64,
}

/// Write queue samples into the dev store at `db`, in one transaction.
pub fn write_queue_samples(db: &Path, rows: &[QueueSample]) -> Result<(), String> {
    if rows.is_empty() {
        return Ok(());
    }
    let mut conn = open(db)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for r in rows {
        tx.execute(
            "INSERT INTO queue_samples(at, queue, depth, peak) VALUES (?1,?2,?3,?4)",
            rusqlite::params![r.at, r.queue, r.depth, r.peak],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// One long frame of the web page (#762): when it started (unix seconds), how long it took, how long it blocked input, how
/// much of it was rendering, the script that took longest, and the browser's list of scripts as JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct LongFrame {
    pub at: f64,
    pub duration_ms: f64,
    pub blocking_ms: f64,
    pub render_ms: f64,
    pub culprit: String,
    pub scripts: String,
    pub ctx: Context,
}

/// Write long frames into the dev store at `db`, in one transaction.
pub fn write_long_frames(db: &Path, rows: &[LongFrame]) -> Result<(), String> {
    if rows.is_empty() {
        return Ok(());
    }
    let mut conn = open(db)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for r in rows {
        tx.execute(
            "INSERT INTO long_frames(at, duration_ms, blocking_ms, render_ms, culprit, scripts, focused, visible, idle_s, tasks) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            rusqlite::params![r.at, r.duration_ms, r.blocking_ms, r.render_ms, r.culprit, r.scripts, r.ctx.focused, r.ctx.visible, r.ctx.idle_s, r.ctx.tasks],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// One slow interaction of the page (#762 O2b).
#[derive(Debug, Clone, PartialEq)]
pub struct InputRow {
    pub page: i64,
    pub interaction: i64,
    pub at: f64,
    pub kind: String,
    pub delay_ms: f64,
    pub processing_ms: f64,
    pub duration_ms: f64,
    pub ctx: Context,
}

/// Write inputs into the dev store at `db`, in one transaction. An interaction seen again (its key up after its key down) keeps the
/// larger of each number.
pub fn write_inputs(db: &Path, rows: &[InputRow]) -> Result<(), String> {
    if rows.is_empty() {
        return Ok(());
    }
    let mut conn = open(db)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for r in rows {
        tx.execute(
            "INSERT INTO inputs(page, interaction, at, kind, delay_ms, processing_ms, duration_ms, focused, visible, idle_s, tasks) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             ON CONFLICT(page, interaction) DO UPDATE SET delay_ms = max(delay_ms, excluded.delay_ms),
               processing_ms = max(processing_ms, excluded.processing_ms), duration_ms = max(duration_ms, excluded.duration_ms)",
            rusqlite::params![r.page, r.interaction, r.at, r.kind, r.delay_ms, r.processing_ms, r.duration_ms, r.ctx.focused, r.ctx.visible, r.ctx.idle_s, r.ctx.tasks],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// Delete requests initiated before `before` (unix seconds) with their events, and the queue samples, long frames and inputs
/// taken before it. Returns how many requests went.
pub fn purge_timings(db: &Path, before: f64) -> Result<usize, String> {
    let mut conn = open(db)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM queue_samples WHERE at < ?1", [before]).map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM long_frames WHERE at < ?1", [before]).map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM inputs WHERE at < ?1", [before]).map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM stamps WHERE id IN (SELECT id FROM commands WHERE initiated_at < ?1)", [before])
        .map_err(|e| e.to_string())?;
    let n = tx.execute("DELETE FROM commands WHERE initiated_at < ?1", [before]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(n)
}

/// The final TODO.md, imported once into an empty store (ids kept, so
/// "#164" in docs and commits still names the same item).
const TODO_MD: &str = include_str!("../../../docs/old/TODO-2026-08-29.md");

/// Open (creating if needed) the dev store, importing the old TODO.md the
/// first time. Opened per call: every connected session's relay has its own
/// thread, and SQLite's own locking (WAL + busy timeout) serialises writers.
pub fn open(db: &Path) -> Result<Connection, String> {
    let conn = Connection::open(db).map_err(|e| format!("could not open {}: {e}", db.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    conn.pragma_update(None, "journal_mode", "WAL").map_err(|e| e.to_string())?;
    conn.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
    conn.execute_batch(LEASES_TABLE).map_err(|e| e.to_string())?;
    conn.execute_batch(LEASE_RUNS_TABLE).map_err(|e| e.to_string())?;
    upgrade_leases(&conn)?;
    add_commands_column(&conn, "lane", "TEXT")?;
    add_commands_column(&conn, "ahead", "INTEGER")?;
    // #762 O3: the context a measurement was taken in (focus, visibility, idle before the input, background tasks running).
    for table in ["commands", "long_frames", "inputs"] {
        add_column(&conn, table, "focused", "INTEGER")?;
        add_column(&conn, table, "visible", "INTEGER")?;
        add_column(&conn, table, "idle_s", "REAL")?;
        add_column(&conn, table, "tasks", "TEXT")?;
    }
    add_lease_column(&conn, "cold", "INTEGER NOT NULL DEFAULT 1")?;
    add_lease_column(&conn, "capped", "INTEGER NOT NULL DEFAULT 0")?;
    // #721: a JW lease (the green worktree's, or asked for with `for_jw`) goes first and the dev holders in its way yield;
    // a yielded lease's replacement keeps its old place in line (`order_id`), and the old row says which one replaced it.
    add_lease_column(&conn, "jw", "INTEGER NOT NULL DEFAULT 0")?;
    add_lease_column(&conn, "order_id", "INTEGER")?;
    add_lease_column(&conn, "yielded_to", "INTEGER")?;
    conn.execute_batch(COLD_ALONE_TRIGGER).map_err(|e| e.to_string())?;
    // The hold caps are rows of meta, so they can be seen and tuned there.
    conn.execute(
        "INSERT OR IGNORE INTO meta(key, value) VALUES ('max_hold_warm_min', ?1), ('max_hold_cold_min', ?2)",
        params![DEFAULT_HOLD_WARM_MIN.to_string(), DEFAULT_HOLD_COLD_MIN.to_string()],
    )
    .map_err(|e| e.to_string())?;
    upgrade_priority(&conn)?;
    let imported: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key='todo_md_imported'", [], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    if imported.is_none() {
        import_todo_md(&conn, TODO_MD)?;
    }
    backfill_priority(&conn)?;
    seed_questions(&conn)?;
    questions_floor(&conn)?;
    Ok(conn)
}

/// JW's items from todo #537 as they stood on 2026-09-12, hand-copied into
/// JSON: each keeps its number (ids are inserted explicitly).
const QUESTIONS_SEED: &str = include_str!("../seed/questions-2026-09-12.json");

/// Fill an empty `questions` table from [`QUESTIONS_SEED`], once per store.
fn seed_questions(conn: &Connection) -> Result<(), String> {
    let seeded = |c: &Connection| -> Result<bool, String> {
        c.query_row("SELECT COUNT(*) FROM meta WHERE key='questions_seeded'", [], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
            .map_err(|e| e.to_string())
    };
    if seeded(conn)? {
        return Ok(());
    }
    let tx = immediate(conn)?;
    if seeded(&tx)? {
        return Ok(()); // another session seeded it first
    }
    let items: Vec<Value> = serde_json::from_str(QUESTIONS_SEED).map_err(|e| format!("questions seed: {e}"))?;
    let t = now();
    for it in &items {
        let status = it["status"].as_str().unwrap_or("open");
        tx.execute(
            "INSERT INTO questions(id, kind, todo_id, text, recommendation, status, answer, asked_by, answered_by, created, answered_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'todo #537', ?8, ?9, ?10)",
            params![
                it["id"].as_i64(),
                it["kind"].as_str(),
                it["todo_id"].as_i64(),
                it["text"].as_str(),
                it["recommendation"].as_str(),
                status,
                it["answer"].as_str(),
                (status == "answered").then_some("todo #537"),
                t,
                (status == "answered").then_some(t),
            ],
        )
        .map_err(|e| format!("seeding question {}: {e}", it["id"]))?;
    }
    tx.execute("INSERT INTO meta(key, value) VALUES ('questions_seeded', ?1)", [format!("{} items at {}", items.len(), hhmm(t))])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// The numbers JW has been given in chat went up to 170 while the store's counter
/// stood at 115 (the seed), so question_add handed out 116 (#617). Numbers are never
/// reused: once per store, a question 116 that was handed out after the seed moves to
/// 170, and the counter is raised to 170 at least, so the next number is 171.
const QUESTIONS_FLOOR: i64 = 170;
fn questions_floor(conn: &Connection) -> Result<(), String> {
    let done = |c: &Connection| -> Result<bool, String> {
        c.query_row("SELECT COUNT(*) FROM meta WHERE key='questions_floor'", [], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
            .map_err(|e| e.to_string())
    };
    if done(conn)? {
        return Ok(());
    }
    let tx = immediate(conn)?;
    if done(&tx)? {
        return Ok(());
    }
    // The seeded items stop at 115; a 116 asked by a session is the one chat had already used.
    tx.execute(
        "UPDATE questions SET id=?1 WHERE id=116 AND asked_by <> 'todo #537'
           AND NOT EXISTS (SELECT 1 FROM questions WHERE id=?1)",
        [QUESTIONS_FLOOR],
    )
    .map_err(|e| e.to_string())?;
    let top: i64 = tx
        .query_row("SELECT COALESCE(MAX(id), 0) FROM questions", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let seq = top.max(QUESTIONS_FLOOR);
    let had = tx
        .execute("UPDATE sqlite_sequence SET seq=MAX(seq, ?1) WHERE name='questions'", [seq])
        .map_err(|e| e.to_string())?;
    if had == 0 {
        tx.execute("INSERT INTO sqlite_sequence(name, seq) VALUES ('questions', ?1)", [seq]).map_err(|e| e.to_string())?;
    }
    tx.execute("INSERT INTO meta(key, value) VALUES ('questions_floor', ?1)", [format!("{QUESTIONS_FLOOR} at {}", hhmm(now()))])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// One numbered item of the old TODO.md.
#[derive(Debug, PartialEq)]
pub struct MdItem {
    pub id: i64,
    pub section: String,
    pub text: String,
    pub done: bool,
}

/// What the old TODO.md held: the numbered items from "The numbered backlog"
/// on; the unnumbered "Product decisions" bullets (text, done), which get new
/// ids; and the notes some sections open with (section, note).
pub struct ParsedMd {
    pub items: Vec<MdItem>,
    pub decisions: Vec<(String, bool)>,
    pub notes: Vec<(String, String)>,
}

pub fn parse_todo_md(md: &str) -> ParsedMd {
    let mut items: Vec<MdItem> = Vec::new();
    let mut decisions: Vec<(String, bool)> = Vec::new();
    let mut notes: Vec<(String, String)> = Vec::new();
    let mut section = String::new();
    let mut in_backlog = false;
    let mut in_decisions = false;
    // An item runs on through indented and blank lines.
    let mut open: Option<MdItem> = None;
    let mut open_decision: Option<String> = None;
    let close = |open: &mut Option<MdItem>, items: &mut Vec<MdItem>| {
        if let Some(mut it) = open.take() {
            it.text = it.text.trim_end().to_string();
            items.push(it);
        }
    };
    for line in md.lines() {
        let indented = line.starts_with(' ');
        if let Some(it) = open.as_mut() {
            if indented || line.trim().is_empty() {
                it.text.push('\n');
                it.text.push_str(line.trim_start());
                continue;
            }
        }
        close(&mut open, &mut items);
        if let Some(d) = open_decision.as_mut() {
            if indented {
                d.push(' ');
                d.push_str(line.trim());
                continue;
            }
        }
        if let Some(d) = open_decision.take() {
            let done = d.starts_with("~~");
            decisions.push((d, done));
        }
        if let Some(h) = line.strip_prefix("## ").or_else(|| line.strip_prefix("### ")) {
            if line.starts_with("## ") {
                in_backlog = h.starts_with("The numbered backlog") || (in_backlog && !h.starts_with("Product decisions"));
                in_decisions = h.starts_with("Product decisions");
            }
            section = h.trim().to_string();
            continue;
        }
        if in_backlog {
            let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                if let Some(rest) = line[digits.len()..].strip_prefix(". ") {
                    open = Some(MdItem {
                        id: digits.parse().unwrap_or(0),
                        section: section.clone(),
                        text: rest.to_string(),
                        done: rest.starts_with("~~"),
                    });
                }
            } else if let Some(q) = line.strip_prefix('>') {
                // A section's opening note, a blockquote.
                let q = q.strip_prefix(' ').unwrap_or(q);
                match notes.last_mut() {
                    Some((s, n)) if *s == section => {
                        n.push('\n');
                        n.push_str(q);
                    }
                    _ => notes.push((section.clone(), q.to_string())),
                }
            }
        } else if in_decisions {
            if let Some(rest) = line.strip_prefix("- ") {
                open_decision = Some(rest.trim().to_string());
            }
        }
    }
    close(&mut open, &mut items);
    if let Some(d) = open_decision.take() {
        let done = d.starts_with("~~");
        decisions.push((d, done));
    }
    ParsedMd { items, decisions, notes }
}

/// The claim an imported finished item carries, so its status reads "done"
/// like any other. It names no branch or worktree, so it never counts toward
/// the per-branch limit.
const IMPORT_AGENT: &str = "TODO.md import";

fn import_todo_md(conn: &Connection, md: &str) -> Result<(), String> {
    let ParsedMd { items, decisions, notes } = parse_todo_md(md);
    let t = now();
    let tx = immediate(conn)?;
    // Asked again inside the transaction (#178): two exes opening a fresh store at once both saw "not imported" outside it, and the
    // loser failed once on the UNIQUE todo id. The loser now finds the winner's marker here and does nothing.
    let done: Option<String> = tx
        .query_row("SELECT value FROM meta WHERE key='todo_md_imported'", [], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    if done.is_some() {
        return Ok(());
    }
    for (section, note) in &notes {
        tx.execute(
            "INSERT OR REPLACE INTO sections(name, note) VALUES (?1, ?2)",
            params![section, note.trim()],
        )
        .map_err(|e| e.to_string())?;
    }
    let mark_done = |id: i64| {
        tx.execute(
            "INSERT INTO claims(todo_id, agent, worktree_path, branch, state, created_at, ended_at)
             VALUES (?1, ?2, '', '', 'done', ?3, ?3)",
            params![id, IMPORT_AGENT, t],
        )
    };
    for it in &items {
        tx.execute(
            "INSERT INTO todos(id, text, section, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
            params![it.id, it.text, it.section, t],
        )
        .map_err(|e| format!("importing #{}: {e}", it.id))?;
        if it.done {
            mark_done(it.id).map_err(|e| e.to_string())?;
        }
    }
    for (text, done) in &decisions {
        tx.execute(
            "INSERT INTO todos(text, section, created_at, updated_at) VALUES (?1, 'Product decisions, not engineering', ?2, ?2)",
            params![text, t],
        )
        .map_err(|e| e.to_string())?;
        if *done {
            mark_done(tx.last_insert_rowid()).map_err(|e| e.to_string())?;
        }
    }
    tx.execute(
        "INSERT INTO meta(key, value) VALUES ('todo_md_imported', ?1)",
        [format!("{} items + {} decisions at {}", items.len(), decisions.len(), hhmm(t))],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ todos

/// The levels, most urgent first. A todo may also have none ("unset").
const PRIORITIES: [&str; 4] = ["critical", "high", "med", "low"];
const PRIORITY_WORDS: &str = "critical, high, med, low";

fn severity_word(w: &str) -> Option<&'static str> {
    match w {
        "CRITICAL" => Some("critical"),
        "HIGH" => Some("high"),
        "MED" => Some("med"),
        "LOW" => Some("low"),
        _ => None,
    }
}

/// Sort key: critical first, unset last.
fn priority_rank(p: Option<&str>) -> usize {
    p.and_then(|p| PRIORITIES.iter().position(|x| *x == p)).unwrap_or(PRIORITIES.len())
}

/// A todo's priority as its own text states it, or None; never a guess.
/// Three forms: a first line that starts `CRITICAL:`, `HIGH:`, `MED:` or `LOW:`
/// (inside `**` or not); the checklist title `LOW/NIT checklist: <area>` (low);
/// and an "Audit 2026-08-30" section, whose bullets `- ID (MED, CONFIRMED; ...)`
/// give the most urgent severity among them. A severity word anywhere else is
/// prose, not a priority.
pub fn parse_priority(text: &str) -> Option<&'static str> {
    let first = text.lines().next().unwrap_or("").trim_start().trim_start_matches('*').trim_start();
    if let Some((word, _)) = first.split_once(':') {
        if let Some(p) = severity_word(word.trim()) {
            return Some(p);
        }
    }
    if first.starts_with("LOW/NIT checklist") {
        return Some("low");
    }
    let mut best: Option<&'static str> = None;
    let mut in_audit = false;
    for line in text.lines() {
        if line.starts_with("Audit 2026-10-08") {
            in_audit = true;
            continue;
        }
        if !in_audit {
            continue;
        }
        let Some(rest) = line.trim_start().strip_prefix("- ") else { continue };
        let Some(open) = rest.find('(') else { continue };
        let word = rest[open + 1..].split([',', ')']).next().unwrap_or("").trim();
        if let Some(p) = severity_word(word) {
            if priority_rank(Some(p)) < priority_rank(best) {
                best = Some(p);
            }
        }
    }
    best
}

/// A priority argument: a level (any case), or "" for none.
fn level_arg(raw: &str) -> Result<Option<&'static str>, String> {
    let w = raw.trim().to_ascii_lowercase();
    if w.is_empty() {
        return Ok(None);
    }
    PRIORITIES
        .iter()
        .find(|p| **p == w)
        .map(|p| Some(*p))
        .ok_or_else(|| format!("priority must be one of {PRIORITY_WORDS} (an empty string clears it); got '{}'.", raw.trim()))
}

/// A priority filter: any level, "unset", or "any"/"" for no filter.
#[derive(PartialEq)]
enum PrioFilter {
    Any,
    Unset,
    Level(&'static str),
}

fn filter_arg(raw: &str) -> Result<PrioFilter, String> {
    let w = raw.trim().to_ascii_lowercase();
    match w.as_str() {
        "" | "any" => Ok(PrioFilter::Any),
        "unset" => Ok(PrioFilter::Unset),
        _ => PRIORITIES
            .iter()
            .find(|p| **p == w)
            .map(|p| PrioFilter::Level(p))
            .ok_or_else(|| format!("priority must be one of {PRIORITY_WORDS}, unset, or any; got '{}'.", raw.trim())),
    }
}

impl PrioFilter {
    fn keeps(&self, p: Option<&str>) -> bool {
        match self {
            PrioFilter::Any => true,
            PrioFilter::Unset => p.is_none(),
            PrioFilter::Level(l) => p == Some(*l),
        }
    }
}

/// Add the `priority` column to a store made before it existed, and fill it
/// once from what the todos' own text says. Both run under the write lock with
/// the check repeated inside it, so two sessions opening an old store at once
/// do it once.
fn upgrade_priority(conn: &Connection) -> Result<(), String> {
    let has_column = |c: &Connection| -> Result<bool, String> {
        c.query_row("SELECT COUNT(*) FROM pragma_table_info('todos') WHERE name='priority'", [], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
            .map_err(|e| e.to_string())
    };
    if !has_column(conn)? {
        let tx = immediate(conn)?;
        if !has_column(&tx)? {
            tx.execute_batch(
                "ALTER TABLE todos ADD COLUMN priority TEXT CHECK (priority IN ('critical','high','med','low'))",
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn backfill_priority(conn: &Connection) -> Result<(), String> {
    let done = |c: &Connection| -> Result<bool, String> {
        c.query_row("SELECT COUNT(*) FROM meta WHERE key='priority_backfilled'", [], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
            .map_err(|e| e.to_string())
    };
    if done(conn)? {
        return Ok(());
    }
    let tx = immediate(conn)?;
    if !done(&tx)? {
        let rows = collect(&tx, "SELECT id, text FROM todos WHERE priority IS NULL", [], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut set = 0;
        for (id, text) in rows {
            if let Some(p) = parse_priority(&text) {
                tx.execute("UPDATE todos SET priority=?2 WHERE id=?1", params![id, p]).map_err(|e| e.to_string())?;
                set += 1;
            }
        }
        tx.execute(
            "INSERT INTO meta(key, value) VALUES ('priority_backfilled', ?1)",
            [format!("{set} todos at {}", hhmm(now()))],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// A todo's status, derived from its claims (JW): dropped, done (a claim
/// finished done), claimed (an active claim), else open.
fn todo_status(conn: &Connection, id: i64, dropped: bool) -> Result<String, String> {
    if dropped {
        return Ok("dropped".into());
    }
    let done: i64 = conn
        .query_row("SELECT COUNT(*) FROM claims WHERE todo_id=?1 AND state='done'", [id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if done > 0 {
        return Ok("done".into());
    }
    let active: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, agent FROM claims WHERE todo_id=?1 AND state='active' ORDER BY id LIMIT 1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(match active {
        Some((cid, agent)) => format!("claimed by {agent} (claim {cid})"),
        None => "open".into(),
    })
}

/// A write transaction that takes the write lock at once, so a check and the
/// write it guards can't interleave with another session's.
fn immediate(conn: &Connection) -> Result<rusqlite::Transaction<'_>, String> {
    rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())
}

/// The first line of a todo, without markdown emphasis, cut to `max` chars.
fn title(text: &str, max: usize) -> String {
    let first = text.lines().next().unwrap_or("").replace("**", "");
    if first.chars().count() > max {
        format!("{}...", first.chars().take(max).collect::<String>())
    } else {
        first
    }
}

fn add_todo(conn: &Connection, text: &str, section: &str, priority: Option<&str>) -> Result<Value, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("text is required: the todo, first line a short title, then any detail.".into());
    }
    // Named explicitly, else whatever the text says (`**MED: title**`), else none.
    let priority = match priority {
        Some(p) => level_arg(p)?,
        None => parse_priority(text),
    };
    let t = now();
    conn.execute(
        "INSERT INTO todos(text, section, priority, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
        params![text, section.trim(), priority, t],
    )
    .map_err(|e| e.to_string())?;
    let id = conn.last_insert_rowid();
    Ok(reply(format!(
        "Added todo #{id}: {}. Refer to it as #{id} in commits and docs; claim it with claim_add.",
        title(text, 80)
    )))
}

struct TodoRow {
    id: i64,
    text: String,
    section: String,
    dropped: bool,
    priority: Option<String>,
}

fn list_todo(conn: &Connection, paths: &Paths, args: &Args) -> Result<Value, String> {
    if let Some(id) = args.int("id") {
        return get_todo(conn, paths, id);
    }
    let want = args.text("status").unwrap_or("active").trim().to_ascii_lowercase();
    if !["active", "open", "claimed", "done", "dropped", "all", "landed-open"].contains(&want.as_str()) {
        return Err("status must be one of active (open + claimed, the default), open, claimed, done, dropped, all, landed-open (open, and merged to main at least once).".into());
    }
    // What has landed on main, per todo (#1080); a repo with no main says nothing rather than failing the list.
    let landed = landings(&paths.repo).unwrap_or_default();
    let prio = filter_arg(args.text("priority").unwrap_or(""))?;
    let query = args.text("query").map(|q| q.to_lowercase());
    let markdown = args.text("format").map(|f| f.eq_ignore_ascii_case("markdown")).unwrap_or(false);
    let limit = args.int("limit").unwrap_or(if markdown { 100_000 } else { 200 }).max(1) as usize;
    let offset = args.int("offset").unwrap_or(0).max(0) as usize;

    let mut stmt = conn
        .prepare("SELECT id, text, section, dropped_at IS NOT NULL, priority FROM todos ORDER BY id")
        .map_err(|e| e.to_string())?;
    let rows: Vec<TodoRow> = stmt
        .query_map([], |r| {
            Ok(TodoRow { id: r.get(0)?, text: r.get(1)?, section: r.get(2)?, dropped: r.get(3)?, priority: r.get(4)? })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let mut hits: Vec<(TodoRow, String)> = Vec::new();
    for row in rows {
        let status = todo_status(conn, row.id, row.dropped)?;
        let kind = status.split_whitespace().next().unwrap_or("").to_string();
        let keep = match want.as_str() {
            "all" => true,
            "active" => kind == "open" || kind == "claimed",
            "landed-open" => kind == "open" && landed.contains_key(&row.id),
            w => kind == w,
        };
        let matches = query
            .as_deref()
            .map(|q| row.text.to_lowercase().contains(q) || row.section.to_lowercase().contains(q))
            .unwrap_or(true);
        if keep && matches && prio.keeps(row.priority.as_deref()) {
            hits.push((row, status));
        }
    }
    if !markdown {
        // Most urgent first, then by number (the sort is stable).
        hits.sort_by_key(|(r, _)| priority_rank(r.priority.as_deref()));
    }
    let total = hits.len();
    let page: Vec<&(TodoRow, String)> = hits.iter().skip(offset).take(limit).collect();

    if markdown {
        // The export: the whole text, grouped by section, in id order within it.
        let shown = if page.len() == total { String::new() } else { format!(", showing {} from offset {offset}", page.len()) };
        let mut out = format!(
            "# Todos\n\nExported from Storylight's dev store {} ({total} item(s), status: {want}{shown}). \
             The live list is the dev store (todo_list); this is a copy.\n",
            hhmm(now())
        );
        let mut sections: Vec<&str> = Vec::new();
        for (r, _) in &page {
            if !sections.contains(&r.section.as_str()) {
                sections.push(&r.section);
            }
        }
        for s in sections {
            out.push_str(&format!("\n## {}\n\n", if s.is_empty() { "Unsorted" } else { s }));
            if let Some(note) = section_note(conn, s)? {
                out.push_str(&format!("> {}\n\n", note.replace('\n', "\n> ")));
            }
            for (r, status) in page.iter().filter(|(r, _)| r.section == s) {
                let tag = if status == "open" { String::new() } else { format!("[{status}] ") };
                out.push_str(&format!("{}. {tag}{}\n\n", r.id, r.text.replace('\n', "\n   ")));
            }
        }
        return Ok(reply(out));
    }

    let mut out = format!("{total} todo(s), status {want}{}:\n\nid | status | priority | title | section | landed (open todos only: merges to main that name it)\n",
        query.as_deref().map(|q| format!(", matching '{q}'")).unwrap_or_default());
    for (r, status) in &page {
        let lag = if status == "open" { landed.get(&r.id).map(|l| format!(" | {}", landed_words(l))).unwrap_or_default() } else { String::new() };
        out.push_str(&format!(
            "#{} | {status} | {} | {} | {}{lag}\n",
            r.id,
            r.priority.as_deref().unwrap_or("-"),
            title(&r.text, 90),
            r.section
        ));
    }
    if offset + page.len() < total {
        out.push_str(&format!("... {} more: call again with offset {}.\n", total - offset - page.len(), offset + page.len()));
    }
    out.push_str("\nOne todo's full text and claims: todo_list {id}. Export all: {status:'all', format:'markdown'}.\n");
    Ok(reply(out))
}

// ------------------------------------------------------------- landings (#1080)

/// The session that moves `main`, and so the one that closes a todo by its landing. Names are the sessions' own (as with claims), so this is the process's rule, not a lock.
const CODE_REVIEWER: &str = "Code Reviewer";
/// The branch landings are made on.
const TRUNK: &str = "main";

/// What main says about one todo: how many landings name it, and the date of the latest.
type Landed = (usize, String);

/// The todo numbers a commit message names: every `#` followed by digits (`#1080` is 1080 and never 108 or 10809).
fn todo_numbers(message: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let b = message.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'#' {
            let start = i + 1;
            let mut j = start;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > start {
                if let Ok(n) = message[start..j].parse::<i64>() {
                    if !out.contains(&n) {
                        out.push(n);
                    }
                }
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

fn landed_words(l: &Landed) -> String {
    format!("landed {}, last {}", l.0, l.1)
}

/// Landings on main per todo: the first-parent history of `main` (the merges the Code Reviewer made and any direct commit, never a dev's branch commits), each commit
/// counted once for every todo its message names. Read once per head of main and kept (the list asks on every call): a new landing moves the head and so the key.
fn landings(repo: &Path) -> Result<std::collections::HashMap<i64, Landed>, String> {
    type Cache = std::collections::HashMap<PathBuf, (String, std::collections::HashMap<i64, Landed>)>;
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Cache>> = std::sync::OnceLock::new();
    let head = git(repo, &["rev-parse", "--verify", "--quiet", TRUNK])?.trim().to_string();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((h, map)) = cache.lock().map_err(|e| e.to_string())?.get(repo) {
        if *h == head {
            return Ok(map.clone());
        }
    }
    let log = git(repo, &["log", "--first-parent", TRUNK, "--format=%cs%x1f%B%x1e"])?;
    let mut map: std::collections::HashMap<i64, Landed> = std::collections::HashMap::new();
    for rec in log.split('\x1e') {
        let Some((date, body)) = rec.split_once('\x1f') else { continue };
        for n in todo_numbers(body) {
            let e = map.entry(n).or_insert((0, date.trim().to_string())); // newest first: the first date seen is the latest
            e.0 += 1;
        }
    }
    cache.lock().map_err(|e| e.to_string())?.insert(repo.to_path_buf(), (head, map.clone()));
    Ok(map)
}

/// `todo_set {id, done: true, agent: "Code Reviewer", landed: <sha>}` (#1080): the lander closes the todo with the landing. Refused unless the caller is the Code
/// Reviewer, the sha is on main and its message names the todo. Every active claim on it closes as done; a todo nobody claimed gets a closing claim of its own, so the
/// status stays what it always was: derived from claims.
fn close_todo(conn: &Connection, paths: &Paths, args: &Args, id: i64, done: bool) -> Result<Value, String> {
    if !done {
        return Err("A done todo stays done (a closed claim is final). If it was closed by mistake, say so in a new todo; to say it is no longer wanted, drop it.".into());
    }
    let agent = args.text("agent").map(str::trim).unwrap_or("");
    if agent != CODE_REVIEWER {
        return Err(format!("Refused: only the {CODE_REVIEWER} closes a todo by its landing: it is the session that moves main. If you claimed this todo, finish it with claim_set done."));
    }
    if ["text", "section", "priority", "drop"].iter().any(|k| args.get(k).is_some()) {
        return Err("done is passed alone (with agent and landed): it closes the todo and changes nothing else.".into());
    }
    let given = args.req("landed", "the sha of the merge on main that finishes this todo")?;
    let full = git(&paths.repo, &["rev-parse", "--verify", "--quiet", &format!("{given}^{{commit}}")])
        .map(|s| s.trim().to_string())
        .map_err(|_| format!("Refused: {given} is not a commit in this repo."))?;
    let short = &full[..full.len().min(10)];
    git(&paths.repo, &["merge-base", "--is-ancestor", &full, TRUNK]).map_err(|_| format!("Refused: {short} is not on {TRUNK}. Close the todo after the landing, with the sha of the merge."))?;
    let message = git(&paths.repo, &["log", "-1", "--format=%B", &full])?;
    if !todo_numbers(&message).contains(&id) {
        return Err(format!("Refused: the message of {short} does not name #{id}. Close a todo with a landing that says which todo it is (\"closes #{id}\")."));
    }
    if is_dropped(conn, id)? {
        return Err(format!("Refused: todo #{id} was dropped. Restore it first (todo_set drop:false)."));
    }
    if todo_status(conn, id, false)? == "done" {
        return Ok(reply(format!("Todo #{id} is already done; nothing changed.")));
    }
    let t = now();
    let tx = immediate(conn)?;
    let closed = tx
        .execute("UPDATE claims SET state='done', ended_at=?2 WHERE todo_id=?1 AND state='active'", params![id, t])
        .map_err(|e| e.to_string())?;
    let finished: i64 = tx
        .query_row("SELECT COUNT(*) FROM claims WHERE todo_id=?1 AND state='done'", [id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if finished == 0 {
        tx.execute(
            "INSERT INTO claims(todo_id, agent, worktree_path, branch, state, created_at, ended_at) VALUES (?1, ?2, '', ?3, 'done', ?4, ?4)",
            params![id, CODE_REVIEWER, format!("landed {short}"), t],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(reply(format!("Todo #{id} closed by {short}: {closed} active claim(s) finished as done. Status now: done.")))
}

fn section_note(conn: &Connection, section: &str) -> Result<Option<String>, String> {
    conn.query_row("SELECT note FROM sections WHERE name=?1", [section], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())
}

fn get_todo(conn: &Connection, paths: &Paths, id: i64) -> Result<Value, String> {
    let row: Option<TodoRow> = conn
        .query_row("SELECT id, text, section, dropped_at IS NOT NULL, priority FROM todos WHERE id=?1", [id], |r| {
            Ok(TodoRow { id: r.get(0)?, text: r.get(1)?, section: r.get(2)?, dropped: r.get(3)?, priority: r.get(4)? })
        })
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(row) = row else {
        return Err(format!("No todo #{id}. Use todo_list."));
    };
    let status = todo_status(conn, id, row.dropped)?;
    let mut out = format!(
        "#{} | {status} | section: {} | priority: {}\n\n{}\n",
        row.id,
        row.section,
        row.priority.as_deref().unwrap_or("unset"),
        row.text
    );
    if status == "open" {
        if let Some(l) = landings(&paths.repo).unwrap_or_default().get(&id) {
            out.push_str(&format!("\nOn main: {} (git log --first-parent main, '#{id}'). If it is finished, the Code Reviewer closes it: todo_set {{id, done, agent, landed}}.\n", landed_words(l)));
        }
    }
    if let Some(note) = section_note(conn, &row.section)? {
        out.push_str(&format!("\nThe section's note:\n{note}\n"));
    }
    let mut stmt = conn
        .prepare("SELECT id, agent, branch, worktree_path, state, created_at, ended_at FROM claims WHERE todo_id=?1 ORDER BY id")
        .map_err(|e| e.to_string())?;
    let claims: Vec<String> = stmt
        .query_map([id], |r| {
            Ok(format!(
                "claim {} | {} | {} | {} | {} | {} - {}",
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                hhmm(r.get(5)?),
                r.get::<_, Option<i64>>(6)?.map(hhmm).unwrap_or_default()
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    if !claims.is_empty() {
        out.push_str("\nClaims (id | agent | branch | worktree | state | from - to):\n");
        out.push_str(&claims.join("\n"));
        out.push('\n');
    }
    Ok(reply(out))
}

fn update_todo(conn: &Connection, paths: &Paths, args: &Args) -> Result<Value, String> {
    let id = args.int("id").ok_or("id is required: the todo's number (todo_list).")?;
    let exists: bool = conn
        .query_row("SELECT COUNT(*) FROM todos WHERE id=?1", [id], |r| r.get::<_, i64>(0))
        .map_err(|e| e.to_string())?
        > 0;
    if !exists {
        return Err(format!("No todo #{id}. Use todo_list."));
    }
    if let Some(done) = args.bool("done") {
        return close_todo(conn, paths, args, id, done);
    }
    let text = args.text("text").map(str::trim);
    let section = args.text("section").map(str::trim);
    let drop = args.bool("drop");
    let priority = args.text("priority").map(level_arg).transpose()?;
    if text.is_none() && section.is_none() && drop.is_none() && priority.is_none() {
        return Err("Nothing to change: pass text (replaces the whole text), section, priority (critical, high, med, low; \"\" clears it) and/or drop (true drops the item, false restores it). Status comes from claims, not from here.".into());
    }
    if text == Some("") {
        return Err("text can't be empty. To drop the item pass drop: true.".into());
    }
    let t = now();
    let mut did = Vec::new();
    // One transaction: the changes land together or not at all (DVT-19).
    let tx = immediate(conn)?;
    let conn = &*tx;
    if let Some(x) = text {
        conn.execute("UPDATE todos SET text=?2, updated_at=?3 WHERE id=?1", params![id, x, t])
            .map_err(|e| e.to_string())?;
        did.push("text replaced".to_string());
    }
    if let Some(s) = section {
        conn.execute("UPDATE todos SET section=?2, updated_at=?3 WHERE id=?1", params![id, s, t])
            .map_err(|e| e.to_string())?;
        did.push(format!("section '{s}'"));
    }
    if let Some(p) = priority {
        conn.execute("UPDATE todos SET priority=?2, updated_at=?3 WHERE id=?1", params![id, p, t])
            .map_err(|e| e.to_string())?;
        did.push(format!("priority {}", p.unwrap_or("cleared")));
    }
    match drop {
        Some(true) => {
            conn.execute("UPDATE todos SET dropped_at=?2, updated_at=?2 WHERE id=?1", params![id, t])
                .map_err(|e| e.to_string())?;
            did.push("dropped".into());
        }
        Some(false) => {
            conn.execute("UPDATE todos SET dropped_at=NULL, updated_at=?2 WHERE id=?1", params![id, t])
                .map_err(|e| e.to_string())?;
            did.push("restored".into());
        }
        None => {}
    }
    let status = todo_status(conn, id, drop == Some(true) || is_dropped(conn, id)?)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(reply(format!("Todo #{id}: {}. Status now: {}.", did.join(", "), status)))
}

fn is_dropped(conn: &Connection, id: i64) -> Result<bool, String> {
    conn.query_row("SELECT dropped_at IS NOT NULL FROM todos WHERE id=?1", [id], |r| r.get(0))
        .map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ claims

/// Paths compare the way Windows does: separators and case don't matter.
fn norm(p: &str) -> String {
    p.trim().replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// The repo's worktrees: (path, checked-out branch or None when detached).
fn worktrees(repo: &Path) -> Result<Vec<(String, Option<String>)>, String> {
    let out = git(repo, &["worktree", "list", "--porcelain"])?;
    let mut list = Vec::new();
    let mut cur: Option<(String, Option<String>)> = None;
    for line in out.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            if let Some(c) = cur.take() {
                list.push(c);
            }
            cur = Some((p.to_string(), None));
        } else if let Some(b) = line.strip_prefix("branch ") {
            if let Some(c) = cur.as_mut() {
                c.1 = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
            }
        }
    }
    if let Some(c) = cur.take() {
        list.push(c);
    }
    Ok(list)
}

fn create_claim(conn: &Connection, paths: &Paths, args: &Args) -> Result<Value, String> {
    let todo_id = args.int("todo_id").ok_or("todo_id is required (todo_list).")?;
    let agent = args.req("agent", "your session's name, as you sign chat.txt")?;
    let wt = args.req("worktree_path", "your worktree's folder, e.g. <your worktrees folder>\\<name>")?;
    let branch = args.req("branch", "the branch checked out in that worktree, e.g. wt/<name>")?;

    if branch == "main" || branch == "refs/heads/main" {
        return Err("Refused: no claim on main. Make a worktree on its own branch: git worktree add <root>\\<name> -b wt/<name> main, then claim with that branch.".into());
    }
    let root = norm(&paths.worktree_root.to_string_lossy());
    if !norm(wt).starts_with(&format!("{root}/")) {
        return Err(format!(
            "Refused: {wt} is not under the worktree root {}. Worktrees live there, named after the branch minus wt/ (CONTRIBUTING section 1).",
            paths.worktree_root.display()
        ));
    }
    let list = worktrees(&paths.repo)?;
    let Some((_, checked_out)) = list.iter().find(|(p, _)| norm(p) == norm(wt)) else {
        return Err(format!(
            "Refused: {wt} is not a git worktree of {} (git worktree list --porcelain doesn't list it). Create it with git worktree add.",
            paths.repo.display()
        ));
    };
    if !Path::new(wt).is_dir() {
        return Err(format!("Refused: {wt} is listed by git but the folder is gone (git worktree prune clears it)."));
    }
    if checked_out.as_deref() != Some(branch) {
        return Err(format!(
            "Refused: {wt} has {} checked out, not {branch}.",
            checked_out.as_deref().map(|b| format!("branch {b}")).unwrap_or_else(|| "a detached HEAD".into())
        ));
    }

    // The counts and the insert are one transaction, so two sessions racing for
    // the last place can't both get it.
    let tx = immediate(conn)?;
    let todo: Option<bool> = tx
        .query_row("SELECT dropped_at IS NOT NULL FROM todos WHERE id=?1", [todo_id], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(dropped) = todo else {
        return Err(format!("No todo #{todo_id}. Use todo_list, or add one with todo_add."));
    };
    let status = todo_status(&tx, todo_id, dropped)?;
    if status == "dropped" {
        return Err(format!("Refused: todo #{todo_id} was dropped. Restore it first (todo_set drop:false) if it is wanted again."));
    }
    if status == "done" {
        return Err(format!("Refused: todo #{todo_id} is done. If there is more to do, add a new todo (todo_add) that refers to #{todo_id}."));
    }
    if status.starts_with("claimed") {
        return Err(format!("Refused: todo #{todo_id} is already {status}. One active claim per todo; talk to that agent, or pick another."));
    }
    let active: i64 = tx
        .query_row("SELECT COUNT(*) FROM claims WHERE agent=?1 AND state='active'", [agent], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if active >= MAX_ACTIVE_CLAIMS_PER_AGENT {
        let ids = ids_where(&tx, "SELECT id FROM claims WHERE agent=?1 AND state='active' ORDER BY id", agent)?;
        return Err(format!(
            "Refused: {agent} already has {active} active claims (claims {ids}); the limit is {MAX_ACTIVE_CLAIMS_PER_AGENT}. Finish or release one first (claim_set state done|released)."
        ));
    }
    let on_branch: i64 = tx
        .query_row("SELECT COUNT(*) FROM claims WHERE branch=?1", [branch], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if on_branch >= MAX_CLAIMS_PER_BRANCH {
        return Err(format!(
            "Refused: branch {branch} already has {on_branch} claims (every state counts; the limit is {MAX_CLAIMS_PER_BRANCH}). Land it, delete the branch, and start new work on a fresh worktree + branch."
        ));
    }
    let t = now();
    tx.execute(
        "INSERT INTO claims(todo_id, agent, worktree_path, branch, state, created_at) VALUES (?1, ?2, ?3, ?4, 'active', ?5)",
        params![todo_id, agent, wt, branch, t],
    )
    .map_err(|e| e.to_string())?;
    let id = tx.last_insert_rowid();
    tx.commit().map_err(|e| e.to_string())?;
    Ok(reply(format!(
        "Claim {id}: {agent} has todo #{todo_id} on {branch} ({wt}), state active. When finished: claim_set {{id:{id}, agent, state:'done'}}; to give it up: state 'released'."
    )))
}

fn ids_where(conn: &Connection, sql: &str, p: &str) -> Result<String, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let ids: Vec<String> = stmt
        .query_map([p], |r| r.get::<_, i64>(0))
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|i| i.to_string())
        .collect();
    Ok(ids.join(", "))
}

fn update_claim(conn: &Connection, args: &Args) -> Result<Value, String> {
    let id = args.int("id").ok_or("id is required: the claim id (claim_list).")?;
    let agent = args.req("agent", "the agent that made the claim")?;
    let state = args.req("state", "done or released")?;
    let row: Option<(String, String, i64)> = conn
        .query_row("SELECT agent, state, todo_id FROM claims WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((owner, cur, todo_id)) = row else {
        return Err(format!("No claim {id}. Use claim_list."));
    };
    if owner != agent {
        return Err(format!("Refused: claim {id} belongs to {owner}; only the claiming agent can update it."));
    }
    let allowed: &[&str] = if cur == "active" { &["done", "released"] } else { &[] };
    if !allowed.contains(&state) {
        return Err(format!(
            "Refused: claim {id} is {cur}; {cur} -> {state} is not allowed. Allowed from {cur}: {}. done and released are final; to resume work, create a new claim.",
            if allowed.is_empty() { "nothing (final)".to_string() } else { allowed.join(", ") }
        ));
    }
    let n = conn
        .execute("UPDATE claims SET state=?2, ended_at=?3 WHERE id=?1 AND state='active'", params![id, state, now()])
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Err(format!("Claim {id} changed while this update ran; read it again with claim_list."));
    }
    let dropped = is_dropped(conn, todo_id)?;
    Ok(reply(format!("Claim {id}: active -> {state}. Todo #{todo_id} is now {}.", todo_status(conn, todo_id, dropped)?)))
}

fn list_claim(conn: &Connection, args: &Args) -> Result<Value, String> {
    let state = args.text("state").unwrap_or("active").to_ascii_lowercase();
    if !["active", "done", "released", "all"].contains(&state.as_str()) {
        return Err("state must be active (the default), done, released or all.".into());
    }
    let agent = args.text("agent");
    let limit = args.int("limit").unwrap_or(50).max(1);
    let mut stmt = conn
        .prepare(
            "SELECT c.id, c.todo_id, c.agent, c.branch, c.worktree_path, c.state, c.created_at, t.text
             FROM claims c JOIN todos t ON t.id = c.todo_id
             WHERE (?1 = 'all' OR c.state = ?1) AND (?2 IS NULL OR c.agent = ?2) AND c.agent != ?4
             ORDER BY c.id DESC LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<String> = stmt
        .query_map(params![state, agent, limit, IMPORT_AGENT], |r| {
            Ok(format!(
                "{} | #{} {} | {} | {} | {} | {} | {}",
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                title(&r.get::<_, String>(7)?, 50),
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                hhmm(r.get(6)?)
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    if rows.is_empty() {
        return Ok(reply(format!("No {state} claims{}.", agent.map(|a| format!(" by {a}")).unwrap_or_default())));
    }
    Ok(reply(format!(
        "{} {state} claim(s), newest first:\n\nclaim | todo | agent | branch | worktree | state | since\n{}\n",
        rows.len(),
        rows.join("\n")
    )))
}

// ------------------------------------------------------------------ status

fn add_status(conn: &Connection, args: &Args) -> Result<Value, String> {
    let agent = args.req("agent", "your session's name")?;
    let text = args.req("text", "what you are doing, have done, or are waiting on")?;
    conn.execute("INSERT INTO status(agent, text, at) VALUES (?1, ?2, ?3)", params![agent, text, now()])
        .map_err(|e| e.to_string())?;
    Ok(reply(format!("Status {} posted for {agent}.", conn.last_insert_rowid())))
}

fn list_status(conn: &Connection, args: &Args) -> Result<Value, String> {
    // A year at most: a bigger number multiplied into seconds would overflow.
    let minutes = args.int("minutes").unwrap_or(60).clamp(1, 525_600);
    let limit = args.int("limit").unwrap_or(10).max(1);
    let agent = args.text("agent");
    let since = now() - minutes * 60;
    let mut stmt = conn
        .prepare(
            "SELECT id, agent, text, at FROM status WHERE at >= ?1 AND (?2 IS NULL OR agent = ?2)
             ORDER BY id DESC LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<String> = stmt
        .query_map(params![since, agent, limit], |r| {
            Ok(format!("{} | {} | {} | {}", r.get::<_, i64>(0)?, hhmm(r.get(3)?), r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let scope = format!("in the last {minutes} min, at most {limit}");
    if rows.is_empty() {
        return Ok(reply(format!("No status updates {scope}. Widen with minutes / limit.")));
    }
    Ok(reply(format!(
        "{} status update(s) {scope}, newest first:\n\nid | at | agent | text\n{}\n",
        rows.len(),
        rows.join("\n")
    )))
}

// ------------------------------------------------------------------ questions

const QUESTION_STATUSES: [&str; 3] = ["open", "answered", "dropped"];

fn add_question(conn: &Connection, args: &Args) -> Result<Value, String> {
    let agent = args.req("agent", "your session's name")?;
    let text = args.req("text", "the question, or the thing JW is to do")?;
    let kind = args.text("kind").map(str::trim).unwrap_or("");
    if !["do", "decide"].contains(&kind) {
        return Err("kind is required: do (JW does something) or decide (JW picks).".into());
    }
    let todo = args.int("todo");
    if let Some(t) = todo {
        let known: i64 = conn.query_row("SELECT COUNT(*) FROM todos WHERE id=?1", [t], |r| r.get(0)).map_err(|e| e.to_string())?;
        if known == 0 {
            return Err(format!("No todo #{t}. Use todo_list, or leave todo out."));
        }
    }
    let rec = args.text("recommendation").map(str::trim).filter(|r| !r.is_empty());
    conn.execute(
        "INSERT INTO questions(kind, todo_id, text, recommendation, status, asked_by, created) VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6)",
        params![kind, todo, text, rec, agent, now()],
    )
    .map_err(|e| e.to_string())?;
    let id = conn.last_insert_rowid();
    Ok(reply(format!("Added question {id}: {}. Refer to it as {id} when you ask JW; it stays open until question_set records his answer.", title(text, 80))))
}

fn list_question(conn: &Connection, args: &Args) -> Result<Value, String> {
    if let Some(id) = args.int("id") {
        type Row = (String, Option<i64>, String, Option<String>, String, Option<String>, String, Option<String>, i64, Option<i64>);
        let row: Option<Row> = conn
            .query_row(
                "SELECT kind, todo_id, text, recommendation, status, answer, asked_by, answered_by, created, answered_at FROM questions WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((kind, todo, text, rec, status, answer, by, answered_by, created, answered_at)) = row else {
            return Err(format!("No question {id}. Use question_list."));
        };
        let mut out = format!("Question {id} | {status} | {kind}{}\nasked by {by} at {}\n", todo.map(|t| format!(" | todo #{t}")).unwrap_or_default(), hhmm(created));
        if let Some(r) = rec {
            out += &format!("Recommendation: {r}\n");
        }
        if let Some(a) = answer {
            out += &format!(
                "Answer ({} at {}): {a}\n",
                answered_by.unwrap_or_else(|| "-".into()),
                answered_at.map(hhmm).unwrap_or_else(|| "-".into())
            );
        }
        return Ok(reply(format!("{out}\n{text}\n")));
    }
    let status = args.text("status").unwrap_or("open").to_ascii_lowercase();
    if status != "all" && !QUESTION_STATUSES.contains(&status.as_str()) {
        return Err("status must be open (the default), answered, dropped or all.".into());
    }
    let todo = args.int("todo");
    let query = args.text("query").map(|q| format!("%{}%", q.to_lowercase()));
    let limit = args.int("limit").unwrap_or(200).max(1);
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, status, todo_id, text FROM questions
             WHERE (?1 = 'all' OR status = ?1) AND (?2 IS NULL OR todo_id = ?2)
               AND (?3 IS NULL OR lower(text) LIKE ?3 OR lower(COALESCE(answer, '')) LIKE ?3)
             ORDER BY id LIMIT ?4",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<String> = stmt
        .query_map(params![status, todo, query, limit], |r| {
            Ok(format!(
                "{} | {} | {} | {} | {}",
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?.map(|t| format!("#{t}")).unwrap_or_else(|| "-".into()),
                title(&r.get::<_, String>(4)?, 100)
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    if rows.is_empty() {
        return Ok(reply(format!("No {status} questions.")));
    }
    Ok(reply(format!("{} {status} question(s), by number:\n\nid | kind | status | todo | text\n{}\n", rows.len(), rows.join("\n"))))
}

/// Change a question: record JW's answer, reopen, reword, or drop. A second
/// answer is refused unless `reopen` is true, so JW's word is never replaced by
/// accident.
fn update_question(conn: &Connection, args: &Args) -> Result<Value, String> {
    let id = args.int("id").ok_or("id is required: the question's number (question_list).")?;
    let answer = args.text("answer").map(str::trim);
    let text = args.text("text").map(str::trim);
    let rec = args.text("recommendation").map(str::trim);
    let (drop, reopen) = (args.bool("drop"), args.bool("reopen") == Some(true));
    if answer.is_none() && text.is_none() && rec.is_none() && drop.is_none() && !reopen {
        return Err("Nothing to change: pass answer (JW's answer, quoted verbatim), reopen (true allows a second answer, or reopens with none), text, recommendation and/or drop (true drops it, false restores it).".into());
    }
    if answer == Some("") || text == Some("") {
        return Err("answer and text can't be empty.".into());
    }
    let agent = args.req("agent", "your session's name")?;
    let by = args.text("by").map(str::trim).filter(|b| !b.is_empty()).unwrap_or(agent);
    let tx = immediate(conn)?;
    let row: Option<(String, Option<String>, Option<String>)> = tx
        .query_row("SELECT status, answer, answered_by FROM questions WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((mut status, mut ans, mut ans_by)) = row else {
        return Err(format!("No question {id}. Use question_list."));
    };
    let mut did = Vec::new();
    let mut answered_at: Option<i64> = None;
    match drop {
        Some(true) => {
            status = "dropped".into();
            did.push("dropped");
        }
        Some(false) if status == "dropped" => {
            status = if ans.is_some() { "answered".into() } else { "open".into() };
            did.push("restored");
        }
        _ => {}
    }
    if let Some(a) = answer {
        if status == "dropped" {
            return Err(format!("Refused: question {id} is dropped; restore it with drop: false first."));
        }
        if status == "answered" && !reopen {
            return Err(format!(
                "Refused: question {id} is already answered by {}: {}. Pass reopen: true to replace the answer.",
                ans_by.as_deref().unwrap_or("-"),
                title(ans.as_deref().unwrap_or(""), 120)
            ));
        }
        status = "answered".into();
        ans = Some(a.to_string());
        ans_by = Some(by.to_string());
        answered_at = Some(now());
        did.push("answered");
    } else if reopen && status != "open" {
        status = "open".into();
        ans = None;
        ans_by = None;
        did.push("reopened");
    }
    tx.execute(
        "UPDATE questions SET status=?2, answer=?3, answered_by=?4, answered_at=CASE WHEN ?3 IS NULL THEN NULL ELSE COALESCE(?5, answered_at) END,
                text=COALESCE(?6, text), recommendation=COALESCE(?7, recommendation) WHERE id=?1",
        params![id, status, ans, ans_by, answered_at, text, rec.map(|r| r.to_string())],
    )
    .map_err(|e| e.to_string())?;
    if text.is_some() {
        did.push("text replaced");
    }
    if rec.is_some() {
        did.push("recommendation replaced");
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(reply(format!("Question {id}: {}. Status now: {status}.", did.join(", "))))
}

// ------------------------------------------------------------------ build lease

/// Bring the leases up to `now`, replaying what happened since the last look
/// in time order, so WHO holds and WHO lapsed doesn't depend on when someone next calls (WHEN a late-promoted lease ends does: its
/// estimate starts from the later of the freed moment and now, never back-dated, 16834c2 and DECISIONS-TO-REVIEW): a
/// holding lease lapses at its estimate or [`HOLD_IDLE_SECS`] after its agent
/// last checked in, whichever is first (`expired`), and its place goes, at that
/// moment, to the first waiter still live then; a waiter whose agent has been
/// silent for [`WAIT_TIMEOUT_SECS`] ends `timed_out` at that deadline.
fn tick(conn: &Connection, max: u32) -> Result<(), String> {
    let t = now();
    let (warm, cold) = hold_caps(conn);
    loop {
        // A holding lease also lapses at its hold cap, unless a `lease-run` is
        // running its command right now: that process stops its own child at the
        // cap and then releases the place (see CAP_AT and LEASE_RUNS_TABLE).
        let lapse: Option<(i64, i64, bool)> = conn
            .query_row(
                &format!(
                    "SELECT id, MIN(expires_at, COALESCE(seen_at, started_at) + ?2, {CAP_AT}) AS lapse,
                            {CAP_AT} < MIN(expires_at, COALESCE(seen_at, started_at) + ?2) AS capped
                     FROM leases
                     WHERE state='holding' AND MIN(expires_at, COALESCE(seen_at, started_at) + ?2, {CAP_AT}) <= ?1
                     ORDER BY lapse, id LIMIT 1"
                ),
                params![t, HOLD_IDLE_SECS, warm, cold],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let silent: Option<(i64, i64)> = conn
            .query_row(
                "SELECT id, COALESCE(seen_at, created_at) + ?2 AS deadline FROM leases
                 WHERE state='waiting' AND COALESCE(seen_at, created_at) + ?2 <= ?1 ORDER BY deadline, id LIMIT 1",
                params![t, WAIT_TIMEOUT_SECS],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        match (lapse, silent) {
            (None, None) => break,
            (Some((id, at, capped)), s) if s.map_or(true, |(_, deadline)| at < deadline) => {
                conn.execute("UPDATE leases SET state='expired', ended_at=?2, capped=?3 WHERE id=?1", params![id, at, capped as i64])
                    .map_err(|e| e.to_string())?;
                if capped {
                    post_cap_status(conn, id, warm, cold, at)?;
                }
                promote(conn, max, at)?;
            }
            (_, Some((id, deadline))) => {
                conn.execute("UPDATE leases SET state='timed_out', ended_at=?2 WHERE id=?1", params![id, deadline])
                    .map_err(|e| e.to_string())?;
            }
            (Some(_), None) => unreachable!("a lapse with no timeout is taken by the arm above"),
        }
    }
    promote(conn, max, t)
}

/// When a holding lease reaches its hold cap, in seconds since the epoch: its
/// start plus the warm or cold cap (`?3` and `?4` in the query), or never while
/// a `lease-run` is running a command under it.
const CAP_AT: &str = "(CASE WHEN EXISTS (SELECT 1 FROM lease_runs r WHERE r.lease_id = leases.id AND r.ended_at IS NULL)
                           THEN 9223372036854775807
                           ELSE started_at + CASE cold WHEN 0 THEN ?3 ELSE ?4 END END)";

/// The hold caps in seconds, (warm, cold), from the store's meta (minutes,
/// fractions allowed: a test sets a few seconds), or the defaults.
fn hold_caps(conn: &Connection) -> (i64, i64) {
    let get = |key: &str, default: i64| -> i64 {
        let min = conn
            .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|m| *m > 0.0)
            .unwrap_or(default as f64);
        ((min * 60.0).round() as i64).max(1)
    };
    (get("max_hold_warm_min", DEFAULT_HOLD_WARM_MIN), get("max_hold_cold_min", DEFAULT_HOLD_COLD_MIN))
}

/// A cap as minutes for a message: "20", or "0.5" for a short test cap.
fn cap_min(secs: i64) -> String {
    if secs % 60 == 0 {
        (secs / 60).to_string()
    } else {
        format!("{:.1}", secs as f64 / 60.0)
    }
}

/// A lease held without `lease-run` had nothing to stop at its cap, so its place
/// was freed; say so in the status feed, naming the holder, so the Code Reviewer
/// sees who held a place that long.
fn post_cap_status(conn: &Connection, id: i64, warm: i64, cold: i64, at: i64) -> Result<(), String> {
    let (agent, command, is_cold): (String, String, i64) = conn
        .query_row("SELECT agent, command, cold FROM leases WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(|e| e.to_string())?;
    let cap = if is_cold != 0 { cold } else { warm };
    conn.execute(
        "INSERT INTO status(agent, text, at) VALUES ('dev tools', ?1, ?2)",
        params![
            format!(
                "Lease {id} ({agent}, {}, \"{command}\") reached its {}-min hold cap and was not running under lease-run, so its place was freed. Run builds through `storylight-dev-mcp lease-run`.",
                if is_cold != 0 { "cold" } else { "warm" },
                cap_min(cap)
            ),
            at
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// The text the dev sees on a lease that yielded.
const YIELD_WHY: &str = "yielded to JW's build";

/// Every holding lease that is not JW's yields to the JW lease waiting at the head of the queue (#721): it ends `released`
/// with `yielded_to` naming its replacement, a new waiting lease for the same agent, worktree and command, which sorts by
/// the yielded lease's own place (`order_id`), so it sits right after the JW lease(s) and ahead of later arrivals. A
/// `lease-run` under the yielded lease sees it end and stops its command; a holder not under lease-run is told on its next
/// check-in, and its place is free now. Returns how many yielded.
fn yield_to_jw(conn: &Connection, at: i64) -> Result<usize, String> {
    let rows: Vec<i64> = {
        let mut st = conn
            .prepare("SELECT id FROM leases WHERE state='holding' AND jw=0 ORDER BY COALESCE(order_id, id), id")
            .map_err(|e| e.to_string())?;
        let ids = st.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        ids
    };
    let t = at.max(now());
    for id in &rows {
        conn.execute(
            "INSERT INTO leases(agent, worktree_path, command, estimate_min, state, created_at, seen_at, cold, jw, order_id)
             SELECT agent, worktree_path, command, estimate_min, 'waiting', ?2, ?2, cold, 0, COALESCE(order_id, id) FROM leases WHERE id=?1",
            params![id, t],
        )
        .map_err(|e| e.to_string())?;
        let new = conn.last_insert_rowid();
        conn.execute("UPDATE leases SET state='released', ended_at=?2, yielded_to=?3 WHERE id=?1", params![id, t, new])
            .map_err(|e| e.to_string())?;
    }
    Ok(rows.len())
}

/// The leaf of a worktree path: `green` is JW's build worktree (the same test build.ps1 uses).
fn worktree_leaf(path: &str) -> &str {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("")
}

/// Fill free places at time `at`, first come first served, from the waiters
/// that existed and were still live then. A `timed_out` lease is not waiting,
/// so it is never promoted. A promoted lease starts holding, and its estimate
/// and its silence limit run, from now at the earliest: a place that freed
/// while nobody was looking is not already used up by the time its agent sees
/// it holding, and it is not reported as held for hours when nobody was there.
fn promote(conn: &Connection, max: u32, at: i64) -> Result<(), String> {
    let starts = at.max(now());
    loop {
        let holding: i64 = conn
            .query_row("SELECT COUNT(*) FROM leases WHERE state='holding'", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if holding >= max as i64 {
            // Every place is taken: a live JW lease waiting is the head, and the dev leases that hold yield to it (#721).
            let jw_waiting: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM leases WHERE state='waiting' AND jw=1 AND created_at <= ?1 AND COALESCE(seen_at, created_at) + ?2 > ?1",
                    params![at, WAIT_TIMEOUT_SECS],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            if jw_waiting > 0 && yield_to_jw(conn, at)? > 0 {
                continue;
            }
            return Ok(());
        }
        // The live waiters, in order: JW's leases first (#721), then first come, first served; a lease that yielded and was
        // queued again counts from its first place.
        let waiting = "SELECT id, estimate_min, cold, jw FROM leases
                 WHERE state='waiting' AND created_at <= ?1 AND COALESCE(seen_at, created_at) + ?2 > ?1";
        let row = |r: &rusqlite::Row| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)? != 0, r.get::<_, i64>(3)? != 0));
        let next: Option<(i64, i64, bool, bool)> = conn
            .query_row(&format!("{waiting} ORDER BY jw DESC, COALESCE(order_id, id), id LIMIT 1"), params![at, WAIT_TIMEOUT_SECS], row)
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(head) = next else { return Ok(()) };
        // A cold build uses every core (JW, 2026-09-13: "a cold build always runs
        // alone", #606): while a cold lease holds, no other lease does, and a cold
        // lease starts holding only when none does. Warm leases hold together, up
        // to the places. Only the head is ever admitted (#607, the Tech Lead): a
        // cold head that waits for warm holders keeps its place in line, so no
        // new warm lease passes it (chained warm leases would starve it); the
        // warm holders already running are never pre-empted, and the queue flows
        // again when the cold build ends. The head is checked again every time a
        // place frees.
        let cold_holder: i64 = conn
            .query_row("SELECT COUNT(*) FROM leases WHERE state='holding' AND cold=1", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let blocked = if head.2 { holding > 0 } else { cold_holder > 0 };
        if blocked {
            // JW's build never waits behind a dev's (#721): while a JW lease is the head and cannot start, every dev lease
            // that holds yields (it ends, and an identical one is queued in its old place). Never to another JW lease, and
            // only for a lease that is waiting (the head is a live waiter). Then look again: the places are free now.
            if head.3 && yield_to_jw(conn, at)? > 0 {
                continue;
            }
            return Ok(());
        }
        let (id, est, _, _) = head;
        // Conditional on a free place, checked in the same statement, so the
        // count above can never be acted on stale.
        let promoted = conn
            .execute(
                "UPDATE leases SET state='holding', started_at=?2, seen_at=?2, expires_at=?3
                 WHERE id=?1 AND state='waiting' AND (SELECT COUNT(*) FROM leases WHERE state='holding') < ?4",
                params![id, starts, starts + est * 60, max],
            )
            .map_err(|e| e.to_string())?;
        if promoted == 0 {
            return Ok(());
        }
    }
}

/// The agent a call is made by, for checking in: the `agent` argument of
/// every dev tool except the two lists where `agent` is only a filter that
/// any session may pass.
fn caller<'a>(name: &str, args: &Args<'a>) -> Option<&'a str> {
    match name {
        "status_list" | "claim_list" => None,
        _ => args.text("agent").map(str::trim).filter(|a| !a.is_empty()),
    }
}

/// Record that `agent` is still around: its waiting lease keeps its place for
/// another [`WAIT_TIMEOUT_SECS`], its holding lease for another
/// [`HOLD_IDLE_SECS`] (never past its estimate). A lease already past its
/// deadline stays as it is (the next `tick` ends it).
fn check_in(conn: &Connection, agent: &str) -> Result<(), String> {
    let t = now();
    conn.execute(
        "UPDATE leases SET seen_at=?2 WHERE agent=?1 AND (
           (state='waiting' AND COALESCE(seen_at, created_at) + ?3 > ?2) OR
           (state='holding' AND COALESCE(seen_at, started_at) + ?4 > ?2 AND expires_at > ?2))",
        params![agent, t, WAIT_TIMEOUT_SECS, HOLD_IDLE_SECS],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// How many live waiting leases come before lease `id` in the queue: JW's first, then by place (#721).
fn waiting_ahead(conn: &Connection, id: i64) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM leases o, leases me WHERE me.id=?1 AND o.state='waiting' AND o.id <> me.id AND
           (o.jw > me.jw OR (o.jw = me.jw AND (COALESCE(o.order_id, o.id) < COALESCE(me.order_id, me.id)
                                               OR (COALESCE(o.order_id, o.id) = COALESCE(me.order_id, me.id) AND o.id < me.id))))",
        [id],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

fn estimate(args: &Args) -> Result<Option<i64>, String> {
    match args.int("estimate_min") {
        None => Ok(None),
        Some(m) if (1..=240).contains(&m) => Ok(Some(m)),
        Some(m) => Err(format!("estimate_min {m} is out of range: 1 to 240 minutes. Estimate generously; renew with build_lease_set.")),
    }
}

fn lease_line(conn: &Connection, id: i64) -> Result<String, String> {
    #[allow(clippy::type_complexity)]
    let (agent, state, cmd, started, expires, wt, seen, ended): (
        String,
        String,
        String,
        Option<i64>,
        Option<i64>,
        String,
        i64,
        Option<i64>,
    ) = conn
        .query_row(
            "SELECT agent, state, command, started_at, expires_at, worktree_path, COALESCE(seen_at, created_at), ended_at
             FROM leases WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
        )
        .map_err(|e| e.to_string())?;
    let (cold, capped, jw, yielded_to): (bool, bool, bool, Option<i64>) = conn
        .query_row("SELECT cold, capped, jw, yielded_to FROM leases WHERE id=?1", [id], |r| {
            Ok((r.get::<_, i64>(0)? != 0, r.get::<_, i64>(1)? != 0, r.get::<_, i64>(2)? != 0, r.get(3)?))
        })
        .map_err(|e| e.to_string())?;
    let (warm_cap, cold_cap) = hold_caps(conn);
    let cap = if cold { cold_cap } else { warm_cap };
    let kind = if cold { "cold" } else { "warm" };
    let when = match state.as_str() {
        "holding" => {
            let estimate_end = expires.unwrap_or(0);
            let silence_end = seen + HOLD_IDLE_SECS;
            let cap_end = started.unwrap_or(0) + cap;
            let running: i64 = conn
                .query_row("SELECT COUNT(*) FROM lease_runs WHERE lease_id=?1 AND ended_at IS NULL", [id], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            let (lapse, why) = if cap_end < estimate_end && cap_end < silence_end {
                if running > 0 {
                    (cap_end, format!("lease-run stops its command at the {}-min {kind} cap", cap_min(cap)))
                } else {
                    (cap_end, format!("is freed at the {}-min {kind} cap", cap_min(cap)))
                }
            } else if estimate_end <= silence_end {
                (estimate_end, "expires".to_string())
            } else {
                (silence_end, format!("lapses unless {agent} checks in"))
            };
            format!(
                "since {}, {why} {} (in {} min)",
                started.map(hhmm).unwrap_or_default(),
                hhmm(lapse),
                ((lapse - now()) as f64 / 60.0).ceil() as i64
            )
        }
        "waiting" => {
            let ahead = waiting_ahead(conn, id)?;
            format!(
                "position {} in the queue; times out {} unless {agent} checks in",
                ahead + 1,
                hhmm(seen + WAIT_TIMEOUT_SECS)
            )
        }
        "released" if yielded_to.is_some() => format!(
            "released {}: {YIELD_WHY}; lease {} is queued in its place (run again once it holds)",
            ended.map(hhmm).unwrap_or_default(),
            yielded_to.unwrap_or(0)
        ),
        "timed_out" => format!(
            "timed out {}: no check-in for {} min while waiting",
            ended.map(hhmm).unwrap_or_default(),
            WAIT_TIMEOUT_SECS / 60
        ),
        "expired" if capped => format!(
            "over cap, freed {}: held {} min, the {kind} cap is {} min, and it was not running under lease-run",
            ended.map(hhmm).unwrap_or_default(),
            cap_min(ended.unwrap_or(0) - started.unwrap_or(0)),
            cap_min(cap)
        ),
        "released" if capped => format!(
            "released {}: lease-run stopped its command at the {}-min {kind} cap",
            ended.map(hhmm).unwrap_or_default(),
            cap_min(cap)
        ),
        "expired" if ended.is_some_and(|e| expires.is_some_and(|x| e < x)) => format!(
            "lapsed {}: no check-in from {agent} for {} min",
            ended.map(hhmm).unwrap_or_default(),
            HOLD_IDLE_SECS / 60
        ),
        "expired" => format!("lapsed at its estimate {}", ended.map(hhmm).unwrap_or_default()),
        _ => String::new(),
    };
    let when = if state == "holding" || state == "waiting" {
        format!("{when} [{}{}]", if cold { "cold" } else { "warm" }, if jw { ", JW" } else { "" })
    } else {
        when
    };
    Ok(format!("{id} | {agent} | {state} | {when} | {cmd} | {wt}"))
}

fn create_lease(conn: &Connection, max: u32, args: &Args) -> Result<Value, String> {
    let agent = args.req("agent", "your session's name")?;
    let wt = args.req("worktree_path", "the folder the build runs in")?;
    let cmd = args.req("command", "the cargo command you will run, e.g. cargo test -j 2 -p storylight")?;
    let est = estimate(args)?.ok_or("estimate_min is required: how long the command will take, generously (a cold -j 2 build is ~13 min before tests).")?;
    if let Some(free) = free_bytes(wt) {
        if free < LEASE_MIN_FREE_BYTES {
            return Err(format!(
                "Refused: only {:.1} GB is free on the drive of {wt}, under the {} GB a build needs (C: hit 0 bytes free on 2026-10-27, #633). Free space first: `scripts/worktree.cmd done <name>` removes the target folder of a worktree that has landed.",
                free as f64 / (1u64 << 30) as f64,
                LEASE_MIN_FREE_BYTES >> 30
            ));
        }
    }
    let tx = immediate(conn)?;
    tick(&tx, max)?;
    let live: Option<(i64, String)> = tx
        .query_row(
            "SELECT id, state FROM leases WHERE agent=?1 AND state IN ('holding','waiting') ORDER BY id LIMIT 1",
            [agent],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some((id, state)) = live {
        return Err(format!(
            "Refused: {agent} already has lease {id} ({state}). Renew it with build_lease_set {{id:{id}, agent, estimate_min}}, or release it first."
        ));
    }
    // JW's build (#721): the green worktree's lease, or one asked for with `for_jw` (the Code Reviewer's call), goes first.
    let jw = args.bool("for_jw").unwrap_or(false) || worktree_leaf(wt).eq_ignore_ascii_case("green");
    tx.execute(
        "INSERT INTO leases(agent, worktree_path, command, estimate_min, state, created_at, seen_at, cold, jw) VALUES (?1, ?2, ?3, ?4, 'waiting', ?5, ?5, ?6, ?7)",
        params![agent, wt, cmd, est, now(), args.bool("cold").unwrap_or(true) as i64, jw as i64],
    )
    .map_err(|e| e.to_string())?;
    let id = tx.last_insert_rowid();
    tick(&tx, max)?;
    let line = lease_line(&tx, id)?;
    let state: String = tx.query_row("SELECT state FROM leases WHERE id=?1", [id], |r| r.get(0)).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    let next = if state == "holding" {
        let (warm, cold) = hold_caps(conn);
        let cold_flag = args.bool("cold").unwrap_or(true);
        format!("You hold the build lease: run your command now. It lapses at its estimate, or {} min after your last dev-tool call naming you as agent, and never holds longer than {} min ({}): run long commands through `storylight-dev-mcp lease-run --agent <you> -- <command>`, which checks you in while it runs and stops the command at the cap (exit {LEASE_CAP_EXIT}). Release the lease when done (state:'released').", HOLD_IDLE_SECS / 60, cap_min(if cold_flag { cold } else { warm }), if cold_flag { "cold" } else { "warm" })
    } else {
        format!(
            "Every place is taken (max concurrent builds). Poll build_lease_list {{agent:'{agent}'}}; your lease starts holding by itself when it reaches the front and a place frees up. Don't build until it says holding. Each poll naming you (or any dev-tool call with you as agent) is a check-in: after {} min without one, a waiting lease ends timed_out, which is final. To wait without polling by hand, run `storylight-dev-mcp lease-wait --agent <you>` in the background: it checks you in every minute and exits when the lease holds.",
            WAIT_TIMEOUT_SECS / 60
        )
    };
    Ok(reply(format!("lease | agent | state | when | command | worktree\n{line}\n\n{next}")))
}

fn update_lease(conn: &Connection, max: u32, args: &Args) -> Result<Value, String> {
    let id = args.int("id").ok_or("id is required: the lease id (build_lease_list).")?;
    let agent = args.req("agent", "the agent that took the lease")?;
    let est = estimate(args)?;
    let state = args.text("state").map(str::trim);
    if est.is_none() && state.is_none() {
        return Err("Pass state:'released' to give the lease up, and/or estimate_min to renew it (it then expires that many minutes from now).".into());
    }
    let tx = immediate(conn)?;
    tick(&tx, max)?;
    let row: Option<(String, String)> = tx
        .query_row("SELECT agent, state FROM leases WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((owner, cur)) = row else {
        return Err(format!("No lease {id}. Use build_lease_list."));
    };
    if owner != agent {
        return Err(format!("Refused: lease {id} belongs to {owner}; only the agent that took it can update it."));
    }
    if cur == "expired" || cur == "released" || cur == "timed_out" {
        let capped: bool = tx
            .query_row("SELECT capped FROM leases WHERE id=?1", [id], |r| Ok(r.get::<_, i64>(0)? != 0))
            .map_err(|e| e.to_string())?;
        let why = match cur.as_str() {
            "expired" if capped => " (it reached its hold cap, and a renewal cannot go past it: run builds through lease-run, which stops them at the cap)".to_string(),
            "expired" => " (it lapsed at its estimate, or its agent made no dev-tool call for a while)".to_string(),
            "timed_out" => format!(" (it waited {} min with no check-in from its agent)", WAIT_TIMEOUT_SECS / 60),
            _ => String::new(),
        };
        return Err(format!(
            "Refused: lease {id} is {cur}{why}, which is final. Create a new lease (build_lease_add); it joins the queue like anyone else's."
        ));
    }
    let t = now();
    match state {
        None => {}
        Some("released") => {
            tx.execute("UPDATE leases SET state='released', ended_at=?2 WHERE id=?1", params![id, t])
                .map_err(|e| e.to_string())?;
        }
        Some(s) => {
            return Err(format!("Refused: {cur} -> {s} is not allowed. Allowed from {cur}: released (holding and waiting move on by themselves)."));
        }
    }
    if let (Some(m), None) = (est, state) {
        if cur == "holding" {
            tx.execute("UPDATE leases SET estimate_min=?2, expires_at=?3 WHERE id=?1", params![id, m, t + m * 60])
                .map_err(|e| e.to_string())?;
        } else {
            tx.execute("UPDATE leases SET estimate_min=?2 WHERE id=?1", params![id, m])
                .map_err(|e| e.to_string())?;
        }
    }
    tick(&tx, max)?;
    let line = lease_line(&tx, id)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(reply(format!("lease | agent | state | when | command | worktree\n{line}")))
}

fn list_lease(conn: &Connection, max: u32, args: &Args) -> Result<Value, String> {
    // A poll can promote a waiter, so it writes under the same lock as a create
    // or an update: two polls at once can't both fill the one free place.
    let tx = immediate(conn)?;
    tick(&tx, max)?;
    let out = list_lease_lines(&tx, max, args)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(out)
}

fn list_lease_lines(conn: &Connection, max: u32, args: &Args) -> Result<Value, String> {
    let all = args.bool("all").unwrap_or(false);
    let sql = if all {
        "SELECT id FROM leases ORDER BY id DESC LIMIT 50"
    } else {
        "SELECT id FROM leases WHERE state IN ('holding','waiting') ORDER BY state='waiting', id"
    };
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let ids: Vec<i64> = stmt
        .query_map([], |r| r.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let holding: i64 = conn
        .query_row("SELECT COUNT(*) FROM leases WHERE state='holding'", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let mut out = format!("Build leases: {holding} of {max} place(s) taken (max concurrent builds, Settings > Advanced).\n");
    if ids.is_empty() {
        out.push_str(if all { "No leases yet.\n" } else { "Nobody holds or waits: build_lease_add starts holding at once.\n" });
        return Ok(reply(out));
    }
    out.push_str("\nlease | agent | state | when | command | worktree\n");
    for id in ids {
        out.push_str(&lease_line(conn, id)?);
        out.push('\n');
    }
    Ok(reply(out))
}

// ------------------------------------------------------------------ schema numbers

/// The catalog schema version that has shipped: `CURRENT_VERSION` in
/// `crates/catalog/src/schema.rs` on `main`. Read from git, not compiled in,
/// so this crate needs no catalog and a copy of the server that is older than
/// the app still answers with today's number.
pub fn shipped_schema(repo: &Path) -> Result<i64, String> {
    let src = git(repo, &["show", "main:crates/catalog/src/schema.rs"])
        .map_err(|e| format!("could not read the shipped schema version from main: {e}"))?;
    src.lines()
        .find_map(|l| l.trim().strip_prefix("pub const CURRENT_VERSION: i64 =")?.trim().trim_end_matches(';').trim().parse().ok())
        .ok_or_else(|| "crates/catalog/src/schema.rs on main has no `pub const CURRENT_VERSION: i64 = N;` line.".to_string())
}

fn create_schema_claim(conn: &Connection, paths: &Paths, args: &Args) -> Result<Value, String> {
    let number = args.int("number").ok_or("number is required: the catalog schema version you will migrate to.")?;
    let agent = args.req("agent", "your session's name")?;
    let todo_id = args.int("todo_id");
    let shipped = shipped_schema(&paths.repo)?;
    if number <= shipped {
        return Err(format!("Refused: schema v{number} has shipped (main is at v{shipped}). Claim v{} or later.", shipped + 1));
    }
    let taken: Option<(String, String)> = conn
        .query_row(
            "SELECT agent, state FROM schema_claims WHERE number=?1 AND state IN ('claimed','landed')",
            [number],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some((who, st)) = taken {
        return Err(format!("Refused: schema v{number} is already {st} by {who}. Take the next free number (schema_claim_list)."));
    }
    // The unique index on live numbers makes a race lose here, not twice.
    conn.execute(
        "INSERT INTO schema_claims(number, agent, todo_id, state, claimed_at) VALUES (?1, ?2, ?3, 'claimed', ?4)",
        params![number, agent, todo_id, now()],
    )
    .map_err(|e| match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
            format!("Refused: schema v{number} was just claimed by someone else ({e}). Use schema_claim_list.")
        }
        other => format!("Could not claim schema v{number}: {other}"),
    })?;
    Ok(reply(format!(
        "Schema v{number} claimed by {agent}. When the migration lands on main: schema_claim_set {{number:{number}, agent, state:'landed'}}; if you give it up: 'released'."
    )))
}

fn update_schema_claim(conn: &Connection, args: &Args) -> Result<Value, String> {
    let number = args.int("number").ok_or("number is required.")?;
    let agent = args.req("agent", "the agent that claimed it")?;
    let state = args.req("state", "landed or released")?;
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, agent FROM schema_claims WHERE number=?1 AND state='claimed'",
            [number],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((id, owner)) = row else {
        return Err(format!("No open claim on schema v{number} (claimed is the only state that changes). Use schema_claim_list."));
    };
    if owner != agent {
        return Err(format!("Refused: schema v{number} is claimed by {owner}; only that agent can update it."));
    }
    if state != "landed" && state != "released" {
        return Err(format!("Refused: claimed -> {state} is not allowed. Allowed from claimed: landed, released. Both are final."));
    }
    // Guarded again in the UPDATE itself (#178): the look-up above and this write are two statements, and a claim another call ended
    // in between must not be changed a second time.
    let changed = conn
        .execute("UPDATE schema_claims SET state=?2, ended_at=?3 WHERE id=?1 AND state='claimed'", params![id, state, now()])
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err(format!("Refused: schema v{number} was updated by another call just now (claimed is the only state that changes). Use schema_claim_list."));
    }
    Ok(reply(format!("Schema v{number}: claimed -> {state}.")))
}

fn list_schema_claim(conn: &Connection, paths: &Paths) -> Result<Value, String> {
    let mut stmt = conn
        .prepare("SELECT number, agent, todo_id, state, claimed_at FROM schema_claims ORDER BY number DESC, id DESC LIMIT 30")
        .map_err(|e| e.to_string())?;
    let rows: Vec<String> = stmt
        .query_map([], |r| {
            Ok(format!(
                "v{} | {} | {} | {} | {}",
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?.map(|t| format!("#{t}")).unwrap_or_else(|| "-".into()),
                r.get::<_, String>(3)?,
                hhmm(r.get(4)?)
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let mut out = format!(
        "The catalog schema on main is v{}; the next free number is the lowest above it not claimed or landed below.\n",
        shipped_schema(&paths.repo)?
    );
    if rows.is_empty() {
        out.push_str("No schema claims yet.\n");
    } else {
        out.push_str(&format!("\nnumber | agent | todo | state | claimed\n{}\n", rows.join("\n")));
    }
    Ok(reply(out))
}

// ------------------------------------------------------------------ dispatch

fn reply(body: String) -> Value {
    json!({ "content": [{ "type": "text", "text": body }] })
}

/// The arguments of one tool call.
pub struct Args<'a>(pub Option<&'a Value>);

impl<'a> Args<'a> {
    fn get(&self, k: &str) -> Option<&'a Value> {
        self.0.and_then(|a| a.get(k)).filter(|v| !v.is_null())
    }
    fn text(&self, k: &str) -> Option<&'a str> {
        self.get(k).and_then(Value::as_str)
    }
    fn int(&self, k: &str) -> Option<i64> {
        self.get(k).and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().trim_start_matches('#').parse().ok())))
    }
    fn bool(&self, k: &str) -> Option<bool> {
        self.get(k).and_then(Value::as_bool)
    }
    /// A required, non-empty string, or an error saying what it is.
    fn req(&self, k: &str, what: &str) -> Result<&'a str, String> {
        match self.text(k).map(str::trim) {
            Some(s) if !s.is_empty() => Ok(s),
            _ => Err(format!("{k} is required: {what}.")),
        }
    }
}

/// Answer one dev tool call. Whether dev mode is on is the caller's
/// business (the app checks it; the standalone server has no such check).
pub fn call(s: &DevSettings, name: &str, args: Option<&Value>) -> Result<Value, String> {
    let s = s.normalised();
    let paths = resolve(&s)?;
    call_at(&paths, s.max_builds, name, args)
}

/// How many build leases may hold at once: the store's own `max_builds` (so the
/// app, which writes it, and every server read one number) or `default`.
fn max_builds_of(conn: &Connection, default: u32) -> u32 {
    conn.query_row("SELECT value FROM meta WHERE key='max_builds'", [], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(default)
        .clamp(1, MAX_BUILDS_CAP)
}

/// [`call`] with the paths already worked out, for a caller that resolved them
/// itself (the standalone server, which words a resolve failure its own way).
pub fn call_at(paths: &Paths, default_max_builds: u32, name: &str, args: Option<&Value>) -> Result<Value, String> {
    let conn = open(&paths.db)?;
    let max_builds = max_builds_of(&conn, default_max_builds);
    let args = Args(args);
    if let Some(agent) = caller(name, &args) {
        check_in(&conn, agent)?;
    }
    match name {
        "todo_add" => add_todo(&conn, args.text("text").unwrap_or(""), args.text("section").unwrap_or(""), args.text("priority")),
        "todo_list" => list_todo(&conn, paths, &args),
        "todo_set" => update_todo(&conn, paths, &args),
        "claim_add" => create_claim(&conn, paths, &args),
        "claim_set" => update_claim(&conn, &args),
        "claim_list" => list_claim(&conn, &args),
        "status_add" => add_status(&conn, &args),
        "status_list" => list_status(&conn, &args),
        "question_add" => add_question(&conn, &args),
        "question_list" => list_question(&conn, &args),
        "question_set" => update_question(&conn, &args),
        "build_lease_add" => create_lease(&conn, max_builds, &args),
        "build_lease_set" => update_lease(&conn, max_builds, &args),
        "build_lease_list" => list_lease(&conn, max_builds, &args),
        "schema_claim_add" => create_schema_claim(&conn, paths, &args),
        "schema_claim_set" => update_schema_claim(&conn, &args),
        "schema_claim_list" => list_schema_claim(&conn, paths),
        _ => Err(format!("Unknown dev tool {name}. tools/list shows the dev tools.")),
    }
}

/// Where an agent's newest build lease stands, after one turn of waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseStep {
    /// The agent has no lease.
    None,
    /// Still in line, `position` places from the front (1 = next).
    Waiting { position: i64 },
    /// The lease holds: run the command now.
    Holding { id: i64 },
    /// The lease ended (`released`, `expired` or `timed_out`).
    Ended { id: i64, state: String },
}

/// One turn of waiting for a build lease, for `storylight-dev-mcp lease-wait`:
/// the same call as `build_lease_list {agent}` (so it checks the agent in and
/// promotes whoever is next), then where the agent's newest lease stands. A
/// loop of these every minute keeps a place in line without a Claude session
/// having to poll.
pub fn lease_step(s: &DevSettings, agent: &str) -> Result<LeaseStep, String> {
    call(s, "build_lease_list", Some(&json!({ "agent": agent })))?;
    let paths = resolve(&s.normalised())?;
    let conn = open_read(&paths.db)?;
    let row: Option<(i64, String)> = conn
        .query_row("SELECT id, state FROM leases WHERE agent=?1 ORDER BY id DESC LIMIT 1", [agent], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(match row {
        None => LeaseStep::None,
        Some((id, state)) if state == "holding" => LeaseStep::Holding { id },
        Some((id, state)) if state == "waiting" => {
            let ahead = waiting_ahead(&conn, id)?;
            LeaseStep::Waiting { position: ahead + 1 }
        }
        Some((id, state)) => LeaseStep::Ended { id, state },
    })
}

/// Run `program args` while `agent` holds a build lease, checking the agent in
/// every `every` while it runs, and return its exit code. A foreground build
/// cannot make a dev-tool call until it ends, so without this a run longer than
/// [`HOLD_IDLE_SECS`] would lose its place to the next waiter in the middle of
/// the build. It refuses to start unless the lease is holding. A session that
/// dies takes the process down with it (or leaves it to end), and the place
/// frees [`HOLD_IDLE_SECS`] after the check-ins stop.
pub fn run_with_lease(
    s: &DevSettings,
    agent: &str,
    program: &str,
    args: &[String],
    every: std::time::Duration,
) -> Result<i32, String> {
    match lease_step(s, agent)? {
        LeaseStep::Holding { .. } => {}
        other => {
            return Err(format!(
                "{agent} does not hold a build lease ({other:?}). Take one with build_lease_add and wait for it to hold (storylight-dev-mcp lease-wait --agent <you>) before running a command under it."
            ))
        }
    }
    let paths = resolve(&s.normalised())?;
    let conn = open(&paths.db)?;
    // The lease's hold cap, from when it started holding. Until this command
    // ends, `tick` leaves the cap to us (see CAP_AT): we stop our own child, so
    // the place never frees under a build that is still running.
    let (id, started, cold): (i64, i64, bool) = conn
        .query_row(
            "SELECT id, COALESCE(started_at, ?2), cold FROM leases WHERE agent=?1 AND state='holding' ORDER BY id DESC LIMIT 1",
            params![agent, now()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)),
        )
        .map_err(|e| e.to_string())?;
    let (warm_cap, cold_cap) = hold_caps(&conn);
    let cap = if cold { cold_cap } else { warm_cap };
    let (cap_at, warn_at) = (started + cap, started + cap * 3 / 4);
    let command_line = std::iter::once(program).chain(args.iter().map(String::as_str)).collect::<Vec<_>>().join(" ");
    conn.execute(
        "INSERT INTO lease_runs(lease_id, command, started_at) VALUES (?1, ?2, ?3)",
        params![id, command_line, now()],
    )
    .map_err(|e| e.to_string())?;
    let run = conn.last_insert_rowid();
    let end_run = |code: Option<i32>, capped: bool| {
        // The wall time stays on record whatever else happens.
        let _ = conn.execute(
            "UPDATE lease_runs SET ended_at=?2, exit_code=?3, capped=?4 WHERE id=?1",
            params![run, now(), code, capped as i64],
        );
    };
    let mut child = match std::process::Command::new(program).args(args).spawn() {
        Ok(c) => c,
        Err(e) => {
            end_run(None, false);
            return Err(format!("could not start {program}: {e}"));
        }
    };
    let mut last = std::time::Instant::now();
    let mut polled = std::time::Instant::now();
    let mut warned = false;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            end_run(status.code(), false);
            return Ok(status.code().unwrap_or(1));
        }
        let t = now();
        if t >= cap_at {
            kill_tree(&mut child);
            let _ = child.wait();
            // The lease is still ours (tick skipped it while the run was live):
            // mark why it ends and give the place up while the run still counts as
            // live, so no other call can free it first and call it unattended.
            let _ = conn.execute("UPDATE leases SET capped=1 WHERE id=?1", [id]);
            let _ = call(s, "build_lease_set", Some(&json!({"id": id, "agent": agent, "state": "released"})));
            end_run(None, true);
            eprintln!(
                "lease cap reached after {} min: re-queue, or split the command (lease {id}, {})",
                cap_min(t - started),
                if cold { "cold" } else { "warm" }
            );
            return Ok(LEASE_CAP_EXIT);
        }
        if !warned && t >= warn_at {
            warned = true;
            eprintln!(
                "lease-run: {} of the {} min {} cap used; the command is stopped at the cap.{}",
                cap_min(t - started),
                cap_min(cap),
                if cold { "cold" } else { "warm" },
                if cold { " A cold build this long can be avoided: seed the worktree first (scripts\\worktree.cmd seed), so its first build compiles only our crates." } else { "" }
            );
        }
        // The lease yielded to JW's build (#721): the place is gone, so stop the command and say what to do.
        if polled.elapsed() >= std::time::Duration::from_secs(2) {
            polled = std::time::Instant::now();
            let yielded: Option<i64> = conn
                .query_row("SELECT yielded_to FROM leases WHERE id=?1 AND state='released'", [id], |r| r.get(0))
                .optional()
                .ok()
                .flatten()
                .flatten();
            if let Some(new) = yielded {
                kill_tree(&mut child);
                let _ = child.wait();
                end_run(None, false);
                eprintln!("lease {id} {YIELD_WHY}; lease {new} is queued in its place: re-run once it holds");
                return Ok(LEASE_YIELD_EXIT);
            }
        }
        if last.elapsed() >= every {
            // A store that is briefly busy must not stop the build.
            let _ = lease_step(s, agent);
            last = std::time::Instant::now();
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Stop `child` and everything it started (cargo's rustc and linker
/// processes), not just the process itself. Cargo's incremental output
/// survives, so the next run resumes.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .output();
    }
    let _ = child.kill();
}

/// Open the dev store to read it. Unlike [`open`] this creates nothing and
/// migrates nothing: a missing store is an error, so looking at the dev tab
/// never leaves a file in `.git`.
fn open_read(db: &Path) -> Result<Connection, String> {
    if !db.exists() {
        return Err(format!(
            "The dev store {} does not exist yet. The first dev tool call from a Claude session creates it.",
            db.display()
        ));
    }
    let conn = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("could not open {}: {e}", db.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    Ok(conn)
}

/// Run `sql` and collect each row through `f`.
fn collect<T>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(params, f).map_err(|e| e.to_string())?;
    rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// What the dev tab shows: every todo matching `query` (its text or section)
/// with its derived status, filtered to `status` (the `todo_list` words:
/// active, open, claimed, done, dropped, all), and the counts per state of
/// that query for the filter chips; plus the claims, status posts, build
/// leases and schema claims, newest first and all of them (a list that hid
/// its older rows would look complete). `priority` (a level, `unset`, or
/// `any`) filters the todos, which come back most urgent first. Read-only: it ticks no lease (a
/// holding lease past its estimate, or silent for [`HOLD_IDLE_SECS`], is flagged
/// `lapsed`) and creates no file.
pub fn overview(s: &DevSettings, status: &str, query: &str, priority: &str) -> Result<Value, String> {
    let s = s.normalised();
    let want = status.trim().to_ascii_lowercase();
    if !["active", "open", "claimed", "done", "dropped", "all"].contains(&want.as_str()) {
        return Err("status must be one of active, open, claimed, done, dropped, all.".into());
    }
    let prio = filter_arg(priority)?;
    let paths = resolve(&s)?;
    let conn = open_read(&paths.db)?;
    let q = query.trim().to_lowercase();

    let todos = collect(&conn, "SELECT id, text, section, dropped_at IS NOT NULL, priority FROM todos ORDER BY id", [], |r| {
        Ok(TodoRow { id: r.get(0)?, text: r.get(1)?, section: r.get(2)?, dropped: r.get(3)?, priority: r.get(4)? })
    })?;
    let mut counts = json!({"open": 0, "claimed": 0, "done": 0, "dropped": 0});
    let mut priority_counts = json!({"critical": 0, "high": 0, "med": 0, "low": 0, "unset": 0});
    let mut rows: Vec<(usize, Value)> = Vec::new();
    for t in todos {
        if !q.is_empty() && !t.text.to_lowercase().contains(&q) && !t.section.to_lowercase().contains(&q) {
            continue;
        }
        let st = todo_status(&conn, t.id, t.dropped)?;
        let kind = st.split_whitespace().next().unwrap_or("").to_string();
        if let Some(n) = counts.get_mut(&kind) {
            *n = json!(n.as_i64().unwrap_or(0) + 1);
        }
        let keep = match want.as_str() {
            "all" => true,
            "active" => kind == "open" || kind == "claimed",
            w => kind == w,
        };
        if keep {
            // The chips count every level of the chosen status and query, so a
            // narrowed list still shows what the other levels hold.
            let key = t.priority.as_deref().unwrap_or("unset");
            if let Some(n) = priority_counts.get_mut(key) {
                *n = json!(n.as_i64().unwrap_or(0) + 1);
            }
            if prio.keeps(t.priority.as_deref()) {
                rows.push((
                    priority_rank(t.priority.as_deref()),
                    json!({"id": t.id, "status": st, "title": title(&t.text, 120), "section": t.section,
                           "text": t.text, "priority": t.priority}),
                ));
            }
        }
    }
    rows.sort_by_key(|(rank, _)| *rank); // stable: by number within a level
    let rows: Vec<Value> = rows.into_iter().map(|(_, v)| v).collect();

    let claims = collect(
        &conn,
        "SELECT c.id, c.todo_id, c.agent, c.branch, c.worktree_path, c.state, c.created_at, c.ended_at, t.text
         FROM claims c JOIN todos t ON t.id = c.todo_id WHERE c.agent != ?1 ORDER BY c.id DESC",
        [IMPORT_AGENT],
        |r| {
            Ok(json!({"id": r.get::<_, i64>(0)?, "todo_id": r.get::<_, i64>(1)?, "agent": r.get::<_, String>(2)?,
                "branch": r.get::<_, String>(3)?, "worktree": r.get::<_, String>(4)?, "state": r.get::<_, String>(5)?,
                "at": hhmm(r.get(6)?), "ended": r.get::<_, Option<i64>>(7)?.map(hhmm),
                "title": title(&r.get::<_, String>(8)?, 80)}))
        },
    )?;
    let posts = collect(&conn, "SELECT id, agent, text, at FROM status ORDER BY id DESC", [], |r| {
        Ok(json!({"id": r.get::<_, i64>(0)?, "agent": r.get::<_, String>(1)?, "text": r.get::<_, String>(2)?, "at": hhmm(r.get(3)?)}))
    })?;
    let sections = collect(&conn, "SELECT name, note FROM sections ORDER BY name", [], |r| {
        Ok(json!({"name": r.get::<_, String>(0)?, "note": r.get::<_, String>(1)?}))
    })?;
    let t_now = now();
    // A store older than the `capped` column is only read here, never migrated.
    let has_capped: bool = conn
        .query_row("SELECT sql FROM sqlite_master WHERE type='table' AND name='leases'", [], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .contains("capped");
    let leases = collect(
        &conn,
        &format!(
            "SELECT id, agent, worktree_path, command, estimate_min, state, created_at, expires_at, ended_at,
                    COALESCE(seen_at, started_at, created_at), {}
             FROM leases ORDER BY id DESC",
            if has_capped { "capped" } else { "0" }
        ),
        [],
        |r| {
            let state: String = r.get(5)?;
            let expires: Option<i64> = r.get(7)?;
            let seen: i64 = r.get(9)?;
            Ok(json!({"id": r.get::<_, i64>(0)?, "agent": r.get::<_, String>(1)?, "worktree": r.get::<_, String>(2)?,
                "command": r.get::<_, String>(3)?, "estimate_min": r.get::<_, i64>(4)?, "state": state,
                "capped": r.get::<_, i64>(10)? != 0,
                "at": hhmm(r.get(6)?), "expires": expires.map(hhmm), "ended": r.get::<_, Option<i64>>(8)?.map(hhmm),
                "lapsed": state == "holding" && (expires.is_some_and(|e| e < t_now) || seen + HOLD_IDLE_SECS < t_now)}))
        },
    )?;
    let schema_claims = collect(
        &conn,
        "SELECT number, agent, todo_id, state, claimed_at FROM schema_claims ORDER BY number DESC, id DESC",
        [],
        |r| {
            Ok(json!({"number": r.get::<_, i64>(0)?, "agent": r.get::<_, String>(1)?, "todo_id": r.get::<_, Option<i64>>(2)?,
                "state": r.get::<_, String>(3)?, "at": hhmm(r.get(4)?)}))
        },
    )?;
    // A store made before the questions existed has no such table until the
    // first dev tool call of a newer server; this read-only view shows none.
    let has_questions: i64 = conn
        .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='questions'", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let questions = if has_questions == 0 {
        Vec::new()
    } else {
        collect(
            &conn,
            "SELECT id, kind, todo_id, text, recommendation, status, answer, asked_by, answered_by, created, answered_at
             FROM questions ORDER BY id DESC",
            [],
            |r| {
                Ok(json!({"id": r.get::<_, i64>(0)?, "kind": r.get::<_, String>(1)?, "todo_id": r.get::<_, Option<i64>>(2)?,
                    "text": r.get::<_, String>(3)?, "recommendation": r.get::<_, Option<String>>(4)?,
                    "status": r.get::<_, String>(5)?, "answer": r.get::<_, Option<String>>(6)?,
                    "asked_by": r.get::<_, String>(7)?, "answered_by": r.get::<_, Option<String>>(8)?,
                    "at": hhmm(r.get(9)?), "answered": r.get::<_, Option<i64>>(10)?.map(hhmm)}))
            },
        )?
    };
    Ok(json!({
        "store": paths.db.to_string_lossy(),
        "questions": questions,
        "status": posts,
        "todos": rows,
        "counts": counts,
        "priority_counts": priority_counts,
        "claims": claims,
        "leases": leases,
        "schema_claims": schema_claims,
        "sections": sections,
        "schema_version": shipped_schema(&paths.repo)?,
        "max_builds": max_builds_of(&conn, s.max_builds),
        "hold_caps": {"warm_min": hold_caps(&conn).0 as f64 / 60.0, "cold_min": hold_caps(&conn).1 as f64 / 60.0},
    }))
}

/// Where the dev-tools MCP server stands on this machine, for the settings
/// screen's reminder: Claude Code needs it added as its own MCP server.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ServerStatus {
    /// Where `scripts/dev-mcp-install.ps1` puts the exe (empty if the local
    /// app data folder is unknown).
    pub path: String,
    /// The exe is there.
    pub installed: bool,
    /// The repo's `.mcp.json` lists a `storylight-dev` server.
    pub registered: bool,
}

/// [`ServerStatus`] for the install folder under `local_app_data` and the repo.
pub fn server_status(local_app_data: Option<&Path>, repo: Option<&Path>) -> ServerStatus {
    let exe = local_app_data.map(|d| d.join("Storylight").join("bin").join("storylight-dev-mcp.exe"));
    let registered = repo
        .and_then(|r| std::fs::read_to_string(r.join(".mcp.json")).ok())
        .and_then(|j| serde_json::from_str::<Value>(&j).ok())
        .is_some_and(|v| v["mcpServers"]["storylight-dev"].is_object());
    ServerStatus {
        path: exe.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        installed: exe.as_ref().is_some_and(|p| p.is_file()),
        registered,
    }
}

/// The settings screen's view: the stored settings, what they resolve to, and
/// the server's install state.
#[derive(Serialize)]
pub struct SettingsView {
    pub settings: DevSettings,
    pub paths: Option<Paths>,
    pub problem: Option<String>,
    pub server: ServerStatus,
}

///
/// One home per setting (#1062): `max_builds` and `worktree_root` live ONLY in the dev store, so what the screen shows for them is what the store
/// holds (the build lease and every dev tool read the same row). The catalog's row is `dev_mode` and `repo`, which the app needs to find the store.
/// A store that cannot be reached (no repo yet, or an error) leaves the defaults, and the `problem` says why.
pub fn view(s: &DevSettings) -> SettingsView {
    let mut s = s.normalised();
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    match resolve(&s) {
        Ok(p) => {
            if let Some(v) = store_value(&p.db, "max_builds").and_then(|v| v.trim().parse::<u32>().ok()) {
                s.max_builds = v.clamp(1, MAX_BUILDS_CAP);
            }
            s.worktree_root = store_value(&p.db, "worktree_root").unwrap_or_default();
            let server = server_status(local.as_deref(), Some(&p.repo));
            SettingsView { settings: s, paths: Some(p), problem: None, server }
        }
        Err(e) => SettingsView { settings: s, paths: None, problem: Some(e), server: server_status(local.as_deref(), None) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// The schema version the scratch repo's `main` ships.
    const SHIPPED: i64 = 14;

    /// Incident 4152: a test that names no repo found the checkout from its own exe and wrote the real dev store. Under a test the store resolves only inside the temp
    /// folder: no repo named, or the real checkout named, is refused.
    #[test]
    fn a_test_cannot_resolve_the_real_dev_store() {
        let none = resolve(&DevSettings::default()).err().expect("no repo named: refused");
        assert!(none.contains("real dev store"), "{none}");
        let checkout = std::env::current_exe().unwrap().ancestors().find(|d| d.join(".git").exists()).map(|d| d.to_path_buf()).expect("the test runs inside a checkout");
        let named = resolve(&DevSettings { repo: checkout.display().to_string(), ..DevSettings::default() }).err().expect("the real checkout named: refused");
        assert!(named.contains("real dev store"), "{named}");
        assert!(under_test());
    }

    /// A scratch world for one test: a git repo with a `main` commit, a
    /// worktree root beside it, and a catalog with dev mode set up to use them.
    /// The folder is named after the test plus the process id (CONTRIBUTING 7).
    struct World {
        root: PathBuf,
        repo: PathBuf,
        wt_root: PathBuf,
        settings: RefCell<DevSettings>,
    }

    fn sh(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    impl World {
        fn new(name: &str) -> World {
            let root = std::env::temp_dir().join(format!("sl-dev-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let repo = root.join("repo");
            let wt_root = root.join("wt");
            std::fs::create_dir_all(&repo).unwrap();
            std::fs::create_dir_all(&wt_root).unwrap();
            sh(&repo, &["init", "-q", "-b", "main"]);
            std::fs::create_dir_all(repo.join("crates/catalog/src")).unwrap();
            std::fs::write(repo.join("crates/catalog/src/schema.rs"), format!("pub const CURRENT_VERSION: i64 = {SHIPPED};\n")).unwrap();
            sh(&repo, &["add", "."]);
            sh(&repo, &["commit", "-q", "-m", "init"]);
            let w = World { root, repo, wt_root, settings: RefCell::new(DevSettings::default()) };
            w.set(true, 1);
            w
        }
        fn set(&self, dev_mode: bool, max_builds: u32) {
            self.set_settings(&DevSettings {
                dev_mode,
                repo: self.repo.to_string_lossy().into_owned(),
                worktree_root: self.wt_root.to_string_lossy().into_owned(),
                max_builds,
            });
        }
        fn set_settings(&self, s: &DevSettings) {
            *self.settings.borrow_mut() = s.normalised();
        }
        fn stored(&self) -> DevSettings {
            self.settings.borrow().clone()
        }
        /// A worktree `<wt_root>/<name>` on a new branch `wt/<name>`.
        fn worktree(&self, name: &str) -> String {
            let p = self.wt_root.join(name);
            sh(&self.repo, &["worktree", "add", "-q", &p.to_string_lossy(), "-b", &format!("wt/{name}"), "main"]);
            p.to_string_lossy().into_owned()
        }
        /// Call a tool as the server does: (reply text, is it a tool error).
        fn call(&self, name: &str, args: Value) -> (String, bool) {
            match super::call(&self.stored(), name, Some(&args)) {
                Ok(v) => (v["content"][0]["text"].as_str().unwrap_or("").to_string(), false),
                Err(e) => (e, true),
            }
        }
        fn ok(&self, name: &str, args: Value) -> String {
            let (t, e) = self.call(name, args);
            assert!(!e, "{name} failed: {t}");
            t
        }
        fn refused(&self, name: &str, args: Value, says: &str) {
            let (t, e) = self.call(name, args);
            assert!(e, "{name} should be refused ({says}) but said: {t}");
            assert!(t.contains(says), "{name}'s refusal should say {says:?}: {t}");
        }
        fn new_todo(&self, text: &str) -> i64 {
            let t = self.ok("todo_add", json!({"text": text}));
            t.split('#').nth(1).and_then(|s| s.split(':').next()).and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("no id in {t}"))
        }
        fn claim(&self, todo: i64, agent: &str, wt: &str, branch: &str) -> (String, bool) {
            self.call("claim_add", json!({"todo_id": todo, "agent": agent, "worktree_path": wt, "branch": branch}))
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// A todo's status, from the first line of `todo_list {id}` (the claim
    /// lines below it name states too, so the whole text would not do).
    fn status_of(w: &World, id: i64) -> String {
        let t = w.ok("todo_list", json!({"id": id}));
        t.lines().next().and_then(|l| l.split(" | ").nth(1)).unwrap_or("").to_string()
    }

    fn claim_id(reply: &str) -> i64 {
        reply.strip_prefix("Claim ").and_then(|s| s.split(':').next()).and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("no claim id in {reply}"))
    }

    fn lease_id(reply: &str) -> i64 {
        reply.lines().nth(1).and_then(|l| l.split(" | ").next()).and_then(|n| n.trim().parse().ok()).unwrap_or_else(|| panic!("no lease id in {reply}"))
    }

    fn lease_state(w: &World, id: i64) -> String {
        let t = w.ok("build_lease_list", json!({"all": true}));
        t.lines()
            .find(|l| l.starts_with(&format!("{id} | ")))
            .and_then(|l| l.split(" | ").nth(2))
            .map(str::to_string)
            .unwrap_or_else(|| panic!("lease {id} not listed: {t}"))
    }

    /// The tools the server lists (docs/design/dev-mcp.md); each must dispatch.
    const TOOLS: [&str; 17] = [
        "todo_add", "todo_list", "todo_set", "claim_add", "claim_set", "claim_list",
        "status_add", "status_list", "build_lease_add", "build_lease_set", "build_lease_list",
        "schema_claim_add", "schema_claim_set", "schema_claim_list",
        "question_add", "question_list", "question_set",
    ];

    #[test]
    fn every_dev_tool_is_dispatched_and_the_store_lives_in_the_repos_git_dir() {
        let w = World::new("dispatch");
        // With no arguments a tool may complain, but never with "Unknown dev tool".
        for n in TOOLS {
            let (t, _) = w.call(n, json!({}));
            assert!(!t.contains("Unknown dev tool"), "{n}: {t}");
        }
        assert!(w.root.join("repo/.git").join(DB_FILE).exists(), "the store lives in the repo's .git");
        let (t, e) = w.call("dev_nope", json!({}));
        assert!(e && t.contains("Unknown dev tool"), "{t}");
    }

    #[test]
    fn todos_keep_the_old_numbers_and_take_their_status_from_claims() {
        let w = World::new("todos");
        let t = w.ok("todo_list", json!({"id": 164}));
        assert!(t.contains("Focus map"), "{t}");
        assert_eq!(status_of(&w, 164), "open");
        assert_eq!(status_of(&w, 42), "done", "a struck-through TODO.md item imports as done");
        let id = w.new_todo("A new thing\n\nwith detail");
        assert!(id > 170, "new todos continue after the imported numbers, got {id}");

        let wt = w.worktree("alpha");
        let c = claim_id(&w.ok("claim_add", json!({"todo_id": id, "agent": "a1", "worktree_path": wt, "branch": "wt/alpha"})));
        assert!(status_of(&w, id).starts_with("claimed by a1"));
        assert!(w.ok("todo_list", json!({"status": "claimed"})).contains(&format!("#{id} |")));
        w.refused("claim_add", json!({"todo_id": id, "agent": "a2", "worktree_path": wt, "branch": "wt/alpha"}), "already claimed");
        w.ok("claim_set", json!({"id": c, "agent": "a1", "state": "done"}));
        assert_eq!(status_of(&w, id), "done");
        assert!(!w.ok("todo_list", json!({})).contains(&format!("#{id} |")), "done drops out of the default list");

        let d = w.new_todo("Not wanted");
        w.ok("todo_set", json!({"id": d, "drop": true}));
        assert!(w.ok("todo_list", json!({"status": "dropped"})).contains(&format!("#{d} |")));
        w.ok("todo_set", json!({"id": d, "text": "Wanted after all", "drop": false}));
        assert!(w.ok("todo_list", json!({"id": d})).contains("Wanted after all"));

        let md = w.ok("todo_list", json!({"status": "all", "format": "markdown"}));
        assert!(md.starts_with("# Todos") && md.contains("164. ") && md.contains(&format!("{id}. [done] A new thing")), "the export");
    }

    #[test]
    fn claim_states_move_only_active_to_done_or_released_and_only_by_their_agent() {
        let w = World::new("transitions");
        let wt = w.worktree("beta");
        let a = w.new_todo("one");
        let c = claim_id(&w.claim(a, "agent-b", &wt, "wt/beta").0);
        w.refused("claim_set", json!({"id": c, "agent": "someone-else", "state": "done"}), "only the claiming agent");
        w.refused("claim_set", json!({"id": c, "agent": "agent-b", "state": "active"}), "Allowed from active: done, released");
        w.ok("claim_set", json!({"id": c, "agent": "agent-b", "state": "released"}));
        assert_eq!(status_of(&w, a), "open", "a released claim leaves the todo open");
        w.refused("claim_set", json!({"id": c, "agent": "agent-b", "state": "done"}), "final");
        // Resuming is a new claim.
        let c2 = claim_id(&w.claim(a, "agent-b", &wt, "wt/beta").0);
        assert_ne!(c, c2);
        w.ok("claim_set", json!({"id": c2, "agent": "agent-b", "state": "done"}));
        w.refused("claim_set", json!({"id": c2, "agent": "agent-b", "state": "released"}), "Allowed from done: nothing");
    }

    #[test]
    fn claims_are_refused_on_main_off_a_worktree_or_over_the_limits() {
        let w = World::new("claimrules");
        let t: Vec<i64> = (0..6).map(|i| w.new_todo(&format!("todo {i}"))).collect();
        let g = w.worktree("gamma");
        let h = w.worktree("delta");

        w.refused("claim_add", json!({"todo_id": t[0], "agent": "x", "worktree_path": w.repo.to_string_lossy(), "branch": "main"}), "no claim on main");
        // A folder under the root that is not a worktree.
        let plain = w.wt_root.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        w.refused("claim_add", json!({"todo_id": t[0], "agent": "x", "worktree_path": plain.to_string_lossy(), "branch": "wt/plain"}), "not a git worktree");
        // A worktree outside the root.
        let outside = w.root.join("elsewhere");
        sh(&w.repo, &["worktree", "add", "-q", &outside.to_string_lossy(), "-b", "wt/elsewhere", "main"]);
        w.refused("claim_add", json!({"todo_id": t[0], "agent": "x", "worktree_path": outside.to_string_lossy(), "branch": "wt/elsewhere"}), "not under the worktree root");
        // The worktree has another branch checked out.
        w.refused("claim_add", json!({"todo_id": t[0], "agent": "x", "worktree_path": g, "branch": "wt/delta"}), "not wt/delta");
        // The path compares like Windows does: separators and case.
        let (r, e) = w.claim(t[0], "x", &g.replace('\\', "/").to_uppercase(), "wt/gamma");
        assert!(!e, "{r}");

        // Two active claims per agent.
        w.claim(t[1], "x", &g, "wt/gamma");
        w.refused("claim_add", json!({"todo_id": t[2], "agent": "x", "worktree_path": h, "branch": "wt/delta"}), "already has 2 active claims");
        let (_, e) = w.claim(t[2], "y", &h, "wt/delta");
        assert!(!e, "another agent is not limited by x's claims");

        // Three claims per branch, whatever their state.
        let ids = w.ok("claim_list", json!({"agent": "x"}));
        let first = ids.lines().filter_map(|l| l.split(" | ").next()?.trim().parse::<i64>().ok()).min().unwrap();
        w.ok("claim_set", json!({"id": first, "agent": "x", "state": "done"}));
        let (r, e) = w.claim(t[3], "x", &g, "wt/gamma");
        assert!(!e, "third claim on wt/gamma: {r}");
        w.refused("claim_add", json!({"todo_id": t[4], "agent": "z", "worktree_path": g, "branch": "wt/gamma"}), "already has 3 claims");
    }

    #[test]
    fn build_leases_queue_first_come_first_served_and_lapse_at_their_estimate() {
        let w = World::new("leases");
        let lease = |agent: &str, est: i64| {
            w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo test -j 2", "estimate_min": est}))
        };
        let a = lease("a", 10);
        assert!(a.contains("| holding |"), "a free place holds at once: {a}");
        let a = lease_id(&a);
        let b = lease_id(&lease("b", 20));
        let c = lease_id(&lease("c", 5));
        assert_eq!(lease_state(&w, b), "waiting");
        assert!(w.ok("build_lease_list", json!({})).contains("position 2 in the queue"), "c is second in line");
        w.refused("build_lease_add", json!({"agent": "b", "worktree_path": "x", "command": "y", "estimate_min": 3}), "already has lease");

        // a gives it up: b, the first in line, holds; c still waits.
        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        assert_eq!(lease_state(&w, b), "holding");
        assert_eq!(lease_state(&w, c), "waiting");
        w.refused("build_lease_set", json!({"id": a, "agent": "a", "estimate_min": 5}), "final");
        w.refused("build_lease_set", json!({"id": b, "agent": "c", "state": "released"}), "belongs to b");

        // b renews to 30 min; 25 min on it still holds (b is around: it checks
        // in on the way); at 31 it has lapsed at its estimate and c holds.
        w.ok("build_lease_set", json!({"id": b, "agent": "b", "estimate_min": 30}));
        advance_clock(12 * 60);
        w.ok("build_lease_list", json!({"agent": "b"}));
        w.ok("build_lease_list", json!({"agent": "c"}));
        advance_clock(13 * 60);
        assert_eq!(lease_state(&w, b), "holding");
        w.ok("build_lease_list", json!({"agent": "b"}));
        w.ok("build_lease_list", json!({"agent": "c"}));
        advance_clock(6 * 60);
        assert_eq!(lease_state(&w, b), "expired");
        assert_eq!(lease_state(&w, c), "holding");
        assert!(w.ok("build_lease_list", json!({"all": true})).contains("lapsed at its estimate"));

        // The counter: two places let a second lease hold beside a first. c is
        // cold and a cold lease runs alone (#606), so it goes first; d, e, f and g
        // say they are warm.
        w.ok("build_lease_set", json!({"id": c, "agent": "c", "state": "released"}));
        w.set(true, 2);
        let lease = |agent: &str, est: i64| {
            w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo test -j 2", "estimate_min": est, "cold": false}))
        };
        let d = lease("d", 10);
        assert!(d.contains("| holding |"), "{d}");
        let e = lease("e", 10);
        assert!(e.contains("| holding |"), "a second warm lease holds beside the first: {e}");
        let f = lease_id(&lease("f", 10));
        assert_eq!(lease_state(&w, f), "waiting", "two places, both taken");
        // The cap is 3, however high the setting is asked to go.
        w.set(true, 9);
        assert_eq!(w.stored().max_builds, MAX_BUILDS_CAP);
        assert_eq!(lease_state(&w, f), "holding");
        let g = lease_id(&lease("g", 10));
        assert_eq!(lease_state(&w, g), "waiting", "never more than 3 hold");
    }

    /// #607 (the Tech Lead, 2026-09-13): once a cold lease heads the queue, no new
    /// warm lease is admitted, or chained warm leases starve it. The warm holders
    /// already running keep going; when the cold build ends, warm leases flow again.
    #[test]
    fn a_cold_head_admits_no_new_warm_lease_but_never_stops_a_running_one() {
        let w = World::new("coldhead");
        w.set(true, 2);
        let add = |agent: &str, cold: bool| {
            lease_id(&w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo build", "estimate_min": 30, "cold": cold})))
        };
        let a = add("a", false);
        let b = add("b", true);
        let c = add("c", false);
        let d = add("d", true);
        assert_eq!(lease_state(&w, a), "holding", "a warm holder is never pre-empted");
        assert_eq!(lease_state(&w, b), "waiting", "cold: it waits for every holder to end");
        assert_eq!(lease_state(&w, c), "waiting", "warm, behind the cold head: a place is free but it waits");
        assert_eq!(lease_state(&w, d), "waiting", "cold, behind a cold head: never passes it");

        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        assert_eq!(lease_state(&w, b), "holding", "the holder ended: the cold head runs, before the second warm");
        assert_eq!(lease_state(&w, c), "waiting", "a cold build runs alone");
        w.ok("build_lease_set", json!({"id": b, "agent": "b", "state": "released"}));
        assert_eq!(lease_state(&w, c), "holding", "the cold build ended: the warm lease goes next, in order");
        assert_eq!(lease_state(&w, d), "waiting", "d is cold and c holds");
    }

    /// #587: a server older than the two-cold rule (its promote() has no such
    /// check) ticked the queue and admitted a second cold lease (2026-09-13
    /// 08:31, the `_tools` copy of the exe). The store itself now refuses: the
    /// UPDATE an old server runs changes nothing when a cold lease already
    /// holds, and says nothing, so an old server's tools keep working.
    #[test]
    fn the_store_refuses_a_second_cold_hold_whichever_server_asks() {
        let w = World::new("coldstore");
        w.set(true, 2);
        let add = |agent: &str, cold: bool| {
            lease_id(&w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo build", "estimate_min": 30, "cold": cold})))
        };
        let a = add("a", true);
        let b = add("b", true);
        let warm = add("c", false);
        assert_eq!(lease_state(&w, a), "holding");
        assert_eq!(lease_state(&w, b), "waiting");
        // What a pre-#556 server's promote() runs: no cold check, only the place count.
        let conn = open(&resolve(&w.stored()).unwrap().db).unwrap();
        let old_promote = |id: i64| {
            conn.execute(
                "UPDATE leases SET state='holding', started_at=?2, seen_at=?2, expires_at=?3
                 WHERE id=?1 AND state='waiting' AND (SELECT COUNT(*) FROM leases WHERE state='holding') < 3",
                params![id, now(), now() + 1800],
            )
            .unwrap()
        };
        assert_eq!(old_promote(b), 0, "a second cold lease does not start holding");
        assert_eq!(lease_state(&w, b), "waiting");
        assert_eq!(lease_state(&w, warm), "waiting", "a cold build runs alone (#606)");
        // The cold holder goes: the cold lease is admitted after all.
        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        assert_eq!(lease_state(&w, b), "holding");
    }

    /// #606 (JW, 2026-09-13, "a cold build always runs alone"): a cold lease uses
    /// every core, so while one holds no other lease does, and it starts holding
    /// only when none does. Warm leases still hold two at a time.
    /// #633: a build lease is refused below the free-space floor, naming how much is free, and
    /// granted again once there is room.
    #[test]
    fn a_build_lease_is_refused_when_the_drive_is_nearly_full() {
        let w = World::new("lease-free-space");
        let args = json!({"agent": "a", "worktree_path": "C:/wt/x", "command": "cargo build", "estimate_min": 30});
        set_free_bytes(Some(5 * 1024 * 1024 * 1024));
        w.refused("build_lease_add", args.clone(), "5.0 GB is free");
        set_free_bytes(Some(LEASE_MIN_FREE_BYTES));
        w.ok("build_lease_add", args);
        set_free_bytes(None);
    }

    #[cfg(windows)]
    #[test]
    fn the_drive_reports_its_free_space_for_a_folder_that_does_not_exist_yet() {
        let free = disk_free_bytes(&std::env::temp_dir().join("no-such-folder").join("x").to_string_lossy()).expect("a reading");
        assert!(free > 0, "{free}");
    }

    fn add_lease(w: &World, agent: &str, cold: bool) -> i64 {
        lease_id(&w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo build", "estimate_min": 30, "cold": cold})))
    }

    #[test]
    fn a_warm_lease_waits_while_a_cold_one_holds() {
        let w = World::new("coldalone1");
        w.set(true, 2);
        let a = add_lease(&w, "a", true);
        let b = add_lease(&w, "b", false);
        assert_eq!(lease_state(&w, a), "holding");
        assert_eq!(lease_state(&w, b), "waiting", "a place is free, but a cold build runs alone");
        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        assert_eq!(lease_state(&w, b), "holding", "when the cold one is gone the warm one holds");
    }

    #[test]
    fn a_cold_lease_waits_for_every_warm_one_to_end() {
        let w = World::new("coldalone2");
        w.set(true, 2);
        let a = add_lease(&w, "a", false);
        let b = add_lease(&w, "b", false);
        let c = add_lease(&w, "c", true);
        assert_eq!((lease_state(&w, a), lease_state(&w, b)), ("holding".into(), "holding".into()));
        assert_eq!(lease_state(&w, c), "waiting");
        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        assert_eq!(lease_state(&w, c), "waiting", "one warm lease still holds, and a place is free");
        w.ok("build_lease_set", json!({"id": b, "agent": "b", "state": "released"}));
        assert_eq!(lease_state(&w, c), "holding", "nobody holds: the cold lease starts");
    }

    #[test]
    fn two_warm_leases_hold_together() {
        let w = World::new("coldalone3");
        w.set(true, 2);
        let a = add_lease(&w, "a", false);
        let b = add_lease(&w, "b", false);
        let c = add_lease(&w, "c", false);
        assert_eq!((lease_state(&w, a), lease_state(&w, b)), ("holding".into(), "holding".into()));
        assert_eq!(lease_state(&w, c), "waiting", "two places, both taken: a third waits for a place, not for warmth");
    }

    #[test]
    fn the_store_refuses_a_lease_beside_a_cold_one_whichever_server_asks() {
        let w = World::new("coldalone4");
        w.set(true, 2);
        let a = add_lease(&w, "a", true);
        let warm = add_lease(&w, "b", false);
        assert_eq!((lease_state(&w, a), lease_state(&w, warm)), ("holding".into(), "waiting".into()));
        // What an older server's promote() runs: only the place count, no cold check.
        let conn = open(&resolve(&w.stored()).unwrap().db).unwrap();
        let old_promote = |id: i64| {
            conn.execute(
                "UPDATE leases SET state='holding', started_at=?2, seen_at=?2, expires_at=?3
                 WHERE id=?1 AND state='waiting' AND (SELECT COUNT(*) FROM leases WHERE state='holding') < 3",
                params![id, now(), now() + 1800],
            )
            .unwrap()
        };
        assert_eq!(old_promote(warm), 0, "a warm lease does not start holding beside a cold one");
        assert_eq!(lease_state(&w, warm), "waiting");
        // And the other way: a cold lease beside a warm holder.
        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        assert_eq!(lease_state(&w, warm), "holding");
        let cold = add_lease(&w, "c", true);
        assert_eq!(old_promote(cold), 0, "a cold lease does not start holding beside a warm one");
        assert_eq!(lease_state(&w, cold), "waiting");
    }

    /// Two builds that both use every core only compete. With two places, a cold
    /// lease waits while another cold one holds; a warm one may join either.
    #[test]
    fn two_cold_leases_never_hold_together() {
        let w = World::new("coldcold");
        w.set(true, 2);
        let lease = |agent: &str, cold: Option<bool>| {
            let mut a = json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo build", "estimate_min": 30});
            if let Some(c) = cold {
                a["cold"] = json!(c);
            }
            w.ok("build_lease_add", a)
        };
        let a = lease_id(&lease("a", Some(true)));
        let b = lease_id(&lease("b", Some(true)));
        assert_eq!(lease_state(&w, a), "holding");
        assert_eq!(lease_state(&w, b), "waiting", "a place is free, but the holder is cold and so is b");
        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        assert_eq!(lease_state(&w, b), "holding", "when the cold holder goes, the cold waiter holds");
    }

    #[test]
    fn an_omitted_flag_counts_as_cold() {
        let w = World::new("coldomit");
        w.set(true, 2);
        let a = w.ok("build_lease_add", json!({"agent": "a", "worktree_path": "x", "command": "y", "estimate_min": 30}));
        assert!(a.contains("[cold]"), "no flag means cold, the safe side: {a}");
        let b = w.ok("build_lease_add", json!({"agent": "b", "worktree_path": "x", "command": "y", "estimate_min": 30}));
        assert!(b.contains("| waiting |"), "two leases that did not say are two cold ones: {b}");
    }

    /// A store made before `cold` existed gets the column, its old rows cold.
    #[test]
    fn a_store_made_before_cold_existed_gains_the_column() {
        let w = World::new("coldmigrate");
        w.ok("build_lease_list", json!({}));
        let db = w.repo.join(".git").join(DB_FILE);
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(
                "ALTER TABLE leases RENAME TO leases_now;
                 CREATE TABLE leases (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, agent TEXT NOT NULL, worktree_path TEXT NOT NULL,
                    command TEXT NOT NULL, estimate_min INTEGER NOT NULL,
                    state TEXT NOT NULL CHECK (state IN ('waiting','holding','released','expired','timed_out')),
                    created_at INTEGER NOT NULL, started_at INTEGER, expires_at INTEGER, ended_at INTEGER, seen_at INTEGER);
                 DROP TABLE leases_now;",
            )
            .unwrap();
            let t = now();
            c.execute(
                "INSERT INTO leases(agent, worktree_path, command, estimate_min, state, created_at, started_at, expires_at, seen_at)
                 VALUES ('old', 'x', 'y', 30, 'holding', ?1, ?1, ?2, ?1)",
                params![t, t + 1800],
            )
            .unwrap();
        }
        let list = w.ok("build_lease_list", json!({}));
        assert!(list.contains("old") && list.contains("[cold]"), "the old row survives, cold: {list}");
    }

    /// Whether the active queue (`build_lease_list` without `all`) lists lease `id`.
    fn queued(w: &World, id: i64) -> bool {
        w.ok("build_lease_list", json!({})).lines().any(|l| l.starts_with(&format!("{id} | ")))
    }

    #[test]
    fn a_waiting_lease_times_out_after_fifteen_minutes_without_a_check_in_and_is_never_promoted() {
        let w = World::new("leasetimeout");
        let lease = |agent: &str, est: i64| {
            w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo test -j 2", "estimate_min": est}))
        };
        let a = lease_id(&lease("a", 240));
        let b = lease_id(&lease("b", 10));
        let c = lease_id(&lease("c", 10));
        // The holder is around throughout: it checks in whenever the clock moves.
        let a_is_around = || {
            w.ok("build_lease_list", json!({"agent": "a"}));
        };
        // c checks in by polling the queue with its name; b says nothing.
        advance_clock(10 * 60);
        a_is_around();
        w.ok("build_lease_list", json!({"agent": "c"}));
        advance_clock(4 * 60);
        assert_eq!(lease_state(&w, b), "waiting", "14 min of silence is not yet 15");
        advance_clock(2 * 60);
        a_is_around();
        assert_eq!(lease_state(&w, b), "timed_out", "16 min of silence");
        assert_eq!(lease_state(&w, c), "waiting", "c checked in 6 min ago");
        assert!(!queued(&w, b), "a timed-out lease leaves the queue");
        assert!(w.ok("build_lease_list", json!({})).contains("position 1 in the queue"), "c moves up");
        w.refused("build_lease_set", json!({"id": b, "agent": "b", "estimate_min": 5}), "timed_out");
        w.ok("build_lease_list", json!({"agent": "c"}));
        // Any dev-tool call naming c as its agent is a check-in, not only polling.
        advance_clock(10 * 60);
        a_is_around();
        w.ok("status_add", json!({"agent": "c", "text": "still here, waiting"}));
        advance_clock(10 * 60);
        a_is_around();
        assert_eq!(lease_state(&w, c), "waiting", "20 min since c polled, 10 since its status");

        // a gives up its place: c, the next live waiter, holds; b never does.
        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        assert_eq!(lease_state(&w, c), "holding");
        assert_eq!(lease_state(&w, b), "timed_out");
        w.ok("build_lease_set", json!({"id": c, "agent": "c", "estimate_min": 240}));

        // Other agents' calls, even ones that name c in a filter, don't check d in.
        let d = lease_id(&lease("d", 10));
        advance_clock(10 * 60);
        w.ok("status_add", json!({"agent": "e", "text": "busy"}));
        w.ok("status_list", json!({"agent": "d"}));
        w.ok("build_lease_list", json!({"agent": "c"}));
        advance_clock(6 * 60);
        w.ok("build_lease_list", json!({"agent": "c"}));
        assert_eq!(lease_state(&w, d), "timed_out");
        w.ok("build_lease_set", json!({"id": c, "agent": "c", "state": "released"}));
        assert_eq!(lease_state(&w, d), "timed_out", "a timed-out lease is never promoted");
        assert!(w.ok("build_lease_list", json!({})).contains("0 of 1 place(s) taken"));
        // d may queue again: timed_out is final, a new lease is a new place in line.
        let d2 = lease("d", 10);
        assert!(d2.contains("| holding |"), "{d2}");
    }

    #[test]
    fn a_waiter_alive_when_a_place_frees_is_promoted_even_if_nobody_looks_until_later() {
        let w = World::new("leaselazy");
        let lease = |agent: &str, est: i64| {
            w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo build -j 2", "estimate_min": est}))
        };
        let a = lease_id(&lease("a", 10));
        let b = lease_id(&lease("b", 30));
        let c = lease_id(&lease("c", 10));
        // Nobody calls for three hours. a lapsed at 10 min, when b had been
        // silent 10 min: b was promoted then, not timed out at 15 (c, silent
        // too, timed out at 15).
        advance_clock(3 * 3600);
        // b is promoted by the first call after the jump (the lease_state calls below), not by the list further down. The clock is the wall
        // clock plus the shift, so a minute can turn anywhere between that first call and the list: the minute it was promoted in is the
        // one before the calls or the one after the list, and either is accepted (#652; the first fix only covered the list itself).
        let earlier = hhmm(now());
        assert_eq!(lease_state(&w, a), "expired");
        assert_eq!(lease_state(&w, b), "holding", "promoted at 10 min, and its 30 min run from when it was first seen");
        assert_eq!(lease_state(&w, c), "timed_out");
        // It says it has held since it was first seen, not since three hours
        // ago, when nobody was there to run anything.
        let line = w.ok("build_lease_list", json!({}));
        let later = hhmm(now());
        assert!(line.contains(&format!("since {earlier}")) || line.contains(&format!("since {later}")), "{line}");
        // b is around, checking in; it lapses at its estimate, 30 min from then.
        advance_clock(14 * 60);
        w.ok("build_lease_list", json!({"agent": "b"}));
        advance_clock(14 * 60);
        w.ok("build_lease_list", json!({"agent": "b"}));
        assert_eq!(lease_state(&w, b), "holding", "28 min after it was first seen");
        advance_clock(3 * 60);
        assert_eq!(lease_state(&w, b), "expired", "then it lapses at its estimate");
    }

    /// The holder going quiet frees its place; a holder that keeps calling keeps it.
    #[test]
    fn a_holding_lease_lapses_after_fifteen_minutes_without_a_check_in() {
        let w = World::new("leaseidle");
        let lease = |agent: &str, est: i64| {
            w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo test -j 2", "estimate_min": est}))
        };
        let a = lease_id(&lease("a", 240));
        let b = lease_id(&lease("b", 30));
        // a asked for four hours but has gone quiet: 14 min on it still holds.
        advance_clock(14 * 60);
        w.ok("build_lease_list", json!({"agent": "b"}));
        assert_eq!(lease_state(&w, a), "holding", "14 min of silence");
        advance_clock(2 * 60);
        w.ok("build_lease_list", json!({"agent": "b"}));
        assert_eq!(lease_state(&w, a), "expired", "16 min of silence frees the place");
        assert_eq!(lease_state(&w, b), "holding", "the first waiter is promoted");
        let all = w.ok("build_lease_list", json!({"all": true}));
        assert!(all.contains("no check-in from a"), "the reason is stated: {all}");
        w.refused("build_lease_set", json!({"id": a, "agent": "a", "estimate_min": 60}), "final");

        // b keeps calling every 10 min and holds for its estimate and no longer.
        advance_clock(10 * 60);
        w.ok("status_add", json!({"agent": "b", "text": "building"}));
        assert_eq!(lease_state(&w, b), "holding");
        advance_clock(5 * 60);
        w.ok("status_add", json!({"agent": "b", "text": "still building"}));
        assert_eq!(lease_state(&w, b), "holding", "15 min on from its promotion, but it checked in");
        advance_clock(16 * 60);
        assert_eq!(lease_state(&w, b), "expired", "its 30 min estimate has run, and it has been quiet 16 min");
        // Another agent's call that merely names b in a filter is not b's check-in.
        let c = lease_id(&lease("c", 60));
        advance_clock(14 * 60);
        w.ok("claim_list", json!({"agent": "c"}));
        advance_clock(2 * 60);
        assert_eq!(lease_state(&w, c), "expired", "claim_list only filters by agent");
    }

    /// A build that outlasts the silence limit keeps its place when it runs
    /// under `run_with_lease`, which checks the agent in; it passes the exit code
    /// through and refuses to run without the lease.
    #[test]
    fn a_command_run_under_the_lease_keeps_it_and_passes_its_exit_code_through() {
        let w = World::new("leaserun");
        // This test is about check-ins over 40 minutes, not the hold cap.
        set_meta(&w, "max_hold_cold_min", "240");
        let lease = |agent: &str, est: i64| {
            w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo test -j 2", "estimate_min": est}))
        };
        let a = lease_id(&lease("a", 120));
        let b = lease_id(&lease("b", 30));
        let s = w.settings.borrow().clone();
        let every = std::time::Duration::from_millis(50);
        let cmd = |code: &str| vec!["/C".to_string(), format!("exit {code}")];
        assert_eq!(run_with_lease(&s, "a", "cmd", &cmd("7"), every).unwrap(), 7, "the exit code comes through");
        assert_eq!(run_with_lease(&s, "a", "cmd", &cmd("0"), every).unwrap(), 0);
        let refused = run_with_lease(&s, "b", "cmd", &cmd("0"), every).unwrap_err();
        assert!(refused.contains("does not hold"), "b is still waiting: {refused}");
        assert!(run_with_lease(&s, "nobody", "cmd", &cmd("0"), every).is_err());
        assert!(run_with_lease(&s, "a", "no-such-program-xyz", &[], every).unwrap_err().contains("could not start"));
        // While the command runs the loop checks the agent in: the lease's
        // last-seen time moves on during a ~3 s command.
        let seen = || -> i64 {
            Connection::open(w.repo.join(".git").join(DB_FILE))
                .unwrap()
                .query_row("SELECT seen_at FROM leases WHERE id=?1", [a], |r| r.get(0))
                .unwrap()
        };
        let before = seen();
        let slow = vec!["/C".to_string(), "ping -n 4 127.0.0.1 >nul".to_string()];
        assert_eq!(run_with_lease(&s, "a", "cmd", &slow, every).unwrap(), 0);
        assert!(seen() >= before + 2, "checked in while the command ran: {before} -> {}", seen());
        // The loop's check-in is what keeps a long run: a holder checked in every
        // ten minutes is still there at forty, one that is not is gone at sixteen.
        for _ in 0..4 {
            advance_clock(10 * 60);
            assert_eq!(lease_step(&s, "a").unwrap(), LeaseStep::Holding { id: a });
        }
        assert_eq!(lease_state(&w, a), "holding", "40 min on, checked in throughout");
        assert_eq!(lease_state(&w, b), "timed_out", "b said nothing for 40 min");
    }

    fn set_meta(w: &World, key: &str, value: &str) {
        w.call("build_lease_list", json!({})); // makes the store if it is not there yet
        Connection::open(w.repo.join(".git").join(DB_FILE))
            .unwrap()
            .execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", params![key, value])
            .unwrap();
    }

    fn store(w: &World) -> Connection {
        Connection::open(w.repo.join(".git").join(DB_FILE)).unwrap()
    }

    /// #178: the TODO.md import asks "imported already?" inside its own transaction, so a second exe that saw "not imported" before the
    /// first one finished does nothing instead of failing on the UNIQUE todo id; and a schema claim ended between the look-up and the
    /// write cannot be changed twice.
    #[test]
    fn a_second_todo_import_finds_the_first_and_does_nothing() {
        let w = World::new("second-todo-import");
        w.call("build_lease_list", json!({})); // makes the store, which imports TODO.md once
        let conn = store(&w);
        let count = |c: &Connection| c.query_row("SELECT COUNT(*) FROM todos", [], |r| r.get::<_, i64>(0)).unwrap();
        let before = count(&conn);
        assert!(before > 0, "the first open imported the todos");
        // the loser of the race: it looked before the winner's marker was there, and runs the import anyway
        import_todo_md(&conn, TODO_MD).expect("a second import is not an error");
        assert_eq!(count(&conn), before, "...and changes nothing");
    }

    // ---- #721: JW's build goes first -------------------------------------------------------------------------

    /// One lease's line of the full listing.
    fn line_of(w: &World, id: i64) -> String {
        let t = w.ok("build_lease_list", json!({"all": true}));
        t.lines().find(|l| l.starts_with(&format!("{id} | "))).map(str::to_string).unwrap_or_else(|| panic!("lease {id} not listed: {t}"))
    }

    /// The lease an agent has now (its newest), as (id, state).
    fn newest_of(w: &World, agent: &str) -> (i64, String) {
        let t = w.ok("build_lease_list", json!({"all": true}));
        t.lines()
            .filter(|l| l.split(" | ").nth(1) == Some(agent))
            .filter_map(|l| Some((l.split(" | ").next()?.trim().parse::<i64>().ok()?, l.split(" | ").nth(2)?.to_string())))
            .max_by_key(|(id, _)| *id)
            .unwrap_or_else(|| panic!("{agent} has no lease: {t}"))
    }

    fn jw_lease(w: &World, agent: &str, wt: &str, cold: bool, extra: Value) -> i64 {
        let mut args = json!({"agent": agent, "worktree_path": wt, "command": format!("cargo test ({agent})"), "estimate_min": 120, "cold": cold});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            args[k] = v;
        }
        lease_id(&w.ok("build_lease_add", args))
    }

    fn position_of(w: &World, id: i64) -> i64 {
        let l = line_of(w, id);
        l.split("position ").nth(1).and_then(|s| s.split(' ').next()).and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("no position in {l}"))
    }

    /// A green lease queued behind three dev waiters holds next: the dev that holds yields at once, and the waiters it
    /// was ahead of stay behind it, in their order.
    #[test]
    fn a_green_lease_goes_first_and_the_dev_holder_yields() {
        let w = World::new("jw-first");
        w.set(true, 1);
        let a = jw_lease(&w, "a", "C:/wt/a", false, json!({}));
        assert_eq!(lease_state(&w, a), "holding");
        let (b, c, d) = (jw_lease(&w, "b", "C:/wt/b", false, json!({})), jw_lease(&w, "c", "C:/wt/c", false, json!({})), jw_lease(&w, "d", "C:/wt/d", false, json!({})));
        let g = jw_lease(&w, "jw", "C:/wt/green", false, json!({}));
        assert_eq!(lease_state(&w, g), "holding", "the green lease holds next, ahead of the three that were waiting");
        assert!(line_of(&w, g).contains("JW"), "the board marks it: {}", line_of(&w, g));
        assert_eq!(lease_state(&w, a), "released", "the dev that held yielded");
        let a2 = newest_of(&w, "a").0;
        assert!(a2 > d && lease_state(&w, a2) == "waiting", "an identical lease is queued in its place");
        assert!(line_of(&w, a).contains("yielded to JW's build") && line_of(&w, a).contains(&format!("lease {a2} is queued")), "{}", line_of(&w, a));
        assert_eq!(position_of(&w, a2), 1, "right after the JW lease: ahead of b, c and d, which waited as long");
        assert_eq!((position_of(&w, b), position_of(&w, c), position_of(&w, d)), (2, 3, 4));
        // the replacement keeps what the dev asked for
        assert!(line_of(&w, a2).contains("cargo test (a)") && line_of(&w, a2).contains("C:/wt/a"), "{}", line_of(&w, a2));
        // JW's build ends: the dev's lease is the one that holds
        w.ok("build_lease_set", json!({"id": g, "agent": "jw", "state": "released"}));
        assert_eq!(lease_state(&w, a2), "holding");
        assert_eq!(lease_state(&w, b), "waiting");
    }

    /// Two warm dev leases hold; a green lease queues: both yield, the green lease holds, and the two re-queued leases are
    /// next in their old order, ahead of a dev that queued meanwhile.
    #[test]
    fn two_warm_dev_holders_both_yield_and_come_back_in_their_old_order() {
        let w = World::new("jw-two");
        w.set(true, 2);
        let a = jw_lease(&w, "a", "C:/wt/a", false, json!({}));
        let b = jw_lease(&w, "b", "C:/wt/b", false, json!({}));
        let late = jw_lease(&w, "late", "C:/wt/late", false, json!({}));
        assert_eq!((lease_state(&w, a), lease_state(&w, b), lease_state(&w, late)), ("holding".into(), "holding".into(), "waiting".into()));
        let g = jw_lease(&w, "jw", "C:/wt/green", false, json!({}));
        assert_eq!(lease_state(&w, g), "holding");
        assert_eq!((lease_state(&w, a), lease_state(&w, b)), ("released".to_string(), "released".to_string()), "both yielded");
        let (a2, b2) = (newest_of(&w, "a").0, newest_of(&w, "b").0);
        assert_eq!((lease_state(&w, a2), lease_state(&w, b2)), ("holding".to_string(), "waiting".to_string()), "the second place went to a's replacement, b's is next");
        assert_eq!(position_of(&w, b2), 1);
        assert_eq!(position_of(&w, late), 2, "the dev that queued meanwhile is behind both");
        // what the dev sees on its next poll
        let polled = w.ok("build_lease_list", json!({"agent": "a"}));
        assert!(polled.contains("yielded to JW's build") || polled.contains(&format!("{a2} |")), "{polled}");
    }

    /// A cold green lease with one warm dev holder: the holder yields (a cold build runs alone).
    #[test]
    fn a_cold_green_lease_makes_a_warm_holder_yield() {
        let w = World::new("jw-cold");
        w.set(true, 2);
        let a = jw_lease(&w, "a", "C:/wt/a", false, json!({}));
        let g = jw_lease(&w, "jw", "C:/wt/green", true, json!({}));
        assert_eq!(lease_state(&w, g), "holding", "it holds alone");
        assert_eq!(lease_state(&w, a), "released");
        assert_eq!(lease_state(&w, newest_of(&w, "a").0), "waiting", "and the dev is queued behind it");
        assert!(line_of(&w, g).contains("cold") && line_of(&w, g).contains("JW"));
    }

    /// JW leases run first in, first out, and one never pre-empts another; nothing yields to a lease that is not waiting.
    #[test]
    fn jw_leases_run_in_order_and_never_preempt_each_other() {
        let w = World::new("jw-fifo");
        w.set(true, 1);
        let g1 = jw_lease(&w, "jw1", "C:/wt/green", false, json!({}));
        let g2 = jw_lease(&w, "jw2", "C:/wt/other", false, json!({"for_jw": true}));
        let dev = jw_lease(&w, "dev", "C:/wt/dev", false, json!({}));
        assert_eq!(lease_state(&w, g1), "holding");
        assert_eq!(lease_state(&w, g2), "waiting", "the second JW lease waits for the first: no pre-emption");
        assert_eq!(lease_state(&w, dev), "waiting");
        assert_eq!((position_of(&w, g2), position_of(&w, dev)), (1, 2), "the JW lease is ahead of the dev that was there first");
        w.ok("build_lease_set", json!({"id": g1, "agent": "jw1", "state": "released"}));
        assert_eq!(lease_state(&w, g2), "holding", "first in, first out among JW leases");
        assert_eq!(lease_state(&w, dev), "waiting");
        // nothing yields to a lease that is not waiting: a dev holding while a JW lease has timed out stays
        w.ok("build_lease_set", json!({"id": g2, "agent": "jw2", "state": "released"}));
        assert_eq!(lease_state(&w, dev), "holding");
        let late_jw = jw_lease(&w, "jw3", "C:/wt/green", false, json!({}));
        assert_eq!(lease_state(&w, dev), "released", "the dev yields to a live waiting JW lease");
        assert_eq!(lease_state(&w, late_jw), "holding", "and the JW lease holds");
    }

    /// `for_jw` behaves like the green worktree: the lease is JW's wherever it builds, and a lease on `green` needs no flag.
    #[test]
    fn the_for_jw_flag_behaves_like_the_green_worktree() {
        let w = World::new("jw-flag");
        w.set(true, 1);
        let dev = jw_lease(&w, "dev", "C:/wt/dev", false, json!({}));
        let flagged = jw_lease(&w, "cr", "C:/wt/somewhere", false, json!({"for_jw": true}));
        assert_eq!(lease_state(&w, flagged), "holding", "a flagged lease goes first and the dev yields");
        assert_eq!(lease_state(&w, dev), "released");
        assert!(line_of(&w, flagged).contains("JW"));
        let plain = jw_lease(&w, "other", "C:/wt/somewhere-else", false, json!({}));
        assert!(!line_of(&w, plain).contains("JW"), "an ordinary lease is not JW's: {}", line_of(&w, plain));
        // the leaf test is the one build.ps1 uses: a folder merely containing 'green' is not it
        let greenish = jw_lease(&w, "greenish", "C:/wt/greenhouse", false, json!({}));
        assert!(!line_of(&w, greenish).contains("JW"));
        let backslashes = jw_lease(&w, "bs", "C:\\Users\\user\\storylight-wt\\green\\", false, json!({}));
        assert!(line_of(&w, backslashes).contains("JW"), "backslashes and a trailing slash still end in green");
    }

    /// The worktree's leaf, either slash.
    #[test]
    fn the_worktree_leaf_is_read_either_way() {
        assert_eq!(worktree_leaf("C:\\Users\\user\\storylight-wt\\green"), "green");
        assert_eq!(worktree_leaf("C:/Users/user/storylight-wt/green/"), "green");
        assert_eq!(worktree_leaf("green"), "green");
    }

    /// #578: no lease holds past its cap, 20 min warm and 40 cold, however it is
    /// renewed and however faithfully its agent checks in; the place frees at the
    /// cap, the next waiter takes it, and a lease nobody is running under
    /// `lease-run` leaves a status line naming its holder.
    #[test]
    fn a_lease_ends_at_its_hold_cap_warm_20_and_cold_40() {
        let w = World::new("holdcap");
        w.set(true, 2);
        let add = |agent: &str, cold: bool| {
            lease_id(&w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo test", "estimate_min": 120, "cold": cold})))
        };
        // A cold lease runs alone (#606), so the warm cap and the cold cap are
        // checked one after the other: two warm leases first, then a cold one.
        let (warm, warm2) = (add("warm", false), add("warm2", false));
        let queued = add("queued", false);
        assert_eq!(lease_state(&w, queued), "waiting", "both places are taken");
        // Five-minute steps, the named holders checking in and renewing: nothing lapses early.
        let step = |holders: &[(i64, &str)], waiting: &[&str], mins: i64| {
            for _ in 0..mins / 5 {
                advance_clock(5 * 60);
                for a in holders.iter().map(|h| h.1).chain(waiting.iter().copied()) {
                    w.call("build_lease_list", json!({"agent": a}));
                }
                for (id, a) in holders {
                    w.call("build_lease_set", json!({"id": id, "agent": a, "estimate_min": 120}));
                }
            }
        };
        let warm_pair = [(warm, "warm"), (warm2, "warm2")];
        step(&warm_pair, &["queued"], 15);
        assert_eq!(lease_state(&w, warm), "holding", "15 min in, under the 20-min warm cap");
        step(&warm_pair, &["queued"], 5 + 5);
        assert_eq!(lease_state(&w, warm), "expired", "past 20 min the warm lease is over its cap, renewed or not");
        assert_eq!(lease_state(&w, queued), "holding", "the place freed at the cap and the next waiter took it");
        w.refused("build_lease_set", json!({"id": warm, "agent": "warm", "estimate_min": 120}), "hold cap");
        let list = w.ok("build_lease_list", json!({"all": true}));
        assert!(list.contains("over cap") && list.contains("the warm cap is 20 min"), "the listing marks it: {list}");
        let status = w.ok("status_list", json!({}));
        assert!(status.contains("(warm, warm,") && status.contains("hold cap"), "the feed names the holder: {status}");
        // Now a cold lease, alone: its cap is 40.
        w.ok("build_lease_set", json!({"id": queued, "agent": "queued", "state": "released"}));
        let cold = add("cold", true);
        assert_eq!(lease_state(&w, cold), "holding", "nobody else holds");
        let cold_one = [(cold, "cold")];
        step(&cold_one, &[], 35);
        assert_eq!(lease_state(&w, cold), "holding", "35 min in, under the 40-min cold cap");
        step(&cold_one, &[], 10);
        assert_eq!(lease_state(&w, cold), "expired", "the cold lease ends at 40 min");
        let status = w.ok("status_list", json!({}));
        assert!(status.contains("(cold, cold,"), "and so is its holder: {status}");
        // The caps are the store's meta, 20 and 40 by default.
        let m = |k: &str| -> String { store(&w).query_row("SELECT value FROM meta WHERE key=?1", [k], |r| r.get(0)).unwrap() };
        assert_eq!((m("max_hold_warm_min"), m("max_hold_cold_min")), ("20".into(), "40".into()));
        // An omitted flag counts as cold, so it gets 40.
        let o = lease_id(&w.ok("build_lease_add", json!({"agent": "omit", "worktree_path": "x", "command": "y", "estimate_min": 120})));
        assert!(w.ok("build_lease_list", json!({"all": true})).contains(&format!("{o} | omit | holding")));
        set_meta(&w, "max_hold_cold_min", "5");
        advance_clock(6 * 60);
        w.call("build_lease_list", json!({"agent": "omit"}));
        assert_eq!(lease_state(&w, o), "expired", "the cap is read from meta, so it can be tuned there");
    }

    /// #578, the Code Reviewer's point: while `lease-run` is running a command
    /// under a lease, `tick` must not free the place at the cap, or a third cargo
    /// starts beside two. `lease-run` stops its own child; only a lease with no
    /// live run is freed by `tick`.
    #[test]
    fn tick_leaves_the_cap_to_a_live_lease_run() {
        let w = World::new("liverun");
        w.set(true, 2);
        let a = lease_id(&w.ok("build_lease_add", json!({"agent": "a", "worktree_path": "x", "command": "y", "estimate_min": 120, "cold": false})));
        let b = lease_id(&w.ok("build_lease_add", json!({"agent": "b", "worktree_path": "x", "command": "y", "estimate_min": 120, "cold": false})));
        let c = lease_id(&w.ok("build_lease_add", json!({"agent": "c", "worktree_path": "x", "command": "y", "estimate_min": 120, "cold": false})));
        assert_eq!(lease_state(&w, c), "waiting");
        // a has a run in progress, b has none.
        store(&w)
            .execute("INSERT INTO lease_runs(lease_id, command, started_at) VALUES (?1, 'cargo test', ?2)", params![a, now()])
            .unwrap();
        for _ in 0..5 {
            advance_clock(5 * 60);
            for ag in ["a", "b", "c"] {
                w.call("build_lease_list", json!({"agent": ag}));
            }
        }
        assert_eq!(lease_state(&w, b), "expired", "b has no live run: freed at 20 min");
        assert_eq!(lease_state(&w, a), "holding", "a's run is live at 25 min: lease-run owns the cap, tick keeps hands off");
        assert_eq!(lease_state(&w, c), "holding", "b's place went to c, not a's");
        // The run ends (lease-run does this just before it releases): tick takes over.
        store(&w).execute("UPDATE lease_runs SET ended_at=?1", [now()]).unwrap();
        w.call("build_lease_list", json!({"agent": "a"}));
        assert_eq!(lease_state(&w, a), "expired", "no live run, past the cap");
    }

    /// #578: `lease-run` stops its own command (and what it started) at the cap,
    /// releases the lease, gives the place to the next waiter, exits with the cap
    /// code, and a command that ends by itself leaves its command line and wall
    /// time on record.
    #[test]
    fn lease_run_stops_its_command_at_the_cap_and_records_every_run() {
        let w = World::new("runcap");
        w.set(true, 1);
        let s = w.settings.borrow().clone();
        let every = std::time::Duration::from_millis(50);
        let a = lease_id(&w.ok("build_lease_add", json!({"agent": "a", "worktree_path": "x", "command": "y", "estimate_min": 120, "cold": false})));
        let b = lease_id(&w.ok("build_lease_add", json!({"agent": "b", "worktree_path": "x", "command": "y", "estimate_min": 120, "cold": false})));
        let c = lease_id(&w.ok("build_lease_add", json!({"agent": "c", "worktree_path": "x", "command": "y", "estimate_min": 120, "cold": false})));
        assert_eq!(lease_state(&w, b), "waiting");
        // A command that ends by itself: recorded with its exit code and wall time.
        let quick = vec!["/C".to_string(), "ping -n 2 127.0.0.1 >nul & exit 7".to_string()];
        assert_eq!(run_with_lease(&s, "a", "cmd", &quick, every).unwrap(), 7);
        let (cmd, ended, started, code, capped): (String, Option<i64>, i64, Option<i32>, i64) = store(&w)
            .query_row("SELECT command, ended_at, started_at, exit_code, capped FROM lease_runs WHERE lease_id=?1", [a], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap();
        assert!(cmd.starts_with("cmd /C ping -n 2"), "the child's command line is stored: {cmd}");
        assert_eq!((code, capped), (Some(7), 0));
        assert!(ended.unwrap() >= started + 1, "its wall time is stored: {started} -> {ended:?}");
        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        assert_eq!(lease_state(&w, b), "holding");
        // A cap of six seconds, and a command that would run for half a minute.
        set_meta(&w, "max_hold_warm_min", "0.1");
        let slow = vec!["/C".to_string(), "ping -n 30 127.0.0.1 >nul".to_string()];
        let began = std::time::Instant::now();
        assert_eq!(run_with_lease(&s, "b", "cmd", &slow, every).unwrap(), LEASE_CAP_EXIT);
        assert!(began.elapsed() < std::time::Duration::from_secs(20), "stopped at the cap, not at the end: {:?}", began.elapsed());
        assert_eq!(lease_state(&w, b), "released");
        assert_eq!(lease_state(&w, c), "holding", "the place went to the next waiter");
        let (n, capped): (i64, i64) = store(&w)
            .query_row("SELECT COUNT(*), SUM(capped) FROM lease_runs WHERE lease_id=?1 AND ended_at IS NOT NULL", [b], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((n, capped), (1, 1), "the run is on record, stopped at the cap");
        let list = w.ok("build_lease_list", json!({"all": true}));
        assert!(list.contains("lease-run stopped its command"), "{list}");
        assert!(!w.ok("status_list", json!({})).contains("hold cap"), "lease-run stopped it: no unattended-holder alarm");
    }

    /// Whether a process with this id is running (`tasklist` lists it).
    fn pid_alive(pid: u32) -> bool {
        let out = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).split_whitespace().any(|t| t == pid.to_string())
    }

    /// The safety property of #578: at the cap `lease-run` kills everything its
    /// command started, not just the command. If a grandchild (cargo's rustc) lived
    /// on, the place would free while it still compiled. Here the command is a
    /// PowerShell that starts a long `ping` and waits on it; both are named by pid
    /// and neither may be alive once `lease-run` returns.
    #[test]
    fn lease_run_at_the_cap_leaves_no_process_of_the_tree_alive() {
        let w = World::new("treekill");
        w.set(true, 1);
        let s = w.settings.borrow().clone();
        w.ok("build_lease_add", json!({"agent": "a", "worktree_path": "x", "command": "y", "estimate_min": 60, "cold": false}));
        set_meta(&w, "max_hold_warm_min", "0.15"); // nine seconds
        let pids = w.root.join("pids.txt");
        let script = format!(
            "$p = Start-Process ping -ArgumentList '-n','60','127.0.0.1' -PassThru -WindowStyle Hidden; \
             Set-Content -Path '{}' -Value ([string]$PID + ' ' + [string]$p.Id); Wait-Process -Id $p.Id",
            pids.display()
        );
        let cmd = vec!["-NoProfile".to_string(), "-Command".to_string(), script];
        let code = run_with_lease(&s, "a", "powershell", &cmd, std::time::Duration::from_millis(50)).unwrap();
        assert_eq!(code, LEASE_CAP_EXIT);
        let text = std::fs::read_to_string(&pids).expect("the command started its grandchild before the cap (PowerShell was slow?)");
        let ids: Vec<u32> = text.split_whitespace().map(|n| n.parse().unwrap()).collect();
        assert_eq!(ids.len(), 2, "{text}");
        // A kill is asynchronous on a busy machine: give it up to 10 s (it returns the moment the tree is gone; #676).
        for _ in 0..100 {
            if !ids.iter().any(|p| pid_alive(*p)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        for (what, pid) in [("the command (powershell)", ids[0]), ("its grandchild (ping)", ids[1])] {
            assert!(!pid_alive(pid), "{what} is still running after lease-run stopped at the cap (pid {pid})");
        }
    }

    /// A `lease-run` that is killed hard leaves its run row unended. The skip
    /// covers only the cap: the 15-minute no-check-in lapse still frees the place,
    /// so a dead `lease-run` cannot hold one for ever.
    #[test]
    fn an_unended_run_row_does_not_stop_the_silence_lapse() {
        let w = World::new("orphanrun");
        w.set(true, 1);
        let a = lease_id(&w.ok("build_lease_add", json!({"agent": "a", "worktree_path": "x", "command": "y", "estimate_min": 120, "cold": false})));
        let b = lease_id(&w.ok("build_lease_add", json!({"agent": "b", "worktree_path": "x", "command": "y", "estimate_min": 120, "cold": false})));
        store(&w)
            .execute("INSERT INTO lease_runs(lease_id, command, started_at) VALUES (?1, 'cargo test', ?2)", params![a, now()])
            .unwrap();
        // a's lease-run is gone: no check-in from a. b keeps checking in (waiting).
        for _ in 0..3 {
            advance_clock(4 * 60);
            w.call("build_lease_list", json!({"agent": "b"}));
        }
        assert_eq!(lease_state(&w, a), "holding", "12 min of silence: still inside the limit");
        advance_clock(4 * 60);
        w.call("build_lease_list", json!({"agent": "b"}));
        assert_eq!(lease_state(&w, a), "expired", "16 min of silence frees it, run row or not");
        assert_eq!(lease_state(&w, b), "holding", "and the waiter takes the place");
        let status = w.ok("status_list", json!({}));
        assert!(!status.contains("hold cap"), "it was the silence limit, not the cap: {status}");
    }

    /// `lease_step` is one turn of waiting in line from the command line: it
    /// checks the agent in, so waiting a long time keeps the place.
    #[test]
    fn waiting_from_the_command_line_checks_in_and_reports_when_the_lease_holds() {
        let w = World::new("leasestep");
        set_meta(&w, "max_hold_cold_min", "240"); // about check-ins over 40 minutes, not the hold cap
        let lease = |agent: &str, est: i64| {
            w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo test -j 2", "estimate_min": est}))
        };
        let a = lease_id(&lease("a", 240));
        let b = lease_id(&lease("b", 60));
        let step = |agent: &str| lease_step(&w.settings.borrow(), agent).unwrap();
        assert_eq!(step("b"), LeaseStep::Waiting { position: 1 });
        for _ in 0..4 {
            advance_clock(10 * 60);
            w.ok("build_lease_list", json!({"agent": "a"}));
            assert_eq!(step("b"), LeaseStep::Waiting { position: 1 }, "still in line: every step is a check-in");
        }
        assert_eq!(lease_state(&w, b), "waiting", "40 minutes on");
        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        assert_eq!(step("b"), LeaseStep::Holding { id: b });
        assert_eq!(step("nobody"), LeaseStep::None);
        // Silence still ends a place: c waits, then says nothing.
        let c = lease_id(&lease("c", 5));
        advance_clock(8 * 60);
        w.ok("build_lease_list", json!({"agent": "b"}));
        advance_clock(8 * 60);
        w.ok("build_lease_list", json!({"agent": "b"}));
        assert_eq!(step("c"), LeaseStep::Ended { id: c, state: "timed_out".into() });
    }

    #[test]
    fn a_poll_never_promotes_past_the_limit() {
        let w = World::new("leaselimit");
        let lease = |agent: &str| {
            w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/wt/x", "command": "cargo build -j 2", "estimate_min": 10}))
        };
        let a = lease_id(&lease("a"));
        let b = lease_id(&lease("b"));
        let c = lease_id(&lease("c"));
        w.ok("build_lease_set", json!({"id": a, "agent": "a", "state": "released"}));
        for agent in ["b", "c", "b"] {
            w.ok("build_lease_list", json!({"agent": agent}));
        }
        assert_eq!(lease_state(&w, b), "holding");
        assert_eq!(lease_state(&w, c), "waiting", "one place: polls promote one waiter, never two");
    }

    #[test]
    fn a_store_made_before_timed_out_existed_is_upgraded() {
        let w = World::new("leasemigrate");
        let db = w.repo.join(".git").join(DB_FILE);
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(
                "CREATE TABLE leases (
                    id            INTEGER PRIMARY KEY AUTOINCREMENT,
                    agent         TEXT NOT NULL,
                    worktree_path TEXT NOT NULL,
                    command       TEXT NOT NULL,
                    estimate_min  INTEGER NOT NULL,
                    state         TEXT NOT NULL CHECK (state IN ('waiting','holding','released','expired')),
                    created_at    INTEGER NOT NULL,
                    started_at    INTEGER,
                    expires_at    INTEGER,
                    ended_at      INTEGER
                );",
            )
            .unwrap();
            let t = now();
            c.execute(
                "INSERT INTO leases(agent, worktree_path, command, estimate_min, state, created_at, started_at, expires_at)
                 VALUES ('old', 'x', 'y', 240, 'holding', ?1, ?1, ?2)",
                params![t, t + 240 * 60],
            )
            .unwrap();
        }
        assert_eq!(lease_state(&w, 1), "holding", "the old row survives the upgrade");
        let n = lease_id(&w.ok("build_lease_add", json!({"agent": "new", "worktree_path": "x", "command": "y", "estimate_min": 10})));
        advance_clock(10 * 60);
        w.ok("build_lease_list", json!({"agent": "old"}));
        advance_clock(6 * 60);
        w.ok("build_lease_list", json!({"agent": "old"}));
        assert_eq!(lease_state(&w, n), "timed_out");
    }

    #[test]
    fn status_lists_the_last_hour_or_the_last_ten_whichever_is_fewer() {
        let w = World::new("status");
        for i in 0..12 {
            w.ok("status_add", json!({"agent": "s", "text": format!("update {i}")}));
        }
        let t = w.ok("status_list", json!({}));
        assert!(t.starts_with("10 status update(s)"), "12 in the hour, capped at 10: {t}");
        assert!(t.contains("update 11") && !t.contains("update 1\n"), "newest first: {t}");
        advance_clock(2 * 3600);
        w.ok("status_add", json!({"agent": "s", "text": "later"}));
        let t = w.ok("status_list", json!({}));
        assert!(t.starts_with("1 status update(s)"), "only one in the last hour: {t}");
        let t = w.ok("status_list", json!({"minutes": 600, "limit": 100}));
        assert!(t.starts_with("13 status update(s)"), "widened: {t}");
        assert!(w.ok("status_list", json!({"agent": "nobody"})).starts_with("No status"));
    }

    /// DVT-19: an edit that fails part-way leaves the todo as it was, not half edited.
    #[test]
    fn a_todo_edit_that_fails_part_way_changes_nothing() {
        let w = World::new("todo-atomic");
        let id = w.new_todo("Original text");
        // The store refuses the last of the three updates a text + priority + drop makes.
        store(&w)
            .execute_batch("CREATE TRIGGER no_drops BEFORE UPDATE OF dropped_at ON todos BEGIN SELECT RAISE(ABORT, 'no drops today'); END;")
            .unwrap();
        let (t, e) = w.call("todo_set", json!({"id": id, "text": "Changed text", "priority": "high", "drop": true}));
        assert!(e && t.contains("no drops today"), "{t}");
        let shown = w.ok("todo_list", json!({"id": id}));
        assert!(shown.contains("Original text") && !shown.contains("Changed text"), "the text edit was rolled back: {shown}");
        assert!(!shown.contains("priority: high"), "so was the priority: {shown}");
    }

    /// DVT-20: a `minutes` too big to turn into seconds is a year, not an overflow panic.
    #[test]
    fn a_huge_status_window_is_a_year_not_a_panic() {
        let w = World::new("status-huge");
        w.ok("status_add", json!({"agent": "s", "text": "one"}));
        let t = w.ok("status_list", json!({"minutes": i64::MAX}));
        assert!(t.contains("one"), "{t}");
    }

    /// DVT-49: the markdown export says when it wrote a page, not everything.
    #[test]
    fn the_markdown_export_header_says_when_it_shows_a_page() {
        let w = World::new("md-page");
        for i in 0..3 {
            w.ok("todo_add", json!({"text": format!("Item {i}")}));
        }
        let all = w.ok("todo_list", json!({"status": "all", "format": "markdown"}));
        assert!(!all.contains(", showing"), "everything shown, so nothing to say: {all}");
        let page = w.ok("todo_list", json!({"status": "all", "format": "markdown", "limit": 1}));
        assert!(page.contains("item(s), status: all, showing 1 from offset 0)"), "{page}");
    }

    #[test]
    fn a_schema_number_is_claimed_once() {
        let w = World::new("schema");
        let next = SHIPPED + 1;
        w.refused("schema_claim_add", json!({"number": next - 1, "agent": "a"}), "has shipped");
        w.ok("schema_claim_add", json!({"number": next, "agent": "a", "todo_id": 152}));
        w.refused("schema_claim_add", json!({"number": next, "agent": "b"}), "already claimed by a");
        w.refused("schema_claim_set", json!({"number": next, "agent": "b", "state": "released"}), "claimed by a");
        w.ok("schema_claim_set", json!({"number": next, "agent": "a", "state": "released"}));
        w.ok("schema_claim_add", json!({"number": next, "agent": "b"}));
        assert!(w.ok("schema_claim_list", json!({})).contains(&format!("v{next} | b |")));
    }

    #[test]
    fn the_settings_view_says_whether_the_dev_server_is_installed_and_registered() {
        let w = World::new("server-status");
        let local = w.root.join("localappdata");
        let exe = local.join("Storylight").join("bin").join("storylight-dev-mcp.exe");
        // Nothing installed, nothing registered.
        let none = server_status(Some(&local), Some(&w.repo));
        assert_eq!(none, ServerStatus { path: exe.to_string_lossy().into_owned(), installed: false, registered: false });
        // Installed.
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"x").unwrap();
        assert!(server_status(Some(&local), Some(&w.repo)).installed);
        // A repo whose .mcp.json lists only the app's relay is not registered; one that lists it is.
        std::fs::write(w.repo.join(".mcp.json"), r#"{"mcpServers":{"storylight":{"command":"x"}}}"#).unwrap();
        assert!(!server_status(Some(&local), Some(&w.repo)).registered);
        std::fs::write(w.repo.join(".mcp.json"), r#"{"mcpServers":{"storylight-dev":{"command":"x"}}}"#).unwrap();
        assert!(server_status(Some(&local), Some(&w.repo)).registered);
        // No local app data folder or no repo: still an answer, never an error.
        let lost = server_status(None, None);
        assert!(!lost.installed && !lost.registered && lost.path.is_empty(), "{lost:?}");
        // And the settings view carries it.
        let v = view(&w.stored());
        assert!(v.server.path.ends_with("storylight-dev-mcp.exe") || v.server.path.is_empty());
    }

    #[test]
    fn the_places_setting_saved_by_the_app_is_the_one_every_server_reads() {
        // The server has no settings of its own (its default is one place); the
        // app writes the number into the store, so both read one source.
        let w = World::new("store-places");
        // Warm builds, so the number of places is the only thing that can make one wait.
        let lease = |agent: &str| w.ok("build_lease_add", json!({"agent": agent, "worktree_path": "C:/x", "command": "cargo", "estimate_min": 10, "cold": false}));
        let a = lease_id(&lease("a"));
        let b = lease_id(&lease("b"));
        assert_eq!(lease_state(&w, a), "holding");
        assert_eq!(lease_state(&w, b), "waiting", "one place by default");
        save_store_settings(&DevSettings { max_builds: 2, ..w.stored() }).unwrap();
        // Any caller, whatever default it passes, now sees two places.
        let c = lease_id(&lease("c"));
        assert_eq!(lease_state(&w, b), "holding", "the waiter is promoted into the second place");
        assert_eq!(lease_state(&w, c), "waiting");
        save_store_settings(&DevSettings { max_builds: 9, ..w.stored() }).unwrap();
        assert_eq!(max_builds_of(&open(&resolve(&w.stored()).unwrap().db).unwrap(), 1), MAX_BUILDS_CAP, "capped at 3 however high it is asked");
    }

    #[test]
    fn the_worktree_folder_saved_by_the_app_is_the_one_claims_are_checked_against() {
        let w = World::new("store-wtroot");
        let todo = w.new_todo("**MED: claim me**");
        let wt = w.worktree("x"); // under <root>/wt, not the default <main>-wt beside the repo
        w.set_settings(&DevSettings { worktree_root: String::new(), ..w.stored() });
        w.refused("claim_add", json!({"todo_id": todo, "agent": "a", "worktree_path": wt, "branch": "wt/x"}), "not under the worktree root");
        save_store_settings(&DevSettings { worktree_root: w.wt_root.to_string_lossy().into_owned(), ..w.stored() }).unwrap();
        w.set_settings(&DevSettings { worktree_root: String::new(), ..w.stored() }); // the server passes none
        w.ok("claim_add", json!({"todo_id": todo, "agent": "a", "worktree_path": wt, "branch": "wt/x"}));
        // Saved empty again: back to the default, so the claim is refused once more.
        save_store_settings(&DevSettings { worktree_root: String::new(), ..w.stored() }).unwrap();
        let t2 = w.new_todo("**MED: and again**");
        let wt2 = w.worktree("y");
        w.refused("claim_add", json!({"todo_id": t2, "agent": "b", "worktree_path": wt2, "branch": "wt/y"}), "not under the worktree root");
    }

    #[test]
    fn a_hung_child_is_killed_after_its_time_and_a_quick_one_is_not() {
        let mut slow = std::process::Command::new("ping");
        slow.args(["-n", "8", "127.0.0.1"]);
        let t = std::time::Instant::now();
        let e = output_within(slow, std::time::Duration::from_millis(300), "ping").unwrap_err();
        assert!(e.contains("timed out"), "{e}");
        assert!(t.elapsed() < std::time::Duration::from_secs(3), "it was stopped, not waited for: {:?}", t.elapsed());
        let mut quick = std::process::Command::new("git");
        quick.arg("--version");
        let out = output_within(quick, std::time::Duration::from_secs(20), "git --version").unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).starts_with("git version"));
    }

    #[test]
    fn the_shipped_schema_is_what_main_says_not_what_the_checkout_says() {
        let w = World::new("shipped");
        // A worktree whose branch has already bumped the version (a migration
        // being built) must not move the number a claim is checked against.
        let wt = w.worktree("bump");
        std::fs::write(Path::new(&wt).join("crates/catalog/src/schema.rs"), "pub const CURRENT_VERSION: i64 = 99;\n").unwrap();
        sh(Path::new(&wt), &["commit", "-q", "-a", "-m", "bump"]);
        assert_eq!(shipped_schema(Path::new(&wt)), Ok(SHIPPED), "read from a worktree, still main's number");
        assert_eq!(shipped_schema(&w.repo), Ok(SHIPPED));
        // And a main with no such file says so instead of guessing.
        sh(&w.repo, &["rm", "-q", "-r", "crates"]);
        sh(&w.repo, &["commit", "-q", "-m", "no catalog"]);
        let e = shipped_schema(&w.repo).unwrap_err();
        assert!(e.contains("could not read the shipped schema version from main"), "{e}");
    }

    #[test]
    fn the_old_todo_md_imports_every_numbered_item_with_its_number() {
        let ParsedMd { items, decisions, notes } = parse_todo_md(TODO_MD);
        let mut ids: Vec<i64> = items.iter().map(|i| i.id).collect();
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n, "every number is unique");
        assert!(n >= 129, "the backlog had 129 numbered items, got {n}");
        let focus = items.iter().find(|i| i.id == 164).expect("#164");
        assert!(focus.text.contains("Focus map") && !focus.done, "{focus:?}");
        let analysis = items.iter().find(|i| i.id == 170).expect("#170");
        assert!(analysis.text.contains("Composition"), "the item keeps its continuation lines");
        assert!(items.iter().find(|i| i.id == 42).unwrap().done, "a struck-through item is done");
        assert!(!ids.contains(&1), "the Sequencing list's 1. 2. 3. are not todos");
        assert_eq!(decisions.len(), 3, "{decisions:?}");
        let sections: Vec<&str> = notes.iter().map(|(s, _)| s.as_str()).collect();
        assert!(sections.iter().any(|s| s.starts_with("Masking")), "a section's opening note is kept: {sections:?}");
        assert!(notes.iter().any(|(_, n)| n.contains("26.6k lines")));
    }

    // ---- the dev tab's read (overview) ----------------------------------

    fn ids(v: &Value) -> Vec<i64> {
        v["todos"].as_array().map(|a| a.iter().filter_map(|t| t["id"].as_i64()).collect()).unwrap_or_default()
    }

    /// Four todos in the four states, all carrying `zzq` so a query isolates
    /// them from the imported backlog: (open, claimed, done, dropped).
    fn four_states(w: &World) -> (i64, i64, i64, i64) {
        let o = w.new_todo("zzq open one");
        let c = w.new_todo("zzq claimed one");
        let d = w.new_todo("zzq done one");
        let x = w.new_todo("zzq dropped one");
        let wc = w.worktree("c");
        let wd = w.worktree("d");
        assert!(!w.claim(c, "agent-c", &wc, "wt/c").1);
        let (r, e) = w.claim(d, "agent-d", &wd, "wt/d");
        assert!(!e, "{r}");
        w.ok("claim_set", json!({"id": claim_id(&r), "agent": "agent-d", "state": "done"}));
        w.ok("todo_set", json!({"id": x, "drop": true}));
        (o, c, d, x)
    }

    #[test]
    fn overview_filters_by_status_and_counts_every_state() {
        let w = World::new("ov-filter");
        let (o, c, d, x) = four_states(&w);
        let cat = &w.stored();

        let v = overview(cat, "active", "zzq", "").unwrap();
        assert_eq!(ids(&v), vec![o, c], "active = open + claimed: {v}");
        assert_eq!(v["counts"], json!({"open": 1, "claimed": 1, "done": 1, "dropped": 1}), "the counts cover every state of the query");
        assert_eq!(ids(&overview(cat, "done", "zzq", "").unwrap()), vec![d]);
        assert_eq!(ids(&overview(cat, "dropped", "zzq", "").unwrap()), vec![x]);
        assert_eq!(ids(&overview(cat, "open", "zzq", "").unwrap()), vec![o]);
        assert_eq!(ids(&overview(cat, "claimed", "zzq", "").unwrap()), vec![c]);
        assert_eq!(ids(&overview(cat, "all", "zzq", "").unwrap()), vec![o, c, d, x]);
        assert!(overview(cat, "bogus", "zzq", "").is_err(), "an unknown status is an error");

        let row = &overview(cat, "all", "zzq claimed", "").unwrap()["todos"][0];
        assert_eq!(row["id"], json!(c));
        assert!(row["status"].as_str().unwrap().starts_with("claimed by agent-c"), "{row}");
        assert_eq!(row["text"], json!("zzq claimed one"));
        assert_eq!(row["title"], json!("zzq claimed one"));
        assert!(row.get("section").is_some());
    }

    #[test]
    fn overview_carries_claims_status_leases_and_schema() {
        let w = World::new("ov-tables");
        let (_, c, _, _) = four_states(&w);
        w.ok("status_add", json!({"agent": "agent-s", "text": "zzq status text"}));
        w.ok("build_lease_add", json!({"agent": "agent-l", "worktree_path": "C:/wt/x", "command": "cargo test", "estimate_min": 5}));
        w.ok("schema_claim_add", json!({"number": SHIPPED + 1, "agent": "agent-m"}));
        let v = overview(&w.stored(), "active", "zzq", "").unwrap();

        let claims = v["claims"].as_array().expect("claims");
        let cc = claims.iter().find(|r| r["todo_id"] == json!(c)).expect("the active claim");
        assert_eq!((cc["agent"].as_str(), cc["state"].as_str()), (Some("agent-c"), Some("active")));
        assert!(claims.iter().any(|r| r["state"] == json!("done")), "finished claims are history, kept");
        assert_eq!(v["status"][0]["text"], json!("zzq status text"));
        assert_eq!(v["status"][0]["agent"], json!("agent-s"));
        assert_eq!(v["leases"][0]["agent"], json!("agent-l"));
        assert_eq!(v["leases"][0]["state"], json!("holding"));
        assert_eq!(v["leases"][0]["lapsed"], json!(false));
        assert_eq!(v["schema_claims"][0]["agent"], json!("agent-m"));
        assert_eq!(v["schema_version"], json!(SHIPPED));
        assert_eq!(v["max_builds"], json!(1));
    }

    #[test]
    fn overview_flags_a_lapsed_lease_without_ticking_it() {
        let w = World::new("ov-lapse");
        w.ok("build_lease_add", json!({"agent": "agent-l", "worktree_path": "C:/wt/x", "command": "cargo test", "estimate_min": 1}));
        advance_clock(600);
        let v = overview(&w.stored(), "active", "", "").unwrap();
        assert_eq!(v["leases"][0]["state"], json!("holding"), "a read changes nothing");
        assert_eq!(v["leases"][0]["lapsed"], json!(true), "...but says the estimate has run out");
        // The real state is still 'holding' in the store: only a dev-tool call ticks it.
        let conn = open(&resolve(&w.stored()).unwrap().db).unwrap();
        let st: String = conn.query_row("SELECT state FROM leases ORDER BY id DESC LIMIT 1", [], |r| r.get(0)).unwrap();
        assert_eq!(st, "holding");
    }

    #[test]
    fn overview_of_a_missing_store_is_an_error_and_creates_nothing() {
        let w = World::new("ov-missing");
        let db = w.root.join("repo/.git").join(DB_FILE);
        assert!(!db.exists());
        let e = overview(&w.stored(), "active", "", "").unwrap_err();
        assert!(e.contains("does not exist"), "{e}");
        assert!(!db.exists(), "a read must not create the store");
        for ext in ["-wal", "-shm"] {
            assert!(!w.root.join("repo/.git").join(format!("{DB_FILE}{ext}")).exists());
        }
    }

    #[test]
    fn overview_uses_the_store_the_tools_use_even_from_a_worktree() {
        let w = World::new("ov-wt");
        let todo = w.new_todo("zzq from the tools");
        // Settings that point at a worktree of the repo, not the main checkout.
        let wt = w.worktree("x");
        w.set(true, 1);
        w.set_settings(&DevSettings { dev_mode: true, repo: wt, worktree_root: w.wt_root.to_string_lossy().into_owned(), max_builds: 1 });
        let v = overview(&w.stored(), "all", "zzq", "").unwrap();
        assert_eq!(ids(&v), vec![todo], "the same .git/storylight-dev.sqlite as the MCP tools: {v}");
    }

    #[test]
    fn overview_reads_while_another_connection_holds_the_store_open() {
        let w = World::new("ov-wal");
        w.new_todo("zzq first");
        // A builder's connection, open and mid-session: its newest write sits in
        // the WAL, not yet in the main file.
        let db = resolve(&w.stored()).unwrap().db;
        let writer = open(&db).unwrap();
        writer
            .execute("INSERT INTO todos(text, section, created_at, updated_at) VALUES ('zzq second', '', 1, 1)", [])
            .unwrap();
        let v = overview(&w.stored(), "all", "zzq", "").unwrap();
        assert_eq!(v["todos"].as_array().unwrap().len(), 2, "the read sees the writer's commit: {v}");

        // The case a busy timeout would bite: the writer is mid-transaction,
        // holding the write lock. A WAL reader neither waits for it nor sees
        // its uncommitted row.
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        writer
            .execute("INSERT INTO todos(text, section, created_at, updated_at) VALUES ('zzq third', '', 1, 1)", [])
            .unwrap();
        let t = std::time::Instant::now();
        let v = overview(&w.stored(), "all", "zzq", "").expect("a read while a writer holds the lock is not an error");
        // A blocked reader waits the whole 5 s; a slow machine (a full workspace
        // test run alongside other builds) can stretch a free read past 1 s, so the
        // bound sits just under the timeout rather than at a free read's best case.
        assert!(t.elapsed() < std::time::Duration::from_secs(4), "it must not wait out the 5 s busy timeout: {:?}", t.elapsed());
        assert_eq!(v["todos"].as_array().unwrap().len(), 2, "...and does not see the uncommitted row: {v}");
        writer.execute_batch("ROLLBACK").unwrap();
        // (A read-only open of a WAL store may create its -wal/-shm files when no
        // writer is open; only a MISSING store is promised to stay uncreated.)
    }

    // ------------------------------------------------------------ priorities (#493)

    #[test]
    fn parse_priority_reads_only_what_the_text_says() {
        let audit = |bullets: &str| {
            format!("**Export / deliver** - open.\n\nAudit 2026-10-08, findings filed against this todo (the audit's own words):\n{bullets}")
        };
        let cases: Vec<(String, Option<&str>)> = vec![
            ("**CRITICAL: Import replaces a photo**\ndetail".into(), Some("critical")),
            ("**HIGH: x**".into(), Some("high")),
            ("**MED: x**".into(), Some("med")),
            ("**LOW: x**".into(), Some("low")),
            ("HIGH: without the asterisks".into(), Some("high")),
            ("**LOW/NIT checklist: Import**\n- a".into(), Some("low")),
            ("**HIGH: x**\nAudit 2026-10-08, findings:\n- A-1 (LOW, CONFIRMED; f)".into(), Some("high")), // its own title wins
            (audit("- MSG-3 (MED, CONFIRMED; a.md): t\n- MSG-4 (LOW, CONFIRMED; b.md): t"), Some("med")),
            (audit("- A-1 (LOW, CONFIRMED; a.md): t\n- A-2 (HIGH, CONFIRMED; b.md): t\n- A-3 (MED, CONFIRMED; c.md): t"), Some("high")),
            // No guessing: a severity word inside prose is not a priority.
            ("Fix the HIGH latency in the thing".into(), None),
            ("**Analysis tab: arrow-key decode queue** (reviewer 14:05, MED): holding".into(), None),
            ("**MEDIUM-sized change**".into(), None),
            ("**HIGH-contrast mode**".into(), None),
            ("**Plain title**\nAudit 2026-10-08, findings:\n- no severity here".into(), None),
            (String::new(), None),
        ];
        for (text, want) in &cases {
            assert_eq!(parse_priority(text), *want, "for {text:?}");
        }
    }

    /// A store made before priorities existed: three todos, the import marker
    /// already set so the old TODO.md is not imported over them.
    fn old_store(w: &World) -> PathBuf {
        let db = w.repo.join(".git").join(DB_FILE);
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE todos (
                id INTEGER PRIMARY KEY AUTOINCREMENT, text TEXT NOT NULL, section TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, dropped_at INTEGER);
             INSERT INTO meta VALUES ('todo_md_imported', 'test');
             INSERT INTO todos(id, text, created_at, updated_at) VALUES (1, '**HIGH: old high**', 1, 1);
             INSERT INTO todos(id, text, created_at, updated_at) VALUES (2, '**MED: old med**', 1, 1);
             INSERT INTO todos(id, text, created_at, updated_at) VALUES (3, 'Plain old todo', 1, 1);",
        )
        .unwrap();
        db
    }

    fn priority_of(db: &Path, id: i64) -> Option<String> {
        let c = Connection::open(db).unwrap();
        c.query_row("SELECT priority FROM todos WHERE id=?1", [id], |r| r.get(0)).unwrap()
    }

    #[test]
    fn an_old_store_gains_the_priority_column_and_is_backfilled_once() {
        let w = World::new("prio-migrate");
        let db = old_store(&w);
        w.ok("todo_list", json!({})); // the first tool call opens, and so migrates, the store
        assert_eq!(priority_of(&db, 1).as_deref(), Some("high"));
        assert_eq!(priority_of(&db, 2).as_deref(), Some("med"));
        assert_eq!(priority_of(&db, 3), None, "no word in the text, no priority");

        // Someone clears one on purpose; the next open must not put it back.
        Connection::open(&db).unwrap().execute("UPDATE todos SET priority=NULL WHERE id=1", []).unwrap();
        w.ok("todo_list", json!({}));
        assert_eq!(priority_of(&db, 1), None, "the backfill ran once, guarded by a meta key");
        let marked: i64 = Connection::open(&db)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM meta WHERE key='priority_backfilled'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(marked, 1);
    }

    /// The lines of a list reply as (id, priority column).
    fn listed_priorities(w: &World, args: Value) -> Vec<(i64, String)> {
        w.ok("todo_list", args)
            .lines()
            .filter(|l| l.starts_with('#'))
            .map(|l| {
                let f: Vec<&str> = l.split(" | ").collect();
                (f[0][1..].parse().unwrap(), f[2].to_string())
            })
            .collect()
    }

    #[test]
    fn todos_take_a_priority_that_lists_filter_and_sort_by() {
        let w = World::new("prio-tools");
        let add = |text: &str, p: Option<&str>| -> i64 {
            let mut a = json!({"text": text, "section": "zzp"});
            if let Some(p) = p {
                a["priority"] = json!(p);
            }
            let t = w.ok("todo_add", a);
            t.split('#').nth(1).and_then(|s| s.split(':').next()).and_then(|n| n.parse().ok()).unwrap()
        };
        let unset = add("zzp plain", None);
        let low = add("zzp low one", Some("low"));
        let crit = add("zzp critical one", Some("critical"));
        let high = add("zzp high one", Some("HIGH")); // case does not matter
        let from_text = add("**MED: zzp from its title**", None); // the text says it, so it is taken
        let high2 = add("zzp second high", Some("high"));

        let all = listed_priorities(&w, json!({"query": "zzp"}));
        assert_eq!(
            all,
            vec![
                (crit, "critical".to_string()),
                (high, "high".into()),
                (high2, "high".into()),
                (from_text, "med".into()),
                (low, "low".into()),
                (unset, "-".into()),
            ],
            "critical > high > med > low > unset, then by id"
        );
        assert_eq!(listed_priorities(&w, json!({"query": "zzp", "priority": "high"})).len(), 2);
        assert_eq!(
            listed_priorities(&w, json!({"query": "zzp", "priority": "unset"})),
            vec![(unset, "-".to_string())]
        );
        w.refused("todo_list", json!({"priority": "urgent"}), "critical, high, med, low");
        w.refused("todo_add", json!({"text": "x", "priority": "urgent"}), "critical, high, med, low");

        // One todo: shown, changed, cleared.
        let first = |id: i64| w.ok("todo_list", json!({"id": id})).lines().next().unwrap().to_string();
        assert!(first(unset).contains("priority: unset"), "{}", first(unset));
        w.ok("todo_set", json!({"id": unset, "priority": "med"}));
        assert!(first(unset).contains("priority: med"), "{}", first(unset));
        w.ok("todo_set", json!({"id": unset, "priority": ""}));
        assert!(first(unset).contains("priority: unset"), "{}", first(unset));
        w.refused("todo_set", json!({"id": unset, "priority": "urgent"}), "critical, high, med, low");
        // Replacing the text does not re-derive it.
        w.ok("todo_set", json!({"id": crit, "text": "zzp critical, retitled"}));
        assert_eq!(listed_priorities(&w, json!({"query": "retitled"})), vec![(crit, "critical".to_string())]);

        // A done todo keeps its priority.
        let wt = w.worktree("prio");
        let (c, _) = w.claim(high, "agent-p", &wt, "wt/prio");
        w.ok("claim_set", json!({"id": claim_id(&c), "agent": "agent-p", "state": "done"}));
        let done = listed_priorities(&w, json!({"query": "zzp high one", "status": "done"}));
        assert_eq!(done, vec![(high, "high".to_string())]);
    }

    #[test]
    fn overview_carries_priority_filters_and_sorts_by_it() {
        let w = World::new("prio-ov");
        let add = |text: &str, p: &str| -> i64 {
            let t = w.ok("todo_add", json!({"text": text, "priority": p}));
            t.split('#').nth(1).and_then(|s| s.split(':').next()).and_then(|n| n.parse().ok()).unwrap()
        };
        let unset = add("zzo plain", "");
        let low = add("zzo low", "low");
        let high = add("zzo high", "high");
        let cat = &w.stored();

        let v = overview(cat, "all", "zzo", "").unwrap();
        assert_eq!(ids(&v), vec![high, low, unset], "sorted critical > high > med > low > unset: {v}");
        let by_id = |id: i64| v["todos"].as_array().unwrap().iter().find(|t| t["id"] == json!(id)).unwrap().clone();
        assert_eq!(by_id(high)["priority"], json!("high"));
        assert_eq!(by_id(unset)["priority"], json!(null));
        assert_eq!(v["priority_counts"], json!({"critical": 0, "high": 1, "med": 0, "low": 1, "unset": 1}), "{v}");

        assert_eq!(ids(&overview(cat, "all", "zzo", "high").unwrap()), vec![high]);
        let narrowed = overview(cat, "all", "zzo", "low").unwrap();
        assert_eq!(ids(&narrowed), vec![low]);
        assert_eq!(narrowed["priority_counts"]["high"], json!(1), "the chips keep counting the other levels");
        assert_eq!(ids(&overview(cat, "all", "zzo", "unset").unwrap()), vec![unset]);
        assert_eq!(ids(&overview(cat, "all", "zzo", "any").unwrap()).len(), 3);
        assert!(overview(cat, "all", "zzo", "urgent").is_err());
    }

    #[test]
    fn overview_cuts_nothing_off() {
        let w = World::new("ov-nocap");
        let t = w.new_todo("zzc todo");
        let db = resolve(&w.stored()).unwrap().db;
        let c = open(&db).unwrap();
        for i in 0..350 {
            c.execute(
                "INSERT INTO claims(todo_id, agent, worktree_path, branch, state, created_at) VALUES (?1, 'zzc', '', ?2, 'released', 1)",
                params![t, format!("wt/zzc{i}")],
            )
            .unwrap();
        }
        for i in 0..250 {
            c.execute("INSERT INTO status(agent, text, at) VALUES ('zzc', ?1, 1)", [format!("post {i}")]).unwrap();
        }
        for i in 0..60 {
            c.execute(
                "INSERT INTO leases(agent, worktree_path, command, estimate_min, state, created_at) VALUES ('zzc', 'x', ?1, 5, 'released', 1)",
                [format!("cmd {i}")],
            )
            .unwrap();
        }
        for i in 0..40 {
            c.execute(
                "INSERT INTO schema_claims(number, agent, state, claimed_at) VALUES (?1, 'zzc', 'released', 1)",
                [1000 + i],
            )
            .unwrap();
        }
        let v = overview(&w.stored(), "all", "zzc", "").unwrap();
        let n = |k: &str| v[k].as_array().unwrap().len();
        assert_eq!((n("claims"), n("status"), n("leases"), n("schema_claims")), (350, 250, 60, 40), "nothing is cut: {}", v["store"]);
    }

    #[test]
    fn overview_carries_the_section_notes() {
        let w = World::new("ov-sections");
        w.new_todo("zzn todo");
        let db = resolve(&w.stored()).unwrap().db;
        let c = open(&db).unwrap();
        c.execute("INSERT OR REPLACE INTO sections(name, note) VALUES ('zzn B', 'second note')", []).unwrap();
        c.execute("INSERT OR REPLACE INTO sections(name, note) VALUES ('zzn A', 'first note')", []).unwrap();
        let v = overview(&w.stored(), "all", "zzn", "").unwrap();
        let named: Vec<(String, String)> = v["sections"]
            .as_array()
            .expect("the overview lists the sections")
            .iter()
            .filter(|s| s["name"].as_str().unwrap_or("").starts_with("zzn"))
            .map(|s| (s["name"].as_str().unwrap().to_string(), s["note"].as_str().unwrap().to_string()))
            .collect();
        assert_eq!(
            named,
            vec![("zzn A".to_string(), "first note".to_string()), ("zzn B".to_string(), "second note".to_string())],
            "every section note, by name"
        );
    }

    /// #765: a store made before `lane` and `ahead` existed gains the columns when it is opened, and keeps its old rows.
    #[test]
    fn an_old_store_gains_the_lane_and_ahead_columns() {
        let dir = std::env::temp_dir().join(format!("sl-oldstore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("dev.sqlite");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE commands (id TEXT PRIMARY KEY, command TEXT NOT NULL, origin TEXT NOT NULL, initiated_at REAL NOT NULL, ok INTEGER NOT NULL, size INTEGER);
                 INSERT INTO commands VALUES ('old','stack.set','frontend',1.0,1,NULL);",
            )
            .unwrap();
        }
        write_timings(&db, &[timing_row("new", "stack.set", 2.0)]).unwrap();
        let conn = open(&db).unwrap();
        let got: Vec<(String, Option<String>, Option<i64>)> = conn
            .prepare("SELECT id, lane, ahead FROM commands ORDER BY initiated_at")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(got, vec![("old".into(), None, None), ("new".into(), Some("lane:stack.set".into()), Some(2))]);
    }

    /// #762 O3: every command, long frame and slow input carries the context it was taken in, and the three filters (first input after 10 s
    /// idle, window not focused, a background task running) change what each table counts. A store made before the columns existed gains them.
    #[test]
    fn measurements_carry_their_context_and_the_filters_change_the_counts() {
        let dir = std::env::temp_dir().join(format!("sl-context-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("dev.sqlite");
        {
            // a store from before O3: both tables exist without the context columns
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE long_frames (at REAL NOT NULL, duration_ms REAL NOT NULL, blocking_ms REAL NOT NULL, render_ms REAL NOT NULL, culprit TEXT NOT NULL, scripts TEXT NOT NULL);
                 CREATE TABLE inputs (page INTEGER NOT NULL, interaction INTEGER NOT NULL, at REAL NOT NULL, kind TEXT NOT NULL, delay_ms REAL NOT NULL, processing_ms REAL NOT NULL, duration_ms REAL NOT NULL, PRIMARY KEY (page, interaction));
                 INSERT INTO long_frames VALUES (1.0, 90.0, 40.0, 5.0, 'old', '[]');",
            )
            .unwrap();
        }
        let ctx = |focused: bool, idle: f64, tasks: &str| Context { focused: Some(focused), visible: Some(true), idle_s: Some(idle), tasks: Some(tasks.into()) };
        // four commands: the first press after a long idle; one in an unfocused window; one with a quality pass running; one with all quiet
        let mut a = timing_row("a", "stack.set", 100.0);
        a.ctx = ctx(true, 42.0, "");
        let mut b = timing_row("b", "stack.set", 101.0);
        b.ctx = ctx(false, 0.5, "");
        let mut c = timing_row("c", "stack.set", 102.0);
        c.ctx = ctx(true, 1.0, "quality,grouping");
        let mut d = timing_row("d", "stack.set", 103.0);
        d.ctx = ctx(true, 2.0, "");
        let e = timing_row("e", "stack.set", 104.0); // no context known (a tool's request)
        write_timings(&db, &[a, b, c, d, e]).unwrap();
        let count = |f: &timings::Filters| timings::report_filtered(&db, "", 0.0, 100, f).unwrap()["count"].as_i64().unwrap();
        let none = timings::Filters::default();
        let only = |idle: bool, unfocused: bool, task: bool| timings::Filters { idle_10s: idle, unfocused, task_running: task };
        assert_eq!(count(&none), 5);
        assert_eq!(count(&only(true, false, false)), 1, "the first press after 10 s idle");
        assert_eq!(count(&only(false, true, false)), 1, "the window was not focused");
        assert_eq!(count(&only(false, false, true)), 1, "a task was running");
        assert_eq!(count(&only(true, false, true)), 0, "the filters add up: idle and a task running is nobody");
        assert_eq!(timings::Filters::parse(&["idle10".into(), "task".into(), "nonsense".into()]), only(true, false, true));
        // long frames and slow inputs, the same
        let lf = |at: f64, c: Context| LongFrame { at, duration_ms: 100.0, blocking_ms: 50.0, render_ms: 5.0, culprit: "x".into(), scripts: "[]".into(), ctx: c };
        write_long_frames(&db, &[lf(2.0, ctx(true, 30.0, "")), lf(3.0, ctx(false, 1.0, "grouping"))]).unwrap();
        assert_eq!(timings::long_frames(&db, 0.0).unwrap()["count"], 3, "the frame from the old store is still there");
        assert_eq!(timings::long_frames_filtered(&db, 0.0, &only(true, false, false)).unwrap()["count"], 1);
        assert_eq!(timings::long_frames_filtered(&db, 0.0, &only(false, true, true)).unwrap()["count"], 1, "unfocused with a task running");
        let inp = |n: i64, c: Context| InputRow { page: 1, interaction: n, at: 5.0, kind: "keydown".into(), delay_ms: 0.0, processing_ms: 1.0, duration_ms: 300.0, ctx: c };
        write_inputs(&db, &[inp(1, ctx(true, 20.0, "")), inp(2, ctx(true, 1.0, ""))]).unwrap();
        assert_eq!(timings::inputs_filtered(&db, 0.0, &only(true, false, false)).unwrap()["count"], 1);
        assert_eq!(timings::inputs(&db, 0.0).unwrap()["count"], 2);
        // what is stored is what was sent
        let conn = open(&db).unwrap();
        let (f, v, i, t): (i64, i64, f64, String) = conn.query_row("SELECT focused, visible, idle_s, tasks FROM commands WHERE id='c'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!((f, v, i, t.as_str()), (1, 1, 1.0, "quality,grouping"));
    }

    #[test]
    fn queue_samples_are_written_reported_by_queue_and_purged_and_cleared() {
        let dir = std::env::temp_dir().join(format!("sl-queues-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("dev.sqlite");
        let s = |at: f64, queue: &str, depth: i64, peak: i64| QueueSample { at, queue: queue.into(), depth, peak };
        write_queue_samples(
            &db,
            &[s(10.0, "dispatcher", 0, 3), s(11.5, "dispatcher", 40, 100), s(13.0, "dispatcher", 0, 40), s(11.5, "lane:stack.set", 2, 2)],
        )
        .unwrap();
        let r = timings::queues(&db, 0.0).unwrap();
        let q = r["queues"].as_array().unwrap();
        assert_eq!(q.len(), 2);
        assert_eq!(q[0]["name"], "dispatcher", "the queue that got longest first");
        assert_eq!(q[0]["max_peak"], 100);
        assert_eq!(q[0]["series"].as_array().unwrap().len(), 3);
        assert_eq!(q[1]["name"], "lane:stack.set");
        assert_eq!(q[1]["max_peak"], 2);
        assert_eq!(timings::queues(&db, 12.0).unwrap()["queues"].as_array().unwrap().len(), 1, "only the window asked for");
        purge_timings(&db, 11.0).unwrap();
        assert_eq!(timings::queues(&db, 0.0).unwrap()["queues"][0]["series"].as_array().unwrap().len(), 2, "the oldest sample is purged");
        timings::clear(&db).unwrap();
        assert!(timings::queues(&db, 0.0).unwrap()["queues"].as_array().unwrap().is_empty());
    }

    /// #762: long frames are written, reported worst first with the script that took longest, windowed, purged and cleared.
    #[test]
    fn long_frames_are_written_reported_worst_first_and_purged_and_cleared() {
        let dir = std::env::temp_dir().join(format!("sl-longframes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("dev.sqlite");
        let f = |at: f64, ms: f64, culprit: &str| LongFrame { at, duration_ms: ms, blocking_ms: ms - 10.0, render_ms: 8.0, culprit: culprit.into(), scripts: "[]".into(), ctx: Context::default() };
        write_long_frames(&db, &[f(10.0, 80.0, "paintGridFlags"), f(11.0, 130.0, "renderCollection"), f(12.0, 60.0, "paintGridFlags")]).unwrap();
        let r = timings::long_frames(&db, 0.0).unwrap();
        assert_eq!(r["count"], 3);
        assert_eq!(r["worst_ms"], 130.0);
        let rows = r["frames"].as_array().unwrap();
        assert_eq!(rows[0]["culprit"], "renderCollection", "the worst frame first");
        let by = r["by_culprit"].as_array().unwrap();
        assert_eq!((by[0]["culprit"].as_str().unwrap(), by[0]["count"].as_i64().unwrap()), ("paintGridFlags", 2), "the script that held up most frames first");
        assert_eq!(timings::long_frames(&db, 11.5).unwrap()["count"], 1, "only the window asked for");
        purge_timings(&db, 11.0).unwrap();
        assert_eq!(timings::long_frames(&db, 0.0).unwrap()["count"], 2, "the oldest frame is purged");
        timings::clear(&db).unwrap();
        assert_eq!(timings::long_frames(&db, 0.0).unwrap()["count"], 0);
    }

    /// #762 O2b: slow inputs are written (a key's up merges into its down), reported with the count over 200 and 500 ms and a rate per
    /// hour, windowed, purged and cleared.
    #[test]
    fn inputs_are_written_merged_by_interaction_reported_with_the_inp_headline_and_purged_and_cleared() {
        let dir = std::env::temp_dir().join(format!("sl-inputs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("dev.sqlite");
        let i = |n: i64, at: f64, delay: f64, total: f64| InputRow { page: 1, interaction: n, at, kind: "keydown".into(), delay_ms: delay, processing_ms: 5.0, duration_ms: total, ctx: Context::default() };
        // two hours of use: one slow key press (its up is the same interaction), one very slow, one only a little slow
        write_inputs(&db, &[i(1, 3600.0, 150.0, 260.0), i(2, 7200.0, 20.0, 640.0), i(3, 7200.5, 0.0, 80.0)]).unwrap();
        write_inputs(&db, &[i(1, 3600.1, 10.0, 30.0)]).unwrap();
        let r = timings::inputs(&db, 0.0).unwrap();
        assert_eq!(r["count"], 3, "the key up is the same interaction as its down");
        assert_eq!((r["over_200_ms"].as_i64(), r["over_500_ms"].as_i64()), (Some(2), Some(1)));
        assert_eq!(r["worst_ms"], 640.0);
        assert_eq!(r["rows"][0]["duration_ms"], 640.0, "the slowest first");
        let slow = r["rows"].as_array().unwrap().iter().find(|x| x["delay_ms"] == 150.0).expect("the 150 ms wait is kept, not overwritten by the smaller up");
        assert_eq!(slow["duration_ms"], 260.0);
        assert!((r["per_hour_over_200"].as_f64().unwrap() - 2.0).abs() < 0.01, "two in the hour of use between the first and last input: {}", r["per_hour_over_200"]);
        assert_eq!(timings::inputs(&db, 5000.0).unwrap()["count"], 2, "only the window asked for");
        purge_timings(&db, 5000.0).unwrap();
        assert_eq!(timings::inputs(&db, 0.0).unwrap()["count"], 2, "the oldest is purged");
        timings::clear(&db).unwrap();
        assert_eq!(timings::inputs(&db, 0.0).unwrap()["count"], 0);
    }

    fn timing_row(id: &str, command: &str, at: f64) -> CommandRow {
        let st = |log_event: &str, at: f64| StampRow { log_event: log_event.into(), at };
        CommandRow {
            ctx: Context::default(),
            id: id.into(),
            command: command.into(),
            origin: "frontend".into(),
            initiated_at: at,
            ok: true,
            size: Some(3),
            lane: "lane:stack.set".into(),
            ahead: 2,
            stamps: vec![st("initiated", at), st("applied", at + 0.02)],
        }
    }

    #[test]
    fn timings_are_written_and_requests_older_than_the_cutoff_go() {
        let w = World::new("timings-store");
        let db = resolve(&w.stored()).unwrap().db;
        let day = 86_400.0;
        let now = 1_800_000_000.0;
        write_timings(&db, &[timing_row("old", "stack.set", now - 31.0 * day), timing_row("new", "stack.set", now - day)]).unwrap();
        write_timings(&db, &[timing_row("new", "stack.set", now - day)]).unwrap(); // the same id again replaces
        let conn = open(&db).unwrap();
        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM commands"), 2);
        assert_eq!(count("SELECT COUNT(*) FROM stamps"), 4, "two events each, not four for the replaced one");
        assert_eq!(purge_timings(&db, now - 30.0 * day).unwrap(), 1);
        assert_eq!(count("SELECT COUNT(*) FROM commands"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM stamps WHERE id='old'"), 0, "its events go with it");
        assert_eq!(count("SELECT COUNT(*) FROM stamps WHERE id='new'"), 2);
    }

    /// The id a `question_add` reply names ("Added question 7: ...").
    fn question_id(reply: &str) -> i64 {
        reply.strip_prefix("Added question ").and_then(|s| s.split(':').next()).and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("no question id in {reply}"))
    }

    /// #569: add, list, answer round trip; the list filters; a drop keeps its number.
    #[test]
    fn questions_round_trip_filter_and_never_reuse_a_number() {
        let w = World::new("questions-roundtrip");
        let todo = w.new_todo("zzq a todo");
        let a = question_id(&w.ok("question_add", json!({"agent": "a1", "kind": "decide", "text": "zzq colour or colour?", "recommendation": "colour", "todo": todo})));
        let b = question_id(&w.ok("question_add", json!({"agent": "a2", "kind": "do", "text": "zzq plug in the drive"})));
        assert!(a > 107 && b == a + 1, "new numbers continue after the imported ones: {a}, {b}");
        w.refused("question_add", json!({"agent": "a1", "kind": "maybe", "text": "x"}), "kind");
        w.refused("question_add", json!({"agent": "a1", "kind": "do", "text": "  "}), "text is required");

        let open = w.ok("question_list", json!({"query": "zzq"}));
        assert!(open.contains(&format!("{a} | decide")) && open.contains(&format!("{b} | do")), "{open}");
        assert!(w.ok("question_list", json!({"todo": todo, "query": "zzq"})).contains("colour or colour"));
        assert!(!w.ok("question_list", json!({"todo": todo, "query": "zzq"})).contains("plug in"), "the todo filter");
        let one = w.ok("question_list", json!({"id": a}));
        assert!(one.contains("Recommendation: colour") && one.contains("asked by a1"), "{one}");

        w.ok("question_set", json!({"agent": "a1", "id": a, "answer": "\"colour, please\"", "by": "Planner"}));
        assert!(!w.ok("question_list", json!({"query": "zzq"})).contains(&format!("{a} |")), "answered leaves the open list");
        let done = w.ok("question_list", json!({"status": "answered", "query": "zzq"}));
        assert!(done.contains(&format!("{a} |")) && !done.contains(&format!("{b} |")), "{done}");
        assert!(w.ok("question_list", json!({"id": a})).contains("colour, please"));
        assert!(w.ok("question_list", json!({"status": "all", "query": "zzq"})).contains(&format!("{b} |")));
        w.refused("question_list", json!({"status": "pending"}), "status must be");

        // Dropping keeps the row, so its number is never handed out again.
        w.ok("question_set", json!({"agent": "a1", "id": b, "drop": true}));
        assert!(w.ok("question_list", json!({"status": "dropped"})).contains(&format!("{b} |")));
        let c = question_id(&w.ok("question_add", json!({"agent": "a1", "kind": "do", "text": "zzq next"})));
        assert!(c > b, "a dropped number is not reused: {c} after {b}");
        w.ok("question_set", json!({"agent": "a1", "id": c, "text": "zzq next, reworded", "recommendation": "now"}));
        assert!(w.ok("question_list", json!({"id": c})).contains("reworded"));
        w.refused("question_set", json!({"agent": "a1", "id": 99999, "drop": true}), "No question 99999");
        w.refused("question_set", json!({"agent": "a1", "id": c}), "Nothing to change");
    }

    /// #569: a second answer would overwrite JW's word silently, so it is refused.
    #[test]
    fn a_question_answered_twice_is_refused_unless_reopened() {
        let w = World::new("questions-double");
        let q = question_id(&w.ok("question_add", json!({"agent": "a1", "kind": "decide", "text": "zzq which?"})));
        w.ok("question_set", json!({"agent": "a1", "id": q, "answer": "first", "by": "Code Reviewer"}));
        w.refused("question_set", json!({"agent": "a1", "id": q, "answer": "second"}), "already answered");
        assert!(w.ok("question_list", json!({"id": q})).contains("first"), "the first answer stands");
        w.ok("question_set", json!({"agent": "a1", "id": q, "answer": "second", "reopen": true}));
        assert!(w.ok("question_list", json!({"id": q})).contains("second"));
        w.ok("question_set", json!({"agent": "a1", "id": q, "reopen": true}));
        assert!(w.ok("question_list", json!({"query": "zzq"})).contains(&format!("{q} |")), "reopened with no answer: open again");
        w.ok("question_set", json!({"agent": "a1", "id": q, "drop": true}));
        w.refused("question_set", json!({"agent": "a1", "id": q, "answer": "late"}), "dropped");
    }

    /// #569: the numbers in #537 keep their meaning, and new ones continue after them.
    #[test]
    fn the_open_items_of_537_are_seeded_once_with_their_own_numbers() {
        let w = World::new("questions-seed");
        let t = w.ok("question_list", json!({"id": 34}));
        assert!(t.contains("the sidebar use"), "34 (#535) keeps its number: {t}");
        assert!(w.ok("question_list", json!({"id": 32, "status": "all"})).contains("backup folder"), "answered items import as answered");
        assert!(w.ok("question_list", json!({"status": "answered", "limit": 500})).contains("32 |"));
        assert!(w.ok("question_list", json!({"id": 108})).contains("dropped"), "108 was withdrawn twice and stays used");
        assert!(w.ok("question_list", json!({"id": 111})).contains("review the toolbar"), "numbers handed out after #537 was last copied");
        w.refused("question_set", json!({"id": 34, "answer": "x"}), "agent is required");
        let q = question_id(&w.ok("question_add", json!({"agent": "a", "kind": "do", "text": "zzq fresh"})));
        assert_eq!(q, 171, "the next new number follows the numbers chat used (#617)");
        // Opening the store again does not import a second time.
        let n1 = w.ok("question_list", json!({"status": "all", "limit": 500})).lines().count();
        let _ = w.ok("question_list", json!({}));
        assert_eq!(w.ok("question_list", json!({"status": "all", "limit": 500})).lines().count(), n1);
    }

    /// #617: the store once handed out 116 while chat had used up to 170. A store
    /// made before the floor (a question 116 added after the seed, the counter at
    /// 116) is moved once: 116 becomes 170 and the next number is 171. Numbers are
    /// never reused, so the floor holds however often the store is opened.
    #[test]
    fn the_question_counter_never_falls_below_the_numbers_chat_used() {
        let w = World::new("questions-floor");
        let db = resolve(&w.stored()).unwrap().db;
        let first = question_id(&w.ok("question_add", json!({"agent": "a", "kind": "do", "text": "zzq first"})));
        assert!(first >= 171, "a fresh store starts past 170: {first}");
        // An old store: the floor not yet applied, a 116 handed out, the counter at 116.
        {
            let c = open(&db).unwrap();
            c.execute("DELETE FROM questions WHERE id >= 116", []).unwrap();
            c.execute("DELETE FROM meta WHERE key='questions_floor'", []).unwrap();
            c.execute(
                "INSERT INTO questions(id, kind, text, status, asked_by, created) VALUES (116, 'do', 'zzq old 116', 'open', 'dev', 1)",
                [],
            )
            .unwrap();
            c.execute("UPDATE sqlite_sequence SET seq=116 WHERE name='questions'", []).unwrap();
        }
        let q = question_id(&w.ok("question_add", json!({"agent": "a", "kind": "do", "text": "zzq next"})));
        assert_eq!(q, 171, "the next number is 171");
        let moved = w.ok("question_list", json!({"id": 170}));
        assert!(moved.contains("zzq old 116"), "116 answers to 170 now: {moved}");
        w.refused("question_list", json!({"id": 116, "status": "all"}), "No question 116");
        let again = question_id(&w.ok("question_add", json!({"agent": "a", "kind": "do", "text": "zzq after"})));
        assert_eq!(again, 172, "opening the store again does not move the counter back");
    }

    /// #569: the `<dev>` tab shows what the store holds.
    #[test]
    fn overview_carries_the_questions() {
        let w = World::new("ov-questions");
        let q = question_id(&w.ok("question_add", json!({"agent": "agent-q", "kind": "decide", "text": "zzq tab?", "recommendation": "yes"})));
        w.ok("question_set", json!({"agent": "a1", "id": q, "answer": "yes", "by": "JW"}));
        let v = overview(&w.stored(), "active", "", "").unwrap();
        let row = v["questions"].as_array().expect("questions").iter().find(|r| r["id"] == json!(q)).expect("the new one");
        assert_eq!((row["status"].as_str(), row["answer"].as_str(), row["asked_by"].as_str()), (Some("answered"), Some("yes"), Some("agent-q")));
        assert_eq!(row["recommendation"], json!("yes"));
    }

    /// #821: a run of a build under a lease marks the moments inside it; a moment outside, or before it started, is not; a run still going
    /// counts until now.
    #[test]
    fn a_lease_run_marks_the_moments_inside_it_and_a_missing_store_reads_as_no_builds() {
        let w = World::new("build-runs");
        let db = resolve(&w.stored()).unwrap().db;
        let conn = open(&db).unwrap();
        conn.execute("INSERT INTO leases(id, agent, worktree_path, command, estimate_min, state, created_at) VALUES (7, 'Dev-9', 'C:/wt/x', 'build test', 10, 'released', 900)", []).unwrap();
        conn.execute("INSERT INTO lease_runs(lease_id, command, started_at, ended_at, exit_code) VALUES (7, 'build test -p x', 1000, 1100, 0)", []).unwrap();
        conn.execute("INSERT INTO lease_runs(lease_id, command, started_at, ended_at) VALUES (7, 'build check', 1500, NULL)", []).unwrap();
        drop(conn);
        let runs = build_runs(&db, 900, 2000);
        assert_eq!(runs.len(), 2);
        assert_eq!((runs[0].who.as_str(), runs[0].command.as_str(), runs[0].start, runs[0].end), ("Dev-9", "build test -p x", 1000, Some(1100)));
        assert_eq!(runs[1].end, None, "a run in progress has no end");
        for (at, want) in [(999, false), (1000, true), (1050, true), (1100, true), (1101, false), (1499, false), (1500, true), (1800, true)] {
            assert_eq!(build_running_at(&runs, at, 1900), want, "at {at}");
        }
        assert!(!build_running_at(&runs, 1950, 1900), "a run still going counts only until now");
        // only the runs that overlap the window
        assert_eq!(build_runs(&db, 1200, 1400).len(), 0);
        assert_eq!(build_runs(&db, 1090, 1200).len(), 1);
        // no store: nothing, and nothing is made
        let none = std::env::temp_dir().join(format!("sl-no-store-{}", std::process::id())).join("never.db");
        assert!(build_runs(&none, 0, i64::MAX).is_empty());
        assert!(!none.exists(), "reading never creates the store");
    }

    // ---- #1080: the landing closes the todo; a todo that has landed says so -----------------------------------------------------------------------------------

    /// A commit on main with this message; its sha.
    fn land(w: &World, message: &str) -> String {
        sh(&w.repo, &["commit", "--allow-empty", "-q", "-m", message]);
        head_of(&w.repo, "main")
    }

    fn head_of(repo: &Path, rev: &str) -> String {
        let out = std::process::Command::new("git").arg("-C").arg(repo).args(["rev-parse", rev]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn day_of(repo: &Path, rev: &str) -> String {
        let out = std::process::Command::new("git").arg("-C").arg(repo).args(["log", "-1", "--format=%cs", rev]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A commit that is NOT on main (a dev's branch), naming the todo; main is checked out again afterwards.
    fn commit_off_main(w: &World, message: &str) -> String {
        sh(&w.repo, &["checkout", "-q", "-b", "side"]);
        sh(&w.repo, &["commit", "--allow-empty", "-q", "-m", message]);
        let sha = head_of(&w.repo, "HEAD");
        sh(&w.repo, &["checkout", "-q", "main"]);
        sha
    }

    #[test]
    fn the_code_reviewer_closes_a_todo_with_a_landing_on_main_that_names_it_and_its_claims_close_with_it() {
        let w = World::new("close1080");
        let id = w.new_todo("A thing that lands");
        let wt = w.worktree("alpha");
        let c = claim_id(&w.ok("claim_add", json!({"todo_id": id, "agent": "a1", "worktree_path": wt, "branch": "wt/alpha"})));
        let sha = land(&w, &format!("Merge abc: #{id} the last slice (closes #{id})"));
        let said = w.ok("todo_set", json!({"id": id, "done": true, "agent": "Code Reviewer", "landed": sha}));
        assert!(said.contains("done"), "{said}");
        assert_eq!(status_of(&w, id), "done");
        assert!(!w.ok("claim_list", json!({})).contains(&format!("| #{id} ")), "the dev's active claim was closed with it");
        assert!(w.ok("claim_list", json!({"state": "done"})).contains(&format!("{c} | #{id} ")), "as done, not released");
        // a second close is harmless
        assert!(w.ok("todo_set", json!({"id": id, "done": true, "agent": "Code Reviewer", "landed": sha})).contains("already done"));
    }

    #[test]
    fn a_todo_nobody_claimed_closes_too_and_says_what_closed_it() {
        let w = World::new("close1080b");
        let id = w.new_todo("Landed without a claim");
        let sha = land(&w, &format!("Merge def: #{id} done"));
        w.ok("todo_set", json!({"id": id, "done": true, "agent": "Code Reviewer", "landed": &sha[..10]}));
        assert_eq!(status_of(&w, id), "done");
        let t = w.ok("todo_list", json!({"id": id}));
        assert!(t.contains("Code Reviewer") && t.contains(&format!("landed {}", &sha[..10])), "the claims say who closed it and with what: {t}");
    }

    #[test]
    fn a_close_is_refused_for_a_sha_off_main_one_that_does_not_name_the_todo_a_missing_sha_and_any_other_agent() {
        let w = World::new("close1080c");
        let id = w.new_todo("Not landed yet");
        let other = w.new_todo("Another todo");
        let off = commit_off_main(&w, &format!("wip #{id}"));
        w.refused("todo_set", json!({"id": id, "done": true, "agent": "Code Reviewer", "landed": off}), "not on main");
        let unrelated = land(&w, &format!("Merge: #{other} something else, and #{id}0 is another number"));
        w.refused("todo_set", json!({"id": id, "done": true, "agent": "Code Reviewer", "landed": unrelated}), "does not name");
        let good = land(&w, &format!("Merge: #{id} landed"));
        w.refused("todo_set", json!({"id": id, "done": true, "agent": "Dev-2", "landed": good}), "only the Code Reviewer");
        w.refused("todo_set", json!({"id": id, "done": true, "agent": "Code Reviewer"}), "landed is required");
        w.refused("todo_set", json!({"id": id, "done": true, "agent": "Code Reviewer", "landed": "deadbeef"}), "not a commit");
        w.refused("todo_set", json!({"id": id, "done": false, "agent": "Code Reviewer", "landed": good}), "stays done");
        w.refused("todo_set", json!({"id": id, "done": true, "drop": true, "agent": "Code Reviewer", "landed": good}), "alone");
        assert_eq!(status_of(&w, id), "open", "every refusal changed nothing");
        w.ok("todo_set", json!({"id": id, "done": true, "agent": "Code Reviewer", "landed": good}));
        assert_eq!(status_of(&w, id), "done");
    }

    #[test]
    fn an_open_todo_says_how_many_times_it_landed_and_when_and_the_list_has_a_landed_open_filter() {
        let w = World::new("landed1080");
        let landed = w.new_todo("Landed, still open");
        let claimed = w.new_todo("Landed, claimed");
        let never = w.new_todo("Never landed");
        let closed = w.new_todo("Landed and closed");
        let wt = w.worktree("beta");
        w.ok("claim_add", json!({"todo_id": claimed, "agent": "a1", "worktree_path": wt, "branch": "wt/beta"}));
        land(&w, &format!("Merge: #{landed} first slice"));
        land(&w, &format!("Merge: #{claimed} slice"));
        let last = land(&w, &format!("Merge: #{landed} and #{closed} second slice"));
        land(&w, &format!("Merge: #{landed}0 is a different todo"));
        commit_off_main(&w, &format!("a branch commit naming #{never}, not a landing"));
        w.ok("todo_set", json!({"id": closed, "done": true, "agent": "Code Reviewer", "landed": last}));
        let day = day_of(&w.repo, &last);
        let line = |t: &str, id: i64| t.lines().find(|l| l.starts_with(&format!("#{id} |"))).unwrap_or("").to_string();
        let all = w.ok("todo_list", json!({}));
        assert!(line(&all, landed).contains(&format!("landed 2, last {day}")), "{}", line(&all, landed));
        assert!(!line(&all, never).contains(", last "), "{}", line(&all, never));
        assert!(!line(&all, claimed).contains(", last "), "a claimed todo is being worked on: no lag to show ({})", line(&all, claimed));
        let only = w.ok("todo_list", json!({"status": "landed-open"}));
        assert!(only.contains(&format!("#{landed} |")), "{only}");
        for not in [claimed, never, closed] {
            assert!(!only.contains(&format!("#{not} |")), "#{not} is not landed-open: {only}");
        }
        assert!(w.ok("todo_list", json!({"id": landed})).contains(&format!("landed 2, last {day}")), "the one-todo view says it too");
        // a new landing is counted at once (the cache is by main's head)
        land(&w, &format!("Merge: #{landed} third"));
        assert!(line(&w.ok("todo_list", json!({})), landed).contains("landed 3"), "{}", line(&w.ok("todo_list", json!({})), landed));
        w.refused("todo_list", json!({"status": "nonsense"}), "landed-open");
    }
}
