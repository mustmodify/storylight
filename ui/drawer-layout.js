// ---- drawer (stack loupe) sizing: aspect-aware justified layout + resize -----

// ---- drawer (stack loupe) sizing: aspect-aware justified layout ---------------

// Each frame's true aspect, for the justified-rows layout.
//
// The catalog stores display-oriented dimensions (schema v12), so the common
// case is answered before anything paints and the drawer lays out ONCE (#141).
// Reading `naturalWidth` off the loaded thumbnail is the fallback now, not the
// mechanism: it only runs for frames the EXIF pass has not reached, and it is
// what produced the visible reflow — every row re-justifying as thumbs trickled
// in. Default 1.5 (3:2) until something better arrives.
function probeDrawerAspects(panel) {
  let needsLayout = false;
  panel.querySelectorAll("figure").forEach((fig) => {
    const shown = shownAspect(fig.dataset.path || ""); // #925: the displayed shape (crop, quarter turns), else the catalog's dimensions
    if (shown > 0) {
      fig.dataset.ar = shown.toFixed(4);
      needsLayout = true;
      return;
    }
    const img = fig.querySelector("img");
    if (!img) return;
    const set = () => {
      if (img.naturalWidth && img.naturalHeight) {
        fig.dataset.ar = (img.naturalWidth / img.naturalHeight).toFixed(4);
        scheduleDrawerLayout();
      }
    };
    if (img.complete) set();
    else img.addEventListener("load", set, { once: true });
  });
  if (needsLayout) scheduleDrawerLayout();
}

// loose: a framework handle (observer, directive, animation frame): not state
let _drawerLayoutRaf = 0;
function scheduleDrawerLayout() {
  if (_drawerLayoutRaf) return;
  _drawerLayoutRaf = requestAnimationFrame(() => { _drawerLayoutRaf = 0; layoutDrawer(); });
}

// Justified-rows layout: each full row is scaled so its true-aspect tiles exactly
// fill the width; the target row height scales with the drawer's area / frame
// count, so a small stack shows large frames and a big stack packs into a
// scrollable grid. DOM order is preserved (no reflow reorder) -> selection stays
// intuitive. A trailing partial row is left-aligned at the target height, not
// stretched. Runs only against the single open drawer.
// `loupeSize` is an accessor over view.library.size (ui/state/page.js): the size in use by the open stack. It starts at small; a stack opens at the
// largest size that shows all its photos unless the user chose a size for that stack (#1036, below).
loupeSize = "s";
/// Where a size the user picked for one stack is kept (page-local), by the stack's key.
const STACK_SIZE_KEY = "stackSize:";
/// The size the user chose for the stack `key` (`"s"`, `"m"` or `"l"`), or `null` when they never did.
function stackSizeChosen(key) {
  try {
    const v = localStorage.getItem(STACK_SIZE_KEY + key);
    return v === "s" || v === "m" || v === "l" ? v : null;
  } catch (e) {
    return null;
  }
}
/// Set the open stack's photo size (S, M or L) and remember it for that stack: the View card's Size choice comes through here (#808, #1036).
function setLoupeSize(size) {
  if (bentoOn()) {
    try { localStorage.setItem(STACK_SIZE_KEY + BENTO_SIZE_KEY, size); } catch (e) {}
    paintViewCard();
    layoutDrawer();
    return;
  }
  loupeSize = size;
  try { if (openGrouping) localStorage.setItem(STACK_SIZE_KEY + openGrouping, size); } catch (e) {}
  paintViewCard();
  layoutDrawer();
}

/// Do `count` photos of the shapes `ars` fit in the open drawer at `size` without scrolling? Counted as the default layout lays them out (a cell the
/// shape of the median photo, `DRAWER_ACROSS[size]` across, fewer when a cell would be narrower than the stack card, never taller than what is visible):
/// rows of cells, each with the line under its photo, one gap between rows, against the height the scroller shows under the header.
function drawerSizeFits(grid, size, count, ars) {
  const GAP = 8;
  const cs = getComputedStyle(grid);
  const W = grid.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
  const scroll = grid.closest(".loupe-scroll");
  if (!scroll || W <= 0 || !count) return false;
  const visible = scroll.clientHeight - 40;
  const availH = Math.max(160, visible - TILE_LINE);
  const tileAt = (k) => (W - GAP * (k - 1)) / k;
  const minW = stackColumnCardWidth();
  let n = DRAWER_ACROSS[size] || DRAWER_ACROSS.s;
  while (n > 1 && tileAt(n) < minW) n--;
  const sorted = ars.slice().sort((a, b) => a - b);
  const medAr = count % 2 ? sorted[(count - 1) / 2] : (sorted[count / 2 - 1] + sorted[count / 2]) / 2;
  const cellH = Math.min(tileAt(n) / medAr, availH);
  const rows = Math.ceil(count / n);
  return rows * (cellH + TILE_LINE) + GAP * (rows - 1) <= visible + 0.5;
}

/// #1036 (JW 337): a stack the user never sized opens at the largest of L, M, S at which all its photos fit; one they sized opens at that size. Called
/// when a stack opens and when the window is resized, never while they work in it: the count is the stack's whole (a flag that hides photos does not
/// resize), and a size they pick is kept for that stack and wins from then on.
function drawerAutoSize() {
  const key = openGrouping;
  if (!key || !stackOpen() || previewViewIsOpen() || winnowState.on) return;
  const grid = document.querySelector(".stack-loupe .frame-grid");
  if (!grid) return;
  let want = stackSizeChosen(key);
  if (!want) {
    const figs = Array.prototype.filter.call(grid.children, (el) => el.tagName === "FIGURE");
    const ars = figs.map((f) => Math.max(0.3, Math.min(3, +f.dataset.ar || 1.5)));
    want = ["l", "m"].find((sz) => drawerSizeFits(grid, sz, figs.length, ars)) || "s";
  }
  if (want !== loupeSize) {
    loupeSize = want;
    paintViewCard();
  }
}

/// Keep the View card's choices equal to the state: the drawer's size, and whether winnow-view is on (the W key moves the second).
function paintViewCard() {
  const card = document.querySelector("#card-view-stack");
  if (!card) return;
  const size = bentoOn() ? bentoSizeNow() : loupeSize;
  card.querySelectorAll("[data-view-size]").forEach((r) => (r.checked = r.dataset.viewSize === size));
  card.querySelectorAll("[data-view-mode]").forEach((r) => (r.checked = (r.dataset.viewMode === "winnow") === !!winnowState.on));
}

/// The Utilities card of the stack drawer (#672): Winnow, like the W key, and Dissolve stack, for a stack that has
/// a uuid (a kept stack and an automatic one both have one; a loose photo has not).
function stackUtilitiesCardHtml(g) {
  return rotateRowsHtml("stack") + `<button type="button" class="btn hrow-btn" data-act="auto-stack" title="Auto on every frame of the stack, one set of values for all of them so the frames do not flicker against each other (white balance is left alone; Ctrl+Z undoes it)">Auto: whole stack</button>` +
    `<button type="button" class="btn hrow-btn" data-act="auto-selected" title="Auto on the selected frames, each its own values (white balance is left alone; Ctrl+Z undoes it)">Auto: selected photos</button>` +
    `<label class="hrow auto-fix-strength" title="${esc(AUTO_WORDS.strengthTitle)}">${esc(AUTO_WORDS.strength)} <input type="range" data-util="auto-strength" min="0" max="100" step="5" value="${autoFixStrength}"> <output data-util="auto-strength-out">${autoFixStrength}%</output></label>` +
    (g.uuid
      ? `<button type="button" class="btn hrow-btn" data-act="dissolve" title="Break this stack apart: its frames become single photos (Ctrl+Z brings it back)">Dissolve stack</button>`
      : "");
}

/// The Utilities card of the Grid and Bento views (#1164): the rotate rows and the collection's own rows.
function gridUtilitiesCardHtml() {
  return rotateRowsHtml("stack") + `<button type="button" class="btn hrow-btn" data-act="export-photos">Export photos…</button><button type="button" class="btn hrow-btn" data-act="reveal-collection">Show in Explorer</button>` + privacyRowsHostHtml("");
}

function wireGridUtilities(loupe) {
  const c = openCollection;
  loupe.querySelector('[data-act="export-photos"]').onclick = () => { closeHeaderMenus(); openExportScreen(); };
  loupe.querySelector('[data-act="reveal-collection"]').onclick = () => invoke("ingest_reveal", { path: c.path });
  loadPrivacyRows(c);
}

/// How far the right edge of `els` (the photos or tiles of a screen) ends from the right edge of `box`: where the
/// pagination ends (STYLE.md "Screen layout": lined up with the right-most photo, not the panel's edge; #672, #673).
/// Never so far in that the row cannot hold `keep` pixels of its own (a narrow panel whose widest row is narrower than
/// the panel), and `fallback` when nothing is laid out yet.
function rightmostInset(box, els, keep = 0, fallback = 20) {
  let right = 0;
  for (const el of els) {
    const r = el.getBoundingClientRect();
    if (r.width > 0) right = Math.max(right, r.right);
  }
  if (right <= 0) return fallback;
  const room = keep ? Math.max(fallback, Math.round(box.width - keep)) : Infinity;
  return Math.min(Math.max(0, Math.round(box.right - right)), room);
}

/// Line Winnow's pages up with the drawer's photos (STYLE.md, #672): they end where the right-most photo ends, not at
/// the drawer's edge. The header's buttons do not: the close button ends at the header's edge (#736). Runs after every
/// layout, so S/M/L, a resize, a Winnow page and a stack switch all re-align it.
function alignDrawerChrome() {
  const loupe = document.querySelector(".stack-loupe");
  const grid = loupe && loupe.querySelector(".frame-grid");
  if (!loupe || !grid) return;
  const photos = [...grid.children].filter((el) => el.tagName === "FIGURE" && !el.classList.contains("filtered-out") && !el.classList.contains("winnow-off"));
  loupe.style.setProperty("--chrome-inset", `${rightmostInset(loupe.getBoundingClientRect(), photos)}px`);
}

