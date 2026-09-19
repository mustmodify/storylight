# Landing faster: per-branch landings, batched full runs, two builds at once

**Status:** v1.1 (2026-09-12; the Code Reviewer's five findings folded in,
open points A–D settled between planner and reviewer, §4.3 gains the build
measurement JW asked about), planner, for the Code Reviewer, then every
builder. JW asked (2026-09-12): "Analyze how we can improve the current
dev-test-build-land process. I think we can only build one thing at a time
currently which is unfortunate. I would rather deal with merge conflicts if
it lets us land things faster, as long as we make sure we run a full test
suite every few merges to detect issues." And: "Let's shoot for 2 and see how
that affects the machine. Take notes about the current state of the machine
and how much building has gone on recently." And: "Is there a way to estimate
how much processor and memory will be needed by a build (possibly by
measuring peak usage during a single build?)"

## 1. In plain English

Today a change waits three times before it is on main: for the one cargo
slot, for the staging run, and for every other branch that was staged before
it to be reviewed. The full test set itself is quick (two to four minutes in
a warm worktree). So the plan is to stop bundling: a reviewed branch lands on
its own after its own tests, main gets the full run every third landing or
every two hours, and two builds may run at once. Main may be red for one
batch now and then; a `green` tag marks the last sha that passed the full
run, and JW's own exe is built from that tag.

## 2. The machine and how much it builds (baseline, 2026-09-12 11:28)

Written down so the effect of two builds at once can be compared against it.

| | |
|---|---|
| CPU | i5-11600KF, 6 cores / 12 threads, 3.9 GHz |
| RAM | 31.9 GB; 16–17 GB free with one `-j 2` test run going and three Claude sessions, Discord and Creative Cloud open |
| CPU load | 96% while one `cargo test -j 2 -p storylight` ran (4 cargo/rustc processes). One `-j 2` build already saturates the machine during rustc's parallel phases |
| Disks | C: NVMe 3.7 TB, 108 GB free. Build folders: main `target/` 100.6 GB, staging 43 GB, ops 27 GB, wanted 20 GB, phasea 18 GB, seven more worktrees 2–10 GB each: about 250 GB of build output |
| sccache | 25% hit rate since the server last started (21 of 85 compiles) |
| Worktrees | 14 besides main (one still under `.claude/worktrees/`) |

**Build leases** (the dev store, `.git/storylight-dev.sqlite`, since 2026-08-30;
the board's `TAKING CARGO SLOT` lines add 183 more, most from the days the
dev tools were down):

| Day | Leases | Minutes held | Minutes waited | Agents |
|---|---|---|---|---|
| 08-30 | 77 | 685 | 136 | 4 |
| 09-05 | 102 | 606 | 291 | 6 |
| 09-06 | 21 | 2869 (one lease left holding 44 h) | 60 | 3 |
| 09-12 | 8 | 21 | 0 | 1 |
| 09-12 | 5 | 16 | 3 | 3 |

Of 204 released leases the median hold was 2.5 min and the 90th percentile
12 min: most builds are short incremental test runs. 46 leases waited more
than a minute; the 90th percentile wait was 7.5 min, the longest 49 min. On
the busy days (08-30, 09-05) sessions spent two to five hours waiting for
the slot, together.

**Landings on main** (first-parent): 77 on 08-30, 44 on 09-05, 16 on 09-06,
6 on 09-12, 9 on 09-12. **Staging runs** last two days: 2–4 min each (10:59
and 11:04 on 09-12, both for the same branch: the second only because main
had moved).

### Measured builds (`scripts/measure-build.ps1`, 2026-09-12, one build, no other build running)

"Machine CPU" is the whole computer (the Claude sessions, Discord, the app and
the rest included). "Build CPU" is only the command's own processes (its process
tree plus the sccache server), as a share of the 12 logical cores.

| Shape | Wall | Peak build RSS | Lowest available RAM | Machine CPU mean / peak | Build CPU mean / peak | Disk used |
|---|---|---|---|---|---|---|
| Seeded first build of a worktree (`cargo test -j 2 -p storylight --no-run`) | 10.3 min | 4.1 GB | 13.8 GB | 73% / 100% | not measured | 6.4 GB |
| Warm app-crate test run after touching `tasks.rs` (`cargo test -j 2 -p storylight`) | 16 s | 3.6 GB | 14.9 GB | 52% / 97% | 17% / 42% | 0.0 GB |
| Full workspace batch run (`cargo test -j 2 --no-fail-fast --workspace`) | 12.7 min | 6.2 GB | 12.4 GB | 84% / 100% | not measured | 17.4 GB |

