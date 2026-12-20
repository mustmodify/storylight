# How we code

The engineering standards and the working rules every change to Storylight follows. They put the principles into
practice: the principles themselves, JW's primary directives, are in [README.md](./README.md), under "For contributors", and where a
rule here seems to conflict with one, the principle wins. Code comments that say "principle 2" mean those.

The working rules keep the section numbers they had in CONTRIBUTING.md (§5 to §6c), so a comment citing "CONTRIBUTING
§6b" means §6b here. Each comes from a real mistake, named so you can judge when it applies, and says which principle it
serves. The development process (worktrees, the build script, landing) is @CONTRIBUTING.md; the agents' rules and roles
are @AGENTS.md; the system map is @ARCHITECTURE.md.

---

## Engineering standards

We can only elevate photography by excellence and efficiency in coding. Extra
time should be devoted to refactoring, creating efficient pipelines and
workflows, providing stakeholder visibility, creating reusable pieces,
verifying we have an efficient process. Specific practices we want to follow
are:

1. **The preview is worked out at the size you see.** An edit that treats each
   pixel on its own gives a screen-size preview that basically predicts the
   full-size result; one that looks at its neighbours depends on scale, which a
   smaller preview can't show. Export renders the same pipeline at full size, tile by tile (`export.rs`). Stage
   by stage: @docs/architecture/pipeline.md, "Working at the size you see".
2. **The graphics card is an implementation detail.** Other cards, or none,
   should be workable behind a narrow interface. What is built today:
   @docs/SPEC.md §3 (GPU) and §4 (P-4.6).
3. **A control looks the same on every screen.** Action buttons use `.btn`; choice buttons (tabs, groups, bands,
   segments) have three states, inactive, active and changed, drawn one way everywhere by their classes and CSS
   variables. A new control follows @docs/design/ui-conventions.md (JW, 2026-12-13).


---

# The working rules

**§5 and §6** keep us honest about what works, which every principle depends on. **§6a** serves principles 2 and 4: one
decode per image, and chores that yield. **§6b** is principle 1 made enforceable: the UI never waits, and anything that
blocks it needs JW's explicit permission. **§6c** is principle 5 made enforceable: every change is one command, so a
person, the keyboard and Claude all take the same path.

## 5. Run the code you changed

- **The UI is compiled into the binary, so front-end code can reach main
  without ever having run.** That has happened. Run **ui-smoke**
  (@tools/ui-smoke/README.md): `node tools/ui-smoke/build.js "$TMPDIR/ui-smoke.html"` (a temp path: the page does not belong in the checkout), open
  the file, read "N/M passed". It also checks that every command the UI calls
  is registered, and that every request topic has a receiver.
- **When you delete a DOM element, search for every remaining reference**
  (`$("id")`, `getElementById`, selectors). The deleted `#filename` element
  broke Develop twice. The 2026-08-23 fix removed one write and missed
  `stepDevelop`, which kept throwing on every arrow key for nine days
  (fixed in `00d1928`).
- **Use TDD, which means fail first** (JW, 2026-08-30). His words: "Write
  tests and see them fail before implementing. A test that doesn't fail first
  is useless." and "If you CAN NOT test find SOME way to measure / verify."
  This holds for every kind of test, Rust tests as well as ui-smoke checks.
  For a check on code that already exists, break the code on purpose and
  confirm that exactly the right assertion goes red.
- **Combine tests, and keep only as many edge cases as earn their place**
  (JW, 2026-08-30). His words: "Combine tests whenever feasible, and we do not
  need to commit fifteen assertions of basically the same rule but 15 edge
  cases. We do want to write that test, but we may decide that 3 edge cases
  are sufficient to keep, once we're ready to commit. This means tests have a
  primary value (verifying implementation) and a secondary value (verifying
  features generally do not break moving forward.)" So write all the edge
  cases while you build and see each one fail; fold and trim at commit time,
  never before a case has been seen failing. JW's clarification: "I said
  'keep only a few edge cases' but should have explicitly said 'and keep the
  happy path and typical case tests' just to avoid ambiguity." Trim edge
  cases only; the happy path and the typical cases stay.
- **Your deliverable to the Code Reviewer includes "things verified and
  how"** (JW, 2026-08-30): each thing you checked and what you did to check
  it (the test that failed first, the run, the measurement).
- **A check that can't be observed reports SKIP, not FAIL.** Example: animation
  frames don't run in a background tab. A flaky red teaches people to ignore
  the suite.
