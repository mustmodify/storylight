# Async, background work, and memory

How Storylight runs heavy work without getting in the photographer's way — and
why it is shaped the way it is. The short version: **background work always
finishes, the foreground never waits for it, partial results ship early, and
everything running is visible.**

## The priority order (JW, 2026-08-09)

When two pieces of work want the same resource, this is the order they lose in.
It is a ranking, not a list of nice ideas — the point is what yields to what.

1. **The user experience takes precedence.** The app stays responsive and
   legible at all times. A frame that does not paint, a hover that does not
   light, a drag that does not start — those outrank finishing anything.
2. **Then being a good neighbour.** Storylight does not use up the machine.
   Somebody else's build, browser and video call are still running; leaving
   headroom is part of the product, not a courtesy.
3. **Then the user's actions.** The thing the photographer is doing *right
   now* and waiting to see the result of: merging two stacks, flagging a
   frame, renaming a stack, opening a drawer. Direct manipulation, expecting an
   immediate answer. Rank 2 over rank 3 does not hold an action back: **a heavy
   action gives up its speed, not its turn.** The health gate never holds an
   action (it returns at once for one); a heavy one, like an import, is paced
   instead (the principles, at the top of @README.md; the rule is spelled out under the throttle, below).
4. **Then the chores.** Indexing, fingerprinting, the grouping scan, sidecar
   drains, thumbnail warming — **including the ones a user action set off**.
   Opening a collection starts a scan; the scan is still a chore. What
   *triggered* a piece of work does not determine its rank. Whether someone is
   sitting there waiting on it does.

Two consequences worth stating, because both were violated on 2026-08-09:

- **1 sits above everything**, so a chore may not make the app unusable while
  it runs — not even a chore the user just set off. The live regroup render
  rebuilt the whole grid every 1.2 s, which starved hover, killed drags, and
  discarded every in-flight thumbnail load.
- **3 sits above 4**, so an action must never be implemented by waiting on a
  chore. Merging two stacks — an action, expecting an immediate answer — was
  implemented as "record the merge, then re-cluster all 4097 frames", a chore,
  run synchronously on the window message loop. The action was blocked behind
  the chore *and* took the experience down with it.

### What the order implies, concretely (JW, 2026-08-09)