Memory is not the limit: even the workspace run leaves 12 GB free. CPU is
still unsettled. The machine total reached 100% during the long runs, but that
includes everything else running; the only build-own number so far is the warm
run, where the build used 17% of the cores on average and 42% at its peak (the
short link-and-test phases). The long runs (rustc's parallel phases) probably
use more, but that is not measured. So this table does not say whether a second
build fits: the two-at-once check in §4.3 (needs JW away from the keyboard) is
what settles it, and the first long run to repeat with build CPU is the
seeded first build. The workspace run took 12.7 min here (a cold first run in a
freshly seeded worktree), not the 2-4 min of a warm staging worktree. The
warm-run wall time is a lower bound: it recompiled the one crate and relinked.

## 3. What serializes work today

1. **The cargo slot: one cargo command at a time, `-j 2`** (CONTRIBUTING §1
   and §2 rule 6; the lease's `max concurrent builds` is 1). It exists
   because on 2026-08-23 a session copied a `target/` and ran builds while
   JW worked, and the computer froze. On 09-05 the board shows one session
   queuing its own three lanes behind each other 35 times in an hour.
2. **Staging bundles branches.** Main only moves to a tested staging sha, so
   everything staged before you rides with you. An unreviewed branch blocks a
   reviewed one: the #533 follow-up (2d780d1) sat staged from 09-12 to 09-12
   because its staging sha carried Phase A, which was still under review.
3. **Re-run when main moves** (§1 rule 4). Correct for a gate, but it doubles
   runs on a busy day for no new information when the landing was docs-only.
4. **Everyone runs the full set twice:** once on the branch, once on staging.

Not the bottleneck: the test suite (2–4 min warm) and the per-worktree
compile of our 11 crates (about 3 min seeded).

## 4. The new flow

### 4.1 A branch lands on its own

1. `git merge main` into the branch (never rebase); resolve conflicts there.
2. Run the tests for the crates you touched (`cargo test -j 2 -p <crate>…`)
   **plus the app crate (`-p storylight`) whenever any library crate
   changed**, since the app depends on all of them and a `catalog` or
   `library` change can break it unseen (review); ui-smoke if `ui/` changed.
   Not the workspace: that is the batch run's job.
   **If a test fails after `git merge main` in a file you did not touch**,
   main may be red between batch runs: run that test on `green` first. Red
   there too is flaky, file a todo; green there means main broke it, report
   it (`status_add`, and tell the Code Reviewer) instead of fixing it in
   your branch.
3. Send the Code Reviewer the branch sha with "things verified and how".
4. On approval the Code Reviewer fast-forwards main to it (the reviewer is the
   one controller of main, as today for docs; **nobody commits on main
   directly, the reviewer included**). If main moved since, the builder
   merges main again and re-runs only if the merge touched a file the branch
   changed; the reviewer re-reads only the merge commit.
5. The owner removes the worktree **and its `target/`** (`git worktree
   remove` deletes the folder, build output included; check it is gone) and
   the branch, and closes the claim. Disk is the quiet cost of more branches
   and two builds: C: has 108 GB free against about 250 GB of build output
   (§2). **Floor: below 50 GB free on C:, clean your merged worktrees before
   taking a lease.**

`staging` stops being a gate. The staging worktree stays as the place for a
full run that needs a clean checkout (below) and for the seed.

### 4.2 The batch run on main

Every **third landing, or two hours after the last green run if anything
landed**, whichever comes first, the builder who landed last runs the full
set on main in the staging worktree: `git merge --ff-only main` there,
`cargo test -j 2 --no-fail-fast --workspace` plus headless ui-smoke
(`node tools/ui-smoke/build.js target/ui-smoke.html`, then `chrome.exe
--headless=new --disable-gpu --virtual-time-budget=40000 --dump-dom
file:///<staging>/target/ui-smoke.html`, read "N/M passed" from the dump),
then the seed, `scripts\worktree.cmd seed` (any shell or session; the script
ignores native stderr, so cargo's "Blocking waiting for file lock" is not an
error; #583). (Docs-only landings do not
count toward the three.) First batch run: GREEN at 1648ad8, 2026-09-12; the
`green` tag exists from then.

- **Green:** the reviewer moves the tag (`git tag -f green <sha>` in the main
  checkout); the runner posts `GREEN <sha>` with `status_add`.
- **Red:** `git log --first-parent --oneline green..main` lists at most three
  landings. Run the failing test at each; the first red one is the culprit.
  The runner (or the owner) commits the revert on a short branch from main
  (`git revert -m 1 <merge sha>`, or a plain `git revert` for a
  fast-forwarded commit) and sends the sha to the Code Reviewer, who
  fast-forwards main (main stays ff-only with one controller, review); post
  `REVERTED <branch> from main: <test>`, tell the owner, run again, tag. The
  owner fixes forward on their branch and lands again under 4.1. A test that
  is red on `green` too is flaky, not a culprit: file a todo, do not revert.

**JW's exe** is built from `green`, not from main's tip, **without touching
the main checkout's HEAD** (a `git checkout green` there would detach the
HEAD the reviewer fast-forwards; review): a dedicated detached worktree,
`git worktree add --detach C:/Users/jw/storylight-wt/green green` once, then
per build `git -C C:/Users/jw/storylight-wt/green checkout --detach green`
and `cargo build -j 2 -p storylight` there with
`CARGO_TARGET_DIR=C:/Users/jw/storylight/target`, so it reuses main's warm
build folder and the exe lands in the same `target/` JW runs from today. The
main checkout stays on `main` always. So a red stretch never reaches the app
he runs.

### 4.3 Two builds at once, and measuring what a build costs

`max concurrent builds` goes from 1 to 2 (the lease setting the dev tools
already enforce). Each build stays at `-j 2`, so at most four rustc jobs on
twelve threads. Memory is not the constraint (16 GB free with one build
going; a rustc job is 0.5–2 GB, linking the app crate 2–3 GB). The risk is
CPU: one `-j 2` run already shows 96% load in bursts, so two will make the
machine sluggish for JW while both are in rustc. Hence "see how that affects
the machine".

**Cold and warm** (JW, 2026-09-12, after the §2 measurements: "sounds like we
should only run one if we think it's 'cold'"). A build is **warm** when the
worktree's `target/` already holds compiled output for the current sources,
so cargo rebuilds the touched crate and relinks: the measured warm run used
17% of the cores on average. **Cold** is compiling from scratch: a new or
freshly seeded worktree (our 11 crates, ~10 min), a changed `Cargo.lock` or
toolchain, or a touched crate low in the dependency order (`bus`,
`catalog`, `ingest`), which rebuilds everything above it; those runs hit
100%. The rule: **a cold build always runs alone** (JW, 2026-09-13, "yes",
#606; it began on 2026-09-12 as "two cold builds never hold together", #556,
and the machine froze twice with a cold build beside a warm one). While a cold
lease holds no other lease does, and a cold lease starts holding only when no
lease holds; the second place is for two warm builds. The builder says which
when taking the lease (`build_lease_add { cold: true|false }`; omitted counts
as cold), and the queue (and the store's trigger `cold_holds_alone`) admits a
lease only if that holds. A cold head waiting for warm holders keeps its place
in line (#607, the Tech Lead): no new warm lease is admitted behind it, or
chained warm leases would starve it. Warm holders already running are never
pre-empted, a free place may sit idle until they end, and warm leases flow again
when the cold build ends. The builder knows before running: did I just make the
worktree, touch `Cargo.lock`, or edit a low crate?

**Measuring a build** (JW's question). Yes: sample the machine while one
build runs and keep the peaks. Windows has no `/usr/bin/time -v`, so a
wrapper does it: `scripts/measure-build.ps1 -- <cargo command>` starts the
command, and every 2 s records (a) the sum of the working sets of every
`cargo`, `rustc`, `sccache` and `link` process, (b) `Memory\Available
MBytes`, (c) `Processor(_Total)\% Processor Time`, (d) free bytes on C:,
to a CSV beside the log; at the end it prints wall time, **peak build RSS**,
**lowest available memory**, **mean and peak CPU**, and disk used. Peak RSS
is the number that says how many builds fit in memory; mean CPU says how
many fit on the cores (a `-j 2` build that averages 35% of twelve threads
leaves room for a second; one that averages 70% does not). Run it on the
three shapes that matter and write the numbers into §2: a seeded
first build of a worktree (`cargo test -j 2 -p storylight --no-run`), a
warm incremental app-crate test run, and the full workspace batch run.
The script is a small builder item (one PowerShell file, no app code).

- **The two-at-once check**, when JW is not at the keyboard: two different
  worktrees each run `cargo test -j 2 -p storylight --no-run` with a warm
  `target/`, first one after the other, then both at once, each under
  `measure-build.ps1`. Record wall times, peak RSS, lowest available memory,
  and free space on C: before and after. If both-at-once is faster than the
  sum of the two and available memory never drops below 4 GB, keep 2. Write
  the numbers under §2.
- **JW's say:** if the machine feels bad while he works, he posts
  `BUILDS 1` on the board (or sets it in Settings > Advanced) and the dev
  tools go back to one place at once; nothing else changes.
- The board slot (`TAKING CARGO SLOT`) and the lease are the same queue
  (closes #418): the lease is the record; a board line is only for sessions
  whose dev tools are down, and then they count the lease list's holders
  before taking a place.

### 4.4 What the dev tools need

- **Set `max_builds` to 2.** It is one row in the dev store's `meta`
  (`key='max_builds'`), written by the app's Settings > Advanced and read by
  every server on every call (`max_builds_of`). The standalone server has no
  setter: JW flips it in Settings > Advanced if the app is open; otherwise
  one SQL update on `.git/storylight-dev.sqlite` (the store is not the photo
  catalog; nothing is sacred there).
- **Lease expiry** (#550, open): a waiting lease should time out after 15
  min without a check-in, not 60, so a sleeping session does not hold a
  place in the queue; and a holding lease that lapsed should free its place
  at once (it does today). Small code change in `crates/devtools`.
- `scripts/measure-build.ps1` (§4.3).
- Nothing else. No new tool: `status_add` carries `GREEN`, `REVERTED` and
  `BUILDS` lines.

### 4.5 CONTRIBUTING changes (a diff to the Code Reviewer, rule-doc rule)

- §1 "Landing through `staging`": replaced by 4.1–4.2 above. Rule 7
  (docs-only straight to main) stays; it is now the same path as code.
- §1 bullet on `-j 2` / "run one cargo command at a time": becomes "two
  leases may hold at once; each build `-j 2`".
- §2 rule 6 (the board slot): the lease is the queue; the board is the
  fallback and must count the lease list.
- "Builder and Code Reviewer": the reviewer lands branches, not staging shas,
  and the reverts and the `green` tag too.
- The audit todos #418 (two queues) and #550 (lease expiry) are closed by this
  change; #419 (which posts every session makes) is answered by 4.3's last
  bullet and 4.2's `status_add` lines.

## 5. What we give up, and the guard for each

| Given up | Guard |
|---|---|
| Main is always green | `green` tag; JW builds from it; a red batch is at most three landings and is bisected in at most three test runs |
| One run proves the whole bundle | Each branch proves its own crates plus the app; the batch run proves the union every ≤3 landings or 2 h |
| The machine is quiet while JW works | He can drop to 1 with one line; the measurement decides the default |
| A conflict is resolved once, on staging | It is resolved on the branch by its owner, who knows the code; JW said he prefers this |
| Disk stays flat | Worktrees go with their `target/` when they land; 50 GB floor before a lease |

## 6. Rollout

1. Code Reviewer reads this; open points settled (§7). Done 2026-09-12.
2. `max_builds` → 2; `measure-build.ps1`; the measurement in 4.3 (one
   builder, when JW is away).
3. CONTRIBUTING diff to the reviewer; lands as docs.
4. Every builder gets one `status_add` and a message: "new landing flow,
   CONTRIBUTING §1; your next branch lands on its own".
5. First batch run tags `green` at today's main.

## 7. Open points (settled 2026-09-12 between planner and Code Reviewer; process, not JW's)

- **A.** Batch cadence: every 3 landings or 2 h. Settled.
- **B.** The last lander runs the batch. Settled.
- **C.** The reviewer reads the merge-main commit only when main moved under
  an approved branch. Settled.
- **D.** `-j 2` per build with 2 places; no `-j 3`. Settled.
