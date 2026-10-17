# Command timing: when a command started, where its time went, in dev mode

**Status:** v1.7 (2026-09-12; JW: the named moment is a "log event" (`log_event`), not an "event", which the Import screen already uses for a shoot on the card: "Using the same name twice is bad." v1.6: JW, "go back to intent": a stamps row is one log event, name + timestamp; spans and hops are pairs of log events at analysis time. v1.5: review nit on field shapes. v1.4: JW named N1–N10: the interval is a span, the UI span is ui_sync, the store is the dev store, the two bus facts are dropped for a channel and `timing_report`, tab label "Efficiency". v1.3: review: `initiated_at` is the drop or key
press, never a drag's start; B6 is landed, so the apply/read-back split is
there to stamp. v1.2: JW's follow-ups: every span records a start and an end
stamp in one format, hops are the gaps between spans, plain wall clock,
negative gaps ignored), planner, for the Code Reviewer, then a builder.
Todo #554 (JW item 94b). JW's words: "add this to messaging, modified if you
think appropriate with your three-numbers idea: the datetime (or unix
timestamp with fractional seconds) when the command was initiated, either in
the UI or elsewhere. A post-operation process should store op times for
analysis in dev mode. Dev mode shows graphs of this data and median, 95% and
100% ranges." The three numbers (Code Reviewer, for `stack.set`): how long the
receiver waited for the catalog's writer, how long the change itself took, how
long reading the result back took. JW's follow-ups (relayed verbatim,
2026-09-12): "Instead of a time for each stage, I would think we wanted the
same timestamp format for consistency. And so you could tell okay, this
stage ended here, and that means the next"; "stage x ended and timinig for
stage x+1 started (or the hop to it)"; "Let's ignore negative times .... that's
not a scenario I think we should even handle unless it's just the same amount
of code." **Names are JW's**: every new public name below is a candidate,
numbered in §8.

## 1. In plain English

Every command that goes over the bus gets a birth time, stamped by whoever
started it (the UI on the key or the drop, an MCP tool, a test). Each span it
passes through writes down when it started and when it ended, all in the
same format: unix seconds with fractions. Nothing stores a duration. When the
data is looked at, a span's time is its end minus its start, and the time
*between* two spans (the bus transit, the inbox wait, the thread handoff)
is the next span's start minus this span's end: the hop. In dev mode a small
background thread writes the stamps into the dev store (not the photo
catalog). The `<dev>` tab shows, per command, the spans and
the hops side by side with median, 95th percentile and worst case, and
graphs over time, so a slow `stack.set` during an import says *where* it was
slow: waiting for the writer, doing the change, in transit, or painting.

The first use is JW importing a big folder and dragging stacks. The
writer-wait span decides how urgent #45 (batched background catalog writes)
is.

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

### 3.1 The stamp format, and the first stamp

**One format everywhere: unix seconds as `f64`, with fractions**, from the
plain wall clock. Rust: `SystemTime::now().duration_since(UNIX_EPOCH).as_secs_f64()`;
the UI: `(performance.timeOrigin + performance.now()) / 1000` (microsecond
resolution; `Date.now()` is milliseconds). No monotonic anchoring, no
handling of a gap that comes out negative (JW): the analysis shows what the
stamps say.

`Message` gains one optional field, serialized when present:

```rust
/// Unix seconds with fractions, stamped by whoever started the command
/// (the UI on the key press or drop, an MCP tool, a test). None on facts.
#[serde(default, skip_serializing_if = "Option::is_none")]
pub initiated_at: Option<f64>,
```

- `ui/bus.js` `request()` sets it. A caller whose command was decided a
  little before the request (the `keydown` handler, the `drop` handler) may
  pass that moment: `Bus.request(topic, payload, { initiated })`. **Never
  `dragstart`** (review): a drag lasts as long as the hand holds it, and
  stamping there would measure the user, not the app, and swamp every
  median. The command is decided at the drop or the key press; that is
  where it begins.
