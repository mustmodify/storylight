# Work scheduling: what decides who goes first, and a simpler structure

**Status:** draft for the Tech Lead, 2026-11-21, from the fresh-eyes review session. Code read at main `93a194c1`;
nothing was built or run. Three helper agents made the site lists; I checked the lines the argument rests on
myself (named in §9) and the rest is second-hand. Log figures are from JW's own logs of 11-15, 11-21 and 12-11 as a
shell sees them. Names of new terms here are proposals: naming is JW's.

Builds on, and does not replace: `docs/async.md`, `docs/design/task-system.md` (§7 and decisions 7, 15, 25),
`docs/design/per-photo-scheduling.md`.

---

## 1. The short answer

JW asked three things.

**"Is this kind of thing ALWAYS async and slower, when it might be needed to draw a screen?"** Yes, in most of the
code, and his logs show the cost. A job's class (action or chore) is written into the job when it is coded, by its
kind. The one place that ranks by the situation is the per-photo work queue, and even there the health gate lets
only two of five lanes through. Two measured cases from his own days are in §2: a collection he had just opened
whose stacks took 22 s for 13 photos because its grouping was held as a chore, and thumbnails he was standing still
in front of that took 26 s.

**"Should there be one or two names and places for any transform, data change, action or chore, called like
`call_transformation(name, params, priority)`?"** Two, and both already exist in part:

- **A command** is a change someone asks for (flag, rename, develop keys). One registry, one lane, in order, with
  undo (`commands/mod.rs`, CODING §6c). It needs order, not priority. It is done; leave it alone.
- **Work** is a computation (decode, fingerprint, measure, render, read camera data). This is what today starts in
  six different ways (§3) and is the thing to consolidate.

So one door for work: yes. A `priority` argument: no. The caller says **what the work is about** (this photo, this
stack, this collection, nothing) and **why it was asked for** (someone awaits the answer; it fills a place on a
screen; it gets the next step ready; upkeep). One function turns that, plus what is on screen right now, into a
place in line, and moves the work up or down while it waits. A number passed by the caller would be wrong the
moment he scrolls, and every caller thinks its own work matters.

**"Am I overthinking?"** No on the diagnosis: it is measured. The design he is reaching for is the one the best
part of the code already has (the work queue: an opened stack scored in 3.8 s against 10.6 s in file order,
`docs/async.md`). Only one of six mechanisms works that way. He would be overthinking only if this became one
universal call for everything, changes and the GPU thread included.

The Tech Lead's first take holds against the code on all three points (one door and one name; priority derived and
re-ranked, not passed; data changes are a separate axis). Two notes on it are in §5.

---

## 2. What it costs today, from JW's logs

**Case A, 2026-11-21 10:22:37.** He opens a 13-photo collection that has no stored stacks. The machine is at red
(processor score 0.0, other programs busy). The collection's camera-data pass starts and is paused in the same
millisecond (`health.pause.start kind=exif`, 24.4 s). Its grouping scan (`class=chore kind=stacking`) is paused at
18:52:10 for 12.6 s. Stacks first show after **10.9 s**; "collection ready" after **22.3 s**; the scan reports 1,706
ms a frame against a 40 ms budget. Nothing else on that screen could be done meanwhile: the scan is the screen.

**Case B, 2026-11-21 12:05:01.** He opens a 67-photo collection. Its scan is paused at red from 13:16:23 for 16.5 s.
At 13:16:37 he opens a different collection. The first one's stacks are confirmed at 13:16:40, 19.0 s after he
asked and three seconds after he left.

**Case C, 2026-11-21 09:42 to 10:39.** Thumbnails as the page measured them: a window of 51 tiles with a median wait
of 22.6 s and a worst of 27.9 s while scrolling, then at 10:39:10, **standing still**, 59 tiles with the slowest
tenth at 26.3 s. Over the day: 20,279 tiles served, of which 2,031 (10%) were in windows whose slowest tenth took
over a second. The backend's own lines: 1,054 decoded thumbnails over 1 s and 825 over 3 s. Thumbnail misses queue
first-come-first-served for four permits that are shared with background tile rendering (§3, D); a tile he scrolled
past is served before the one he is looking at, and a request cannot be moved up or dropped.

**How often the gate is shut.** Red samples: 13% of 11-15 (2,243 of 17,219), 18% of 11-21, 44% of the short 12-11
log. Paused that day, by kind: stats 331 times (1,756 s, mostly collections he was not looking at, which is the
gate working as meant), grouping 27 times (178 s), sharpness 12 (62 s), camera data 4 (98 s).

**What the logs cannot say.** A pause line does not record whether the paused work was for something on screen.
Cases A and B are established by reading the lines around them. Two other slow openings (11.6 s and 8.0 s) happened
at green and have another cause. Step 0 of §6 adds the missing line.

---

## 3. What exists: six ways work is ordered

All six answer the same question, who goes first and who waits, separately.