/// A shrunk stack card's width (and height: the tile is square), 0 at level 1.
function stackColumnCardWidth() {
  const tile = document.querySelector("body.stack-col #library-body .grouping .stack");
  const w = tile ? tile.offsetWidth : parseFloat(document.body.style.getPropertyValue("--sc-card")) || 0; // layout width: a card mid enter-FLIP reads about 2x as a painted rect (#844)
  return w;
}

/// The line under every photo tile (name, trophy, flag; --tile-line in index.html, #719): a tile is the photo and this much.
const TILE_LINE = 22;

/// A pair of vertical frames in the level-3 column is never narrower than this each; narrower, they go one per row
/// (a one-card stack column on a narrow window, #728).
const FRAME_PAIR_MIN = 120;

/// The rows of the level-3 frame column, for frames of the aspect ratios `ars` in stack order (#722, #728). The column
/// is exactly as wide as the stack column (JW 2026-10-11: "let's start by having the second column be the same width
/// as the first column. Wide images fit to width with a padding. Tall images -- what? two per?"). A horizontal frame
/// (ratio 1 or more, squares too) fills the column's inner width. Two vertical frames that come next to each other share
/// a row, each half the width less the gap; a vertical frame with no vertical neighbour after it sits alone at half
/// width, left-aligned. When a half would be under FRAME_PAIR_MIN the verticals go one per row at full width. The order
/// is never changed to make pairs. Each row is { at: [frame indexes], w: [widths], h } with h the photo height of its
/// tallest frame, the line under the photo not included.
function frameColumnRows(ars, colW, gap) {
  const rows = [];
  const half = Math.floor((colW - gap) / 2);
  const pairs = half >= FRAME_PAIR_MIN;
  for (let i = 0; i < ars.length; ) {
    if (ars[i] >= 1 || !pairs) {
      rows.push({ at: [i], w: [colW], h: Math.floor(colW / ars[i]) });
      i += 1;
    } else if (i + 1 < ars.length && ars[i + 1] < 1) {
      rows.push({ at: [i, i + 1], w: [half, half], h: Math.max(Math.floor(half / ars[i]), Math.floor(half / ars[i + 1])) });
      i += 2;
    } else {
      rows.push({ at: [i], w: [half], h: Math.floor(half / ars[i]) });
      i += 1;
    }
  }
  return rows;
}

/// How many photos S, M and L put across the frame column (#742), and the shape the justified rows count them in.
const DRAWER_ACROSS = { s: 7, m: 5, l: 3 };
const DRAWER_AR = 1.5;
/// The justified rows of before #742 (each photo its own height, rows filled by photos), kept for comparison (JW, 2026-10-11:
/// "Normally I would have said to have the same size for all images. This isn't terrible, though."). The default is the same
/// size cell for every photo; set localStorage "drawerJustified" to "1" to see the rows.
// `drawerJustified` is an accessor over view.library.justified (ui/state/page.js)
drawerJustified = false;
try { drawerJustified = localStorage.getItem("drawerJustified") === "1"; } catch (e) {}
/// A photo inside its cell: the box it is drawn in (whole, centred, its own shape) and how far that box sits in from the
/// cell's own, for the border (--pb-x, --pb-y in index.html). Cleared whenever a layout does not use cells.
function seatPhoto(fig, cw, ch, ar) {
  const img = fig.querySelector(":scope > img.thumb");
  if (!img) return;
  const availW = Math.max(1, cw - 8), availCH = Math.max(1, ch - 8);
  let pw = availW, ph = pw / ar;
  if (ph > availCH) { ph = availCH; pw = ph * ar; }
  pw = Math.floor(pw); ph = Math.floor(ph);
  const x = Math.floor((availW - pw) / 2), y = Math.floor((availCH - ph) / 2);
  img.style.width = pw + "px";
  img.style.height = ph + "px";
  img.style.margin = `${4 + y}px 0 0 ${4 + x}px`;
  fig.style.setProperty("--pb-x", x + "px");
  fig.style.setProperty("--pb-y", y + "px");
}
/// Is the Bento the view (#900)? (the Grid view's other way to lay its photos out)
function bentoOn() {
  const lib = SL.getState().view.library;
  return lib.stack === SLState.GRID_KEY && lib.view === "bento";
}
/// Take the Bento's placement off the grid (any layout that is not the Bento starts from a plain flex grid).
function clearBento(grid) {
  if (!grid.classList.contains("bento")) return;
  grid.classList.remove("bento");
  if (grid.bento) clearTimeout(grid.bento.timer);
  grid.bento = grid.bentoFull = null;
  Object.assign(grid.style, { display: "", position: "", boxSizing: "", height: "" });
  for (const fig of grid.children) {
    if (fig.tagName !== "FIGURE") continue;
    Object.assign(fig.style, { display: "", position: "", left: "", top: "", width: "", height: "" });
  }
  paintViewCard(); // the Size choice is the drawer's own again
}
function unseatPhotos(grid) {
  for (const fig of grid.children) {
    if (fig.tagName !== "FIGURE") continue;
    fig.style.removeProperty("--pb-x");
    fig.style.removeProperty("--pb-y");
    const img = fig.querySelector(":scope > img.thumb");
    if (img && (img.style.width || img.style.height || img.style.margin)) { img.style.width = ""; img.style.height = ""; img.style.margin = ""; }
  }
}

/// The level-3 frame column (#745, re-ruled by #885: JW 2026-11-08, "we need to shoot for a consistent width ... the step down is a bit extreme ...
/// thumbs scale down as I was sliding", "and those thumbs are way too small").
///
/// Its width depends ONLY on the window, never on the stack's photos, so every stack looks the same at the same window size, and a shape or a crop
/// arriving late changes a tile's height, never the column:
///   - the column is a SHARE of `room` (the pixels from the stack column's right edge to the view's right edge): 45% at JW's full window (about 2000 px
///     wide), easing to 40% as the window narrows to about 1200 px, continuously, with no steps; the picture gets the rest;
///   - it is never narrower than the stack column was (`s`, the one-column width of #728), so a very small window keeps today's column;
///   - across the column the tiles are as many as keep every tile at least one stack card wide (`card`), so a tile is never narrower than the card
///     and, as the window slides, the tiles grow and shrink smoothly between the card's width and about 1.3 times it (2:23pm's look: three across at
///     about 240 px). It goes to one across at the column's full width rather than shrink a tile under the card.
/// `win` is the view's width, `over` the column's width less its content width (padding, scrollbar), `gap` between tiles. Pure, so a window sweep is a loop.
const FRAME_COLUMNS_MAX = 24; // (#842: a bound on the loop, far above what a window holds)
const FRAME_SHARE_FULL = 0.45, FRAME_SHARE_NARROW = 0.4, FRAME_WIN_FULL = 2000, FRAME_WIN_NARROW = 1200;
function frameColumnPlan({ room, over, card, s, gap, win, mine }) {
  const k = Math.max(0, Math.min(1, (win - FRAME_WIN_NARROW) / (FRAME_WIN_FULL - FRAME_WIN_NARROW)));
  const share = FRAME_SHARE_NARROW + (FRAME_SHARE_FULL - FRAME_SHARE_NARROW) * (Number.isFinite(k) ? k : 1);
  const floor = Math.ceil(over + Math.max(0, s)); // never under today's one column
  let w = Math.max(Math.floor(room * share), floor); // outer width: the share, and never under today's one column
  // #932: a width the user dragged this stack to, kept as a share of the VIEW's width (so it still fits after the window is resized): within the
  // floor above and leaving the picture at least FC_MIN_PANE of the view
  if (mine > 0 && win > 0) w = frameColumnDragged(mine, win, room, floor);
  const inner = w - over;
  const min = card > 0 ? Math.floor(card) : Math.floor(s);
  let n = 1;
  // #842: with no tile width (min <= 0) or no room each extra column takes no room and the sum never passed `inner`: the plan is one column, and the
  // count is capped whatever the numbers are
  if (min > 0 && inner > 0) while (n < FRAME_COLUMNS_MAX && (n + 1) * min + n * gap <= inner) n++;
  return { n, c: Math.max(0, Math.floor((inner - (n - 1) * gap) / n)), w, share };
}

// ---- the frame column's width, dragged and remembered per stack (#932) -----------------------------------------------------------------
/// The picture pane keeps at least this share of the view's width.
const FC_MIN_PANE = 0.4;
/// The column's outer width for a stored/dragged share `mine` of the view's width `win`: clamped to [floor, room less the picture's share].
function frameColumnDragged(mine, win, room, floor) {
  const hi = Math.max(floor, Math.floor(room - FC_MIN_PANE * win));
  return Math.max(floor, Math.min(hi, Math.round(mine * win)));
}
/// A width in pixels as a share of the view's width (what is stored): four decimals.
const frameColumnShareOf = (px, win) => (win > 0 ? Math.round((px / win) * 10000) / 10000 : 0);
// The remembered shares, per stack (its uuid, else its key), in the browser's storage like the drawer's size (a per-viewer convenience).
// The newest 300 are kept.
const FC_STORE = "frameColShares";
const FC_STORE_MAX = 300;
function frameColumnSharesRead() {
  try { const m = JSON.parse(localStorage.getItem(FC_STORE) || "{}"); return m && typeof m === "object" ? m : {}; } catch (e) { return {}; }
}
function frameColumnShareGet(id) {
  const v = id ? frameColumnSharesRead()[id] : 0;
  return typeof v === "number" && v > 0 && v < 1 ? v : 0;
}
function frameColumnShareSet(id, share) {
  if (!id) return;
  try {
    const m = frameColumnSharesRead();
    delete m[id]; // re-inserted last: the newest are kept
    if (share > 0 && share < 1) m[id] = share;
    const keys = Object.keys(m);
    for (const k of keys.slice(0, Math.max(0, keys.length - FC_STORE_MAX))) delete m[k];
    localStorage.setItem(FC_STORE, JSON.stringify(m));
  } catch (e) {}
}
/// The open stack's id for that store.
const frameColumnStackId = () => (typeof openLoupeG !== "undefined" && openLoupeG ? openLoupeG.uuid || openLoupeG.key || "" : "");
/// The share to lay out with: the one being dragged (kept on the handle: DOM bookkeeping), else the stack's remembered one.
function frameColumnShareNow() {
  const h = typeof document !== "undefined" ? document.getElementById("fc-handle") : null;
  const live = h && h.dataset.live ? parseFloat(h.dataset.live) : 0;
  return live > 0 ? live : frameColumnShareGet(frameColumnStackId());
}