- `bus_bridge::bus_request` copies it onto the `Message`.
- `Bus::request` fills it in when the sender left it empty (MCP, tests, Rust
  callers), so every request has one.

### 3.2 Log log events: one name, one stamp; spans and hops are pairs of log log events

**The intent** (JW, 2026-09-12, "go back to intent"): when a command feels
slow, know where the time went: waiting for the writer, doing the work,
sitting in a queue, or painting. Everything here serves that, so the record
is the simplest thing that does: **one row per log event**, an log event being a
named moment in a command's life with its timestamp. A span (JW's word for
a named interval of work) is the gap between two log events of one command, a
hop (the gap between two spans: bus transit, inbox wait, thread handoff) is
the same thing between a span's end log event and the next span's start log event.
Both are computed when the data is looked at (§3.5), never stored. A new
log event later is a new name, nothing else changes.

| Log log event (in order) | Meaning | Who records it |
|---|---|---|
| `initiated` | the key press, the drop, the tool call or the test began the command (not a drag's start, §3.1) | the sender |
| `input_handling` | the page's first listener got the key press or drop (Event Timing's processingStart). `initiated` is now the event's own timestamp, so `initiated`→`input_handling` is the **input delay**, the page's wait before it could answer (#762 O2b). Absent for a request no key press started | `ui/bus.js` |
| `sent` | the request was handed to the bus (UI: `invoke("bus_request")` called; Rust: `Bus::request` entered) | the sender |
| `received` | the receiver thread pulled it from its inbox | the bus |
| `prepared` | parsed, `enabled` checked, about to run | `execute` |
| `writer_requested` | `Catalog::writer()` called for the first time | the catalog (thread-local slot while a command is open) |
| `writer_acquired` | the lock held; the change starts | the catalog |
| `applied` | the transaction committed (`execute`'s `apply_change`, #526 B6, landed 306baf3) | `execute` |
| `readback_started` | `reply()` entered | `execute` |
| `readback_done` | the reply and facts are built (the stack snaps a `stack.set` returns) | `execute` |
| `handled` | the handler returned to the bus | the bus |
| `replied` | the `<topic>/done` or `/failed` reply delivered | the bus |
| `ui_received` | `settle()` saw the request's own reply | `ui/bus.js` |
| `ui_synced` | the screen's handler for the reply or the fact returned: model updated, repaint requested, no pixels drawn | the screen |
| `ui_paint_started` | the `requestAnimationFrame` callback ran | the screen, via `Bus.timing.painted(id)` |
| `ui_painted` | the frame after it (`requestAnimationFrame` twice; the second fires once the first frame is on screen) | the screen, via `Bus.timing.painted(id)` |

The spans the tab names from these pairs: **send** (`input_handling`→`sent`; `initiated`→`sent` when no key press started the request), the hop **input delay** (`initiated`→`input_handling`),
**receive** (`received`→`prepared`), **writer wait**
(`writer_requested`→`writer_acquired`), **apply**
(`writer_acquired`→`applied`), **readback** (`readback_started`→
`readback_done`), **reply** (`handled`→`replied`), **ui_sync**
(`ui_received`→`ui_synced`), **ui_paint** (`ui_paint_started`→
`ui_painted`); the hops are `sent`→`received` (bus transit and inbox wait),
`prepared`→`writer_requested`, `applied`→`readback_started`,
`readback_done`→`handled`, `replied`→`ui_received` (the bridge to the UI),
`ui_synced`→`ui_paint_started`. The three numbers JW asked about are the
spans writer wait, apply and readback. An log event that did not happen is
simply absent.

Plus per request: `ok` (`done` or `failed`) and `size`, an integer the
handler may report (`timing::size(n)`: photos flagged, stack members moved) so a
graph can tell 3 photos from 300.

The thread-local slot in the catalog crate keeps `catalog` free of any
dependency on the bus or the app: `execute` calls `catalog::timing::begin()`
before `run` and `catalog::timing::take()` after, and gets the
`writer_requested` and `writer_acquired` log events (the first acquisition) back.
Nothing is recorded when no slot is open (background chores on other threads
pay one thread-local read).

JW's word for one of these named intervals is **span** (N10, §8), and
**hop** for the gap between two; the code, the tables and the tab use those
two words and no other.

### 3.3 The collector: off the hot path, no bus messages

Only in dev mode (`DevSettings.dev_mode`; an `AtomicBool` the collector reads
per request, flipped when Settings save). **No bus facts** (JW, 2026-09-12:
nobody listens for them, and a fact exists for listeners): the bus receiver
loop hands its stamps for a finished request to the collector over a plain
`mpsc` channel (`timing::report(Stamps)`), and the UI sends its stamps with
one Tauri call, `timing_report` (N3), the way the UI already sends log
lines (`ui.log.add`). A `storylight-timing` thread merges the two halves by message id (a
60 s window; a request missing its UI half is written without it) and
inserts in batches of up to 100 requests or every 2 s. The dispatcher thread
and the receiver threads do no I/O for this. Off dev mode nothing is sent and
the thread sleeps.

### 3.4 The store: the dev store, shown in the `<dev>` tab

The dev store (`.git/storylight-dev.sqlite`, `crates/devtools`; JW,
2026-09-12: "Since it's only in dev I guess I would have put it in dev"),
two new tables (N5):

```sql
CREATE TABLE commands (
  id TEXT PRIMARY KEY,         -- the message id
  command TEXT NOT NULL,       -- photo.flag.set, stack.set, ...
  origin TEXT NOT NULL,        -- frontend | mcp | test | backend
  initiated_at REAL NOT NULL,  -- unix seconds, f64 (repeated here for the index)
  ok INTEGER NOT NULL,
  size INTEGER
);
CREATE TABLE stamps (
  id TEXT NOT NULL REFERENCES commands(id),
  log_event TEXT NOT NULL,     -- initiated | sent | received | ... (§3.2), any name
  at REAL NOT NULL,            -- same format as initiated_at
  PRIMARY KEY (id, log_event)
);
CREATE INDEX commands_by_command ON commands(command, initiated_at);
```

**One row per log event: its name and its timestamp**, tied to the command's
id. That is the whole record (JW: "a 'stamps' entry is basically an event
and its timestamp"). Spans and hops are pairs of log events chosen at analysis
time; a new log event is a new name, not a schema change. The dev store already has the
`<dev>` tab, the standalone server and the "every table shows in the tab"
rule, so the two tables join it (the server's `overview` does not need to
list them; the tab reads them through `dev_timings`, §3.5). Why not the
catalog: JW's rule (#554). Nothing is sacred: no migration; a "Clear
timings" button in the tab empties the two tables.

Retention: requests older than 30 days are deleted at app start.

### 3.5 The `<dev>` tab: spans and hops, median, p95, max, graphs

A new section (label N6) in `ui/devboard.js`, fed by one Tauri command
`dev_timings { command, since, span }` (N7) that returns, computed in Rust (a
`timing` module in the app; the store is the app's), for the chosen command
and window:

- **the table**: one line per **span** and one per **hop** (each a pair of
  log events from the list in §3.2, the later minus the earlier), in order, plus
  **end to end** (`ui_painted − initiated`, or `replied − initiated` when
  the UI half is missing): count, median, p95, max, in ms. Percentiles by sorting
  the column (nearest-rank); at the sizes involved (≤ 100 k requests) that is
  instant. A negative gap is shown as it is (JW).
- **the timeline**: x = `initiated_at`, y = the chosen span's ms, one dot per
  request, failures red; a canvas, drawn like `develop.js`'s histogram (no
  chart library; `drawHistogram` is the precedent).
- **the distribution**: a histogram of the chosen span, log-spaced buckets
  (1, 2, 5, 10, 20, 50, 100, … ms), with the median, p95 and max marked.
- **the stacked view**: for the last N requests, one horizontal bar each,
  segments coloured by span and hop in order, so the eye sees where the time
  goes without reading numbers.
- controls: command (a select of the ids seen), window (last hour, today,
  7 days, all), span (a span, a hop, or end to end); "Clear timings";
  "Export CSV" (the window's requests, one line per request with every stamp
  as a column, next to the store, for a Claude session to read).

The tab rule in `docs/app.md` holds: the tables are new dev data, so they are
shown; the dev checks in ui-smoke get one row for the section.

### 3.6 What is deliberately not here

- No MCP tool for the timings now. If a session needs the numbers it reads
  the CSV export or the SQLite file. A tool is a later request, not a plan
  item (JW: don't plan around future requirements).
- No alerting or budgets: `applog::perf`'s budgets stay as they are; this
  stores, it does not judge.
- No per-span stamps inside render or decode: those have their own perf
  lines and are not commands.
- No clock anchoring, no negative-gap handling (JW).
- JW's later idea on #554 (queues named by response-time budget) is a
  separate topic once these numbers exist.

## 4. Files

| File | Change |
|---|---|
| `crates/bus/src/lib.rs` | `Message.initiated_at`; `bus::clock::now() -> f64` (wall clock, one helper so every stamp is made the same way); `Bus::request` stamps `sent_at` and fills a missing `initiated_at`; the receiver loop stamps `received_at`, `handled_at`, `replied_at` and hands every stamp the handler left in a per-request slot, plus `ok`, to a `Bus::on_timed(fn)` sink the app installs (a channel send; no fact) |
| `crates/catalog/src/timing.rs` (new) | thread-local slot: `begin()`, `take() -> Vec<(name, f64)>` (the `writer_requested` and `writer_acquired` log events of the first acquisition); `Catalog::writer()` stamps it when a slot is open; its own two-line wall-clock helper rather than a dependency on bus |
| `app/src-tauri/src/commands/mod.rs` | `execute` records `prepared`, opens the slot, records `applied`, `readback_started`, `readback_done` (B6 split), reports `size`; passes the stamps to the bus's per-request slot |
| `app/src-tauri/src/bus_bridge.rs` | `bus_request` carries `initiated_at` and `sent_at` |
| `app/src-tauri/src/timing.rs` (new) | the collector thread (the bus sink and the `timing_report` Tauri command feed it), the two dev-store tables, `dev_timings`, `dev_timings_clear`, `dev_timings_export` commands, retention |
| `crates/devtools/src/lib.rs` | the `commands` and `stamps` tables in the store's schema (the standalone server creates them too, so one schema) |
| `app/src-tauri/src/devtools.rs`, `main.rs` | dev-mode flag into the collector's `AtomicBool`; register commands; start the thread |
| `ui/bus.js` | `request(topic, payload, { initiated })` stamps `initiated_at`/`sent_at`; `settle()` stamps the ui_sync span's start and, after the pending handler returns, its end; `Bus.timing.painted(id)` stamps the ui_paint span's start and end over two frames and sends the UI's stamps with `invoke("timing_report", …)` |
| `ui/library.js`, `ui/develop.js` | call `Bus.timing.painted(id)` after the repaint that answers a request they sent (stack drag, flag, develop.set) |
| `ui/devboard.js`, `ui/index.html` | the section (N6): table, timeline, distribution, stacked view, controls |
| `tools/ui-smoke/checks.js` | the dev-tab row for the section; `request` carries `initiated_at` |
| `docs/app.md`, `docs/async.md` | "Developer mode" gains the timings section and the store's path; the messaging doc gains `initiated_at` and the span/hop vocabulary |

## 5. Tests (fail first)

1. `a_request_carries_the_initiators_stamp_and_gets_one_if_it_had_none` (bus).
2. `the_bus_stamps_received_handled_and_replied_per_request` (bus; a handler that sleeps 20 ms: `handled − received ≥ 0.020`, every stamp in the one format, `replied_at` present on `done` and on `failed`).
3. `writer_wait_is_from_the_first_request_to_the_first_acquisition` (catalog; one thread holds the writer 50 ms, another's `writer_acquired − writer_requested ≥ 0.050`; a command that takes the lock twice reports the first pair only).
4. `execute_stamps_applied_before_readback_after_b6` (app; a `Run::Ops` command with a slow `facts()` puts the time between `readback_started` and `readback_done`, not before `applied`).
5. `the_collector_writes_one_commands_row_and_one_stamps_row_per_event_and_merges_the_ui_half_by_id` (app; one bus report and one `timing_report`, one request, one row per log event recorded; the UI half arriving first or second).
6. `off_dev_mode_nothing_is_reported_or_written`.
7. `dev_timings_returns_count_median_p95_max_per_span_hop_and_end_to_end` (known stamps → known gaps; nearest-rank p95 of 20 rows is the 19th; a hop is `start(seq+1) − end(seq)`; a negative gap is returned as it is).
8. `requests_older_than_thirty_days_go_at_startup`.
9. ui-smoke: `the dev tab shows the timings section with a table, a timeline, a distribution and the stacked bars`; `a flag press records ui_paint after ui_sync`.

## 6. Order of work

**T1 (1 day): stamp, spans, collector, store.** Bus field and the clock
helper; the catalog slot; `execute` stamps around B6's two halves
(`apply_change`, the transaction, then `reply()`; B6 is on main at 306baf3);
collector thread and store; tests 1–6, 8. Verify with the app: press P, rows
appear in the file (`sqlite3 timings.sqlite 'select * from stamps'`).

**T2 (½ day): the UI half.** `initiated_at`/`sent_at` from `request()`,
`settle()` stamps, `painted(id)` from the stack drag and the flag paint; test
9's second check.

**T3 (1 day): the `<dev>` tab.** `dev_timings`, the section, canvas graphs,
clear and export; tests 7, 9.

Then JW's measurement: import a big folder, drag stacks, open the tab on
`stack.set`. If the **writer wait** span dominates, #45's batching
(per-photo-scheduling.md Phase B, `CatalogSink`, ≤ 200 rows / 500 ms) is
next; if **apply**, a hop, or **ui paint** does, the fix is elsewhere and #45
can wait.

## 7. Order against #45 (the Code Reviewer asked)

#554 first, then #45. T1–T2 are a day and a half and produce the number that
says how urgent #45 is; #45 Phase B is several days and its design already
has the batching step (per-photo-scheduling.md §"Catalog rows are batched by
a writer", `CatalogSink`, 15–40 ms per batch), so #45 needs no new plan, only
the go once the numbers are in. T3 can run alongside #45 Phase A (the cheap
wins that need no decision).

## 8. Names for JW (candidates; the Code Reviewer numbers them into #537)

Decided by JW on 2026-09-12 unless marked open.

- **N1** the stamp field on `Message`: `initiated_at`.
- **N2** the store: the dev store (JW; the separate `timings.sqlite` file dropped).
- **N3** the UI's Tauri call for its stamps: `timing_report` (replaces the two bus facts, which JW asked about and nobody listened for).
- **N4** retired (was the UI's fact).
- **N5** the tables: `commands` + `stamps`; a stamps row is one log event (name + timestamp), per JW's "go back to intent" (2026-09-12): the simplest record that answers "where did the time go".
- **N6** the `<dev>` tab section label: "Efficiency" (JW).
- **N7** the Tauri command: `dev_timings`.
- **N8** the JS hook: `Bus.timing.painted(id)`.
- **N9** the span names as stored, each named for its own work: `send, receive, writer_wait, apply, readback, reply, ui_sync, ui_paint` (JW: the first is the sending, not "initiate"; the UI one is `ui_sync`, "front end gets message and preps for repaint but has not yet repainted", since "update might imply a repaint").
- **N10** the word for a named interval of work: **span** (JW, 2026-09-12: "batch", but `Op::Batch` and the batch run already use it, so his fallback "subset or span"; span, the tracing word). "Hop" for the gap between two spans.
