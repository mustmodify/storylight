# The thread table (#983 D2): one row per thread start

Draft by Dev-3, 2026-11-22; revised after the Tech Lead's review (same day). Source: every `std::thread::spawn` and
`thread::Builder` outside test modules in `app/src-tauri/src` and `crates/`. There are 40 starts of ours (the design said
"about 45"; five were inside test modules and are dropped), plus the dev tools' and the relay's own programs.
Blocking-pool calls (`spawn_blocking`, 16) and async tasks (6) are not threads of ours and are listed at the end.

**How to read a row.**

- **Place**: where the work sits in §11's order (Now, On screen, Next, Assistant call, This collection, Elsewhere, Upkeep),
  or *Infrastructure* for a thread that is never gated (it is how the app runs, not work the user waits on or that can wait).
  A work thread's **gates follow from its place**, by §11's one gate table. The helper of D2b takes the place, not separate
  flags, so that table stays the only one.
- **Priority**: the OS priority the thread sets for itself today (`lower` = `lower_current_thread_priority`, `lowest` =
  `lowest_current_thread_priority`, `normal` = it sets none).
- **Splash today / Red today**: what the code does now, found by whether the thread's file waits for the splash
  (`splash::wait`/`splash::is_up`) and whether it holds at the red band (`Band::Red`, `hold_at_red`, `throttle_for`,
  `trickle_for`, a pressure check). Where it differs from what the place says, the cell ends in **GAP**: D2c closes the gaps.
  "n/a" = Infrastructure, never gated.

A row says what the thread **is**, not whether it is right. Nothing here changes behaviour.

## Infrastructure (never gated)