- **Prefer behavioural tests to tests that read source text.** A test that
  searched `mcp.rs` for `Some("name")` failed only once two branches met,
  because the code it was looking for was written another way. The replacement
  test calls each tool and cannot be fooled by how the code is spelled.
- **"Builds and tests pass" is not "works in the app."** Most recent work is
  marked *unverified in the app*. Keep saying so in commits and the todo until
  JW, or a real run, has seen it. Don't round "compiles" up to "done".

## 6. Say exactly what is true

- **Don't call anything a "gate"** (JW, 2026-09-06). His words: "stop using the
  word "gates" for approval / check / anything that prevents something or holds
  something or controls something. It means both too little and too much." It
  covers names in the code too (JW: "yes. I have no idea what those mean so
  they are bad choices."). Say the specific thing: waits for JW's approval,
  refuses, pauses, limits to N, checks.
- **A command's label says what changed**, not what was asked: the history and
  the log show it ("Pick 3 frames", "Rename to \"Dawn\"").
- **Don't overclaim what was converted.** In 2026-09 "the actions are converted
  to messaging" turned out to mean "announcements are published after direct
  calls". JW found out and was rightly disappointed. Name which paths really do
  the new thing and which don't.
- **Performance claims need a number and a mechanism.** "It adds a step" is not
  a cost. Measure before optimising: #27, a supposed N+1 query, measured
  2.83 ms and was closed as not worth doing.
- **The size of a well-understood process is not a cost** (JW, 2026-08-29).
  A big migration, a rewrite of many call sites, or a wide mechanical refactor
  is routine work, so don't weigh it against a design or steer toward the
  smaller change because of it. Compare designs on what they are. Size counts
  only when JW says it does.
- **If you don't know what JW meant, ask.** "Crop works, more needed" did not
  say what "more" was. Asking costs a sentence; guessing costs a feature he
  didn't want. Which decisions are yours and which are his:
  @README.md "Whose decision is it".
- **Number what you raise with JW and ask one question at a time**: @AGENTS.md, "Talking to JW".

## 6a. After adding a pass over images, review the whole sequence

A raw is big (an R5 file is about 45 MB, and its embedded JPEG is a 45 MP
decode), and a collection has hundreds or thousands of them. Each pass is
reasonable when it is added; nobody reviews them together, and they add up to
the same embedded JPEG decoded several times per frame (the trace of 2026-08-23,
fixed under #165, commit 5f1558f; `analysis::measure` is the one decode now).

So, whenever you add or change a chore that touches image files:

- **Map the sequence again.** For import, opening a collection, Develop and
  the grid: what reads which bytes, at what size, in what order, on which
  thread, through the throttle or not. Refactor at that point, not "later".
- **Decode once, derive everything.** If a pass needs the pixels, add it to the
  existing decode (`analysis::measure` in crates/library) rather than writing a
  new one. Store results under the one canonical path (`pathkey`), or the
  caches miss each other. Measure before folding work into a pass someone is
  waiting for: that is why the grouping scan stays thumbnail-only.
- **Cheap and needed first.** Header reads and what is on screen come before
  heavy analysis. Nothing someone is waiting for sits behind a chore.
- **Every decode of a third-party file gets the poison-file guards**
  (`looks_like_raw` and `catch_unwind`; see README "Lessons learned").
- **No synchronous work on the window's thread (JW's rule).** See §6b.

## 6b. Never do synchronous work on the window's thread

*Serves principle 1: the user experience takes precedence.*

**JW, 2026-11-21: "Anything blocking the UI requires explicit permission"**: his own yes, for that case, before it
lands. "The UI" is two threads: the window's (below) and the page's, which runs ui/*.js. Anything that keeps the page
from painting or answering a click counts too: a long synchronous loop in a handler, a layout per message, or background
work sending the page more messages than it can draw (the freeze of 2026-11-15, #945). Background work reaches the page
coalesced, a few messages a second at most.

JW has asked for this for weeks, and sessions kept adding synchronous
commands anyway, because a plain `#[tauri::command] fn` is the easy default
and nothing flags it. In Tauri v2 that plain command runs **on the window's
own thread**. While it runs, the window can't repaint, resize or take a
click, and every other command queues behind it.

Measured 2026-08-23 (`crates/pipeline/examples/thread_probe.rs`, RTX 2060,
a real CR3), time the window thread was blocked:

| What | Blocked |
|---|---|
| Histogram readback (after every slider drag settles) | ~96 ms, up to ~220 ms |
| GPU half of opening a photo | ~106 ms |
| A slider-drag render | ~3 ms (max 20) |
| Viewport move + resize + render | ~4.5 ms |
| Creating the viewport (first entry to Develop) | ~1 s |

(The histogram row is as of 2026-08-23. Since 2026-09-13, #574(c): the shader
counts into per-workgroup copies of the buckets, so the readback is ~10 ms
(p95 11) and a slider frame sent just behind one waits 11 ms (p95 12), from 87-106
(p95 126-204), with identical buckets; `thread_probe` shows both, and
`THREAD_PROBE_HISTOGRAM_DUMP` / `_COMPARE` check a shader change bucket for bucket.)

Handing the same work to another thread as a message costs under 0.01 ms of
the window thread's time, and the photo updates no slower.

So:

- **Every command is async** (`async fn`; a body that reads disk or the catalog runs through `tasks::blocking` or
  `tasks::run_job`, because `#[tauri::command(async)]` on a plain `fn` runs the body ON an async worker and is for
  bodies that finish at once), unless it is on the reviewed list in
  `app/src-tauri/src/window_thread_commands.rs` with its reason. A test fails on any
  other synchronous command, and on a listed one that is no longer
  synchronous. Adding to the list needs a reason a reviewer can check.
- **The window thread receives requests and passes them on.** It never does
  the work and never *waits* for it.
- **How to send work, in JW's order of preference** (2026-08-29):
  1. **Send and forget**: `publish` a message; whoever cares listens. For
     facts and for work any listener may pick up, where a lost message is
     recovered (re-sent, or re-derived on the next visit).
  2. **Direct message and forget**: `request` to the topic's one receiver,
     and don't wait; the result arrives later as its own message
     (`<topic>/done` / `<topic>/failed`, `reply_to` = the request id, or a
     message about the subject). For work exactly one owner must do and that
     must not be lost (requests are never dropped and run in order).
  3. **Anything that waits, blocks or locks** (`Bus::call`,
     `PendingReply::wait`, an awaited invoke of slow work): last resort, only
     where the caller truly can't continue without the answer (an MCP tool
     call, whose client is itself waiting; a test that must know when to
     assert), and never on the window thread.
  JW: "I'm ok with this but my preference is (a) send and forget (b) direct
  message and forget (c) anything resulting in waiting / blocking / locking."
  `Bus.request` in ui/bus.js sends with its own id (`promise.id`) and its
  promise settles when the receiver's reply message arrives; no Rust thread
  waits, and replies are never dropped by the bus (TODO #169). A reply missing
  for 10 s is logged; for 60 s, the request fails and is logged as an error.
  It is (b) when the UI holds nothing on that promise: it paints at once,
  repaints from the fact (`photo.flag.changed`, `stack.changed`, ...), and uses
  the promise only to put the paint back and say why when the request fails
  (`sendFlag`, `renameGrouping`, `setCoverFromFrame`, `sendOrder` in
  the Library's files, ui/library-base.js to ui/home.js). A screen skips the facts its own in-flight request caused by
  comparing the fact's `by` with the ids it sent. An `await Bus.request(...)`
  is (c) and needs the same justification as `Bus::call`; today that is
  `stack.set` and `stack.reset`, whose reply carries the groupings the screen
  needs next. They stay awaited until the facts carry the groupings (JW,
  2026-09-12: "keeping stack edits waiting for now").
- **"It's faster without messaging" must be measured, not assumed.** JW,
  2026-08-29: "the objection 'this will take less time if we do not use
  messaging' must be tested thoroughly. Much was done under that flag but
  turned out that wasn't true, messaging is VERY fast and blocking is VERY
  bad." Measured here: handing work to another thread as a message cost under
  0.01 ms of the sender's time (thread_probe), while one blocking histogram
  readback held the window ~96 ms. Before choosing (c) or a direct call for
  speed, show the numbers for both, on this machine, in the commit or TODO;
  "adds a hop" or "simpler" is not a measurement.
- **Every command row shares ONE command lane, so a row's hold time is a cost to every other row.** The lane serves requests in the order sent
  (that order is what makes a slider gesture and a save land as the person made them). A row that reads the disk, decodes, draws or takes seconds
  does NOT run on the lane: it is listed in `OFF_LANE` (`commands/list.rs`), runs on its own thread, and sends the lane the quick steps that write
  the catalog (a **lane step**: a receiver registered with the lane, named in `init_on`, `resource.property.write`; it is not a command, has no row,
  and the page never sends it). So: a read of the catalog is off the lane; a write is a lane step that is only the write; the page's state reads are
  `Bus.request` rows, never an `invoke()` of a handler that reads the catalog. Each sha that adds or moves a row says what the lane holds and for how
  long, and whether either UI thread can block; a row's test asserts which side of `OFF_LANE` it is on (e.g. `the_export_row_runs_off_the_lane_...`).
  The waiting card (ui/waitcard.js) names what a slow request is for: a row the page sends has words in `TOPIC_WORDS` or is on `NEVER_SLOW` with a
  one-word reason, and a ui-smoke check fails on any other.
- **The receiver owns dedupe and ordering**, and a repeated message is
  harmless. A receiver that merges repeats (one job per folder) must
  correlate its results by **subject** (the folder), or answer every id that
  joined; correlating by the first sender's id strands everyone who joined
  later (TODO #168, review of 9708e98).
- **A result someone waits to see gets a liveness check** (JW: "an
  under-the-wire check or a heartbeat / timeout / log the timeout"): the
  receiver publishes at least every couple of seconds while it works; the
  waiter logs a timeout after a few seconds of silence, checks directly
  whether the work is still alive (e.g. `tasks_list`), re-sends if it isn't,
  and after repeated timeouts tells the user and logs an error. Grouping
  (#168) is the worked example: `stacking/alive` every 2 s from the job,
  `checkStackingAlive` in ui/collection-open.js, docs/async.md.
- **GPU work can run on another thread.** With the window thread deliberately
  blocked (not pumping messages), these ran from another thread with 0 hangs
  over three runs: present, swapchain resize, the histogram readback, an
  open's GPU upload, creating a new viewport (device and swapchain), and
  rendering while the window was minimised and after it was restored.
- **What hangs is a *sent* window call from a thread the window thread may be
  waiting on.** `MoveWindow`, and `SetWindowPos` without
  `SWP_ASYNCWINDOWPOS` (the app's own show/raise call), hung every time: they
  wait for the window's thread to answer. The same calls with
  `SWP_ASYNCWINDOWPOS` are posted instead, and hung 0 times. So from any
  thread other than the window's own, window calls are posted, never sent.
- **What the probe doesn't cover:** it has no WebView2, and it never tried a
  DPI change, a focus change, or a monitor or GPU switch. One machine (RTX
  2060, DX12). Re-run `thread_probe` before relying on more than the above.

The Develop viewport follows these rules: one render thread owns it, and every
command that draws sends that thread a message (@app/src-tauri/src/render.rs).
Nothing else touches the `Viewport`, and window calls from that thread are
posted. If you add something that draws, add a message, not a lock.

## 6c. Commands and Ops

*Serves principle 5: one way to change state.*

Every change a person or an agent can ask for is a **command**: one row of
`COMMANDS` in `app/src-tauri/src/commands/list.rs` (id, label, key bindings,
JSON-Schema params, `enabled`, `run`, and an optional agent face). Every undoable
change to the catalog's data is an **Op** (`crates/catalog/src/ops.rs`): plain
data whose `apply` returns the Op that reverses it. Design:
@docs/design/commands-and-ops.md.

- **Anything that changes the catalog or a photo's files MUST be a command**
  (JW, 2026-12-05). It is a row in `COMMANDS` with its `Effects` entry, and it
  goes through the one entry point: `commands::execute` and the two doors in
  `commands/change.rs` (`apply_change` for Op lists, `record_change` for the
  rest). No new Tauri handler, MCP-only path, page `invoke()` or direct catalog
  write does it instead, whether or not it is undoable. The only exceptions are
  named in the exempt list (`view state`, the lock window, scans, analysis,
  seeding, import, and logs and run records such as Auto's `auto_runs`: a
  record of what ran is not a change to the library), each added by the Tech
  Lead's ruling. The parity test
  (#1048 step 6) fails on any other.
- **One command per action** (principle 5; JW, 2026-12-13: "The sliders and the MCP tools to do the same thing should
  use the same command"). Where the page and an agent do the same thing, both send the same row: no second topic,
  `ui_writes` entry, Tauri handler or MCP-only path that does it too, and no thin wrapper kept "for compatibility".
  Found a pair? Merge it to one row (#1074 holds the list), and the parity test keeps it merged. The other kinds of
  state have one route each as well: settings their one save, UI state the view state's transforms, logs the log.
- **A new undoable change is a command row**, not a new Tauri command, bus
  topic or MCP tool on its own. `commands::init` registers one bus receiver per
  row; the row's `bindings` are the keyboard defaults (the UI's `KEYMAP` is a
  cache a test checks against them); a row with an agent face is an MCP tool.
  Tests fail on a `Bus.request` topic in ui/*.js that is not a row. Read-only
  queries and actions outside the catalog (open a photo, a scan, `frame_list`)
  may stay Tauri commands or query tools until the registry needs them.
- **Ids are `resource[.property].verb`**, the verb always present and from the
  list `set add remove open close toggle select undo redo reset list get run
  search render`; the value is a parameter and `null` means none
  (`photo.flag.set {flag: null}`). An MCP tool is the id with dots as
  underscores (`photo_flag_set`) and the query tools have the same shape
  (`frame_list`): noun first, verb last. Facts are
  `resource[.property].added|changed|removed` (`stack.added`, `stack.removed`,
  `stack.changed`; the others still use `changed`). Jobs keep their own topics
  (`scan/start`, `scan/done`, `task/progress`); they are not commands. Tests
  enforce the id and tool-name rules.
- **A command's `run` answers with the change it asks for**, as `Run::Ops`
  (the Ops to apply), and `commands::execute` makes it: one transaction applies
  the Ops, keeps only what changed, records that with `history::record`
  (forward Op, inverse Op) and stamps each target's `last_change`; then it
  publishes the facts and replies. A change that changes nothing records nothing
  and publishes nothing. A command that has to apply its own change (it needs
  the groupings back, or records less than it writes) answers `Run::Done` and
  calls `history::record` itself; today `stack.set`, `stack.reset`, `develop.set`
  and `history.undo|redo`. Undo and redo are one function, `history::step`: it
  checks that each target's `last_change` message id is still the one the
  entry recorded, applies the stored Op, and requires the Op that comes back to
  have the same effect as the entry's other Op (`Op::same_effect`), else the
  entry is dropped and reported. A feature never writes its own undo. An Op
  reads and writes the catalog and nothing else: no bus, no UI, no files.
- **A new kind of change is a new `Op` variant with its inverse**, in one place,
  with a round-trip test (apply, apply the inverse, back where it started).
- **`enabled` has one definition, on the row**, and `execute` checks it when a
  request arrives; a sender may ask first. `command_list` does not evaluate it
  for a selection yet.
- **Messages carry the command id and its params; Ops never travel the bus.**
  The request topic is the id. The UI sends without waiting where it can (§6b).
- **Exempt from the rule, by name:** scans, analysis passes, sidecar seeding, imports, view state (the screen, the keymap, panel layout), the lock
  window (unlock and relock keep the unlocked state in memory only), and logs and run records. They are not undoable. When one becomes a row it
  records no history (a test asserts the history length is unchanged), as a no-op change already doesn't. **The parity test**
  (`commands/parity.rs`, #1048 step 6) enforces the rule: a Tauri handler that writes the catalog or the photo files, a call of a catalog write
  method outside `commands/`, or a file-system write outside `commands/` fails unless it is a named exemption in that file, with its category and
  its reason. The write methods are read from the catalog crate, so a new one needs no edit; a stale exemption fails too. The exemptions above
  stand; a NEW one is an exception to principle 5 and needs JW's yes (asked by the Tech Lead with the reason), never a dev's edit to the list.
- **A row that needs several writes in order, or the answer to one, uses lane steps** (above, §6b): the row reads off the lane, sends the quick
  write steps through `bus.call`, and answers. A row that holds a lock across its read and write (`EVENT_EDITS`) says so. The step records through
  `record_change`, so the step and the change commit together.
- **Edits kept as a whole list are one Op that stores the whole list** and returns the same Op holding what was there (`Op::SetEventEdits`: the Import
  screen's merges and splits), so an undo restores the same contents in the same order; a test proves the inverse exact and fails against a mutated
  one. `same_leaf` needs an arm for every new Op, or undo reports a conflict.
- **A history scope is a screen's own undo.** `library` is the library's; `import` is the Import screen's (its Ctrl+Z/Y). A step in a scope the
  screen cannot show is a bug. A step that belongs to a source (a card) carries it inside its Op, so the screen asks for "the newest step for this
  source" (a read row, off the lane) and sends it as `expected` (the #379 guard): another source's step is never undone from here. A row that
  records a step answers its id (`null` when it changed nothing) for the sender's own guard.
- **An undo or redo publishes the fact** of what it changed (`Fact` in `crates/catalog/src/ops.rs`, published by `publish_facts`), because a
  screen that shows the data repaints on facts, not on having asked: a stale view after Ctrl+Z looks like the undo did nothing.
