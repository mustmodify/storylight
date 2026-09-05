## Cross-doc consistency and references (DXC)

The docs are detailed but repeat the same facts in several places, and many of those copies have drifted apart. Some of these contradictions are about safety or product rules, not just wording. The most important fixes:
- **DXC-1**: the "stop only the dev build" command kills JW's own app and loses pending sidecar writes.
- **DXC-2**: where the todo list lives is stated four ways, and the import design can silently drop todos #174-#191.
- **DXC-3**: README ranks being a good neighbour above actions, but the health gate and its docs invert that order.
- **DXC-4**: README's empty-tile rule reverses JW's recorded call.

Most of the MED and LOW items come from stale status lines (schema version, messaging coverage, Develop undo, restored collection) and from facts kept in two or more places (DXC-23).

### HIGH

**DXC-1 · Following shell.md's 'stop only the dev build' command kills JW's own app; app.md and README just say 'kill it first'** — contradiction · CONFIRMED · found by D02
- **Where:** `docs/architecture/shell.md:19` (also `docs/app.md:13`, `README.md:429`)
- **What:** shell.md says to stop "only the dev build" with a path filter on `*\target\debug\*`. JW runs `target/debug/storylight.exe` from the main checkout, so the filter matches JW's app and every worktree build. app.md and README only say "kill it first". All three contradict CONTRIBUTING's "Don't kill JW's app without asking" and the incident doc's rule to kill only PIDs this session started.
- **Evidence:** CONTRIBUTING.md:214 says "JW runs `target/debug/storylight.exe` from the **main checkout**". shell.md:19-21 gives `Get-Process storylight | Where-Object Path -like '*\target\debug\*' | Stop-Process`. app.md:13 and README.md:428-429 say "kill it first". CONTRIBUTING.md:224-225 says a force-kill skips the Exit handler that writes pending XMP sidecars. docs/incident-2026-08-08-appdata-and-review.md:78-79 says to kill only this session's PIDs. ui/library.js:3133 (flushDevelopSave) shows that Develop edits can be pending in the UI.
- **Fix (recommendation):** Replace all three with one rule: kill only the PID you recorded when you launched it; if the locked exe is JW's (main checkout target/debug), ask JW to close it. Remove the path-filter command. Optionally point to scripts/build.ps1, which already closes only its own checkout's exes, gracefully.
- **Verifier:** Quote accurate. The filter matches JW's main-checkout exe and every worktree build, and Stop-Process is a force-kill, so pending sidecar writes are lost. Kept at HIGH rather than CRITICAL because the catalog itself is not shown to be corrupted.

**DXC-2 · Where the todo list lives is stated four ways, and the import design can silently drop todos #174-#191** — contradiction · CONFIRMED · found by D08, D10, D15, D15c
- **Where:** `TODO.md:37` (also `TODO.md:30-38`, `ARCHITECTURE.md:14-15`, `CONTRIBUTING.md:88`, `:143`, `:208-210`, `docs/old/README.md:3-4`, `:16-19`, `docs/old/TODO-2026-08-29.md:1-8`, `:21-36`, `docs/old/TODO-done-2026-09.md:4-5`)
- **What:** The docs give four different answers:
  - ARCHITECTURE and CONTRIBUTING: the list is in the dev store.
  - TODO.md:30-34: the archive is still the list until the store exists.
  - TODO.md:37-39: the archive is "frozen; the app imported it".
  - docs/old/README.md: skip the folder, and its table does not list the archive.

  No store exists at the snapshot, yet sessions keep adding todos to the archive. The import is compiled into the exe and runs only once, into an empty store. If the first dev_ call goes to an exe built before the latest archive edit, those todos never reach the store and nothing warns.
- **Evidence:** app/src-tauri/src/devtools.rs:274 has `include_str!("../../../docs/old/TODO-2026-08-29.md")`. devtools.rs:286-291 imports only when the meta key `todo_md_imported` is absent. There is no storylight-dev.sqlite in `.git`. Commits 6e4902a, 0c76547 and 1eef2fc add #174-#191, and 6e4902a's message says "they arrive with the next rebuild". The archive's "Schema numbers" section (:30-36) also contradicts CONTRIBUTING.md:242-251, and its header (:25-26) still says "Schema is at v13; the next migration is v14".
- **Fix (recommendation):** In TODO.md, say plainly that:
  - the store does not exist yet, and the archive is the live list;
  - the exe that first calls a dev_ tool must be built from a main that includes the latest archive edits;
  - after the store is created, `dev_list_todo {"id":191}` should answer.

  Also:
  - Add the archive to docs/old/README.md as the one live exception.
  - Delete or redirect the archive's "Schema numbers" section and its v13 status line.
  - Drop "frozen; the app imported it" until it is true.
- **Verifier:** Both sides checked. TODO.md contradicts itself, the store does not exist, and the include_str!/once-only import loses later edits without warning. HIGH because open todos (not catalog data) can be lost silently.

