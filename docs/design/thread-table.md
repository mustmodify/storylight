# The thread table (#983 D2): one row per thread start

Draft by Dev-3, 2026-11-22, for the Tech Lead to review as a table. Source: every `std::thread::spawn` and
`thread::Builder` outside test modules in `app/src-tauri/src` and `crates/` (45 starts; the design said "about 45").
Blocking-pool calls (`spawn_blocking`, 16) and async tasks (6) are not threads of ours and are listed at the end.

**How to read it.** *Priority*: the OS priority the thread sets for itself (`lower` = `lower_current_thread_priority`,
`lowest` = `lowest_current_thread_priority`, `—` = it sets none, so it runs at normal). *Splash*: does it wait for the
splash to finish (`splash::wait`) before working. *Red*: does it stop or hold at the red health band. `?` means I have
not read enough to say: the Tech Lead or the owner fills it in; a `?` is never read as "no".

A row says what the thread **is**, not whether it is right. Nothing here changes behaviour. The conversion that follows
(a `spawn_named` helper that takes a row's facts as arguments, and a test that fails when a thread start has no row) is
D2b; the sleeps become conditions one per sha (D2c).

## Threads that live for the whole run (loops)

| Thread | Where | What it does | Priority | Splash | Red | Fixed sleep |
|---|---|---|---|---|---|---|
| `storylight-log` | applog.rs:82 | writes log lines handed to it | — | ? | no | none (blocks on its channel) |
| `storylight-bus` | crates/bus lib.rs:463 | the bus's one dispatcher | — | no | no | none |
| `storylight-recv:{name}` | crates/bus lib.rs:589 | one per request lane: runs that lane's receiver | — | no | no | none |
| `storylight-bridge` | bus_bridge.rs:330 | batches bus messages to the window, at most one per `BRIDGE_MIN_GAP` | — | no | no | gap, not a sleep |
| `storylight-bus-counts` | bus_bridge.rs:270 | writes the bus's counts line every interval | — | ? | no | `every` (a configured interval) |
| `storylight-health` | health.rs:122 | samples machine health, publishes bands | — | ? | it makes red | the sample interval |
| `storylight-timing` / `-purge` | timing.rs:423 / 449 | the timing event log and its purge | ? | ? | ? | ? |
| `tasks-emit` | tasks.rs:98 | coalesces task-progress events for the window | — | no | no | 1 wait, ms |
| `storylight-linger` | work.rs:553 | holds the work queue's lane for a linger time after the user leaves | — | no | no | `linger` (configured) |
| `storylight-event-keeper` | rollup.rs:321 | rolls the event log up shortly after start, then every 6 h | lower | **no: fixed 90 s** | no | **90 s**, 6 s, 6 h |
| `storylight-checkpoint` | crates/catalog lib.rs:1772 | WAL checkpoints | ? | ? | ? | ? |
| `pause-lease` | pause.rs:67 | sends the resume for a lapsed pause | — | no | no | 1 s poll |
| `held-purge` | commands/photo_delete.rs:292 | sends due held files to the Recycle Bin, once at start and every minute | — | **no: fixed 60 s** | no | **60 s** |
| `sidecar writer wake` (unnamed) | crates/catalog writer.rs:176 | writes sidecars when woken | ? | ? | ? | none (condvar) |

## Worker pools

| Thread | Where | What it does | Priority | Splash | Red | Fixed sleep |
|---|---|---|---|---|---|---|
| `sl-work-{i}` | crates/library work.rs:434 | the work queue's workers (measure, exif, embed passes) | lowest | held by `splash-lift` | lane limits hold chores at red | none |
| `sl-decode-{n}` | decodes.rs:696 | Develop's decode pool | ? (`lower` at decodes.rs:582 for part) | no | no (memory budget) | none |
| `render` | render.rs:390 | the GPU render thread | — | no | no | none |
| `render-fill` | fill.rs:148 | draws the fill pictures | lower | held by `hold_fill` | **holds at red** | none |
| `deep-denoise` | deep_worker.rs:240 | one deep-denoise strip at a time | ? | ? | pressure-checked (deep_worker.rs:172) | none |
| `sl-raw-clip` | library_cmds.rs:2129 | the raw clipping pass | lower | ? | ? | none |
| `histogram-pipeline` | crates/pipeline lib.rs:2126 | histogram GPU pipeline | ? | no | no | none |
| `fill-crop` | crates/pipeline lib.rs:1844 | crops for the fill | ? | no | no | none |
| `sl-dcp-warm` | crates/pipeline dcp.rs:648 | builds a camera profile once | lower | no | no | none |

## One-shot starters (a moment after launch, or on an event)

| Thread | Where | What it does | Priority | Splash | Red | Fixed sleep |
|---|---|---|---|---|---|---|
| `resume` | resume.rs:230 | picks the recent collections' work up again | lower | after `AFTER_STARTUP` | via the queue | **`AFTER_STARTUP` (fixed)** |
| `embed-backfill` | resume.rs:204 | the one-time embedding of every photo after the Words model installs | lower | ? | ? | none |
| `embed-tried` | resume.rs:218 | waits for the embed task, records the try | — | no | no | none |
| (unnamed) | exif_queue.rs:198 | reads camera data for collections nobody opened | — | **waits** (`splash::wait`) | ? | none |
| `splash-lift` | work.rs:59 | lifts the work queue's splash limit when the page is done | — | **is the wait** | no | none |
| `splash-hold` | splash.rs:105 | safety net: lifts the hold after `MAX_HOLD` | — | is the splash | no | `MAX_HOLD` (a deadline, not a poll) |
| `splash-show` | splash.rs:124 | shows the window at `SHOW_BY` if the page never says | — | is the splash | no | `SHOW_BY` (a deadline) |
| `window-engine-idle` | export.rs:106 | drops the idle window render engine | — | no | no | **5 s** idle |
| `export-engine-idle` | export.rs:193 | drops the idle export engine | — | no | no | **30 s** idle |
| (unnamed) | tag_index.rs:70 / 115 | rewrites the tag lines after the words or rules change | ? | ? | ? | none |
| (unnamed) | library_cmds.rs:1009 | ? | ? | ? | ? | 80 ms |
| (unnamed) | crates/library analysis.rs:771 / 851 / 1548 | the analysis passes' helper threads (some are tests: confirm) | ? | ? | ? | none |
| `mcp-conn` / `mcp-call` | mcp.rs:4310 / 4434 | one per MCP connection / call | — | no | no | none |
| (unnamed) | process_lock.rs:105 / 117 | tests of the launch lock (confirm; may be inside a test module) | — | — | — | — |
| (unnamed) | crates/devtools lib.rs:124, crates/mcp-proxy main.rs:608 | other programs (the dev tools and the relay), not the app | — | — | — | — |

## Fixed sleeps of 5 s or more (to become conditions, D2c)

| Where | Wait | Becomes |
|---|---|---|
| rollup.rs:323 | 90 s before the first roll-up | "after the splash, when the processor band is not red" |
| photo_delete.rs:294 | 60 s between held-file purges | the interval is a period, not a startup wait: leave; but the first pass should wait for the splash |
| export.rs:194 | 30 s idle before dropping the export engine | an idle timeout (a real period): leave |
| export.rs:107 | 5 s idle before dropping the window engine | an idle timeout: leave |
| mcp.rs:4297 | 5 s | ? |
| rollup.rs:338 | 6 s | ? |
| (the 20 s and 45 s of the design) | resume's `AFTER_STARTUP`, and others still to find | "after the splash, when the machine is not red" |

An idle timeout is a legitimate sleep; a **startup delay** is not (it is a guess at "when the app has settled"). Only the
startup delays become conditions.

## Not threads of ours

16 `spawn_blocking` calls (tokio's blocking pool) and 6 `async_runtime::spawn` tasks. They share tokio's pool and have no
OS priority of their own; D2's budget for them is the permit gates of #987, not a row here.

## Open questions for the Tech Lead

1. Which `?` rows should I fill by reading each owner's code, and which does the Tech Lead already know?
2. Should the table live in this file (reviewed by hand) or be generated from a `spawn_named` call site list, with this file
   checked against it by a test? (My recommendation: the helper plus a test, so a new thread start without a row fails.)
3. D2b's helper sets the OS priority from a row's `Priority`; today six threads call `lower_current_thread_priority` by hand.
   Moving them changes no behaviour if the helper calls the same function.