| | Mechanism | Where | Decides by | Re-ranks while waiting | Health gate |
|---|---|---|---|---|---|
| A | Task class | `tasks.rs` `Class::Action` / `Chore` in each `Spec`; `throttle_for_job`, `throttle_for_item` (always Chore) | the job's kind, fixed in code | no | chore: waits at red with no limit, 200 ms trickle at orange; action: never held, `pace()` for import |
| B | Work queue lanes | `crates/library/src/work.rs`, app `work.rs` `rank` | what is on screen (`attention/set`): Action, Open, Visible, Collection, Background | yes (`reprioritise`) | at red only Action and Open run (`work.rs:80-84`); above Open trickles at orange (`:902`) |
| C | Develop decode list | `decodes.rs` `wanted_order`, `around` | distance from the current photo; far entries below normal | yes, with cancel | worker count 1 to 3 from the processor score |
| D | Decode permit | `tasks::acquire(GpuDecode)`, 4 permits: thumbnail misses, `rendered://`, the render fill | arrival order | no | none |
| E | Render fill | `fill.rs`, one thread | `work::render_rank` (shares B's rank), urgent after an edit | yes | its own: holds on the processor band at red, and while Develop is up |
| F | OS thread priority and fixed sleeps | about 45 thread starts outside tests | whoever wrote the thread: lowest, below normal, background mode, or nothing; sleeps of 20 s, 45 s, 90 s | no | mostly none |

Also separate: the camera-data queue's own order (`exif_queue.rs`: the open collection first, others paused), the
Winnow preview decodes' own four permits (`previews.rs:30`), and the render thread, which is its own good small
scheduler for the GPU viewport (one batch, the last `Params` wins, a histogram waits for an empty queue).

B, C and E listen to the same `attention/set` message through three separate subscriptions (`work.rs:64`,
`decodes.rs:859`, the fill through `FOCUS`).

Pools, each sized about half the machine from the same formula (`cores/2 - 1`; 5 on JW's 12 logical cores):
`sl-work` (lowest priority), `sl-index` (below normal), `sl-decode` (lowest), `sl-chore` (lowest plus background
mode; no app caller found), plus one `sl-raw-check`, four `sl-decode-N` for Develop, four model threads per face
session, and rayon's global pool at one thread per core for demosaic, HDR and matting, which nothing can pace or
pause once started. Nothing limits their sum.

---

## 4. Inventory

Class column, by the definitions proposed to JW: **act** (asked for and waited on), **ready** (the likely next step
will need it), **show** (not in the proposed list: fills a place on a screen; nobody clicked for it, but it is
being looked at), **pres** (presentation), **chore**, **svc** (a service that lives as long as the app and
schedules or carries work; `task-system.md` §2), **load** (launch). Where the code's label differs from what the
work is, the cell says so.

### 4.1 Launch

| Where | Work | Started as | Held or ordered by | Competes for | Class |
|---|---|---|---|---|---|
| `main.rs:2757` | startup worker: catalog open, services | named thread | nothing; the page's gate waits on it | system disk, CPU | load |
| `render.rs:308`, `:352` | GPU viewport build, then the render thread | named thread | below normal while the splash is up | GPU, CPU (shader compile) | ready at launch, then act |
| `pipeline/lib.rs:1977` | histogram shader compile | named thread per viewport | nothing; normal priority | CPU | ready |
| `pipeline/dcp.rs:648` | camera-profile index | named thread | below normal | disk, CPU | ready (`list_profiles` waits on it) |
| `main.rs:2891` | lens database warm-up | named thread | below normal; not held by the splash | disk, CPU | ready |
| `main.rs:2672`, `launch_sweeps.rs:62` | three cache sweeps | task, Chore, Io, on a lowest-priority background thread | splash, health | system disk | chore (cleanup) |
| `main.rs:2812` | catalog whole-file check | named thread | fixed 20 s sleep, below normal; no splash or health gate | system disk | chore |
| `main.rs:2825` | catalog backup if a day old | unnamed thread | fixed 45 s sleep only | system disk | chore |
| `main.rs:2885` | traces prune | named thread | nothing | system disk | chore (cleanup) |
| `resume.rs:224` | re-queue recent collections' fill and stats | named thread | fixed 20 s sleep, then below normal; its plan reads the catalog and folders before any gate | catalog, photo disk | chore |
| `exif_queue.rs:162` | list collections lacking camera data, resume that pass | unnamed thread | splash only; no health gate before the pass | catalog, photo disk (M:) | chore |
| `commands/mod.rs:1158`, `tag_index.rs:90` | tag index at launch | task, Chore, Io | splash, health | catalog | chore |
| `splash.rs:103`, `:122`, `work.rs:56` | splash timers and lift | three named threads | sleep | nothing | pres |

### 4.2 Services, for the life of the app

| Where | Work | Priority | Class |
|---|---|---|---|
| `bus/lib.rs:463` | message dispatch, one thread, callbacks one at a time | normal | svc |
| `bus/lib.rs:589`, `commands/mod.rs:1160`, `:1171`, `ui_writes.rs:60`, `stacking.rs:197` | request lanes: one thread per lane; every command but `stack.reset` shares one | normal | svc carrying act |
| `health.rs:56` | health sample every 1.5 s; drives every gate | normal | svc |
| `bus_bridge.rs:220` | backend messages to the page, at most one emit per 16 ms | normal | svc |
| `applog.rs:82`, `timing.rs:423`, `:448` | log writer, timing collector, timing purge | normal | svc |
| `catalog/lib.rs:1762` | WAL checkpoint | normal | svc |
| `catalog/writer.rs:176` | sidecar writer (2 s debounce, 30 s backstop); writes next to the photos | normal, unnamed | svc doing chore work on the photo disk |
| `pause.rs:67` | pause-lease watchdog, 1 s loop | normal | svc |
| `photo_delete.rs:291` | held-file purger, now and every 60 s | normal, no gate | chore (cleanup) |
| `rollup.rs:321` | event-log rollup, 90 s after launch then every 6 h | below normal | chore (cleanup) |
| `mcp.rs:3921`, `:4043` | MCP pipe; one thread per connection and per tool call; heavy tools one at a time | normal; registered as Action, no health gate | act for an assistant (§7, item 8) |
| `tasks.rs:98` | trailing `tasks://changed` emit | normal | svc |
| `export.rs:106`, `:180` | idle reapers for parked GPU engines | normal | svc |

### 4.3 Per-photo and per-collection work

| Where | Work | Started as | Held or ordered by | Competes for | Code says | It is |
|---|---|---|---|---|---|---|
| `library_cmds.rs:920-1098`, `work.rs:944` | grouping scan: one fingerprint job per file | work queue, base lane Collection | lanes; held at red unless the photo is in the open stack | CPU, photo disk | chore | **show** when it is the open collection with no stacks (cases A, B); chore otherwise |
| `library_cmds.rs:1009` | scan ticker: progress every 80 ms, partial stacks every 1.2 s | unnamed thread | pause message | CPU | - | show |
| `library_cmds.rs:2162-2240` | camera-data pass | task, Chore, IndexCpu, on `sl-index` | health once at start; own queue order | photo disk | chore | **show** for the open collection (dates, stack order); chore otherwise |
| `library_cmds.rs:2008`, `work.rs:355` | quality (sharpness, faces) | work queue, lane from `rank` | lanes; Visible held at red, trickled at orange | CPU, photo disk | chore | show for stacks on screen (covers, trophies); chore otherwise |
| `library_cmds.rs:2269`, `work.rs:492` | image stats, embeddings | work queue | same | CPU, photo disk, catalog writes | chore | chore (the queue is right here) |
| `ingest_cmds.rs:583`, `work.rs:623` | post-import analysis | work queue, Background | lanes | CPU, disk | chore | chore |
| `library_cmds.rs:2042`, `work.rs:865` | raw check for blown highlights | task Chore plus one queue job per raw | health, lanes | CPU, photo disk | chore | chore; act when the Analysis view asks (the queue has an Action lane for that) |
| `library_cmds.rs:2129` | clip count from planes Develop decoded | named thread, below normal | channel of one; drops when full | CPU, memory | - | chore |
| `main.rs:2551` | thumbnail miss: decode the embedded preview | 4 shared permits, tokio blocking | arrival order; no health gate | photo disk, CPU | - | **show** (case C); chore when the tile has left the screen, which the code cannot tell |
| `main.rs:2434`, `:2457` | `rendered://` picture | same 4 permits | arrival order | GPU, CPU, photo disk | - | show |
| `fill.rs:148` | render fill: Storylight's own picture for each tile | one thread, below normal | its own hold; rank shared with the queue; same 4 permits | GPU, CPU, cache disk | chore | show for tiles on screen; chore otherwise (its rank knows; its gate is its own) |
| `main.rs:2411` | `preview://` crop | tokio blocking | nothing | photo disk, CPU | - | show |
| `previews.rs:220` | Winnow page decodes | async tasks, own 4 permits | page moved on; memory budget | photo disk, CPU, memory | - | show and ready |
| `decodes.rs:719`, `main.rs:799` | Develop decode of the photo, and decode-ahead of neighbours | own pool of 4 | list rank, cancel, below normal for far entries, memory budget | CPU, photo disk, memory | - | act for the current photo; ready for neighbours. The model of doing "ready" well. |
| `cache_keys.rs:31` | content keys | task, Chore, Io, per-file gate, 4 ms a file | health | photo disk | chore | chore |
| `tag_index.rs:70`, `:115` | tag lines after a pass or a tag change | unnamed threads | **nothing** | catalog writer | - | chore with no gate |
| `library_cmds.rs:2368` | folder walk for new collections | task, Chore, Io | health once | photo disks | chore | chore; show if he is watching the list fill |
| `commands/sync.rs:121`, `overflow.rs:151` | Synchronize folders; read Overflow folders | task, Chore, Io | health | photo disks | chore | he pressed a button and a task shows: closer to act |
| `commands/hdr.rs:196-200` | HDR preview picture | task, **Chore**, IndexCpu | splash, health | CPU, photo disk | chore | **show**: the HDR screen opens on it |
| `commands/hdr.rs:158`, `:472`, `:689`, `hdr_mosaic.rs:91`, `auto.rs:433`, `backdrop.rs:101`, `look_match.rs:129`, `mask.rs:86`, `:209`, `vibe.rs:636`, `models.rs:104`, `export.rs:1163`, `commands/mod.rs:92` | merges, masks, auto, vibes, look match, export, model download, stack reset | task, Action | nothing; no permit for the GPU ones | GPU or CPU | action | act |
| `main.rs:1763`, `clipboard.rs:136` | look previews; copy to clipboard | tokio blocking | nothing; GPU with no permit | GPU | - | show; act |
| `ingest_cmds.rs:585-659`, `ingest/lib.rs:1761` | import copy | task, Action; 1 to 3 copy threads by the destination's seek penalty | `pace()` | card, photo disk | action | act (as JW ruled) |
| `ingest_cmds.rs:920-958` | verify the copies | task, Chore, Io, lowest priority, per-file gate | health | photo disk | chore | chore, unless he is waiting to clear the card (§7, item 1) |
| `ingest_cmds.rs:803-835` | Auto colour over imported photos | task, Chore, GpuDecode, per-item gate | health | GPU, CPU | chore | chore |
| `main.rs` 553, 565, 610, 776, 904, 1596, 1802; `library_cmds.rs` 840, 1725, 1966, 2288, 2313, 3214; `ingest_cmds.rs` 48, 165, 203, 224, 245; `fill.rs` 246, 261 | command bodies the page awaits: catalog and file reads, Home's data, folder counts, card scan | `tasks::blocking` or tokio blocking | nothing | catalog, photo disk | - | act |
| `library_cmds.rs:1321`, `:1382`, `:1511`, `ingest_cmds.rs:1120`, `timing.rs:494-550` | brackets, search, words search, card delete check, dev panel | task, Action | nothing | catalog, disk | action | act |
| 56 `#[tauri::command(async)]` plain functions (21 in `main.rs`, 27 in `library_cmds.rs`, 8 in `ingest_cmds.rs`) | some do real reads (`library_open`, `library_seed_sidecars`, `winnow_points`, `crop_hints`) | on the async workers | nothing | catalog, photo disk | - | act |
| `library/describe.rs:99` | image embedding | the embedding pass | one thread with the window in front, **a thread per core with it behind** | CPU | chore | chore (§7, item 5) |
| `library/subjects.rs:781`, `ai_mask.rs:433`, `:503` | face and person models (CPU, 4 threads, lowest); region mask model (GPU by default); subject mask (CPU) | lent sessions | an action goes ahead of waiting chores (`subjects.rs:827`) | CPU; GPU for the region model | - | by caller |
| `pipeline` rcd, hdr, hdr_regions, auto_texture, dngpack; `vision/matting.rs`; `ingest/lib.rs:428` | parallel loops inside a decode, merge, mask or card scan | rayon global pool | nothing can pace or pause them | every core | - | by caller |

Counts: about 45 thread starts outside tests (about 35 in the app, about 10 in the crates), about 37 `tasks`
job call sites in 13 files, 4 sites on the shared decode permit, 5 work-queue pass kinds, 3 attention subscribers.

---

## 5. Where the kind decides instead of the situation

Eight places where work the code treats as a chore, or does not rank at all, fills something he is looking at:

1. The grouping scan of the open collection when it has nothing to show yet. Held at red. Measured: cases A and B.
2. The camera-data pass of the open collection. Held at red once at its start. Measured pauses of 24 s and 37 s.
3. Quality for the stacks on screen (lane Visible). Held at red, 200 ms a job at orange. Sharpness paused 62 s on 11-15.
4. Thumbnail misses for tiles on screen. Not held, but not ranked either: arrival order, four permits shared with the fill. Measured: case C.
5. The `rendered://` picture and the render fill for tiles on screen. The fill's rank knows the screen; its gate is its own and reads the processor band although its work is on the GPU.
6. The HDR preview. A Chore in its `Spec`; the HDR screen opens on it.
7. Synchronize folders, read Overflow folders, the folder walk. He pressed a button; they wait at red as chores.
8. Verifying an import's copies, when he is waiting to clear the card.

And the reverse, four places where work nobody is waiting on has no gate at all: the tag-line threads, the
camera-data seed's first reads, the backup at 45 s and the catalog check at 20 s (fixed sleeps, whatever the
machine is doing), and the image embedding, which takes every core when his window goes behind another program.

The pattern in both lists is the same: the answer was written down once, per kind of work, and the situation
cannot change it.

Two notes on the Tech Lead's take:

- "The WorkQueue's lanes already do this for per-photo work": true for the order, not for the gates. The gate at
  red is drawn at lane Open, so "on screen" (Visible) and "the open collection" are held like any chore. Moving
  that line is the cheapest fix in this document (§6, step 1).
- "Data changes are a separate axis": confirmed, and it has one weak point of its own. Every command but
  `stack.reset` shares one thread, so a long one holds the rest (`commands/mod.rs:1143-1148`), and
  `new_collection_request` appears to wait for a turn inside that lane (`library_cmds.rs:2413`, not traced to the
  end).

---

## 6. Proposal

### 6.1 The structure, in plain words

Keep two doors. **Commands** for changes, as now. **Work** for computations, where every piece of work declares
two things and never a priority:

- **About**: a photo, a stack, a collection, or nothing.
- **Why**: one of four.
  - *reply*: someone asked and awaits the answer (an action);
  - *show*: it fills a place on a screen (a tile's picture, a stack's cover, a collection's stacks);
  - *ready*: the likely next step will need it (the next photo's decode, Develop's set-up);
  - *keep*: upkeep nobody is waiting for (indexing, sweeps, backups).

One function, in one file, turns that into a **place in line**, from what is on screen now:

| Place in line | Who is in it | JW's order |
|---|---|---|
| 1. Now | *reply*; and *show* for the photo in front | current image |
| 2. On screen | *show* whose subject is visible: the open stack, visible tiles, the open collection when it has nothing to show yet | current stack |
| 3. Next | *ready* for what is adjacent | |
| 4. This collection | *show* and *keep* for the rest of the open collection | collection |
| 5. Elsewhere | other collections | other collections |
| 6. Upkeep | *keep* with no subject: sweeps, prunes, backups, rollups | cleanup |

It is today's `Lane` with two additions (Next, Upkeep) and one change of meaning: a place in line follows from why
the work is wanted and whether its subject is on screen, never from its kind. The same scan is in place 2 for the
collection in front of him and place 5 for one he left; the queue already moves it when he navigates.

**The gates read the place in line, not the kind:**

| Situation | Places 1 and 2 | Place 3 | Places 4 to 6 |
|---|---|---|---|
| Splash up | run, at lowered priority (load work) | run, at lowered priority, not waited for | wait |
| Machine fine | run | run | run |
| Orange | run | trickle | trickle |
| Red (other programs busy) | run, **paced**: one at a time with a pause, "its speed, not its turn" | wait | wait |
| Disk nearly full | run if they write nothing | wait | wait |

Presentation (the splash's animation) is not work and is not in the line; it follows JW's 12-11 rule
(time gives first, then the animation below a further threshold).

**One scheduler or two?** One ranking, several queues. The queues stay per resource because the resources have
different sizes: about five workers for processor-and-disk work, one render thread for the viewport, one writer for
the catalog, and a spinning disk that wants one reader. That is `task-system.md` decision 7 and I found nothing
against it. What is single is the function that says who is first, and the table of gates.

- **Processor and disk:** the work queue, as built. It gains the misses of D (thumbnails) through a ranked permit
  (below), the camera-data pass (`Want.exif` already exists in the library and nothing sets it), and the fill's
  gate.
- **Picture permits:** `tasks::acquire` takes the place in line and serves the best waiter first, and a waiter whose
  tile has left the screen moves back or is dropped. A permit, not a job, because thumbnail requests are too
  frequent for the registry (`per-photo-scheduling.md` §3.8 decided that and it still holds). The permit is named
  `GpuDecode` but a thumbnail miss is a preview decode on the processor and the photo disk; split it into a decode
  permit and a small GPU permit for the fill, `rendered://`, export, clipboard, look previews and the region mask
  model, which today reach the GPU with no coordination at all.
- **GPU viewport:** the render thread stays as it is. It is already a correct small scheduler.
- **Develop decodes:** keep the pool (it has cancellation and a memory budget the queue lacks); take its order from
  the same function.
- **Everything else that starts a thread:** one helper and one table. Each service or timer is a row: its name, why
  it exists, its OS priority, whether it waits for the splash, whether it stops at red. The 20 s, 45 s and 90 s
  sleeps become "after the splash, when the machine is not red".

### 6.2 Steps, each landing alone

| Step | What | Sites | Reversible by | What JW would notice |
|---|---|---|---|---|
| 0 | Measure only: when work is held or queued while its subject is on screen, log one line (kind, place, reason, ms). Log a thumbnail's wait apart from its decode, and whether its tile was still on screen when served. | 3 or 4 | deleting the lines | nothing; his next days count cases A, B and C |
| 1 | Move the gate's line: at red the queue serves through "On screen", paced, and the open collection's scan and camera data rank "On screen" while it has no stacks to show. | `work.rs` `apply_band`, `rank`, the orange skip; `exif_pass`'s gate | one constant | a collection opened on a busy machine fills in seconds, slowly, not after the red spell |
| 2 | One rank function for the queue, the fill and the Develop decode list; one attention subscription. | 3 subscribers | per mechanism | nothing by itself; it makes 3 and 4 small |
| 3 | Ranked permit for thumbnails, `rendered://` and the fill; split decode from GPU. | 4 permit sites, `previews.rs` | the old semaphore behind a switch | tiles in front of him come first; case C |
| 4 | `Spec` declares why and about; class is derived. `throttle_for_item` takes the place in line. HDR preview, Synchronize, Overflow, verify get their real reasons. | about 37 call sites in 13 files, mostly one line each | per call site | HDR preview no longer waits at red |
| 5 | The thread table and helper; fixed sleeps become conditions; the tag-line threads and the embedding's thread count come under the gates. | about 45 thread starts | per thread | his other programs stay quick when Storylight is behind them |

Steps 0 and 1 are small and I would do them first; 1 is the whole of cases A and B. Steps 2 to 5 are the
consolidation, and by the rule already written for the scheduler work (#45, #46: it waits until measurements show
the need) step 0's numbers should decide how far to go.

### 6.3 What is gained

- One place to read, and to change, who goes first. Today a rule like "nothing but load work during the splash"
  needed edits in five files and a source-text test to pin them.
- The situations JW names (current image, stack, collection, others, cleanup) become the code's own words.
- A new kind of work cannot be born as "always a chore": it has to say why it is wanted.
- The Tasks panel can say why something waits ("behind what is on screen", "machine busy") from one source.

### 6.4 What it costs and what could go wrong

- **More work at red.** Step 1 runs on-screen work on a machine other programs are loading. That is principle 1
  over principle 2, paced as principle 3 says, but it is a real change to "no chores at red, ever" (JW 2026-08-23)
  and needs his word (§8). Pacing is one job at a time with a pause; the cost is bounded and measurable.
- **Migration risk** is in steps 3 and 4. Step 3 changes the hottest path in the app (every tile). A ranked permit
  that is wrong starves tiles where arrival order never does; it needs its own bench and the old path kept behind a
  switch for one build. Step 4 touches 37 sites; the mistakes there are misdeclared reasons, which is the present
  disease in a new place, so each site's reason should be reviewed by someone who did not write it.
- **Tests that grep source text** (the splash's, the startup's) will break on every step. Replace them with
  behaviour tests on the rank function and the gate table, which are pure and easy to test.
- **Inversion.** A low-place job holding a photo's claim while a Now job wants the same photo. The queue merges
  wants per photo and has a note on this (#270); the ranked permit needs the same care.
- **What a scheduler cannot do.** Once a decode or merge is inside a rayon loop on the global pool it takes every
  core until it ends. Order of starting is all this controls; pacing inside those loops is separate work.
- **Too many workers.** The pools sum to more threads than cores. One ranking does not fix that; a single budget of
  running work per resource would, and belongs with step 5.
- **The spinning disk.** Nothing knows that five workers are reading M: at once (import does: one copy thread on a
  disk with a seek penalty). "Which drive" as part of the resource is a natural later step and I would not do it
  before step 0 shows disk waits.
- **Upkeep starved for ever** on a machine that is always busy. Today's 15-minute banner covers chores; it should
  cover place 6 too.

---

## 7. Conflicts with JW's words

1. **Import and the chore gate** ("If I ask for an import, it's user-initiated. Better do it slowly but not as a
   chore", DECISIONS 2026-08-23). Mostly not a conflict, and a correction to what I first reported: the copy is an
   Action paced by `pace()` (`ingest_cmds.rs:585-659`). The two chore gates are the follow-ups: Auto colour over the
   imported photos (`:822`) and the verify of the copies (`:943`). Verify is the open one: if he waits for it before
   clearing the card, it is his action.
2. **"The splash is NOT a chore"** (12-11). `ui/loading.js` lines 4 and 429 still say it is, on main; so does todo
   #136's text. The stand-down they justify is question 203.
3. **"The splash is not a time to run chores"** (12-11). Not held by the splash: the lens warm-up, the profile
   index, the traces prune, the purger's first pass, the health sampler. The catalog check (20 s) and the backup
   (45 s) are on fixed sleeps that happen to outlast a normal splash but not a 14 s one by much. `resume` likewise
   (20 s).
4. **"A heavy action gives up its speed, not its turn"** (principle 3). Cases A and B: work for the screen in front
   of him lost its turn for 12 to 24 s. Whether opening a collection makes its scan "his action" is the question
   under JW's hypothesis; `docs/async.md` says no ("the scan is a by-product"), dated 2026-08-09.
5. **"Storylight does not use up the machine"** (principle 2). The image embedding uses one thread with his window
   in front and a thread per core with it behind (`describe.rs:99`), which is when he is using another program.
   The health gate may then stop it at red; it should not get there. The pools' sum (§3) is the same point.
6. **"No chores at red, ever"** (2026-08-23) against **1a, never a blank state**, and against step 1 here. A visible
   loading state satisfies 1a's letter in cases A and B. Twenty seconds of it for 13 photos is the cost.
7. **JW's chore order** (current image, current stack, collection, other collections, cleanup). The work queue has
   the first four. The camera-data queue, the fill, the decode list and the permit each have their own order;
   cleanup has no place in any of them.
8. **Assistants.** An MCP tool call is registered as an Action with no health gate (`mcp.rs:4030`). AGENTS §2 asks
   sessions not to work through his app while he is using it; the code ranks an assistant's call with his own.
   Whether an assistant's request is "reply" or one place lower is his call.

---

## 8. Questions this raises for JW

For the Tech Lead to ask, one at a time, in this order.

1. When he opens a collection that has nothing to show yet, is the work that fills it his action (it runs even on
   a busy machine, slowly) or still a chore (it waits)? Recommendation: his action while he is looking at it. This
   is step 1 and it revises "no chores at red" for work on screen only.
2. Do the two new words (*show* and *ready*, or better names) join action and chore? Recommendation: yes; six of the
   eight cases in §5 are *show*.
3. Is an assistant's request as urgent as his own? Recommendation: one place behind.
4. Is the verify after an import something he waits on? Recommendation: ask him how he uses it.

---

## 9. What was and was not checked

Read by me: `splash.rs`, `render.rs` (start and replies), `tasks.rs` (class, throttle, permits, entry points),
app `work.rs:48-84` and `:960-968`, `library/work.rs` `set_limit` and `take_first`, the thumbnail path in
`main.rs`, `commands/hdr.rs:184-203`, `ingest_cmds.rs:815-824`, `describe.rs:88-101`, `commands/mod.rs` head, the
startup worker, and the log lines quoted in §2.

Taken from the helpers' reports and not re-read: most rows of §4.2 and §4.3, the pool sizes and priorities in the
library crate, `decodes.rs`, `fill.rs`, `exif_queue.rs`, `resume.rs`, the bus lanes. Items they marked as inferred:
that `chore_pool` has no app caller; that `new_collection_request` blocks on the commands lane; that rayon's global
pool is never lowered.

Not done: no build, no run, no measurement of my own. Whether `rendered::render` in the fill uses the export
engine's GPU device or the viewport's was not traced. The 56 plain `command(async)` functions were listed, not
read. `crates/mcp-proxy` was left out. Logs before 11-15 were not read.

---

## 10. Step 0 numbers: what background work costs on JW's machine (#974)

Measured, not changed: nothing in the app was touched. The source is JW's own structured event files
(`events-2026-11-15`, `-10`, `-11`: 13 launches, 53.7 hours of samples, 22,509 health samples), read by a script that
joins each `task.start`/`task.end` with the `health.sample` lines inside its run and with the UI events around it. No
exe was launched. Collection names are not in this section.

**How to read the columns.** *Wall* is the sum of the kind's `task.end` durations: it includes time spent held by the
health gate, so it is how long the work was *open*, not how long it ran. *Held* is the `health.pause` count and
seconds for that kind. *Band* is the share of the health samples taken during its runs that were red / orange. *CPU
headroom* is the mean CPU score of those samples on the monitor's own 0 to 4 scale (4 = idle machine, 0 = nothing
left); over every sample of the three days it is 2.3. *Near him* is the share of the kind's wall time in runs that
started or ended within 30 s after a UI open, draw or preview event (the app's `ui.open.*`, `ui.photo.*`,
`ui.draw.*`, `develop.photo.*`): a coarse "he was doing something in the app", not "this work was for what he was
looking at" (the log cannot say that, see below).

| Kind | Class today | Runs | Wall | Typical run (median / slowest tenth) | Items | Band red / orange | CPU headroom | Held | Near him |
|---|---|---|---|---|---|---|---|---|---|
| stats | chore | 5,751 | 5,127 s | 18 ms / 1.1 s | 409,216 | 51% / 25% | 0.9 | 637 times, 3,340 s | 28% |
| rawcheck | chore | 22 | 2,075 s | 90 ms / 56 s | - | 59% / 31% | 0.6 | none | 100% |
| render (the fill) | chore | 4 | 1,257 s | 18 s / 20 min | 313 | 63% / 28% | 0.5 | none | 100% |
| search | action | 64 | 1,129 s | 4.9 s / 63 s | - | 96% / 1% | 0.1 | none | 97% |
| exif | chore | 52 | 302 s | 1.0 s / 24 s | 5,650 | 53% / 17% | 0.9 | 10 times, 169 s | 91% |
| stacking | chore | 10 | 272 s | 0.9 s / 223 s | 4,591 | 70% / 21% | 0.5 | 28 times, 194 s | 16% |
| rendered-sweep | chore | 12 | 138 s | 11 s / 25 s | 12 | 31% / 15% | 1.8 | none | 0% |
| thumb-sweep | chore | 10 | 133 s | 14 s / 33 s | 10 | 32% / 14% | 1.9 | none | 8% |
| sharpness | chore | 25 | 126 s | 1.7 s / 16 s | 13,659 | 58% / 21% | 0.7 | 14 times, 75 s | 90% |
| record-sweep | chore | 9 | 124 s | 14 s / 34 s | 9 | 29% / 13% | 2.0 | none | 0% |
| mcp | action | 40 | 88 s | 0.3 s / 11 s | 83 | 14% / 8% | 2.1 | none | 13% |
| cache-keys | chore | 11 | 49 s | 3.6 s / 10 s | 2,812 | 57% / 20% | 0.8 | none | 100% |
| auto | action | 3 | 9 s | 2.3 s / 4.6 s | 6 | 0% / 0% | 3.0 | none | 51% |

Kinds under five seconds of wall in the three days are left out. For scale: the machine was red in 20% of all samples,
orange in 10%, yellow in 16%, green or teal in 55%.

**What the table says about the lanes (Open, Visible, Collection, Background; cleanup lowest in Background).**

1. **The gate holds the stats pass for most of its life.** Stats is held 637 times for 3,340 s, 65% of its 5,127 s of
   wall time, and its runs sit in red or orange samples 76% of the time. It is the bulk of Background work by count
   (409,216 items), so under the ruled mapping it is the kind that should wait; the cost to him is only that results
   for photos he is looking at arrive late. 28% of its wall time is near him, the lowest of the busy kinds.
2. **Camera data (exif), grouping (stacking) and sharpness are where the lane choice shows.** Their runs are held 56%,
   71% and 60% of their wall time (169 of 302 s, 194 of 272 s, 75 of 126 s) and sit mostly in red samples. Exif and
   sharpness were near his activity in 91% and 90% of their wall time, stacking in 16%. Under the ruling, exif and
   sharpness for what is open belong in Visible or Open and would no longer be held at red; stacking for a collection
   he is not in belongs in Background and keeps waiting. The numbers agree with the cases in §2 (a 13-photo collection
   with its camera data held 24 s at red).
3. **Four kinds run only or mostly while he is working and are not gated at all:** search (actions, 97% near him, red
   in 96% of its samples), the fill (`render`), the raw check (100% near him) and the cache-key pass (100%). They have
   no `health.pause` lines (the fill has its own hold at red, §3 E, which does not log one) and their CPU headroom is 0.1 to 0.8, the lowest rows of the table: they are what the machine is
   busy with when he is using the app. Whether they should be in Visible or Background depends on whether their subject
   is on screen, which the log does not say.
4. **The sweeps (thumb, rendered, record) are cheap and quiet:** about 14 s a run, headroom 1.8 to 2.0, none held, almost
   none near him (0 to 8%). They are the cleanup the ruling puts lowest; nothing here argues for moving them.
5. **Upkeep that does not show here.** The catalog backup logs "taken on exit" / "none needed" with no duration, and its
   whole-file check is logged at 1.2 to 4.1 s (three times in three days). No export ran in these three days, and no
   import follow-up (the log only shows him opening the import screen). Develop's set-up is 6.4 to 6.9 s at the two
   launches that logged it (#969 is cutting it). These could not be measured from the logs.

**Gaps the logs cannot close (what a step-0 measuring line would add).**

- The health monitor's `vram_pressure` and `disk_free` scores (logged as `gpu` and `disk` until #975 renamed them) are 4.0 in 22,514 of 22,520 samples (GPU) and in all 22,520 (disk): the
  disk score cannot say "busy" at all, and the GPU score hardly ever does. CPU is the only signal that varies (41
  different values). Statements about disk waits, which the Tech Lead's plan wants, cannot be made from today's logs.
  Why (#975): `disk_free` is free space by design and `vram_pressure` is this process's share of its video-memory budget; neither is a
  load reading. The sample now also logs `disk_busy`, `disk_queue` and `gpu_busy` (Windows performance counters, readings only, no band
  change); a few days of those answer the question.
- A `health.pause` line does not say whether the paused work was for something on screen (the first gap named in §2).
  Step 0's own line (kind, place, reason, ms) is still the way to count "held while on screen"; this section only shows
  how much held time there is to count.
- "Near him" is a time window, not a subject. It over-counts (any UI event within 30 s) and cannot tell a thumbnail he
  is looking at from one he scrolled past.
- Three days, one machine, 13 launches, most of them short; the 12-09 day alone is 6.7 MB of log with its own flood
  (#945), so absolute counts for stats are inflated by passes re-queued at every launch (the key mismatch fixed in #953) and by that day's flood.
  The proportions (held share, band share) are more trustworthy than the counts.

---

## 11. The plan, as one project (Tech Lead with the Fresh Perspective Agent, 2026-11-21; OK from the Code Reviewer; the Fresh Perspective Agent's review 3568/3571 folded in)

**Where this differs from §6, this section wins.** §6.1's two doors and its four *why*s (reply, show, ready, keep)
are dropped; the names asked for them (240, 241, 208's second word) are no longer needed.

JW's direction, 12-11, verbatim:

- 239: "this seems like a hot mess.. Yes plan the fix, once we have names; Then get feedback from Fresh and Reviewer."
- On the earlier framing (store 215): "I am not sure I agree that "staying in line" has anything to do with "here's my
  number check back later." … I think you could be in line, not need to run in a specific order relative to your peers,
  and have a number that could be checked. Or many combinations." So order, a check-back number, a transaction, history
  and announcing are **separate properties**; a "command" and a "task" are two common bundles of them.
- "I think the scheduler should determine what is wanted based on the current UI state?"
- His nine points (board 3561): "1. consolidate the "commands and command-like-things happen in five or more places" …
  3. Consolidate every callable thing into the commands table-and-directory. Note whether it needs order etc if that's
  helpful. 4. Create a more effective scheduler. ("One function that decides who goes first.") 5. Scheduler should be
  able to start multiple channels to handle urgent tasks if the machine is in a good place. … 6. … Move stack scoring,
  tile rendering and Develop's decode list onto it. 7. Test to see how much 1000 of those things affects the system both
  when there's a build happening and when there is not. … Things that barely or don't affect performance when the
  machine is weak can run when the machine is red. Things that affect it barely can run slowly when red. … 8. Scheduler
  should group like operations when feasible (ie flags) (optional) 9. Thumbnails can DEFINITELY be parallelized …"
- "Once you have a consensus on a plan, you take the reins, make a plan, vet it with both perspective and code
  reviewer, and then you create todos."

### 11.1 The model in one sentence

**Work names its subject; the screen and the assistant door say who is waiting right now; the scheduler works out the
rest.**

A word on words (JW 12-11: "I'm not 100% sure I know what you mean by "being wanted""): this section does not use
"wanted". It says **how soon someone needs it**. Work never says it is on screen or how soon it is needed; the scheduler
compares its subject with the screen at every moment.

### 11.2 The facts, by who supplies them

Nothing else may affect a piece of work's place in line.

| Fact | Supplied by | When |
|---|---|---|
| What it reads and what it writes | the kind's row in the command table | written once per kind |
| Its result is a decision (yours, an agent's) or recomputable (a thumbnail, a score) | the kind's row | once per kind |
| It can be undone, or not (an export, a download, files written out cannot) | the kind's row | once per kind |
| Its subject, at **every level it has**: the photo, its stack, its collection (or nothing). JW 12-11: "I think a piece of work can have image, stack, collection, etc and those three things will really help to grab what's on the screen." The place function matches at whichever level the screen names | the call | per call |
| What JW is looking at, and **which requests he is visibly waiting on** | the page's attention report, extended | live |
| Which assistant calls are outstanding (dropped at the 30 s timeout or a closed connection) | the MCP server | live |
| How heavy the kind is, per resource (processor, graphics card, each disk): FREE, LIGHT or HEAVY | **measured** by the cost harness (#980), not stated by the author | per kind, re-measured |

**A visible wait** is a hole on the screen where that result goes: a spinner in place of content, the HDR screen open on
its preview. The Tasks panel and the health pill never create one (otherwise opening Tasks would put every background
task first). A ui-smoke check makes each screen with such a hole report it.

"Who asked" is **not** an input: the bus's origin says only page or back end (bus/lib.rs:208), and thumbnails and the
142 page functions carry none. Place 4 comes from the MCP server's outstanding calls instead.

One row per **kind** of callable thing, never a record per call: thumbnails are one row, not 20,000 a day. Not seven
switches per row either (JW 215): the behaviours below are derived from these facts.

### 11.3 The behaviours, derived

- **Place in line.** One function, in one file, pure: the subject's levels, against the live attention report and
  the assistant's outstanding calls, give a place:

  | Place | Who is in it |
  |---|---|
  | 1. Now | the photo in front; any request JW is visibly waiting on, whatever its subject (Synchronize pressed on Home is about collections elsewhere, and it is first) |
  | 2. On screen | subjects visible: the open stack, tiles in view, the open collection while it has nothing to show yet |
  | 3. Next | what the likely next step needs, worked out from what is open (the next photo's decode, Develop's set-up). **Bounded:** the decode list's plus-and-minus N and its memory budget, so "next" never grows into the whole collection |
  | 4. An assistant's waiting call | an outstanding MCP call, wherever its subject is. JW 212: "yes. Results should be reflected on the screen." Whatever an assistant's call changes that is on screen repaints there, as his own changes do |
  | 5. This collection | the rest of the open collection |
  | 6. Elsewhere | other collections, import follow-ups |
  | 7. Upkeep | no subject: sweeps, indexing, cleanup (cleanup lowest inside it) |

- **Live, not fixed at birth.** A change in the attention report re-ranks what is waiting. A wait JW walks away from
  drops by itself; when he comes back it rises. If a screen forgets to report a wait, the work keeps its subject's
  place.
- **Inheritance.** Work that ranked work is waiting on takes the better of the two places: an export waiting on a
  render, Auto waiting on a decode. The queue already does this for one photo's merged wants; it becomes the rule, so a
  low-ranked job never holds up a first-ranked one.
- **Gates.** Place, the kind's measured class and the health band decide run, paced or wait. Places 1 and 2 run in every
  band (JW 235); how they behave at red is decided from measurement, per JW 211: "you need to measure the effects and
  make a determination on that basis. Write up your notes and keep the testing harness since we'll need to re-measure
  things occasionally." The Tech Lead writes the determination, with the harness numbers behind it, into this section
  once #980 reports; until then, today's behaviour. Places 3 to 7: FREE runs at red, LIGHT runs paced at red, HEAVY waits at red
  (JW's point 7). The thresholds come from the harness numbers, not from a guess.

  **Every gate in one table.** The band is not the only gate. These stay, and move into the same table so one place
  answers "may this run now": the splash limit (work.rs:54, "the splash is not a time to run chores"); the nearly-full-disk
  hold (#382); JW's own pause of a collection; the graphics-card hold while Develop has input (one function,
  `develop_input::wait_for_quiet`; Trained denoise's strips use it: no strip within 500 ms of Develop input); and the health band.

  **Trained denoise (#933) is a kind like any other**, not a new gate: subject = the photo, recomputable, heavy on the
  graphics card. Its "none at red unless the photo is in front" is just places 1 and 2 at red. Until A3, #933 calls
  `wait_for_quiet` and work.rs's Open lane (via `render_rank`) directly; A3 moves both into this table (Tech Lead, 12-11, after the
  fresh-eyes review).

  **Per resource.** Today's band is in effect a processor band (§10: the graphics-card and disk scores never moved;
  #975's disk_busy and gpu_busy are readings only). A kind that is HEAVY on resource R waits when R is strained. Until
  graphics-card and disk bands exist, only processor-heavy kinds are gated correctly, and the plan says so wherever it
  matters: graphics work in place 5 at green could run while JW drags a slider. The fill's hold while Develop is up
  covers that case until a graphics band exists.
- **Tie-break by resource fit (JW 12-11, optional).** JW: "As a tie breaker, the scheduler may also consider "this
  command is heavy in disk, disk is in good health" downgrading memory-heavy earlier requests if memory is not in good
  health. Optional." Within one place, and only there, work whose heavy resource (from the harness's per-resource
  class) is healthy now goes ahead of earlier work whose heavy resource is strained (from the health sample's
  per-resource readings: processor, memory, graphics memory, disk busy, #975). It never moves work across places. It is
  part of the pure function in A1. It starts from what each task already declares today (`tasks::Spec.resource`: one of
  IndexCpu, GpuDecode, CatalogWrite, Io, written by hand, about 114 sites; commands declare none). The harness's measured
  per-resource classes replace those declarations kind by kind as they land, and add memory, which no declaration names.
  **A cap:** work passed over this way runs anyway after a bounded wait (a number set from the harness), or a steady
  stream of healthy-resource work would starve it.
- **Workers.** For places 1 and 2, the worker count follows the machine: more when green, fewer when red (JW's point 5).
  It also follows the disk: a spinning disk can get slower with more readers, so its count comes from the harness, not
  the core count (JW's point 9: thumbnails first). **Under one budget:** "more when green" sits under one budget of running
  work per resource across every pool (sl-work, sl-index, the four decode threads, rayon's global pool, the model threads),
  or Storylight turns the machine red by itself. The budget is set from Storylight's own processor share (A2).
- **Order** is kept only among writes that touch the same thing (subject and field). The command runner keeps its
  ordered lane as built. A write that ends long computing checks, inside its transaction, that what it read has not
  changed (the #977 rule, made general). For a recomputable result it is simply redone. For a decision made by long
  computing (Auto, vibes, look match), what JW sees when his photo is skipped is product behaviour and his call: held
  (JW: "Let's not worry about auto for now").
- **May be dropped or redone:** only recomputable results. A decision never.
- **History:** only for decisions that can be undone. History implies one all-or-nothing transaction; the reverse does
  not hold.
- **Announcing:** unchanged; a change is announced where something listens.
- **Grouping like writes (JW's point 8, optional):** not for commands, where a multi-photo flag is already one command
  and merging presses would merge his undo steps. Considered for background result writes only, and only if the harness
  shows bursts of them cost something he feels.

### 11.4 What is already settled, and by what

- **On-screen work runs at red; how is decided from #980.** JW 235: "I want thumbnails to start appearing, either one at a time or in small
  batches, within one or two seconds of opening a new collection. Even if there are things left to run." It changes his
  2026-08-23 rule ("no chores at red") in two ways: places 1 and 2 run at red (JW 235; how, decided from measurement
  per JW 211), and FREE and LIGHT kinds in places 3 to 7 run at red, LIGHT paced (JW's point 7). HEAVY kinds in places
  3 to 7 still wait at red.
  **The determination, from the real-red run** (Tech Lead 2026-11-22, from #1002: E:\research\1002\notes.md, board
  3788). Load: 10 normal-priority burner threads, the machine 98-100% busy, red on the processor score; the harness
  refused the red label to any step whose own baseline was not red. #980's 12-12 run had no red (31% busy) and is read
  for green only. What red showed:
  - **FREE stays FREE at red, but starves at the lowest priority.** Thumbnail, preview, exif, sharpness and fingerprint
    cost the frame next to nothing at red (probe p99 within about 0 to +14 ms of the red baseline). At the work pool's
    lowest thread priority they crawl: thumbnails 6-15 a second (204 idle), the first 48 in 3-13 s; previews and
    sharpness about 1 a second. The same thumbnails at normal priority: 112 a second, the first 48 in 0.4 s, +16 ms on
    the probe's p99 while they run (LIGHT, briefly). The starving is the priority, not the work.
  - **HEAVY stays HEAVY.** Develop's decode and the render fill: +13 to +16 ms on the probe at red, about what they cost
    at green (#980: +22 ms); 5 and 19 s an item at red (1.2 and 3.2 s idle).
  - **Our own load is a large part of red.** Alone on an idle machine, develop-decode reads 87% busy (own 39%), the fill
    89% (own 37%), sharpness and preview 33% own: red by themselves. Less their own share the machine reads about 50%.
  - **Edited tiles don't wait on the fill** (fill.rs, #699): an edit in Develop repaints its tile at once from Develop's
    own viewport, and `rendered://` (full view, 100% windows) has no red gate. A stale tile at red is left only for an
    edit that did not pass through Develop's viewport.
  The rules, at red:
  - **A work-pool job's thread priority follows its place, with two real values: level with the other load (normal)
    or under it (lowest).** Windows runs threads by strict priority, so against normal-priority load that fills the
    machine, below normal gets the leftovers just as lowest does (FPA 3796; measured: sharpness at below normal at red
    1.45 a second and 48 in 33 s, against 1.2 a second and 40 s at lowest; previews 1.1 against 1.0;
    E:\research\1002\prio-below-normal\2026-11-22-1057). Below normal differs from lowest only against our own lowest
    work, so the table does not use it.
    - **Place 1: normal.** The photo in front, or one JW is waiting on: one job at a time, bounded.
    - **Place 2: normal, at most 2 at a time; the others wait at lowest** (decided 2026-11-22 from the count test
      below; JW told). The history follows. Before this, every sl-work job ran at
      the lowest priority, so the open collection's own sharpness and previews crawl at red: 33-44 s for a screenful
      of 48, against 4.4-4.9 s idle. Exif is fine either way (0.23 s for 48 at red). None of these draws a tile: sharpness
      feeds the stacks' order and covers, and the preview makes opening a photo instant. So the test is against each
      kind's own idle time, not JW 235's two seconds, which is about thumbnails and is met already (`thumb://` decodes
      at normal: 48 in 0.4 s at red). **The test** (one harness window at red, 10 burners, 48 items, 3 runs; through
      the Code Reviewer): sharpness and previews at normal. Normal is taken if a screenful finishes within twice its
      idle time (about 10 s), at a frame-probe cost no worse than the thumbnail path's +16 ms on p99. Otherwise place 2
      stays at lowest and the open collection's analysis waits for the band like the rest.
      **Result (Dev-2 3810, 8 runs each, paired against each run's own red baseline): normal missed.** All workers at
      normal finished a screenful in time (sharpness 7.4 s, previews 9.2 s) but cost the probe a median +26 ms on p99,
      7 runs of 8 over the line. Lowest took 31-45 s. So place 2 stays at lowest for now.
      **Next test: how many at normal** (FPA 3811). The cost to the frame comes from how many normal threads share the
      cores with it, so a few workers at normal should cost a fraction of +26 ms and still beat 30-45 s by far. One
      harness window at red (10 burners, 48 items, 8 runs per count, paired as before): sharpness and previews with 1,
      2 and 5 workers at normal, the rest at lowest. Place 2 takes the largest count whose median probe cost is no more
      than +16 ms, if its screenful also finishes within 15 s (half of lowest's 30 s); the table's line then reads
      "normal, at most N at a time" and the others wait at lowest. If no count passes, place 2 stays at lowest.
      The frame-probe measurement below (#1006) does not decide this by itself: it would show what raising our render
      thread could buy, which is a separate change with its own plan and JW's word.
      **Result (Dev-2 3832; E:\research\1002\workers-1, -2, -5):**
      | at normal | probe p99 cost (sharpness / previews) | screenful at red (sharpness / previews) |
      |---|---|---|
      | 1 | +5.4 / +14.2 ms | 22.6 / 28.6 s |
      | 2 | +7.6 / +4.3 ms | 15.1 / 20.0 s |
      | 5 (all) | +19.4 / +26.0 ms | 7.3 / 9.2 s |
      Lowest took 31-46 s. No count met both lines. **Taken anyway: 2 at normal.** The frame-cost line is the real
      constraint, and 2 meets it with room. The 15 s line was the Tech Lead's own round number, and 2 still halves
      lowest's wait. A window for 3 and 4 (about 35 min of load, only while JW is away) may raise the count; it is not
      urgent. The table line is one counter: a third place-2 job runs at lowest.
    - **Places 3 to 7: lowest**, as today (background mode where a chore has it).
    The priority is set per job when a worker takes it, and goes back to lowest when the job ends (a test pins it).
    One table, one line per place; behind STORYLIGHT_RANKED_WORK, so the flip is one change. Until the test, the
    table differs from today only in place 1.
  - **FREE and LIGHT kinds in places 3 to 7 run** at their lower priority: slowly at red, which is the point (another
    program asked for the machine).
  - **HEAVY in place 1 runs, one at a time; HEAVY in place 2 waits for yellow or better**, as today. Held at red, the
    fill would take about 19 s a tile and cost the frame what it costs anywhere.
  - **Unclassified kinds keep today's gate**: stack scoring (still noisy: +47 ms on a baseline that moved) and Trained
    denoise (not measured; it takes its permit per strip).
  - **No cap on the place-2 wait.** The edited-tile case it guarded is narrow (above). If JW sees an edit missing from
    a tile at red, the cap is the fix: urgent items only, one at a time.
  - **Drawing, not band: not settled.** The harness always draws, so it can measure cost per frame but not whether JW
    is looking. The band gate stays; the idea is kept for when a measurement can tell.
  - **A lock is held at normal** (FPA 3796 point 4). A lowest-priority job that holds the catalog writer
    (`WriterGuard`) or a `tasks` permit stops running at red, and JW's own command or a place-1 job waits behind it;
    Windows lifts a starved thread only after seconds, and the catalog's busy timeout is 5 s. Whoever holds the writer
    or a permit runs at normal while holding it: raised on acquire, put back on drop, in one place each. A log line for
    a write that waited over 100 ms (waited_ms, the band) comes first, so the before and after are on record. Today's
    logs have no such line.
  - **The frame over the load, not the work under it: measure first** (FPA 3796 point 3). At red the 10 burners cost
    the frame probe 31-46 ms on p99; our place-2 work adds up to 16. The harness runs the probe thread at above normal
    against the burners; if its red p99 falls near the idle 3 ms, raising our render thread is worth a plan. A plan must
    say which frames JW sees come from where: the page's frames are drawn by WebView2's own processes, which our thread
    priorities do not reach, and only Develop's viewport is drawn by our render thread. Any change to the window or
    render thread's priority goes to the Code Reviewer as a plan and to JW before it is built.
    **Measured (#1006, Dev-1; E:\research\1002\2026-11-22-frameprio, map E:\research\1006\frame-thread-map.md):** at
    red, a frame thread at above normal holds its idle p99 (CPU probe 2.5-4 ms against 33-75 at normal; the GPU
    reference frame about 7 ms against 37-84). What follows, in order:
    1. **Plan: the render thread at above normal** (Develop's viewport, the one frame thread that is ours). The plan
       lists every job the render thread runs and how long each holds it; anything long (whole-frame renders,
       exports, Trained denoise) moves off it or is shown to be short, because a busy thread above normal takes the
       machine from everything at normal, JW's other programs included. It keeps "Low while splash". It measures the
       real viewport's present wait at red, and the render thread's CPU share during a slider drag. To the Code
       Reviewer, then JW; nothing built before his yes.
    2. **The window (main) thread: not now.** Not before 1 is seen working in JW's app.
    3. **The page (WebView2), most of what JW sees: measure first, no plan yet.** A test page with a frame probe
       (requestAnimationFrame gaps) in a harness-hosted WebView2, never the app's exe, at red: first at normal, to
       see whether the page suffers at all, then with its processes' class raised. A plan follows only if the first
       shows a cost and the second removes it. Changing Microsoft's processes' class goes to JW as its own question.
    This does not change place 2's test: the Library is drawn by the page, so its cost is still counted.
  - **Our builds** (FPA 3796 point 5): running cargo below normal would make this morning's kind of red ours to
    avoid, not his. It changes the build script, so it is JW's call (the Code Reviewer's question 254).
  **The gates and our own load: decided (JW 291, store 230: "291a let's try it, but try to get visibility into it so
  we can understand how much of the processor use is us and how much is the rest of the system if that's feasible").**
  The holds on Storylight's background work read the processor band from the machine's load less Storylight's own
  share (one function; memory, storage and graphics memory unchanged), so the fill no longer holds itself and cycles.
  The pill keeps showing the whole machine. Its dropdown and the wait line show both shares, and the log records each
  time the two bands disagree (#1008). Storylight's own share alone was 37-39% in #1002; the rest of that run's
  87-89% was our builds beside it, so the case is a machine already about half busy.
  Other limits: processor load only (red from memory, a full disk or the graphics card not measured); one load shape (a
  build is burstier); a hot cache on one drive (E:); small samples (2-3 runs).
- **Decoration is not work.** The splash's field is not in the line. (Home's aurora is gone: #990, JW 12-11.)
- **Step 0's verdict per kind (§10)** still holds and maps onto the places: exif and sharpness for what is open are
  place 2; stats for elsewhere is place 6; the sweeps are place 7.
- **Measuring first:** #976's `sched.wait` line has landed (bf064b42); it gives the before numbers per kind.

### 11.5 How it will be judged (principle 0)

Each phase lands behind its switch (11.6); its old path is removed only if these hold on two of JW's own launches **that
each include a spell at red** (or the red targets go untested), read from his logs as §10 was. Before numbers: §2, §10,
#976's line, and A2's shadow log (the computed place beside today's lane).

| What | Before | Target |
|---|---|---|
| First thumbnails of a newly opened collection, any band (JW 235) | tiles in view at 22–26 s (case C) | first tiles within 2 s, then filling one by one |
| A small collection's stacks, opened at red (case A: 13 photos) | 10.9 s to first stacks, 22.3 s to ready | first stacks within 3 s; ready within 8 s |
| Held while on screen, per kind (`sched.wait`) | exif and sharpness held 56–60% of their time | zero for places 1 and 2 beyond pacing |
| Work for a collection he left (case B) | runs on after he leaves | drops to place 6 within a second |
| A request he is visibly waiting on | ranked by its subject | place 1 within one attention report |
| His other programs while Storylight works at red | no measure | Storylight's own processor share, added to the health sample, stays under the bound the harness sets |
| Work redone whose result was already stored (JW 12-11: "I keep seeing previews and such re-re-computed so I figured we were throwing them away") | not logged (3 to 9% of thumbnails served needed a fresh decode; full previews are decoded again on every visit, about 400 ms) | logged per kind (A2); each kind's repeat rate reported, and the high ones become their own todos. Not doing it again beats ranking it well |

Guards, which must not get worse:

| What | Today | Bound |
|---|---|---|
| Develop's frame time and count of frames over 40 ms (#920's line) | p99 about 20 ms with decodes running | no worse |
| A command, from asking to answer | 94% under 20 ms | no worse |
| How long places 5 to 7 can be passed over | the 15-minute starvation banner | kept, and it covers them |

### 11.6 Phases: designed once, landed in slices (risks flagged)

Each slice lands alone. Staffing and order within what the dependencies allow are the Code Reviewer's.

| Slice | Contents | Needs | Risk, and its guard |
|---|---|---|---|
| 0a | Rename `mutations/` to `commands/`; the table to `commands/list.rs` (#979). | nothing | **Many call sites** (121 references in 11 files): one mechanical sha, timed around open branches. |
| 0b | The cost harness: FREE, LIGHT or HEAVY per kind and resource (#980). Kept and re-runnable (JW 211). | nothing | **Must never launch the app**: it runs in the test process with local data redirected as the tests do; never opens JW's catalog; reads sample photos from outside the repo, read-only, never from a sensitive collection. A build through the build script, under a lease, loads the processor and the system disk; **the M: disk and the graphics card need their own loads**. |
| 0c | The inventory of every callable thing (#982 step 1). | nothing | Low: a list. |
| A1 | The place function and gate table in one file, pure, with behaviour tests, including inheritance (11.3). Nothing wired. | nothing | Low. |
| A2 | **Shadow.** Its inputs, logged only: the attention report's visible waits, the MCP server's outstanding calls, Storylight's own processor share in the health sample. A1's place is computed and logged beside today's lane on every `sched.wait` line (new place, old lane, on screen or not), so every disagreement shows before anything moves. Work redone whose result was already stored is logged per kind. | A1 | Low: no behaviour changes. |
| A3 | The work queue (stack scoring), the camera-data pass and the fill read the rank, with inheritance for the queue. Behind the switch. | A1, A2. **Gates:** until #980's classes exist, a kind with no class keeps today's gate, so A3 changes order, not what runs at red; the new gates switch on per kind as classes land. **Place 4** per JW's 212 (yes). **Places 1 and 2 at red**: today's behaviour until the Tech Lead's determination from #980's numbers (JW 211). | **The work queue: more work at red.** Guard: pacing, the processor bound, the switch. Plan to the Code Reviewer first. |
| B | Ranked permits: thumbnails, `rendered://`, render tiles and Develop's decode list ask the one function, with inheritance for the permits; the decode and graphics permits split; a tile that left the screen moves back or is dropped. | A1 | **The hottest path in the app**; a wrong rank starves tiles. Guard: a fast-scroll and stand-still bench against today's arrival order; the switch. |
| C | Facts in the table (11.2); callable things outside it (131 Tauri handlers, 12 bus topics, 18 hand-written MCP tools; docs/design/callables-inventory-982.md) get rows and their files move into `commands/`, by group: queries, then Tauri handlers, then MCP tools generated from rows. **How the page functions are called does not change** (they stay direct calls, not the bus) unless a measurement asks for it. A task's class comes from the facts and the harness, not from a hand-written field. | 0a, 0c. **Not A or B**: C runs in parallel with them. | **Many call sites**; a wrong fact puts a decision where it can be dropped. Guard: one sha per group with full app bin and ui-smoke counts; each group's facts reviewed by a named second dev. |
| D | Health- and disk-scaled worker counts for places 1 and 2, thumbnails first (#46 folded in), under one budget per resource across all pools; the thread table; the fixed 20 s, 45 s and 90 s sleeps become conditions. | B, 0b, A2 (Storylight's own share) | Many small edits. Guard: one row per thread, reviewed as a table. |
| (E, optional) | Group background result writes. | 0b shows a cost | Low. |

**The switch.** One runtime setting per risky slice (A3, B), read at start, not shown in the UI, defaulting to the new
path. Rolling back is a setting, not a rebuild. The dev who built the slice removes the old path and the setting once
11.5's targets hold on two of JW's launches that each include a spell at red. The Code Reviewer says when.

**Not in these phases:** the #977 rule made general (11.3, "Order"). It stays here as a design rule. Its work has its
own todo, held until JW says so (12-11: "Let's not worry about auto for now").

### 11.7 Out of this project

- Pacing inside a rayon loop already running: this project controls who starts.
- Which drive a read is on, beyond the worker count per disk: after the harness shows whether it matters.

### 11.8 Still for JW, one at a time

Answered 12-11: **212** yes (place 4, results shown on screen); **211** decided by measurement, the harness kept for
re-measuring; **261** (store 219) the Tech Lead's call: thumbnails stay in the app's cache folder.

1. **Place names**, only if the Tasks panel shows them ("waiting: on screen"); until then they are code names.