The grouping scan is a **by-product** of opening a collection, not the thing
the user asked for — so it is a chore even though an action started it. (This
will get sticky: some day a user will explicitly ask for a scan and mean it.
Revisit the taxonomy then rather than pretending it is already settled.)
**Reset to drafts is that day** (#458). Its re-cluster is run as an **action**: the user asked for it and the reply waits for
it, so it is registered as a task ("Re-stacking <collection>", kind `grouping`, class action: the Tasks panel shows it and how
it ended, and the throttle never holds it). It is not pausable by `control/pause`, because that exists so an action can be
served ahead of a chore, and this is the action. Tech Lead ruled 2026-10-11: an action, because the user waits on it, and
pausing it would only make them wait longer; partial stacks would flash a half-made grouping.

Three rules follow. None was satisfied on 2026-08-09; since then the scan is
pausable (the `control/pause` bus message — see "The message bus" below — sent
by the UI around each stack action) and the placeholder is visible:

- **A chore must be pausable, not just cancellable.** The scan should yield to
  keep the machine usable (rule 2) *and* yield so an action can be served
  (rule 3) — merging two stacks should not wait behind fingerprinting. Pause
  differs from cancel on purpose: background work still always finishes
  (§ below), it just stops holding the floor. The existing generation-token
  design already suppresses stale *paint*; this is about suspending the
  *work*.
- **Never a completely blank tile.** The bar JW actually set: a frame with a
  visible loading state is acceptable ("pretty unfortunate but I could live
  with it"), a real picture is better, *nothing at all* is not. Two things
  were wrong on 2026-08-09 and only one of them was hard. The placeholder
  existed but was invisible — `linear-gradient(#131315, #1d1d20)` against a
  `#1c1c1f` page, so a waiting tile read as a hole; that is now a lit frame
  with a sweep. The hard half is that images never arrived at all, because
  every partial rebuilt the grid and discarded each in-flight load.

  Progressive resolution (rough thumbnails while scrolling fast, sharpening as
  the user slows) was considered and parked: thumbnails come from the camera's
  *embedded* JPEG via `extract_thumbnail_pixels`, cached by path+mtime+size, so
  a frame costs tens of milliseconds and the expense is extraction and cache
  I/O rather than resizing. A rougher tier would not arrive meaningfully
  sooner. Worth revisiting only if decode ever becomes the bottleneck.
- **A bounded image window is a strategy, not a requirement** — JW was explicit
  about this. Keeping roughly three screens loaded ahead and dropping five
  behind is one way to serve the memory rule (goal 4 below) if it ever needs
  serving; it is not itself a promise.

A consequence for the renderer: the grid can no longer be rebuilt wholesale.
Replacing every `<img>` on a partial discards its in-flight load, which is why
the 2026-08-09 screenshots were a wall of blank tiles. Updates have to touch
only what changed and leave loaded images alone.

## What Lightroom Classic gets wrong (field research, Aug 2026)

We surveyed what photographers actually complain about (Adobe Community,
Lightroom Queen forums, Reddit, feature requests). The recurring wounds:

- **Grid browsing blocks on preview building.** Gray squares and ~1s-per-thumb
  loads even when previews were prebuilt; scrolling back re-loads them.
- **Import freezes the app.** "Not responding" during import; Adobe's own advice
  is to choose *Minimal* previews — i.e. avoid the feature. No browsing during
  import; smart-preview builds "gobble memory until the system is unresponsive."
- **The activity monitor is opaque.** Tiny stacked bars over the identity plate,
  a triangle to cycle through tasks one at a time, no queue view, no reorder,
  awkward cancel. Even the Lua SDK has **no API to list or kill background
  tasks** (Adobe forum 13228352). Feature requests for a real task queue
  (1627240, 12249722) remain open.
- **Modal dialogs pause all background work** — an overnight export sits behind
  a notification until morning (request 666217).
- **1:1 preview builds stall** on one file with no indication of which; the fix
  is restarting the app.
- **Invisible background services** (sync, face detection, address lookup) eat
  CPU/RAM with controls scattered across three settings surfaces.
- **Memory grows until restart.** Sessions that climb to tens of GB (one M3 Max
  report: 127GB RAM+swap in 80 minutes); cloud sync is the worst trigger;
  "restart Lightroom" is the accepted remedy. Camera Raw cache blows through its
  configured cap (5GB setting, 100GB+ on disk).

Every one of those is a design input here. The standing goals they imply:

1. **Never block browsing on indexing.** Show something immediately; refine it.
2. **Background work is a first-class, visible citizen** — every job has a name,
   a progress number, a result, and a place in the UI (the Tasks button).
3. **Nothing modal ever pauses background work.**
4. **Memory is bounded by design**, not by the user restarting the app.
5. **A stuck job must say what it is stuck on** (our per-task labels + the
   on-disk log give this for free).

## The concurrency model (as built)

**The per-photo work queue (#45 Phase B, B1-B3a, 2026-09-13).** The quality
(sharpness) pass, the image-stats pass and the post-import analysis no longer
walk a folder on a rayon pool. `library_quality`
queues one job per photo on `storylight_library::work::WorkQueue` and returns the
task id; `Workers` (lowest OS priority, `default_workers()`: half the cores
less one, at least two) serve the best lane first: `Action`, `Open` (the open stack's
frames and the Develop photo, from `attention/set`'s `open` field and its
Develop position), `Visible` (the frames of the stacks on screen, in tile
order), `Collection`, `Background` (also every collection the user has left:
its jobs continue but behind the open collection's, #224; the quality and stats passes use `Collection`, the post-import
analysis `Background`). Each finished stack is published
as `quality/ranked {collection, frames}` (a frame in no stack alone), then
`{collection, done: true}`; the UI merges and repaints that stack's card
(`ui/stack-quality.js` `qualityPartial`). Chores are kept back by **lane limits**,
never by a worker sleeping on a job it holds: a machine at red limits
the queue to `Open` (`work.rs` `apply_band`, called
by `health.rs` once per sample, every 1.5 s), so a job the user is waiting on always finds a free worker;
the orange trickle (200 ms) still sits in the worker, and `Open` and `Action`
jobs skip it. A held queue counts as a chore waiting at red (`tasks::RedHold`),
so the 15-minute banner appears. Workers catch a panicking job. Measured (60
CR3s, 5 workers, 3 runs, median): an opened 12-frame stack is scored 3.8 s after
opening against 10.6 s for the old pass in file order; the reserved-worker
variant was no better (3.7 s) and was dropped
(`crates/library/examples/queue_bench.rs`, docs/design/per-photo-scheduling.md).
A photo that two passes of one collection both want (quality and stats) is one
job and one measurement; each pass takes what it still wants from it. The raw
check's frames are jobs of their own at `Background` (B3b: one at a time, its
driver thread waiting for each, so they obey the same limits); the plain library
version waits while any queue has work in hand. EXIF stays on the index pool: it
is metadata only (3.2 ms a file) and has to finish in a few seconds, not wait for
the lanes.

**The grouping scan on the queue (#45 Phase C, 2026-09-13).** A grouping scan is a
`Run` of `Want.signature` jobs, one per file, at `Collection` (the open collection) or
`Background` (a collection left, by `attention/set`), in the order the photos were
shot (`work::capture_order`: the capture time the catalog holds, else the file's own
time, else the name, #225), ahead of any chore of its collection. Each fingerprint
streams into the scan's `ScanBuffer`; the ticker and the partial stacks are as before;
the final clustering is `scan_collection_into`'s own last step, run by
`scan_job` for the folder's one owner (`stacking.rs`, #168: below). `control/pause` holds the collection's queued jobs in place
(`WorkQueue::set_collection_hold`) instead of workers sleeping on a flag. There is no
scan hold on the chores any more: the UI starts a collection's chores after the
grouping reply (`afterStacking`), and a scan's jobs sort ahead of a chore's. Measured
(`crates/library/examples/scan_bench.rs`; a 557-frame collection scanning, a second
opened 1 s in): its first 12 frames at 0.1 s against 4.6 s with the shared pool.
`index_pool` stays for EXIF and `load_captures`.

Verified root cause of our own early starvation: the raw decoder (`rawler`)
itself uses rayon's **global** thread pool — so when a background scan saturated
that pool, a foreground photo-open's decode queued *behind* hundreds of scan
tasks. Capping threads would not have fixed that; isolation does.

- **Dedicated index pool** (`crates/library::index_pool`): the grouping fingerprint
  scan, EXIF and `load_captures` run inside `pool.install(..)` on their own rayon pool
  (the analysis chores have a separate `chore_pool`, lowest priority, so they cannot
  hold up a scan; a new per-frame chore goes there or on the work queue, never here),
  sized `max(1, cores/2 − 1)` (5 threads on a 12-core machine). The global pool
  — used by foreground decode and visible-thumbnail batches — is never touched
  by index work. Each index-pool worker also drops itself to below-normal OS
  thread priority (rayon `start_handler` → `lower_current_thread_priority`;
  Windows only, a no-op elsewhere), so an action thread always preempts it
  while the chore still finishes whenever cores are free.
- **Background work is never cancelled by navigation.** Leaving a collection
  mid-scan lets the scan finish and bank its fingerprint cache (each frame's
  signature is written to disk as it completes), so the next visit is instant.
  One exception, because nothing has started yet: a visit left while its
  stored stacks are still loading (`library_open`) starts no scan and no chores
  of its own; the next visit runs them, in order. Starting them anyway would run
  a full-priority scan of a collection nobody is looking at ahead of the
  visible one, and could race a second scan of the same folder
  (docs/old/decisions-2026-10.md, render-prep).
  **Grouping is complete when every photo has an entry** (JW, 2026-08-29;
  schema v14, the entries tree, docs/architecture/data.md). A grouping scan
  writes an entry for every file it handled: in a draft stack, or loose in the
  collection (a single, or a file it couldn't read). A photo with no entry
  hasn't been grouped. A visit where every media file in the folder has an
  entry runs no scan and replies with the stored stacks; otherwise the
  incremental scan clusters only the photos without one. Entries are written
  only when a scan finishes, so a scan that is abandoned, fails or crashes
  leaves its photos without, and the next visit scans again. Only the files
  listed when the scan **started** get entries, so a photo that arrives
  mid-scan (an import still copying) is left for the next visit. Stack edits
  are entries too: a photo dissolved or dragged out of a stack stays loose, so
  grouping leaves it apart; undoing a stack made before grouping had its
  photos returns them to no entry, so they're grouped. A stack the user makes
  from the partial results takes in the rest of its cluster when the scan
  finishes (`grow_stacks_made_mid_scan`); stacks from before the scan never grow.
  Reset to drafts deletes the collection's entries, so everything is grouped
  again.
  **For code that groups a folder** (app/src-tauri/src/library_cmds.rs): read
  with `completed_stacking(cat, path)` (Some = skip the scan), list the files
  to group with `media_files(path, &cat.entered_files(path))` *before*
  clustering, and save through `persist_and_read(cat, path, groupings,
  &attempted, incremental)`, as `scan_job` and `scan_now` do (the only two; a test fails if a third function does). To
  have a folder grouped again, clear its entries (`Catalog::reset_collection_structure`).
  Tests: `grouping_marker_tests` in library_cmds.rs.
  **Grouping is a message (#168).** The Library sends `stacking.ensure {path, params}`
  (`Bus.send`, nothing waits on a reply) and the folder's one owner, `stacking.rs`,
  answers with facts keyed by the folder and its **job number**: `stacking/phase`,
  `stacking/progress`, `stacking/partial`, `stacking/alive` (every 2 s while the job
  runs, paused or not), and the end, `stacking/done {path, job, stacks, skipped}` or
  `stacking/failed {path, job, error}`. A complete folder answers `done` at once
  (`skipped`); a second ask for a folder with a job running joins it (one scan); a
  reset waits for the job (`wait_idle`). **`Bus.request` is not used** (it gives up at
  60 s; a scan can take minutes, #434): the screen listens for the folder it shows,
  ignores a fact from a job number it has seen end (late), and paints nothing for a
  folder that is not on screen. A job it has heard nothing from for 10 s is logged,
  checked against `tasks_list` (running: keep waiting; not: ask again), and after three
  silent spells in a row the bar says "Stacking stalled" and an error is logged. Stale
  results are suppressed at the paint, never at the work. The bridge keeps only the
  newest `stacking/partial` and `stacking/progress` of a folder in a batch for the
  window, which is safe only because a partial is a whole snapshot of the stacks so
  far, never a delta; `phase`, `done`, `failed` and `alive` are never dropped.
  **Subject continuity (#1031).** After the clustering, neighbouring stacks that hold the
  same subject join (`library::subject_merge`: at most 1 s apart, whole-frame distance
  at most 29, both frames' subject boxes at least 5% of the frame, a shared class, boxes
  over the same 6x5 cells). When every box is stored the merge is made in the scan,
  before the stacks are saved and `done` goes out. Frames whose boxes are not stored are
  measured at the lowest queue order (`BoundaryRun`, task "Joining stacks of"), and when
  the last is in the merge is worked out again over the stored stacks and written by
  `Catalog::merge_draft_stacks`, which re-checks inside its transaction that each stack
  is still an unnamed draft with the same files (a hand edit drops that merge whole).
  The result is announced as `stacking/merged {path, merged, groupings}`: a whole
  snapshot, newest-only per folder in the bridge. The page holds it while a stack is
  open or a drag is going and draws it when the grid is drawn again. No history step.
- **Partial delivery** (`ScanBuffer` + `cluster_items`): fingerprinting streams
  completed frames into a shared buffer; every ~1.2s the command's ticker
  clusters the snapshot (pure distance math, cheap) and publishes
  `stacking/partial`. The collection view renders stacks *as they form* —
  new stacks materialize, moved stacks slide, absorbed stacks fly into their new
  stack — and everything is interactive mid-scan: open a stack, flag picks and
  rejects, while the rest streams in. An open drawer is never yanked by a
  partial; the grid catches up when it closes.
- **Task registry** (`app/src-tauri/src/tasks.rs`): every background operation
  registers kind, label, progress (n of total), state, timings, and a result or
  error line. Paced `tasks://changed` events feed the header **Tasks button**
  (spinner + count while running; dropdown panel with per-task bars and
  results). Everything is mirrored to the on-disk log
  (`%LOCALAPPDATA%\Storylight\logs\`), so status is fully inspectable even for
  what the UI doesn't show.
- **Decodes follow the position, not a queue of requests**
  (`app/src-tauri/src/decodes.rs`, @docs/design/wanted-list-decodes.md). Stepping
  through photos in Develop decodes the open one and, behind it, its neighbours,
  so the next arrow press is instant. The UI says where it is with one bus
  message, `attention/set` (`{ screen, current, sequence, index }`: the Develop
  photo, its stack, where it sits in it), and every `open_image` sets the same
  position. `next_to_decode` turns the position and what is already decoded into
  the photos worth decoding, best first (the open photo, then +1, -1, +2, -2,
  then two ahead for one behind), as far as a memory budget goes: 40% of the
  memory that would be free if the decode store were empty, read from the health
  monitor and worked out again with the list, never on a timer. `DecodePool`
  recomputes the list whenever the position changes and whenever a decode
  finishes, and up to three worker threads (fewer on a busy processor: cores and
  the processor score, asked again when a worker goes idle) take its first entry
  nobody is decoding, at normal priority for the open photo and the one either
  side of it and one below beyond. A decode that fell off the list is
  **cancelled** (`CancelFlag`, looked at between stages and between 10 MB chunks
  of the file read; a raw read through rawler's map has no read stop point),
  publishes nothing, and its worker takes the next entry once the decode has
  returned: one inside rawler's mapped read runs on to the end of its decompress
  (about 0.5 to 1.5 s) and counts against the worker count all that time. A
  decode an open is waiting for does not queue behind such a one: it starts at
  once on one decode over the worker count (the pool has one thread more than
  that count), and nothing else starts beyond the count, so at most the count
  plus one decode run at once; while an earlier open's abandoned decode still
  holds that place, the newest open waits until a decode ends. The open photo's
  decode is never cancelled, nor is a decode an open is waiting for; the one
  exception is a default decode of the open photo that an open with a colour
  profile replaces with its own. This is the one place work is cancelled for
  navigating: a chore banks its result (above), a decode of a photo the user is
  no longer near has nothing to bank. An open waits only for its own
  photo: `open_image` awaits that photo's decode (a store hit at once), and an
  open overtaken before its decode arrives (`OPEN_GEN`) says `superseded` and
  stops waiting at once. Leaving Develop reports a position that is not Develop,
  which drops the budget to the open photo alone. A decode that fails is not
  tried again while its photo stays in the stack; opening it tries it once more.

### One standard interface for background work (2026-08-15)

The primitives above were reached five different ways as the app grew —
`index_pool`, rayon's global pool, `spawn_blocking`, bare `thread::spawn`, and a
lone semaphore — with each background job hand-rolling its own task registration
and error handling (sharpness and import registered *nothing*). That is now one
interface, in `app/src-tauri/src/tasks.rs`:

- A caller declares a **`Spec`** — `kind`, `label`, a **`Resource`**
  (`IndexCpu` / `GpuDecode` / `CatalogWrite` / `Io`), a **`Class`**
  (`Action` / `Chore`), and a progress total — and hands over a closure.
- **`tasks::run_job(spec, f)`** registers the task, runs the closure on the
  blocking pool, and records its terminal outcome **exactly once**. Grouping,
  sharpness, and import all go through it (or its handle), so all three now show
  in the Tasks button with uniform logging.
- **`tasks::Active`** is the handle for a job that reports progress from a
  concurrent ticker (the grouping scan): `start` → `progress` → `finish`/`fail`.
  Its **`Drop` is the single terminal-outcome point** — an early return, a
  cancel, or a `rawler` panic unwinding through it all land one "error" instead
  of a task stuck "running" forever.
- **`tasks::acquire(Resource)`** is the admission cap for high-frequency work
  that must not spam the registry — thumbnail decodes hold a `GpuDecode` permit
  (the old `THUMB_GEN_SEM`, now named by its resource).

`Resource`/`Class` are recorded on every task and shown in the panel, and
`run_job` also feeds them to the throttle (`tasks::throttle_for_job`, built with the
bus — see "Throttling" below) with no call-site changes. What is
deliberately **not** here yet (the scheduler pass — design §7, `TODO.md`
#45–#46, held until a real collection cycle: the hold no longer waits for a full Claude cycle: it lifts when "Waiting in line" and the slow-inputs headline in the Efficiency tab show chores queued ahead of JW's actions often enough to matter on his real dev-mode days; Tech Lead, 2026-10-11, #457): the AIMD cap and per-resource
queues. Long-lived **services** (the sidecar drain
loop, the MCP pipe server, the health monitor) are intentionally outside this interface — they
schedule work, they aren't jobs (design §2).

### The message bus (2026-08-16)

"Everything is a message" (design §3) now has its transport: a broadcast/
subscribe bus, `crates/bus` (a leaf crate, std + serde only, like
`crates/metrics`). A publisher emits a message; every subscriber whose topic
filter matches reacts to it. Nobody awaits anybody — a reply, if any, is just
another message. It is the general mechanism the point-to-point `ScanControl`
pause pipe was a stopgap for.

- **Both sides subscribe.** Rust code subscribes in-process (a callback);
  the JS UI subscribes through `ui/bus.js`. The shell bridge
  (`app/src-tauri/src/bus_bridge.rs`) is itself a backend subscriber that
  re-emits every backend message to the webview as one Tauri event
  (`bus://message`); the `bus_publish` command carries the UI's own messages
  back in. So a single stream reaches Rust reactors and the UI alike.
- **Alive messages only.** No history, no replay, no persistence — a subscriber
  hears what is published after it subscribes, nothing before. This is the same
  "no durable queue" stance as the rest of the async design (design §1/§5/§9):
  nothing is in flight after a crash, and the fingerprint cache is the
  durability that pays.
- **It serves the priority order.** `publish` never blocks the caller
  (principle 1) — it hands off to a bounded channel and returns; under a flood
  it drops the newest message and counts it rather than growing memory
  (principle 2). One dispatcher thread, blocked on `recv` when idle (zero CPU,
  not a poll loop), delivers off the publisher's thread, so a slow subscriber
  never stalls an action and a callback may itself publish with no re-entrant
  deadlock.
- **Producers.** Two kinds of traffic share the bus.
  **Requests** (work that must happen, one receiver each, never dropped;
  the UI does not wait for the reply, except for `stack.set` and `stack.reset`,
  whose reply carries the groupings (CONTRIBUTING 6b)): the nine commands in
  `app/src-tauri/src/commands/list.rs`, whose ids are the topics:
  `photo.flag.set`, `stack.set`, `stack.name.set`, `stack.order.set`, `stack.reset`,
  `stack.cover.set`, `develop.set`, `history.undo` and `history.redo`. Each
  receiver makes the change, records it for undo and publishes the fact
  (@docs/design/messaging.md).
  **Facts** (announcements, best effort, any number of listeners): the changes
  those requests made (`photo.flag.changed`, `stack.added`, `stack.changed`,
  `stack.removed`, `collection.cover.changed`, `develop.changed`), the grouping
  scan's lifecycle (`scan/start`, `scan/paused`, `scan/resumed`, `scan/done`,
  `scan/failed`), the task registry (`task/started`, `task/progress`, at most four
  per task, one per 20 % step, and `task/{done,error}`), `develop.saved` (the live
  save), `file/recycled`, `quality/ranked`, `quality/stale`, `analysis/raw-blown`,
  `health/sample` and `bus/warning`. `quality/ranked` carries the scores a stack at a
  time (`{collection, frames}`), then `{collection, done: true}` (B2, below).
  `attention/set` goes the other way: the UI's
  broadcast of where it is, for the wanted list's decodes and, with its
  `collection`, `open` and `visible` fields, for the work queue (a debounced
  IntersectionObserver over the grid's tiles publishes `visible`, 150 ms); no
  reply; the latest supersedes. **Still direct Tauri commands, not requests:**
  `library_recycle_file`, the row `ingest.import.run` and `library_add_collection`; they
  announce afterwards. (The `develop_save` live save is the `develop.set` (`step: false`)
  request now, served on the command lane in the order sent, #1048.) All milestone transitions: one message per user gesture (a
  whole rubber-band flag is one `photo.flag.set`), never per-frame; the ~12 fps
  progress firehose is `stacking/progress`, replaceable per folder in the bridge.
  Topics are `/`- or `.`-delimited and hierarchical; a subscriber takes a family
  by prefix (`scan/`) or one topic exactly.
- **Health on the bus.** A monitor **service** (`app/src-tauri/src/health.rs`)
  samples `crates/metrics` every ~1.5 s and publishes `health/sample` on the bus
  whenever the whole-machine band changes (teal = A / green / yellow / orange /
  red — `crates/metrics` `Band`), plus once at
  startup — a transition, not a per-tick firehose, so the machine's state is part
  of "what's happening" without flooding. It also parks the latest sample behind
  `health::latest()`, the cheap read the throttle uses.
- **Throttling.** `tasks::run_job` now passes every **chore** through
  a per-resource throttle (`tasks::throttle_for_job`) before its work runs; **actions**
  skip it (principle 3 over principle 2). The throttle reads the score for the
  resource the chore needs — `min(that resource, memory)`, unknowns excluded
  (review O1/O5) — and runs at teal/green/yellow, **trickles** at orange (brief
  spacing), and **waits** at red for as long as it stays red — no time limit
  (JW 2026-08-23: "No chores when red"; this removed the review's C5/O4
  forward-progress floor). If the band a waiting chore needs stays red for 15
  minutes, `health://tick` carries `redNotice: true` and the UI shows a
  dismissable banner saying background work is on hold. When the disk is
  nearly full (the storage score is free space) and disk or catalog-write work
  is waiting, the same banner says "Disk is nearly full, can't continue" at
  once (`redReason: "disk"`; JW 2026-08-23: "a full disk stops tasks: I'm fine with this").
  *The numbers:* the storage score (`score_storage`, crates/metrics/src/lib.rs) is the better of a
  ramp on the free share (3% to 15%) and one on the free GiB (10 to 100), and the stop is its red
  band (below 0.7 of 4): free space under about 5% AND under about 26 GiB, whichever is more
  generous. It clears only when the score is back at 1.0 (`DISK_FULL_CLEARS_AT`, tasks.rs): about 6% or
  32 GiB free. They move when `score_storage`'s knees are refit. *Which chores (Tech Lead, 2026-10-11,
  #382):* those whose spec says `writes_disk` (grouping, the raw check, EXIF, the tags index, the library
  walk, drawing pictures, the work queue's per-photo passes); a flag on the task, not a second resource,
  because the disk's busyness is another thing from its being full. A held chore counts as a catalog-write
  waiter, which raises the banner; an action is never held (import on a full disk is #424). The message
  appears at once, not after 15 minutes like the other one, because a full disk won't recover by waiting
  (`RedClock::notice`, tasks.rs, if that is ever to be reversed). A throttled chore publishes
  `job.throttle.waiting` / `job.throttle.started` so the throttling is visible in the panel. The
  background chores that route through `run_job` — the sharpness pass, the
  EXIF read and image stats — are throttled today. Import is an **action** (JW
  2026-08-23: the user asked for it), so it is never held at red. Instead it is
  **paced**: `tasks::pace` pauses it between files, 200 ms at orange and 500 ms
  at red on CPU or memory, so it gives up speed rather than its turn. That is the
  rule for every action, not just import (the principles, at the top of @README.md): **a heavy action gives
  up its speed, not its turn**, and the health gate returns at once for
  `Class::Action` (`tasks::throttle_with`). Disk
  free space doesn't pace it, because pausing can't make a full disk emptier. Still deferred (the scheduler pass, #45/#46): the
  AIMD cap on an endogenous signal (O2/O3), per-resource *queues* with an action
  lane, and mid-flight cooperative throttling of the interactive grouping scan
  (§6 — the scan runs unthrottled for now, since it's what the user is watching
  stream in). The metric thresholds it reads are still placeholders (#47). GPU
  health now reads on Windows too — a DXGI VRAM-budget probe (#48, verified on an
  RTX 2060) — so a `GpuDecode` chore is throttled on `min(gpu VRAM, memory)`; the VRAM
  is this process's usage against its OS budget (rises as Storylight's own GPU
  use climbs, or as other apps shrink our budget), and its bands are placeholders
  like the rest.
- **Reviewing traffic.** `Ctrl+Shift+M` toggles a message-review panel (built in
  `ui/bus.js`): a UI-side ring buffer of recent messages, newest first, with a
  topic/origin/payload filter. The bus keeps no history — the panel just
  remembers what it saw while subscribed, which from the UI's seat is every
  backend message (all are bridged) plus every frontend message (dispatched
  locally). The app log also carries a terse line per message (the backend
  firehose subscriber).

Pause/resume is a bus message now too: `library_pause_background` publishes
`control/pause` `{ path, paused }`, and each running scan **subscribes** and
reacts to the one addressed to its own collection (flipping the `paused` signal
its workers and ticker read), then announces the edge as `scan/paused` /
`scan/resumed`. The old point-to-point `ScanControl` mailbox is gone — the
broadcast bus does the addressing, and the subscription unsubscribes itself
(RAII) when the scan ends, so there is no map to register in or clean up.

What is **not** on the bus yet: the completion/sequence accounting (design §5).
(The throttle of design §7 is built and publishes `job.throttle.waiting` /
`job.throttle.started`; its AIMD cap and per-resource queues are not.)

## Memory (audit, Aug 2026)

Findings from a read-only audit, ranked; state of each:

- **[fixed] Unbounded webview thumb cache** — `thumbCache` grew ~35–65KB per
  frame browsed forever (100–250MB/session). Now an 800-entry LRU (~35MB cap).
- **[fixed] 90MB clone per photo open** — `demosaic_half` cloned the full
  sensor data to unify enum arms; it now borrows.
- **[fixed] Thumbnails travelled as base64 data URIs** (+33%, three string
  copies each, the enabler of the cache problem). Now a custom `thumb://`
  protocol serves the on-disk JPEG cache directly (async URI scheme handler,
  ≤4 concurrent cold generations, cache hits bypass the permit); the webview's
  own image cache manages eviction. `thumbCache`, the pump machinery, and the
  drawer's ~27MB of `src` strings are deleted; imgs are plain
  `loading="lazy"` URLs.
- **[fixed] Ledger I/O amplification** — every pick/reject parsed and
  pretty-rewrote the whole JSON ledger. The SQLite catalog landed: a flag is
  one UPSERT into WAL (readers never block the writer), the scan ticker's
  decoration data is prefetched once per scan instead of re-parsed per tick,
  and the XMP sidecar writer is a separate 2 s debounce thread (`SidecarWriter` in the catalog crate, `writer.rs`, #103; the app wakes it from the bus).
- **[fixed] Transient decode peak** — the half-res f32 buffer chained into an
  f16 buffer (~225MB per open); the GPU demosaic uploads the Bayer plane
  directly and writes f16 on the GPU, so neither CPU buffer exists anymore.
- **[accepted] Cold-thumb bursts** — first browse of a new collection decodes
  embedded previews in parallel (~40–200MB transient); steady-state is a file
  read.

Verification lives in the log: grouping/sharpness `START`/`DONE` lines with
ms/frame, `open_image` / `gpu demosaic` / `set_flag` over-budget WARNs. During a
background scan, the foreground budgets should not fire; if they do, that's the
signal to escalate the isolation (smaller pool or OS priority).
