## Messaging, tasks, mutations and undo (MSG)

This area covers the bus (`crates/bus`, `bus_bridge.rs`, `ui/bus.js`), the mutation receivers and undo history (`app/src-tauri/src/mutations/`), the task registry and health gate (`tasks.rs`, `health.rs`, `crates/metrics`), and the app log. The request/reply design works, and the per-topic receivers and undo conflict checks hold up in normal use. Most problems come from ordering and blocking at the edges. Fix these first: **MSG-1** (sync window-thread writes wait on the catalog writer while a sidecar seed holds it; tracked for ordering only, the blocking is new), **MSG-2** (undo/redo run on different receiver threads from the edits they undo, so Ctrl+Z can overtake them), **MSG-5** (an undo step that errors is never removed and blocks every older step in its scope; a collection relink triggers it), and **MSG-9** (Reset to drafts commits the delete before the re-cluster, so a failed scan loses kept piles with no undo). The docs for this area also lag the code: several files still describe the bus as broadcast-only and the health gate as unbuilt (MSG-10, MSG-14).

### MED

**MSG-4 · The Ctrl+Shift+M panel stringifies and keeps every message payload from startup, even when never opened** — perf · CONFIRMED · found by U26, S08, P02 (×3)
- **Where:** `ui/bus.js:340` (also `ui/bus.js:174`, `ui/bus.js:225-238`, `app/src-tauri/src/mutations/pile.rs:79`, `pile.rs:130`, `mutations/order.rs:48`)
- **What:** A `Bus.on("")` subscriber registered at load runs `JSON.stringify` on every payload, on the webview's main thread, and keeps the string in a 500-entry ring buffer whether the panel is open or not. Pile replies (`pile/update/done`, `pile/order/done`, `pile/reset/done`) carry the whole collection's groupings, about 200 B per frame.
- **Scenario:** Estimated: on a 2,000-frame collection each pile reply is about 400 KB. That costs about 1-4 ms of stringify per edit, and 100 edits retain about 40 MB. At the 500-entry cap the worst case is about 200 MB of strings nobody reads.
- **Fix (recommendation):** Buffer only topic, origin, time, id, reply_to and a truncated payload preview; or stringify only while the panel is open; or cap the buffer by bytes.
- **Verifier:** Confirmed that `addRecord` pushes into the ring regardless of panel state and that `bus_bridge.rs:50-54` forwards replies; the size per frame is fair, the MB retention depends on traffic mix, and memory is the main cost.

