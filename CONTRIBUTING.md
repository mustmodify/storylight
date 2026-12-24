# Working on this code

The development process: how to build, test and land a change without tripping over the other sessions changing
Storylight at the same time. Each rule below comes from a real mistake, and the mistake is named so you can judge when
the rule applies. The other docs every session reads:

- @AGENTS.md: JW's hard rules, the roles, how to talk to JW, coordination. Read it first.
- @README.md: what the product is, the principles (they outrank every rule), and whose decision is whose.
- @CODING.md: the engineering standards and how we code.
- @ARCHITECTURE.md: the system map.

---

## 0. Build only through the build script (JW, 2026-10-04, high priority)

**Rule (JW, 2026-10-04):** "I want devs to be prohibited from building any
other way than the build script. Prevent builds from starting if the entire
folder is over 400gb. Prevent devs or yourself from modifying the build script
without my permission."

- Every build, test and example run goes through `scripts\build.ps1`. Never
  run `cargo build/test/run/check/clippy/...` or `rustc` directly, and never
  through a wrapper (`cmd /c`, `powershell -c`, `bash -c`, `Start-Process`, a
  scratch script) either.
- No session, dev or Code Reviewer, edits the build script, `.cargo/config.toml`
  or the enforcement around them without JW's own yes in chat. A peer's or the
  Tech Lead's word is not his yes.
- The shared Claude Code settings (`~/.claude/settings.json`) deny direct cargo
  and rustc, the common second-tier ways to run them, and edits to these files.
  Those rules are the first layer. #709 adds the admin-locked script and rustc
  wrapper that close the gaps.
- **What #709 adds** (installed by JW with `tools/build/install.ps1` from his own
  terminal, and enforced: the hook below refuses at the tool call today):
  - The script is `C:\ProgramData\StorylightBuild\build.ps1`, a folder only an
    administrator can write: `build.ps1 [-Lease <id>] test|build|run|check|... <cargo
    args>` from inside your worktree, under a holding lease for that worktree.
    The reviewed source is `tools/build/`; changing it does nothing until JW
    installs it.
  - `build.ps1 retain` is the clean-up alone, and every build and every landing
    runs it: each agent keeps its two newest `target\` folders, green and staging
    stay, anything else goes, for real, with no prompt. A target a running
    program uses is skipped. The limit of 8 build folders is a constant in the
    script. A build is refused when the Storylight folders total over 400 GB.
  - `rustc-wrapper.exe` (`tools/rustc-wrapper`) is the repo's `rustc` wrapper: a compile
    with no running `build.ps1` behind it fails with the #709 message, from any
    shell. `cargo metadata` and `cargo fmt` still work.
  - A Claude Code hook (`hook.ps1`, in the managed settings) refuses at the tool
    call: direct cargo/rustc, overriding the wrapper, target or cargo home, any
    write to `.cargo/config.toml`, `rust-toolchain`, `tools/build*` or the install
    folder, and running `install.ps1`.
  - `scripts\test.ps1` and `scripts\build.ps1` then forward to the installed
    script. A worktree whose `.cargo/config.toml` or `tools/build` differs from
    what JW installed refuses to build until it merges main.
- Where builds live: C: for now. JW, 2026-10-04: the next time build output
  fills a drive, everything moves to E:, with no further discussion.

**Why:** 28 worktrees' `target\` folders (about 830 GB) filled C: (JW's system
drive, shared by everyone in the house) to under 1% free on 2026-10-04, after
it hit 0 bytes on 2026-09-20 (#633). The cleanup the build script already does
never ran, because builds went around it.

## 1. Work in a worktree, never in the main checkout

**Rule (JW, 2026-08-23):** every change goes on a branch in its own git
worktree. Never edit the main checkout at `%USERPROFILE%\storylight` directly.
Another session may be building, testing or committing there right now, and
JW runs the app from its `target/`.

**Which shell** (commands in this document): JW's own commands run in Windows
PowerShell 5.1; agents' Bash tool is Git Bash, so a command meant for agents is
written for Bash, with forward slashes in git paths (`~/...`), and a
command meant for JW's PowerShell says so.

**Where (JW, 2026-08-29):** worktrees live *outside* the repo, in
`%USERPROFILE%\storylight-wt\`, each folder named after its branch minus the
`wt/` prefix:

```powershell
scripts\worktree.cmd new <name>    # from any checkout of the repo
scripts\worktree.cmd done <name>   # right after the landing: removes the worktree, its branch and its target\n```

