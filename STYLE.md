# STYLE.md — UI conventions

Notes on how the front-end (`ui/`, no framework, no bundler) is put together, so
the next person layers a modal or a grid the way the existing ones work instead
of guessing. Companion to @ARCHITECTURE.md (the system map) and
@docs/architecture/shell.md (the native-viewport seam). Load-bearing: keep it
true in the same commit as the change.

---

## Z-index — the layering stack

There are **two** kinds of z-index in this app and they must not be confused.

### 1. Local (inside a tile / card / drawer)

Badges and overlays that sit *within* one component's own box use small numbers
(`z-index: 5`–`42`) and only compete with their siblings, because a
`transform`, `opacity`, or `position` on the card creates a **stacking context**
that traps them. These are fine as-is and independent of the global stack:

| z | on |
|--:|---|
| 5 | tile count badge (`.home-tile .tag`), nominee strip (`.stack-strip`), quality badge (`.q-badge`) |
| 6 / 7 | pick/reject flag (`.flag-badge`) / best-of-stack trophy (`.trophy-badge`) |
| 20 | stack count bubble (`.stack .count`), decode warning (`.decode-warn`) |
| 30 | drag/drop overlay + "stacking" glow (`.stack.drop-target::after`, `.stack.stacking::after`) |

### 2. Global overlays (fixed, escape their parent)

Anything `position: fixed` that floats over the whole app. Every one is on the
scale below since #421, through the variables on `:root` in `ui/index.html`
(`--z-sticky`, `--z-drawer`, ...): pick the tier by *role*, not by "bigger than the
thing it covers", and write `z-index: var(--z-<tier>)`. Where an order already
existed inside a tier it is kept with a `calc()` offset (the tasks panel is
`calc(var(--z-popover) + 10)`, over the palette).

| tier | var | z | members |
|---|---|--:|---|
| sticky chrome | `--z-sticky` | 100 | condensed collection header (`.coll-compact`) |
| drawers / sheets | `--z-drawer` | 200 | stack drawer (`.stack-loupe`), Winnow view (the drawer itself; its chrome `+10`), stack-merge bars (`#merge-bar`; `#gmerge-bar` is `+5`), the Gantt; the full view is `+5` (over the drawer), preview-view `-10` (under it) |
| popovers / dropdowns | `--z-popover` | 300 | header dropdowns and cards (`.hcard`, the health breakdown), the command palette, the Copy settings card, the paste bar, the key hint; the tasks panel is `+10` |
| context menus | `--z-menu` | 400 | right-click menus (`.ctx-menu`, `.decode-menu`, `.tr-menu`) |
| transient drag / marquee | `--z-drag` | 500 | drag ghosts, the rubber band and HDR marquee, fly-, entry- and mask-ghosts |
| modal dialogs | `--z-modal` | 600 | `.rm-overlay` and `<dialog>` (the browser's top layer already wins; a value is belt-and-suspenders) |
| startup splash | `--z-splash` | 9000 | `#sl-loading`: covers everything until first render |
| debug panels | | | `#bus-log` message-bus log (`ui/bus.js`, 2147483000): outside the scale, on purpose |

The Develop `#viewport-still` (30) is the native viewport's own placeholder, not an
overlay tier. `ui-smoke` ("overlay z-index tiers") reads the computed values.

When you add an overlay, pick the tier and use its number; don't invent a bigger
one to win a fight. If two things in the same tier overlap, that's a design
question (should they coexist?), not a z-index bump.

### The gotcha that actually breaks things: the native viewport

**The Develop `#viewport` is a native Win32 child window composited on top of the
WebView — it ignores DOM z-index entirely and always paints above every HTML
element**, no matter how large the z-index. (Same reason DOM mouse events never
fire over the photo — see @README.md "Lessons learned" and `viewport_wndproc`.)

So a DOM dropdown or modal opened *over* the Develop view (the tasks panel, a
context menu, a dialog) is **clipped by the photo** — this is the "tasks list is
above the sliders but below the photos" bug. **No z-index fixes it.** The fix is
to get the native window out of the way while the overlay is up:

- `showView()` already hides the viewport off-Develop via
  `invoke("set_viewport_rect", { x:0, y:0, w:0, h:0 })`.
- An overlay that must sit over Develop calls
  `suspendViewportForOverlay(true, "<name>")` on open and `(false, "<name>")` on
  close, rather than relying on stacking. It is counted by name, so with two
  overlays open only the last to close brings the photo back, and
  `syncViewportRect()` keeps the photo hidden while any is open. The Tasks
  panel and the health dropdown both do this (ui-smoke "overlays over Develop").

---

## Screen layout — one order on every screen (JW, 2026-09-26)

JW's guideline, for every screen and panel that has a header (Home, Import, a
collection, the stack drawer, Develop, Analysis, HDR, preview-view, full-view).
In his words: "obviously not all of those are present, there may be exceptions,
but I think in general that's a good guideline." Top to bottom,

