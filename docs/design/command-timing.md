# Command timing: when a command started, where its time went, in dev mode

**Status:** v1.0 (2026-09-12), planner, for the Code Reviewer, then a builder.
Todo #554 (JW item 94b). JW's words: "add this to messaging, modified if you
think appropriate with your three-numbers idea: the datetime (or unix
timestamp with fractional seconds) when the command was initiated, either in
the UI or elsewhere. A post-operation process should store op times for
analysis in dev mode. Dev mode shows graphs of this data and median, 95% and
100% ranges." The three numbers (Code Reviewer, for `pile.set`): how long the
receiver waited for the catalog's writer, how long the change itself took, how
long reading the result back took. **Names are JW's**: every new public name
below is a candidate, numbered in §8.

## 1. In plain English

Every command that goes over the bus gets a birth time, stamped by whoever
started it (the UI on the key or the drop, an MCP tool, a test). As it moves,
each side notes when it reached a milestone: picked up by the receiver, got
the catalog's writer, finished the change, read the result back, replied; and
in the UI, reply received and screen repainted. In dev mode a small
background thread writes one row per command into its own little database
(not the photo catalog). The `<dev>` tab then shows, per command, a graph of
the times and the median, 95th percentile and worst case, with the stages
side by side, so a slow `pile.set` during an import says *where* it was
slow: waiting for the writer, doing the change, or painting.

The first use is JW importing a big folder and dragging piles. The writer-wait
column decides how urgent #45 (batched background catalog writes) is.

## 2. What exists today

| Piece | Where | What it gives |
|---|---|---|
| Message ids | `crates/bus/src/lib.rs` `Message { id, reply_to, topic, payload, origin }` | a request and its `<topic>/done` reply share the id (`reply_to`) |
| Receiver loop | `Bus::receive` (lib.rs 421) | times each handler (`t0.elapsed()`), counts the ones over 500 ms in `BusStats.slow_requests`, keeps only the last slow one |
| UI client | `ui/bus.js` `request()` (130) | notes `sent = Date.now()` per request, used only to warn at 10 s and give up at 60 s; `settle()` sees every reply |
| Perf lines | `applog::perf(label, ms, budget)` (`app/src-tauri/src/applog.rs` 133); `mutations/flag.rs` 53–60 times `photo.flag.set` end to end on the receiver | a log line, no store, no distribution |
| Writer lock | `Catalog::writer()` (`crates/catalog/src/lib.rs` 1368): one mutex, every write waits on it | the wait is not measured anywhere |
| Dev store and tab | `crates/devtools` (`.git/storylight-dev.sqlite`), `ui/devboard.js` (`dev_overview` command), rule in `docs/app.md` "Developer mode": every dev-store table shows in the `<dev>` tab | the home for dev-only data and the screen that shows it |
| Registry | `commands/mod.rs` `execute(spec, cat, msg)` runs every command; after #526 B6 `Run::Ops` applies ops then builds facts/reply | one place to split apply from read-back |

## 3. Design

### 3.1 The stamp: `initiated_at` on every request

`Message` gains one optional field, serialized when present:

```rust
/// Unix seconds with fractions, stamped by whoever started the command
/// (the UI on the key press or drop, an MCP tool, a test). None on facts.
#[serde(default, skip_serializing_if = "Option::is_none")]
pub initiated_at: Option<f64>,
```

- `ui/bus.js` `request()` sets it: `(performance.timeOrigin + performance.now()) / 1000`
  (microsecond resolution; `Date.now()` is milliseconds). A caller that knows
  the command began earlier than the request (a drag that ends in a drop)
  passes its own start: `Bus.request(topic, payload, { initiated })`, the
  time it captured on `dragstart`/`keydown`.
- `bus_bridge::bus_request` copies it onto the `Message`.
- `Bus::request` fills it in when the sender left it empty (MCP, tests, Rust
  callers), so every request has one.