/// The Bento (#900, re-laid by #1182; ui/bento.js plans it): every photo the Filter lets through, no stacks, each in its own shape. Its tiles are
/// placed absolutely, since nested rows and columns are no CSS grid. The bands are kept on the grid element (`grid.bento`) while the photos and the
/// size are the same and the room about the same, so a flag or a shape that arrives late re-sizes inside a band and never moves a photo to another.
/// A big view is planned a chunk at a time: the chunks on the screen at once, the rest between frames. A chunk not yet planned is given a height
/// per photo, and when it is planned the scroll position takes up the difference, so nothing on the screen moves.
const BENTO_REPLAN_PX = 40; // a width or window height that changes by less keeps the bands and only re-sizes them
/// Bento's size is its own (JW 510): Medium until one is picked in Bento, whatever Grid or a stack is at.
const BENTO_SIZE_KEY = "collection-bento";
const bentoSizeNow = () => stackSizeChosen(BENTO_SIZE_KEY) || "m";
/// `beside`: the column beside an open photo, which keeps the full Bento's tile size and fits what it can across.
function layoutBento(grid, figs, W, beside) {
  const scroll = grid.closest(".loupe-scroll");
  if (!scroll || W <= 0) return;
  const H = Math.max(160, scroll.clientHeight - 40);
  const size = bentoSizeNow();
  if (!beside) views.library.bentoWidth = W; // (kept on the element: the column's unit is measured from it)
  const full = beside ? views.library.bentoWidth || views.library.getBoundingClientRect().width - 50 : W;
  const unit = Math.max(BENTO_UNIT_MIN, full / BENTO_ACROSS[size]);
  const units = beside ? Math.max(2, W / unit) : W / unit;
  const key = figs.map((f) => f.dataset.path).join("|");
  const fits = (p) => !!p && p.key === key && p.size === size && p.beside === beside && Math.abs(W - p.planW) <= BENTO_REPLAN_PX && Math.abs(H - p.planH) <= BENTO_REPLAN_PX;
  let st = grid.bento, anchor = null, back = null;
  if (!fits(st)) {
    const old = st;
    if (old) clearTimeout(old.timer);
    st = null;
    if (old && beside && !old.beside) {
      // opening a photo: the full Bento is kept, to come back to where it was; the column shows the photo clicked
      grid.bentoFull = { st: old, top: scroll.scrollTop };
      const fig = figs.find((f) => f.dataset.file === focusFile);
      if (fig) anchor = { fig, off: scroll.clientHeight / 3 };
    } else if (old && old.beside && !beside && grid.bentoFull && fits(grid.bentoFull.st)) {
      st = grid.bentoFull.st;
      back = grid.bentoFull.top;
    } else if (old && scroll.scrollTop > 0) {
      // a new size or room: the photo at the top stays in view
      const box = scroll.getBoundingClientRect(), fig = figs.find((f) => !f.style.display && f.getBoundingClientRect().bottom > box.top + 1);
      if (fig) anchor = { fig, off: fig.getBoundingClientRect().top - box.top };
    }
    st = grid.bento = st || { key, size, beside, units, planW: W, planH: H, chunks: new Array(Math.ceil(figs.length / BENTO_CHUNK)).fill(null), per: 0, timer: 0 };
  }
  const top = back === null ? scroll.scrollTop : back;
  const cs = getComputedStyle(grid);
  Object.assign(st, { figs, W, H, left: parseFloat(cs.paddingLeft) || 0, top: parseFloat(cs.paddingTop) || 0 });
  st.ars = figs.map((f) => Math.max(0.3, Math.min(3, +f.dataset.ar || 1.5)));
  st.picks = figs.map((f) => flagOf(f.dataset.path) === 1);
  for (const chunk of st.chunks) if (chunk) chunk.tiles = null; // placed again below: a shape may have changed
  grid.classList.add("bento");
  Object.assign(grid.style, { display: "block", position: "relative", boxSizing: "content-box" });
  const at = anchor ? figs.indexOf(anchor.fig) : -1;
  if (at >= 0) bentoPlan1(st, Math.floor(at / BENTO_CHUNK));
  // planned at once: what will be on the screen and the screen below it
  const from = () => (at >= 0 ? parseFloat(anchor.fig.style.top) - Math.max(0, anchor.off) : top);
  for (;;) {
    bentoPut(grid, st);
    const c = bentoUnplanned(st, from(), from() + 2 * scroll.clientHeight);
    if (c < 0) break;
    bentoPlan1(st, c);
  }
  if (at >= 0) {
    // where it was, but never so far up that less than half of it shows
    const r = anchor.fig.getBoundingClientRect();
    scroll.scrollTop += r.top - scroll.getBoundingClientRect().top - Math.max(anchor.off, -r.height / 2);
  } else if (back !== null) scroll.scrollTop = back;
  bentoRest(grid, st);
  paintViewCard();
}
/// Plan chunk `c`.
function bentoPlan1(st, c) {
  if (!st.chunks[c]) st.chunks[c] = { bands: bentoChunk(st.ars, st.picks, c, st.W, st.H, st.units), tiles: null, h: 0, y: 0 };
}
/// The first chunk not yet planned that reaches into the grid's height from `a` to `b`; -1 when there is none.
function bentoUnplanned(st, a, b) {
  return st.chunks.findIndex((chunk, c) => !chunk && st.ys[c] < b && st.ys[c + 1] > a);
}
/// Put every tile where it now belongs: the planned chunks' bands, the rest hidden at a height a photo; and give the grid its height.
function bentoPut(grid, st) {
  const n = st.figs.length;
  st.ys = new Array(st.chunks.length + 1);
  st.chunks.forEach((chunk) => {
    if (!chunk || chunk.tiles) return;
    chunk.tiles = [];
    let y = 0;
    for (const band of chunk.bands) y += bentoBandTiles(st.ars, band, y, st.W, st.H, st.units, chunk.tiles) + BENTO_GAP;
    chunk.h = Math.round(y);
  });
  if (!st.per) {
    // the height a photo takes, from what is planned first: it does not change after, so the scroll bar holds still
    let h = 0, k = 0;
    st.chunks.forEach((chunk) => { if (chunk) { h += chunk.h; k += chunk.bands.reduce((s, b) => s + b.n, 0); } });
    if (k) st.per = h / k;
  }
  const per = st.per || st.W / st.units / 2; // (nothing planned yet: a guess, for the first pass only)
  let y = 0;
  st.chunks.forEach((chunk, c) => {
    const from = c * BENTO_CHUNK, to = Math.min(n, from + BENTO_CHUNK);
    st.ys[c] = y;
    for (let k = from; k < to; k++) {
      const s = st.figs[k].style, t = chunk && chunk.tiles[k];
      if (!t) { s.display = "none"; continue; }
      s.display = "";
      s.position = "absolute";
      s.left = st.left + t.x + "px";
      s.top = st.top + y + t.y + "px";
      s.width = t.w + "px";
      s.height = t.h + "px";
    }
    y += chunk ? chunk.h : Math.round(per * (to - from));
  });
  st.ys[st.chunks.length] = y;
  grid.style.height = Math.max(0, y - BENTO_GAP) + "px";
}
/// Plan chunk `c` after the layout, keeping the photo at the top of the screen where it is: what is above it may change height.
function bentoMore(grid, st, c) {
  const scroll = grid.closest(".loupe-scroll"), top = scroll.scrollTop;
  const held = st.figs.find((f) => !f.style.display && parseFloat(f.style.top) + parseFloat(f.style.height) > top && parseFloat(f.style.top) < top + scroll.clientHeight);
  const was = held ? parseFloat(held.style.top) : 0;
  bentoPlan1(st, c);
  bentoPut(grid, st);
  if (held) {
    const moved = parseFloat(held.style.top) - was;
    if (moved) scroll.scrollTop = top + moved;
  }
}
/// The rest, a chunk a turn: what is on the screen, then below it, then above.
function bentoRest(grid, st) {
  if (st.timer || st.chunks.every(Boolean)) return;
  st.timer = setTimeout(() => {
    st.timer = 0;
    if (grid.bento !== st || !grid.isConnected) return;
    const scroll = grid.closest(".loupe-scroll"), top = scroll.scrollTop;
    let c = bentoUnplanned(st, top, top + scroll.clientHeight);
    if (c < 0) c = st.chunks.findIndex((chunk, k) => !chunk && st.ys[k] >= top);
    if (c < 0) c = st.chunks.lastIndexOf(null);
    bentoMore(grid, st, c);
    bentoRest(grid, st);
  }, 0);
}
/// Make sure `fig` has its place, for a jump to a photo not yet planned.
function bentoEnsure(fig) {
  const grid = fig.parentElement, st = grid && grid.bento;
  if (!st) return;
  const at = st.figs.indexOf(fig);
  if (at >= 0 && !st.chunks[Math.floor(at / BENTO_CHUNK)]) bentoMore(grid, st, Math.floor(at / BENTO_CHUNK));
}

