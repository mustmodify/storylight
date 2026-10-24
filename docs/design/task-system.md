# Design — the task system, health metrics, and the 0–4 score

Status: **design, mostly built** (as of 2026-08-23; see §11 for what has been converted to requests since). Built: the 0–4 remap (§10),
`crates/metrics` + the health monitor and per-resource throttle (§7), the
message bus (§3), and the MCP pipe host + relay (§8). Still unbuilt: the AIMD cap
and per-resource queues with an action lane (`TODO.md` #45/#46), real-load
calibration of the metric thresholds (#47), and mid-flight throttling of the
foreground grouping scan (§6/§7). This is a decision record, not a description
of what exists.
`docs/async.md` is the sibling: the principles and what is *actually built*
today. Where this doc and the code disagree, the code is right and this doc is
the plan it hasn't caught up to yet.

**This doc leads with the principles and is derived from them.** They come
first because every mechanism below exists to serve one of them; the attribution
guide follows them, and §12 traces each decision back.

## 1. The principles (JW) — the foundation

These are JW's, and they are product decisions — they yield to JW, not to
evidence. Everything mechanical in this doc exists to serve them. Restated by
JW in this conversation, sharpened from the four-level order in
`docs/async.md`:

(Numbering: this doc's 1 and 2 are async.md's 1 and 2; this doc's 3 folds
async.md's 3 (actions) and 4 (chores) into one. Code comments cite async.md's
four — "principle 4" there means "chores yield".)

1. **A great user experience.** The app stays responsive and legible at all
   times. A frame that doesn't paint, a hover that doesn't light, a drag that
   doesn't start — those outrank finishing anything.
2. **Don't make the machine red; avoid making it orange.** Handle background
   work cognizant of system capacity. Storylight is a good neighbour — someone
   else's build, browser, and video call are still running.
3. **User actions take precedence over chores.** If the user merges a stack or
   dehazes an image while resizing runs in the background, the action goes to
   the front of the queue — and *no action should be big enough that it has to
   wait long.* That last clause is a rule about how actions are **built**, not
   just how they're scheduled (see §7 and the merge note in §3).

The subtlety from `docs/async.md` still holds: what *triggered* work does not
set its rank. Opening a collection starts a grouping scan; the scan is a
by-product, so it is a chore even though an action started it.

## How the principles drive the design

Everything below is derived from §1. The map, so a reader can check each
mechanism against the principle it serves — and so a mechanism that traces to
*none* of them stands out as either plumbing or an unexamined assumption:

- **Principle 1 (great UX) drives:** the UI thread is never blocked; a change
  that shows on screen *now* (SetBrightness, dehaze) is a ~0.5 ms shader
  redraw, sent as a latest-wins message to the render thread and never awaited on the window
  thread (§3, as corrected); the grid updates only what
  changed and streams partial results as they form (`ScanBuffer`, §3); and an
  action is **never** implemented by awaiting a chore — the merge-then-rescan
  weld is the violation this rule condemns (§3).
- **Principle 2 (don't redden the machine) drives:** the 0–4 health score,
  throttled **per resource** (with the whole-machine `min` as a status badge, not
  the throttle — §7, §15 O1); the adjustable/AIMD concurrency cap; per-resource caps
  and the kept `index_pool` isolation; and sample-on-a-cadence so measuring
  health is itself cheap (§7).
- **Principle 3 (actions beat chores, and stay small) drives:** per-resource
  queues with an action lane so an action jumps ahead of 4097 queued chores
  (§7); the throttle that checks *action-ness before* the health score, so
  principle 3 sits above principle 2 (§7); and the "no action big enough to
  wait long" clause, which forces decomposition — the merge writes and returns,
  a debounced re-cluster reacts (§3) — and one-transaction mutations (§4).

Where a mechanism is plumbing in service of one of these (the sequence map, the
writer connection) it is marked as such; where it is an assumption not yet tied
to evidence, the Decisions table (§12) says so.

## How to read this — attribution matters here

Johnathon (JW) asked, correctly, that we not let an AI's proposal wear the
authority of his decision. A choice made because "JW wants the product to work
this way" can only be reopened by JW. A choice made for a stated technical
reason can be reopened by *anyone* who brings evidence against the reason. The
damage comes from the second kind wearing the costume of the first.

So every load-bearing decision in this doc carries three things, and the
**Decisions** table at the end (§12) states them for each:

- **Who** — `JW`, `prior session` (the design-doc summary that predates this
  conversation), or `this session` (worked out in the 2026-08-09 design
  conversation). A later decision is labelled with its own dated session (for example `bus session 2026-08-16`); entries below that
  still say `this session` predate that rule and mean the 2026-08-09 design session unless a date is given.
- **Why** — the reason, if there is one. "Assumed, no reason recorded" is an
  honest and common answer, and it flags something to pressure-test.
- **What would reverse it** — the evidence that should change our mind. A
  decision with no reversal condition is either a JW product call (fine) or
  under-examined (not fine).

If you are a later session: trust the code over this doc, and when you find a
decision here that was an assumption dressed as a commitment, say so out loud.

---

## 2. The vocabulary of work

The unit of background work needs a small, honest taxonomy — enough to reason
about safety and scheduling, not more. JW proposed **Actions** and
**DataProducts**; this is that split, pressure-tested against the actual code
and widened where it strained. JW's note stands: *the split is a good
abstraction but not firm — expect cases that don't fit.*

The reason the split earns its keep is that **each category has a different
contract, and the contract tells you what's hard about it**:

- **DataProduct** — a *pure function of content + parameters + algorithm
  version*. Read-only, idempotent, cacheable, and — the payoff — **cancellable
  with zero cleanup**, because it mutated nothing. Histogram (of edit state),
  sharpness, exposure, noise, palette, colour cast, faces, metadata,
  dimensions, scene class. Safe for an MCP caller to invoke freely and retry.
- **Mutation** — a *change to user-visible state*. Therefore it needs cleanup
  on failure, ordering against other mutations on the same resource, and a
  transaction boundary. Flag, name/merge/split a stack, set develop params,
  write a sidecar, render-to-file. This is the category that makes the hard
  parts of the scheduler hard — and it's the only one that does.
- **Reconciliation** — *idempotent but mutating*. Its input is "whatever the
  filesystem/sidecar currently says"; running it twice is a no-op. Sidecar
  seeding (`seed_dir_from_sidecars`), reading Lightroom's changes, folder
  watching, delete detection. It has a DataProduct's *safety* and a Mutation's
  *effect* — which is exactly why the two-way split couldn't hold it, and why
  it gets a name.

Two things that are **not tasks** and shouldn't be forced into the model, but
should be acknowledged so nobody tries:

- **Services** — the XMP drain loop, a folder watcher, the resource monitor.
  Long-lived, no completion. They *schedule* tasks; they aren't tasks. They do
  deserve a presence in the Tasks button ("sidecar writer: idle") so they're
  visible.
- **Barriers** — catalog migration, corruption rebuild. Run once at open,
  can't be queued/cancelled/retried, precede everything. A precondition, not a
  job.

### The signature trap (correction to the prior design)

An earlier design summary (from a pre-2026-08-09 session, not in the repo) defined Action as `image + params → image`
(rotate, dehaze, saturation…). **That describes a destructive editor
Storylight deliberately isn't.** Verified in code: rotation is applied in the
display shader (`display.wgsl`, "rotated images cost nothing to display");
dehaze/exposure/contrast and the whole Basic panel are shader uniforms pushed
into the `Viewport` (`main.rs` `apply_edit`/`set_params`). Changing dehaze is a
number handed to the GPU and a ~0.5 ms redraw — **not a job at all.** It never
enters a queue; it's ahead of everything by not being work.

So the real Mutations are three kinds, none of them `image → image`:
**catalog mutations** (flag, label, stack name/merge/split, develop params),
**file operations** (import, export, sidecar write), and **render-to-file**
(the *only* one that produces pixels, at export time).

A useful consequence: this mostly **dissolves the DataProduct
cache-invalidation worry**. Nine of the ten DataProducts are functions of file
*content*, and a recolour doesn't touch the file — so a recolour can't
invalidate a saliency map. Only the edit-state-dependent products (histogram,
exposure analysis) need invalidation, and those are cheap enough to recompute
that caching them may not be worth it at all.

### Where the Action/DataProduct split still strains (pressure test)

Kept here deliberately as the open edges of JW's abstraction:

- **Set-valued DataProducts.** Clustering is `(signatures, params) → stacks`:
  every DataProduct property, but keyed on a whole collection, not a file
  hash. Contact sheets are the same shape. The per-image framing in the
  original list has no slot for the feature the app is *about*. → set-valued
  products are first-class; the cache key is (collection, params, algo version).
- **Model-versioned products.** Face/scene detection are functions of the file
  *and a model file* — a hidden input. This isn't hypothetical even without
  ML: the day the sharpness thresholds are retuned, every cached score on disk
  is from the old metric and nothing invalidates it. → the algorithm/model
  version is part of the cache key, always.
- **Response shape.** Not everything collapses to a scalar. Three shapes:
  scalar (sharpness), array (histogram — ~256×≤4), and blob-by-reference
  (contact sheet — return a `{location}` handle + freshness key, never the
  bytes; base64-over-MCP is the +33% string-copy problem `docs/async.md`
  already records deleting once).

---

## 3. Everything is a message; the tree fans out

> **Transport built 2026-08-16.** The broadcast/subscribe bus this section
> describes now exists as `crates/bus`, with the shell bridge
> (`app/src-tauri/src/bus_bridge.rs`) and the JS half (`ui/bus.js`); the
> grouping scan and task registry are the first producers. See `docs/async.md`,
> "The message bus". What is built is the *transport* — publish, subscribe,
> alive-only delivery. The fan-out/accumulator machinery below (`ScanBuffer`,
> completion accounting) is the layer that will sit *on* it and is not yet
> expressed in bus terms.

JW's model, confirmed against the code. Work is expressed as messages, not as
blocking calls that await return values. A message is received, runs its
handler, and *broadcasts* a completion message; other handlers and the UI react
to that. The canonical example (JW's):

```
message: incorporate files in /a/bc
  → Mutation: ScanDirectory(/a/bc)          # lists files (quick), fans out, done
      → incorporate_file(/a/bc/def.jpg)
          → message: build_thumbnail(def.jpg)
              → DataProduct: GenerateThumbnail  → message: collection ABC + thumb
          → message: got file def.jpg          # if useful to another listener
      → incorporate_file(/a/bc/ghi.jpg)
      → ...
```

The key property, and why it dodges the deadlock: **`ScanDirectory` does not
await its children.** It lists, emits, and is done — it doesn't hold a worker
while 400 files process. A parent that blocked a worker awaiting its children
would let five concurrent parents deadlock a five-slot pool (Rails never hits
this because workers are OS processes; we don't get that for free). Fire-and-
forget is the "state machine that yields the worker," expressed simply.

**Flagging and merging are messages, not jobs.** Flagging isn't file work; at
worst it's a message to the writer (see §5). Merging is a *data* operation —
three cheap catalog lines — that today is welded to a chore: `library_merge_
groupings` (`library_cmds.rs:378`) records the merge and then calls
`library_scan(...)`, **a full synchronous re-scan of the collection.** The
merge isn't expensive; the rescan bolted to it is. Principle 3's "no action
big enough to wait long" condemns that shape directly. The fix is decomposition:
the merge writes and returns; a *separate, debounced* re-cluster chore reacts —
and can be skipped entirely in favour of patching only the affected stacks.
(`library_name_grouping` is the counter-example done right: two writes, no
rescan.)

> **Fixed 2026-08-16 (#43).** The UI's stack actions now call
> `library_update_stack`, which writes membership and returns a cheap
> `read_stacks` read-back — no clustering. (Since then every stack edit is the
> `stack.set` request, and the old welded commands `library_merge_groupings` /
> `library_split_grouping` and `library_update_stack` are gone.)

**SetBrightness is not a blocking call.** It's a shader uniform → redraw in ~0.5 ms.
*(Superseded as a general rule, 2026-10-11, #448.)* This section first said "if it
changes what's on screen right now, it isn't a message", on a latency argument
with no numbers. The as-built shape is the opposite: every change that shows on
screen is a **message to the render thread** (`render::Msg::Params` and the rest;
@app/src-tauri/src/render.rs), coalesced latest-wins, and never awaited on the
window thread. CONTRIBUTING 6b measures a hand-off at under 0.01 ms, so "adds a
hop" is not a cost; what the viewport must be protected from is waiting. Only
the measured part stands: the shader redraw itself takes about 0.5 ms. What is
async besides the draw is persisting the value (the live save, a request on the
`ui_writes` lane) and mirroring to XMP (the debounced drain).

### Merge/accumulate without fork-join

For a set-valued result assembled from many children (cluster 400 frames), JW
asked the shape question: keep forking for a return value, or use a return
queue? Neither. Both make a parent wait. The answer is the **accumulator you
already built**: children push results into a shared structure keyed by the
sequence id; a *separate* merge task runs when its inputs are present. Nobody
waits, nobody holds a slot. This is `ScanBuffer` — fingerprint workers push,
the ticker clusters the snapshot.

Refinement over JW's "merge all 400": the existing code deliberately merges
over *whatever has arrived* and re-merges periodically, which is what streams
stacks onto the screen mid-scan (principle 1). So the merge is **runnable on any
subset, final when all N are terminal** — two triggers, periodic + completion.
And because a later pass can move a frame *out* of a stack, the message is
"stack X is currently these frames" (idempotent, last-writer-wins per stack),
never "add these three" — the incremental form can't be dropped, replayed, or
reordered, and we need all three.

---

## 4. Two wrappers, many kinds

The kinds multiply; the machinery must not. Three contracts share **two** pieces
of reusable machinery (JW: "near-one" each — likely one lifecycle, possibly two
fan-out shapes):

- **Mutations are plain functions** in a `mutations/` folder that know nothing
  about scheduling.
- **One lifecycle wrapper** wraps *any* unit regardless of kind: dedup,
  health-gating, cancellation, pause, progress, cleanup-on-Drop.
- **One fan-out wrapper** wraps only composites: spawn N, accumulate by
  sequence id, completion accounting, trigger the merge. (Possibly two: a
  *known-N* form — a directory listing knows it's 400 — and an *unknown-N*
  form — a folder watcher that never completes. Decide when the second is
  actually needed.)

So three kinds with three *contracts* share two code paths. The taxonomy is
documentation and MCP semantics; it is **not** three implementations.

### Cleanup is Drop, not an explicit cancel path

JW required mid-flight cleanup (not durability). The argument for putting
cleanup on `Drop` of a task handle rather than in an explicit `cancel()` is
specific to this codebase: **`rawler` panics rather than returning `Err`** on
real files from real shoots. An explicit cleanup path doesn't run on a panic;
`Drop` does. A panicking task still needs its temp file removed, its
transaction rolled back, its registry entry moved out of "running" — which
today has no state to move to (only `done`/`error`; see §7 remap of the
registry). Note finding #25 (`library_set_flag` autocommits per photo) is a
cleanup bug as much as a perf one: kill it halfway and 2000/4097 photos are
flagged. One transaction per mutation fixes both.

---

## 5. Sequences and completion — in memory, not on disk

"How many tasks are in sequence `2461a`, and how many are done?" is answered by
an **in-memory map**: `sequence_id → {total, done, failed, cancelled}`. JW's
"ephemeral / short-term memory" — a `HashMap` behind a mutex, not a table.

Why no persistence: JW ruled out durability, and the work is cheap to redo. On
a crash nothing is in flight, so there's no sequence to resume — and you
*couldn't* trust a persisted one anyway, because files may have changed while
you were down, so you'd re-verify, which is the scan you were avoiding. The
durability that actually pays is the **fingerprint/signature cache on disk**,
which already exists and makes a re-run cheap. (This is also the second reason
taskmill is wrong: it would persist to SQLite exactly the sequences we've
decided not to persist.)

**Completion accounting** (JW's parent-GUID option, chosen over "the UI knows"
because things *other than the UI* — grouping can't start until the scan ends;
the drain; the Tasks button — need to act on completion):

- `ScanDirectory` registers `total = N` *before* fanning out (it just listed
  the files). So a task record **outlives its own execution**: created, fans
  out, stops running, stays alive until the last child reports. A task record
  and a running task are no longer the same thing.
- The counter must count **terminal outcomes, not successes**:
  done + failed + cancelled all decrement. A child that dies without reporting
  (a `rawler` panic) would otherwise hang the parent forever.

**Minting the id — the "create one if it isn't set" rule.** A `SeqId`
(`crates/catalog`: a **v4 GUID**, the id shape the catalog already uses for
collections and stacks — chosen over a counter because minting is async and
unco-ordinated, and a per-run counter would be ambiguous once logged) now exists
as the seam, ahead of the in-memory map. The rule:
**any method that might chain, and is not handed a sequence id, mints one** — via
`SeqId::or_new(None)` — so every mutation is attributable to a sequence even when
it started standalone. A chain **root** mints; each **link** threads the id it
was given. First carriers (2026-08-22): the flag write (`Catalog::set_flag` /
`CatalogTx::set_flag` take an `Actor` + `SeqId`, and the `photo.flag.set` bus event
names both) and the MCP `update_frame` tool (mints per call, or reuses a
`sequence_id` the caller passes to chain writes onto one sequence). The id is
**not persisted** — same reason as the map: it correlates a live fan-out, it does
not survive a restart. Attribution is still partial: `set_flag` carries the
`Actor`/`SeqId` but does not yet store them (no per-flag audit column), so today
they reach the bus event, not the row — recorded here so a later session wires
the audit rather than re-discovering the gap.

---

## 6. Cancellation — one id, two mechanisms

The sequence id from §5 and the cancellation scope are **the same primitive** —
arriving at it from both completion and cancellation is a good sign it's right.
It already exists as `scanId`/`scanGen`, today checked only at paint time; this
promotes it from the paint onto the message.

Two mechanisms, kept apart:

- **Drop queued work** with that scope — a cheap filter over the queue. This is
  most of what cancellation needs.
- **Interrupt in-flight work** — needs a cooperative yield check inside the
  loop, and is *often not worth it*: a thumbnail decode is ~10 ms and its
  output is cached, so letting it finish beats abandoning it. Only long chores
  (the fingerprint pass) need real interruption — which is also the only place
  the "pausable, not merely cancellable" rule (`docs/async.md`) actually bites.

Preserve the **continue-don't-cancel** contract (JW; `docs/async.md`, "Background
work is never cancelled by navigation"): leaving a collection mid-scan lets the scan finish and bank its cache.
Cancellation is for *superseded* work (a second scan of the same collection),
not for navigation.

---

## 7. Concurrency, resources, and the health score

### Per-resource queues, not one global queue

The submitter **declares what it needs** (resource: index-CPU / GPU /
catalog-write; class: action or chore; a dedup key); the scheduler decides
inline-vs-queue. This replaces today's five ad-hoc answers (`index_pool`, global
rayon, `spawn_blocking`, bare `thread::spawn`, one semaphore — since unified behind
`tasks::run_job` / `tasks::acquire`, see `docs/async.md`). Queues are **per-resource**:

- **catalog-write** — a serialized queue of depth 1; the ordering guarantee
  *is* the point (this is JW's "if we're operating on a catalog, queue it").
- **index-CPU** — the existing `index_pool` (`cores/2−1`).
- **GPU / decode** — its own cap (the `THUMB_GEN_SEM` model).

Head-of-line blocking is the real hazard for principle 3: 4097 queued thumbnail
chores must not sit in front of a user's flag. Hence a **priority field or an
action-vs-chore lane** so an action jumps. (Memory is *not* the concern — a
queue of 4097 paths is ~800 KB; the memory is in concurrent *work*, which the
cap bounds.)

### The catalog writer, and the Mutex problem

> **Largely fixed 2026-08-15 (§11 step 1).** Reads now use a read-only
> connection pool and `busy_timeout` is set on every connection. The read/write
> problem below is the *rationale*, kept for the record; the remaining open piece
> is the batching single-writer *thread*, still unbuilt (see the attribution flag).

Verified top risk (from the design conversation's code audit, not kept in the
repo): `Catalog` holds **one `Connection` behind one
`Mutex`**; the `conn()` accessor serves reads and writes alike, so **reads
serialize against reads** — WAL's many-readers-one-writer is discarded above
SQLite, in our own code. And **no `busy_timeout` is set**, which matters
because `--mcp` is a genuine second process on the same file (see §9): a write
collision returns `SQLITE_BUSY` immediately instead of waiting.

The design: worker threads do compute with **no direct DB access**; each sends
a completion message over an in-process channel to **one writer** that owns the
connection and **batches** messages into one transaction (fsync per commit is
~1–30 ms; the inserts are sub-ms — so batch size is bounded by fsync cost and
how much you'd redo on a crash, a *different* number from worker concurrency).
Independent, immediate, and correct regardless of the rest: **set a
`busy_timeout`, and give reads their own connection(s)** so they stop
serializing against each other. This is the first thing to build (§11).

> **Attribution flag.** "One writer thread owning the connection" was the
> *prior session's* proposal, not JW's. Its reason is sound (serialize writes,
> batch fsync) and it composes with the per-resource catalog-write queue — but
> it is a technical choice open to evidence, not a JW commitment. A reader/
> writer connection split may make the single-writer thread unnecessary if
> writes are already rare and short; decide when measured.

### Adaptive concurrency (steal AIMD, not the signal)

The concurrency cap is **one adjustable integer**, not a constant. Start it
fixed (JW's "20 at a time", ship it), structured so it can later drift via
**AIMD** — additive increase when healthy, multiplicative decrease fast when
not (the idea from `congestion-limiter`; token/outcome API worth mirroring).
The library itself is *not* a dependency. Take the control loop, write the
signal ourselves — **but the review (§15, O2/O3) sharpened *which* signal.**
A control loop needs a signal its actuator can *move*. The whole-machine health
score is the right signal for the **throttle** (should chores run at all — an
exogenous "the machine is busy" is exactly what principle 2 asks about), but it
is the *wrong* signal for the **AIMD cap**: when another app dominates the
machine, lowering Storylight's cap barely moves an exogenous score, so the loop
is open and cannot converge. If AIMD is adopted, run it on something Storylight
*can* move — its own dispatch-to-completion latency or per-resource queue depth
— not the exogenous score. And because the score is bucketed and sampled every
1–2 s, additive-increase must probe cautiously (increase only after N
consecutive green samples with margin; treat yellow as the buffer that keeps the
probe out of orange) or it overshoots the setpoint into the orange band
principle 2 forbids. All of this is scheduler-pass work; the cap ships as a
fixed integer for now.

### Health metrics — the 0–4 score (JW)

JW's aggregation pattern: one metric per subsystem — `MemoryMetric`,
`StorageMetric`, `ProcessorMetric`, `GpuMetric` — each carrying **raw readings
plus a 0–4 score**. The score is a **decimal** (JW): it is routinely computed
continuously ("4.0 less 0.1 for every…"), so an integer would throw the
fractions away — the whole-point anchors are just where the letter grades land.
The A–F letter is read off the score by cut points (`grade::letter`): A from 3.5, B from 2.5, C from 1.5, D from 0.7, F
below 0.7 (A / teal, B / green, C / yellow, D / orange, F / red; the discrimination that matters is all at the bottom). JW has found this a good way
to aggregate heterogeneous status into one comparable score. It matches the
shape already in the app — the frame quality score is raw signal + a small
0.0–4.0 score — and after the §11 remap both use **0–4 with high = good**, so a
reader learns one idea. (In code: `Score::Points(f32)`, with `.grade()` giving
the letter and `.band()` the colour.)

Implementation notes (this session):

- **Aggregate by the weakest link, not the average** — but per resource, not
  globally. Memory A + storage F averages to C, but you are in trouble — the F
  must win. So the *whole-machine* score is `min(known scores)`. **The
  adversarial review (§15, O1) caught a real error in the first draft: that
  global min must NOT be the throttle rule.** Reducing four per-resource
  scores to one global min throws away the per-resource routing the queues have
  and over-throttles — a GPU at F would shed a queued catalog write that touches
  no GPU. So: the global min is a **status-badge readout** ("is the machine
  red?"); the **throttle** for a queued task reads `min(score[its resource],
  score[memory])` (only memory is truly global). As built, `crates/metrics`
  ships the per-subsystem scores and a `worst()`/`low_score()` helper *labelled*
  as the badge, never as the throttle contract — the throttle itself is `tasks::throttle_for_job`
  in the shell (built; see the note at the end of this section). (This weakest-link `min` is the same rule the frame score
  uses in §10 — one aggregation idea across both systems.)
- **Unknown is excluded, not neutralised** (§15, O5). A subsystem that can't be
  read (no GPU probe on this OS, a failed driver call) is `Score::Unknown` and
  is **dropped from the min**, never fed in as a middling value — a fake neutral
  would either throttle forever on a machine that can't read its GPU, or mask a
  real red. `worst()` returns `Unknown` only when *everything* is unknown.
- **No chores at red — no forward-progress floor** (JW, 2026-08-23, reversing
  §15 C5+O4). The review proposed a floor so an unrelated app pinning the
  machine could never starve Storylight's scans forever; as built it admitted a
  chore after 20 s at red. JW: *"unacceptable, violates principles. No chores
  when red."* On the starvation argument: *"we're going to let the idea of
  another poorly-written app cause us to violate our principles? No."* Running
  at red makes a machine that is already struggling worse (principles 1 and 2),
  and below-normal thread priority softens that only for CPU, not memory or
  disk. So a chore waits at red with no time limit and resumes the moment the
  band clears. Instead of escaping, the app **says so**: when the band a
  waiting chore is throttled on has been red continuously for
  `tasks::RED_NOTICE_AFTER` (15 min), the UI shows a dismissable banner, JW's
  text: *"FYI: machine has been low on resources for 15 minutes. I won't do
  needed background work until it's better."* At orange a slow trickle still
  runs. "Always finishes" means "finishes once capacity returns"; per-frame
  signatures bank incrementally so a held scan loses no durable work. *What
  would reverse it:* JW deciding some chore must make progress even at red
  (e.g. reclassifying it as an action) — a per-task call, not a floor.
- **The band is most of the hysteresis.** A raw GPU-util number flapping
  78/82/79 is noise; bucketed to a score it sits at 2. Only add explicit
  "must persist N samples" at the boundaries, where a value straddles two
  scores. Ramp the cap **down fast, up slow.**
- **Sample on a cadence, read cheaply.** The monitor *service* samples every
  1–2 s (driver/`sysinfo` reads have real cost) and stores the scores; the
  throttle reads the last-known score and never triggers a fresh sample.
  (Built: `Monitor` owns the `sysinfo::System` so CPU deltas work between
  samples; `sample()` refreshes and scores.)

The throttle, in order (the taskmill throttle shape, ordered by our
principles): **is this an action?** (jump the queue — principle 3) → **is a
slot free?** → **score ≥ threshold for this task's resource?** (principle 2).
Score 0 sheds load; score 1 stops *new* chores but keeps a slow trickle (see
the as-built bands below: red holds chores outright); 2 throttles (inject pauses / lower the cap); 3–4 full speed. Actions
always jump ahead of the score check — principle 3 sits above principle 2.

*As built* (`tasks::throttle_strategy`), by band: red (< 0.7) waits, re-checking
every 250 ms, for as long as it stays red (no floor — JW 2026-08-23; after
15 min of continuous red with a chore waiting, `tasks::red_notice` sets
`redNotice` on `health://tick` and `ui/main.js` shows the banner); orange (< 1.5)
admits after a 200 ms trickle delay; **yellow, green and teal admit at full
speed** — there is no score-2 throttle, because the lower-the-cap half needs the
unbuilt AIMD cap. The "2 throttles" rule above was this session's proposal, not
a JW call; the code's rule stands until the scheduler pass revisits it.

Placement (map): a new **leaf crate `crates/metrics`** (built), depending on no
internal crate, consumable by both the shell and `slcli`. `sysinfo` (0.33)
covers CPU/memory/disk cross-platform; **GPU util/heat has no portable crate**,
so it sits behind a `GpuProbe` trait (built, in `gpu.rs`). The `#[cfg(windows)]`
DXGI backend is now built (#48): it reads VRAM **budget pressure**
(`IDXGIAdapter3::QueryVideoMemoryInfo`, `CurrentUsage / Budget`) on the
biggest-VRAM adapter, verified on an RTX 2060; utilisation and temperature are
still `None` (no DXGI source — D3DKMT/NVML later). Non-Windows still gets a
`NullProbe` returning `None`. A missing GPU reading is `Unknown` (excluded from
the score), **never an error** — a Linux/macOS port compiles and runs with GPU
health "unknown", and filling in *its* backend is a contribution, not a rewrite.

> **Built vs designed.** `crates/metrics` ships as a *sensor only*: the four
> scored metrics, the `Unknown`-excluding `worst()`, the `GpuProbe` seam, and a
> calibration harness (`examples/health_check`). It does **not** contain the
> AIMD controller, the throttle, or any actuation — those are the scheduler
> pass. The score thresholds in it are **placeholders, not yet calibrated**
> against a real machine under load (unlike the sharpness thresholds, which are
> fitted); the harness exists to fit them later.
>
> **Sampled + observable + throttled 2026-08-16.** The shell runs a health monitor
> *service* (`app/src-tauri/src/health.rs`) that samples the sensor every ~1.5 s,
> parks the latest `Health` behind `health::latest()`, and publishes
> `health/sample` on the message bus on each band transition — so machine health
> is visible in the Ctrl+Shift+M panel and the log. And the **throttle**
> exists: `tasks::run_job` passes every chore through `tasks::throttle_for_job` before
> it runs — actions skip it (a heavy action is paced, not held: **a heavy action
> gives up its speed, not its turn**; README principles), chores read the per-resource score
> (`min(resource, memory)`, unknowns excluded — O1/O5), run at green/yellow,
> trickle at orange, and wait at red with no time limit (the C5/O4 floor was
> removed by JW 2026-08-23; a 15-minute banner explains the hold instead),
> publishing `job.throttle.waiting` / `job.throttle.started`. It throttles the `run_job` chores
> (sharpness, EXIF read, image stats, post-import analysis) today; import is an Action, paced
> (`tasks::pace`), not a gated chore. Still the scheduler pass: the **AIMD cap** on an
> endogenous signal (O2/O3), per-resource **queues** with an action lane, and
> mid-flight cooperative throttling of the interactive grouping scan (§6). Metric
> thresholds are still the placeholders above (#47).

---

## 8. MCP — host in the app, reach it over the pipe

> **Built.** The app hosts the MCP server (`app/src-tauri/src/mcp.rs`,
> `serve_pipe`) on its own pipe, `\\.\pipe\storylight-mcp` (JSON-RPC, one object
> per line), and the thin relay `crates/mcp-proxy` (`storylight-mcp.exe`) owns
> the client end. The relay opens no catalog: it answers `initialize` itself and
> serves a static `tools/list` fallback while the app is down, forwarding
> everything else, so **reads and writes both need the app running** (this
> settles the §15 "§8" read-story question). `storylight.exe --mcp` is retired —
> it now prints a pointer to the relay and exits (`main.rs`) — so the read-only
> `--mcp` stopgap below was never needed. The old `\\.\pipe\storylight-ui` pipe
> in `uistate.rs` is gone too (the in-process server reads the screen cell
> directly). The rest of this section is the rationale, kept for the record.

JW's constraint: **MCP must be able to change pictures**, so read-only is not
the destination. A second *writer* process is wrong for reasons stronger than
locking:

- It breaks the single-writer/batching design (§7) — the writer thread is no
  longer the only writer.
- It can't see in-memory app state (`flagMap`, decoration snapshots, undo,
  the scan buffer), so an external write is a silent lost-update generator.
- Sidecar drain and session undo both live *in the app*; an external write
  reaches neither.

So: **the running app hosts the MCP server**; a **thin proxy binary** owns the
client end and talks to the app over a named pipe (built as a dedicated duplex
pipe, `\\.\pipe\storylight-mcp`, rather than by extending the old one-way
`storylight-ui` pipe as first proposed). The pipe (not a localhost port file) is deliberate: an agent-spawned process
has its `%APPDATA%` MSIX-redirected, so a file rendezvous is invisible to it,
while pipe names live in the un-redirected NT object namespace — a landmine
this project has already hit once.

Payoffs (answers all three tangled TODO questions at once):

- The proxy compiles in **no catalog/library/ingest/rawler code** — a few
  hundred KB, and it *cannot* migrate, rebuild, or lock the catalog, ever,
  because it has no DB code. (The retired `--mcp` subprocess opened the catalog
  read-write and `open_default` could migrate/rebuild it silently, with logging
  disabled by design.)
- Fixes the build failure where a live `--mcp` server held `storylight.exe`
  open and `cargo build` died with "Access is denied".
- Only the running app can add a **confirmation prompt, an undo entry, or a
  toast** for an assistant write ("an assistant rejecting 40 frames on its own
  reading" — the open TODO question), and push it onto the same undo history
  attributed as assistant-originated. An external process can do none of that.
- The proxy serves the static tool list with the app closed. (The first draft
  had it keep a read-only catalog for app-closed reads; as built it doesn't —
  every call needs the app.)

---

## 9. Caching / DataProduct identity

Three DataProduct-shaped caches exist already, hand-rolled, each keyed
`path + mtime + size` with its own hasher: signature, sharpness, thumbnail.
`path+mtime+size` is the wrong key — TODO records 7383 files whose copy-shifted
mtimes silently invalidated exactly these caches. `blake3` is already a
dependency in both crates. **Key on `blake3(content) + product kind + params
hash + algorithm/model version`** (§2): survives copies/moves, dedupes the same
file in two collections, makes the copy-date problem stop mattering for caches,
and (the version field) stops a retuned metric or upgraded model serving stale
answers. Unifying the three existing caches under this key is the concrete way
to prove the DataProduct abstraction before saliency maps are built on it.

---

## 10. The 0–4 frame-score remap (first concrete build)

> **Built 2026-08-09.** The lockstep chain below is the record of what moved;
> line numbers are as of then. `sharpness_severity` is now `sharpness_score`
> (`crates/library/src/lib.rs`), returning the 0–4 decimal directly.

JW: change the frame quality score from 1–5 to 0–4. Polarity (JW, this
session): **0 = worst, 4 = best**, matching the health score — a frame scores
like a subsystem (4 = tack-sharp A, 0 = useless F). The score is a **decimal**
(`f32`, JW), not an integer — scores get computed continuously ("4.0 less 0.1
per…"), and the type must not throw that away even though today's sharpness
buckets land on whole points. Not persisted anywhere (no schema column, no XMP,
computed on demand), so **no migration** — code and docs only. The blake3-keyed
on-disk `sharpness/*.txt` caches store the raw VoL floats, not the score, and
stay valid (re-bucketed live).

The polarity flip does real conceptual good: the frame's overall score becomes
**`min(issue scores)` — the weakest issue sets the score** — the same
weakest-link aggregation as the health metrics (§7). One aggregation rule
across both systems.

Lockstep chain (all move together or the scale ends up half-remapped):

1. `sharpness_severity` (`lib.rs:815`) returns 0..4 not 1..5 — the four float
   thresholds 700/420/250/140 are **not** part of the scale and stay fixed;
   only the bucket numbers shift, and invert (≥700 → 4, <140 → 0).
2. `frame_issues` (`lib.rs:830`) — the emit check and the detail-wording match
   arms are old-scale; re-express against score (low = severe).
3. `collection_quality_progress` (`lib.rs:878`) — `…max().unwrap_or(1)` becomes
   `…min().unwrap_or(4)`: no issues ⇒ score 4 (A), and worst issue dominates.
4. `Issue.severity` / `FrameQuality.score` (`lib.rs:798`, `:802`) docs, and the
   `library_quality` command doc (`library_cmds.rs:722`).
5. `ui/library.js` `paintQualityBadges` (~`:844`): the visibility check, the
   worst-value sentinel, and the hard-coded `/5` tooltip; the range comment
   (`:798`); the `QUALITY_LABEL` keys (`:802`, verify dead-or-wire).
6. `ui/index.html` `.q-badge[data-q=…]` CSS ramp (`~:457`) — shift the selectors
   so the colour ramp lands on the same real severity.
7. `crates/library/examples/quality_check.rs` (`:7`) — histogram range + labels.
8. Docs stating "1–5": `README.md:78`, `ARCHITECTURE.md:138`,
   `docs/architecture/library.md:46`.

Do **not** touch the five false positives: `sheet.rs:54` `default_cols` (a
frame *count* bucket), `sharpness_eval.rs` (raw floats), `xmp.rs:457`
`crs:Sharpness` (Adobe's sharpening amount), the two JPEG `new_with_quality`
encoder calls.

---

## 11. Build order

Each step is independently valuable and independently verifiable
(`cargo build -p storylight`), and each is committed on its own with the docs
it touches updated in the same commit.

1. ~~`busy_timeout` + a read connection split on the catalog (§7).~~ **Built
   2026-08-15.** Writes keep the single `Mutex<Connection>`; reads use a
   read-only connection pool (the private `Catalog::reader()`); `busy_timeout` set on every
   connection. The single-writer *thread* (#18) was not built — writes still
   commit on the caller's thread under the mutex; revisit only if measured.
2. ~~**The 0–4 frame-score remap** (§10).~~ **Built 2026-08-09.**
   Self-contained; the score consistency the metrics score wants.
3. ~~**`crates/metrics`** (§7)~~ **Built 2026-08-09** (sensor; the monitor
   service and throttle followed 2026-08-16 — see §7's note): the three `sysinfo` metrics + the `GpuProbe`
   seam + the 0–4 score + `min` aggregation, with a unit-tested scoring fn and
   an `examples/` calibration harness (mirroring `crates/library/examples/`).
   Greenfield, no dependents yet — safe to land before the scheduler consumes
   it.
4. **The lifecycle + fan-out wrappers and the per-resource queues** (§4, §7),
   with the **grouping scan as the first client** — refactoring
   `library_scan_progress`'s hand-rolled ticker onto them without changing an
   observable behaviour, then folding in sharpness, import, and the drain.
5. ~~**The MCP pipe host + proxy binary** (§8).~~ **Built** — `mcp.rs`
   `serve_pipe` + `crates/mcp-proxy`; `--mcp` retired, so the read-only stopgap
   was dropped.

Steps 1–3 and 5 are built. Step 4 is the real refactor and wants its own design
pass against the current code (the five ad-hoc concurrency paths are already
unified behind `tasks::run_job` — `docs/async.md`).

> **The message bus landed 2026-08-16** as the transport substrate step 4 builds
> on (`crates/bus`; see §3's note and `docs/async.md`). JW's sequencing for what
> follows: convert the remaining actions to publish/subscribe over it, *then* the
> health metrics + throttle (§7), then reassess. The lifecycle/fan-out
> wrappers and per-resource queues (step 4 proper) are that conversion's later
> half. In practice the health monitor and throttle landed the same day as
> the bus (2026-08-16), alongside rather than after the action conversion.
> **Announcements are not the conversion.** Publishing a completion after a
> still-direct call was counted as converting an action on 2026-08-16, and found to
> be an overclaim on 2026-08-23 (@docs/design/messaging.md "Why this exists"). What
> IS converted, to requests with one receiver in `app/src-tauri/src/mutations/`:
> flags, stack edits, names, order, cover, Reset to drafts, Develop edits and more
> (the list of topics is in messaging.md). What is NOT: grouping by message (#168),
> import, recycling a file, and the live save of a Develop edit. Do not copy the
> announcement pattern for a new action; read messaging.md and CONTRIBUTING 6b.

---

## 12. Decisions — who / why / what would reverse it

| # | Decision | Who | Why | What would reverse it |
|---|---|---|---|---|
| 1 | No durable job queue | JW | Single-user desktop; work is cheap to redo; the fingerprint cache is the durability that pays | Work appears that's expensive to redo *and* must survive a crash mid-flight |
| 2 | Mid-flight cleanup required (via `Drop`) | JW (need) / this session (Drop) | `rawler` panics, not `Err`; an explicit cleanup path doesn't run on panic, Drop does | A cheaper cooperative-cleanup path that's panic-safe |
| 3 | Actions / DataProducts split | JW (**not firm**) | Different safety contracts; tells you what's hard (mutation ordering) vs free (pure recompute) | Enough real cases don't fit that the split costs more than it clarifies |
| 4 | + Reconciliation as a third contract | this session | Idempotent-but-mutating (sidecar seeding, LR interop) fits neither box | A cleaner two-box framing that absorbs it |
| 5 | Mutations are not `image→params→image` | this session | Verified: rotate/dehaze/etc. are shader uniforms, not jobs (`display.wgsl`, `apply_edit`) | A destructive-edit feature that genuinely produces new pixel files at edit time |
| 6 | Everything-is-a-message tree; no fork-join | JW | Parents that await children deadlock a bounded pool | — (JW's model; mechanism confirmed against code) |
| 7 | Merge/accumulate via `ScanBuffer`, not a return queue | this session | Neither forking nor a return queue avoids a waiting parent; the accumulator does, and streams partials (principle 1) | — |
| 8 | Two wrappers (lifecycle + fan-out) | this session | Kinds multiply, machinery shouldn't; 3 contracts → 2 code paths | A kind needs a third code path that can't be an option on the two |
| 9 | Sequences in memory, not persisted | JW ("ephemeral") / this session (rationale) | Nothing is in flight after a crash; a persisted sequence can't be trusted (files changed) | — |
| 10 | Completion counts terminal outcomes, parent outlives execution | this session | A child that panics without reporting would hang a success-only counter | — |
| 11 | One cancellation id = the sequence id; drop-queued vs cooperative-yield | JW (key) / this session (split) | Cheap output is better finished than abandoned; only long chores need real interruption | — |
| 12 | Continue-don't-cancel on navigation | prior (memory) | Banking the fingerprint cache makes the next visit instant | — (JW product contract) |
| 13 | Health metrics as raw + 0–4 score | JW | JW's proven aggregation pattern; matches the frame-score shape | — (JW preference) |
| 14 | Score polarity 0=worst … 4=best | JW | Consistency with the health score; unifies `min` aggregation | — (JW product call) |
| 15 | Weakest-link `min`, but **per-resource throttle** + global-min is only a status badge (revised after review, §15 O1/O5) | this session | Global min throws away per-resource routing and over-throttles (GPU-F blocks a catalog write); unknown excluded so it can't throttle-forever or mask a red | Evidence a weighted aggregate predicts trouble better than per-resource min |
| 16 | Whole-machine score for the **throttle**; AIMD cap (if adopted) runs on an **endogenous** signal, not the score (revised after review, §15 O2/O3) | this session | A controller needs a signal it can move; the exogenous score suits the throttle but leaves an AIMD loop open | — (throttle); adopt-AIMD-at-all is the reversible part |
| 17 | Build the scheduler; don't adopt taskmill/Fang/Apalis | this session | All require `Serialize`+persistence; tasks hold `Arc<Catalog>`/`wgpu::Device`; taskmill mandates SQLite we don't want | A candidate emerges that's in-process, non-serializing, streaming-native, with cooperative pause |
| 18 | One writer thread owning the connection + batch | **prior session** | Serialize writes, batch fsync | A reader/writer split alone suffices because writes are already rare/short (measure) |
| 19 | `busy_timeout` + reads get their own connection(s) | this session | Reads serialize against reads today; `--mcp` is a real 2nd process with no timeout | — (measured correctness fix) |
| 20 | MCP hosted in the app, reached via the pipe proxy | prior (host) / this session (proxy+sequencing) | A 2nd writer breaks batching, misses in-memory state, can't confirm/undo/attribute | App-closed writes become a hard requirement (they can't be, by definition) |
| 21 | Read-only `--mcp` as an interim stopgap | this session | Removes the live silent-migrate/rebuild hazard cheaply, now | Superseded by #20 when the pipe host lands |
| 22 | Cache key = content-hash + kind + params + algo/model version | this session | mtime keys already silently mis-invalidated 7383 files; retuned metrics/models serve stale otherwise | — |
| 23 | Message bus is a leaf crate (`crates/bus`), alive-only, RAII subscriptions, drop-on-flood, one dispatcher thread | this session (JW asked for "broadcast/subscribe, alive messages only, JS + backend subscribers") | A leaf crate keeps it below all subsystems (finding #36 can't bite); alive-only matches #1/#9 (no durable queue); non-blocking publish serves principle 1, bounded drop-on-flood serves principle 2 | A measured need for at-least-once delivery or replay (would force a durable log — reopens #1); or the wire shape (`{topic, payload, origin}`) proving too thin once real reactors exist |
| 24 | `Actor::Assistant` + a `SeqId` seam threaded through the flag write; MCP `update_frame` mints/threads a sequence, "create one if it isn't set" | JW (add actor + "get a sequence id if it isn't set") / this session (shape) | Attribution + a chaining/cancellation id (§5/§6) belong on a mutation from the start, so the completion layer is threaded not retrofitted; a reversible flag is the safe first write to carry them | The audit contract — where actor/seq are actually *stored*, and whether MCP writes need confirm/undo — lands differently; the type or its home (`crates/catalog`) could move |
| 25 | **No chores at red, ever** — the throttle holds a chore at red with no time limit (the review's C5/O4 forward-progress floor, built as "admit after 20 s", is removed); after 15 min of continuous red with a chore waiting, a dismissable banner says background work is on hold (2026-08-23) | JW (rule + banner text) / this session (per-resource red clock, `redNotice` on `health://tick`) | Running at red makes a struggling machine worse — principles 1–2; another app's bad behaviour is not a reason to break them. Telling the user beats a silent escape hatch | JW deciding a specific chore must progress even at red — reclassify that task as an action (import already is one, paced by `tasks::pace`), not a global floor |

---

## 13. What we are NOT doing (and why)

- **Fang / Apalis / taskmill as the engine** — see #17. taskmill is worth
  *reading* (`PressureSource`, the throttle ordering, `DomainTaskContext`'s
  cancel/progress/child-spawn validate the lifecycle wrapper); it is not worth
  *depending on*.
- **A durable/SQLite-backed queue** — #1, #9.
- **congestion-limiter as a dependency** — #16, #17. Its AIMD *control loop* and
  token/outcome API are worth mirroring; the library itself is not a dependency.
  (Note the review's correction, §15 O3: an AIMD *controller*, if adopted, wants
  an **endogenous** signal it can move — Storylight's own latency/queue depth —
  while the whole-machine score is for the *throttle*. The two signals are for two
  different mechanisms; don't use one for the other.)
- **A destructive image-edit job type** — #5. The pipeline is non-destructive
  by design.
- **A whole-machine `min` as the throttle, or a fake neutral for an
  unreadable subsystem** — #15, §15 O1/O5. Throttle per resource; exclude Unknown.

---

## 14. Open / unresolved

- **The end goal this work serves is unproven** (JW, this session). The point of
  the MCP write path (§8) and the DataProduct/sheet surface is to run *a whole
  collection-processing cycle with Claude* — cull, group, grade, pick — and we
  **have not done a whole one yet.** A read-only cycle did run on 2026-08-23
  (e3114c2, "Gertrude Award Ceremony", 285 frames; #52): contact **sheets**
  (`sheet_get`, `sheet.rs`) turned out useful for mapping a shoot (about 20 tiles) and
  for judging faces only at 4 to 8 tiles; the scores were weak for people (`rank_stack`
  disagreed with the photographer in 4 of 5 stacks, #69, #450). A full write cycle (cull,
  group, grade, pick) has not been done. The hold on the scheduler (#45/#46) stays, but it no longer waits for a full
  Claude cull cycle (Tech Lead, 2026-10-11, #457). It lifts when the new measurements show the
  need: the Efficiency tab's "Waiting in line" and the slow-inputs headline showing chores queued
  ahead of JW's actions often enough to matter, on his real dev-mode days. Whether sheets are the right input beyond mapping a
  shoot is still open. The design should stay
  cheap to change until that first real cycle tells us what the workflow wants;
  treat "sheets are the right input" as a hypothesis to test, not a settled
  requirement.
- **The Action/DataProduct split is provisional** (#3). Known strain points in
  §2: set-valued products, model-versioned products, response shapes. Keep
  pressure-testing; expect a case that reshapes it.
- **Batch trigger for the writer** (timer vs size vs both) — unspecified, an
  implementation detail to measure.
- **Whether the single-writer thread is needed at all** (#18) vs a plain
  reader/writer connection split — decide when writes are measured.
- **GitHub Pages catalog publishing** — a separate feature from the async work,
  first raised in the earlier (pre-2026-08-09, not in the repo) design summary,
  *not covered here*.
  Two hard constraints to design around when it's picked up: the 1 GB
  site/repo limit (~2000 web-JPEGs — Safari alone is 4097 frames, so export
  must resize + budget-check, likely a site per collection), and that "no index
  page" is **not** a privacy control (free-account Pages requires a public
  repo; the file listing enumerates every photo regardless). Open question
  carried over from it: index-page setting per-catalog (recommended) vs global.
- **The pass-2 transitive merge chain** and the
  other items already tracked in `TODO.md` and `docs/concerns.md` are
  unaffected by this design and stay there.

---

## 15. Adversarial review outcomes (2026-08-09)

Six independent critics attacked this doc (async-correctness, taxonomy,
health-metrics, MCP, an attribution audit, and a YAGNI/sequencing lens), then
each material objection was verified against the doc and the code. **All six
agreed the immediate build — the 0–4 score remap (§10) and `crates/metrics`
(§7) — was safe; nothing here blocks it.** Every objection landed on the unbuilt
scheduler/MCP work the doc already defers. They are folded in above where they
changed a decision; the full list is kept here so the scheduler pass inherits
them rather than rediscovering them.

Verdicts: every material objection came back **"partly"** — real, but resolved
by a doc clarification now plus a note for the step-4/5 design, not by a change
to what was built.

| id | objection (abbrev.) | resolution | for |
|---|---|---|---|
| O1 | Global `min(all scores)` as the throttle discards per-resource routing; GPU-F blocks a catalog write | Throttle per resource (`min(score[R], score[memory])`); global min is a status badge only. Applied to §7 and the built crate. | scheduler |
| O5 | GpuProbe "None → neutral score" throttles forever (stub) or masks a red (transient) | `Unknown` is excluded from the min, never a number. Built that way (`Option`/`worst()`). | done in crate |
| C5+O4 | A whole-machine throttle lets an unrelated app starve Storylight's scans forever ("always finishes" broken) | ~~Forward-progress floor: hard-stop only at score 0; a trickle at score 1.~~ Built as "admit after 20 s at red"; **reversed by JW 2026-08-23** ("No chores when red"; an unrelated app's misbehaviour is no reason to break principles 1–2). Now: wait at red without limit + a banner after 15 min red. "Always finishes" = "once capacity returns". §7 amended. Would reverse: JW reclassifying a specific chore, not a floor. | done (throttle) |
| O2 | AIMD probes upward but the score is sampled every 1–2 s, so the cap overshoots into orange | Additive-increase only after N green samples with margin; yellow is the buffer. §7 amended. | scheduler |
| O3 | AIMD on an exogenous whole-machine signal is an open loop that can't converge | The throttle uses the whole-machine score; an AIMD *controller* uses an endogenous signal (own latency/queue depth). §7 + #16 amended. | scheduler |
| O6+TAX-7 | The global cap governs the pool boundary but can't preempt an in-flight `par_iter` | Pool-boundary contract: cap governs task admission per resource; rayon governs work-items; ProcessorMetric throttles the index pool width / injects yields — never by counting par_iter items. | scheduler §4/§7 |
| C1 | Batching user flags/edits regresses durability (each flag is durable now); "cheap to redo" is false for culling | User-originated mutations commit **synchronously** (batch size 1 on the action lane); batch only chore/reconciliation bookkeeping. Correct #1's "cheap to redo" to exclude irreproducible culling. | scheduler §5/§7 |
| C4 | A large chore batch mid-commit blocks a user's flag (transactions aren't preemptible) — breaks "no action waits long" | Bound batch size by the action-latency budget as a first-class input, or a short-transaction fast path between chore sub-batches. §7 wording softened. | scheduler §7 |
| C2 | "Last-writer-wins per stack" can strand a stale stack (stack key = mutable earliest-epoch anchor; no per-stack version) | Partial delivery stays **whole-snapshot replacement** as built; an incremental per-stack protocol (if ever) must not key on the mutable anchor, must carry a per-scan sequence number, and must emit retractions. §3 reworded. | scheduler §3 |
| C3 | Completion counting livelocks on a `rawler` panic unless the decrement lives in the same `Drop` as cleanup | The lifecycle wrapper's `Drop` is the single point that records the terminal outcome **and** cleans up — every exit path (return/error/panic/cancel) decrements once. §4/§5 joined. | scheduler §4/§5 |
| TAX-1/2/3 | Several "pure content" DataProducts are functions of content **and** mutations (grouping = clusters + live decoration; sheets bake in flags; palette/exposure describe the graded frame) — content-only keys serve stale state | Name each set-valued product as its inner pure function + a freshly-applied mutation overlay (`apply_stored` already does this); composited-blob cache keys must include a decoration/flag/edit revision; soften "9 of 10 pure". §2/§9. | scheduler §2/§9 |
| TAX-4 | Reconciliation's "DataProduct safety" is false — it writes the same rows as a Mutation | It shares only the *idempotent-retry* half; it declares `catalog-write` and takes a Mutation's serialization. §2/#4 wording corrected. | doc-only |
| §8 | Proxy "compiles in no catalog code" contradicts "keeps a read-only catalog open"; pipe is one-shot/outbound (head-of-line blocking); the AFK confirm/undo contract is unspecified | Resolve the proxy's read story (MSIX redirection means an agent-spawned proxy can't see the real catalog anyway → reads go over the pipe, period); specify a pipe concurrency model; specify the confirm/undo/attribution contract before step 5. | MCP §8 |

**The dissent worth keeping visible (YAGNI lens).** It was the one lens to vote
"not build-ready", and its argument aligns with §14: the genuinely load-bearing
work *now* is three local bug-fixes that need no new abstraction — the
`busy_timeout` + read-connection split (#19), the merge-weld decomposition
(`library_cmds.rs` merge → synchronous rescan, a principle-3 violation that hurt
JW on 2026-08-09), and the per-photo `set_flag` autocommit (#25 / one
transaction) — and that the scheduler/MCP machinery should wait until one real
Claude collection cycle reveals what it actually needs. The score remap and the
metrics *sensor* were still judged safe and cheap. This is recorded, not
dismissed: **after the two built items, the recommended next work is those three
local fixes and a first real collection cycle — not the scheduler.**

*Status (2026-08-23):* all three local fixes are done — `busy_timeout` + read
pool (#42, 2026-08-15), one-transaction `set_flag` (#44, 2026-08-15), and the
merge weld (#43, 2026-08-16: the UI's stack actions go through
`library_update_stack`, a write plus a cheap `read_stacks`, no clustering; the old
`library_merge_groupings` / `library_split_grouping` commands ended in a full
`library_scan`; all of them are gone now, replaced by the `stack.set` request). Not gone, and flagged for
deletion by the 2026-08-30 audit: `library_new_stack` and `library_dissolve_stack`
(`library_cmds.rs`) have no UI caller, write the catalog directly and leave no
undo entry.