- It is wall-clock and only lines the two processes up; **durations inside
  one process use `Instant`** (monotonic), never two wall-clock stamps.

### 3.2 The stages, and who measures them

Each row is one request. Milliseconds, `NULL` when a stage did not apply.

| Stage | Measured by | How |
|---|---|---|
| `queued_ms` | the bus | the inbox channel carries `(Message, Instant)`; the receiver thread takes `enqueued.elapsed()` when it pulls the request |
| `writer_wait_ms` | the catalog | `Catalog::writer()` times `self.conn.lock()` and adds it to a thread-local `catalog::timing` tally (sum, since one command may take the lock more than once) |
| `apply_ms` | `execute` | after #526 B6: the `Op` apply transaction; before B6: the whole `run` minus writer wait (one number, labelled as such) |
| `readback_ms` | `execute` | after B6: building the reply and facts (the pile snaps a `pile.set` returns); before B6: `NULL` |
| `handler_ms` | the bus | `t0.elapsed()` as today |
| `replied_ms` | the bus | `now_epoch - initiated_at` when the reply is delivered: the end-to-end time as the backend sees it |
| `ui_received_ms` | `ui/bus.js` `settle()` | `now - initiated` for the request's own `/done` or `/failed` |
| `ui_painted_ms` | the screen that sent it | the first `requestAnimationFrame` after it handled the fact whose `by` is this id (today: after the reply it awaited, for `pile.set`); `Bus.timing.painted(id)` records it |
| `ok` | the bus | `done` or `failed` |
| `size` | the command | an integer the handler may report (`ctx.size(n)`): photos flagged, pile members moved; so a graph can tell 3 photos from 300 |

The three numbers JW asked about are `writer_wait_ms`, `apply_ms` and
`readback_ms`. The thread-local tally in the catalog crate keeps `catalog`
free of any dependency on the bus or the app: `execute` calls
`catalog::timing::begin()` before `run` and `catalog::timing::take()` after,
and gets `{ writer_wait, writer_held }` back. Nothing is measured when no
tally is open (background chores on other threads pay one thread-local read).

### 3.3 The collector: off the hot path

Only in dev mode (`DevSettings.dev_mode`; an `AtomicBool` the collector reads
per message, flipped when Settings save). The bus publishes a small fact per
finished request with the backend stages (topic candidate N3), and the UI
publishes one with its two (N4). A subscriber on each pushes into an
`mpsc` channel and returns; a `storylight-timing` thread merges the two by
message id (a 60 s window; a row missing its UI half is written without it)
and inserts in batches of up to 100 rows or every 2 s. The dispatcher thread
and the receiver threads do no I/O for this. Off dev mode nothing is
published and the thread sleeps.

### 3.4 The store: its own file, shown in the `<dev>` tab

`%LOCALAPPDATA%\Storylight\timings.sqlite` (name N2), one table (N5):

```sql
CREATE TABLE command_times (
  id TEXT PRIMARY KEY,         -- the message id
  command TEXT NOT NULL,       -- photo.flag.set, pile.set, ...
  origin TEXT NOT NULL,        -- frontend | mcp | test | backend
  initiated_at REAL NOT NULL,  -- unix seconds
  queued_ms REAL, writer_wait_ms REAL, apply_ms REAL, readback_ms REAL,
  handler_ms REAL, replied_ms REAL, ui_received_ms REAL, ui_painted_ms REAL,
  ok INTEGER NOT NULL, size INTEGER
);
CREATE INDEX command_times_by_command ON command_times(command, initiated_at);
```

Why not the dev store (`.git/storylight-dev.sqlite`): that file lives in the
repo checkout the exe was built from and holds hand-written coordination rows
(todos, claims, leases) that the Claude sessions edit; timing rows arrive by
the thousand per import and belong to the machine, not the checkout. Why not
the catalog: JW's rule (#554). Nothing is sacred: no migration, the file can
be deleted any time; a "Clear timings" button in the tab does it.