/// Is the photo's Bento tile in view, any of it?
function bentoShows(path) {
  const fig = [...document.querySelectorAll(".stack-loupe:not(.leaving) .frame-grid figure")].find((f) => f.dataset.path === path);
  const box = fig && fig.closest(".loupe-scroll").getBoundingClientRect(), r = fig && fig.getBoundingClientRect();
  return !!r && r.height > 0 && r.bottom > box.top && r.top < box.bottom;
}
function layoutDrawer() {
  const grid = document.querySelector(".stack-loupe .frame-grid");
  if (!grid) return;
  unseatPhotos(grid); // a cell layout seats each photo again below; level 3, Winnow and the rows draw them filling the tile
  if (!bentoOn()) clearBento(grid); // the Bento keeps its bands from one layout to the next (layoutBento)
  placePreviewView(); // the drawer's width (the frame column, at level 3) decides where the picture starts
  // Level 3: the frames are one column, each one shrunk-stack-card wide, in stack order.
  if (previewViewIsOpen() && !winnowState.on) {
    grid.classList.remove("winnow");
    grid.querySelectorAll(".winnow-off").forEach((f) => f.classList.remove("winnow-off"));
    const colFigs = Array.prototype.filter.call(grid.children, (el) => el.tagName === "FIGURE" && !el.classList.contains("filtered-out"));
    // the column is as wide as the stack column (--sc-w, CSS) with the same padding; its photos fill what is inside
    const cs3 = getComputedStyle(grid);
    const padX = (parseFloat(cs3.paddingLeft) || 0) + (parseFloat(cs3.paddingRight) || 0);
    const loupe3 = grid.closest(".stack-loupe");
    const contentNow = Math.floor(grid.clientWidth - padX);
    if (contentNow <= 0) return;
    // the room for more columns (#745): worked out from the whole stack, not from the photo shown
    const allFigs = Array.prototype.filter.call(grid.children, (el) => el.tagName === "FIGURE");
    const arOf = (fig) => Math.max(0.3, Math.min(3, (typeof pvKnownAspect === "function" && pvKnownAspect(fig.dataset.path || "")) || +fig.dataset.ar || 1.5));
    const allArs = allFigs.map(arOf);
    const lr = loupe3.getBoundingClientRect();
    const over = lr.width - contentNow;
    const sc = parseFloat(document.body.style.getPropertyValue("--sc-w")) || lr.width;
    // room from the drawer's CSS left, not its box: the slide-in's transform moves the box, not the place it is going to
    const winW = views.library.getBoundingClientRect().width;
    const card = parseFloat(document.body.style.getPropertyValue("--sc-card")) || 0;
    const plan = frameColumnPlan({ room: views.library.getBoundingClientRect().right - (parseFloat(getComputedStyle(loupe3).left) || lr.left), over, card, s: Math.floor(sc - over), gap: SC_GAP_X, win: winW, mine: frameColumnShareNow() });
    // always set: the column is the share, not the stack column's width, even for one across (the whole stack looks the same at one window size)
    loupe3.style.setProperty("--fc-w", `${Math.ceil(plan.w)}px`);
    placePreviewView(); // the picture starts where the (now wider) frame column ends
    const colW = Math.floor(grid.clientWidth - padX);
    if (colW <= 0) return;
    const ars = colFigs.map(arOf);
    if (bentoOn()) {
      // #1182 (JW 503): beside an open photo the column is still the Bento
      layoutBento(grid, colFigs, colW, true);
    } else if (plan.n >= 2) {
      // two or more columns: the same-size cells of #742, a column wide, in the shape of the stack's median photo
      const sorted = allArs.slice().sort((a, b) => a - b);
      const medAr = allArs.length % 2 ? sorted[(allArs.length - 1) / 2] : (sorted[allArs.length / 2 - 1] + sorted[allArs.length / 2]) / 2;
      const cellH = Math.floor(plan.c / medAr);
      colFigs.forEach((fig, k) => {
        fig.style.width = plan.c + "px";
        fig.style.height = cellH + TILE_LINE + "px";
        seatPhoto(fig, plan.c, cellH, ars[k]);
      });
    } else {
      for (const row of frameColumnRows(ars, colW, SC_GAP_X)) {
        row.at.forEach((k, n) => {
          // each frame keeps its own shape; a pair's row is as tall as the taller one
          colFigs[k].style.width = row.w[n] + "px";
          colFigs[k].style.height = Math.floor(row.w[n] / ars[k]) + TILE_LINE + "px";
        });
      }
    }
    fitDrawerTiles(grid);
    alignDrawerChrome();
    return;
  }
  grid.closest(".stack-loupe").style.removeProperty("--fc-w"); // level 3's wider frame column is level 3's
  // Winnow lays out one page of the frames itself (ui/winnow.js); otherwise undo its marks.
  if (winnowLayout(grid)) {
    fitDrawerTiles(grid);
    alignDrawerChrome();
    return;
  }
  grid.classList.remove("winnow");
  grid.querySelectorAll(".winnow-off").forEach((f) => f.classList.remove("winnow-off"));
  // Frames hidden by the flag filter take no room, so they take no place in a row.
  const figs = Array.prototype.filter.call(grid.children, (el) => el.tagName === "FIGURE" && !el.classList.contains("filtered-out"));
  if (!figs.length) return;
  const GAP = 8;
  // The room tiles actually have: clientWidth includes the grid's padding, and a
  // justified row fills the width exactly, so a row laid out to clientWidth is
  // wider than the content box by the padding and its last tile wraps into the
  // next row, keeping its own row's height (#531).
  const cs = getComputedStyle(grid);
  const W = grid.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
  if (W <= 0) return;
  // clientWidth is a whole number, rounded: a fractional width rounded up is a pixel the tiles do not have
  const Wfit = Math.min(grid.clientWidth, grid.getBoundingClientRect().width) - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
  const scroll = grid.closest(".loupe-scroll");
  // the room for a tile, less the line under its photo (#719), so a row of tiles fits what is visible
  const availH = scroll ? Math.max(160, scroll.clientHeight - 40 - TILE_LINE) : 400 - TILE_LINE;
  const ars = figs.map((f) => Math.max(0.3, Math.min(3, +f.dataset.ar || 1.5)));
  const N = figs.length;
  // S, M and L are a whole number of landscape (3:2) photos across the frame column (JW, 2026-10-11, #742; the Tech Lead's
  // counts, 1066). A row is justified to the full width and takes photos while its height stays at or above the height
  // n landscape photos would have, so a portrait-heavy row holds more photos and every full row ends at the right edge.
  // MIN: a tile is never narrower than the stack card (the column at the left); fewer across until it is not. MAX: a row
  // is never taller than what is visible; the width left over then stays empty. The last row is left-aligned at that height.
  const tileAt = (k) => (W - GAP * (k - 1)) / k;
  const minW = stackColumnCardWidth();
  let n = DRAWER_ACROSS[loupeSize] || DRAWER_ACROSS.s;
  while (n > 1 && tileAt(n) < minW) n--;
  if (bentoOn()) {
    // #923: photos only, like Welcome's tiles: no line under the photo, a tight gutter (index.html, body.bento-view)
    unseatPhotos(grid);
    layoutBento(grid, figs, Math.floor(Wfit), false);
    fitDrawerTiles(grid);
    alignDrawerChrome();
    return;
  }
  if (!drawerJustified) {
    // Every photo in a cell of the same size (JW, 2026-10-11, #742; the Tech Lead's 1070): n cells across fill the row exactly,
    // the cell has the shape of the stack's median photo, and each photo sits whole inside it, centred, in its own shape.
    // MIN and MAX as above: fewer across when a cell would be narrower than the stack card; a cell never taller than what is
    // visible, then narrower, and the rest of the row stays empty.
    const sorted = ars.slice().sort((a, b) => a - b);
    const medAr = N % 2 ? sorted[(N - 1) / 2] : (sorted[N / 2 - 1] + sorted[N / 2]) / 2;
    const room = Math.floor(Wfit) - GAP * (n - 1);
    let cellH = Math.min(tileAt(n) / medAr, availH);
    const capped = tileAt(n) / medAr > availH;
    const colW = (c) => (capped ? Math.floor(cellH * medAr) : Math.round(((c + 1) * room) / n) - Math.round((c * room) / n));
    figs.forEach((fig, k) => {
      const cw = colW(k % n);
      fig.style.width = cw + "px";
      fig.style.height = Math.floor(cellH) + TILE_LINE + "px";
      seatPhoto(fig, cw, Math.floor(cellH), ars[k]);
    });
    fitDrawerTiles(grid);
    alignDrawerChrome();
    return;
  }
  const h = Math.min(tileAt(n) / DRAWER_AR, availH);
  let i = 0;
  while (i < N) {
    let j = i, sumAr = ars[i];
    while (j + 1 < N && (W - GAP * (j + 1 - i)) / (sumAr + ars[j + 1]) >= h - 0.01) {
      j++;
      sumAr += ars[j];
    }
    const rowH = (W - GAP * (j - i)) / sumAr;
    const rowIsLast = j === N - 1;
    const rowTall = rowIsLast ? Math.min(h, rowH) : Math.min(rowH, availH);
    // A row that is full and not capped by MAX ends exactly at the right edge: the whole pixels it has (the grid's width
    // less the gaps) are shared out by cumulative rounding, so no tile is a pixel over (#531: an overflowing tile wraps
    // into the next row, keeping its own row's height) and the leftover is not a few pixels per tile.
    const fills = !rowIsLast && rowH <= availH;
    const room = Math.floor(Wfit) - GAP * (j - i);
    let cum = 0, used = 0;
    for (let k = i; k <= j; k++) {
      cum += ars[k];
      const w = fills ? Math.round((cum / sumAr) * room) - used : Math.floor(rowTall * ars[k]);
      used += w;
      figs[k].style.height = Math.floor(rowTall) + TILE_LINE + "px";
      figs[k].style.width = w + "px";
    }
    i = j + 1;
  }
  fitDrawerTiles(grid);
  alignDrawerChrome();
}

