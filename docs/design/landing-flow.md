# Landing faster: per-branch landings, batched full runs, two builds at once

**Status:** v1.0 (2026-09-12), planner, for the Code Reviewer, then every
builder. JW asked (2026-09-12): "Analyze how we can improve the current
dev-test-build-land process. I think we can only build one thing at a time
currently which is unfortunate. I would rather deal with merge conflicts if
it lets us land things faster, as long as we make sure we run a full test
suite every few merges to detect issues." And: "Let's shoot for 2 and see how
that affects the machine. Take notes about the current state of the machine
and how much building has gone on recently."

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
| Disks | C: NVMe 3.7 TB, 108 GB free. Build folders: main `target\` 100.6 GB, staging 43 GB, ops 27 GB, wanted 20 GB, phasea 18 GB, seven more worktrees 2–10 GB each: about 250 GB of build output |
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

## 3. What serializes work today

1. **The cargo slot: one cargo command at a time, `-j 2`** (CONTRIBUTING §1
   and §2 rule 6; the lease's `max concurrent builds` is 1). It exists
   because on 2026-08-23 a session copied a `target\` and ran builds while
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
2. Run the tests for the crates you touched (`cargo test -j 2 -p <crate>…`),
   ui-smoke if `ui/` changed, and the app crate if you touched it. Not the
   workspace: that is the batch run's job.
3. Send the Code Reviewer the branch sha with "things verified and how".
4. On approval the Code Reviewer fast-forwards main to it (the reviewer is the
   one controller of main, as today for docs). If main moved since, the
   builder merges main again and re-runs only if the merge touched a file the
   branch changed; the reviewer re-reads only the merge commit.
5. The owner removes the worktree and branch and closes the claim.

`staging` stops being a gate. The staging worktree stays as the place for a
full run that needs a clean checkout (below) and for the seed.

### 4.2 The batch run on main

Every **third landing, or two hours after the last green run if anything
landed**, whichever comes first, the Code Reviewer asks the builder who landed
last (or any idle builder) to run the full set on main in the staging
worktree: `git merge --ff-only main` there, `cargo test -j 2 --no-fail-fast
--workspace` plus headless ui-smoke, then `.\scripts\worktree.ps1 seed`.
(Docs-only landings do not count toward the three.)

- **Green:** move the tag: `git tag -f green <sha>` in the main checkout, post
  `GREEN <sha>` with `status_add`.
- **Red:** `git log --first-parent --oneline green..main` lists at most three
  landings. Run the failing test at each; the first red one is the culprit.
  `git revert -m 1 <merge sha>` on main (or a plain `git revert` for a
  fast-forwarded commit), post `REVERTED <branch> from main: <test>`, tell the
  owner, run again, tag. The owner fixes forward on their branch and lands
  again under 4.1. A test that is red on `green` too is flaky, not a culprit:
  file a todo, do not revert.

**JW's exe** is built from `green`, not from main's tip: `git checkout green`
in the main checkout before `cargo build -j 2 -p storylight`, back to main
after. So a red stretch never reaches the app he runs.

### 4.3 Two builds at once

`max concurrent builds` goes from 1 to 2 (the lease setting the dev tools
already enforce). Each build stays at `-j 2`, so at most four rustc jobs on
twelve threads. Memory is not the constraint (16 GB free with one build
going; a rustc job is 0.5–2 GB, linking the app crate 2–3 GB). The risk is
CPU: one `-j 2` run already shows 96% load in bursts, so two will make the
machine sluggish for JW while both are in rustc. Hence "see how that affects
the machine":

- **Measure once**, when JW is not at the keyboard: two different worktrees
  each run `cargo test -j 2 -p storylight --no-run` with a warm `target\`,
  first one after the other, then both at once. Record the three wall times
  and the peak memory (Task Manager, or `Get-Counter '\Memory\Available
  MBytes'` sampled every 10 s). If both-at-once is faster than the sum of
  the two, keep 2. Write the numbers under §2.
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
  setter, so either JW flips it in the app or whoever lands this plan runs
  one SQL update on `.git/storylight-dev.sqlite` (the store is not the photo
  catalog; nothing is sacred there).
- **Lease expiry** (#550, open): a waiting lease should time out after 15
  min without a check-in, not 60, so a sleeping session does not hold a
  place in the queue; and a holding lease that lapsed should free its place
  at once (it does today). Small code change in `crates/devtools`.
- Nothing else. No new tool: `status_add` carries `GREEN`, `REVERTED` and
  `BUILDS` lines.

### 4.5 CONTRIBUTING changes (a diff to the Code Reviewer, rule-doc rule)

- §1 "Landing through `staging`": replaced by 4.1–4.2 above. Rule 7
  (docs-only straight to main) stays; it is now the same path as code.
- §1 bullet on `-j 2` / "run one cargo command at a time": becomes "two
  leases may hold at once; each build `-j 2`".
- §2 rule 6 (the board slot): the lease is the queue; the board is the
  fallback and must count the lease list.
- "Builder and Code Reviewer": the reviewer lands branches, not staging shas.
- The audit todos #418 (two queues) and #550 (lease expiry) are closed by this
  change; #419 (which posts every session makes) is answered by 4.3's last
  bullet and 4.2's `status_add` lines.

## 5. What we give up, and the guard for each

| Given up | Guard |
|---|---|
| Main is always green | `green` tag; JW builds from it; a red batch is at most three landings and is bisected in at most three test runs |
| One run proves the whole bundle | Each branch proves its own crates; the batch run proves the union every ≤3 landings or 2 h |
| The machine is quiet while JW works | He can drop to 1 with one line; the measurement decides the default |
| A conflict is resolved once, on staging | It is resolved on the branch by its owner, who knows the code; JW said he prefers this |

## 6. Rollout

1. Code Reviewer reads this; we settle the open points below.
2. `max_builds` → 2; the measurement in 4.3 (one builder, when JW is away).
3. CONTRIBUTING diff to the reviewer; lands as docs.
4. Every builder gets one `status_add` and a message: "new landing flow,
   CONTRIBUTING §1; your next branch lands on its own".
5. First batch run tags `green` at today's main.

## 7. Open points (for the Code Reviewer to number into #537 if JW must rule)

- **A.** Batch cadence: every 3 landings or 2 h. Alternative: every landing
  that touches more than one crate. [Recommend 3 / 2 h; simple to count.]
- **B.** Who runs the batch: the last lander, or the Code Reviewer asks an
  idle builder. [Recommend the last lander; no coordination needed.]
- **C.** Should the reviewer still read the merge-main commit when main moved
  under an approved branch? [Recommend yes, merge commit only.]
- **D.** Keep `-j 2` per build with 2 places, or allow `-j 3` when only one
  lease holds? [Recommend keep `-j 2`; one knob at a time.]
