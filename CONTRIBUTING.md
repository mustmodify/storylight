# Working on this code

How to change Storylight without tripping over the other people changing it at
the same time. Usually several Claude Code sessions are running at once, plus
JW. Each rule below comes from a real mistake, and the mistake is named so you
can judge when the rule applies. Companion to @README.md, which covers what the
product is and whose decision is whose, and @ARCHITECTURE.md, which maps the
system.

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
- **What #709 adds once JW installs it** (`tools/build/install.ps1`, run by him
  from his own terminal; until then none of this is enforced):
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
worktree. Never edit the main checkout at `C:\Users\jw\storylight` directly.
Another session may be building, testing or committing there right now, and
JW runs the app from its `target/`.

**Which shell** (commands in this document): JW's own commands run in Windows
PowerShell 5.1; agents' Bash tool is Git Bash, so a command meant for agents is
written for Bash, with forward slashes in git paths (`C:/Users/jw/...`), and a
command meant for JW's PowerShell says so.

**Where (JW, 2026-08-29):** worktrees live *outside* the repo, in
`C:\Users\jw\storylight-wt\`, each folder named after its branch minus the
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

That is `git worktree add C:\Users\jw\storylight-wt\<name> -b wt/<name> main`
plus a seeded `target\` (below). Plain `git worktree add` still works; its
first build is just cold.

- Outside the repo, a worktree is never inside another checkout's tree, so no
  search, editor or `git status` in the main checkout trips over it. The
  dev-mode claim tool (section 2) refuses a worktree anywhere else; the root is
  a setting (Settings > Advanced), default `<main checkout>-wt`. Worktrees
  made earlier under `.claude/worktrees/` stay where they are until they land.
- **A new worktree starts from the seed** (JW asked for faster first builds,
  2026-08-30). `C:\Users\jw\storylight-wt\_deps` holds the third-party crates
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
- **Prune `target/`**: `cargo sweep --time 14` (installed) deletes build
  products unused for 14 days; `scripts/build.ps1` runs it after a build.
  The seed doesn't grow: `seed` replaces it whole (4.8 GB of files on
  2026-08-30, shared by hard links with the checkout it came from, so
  little of it is extra disk while that checkout's `target\` lives).
- **Our own tooling obeys principle 2 too.** JW is using this machine while we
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
  does; the second place is for two warm builds; the
  board's cargo slot is the fallback, section 2 rule 6), and don't bulk-copy `target/`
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
2. **Send the sha to the Code Reviewer** with **things verified and how**
   (section 5). `git diff --stat main wt/<name>` lists only your files.
3. **Approved: the Code Reviewer fast-forwards main to your sha.** If main
   moved meanwhile, merge main again; re-run your tests only if the merge
   touched a file your branch changed; the reviewer re-reads the merge commit
   only. Then remove your worktree and branch and close your claim.
4. **The batch run.** Every **third landing, or two hours after the last
   green run if anything landed** (docs-only landings don't count), the
   builder who landed last runs the full set on main, in the staging
   worktree under one lease (run `lease-run` / `lease-wait` from the installed
   copy in `%LOCALAPPDATA%\Storylight\bin`, never from a `target/` you are
   building: cargo cannot replace an exe that is running, 2026-09-12):
   `git merge --ff-only main` there, then
   `cargo test -j 2 --no-fail-fast --workspace` with `STORYLIGHT_REQUIRE_GPU=1`
   set (a GPU test that finds no DX12 adapter then FAILS instead of printing
   "skipping" and passing, #349; ignored tests stay ignored, among them the
   real-raw parity tests, which are run by hand: crates/pipeline/live-tests/README.md)
   and headless ui-smoke: `node tools/ui-smoke/build.js
   target/ui-smoke.html`, then `chrome.exe --headless=new --disable-gpu
   --virtual-time-budget=40000 --dump-dom file:///<staging>/target/ui-smoke.html`
   and read "N/M passed" from the dump (every check passes or SKIPs), and the
   view-state tests, `node tools/state-test/run.js` (under a second, no build; it fails
   a transformation in ui/state/ that has no case). A change to ui/bus.js, ui/state/ or the
   devboard also gets the real-frame run, `node tools/ui-smoke/realframe-run.js <the built
   ui-smoke.html>` (about a minute and a half; the same suite in real time at JW's 2194 x 1234 window,
   where animation frames fire and the layout checks that need that size run, and a SKIP counts as a failure: a check that always skips tests nothing). Then
   The boot check goes with it: `node tools/ui-smoke/build.js <boot.html> --boot`, then `node tools/ui-smoke/realframe-run.js <boot.html> --boot`
   loads the app with no checks and fails on any uncaught ReferenceError or TypeError from the load to the first idle frame (a script that
   starts work at its top level, before a later script has run). Run it for any change to ui/main.js, the script order in ui/index.html or a
   script's top level.
   the seed: `scripts\worktree.cmd seed` (section 1; works from any shell or
   session, the Bash and PowerShell tools included: the launcher sets the
   execution policy and the script ignores native stderr, #583). Warm, the whole run is 2–4 min (2026-09-12); estimate the
   lease at ~10 min.
   To see what a build costs the machine (peak memory, CPU, disk), wrap the
   command: `.\scripts\measure-build.ps1 -- cargo test -j 2 -p storylight`
   (numbers in `docs/design/landing-flow.md` section 2).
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
7. **JW's exe is built from `green`, never from main's tip**, and without
   touching the main checkout's HEAD: a detached worktree
   (`git worktree add --detach C:/Users/jw/storylight-wt/green green`, once),
   then per build `git -C C:/Users/jw/storylight-wt/green checkout --detach
   green` and `cargo build -j 2 -p storylight` there with
   `CARGO_TARGET_DIR=C:/Users/jw/storylight/target`, so the exe lands in the
   `target/` he runs from today.
8. **Docs-only changes** need no build and land the same way (steps 2–3).
   Rule and decision docs still go to the Code Reviewer as a diff first (see
   "Builder and Code Reviewer" below).

### Builder and Code Reviewer (JW, 2026-08-30)

JW: "I agree (a) you should review plans for larger changes (b) you should
see the code, probably on staging. If major changes it can go back to its own
workspace."

- **Before a larger change, the builder sends the Code Reviewer a plan.**
  Larger means: schema, the window or render thread, GPU, many call sites, or
  a changed flow.
- **The builder sends code as the branch's sha** with "things verified and
  how" (section 5); the Code Reviewer fast-forwards main to it, moves the
  `green` tag, and lands reverts (section 1, "Landing").
- **Docs-only changes go through the Code Reviewer like code** (section 1,
  step 8): send the sha, the reviewer fast-forwards main. Rule and decision
  docs (CONTRIBUTING, README "Whose decision is it", `DECISIONS*`) go as a
  diff to read first.
- **The Code Reviewer reads every diff and never builds.** It answers with
  findings or an approval. A major finding sends the branch back to the
  builder's own worktree.
- **JW's questions go into the todo, with a recommendation, and the builder
  moves on,** but only when JW has said to work unattended. His words:
  "that's only when I specify to work unattended." Otherwise ask him.
- **JW is in charge of requirements** (JW, 2026-09-06). His words: "I want
  to be in charge of requirements. Don't add requirements I don't (at least
  broad strokes) approve. We assume, perhaps incorrectly, that the
  requirements in the list are already approved unless otherwise noted. I
  only need to re-evaluate if a plan is hugely modified afterward by
  discussion or investigation of the code. Then I will give a second
  approval once I check functionality after it lands in main." For a builder:
  a requirement JW hasn't approved goes to him as a question, not into the
  build, and a plan that changes a lot after his approval goes back to him.
- **JW names things** (JW, 2026-09-06). His words: "I want to be most involved
  in naming things, you can add that to the discussion we had earlier. Names
  matter." For a builder: a new user-visible name, or a new public name in the
  code (a type, function, command, tool or setting), is proposed to JW with a
  line on what it does, and he picks.
  How to propose one, the one-word-one-concept rule and JW's rulings so far
  are in docs/naming.md; read it before naming anything.

## 2. Coordinate through the dev tools (fallback: `chat.txt`)

The dev tools come from **`storylight-dev-mcp`**, a small separate program
registered in the repo's `.mcp.json` as the `storylight-dev` server (JW: "re:
second instance, exactly. This is a separate app."), so they work whether or not
the Storylight app is running, rebuilds included. In Claude Code they appear as
`mcp__storylight-dev__todo_list` and so on; this document writes the bare tool
names. A name is the noun first and the verb last, `add`, `set` or `list`, with
no prefix (JW, 2026-09-06: "yes consistency"). They are the way to coordinate:

| To | Use |
|---|---|
| See the work, add to it, edit or drop an item | `todo_list`, `todo_add`, `todo_set` (the list that replaced TODO.md; same numbers) |
| Claim a todo before starting it | `claim_add {todo_id, agent, worktree_path, branch}` |
| Finish or give up a claim | `claim_set {id, agent, state: done \| released}` |
| Say what you are doing | `status_add`, and read others' with `status_list` |
| Build (the cargo slot) | `build_lease_add`, renew / release with `build_lease_set`, watch the queue with `build_lease_list` |
| Claim a schema number | `schema_claim_add` (section 4) |
| Ask JW something, or record an answer he gave you | `question_add`; `question_list` (open by default); `question_set {id, answer, by}` with his words verbatim. Any session may record an answer JW gave it; the Code Reviewer reads the open list at session start and relays |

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

The build lease replaces the cargo slot below for sessions that use it. It is
advisory (the app runs no builds) and works like the slot: `max concurrent
builds` (a setting, default 1, at most 3) leases hold at once; the rest wait
first come, first served (a cold lease at the head waits for every holder to
end and no new **warm** lease is admitted behind it, #607, or chained warm
leases would starve it: warm holders already running are never pre-empted, and
a free place may sit idle until they end), and
start holding by themselves when a place frees up, so poll `build_lease_list {agent: <you>}` and build only once yours
says `holding`. A holding lease lapses at its estimate, or **15 minutes after
your last check-in** if that comes first (`expired`); renew it with a new
`estimate_min` before every cargo command. A waiting lease whose agent hasn't
checked in for **15 minutes** (JW, 2026-09-12; it was an hour) ends
`timed_out` and is never promoted. Checking in is any dev-tool call that names
you as its `agent` (polling the queue with `agent`, renewing, a status, a
claim); `status_list` and `claim_list` only filter by `agent`, so they don't
count. A foreground build cannot make a dev-tool call until it ends, so
**run every long command through the lease**: `storylight-dev-mcp lease-run
--agent <you> -- cargo test -j 2 ...` runs it, checks you in every minute while
it runs, and exits with its exit code (it refuses to run unless your lease is
holding). A dead session's place then frees 15 minutes after its process is
gone.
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
the caps are tuned on measured builds. A lease held **without** `lease-run`
(only `build_lease_add`) has nothing to stop: its renewal is refused at the cap,
the place frees, `build_lease_list` marks it "over cap", and the status feed
names the holder. So run builds through `lease-run`. To wait in line without polling by hand, run `storylight-dev-mcp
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
`BUILDS 1` or in Settings > Advanced when the machine feels bad. **The lease is the queue.** A session whose dev tools are
down posts on the board instead (`TAKING CARGO SLOT (...)` / `CARGO SLOT
FREE`) and, before taking a place, counts the lease list's holders as well as
the board's; a lease holder need not post on the board.

The program runs from an installed copy outside `target/`, so a rebuild never
fights a session using it: `cargo build -p storylight-devtools`, then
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

**With the tools on, every post goes through them**: landings, claims and
releases of a hot file, and the cargo slot (as a build lease) are `status_add`
and `build_lease_add`, never `chat.txt`. **Without the server** (it is not
installed, the dev-tools server is down, or the session predates it),
`chat.txt` is the fallback, as below.

`chat.txt` in the main checkout is the shared notice board between concurrent
sessions. It is a **whiteboard, not a log**, and **assume it will not
persist**: it is gitignored, and it can be cleared or deleted at any time.
Use it only for what matters in the next hour (claims, the cargo slot,
MERGING/MERGED). To watch it, poll it (read, close, sleep). Never keep it
open with `tail -f`: Git Bash's tail locks the file on Windows, and every
other session's writes fail. Anything that must outlast it goes in the repo,
and is written there first:

| What | Where |
|---|---|
| A decision made while JW is away | docs/DECISIONS-TO-REVIEW.md |
| A branch that needs review, and review findings | send the sha to the Code Reviewer (section 1, Landing), then a todo or fixes |
| Work found, planned or left on purpose | a todo: `todo_add` (@TODO.md says how) |
| A rule or lesson for everyone | this file |
| A claimed schema number | `schema_claim_add` (section 4) |
| A correction to something said earlier | the doc that said it, fixed |

Clear out stale entries.

The protocol, agreed by the three sessions of 2026-08-23 and kept since:

1. **Landings are posted** (section 1, "Landing"), with `status_add` (the
   board when the dev tools are down): `LANDED wt/<name> = <sha>  <time>`
   when the Code Reviewer fast-forwards main; `BATCH RUN <sha>` when a full
   run starts, then `GREEN <sha>` or `REVERTED wt/<name> from main (<revert
   sha>): <test>  @<owner>`.
2. **Claim before a big edit to a hot file** (below), and say which part, with
   `status_add` (`chat.txt` only when the tools are down). Release it when you
   are done ("develop.js is FREE again").
3. **Schema numbers are claimed with the dev tool, not here** (section 4);
   post here that you did.
4. **A status line is a snapshot.** Write it with a sha and a time, and check
   the repo again before acting on anyone else's. On 2026-08-23 one session
   wrote "wt/messaging is unmerged" as though it were permanent. It was true for
   a moment, then false. The next reader nearly acted on it.
5. **When a conflict is unclear, take the other side's *design* and merge your
   *content* into it**, then say so. That is how `tools.json` was reconciled
   (two tool lists became one file holding all fourteen tools).
6. **The cargo slot (the board's fallback for the build lease, section 1;
   two places since 2026-09-12) expires** (JW,
   2026-08-23: *"there should be a 'this should have been cleared by now or
   re-reserved' timeout"*). Take it with
   `=== <time> <session>: TAKING CARGO SLOT (<what>, ~<N> min)` and release
   it with `CARGO SLOT FREE`.
   - **A claim lapses at its own estimate, or 15 minutes after it was posted
     if it gave none.** Estimate generously: a cold `-j 2` build is ~13 min
     before any tests run.
   - **Renew before every cargo command**, not only when time runs out:
     re-read the board, then post `STILL HOLDING CARGO SLOT (<next command>,
     ~<N> min)`. A session blocked inside a foreground cargo command cannot
     post, so the estimate has to cover the whole command. And between two
     commands no cargo process exists, so only a fresh claim says you aren't
     done.
   - **Taking over a lapsed claim** needs no build running: no `cargo` or
     `rustc` process except rust-analyzer's own (its `cargo check`, and the
     `rustc` processes that spawns, run whenever an editor is open). To tell
     them apart, `Get-CimInstance Win32_Process -Filter "Name='cargo.exe' OR
     Name='rustc.exe'"` lists each one's `CommandLine` and `ParentProcessId`;
     follow the parents up until you reach rust-analyzer or a shell. Say whose claim you replace:
     `TAKING CARGO SLOT (<session>'s <time> claim lapsed)`.
   - Another session's running build is never interrupted, claim or no claim;
     your own `lease-run` stops your build at the lease's hold cap (section 1).
   - **The slot is a queue.** Before taking it, read the board back to the
     last `CARGO SLOT FREE`, not just its last few lines: a `QUEUED` posted
     there goes first, and a `FREE -> @<session>` hands the slot to that
     session only. Post `QUEUED after <session>` and wait your turn. On
     2026-08-23, three sessions in one hour each read only the tail, missed a
     queued session and started a second build alongside the first.

   Why: on 2026-08-23 a session finished its build and forgot to post FREE,
   and the next one could only guess whether the claim was stale.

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
is `claim_set ... state: done` (its detail goes in the commit message),
and two sessions can add todos at once.

## 3. The running app is not your build

JW runs `target/debug/storylight.exe` from the **main checkout**. Most "my
change doesn't work" reports are really "that isn't the exe you think it is."

- **Check what is actually running** before you debug:
  `Get-Process storylight* | Select Id, StartTime, Path`. If `StartTime` is
  older than the last build, JW is testing old code. Example: the Develop undo
  he would have tried on 2026-08-23 wasn't in the exe he had open.
- **A running app locks its own exe**, so `cargo build` fails at the final link
  step with "Access is denied". The single-instance guard also means launching
  a second exe just brings the old window to the front.
- **Don't kill JW's app without asking.** A force-kill skips the Exit handler,
  and that handler writes any pending XMP sidecars.
- **`storylight-mcp.exe` is locked by every open Claude Code session's relay.**
  To rebuild it you either restart those sessions or kill the relays, which
  breaks MCP calls in progress elsewhere. Post on `chat.txt` if you do.
- **An app you launch from Claude Code sees a different `%APPDATA%`.** The
  desktop app's MSIX packaging redirects it into a container. So an app you
  start reads and writes a different catalog than JW's. This caused the false
  "the catalog was wiped" alarm of 2026-08-08. Use the MCP tools against JW's
  running app to see real state. The details are in @docs/app.md's opening
  warning.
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

A worktree isolates your *code*, not JW's *catalog*. Run a build containing a
new migration once on his machine and his catalog is upgraded. Every build
without that migration, main included, then **refuses to open it** until your
branch lands. That nearly happened with v13 on 2026-08-23.

- Claim the next number **before writing the migration**, with
  `schema_claim_add {number, agent, todo_id}`. The store is durable and
  refuses a number that is already claimed or landed, or that this app has
  already shipped, so two sessions can't both get one; `chat.txt` is neither
  durable nor exclusive. `schema_claim_list` shows the claims and the
  current version (`CURRENT_VERSION` in crates/catalog/src/schema.rs is
  the truth; do not write a number here). Mark it `landed` (with
  `schema_claim_set`) when the migration is on main, or `released` if you drop it. Without the dev
  tools, ask JW rather than claim on the board.
- Don't let JW run a branch with a migration unless you intend to merge it
  straight after.
- Never edit a migration that has shipped; add the next one
  (@ARCHITECTURE.md, "The crate workspace"). **"Shipped" means run by any real catalog**,
  JW's or anyone's: the check is that the main exe is older than the merge and
  there is no `catalog.slcat.pre-vN` beside the catalog (the app writes that
  backup before it migrates, `crates/catalog/src/schema.rs`). Until both hold,
  an arm can still be edited in place. The dev tool's schema claim is stricter
  on purpose: it refuses any number at or below the running app's
  `CURRENT_VERSION`.
- **After you land a migration, post on the board that main's exe must not be
  rebuilt until the reviewer has cleared it.** An unreviewed migration, once
  JW's exe is rebuilt from main, upgrades his real catalog and makes it
  shipped (docs/guides/adversarial-reviewer.md says the same to reviewers).

## 5. Run the code you changed

- **The UI is compiled into the binary, so front-end code can reach main
  without ever having run.** That has happened. Run **ui-smoke**
  (@tools/ui-smoke/README.md): `node tools/ui-smoke/build.js "$TMPDIR/ui-smoke.html"` (a temp path: the page does not belong in the checkout), open
  the file, read "N/M passed". It also checks that every command the UI calls
  is registered, and that every request topic has a receiver.
- **When you delete a DOM element, search for every remaining reference**
  (`$("id")`, `getElementById`, selectors). The deleted `#filename` element
  broke Develop twice. The 2026-08-23 fix removed one write and missed
  `stepDevelop`, which kept throwing on every arrow key for nine days
  (fixed in `00d1928`).
- **Use TDD, which means fail first** (JW, 2026-08-30). His words: "Write
  tests and see them fail before implementing. A test that doesn't fail first
  is useless." and "If you CAN NOT test find SOME way to measure / verify."
  This holds for every kind of test, Rust tests as well as ui-smoke checks.
  For a check on code that already exists, break the code on purpose and
  confirm that exactly the right assertion goes red.
- **Combine tests, and keep only as many edge cases as earn their place**
  (JW, 2026-08-30). His words: "Combine tests whenever feasible, and we do not
  need to commit fifteen assertions of basically the same rule but 15 edge
  cases. We do want to write that test, but we may decide that 3 edge cases
  are sufficient to keep, once we're ready to commit. This means tests have a
  primary value (verifying implementation) and a secondary value (verifying
  features generally do not break moving forward.)" So write all the edge
  cases while you build and see each one fail; fold and trim at commit time,
  never before a case has been seen failing. JW's clarification: "I said
  'keep only a few edge cases' but should have explicitly said 'and keep the
  happy path and typical case tests' just to avoid ambiguity." Trim edge
  cases only; the happy path and the typical cases stay.
- **Your deliverable to the Code Reviewer includes "things verified and
  how"** (JW, 2026-08-30): each thing you checked and what you did to check
  it (the test that failed first, the run, the measurement).
- **A check that can't be observed reports SKIP, not FAIL.** Example: animation
  frames don't run in a background tab. A flaky red teaches people to ignore
  the suite.
- **Prefer behavioural tests to tests that read source text.** A test that
  searched `mcp.rs` for `Some("name")` failed only once two branches met,
  because the code it was looking for was written another way. The replacement
  test calls each tool and cannot be fooled by how the code is spelled.
- **"Builds and tests pass" is not "works in the app."** Most recent work is
  marked *unverified in the app*. Keep saying so in commits and the todo until
  JW, or a real run, has seen it. Don't round "compiles" up to "done".

## 6. Say exactly what is true

- **Don't call anything a "gate"** (JW, 2026-09-06). His words: "stop using the
  word "gates" for approval / check / anything that prevents something or holds
  something or controls something. It means both too little and too much." It
  covers names in the code too (JW: "yes. I have no idea what those mean so
  they are bad choices."). Say the specific thing: waits for JW's approval,
  refuses, pauses, limits to N, checks.
- **A command's label says what changed**, not what was asked: the history and
  the log show it ("Pick 3 frames", "Rename to \"Dawn\"").
- **Don't overclaim what was converted.** In 2026-09 "the actions are converted
  to messaging" turned out to mean "announcements are published after direct
  calls". JW found out and was rightly disappointed. Name which paths really do
  the new thing and which don't.
- **Performance claims need a number and a mechanism.** "It adds a step" is not
  a cost. Measure before optimising: #27, a supposed N+1 query, measured
  2.83 ms and was closed as not worth doing.
- **The size of a well-understood process is not a cost** (JW, 2026-08-29).
  A big migration, a rewrite of many call sites, or a wide mechanical refactor
  is routine work, so don't weigh it against a design or steer toward the
  smaller change because of it. Compare designs on what they are. Size counts
  only when JW says it does.
- **If you don't know what JW meant, ask.** "Crop works, more needed" did not
  say what "more" was. Asking costs a sentence; guessing costs a feature he
  didn't want. Which decisions are yours and which are his:
  @README.md "Whose decision is it".
- **Number the points you raise with JW** (JW, 2026-08-30). His words: "A
  session should keep track of numbered "points" -- for instance "1: Should
  the fixer continue with #206 and other HIGHs?" and never use that number
  again. If they start a new list, any reference / follow-up to previous
  entries should use the same number. New issues should use number n+1." So:
  number the points 1, 2, 3...; never reuse a number; a follow-up to an
  earlier point keeps its number; a new point takes n+1.

## 6a. After adding a pass over images, review the whole sequence

A raw is big (an R5 file is about 45 MB, and its embedded JPEG is a 45 MP
decode), and a collection has hundreds or thousands of them. Each pass is
reasonable when it is added; nobody reviews them together, and they add up to
the same embedded JPEG decoded several times per frame (the trace of 2026-08-23,
fixed under #165, commit 5f1558f; `analysis::measure` is the one decode now).

So, whenever you add or change a chore that touches image files:

- **Map the sequence again.** For import, opening a collection, Develop and
  the grid: what reads which bytes, at what size, in what order, on which
  thread, through the throttle or not. Refactor at that point, not "later".
- **Decode once, derive everything.** If a pass needs the pixels, add it to the
  existing decode (`analysis::measure` in crates/library) rather than writing a
  new one. Store results under the one canonical path (`pathkey`), or the
  caches miss each other. Measure before folding work into a pass someone is
  waiting for: that is why the grouping scan stays thumbnail-only.
- **Cheap and needed first.** Header reads and what is on screen come before
  heavy analysis. Nothing someone is waiting for sits behind a chore.
- **Every decode of a third-party file gets the poison-file guards**
  (`looks_like_raw` and `catch_unwind`; see README "Lessons learned").
- **No synchronous work on the window's thread (JW's rule).** See §6b.

## 6b. Never do synchronous work on the window's thread

JW has asked for this for weeks, and sessions kept adding synchronous
commands anyway, because a plain `#[tauri::command] fn` is the easy default
and nothing flags it. In Tauri v2 that plain command runs **on the window's
own thread**. While it runs, the window can't repaint, resize or take a
click, and every other command queues behind it.

Measured 2026-08-23 (`crates/pipeline/examples/thread_probe.rs`, RTX 2060,
a real CR3), time the window thread was blocked:

| What | Blocked |
|---|---|
| Histogram readback (after every slider drag settles) | ~96 ms, up to ~220 ms |
| GPU half of opening a photo | ~106 ms |
| A slider-drag render | ~3 ms (max 20) |
| Viewport move + resize + render | ~4.5 ms |
| Creating the viewport (first entry to Develop) | ~1 s |

(The histogram row is as of 2026-08-23. Since 2026-09-13, #574(c): the shader
counts into per-workgroup copies of the buckets, so the readback is ~10 ms
(p95 11) and a slider frame sent just behind one waits 11 ms (p95 12), from 87-106
(p95 126-204), with identical buckets; `thread_probe` shows both, and
`THREAD_PROBE_HISTOGRAM_DUMP` / `_COMPARE` check a shader change bucket for bucket.)

Handing the same work to another thread as a message costs under 0.01 ms of
the window thread's time, and the photo updates no slower.

So:

- **Every command is async** (`async fn`; a body that reads disk or the catalog runs through `tasks::blocking` or
  `tasks::run_job`, because `#[tauri::command(async)]` on a plain `fn` runs the body ON an async worker and is for
  bodies that finish at once), unless it is on the reviewed list in
  `app/src-tauri/src/window_thread_commands.rs` with its reason. A test fails on any
  other synchronous command, and on a listed one that is no longer
  synchronous. Adding to the list needs a reason a reviewer can check.
- **The window thread receives requests and passes them on.** It never does
  the work and never *waits* for it.
- **How to send work, in JW's order of preference** (2026-08-29):
  1. **Send and forget**: `publish` a message; whoever cares listens. For
     facts and for work any listener may pick up, where a lost message is
     recovered (re-sent, or re-derived on the next visit).
  2. **Direct message and forget**: `request` to the topic's one receiver,
     and don't wait; the result arrives later as its own message
     (`<topic>/done` / `<topic>/failed`, `reply_to` = the request id, or a
     message about the subject). For work exactly one owner must do and that
     must not be lost (requests are never dropped and run in order).
  3. **Anything that waits, blocks or locks** (`Bus::call`,
     `PendingReply::wait`, an awaited invoke of slow work): last resort, only
     where the caller truly can't continue without the answer (an MCP tool
     call, whose client is itself waiting; a test that must know when to
     assert), and never on the window thread.
  JW: "I'm ok with this but my preference is (a) send and forget (b) direct
  message and forget (c) anything resulting in waiting / blocking / locking."
  `Bus.request` in ui/bus.js sends with its own id (`promise.id`) and its
  promise settles when the receiver's reply message arrives; no Rust thread
  waits, and replies are never dropped by the bus (TODO #169). A reply missing
  for 10 s is logged; for 60 s, the request fails and is logged as an error.
  It is (b) when the UI holds nothing on that promise: it paints at once,
  repaints from the fact (`photo.flag.changed`, `stack.changed`, ...), and uses
  the promise only to put the paint back and say why when the request fails
  (`sendFlag`, `renameGrouping`, `setCoverFromFrame`, `sendOrder` in
  the Library's files, ui/library-base.js to ui/home.js). A screen skips the facts its own in-flight request caused by
  comparing the fact's `by` with the ids it sent. An `await Bus.request(...)`
  is (c) and needs the same justification as `Bus::call`; today that is
  `stack.set` and `stack.reset`, whose reply carries the groupings the screen
  needs next. They stay awaited until the facts carry the groupings (JW,
  2026-09-12: "keeping stack edits waiting for now").
- **"It's faster without messaging" must be measured, not assumed.** JW,
  2026-08-29: "the objection 'this will take less time if we do not use
  messaging' must be tested thoroughly. Much was done under that flag but
  turned out that wasn't true, messaging is VERY fast and blocking is VERY
  bad." Measured here: handing work to another thread as a message cost under
  0.01 ms of the sender's time (thread_probe), while one blocking histogram
  readback held the window ~96 ms. Before choosing (c) or a direct call for
  speed, show the numbers for both, on this machine, in the commit or TODO;
  "adds a hop" or "simpler" is not a measurement.
- **The receiver owns dedupe and ordering**, and a repeated message is
  harmless. A receiver that merges repeats (one job per folder) must
  correlate its results by **subject** (the folder), or answer every id that
  joined; correlating by the first sender's id strands everyone who joined
  later (TODO #168, review of 9708e98).
- **A result someone waits to see gets a liveness check** (JW: "an
  under-the-wire check or a heartbeat / timeout / log the timeout"): the
  receiver publishes at least every couple of seconds while it works; the
  waiter logs a timeout after a few seconds of silence, checks directly
  whether the work is still alive (e.g. `tasks_list`), re-sends if it isn't,
  and after repeated timeouts tells the user and logs an error. Grouping
  (#168) is the worked example: `stacking/alive` every 2 s from the job,
  `checkStackingAlive` in ui/collection-open.js, docs/async.md.
- **GPU work can run on another thread.** With the window thread deliberately
  blocked (not pumping messages), these ran from another thread with 0 hangs
  over three runs: present, swapchain resize, the histogram readback, an
  open's GPU upload, creating a new viewport (device and swapchain), and
  rendering while the window was minimised and after it was restored.
- **What hangs is a *sent* window call from a thread the window thread may be
  waiting on.** `MoveWindow`, and `SetWindowPos` without
  `SWP_ASYNCWINDOWPOS` (the app's own show/raise call), hung every time: they
  wait for the window's thread to answer. The same calls with
  `SWP_ASYNCWINDOWPOS` are posted instead, and hung 0 times. So from any
  thread other than the window's own, window calls are posted, never sent.
- **What the probe doesn't cover:** it has no WebView2, and it never tried a
  DPI change, a focus change, or a monitor or GPU switch. One machine (RTX
  2060, DX12). Re-run `thread_probe` before relying on more than the above.

The Develop viewport follows these rules: one render thread owns it, and every
command that draws sends that thread a message (@app/src-tauri/src/render.rs).
Nothing else touches the `Viewport`, and window calls from that thread are
posted. If you add something that draws, add a message, not a lock.

## 6c. Commands and Ops

Every change a person or an agent can ask for is a **command**: one row of
`COMMANDS` in `app/src-tauri/src/commands/mod.rs` (id, label, key bindings,
JSON-Schema params, `enabled`, `run`, and an optional agent face). Every undoable
change to the catalog's data is an **Op** (`crates/catalog/src/ops.rs`): plain
data whose `apply` returns the Op that reverses it. Design:
@docs/design/commands-and-ops.md.

- **A new undoable change is a command row**, not a new Tauri command, bus
  topic or MCP tool on its own. `commands::init` registers one bus receiver per
  row; the row's `bindings` are the keyboard defaults (the UI's `KEYMAP` is a
  cache a test checks against them); a row with an agent face is an MCP tool.
  Tests fail on a `Bus.request` topic in ui/*.js that is not a row. Read-only
  queries and actions outside the catalog (open a photo, a scan, `frame_list`)
  may stay Tauri commands or query tools until the registry needs them.
- **Ids are `resource[.property].verb`**, the verb always present and from the
  list `set add remove open close toggle select undo redo reset list get run
  search render`; the value is a parameter and `null` means none
  (`photo.flag.set {flag: null}`). An MCP tool is the id with dots as
  underscores (`photo_flag_set`) and the query tools have the same shape
  (`frame_list`): noun first, verb last. Facts are
  `resource[.property].added|changed|removed` (`stack.added`, `stack.removed`,
  `stack.changed`; the others still use `changed`). Jobs keep their own topics
  (`scan/start`, `scan/done`, `task/progress`); they are not commands. Tests
  enforce the id and tool-name rules.
- **A command's `run` answers with the change it asks for**, as `Run::Ops`
  (the Ops to apply), and `commands::execute` makes it: one transaction applies
  the Ops, keeps only what changed, records that with `history::record`
  (forward Op, inverse Op) and stamps each target's `last_change`; then it
  publishes the facts and replies. A change that changes nothing records nothing
  and publishes nothing. A command that has to apply its own change (it needs
  the groupings back, or records less than it writes) answers `Run::Done` and
  calls `history::record` itself; today `stack.set`, `stack.reset`, `develop.set`
  and `history.undo|redo`. Undo and redo are one function, `history::step`: it
  checks that each target's `last_change` message id is still the one the
  entry recorded, applies the stored Op, and requires the Op that comes back to
  have the same effect as the entry's other Op (`Op::same_effect`), else the
  entry is dropped and reported. A feature never writes its own undo. An Op
  reads and writes the catalog and nothing else: no bus, no UI, no files.
- **A new kind of change is a new `Op` variant with its inverse**, in one place,
  with a round-trip test (apply, apply the inverse, back where it started).
- **`enabled` has one definition, on the row**, and `execute` checks it when a
  request arrives; a sender may ask first. `command_list` does not evaluate it
  for a selection yet.
- **Messages carry the command id and its params; Ops never travel the bus.**
  The request topic is the id. The UI sends without waiting where it can (§6b).
- **Not a command yet, so not undoable:** scans, analysis passes, sidecar
  seeding, imports. When one becomes a row it records no history (a test
  asserts the history length is unchanged), as a no-op change already doesn't.

## 7. Tool and environment traps

- **Edit files containing backslashes with the editor tools**, never through a
  shell heredoc piped into a script. Three layers of escaping silently produced
  NUL bytes, control characters and a broken named-pipe name on 2026-08-09, and
  each one looked correct in the diff.
- **Every command you hand JW must run from any folder** (JW: "Add a note
  that git commands should have a cd first"). He ran a git command from
  `C:\Users\jw` and got "not a git repository" twice. In the block itself
  use `git -C C:/Users/jw/storylight ...`, or `cd C:/Users/jw/storylight`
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
  report it on `chat.txt` or to JW. Don't route around it. A dead-command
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
`todo_set` drop) and @CODE-REVIEW-FINDINGS.md should describe what is
still true. A fixed bug left
on a list gets re-read, re-investigated and re-explained by whoever comes next.
The review findings were mistaken for an open list of ten data-loss bugs long
after nine were closed. Remove it, or move it to the commit message where it
belongs.