/// Each drawer tile asks for the picture size its drawn size needs (#645 step 0), again whenever
/// the layout changes it: a bigger drawer, the L size, a resized window or Winnow's page.
/// A drawer tile asks for its picture only when it is on screen or within a screenful of it (#1177: Bento on 1,797 photos asked for
/// 1,480 pictures at once). The tiles near the screen at a layout get theirs in that layout; an IntersectionObserver per scroll area gives
/// the rest theirs once they have stayed near for TILE_DWELL_MS (a scroll, a taller window): one flying past in a fast scroll never asks,
/// so the tiles where the scroll stops are not behind a line of hundreds.
const TILES_AHEAD = 1; // screenfuls each way
const TILE_DWELL_MS = 400; // at 11,500 px a second (the fast scroll in JW's log) a tile is near for about 300 ms
function fitDrawerTile(fig, r) {
  const line = fig.parentElement.classList.contains("bento") ? 0 : TILE_LINE;
  fitTileImg(fig.querySelector("img.thumb"), fig.dataset.path, r.width, r.height - line);
}
function tileWatcher(scroll) {
  if (!scroll.tileWatcher) {
    scroll.tileWatcher = new IntersectionObserver((entries) => {
      for (const { target: fig, isIntersecting } of entries) {
        clearTimeout(fig.tileTimer);
        if (isIntersecting) fig.tileTimer = setTimeout(() => { if (fig.isConnected) fitDrawerTile(fig, fig.getBoundingClientRect()); }, TILE_DWELL_MS);
      }
    }, { root: scroll, rootMargin: `${TILES_AHEAD * 100}% 0px` });
  }
  return scroll.tileWatcher;
}

function fitDrawerTiles(grid) {
  paintStandins(grid.closest(".stack-loupe") || document);
  paintStale(grid.closest(".stack-loupe") || document);
  paintChangeDots(); // after every layout: a size change, a switch and level 3 keep the "marked for change" dots (#747)
  const scroll = grid.closest(".loupe-scroll");
  if (!scroll) return;
  const box = scroll.getBoundingClientRect();
  const ahead = TILES_AHEAD * box.height;
  const watcher = tileWatcher(scroll);
  for (const fig of grid.children) {
    if (fig.tagName !== "FIGURE" || fig.classList.contains("filtered-out")) continue;
    const r = fig.getBoundingClientRect();
    watcher.observe(fig);
    if (r.width > 0 && r.bottom >= box.top - ahead && r.top <= box.bottom + ahead) fitDrawerTile(fig, r);
  }
}

window.addEventListener("resize", () => {
  if (stackOpen()) {
    drawerAutoSize();
    scheduleDrawerLayout();
  }
});

// (openLoupeG, the open stack, is the whole stack data.stacks[view.library.stack], not its best-of-stack winner: ui/state/page.js. It is
// derived and live; nothing assigns it, and it is null when no stack is open.)

// The ranks of the collection on screen are ready (the `quality/ranked` message with neither frames nor done, below): repaint the winner
// covers on the grid and re-order + re-trophy the open drawer. Uses the scores already in hand, it fetches none: a message from another
// sender repaints with the scores this page already holds.
function refreshRanking(path) {
  if (!openCollection || openCollection.path !== path) return;
  updateCovers();
  reorderOpenDrawer();
  paintQualityBadges();
  paintTrophy();
}

// Repaint each stack card's cover in place (winner on top) without reflowing the
// grid or losing scroll; re-wire the card since its sheets changed.
function updateCovers() {
  if (!Object.keys(qualityScores).length) return;
  repaintCovers(groupings);
}

// As [`updateCovers`], for only the stacks holding one of `frames` (a map keyed by
// file name): a stack's scores arriving mid-pass repaint that stack's card, not
// every card once per stack.
function updateCoversFor(frames) {
  repaintCovers(groupings.filter((g) => g.frames.some((f) => frames[f.filename])));
}

function repaintCovers(gs) {
  const grid = document.querySelector("#library-body > .groupings");
  if (!scanActive && grid && grid.__lit) {
    paintGridFlags(); // the cards are drawn from the stacks: a re-ranked cover moves a sheet, nothing is rebuilt
    applyFlagFilter();
    return;
  }
  gs.forEach((g) => {
    const card = document.querySelector(`#library-body .grouping[data-key="${CSS.escape(g.key)}"]`);
    const v = visibleStacks([g], flagFilter)[0];
    if (!card || !v) return;
    card.innerHTML = groupingInnerHtml(v);
    card.dataset.sig = stackSig(v);
    wireGrouping(v);
  });
  // The rebuilt cards have no flag badge: put the counts (and the flag filter)
  // back, or every ranking reply makes the picks and rejects look lost (#217).
  paintGridFlags();
  applyFlagFilter();
}

// If a drawer is open, rebuild its frame panel best-first — ranks may have
// arrived after it opened (the "no trophy / not sorted" case). Preserves scroll.
function reorderOpenDrawer() {
  const loupe = document.querySelector(".stack-loupe");
  if (!loupe || !openLoupeG) return;
  if (frameDragLive) {
    drawerRepaintWaiting = true; // after the release (#318)
    return;
  }
  const panel = loupe.querySelector(".frame-panel");
  if (!panel) return;
  settleDrawerOrder(); // ranks arrived, a filter or a sort changed: sort afresh
  const gd = displayedStack();
  const scrollEl = loupe.querySelector(".loupe-scroll");
  const st = scrollEl ? scrollEl.scrollTop : 0;
  const newPanel = drawerRender(loupe, gd);
  wireFrameFigures(gd, newPanel);
  probeDrawerAspects(newPanel);
  layoutDrawer();
  if (scrollEl) scrollEl.scrollTop = st;
  // At level 3 the frame on show keeps its place in the column: a third of the way down, as when it opened (#741, #730).
  if (previewViewIsOpen()) scrollFrameColumnTo(previewView.path, PV_FRAME_FRAC);
}

// Subscribe once: the backend publishes quality/ranked when a collection's scores
// are ready (app/src-tauri/src/library_cmds.rs). Bus-triggered ranking.
// #945: a 4,097-photo pass sent 57 of these a second and each one was a repaint of every card and badge: the page stopped answering. The scores
// of the frames messages gather here and are painted once per QUALITY_PAINT_MS (the backend sends at most four a second too); `done` paints what waits first.
if (window.Bus) {
  const QUALITY_PAINT_MS = 200;
  const waiting = new Map(); // collection path -> { file name: score } not yet painted
  let timer = 0;
  const paintWaiting = () => {
    if (timer) clearTimeout(timer);
    timer = 0;
    const all = [...waiting];
    waiting.clear();
    for (const [path, frames] of all) qualityPartial(path, frames);
  };
  window.slQualityPaintNow = paintWaiting;
  window.Bus.on("quality/ranked", (p) => {
    if (!p || !p.collection) return;
    if (p.frames) {
      waiting.set(p.collection, Object.assign(waiting.get(p.collection) || {}, p.frames));
      if (!timer) timer = setTimeout(paintWaiting, QUALITY_PAINT_MS);
    } else if (p.done) {
      paintWaiting();
      qualityDone(p.collection);
    } else refreshRanking(p.collection);
  });
}
// A library walk ended (#324): one notice with the count, and the lists show what it found.
if (window.Bus) window.Bus.on("library/collections.found", (p) => {
  if (!p) return;
  const n = Number(p.count) || 0;
  if (n > 0 || p.cancelled) showKeyHint(`${p.cancelled ? "Stopped after finding" : "Found"} ${n} collection${n === 1 ? "" : "s"} in ${p.root}`);
  if (n > 0) {
    const view = activeViewName();
    if (view === "home") showHome();
    else if (view === "library" && !openCollection) renderLibraryRoot();
  }
});
// The raw check (library_cmds.rs spawn_raw_check) judged more frames on their
// raw: re-read the open collection's scores. ensureQuality skips a pass already
// in flight.
if (window.Bus) window.Bus.on("quality/stale", (p) => {
  if (p && openCollection && openCollection.path === p.collection) noteQualityStale(p.collection, p.frames); // gathered into one request (#994)
});

/// The stack Ctrl+Right (dir 1) or Ctrl+Left (dir -1) goes to from `fromKey`: the next one in the grid's order, among
/// the ones the filter shows (the current one need not be shown), or null at the end (#657).
function neighbourStack(fromKey, dir) {
  const order = groupings.map((g) => g.key);
  const at = order.indexOf(fromKey);
  const shown = visibleStacks(groupings, flagFilter);
  const after = (g) => (dir > 0 ? order.indexOf(g.key) > at : order.indexOf(g.key) < at);
  const candidates = shown.filter(after);
  return (dir > 0 ? candidates[0] : candidates[candidates.length - 1]) || null;
}