**MSG-5 · A history entry whose step errors is never removed and blocks every older entry in that scope** — error-handling · CONFIRMED · found by U27, S09, P-C1 (×3)
- **Where:** `app/src-tauri/src/mutations/history.rs:171` (also `history.rs:105`, `:125`, `:138`, `:189`, `:191`, `:212`, `:239`, `:252`, `:276`; `crates/catalog/src/lib.rs:1286-1318`, `lib.rs:2751`; `app/src-tauri/src/ingest_cmds.rs:175`; `ui/library.js:2347-2356`)
- **What:** `step()` removes a stale entry as a Conflict, but any Err (a `collection_row` failure, `changes` JSON that no longer parses, a topic with no undo arm) rolls back and leaves the entry on top. Every later Ctrl+Z hits the same entry, so all older entries in the scope are unreachable. `collection_relink` re-roots photos, develop edits and recents but not `last_change`, `history.changes`, names keys or `cover_path`, which makes this reachable from the UI. A flag entry from before a relink passes its check and `set_flag` inserts a new photos row at the old path while reporting 'applied'.
- **Scenario:** The user restacks frames, then relinks the moved collection from the import screen. Ctrl+Z on the pile edit: the pile snapshots still match (uuid-keyed), then `collection_row(old path)` fails with 'collection not registered'. The reply is 'undo failed', the entry stays, and library undo is stuck for good. A prune of an excluded collection with a Reorder entry wedges it the same way (rarer).
- **Fix (recommendation):** Remove an entry that cannot be applied, conflict or error, and report it as dropped, as Conflict does. Inside `collection_relink`, re-key `last_change` and history paths, or drop the moved collection's entries.
- **Verifier:** Confirmed the step runs inside one transaction, any `?` skips `history_remove`, `history_undo_next` returns the same top entry again, and relink is reachable via `main.js:778`; the flag variant also holds.
- Also covers MSG-40 (an older build hits an entry with an unknown topic or a payload shape it can't parse and is stuck the same way). Its verifier notes the reach there is narrow: the schema-version check blocks newer catalogs, so it needs builds between 921155d and 47e99c8 or a future payload change without a schema bump; LOW on its own.

**MSG-7 · Mutation requests still queued at quit are lost: Exit flushes sidecars but never drains the bus receivers** — data-safety · CONFIRMED · found by S04
- **Where:** `app/src-tauri/src/main.rs:1757` (also `crates/bus/src/lib.rs:437-462`, `main.rs:1319-1321`, `ui/library.js:2234`)
- **What:** `bus_request` returns once the request is queued; the mutation commits later on its receiver thread. `RunEvent::Exit` drains sidecars and rotates the backup, then the process exits, without waiting on the receiver inboxes. A request still queued or in flight never reaches the catalog.
- **Scenario:** The user presses X on the last frame and quits while the writer is busy (a seed or an import transaction). The `flag/set` request is still in the inbox when the process exits; on relaunch the frame is unflagged though the UI painted it rejected. Hypothesis, not verified: the drain and VACUUM INTO run with the single-instance guard held, so a relaunch in those seconds may be deflected to a process with no window.
- **Fix (recommendation):** On ExitRequested, send a barrier request to each mutation receiver (or `bus().call` with a timeout) and wait for it before the final drain.
- **Verifier:** Confirmed no barrier, no ExitRequested/CloseRequested handler, and the event loop exits after Exit; needs a busy writer at quit, so less common; the single-instance sub-claim was not verified.

**MSG-8 · The undo tool has no 'expected step' guard: check-then-undo races the user's own edits** — data-safety · CONFIRMED · found by S11
- **Where:** `app/src-tauri/src/mcp.rs:297` (also `skills/storylight/SKILL.md:90-91`, `crates/mcp-proxy/tools.json:457`)
- **What:** MCP undo/redo act on whatever is newest in the scope when the request lands. The skill tells the assistant to check `list_history` first, which leaves a window of model think time in which a user edit becomes the newest step.
- **Scenario:** The assistant sees its own 'Claude: Reject 12 frames' on top and decides to undo. During 5-30 s of thinking the user presses P on a frame. Undo reverses the user's pick, not the rejects. If the user keeps culling, the pick can't be redone.
- **Fix (recommendation):** Give undo/redo an optional `id` (the `list_history` id the caller means); the receiver refuses with 'the newest step is now X' if it isn't on top. Make the skill always pass it.
- **Verifier:** Confirmed `mcp.rs:297-302` sends only `{scope, actor}` and the `last_change` check only guards same-photo overwrites; JW's 'Ctrl+Z undoes the last entry whoever made it' covers keyboard semantics, not this race.

**MSG-10 · README/ARCHITECTURE describe the bus as broadcast-only, with converting actions to it as future work; actions already run as request/reply mutations** — docs-drift · CONFIRMED · found by R03
- **Where:** `README.md:246` (also `README.md:195`, `ARCHITECTURE.md:70`, `crates/bus/src/lib.rs:1`, `:13`, `:53`, `app/src-tauri/src/mutations/mod.rs:1`, `docs/architecture/shell.md:69`)
- **What:** README:245-250 calls the bus 'alive only' and says converting the actions is 'what's next'; ARCHITECTURE:70 says the same; the bus crate header says 'There is no addressing and no reply'. The same crate's Requests section and the mutations module show the opposite: each mutation topic has one receiver and replies `<topic>/done|failed`. `shell.md` omits `bus_request` from the command surface.
- **Scenario:** A builder adding a user action reads README, concludes actions are direct `#[tauri::command]` calls, and writes one. It bypasses receiver-side undo recording and the conflict check, so the action is not undoable.
- **Fix (recommendation):** Describe both delivery modes (broadcast facts; requests with one receiver and a reply) in README:245-250, ARCHITECTURE:70 and `crates/bus/src/lib.rs:1-16`, pointing at `app/src-tauri/src/mutations/`. Add `bus_request` to `shell.md:69-72`.
- **Verifier:** Confirmed each quoted line and that `bus_request` is registered at `main.rs:1706` but missing from shell.md.

**MSG-11 · Scan resume goes to whichever collection is open when the request finishes, so a scan can stay paused forever** — concurrency · CONFIRMED · found by U06
- **Where:** `ui/library.js:615` (also `ui/library.js:527-530`, `:608`, `:2686`, `:2712`, `app/src-tauri/src/library_cmds.rs:659-701`)
- **What:** `pauseBackground` reads `openCollection` at call time. `pileUpdate` pauses collection A, awaits the request, then resumes `openCollection` in `finally`, which may now be B or null (no resume sent). The backend scan waits for a resume addressed to its own path and has no timeout.
- **Scenario:** Merge two piles during A's scan and click the Library crumb or another collection before the reply arrives (milliseconds normally, seconds if the writer is held by a seed). A's scan stays 'Grouping A' in Tasks, re-entering A adopts the parked scan, and the post-grouping chores don't run. Per the verifier, the next pile edit made in A sends pause/resume for A and frees it, so it is stuck until then, not until restart.
- **Fix (recommendation):** Pass the captured path into `pauseBackground` so pause and resume use the same path. Consider a backend pause lease that expires after a few seconds (see MSG-50).
- **Verifier:** Confirmed `openCollection` is reassigned at `:425`/`:732` while the request is awaited, and the workers spin on `while pause.load()` with no timeout; the drag path has the same bug.

**MSG-12 · Import is a minutes-long awaited invoke; after a page reload its result and its completion are lost** — sequencing · CONFIRMED · found by S01
- **Where:** `ui/main.js:948` (also `ui/main.js:885-895`, `:967-978`, `app/src-tauri/src/ingest_cmds.rs:231-379`, `CONTRIBUTING.md:370-373`)
- **What:** `ingest_import` is one awaited invoke for the whole copy (option (c) in CONTRIBUTING 6b); only that promise gets the final record. After a reload mid-import the record has an empty `imported_at`, so the card reads 'This import didn't finish' with live buttons while progress events paint bars on it. On 'done' nothing rescans unless the key is in `resumed`, so the card sits at 'N of N — finishing…'.
- **Scenario:** Start a 2,000-file import, then reload the UI (dev reload, WebView2 crash recovery, Ctrl+R). Bars move on an 'unfinished' card with Finish import clickable; when the copy ends the card stays unfinished until a manual Rescan.
- **Fix (recommendation):** Send the import as a bus request to one import receiver that publishes `import/progress` and `import/done {key, record, outcome}`, and update the UI from `import/done` whoever started it. On load, ask the backend which keys are running rather than inferring it from an 'already importing' error.
- **Verifier:** Confirmed the reload path renders the unfinished card and no rescan runs on 'done'; the IMPORTING guard prevents a double copy, so it is stale UI only.

**MSG-14 · Health and gate docs say the gate doesn't exist and that latest() and Class::Action have no callers** — docs-drift · CONFIRMED · found by P-C5, U25, X07, S08, P07, R01, R05, S01 (×8)
- **Where:** `app/src-tauri/src/health.rs:45` (also `health.rs:9-15`, `:34-35`, `:44-48`; `app/src-tauri/src/tasks.rs:36-38`, `:234-241`, `:249`, `:259-264`, `:337-341`, `:548-593`, `:560`, `:618`; `app/src-tauri/src/ingest_cmds.rs:292`; `crates/metrics/src/lib.rs:21`)
- **What:** `health.rs` says the service 'does not throttle anything' and that `latest()` has 'No caller yet' (with `#[allow(dead_code)]`), but `tasks::gate` and `tasks::pace` call it. `tasks.rs:234-238` says health-gating is 'Deliberately NOT here yet', 300 lines above `gate()`. The `Class` doc says it 'only annotates' and 'Action has no producer yet', but `gate()` branches on `Class::Action` and import is an Action. `tasks.rs:337-341` still describes the scheduler as future work.
- **Scenario:** A builder changing the health sample cadence trusts 'no caller' and doesn't realise chore admission and import pacing depend on `latest()` being fresh. Another marks a user-waited job as Chore believing Class is decorative, and it then waits at red.
- **Fix (recommendation):** Rewrite these comments to describe the gate and pace as built (actions skip the gate, chores are gated per resource), state that `latest()` must stay fresh while any task is pending, and drop the stale `allow(dead_code)`s.
- **Verifier:** Confirmed every cited line contradicts `tasks.rs:548-593` and `ingest_cmds.rs:292`; raised to MED as misleading docs on load-bearing code.
- Also covers MSG-15 (the same stale `Class`/`Resource`, 'only annotates' and 'no producer' comments in tasks.rs, reported separately at LOW).

### LOW

**MSG-16 · run_blocking tasks cannot report progress; the Tasks panel shows '0 / 0' with an empty bar for every pass** — ux · CONFIRMED · found by P07, U25, S08 (×3)
- **Where:** `app/src-tauri/src/tasks.rs:638` (also `library_cmds.rs:1230`, `:1270`, `:1335`, `ingest_cmds.rs:285-305`, `:363`, `crates/library/src/lib.rs:1494-1500`, `ui/main.js:1283-1291`, `library_cmds.rs:537-570`, `mutations/mod.rs:79`)
- **What:** The closure given to `run_blocking` never receives its task id, so it cannot call `tasks::progress`. The four chores routed through it pass `total: 0`, and the panel renders '0 / 0' with a 0% bar. `collection_quality_progress` counts frames but is handed a throwaway counter. Import shows '0 / N' for the whole copy. A chore parked in `wait_for_scans` shows 'running 0 / 0', not 'waiting'. The reset re-scan registers no task at all.
- **Scenario:** Every collection open lists 'Sharpness X', 'Reading camera info X' and 'Analyzing photos X' as '0 / 0' for tens of seconds, then they jump to done; the post-import analysis shows no progress for about 10 minutes.
- **Fix (recommendation):** Pass a progress handle into the closure and let the total be set from inside; feed `collection_quality_progress` and per-frame counters; show an indeterminate state when total is 0.
- **Verifier:** Confirmed all four `total: 0` sites, the UI rendering, and the import '0 / N'; LOW because no data is wrong.

**MSG-17 · Logger never rotates: a session that crosses midnight keeps writing the startup day's file; retention keeps 6 days, not 5** — correctness · CONFIRMED · found by S08, U25 (×2)
- **Where:** `app/src-tauri/src/applog.rs:50` (also `applog.rs:5-17`, `:39-46`, `:64`, `:71`, `docs/architecture/data.md:40`)
- **What:** The sink is opened once in `init()` and `write()` never checks the date, so 'one file per day' holds only per launch. Prune runs only at startup and judges by filename date. `cutoff = today - 5` with `d < cutoff` keeps 6 dated files, not `RETENTION_DAYS = 5`.
- **Scenario:** The app starts at 16:20 on 08-30 and runs through 08-30; every 10-09 line lands in `storylight-2026-08-30.log`, and `storylight-2026-08-30.log` is empty or holds only a later launch.
- **Fix (recommendation):** Reopen the sink in `write()` when the date changes; make the retention comparison match the stated days.
- **Verifier:** Confirmed `init()` opens once, `write()` has no date check, and prune keeps 6 files.

**MSG-18 · Health::gate_min is named as the gate but is documented as explicitly not the gate** — naming-drift · CONFIRMED · found by U25, U33 (×2)
- **Where:** `crates/metrics/src/lib.rs:156` (also `app/src-tauri/src/health.rs:99`, `:133`, `:148`, `docs/design/task-system.md:468`, `crates/metrics/examples/health_check.rs:27`)
- **What:** Its doc says it is 'a status-badge readout, not a dispatch-gate rule', and review O1 says the global minimum must never be the gate (the real gate is `tasks::gate_score`, per resource). The name says otherwise.
- **Scenario:** A builder writing an admission check calls `health.gate_min()` and reintroduces global-min gating, so a red GPU throttles a catalog write.
- **Fix (recommendation):** Rename to `overall()`/`badge()`; update health.rs and task-system.md:468.
- **Verifier:** Confirmed the doc and the badge-only users; primary location is metrics/lib.rs:156.

**MSG-19 · Bus fact topics don't follow one pattern: collection/cover, develop/saved and develop/changed** — naming-drift · CONFIRMED · found by R05, S08 (×2)
- **Where:** `app/src-tauri/src/mutations/cover.rs:15` (also `main.rs:1028`, `main.rs:1597`, `mutations/develop.rs:24`, `flag.rs:16`, `pile.rs:29`, `order.rs:46`, `ui/bus.js:11`, `:15-17`)
- **What:** Mutation facts are `<noun>/changed`, but the cover's fact is `collection/cover`. `develop_save` publishes a second fact, `develop/saved`, which nothing in the UI subscribes to.
- **Scenario:** A subscriber written by pattern (`cover/changed`) never fires; two Develop facts exist for one edit and only one carries it.
- **Fix (recommendation):** Rename `collection/cover` to `cover/changed` (with `ui/library.js:593` and `tools/ui-smoke/checks.js:462`); drop `develop/saved` once `develop_save` goes.
- **Verifier:** Confirmed the topic names and that only `develop/changed` is consumed (`ui/develop.js:1710`).

**MSG-20 · Shared mutation helpers (actor_of/actor_name) live in flag.rs; every other mutation imports flag for them** — refactor · CONFIRMED · found by R01, U27 (×2)
- **Where:** `app/src-tauri/src/mutations/flag.rs:130` (also `flag.rs:136`; call sites in `cover.rs:38`, `:70`, `develop.rs:61`, `:92`, `history.rs:69`, `name.rs:46`, `:82`, `order.rs:44`, `:69`, `pile.rs:76`, `:96`, `:122`, `:179`)
- **What:** `actor_of` and `actor_name` are generic request-envelope helpers defined in the flag mutation; six other mutations import `flag` just for them. `actor_name` round-trips through serde_json to get a string the `Actor` enum already has.
- **Scenario:** A change to (or removal of) flag.rs breaks cover, develop, name, order and pile; readers don't look for envelope rules in flag.rs.
- **Fix (recommendation):** Move both to `mutations/mod.rs`, or to catalog as `Actor::from_payload` and `Actor::as_str()`; update the 13 call sites.
- **Verifier:** Confirmed 13 call sites and the serde round-trip; maintainability only.

**MSG-21 · history.rs header and LIBRARY doc are stale: Develop has moved in, scopes and payload are incomplete** — docs-drift · CONFIRMED · found by S09, U27 (×2)
- **Where:** `app/src-tauri/src/mutations/history.rs:4` (also `history.rs:3`, `:13`, `:30`, `:49-50`, `crates/catalog/src/lib.rs:405-406`, `:416-417`)
- **What:** The header says per-image Develop history is 'not moved here yet', but `scope_of` and the `develop::TOPIC` arm handle it. The payload doc omits the `image` key that `scope_of` reads first. LIBRARY is described as holding 'flags and pile edits' but also holds order, name, cover and reset entries. Catalog still says '"develop" later'.
- **Scenario:** A builder concludes Develop undo is routed elsewhere and adds a second path; an MCP author never learns that `{image: path}` selects a photo's history.
- **Fix (recommendation):** Update the header, add `"image"?` to the payload line, and list every topic in the LIBRARY doc.
- **Verifier:** Confirmed each stale line; LOW as internal comments.

**MSG-22 · Bridge deep-clones every message just to emit it** — perf · CONFIRMED · found by U26
- **Where:** `app/src-tauri/src/bus_bridge.rs:52` (also `crates/bus/src/lib.rs:481`)
- **What:** `app.emit(BRIDGE_EVENT, m.clone())` deep-copies the payload on the single dispatcher thread; `&Message` already satisfies `emit`'s bounds.
- **Scenario:** Estimated: a 2,000-frame pile reply (about 400 KB) costs about 0.5-1 ms to clone, delaying every later delivery.
- **Fix (recommendation):** Pass `m` by reference.
- **Verifier:** Confirmed the clone is avoidable; serialization inside emit costs more, so the gain is minor.

**MSG-23 · `Bus.publish` / `bus_publish` have no callers but keep a window-thread exception and are documented as the two-way path** — refactor · CONFIRMED · found by U26
- **Where:** `app/src-tauri/src/bus_bridge.rs:87` (also `ui/bus.js:113-120`, `app/src-tauri/src/sync_commands.rs:12`, `bus_bridge.rs:18-21`, `docs/async.md:234`, `docs/architecture/shell.md:71`)
- **What:** Nothing in `ui/` or `tools/` calls `Bus.publish`, so `bus_publish` is never invoked, yet it holds a 6b sync allow-list exception and is described as what makes the bus two-way. The live frontend-to-backend path is `bus_request`.
- **Scenario:** A reviewer auditing the 6b list must justify an unused synchronous command; a reader believes UI facts reach Rust subscribers through it.
- **Fix (recommendation):** Delete `Bus.publish`, `bus_publish` and the allow-list entry, or keep it deliberately and say it is unused; name `bus_request` as the live path in the bridge docs.
- **Verifier:** Confirmed `.publish(` appears only at its definition, and the command is still registered, allow-listed and documented.

**MSG-24 · MCP server thread starts before mutation receivers are registered, despite the comment** — sequencing · CONFIRMED · found by U13
- **Where:** `app/src-tauri/src/main.rs:1654` (also `main.rs:1656-1658`)
- **What:** The comment says receivers are registered 'before anything can send one', but `mcp::serve_pipe` is spawned first. A relay already waiting can connect and send `update_frame` in the gap.
- **Scenario:** The relay connects the moment the pipe is up and calls `update_frame`; the `flag/set` fails with `RequestError::NoReceiver`. Estimated window: milliseconds at most.
- **Fix (recommendation):** Call `mutations::init(catalog.clone())` before spawning the MCP and sidecar threads.
- **Verifier:** Confirmed the order; it fails cleanly and nothing is lost.

**MSG-25 · The 'restore last_change after a step' match is copied six times across history.rs and develop.rs** — refactor · CONFIRMED · found by U27
- **Where:** `app/src-tauri/src/mutations/history.rs:127` (also `history.rs:179`, `:203`, `:230`, `:265`, `mutations/develop.rs:148`)
- **What:** Every undo arm repeats the same `(redo, prev)` restamp match, the expected-message selection and the remove/set-state bookkeeping, and the checks already differ in shape.
- **Scenario:** Adding labels (next per messaging.md) means a seventh copy; one inverted arm silently breaks redo-after-undo for that type.
- **Fix (recommendation):** Factor `restamp(...)` and `expected_msg(...)` helpers and call them from each arm.
- **Verifier:** Confirmed six copies; no bug today.

**MSG-26 · A panic in a task is recorded as 'cancelled'; the panic message never reaches the registry or the log** — error-handling · CONFIRMED · found by U25
- **Where:** `app/src-tauri/src/tasks.rs:328` (also `tasks.rs:286`, `:669`)
- **What:** `Active`'s Drop always records `end(id, "error", "cancelled")`, including during a panic unwind. The panic text from the join error goes only to the caller, after the task is already settled.
- **Scenario:** rawler panics on a corrupt CR3 during a sharpness pass; the panel says 'cancelled' and the log has no panic message to diagnose from.
- **Fix (recommendation):** In Drop, use `std::thread::panicking()` to record 'panicked', or `catch_unwind` in the closure and `fail(id, message)` before re-raising.
- **Verifier:** Confirmed; no global panic hook routes panics to applog.

**MSG-27 · Gate tests never exercise gate() itself; the 'however long it waits' test loops over durations it never passes in** — test-gap · CONFIRMED · found by U25
- **Where:** `app/src-tauri/src/tasks.rs:706` (also `tasks.rs:548`)
- **What:** The test loops over durations it discards (`gate_action` takes only a Band). Nothing tests `gate()`: RedWaiter counting, `set_waiting` on/off, `gate/wait`/`gate/admit`, trickle-then-admit, or release on a band change.
- **Scenario:** A change that never calls `set_waiting(false)` leaves the panel stuck on 'waiting' and every test still passes.
- **Fix (recommendation):** Inject the health source and sleep into a `gate_with(...)` and test a red -> red -> yellow sequence; drop the no-op loop.
- **Verifier:** Confirmed no test calls `gate()`; RedWaiter is RAII so a forgotten drop is less likely, but the gap is real.

**MSG-28 · Stale comments in the bus files describe a design that has moved on** — docs-drift · CONFIRMED · found by U26
- **Where:** `crates/bus/src/lib.rs:7` (also `lib.rs:22-26`, `:406-408`, `:542-543`, `app/src-tauri/src/bus_bridge.rs:19-21`, `ui/bus.js:123-124`)
- **What:** `lib.rs:7-9` says the scheduler gate 'will later plug into' the bus; it exists and publishes `gate/wait`/`gate/admit`. `lib.rs:22-26` and `:406-408` describe a 'bounded channel' that can be 'momentarily full', while `:542-543` says it is unbounded with an atomic soft bound. `bus_bridge.rs:19-20` still says 'later, backend reactors'.
- **Scenario:** A reader 'fixes' the channel back to a `sync_channel`, which would make replies droppable.
- **Fix (recommendation):** Reword to the current mechanism: unbounded mpsc with a counted soft bound for broadcasts, request/reply built in, gate in tasks.rs.
- **Verifier:** Confirmed the lib.rs and bridge lines; the `ui/bus.js:123-124` sub-claim is weak (invoke posts in call order), and `:170-171` is not stale.

**MSG-29 · last_change.path holds non-path keys (pile:, cover:, order:), and cover::key lowercases inline with Unicode to_lowercase** — naming-drift · CONFIRMED · found by S10
- **Where:** `crates/catalog/src/schema.rs:633` (also `crates/catalog/src/lib.rs:407-413`, `mutations/cover.rs:18-19`, `pile.rs:33-35`, `order.rs:22-24`)
- **What:** The column and API are named `path` and run `pathkey::canon`, but most users store subject keys like `pile:<uuid>`. `cover::key` lowercases with `.replace('\\','/').to_lowercase()`, the inline full-Unicode lowercasing pathkey.rs forbids; `order::key` uses `canon` for the same kind of key.
- **Scenario:** A future caller builds the cover key with `pathkey::canon` for a folder under '…/Übung'; it differs from `cover::key`, so the conflict check never matches and every cover undo is dropped as stale.
- **Fix (recommendation):** Rename the column and parameter to `subject`/`key`; build `cover::key` with `pathkey::canon`.
- **Verifier:** Confirmed; today set and undo both use `cover::key`, so there is no live mismatch, only a future-caller risk.

**MSG-30 · Health detail strings cut GiB to whole numbers ('0 / 15 GiB free')** — ux · CONFIRMED · found by U33
- **Where:** `crates/metrics/src/lib.rs:298` (also `lib.rs:347-348`)
- **What:** Memory and storage details use integer division by `1<<30`, while the memory score's knees are at 0.5 and 4.0 GiB, so the shown number and the score can disagree.
- **Scenario:** With 0.95 GiB free the health dropdown reads '0 / 15 GiB free'; 3.9 GiB reads '3 GiB'.
- **Fix (recommendation):** Format with one decimal.
- **Verifier:** Confirmed; display only.

**MSG-31 · A relative working_path never matches a disk, so storage health reads Unknown (the example's default '.', the app's fallback)** — correctness · CONFIRMED · found by U33
- **Where:** `crates/metrics/src/lib.rs:335` (also `crates/metrics/examples/health_check.rs:16-19`, `app/src-tauri/src/main.rs:1516`)
- **What:** `Path::starts_with` is lexical, so '.' never matches a mount point like 'C:\'. Storage becomes Unknown, which is excluded from every score.
- **Scenario:** `cargo run --example health_check` with no argument always prints storage Unknown, defeating the #47a calibration harness for disk. If `app_local_data_dir` fails, the app passes '.' and a nearly-full disk never shows in health.
- **Fix (recommendation):** Absolutise the path in `Monitor::new` before matching.
- **Verifier:** Confirmed; the app fallback is rare, the example case always happens.

**MSG-32 · metrics crate docs contradict the code: colour table, 'rounding', a nonexistent raw field, 'no gate yet', and a 'not-yet-written' DXGI backend** — docs-drift · CONFIRMED · found by U33
- **Where:** `crates/metrics/src/lib.rs:8` (also `lib.rs:16-17`, `:21-24`, `:50-51`, `:124-127`, `:329`, `crates/metrics/src/gpu.rs:87-88`, `app/src-tauri/src/health.rs:9-15`, `:45-48`, `docs/design/task-system.md:448`)
- **What:** The table gives score 4 as green but `band()` returns Teal for A. Docs say letters come 'by rounding' but they come from `storylight_grade` thresholds (0.6 is an F, not a D). The Metric doc promises a `raw` field that doesn't exist. The scheduler is called 'a later piece of work'. `score_working_disk` is said to use free fraction only, but takes the better of fraction and absolute GiB. NullProbe is 'the stand-in for the not-yet-written DXGI backend', which exists.
- **Scenario:** A builder recalibrating thresholds (#47a) looks for raw readings and finds only a formatted string; another writes UI that expects 0.6 to read D/orange.
- **Fix (recommendation):** Fix the table and the 'rounding' wording, add raw fields or drop the sentence, point scheduler text at `tasks::gate_score`, and fix the disk and NullProbe docs.
- **Verifier:** Confirmed each mismatch at the cited lines.

**MSG-33 · Message panel never shows the UI's own requests, contrary to its comment and docs** — correctness · CONFIRMED · found by U26
- **Where:** `ui/bus.js:130` (also `ui/bus.js:168-172`, `docs/async.md:303-306`, `app/src-tauri/src/bus_bridge.rs:51`, `crates/bus/src/lib.rs:481`)
- **What:** `Bus.request` never dispatches locally, and the bridge does not forward Frontend-origin messages back, so UI requests never reach the panel buffer; only their replies do. Rows also drop `id` and `reply_to`.
- **Scenario:** Debugging a P keypress, JW sees `flag/set/done` with no `flag/set` and no id, and can't tell which request a failed reply answers.
- **Fix (recommendation):** Record outgoing requests in the panel buffer from `Bus.request`; show id and reply_to per row.
- **Verifier:** Confirmed the request path never dispatches locally and the record keeps only topic, origin and payload.

**MSG-34 · JS `Bus.on` is prefix-only, but its docs claim exact-topic matching and exact parity with Rust** — correctness · CONFIRMED · found by U26
- **Where:** `ui/bus.js:17` (also `ui/bus.js:11`, `:83`, `crates/bus/src/lib.rs:252-254`, `:457`)
- **What:** The header says JS 'mirrors the Rust side exactly' and that `Bus.on("scan/done")` takes just that topic, but dispatch is `startsWith` only and there is no Exact filter. A subscriber to a request topic also receives its `/done` and `/failed` replies.
- **Scenario:** A builder writes `Bus.on("pile/update", repaint)`; it also fires on every `pile/update/done` reply with a different payload shape, repainting twice per edit.
- **Fix (recommendation):** Add exact matching (e.g. `Bus.onExact`), or correct the comments to say prefix-only.
- **Verifier:** Confirmed; current subscribers have no longer sibling topics, so the double-fire is hypothetical today; the doc mismatch is real.

**MSG-35 · Message panel ignores STYLE overlay rules: hidden under the Develop photo, and its Escape also leaves Develop** — ux · CONFIRMED · found by U26
- **Where:** `ui/bus.js:321` (also `ui/bus.js:251-252`, `:354-356`, `STYLE.md:64-74`)
- **What:** `openPanel`/`closePanel` don't call `suspendViewportForOverlay`, so over Develop the native viewport covers part of the panel. Escape closes the panel without stopping the event, so the window handler also runs `backToGrouping()`.
- **Scenario:** In Develop, Ctrl+Shift+M opens a partly hidden panel; clicking a row then pressing Escape closes the panel and also leaves Develop.
- **Fix (recommendation):** Call `suspendViewportForOverlay` on open/close as the Tasks panel does; `preventDefault` and `stopPropagation` in the Escape branch.
- **Verifier:** Confirmed; the handler that leaves Develop is `ui/library.js:3252`, not `develop.js:1075` as first cited.

**MSG-37 · Naming a draft pile is two requests, so one gesture makes two undo entries and can half-apply** — correctness · CONFIRMED · found by S03
- **Where:** `ui/library.js:2980` (also `ui/library.js:2981-2985`, `:3047-3052`)
- **What:** Keeping a draft by naming it sends `pile/name` and then a separate `pile/update`; each records its own history entry in its own transaction.
- **Scenario:** The user names a draft 'Bride' and presses Ctrl+Z once; the pile goes back to draft but keeps the name. If the second request fails, the name is stored but the pile stays a draft, and the next Reset dissolves a pile the user named.
- **Fix (recommendation):** Have `pile/name` promote the pile to kept in the same transaction and history entry.
- **Verifier:** Confirmed two transactions and two history pushes ('Rename to "X"', then 'Keep pile "X"').

**MSG-39 · Resource and task names have drifted from what the work is** — naming-drift · CONFIRMED · found by P03
- **Where:** `app/src-tauri/src/tasks.rs:251` (also `tasks.rs:249-250`, `:342-344`, `:376`, `main.rs:1411-1414`, `library_cmds.rs:1226-1229`, `ui/library.js:1569`, `ingest_cmds.rs:361`)
- **What:** `Resource::GpuDecode` caps `thumb://` generation, which is a CPU JPEG decode, and `gate_score` maps it to GPU VRAM health. `IndexCpu` is documented as running on `index_pool`, but its chores run on `chore_pool`. The 'sharpness' task and 'Checking sharpness…' button now also cover tone, blown areas and person/face detection.
- **Scenario:** A builder adding a CPU thumbnail-like chore with GpuDecode gets held at red VRAM, not red CPU; the Tasks panel says 'Sharpness' while RT-DETR runs, so a slow pass is misattributed.
- **Fix (recommendation):** Rename GpuDecode to PreviewDecode (CPU-scored), document IndexCpu as 'index or chore pool', rename the quality task to 'Quality' or 'Analysing'.
- **Verifier:** Confirmed; no Spec uses GpuDecode today, so the gate mismatch is latent.

**MSG-41 · develop/set saves a full default edit when its payload fails to deserialize; develop_save rejects the same input** — data-safety · CONFIRMED · found by P-C3
- **Where:** `app/src-tauri/src/mutations/develop.rs:46` (also `develop.rs:57-63`, `main.rs:1020-1031`, `ui/develop.js:1662`)
- **What:** `normalize()` uses `from_value::<DevelopEdit>(v).unwrap_or_default()`, so a payload with a null or wrong-typed field becomes the default edit, which `set()` then writes and records in history. `develop_save` errors on the same input. The fail-open path is certain; the trigger is a hypothesis (no NaN source found in today's UI).
- **Scenario:** If a future slider produces NaN (sent as null), `develop/set` silently stores an all-default edit; the photo reopens with every slider at zero, and the history step's 'before' is also default, so undo doesn't restore it.
- **Fix (recommendation):** Return an error when either side fails to deserialize; keep `unwrap_or_default` only for the stored-row read in `step()`.
- **Verifier:** Confirmed `#[serde(default)]` covers missing fields only and `set()` writes unconditionally; the trigger is hypothetical.

**MSG-45 · One SLOW_REQUEST threshold for every receiver: Reset to drafts trips the bus health warning every time** — error-handling · PLAUSIBLE · found by U26
- **Where:** `crates/bus/src/lib.rs:102` (also `lib.rs:445-447`, `app/src-tauri/src/health.rs:76-95`, `mutations/mod.rs:43-46`, `library_cmds.rs:537-564`, `ui/bus.js:36`)
- **What:** Any handler over 500 ms counts as slow, and the health tick logs a WARN and publishes `bus/warning`. `pile/reset` runs a full `scan_now` on its receiver thread, so it likely exceeds 500 ms on any sizeable collection.
- **Scenario:** Estimated: Reset on 1,000 frames takes over 1 s; every reset then produces a 'slow requests' warning, which hides genuinely slow handlers. Hypothesis: on very large collections a reset could pass the UI's 60 s give-up and be reported failed while it still completes.
- **Fix (recommendation):** Per-topic slow budgets, or run the reset scan as a task and reply when it finishes.
- **Verifier:** Confirmed the single threshold and the work on the receiver thread; duration not measured, and fingerprints are cached on reopen.

**MSG-46 · The DXGI probe picks its adapter separately from the render device and never re-enumerates** — correctness · PLAUSIBLE · found by U33, P-C4 (×2)
- **Where:** `crates/metrics/src/gpu.rs:148` (also `gpu.rs:184-202`, `crates/pipeline/src/lib.rs:1384`, `crates/metrics/src/lib.rs:252`)
- **What:** `DxgiProbe::new` picks the adapter with the most dedicated VRAM once and caches it; wgpu picks its own adapter independently, and nothing re-enumerates or checks `IsCurrent()`.
- **Scenario:** Likely: on a hybrid laptop set to 'Power saving', wgpu renders on the iGPU while the probe watches an idle dGPU and reads 4.0. After a TDR or driver update, queries probably fail and GPU health stays Unknown until restart. Per the verifier, no Spec uses GpuDecode and `pace()` reads only CPU and memory, so today only the GPU readout goes stale.
- **Fix (recommendation):** Match the adapter LUID wgpu reports, or rebuild the probe (rate-limited) when a query fails or `IsCurrent()` is false.
- **Verifier:** Confirmed the one-time choice and no re-enumeration; behaviour on hybrid systems and after a TDR is untested.
- Also covers MSG-49 (the same probe held forever across a driver reset or update).

**MSG-47 · Health refresh touches every fixed and removable volume (including the card being imported) every 1.5 s, though only one disk is scored** — resource · PLAUSIBLE · found by U33
- **Where:** `crates/metrics/src/lib.rs:304` (also `lib.rs:251`)
- **What:** `Disks::refresh(false)` in sysinfo 0.33.1 re-enumerates every volume and queries volume info, disk-performance IOCTLs and free space for each, every 1.5 s. Only one disk's free space is used.
- **Scenario:** Hypothesis: during a card import the health thread keeps opening the card's volume device, which may collide with Safe Eject, and a slow card could stall the health thread so the gate reads a stale `latest()`. CPU cost on healthy drives is estimated well under 1 ms per volume.
- **Fix (recommendation):** Find the working disk once (re-list every minute or so) and refresh only that disk's storage.
- **Verifier:** Confirmed the sysinfo call chain; the Safe Eject collision and stall are unverified.

**MSG-48 · chore and index pools lower CPU priority only; I/O and memory priority stay normal** — perf · PLAUSIBLE · found by P-C4
- **Where:** `crates/library/src/lib.rs:383` (also `lib.rs:398-407`, `crates/pipeline/src/lib.rs:19-28`, `crates/library/src/subjects.rs:297`)
- **What:** 'Chores at lowest priority' is implemented only with `SetThreadPriority`, which changes CPU scheduling; I/O and memory priority stay Normal. Only `THREAD_MODE_BACKGROUND_BEGIN` lowers those.
- **Scenario:** Hypothesis, estimated: on a USB HDD with an analysis chore reading raws, opening a frame in Develop shares the disk about 50/50, adding roughly 300-600 ms to a 400 ms open.
- **Fix (recommendation):** Call `THREAD_MODE_BACKGROUND_BEGIN` in the chore-pool start handler; keep BELOW_NORMAL for the index pool; measure an open with a chore running, before and after.
- **Verifier:** Confirmed no background mode anywhere; reads happen only on a record miss, and the contention estimate is unmeasured.

**MSG-50 · Waits poll with sleep, and a pause left set parks a scan forever with ~66 wakeups/s per worker** — perf · PLAUSIBLE · found by P-C5
- **Where:** `crates/library/src/lib.rs:506` (also `lib.rs:376`, `library_cmds.rs:693`, `tasks.rs:575`, `main.rs:551`, `ui/library.js:608`)
- **What:** Scan pause (15 ms), `wait_for_scans` (50 ms), the scan ticker (80 ms), the red gate (250 ms, no limit) and `decode_ahead_wait` (15 ms) are sleep loops. The pause flag is cleared only by the UI's `finally` and has no lease.
- **Scenario:** Likely if the webview reloads between `pauseBackground(true)` and its `finally`: the scan never resumes, its index workers wake about 330 times a second on 12 cores (estimated), the Tasks entry stays 'running', and `SCANS_RUNNING > 0` also stalls every chore's `wait_for_scans`. The window is narrow and was not exercised.
- **Fix (recommendation):** Park on a Condvar or channel, give a pause a lease that auto-resumes unless renewed, and wake waiters on scan end and band change.
- **Verifier:** Confirmed every sleep loop and the leaseless pause; the reload scenario is unexercised.

### NIT

**MSG-51 · applog module doc counts 'Three buckets' then lists four; perf refers to 'bucket c'; error() keeps a stale allow(dead_code)** — style · CONFIRMED · found by U25
- **Where:** `app/src-tauri/src/applog.rs:4` (also `applog.rs:119`, `:134`, `app/src-tauri/src/render.rs:207`)
- **What:** The doc says three buckets and lists four (ui, proc, perf, sys); line 134 says 'bucket c' though buckets aren't lettered; `error()` is called from render.rs but keeps `allow(dead_code)`.
- **Scenario:** Exact mismatch between doc and code.
- **Fix (recommendation):** Say 'Four buckets', name the perf bucket, remove the allow.
- **Verifier:** Confirmed; render.rs calls `applog::error` in several places.

**MSG-52 · Test comments cite past reviews and commits (history in comments)** — comment-rule · CONFIRMED · found by U27
- **Where:** `app/src-tauri/src/mutations/history.rs:395` (also `history.rs:435`)
- **What:** '(review of the v14 entries tree)' and '(review of 47e99c8 #2)' record provenance, which belongs in commit messages.
- **Scenario:** Readers must dig up a review and a hash; the reference goes stale when code moves.
- **Fix (recommendation):** Delete the parentheticals, keep the behavioural description.
- **Verifier:** Confirmed both.

**MSG-53 · Dead or inconsistent bits in crates/bus: unused `dropped()`, fake helper test, silent subscribe on a poisoned lock** — style · CONFIRMED · found by U26
- **Where:** `crates/bus/src/lib.rs:527` (also `lib.rs:314-318`, `:517-519`, `:552-556`, `:600-606`, `:904-909`)
- **What:** `Bus::dropped()` has no callers; `collector()` exists only for a test that silences its unused warning; `subscribe` and `Subscription::drop` use `if let Ok` on the lock while other paths recover with `into_inner`; `broadcast`'s load-then-fetch_add makes the bound soft, undocumented.
- **Scenario:** A (unlikely) poisoned lock would silently lose a subscriber, the failure the dispatcher's own recovery avoids.
- **Fix (recommendation):** Delete `dropped()` and the collector helper/test, use `unwrap_or_else(|p| p.into_inner())`, document the soft bound.
- **Verifier:** Confirmed each; poisoning is unlikely in practice.

**MSG-54 · Comments narrate history (old mailbox, old bug, 'no longer', 'old fallback')** — comment-rule · CONFIRMED · found by U26
- **Where:** `crates/bus/src/lib.rs:870` (also `lib.rs:15-16`, `:29-30`, `:743`, `app/src-tauri/src/bus_bridge.rs:133`, `ui/bus.js:256-259`)
- **What:** These comments describe past designs and bugs rather than current behaviour. `lib.rs:870-873` ('no longer waits on a private channel') is also misleading, since `call` and `request_with_reply` still use one.
- **Scenario:** Mismatch with JW's comments-describe-current-only rule; the lib.rs:870 comment contradicts the live `Bus::call` API.
- **Fix (recommendation):** Restate each as current behaviour and move the history to commit messages.
- **Verifier:** Confirmed all cited comments; style only.

### Already tracked, still true

- **MSG-1 · Synchronous catalog writes on the window thread wait on the single writer mutex, which background work holds across file I/O** — HIGH · CONFIRMED · tracked as TODO #166(d) (ordering only) and CODE-REVIEW-FINDINGS #21 (sidecar parse cost). The blocking is **not** tracked: `record_recent_*`, `develop_save`, `keymap_set` and `ui_location_set` run on the window thread and wait on `Catalog::writer()` while `seed_dir_from_sidecars` holds it across reading and parsing every sidecar, on every open (`library_cmds.rs:1205`, `crates/catalog/src/lib.rs:2596-2689`). Likeliest trigger per the verifier: re-entering a collection (cached piles render while the seed reruns) and then opening a photo. Estimated freeze about 0.1-1 s warm, longer on cold or external drives. Fix order: parse sidecars before taking `writer()`, then add the sequenced async writer lane for #166(d). Found by S02.
- **MSG-2 · Undo/redo can overtake an earlier request: each mutation topic has its own thread, so P-then-Ctrl+Z is not ordered** — MED · CONFIRMED · tracked as TODO #166(d) (develop_save ordering only). The cross-topic race is new: `flag/set`, `develop/set` and `history/undo|redo` each run on their own receiver thread (`mutations/mod.rs:34-71`, `crates/bus/src/lib.rs:437-440`), and only the non-FIFO writer mutex orders them. Ctrl+Z can undo the previous step and the new edit then commits; in Develop the catalog and screen can disagree. `bus_bridge.rs:102-104`'s 'P then X' claim holds only within one topic. Fix: one library-scope inbox for mutations and undo (per-image inbox for Develop), or have the UI await in-flight requests before undo. Found by S08, U27, S09, X01, U26, P01, U17, S05 (×8).
- **MSG-3 · The health gate is checked once per whole-collection chore, so minutes of decode and detection run at red after one green admission** — MED · CONFIRMED · partly tracked as TODO #45/#46 (scheduler pass). `run_blocking` calls `gate()` once (`tasks.rs:652`); the per-frame loops check only `wait_for_scans`, so a 617 s analysis pass admitted at green keeps running at red and the red banner never fires. Fix: re-check the gate between frames. Found by S08, U25, S07, X07, P07 (×5). Also covers MSG-13 (same once-only gate, tracked as TODO #45/#46), which adds an untracked part: nothing reads battery/AC or foreground state, and chore threads use no `THREAD_MODE_BACKGROUND_BEGIN` or EcoQoS. Found by P-C5.
- **MSG-6 · The disk-full hold and banner can never trigger: no chore uses Resource::Io or CatalogWrite** — MED · CONFIRMED · tracked as DECISIONS-TO-REVIEW 2026-08-23 'A nearly-full disk stops disk work' (built, but unreachable). Every chore is `IndexCpu` and import is an Action, so `RED_WAITERS[Io|CatalogWrite]` stay 0 and `DiskFull` never fires (`tasks.rs:494-506`). Fix: gate disk-writing chores on storage, or record that the disk half is inert. Found by S08, U25 (×2).
- **MSG-9 · Reset to drafts deletes kept piles in its own commit before the re-cluster; a failed or interrupted scan loses them with no undo** — MED · CONFIRMED (the reproduce pass rated it HIGH; the context pass downgraded to MED) · partly tracked as TODO #168 (reset queued behind a running job). The commit order is not tracked: `reset_collection_structure` commits at `pile.rs:103`, and the history entry is pushed only after `scan_now` succeeds, so a drive unplugged mid-view or a quit during a cold-cache scan loses the kept piles with nothing to undo. Fix: push the history entry in the same transaction as the delete, or cluster first and swap piles in one transaction. Found by S08.
- **MSG-36 · Library Ctrl+Z can undo a change on another collection with no visible effect** — LOW · CONFIRMED · tracked as TODO #161 (open: undo feedback). JW's call. Found by S09.
- **MSG-38 · Every scan/ and task/ bus message is logged again through log_ui, a synchronous command on the window thread** — LOW · CONFIRMED · tracked as TODO #166(d) (log_ui still synchronous). `ui/main.js:165`; the JS line adds the payload, so it is not a pure duplicate. Found by P02.
- **MSG-42 · Chores parked at red pile up undeduplicated on blocking threads and are all released within one 250 ms step** — LOW · PLAUSIBLE · tracked as TODO #45 (per-resource queues). The duplicate-work and re-red effects are unmeasured hypotheses. Found by U25, S08 (×2).
- **MSG-43 · Hypothesis: 'sync commands run in the order the UI sent them' is load-bearing for P-then-X but unverified** — LOW · PLAUSIBLE · related to TODO #166(d) (sequenced queue for order-sensitive writes). Not traced through Tauri/wry; a sequence-number stress test would settle it. Found by U26.
- **MSG-44 · Reset to drafts re-clusters on the receiver thread with no progress or task, and doesn't coordinate with a running scan or concurrent edits** — LOW · PLAUSIBLE · related to TODO #168. No progress or task is confirmed; that a concurrent drag gets swept into the reset's undo is unverified. Found by S03.
