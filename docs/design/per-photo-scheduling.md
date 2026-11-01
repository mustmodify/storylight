# Per-photo background scheduling

**Status:** v1.2 (2026-09-12; JW: "revise the todos so they all work happily together": §3.9 says how this plan, the wanted list (#533), the import flow (#559) and HDR WP2 (#513) fit; Phase A landed 3be7cd7; Phase D is #559 I2; v1.1 2026-09-05, v1 plus the Code Reviewer's three notes), planner, for the Code Reviewer and JW. Plan for
audit theme 4 ("background work is planned per collection, not per photo") and
the top speed items of the Code Reviewer's themes draft
(`storylight-wt/_notes/themes-and-sequencing.md`, Part 2 items 3, 4, 5; items
1 and 2 are contained changes referenced in §7). It is the "scheduler pass"
that @docs/design/task-system.md §7 and todos #45/#46 deferred, cut down to
what the audit showed we need. Nothing here is a rule until JW says so; his
calls are in §9.

## 1. In plain English

Storylight does a lot of work on every photo in the background: fingerprint it
so it can be grouped into stacks, read the camera data, measure sharpness and
tone, find faces. Today each of those is a **job per folder**: "measure the
whole shoot", in the order the files sit on disk, and the results come back
when the whole job is done. With a 1,300-frame shoot that means:

- the stack you are looking at is scored no sooner than the last stack in the
  folder (about 7 minutes measured for 1,800 frames; it could be 3–4 seconds);
- a shoot you have left keeps its grouping running at full speed while the one
  you just opened waits behind it ("Grouping 0/N" for 30 s to 2 min);
- the "is the machine busy?" check is made once when a job starts, so a job
  that began on an idle machine keeps hammering it after you start something
  heavy;
- a user action that needs one photo measured (ranking a stack, the Analysis
  view) waits for a background worker that is holding that photo at the lowest
  priority.

The fix is the one a Rails developer would reach for: **one job queue, jobs
per photo, with priorities**, where the queue knows what is on screen.

- The screen tells the backend what it is looking at: which collection, which
  stack is open, which stacks are visible. That is a fire-and-forget message,
  sent whenever it changes.
- Every piece of per-photo work becomes a **job for one photo** with a list of
  what it wants done (signature, camera data, sharpness, faces…). Two chores
  that want the same photo become one job with both wants. The queue hands out
  jobs in this order: a photo a user action is waiting on, then the open stack,
  then the visible stacks, then the rest of the open collection, then
  collections you have left.
- Workers take one job at a time and, **before each photo**, check machine
  health: at red they park, at orange they slow down.
- Results are **published as they come in**, per stack, so the open stack's
  trophy appears in seconds and the rest fills in behind it.
- Database writes from background work go in small batches, so pressing P to
  pick a photo never waits behind a 4,000-row commit.

Everything that already exists stays: the chores, the measurements, the task
panel, the health throttle, the messages the screens redraw on. What changes is
*who decides the order*, and *when results are published*.

In Sidekiq terms: today there is one queue, no priorities, every job is
"process the whole account", and results save at the end. After: one job per
record, a `priority` column the web tier keeps current, `perform` checks a
circuit breaker per record, and each record saves as it finishes.

## 2. What exists (the parts this touches)

| Piece | Where | Today |
|---|---|---|
| Task registry + throttle | `app/src-tauri/src/tasks.rs` (`Spec`, `Resource`, `Class`, `run_job`, `throttle_for_job`, `pace`) | `throttle_for_job` runs **once** per `run_job` call, before the closure. Actions skip it. `pace()` exists for import only. |
| Pools | `crates/library/src/lib.rs` `index_pool` (below-normal, cores/2−1), `chore_pool` (lowest), `raw_check_pool` (1 thread, lowest) | Rayon `par_iter` over a whole folder; workers take slices of the folder, so the first screen fills from several places at once (item 5). |
| Grouping scan | `scan_collection_into` (lib.rs:516) + `library_scan_progress` (library_cmds.rs:594) | `par_iter` over all files on `index_pool`; ticker clusters snapshots every ~1.2 s; a `control/pause` bus message parks workers, but only for the collection it names; a left collection runs at full speed (#224). |
| Quality pass | `library_quality` (library_cmds.rs:1230) → `collection_quality_in_stacks` (lib.rs:1663) | Whole folder in walkdir order on `chore_pool`; `Spec.total = 0`; one `quality/ranked` publish at the end (#223). 617 s measured for 1,797 frames. |
| Stats pass | `library_image_stats` (library_cmds.rs:1488) → `image_stats_under` (lib.rs:~1160) | Same shape; starts together with the quality pass when grouping replies (`afterStacking`, ui/library.js:919). |
| EXIF pass | library_cmds.rs:1416 → `read_exif_under` | Same shape; one `set_exif_rows` commit for the whole folder (#387). |
| Post-import analysis | `analyse_folder` (lib.rs:1197) | Whole folder after the import finishes (#186 IMP-7). |
| Per-frame measurement | `analysis::measure(path, Want)` (analysis.rs:280) | Reads the record, decodes once for everything missing, stores. Takes the per-frame `Claim` **before** reading the record, so an action waits behind a chore's decode even when the record already answers (#270). |
| Detectors | `subjects::Detectors::with` | One session pair, lowest-priority threads, Condvar with no queue order (#270, #232). |
| Catalog writes | `set_exif_rows`, `set_stats_rows`, `load_images`, `replace_draft_stacks` | One transaction per collection on the single writer; a `photo.flag.set` waits for it (#387, 300–780 ms measured synthetically). |
| UI | `afterStacking`, `ensureQuality`, `refreshRanking` (ui/library.js:2000), `quality/ranked` subscriber (:2045) | `ensureQuality` awaits the **whole** map, then `qualityScores = scored`. No "what is visible" signal exists; `compactObserver` (:3064) is the only IntersectionObserver and watches the header sentinel. |

## 3. Design

### 3.1 Attention: the screen says what it is looking at

A broadcast (JW's preference (a), send and forget; losing one is harmless, the
next supersedes it), published by `ui/library.js` whenever any of these change
(debounced 150 ms):

```
attention/set {
  collection: <path key> | null,
  open: [<filename>...],        // the open stack's frames (drawer), or the Develop photo first then its stack
  visible: [<filename>...],     // frames of the stack tiles intersecting the grid viewport (an IntersectionObserver over .grouping tiles, root = the library view)
}
```

The message exists already, built for the wanted list's decodes (#533,
@docs/design/wanted-list-decodes.md): `attention/set { screen, current,
sequence, index }` is the Develop position (the open photo, its stack, where it
sits in it), sent by `ui/library.js` when Develop opens a photo and when the
view enters or leaves Develop, and `app/src-tauri/src/decodes.rs` follows it. The
fields above join that message when this plan lands; one message, two
consumers.

Backend: `tasks::attention::set(Attention)` stores the latest; `rank_of(collection, file) -> Lane` answers the queue. Lanes, best first:

| Lane | Who | Why |
|---|---|---|
| `Action` | a user request waiting on this exact photo (rank_stack, Analysis, MCP `get_frame_metrics`) | principle 3 |
| `Open` | frames of the open stack / the Develop photo | the thing being judged now |
| `Visible` | frames of stacks on screen | the next click lands here |
| `Collection` | the rest of the open collection, in capture order | fills in behind |
| `Background` | any other collection | "continues when you leave, at lower priority" (docs/async.md) |

Within a lane: `Action` by arrival; `Open` in drawer order; `Visible` by tile
order (top-left first); `Collection` and `Background` by capture time
(`Frame.epoch`, which WP2 makes the real capture time), so the first screen
fills in order (item 5).

### 3.2 Jobs: one per photo, wants merged

```rust
// crates/library/src/work.rs (new; no app dependency so slcli and tests can use it)
pub struct Want { signature: bool, exif: bool, sharp: bool, stats: bool, blown: bool, subjects: bool, raw_blown: bool }
pub struct Job { pub photo: PathKey, pub collection: PathKey, pub want: Want, pub lane: Lane, pub seq: u64 /* order within lane */ }

pub struct WorkQueue { /* BTreeMap<(Lane, seq), PathKey> + HashMap<PathKey, Job> */ }
impl WorkQueue {
    pub fn push(&mut self, job: Job)           // same photo already queued: want |= job.want, lane = better of the two
    pub fn pop(&mut self) -> Option<Job>       // best (lane, seq); None when empty
    pub fn reprioritise(&mut self, rank: impl Fn(&PathKey, &PathKey) -> (Lane, u64))   // on attention/set: re-key every entry (O(n log n), n ≤ a few thousand, ~1 ms)
    pub fn cancel_collection(&mut self, c: &PathKey)   // Reset / collection deleted
    pub fn len_by_lane(&self) -> [usize; 5]    // for the Tasks panel
}
```

A chore that today walks a folder becomes: list the files (as now), `push` one
job per file with its `Want`, and return. The **workers** do the rest. The
`run_job` task record stays as the *milestone* ("Scoring Sunrise, 120/161")
with `total = files.len()` and `progress` fed per completed job (the cheap first
step of #223).

### 3.3 Workers: one pool, per-item throttle, priority follows the lane

`work::Workers` owns `chore_pool`'s threads (lowest OS priority) running:

```
loop {
    let job = queue.pop_blocking();            // Condvar; wakes on push/reprioritise
    throttle_for_item(job.resource(), job.lane);       // §3.4: parks at red, trickles at orange, returns at once for Lane::Action
    if job.lane == Lane::Action { raise_to_normal_priority(); }   // SetThreadPriority(NORMAL) for this item only — an action must not be served by a lowest-priority thread (#270's inversion)
    let m = analysis::measure(&job.photo, job.want);   // existing per-frame function; the Claim keeps two workers off one decode
    lower_priority_again();
    sink.completed(job, m);                    // §3.5
}
```

Worker count = `max(2, cores/2−1)` (today's `chore_pool` size is cores/2−1,
which is 1 on a 4-core machine). **The reserved worker is decided by
measurement (2026-09-12, Dev-1 and planner).** The idea: when there are 2 or
more workers, one serves only the `Open`/`Action` lanes, so a burst of
`Collection` work never occupies every worker when the user opens a stack.
Dev-1's first bench (60 CR3s, 5 workers, one run each): the opened stack
measured in 3.7 s reserved vs 4.1 s shared, the whole pass 16.2 s vs 14.6 s
(+11%). One run each is not enough to decide. Rule: build it as an option,
default **off**; run each variant 3 times (median and range). Keep it on only
if the opened stack's median gets faster by more than the larger of the two
ranges **and** by at least 20%, since the opened stack is what the user
waits on, while the whole pass is background work; otherwise remove the
option rather than leave a dead switch. Paste the numbers in the PR.

`analysis::measure` changes per #270: read the record **before** `Claim::take`
and return when it already satisfies `want`; take the `Claim` only when a
decode is needed. (Two workers racing to the same cold frame still decode it
once.)

Rayon `par_iter` is no longer how chores walk a folder. `index_pool` remains
for the grouping scan until §6 Phase C moves fingerprinting onto the queue
too; `raw_check_pool` becomes a `Want::raw_blown` job at `Lane::Background`
(its "lowest of all" rule is the lane order).

### 3.4 The throttle, per item

`tasks::throttle_for_job` today blocks once before a closure. Add `throttle_for_item(resource,
lane)` with the same `throttle_strategy(band)` table (red → wait, orange → 200 ms
trickle, else go), called by the worker **before every job**. `Lane::Action`
returns at once (principle 3). The existing `RedWaiter`/`red_notice` banner
machinery is reused unchanged: a parked worker counts as a waiter, so the
15-minute banner still appears. This closes #381/MSG-3 (a pass admitted at
green keeps running at red) for every chore at once, because there is now only
one place work is admitted.

### 3.5 Results as they come: the sink

`completed(job, measured)`:

1. The analysis record is already written by `measure` (per frame, atomic).
2. **Catalog rows are batched by a writer**: `CatalogSink` collects rows
   (`ExifRow`, `StatsRow`, capture times) and commits when it holds 200 rows
   **or** 500 ms have passed, whichever first — one short transaction (#387's
   15–40 ms estimate), so a `photo.flag.set` waits at most one small batch.
3. **Per-stack publish**: the sink knows the collection's stacks (fetched once
   per collection from the catalog, refreshed on `stack/*` messages). When
   every frame of a stack has what the quality pass wants, publish
   `quality/ranked { collection, stack: <key>, frames: {<file>: FrameQuality} }`.
   A frame in no stack publishes alone when done. When the collection's last
   job finishes, publish `quality/ranked { collection }` with no `stack`
   (today's message) so existing subscribers keep working. Same shape for
   `stats/ready` and `exif/ready` (new; today nothing announces them).
4. UI: `refreshRanking` merges `p.frames` into `qualityScores` when `p.stack`
   is present (repaint that tile / the open drawer only), and repaints all on
   the final message as today. `ensureQuality` stops awaiting the map: it
   sends the request and the messages do the rest.

### 3.6 Actions that need a measurement

`rank_stack`, `get_frame_metrics`, `photo_analysis`, MCP `get_frame_analysis`:
instead of calling `measure` inline (and waiting behind a chore's `Claim`),
they `push` their frames at `Lane::Action` and `await` a per-job completion
(`WorkQueue::push_and_wait(job) -> impl Future<Measured>`, a oneshot the sink
fires). The queue serves them next; the worker runs them at normal thread
priority; the detector pair is reached through the same worker so there is no
second contention path. If a record already satisfies the want, `push_and_wait`
returns immediately without queuing (the #270 read-before-claim rule, applied
at the queue).

JW's choice in #232 (Analysis detects on demand vs stored-only) becomes: on
demand, through `Lane::Action` — the wait is one decode + one detection at
normal priority (≈0.8 s cold, 0 warm), never "behind the chore". Recommended
(§9 Q1).

**Why direct `push` and not a bus request.** JW's order of preference for how
work is sent is (a) send and forget, (b) direct message and forget, (c)
anything that waits (docs/old/decisions-2026-10.md; CONTRIBUTING §6b). `push` is
(b): an in-process, non-blocking call that drops a job on a queue and returns;
no thread waits on it, and the result arrives later as the per-stack broadcast,
which is (a). It is not a bus `request` because the queue is a single in-process
owner with no second subscriber possible, and a bus hop would add a copy of the
job and a topic for no decoupling gain. `push_and_wait` is the one place with a
wait, and it is an `await` on a oneshot the sink fires: the caller's thread is
released, nothing polls, and the wait is exactly the work the user asked for (an
action by definition waits for its own answer). If JW prefers the enqueue itself
to be a message, `work/enqueue {photo, want, lane}` as a send-and-forget bus
request with one receiver is a mechanical swap behind the same `WorkQueue`;
§9 Q5.

### 3.7 Attention changes mid-pass

`attention/set` → `queue.reprioritise(rank_of)`. Jobs for the collection you
left fall to `Background` and are served only when nothing better is queued —
so they **continue** (docs/async.md: never cancelled by navigation) but no
longer compete (item 4, #224). Opening a stack promotes its frames to `Open`;
they are typically served within a few seconds on a cold folder (12 frames ×
~0.44 s decode ÷ workers). The UI sends `attention/set` on: enter/leave
collection, open/close drawer, scroll (debounced), Develop open/close.

### 3.8 What stays as is

- Thumbnail decodes for the grid keep `tasks::acquire(GpuDecode)` (they are
  high-frequency, not jobs).
- The grouping scan keeps its own pipeline in Phases A–B; it becomes
  `Want::signature` jobs in Phase C (§6).
- Import stays an action paced by `tasks::pace`.
- Services (sidecar drain, MCP, health monitor) are not jobs.

### 3.9 Working together: the wanted list, import, HDR WP2 (v1.2)

JW, 2026-09-12: "revise the todos so they all work happily together." The
four plans touch the same photos; this is who owns what, so no builder
duplicates another's piece.

| Plan | Owns | Takes from this plan | Gives this plan |
|---|---|---|---|
| wanted list, #533 (landed to Phase 2) | **decodes the user is about to look at**: `DecodeQueue`, `DecodeStore`, `DecodePool`, `CancelFlag` in `app/src-tauri/src/decodes.rs`; normal priority; awaited by `open_image` | nothing; it is built | `attention/set` (§3.1 fields join its message), and `DecodeStore` as a warm source (below) |
| import flow, #559 | the collection row before the copy, `photo.added` per 250 ms batch, the staggered arrival, the throttled rescan (its Phase A version) | **Phase D is #559 I2**: when the queue exists, the import pushes each committed file at `Background` with the full `Want`, and the rescan goes | the per-file hook (`import_group`'s callback carries path and mtime) that Phase D pushes from |
| HDR WP2, #513 | bracket detection, brackets as units, **`Frame.epoch` = camera capture time** | nothing | the epoch Phase C sorts `Collection`/`Background` lanes by; so **Phase C waits for WP2**, and WP2's builder reads §3.1 so the epoch they set is the one the lanes read |
| this plan, #45 | the **chores**: `WorkQueue`, lanes, `Workers`, `throttle_for_item`, `CatalogSink`, per-stack publish | | |

Rules that keep them apart:

1. **Two schedulers, one signal.** Decodes (an action, held in memory) and
   chores (results to the catalog) never share a queue; both follow
   `attention/set`. Wanted-list §3.6 says the same from its side.
2. **Cores.** `DecodePool` is sized by the processor score (1–3) at normal
   or below-normal priority; `Workers` run at the lowest OS priority and
   park at red. The OS arbitrates; no cross-pool count. If a measurement
   shows decodes starving behind chores, the fix is in `throttle_for_item`
   (orange trickle), not a shared pool.
3. ~~**Do not decode twice.**~~ **Dropped (2026-09-12, Dev-1 and planner,
   while planning Phase B).** `DecodeStore` holds the raw's Bayer plane
   (`pipeline::Decoded`, ~93 MB), but `analysis::measure` measures the
   camera's embedded 45 MP preview JPEG, and the stored tone and rank numbers
   come from that. Measuring from the Bayer plane would change the numbers
   for the same photo and need its own demosaic. So `measure` keeps reading
   the preview; an `Open`-lane job on the Develop photo costs one preview
   decode (~0.4 s) at its lane's priority. No `decodes::peek`.
4. **One writer batch rule.** `CatalogSink` (this plan) and the import's
   250 ms `photo.added` batch (#559 §3.2) are two batchers on one writer.
   They stay two (the import's is a user action and publishes a fact; the
   sink is background and publishes per stack) but share the size rule: a
   batch is one transaction, the fact or publish after the commit. Whether
   the sink's 500 ms becomes 250 ms is JW's open question (import-flow.md).
5. **Chores wait for grouping on a fresh import** (#186's ask): with the
   lanes this is automatic, since `Want::signature` jobs for the open
   collection are `Collection` lane and the post-import measures are
   `Background`; until Phase C, the import's Phase A rescan keeps #186's
   "grouping first" by the 2 s throttle alone. #186's EXIF-reads-the-whole-
   file question is its own measurement, not part of any phase here.

Order, as of 2026-09-12: Phase A landed (3be7cd7). Next **Phase B** (nothing
blocks it; JW's §9 answers are the recommendations unless he says
otherwise). **Phase C** after HDR WP2 lands. **Phase D** when #559 I1 has
landed and Phase B exists, as #559 I2.

## 4. Files and functions

| File | Change |
|---|---|
| `crates/library/src/work.rs` (new) | `Lane`, `Want`, `Job`, `WorkQueue` (push/pop/reprioritise/cancel/len_by_lane, Condvar wake), `Workers` (pool loop), `Sink` trait (completed/batch). Pure, testable without the app. |
| `crates/library/src/analysis.rs` | `measure`: record read before `Claim::take`; `Want` gains `signature`, `exif`, `raw_blown` (signature/exif delegate to `cached_record`/`read_exif`; raw_blown to `rawcheck`). |
| `crates/library/src/lib.rs` | `image_stats_under`, `collection_quality_in_stacks`, `analyse_folder`, the raw check: become "list files → push jobs"; `quality_in_stacks` is called by the sink per stack. `chore_pool`/`raw_check_pool` → owned by `Workers`. `wait_for_scans`/`ChoreRunning` stay until Phase C, then go. |
| `app/src-tauri/src/tasks.rs` | `throttle_for_item`; `attention` module (`set`, `rank_of`); `CatalogSink` (batch 200 rows / 500 ms); `Workers` started at app init with the catalog handle; panel shows `len_by_lane`. |
| `app/src-tauri/src/library_cmds.rs` | `library_quality`, `library_image_stats`, the EXIF pass: enqueue + return the task id; `photo_analysis`, `rank_stack` paths use `push_and_wait`. `ingest_cmds::analyse_folder` call: enqueue per committed file during import (#186 IMP-7), at `Lane::Background`. |
| `app/src-tauri/src/mcp.rs` | `rank_stack`, `get_frame_metrics`, `get_frame_analysis` → `push_and_wait`. |
| `ui/library.js` | `attention/set` publisher (IntersectionObserver over `.grouping` tiles + drawer/Develop hooks, 150 ms debounce); `refreshRanking` merges per-stack payloads; `ensureQuality` no longer awaits. |
| `docs/async.md` | The table in §8 below, and "The concurrency model" updated: one queue, lanes, per-item throttle. |
| `docs/design/task-system.md` | §7 "as built" note: queues + lanes landed; AIMD still open. |

## 5. Tests (fail first)

`crates/library/src/work.rs`:
1. `pop_serves_lanes_in_order_and_capture_order_within_a_lane`.
2. `pushing_a_queued_photo_merges_wants_and_keeps_the_better_lane`.
3. `reprioritise_moves_a_left_collection_behind_the_open_one` — queue A's 100 jobs at Collection, attention moves to B, push B's 100: B's are all served before A's remaining.
4. (only if the reserved worker stays, see §3.3) `one_worker_is_reserved_for_open_and_action_lanes` — with N ≥ 2 workers busy on Collection jobs, an Open job starts before any of them finish (fake measure that blocks on a latch); with 2 workers the Collection lane still gets one; the pool is never built with fewer than 2.
5. `throttle_for_item_parks_between_items_at_red_and_resumes` — a fake band source flips to red after job 3: job 4 does not start until it clears; a `Lane::Action` job does start.
6. `push_and_wait_returns_at_once_when_the_record_already_answers`.
7. `sink_publishes_a_stack_when_its_last_frame_finishes_and_the_collection_at_the_end`.
8. `catalog_sink_commits_at_200_rows_or_500_ms` (clock injected).

`analysis.rs`: `measure_reads_the_record_before_taking_the_claim` — hold a Claim on a frame whose record satisfies the want; `measure` returns without waiting.

ui-smoke: `attention/set is published on drawer open with the open stack's frames first`; `a per-stack quality/ranked repaints only that tile and merges into qualityScores`.

## 6. Phases (each lands alone)

**Phase A — cheap and visible (1 day). LANDED 2026-09-12 (3be7cd7; #381, #270, #223 step 1).** #223's first fix: `Spec.total = files.len()` and per-frame
`tasks::progress` for quality, stats, EXIF; `throttle_for_item` called inside today's
`par_iter` loops (closes #381 without the queue); `measure` reads before
`Claim` (#270 half). No new architecture. Tests: test 5's throttle behaviour
against a fake band source, and `measure_reads_the_record_before_taking_the_claim`.

**Phase B — the queue for the three chores (3–4 days).** `work.rs`, workers,
attention, sink with per-stack publish and batched catalog writes, the UI
publisher and merge. Quality, stats, EXIF, raw check and post-import analysis
through it; `push_and_wait` for the action paths. Accept (§7).

**Phase C — grouping on the queue (2–3 days, after HDR WP2 (#513) lands; §3.9).** `Want::signature`
jobs replace `scan_collection_into`'s `par_iter`; the ticker clusters the
`ScanBuffer` as now; attention makes a left collection's fingerprinting
`Background` (#224, item 4) and capture order gives the first screen in order
(item 5). `control/pause` is subsumed (an action in the collection pushes at
`Action`; nothing needs parking). `index_pool` retires; one pool.

**Phase D — the three post-import passes become one (1 day). This is #559 I2 (import-flow.md §6); build it under #559 once Phase B exists.** Import pushes
each committed file at `Background` with the full `Want` (signature included),
so the first open is cache hits (#186 IMP-7).
*Built 2026-09-26 (#226):* `work::begin_landing_analysis` is registered when the copy starts; each 250 ms batch
of committed rows queues its photos at `Background`, at most `LANDING_WINDOW` at a time while the copy goes on (the copy is
what the person waits on; two when built, eight since 2026-10-25 (#664): the copy at three files at once took +2.7% with the window unbounded, and every photo was measured about 11% sooner), the rest when it ends; a listing at the end queues what never came through a batch.
The 2 s rescan stays: grouping is a `Collection`-lane job and goes ahead of the analysis anyway.

Not in this plan: AIMD on the worker count (#46; the queue depth is the
endogenous signal task-system §7 asked for, so AIMD becomes possible later),
battery/foreground inputs, Windows background mode / EcoQoS for workers
(#381's untracked part; a one-line addition once workers are one pool).

## 7. Acceptance (numbers to paste in the PR)

On a **cold** first open of a ~1,300–1,800-frame R5 folder (delete its analysis
records first; name the folder):

- Open a 10–12-frame stack within 2 s of the grid appearing: its trophy and
  cover appear in **≤ 6 s** (estimate 3–4 s; QLT-1), while the pass is still
  running.
- Leave for a second cold collection: its first partial stacks in **≤ 2 s**
  (Phase C; today 30–130 s, #224).
- Start a heavy external load (a build) mid-pass: workers park within **one
  job** (~1 s) of the band going red; the Tasks panel shows them waiting; they
  resume on green.
- Press P repeatedly during the stats/EXIF passes: `photo.flag.set` perf line stays
  **< 20 ms** p95 (its budget; #387).
- The whole pass takes no longer than today ±10% (state both; 617 s baseline on
  Witchy for 1,797 frames).
- `rank_stack` on a cold stack mid-pass: served in ≤ 12 × 0.8 s, not after the
  pass.

Items 1 and 2 of the themes draft (header-only dimensions; thumbnails from the
embedded preview instead of a full decode) are independent, contained changes
that cut the per-job cost the queue schedules; do them as their own todos
(IMP-8/LIB-8 and IMP-6/LIB-9), before or after. One caution on item 1: WP2's
measurement found `read_exif` at 3.2 ms/file on a warm OS cache, which does
not look like a whole-file read; #186 asks for bytes-read-per-file to be
measured before changing it.

## 8. The table for docs/async.md

| Work | Lane | Resource | Pool | Throttle | Publishes |
|---|---|---|---|---|---|
| user request for one frame (rank, Analysis, MCP) | Action | IndexCpu | workers, thread raised to normal | none | reply |
| open stack / Develop photo | Open | IndexCpu | workers (1 reserved) | per item | `quality/ranked {stack}` |
| visible stacks | Visible | IndexCpu | workers | per item | per stack |
| rest of open collection (quality, stats, EXIF, signature in Phase C) | Collection | IndexCpu | workers | per item | per stack; collection at end |
| collections you left; post-import analysis; raw check | Background | IndexCpu / Io | workers | per item | per stack |
| grid thumbnails | — | GpuDecode | `acquire` cap 4 | — | — |
| import | action (paced) | Io | blocking thread | `pace()` | `import/*` |
| catalog rows from background work | — | CatalogWrite | `CatalogSink` thread | — | batch ≤ 200 rows / 500 ms |

## 9. For JW (recommendations; into #45 with a pointer from #223/#224/#232/#270/#381)

- **Q1 (#232/#270).** The Analysis view and MCP detect on demand through the
  Action lane (≈0.8 s cold, 0 warm), rather than stored-only with "not
  measured yet". [on demand via Action lane]
- **Q2 (#224).** A collection you left: slowed to the Background lane (runs
  only when nothing better is queued, so effectively paused while the visible
  one has work, and finishes afterwards). [yes; matches "continues at lower
  priority, never cancelled"]
- **Q3 (#235).** Do actions yield to machine health at all? The code and this
  plan say actions never wait and are paced only when heavy (import). Generalise
  the import rule into README's principles: "a heavy action gives up its speed,
  not its turn". [yes, write it into README]
- **Q4.** Phase order B-then-C, or C first? Grouping is the most visible wait,
  but C depends on WP2 (capture-time epoch) and touches the live partials.
  [B first: it lands the queue with three simple chores and proves the lanes;
  C reuses it]
- **Q5.** Enqueue as a direct in-process call (`queue.push`, preference (b)) or
  as a send-and-forget bus request `work/enqueue` with one receiver (§3.6)?
  [direct call; the bus adds a hop without a second subscriber to serve]

## 10. As built

**B1 (9203eda)**: `crates/library/src/work.rs`: `Lane`, `Want`, `Job`,
`WorkQueue`, `Workers`; `examples/queue_bench.rs`. **B2**: the quality chore on
the queue, and where it differs from the plan above:

- `library_quality` queues and returns the task id; the scores arrive as
  `quality/ranked {collection, frames}` per stack (no `stack` key: the UI finds the
  card from the file names) and `{collection, done: true}` last. `QualityPass`
  (library) hands a stack out when its last frame is recorded and agrees with
  `collection_quality_in_stacks`; a frame recorded twice is ignored.
- **No `decodes::peek`** (§3.9 rule 3 as first written): `DecodeStore` holds the
  Develop raw's Bayer plane while `measure` works from the embedded preview JPEG,
  so the stored numbers would change. An `Open` job costs one preview decode.
- **No reserved worker**: measured 3.7 s against 3.8 s (3 runs, 60 CR3s), within
  the spread and a slower whole pass.
- **Chores are held by lane limits, not by sleeping workers** (§3.3/§3.4 changed):
  `WorkQueue::set_limit(reason, lane)`: a grouping scan and a machine at red each
  limit the queue to `Open`, so no worker sleeps holding a job and an `Open` or
  `Action` job always finds one. The orange trickle stays in the worker and
  skips `Open` and `Action`. (First written as a throttle in the worker; review
  of 96984d6 showed both workers could be parked at red with an `Open` job
  waiting.)
- **B3a**: the image-stats pass (`library_image_stats`) and the post-import
  analysis (`ingest_cmds.rs`, #576) on the queue; one `Run` per pass registered
  per collection, one measurement per photo handed to every run that still wants
  it (`work.rs`); workers back to `default_workers()`; `health.rs` calls
  `work::on_health` once per sample instead of a poll (the bus fact
  `health/sample` fires on the overall band only, which misses the processor's
  own); the raw check yields to queues with work in hand
  (`WorkQueue::pending`). EXIF and the raw check are B3b.
- **B3b**: the raw check's frames are queue jobs (`Want.raw_blown`, `Background`
  lane). The check keeps its own driver thread, because it is rounds of adaptive
  one-at-a-time decodes (the next round depends on the last results, and several
  raw decodes at once measured slower in total: 1.64 s each alone, 3.14 s on five,
  2026-08-30): `raw_check_collection_with` hands each frame to a `clip_of`
  closure, which pushes one job and waits (`work::raw_clip_via_queue`, from the
  driver's own thread, never a worker or the window's). The frame then obeys
  the lane limits (scan hold, red hold) and the orange trickle, runs behind every
  other chore, and the counting still happens on the raw check's one-thread pool
  (`rawcheck::raw_clip_job`).
- **EXIF stays off the queue** (deviation from §3.2/§6, agreed with the Code
  Reviewer 2026-09-13; the Tech Lead was not reachable, so please look): it reads
  metadata only (3.2 ms a file warm, WP2's measurement, about 4 s for 1,300
  files) and is meant to run *while* the grouping scan runs, because the UI
  reloads the stored dimensions as soon as it ends (ui/library.js, `library_exif`
  then `library_dims`); on the queue it would wait for the scan's limit to lift,
  30 s to 2 min on a first open. It would also need a new fact, which nothing
  else needs.
- **Known gap**: a job that never returns keeps `WorkQueue::pending` above zero,
  and `raw_check_collection` (the plain version, `wait_for_other_work`) then never
  starts. The app's raw check no longer waits on `pending` (its frames are jobs),
  but a hung job still holds its worker for good. A panicking job is caught and
  finished (`job_done` runs after the catch).
- **Known cost (B3b)**: N collections raw-checking at once park N workers in the
  single raw pool (each raw frame job waits for it), and with N >= the number of
  workers an `Open` job finds none. Normally N is 1.
- **Tried and dropped (B4 step 1): Open and Action jobs at normal OS priority.** A
  worker raised for those jobs (and `off_pool_for_claim` on the action path)
  measured: unloaded 3.7 s (3.1-4.1) to measure an opened stack, as without it
  (3.8); with 4 normal-priority busy threads beside the workers 5.9 s (4.8-5.9)
  against 6.1 s (5.4-6.1) without: no gain beyond the spread. The wait is not the
  Open job's own priority: when the user opens a stack every worker is busy with
  a chore job, starved by the load, and the Open job waits for one to finish
  (chore jobs take several times longer at the lowest priority under load). The
  tests were `an_open_job_runs_raised_and_a_collection_job_does_not` (OS priority
  read back with GetThreadPriority); both are gone with the change.
- **B4 step 2**: `attention/set` gained `collection` and `visible` (the frames of
  the stacks on screen in tile order; one IntersectionObserver over the grid's
  tiles, one message per quiet 150 ms, deduplicated; it only publishes, no
  repaint). Lanes by `work::rank`: `Open` (the open stack, or the Develop photo),
  `Visible` (tile order), the pass's own lane for the rest of the open
  collection, and `Background` for any other collection (the left-collection
  demotion, #224: its jobs continue but wait behind the collection being looked
  at). A Develop message leaves the collection as it was; a home message clears
  it.
- **B4 step 3: no `push_and_wait` (§3.6 changed).** Measured with
  `examples/action_bench.rs` (60 CR3s, 5 workers, 3 runs, median; a cold 12-frame
  stack asked for 3 s into a chore pass): on a quiet machine ranking inline, frame
  after frame, took 4.8 s, the frames sent to the queue at `Action` 3.5 s; on a
  busy machine (other sessions building, wide spreads) inline took 16.4 s
  (6.0-19.4), the action measuring the frames itself on 5 threads of its own at
  normal priority 4.0 s (3.9-4.3), the queue 4.1 s (3.4-5.6), and with 4 busy
  threads beside the workers inline 25.0 s, own threads 4.5 s (4.2-6.2), queue
  13.2 s (9.2-15.4). The gain is the parallelism; the queue's workers are lowest
  priority and starve under load. So `lib::measure_many` (crate-private) runs an
  action's frames on scoped threads at the caller's priority, each still through
  `measure` (record before claim, the poison guards); `rank_stack` uses it. Peak
  memory of the bench process while the chore pass ran: chores alone 1,508 MB
  working set; with the action inline 2,701 MB (commit 2,860); with
  `measure_many` 2,657 MB (commit 2,860), so the extra threads added nothing
  measurable over today's path (2 runs each; the process also keeps the chores
  running during the action, which is most of the difference to the chores-only
  run).
- **B5: the catalog sink, for the one chore that writes the catalog.** The only
  catalog write the queue's chores make is the image-stats rows (the quality pass
  and the raw check write analysis records, which are files; EXIF stays off the
  queue). They are stored in transactions of 200 rows, or sooner when the oldest has
  waited 500 ms, and the rest when the pass ends (`work.rs` `StatsRun`, run by the
  worker that finds the batch full: no thread of its own). Measured
  (`crates/catalog/examples/writer_hold.rs`, 1,800 rows of 450 bytes, a flag
  pressed every 2 ms meanwhile, 3 rounds): one transaction holds the catalog's one
  writer for 85 to 130 ms and a press waits all of it (longest 83.6-129.3 ms);
  batches of 200, spaced as a sink spaces them (5 ms here, up to 500 ms for
  real), hold it about 13 ms each and the longest press wait was 9.7-10.7 ms
  (median 0.3 ms), inside the 20 ms budget of `photo.flag.set`. Batching without
  spacing does nothing: the writer's lock is not fair, and the same thread
  takes it again at once (the first measurement: a press waited for all the batches,
  95 to 265 ms). So the sink leaves the writer free for 5 ms between two batches
  (`SINK_GAP`, stores one at a time), also when the frames are already measured and
  200 rows gather in well under 5 ms; the writer_hold run with all rows ready and
  a 5 ms gap is that case: longest press wait 9.7-10.7 ms.
  Nothing is published after a stats commit (nothing listens); the rule "the fact
  after the commit" applies when something does.
- **Phase C (grouping on the queue), as built and where it differs from §6.**
  `library_scan_progress` queues a `Want.signature` job per file (`work::start_scan`)
  and awaits the scan's completion; `ScanBuffer`, the ticker's partials and the final
  `cluster_items` (with #580's grouping) are untouched. Deviations: (1) **no scan hold**
  on the chores: a limit holding `Collection` would hold the scan's own jobs, so
  `hold_while_scanning` is gone; the property it gave (a collection's quality chore does
  not start before the grouping reply) is kept by the UI (`afterStacking`, ui-smoke "the
  chores wait for the stacks") and by lane order: a scan's jobs sort ahead of a
  chore's (`CHORE_ORDER`), a frame both want is one job at the scan's place, and a scan
  starting names its collection as the one being looked at (a scan opened before the
  screen's own message arrives is not demoted behind the collection just left);
  (2) `control/pause` is `WorkQueue::set_collection_hold`: the collection's jobs are
  skipped in place, no worker parks; (3) **`index_pool` stays**: EXIF and `load_captures`
  use it (EXIF deviation above); (4) the command still awaits the final groupings (#168 is
  its own item); (5) job order is capture order (#225 backend): the stored capture time,
  else the file's time, then the name, so the first partial holds the first frames (a
  `par_iter` that finished out of order had 2-3 of the first 10); (6) the plan's "30-130 s"
  first open no longer holds: a cold fingerprint is ~9-14 ms a frame since #222 (557
  frames in 7.7 s with 5 workers), so the gain is the overlap case: with a 557-frame
  collection scanning and a second one (80 frames) opened 1 s in, the second's first 12
  frames came at 4.6 s (4.3-5.2) with the shared pool and 0.1 s on the queue, its whole scan
  at 6.7 s against 2.0 s, the first collection's at 7.7 s against 7.5 s
  (`examples/scan_bench.rs`; with a 300-frame first collection and the second opened at 3 s
  there was nothing to win: 0.4 s against 0.1 s). That closes #224 for the scan (the chores
  closed it in B4).
- `attention/set` gained `open` (the open stack's paths) in B2; `visible` and the
  left-collection demotion are B4. Workers: two until B3.
- Under load (4 normal-priority busy threads) the opened stack takes 6.1 s
  (unloaded 3.8 s) and the queue's whole pass stretches (29 s against 18 s):
  the lowest OS priority costs; raising `Open` and `Action` jobs to normal is B4.