/// The screen follows a move the store made under a flag filter (#783; the rule is in ui/state/reconcile.js): a flag took the cursor's photo
/// out of the filter, so the next photo has the cursor (and the preview and the full picture), or took the last passing photo out of the
/// open stack, so the next stack is open on its first photo, in the same view. Only what the screen does not already show is done: a switch
/// the user made has set the drawer's key (or `switchTarget`) already.
SL.render((next, prev) => {
  const L = next.view.library, P = prev.view.library;
  if (L.flagFilter === "all" && P.flagFilter === "all") return;
  if (L.stack === P.stack && L.photo === P.photo && L.full === P.full) return;
  if (!onScreen("library")) return;
  const drawn = document.querySelector(".stack-loupe:not(.leaving)");
  if (P.stack && L.stack !== P.stack) {
    if (!drawn) return;
    if (!L.stack) {
      // no stack has a photo that passes: back to the grid, which says so
      if (fullViewIsOpen()) fullViewClose(false);
      closeLoupe();
      renderCollectionLive();
      return;
    }
    if (switchTarget === L.stack || drawn.dataset.key === L.stack) return; // the screen is there, or on its way
    const target = groupings.find((x) => x.key === L.stack);
    if (!target) return;
    if (fullViewIsOpen()) {
      // the drawer behind is switched at once, then full-view opens on the photo it landed on (Back returns to this stack)
      const fromPreview = !!(P.full && P.full.fromPreview);
      fullViewClose(false);
      expandStack(target, null, { focus: "first", instant: true, select: true });
      if (L.photo) fullViewOpen(L.photo, target, { fromPreview });
      return;
    }
    switchStack(target, drawn, { focus: "first", preview: L.level === 3, select: true, winnow: !!P.winnow.on });
    return;
  }
  // the same stack: the cursor moved to the next photo (Winnow shows the page that holds it)
  if (L.photo !== P.photo) {
    previewViewFollow();
    if (winnowOn()) winnowShowFocus();
  }
  if (fullViewIsOpen()) fullViewFollow();
});

/// Say that Ctrl+Right or Ctrl+Left has nowhere to go: in the drawer's header, and as a hint.
function sayStackEnd(dir) {
  const text = dir > 0 ? "Last stack" : "First stack";
  showKeyHint(text);
  const sub = document.querySelector(".stack-loupe:not(.leaving) .loupe-sub");
  if (!sub) return;
  const was = sub.innerHTML;
  // the line keeps its width while the new words show (they may run a little over into the free room), so the header does not shift (#973)
  const lower = text.toLowerCase();
  const w = sub.getBoundingClientRect().width;
  sub.style.cssText += `;display:inline-block;width:${w}px;white-space:nowrap`;
  sub.textContent = lower;
  setTimeout(() => {
    if (!sub.isConnected || sub.textContent !== lower) return;
    sub.innerHTML = was;
    sub.style.display = sub.style.width = sub.style.whiteSpace = "";
  }, 1500);
}

/// Ctrl+Right / Ctrl+Left: to the next / previous stack from the drawer, preview-view or full-view (#657). The drawer
/// switches in place as a click on the stack would; the photo it lands on is the first (next) or the last (previous),
/// and preview-view and full-view show it.
function goToStack(dir) {
  if (gridViewOpen()) return; // the shortlist is one list: there is no neighbouring stack (#839)
  const current = switchTarget || (fullViewIsOpen() ? fullView.g.key : openGrouping);
  if (!current) return;
  const target = neighbourStack(current, dir);
  if (!target) return void sayStackEnd(dir);
  const focus = dir > 0 ? "first" : "last";
  const prev = document.querySelector(".stack-loupe:not(.leaving)");
  if (fullViewIsOpen()) {
    // the drawer behind is switched at once (no fade, nothing to see), then full-view opens on the photo it landed on
    // there, so Back returns to this stack's drawer
    fullViewClose(false);
    const keep = { focus, instant: true };
    expandStack(target, null, keep);
    const shown = loupeFrames.filter((f) => !isIgnored(f) && framePasses(f.path));
    const photo = focus === "last" ? shown[shown.length - 1] : shown[0];
    if (photo) fullViewOpen(photo.path, target);
    return;
  }
  if (!prev) return;
  switchStack(target, prev, { focus, preview: previewViewIsOpen() });
}

// The keys: the keymap's (Settings > Keyboard rebinds them). Capture phase, before the drawer's own arrow handling.
// In a text field Ctrl+arrows keep their word-jump meaning.
window.addEventListener(
  "keydown",
  (e) => {
    if (e.target && e.target.matches && e.target.matches("input, textarea, select, [contenteditable]")) return;
    const act = keyAction(e);
    if (act !== "nextStack" && act !== "prevStack") return;
    if (!onScreen("library")) return;
    if (!(stackOpen() || fullViewIsOpen())) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    goToStack(act === "nextStack" ? 1 : -1); // (it does nothing in the Grid view, #839)
  },
  true
);

// ------------------------------------------------------------------ copy the photo (#682)
// Ctrl+C on the photo that is on the screen puts it on the clipboard, as Storylight shows it (edits and crop), 2560 px
// on the long edge, as a bitmap and a PNG: `photo_clipboard_set`. One photo only; text keeps its own copy.

/// The photo Ctrl+C means on the screen that is showing: `{ path }`, `{ many: true }` for several selected, or `{}`
/// when nothing is there to copy.
function photoToCopy() {
  if (onScreen("develop")) return currentDevelopPath ? { path: currentDevelopPath, develop: true } : {};
  if (onScreen("analysis")) {
    const f = typeof developContext !== "undefined" && developContext ? developContext.frames[developContext.index] : null;
    return f ? { path: f.path } : {};
  }
  if (!onScreen("library")) return {};
  if (fullViewIsOpen()) return { path: fullView.frames[fullView.index].path };
  if (previewViewIsOpen()) return { path: previewView.path };
  if (stackOpen()) {
    // the drawer: the one selected frame, or the cursor's when nothing is selected
    const sel = [...frameSelection];
    if (sel.length > 1) return { many: true };
    const frame = loupeFrames.find((f) => f.filename === (sel[0] || focusFile));
    return frame ? { path: frame.path } : {};
  }
  return cardPhotoToCopy();
}

/// What copying means for the selected cards: one selected photo, or one selected stack (the picture on its tile); Ctrl+C's and a card's menu's.
function cardPhotoToCopy() {
  const keys = [...stackKeysSelectedNow()];
  if (keys.length > 1) return { many: true };
  const g = keys.length ? groupings.find((x) => x.key === keys[0]) : null;
  if (!g || !g.frames.length) return {};
  const sheets = stackCardSheets(g);
  return sheets.length ? { path: sheets[sheets.length - 1] } : {};
}

/// Copy `path`'s picture to the clipboard, with a toast for each stage.
async function copyPhotoToClipboard({ path, develop }) {
  showKeyHint("Copying\u2026");
  try {
    // an edit still waiting for its save (the 400 ms delay) belongs in the copy
    if (develop && typeof flushDevelopSave === "function") {
      flushDevelopSave();
      await writesSettled(path);
    }
    const r = await invoke("photo_clipboard_set", { path });
    showKeyHint(`Copied to the clipboard (${Math.max(r.width, r.height)} px, with edits)`);
  } catch (e) {
    showKeyHint(`Couldn't copy: ${String(e).replace(/^Error: /, "")}`);
    slog(`copy to the clipboard failed: ${e}`, "warn");
  }
}

/// Is Ctrl+C meant for text? In a field, or with some text selected on the page, the browser's copy keeps the key.
function textOwnsCopy(e) {
  if (e.target && e.target.matches && e.target.matches("input, textarea, select, [contenteditable]")) return true;
  const sel = window.getSelection && window.getSelection();
  return !!sel && !sel.isCollapsed && String(sel).length > 0;
}

window.addEventListener(
  "keydown",
  (e) => {
    if (keymapCapture) return; // the keyboard editor is listening for a key: it takes this one
    if (keyAction(e) !== "photoCopy") return;
    if (textOwnsCopy(e)) return;
    const what = photoToCopy();
    if (what.many) {
      e.preventDefault();
      return void showKeyHint("Select one photo to copy");
    }
    if (!what.path) return; // nothing here to copy: the key is the page's
    e.preventDefault();
    copyPhotoToClipboard(what);
  },
  true
);

/// A switch's number: a click on another stack while one is fading goes to the newest.
// loose: a timer or a request token: bookkeeping for one async job, not state
let switchSeq = 0;
/// The stack a switch in progress is going to (a second click on it does nothing).
// loose: a timer or a request token: bookkeeping for one async job, not state
let switchTarget = null;
/// When the last switch began: a double-click on a stack is a click (which switches) and then a dblclick (which opens,
/// or closes the stack that is open); the second half must not close what the first just opened.
// loose: a timer or a request token: bookkeeping for one async job, not state
let lastSwitchAt = -1e9;
const SWITCH_OUT_MS = 150;
const SWITCH_IN_MS = 200;

/// The drawer is open on another stack: fade its photos out, then (the header changing while they are out) put the
/// new stack in the same drawer at the same height and fade its photos in once its first tiles have loaded.
function switchStack(g, prev, extra) {
  const mine = ++switchSeq;
  switchTarget = g.key;
  lastSwitchAt = performance.now();
  const out = prev.querySelector(".loupe-scroll");
  if (out) {
    out.style.transition = `opacity ${SWITCH_OUT_MS}ms ease`;
    out.style.opacity = "0";
  }
  setTimeout(() => {
    if (mine !== switchSeq) return; // a newer click took over, or the drawer was closed
    const now = document.querySelector(".stack-loupe:not(.leaving)");
    if (!now) return;
    const keep = { ...(extra || {}) };
    switchTarget = null;
    expandStack(g, null, keep);
  }, SWITCH_OUT_MS);
}

// The entry of a stack's photos (#886): each photo that lands on screen flies from the box of the card that was clicked to its own tile, a few
// at a time. The drawer itself no longer slides in from the right (that read as the photos coming from the right): it fades in.
const ENTRY_MAX = 36; // photos that fly: the rest are just there
const ENTRY_STAGGER_MS = 16; // the start of each photo after the one before it
const ENTRY_STAGGERED = 10; // ...up to this many in a row, so the last one starts about 160 ms in
const ENTRY_MS = SC_SLIDE_MS + 70;
const ENTRY_HOLD_MS = 400; // the longest the motion of an open waits for the drawer to be drawn (#1103)