Retention: rows older than 30 days are deleted at app start (one `DELETE`).

### 3.5 The `<dev>` tab: graphs, median, p95, max

A new section (label N6) in `ui/devboard.js`, fed by one Tauri command
`dev_timings { command, since, stage }` (N7) that returns, computed in Rust
(`crates/devtools`? no: a `timing` module in the app, since the store is the
app's), for the chosen command and window:

- **the table**: per stage (end-to-end `ui_painted` or `replied`, `queued`,
  `writer_wait`, `apply`, `readback`, `ui_received`→`ui_painted`): count,
  median, p95, max, in ms. Percentiles by sorting the column (nearest-rank);
  at the sizes involved (≤ 100 k rows) that is instant.
- **the timeline**: x = `initiated_at`, y = the chosen stage's ms, one dot
  per row, failures red; a canvas, drawn like `develop.js`'s histogram (no
  chart library; `drawHistogram` is the precedent).
- **the distribution**: a histogram of the chosen stage, log-spaced buckets
  (1, 2, 5, 10, 20, 50, 100, … ms), with the median, p95 and max marked.
- controls: command (a select of the ids seen), window (last hour, today,
  7 days, all), stage; a "Clear timings" button; an "Export CSV" that writes
  the window's rows next to the store (for a Claude session to read).

The tab rule in `docs/app.md` holds: the table is new dev data, so it is
shown; the dev checks in ui-smoke get one row for the section.

### 3.6 What is deliberately not here

