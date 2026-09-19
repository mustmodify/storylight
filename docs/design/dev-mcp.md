# Dev tools as a separate program (`storylight-dev-mcp`)

**Status:** built. Phase 1 (the crate) and phase 2 (the server, install script) are on main;
phase 3 (the switch: the app and the relay's tools.json no longer carry the dev tools,
`.mcp.json` registers `storylight-dev`, the app writes max_builds and worktree_root into the
store, docs) is staged for landing. Todo #525. Original plan below. JW (relayed
by the Code Reviewer): "re: second instance, exactly. This is a separate app." and
"yes let's do it."

## 1. The problem

The dev MCP tools (todos, claims, build leases, status, schema claims) are served by the
running Storylight app (`app/src-tauri/src/devtools.rs`, called from `mcp.rs`). So they are
down whenever the app is closed, which includes every rebuild: exactly when a session wants
a build lease. Today a session either waits or reads `.git/storylight-dev.sqlite` by hand and
works without a lease (which has happened).

## 2. Findings that shape the plan

- `devtools.rs` is 2,567 lines: about 1,730 of store logic and about 830 of tests (25 tests).
- The store logic does **not** need the photo catalog. `Catalog` is used only to read and
  write one JSON row, `dev_settings` in the catalog's `meta` (`dev_mode`, `repo`,
  `worktree_root`, `max_builds`), and for `enabled()` / `view()`.
- Everything else is `rusqlite` + `serde_json` + running `git`. `open()` already does
  WAL + `busy_timeout(5 s)`, and every check-then-write uses `BEGIN IMMEDIATE`
  (`immediate()`), written for several sessions on one file.
- The repo is already found with `git rev-parse --git-common-dir` (`resolve`), so a worktree
  reaches main's store.
- `TODO_MD` is `include_str!("../../../docs/old/TODO-2026-08-29.md")`, a one-time import on
  the first open. The path changes when the code moves.
- The relay (`crates/mcp-proxy`, `storylight-mcp`) is deliberately dependency-free
  (`serde_json` only) and forwards to the app. It must stay that way, so it does not serve
  these tools; a new binary does.
- `.mcp.json` registers `target/debug/storylight-mcp.exe`, a **relative** path, so a session in
  a worktree runs that worktree's own build (or none). A separate server launched from
  `target/` would also be locked against rebuilding while sessions hold it (the relay has the
  same issue; `scripts/build.ps1` stops it, #406).

## 3. Design

### 3.1 `crates/devtools` (library, no Tauri, no catalog)

Moved out of `devtools.rs` unchanged: `open`, the schema and upgrades, every dev tool, `call`,
`overview`, `Args`, `parse_todo_md`, the 25 tests. The move is mechanical and its test is "the
same 25 tests pass in the new crate".

What changes:

| Today | In the crate |
|---|---|
| `call(cat: &Catalog, name, args)` reads settings from the catalog | `call(ctx: &Ctx, name, args)`, `Ctx { paths: Paths, max_builds: u32 }` |
| `DevSettings` in the catalog's `meta` | `max_builds` and `worktree_root` live in the dev store's own `meta` table (keys `max_builds`, `worktree_root`), so the server and the app read one source |
| `resolve(&DevSettings)` falls back to the exe's checkout | `resolve_repo(start: &Path)` runs `git -C start rev-parse --path-format=absolute --git-common-dir`; `start` is the process's cwd, `--repo <dir>` or `STORYLIGHT_REPO` |
| `dev_mode` check inside `call` | no check in the crate: finding a repo is the check (4) |
| `TODO_MD` path | `include_str!("../../../docs/old/TODO-2026-08-29.md")` from `crates/devtools/src` |

The crate depends on `rusqlite`, `serde`, `serde_json`. Not on `storylight-catalog`.
`rusqlite` is already a workspace dependency (bundled), so no new download.

### 3.2 `storylight-dev-mcp` (binary, `crates/devtools/src/bin/` or `crates/dev-mcp`)

MCP over stdio, newline-delimited JSON-RPC like the relay: `initialize`, `ping`,
`notifications/initialized` (ignored), `tools/list`, `tools/call`. Tool schemas come from
`crates/devtools/tools.json` (the dev-tool entries moved out of `crates/mcp-proxy/tools.json`),
compiled in with `include_str!`. It opens the store per call, as the app does now (a tool call
is one short transaction; per-call open keeps a long-lived server from holding the WAL).
It exits when stdin closes. It never talks to the app, so app up or down makes no difference.

A crate named `devtools` with a `[[bin]]` keeps the store, its tests and the server in one place; a
separate `crates/dev-mcp` would only add a manifest. Recommendation: one crate, one bin.

### 3.3 The app

- Keeps the `<dev>` tab: `dev_overview` calls `storylight_devtools::overview(&paths, ...)`
  (read-only as today, creates no file).
- Keeps a `dev_mode` toggle in Settings > Advanced, but it now means only "show the `<dev>` tab".
  Its `repo` and `worktree_root` fields stay (the tab needs to find the store); `max_builds` is
  written through the crate into the store's `meta`.
- Drops `devtools::call` from `mcp.rs` and the `dev` filter in `tools/list`.
- `crates/mcp-proxy/tools.json` loses its dev-tool entries; the relay's fallback list and the app's
  list no longer mention them. Nothing is served twice.

### 3.4 Registration and the `dev_mode` setting

`.mcp.json` gets a second server, `storylight-dev`, so dev tool names become
`mcp__storylight-dev__todo_list` etc. (today `mcp__storylight__todo_list`). JW (2026-09-06,
"yes consistency") then named the 14 tools noun first, verb last, with no `dev_` prefix:
`todo_list` / `todo_add` / `todo_set`, `claim_add` / `claim_set` / `claim_list`, `status_add` /
`status_list`, `build_lease_add` / `_set` / `_list`, `schema_claim_add` / `_set` / `_list`. Three more
came with #569 (2026-09-12), JW's open questions as rows instead of prose in todo #537:
`question_add` / `_list` / `_set`. The answer is recorded with `question_set` (the verb list allows only
add, set and list, 2026-09-06): `{id, answer, by?}`; a second answer is refused unless `reopen: true`.
Numbers are `AUTOINCREMENT`, so a dropped question's number is never reused; the table was seeded
once from #537's items, keeping their numbers (`crates/devtools/seed/questions-2026-09-12.json`).
The old `dev_` names stop working; the client-side prefix changes too. **Every running Claude session must restart once** to see the new server (Claude Code
does not hot-add servers).

Where the executable lives: a worktree's `target/debug` is the wrong place (relative path in a
worktree, locked while running). `scripts/dev-mcp-install.cmd` copies the built exe to
`%LOCALAPPDATA%\Storylight\bin\storylight-dev-mcp.exe` (and the Claude package copies of that
folder, see "Install and the Claude package"), and `.mcp.json` points at it with
`${LOCALAPPDATA}` (to verify in phase 2 that Claude Code expands the variable in `command`;
if not, the script writes an absolute path into a git-ignored `.mcp.local.json` or the user-level
config). A rebuild of the app never touches that copy, so the tools stay up through app rebuilds,
which is the point. `build.ps1`'s stop-the-relay loop keeps its single target, `storylight-mcp`.
A copy a session is running is renamed aside, not overwritten (below).