/// The box the photos fly out from: the clicked stack's card (`stackEl`, or the card of stack `g` while it is on screen), else where the pointer is
/// when the open was a click, else `{ edge: true }` (the drawer's own left edge). Taken before the stack column forms and moves the cards.
/// `null` when motion is reduced: nothing flies.
function entryOrigin(g, stackEl) {
  if (prefersReducedMotion()) return null;
  const el = stackEl && stackEl.isConnected ? stackEl : document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"] .stack`);
  if (el) {
    const r = el.getBoundingClientRect();
    if (r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < window.innerHeight && r.right > 0 && r.left < window.innerWidth) {
      return { left: r.left, top: r.top, width: r.width, height: r.height };
    }
  }
  const ev = window.event; // the click that is being handled, if there is one
  if (ev && typeof ev.clientX === "number" && /click|pointer|mouse/.test(ev.type || "")) return { left: ev.clientX - 30, top: ev.clientY - 30, width: 60, height: 60 };
  return { edge: true };
}

/// Fly each on-screen photo of the new drawer from the box `from` to its tile. A ghost of the tile's picture does the flying (the drawer's scroll box
/// would cut a tile off at its edge); the real tile waits, hidden, until its ghost lands. The ghosts are held at the start; the returned
/// function lets them go, each aimed at where its tile is by then (#1103), or lands them all at once when the drawer has gone.
function flyFramesFrom(loupe, from) {
  const scroll = loupe.querySelector(".loupe-scroll");
  if (!scroll) return;
  const box = scroll.getBoundingClientRect();
  const lr = loupe.getBoundingClientRect();
  const o = from.edge ? { left: lr.left - 30, top: lr.top + lr.height / 3, width: 60, height: 60 } : from;
  const ox = o.left + o.width / 2;
  const oy = o.top + o.height / 2;
  let n = 0;
  const flights = [];
  // where the ghost of `fig` ends (its box, now) and the way there from the card
  const aim = (fig, ghost) => {
    const r = (fig.querySelector("img") || fig).getBoundingClientRect();
    Object.assign(ghost.style, { left: `${r.left}px`, top: `${r.top}px`, width: `${r.width}px`, height: `${r.height}px` });
    const s = Math.max(0.05, Math.min(o.width / r.width, o.height / r.height));
    return [{ transform: `translate(${ox - (r.left + r.width / 2)}px, ${oy - (r.top + r.height / 2)}px) scale(${s})`, opacity: 0 }, { opacity: 1, offset: 0.3 }, { transform: "none", opacity: 1 }];
  };
  for (const fig of loupe.querySelectorAll(".frame-grid figure")) {
    if (n >= ENTRY_MAX) break;
    if (fig.classList.contains("filtered-out") || fig.classList.contains("winnow-off")) continue;
    const img = fig.querySelector("img");
    const r = (img || fig).getBoundingClientRect();
    if (!(r.width > 0) || !(r.height > 0) || r.bottom < box.top || r.top > box.bottom) continue;
    const ghost = document.createElement("div");
    ghost.className = "entry-ghost";
    const src = img && (img.currentSrc || img.getAttribute("src"));
    if (src) ghost.style.backgroundImage = `url("${src}")`;
    document.body.appendChild(ghost);
    const keyframes = aim(fig, ghost);
    fig.style.visibility = "hidden";
    const land = () => {
      fig.style.visibility = "";
      ghost.remove();
    };
    const a = ghost.animate(keyframes, { duration: ENTRY_MS, delay: Math.min(n, ENTRY_STAGGERED) * ENTRY_STAGGER_MS, easing: "cubic-bezier(.22,.7,.3,1)", fill: "backwards" });
    a.pause();
    a.onfinish = land;
    a.oncancel = land;
    flights.push({ fig, ghost, a, land });
    n++;
  }
  return () => {
    for (const { fig, ghost, a, land } of flights) {
      if (!ghost.isConnected) continue;
      if (!loupe.isConnected) { land(); continue; }
      a.effect.setKeyframes(aim(fig, ghost));
      a.play();
      setTimeout(land, ENTRY_MS + ENTRY_STAGGERED * ENTRY_STAGGER_MS + 400); // a frame that never reports its end still lands
    }
  };
}

/// Hold the motion of an open (the cards' slide, the photos' flight) until the new drawer has been drawn and settled, then start both
/// together (#1103: started while the drawer was still being built, they jittered past unseen, and flew to places the tiles then left).
/// A photo whose shape is not known yet is waited for, since its load moves the tiles; never longer than ENTRY_HOLD_MS.
function holdMotion(loupe, slides, flight) {
  if (!slides.length && !flight) return;
  for (const a of slides) a.pause();
  let started = false;
  const start = () => {
    if (started) return;
    started = true;
    for (const a of slides) if (a.playState === "paused") loupe.isConnected ? a.play() : a.cancel();
    if (flight) flight();
  };
  const unknown = [...loupe.querySelectorAll(".frame-grid figure:not([data-ar]) img")].slice(0, ENTRY_MAX).filter((im) => !im.complete);
  Promise.all(unknown.map((im) => new Promise((r) => { im.addEventListener("load", r, { once: true }); im.addEventListener("error", r, { once: true }); })))
    .then(() => requestAnimationFrame(() => requestAnimationFrame(start))); // two frames: the relayout a load asked for, then its paint
  setTimeout(start, ENTRY_HOLD_MS);
}