A worktree's `target\` is 10 to 100 GB and C: hit 0 bytes free on 2026-09-20 (#633), so run `done` as
soon as the branch is in main. It refuses a branch that is not in main and a tree with uncommitted
changes, and prints the GB it freed. The build lease also refuses to start below 20 GB free.

`scripts\worktree.cmd` runs `worktree.ps1` with the execution policy set, so
the same line works from cmd, PowerShell and a session's Bash or PowerShell
tool (`seed` and `staging` too; #583). `scripts\test-worktree-seed.ps1` checks it.

That is `git worktree add %USERPROFILE%\storylight-wt\<name> -b wt/<name> main`
plus a seeded `target\` (below). Plain `git worktree add` still works; its
first build is just cold.

- Outside the repo, a worktree is never inside another checkout's tree, so no
  search, editor or `git status` in the main checkout trips over it. The
  dev-mode claim tool (section 2) refuses a worktree anywhere else; the root is
  a setting (Settings > Advanced), default `<main checkout>-wt`. Worktrees
  made earlier under `.claude/worktrees/` stay where they are until they land.
- **A new worktree starts from the seed** (JW asked for faster first builds,
  2026-08-30). `%USERPROFILE%\storylight-wt\_deps` holds the third-party crates
  already compiled, as hard links into a checkout's `target\` with our own
  crates and the incremental data removed. `worktree.ps1 new` hard-links it
  into the new worktree's `target\` (about 10 s, no extra disk), so the first
  build compiles only our 11 crates, from the worktree's own sources.
  Measured 2026-08-30 on main 4bd18ed, `cargo test -j 2 --workspace
  --no-run`: **885 s cold (490 crates), 179 s seeded (our 11)**. After that
  the worktree's `target\` is its own, as before. **Refresh the seed after a
  green batch run**: `scripts\worktree.cmd seed` (from the staging
  worktree's `target\`, about 10 s), so it follows `Cargo.lock`; a crate the
  seed lacks is simply compiled. Hard links share the file, so a build that
  rewrote a seeded file in place would change the seed too; cargo does that
  only when it rebuilds a third-party crate under the same name (a new
  compiler, a changed tracked environment variable). If a seeded worktree
  behaves oddly, `seed` again; never write into `_deps` by hand. A docs-only
  change needs no build.
- **Never share one build folder between worktrees** (cargo `target-dir` or
  `build-dir`). Cargo decides a crate is up to date from file times, so a
  branch whose files are older than another branch's last build in that
  folder silently reuses the other branch's compiled code: on 2026-08-30 a
  test binary built "fresh" in one worktree held a test that existed only in
  the other. The seed is safe because it holds only third-party crates,
  whose source is the same on every branch. Don't point a worktree at the
  main `target/` either: JW's running exe locks files in it, and it has the
  same problem.
- **sccache is on** (JW, 2026-08-29): the repo's `.cargo/config.toml` sets it
  as the rustc wrapper, so every checkout and worktree uses it. **It hits only
  for the same `target` path**: its key includes the output folder, so a new
  worktree, whose `target\` is a new path, gets nothing from it (2026-08-30:
  0 hits of 490 on a cold build; a toy crate hit from another project only
  with the same target path, and `SCCACHE_BASEDIRS` didn't change that). It
  helps a `target\` rebuilt at the same path (300 s against 662 s cold, 88%
  hits, 2026-08-29): the main checkout, a swept worktree. One server per user serves every build; the first build starts it. **If cargo stops with "could not execute process
  `sccache rustc -vV` (never executed) ... program not found"**, sccache is
  not installed: `cargo install --locked sccache --no-default-features`
  (into `~\.cargo\bin`). To build once without it, set `RUSTC_WRAPPER` to an
  empty string. The cache is `%LOCALAPPDATA%\Mozilla\sccache\cache`, capped
  at sccache's default 10 GiB (oldest entries go first); set
  `SCCACHE_CACHE_SIZE` before the server starts to change it. Don't set
  `CARGO_INCREMENTAL=0`: workspace crates stay incremental (sccache passes
  them through), only dependencies come from the cache.
- **Prune `target/`**: the build script does it (section 0): retention after every build and landing, and
  build products unused for 2 days swept from the worktree it built (never green's). The seed doesn't grow: `seed` replaces it whole (4.8 GB of files on
  2026-08-30, shared by hard links with the checkout it came from, so
  little of it is extra disk while that checkout's `target\` lives).
- **Our own tooling obeys principle 2 too** (README: be a good neighbour). JW is using this machine while we
  build. On 2026-08-23 a session copied the main `target/` (gigabytes) into a
  new worktree while other work was running, and JW reported the computer had
  locked up (the second time that day). Build with limited parallelism:
  `.cargo/config.toml` sets `jobs = 2` for every cargo in every worktree (#278,
  2026-09-12), so a plain `cargo build` is already `-j 2`; the explicit `-j 2`
  in the commands here is harmless and stays (a `-j N` or `CARGO_BUILD_JOBS`
  overrides the setting, so don't raise it). Hold a build lease while any
  cargo command runs (**two leases may hold at once** since 2026-09-12, JW:
  "let's shoot for 2 and see how that affects the machine", **but a cold build
  always runs alone**, JW 2026-09-13: "yes": say `cold: true` on the lease when
  the worktree is new or freshly seeded, `Cargo.lock` or the toolchain changed,
  or you touched a low crate such as `bus`, `catalog` or `ingest`; a cold
  build uses every core, a warm one about a sixth of them, so while a cold
  lease holds no other lease does, and a cold lease starts only when none
  does; the second place is for two warm builds), and don't bulk-copy `target/`
  while JW is working (the seed's hard links copy no data). A slower cold
  build is better than a frozen machine; if the machine feels bad to JW he
  posts `BUILDS 1` and the setting goes back to one place.
  **Disk floor:** below 50 GB free on C:, remove your merged worktrees
  (their `target/` goes with them) before taking a lease.
  **Debug info is line tables only** (#706): `[profile.dev] debug = "line-tables-only"` and
  `[profile.dev.package."*"] debug = false` in the workspace `Cargo.toml`. A panic's backtrace
  still names our file and line (`crates/catalog/tests/backtrace_lines.rs`); nobody steps through
  a debugger, and every test and example exe's PDB shrank (measured 2026-10-11: a fresh
  `target\debug` 25 GB against 42 GB, warm rebuild 63 s against 110 s). Dependencies have no
  debug info, so a backtrace shows their function names but no lines. The change makes every
  worktree's first build cold once; refresh the seed (`scripts\worktree.cmd seed`) after the
  first green batch on it.
- **Sync before you start each piece of work**, not just before you merge:
  `git merge main` in the worktree. On 2026-08-23 main moved three times in
  under an hour.
- **Merge, never rebase** (JW, 2026-08-29: "rebasing rewrites history which is
  bad"). Bring main into your branch with `git merge main`, never
  `git rebase`, and don't rewrite commits other people may have seen.
- **Finishing means merging to main**, and every branch lands **on its own**
  once the Code Reviewer approves it (below). Work left on a side branch
  drifts out of date and never lands. Before you send the sha, `git diff
  --stat main wt/<name>` must list only your files.
- When your branch is on main and you are done with it, remove the worktree
  (`git worktree remove`, which deletes its `target/` too; check it is gone)
  and delete the branch.

### Landing: each branch on its own, the full set in batches (JW, 2026-09-12)

JW: "I would rather deal with merge conflicts if it lets us land things
faster, as long as we make sure we run a full test suite every few merges to
detect issues." The design and the numbers behind it are in
`docs/design/landing-flow.md`. This replaces landing through `staging`
(2026-08-30): `staging` is no longer a rustc wrapper, only the worktree the batch run
and the seed use. **Main is fast-forward only and has one controller, the
Code Reviewer**; nobody else commits on main, and nothing is rebased.

1. **Your own tests first, in your worktree.** `git merge main`, resolve
   conflicts there, then run the tests of the crates you changed **plus what
   depends on them**: the app crate (`-p storylight`) whenever a library
   crate changed (it depends on bus, catalog, devtools, ingest, library,
   metrics and pipeline), and `-p storylight-cli` when ingest or pipeline
   changed (`storylight-mcp` depends on none of ours today; check
   `Cargo.toml` when in doubt), plus ui-smoke if you touched `ui/`. Not the
   workspace: that is the batch run's job. Fix what's red; commit. If a test
   fails after `git merge main` **in a file you did not touch**, main may be
   red between batch runs: run that test on the `green` tag first. Red there
   too is flaky (file a todo); green there means main broke it: post it with
   `status_add` and tell the Code Reviewer, don't fix it in your branch.
   **A change that moves a pixel of a drawn picture** (a shader, a look rule, a camera table the render
   path reads) fails the look fingerprint tests (`crates/pipeline/src/tests/look_fingerprint.rs`, and
   `the_cache_path_look_matches_the_fingerprint_table` in the app) with "the look changed: raise
   RENDER_VERSION and update the table" (#1038). In the same commit raise `RENDER_VERSION` and replace
   the rows of `LOOK_TABLE` (both in `crates/ingest/src/rendered.rs`) with the rows the failure prints:
   the rendered-picture cache then draws every photo again. A change that moves no pixel leaves them alone.
2. **Send the sha to the Code Reviewer** with **things verified and how**
   (@CODING.md §5). `git diff --stat main wt/<name>` lists only your files.
3. **Approved: the Code Reviewer fast-forwards main to your sha.** If main
   moved meanwhile, merge main again; re-run your tests only if the merge
   touched a file your branch changed; the reviewer re-reads the merge commit
   only. Then remove your worktree and branch and close your claim.
4. **The batch run.** Every **third landing, or two hours after the last
   green run if anything landed** (docs-only landings don't count), the
   builder who landed last runs the full set on main, in the staging
   worktree under one lease: `git merge --ff-only main` there, then, through the build script,
   `build.ps1 test --no-fail-fast --workspace` with `STORYLIGHT_REQUIRE_GPU=1`
   and `STORYLIGHT_REQUIRE_MODELS=1` set (a GPU test that finds no DX12 adapter
   then FAILS instead of printing "skipping" and passing, #349; a test that
   needs a model the machine does not have FAILS instead of quietly taking its
   no-model branch, FPA 4175: a test binary of a worktree also searches the main
   checkout's `models\`, read-only and sha-checked, so a worktree run has them,
   and a test that means to see a model absent says so with `STORYLIGHT_MODELS`,
   `describe::hide_models_for_tests` or its own folders; ignored tests stay ignored, among them the
   real-raw parity tests, which are run by hand: crates/pipeline/live-tests/README.md)
   and headless ui-smoke: `node tools/ui-smoke/build.js
   target/ui-smoke.html`, then `chrome.exe --headless=new --disable-gpu
   --virtual-time-budget=40000 --dump-dom file:///<staging>/target/ui-smoke.html`
   and read "N/M passed" from the dump (every check passes or SKIPs), and the
   view-state tests, `node tools/state-test/run.js` (under a second, no build; it fails
   a transformation in ui/state/ that has no case), and the public scan, `node tools/public-scan/run.js --release` (fails, rather than skips, when STORYLIGHT_PRIVATE_WORDS names no words; about a second; it fails when a tracked file
   holds a drive path outside a test, a user-profile path, an email, or a word from the private-words file named by STORYLIGHT_PRIVATE_WORDS; #1088). A change to Cargo.lock, a model, a font, an icon or vendored code also runs `node tools/licences/gen.js` (it fails when THIRD-PARTY.md or NOTICE is stale, or
   a licence may not ship; `--write` regenerates them; #1088). A change to ui/bus.js, ui/state/ or the
   devboard also gets the real-frame run, `node tools/ui-smoke/realframe-run.js <the built
   ui-smoke.html>` (about a minute and a half; the same suite in real time at JW's 2194 x 1234 window,
   where animation frames fire and the layout checks that need that size run, and a SKIP counts as a failure: a check that always skips tests nothing).
   The boot check goes with it: `node tools/ui-smoke/build.js <boot.html> --boot`, then `node tools/ui-smoke/realframe-run.js <boot.html> --boot`
   loads the app with no checks and fails on any uncaught ReferenceError or TypeError from the load to the first idle frame (a script that
   starts work at its top level, before a later script has run). Run it for any change to ui/main.js, the script order in ui/index.html or a
   script's top level. Then refresh the seed: `scripts\worktree.cmd seed` (section 1; works from any shell or
   session, the Bash and PowerShell tools included: the launcher sets the
   execution policy and the script ignores native stderr, #583). Warm, the whole run is 2–4 min (2026-09-12); estimate the
   lease at ~10 min. What a build costs the machine (peak memory, CPU, disk) is measured in
   `docs/design/landing-flow.md` section 2.
5. **Green**: post `GREEN <sha>` with `status_add`; the Code Reviewer moves
   the tag (`git tag -f green <sha>` in the main checkout).
6. **Red**: `git log --first-parent --oneline green..main` lists at most three
   landings; run the failing test at each, the first red one is the culprit.
   Commit the revert on a short branch from main (`git revert -m 1 <merge
   sha>`, or a plain `git revert` of a fast-forwarded commit) and send the
   sha to the Code Reviewer, who fast-forwards main. Post `REVERTED
   wt/<name> from main (<revert sha>): <failing test>  @<owner>`, run again,
   tag. The owner fixes forward on the branch and lands again from step 1
   (merge main, which now holds the revert, first). A test that is red on
   `green` too is flaky, not a culprit: file a todo, don't revert.
7. **JW's exe is built from `green`, never from main's tip.** "Green" is the tag on the last main sha that
   passed the full batch run (step 5), so JW never runs code that hasn't. The build is in the detached
   worktree `~/storylight-wt/green` (`git -C ~/storylight-wt/green checkout --detach green`,
   then `build.ps1 build` there under a lease), and his Start-menu shortcut runs that worktree's exe; the
   build script also installs the MCP relay. The Code Reviewer routes it, because it owns the build queue and
   the tag (@AGENTS.md); never give JW build steps.
8. **Docs-only changes** need no build and land the same way (steps 2–3).
   Rule and decision docs still go to the Code Reviewer as a diff first (@AGENTS.md, "Roles").


### Building the installer

In the release worktree, on the green commit, each step through the build script (section 0):

1. `build --release -p storylight-mcp`: the relay the installer carries.
2. `node tools/dxc/stage.js <folder>`: Microsoft's shader compiler (#1129), which is not in git. `<folder>` is `build\native\bin\x64` of the unpacked NuGet
   package `Microsoft.Direct3D.DXC` 1.10.2611.19; the script refuses any other file. Without it `bundle` stops with a line naming this script.
3. `bundle`: the setup exe, under `target\release\bundle\nsis`.

## 2. Coordinate through the dev tools

The dev tools come from **`storylight-dev-mcp`**, a small separate program
registered in the repo's `.mcp.json` as the `storylight-dev` server (JW: "re:
second instance, exactly. This is a separate app."), so they work whether or not
the Storylight app is running, rebuilds included. In Claude Code they appear as
`mcp__storylight-dev__todo_list` and so on; this document writes the bare tool
names. A name is the noun first and the verb last, `add`, `set` or `list`, with
no prefix (JW, 2026-09-06: "yes consistency"). They are the way to coordinate:

| To | Use |
|---|---|
| See the work, add to it, edit or drop an item | `todo_list`, `todo_add`, `todo_set`. Say a new todo's number only from `todo_add`'s result. Cite one as "todo #N". Export the whole list with `todo_list {status: all, format: markdown}` |
| Claim a todo before starting it | `claim_add {todo_id, agent, worktree_path, branch}` |
| Finish or give up a claim | `claim_set {id, agent, state: done \| released}` |
| Close a todo at its landing (the Code Reviewer only) | `todo_set {id, done: true, agent: "Code Reviewer", landed: <sha>}`: refused unless the sha is on main and its message names the todo ("closes #N"); closes every active claim on it as done. `todo_list` shows "landed N, last <date>" on an open todo with merges on main, and `status: landed-open` lists the ones nobody is working on. |
| Say what you are doing | `status_add`, and read others' with `status_list` |
| Build | `build_lease_add`, renew / release with `build_lease_set`, watch the queue with `build_lease_list` |
| Claim a schema number | `schema_claim_add` (section 4) |
| Ask JW something, or record an answer he gave you | `question_add`; `question_list` (open by default); `question_set {id, answer, by}` with his words verbatim. Start its text with the number you asked it under (@AGENTS.md, "Talking to JW"). Any session may record an answer JW gave it; the Code Reviewer reads the open list at session start and relays |

The tools enforce JW's rules and refuse with the reason: a claim is `active`
until it becomes `done` or `released`, and both are final (resuming is a new
claim); an agent holds at most **2** active claims; no claim on `main`; a
claim names an existing git worktree under the worktree root (section 1)
whose checked-out branch is the claimed branch; and a branch takes at most
**3** claims ever, so new work gets a fresh branch rather than piling onto a
long-lived one. Only the claiming agent can update its claim; agent names are
self-reported, so use the name you sign your `status_add` posts with. A todo's status comes
from its claims: open, claimed, done, or dropped.

**Whatever is added to the dev store must also show in the `<dev>` tab**
(JW, 2026-08-30: "document that as we add to dev-store, we should expose the
data in the new tab."). The tab is read-only. The store's tables and the rule
are in @docs/app.md "Developer mode".

The build lease is the queue for every build: the build script refuses to run without a holding lease for the
worktree it is in. `max concurrent
builds` (a setting, default 1, at most 3) leases hold at once; the rest wait
first come, first served (a cold lease at the head waits for every holder to
end and no new **warm** lease is admitted behind it, #607, or chained warm
leases would starve it: warm holders already running are never pre-empted, and
a free place may sit idle until they end), and
start holding by themselves when a place frees up, so poll `build_lease_list {agent: <you>}` and build only once yours
says `holding`. A holding lease lapses at its estimate, or **15 minutes after
your last check-in** if that comes first (`expired`); renew it with a new
`estimate_min` before every build. A waiting lease whose agent hasn't
checked in for **15 minutes** (JW, 2026-09-12; it was an hour) ends
`timed_out` and is never promoted. Checking in is any dev-tool call that names
you as its `agent` (polling the queue with `agent`, renewing, a status, a
claim); `status_list` and `claim_list` only filter by `agent`, so they don't
count. A foreground build cannot make a dev-tool call until it ends, so the build script runs every command
under `storylight-dev-mcp lease-run`, which checks you in every minute while it runs and exits with its exit code.
A dead session's place then frees 15 minutes after its process is gone.
**No lease holds longer than its cap** (JW, 2026-09-12: "do set a time limit
on leases"), counted from when it started holding, however often it is renewed
or checked in: **20 min warm, 40 min cold** (a lease that doesn't say counts as
cold). The numbers are the dev store's `max_hold_warm_min` and
`max_hold_cold_min`, shown in the `<dev>` tab. At **75% of the cap**,
`lease-run` warns on stderr (a cold run is told to seed the worktree first,
section 1: a seeded first build is about 10 min). **At the cap `lease-run` stops
its own command**, with the rustc and linker processes under it (cargo's
incremental output survives, so the re-run resumes), releases the lease, prints
"lease cap reached after N min: re-queue, or split the command" and exits
**124**. Re-queue with a new lease, or split the command (build, then test).
`lease-run` also keeps each run's command line and wall time in the store, so
the caps are tuned on measured builds. To wait in line without polling by hand, run `storylight-dev-mcp
lease-wait --agent <you>` in the background: it checks you in every minute and
exits when the lease holds. A background poll of the sqlite file does not check
you in. `expired`, `timed_out` and `released` are
final; queue again with a new lease.
**A batch run is one lease** under your own agent name, its estimate
covering the whole full test set (section 1), with no claim (claims are for
`wt/` branches and todos; `staging` is neither); say what it covers with
`status_add` (`BATCH RUN <sha>`, then `GREEN <sha>` or `REVERTED ...`).
`max concurrent builds` is **2** (JW, 2026-09-12; was 1), each build still
`-j 2`, and **a cold build always runs alone** (JW, 2026-09-13, after the
machine froze twice with a cold build beside a warm one): `build_lease_add`
takes `cold` (omitted counts as cold); a cold lease starts holding only when
no lease holds, and no lease starts holding while a cold one does; two warm
leases may hold together (section 1; #556, #606). The store enforces it too
(trigger `cold_holds_alone`), so an older server can't break it. JW drops it to 1 with
`BUILDS 1` or in Settings > Advanced when the machine feels bad.

The program runs from an installed copy outside `target/`, so a rebuild never
fights a session using it: `build.ps1 build -p storylight-devtools`, then
`scripts\dev-mcp-install.cmd` (from any shell, or double-click). It writes
`%LOCALAPPDATA%\Storylight\bin` **and** every `Packages\Claude_*\...\Storylight\bin`,
because sessions run the Claude package's private copy, never the real folder
(#573; `docs/design/dev-mcp.md` "Install and the Claude package"), renames aside a
copy a session is running, then verifies each target by sha and a real handshake.
Running sessions keep their old exe; a session started after it shows the new
version (that is the proof of done). Only changes to `crates/devtools` need it. A running
server's version carries its build time (`serverInfo.version`), so a stale copy
shows. A session started before the server was registered (or before an
install) has no dev tools until it restarts. The data is a small SQLite file
of its own in the repo's `.git` folder, not in the photo catalog; the server
finds the repo from the folder it was started in, any worktree included
(`--repo` or `STORYLIGHT_REPO` override). The `<dev>` tab and its settings
(Settings > Advanced > Developer mode: show the tab; builds at once; worktree
folder) are the app's view of the same file; the app does not serve the tools.

### The board

`status_add` / `status_list` is the board every session reads (how often: @AGENTS.md, "Coordination"). What goes on it:

1. **Landings and runs**: `LANDED wt/<name> = <sha>` when the Code Reviewer fast-forwards main; `BATCH RUN <sha>`
   when a full run starts, then `GREEN <sha>` or `REVERTED wt/<name> from main (<revert sha>): <test>  @<owner>`.
2. **A claim on part of a hot file** (below) before a big edit, and its release when you are done.
3. **A status line is a snapshot.** Write it with a sha, and check the repo again before acting on anyone else's. On
   2026-08-23 one session wrote "wt/messaging is unmerged" as though it were permanent; it was true for a moment, and the
   next reader nearly acted on it.
4. **When a merge conflict is unclear, take the other side's *design* and merge your *content* into it**, then say so.

The board is not a record. Anything that must last goes in the repo or the dev store:

| What | Where |
|---|---|
| A decision made while JW is away, or anything waiting on him | a question (`question_add`) |
| A ruling JW made, in his words | @docs/DECISIONS.md |
| Work found, planned or left on purpose, and review findings not fixed at once | a todo (`todo_add`) |
| A rule or lesson for everyone | @AGENTS.md, this file or @CODING.md |
| A claimed schema number | `schema_claim_add` (section 4) |
| A correction to something said earlier | the doc that said it, fixed |

**Hot files**, the ones that collide:

- `app/src-tauri/src/main.rs`, especially the `generate_handler![]` list, which
  every new command touches
- `app/src-tauri/src/mcp.rs`
- `crates/mcp-proxy/tools.json`
- the Library's files: `ui/stack-cards.js`, `ui/frame-flags.js`, `ui/frame-actions.js`, `ui/open-photo.js` (what was `ui/library.js`, split in #106)
- `ui/develop.js`
- `ui/index.html`

Two branches touching the same hot file now meet when the second one's
owner runs `git merge main` after the first has landed (section 1): that
builder resolves the conflict in their own branch, and the next batch run
tests the two together. So claim the part of the file you change, keep your
hunks small, and send your sha soon after your own tests pass rather than
letting the branch age.

The todo list is no longer a file, so it no longer collides: finishing an item
is `claim_set ... state: done` (its detail goes in the commit message) or, at the landing, the Code Reviewer's `todo_set done` with the landed sha (so a todo
whose claim was released, or whose dev never came back, still closes),
and two sessions can add todos at once.

## 3. The running app is not your build

JW runs the exe built in the **green worktree** (`%USERPROFILE%\storylight-wt\green`, from his Start-menu shortcut;
section 1, Landing, step 7), never a build of main or of your branch. Most "my change doesn't work" reports are really
"that isn't the exe you think it is."

- **Check what is actually running** before you debug:
  `Get-Process storylight* | Select Id, StartTime, Path`. If `StartTime` is
  older than the last build, JW is testing old code. Example: the Develop undo
  he would have tried on 2026-08-23 wasn't in the exe he had open.
- **A running app locks its own exe**, so a build of it fails at the final link
  step with "Access is denied". The single-instance guard also means launching
  a second exe just brings the old window to the front.
- **Don't kill JW's app without asking.** A force-kill skips the Exit handler,
  and that handler writes any pending XMP sidecars.
- **`storylight-mcp.exe` is locked by every open Claude Code session's relay.**
  To rebuild it you either restart those sessions or kill the relays, which
  breaks MCP calls in progress elsewhere. Post on the board if you do.
- **An app you launch from Claude Code opens JW's REAL catalog and log.** The desktop app's MSIX packaging
  redirects only part of its AppData: a file the container has no copy of is read *and written* in JW's real
  folder. On 2026-11-21 at 15:08 a dev build launched for a launch proof opened his real `catalog.slcat` and log,
  ran resume checks and stats on it, and took the exit backup into his real `catalog-backups`, while its SQLite
  `-shm`/`-wal` files appeared in the container as well (a split that can corrupt a database). On 2026-08-08 the
  same kind of launch wrote a fresh catalog into the container instead, which caused the false "the catalog was
  wiped" alarm. Which happens depends on which files the container holds, so neither can be relied on. Use the
  MCP tools against JW's running app to see real state; @docs/app.md's opening warning has the details.
- **Nothing you write under `%APPDATA%` or `%LOCALAPPDATA%` reaches JW's app.**
  Every shell a Claude session runs inherits the same redirect, so a copy to
  `%APPDATA%\Storylight\models` lands in
  `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Storylight\models`, and
  a check from your shell reads the merged view and passes. On 2026-10-11 the
  models copied for JW's build this way were invisible to his app (board
  1054-1059). To put something into JW's AppData, go through the app itself
  (for example `models_download_run` over MCP), and confirm it from the app
  (`models_list`), never from a shell. The repo, the worktrees and `E:` are
  real paths. The old `.bak`, `.corrupt` and `.pre-v*` catalog files under the
  package folder were written by earlier sessions, not by JW's app.

## 4. Schema migrations are not isolated by a worktree

A worktree isolates your *code*, not JW's *catalog*. We are not afraid to add migrations (JW, 2026-11-21), as long as
each one is reviewed twice before it lands: by the Code Reviewer, and by a second dev who reads it as a skeptic whose
question is "how could this mess up someone's picture data?" (flags, edits, stacks, captions, anything a person made).
The landing post names both reviews. Until v1 there is no backward compatibility to keep for old builds. What always
matters is the picture data, and that every build JW runs opens his catalog: a build with a migration upgrades it the
first time it runs, and every build without that migration then **refuses to open it** (it nearly happened with v13 on
2026-08-23).

- Claim the next number **before writing the migration**, with
  `schema_claim_add {number, agent, todo_id}`. The store is durable and
  refuses a number that is already claimed or landed, or that this app has
  already shipped, so two sessions can't both get one. `schema_claim_list` shows the claims and the
  current version (`CURRENT_VERSION` in crates/catalog/src/schema.rs is
  the truth; do not write a number here). Mark it `landed` (with
  `schema_claim_set`) when the migration is on main, or `released` if you drop it.
- JW runs only green builds, so a migration reaches his catalog with the first green build after it lands. A branch
  with a migration is never run against his catalog.
- Never edit a migration that has shipped; add the next one
  (@ARCHITECTURE.md, "The crate workspace"). **"Shipped" means a real catalog has run it**: there is a
  `catalog.slcat.pre-vN` beside JW's catalog (the app writes it before it migrates, `crates/catalog/src/schema.rs`), or
  green's exe is newer than the landing. Until then an arm can still be edited in place.

## 5 to 6c. How we code: moved

Sections 5 (run the code you changed), 6 (say exactly what is true), 6a (passes over images), 6b (the window thread) and 6c
(commands and Ops) are now @CODING.md, under the same numbers. A comment citing "CONTRIBUTING §6b" means §6b there.

## 7. Tool and environment traps

- **Edit files containing backslashes with the editor tools**, never through a
  shell heredoc piped into a script. Three layers of escaping silently produced
  NUL bytes, control characters and a broken named-pipe name on 2026-08-09, and
  each one looked correct in the diff.
- **Every command you hand JW must run from any folder** (JW: "Add a note
  that git commands should have a cd first"). He ran a git command from
  `%USERPROFILE%` and got "not a git repository" twice. In the block itself
  use `git -C ~/storylight ...`, or `cd ~/storylight`
  first in the same block. Prose beside the block is not run.
- **Give every test its own temp folder.** Tests in one binary run in
  parallel, and two that share a folder name delete and reopen each other's
  catalog: a flaky test that passes alone (twice on 2026-08-29). Name the folder
  after the test, and add `std::process::id()` so a leftover from an earlier run
  can't collide either.
- **A test whose code writes a cache redirects it first.** The thumbnail,
  analysis and signature caches and the logs live under
  `%LOCALAPPDATA%\Storylight`, which is JW's real cache. Start such a test with
  `storylight_ingest::localdata::redirect_local_data(<its temp folder>/cache)`
  and keep the value to the end, bound as `_cache` (never `_`, which drops it
  at once). The redirect covers every thread in the process (rayon and
  blocking threads included), and a second test that redirects waits for the
  first to finish. Never `std::env::set_var` the variable: it is shared by all
  the tests in the binary, and two of them changing it sent each other's cache
  files to the wrong folder.
  `assert_cached_only_here()` checks at the end that the test cached something
  in its folder and none of it reached the real one. The profile index
  (`dcp-index.tsv`, `crates/pipeline/src/dcp.rs`) reads the variables itself,
  so a test that reaches it still writes the real folder.
- **If a permission check blocks a change** (deleting code is the usual case),
  report it on the board or to JW. Don't route around it. A dead-command
  deletion sat undone for exactly this reason until another session picked it
  up.

## 8. Commits and docs

**Commit often. An unfinished or unverified feature is not a reason to wait.**
A commit is a restore point, not a certification; a later commit can fix or
finish it, and this repo has no remote, so uncommitted work
exists in exactly one copy. Say plainly in the message what is unverified. A
day's work sitting in a dirty tree is a worse outcome than a commit you later
revise.

**Keep the docs true in the same commit as the change.** Before each commit,
re-read whatever documents your change affects (@README.md, @ARCHITECTURE.md,
@docs/app.md, the todos your work touches, @docs/architecture/*.md) and fix anything it just made
wrong. Docs here are load-bearing: they are how the next session knows what is
real, and a stale one costs more than no doc at all.

**Close finished work on the lists.** The todos (`claim_set` done, or
`todo_set` drop) and the question store (`question_set`) should describe what is
still true. A fixed bug left
on a list gets re-read, re-investigated and re-explained by whoever comes next.
The old review-findings file was mistaken for an open list of ten data-loss bugs long
after nine were closed. Open work lives in the dev tools, never in a doc: a finding not fixed at once is a todo, a
question for JW is a question, and what is done goes in the commit message.