**Which build is a session running? (#567)** The version names the commit and the
build time: `storylight-dev 0.1.0 (a1b2c3d+dirty, built 2026-09-12 19:54 UTC)`. Ask the
exe (`storylight-dev-mcp --version`) or read `serverInfo.version` from the handshake.
`a1b2c3d` is `git rev-parse --short HEAD` where it was built; `+dirty` means the working
tree had uncommitted changes then; `unknown sha` means git was missing or it was not a
checkout (the build never fails for that). `build.rs` reruns when this crate's sources
change and when the worktree's HEAD or the branch it names moves (a linked worktree keeps
HEAD under `.git/worktrees/<name>` and the branch in the main `.git`), so a commit alone
re-stamps the next build. `+dirty` is as of the last run of that script, so an edit
to another crate between builds is not seen until this crate rebuilds.

### Old servers and the cold-alone rule (#587, #606)

(#606, 2026-09-13: the rule became "a cold build always runs alone" and the trigger
below is now `cold_holds_alone`, which also skips a warm lease starting beside a cold one and a
cold lease starting beside any holder; the first version, `two_cold_never_hold_together`, is
dropped when the store opens. What follows describes the original case, #587.)

Every server ticks the queue, so a server older than a rule can break it: on 2026-09-13 a
`lease-wait` run from a stale copy of the exe (`<worktree root>\_tools`, built before #556)
admitted a second cold lease beside a holding one (08:31 and 08:37 that morning; the leases
table showed 364/365 and 365/366 holding together). The same overlaps on 2026-09-12 16:19-04:00
were sessions still running a pre-#556 exe. So the rule lives in the store too: the trigger
`two_cold_never_hold_together` skips (`RAISE(IGNORE)`, no error) any update that would make a
cold lease hold while another cold one does, so an old server simply promotes nothing and keeps
working. Rules that need more than that (a new cap, a new state) still need the old servers
gone: **run the tools only from the installed copy** (`%LOCALAPPDATA%\Storylightin\storylight-dev-mcp.exe`,
never a `_tools` or `target\debug` copy) and restart sessions after an install; a session's
server is the exe it started with, and the process list shows which ones predate the install.

### Hold caps (#578)

A lease holds at most `max_hold_warm_min` (default 20) or `max_hold_cold_min` (40) minutes
from `started_at`, by its `cold` flag; both are rows of the store's `meta` (minutes; read each
tick; the `<dev>` tab shows them, nothing in the app sets them). Dev-2 measured 284 leases
(2026-08-30 to 09-12): median hold 3.5 min, p90 16.5, 19 over 20, 8 over 30, nearly all of those
cold first builds. `tick` expires a holding lease at the earlier of its estimate, 15 min of
silence and its cap (`leases.capped = 1`, and a `dev tools` line in the status feed naming
the holder). The exception is a lease with a run in progress: `lease_runs` holds one row per
command `lease-run` ran (command line, `started_at`, `ended_at`, exit code, `capped`), and while
a row has no `ended_at`, `tick` skips the cap. Freeing the place under a build that is still
running would let a third cargo start beside two (2026-08-23). `lease-run` owns the cap then: at
`started_at` + cap it stops its child tree (`taskkill /T /F`), sets `capped`, releases the lease,
ends the run row and exits 124.

**Known gap:** if `lease-run` itself dies while its child lives on (its terminal killed, say),
the run row never gets an `ended_at` and nothing stops the child; the place is still freed by the
15-minute silence limit, but the orphaned build keeps running beside the next holders. A watchdog
(the child exiting with its parent, a Windows job object) would close it; not built.

### Install and the Claude package (#573, measured 2026-09-12)

**To install:** build under a lease, then run the launcher (it sets `-ExecutionPolicy Bypass`,
which this machine needs; double-click it or run it from any shell):

```
storylight-dev-mcp lease-run --agent <you> -- cargo build -j 2 -p storylight-devtools
scripts\dev-mcp-install.cmd            (-Source <exe> for another build)
```

It writes the real `%LOCALAPPDATA%\Storylight\bin` and every
`Packages\Claude_*\LocalCache\Local\Storylight\bin` (made if missing), renames a running exe
aside (`.old-<stamp>`: Windows allows renaming a running exe, not overwriting it), deletes
`.old-*` / `.keep-*` files nothing holds any more, only after every target verified (it says
which it kept), then verifies each
target by sha256 and by starting that exact file and doing an MCP `initialize` + `tools/list`,
printing per target the path, file id, sha, version and tool count. It exits nonzero if any
target fails. It does all of this from a process started OUTSIDE the package through WMI, so
a run from a Claude session and one from a normal shell behave the same. The entry process
hands the worker its source and target and reads back two files the worker writes under
`%TEMP%` (`sl-dev-mcp-install-<pid>.log` and `.exit`, the worker's output and exit code); it
prints the log as it grows and exits with that code. **Verified only from inside a Claude
session** (the 17/17 `test-dev-mcp-install.ps1` run, 2026-09-12); a run from JW's own shell is
the case the first real install exercises, so check `%TEMP%` is the same folder for the
entry and the worker if that run prints nothing. **It cannot see
what a session started afterwards runs: the proof of an install is a session started after
it that reports the new `serverInfo.version`.** `scripts/dev-mcp-facts.ps1` is the read-only
diagnostic (per folder: file id, size, sha, `--version`, handshake; which copy a running
server holds; the process chain), for running from each context when something looks wrong;
`scripts/test-dev-mcp-install.ps1` checks the installer against a throwaway folder with real
server builds.

**Why it is built this way.** Claude desktop is an MSIX package (`Claude_pzs8sxrjxfjjc`). A
session starts the server from `${LOCALAPPDATA}\Storylight\bin` *as the package sees it*:
inside the package that path is `Packages\Claude_<id>\LocalCache\Local\Storylight\bin`
whenever a file exists there, and falls through to the real folder only when none does.
From a session's shell the two paths are one object (same folder and file ids); from outside
the package they are different files. So an install from JW's own shell reached no session
(he saw the new build, the sessions kept the stale private copy), and an install from a
session could never reach the real folder. The experiment (Dev-2, 2026-09-12, writes from
outside via WMI with a marker build `1f602bd`, a fresh session started after each step, the
file each new server held read from outside by a write-open lock probe):

| step | real folder | Packages copy | a fresh session ran | what the probe saw |
|---|---|---|---|---|
| A | new build | old build | the OLD one (Packages) | new real file stayed free; Packages file locked by the new servers |
| C | new build | no exe (renamed aside) | the NEW one (real folder) | real file locked by the new session's server |
| B | new build | new build | the NEW one (Packages) | Packages file locked by the new servers; real file free |

All three came out as predicted, and A would have come out differently if a session read the
real folder first. Earlier installs were not wrong about the script, only about where the file
had to go: JW's successful run wrote the real folder.

Plain-language notes that came with it: a script run from this machine's PowerShell without
`-ExecutionPolicy Bypass` is refused ("running scripts is disabled"); `target\debug` of the main
checkout has no dev-mcp exe unless someone built it on purpose; `cargo test` builds one in
whichever worktree it runs in, which is not a known file to install.

**Why a copy, not a stop-list entry:** stopping the server before a build would take the tools
away from every session for the length of the build, which is the failure this exists to remove;
and a worktree's own `target/` is the wrong source for a path shared by all sessions. The cost is
one explicit install step when the server itself changes (rare: the tool set changes, the store
logic does not move often); dev tool calls report the server's build stamp so a stale copy
is visible.

The old `dev_mode` check disappears from the server: it starts, finds the repo from its cwd, and
creates the store on first use. A cwd outside any git repo gives each call a clear error naming
`--repo` and `STORYLIGHT_REPO`. The store is private to the repo's `.git`, so the check bought nothing.

### 3.5 Concurrency

Already designed for it (WAL, 5 s busy timeout, `BEGIN IMMEDIATE` for check-then-write). New
risk: many OS processes now open the file, not threads in one app. The two-process claim test
in 5 shows it. Open per call stays; no process keeps a connection between calls.

## 4. Phases (each stageable)

1. **Extract.** `crates/devtools`; the app calls it; behaviour identical; the 25 tests move.
   Done when: workspace tests green, ui-smoke green, the dev tab and the tools unchanged in the app.
2. **The server.** Binary, `tools.json` move (both copies exist for this phase), integration
   tests, startup measurement, install script. The app still serves the tools too.
   Done when: tests in 5; the Code Reviewer's session talks to the new server.
3. **Switch.** App drops the dev tools from its MCP surface and the relay's `tools.json`;
   `.mcp.json` registers the server; docs; sessions restart. The Code Reviewer chooses the day
   (every session restarts). Done when: no tool listed twice; a rebuild of the app with the app closed
   leaves the dev tools answering.

## 5. Tests (fail first) and measurements

Written before the code, shown failing:

1. **Crate**: `resolve_repo_finds_main_store_from_a_worktree` (a temp git repo with a worktree:
   a call from the worktree and from main read the same file). Fails: no crate.
2. **Server protocol** (`tests/server.rs`, spawns the built bin, no app, no catalog): `initialize`
   returns the tool capability; `tools/list` names all 17 dev tools (14 at the start; #569 added three); `todo_add` then
   `todo_list` returns the todo; a call with a cwd outside any repo returns the `--repo`
   error; EOF on stdin exits 0. Fails: no binary.
3. **Two processes claim at once**: N=8 server processes, each `claim_add` on the same
   todo with its own agent name and branch (worktrees made in the temp repo). Exactly one
   succeeds, seven get the "already claimed" refusal, none gets "database is locked", and a
   second round of 8 build-lease requests with `max_builds = 1` ends with exactly one
   `holding` and seven `waiting`. Run 20 times in a loop for flake detection.
4. **App no longer serves them**: `tools/list` from the app contains no tool names; a dev-tool call
   to the app is "unknown tool". Fails until phase 3.
5. **Startup time**: spawn to first `initialize` reply, 50 runs, p50 and p95, against the relay as
   the baseline (the relay is the bar for "starts instantly"). Reported in the commit; target under
   50 ms p95 (rusqlite bundled adds no startup work until the first call; the first call opens
   and upgrades the store, measured separately).

Docs updated in phase 3: `docs/app.md` "Developer mode", `CONTRIBUTING.md` section 2 (the new tool
prefix, "tools work with the app closed", the install step), `docs/architecture/` if it names
`devtools.rs`, and `crates/mcp-proxy` header comments that mention the old dev_ names.

## 6. Questions

Recommendations in bold; none blocks phase 1 and 2.

- **Q1.** Server name `storylight-dev` (tools `mcp__storylight-dev__todo_list` and so on, no `dev_` prefix)? **Yes.**
- **Q2.** `dev_mode` in Settings keeps only the `<dev>` tab? **Yes.** (Or remove the setting and
  show the tab whenever a repo is found. That makes the tab appear for anyone who runs the app
  from a checkout, which is JW's case only.)
- **Q3.** Who restarts sessions in phase 3, and when? **The Code Reviewer announces the day**; JW's
  sleeping hours are a good one.
- **Q4.** `.mcp.json` committed with `${LOCALAPPDATA}`: fine for a one-person repo? **Yes**; fallback
  in 3.4 if the expansion is not supported.
- **Q5.** The leases/claims/status in the store today carry over unchanged (same file, same schema).
  No migration: the store's version stays 1 in phase 1 and 2.