| Thread | Where | What it does | Priority | Fixed sleep |
|---|---|---|---|---|
| `storylight-log` | applog.rs:82 | writes log lines handed to it | normal | none (blocks on its channel) |
| `storylight-bus` | crates/bus lib.rs:463 | the bus's one dispatcher | normal | none |
| `storylight-recv:{name}` | crates/bus lib.rs:589 | one per request lane: runs that lane's receiver | normal | none |
| `storylight-bridge` | bus_bridge.rs:330 | batches bus messages to the window, at most one per `BRIDGE_MIN_GAP` | normal | a gap, not a sleep |
| `storylight-bus-counts` | bus_bridge.rs:270 | writes the bus's counts line each interval | normal | `every` (a configured period) |
| `storylight-health` | health.rs:122 | samples machine health, publishes the bands | normal | the sample period |
| `storylight-timing` | timing.rs:423 | the command-timing collector | normal | none |
| `tasks-emit` | tasks.rs:98 | coalesces task-progress events for the window | normal | one short wait, ms |
| `render` | render.rs:390 | the GPU render thread (waits for the splash to be gone before its first frame; it is the viewport's scheduler) | normal | none |
| `storylight-checkpoint` | crates/catalog lib.rs:1772 | the catalog's WAL checkpoints | normal | its own period |
| sidecar writer (unnamed) | crates/catalog writer.rs:176 | writes sidecars after a burst (2 s debounce, 30 s backstop) | normal | `DEBOUNCE` 2 s, `BACKSTOP` 30 s: periods |
| `storylight-linger` | work.rs:553 | holds the work queue's lane for a linger time after the user leaves a screen | normal | `linger`, configured |
| `pause-lease` | pause.rs:67 | sends the resume for a pause that lapsed | normal | 1 s poll |
| `splash-lift` | work.rs:59 | lifts the work queue's splash limit when the page says it is done | normal | none (it IS the splash wait) |
| `splash-hold` | splash.rs:105 | safety net: lifts the hold after `MAX_HOLD` | normal | `MAX_HOLD`: a deadline |
| `splash-show` | splash.rs:124 | shows the window at `SHOW_BY` if the page never says | normal | `SHOW_BY`: a deadline |
| `embed-tried` | resume.rs:218 | waits for an embed task, then records the try | normal | none |
| `histogram-pipeline` | crates/pipeline lib.rs:2126 | compiles the histogram pipeline once, on its own thread, at GPU start | normal | none |
| `mcp-conn` | mcp.rs:4310 | one per MCP connection | normal | the pipe retry, 5 s (mcp.rs:4297): a retry period |
| `mcp-call` | mcp.rs:4434 | one per MCP call | normal | none |

## Work threads: one pool or one job each

| Thread | Where | What it does | Place | Priority | Splash today | Red today |
|---|---|---|---|---|---|---|
| `sl-work-{i}` | crates/library work.rs:434 | the work queue's workers (measure, exif, embed, stats passes), place by lane | Now to Upkeep, by lane | lowest | held by `splash-lift` | lane limits hold chores at red |
| `sl-decode-{n}` | decodes.rs:696 | Develop's decode pool | On screen / Next | lower (decodes.rs:582) | no | no: memory budget only (§11 says it runs at red) |
| `render-fill` | fill.rs:148 | draws every photo of the open collection, the open stack and on-screen stacks first (work::render_rank) | This collection | lower | held by the queue lane | holds at red, as its place says. Whether its on-screen items should run at red is §11.4's open question, decided from #980's run: not a D2 gap |
| `deep-denoise` | deep_worker.rs:240 | one deep-denoise strip at a time | On screen | normal | no | pressure check (deep_worker.rs:172); at red it should run per §11 (GAP to confirm in the pressure function) |
| `fill-crop` | crates/pipeline lib.rs:1844 | waits for a crop's readback so the render thread never does | On screen | normal | n/a | n/a (a readback wait, no work of its own) |
| `sl-raw-clip` | library_cmds.rs:2129 | counts clipped channels of a decoded raw offered by a decode | This collection | lower | no | no |
| `sl-dcp-warm` | crates/pipeline dcp.rs:648 | builds a camera profile once | This collection | lower | no | no |
| stacking ticker (unnamed) | library_cmds.rs:1009 | paced progress events and partial clustering while a scan runs | This collection | normal | no | no (paused flag only) |
| `resume` | resume.rs:230 | picks the recent collections' work up again after startup | This collection | lower | no: fixed `AFTER_STARTUP` sleep, **GAP: D2c-2** | via the queue it starts |
| exif reader (unnamed) | exif_queue.rs:198 | reads camera data for collections nobody opened | Elsewhere | normal | **waits** (`splash::wait`) | no (**GAP**: band not checked here) |
| `embed-backfill` | resume.rs:204 | the one-time embedding of every photo after the Words model installs | Elsewhere | lower | no (**GAP**) | no (**GAP**) |
| `storylight-event-keeper` | rollup.rs:321 | rolls the event log up after start, then every 6 h | Upkeep | lower | **fixed 90 s: closed by D2c-1** (waits for splash, rests while red) | closed by D2c-1 |
| `held-purge` | commands/photo_delete.rs:292 | sends due held files to the Recycle Bin, at start then every minute | Upkeep | normal | **no: first pass at once (GAP: D2c-3)** | no |
| tag rewrite (unnamed) x2 | tag_index.rs:70, :115 | rewrites tag lines after a collection or the rules change | Upkeep | normal | no | checks the band (tag_index.rs) |
| `window-engine-idle` | export.rs:106 | drops the idle window render engine | Upkeep | normal | n/a | n/a; 5 s idle timeout, **left alone: touches #996 (the parked second engine)** |
| `export-engine-idle` | export.rs:193 | drops the idle export engine | Upkeep | normal | n/a | n/a; 30 s idle timeout, a period |
| `storylight-timing-purge` | timing.rs:449 | deletes timings older than 30 days, once, when dev mode turns on | Upkeep | normal | no | no |

## Fixed sleeps of 5 s or more

| Where | Wait | Kind | Becomes |
|---|---|---|---|
| rollup.rs:323 | 90 s before the first roll-up | startup delay | **done, D2c-1**: after the splash, resting while red |
| resume.rs `AFTER_STARTUP` | fixed delay after startup | startup delay | D2c-2: the same `tasks::settle` |
| photo_delete.rs:294 | 60 s between held-file purges | a period (the first pass is the gap) | D2c-3: only the first pass waits for the splash |
| mcp.rs:4297 | 5 s between tries to make the MCP pipe | a retry period | leave |
| rollup.rs:338 | 6 h between roll-ups | a period | leave |
| export.rs:194 | 30 s idle before dropping the export engine | an idle timeout | leave |
| export.rs:107 | 5 s idle before dropping the window engine | an idle timeout | leave (#996) |

A startup delay is a guess at "when the app has settled"; an idle timeout or a retry or a period is a real wait. Only startup
delays become conditions.

## Not in this table

- The dev tools' and the relay's own programs (`crates/devtools`, `crates/mcp-proxy`): not the app; they would be the helper's
  short allowlist.
- 16 `spawn_blocking` calls (tokio's blocking pool) and 6 `async_runtime::spawn` tasks: tokio's pool, no OS priority of their own;
  D2's budget for them is the permit gates of #987, not a row.
- Threads inside test modules (process_lock.rs, analysis.rs and others): dropped.

## What D2b does with this file

Once the `spawn_named` helper lands, the facts (place, priority) live at each call site as the helper's arguments, and the test
fails on any `std::thread::spawn` or `thread::Builder` outside test modules and outside the short allowlist. This file then
keeps only the text above (how to read a row, startup delay against idle timeout) and a pointer to the call sites, or a list the
test can print: no hand-kept copy of the rows, which would drift.