- No MCP tool for the timings now. If a session needs the numbers it reads
  the CSV export or the SQLite file. A tool is a later request, not a plan
  item (JW: don't plan around future requirements).
- No alerting or budgets: `applog::perf`'s budgets stay as they are; this
  stores, it does not judge.
- No per-stage stamps inside render or decode: those have their own perf
  lines and are not commands.

## 4. Files

| File | Change |
|---|---|
| `crates/bus/src/lib.rs` | `Message.initiated_at`; inbox carries `(Message, Instant)`; the receiver loop publishes the backend timing fact (N3) with `queued_ms`, `handler_ms`, `replied_ms`, `ok`, plus the stage values the handler left in a per-request slot; `Bus::request` fills a missing `initiated_at` |
| `crates/catalog/src/timing.rs` (new) | thread-local tally: `begin()`, `take() -> Tally { writer_wait_ms, writer_held_ms }`; `Catalog::writer()` adds to it when open |
| `app/src-tauri/src/commands/mod.rs` | `execute` opens the tally, times apply / read-back (B6 split), reports `size`; passes the numbers to the bus's per-request slot |
| `app/src-tauri/src/bus_bridge.rs` | `bus_request` carries `initiated_at` |
| `app/src-tauri/src/timing.rs` (new) | the collector thread, the store, `dev_timings` and `dev_timings_clear`/`dev_timings_export` commands, retention |
| `app/src-tauri/src/devtools.rs`, `main.rs` | dev-mode flag into the collector's `AtomicBool`; register commands; start the thread |
| `ui/bus.js` | `request(topic, payload, { initiated })`; `settle()` publishes the UI timing fact (N4) with `ui_received_ms`; `Bus.timing.painted(id)` adds `ui_painted_ms` on the next frame |
| `ui/library.js`, `ui/develop.js` | call `Bus.timing.painted(id)` after the repaint that answers a request they sent (pile drag, flag, develop.set) |
| `ui/devboard.js`, `ui/index.html` | the section (N6): table, timeline, distribution, controls |
| `tools/ui-smoke/checks.js` | the dev-tab row for the section; `request` carries `initiated_at` |
| `docs/app.md`, `docs/async.md` | "Developer mode" gains the timings section and the store's path; the messaging doc gains `initiated_at` |

## 5. Tests (fail first)

1. `a_request_carries_the_initiators_stamp_and_gets_one_if_it_had_none` (bus).
2. `the_receiver_reports_queued_handler_and_replied_times_per_request` (bus; a handler that sleeps 20 ms gives `handler_ms ≥ 20`, `queued_ms ≥ 0`, `replied_ms ≥ handler_ms`).
3. `writer_wait_is_the_time_spent_waiting_for_the_lock_not_holding_it` (catalog; one thread holds the writer 50 ms, another measures ≥ 50 wait and a small held time).
4. `execute_splits_apply_from_readback_after_b6` (app; a `Run::Ops` command with a slow `facts()` shows it in `readback_ms`, not `apply_ms`).
5. `the_collector_writes_one_row_per_request_and_merges_the_ui_half_by_id` (app; two facts, one row; the UI half arriving first or second).
6. `off_dev_mode_nothing_is_published_or_written`.
7. `dev_timings_returns_count_median_p95_max_per_stage` (known rows → known numbers; nearest-rank p95 of 20 rows is the 19th).
8. `rows_older_than_thirty_days_go_at_startup`.
9. ui-smoke: `the dev tab shows the timings section with a table, a timeline and a distribution`; `a flag press records ui_painted after ui_received`.

## 6. Order of work

**T1 (1 day): stamp, stages, collector, store.** Bus field and inbox
`Instant`; the catalog tally; `execute` numbers (apply/read-back split lands
with or after B6: if B6 is not on main yet, `apply_ms` is the whole run and
`readback_ms` NULL, and B6's builder fills the split); collector thread and
store; tests 1–6, 8. Verify with the app: press P, flag rows appear in the
file (`sqlite3 timings.sqlite 'select * from command_times'`).

**T2 (½ day): the UI half.** `initiated_at` from `request()`, `settle()`
publishes, `painted(id)` from the pile drag and the flag paint; test 9's
second check.

**T3 (1 day): the `<dev>` tab.** `dev_timings`, the section, canvas graphs,
clear and export; tests 7, 9.

Then JW's measurement: import a big folder, drag piles, open the tab on
`pile.set`. If `writer_wait_ms` dominates, #45's batching (per-photo-
scheduling.md Phase B, `CatalogSink`, ≤ 200 rows / 500 ms) is next; if
`apply_ms` or `ui_painted` does, the fix is elsewhere and #45 can wait.

## 7. Order against #45 (the Code Reviewer asked)

#554 first, then #45. T1–T2 are a day and a half and produce the number that
says how urgent #45 is; #45 Phase B is several days and its design already
has the batching step (per-photo-scheduling.md §"Catalog rows are batched by
a writer", `CatalogSink`, 15–40 ms per batch), so #45 needs no new plan, only
the go once the numbers are in. T3 can run alongside #45 Phase A (the cheap
wins that need no decision).

## 8. Names for JW (candidates; the Code Reviewer numbers them into #537)

- **N1** the stamp field on `Message`: `initiated_at` (JW's word) | `started_at` | `sent_at`. [initiated_at]
- **N2** the store file: `timings.sqlite` | `command-times.sqlite` | `op-times.sqlite`. [timings.sqlite]
- **N3** the backend timing fact topic: `command.timed` | `command.timing` | `timing.command`. [command.timed; a fact, past tense, per §3.5a of the commands plan]
- **N4** the UI's half: `command.painted` | `ui.painted` | `command.timed.ui`. [command.painted]
- **N5** the table: `command_times` | `op_times` | `timings`. [command_times]
- **N6** the `<dev>` tab section label: "Timings" | "Command times" | "Op times". [Timings]
- **N7** the Tauri command: `dev_timings` | `dev_command_times` | `timing_list`. [dev_timings; matches `dev_overview`]
- **N8** the JS hook: `Bus.timing.painted(id)` | `Bus.painted(id)` | `Bus.mark(id, "painted")`. [Bus.timing.painted]