```
(optional breadcrumbs or "where am I" indicators)
name (editable where it can be)          [orientation / height buttons] [close]
metadata (how many photos, how many picked, ...)
actions (Sort, Filter, ...) | secondary and tertiary actions (Utilities, ...)

content

pagination
```

- The size or dock buttons (full height, full width) and the close button are
  right-aligned **on the name's row**, not on a row of their own. Close is the
  outermost. They end at the header's right edge, the same edge as the other
  header rows (the Utilities button; the S/M/L picker is the View card's Size now, #808); first tried over the
  right-most photo (#672), JW, 2026-10-11: header edge (#736).
- **Utilities is on the right on every screen** (JW, 2026-10-25, "Right everywhere", #804): the everyday actions are on the left of the
  actions row and Utilities (the rare ones: Show in Explorer, privacy, View Collections, Rescan) is alone at the right end of the same row. That
  is the Library root and its Archived and Sensitive sets, a collection's header, the stack drawer, the Import screen and Develop. In the docked
  collection bar, Utilities stays last. ui-smoke checks each screen's header row.
- Auto is called **Auto fix** wherever it is a button (Utilities in the stack
  drawer and in Develop). Its Strength slider sits right under the buttons in
  the Utilities panel (JW, 2026-10-11, #737).
- Pagination is the exception: where the content is a grid of photos it is
  lined up with the right edge of the right-most photo, not the panel's edge
  (#672).
- The stack view (levels 2 and 3) has no bar above its columns (JW, 2026-10-11: "that bar with the stack name does
  not seem to serve a purpose"). Its header order is: the collection's name as a small dim link with a " ›"
  (it is also the way back), then the stack's name row, metadata, buttons.
- A screen leaves out the rows it has nothing for. An exception to the order
  is fine when the screen needs it; say why in a comment next to the markup.
- Pagination sits below the content, at the lower right, under the same
  right edge.

### Where each screen stands (#673 inventory, 2026-10-11)

| Screen | Rows today | Status |
|---|---|---|
| Home (Welcome) | none: a wall of tiles | exception, no header (comment in `index.html`) |
| Import | per card: name, metadata, actions, photos | in order (smoke: "an Import card's rows") |
| Library list | name, actions, cards | in order, no breadcrumbs at the top level |
| A collection | breadcrumbs, name, metadata, actions \| secondary actions, stacks | in order; the secondary group ends at the header edge (#736) |
| Stack view, levels 2 and 3 (drawer, preview-view) | collection link, name + size + close, metadata, actions, photos | in order; close ends at the header edge; level 3 shows only name and close (#729) |
| Develop | the photo and a panel; the Info card carries the name and links | exception, a tool and not a header (comment in `index.html`) |
| Analysis | a photo beside a report | exception, no name, actions or close (comment in `index.html`) |
| HDR merge | name + Back, tabs as the actions row, work area | in order; Back outermost on the name row |
| Full-view | the bare photo, an overlay bar | exception (comment in `fullview.js`) |
| Settings | name row, sections, open section | a tab (#674), in order |

## winnow-view (JW, 2026-10-11, #751)

A screen of its own, like full-view: the whole window, only the stack's photos on the plain dark background, up to 8 a page, each as large
as it fits in its own shape. "No bands at all": no cell, box, panel or grey around a photo, no name line under it, only an 8 px gap between
photos and at the window's edges; the name and the trophy show faintly over a photo on hover. Everything else is an overlay that takes no room:
the counts line at the top left (small, dim, on a soft shadow), the controls top right and the page arrows bottom right, which fade out
when the pointer is still. The temporary **Details** toggle draws the stack view's tiles instead of bare photos (compare-view.md, 3.0).

## A full-window picker (#1145)

A choice among pictures may take the whole window (Art filters): nothing but the squares, an × in the corner, and the picked
one's controls in a panel at the bottom centre, the notice bar's place and width in the plain raised colour. Esc closes it with
nothing changed.

## A grid card's flag mark (JW, 2026-10-11, #752)

A card's flag state is always the badge at its **top right**, whether the card is a stack or a single photo: a stack's count (grey "N
unflagged", green "check N" when all are flagged), a picked photo's green flag, and a rejected photo's or an all-rejected stack's white cross on red
(at least 4.5:1). An unflagged single has no badge. The top left is the change dot, never a flag.

## The change dot (JW, 2026-10-11, #747)

A photo an operation is about to change shows a small accent dot (8 px, with a dark ring so it reads on light and dark photos) in the
**top-left** corner of its tile until the change lands: "marked for change". The top-right is the flag line, Winnow's number and a
stack card's count. It slowly pulses, and does not under `prefers-reduced-motion`. A stack's card shows one dot while any of its
photos is marked. The dot is on the photo's tile wherever it is drawn (the drawer, the frame column, the preview picture). Reuse it:
`markForChange(paths, by)` before the request, `unmarkForChange(paths)` as each change lands and on any ending (ui/marks.js). Auto fix
is the first user; a vibe applied to a stack or a paste to the selection call the same two functions.

## Photo borders (JW, 2026-10-04, #719)

One rule for every photo tile (the stack drawer, Winnow, preview-view, the grid's stack cards): the only colours are red
(rejected), blue (kept, `--keep`) and green (picked), from the flag only, and gold (`--accent`) only for the ACTIVE photo when it is unflagged (#782); the trophy
has no colour of its own and a selection shows by the wash and the width; otherwise no border. 2px on the active photo, 1px on every other bordered one, nothing thicker, no growth on hover, no outline, ring or shadow
besides it; always a 2px gap between the photo and its border (the photo is inset 4px in its tile). The file name, the trophy and
the pick or reject icon go in a line UNDER the photo (name left, icons right, 14px), not over it. The full rule, and what it
replaced, is in docs/app.md ("Photo borders").

## Preview-view's picture pane (JW, 2026-10-11, #731)

Two layouts, chosen by `pvGeometry` (ui/previewview.js) from the pane's size and the photo's own shape. **Beside**: when the room
left beside the photo at the pane's full height holds a 220px column and its 16px gap, the info is that column, top-aligned with
the photo, and the two are centred as one group. Top to bottom: the file name and the trophy, the caption, dim details (when,
exposure, lens), the flag control. **Under**: otherwise the info sits under the photo at its width (220px at least), in three
lines (name and trophy; the caption, one line with an ellipsis; the flag control) and no details. There is no flag icon and no
panel border: the photo alone has a 2px outline with a 2px gap when it is picked, kept or rejected, and none when it is
unflagged (this replaces the gold of "Photo borders" for this one photo). Edit stays the round button at the pane's lower right.

- **The flag control** is one button that says the state in words (Picked green, Kept blue, Rejected red, Unflagged dim) with a chevron.
  A click opens Pick, Reject, Unflag with their keys right-aligned, read from the keymap; the keys show only while it is open.
- **The caption reads as text, not a box**: the body font, a faint dotted underline, a text cursor. A click (or Enter) edits it
  in place with 6px 8px padding at the same font size; past 15 characters the one-line input becomes a growing textarea.
  Enter saves (Shift+Enter is a new line), a blur saves, Esc cancels. With no caption it shows "3 of 27", dim, never saved.

## A tool that needs a download (#1169, JW 2026-12-24)

One rule for every tool: **the size is shown before the press; one press starts it; there is no second question; what was asked for carries on by itself when it lands.** Say "download", not "model".

One piece, the download card (`ui/download-card.js`), used by all of them: at the top of the tool's panel, a raised card with the tool's name and "needs a one-time download", and a full-width primary button with the size, "Download (208 MB)". Pressed, it shows a progress bar, "80 of 208 MB" and Cancel. A failure or refusal shows the reason and "Try again". Landed, the card goes and the tool is ready. It reads `models.list`, so it is right whoever started the download. The controls that cannot work without the download are off below the card. Do not add a tool's own download button or dialog.

## Modals, dropdowns & the drawer

- **`hidden` needs help.** An author `display` (e.g. `display:flex` on a banner)
  outranks the UA stylesheet's `[hidden]{display:none}`, so any element toggled
  with `.hidden` that *also* sets `display` must add its own
  `.thing[hidden]{ display:none }` rule (see `.coll-compact`, `.lr-warning`).
  Prefer toggling `el.hidden` over `style.display` so this stays consistent.
  ui-smoke's "hidden really hides" section checks it by what is *drawn*: every
  `[hidden]` element, and every id the UI toggles (add yours to its list). The
  colour-profile picker leaked this way onto every Develop tab until 2026-08-23.
- **Advisory banners** (`.lr-warning`, `.red-notice`) are in-flow, non-modal,
  and live inside `#banners` (body grid row 2), so several can show at once;
  being in flow they need no z-index tier. Add a new one there.
- **Header dropdowns** (tasks panel, health breakdown) are `position:fixed`,
  toggled by `.hidden`, and closed by a `pointerdown` "click-away" listener (on `window` for the tasks panel, on `document`
  for the health breakdown) that ignores clicks inside the panel or on its button, and by Escape. Copy that
  pattern (pointerdown with `contains()` on the panel and its button, plus Escape); don't add bespoke close logic.
- **Context menus** (`.ctx-menu`, `.decode-menu`) are fixed, positioned at the
  cursor, and dismissed on the next click; capture-phase + `stopPropagation` so
  the menu's own clicks don't self-dismiss.
- **Settings** is a tab (`#view-settings`, after Analysis; #674), not a dialog: the sections on the left, the open
  one on the right, each setting saved when it changes, a refusal said under its field. A small question the app must
  ask (the HDR undo) is still a real `<dialog>` — use `.showModal()`/`.close()` and the browser's top layer +
  `::backdrop`; don't hand-roll a modal for those. A `<dialog>` or any overlay over Develop must also suspend the native
  viewport (`suspendViewportForOverlay`, above), since the photo paints over it. **Confirmations** ("Delete?", "Discard?")
  are `askUser()`, never `confirm()` (the dialog plugin does not make `confirm` ask).
- **The stack drawer** (`.stack-loupe`) is the right of two columns, deliberately **not** a
  full-screen swap: the stacks shrink into the **stack column** down the left (scrollable,
  and a live drop target: dragging a frame out onto a stack is the point) and the drawer
  takes the rest, full height (#705). It slides in from, and out to, the right via an
  `.entering`/`.leaving` opacity+translate class. With preview-view open it narrows to the
  **frame column**, one shrunk stack card wide, or more columns of it when the picture
  leaves room (JW, 2026-10-11, #745): the picture is given the room its widest photo needs at
  the full height of the pane (plus the info column and margins), worked out once per stack, so
  moving between photos never moves a column; the frame column takes the rest in whole columns
  of at least 0.8 of that width, laid out as the same-size cells of the stack drawer.
  There is no bottom or side dock, grab bar or remembered height.

---

## The hand-rolled "packery" (no library — native CSS grid + a pack sim)

Two places lay tiles out by hand. Both keep **DOM order === visual order** so
shift-range and marquee selection stay intuitive — never reorder the DOM to
position things; size/pack them in place. (The collection grid's own order is
data: the user's drag reorders the `groupings` array, `stack.order.set` persists it,
and the grid renders in array order.)

### Welcome — dense-flow packed grid (`renderHome`, library.js)

The grid is a plain CSS grid with `grid-auto-flow: dense` and `1fr` columns (so
it can never overflow the right edge at any width — only the row height,
`--home-unit`, is set to match the column width for square-ish cells). The
browser does the actual packing; the JS only decides **footprints** and **how
many fillers** to add so the block ends in a flush rectangle:

- **`collectionTileSize(c)`** → a footprint tier by the collection's image count.
  `buildCountHistogram` makes **equal-frequency (quantile) bins** across the whole
  library (so it generalizes: a right-skewed library of many small folders + a
  few giant shoots doesn't dump everything in bin 0), `tierForBin` maps a bin to
  a `TILE_TIERS` entry (landscape `wL`×`hL` span + a portrait `wP`×`hP` span +
  nominee-thumb count). Import and stacks are fixed 2×2; a filler photo is 1×1.
- **`probeOrientation(tile, samplePaths, …)`** loads up to six of the
  collection's *own* cached thumbnails off-DOM (already rotated to EXIF
  orientation) and, if most are portrait, swaps the tile to its portrait span —
  the dense grid re-packs around it. Sampling the shoot, not the (often
  landscape) cover, is the point.
- **`packHeight(tiles, cols)`** simulates `grid-auto-flow: dense` — a grid of
  `Uint8Array` rows, first-fit each `[w,h]`, return the row count — so
  `renderHome` knows how many gaps + tail cells to fill with 1×1 photos to reach
  a flush rectangle (and at least fill the viewport). Fillers are only drawn once
  their thumbnail is validated (`fillerStatus`/`homeFrames`), so a broken
  thumbnail is never a hole.

### The stack drawer — same-size cells (`layoutDrawer`, library.js)

Each frame keeps its **true aspect** (a portrait frame reads portrait, not a
cropped box) while every row fills the width:

- Stack sizes: S/M/L = 7/5/3 photos across, between the stack card width (MIN)
  and the visible height (MAX) (JW, 2026-10-11, #742; counts and the cell rule
  from the Tech Lead). Every photo has a cell of the same size, n across filling
  the row exactly, in the shape of the stack's median photo (an all-portrait
  stack gets portrait cells); each photo sits whole inside its cell, centred, in
  its own shape, and its border is on the photo, not the cell. A cell is never
  narrower than the stack card (fewer across if it would be) and never taller
  than the visible drawer (then narrower, and the rest of the row stays empty).
  The last row is left-aligned.
- The justified rows of before (each photo its own height, a row filled by photos
  while its height stays at the cell height) stay in the code behind
  `drawerJustified` (localStorage "drawerJustified" = "1"), so the two can be
  compared; the cells are the default.
- `data-ar` per figure carries the true aspect; re-run on resize
  (`scheduleDrawerLayout`). DOM order is never touched — that's the whole reason
  it's flex-wrap justified rows and not transform-positioned.