**DXC-3 · The priority order is inverted between the principles docs and the gate design/code: actions skip the health gate as 'principle 3 over 2'** — contradiction · CONFIRMED · found by D15
- **Where:** `docs/async.md:274` (also `docs/design/task-system.md:63-65`, `:505-510`, `app/src-tauri/src/tasks.rs:364`, `README.md:151-171`, `ARCHITECTURE.md:20-24`)
- **What:** README (JW's primary directives, which "win" any conflict), ARCHITECTURE and async.md's own top section all rank being a good neighbour (2) above the user's actions (3). The gate docs and the code invert this: actions skip the health check, as "principle 3 over principle 2". Which order is meant has never been decided explicitly.
- **Evidence:** README.md:151-171, ARCHITECTURE.md:20-24 and async.md:8-22 give the order UX > neighbour > actions > chores. Against that:
  - async.md:272-274 says "actions skip it (principle 3 over principle 2)".
  - task-system.md:63-65 and :510 say "principle 3 sits above principle 2".
  - tasks.rs:548-550 has `if matches!(class, Class::Action) { return; // ... principle 3 over 2`.
  - DECISIONS-TO-REVIEW.md:80-91 paces import at orange/red, but marks that "Not yet in README's four principles; that wording is JW's to approve".
- **Fix (recommendation):** For JW to decide: do actions yield to machine health (README's order), or do they only jump ahead of chores (the code)? AI recommendation: generalise JW's "gives up its speed, not its turn" from the DECISIONS entry (actions are never held, but are paced at orange/red), write it into README's four principles, then align async.md:274, task-system.md:63-65/510 and the tasks.rs comment.
- **Verifier:** Confirmed. One correction: import does run at red, but it is paced. The reconciliation exists only for import and is not approved.

**DXC-4 · README's 'three rules' contradict JW's recorded empty-tile bar and the shipped placeholder, and still say none is satisfied** — contradiction · CONFIRMED · found by D15
- **Where:** `README.md:180` (also `README.md:175-185`, `docs/async.md:50-66`)
- **What:** README says "A tile is not rendered until its thumbnail is in hand... instead of laying out grey rectangles", and "none of them satisfied today (2026-08-09)". async.md records JW's actual bar: a visible loading state is acceptable, and only a completely blank tile is not. The code ships a lit, swept placeholder tile. A session that follows README could remove the placeholder, which reverses JW's call.
- **Evidence:** README.md:175 and :180-182. docs/async.md:50-66. ui/index.html:282-289 (`.thumb.ph` with the `thumb-wait` sweep). Commit e6cddbc said it recorded the decision in README, but its diff left this bullet untouched.
- **Fix (recommendation):** Replace README's rule text with async.md's wording (never a blank tile; a visible loading state is acceptable), drop "none of them satisfied today", and have README state the rule in one line with a link to async.md.
- **Verifier:** Confirmed on both sides. The code backs async.md (placeholder, pausable scan). HIGH because README's rules are treated as directives.

### MED

**DXC-5 · Build/run instructions in README and app.md contradict CONTRIBUTING: full-parallel build, and 'kill it first'** — contradiction · CONFIRMED · found by D01, D11, D12, D15
- **Where:** `docs/app.md:13` (also `docs/app.md:8-13`, `README.md:353-364`, `README.md:415-429`, `CONTRIBUTING.md:220-225`, `scripts/build.ps1:49`)
- **What:** app.md and README give a plain `cargo build -p storylight`, with no `-j 2`, no build lease or cargo slot, and no worktree, then say "kill it first". CONTRIBUTING requires `-j 2` and one build at a time, and says not to kill JW's app without asking. scripts/build.ps1 also builds with no job limit.
- **Evidence:** app.md:8-13 and README.md:415-429 against CONTRIBUTING.md:58-66, :221-225 and :12-16. README.md:363 ("Don't kill JW's app.") contradicts README.md:429. build.ps1:49 is `if ($CargoArgs) { cargo build @CargoArgs } else { cargo build }`. .cargo/config.toml sets no jobs limit.
- **Fix (recommendation):** Change the instructions to `cargo build -j 2 -p storylight` in your worktree, after taking the build lease or cargo slot, and "close the app (don't force-kill it)". Either make build.ps1 pass `-j 2` (or set `[build] jobs = 2`; that is JW's call), or name it as the way to build.
- **Verifier:** Quotes accurate. build.ps1 is safe about killing (it closes only its own checkout's exes, gracefully); its only gap is `-j 2`. Downgraded to MED because DXC-1 covers the kill risk.

**DXC-6 · Migration rules disagree between CONTRIBUTING and the reviewer guide ('shipped' undefined; hold-the-rebuild rule missing for builders)** — contradiction · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:253` (also `docs/guides/adversarial-reviewer.md:60-65`, `ARCHITECTURE.md:97-98`, `devtools.rs:1233-1235`)
- **What:** CONTRIBUTING says never to edit a migration that has "shipped" but never defines the word. The definitions differ:
  - The reviewer guide allows editing a migration until a real catalog has run it.
  - The dev tool treats "shipped" as at or below the running app's CURRENT_VERSION.

  Only reviewers are told to hold main's rebuild until a merged migration is reviewed; builders are not.
- **Evidence:** schema.rs:49 writes `slcat.pre-v{CURRENT_VERSION}` before migrating, which matches the reviewer's test. CONTRIBUTING §4 (lines 238-254) has no rebuild-hold step.
- **Fix (recommendation):** Define "shipped" in §4 as "run by any real catalog" (check: no catalog.slcat.pre-vN, and the exe is older than the merge). Add the builder-side rule: after landing a migration, post that main's exe must not be rebuilt until the reviewer clears it.
- **Verifier:** The two definitions differ, and a grep of CONTRIBUTING finds no rebuild-hold rule.

**DXC-7 · Reviewer guide says agent reads reach JW's real AppData; app.md and the incident doc say they are virtualized** — contradiction · CONFIRMED · found by D01, D03
- **Where:** `docs/guides/adversarial-reviewer.md:87` (also `docs/app.md:15-28`, `README.md:312-319`, `CONTRIBUTING.md:229-232`, `docs/incident-2026-08-08-appdata-and-review.md:48`)
- **What:** The reviewer guide says reads of %APPDATA%/Storylight/catalog.slcat "reach JW's real file". app.md says agent-shell reads "are redirected the same way, so the agent cannot even see the user's real files". That is exactly the question behind the 08-08 false data-loss alarm.
- **Evidence:** docs/app.md:22-24, the incident doc :48-55 and CONTRIBUTING.md:228-233, against adversarial-reviewer.md:87-91.
- **Fix (recommendation):** Agree one statement in all three places. Hypothesis, untested: reads fall through to the real file unless the container (`%LOCALAPPDATA%/Packages/Claude_*/LocalCache/Roaming/Storylight`) holds its own copy, and writes always go to the container. Before trusting a read, check the container path and compare mtimes with the running app.
- **Verifier:** The contradiction is direct. The fall-through explanation is reasonable but untested.

**DXC-8 · Wrong condition for reaching dev_ tools through the relay** — inaccurate · CONFIRMED · found by D03
- **Where:** `docs/guides/adversarial-reviewer.md:107`
- **What:** The guide says `storylight-mcp.exe call dev_*` works only if the relay exe was built after dev mode landed. The relay forwards any tool name without checking it; the dev_ gate is in the app. What matters is that the app is built from 2026-08-29 or later and that Developer mode is on.
- **Evidence:** crates/mcp-proxy/src/main.rs:219-245 (call forwards args[1] as is). Commits 3a62c4e (relay CLI, 2026-08-23) and b83e540 (dev mode, 2026-08-29). mcp.rs:83-88 and :1527 (app-side gate). TODO.md:25-36. CONTRIBUTING.md:122-125.
- **Fix (recommendation):** Reword: "dev_ calls through `storylight-mcp call` need JW's running app to be built from 2026-08-29 or later with Developer mode on (Settings > Advanced). The relay exe's age doesn't matter. Otherwise use chat.txt."
- **Verifier:** The call arm sends the name with no tools.json check, and the filter and dispatch are in the app.

**DXC-9 · README calls the pile tools 'not built', but they ship and are dispatched** — stale-status · CONFIRMED · found by D03
- **Where:** `README.md:381`
- **What:** README's "MCP surface conventions" section, where building-mcp-tools.md sends builders, says create_pile, update_pile and delete_pile are "not built". All three ship, are dispatched and are tested. A builder could re-plan or duplicate them.
- **Evidence:** crates/mcp-proxy/tools.json:335/364/413. mcp.rs:191-290 (handlers), :1507-1524 (dispatch) and :1667-1669 / :1802ff (`assistant_pile_edits_round_trip_through_history`).
- **Fix (recommendation):** Say the pile tools are real, and use them as the example of a write surface.
- **Verifier:** Stale; the tools are defined, handled, dispatched and tested.

**DXC-10 · Says the waiting Bus.request is still TODO #169; #169 was done 08-29 and CONTRIBUTING says so** — fixed-but-listed-open · CONFIRMED · found by D04
- **Where:** `docs/DECISIONS-TO-REVIEW.md:23`
- **What:** The entry says "the waiting `Bus.request` in ui/bus.js is TODO #169". Bus.request no longer waits: it sends with its own id and settles when the reply message arrives, and bus_await is deleted. CONTRIBUTING 6b, which this entry points readers to, says the opposite.
- **Evidence:** ui/bus.js:122-160. CONTRIBUTING.md:376-379 ("no Rust thread waits"). docs/old/TODO-2026-08-29.md:1051-1053 ("~~No waiting on the bus~~ ... Done 2026-08-29").
- **Fix (recommendation):** Delete the #169 clause. The entry could shrink to a pointer to CONTRIBUTING 6b (see DXC-23).
- **Verifier:** bus.js is send-with-id plus a promise settled by the reply message. bus_await appears only in a ui-smoke check asserting nothing calls it.

**DXC-11 · The 'auto-reject must look at soft only' constraint lives only in the decisions queue; best-of-stack.md still auto-rejects on any F** — missing · CONFIRMED · found by D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:442` (also `docs/design/best-of-stack.md:189-195`)
- **What:** The blown decision warns that auto-reject must look only at the "soft" issue, because acceptability now includes blown and subject issues. The design doc still defines trash as the acceptability score rounding to F. Queue entries are deleted once JW reviews them, so the warning will disappear. Building auto-reject from the design doc would then reject blown-sky or dark-face frames, changing flags and XMP.
- **Evidence:** best-of-stack.md:189-195 says "Trash = the existing acceptability `score` rounding to **0 / F**". crates/library/src/lib.rs:1375-1415 (issues_of) adds "blown" and subject_issues to the same set.
- **Fix (recommendation):** Move the constraint into best-of-stack.md's auto-reject bullet (trash = the "soft" issue at F), and have the decision entry point there.
- **Verifier:** Confirmed. The feature is unbuilt, so nothing is wrong today.

**DXC-12 · scripts/build.ps1, described twice in this file, builds at full parallelism, against CONTRIBUTING's -j 2 rule** — contradiction · CONFIRMED · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:699` (also `:737-740`)
- **What:** The two build.ps1 entries describe what the script stops and sweeps, but not that it runs `cargo build` with no job limit. CONTRIBUTING 1 requires `-j 2` and also points to build.ps1. Run with no arguments, the script builds the whole workspace, including the ONNX Runtime crate, on every core.
- **Evidence:** scripts/build.ps1:49. .cargo/config.toml sets no `jobs`. CONTRIBUTING.md:59-62 and :55.
- **Fix (recommendation):** For JW or the builder to decide: make build.ps1 default to `-j 2` (or set `[build] jobs = 2`), and say so in the entry. Until then, add a line saying to pass `-j 2`.
- **Verifier:** The real defect is in the script and config. Not rated CRITICAL: the recorded freezes came from bulk-copying target/, so the freeze risk from full parallelism is plausible but not shown.

**DXC-13 · Schema-claim instruction contradicts CONTRIBUTING section 4** — contradiction · CONFIRMED · found by D08
- **Where:** `docs/old/TODO-2026-08-29.md:32`
- **What:** The archive says to claim the next schema number "here, with a commit to main (@CONTRIBUTING.md section 4)". CONTRIBUTING section 4 says to claim with `dev_create_schema_claim`, and without the dev tools to ask JW. A session with no store, which is exactly when it reads this file, gets two opposite instructions. This is the rule meant to prevent the v13 near-miss.
- **Evidence:** CONTRIBUTING.md:243-250 and :157 ("Schema numbers are claimed with the dev tool, not here."). docs/old/TODO-2026-08-29.md:30-36.
- **Fix (recommendation):** Replace the "Schema numbers" section with one line: "Claimed with dev_create_schema_claim (CONTRIBUTING section 4); never here." The importer ignores this section, so nothing is lost.
- **Verifier:** Confirmed. The archive cites the very section that overrules it.

**DXC-14 · README's 'Whose decision is it' leaves out JW's decide-and-log directive, and neither entry doc links DECISIONS-TO-REVIEW or STYLE** — contradiction · CONFIRMED · found by D11
- **Where:** `README.md:60` (also `ARCHITECTURE.md:7-18`, `CONTRIBUTING.md:141`)
- **What:** README says "recommend, don't rule", with no path for when JW is away. On 2026-08-23 JW directed sessions to decide, log it in DECISIONS-TO-REVIEW.md, and rework later. That directive is mentioned only in a CONTRIBUTING table row. Neither README nor ARCHITECTURE links DECISIONS-TO-REVIEW.md or STYLE.md.
- **Evidence:** DECISIONS-TO-REVIEW.md:3-5 (JW, 2026-08-23: "Make decisions and list them so I can review later."). README.md:45-81. A grep of README and ARCHITECTURE finds neither file.
- **Fix (recommendation):** Add a paragraph to README: when JW is away, decide, log it (who, what, why, how to reverse), and carry on; "recommend, don't rule" applies when JW is present. Add DECISIONS-TO-REVIEW.md, REVIEWS-WANTED.md and STYLE.md to ARCHITECTURE's link list.
- **Verifier:** Confirmed. A session following README would stall when JW is away.

**DXC-15 · The first real Claude collection cycle (#52) ran on 2026-08-23, but three docs still treat it as not done and use it to gate the scheduler** — fixed-but-listed-open · CONFIRMED · found by D13
- **Where:** `docs/design/task-system.md:770` (also `:839-842`, `docs/async.md:215-216`, `docs/design/mutations-refactor.md:94-96`)
- **What:**
  - task-system §14 says "we have not done that once yet" and treats whether sheets are useful as open.
  - §15 recommends "a first real collection cycle — not the scheduler".
  - async.md and mutations-refactor.md hold the scheduler work "until a real collection cycle".

  The cycle ran (read-only) on 2026-08-23. It found sheets useful at 4-8 tiles for faces, and scores weak for people.
- **Evidence:** Commit e3114c2 (2026-08-23, "#52 first real cull (read-only)"). docs/old/TODO-2026-08-29.md:210-223.
- **Fix (recommendation):** Record the #52 outcome in §14, and note the score weakness (#69). For JW to decide: now that the hold condition is met, whether the scheduler pass (#45/#46) goes ahead or stays parked for a new, stated reason. Update async.md and mutations-refactor.md to match.
- **Verifier:** Confirmed. Caveat: the run was read-only, so whether the full cull/group/grade/pick cycle that gates the scheduler has happened is arguable. §14 is stale either way.

**DXC-16 · Reset to drafts runs an unregistered, unpausable full re-cluster on its receiver; this is the case async.md says should reopen the action/chore taxonomy** — reconsider-decision · CONFIRMED · found by D13
- **Where:** `docs/async.md:44` (also `docs/design/messaging.md:95-97`)
- **What:** async.md defers the action/chore question until a user "explicitly asks for a scan". Reset to drafts is that case. `pile/reset` runs a full synchronous scan on its receiver thread. The scan is not registered as a task, is not pausable, streams no partial results, and the UI awaits its reply. messaging.md also omits that undoing a Reset does not restore loose entries.
- **Evidence:** mutations/pile.rs:86-104. mutations/mod.rs:74-80. library_cmds.rs:537-570 (scan_now has no tasks::Active and no run_blocking). ui/library.js:1497. docs/REVIEWS-WANTED.md:43.
- **Fix (recommendation):** For JW to decide: classify Reset's re-cluster explicitly (an action the user waits on, or a chore) and register it with tasks so it shows. Record the decision in async.md:44-46. Add the loose-entries caveat to messaging.md item 1.
- **Verifier:** The code matches. One mitigation: scan_now publishes scan/start and scan/done on the bus, so the scan is announced, though not registered as a task.

**DXC-17 · masking.md rec 5 (AI masks become vector paths) not revisited after the trial** — reconsider-decision · CONFIRMED · found by D14
- **Where:** `docs/design/masking.md:248` (also `docs/design/masking-trial.md:357`)
- **What:** Rec 5 says AI masks are vectorised into an editable path, unless "vectorization loses too much fidelity on hair/foliage". The trial's working answer is a per-pixel colour-keyed sky between twigs, with partial selection on defocused leaves and hat fuzz: exactly that reversal case. masking.md never links masking-trial.md. Its :288 still says #151 waits for a model runtime that is now in the default build.
- **Evidence:** masking.md:170-176, :248, :287-288. masking-trial.md:5-11, :227-236, :259-260, :357. DECISIONS-TO-REVIEW.md:768-800.
- **Fix (recommendation):** AI recommendation for JW to decide: keep a raster soft-mask type for AI masks (rec 5's own fallback). Add pointers from masking.md §3 and §6 to masking-trial.md, and update the #80 dependency wording.
- **Verifier:** The staleness is confirmed. The trial does not measure vectorisation loss and still offers a vectorised storage option, so the decision change is a recommendation, not proven.

**DXC-18 · Current schema version stated as 12, 13 and 14 across docs; data.md says the next migration is v14** — stale-status · CONFIRMED · found by D15, D15c
- **Where:** `docs/architecture/data.md:144` (also `docs/design/messaging.md:7`, `docs/SPEC.md:290`, `docs/old/TODO-2026-08-29.md:25-26`, `docs/design/focus-map.md:169`)
- **What:** data.md:144-145 says "Current schema version is 13... a new migration is v14+". That contradicts data.md:73 in the same file, CONTRIBUTING and the code, which all say 14. messaging.md says v13, SPEC says v12, and the archive says v13. A builder could number a new migration v14 and collide with the shipped entries migration.
- **Evidence:** crates/catalog/src/schema.rs:30 has `pub const CURRENT_VERSION: i64 = 14;` (921155d). CONTRIBUTING.md:249. data.md:73 says "entries (schema v14)".
- **Fix (recommendation):** Change data.md to "Current schema version is 14; a new migration is v15+ (claim it with dev_create_schema_claim)". Keep the number in one place and have the other docs refer to CURRENT_VERSION. Fix messaging.md:7 and SPEC.md:290.
- **Verifier:** Confirmed. Not CRITICAL: the existing v14 arm and the claim tool both stop a collision, so the cost is a wasted session.

**DXC-19 · Which actions are real messaging is stated three different ways (README/async.md stale against messaging.md and the code)** — stale-status · CONFIRMED · found by D15
- **Where:** `docs/async.md:251` (also `README.md:244-250`, `ARCHITECTURE.md:70`, `docs/async.md:225-226`)
- **What:** Three docs understate the conversion:
  - async.md says only flags are requests; the rest are "announcements after a direct call".
  - README says converting the rest is "what's next".
  - ARCHITECTURE's bus row says "alive messages only".

  messaging.md and the code show pile edits, names, cover, order, reset and Develop as request receivers, and the health gate is built. async.md's "Nobody awaits anybody" also contradicts Bus::call / PendingReply::wait.
- **Evidence:** async.md:251-262, README.md:244-250 and ARCHITECTURE.md:70, against messaging.md:3-7, `app/src-tauri/src/mutations/{pile,name,cover,order,develop,history}.rs`, commits 7d406f1 and 3a3d2b8, async.md:272, and crates/bus/src/lib.rs:471-488.
- **Fix (recommendation):** Make messaging.md the one list of request topics. In async.md and README, say changes are requests with one receiver each (link to messaging.md), and drop "what's next". Update ARCHITECTURE's bus row.
- **Verifier:** Confirmed, including request_with_reply (lib.rs:488), call (:501) and PendingReply::wait (:220).

**DXC-20 · Develop undo is described as session-only in README and app.md; it has been persisted per photo since 2026-08-23** — stale-status · CONFIRMED · found by D15
- **Where:** `docs/app.md:356` (also `README.md:265-266`)
- **What:** app.md says undo is kept "for the life of the app session... not persisted across a restart", and README says "kept per photo for the session". The code keeps one persistent history per photo in the catalog, and Ctrl+Z sends a `history/undo` request.
- **Evidence:** app/src-tauri/src/mutations/develop.rs:2-4 ("one history per image for Develop, kept across restarts"). ui/develop.js:1683-1696. Commit 3a3d2b8. messaging.md:3-5.
- **Fix (recommendation):** Rewrite both passages: undo/redo is per photo, stored in the catalog history (v13), kept across restarts, and can be driven by MCP undo/redo.
- **Verifier:** Confirmed against develop.rs:4 and develop.js:1689.

**DXC-21 · Four docs say the open collection isn't restored on reopen; the Library has restored the last collection since 2026-08-23** — stale-status · CONFIRMED · found by D15
- **Where:** `docs/architecture/shell.md:96` (also `docs/architecture/library.md:172-173`, `docs/app.md:556`, `README.md:300`)
- **What:** Four docs say reopening lands on Home with nothing restored. The code saves the open collection to catalog meta, and restores it the first time the Library is shown. The app still starts on Home and the selection is not kept, so the docs are half right.
- **Evidence:** ui/library.js:381-420 (rememberLocation / restoreLocationOnce via ui_location_get). main.rs:1293-1300. Commit ed4b9e5.
- **Fix (recommendation):** State it once (in shell.md or app.md): the app opens on Home; entering Library reopens the last collection if it still exists; the selection is not kept. Have the other three docs point there or drop the line.
- **Verifier:** Confirmed. MED is generous; it could be LOW.

**DXC-22 · DECISIONS still says open_image's GPU half and other viewport commands run on the window thread; the render thread replaced that** — stale-status · CONFIRMED · found by D15
- **Where:** `docs/DECISIONS-TO-REVIEW.md:318` (also `docs/architecture/pipeline.md:288-289`)
- **What:** The "image-load" entry says open_image's GPU half (~106 ms) and other viewport commands still run on the main thread, and that "the fix is the render thread in TODO #166". The same file, CONTRIBUTING 6b and the code all say one render thread now owns the viewport. This is JW's review queue, so the entry asks JW to rule on a problem that no longer exists.
- **Evidence:** DECISIONS-TO-REVIEW.md:318-323, against :404-417, CONTRIBUTING.md:415-419, main.rs:561-575 (`render.send(render::Msg::Blank)`) and sync_commands.rs:18-20.
- **Fix (recommendation):** Delete the entry, or replace it with "resolved by the render thread (e0648f6 / TODO #166(a))". Check pipeline.md:288-289 at the same time.
- **Verifier:** Confirmed. pipeline.md:288-289 is probably stale too, but was not fully checked.

**DXC-23 · Several facts are kept in two or more docs and have already drifted** — duplication · CONFIRMED · found by D15
- **Where:** `README.md:151` (also `docs/async.md:8-80`, `TODO.md:9-16`, `docs/DECISIONS-TO-REVIEW.md:14-30`, `docs/REVIEWS-WANTED.md:23-40`)
- **What:** Several pairs of docs restate the same facts:
  - README's four principles restate async.md, and have already drifted (the empty-tile rule).
  - README's conventions restate CONTRIBUTING.
  - TODO.md's dev-tool table restates CONTRIBUTING 2.
  - DECISIONS' "JW's own decisions" block restates CONTRIBUTING 6b, against DECISIONS' own delete-or-move rule.
  - REVIEWS-WANTED restates archive todos #178-#180 and #190.

  Each pair is a future contradiction.
- **Evidence:** README.md:151-187 vs async.md:8-80. README.md:347-366 vs CONTRIBUTING.md:12-210. TODO.md:9-16 vs CONTRIBUTING.md:86-94. DECISIONS-TO-REVIEW.md:9-10 and :14-30 vs CONTRIBUTING.md:359-388. REVIEWS-WANTED.md:23-40 vs TODO-2026-08-29.md:1254-1275 and :1344.
- **Fix (recommendation):** Keep one owner per fact:
  - README keeps a one-line ranking of the principles and links to async.md.
  - README's conventions become a list of links.
  - Remove the DECISIONS block that is already in CONTRIBUTING.
  - REVIEWS-WANTED cites todo numbers instead of restating findings.
- **Verifier:** The drift is real. The README/async tile-rule contradiction is a product rule (see DXC-4), and the DECISIONS block is also stale (see DXC-10).

### LOW

**DXC-24 · ARCHITECTURE.md cites concerns.md for the rawler panic incident, but concerns.md never had that entry** — broken-reference · CONFIRMED · found by D02
- **Where:** `ARCHITECTURE.md:190`
- **What:** The catch_unwind note cites @docs/concerns.md for the rawler panic incident. concerns.md has only the preview-first and pass-2 grouping entries, and never had another. The incident is described in README's "Lessons learned".
- **Evidence:** `git log -p -- docs/concerns.md` shows only those two headings. README.md:321-329.
- **Fix (recommendation):** Point the reference at README.md "Lessons learned".
- **Verifier:** Confirmed from the full history of concerns.md.

**DXC-25 · Product-decisions bullet points to a 'current-job section' that doesn't exist** — broken-reference · CONFIRMED · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1360`
- **What:** The mutations decision says "(see the current-job section)". The file has no such section, and this pointer is imported into the dev store as a done decision.
- **Evidence:** The file's only `## ` headings are :40, :147 and :1352. TODO.md points the refactor at docs/design/mutations-refactor.md:44.
- **Fix (recommendation):** Replace it with "(@docs/design/mutations-refactor.md; CatalogTx in crates/catalog/src/lib.rs)".
- **Verifier:** Confirmed. The file is a frozen archive, so this is minor.

**DXC-26 · README says full-resolution demosaic for zoom is 'still ahead'; ARCHITECTURE and app.md say it is built** — contradiction · CONFIRMED · found by D11
- **Where:** `README.md:285`
- **What:** README:283-285 says full-res-for-zoom is still ahead. ARCHITECTURE and app.md say the zoomed area is demosaiced at full resolution with Malvar-He-Cutler.
- **Evidence:** ARCHITECTURE.md:191-193. docs/app.md:536-540. crates/pipeline/src/shaders/demosaic.wgsl:242.
- **Fix (recommendation):** Use app.md's wording: a half-res quad collapse for the whole image, full-res Malvar-He-Cutler for the zoomed window, with AMaZE/RCD still ahead.
- **Verifier:** README is stale; the code has the full-res pass.

**DXC-27 · The crate lists leave out vision and grade; ARCHITECTURE still calls metrics a leaf** — inaccurate · CONFIRMED · found by D11, D15
- **Where:** `ARCHITECTURE.md:54` (also `ARCHITECTURE.md:63`, `:69-70`, `README.md:146-149`, `README.md:189-197`, `README.md:205`, `docs/SPEC.md:95`)
- **What:** README's "big pieces", ARCHITECTURE's diagram and SPEC §3 all leave out `vision` and `grade`. ARCHITECTURE's crate table has no `grade` row and calls `metrics` a leaf, but metrics depends on grade. README's "One implementation each" does not name `storylight_grade::letter`.
- **Evidence:** Cargo.toml:3. crates/metrics/Cargo.toml:16. crates/grade/src/lib.rs:1-25. Commit 4e3d774.
- **Fix (recommendation):** Add vision and grade to the README list, the diagram and SPEC's note. Add a grade row, say metrics depends only on grade, and name `storylight_grade::letter` in README's bullet.
- **Verifier:** Confirmed. Minor correction: the ARCHITECTURE table does include vision.

**DXC-28 · '@TODO.md #N' references across the docs now point at a stub with no items** — broken-reference · CONFIRMED · found by D11, D12, D13, D14, D15
- **Where:** `README.md:97` (also `README.md:297`, `ARCHITECTURE.md:197`, `docs/app.md:212`, `:359`, `:527`, `docs/architecture/pipeline.md:191`, `:299-304`, `docs/async.md:215`, `docs/design/task-system.md:6`, `:796`, `docs/design/masking.md:3-4`, `:139`, `:288`, `docs/design/auto-and-fix-it.md:5`, `docs/old/TODO-done-2026-09.md:5-6`)
- **What:** TODO.md is now a pointer page, but many docs still cite "@TODO.md #N". A reader who follows the link finds no items. The TODO-done header still says TODO.md keeps a one-line stub for each item.
- **Evidence:** The locations above. TODO.md has no items.
- **Fix (recommendation):** Adopt one form, "todo #N" (via `dev_list_todo {"id": N}`; until the store exists, the archive). State it once in TODO.md and replace the links mechanically.
- **Verifier:** Confirmed. The impact is lower because TODO.md explains how to reach item N.

**DXC-29 · README and ARCHITECTURE describe entry positions and the word 'placed' differently; SPEC uses the retired 'grouping'** — contradiction · CONFIRMED · found by D11
- **Where:** `ARCHITECTURE.md:122` (also `README.md:92-94`, `docs/SPEC.md:150`)
- **What:** README says "Placed means it has a position from the user's drag". ARCHITECTURE says every entry has a position and uses "placed" to mean loose in the collection. The schema allows a NULL position, which supports README. SPEC L-5.11 still says "grouping".
- **Evidence:** crates/catalog/src/schema.rs:679 (nullable position) and :696 (sets position=NULL). README.md:88-94. SPEC.md:150.
- **Fix (recommendation):** Use README's definition in ARCHITECTURE, and change SPEC L-5.11 to catalog -> collection -> pile -> image.
- **Verifier:** Confirmed. README also uses "placed" for loose, so the word is overloaded in both docs.

**DXC-30 · README says Node is only for occasional `node -c`, but the required ui-smoke check runs on Node** — contradiction · CONFIRMED · found by D11
- **Where:** `README.md:411`
- **What:** README:411-412 says Node is needed only for occasional syntax checks. README:364 makes ui-smoke mandatory for ui/*.js changes, and ui-smoke runs on Node.
- **Evidence:** CONTRIBUTING.md:259-260 (`node tools/ui-smoke/build.js`).
- **Fix (recommendation):** Say Node is required for development (ui-smoke and syntax checks), though not at runtime.
- **Verifier:** Confirmed.

**DXC-31 · Five views exist, but the docs say four and shell.md's script order omits analysis.js** — stale-status · CONFIRMED · found by D12
- **Where:** `docs/architecture/shell.md:28` (also `docs/app.md:61-64`)
- **What:** shell.md says there are four views, and its script order ends at develop.js. index.html has a fifth Analysis view, loads analysis.js last, and showView special-cases it. app.md:61 also says "all four views". shell.md's Home-tile description differs from app.md's tiers.
- **Evidence:** ui/index.html:1256-1300 and :1406-1412. ui/main.js:383-384.
- **Fix (recommendation):** Add Analysis (ui/analysis.js) to both view lists and to the script order, and describe Home as a packed grid of sized tiles.
- **Verifier:** Confirmed. shell.md also uses the old "groupings". The Home-tile wording was not checked in depth.

**DXC-32 · open_preview is described as the live loading path in pipeline.md and shell.md, but concerns.md calls it dormant and no UI code calls it** — contradiction · CONFIRMED · found by D12, D15
- **Where:** `docs/architecture/pipeline.md:28` (also `docs/architecture/shell.md:67`, `docs/concerns.md:47-51`)
- **What:** pipeline.md describes open_preview's embedded preview as the loading visual, and shell.md lists it as a develop command. concerns.md says preview-first was reverted and open_preview is "deliberately left dormant". No ui/ file calls it.
- **Evidence:** open_preview appears only at main.rs:500 (definition), :1677 (registration) and :572 (comment), and in pipeline lib.rs.
- **Fix (recommendation):** In pipeline.md, describe the preview path as present but unused (see concerns.md), or remove it from the open sequence. Mark it dormant in shell.md.
- **Verifier:** Confirmed. It could cost debugging time, which puts it at the edge of MED.

**DXC-33 · Real gaps missing from the Known-gaps lists, and the two lists don't match** — missing · CONFIRMED · found by D12
- **Where:** `docs/architecture/pipeline.md:294`
- **What:** Several real gaps are missing from the gap lists:
  - X-Trans, four-colour and monochrome raws are not demosaiced correctly. app.md's Known gaps does not say so, and neither does pipeline.md's own "What Develop cannot do yet".
  - pipeline.md's list also omits the tone-curve graph, HSL and export, which app.md lists.
  - data.md's sidecar-collision and rebuild gaps are missing from app.md.
- **Evidence:** pipeline.md:250-253 and :294-308. docs/app.md:535-544. data.md:213-217.
- **Fix (recommendation):** Keep one authoritative gaps list (or cross-link the two), and add the non-Bayer demosaic and sidecar-collision gaps.
- **Verifier:** Confirmed by grep.

**DXC-34 · Neither doc mentions JW's decided-but-unbuilt grouping conversion (#168) or the other direct commands that remain** — missing · CONFIRMED · found by D13
- **Where:** `docs/async.md:317` (also `docs/design/messaging.md:85-115`)
- **What:** async.md's "not on the bus yet" and messaging.md's "Not done yet" lists both omit:
  - JW's 2026-08-29 decision to convert grouping to send-and-forget messages (#168);
  - collection add, develop_save and the synchronous #166(d) writes.

  Grouping still runs through `library_scan_progress`.
- **Evidence:** DECISIONS-TO-REVIEW.md:378-402. CONTRIBUTING.md:361-379. ui/library.js:841. sync_commands.rs:34-42.
- **Fix (recommendation):** Give both docs one shared "still direct" list: grouping (#168, decided, linked to DECISIONS), import, recycle, collection add, develop_save and the #166(d) writes. Link CONTRIBUTING 6b's order of preference.
- **Verifier:** LOW: the decision is recorded in DECISIONS and in #168, so the cost is discoverability.

**DXC-35 · Old-bug narration in docs that should describe current behaviour** — history-narration · CONFIRMED · found by D13
- **Where:** `docs/async.md:29` (also `docs/design/task-system.md:217-226`, `:289-291`, `docs/design/messaging.md:13-17`)
- **What:** async.md tells the 2026-08-09 and 08-15 incident stories, and messaging.md tells the story of the 08-16 overclaim. task-system §3 and §4 describe fixed bugs in the present tense ("today is welded"; #25 "autocommits per photo"), and the Fixed note names functions that no longer exist.
- **Evidence:** async.md:29-39, 59-66, 79-82, 188-194, 309-315. task-system.md:217-227 and :289-291 (#25 was fixed in 11bdd88). messaging.md:13-17.
- **Fix (recommendation):** Keep the rule each incident produced and cut the incident story. Move the present-tense bug text in §3/§4 into the past tense or into the §15 record.
- **Verifier:** Confirmed. The library_merge_groupings/library_split_grouping note is stale too.

**DXC-36 · The 'docs and comments describe current behaviour; history goes in the commit message' rule is in no repo doc, and CONTRIBUTING's style works against it** — missing · CONFIRMED · found by D15
- **Where:** `CONTRIBUTING.md:441` (also `README.md:276-283`, `docs/async.md:30-39`, `docs/architecture/data.md:137-141`)
- **What:** The rule exists only in per-user agent memory. CONTRIBUTING 8 never states it, and CONTRIBUTING's intro ("the mistake is named") encourages narration. As a result, sessions keep writing history into docs and comments.
- **Evidence:** CONTRIBUTING.md:451-458 covers only closed list items. Examples of history narration: README.md:276-283, async.md:30-39, data.md:137-141, ui/index.html:276-281.
- **Fix (recommendation):** Add the rule to CONTRIBUTING 8 in one paragraph, and say whether CONTRIBUTING's own "the mistake is named" rationale is an exception. The exact scope is JW's call.
- **Verifier:** The rule is absent from CONTRIBUTING. LOW because it is a missing style rule, not a misleading fact.

**DXC-37 · CONTRIBUTING 6b and messaging.md name `bus_await`, which was removed on 2026-08-29** — inaccurate · CONFIRMED · found by D15
- **Where:** `CONTRIBUTING.md:370` (also `docs/design/messaging.md:36-38`)
- **What:** CONTRIBUTING lists `bus_await` as a waiting mechanism, and messaging.md says it collects the reply. Since 9078f98 no such command exists. CONTRIBUTING's next bullet already says so, so the section contradicts itself.
- **Evidence:** There is no `bus_await` in ui/ or app/; the only hit is the tools/ui-smoke/checks.js:1084 assertion that nothing calls it. sync_commands.rs:13.
- **Fix (recommendation):** Drop `bus_await` from CONTRIBUTING:370 (keep Bus::call / PendingReply::wait), and rewrite messaging.md:36-38.
- **Verifier:** Confirmed.

**DXC-38 · The glossary says the code standardises on pile/image in MCP tools, but the tools say frame and stack, and 'frame' has no entry** — inaccurate · CONFIRMED · found by D15
- **Where:** `README.md:86` (also `README.md:384`)
- **What:** "Words we use" says to match the bold words (pile, image) "in code, tests, and MCP tools". The MCP tools use frame (list_frames, update_frame, etc.) and stack (rank_stack). The glossary has no "frame" entry, and README:384 gives sheet_for_stack as an anti-example while rank_stack ships.
- **Evidence:** The tool names in crates/mcp-proxy/tools.json. README.md:83-104.
- **Fix (recommendation):** Add "frame" to the glossary and call rank_stack legacy (or rename it). Which word is canonical is JW's call.
- **Verifier:** Confirmed.

**DXC-39 · README says the model download is ~81 MB; fetch-models.ps1 fetches about 1.5 GB including the masking-trial set** — inaccurate · CONFIRMED · found by D15
- **Where:** `README.md:424` (also `docs/REVIEWS-WANTED.md:31`)
- **What:** README calls fetch-models.ps1 ~81 MB. The script also downloads BiRefNet, BiRefNet_lite and two EfficientViT .pt files, about 1.5 GB in total.
- **Evidence:** crates/vision/fetch-models.ps1:9-18. The MODELS.md:10-14 and :27-30 byte counts. REVIEWS-WANTED.md:31 ("1.4 GB"). TODO-2026-08-29.md:1344.
- **Fix (recommendation):** Give the real size, or split the script so the app set is ~92 MB and the trial set is opt-in (todo #190). Make README, REVIEWS-WANTED and MODELS.md agree.
- **Verifier:** Confirmed: about 1.41 GiB, roughly 18 times the stated size.

**DXC-40 · REVIEWS-WANTED's 'Notes left' paragraphs have no owner and never leave, against its own rule and CONTRIBUTING 8** — unclear-instruction · CONFIRMED · found by D15
- **Where:** `docs/REVIEWS-WANTED.md:42` (also `CONTRIBUTING.md:451-458`, `docs/guides/adversarial-reviewer.md:125-127`)
- **What:** The process says lines are deleted once they are recorded or fixed, and that each finding has an owner. The file also holds "Notes left" paragraphs with no owner and no todo number. It is unclear whether those are open findings or closed ones.
- **Evidence:** REVIEWS-WANTED.md:8-12 against :42-66. adversarial-reviewer.md:125-127 (open findings need an owner).
- **Fix (recommendation):** Turn each note into a todo (and cite it) or delete it. Add one sentence saying the file holds only unreviewed merges and findings that have an owner.
- **Verifier:** Confirmed. The count is 6-7 blocks, not eight, and one of them ("no findings left") should already be gone.

**DXC-41 · A DECISIONS 'reverse' option repeats an approach concerns.md records as tried and reverted** — unsound-reasoning · CONFIRMED · found by D15c
- **Where:** `docs/DECISIONS-TO-REVIEW.md:205`
- **What:** The profile-wait entry offers, as its reversal, showing the camera's embedded preview "so nothing wrong-coloured is ever drawn". concerns.md records that embedded-preview-first (8187b4a) was reverted. Canon's JPEG caused a visible colour pop and a geometry shift, so it is itself the wrong-coloured picture.
- **Evidence:** docs/concerns.md:10-52. DECISIONS-TO-REVIEW.md:198-207.
- **Fix (recommendation):** Change the reverse option to concerns.md's recommended route (a cached low-res render of our own pipeline), or cite the concern and its artifacts.
- **Verifier:** Confirmed. The memory lockup was later fixed by a 2048 px cap, but the colour and geometry artifacts stand.

**DXC-42 · Pointing a worktree at main's target/ contradicts CONTRIBUTING and is superseded by sccache** — contradiction · PLAUSIBLE · found by D01, D04, D15, D15c
- **Where:** `docs/DECISIONS-TO-REVIEW.md:165` (also `:166`, `CONTRIBUTING.md:34-36`, `:166-167`, `:172-173`, `README.md:355`, `devtools.rs:1095`)
- **What:** Possibly: the entry endorses `CARGO_TARGET_DIR=<main>/target` while the app is closed. CONTRIBUTING says "Don't point the worktree at the main target/", and sccache (on since 08-29) may remove the reason for the workaround. The timing figures disagree: "13 min at full speed, much longer at -j 2" against CONTRIBUTING's "a cold -j 2 build is ~13 min".
- **Evidence:** CONTRIBUTING.md:34-44 (sccache, f2b5337). CONTRIBUTING.md:172. The entry was added in 1b49b38 (2026-08-23), before sccache.
- **Fix (recommendation):** Remove the entry or mark it "superseded by sccache (CONTRIBUTING section 1)". Keep one cold-build figure, in CONTRIBUTING only.
- **Verifier:** The contradiction is weaker than claimed: "only safe while the app is closed" answers CONTRIBUTING's reason, and sccache recorded 0% cross-worktree hits once. The timing disagreement is real.

**DXC-43 · #168 and the DECISIONS entry it cites describe different transports** — contradiction · PLAUSIBLE · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1003`
- **What:** Possibly: #168 sends the request as a bus request to one receiver, with grouping/done on the reply path. The DECISIONS entry says the UI "publishes" grouping/ensure, records JW's "no replies. Send and forget", and says JW rejected an awaited reply. A builder may not be able to tell which one JW approved.
- **Evidence:** DECISIONS-TO-REVIEW.md:382-387 and :399-400, against TODO-2026-08-29.md:1003-1020.
- **Fix (recommendation):** Make one of them authoritative, and record whether grouping/done is a reply or a broadcast.
- **Verifier:** The conflict is narrower than claimed. #168 "waits for nothing", so its reply path is send-and-forget, not the rejected awaited reply. The wording should be aligned, but rebuilding the rejected design from it is unlikely.

**DXC-44 · The SeqId seam does nothing, but docs say writes 'chain and are undone together'** — reconsider-decision · PLAUSIBLE · found by D13
- **Where:** `docs/design/task-system.md:329` (also `docs/building-mcp-tools.md:98-104`, `docs/design/task-system.md:743`)
- **What:** Possibly misleading: seq is threaded through, but stored nowhere, and undo ignores it. building-mcp-tools.md:100 says the id exists "so writes can chain and be undone together", and the MCP tool tells callers to "Pass sequence_id to chain more updates". Neither has any effect.
- **Evidence:** crates/catalog/src/lib.rs:378-379 (`let _ = (actor, seq)`). mutations/flag.rs:15 and :53-64. mutations/history.rs:120 (mints a fresh SeqId on undo). No seq column in schema.rs. mcp.rs:1243.
- **Fix (recommendation):** Correct building-mcp-tools.md (and §5 where needed) to say the id is threaded but neither stored nor used. For JW to decide, as a reconsideration of decision #24: store seq in history so a chained sequence undoes as one step, or remove sequence_id from the MCP tool until something uses it.
- **Verifier:** The code checks out, but §5 (:333-334) already says "not persisted". The false text is building-mcp-tools.md:100 and the MCP tool's invitation to chain.

**DXC-45 · No CLAUDE.md: nothing loads the critical rules into a fresh session automatically** — missing · PLAUSIBLE · found by D15
- **Where:** `ARCHITECTURE.md:16`
- **What:** Possibly a gap. The repo has no tracked CLAUDE.md or AGENTS.md, so the hard rules reach a session only if it chooses to read README and then CONTRIBUTING. These are the rules on -j 2 and one build at a time, worktrees, not killing the app, schema claims and no sync work on the window thread. The run instructions a session is most likely to find first contradict them (DXC-5).
- **Evidence:** `git ls-files` shows no CLAUDE.md and no AGENTS.md. ARCHITECTURE.md:16. README.md:347.
- **Fix (recommendation):** AI recommendation: add a short tracked CLAUDE.md that lists the 6-8 hard rules in one line each and @-links README, CONTRIBUTING and ARCHITECTURE, kept as pointers so it can't drift.
- **Verifier:** The fact holds, but the consequence is overstated: per-user memory already carries many of these rules. This is a recommendation, not a defect.

**DXC-46 · No doc weighs the statically linked ONNX Runtime against SPEC N-7's 30 MB installer budget** — missing · PLAUSIBLE · found by D15c
- **Where:** `docs/DECISIONS-TO-REVIEW.md:640`
- **What:** Possibly: ONNX Runtime is linked statically (debug exe 37.0 to 59.1 MB, about +22 MB), while SPEC N-7 sets "Installer < 30 MB (excluding optional ONNX models)". No doc says whether a release installer still fits, or whether N-7 is relaxed.
- **Evidence:** docs/SPEC.md:251. DECISIONS-TO-REVIEW.md:640-645. TODO-2026-08-29.md:1241-1244.
- **Fix (recommendation):** Measure a release build and add the result to #175's options (load-dynamic versus static ort), or mark N-7 as under review.
- **Verifier:** The gap is real. A release-installer breach is not established: the sizes are debug builds.

### NIT

**DXC-47 · '(@ARCHITECTURE.md, crate rules)' points to a section that doesn't exist** — broken-reference · CONFIRMED · found by D01
- **Where:** `CONTRIBUTING.md:254`
- **What:** ARCHITECTURE.md has no "crate rules" heading. The migration rule is under "The crate workspace".
- **Evidence:** ARCHITECTURE.md:59 ("## The crate workspace (@Cargo.toml)"); the rule is at :94-98.
- **Fix (recommendation):** Change the reference to '@ARCHITECTURE.md, "The crate workspace"'.
- **Verifier:** Confirmed. The rule is findable, but the label is not a real section name.

**DXC-48 · Grouping terminology and key description differ between docs** — duplication · CONFIRMED · found by D12
- **Where:** `docs/architecture/data.md:17` (also `docs/app.md:520-523`, `docs/architecture/ingest.md:57-61`)
- **What:** data.md's diagram still says a grouping "is derived", while app.md uses pile, with persisted piles. app.md and ingest.md repeat a keys paragraph ("keyed by collection path | first filename") that omits the pile uuid. data.md:177-182 explains the uuid correctly.
- **Evidence:** app.md:39-57 and :520-523. ingest.md:57-61. data.md:17-25 and :177-182.
- **Fix (recommendation):** Use "pile" in data.md's diagram, and keep the keys paragraph only in data.md, with links from the other two.
- **Verifier:** Confirmed. app.md:57 notes that the code still says "grouping", so the term is stale, not wrong.

**DXC-49 · The card-write rule is worded differently in three docs** — contradiction · PLAUSIBLE · found by D12
- **Where:** `docs/app.md:139` (also `docs/architecture/data.md:236`)
- **What:** Possibly confusing: app.md and data.md say Storylight never writes to a source card. ingest.md says the card is read-only except for the user-invoked, verified delete_from_card.
- **Evidence:** docs/architecture/ingest.md:11-16, against app.md:139 and data.md:236.
- **Fix (recommendation):** Use ingest.md's wording in all three places.
- **Verifier:** Both absolute lines sit next to text naming delete_from_card, so this is a wording-consistency nit.
