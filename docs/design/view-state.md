# View state: one JSON of what the screen shows, changed only by named transformations

Status: BUILT 2026-10-18 (#766, #767; VS0-VS8 all landed). All UI state is in one store (view + data), changed only by named, tested transformations, with reconcile after every change and static checks against new loose state. The measures are in §7. Not yet seen in JW's running app: the first build after 497f7c09 is the real test. One open product question: whether reopening Storylight lands on Welcome (today's behaviour, the one built) or goes straight back to where he was. That's JW's call, and it's a one-line change.
Agreed with JW 2026-10-11 ("ok", plus one central, tested home for transformations); lit-html for drawing. JW: "investigate a redux-like reset. I would rather rip off the
bandaid as early as possible ... I don't need redux. I need 'a json with view state' and 'known transformations'."
The inventory below was made read-only on main the same day.

## 1. In plain English

Today every screen keeps its own notes about what it's showing, in about 140 loose variables. It also leaves some notes
in the page itself: whether a stack is open is "does the drawer element exist?", checked in 39 places, and which screen
is showing is a CSS class, checked in 64. When something redraws, each piece has to remember to put its own notes back.
That's the bug family behind "dragging a stack dropped me back to the collection".

The plan: one plain JSON object says what the screen should show, and nothing changes it except a fixed list of named
changes ("open stack X", "pick photo Y", "next Winnow page"). The screen is drawn from that object, once per frame,
however many changes arrived in that frame. Data from the catalog (flags, stacks, edits) lives in a second JSON object,
changed only by the facts the core sends. Undo stays where it is (the core's history). The screen follows the data and
never has to be told how to put itself back.

## 2. What exists today (inventory, 2026-10-11)

- **Navigation**: `openCollection`, `openGrouping`, `openLoupeG`, `loupeFrames`, `stackCol`, `previewView`, `fullView`
  (26 member writes), `winnowState`, `developContext`, `currentDevelopPath`, `hdrState`, `settingsSection`,
  `analysisPath`. There's no level variable: level 1/2/3 is inferred from three variables plus whether `.stack-loupe`
  exists.
- **View options**: flagFilter, sortKeys, loupeSize, drawerJustified, expandedBrackets, palette (26 member writes),
  Develop's tool toggles and zoom, preset and Auto fix strength, the Import screen's sets.
- **Selection and focus**: focusFile (11 writes, in two files), frameSelection, frameAnchor, gridAnchor,
  selectedGroupings (18 writes), palette.sel, fullView.index, developContext.index.
- **Mirrors of catalog data**: groupings (14 writes from scans, partials, facts and reorders), groupingsCache, flagMap,
  dimsMap, bracketMap, qualityScores, labelMap, handScores, developState (32 member writes), and about 20 smaller ones.
- **In the DOM**:
  - the active screen is `.active` (64 reads), and "a stack is open" is the drawer node's existence (39 reads);
  - body classes loupe-open, stack-col, sc-one-wide, preview-view-open, fullview-open and winnow-view, with 26 CSS
    selectors on them;
  - `.selected` and `.winnow-off` are read back as state;
  - the open header menu is read from `[hidden]` before a rebuild and re-opened after;
  - scroll positions live only in the DOM.
- **localStorage**: 15 keys (sizes, tabs, collapsed cards, palette recents and settings, Winnow details, Auto fix
  strength, and so on).
- **Rendering**:
  - renderCollection rebuilds the whole grid with innerHTML on every change (38 innerHTML writes in library.js).
  - expandStack builds the drawer with innerHTML.
  - There's one rAF-coalesced render, the drawer layout; Develop coalesces with flags.
  - Facts call paint functions directly; photo.flag.changed alone calls seven of them.
- **Undo**: library and Develop history live in the core; the UI repaints from the facts. No view state is restored,
  so each case is patched where it bit (#750's drawer-kept path).
- **Where was I**: only the open collection's path is saved. No stack, photo or level.

## 3. Design

### 3.1 Two JSON objects, one log of transformations

```js
view = {                       // what the screen should show; plain data, no DOM, no functions
  screen: "library",           // home | import | library | develop | analysis | hdr | settings
  library: {
    collection: "<uuid>",      // null at the library root
    level: 2,                  // 1 grid, 2 stack column + drawer, 3 + preview
    stack: "<stack key>",      // the open stack
    photo: "<path>",           // the cursor (focusFile today); the previewed photo at level 3
    selection: { stacks: [], photos: [], anchor: null },
    size: "m", sort: { collection: "time", stack: "time" }, flagFilter: "all",
    winnow: null,              // { page, pass, details } while winnow-view is open
    full: null,                // { index, zoom, cx, cy } while full-view is open
    menu: null,                // the open header menu
    scroll: { grid: 0, column: 0, frames: 0 }
  },
  develop: { photo, tab, tool, zoom, from },   // `from` replaces developContext's back-trail
  palette: { open, query, sel, expanded: [] },
  hdr: { ... }, analysis: { ... }, settings: { section }, import: { ... }
}
data = {                       // mirrors of the catalog, keyed; changed only by facts and their replies
  collections: { [uuid]: {...} },
  stacks: { [key]: { photos: [paths], name, cover, ... } }, order: { [collection]: [keys] },
  photos: { [path]: { flag, dims, label, score, quality, bracket, edit, ... } }
}
```

- Timers, observers, in-flight counters and scan generations stay as plain module variables. They're plumbing, not
  state, and are never drawn.
- localStorage keeps only per-viewer preferences, and those load into `view` at start.

### 3.2 Known transformations

- `dispatch({ type, ...args })` is the only way to change either object.
- Each type is a named pure function, `(view, data, args) -> { view, data }`, registered in one table (ui/state.js).
  It copies only what it changes, so an unchanged slice keeps its identity.
- View types include `library.stack.open`, `library.level.set`, `library.photo.move`, `library.select`,
  `library.size.set`, `winnow.page.next`, `palette.open`, `develop.open` and so on.
- Data types are the facts: `fact/photo.flag.changed`, `fact/stack.changed` and so on. There's one per fact topic; today
  the topic list is in the inventory.
- A user action that writes to the catalog is two things:
  - the bus request, as now;
  - an optimistic data change tagged with the request's id.
  The reply or fact for that id confirms it, and a refusal rolls it back.
- **Reconcile**: after every data change, one rule fixes the view.
  - If the open stack no longer exists, open the stack that now holds `view.library.photo` With no cursor, open the stack (of two photos or more) that holds the MOST of the old open stack's photos, a tie going to the earliest in order; none survives, the grid (Tech Lead 1630; this replaced the drawer's own `stackHolding` fallback, VS8 7c).
  - If the cursor's photo is gone, move it to its neighbour.
  - Under a flag filter (`view.library.flagFilter`, #783): when a flag takes the cursor's photo out of the filter and the open stack
    still has photos that pass, the NEXT one in the drawer's shown order (else the previous) inherits the cursor, the selection of
    one, the preview at level 3 and the full-view picture; the flagged photo alone leaves a multi-selection. When no photo of the open
    stack passes, the next stack in the grid's order that has a passing photo (else the previous one, else the grid) opens at the
    same level on its first passing photo (a stack opens picks first), selected alone. Undo brings the photo or the stack back but
    does not move the view back: view moves are not undo steps (§3.4). An EMPTY filter (nothing ticked) moves nothing at all (#784): it lasts `EMPTY_FILTER_SECONDS` (7), nothing is shown, and then
    everything is ticked again; ticking a box within the time is the switch from one filter to another, and the rule above then runs for
    the new filter. The screen's part is `SL.render` in ui/library.js (the next
    stack is a stack switch; the photo that left shrinks away as a clone in an overlay and the others slide, 200 ms).
  - At level 2 or 3 the cursor must be in the open stack (Tech Lead's ruling, 2026-10-11). A photo that still exists but was
    dragged out of the open stack counts as gone from this view: the cursor moves to its neighbour in the open stack, or to the
    grid if that stack is now empty.
  - Every lookup is O(1): `data.stackOf[path]` (photo to stack key) is kept up to date by the `fact/*` transformations.
  - If the selection lost members, drop them.
  This one rule replaces today's case-by-case "keep the drawer" code. It's what makes undo, merges, drags and scans
  land correctly.
- Every dispatch goes into an action log in dev mode, with the time the transformation took and the time of the frame it
  was drawn in. It's the same store as the command timings, so it's another row in Efficiency.

### 3.2a One home for every transformation, and every one tested (JW, 2026-10-11)

JW: "I want to make sure there's a central spot for object transformations and we have tests for those."

- Every transformation lives in one folder, `ui/state/`.
  - `transforms.js` holds the table: one entry per type, the name, and the function.
  - Long ones go in their own file next to it (`library.js`, `develop.js`, `facts.js`) and are registered in the table.
  - Nothing else in the UI changes `view` or `data`.
  - The UI loads `ui/state/` as plain scripts, the same files Node loads in tests. They have no DOM, no bus and no
    timers, so they run anywhere.
- Each transformation is pure. It takes (view, data, args) and returns a new { view, data }, copying only what it
  changes, so an unchanged slice keeps its identity.
- **Tests:** `node tools/state-test/run.js`, no dependencies, the same style as `tools/ui-smoke/contract.test.js`. It
  runs in well under a second and is part of the suite that gates landing. It checks four things:
  - For every registered type: at least one case with given state and args and the expected result. The run fails if a
    type in the table has no case.
  - Inputs are deep-frozen in every case, so a transformation that mutates its input fails.
  - Unchanged slices are the very same object afterwards (identity, not just equal). That's what lets the renderers skip
    work.
  - Reconcile's rules each have their own cases: the open stack removed, the cursor's photo removed, selection members
    removed, an undo that brings a stack back.
  - Sequences: a case can be a list of actions, such as 20 picks then 10 undo facts, checked against the final state, so
    "a stack of changes" is tested as a stack.
- ui-smoke keeps checking the screen. It tests drawing; Node tests the transformations.

### 3.2b Drawing tool: lit-html (JW's ok, 2026-10-11)

The renderers use lit-html, vendored as one file in `ui/vendor/`, with no build step and nothing fetched. It suits our
text templates: written once, only the parts whose values changed are updated, and keyed lists come from its `repeat`.
The skip-if-unchanged check per renderer (3.3) is ours either way.

### 3.3 Drawing: once per frame, from the objects

- `dispatch` marks the frame dirty. One `requestAnimationFrame` runs every renderer with (new, previous).
- Each renderer looks only at its slices and returns at once if they're unchanged (an identity check, so it's cheap).
  It patches what changed: keyed children (grid cards by stack key, figures by path), class and attribute changes. The
  innerHTML rebuild of the grid goes away.
- Body classes and `.active` are set by renderers from `view` and never read back. A ui-smoke static check fails the
  suite if code outside a renderer reads `classList.contains`, the drawer's existence or `.active` as state.
- Twenty dispatches in one frame make one draw. This is JW's "window is redrawing, got 3 state changes, make sure they
  all go out at once", for the UI itself.

### 3.4 A stack of changes and undo

- Changes are applied in order, each against the result of the last. A burst of 20 P presses is:
  - 20 optimistic data changes;
  - one draw per frame;
  - 20 confirmations as the replies arrive, each idempotent, so a confirmed change changes nothing again.
- Undo and redo stay in the core's history. Each undo comes back as facts, then data changes, then reconcile, then one
  draw. Undoing ten steps quickly is ten fact batches and at most ten draws, often fewer when they fall in one frame. The
  view lands where the data says, with no special path per command.
- View changes (opening a stack, changing size or page) are not undo steps, as in Lightroom. If JW wants "back" to walk
  view history, the log in 3.2 already holds it.
- "Where was I": `view` minus selection and scroll is saved to the core (debounced, 1 s) and restored at start. Reopening
  Storylight comes back to the same collection, stack, level and photo.

### 3.5 What agents and tests get

- The MCP `screen_get` returns `view` as it is.
- ui-smoke drives `dispatch` and checks `view` and the DOM, and no longer has to guess state from classes.
- An agent can say "open stack X at level 3" in one call.

## 4. Order of work (each step lands working, behind no switch)

1. ui/state.js: the two objects, dispatch, the transformation table, the frame scheduler, the dev action log, and
   reconcile. Tests on the core alone.
2. **Data mirrors** move into `data`: flagMap, dimsMap, groupings, qualityScores, labels, scores, develop edit. Each
   fact handler becomes a `fact/*` transformation, and the seven paint calls per flag become renderers.
3. **Navigation** moves into `view`: screen, collection, level, stack, photo, preview, full, winnow and develop's `from`.
   This removes the 39 drawer-exists checks and 64 `.active` reads, and the body classes are derived.
4. **Selection and focus**, then **view options** (size, sort, filter, menus, palette).
5. **Renderers become keyed patches**, the grid first, then the drawer and column, then Home.
6. **Develop, HDR, Analysis, Settings, Import** move their slices in.
7. "Where was I" persistence, and the static check that bans new loose state.
8. Delete the old variables and paths, `developContext`, the drawer-kept special cases and the reopen-menu trick.

Freeze: during steps 2-5 no other change touches library.js's state or render paths; small fixes elsewhere carry on.

## 5. Measures (before step 1, and after each step, on Witchy Photo Shoot with Jo: 1,797 photos, 156 stacks)

- The time from a P press to the paint of that card, and to the flag outline in preview-view.
- The time of one full grid render today (renderCollection), against one keyed patch after.
- A burst of 20 P presses in 2 s: draws per second, the worst frame, and when the last one shows.
- Undo 10 steps quickly: the time to the last correct paint, and whether the level and stack stayed right.
- The cost of `dispatch` plus the transformation itself. The aim is under 0.2 ms each; each is logged, so this shows.
- Long frames (#762) during each case.

Targets: a flag paints within one frame (16 ms) of its key press on that collection. No frame over 50 ms in the burst.
Undo lands with the right level and stack every time.

## 6. What this does not change

- The core, the bus, the commands, the catalog and history are unchanged; this is the UI's own state.
- No framework: plain JS plus lit-html (one vendored file) for drawing.
- The look and behaviour of every screen stays the same; this is plumbing. Any visible change is a bug, caught by the
  existing ui-smoke checks that already pass.

## 7. Baseline before step 1 (VS0, Dev-2, 2026-10-11, main 7cb374cd)

This is the yardstick for the UI-side cost of every later step (Tech Lead, 2026-10-11): a synthetic collection in headless Chrome repeats
and measures only the UI. The time a key press spends in the core (the bus, the catalog) is not counted here; the Efficiency store covers
that. **The target to beat is the P on a grid card: 33-60 ms to paint against 16 ms** (paintGridFlags walking every card); VS2 and VS5
should remove it, and each step's re-run shows that line.

How: `node tools/ui-smoke/build.js <out.html> --baseline`, then `node tools/ui-smoke/baseline-run.js <out.html>`. It runs the real
ui/*.js in headless Chrome (real time, a 1600x1000 window) over the stub bus, on a **synthetic** collection of Witchy's size: 156
stacks, 1,797 photos, 156 cards and 2,255 DOM nodes. So these are the UI's own costs, not the catalog's, and not the real app
or the real photos (Storylight was closed; nothing was run in JW's app). The machine was shared with other builds, so each
case is given as the quiet run, with the loaded run beside it; later steps are compared by running the same command.

| Case | Quiet run | Loaded run |
|---|---|---|
| One full `renderCollection` (median of 7) | 20-36 ms | 37 ms, a 95 ms long frame |
| P on a grid card: key to handler done / to the second frame | 7.6-12 ms / 33-60 ms | 12 ms / 107 ms |
| P in an open stack (level 2): handler / second frame | 2.4-3 ms / 33 ms | 5.4 ms / 89 ms, one 69 ms long frame |
| P in preview-view (level 3): handler / second frame | 2.6-3.7 ms / 34 ms | 5.2 ms / 89 ms |
| Burst of 20 P in 2 s, grid: handler median (worst) / draws per s / worst frame gap / last paint | 5.3-6.6 (11) ms / 60 / 33 ms / 2.3 s | 11.5 (17) ms / 22 / 83 ms / 3.5 s |
| Burst of 20 P in 2 s, open stack: same | 2.4 (4.4) ms / 60 / 17 ms / 2.3 s | 5.1 (7.6) ms / 25 / 67 ms / 3.2 s |
| 10 quick undos (facts 40 ms apart), open stack: handler median (worst) / last correct paint after the last fact | 6.6 (8.5) ms / 49 ms | 14 (25) ms / 85 ms, a 61 ms long frame |
| ...level and stack right after each of the 10 | yes, all 10 | yes, all 10 |

Reading: a flag is within one frame in the handler (under 16 ms) on a quiet machine, but a P press on the grid costs 8-12 ms of
handler alone (`paintGridFlags` walks every card), which is most of a frame; a press in the drawer is cheap. A full grid render is
20-36 ms, over one frame. Under load the long frames (50-95 ms) appear. The cost of `dispatch` plus a transformation is measured when
step 1 exists (aim under 0.2 ms each). Long frames come from a dev-mode `long-animation-frame` observer in the baseline page,
which #762 will replace.

### 7.1 Re-run after VS2, part 1: the flags live in `data` (Dev-2, 2026-10-11)

Flags moved into `data.photos`; every flag change (a key, Claude, an undo) is a dispatch, the screen is drawn from a renderer once per
frame, and only the grid cards that hold a changed photo repaint their marks. Same command, same synthetic collection, a quiet machine:

| Case | Baseline | After |
|---|---|---|
| P on a grid card: key to handler done | 7.6-12 ms | 0.4 ms |
| ...to the second frame (the floor is 2 frames, 33 ms) | 33-60 ms | 34 ms (a loaded run: 60-70 ms, as the baseline's) |
| P in an open stack: handler / second frame | 2.4-3 ms / 33 ms | 0.4 ms / 33 ms |
| P in preview-view: handler / second frame | 2.6-3.7 ms / 34 ms | 0.5 ms / 42 ms (33 ms in other runs) |
| Burst of 20 P in 2 s, grid: draws per s / worst gap / last paint | 60 / 33 ms / 2.3 s | 60 / 17-33 ms / 2.2 s |
| 10 quick undos: handler median / last correct paint after the last fact | 6.6 ms / 49 ms | 0.1 ms / 51-58 ms |
| Level and stack right after each undo | 10/10 | 10/10 |

The floor, shown and not assumed (Tech Lead, 2026-10-11): a dispatch that changes nothing, measured the same way (the call to the
second frame), takes **33.3 ms** (three runs: 33.3, 33.3, 33.4). So 33 ms is two frames of the harness, and the flag change (33-41 ms
in the same runs) is at the floor. The time from the key event to the end of the callback that drew the change is **20 ms median**
(14-24 ms in eight presses, three runs: 20.5, 22.1, 19.7): about one frame, 16.7 ms, plus a few ms of painting.

The target line, P on a grid card to paint: 33-60 ms against 16 ms. It is at the two-frame floor of the measurement (the key is
handled, the next frame paints it, the next frame is where the harness looks), and the handler no longer does the painting. The grid's
own stale check (all cards) still runs in the frame; VS5 removes it with the keyed patch.

### 7.2 VS2 part 2: the stacks live in `data` (Dev-2, 2026-10-11)

`groupings` (the open collection's stacks) and `groupingsCache` (the last stacks seen per collection) are now `data.open` and
`data.cache`; the old names are accessors over the store until VS8, and `data.stacks`, `data.order` and `data.stackOf` index the open
collection for reconcile. Re-run (a loaded machine, other builds running): full renderCollection 26-40 ms, P on a grid card handler 0.3-0.5 ms,
key to the end of the draw 23-29 ms, the no-op 33-56 ms (it moves with the load, the flag change moves with it), 10 quick undos
10/10 right. Unchanged from 7.1 within the noise.

### 7.3 The VS2 baseline, next to VS0 (Dev-2, 2026-10-11, main a4426587, three runs on a loaded machine)

Every flag, dimension, label, score, quality score, stack list and the Develop edit is in the store. The machine was busy with other
builds, so the frame-bound lines move with the load; the no-op line (a dispatch that changes nothing, which is the harness's own floor)
is given beside them so each can be read against it. The handler lines do not move with load.

| Case | VS0 (quiet) | VS2: best run | VS2: worst run |
|---|---|---|---|
| The harness floor: a no-op dispatch to the second frame | not measured (2 frames = 33 ms) | 36 ms | 80 ms |
| P on a grid card: key to handler done | 7.6-12 ms | 0.3 ms | 0.5 ms |
| ...to the second frame | 33-60 ms | 50 ms (floor 36) | 75 ms (floor 80) |
| ...key to the end of the draw | not measured | 25 ms | 44 ms |
| P in an open stack: handler / second frame | 2.4-3 ms / 33 ms | 0.5 ms / 40 ms | 0.5 ms / 73 ms |
| P in preview-view: handler / second frame | 2.6-3.7 ms / 34 ms | 0.5 ms / 50 ms | 0.5 ms / 96 ms |
| Burst of 20 P in 2 s, grid: handler / draws per s / worst gap | 5.3-6.6 ms / 60 / 33 ms | 0.5 ms / 55 / 50 ms | 0.4 ms / 25 / 67 ms |
| 10 quick undos: handler / last correct paint after the last fact | 6.6 ms / 49 ms | 0.1 ms / 71 ms | 0.1 ms / 106 ms |
| Level and stack right after each undo | 10/10 | 10/10 | 10/10 |
| One full renderCollection | 20-36 ms | 22 ms | 41 ms |

Reading: the work the key press does in its own handler fell from 7.6-12 ms to 0.3-0.5 ms (the paint moved to the frame), and level
and stack stay right through ten undos. The frame-bound numbers are no better than the floor on a loaded machine and no worse than
it: P on a grid card to the second frame is within 14 ms of the no-op in the best run, and the worst run is the load. A quiet-machine
re-run is the number to quote; I will repeat it when the machine is idle. The target (a flag within one frame, 16 ms) is met in the
handler and is limited by the frame loop in the harness; the remaining per-frame work (the grid's all-card stale check) goes with VS5.

### 7.4 The baseline after VS3, next to VS0 (Dev-2, 2026-10-11, three runs; the first two on a quiet machine)

Navigation (screen, level, stack, cursor, winnow, full-view) is in the store; the machine was quiet for two of three runs (the no-op floor
is 33 ms: two frames), which is the first time the frame-bound lines can be read as they are.

| Case | VS0 | VS3: quiet runs | VS3: the busy run |
|---|---|---|---|
| The floor: a no-op dispatch to the second frame | not measured | 33.2 / 33.4 ms | 46 ms |
| P on a grid card: key to handler done | 7.6-12 ms | 0.3-0.4 ms | 0.3 ms |
| ...to the second frame | 33-60 ms | **33.3 ms (the floor)** | 49 ms |
| ...key to the end of the draw | not measured | 19.6-19.9 ms | 25.5 ms |
| P in an open stack: handler / second frame | 2.4-3 ms / 33 ms | 0.3-0.4 ms / 33.4-33.5 ms | 0.3 ms / 50 ms |
| P in preview-view: handler / second frame | 2.6-3.7 ms / 34 ms | 0.2-0.3 ms / 33.4-33.5 ms | 0.3 ms / 51 ms |
| 20 P in 2 s, grid: handler / draws per s / worst gap | 5.3-6.6 ms / 60 / 33 ms | 0.3 ms / 60.7 / 16.8 ms | 0.3 ms / 39 / 217 ms |
| 10 quick undos: handler / last correct paint after the last fact | 6.6 ms / 49 ms | 0.1 ms / 58 ms | 0.1 ms / 69 ms |
| Level and stack right after each undo | 10/10 | 10/10 | 10/10 |
| One full renderCollection | 20-36 ms | 14-19 ms | 14 ms |

Reading: on a quiet machine a P on a grid card is painted at the floor of this harness (two frames) and the key reaches the end of the draw
in 20 ms, about one frame; the burst holds 60 draws a second with no frame over 17 ms. The 217 ms gap in the busy run is another build on the
machine. renderCollection is 14-19 ms, which VS5 is meant to move; the quiet-machine number to compare it with is this one. Undo's last paint
after the last fact is 58 ms (a request-reply round plus a frame or two).

### 7.5 The baseline after VS4 (Dev-2, 2026-10-11; three runs, the first on a quiet machine: floor 33.2 ms)

Selection (cards and photos), the view options and the palette are in the store; nothing on this path changed since 7.4, and the numbers say so.

| Case | VS3 (7.4, quiet) | VS4: quiet run | VS4: the two busier runs |
|---|---|---|---|
| The floor: a no-op dispatch to the second frame | 33.2 / 33.4 ms | 33.2 ms | 48 / 60 ms |
| P on a grid card: handler / second frame / key to end of draw | 0.3-0.4 / 33.3 / 19.6-19.9 ms | 0.5 / 30.5 / 20.1 ms | 0.3 / 48.8-60.4 / 26.9-46.6 ms |
| P in an open stack: handler / second frame | 0.3-0.4 / 33.4-33.5 ms | 0.3 / 33.5 ms | 0.3 / 33.7-44.7 ms |
| P in preview-view: handler / second frame | 0.2-0.3 / 33.4-33.5 ms | 0.3 / 33.3 ms | 0.3 / 33.1-33.7 ms |
| 20 P in 2 s, grid: handler / draws per s / worst gap | 0.3 ms / 60.7 / 16.8 ms | 0.3 ms / 60.8 / 16.8 ms | 0.4 ms / 32-33 / 50-67 ms |
| 10 quick undos: handler / last correct paint | 0.1 ms / 58 ms | 0.1 ms / 53 ms | 0.1 ms / 52-61 ms |
| Level and stack right after each undo | 10/10 | 10/10 | 10/10 |
| One full renderCollection (median of 7) | 14-19 ms | 20.6 ms | 12.3 / 16.6 ms |

Reading: the quiet run matches 7.4 line by line, so the selection and option accessors cost nothing a P press can feel (a Set call is one
dispatch of a short list). The busier runs move with the machine, as before. **For VS5 the number to beat is renderCollection at 12-21 ms** (it
varies with the machine from run to run more than any other line: take the minimum of three quiet runs when comparing, and the P-on-a-card
line is already at the floor, so VS5's gain there is the all-card stale check going away, not the key press).

### 7.6 VS5, the grid card as a lit template (Dev-2, 2026-10-11; one run, noop dispatch floor 33.6 ms)

| | VS4 (string patch) | VS5 (lit repeat) |
|---|---|---|
| renderCollection from nothing | 12–21 ms | 21.8–27.7 ms |
| ...unchanged | 13 ms | 13.1–13.9 ms |
| ...one stack changed | 16 ms | 16.2–17 ms |
| P on a grid card, end to end (key press to the second frame) | — | 55.1 ms (sync part 0.4 ms; the floor for any frame is 33.6) |

P on a grid card no longer renders the grid: the press changes the flag in `data`, and the card's own bindings (count, bar, caption) change on the same element. Not faster than the patch for an unchanged render, because the cost is the card's inputs, not the DOM work.

Where an unchanged renderCollection's 13.1 ms goes (156 stacks, per render, inclusive; timers add a little):

| phase | ms |
|---|---|
| building the 156 card templates (`groupingCardT`) | 8.6, of which `stackCardSheets` (cover pick, sampling) 4.5 and `stackFlagCounts` 1.7 |
| `lit.render` (includes the template building above, which runs inside `repeat`) | 9.2 |
| `tagGroupingFrames` | 0.5 |
| `visibleStacks` | 0.3 |
| the header, sub-collections and the rest | about 2.5 |

So the per-stack inputs are two thirds of the cost; lit's own value checks are under 1 ms.

### 7.7 VS5, the drawer as a lit template (Dev-2, 2026-10-11; one run on a quiet machine, noop dispatch floor 33.4 ms)

| | ms to the second frame | handler (sync) |
|---|---|---|
| P on a grid card | 33.0 | 0.5 |
| P on a photo in the open drawer (a 12-frame stack) | 33.3 | 0.6 |
| P in preview-view | 33.1 | 0.5 |
| P in a 200-frame drawer | 33.6 | 1.0 |
| Ctrl-click in a 200-frame drawer | 33.0 | 7.2 |
| renderCollection: from nothing / unchanged / one stack changed | 38.8 / 23.1 / 13.9 (a loaded moment; 19-22 / 13-15 / 14-16 on the quieter runs) | |

Every press is at the floor: a frame, with the handler under a millisecond. A selection change draws the drawer's template again from the store (`figureCtx` once per render, then one `figureState` per figure); for 200 figures that is the 7.2 ms in the Ctrl-click handler, inside one frame. The synthetic 200-frame stack is built from the frames of several real stacks of the baseline collection (`tools/ui-smoke/baseline.js`, case 7).

### 7.8 VS6, the card's inputs in the store and the card memoized (Dev-2, 2026-10-18; two runs, noop floor 48-63 ms: a loaded machine)

The grid card's cover and marks read the flags and hand scores (already in `data.photos`), the quality scores (`data.quality`), and three things that were still loose objects: a photo's bracket role (`bracketMap`), the files that cannot be decoded (`undecodable`) and the copies that failed the verify (`verifyFailed`). They are now `data.photos[path].bracket|undecodable|verifyFailed`. A card's template is remembered while the stack object, the `data.photos` entry of each of its frames, `data.quality`, the opened brackets, the flag filter and the thumbnail versions are the same objects; an unchanged stack costs those comparisons.

| renderCollection, 156 stacks | before (7.6) | now |
|---|---|---|
| from nothing | 19-22 ms | 16-21 ms |
| unchanged | 13.1 ms | 6.4-6.8 ms |
| one stack changed | 14-16 ms | 5.8-8.6 ms |

What is left of the unchanged 6.5 ms: lit's `repeat` over 156 items with the comparisons (3.0-3.4 ms), `tagGroupingFrames` (0.4-0.6), `visibleStacks` (0.3-0.4), the header (0.3). With a flag filter on, `filterStacks` makes new stack objects each time, so the memo misses; that case costs what it did.

### 7.9 VS8 7a, no silent dispatch: the baseline moved, and why (Dev-2, 2026-10-18; two runs each, Chrome, 156 stacks)

| median ms | before 7a | after 7a |
|---|---|---|
| renderCollection from nothing | 11.4 / 12.4 | 17-19 |
| unchanged | 4.9 / 5.2 | 5.3 / 5.9 |
| one stack changed | 5.1 / 5.2 | 5.4 / 5.6 |
| P press (grid, drawer, preview-view), 200-frame drawer | 0.3-0.6 | 0.3-0.6 |
| big stack ctrl-click | 3.5 | 3.6 / 3.9 |

One CPU profile of 40 from-nothing renders on the 7a tree against the same tree with the old (silent) `state.js` and `page.js`: the extra time is `getBoundingClientRect` (251 ms against 1.7 ms, 6 ms a render), called from `place()` in `mountCompactHeader`, which reads the layout of the grid just drawn. Nothing is done twice and no renderer of ours redoes work. The cause is the harness: its setup showed the Library with silent writes, so the view never got its `active` class and the grid was `display: none` (a card measured 0 x 0, scroll height 0); after 7a the setup is drawn, the view is active, the 156 cards are laid out (256 x 324 px, scroll height 12,262 px) and the first read pays for that layout. So the old from-nothing numbers left the layout out, the app always paid it, and the new number is the honest one. The harness now measures a visible Library; the other cases did not move because they never forced a layout.