function expandStack(g0, stackEl, keep, gridAs) {
  // The real stack, whatever reduced one the tile was drawn from (#591).
  const g = groupings.find((x) => x.key === g0.key) || g0;
  const synth = isGridStack(g); // the Grid view (#839): the same drawer on the derived stack, which is none of the real ones
  if (!synth) gridViewPending = null; // the user opened a stack: a remembered Grid view no longer opens by itself
  const prev = document.querySelector(".stack-loupe:not(.leaving)");
  // opening one (not closing the open one) is a click for the event log (#818)
  if (!keep && !(openGrouping === g.key && prev)) EvLog.click("open.stack", { path: openCollection ? openCollection.path : undefined, n: (g.frames || []).length });
  // Clicking the stack that is already open closes it.
  if (!keep && openGrouping === g.key && prev) {
    if (performance.now() - lastSwitchAt < 700) return; // the other half of a double-click that just switched to it
    closeLoupe();
    return;
  }
  // Another stack is open: the drawer stays and changes its contents (#655).
  if (!keep && prev && openGrouping) {
    // preview-view stays open (level 3) on the new stack's first photo; at level 2 it stays closed (#705)
    if (switchTarget !== g.key) switchStack(g, prev, previewViewIsOpen() ? { preview: true, focus: "first" } : undefined);
    return;
  }
  removeLoupe(true);
  openGrouping = g.key;
  // A stack that is not among the open collection's (one built outside the scan: a lone photo's) is put there, so the open stack is always the store's.
  if (!openLoupeG) SL.dispatch({ type: "fact/stack.put", stack: g });
  sortKeys.stack = keep && keep.sort ? keep.sort : SORT_DEFAULTS.stack; // a stack opens picks first (Back from Develop: the order the user left, #850)
  publishOpenStack();
  // How the Grid's drawer is laid out, said before it is built: it is then titled, logged and laid out once, as what was chosen (#1177).
  if (synth && gridAs) SL.dispatch({ type: "library.view.set", view: gridAs });
  // Best-of-stack: render the stack best-first when scores exist (trophy + order
  // appear on the open after scoring completes). g stays in canonical capture
  // order; gd is the re-ordered view used for rendering + selection.
  settleDrawerOrder();
  const gd = displayedStack();
  frameSelection = new Set();
  frameAnchor = null;
  // Ctrl+Left arrives on the previous stack's LAST photo (the ones the filter hides do not count), Ctrl+Right and a
  // plain open on the first (#657)
  const shownFrames = gd.frames.filter((f) => !isIgnored(f) && framePasses(f.path));
  const landOn = keep && keep.file ? shownFrames.find((f) => f.filename === keep.file) || shownFrames[0] : keep && keep.focus === "last" ? shownFrames[shownFrames.length - 1] : shownFrames[0]; // keep.file: the palette went to this photo of another stack (#851)
  focusFile = landOn ? landOn.filename : gd.frames[0] ? gd.frames[0].filename : null;
  if (keep && keep.select && landOn) frameSelection = new Set([landOn.filename]); // a flag emptied the last stack: the landing photo is selected alone (#783)
  noteStackFocus(); // the frame it opens on is the likeliest Edit
  const entryFrom = keep ? null : entryOrigin(g, stackEl); // where the photos fly out from (#886): taken now, before the column makes the cards move

  if (!synth) markOpenStack(g.key);
  applyBodyClasses();
  let cardSlide = []; // the cards' slide into the column, held until the drawer is drawn (#1103)
  if (synth) enterGridColumn(); // no cards in the column: the drawer is the page
  else cardSlide = enterStackColumn(); // level 2: the cards shrink into the column as the drawer slides in (a switch keeps it)

  const title = synth ? COLLECTION_VIEWS.find((v) => v.id === (SL.getState().view.library.view === "bento" ? "bento" : "grid")).label : g.name || timeRange(g.start, g.end);
  slog(`open stack: ${title} (${g.count} frames)`);
  setWindowTitle(openCollection.name, title); // the stack is part of where you are (#586)
  $("library-crumbs").innerHTML =
    `<button class="crumb" id="crumb-catalog">Library</button><span>›</span>` +
    `<button class="crumb" id="crumb-coll">${esc(openCollection.name)}</button>` +
    (synth ? "" : `<span>›</span><span>${esc(title)}</span>`); // (#1181: Bento and Grid end at the collection, which the header names)
  $("crumb-catalog").onclick = () => { closeLoupe(); renderLibraryRoot(); };
  $("crumb-coll").onclick = () => closeLoupeByUser();

  const loupe = document.createElement("div");
  loupe.dataset.key = g.key; // which stack this drawer shows (the store's open stack is compared with it)
  // a switch puts the new stack in the drawer as it was: no slide in, the same height, the photos faded in below
  loupe.className = keep ? "stack-loupe" : "stack-loupe entering";
  loupe.innerHTML = `
    <header class="loupe-head">
      <!-- STYLE.md "Screen layout": name row (the close button right-aligned on it, at the header's edge), then
           metadata, then actions | secondary actions. Only Winnow's pages follow the right-most photo (alignDrawerChrome). -->
      ${synth ? "" : `<div class="loupe-row loupe-collrow"><button type="button" class="loupe-coll" title="Back to the collection (Esc)">${esc(openCollection.name)}</button><span>›</span></div>`}
      <div class="loupe-row loupe-namerow">
        ${synth
          ? `<h2 class="loupe-title loupe-collname">${esc(openCollection.name)}</h2>`
          : `<h2 class="loupe-title" title="Click to name this stack">${esc(title)}</h2>
        <button class="icon-btn loupe-rename" title="Rename this stack">✎</button>`}
        <span style="flex:1"></span>
        <button class="icon-btn" data-act="back" title="Close the stack (Esc)">✕</button>
      </div>
      <div class="loupe-row loupe-meta">
        <span class="loupe-line"><span class="loupe-sub">${loupeSubText(g)}</span><span class="flag-legend">${flagLegendHtml()}</span></span>
        <span style="flex:1"></span>
        <span class="sel-count" data-sel-count></span>
      </div>
      <div class="loupe-row loupe-actions">
        ${synth
          ? `${headerMenuHtml("sort-grid", "Sort", "sort", sortCardHtml("grid", sortKeys.collection))}
        ${headerMenuHtml("filter-grid", "Filter", "filter", filterCardHtml(FILTER_LETTERS[flagFilter] || flagFilter, flagCounts()))}
        ${headerMenuHtml("view-stack", "View", "view", collectionViewCardHtml({ view: SL.getState().view.library.view === "bento" ? "bento" : "grid", name: "view-collection-drawer" }) + '<div class="hsep"></div>' + viewCardHtml({ size: loupeSize, modes: false }))}`
          : `${headerMenuHtml("sort-stack", "Sort", "sort", sortCardHtml("stack", sortKeys.stack))}
        ${headerMenuHtml("filter-grid", "Filter", "filter", filterCardHtml(FILTER_LETTERS[flagFilter] || flagFilter, flagCounts()))}
        ${headerMenuHtml("view-stack", "View", "view", viewCardHtml({ size: loupeSize, winnow: winnowState.on }))}
        <span style="flex:1"></span>
        ${headerMenuHtml("stack-utilities", "Utilities", "utilities", stackUtilitiesCardHtml(g))}`}
        ${synth ? `<span style="flex:1"></span>${headerMenuHtml("grid-utilities", "Utilities", "utilities", gridUtilitiesCardHtml())}` : ""}
      </div>
    </header>
    <div class="loupe-scroll"></div>
    <footer class="loupe-foot" hidden><span class="winnow-nav" hidden></span></footer>
    <div class="wv-counts" hidden></div>
    <div class="wv-top" hidden></div>`;
  document.getElementById("view-library").appendChild(loupe);
  drawerRender(loupe, gd);
  winnowMount(loupe, g); // (not for the Grid view: it has no Winnow, winnowMount only turns it off)
  if (keep && !keep.instant) {
    // the new photos start faded out; they fade in once the first screenful of tiles has loaded
    const scroll = loupe.querySelector(".loupe-scroll");
    if (scroll) scroll.style.opacity = "0";
    const mineIn = switchSeq;
    // (looked for once this open has laid the drawer out: the layout is what gives the tiles their pictures, #1177)
    const loaded = Promise.resolve().then(() => Promise.all([...loupe.querySelectorAll("figure img")].slice(0, 24).filter((im) => !im.complete)
      .map((im) => new Promise((r) => { im.addEventListener("load", r, { once: true }); im.addEventListener("error", r, { once: true }); }))));
    Promise.race([loaded, new Promise((r) => setTimeout(r, 700))]).then(() => {
      if (mineIn !== switchSeq || !loupe.isConnected || !scroll) return;
      scroll.style.opacity = "";
      // an animation, not a transition: the element was inserted a moment ago, and a transition from a style that
      // was never drawn does not always start
      scroll.animate([{ opacity: 0 }, { opacity: 1 }], { duration: SWITCH_IN_MS, easing: "ease" });
    });
  }

  const panel = loupe.querySelector(".frame-panel");
  if (synth) wireCollectionTitle(openCollection, loupe.querySelector(".loupe-collname")); // #1181: a click renames, as on the collection's page
  else loupe.querySelector(".loupe-coll").onclick = () => closeLoupeByUser();
  loupe.querySelector('[data-act="back"]').onclick = () => closeLoupeByUser(); // (with a photo open it is not there: the photo has its own ✕, #1184)
  wireHeaderMenus(loupe);
  if (synth) wireGridUtilities(loupe);
  // the Filter is the collection's single flag filter, in a stack's header as in the Grid view's (#956): a Filter that hides photos says so in the header
  loupe.querySelector("#card-filter-grid").onchange = () => {
    setFlagFilter(filterOfCard(loupe.querySelector("#card-filter-grid")));
  };
  if (synth) {
    // the Grid view's Sort is the collection's
    loupe.querySelector("#card-sort-grid").onchange = (e) => e.target.dataset.sort && setSortKey("collection", e.target.dataset.sort);
  } else {
    loupe.querySelector("#card-sort-stack").onchange = (e) => e.target.dataset.sort && setSortKey("stack", e.target.dataset.sort);
  }
  // the View card (#808): Size sets the photos' size, Grid / Winnow the layout (the W key and the card agree: paintViewCard)
  loupe.querySelector("#card-view-stack").onchange = (e) => {
    const t = e.target;
    if (t.dataset.viewSize) setLoupeSize(t.dataset.viewSize);
    else if (t.dataset.viewMode) {
      closeHeaderMenus();
      winnowToggle(t.dataset.viewMode === "winnow");
    }
  };
  paintViewCard();
  // Click the title to name/rename the stack — the same act as on the grid.
  // (the Grid view's title is not a stack's name: it renames the collection, above, and there is no Utilities card with Auto fix of the whole stack or Dissolve)
  if (!synth) {
  loupe.querySelector(".loupe-title").onclick = () => beginLoupeRename(g, loupe);
  loupe.querySelector(".loupe-rename").onclick = () => {
    if (loupe.querySelector(".loupe-title")) beginLoupeRename(g, loupe);
  };
  // Auto fix (#71) from the drawer: the whole stack pooled, or the selected frames one by one, at the strength beside them
  const afs = loupe.querySelector('[data-util="auto-strength"]');
  afs.oninput = () => {
    setAutoFixStrength(Number(afs.value));
    loupe.querySelector('[data-util="auto-strength-out"]').textContent = `${autoFixStrength}%`;
  };
  loupe.querySelector('[data-act="auto-stack"]').onclick = () => {
    closeHeaderMenus();
    const paths = (g.frames || []).map((f) => f.path);
    autoRun(paths, paths.length > 1, "drawer");
  };
  loupe.querySelector('[data-act="auto-selected"]').onclick = () => {
    closeHeaderMenus();
    if (!frameSelection.size) return showKeyHint("Select some frames of the stack to run Auto on, or use Auto: whole stack.");
    autoRun(selectedFramePaths(), false, "drawer"); // the paths: the Set holds file names, and the request wants paths
  };
  const dissolve = loupe.querySelector('[data-act="dissolve"]');
  if (dissolve) {                   // a kept stack and an automatic one both have a uuid
    dissolve.onclick = async () => {
      closeHeaderMenus();
      // Delete the stack; its frames become single photos and stay that way
      // (grouping does not take them back). One Ctrl+Z restores the stack.
      // stackUpdate re-renders, which tears the loupe down.
      try {
        await stackUpdate({ uuid: g.uuid, images: null });
      } catch (e) {
        alert(`Could not dissolve this stack: ${e}`);
      }
    };
  }
  } // !synth
  wireFrameFigures(gd, panel);
  probeDrawerAspects(panel); // learn each frame's true aspect from its thumbnail
  drawerAutoSize(); // #1036: the largest size at which all the photos fit, unless the user chose one for this stack
  layoutDrawer(); // initial justified layout (defaults until aspects load)
  const flight = entryFrom ? flyFramesFrom(loupe, entryFrom) : null; // the photos fly out of the clicked card to their tiles (#886)
  paintQualityBadges(); // show sharpness marks if the pass has already run
  paintTrophy(panel); // crown the best-of-stack frame if scores exist
  // Score in the background if this collection isn't scored yet, so the trophy +
  // best-first order appear "by default" without the Check-sharpness click
  // (idempotent + cached; paints when the pass finishes).
  if (!Object.keys(qualityScores).length) ensureQuality(openCollection.path);

  scrollColumnToOpenStack(); // the open stack's card in view in the column, on a fresh open and after each switch
  if (keep && keep.focus) {
    // the photo it landed on is the one shown focused, in view; preview-view, if it was showing, shows it (#657)
    paintFrameSelection(panel);
    const fig = panel.querySelector(`figure[data-file="${CSS.escape(focusFile || "")}"]`);
    if (fig) fig.scrollIntoView({ block: "nearest" });
    const landed = loupeFrames.find((f) => f.filename === focusFile);
    if (keep.preview && landed) previewViewOpen(landed.path, g);
    if (keep.winnow) winnowToggle(true); // Winnow stays on, on its first page (#783)
  }
  holdMotion(loupe, cardSlide, flight); // last: everything above can move a tile or a card
  // the drawer slides in from the right (its `entering` class comes off a frame later)
  requestAnimationFrame(() => loupe.classList.remove("entering"));
}

