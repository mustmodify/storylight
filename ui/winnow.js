// Winnow: choosing the best frames of a stack side by side (docs/design/compare-view.md,
// #579). Since #751 (JW, 2026-10-11) it is winnow-view: a whole-window screen like full-view, with only the
// stack's photos on it, a page of at most WINNOW_PAGE_MAX at a time (fewer when the window is small, #904), every photo of a page the same height (the largest the page fits at), each in its
// own shape, "no bands at all" ("We just want to view the images max size available"). The drawer's own figures
// stay the photos (so flags, selection, the cursor, trophies and the hold-to-zoom keep working): while it is on, the
// app's header and banners, the stack column, the stack's header and preview-view are hidden (body.winnow-view)
// and the drawer fills the window. Pass 2 shows only the stack's picks, paged the same way, so the best of each
// page meet; un-picking or rejecting sends a frame back.
//
// The counts line and the controls are overlays that take no room: the counts at the top left, the Details toggle,
// the pass button and the close at the top right, the page arrows at the bottom right; the controls fade out when
// the pointer has been still for WINNOW_IDLE_MS.
//
// Details (TEMPORARY, JW: "I'd be interested in a temporary toggle to use the same "view" as we have now of images
// (ie just the image, name, flags, etc) as opposed to whatever the dev comes up with"): off (the default) draws bare
// photos; on draws the stack view's tiles (the same figures, with the name line, flag mark, trophy and badges), laid
// out the same way. JW chooses one later and the other is deleted (compare-view.md, §3).

// The words JW sees. "page N of M" and "Winnow the picks" are working words (the doc,
// §3.2a): one place, so a rename is one edit.
const WINNOW_WORDS = {
  button: "Winnow",
  buttonTitle: "See the frames of this stack large, a page at a time (W)",
  page: (n, m) => `page ${n} of ${m}`,
  prev: "Previous page (PageUp)",
  next: "Next page (PageDown)",
  picks: (n) => `Winnow the picks (${n})`,
  picksTitle: "A second pass over this stack's picks, for the best of the best",
  picksOn: (n) => `the picks (${n})`,
  allBack: "All photos",
  allBackTitle: "Back to every photo of the stack",
  details: "Details",
  detailsTitle: "Show each photo with its name line and marks, as in the stack view (temporary)",
  close: "Close Winnow (Esc)",
  none: "no picks yet",
  notMatched: "not matched",
  notMatchedTitle: "This frame could not be lined up with the one you are holding: it shows the same place by position only",
};

/// Hold this long on a frame, without moving, and every frame zooms to 100% (a move first is
/// the drag that makes a stack, a quick click still selects).
const WINNOW_HOLD_MS = 300;
/// The controls fade out after the pointer has been still this long.
const WINNOW_IDLE_MS = 2000;
/// A pointer that moves more than this before the hold is a drag, not a hold.
const WINNOW_HOLD_SLOP = 6;
/// The widest crop the backend sends (main.rs, preview_response).
const WINNOW_CROP_MAX = 2048;

/// Most frames on one page (the doc, §3.2a).
const WINNOW_PAGE_MAX = 8;

/// `items` cut into pages of at most `max`, in order, sized evenly: 8 or fewer is one
/// page; 50 is 7 pages of 7 and 8 (not six 8s and a 2).
function winnowPages(items, max = WINNOW_PAGE_MAX) {
  const n = items.length;
  if (!n) return [];
  const pages = Math.ceil(n / max);
  const base = Math.floor(n / pages);
  const extra = n % pages; // the first `extra` pages take one more
  const out = [];
  let at = 0;
  for (let p = 0; p < pages; p++) {
    const size = base + (p < extra ? 1 : 0);
    out.push(items.slice(at, at + size));
    at += size;
  }
  return out;
}

// ---- the view -----------------------------------------------------------------------

// State of the open stack's Winnow. One stack is open at a time. `details`: the temporary toggle (the stack view's
// tiles instead of bare photos), remembered across sessions.
const WINNOW_DETAILS_KEY = "storylight.winnowDetails";
// `winnowState` (on, page, pass, id, title, details) is view.library.winnow in the store (ui/state/page.js).
try { winnowState.details = localStorage.getItem(WINNOW_DETAILS_KEY) === "1"; } catch (e) {}

const winnowOn = () => winnowState.on;

/// The figures of the open drawer, in order.
function winnowFigures() {
  const grid = document.querySelector(".stack-loupe .frame-grid");
  return grid ? Array.prototype.filter.call(grid.children, (el) => el.tagName === "FIGURE") : [];
}

/// The figures of this pass: every one in pass 1, the picked ones in pass 2.
function winnowPassFigures() {
  const figs = winnowFigures();
  return winnowState.pass === 2 ? figs.filter((f) => flagOf(f.dataset.path) === 1) : figs;
}

/// Called as a drawer opens for `g`: the Utilities row. Winnow is never on as a stack opens.
function winnowMount(loupe, g) {
  const details = winnowState.details;
  if (g.key === GRID_KEY) {
    // the Grid view (#839) has no Winnow: it only makes sure none is on
    winnowState = { on: false, page: 0, pass: 1, id: null, title: "", details };
    applyBodyClasses();
    return;
  }
  winnowState = { on: false, page: 0, pass: 1, id: g.uuid || g.key, title: g.name || timeRange(g.start, g.end), details };
  applyBodyClasses();
  // The View card's Winnow choice (#808; it was the Utilities card's Winnow row, #672) opens winnow-view like the W key; library.js wires it.
  const choice = loupe.querySelector('[data-view-mode="winnow"]');
  if (choice && choice.parentElement) choice.parentElement.title = WINNOW_WORDS.buttonTitle;
  winnowPaintHeader();
}

function winnowToggle(on = !winnowState.on) {
  if (!stackOpen() || gridViewOpen()) return; // (no Winnow in the Grid view, #839)
  winnowState.on = !!on;
  applyBodyClasses();
  winnowEndZoom();
  if (!winnowState.on) winnowRelease();
  winnowState.page = 0;
  winnowState.pass = 1;
  winnowPaintHeader();
  layoutDrawer();
  if (winnowState.on) {
    winnowShowFocus();
    winnowWake();
  }
}

/// Leave Winnow if it is on (Esc): true when it was, so the caller does not also close the drawer.
function winnowLeave() {
  if (!winnowState.on) return false;
  winnowToggle(false);
  return true;
}

function winnowSetPass(pass) {
  winnowEndZoom();
  winnowState.pass = pass;
  winnowState.page = 0;
  winnowPaintHeader();
  layoutDrawer();
}

function winnowMovePage(delta) {
  if (!winnowState.on) return;
  winnowEndZoom();
  const pages = winnowPages(winnowPassFigures(), winnowPageCap()).length;
  winnowState.page = Math.max(0, Math.min(pages - 1, winnowState.page + delta));
  winnowPaintHeader();
  layoutDrawer();
}

/// Bring the page holding the cursor frame on screen (the arrows cross page edges).
function winnowShowFocus() {
  if (!winnowState.on || !focusFile) return;
  const pages = winnowPages(winnowPassFigures(), winnowPageCap());
  const at = pages.findIndex((p) => p.some((f) => f.dataset.file === focusFile));
  if (at >= 0 && at !== winnowState.page) {
    winnowState.page = at;
    winnowPaintHeader();
    layoutDrawer();
  }
}

/// The Details toggle: bare photos or the stack view's tiles, at once, keeping the page and the selection.
function winnowSetDetails(on) {
  winnowState.details = !!on;
  try { localStorage.setItem(WINNOW_DETAILS_KEY, winnowState.details ? "1" : "0"); } catch (e) {}
  winnowPaintHeader();
  layoutDrawer();
}

// loose: a timer or a request token: bookkeeping for one async job, not state
let winnowIdleTimer = null;
/// The pointer moved: the controls show, and fade after WINNOW_IDLE_MS still.
function winnowWake() {
  const loupe = document.querySelector(".stack-loupe");
  if (!loupe) return;
  loupe.classList.remove("wv-idle");
  clearTimeout(winnowIdleTimer);
  if (winnowState.on) winnowIdleTimer = setTimeout(() => loupe.classList.add("wv-idle"), WINNOW_IDLE_MS);
}

/// The counts line (always shown, top left, taking no room), the controls and the window title: where you are, how many
/// are picked, rejected and unflagged, the page, and the way into and out of the second pass.
function winnowPaintHeader() {
  const loupe = document.querySelector(".stack-loupe");
  if (!loupe) return;
  if (typeof paintViewCard === "function") paintViewCard(); // the View card's Grid / Winnow follows the W key (#808)
  const pages = winnowState.on ? winnowPages(winnowPassFigures(), winnowPageCap()).length || 1 : 0;
  const page = Math.min(winnowState.page, Math.max(0, pages - 1)) + 1;
  // The title names the page while Winnow is on (#586).
  if (openCollection) setWindowTitle(openCollection.name, winnowState.title, winnowState.on ? WINNOW_WORDS.page(page, pages) : "");
  loupe.classList.toggle("wv-bare", winnowState.on && !winnowState.details);
  const counts = loupe.querySelector(".wv-counts");
  const top = loupe.querySelector(".wv-top");
  const nav = loupe.querySelector(".winnow-nav");
  const foot = loupe.querySelector(".loupe-foot");
  if (counts) counts.hidden = !winnowState.on;
  if (top) top.hidden = !winnowState.on;
  if (nav) nav.hidden = !winnowState.on;
  if (foot) foot.hidden = !winnowState.on;
  if (!winnowState.on) return;
  // counted as photos: an opened bracket's figures are one (#1113)
  const figs = [...new Map(winnowFigures().map((f) => [unitKeyOf(f.dataset.path), f])).values()];
  const picks = figs.filter((f) => flagOf(f.dataset.path) === 1).length;
  const keeps = figs.filter((f) => flagOf(f.dataset.path) === 2).length;
  const rejects = figs.filter((f) => flagOf(f.dataset.path) === -1).length;
  const pass2 = winnowState.pass === 2;
  if (counts) {
    const where = [openCollection && openCollection.name, winnowState.title].filter(Boolean).map(esc).join(" › ");
    counts.innerHTML = pass2
      ? `${where ? where + " · " : ""}the picks: <b class="pick">${picks}</b> · ${esc(WINNOW_WORDS.page(page, pages))}`
      : `${where ? where + " · " : ""}${figs.length} photo${figs.length === 1 ? "" : "s"} · <b class="pick">${picks} picked</b>${keeps ? ` · ${keeps} kept` : ""} · <b class="rej">${rejects} rejected</b> · ${figs.length - picks - keeps - rejects ? `${figs.length - picks - keeps - rejects} undecided` : "All decided"} · ${esc(WINNOW_WORDS.page(page, pages))}`;
  }
  if (top) {
    top.innerHTML = `
      <button type="button" class="btn small winnow-details${winnowState.details ? " on" : ""}" title="${esc(WINNOW_WORDS.detailsTitle)}" aria-pressed="${winnowState.details}">${esc(WINNOW_WORDS.details)}</button>
      ${pass2
        ? `<span class="winnow-pass">${esc(WINNOW_WORDS.picksOn(picks))}</span>
           <button type="button" class="btn small winnow-all" title="${esc(WINNOW_WORDS.allBackTitle)}">${esc(WINNOW_WORDS.allBack)}</button>`
        : `<button type="button" class="btn small winnow-picks" title="${esc(WINNOW_WORDS.picksTitle)}"${picks ? "" : " disabled"}>${esc(WINNOW_WORDS.picks(picks))}</button>`}
      <button type="button" class="winnow-close" title="${esc(WINNOW_WORDS.close)}">✕</button>`;
    top.querySelector(".winnow-details").onclick = () => winnowSetDetails(!winnowState.details);
    const p = top.querySelector(".winnow-picks");
    if (p) p.onclick = () => winnowSetPass(2);
    const a = top.querySelector(".winnow-all");
    if (a) a.onclick = () => winnowSetPass(1);
    top.querySelector(".winnow-close").onclick = () => winnowLeave();
  }
  if (nav) {
    nav.innerHTML = `
      <button type="button" class="winnow-prev" title="${esc(WINNOW_WORDS.prev)}"${page <= 1 ? " disabled" : ""}>‹</button>
      <span class="winnow-page">${esc(WINNOW_WORDS.page(page, pages))}</span>
      <button type="button" class="winnow-next" title="${esc(WINNOW_WORDS.next)}"${page >= pages ? " disabled" : ""}>›</button>`;
    nav.querySelector(".winnow-prev").onclick = () => winnowMovePage(-1);
    nav.querySelector(".winnow-next").onclick = () => winnowMovePage(1);
  }
}

/// The Survey layout (#904, Lightroom's Survey view): `ars` (width / height of each photo) in EQUAL cells, columns x rows, the column count (1 to n) whose
/// fitted photos cover the most picture in the `w` x `h` room, with `gap` between cells. A photo is its picture plus `x` across and `y` down (zero for a bare
/// photo; the stack view's margins and name line for a tile), fitted inside its cell keeping its shape, so a portrait and a landscape come out about the
/// same size. Returns { cols, rows, cellW, cellH, boxes }, `boxes` the width and height of every tile, in order. The last row is as short as it is; the
/// view centres it.
function winnowArrange(ars, w, h, gap, x, y) {
  const n = ars.length;
  if (!n || w <= 0 || h <= 0) return { cols: 1, rows: 1, cellW: Math.max(0, w), cellH: Math.max(0, h), boxes: [] };
  const fit = (cellW, cellH, a) => {
    const pw = Math.max(1, Math.min(cellW - x, (cellH - y) * a));
    return { w: Math.floor(pw) + x, h: Math.floor(pw / a) + y, area: pw * (pw / a) };
  };
  let best = null;
  for (let cols = 1; cols <= n; cols++) {
    const rows = Math.ceil(n / cols);
    const cellW = Math.floor((w - gap * (cols - 1)) / cols), cellH = Math.floor((h - gap * (rows - 1)) / rows);
    if (cellW <= x || cellH <= y) continue;
    const boxes = ars.map((a) => fit(cellW, cellH, a));
    const area = boxes.reduce((sum, b) => sum + b.area, 0);
    if (!best || area > best.area + 1e-6) best = { cols, rows, cellW, cellH, boxes, area };
  }
  if (!best) best = { cols: 1, rows: n, cellW: Math.max(1, Math.floor(w)), cellH: Math.max(1, Math.floor((h - gap * (n - 1)) / n)), boxes: ars.map(() => ({ w: 1, h: 1 })) };
  return { cols: best.cols, rows: best.rows, cellW: best.cellW, cellH: best.cellH, boxes: best.boxes.map((b) => ({ w: b.w, h: b.h })) };
}

/// The room a Winnow page has: the drawer's scroll area less its padding, { w, h }, or null when there is none to measure.
function winnowRoom(grid) {
  const scroll = (grid && grid.closest(".loupe-scroll")) || document.querySelector(".stack-loupe .loupe-scroll");
  if (!scroll) return null;
  const sc = getComputedStyle(scroll);
  return {
    w: scroll.clientWidth - (parseFloat(sc.paddingLeft) || 0) - (parseFloat(sc.paddingRight) || 0),
    h: scroll.clientHeight - (parseFloat(sc.paddingTop) || 0) - (parseFloat(sc.paddingBottom) || 0),
  };
}

/// The most photos a page of this room holds (#904): at most WINNOW_PAGE_MAX, and fewer while the equal cells would be under WINNOW_MIN_CELL of the room's
/// height (a typical 3:2 landscape decides the column count; the pages' sizes are then even, winnowPages).
const WINNOW_MIN_CELL = 0.25;
function winnowPageCap(room = winnowRoom()) {
  if (!room || room.w <= 0 || room.h <= 0) return WINNOW_PAGE_MAX;
  const x = winnowState.details ? 8 : 0, y = winnowState.details ? TILE_LINE + 8 : 0;
  for (let n = WINNOW_PAGE_MAX; n > 1; n--) {
    const a = winnowArrange(Array(n).fill(1.5), room.w, room.h, 8, x, y);
    if (a.cellH >= room.h * WINNOW_MIN_CELL) return n;
  }
  return 1;
}

/// layoutDrawer's Winnow half: one page of the pass's figures, as large as the window allows, in the arrangement that
/// covers the most picture; the rest are out of the layout. Returns false when Winnow is off.
function winnowLayout(grid) {
  if (!winnowState.on) return false;
  grid.classList.add("winnow");
  const figs = Array.prototype.filter.call(grid.children, (el) => el.tagName === "FIGURE");
  const inPass = winnowState.pass === 2 ? figs.filter((f) => flagOf(f.dataset.path) === 1) : figs;
  const room = winnowRoom(grid);
  const pages = winnowPages(inPass, winnowPageCap(room));
  winnowState.page = Math.max(0, Math.min(pages.length - 1, winnowState.page));
  const page = pages[winnowState.page] || [];
  const onPage = new Set(page);
  for (const f of figs) {
    f.classList.toggle("winnow-off", !onPage.has(f));
    f.style.width = "";
    f.style.height = "";
    f.style.margin = "";
  }
  grid.style.width = "";
  grid.style.marginInline = "";
  if (!page.length) return true;
  const w = room ? room.w : grid.clientWidth;
  const h = room ? room.h : 400;
  winnowDeclarePage(page);
  // the latched zoom lasts as long as its page does (a flag in pass 2, a narrower window, an arrow across the edge)
  if (winnowGesture.latch && winnowGesture.latch.points.map((p) => p.path).join("|") !== page.map((f) => f.dataset.path).join("|")) winnowEndZoom();
  if (w <= 0 || h <= 0) return true;
  const GAP = 8;
  const ars = page.map((f) => Math.max(0.3, Math.min(3, +f.dataset.ar || 1.5)));
  // a tile of the stack view is the picture with 4 px round it and the name line under it (the drawer's own CSS)
  const tile = winnowState.details;
  const a = winnowArrange(ars, w, h, GAP, tile ? 8 : 0, tile ? TILE_LINE + 8 : 0);
  grid.style.minHeight = `${Math.floor(h)}px`;
  // the container is exactly `cols` cells wide, so the rows break where the Survey wants them; each figure sits centred in its own cell (its margins
  // make up the rest of the cell), and a shorter last row is centred by the container
  grid.style.width = `${a.cols * a.cellW + GAP * (a.cols - 1)}px`;
  grid.style.marginInline = "auto";
  page.forEach((f, i) => {
    const b = a.boxes[i];
    f.style.width = `${b.w}px`;
    f.style.height = `${b.h}px`;
    f.style.margin = `${Math.floor((a.cellH - b.h) / 2)}px ${Math.floor((a.cellW - b.w) / 2)}px ${Math.ceil((a.cellH - b.h) / 2)}px ${Math.ceil((a.cellW - b.w) / 2)}px`;
  });
  if (winnowGesture.latch) winnowShowCrops(winnowGesture.latch.points, winnowGesture.latch.z); // the cells may have changed size
  return true;
}

/// A flag changed: the counts, the picks of pass 2 (and the picks button) follow it.
function winnowRefresh() {
  if (!winnowState.on) return;
  winnowPaintHeader();
  layoutDrawer();
}

// ---- press and hold: every frame at 100% around the matching point ----------------------

// loose: the page the backend was last told about, to skip a repeat
let winnowDeclared = ""; // the page the backend was last told about

/// Tell the backend which page is on screen (nearest the cursor first), so it holds those
/// full previews and decodes the missing ones in the background: the first hold is then a
/// crop, not a decode.
function winnowDeclarePage(page) {
  const paths = page
    .slice()
    .sort((a, b) => (a.dataset.file === focusFile ? -1 : b.dataset.file === focusFile ? 1 : 0))
    .map((f) => f.dataset.path);
  const sig = paths.join("|");
  if (sig === winnowDeclared) return;
  winnowDeclared = sig;
  invoke("winnow_page", { paths }).catch(() => {});
}

/// Winnow closed (or the drawer did): the backend drops the previews.
function winnowRelease() {
  winnowEndHold();
  winnowEndZoom();
  clearTimeout(winnowIdleTimer);
  winnowState.on = false;
  applyBodyClasses();
  document.querySelector(".stack-loupe")?.classList.remove("wv-idle");
  if (!winnowDeclared) return;
  winnowDeclared = "";
  invoke("winnow_release").catch(() => {});
}

/// The crop URL for a frame: `size` px of it at 100% around (cx, cy), fractions of the frame.
const winnowCropSrc = (path, cx, cy, size) =>
  `http://preview.localhost/?path=${encodeURIComponent(pathKey(path))}&cx=${cx.toFixed(5)}&cy=${cy.toFixed(5)}&size=${size}`;

// The zoom gestures on the frames. `hold`: the press in progress, { fig, start: {x, y}, timer, active, points:
// [{fig, path, cx, cy, matched, w, h}] }, or null. `latch`: the latched zoom (#1098), { z (1 = 100%), points, last: the
// pointer as last seen }, or null. `pointer`: where the pointer was last seen and on which frame (for Z). `ask`:
// the newest latch asked for. `travel`: the wheel's travel not yet a step.
// loose: in-progress view gestures: they live only while the page they were made on is shown
const winnowGesture = { hold: null, latch: null, pointer: null, ask: 0, travel: 0 };

/// Where a pointer is on a frame as fractions of the picture (the picture sits letterboxed in its cell).
function winnowFrameFraction(fig, ev) {
  const r = fig.getBoundingClientRect();
  const ar = Math.max(0.3, Math.min(3, +fig.dataset.ar || 1.5));
  const w = Math.min(r.width, r.height * ar), h = w / ar;
  const left = r.left + (r.width - w) / 2, top = r.top + (r.height - h) / 2;
  return { x: Math.max(0, Math.min(1, (ev.clientX - left) / w)), y: Math.max(0, Math.min(1, (ev.clientY - top) / h)) };
}

function winnowClearCrops(points) {
  for (const p of points) {
    p.fig.querySelector(".winnow-zoom")?.remove();
    p.fig.querySelector(".winnow-note")?.remove();
    p.fig.classList.remove("winnow-zooming");
  }
}

function winnowEndHold() {
  if (!winnowGesture.hold) return;
  clearTimeout(winnowGesture.hold.timer);
  if (winnowGesture.hold.active) winnowClearCrops(winnowGesture.hold.points);
  winnowGesture.hold = null;
}

/// The most picture pixels a cell shows across, in device px (its larger side).
function winnowCellPx(fig) {
  const r = fig.getBoundingClientRect();
  return Math.max(r.width, r.height) * (window.devicePixelRatio || 1);
}

/// Show each point's crop in its figure at zoom `z` (1 = 100%, one device pixel per picture pixel): the crop is the
/// cell's larger side / z wide, centred on the matching point, so the image's own scaling does the rest; frames that
/// did not line up say so.
function winnowShowCrops(points, z = 1) {
  for (const p of points) {
    let img = p.fig.querySelector(".winnow-zoom");
    if (!img) {
      img = document.createElement("img");
      img.className = "winnow-zoom";
      img.draggable = false;
      p.fig.appendChild(img);
    }
    const src = winnowCropSrc(p.path, p.cx, p.cy, Math.ceil(winnowCellPx(p.fig) / z));
    if (img.getAttribute("src") !== src) img.src = src;
    p.fig.classList.add("winnow-zooming");
    let note = p.fig.querySelector(".winnow-note");
    if (!p.matched) {
      if (!note) {
        note = document.createElement("span");
        note.className = "winnow-note";
        note.textContent = WINNOW_WORDS.notMatched;
        note.title = WINNOW_WORDS.notMatchedTitle;
        p.fig.appendChild(note);
      }
    } else if (note) note.remove();
  }
}

/// Where each frame of the page zooms for the point `ev` on `fig`: [{fig, path, cx, cy, matched, w, h}].
async function winnowZoomPoints(fig, ev) {
  const figs = winnowFigures().filter((f) => !f.classList.contains("winnow-off"));
  const f = winnowFrameFraction(fig, ev);
  let pts = [];
  try {
    pts = await invoke("winnow_points", { held: fig.dataset.path, x: f.x, y: f.y, paths: figs.map((g) => g.dataset.path) });
  } catch (e) {}
  const byPath = new Map((pts || []).map((p) => [p.path, p]));
  return figs.map((g) => {
    const p = byPath.get(g.dataset.path) || {};
    // A frame the backend knows nothing about zooms on the same fractions, marked not matched.
    return { fig: g, path: g.dataset.path, cx: p.cx ?? f.x, cy: p.cy ?? f.y, matched: p.matched ?? g === fig, w: p.w || 0, h: p.h || 0 };
  });
}

/// The pointer moved by (dx, dy) CSS px at zoom `z`: each picture follows it, so the crop centre moves the other way.
function winnowPan(points, dx, dy, z) {
  const dpr = window.devicePixelRatio || 1;
  for (const p of points) {
    if (p.w > 0) p.cx = Math.max(0, Math.min(1, p.cx - (dx * dpr) / (p.w * z)));
    if (p.h > 0) p.cy = Math.max(0, Math.min(1, p.cy - (dy * dpr) / (p.h * z)));
  }
}

async function winnowStartHold(hold) {
  const points = await winnowZoomPoints(hold.fig, hold.last);
  if (winnowGesture.hold !== hold) return; // released while the points were being worked out
  hold.points = points;
  hold.active = true;
  winnowShowCrops(points);
}

// ---- the latched zoom (#1098): double-click, the wheel or Z ------------------------------

/// The wheel travel that is one step (a mouse's notch is about 100; a touchpad sends many small ones).
const WINNOW_WHEEL_STEP = 50;

/// Back to fit: true when a zoom was on (or on its way), so Esc stops there.
function winnowEndZoom() {
  winnowGesture.ask++;
  winnowGesture.travel = 0;
  if (!winnowGesture.latch) return false;
  winnowClearCrops(winnowGesture.latch.points);
  winnowGesture.latch = null;
  return true;
}

/// Latch the zoom on the point `ev` of `fig`, at `z`; no `z`: the first step there is for that frame (known once its size is).
async function winnowZoomAt(fig, ev, z) {
  const ask = ++winnowGesture.ask;
  const points = await winnowZoomPoints(fig, ev);
  if (ask !== winnowGesture.ask || !winnowState.on) return; // ended, or asked again, meanwhile
  winnowEndHold();
  if (!z) {
    const hit = points.find((p) => p.fig === fig);
    z = winnowSteps(fig, hit?.w, hit?.h)[0];
  }
  winnowGesture.latch = { z, points, last: { clientX: ev.clientX, clientY: ev.clientY } };
  winnowShowCrops(points, z);
}

/// The zoom steps for `fig`, 1 = 100%: Full view's (each twice the last), from the first that a crop can show (the
/// backend sends at most WINNOW_CROP_MAX px) or twice fitted, up to Full view's deepest, and 100% at least.
function winnowSteps(fig, w, h) {
  const r = fig.getBoundingClientRect(), dpr = window.devicePixelRatio || 1;
  const low = Math.max(winnowCellPx(fig) / WINNOW_CROP_MAX, w > 0 && h > 0 ? 2 * Math.min(r.width / w, r.height / h) * dpr : 1);
  const high = w > 0 && h > 0 ? Math.pow(FV_ZOOM_STEP, FV_ZOOM_MAX) * Math.min(window.innerWidth / w, window.innerHeight / h) * dpr : 1;
  const steps = [1];
  for (let z = 1 / FV_ZOOM_STEP; z >= low; z /= FV_ZOOM_STEP) steps.unshift(z);
  for (let z = FV_ZOOM_STEP; z <= high; z *= FV_ZOOM_STEP) steps.push(z);
  return steps;
}

/// One wheel step on `fig`: in (+1) or out (-1). From fit the first step zooms on the pointer; further steps keep the
/// spot under the pointer where it is, in every frame.
function winnowWheelStep(fig, ev, dir) {
  const latch = winnowGesture.latch;
  if (!latch) {
    if (dir < 0) return;
    winnowZoomAt(fig, ev);
    return;
  }
  const hit = latch.points.find((p) => p.fig === fig) || latch.points[0];
  if (!hit) return;
  const steps = winnowSteps(hit.fig, hit.w, hit.h);
  const at = steps.indexOf(latch.z) + dir;
  if (at < 0) return void winnowEndZoom();
  if (at >= steps.length) return;
  const z = steps[at];
  const r = fig.getBoundingClientRect();
  const ox = ev.clientX - (r.left + r.width / 2), oy = ev.clientY - (r.top + r.height / 2);
  const k = 1 - latch.z / z;
  winnowPan(latch.points, -ox * k, -oy * k, latch.z);
  latch.z = z;
  winnowShowCrops(latch.points, z);
}

/// The Z key: the same latch as a double-click, at the frame under the pointer (else the cursor frame's middle).
function winnowZoomKey() {
  if (!winnowState.on) return false;
  if (winnowEndZoom()) return true;
  let ev = winnowGesture.pointer;
  let fig = ev?.fig;
  if (!fig || !fig.isConnected || fig.classList.contains("winnow-off")) {
    fig = winnowFigures().find((f) => !f.classList.contains("winnow-off") && f.dataset.file === focusFile);
    if (!fig) return true;
    const r = fig.getBoundingClientRect();
    ev = { clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 };
  }
  winnowZoomAt(fig, ev, 1);
  return true;
}

if (typeof document !== "undefined") {
  document.addEventListener("pointermove", () => { if (winnowState.on) winnowWake(); });
  document.addEventListener("pointerdown", (e) => {
    if (!winnowState.on || e.button !== 0) return;
    const fig = e.target.closest && e.target.closest(".stack-loupe .frame-grid.winnow figure");
    if (!fig) return;
    winnowEndHold();
    if (winnowGesture.latch) return; // already zoomed: a press selects or drags, and keeps the zoom
    const hold = { fig, start: { x: e.clientX, y: e.clientY }, last: e, active: false, points: [], timer: null };
    hold.timer = setTimeout(() => winnowStartHold(hold), WINNOW_HOLD_MS);
    winnowGesture.hold = hold;
  });
  document.addEventListener("pointermove", (e) => {
    const hold = winnowGesture.hold;
    if (!hold) return;
    if (!hold.active) {
      // Moving first is the drag that makes a stack, not a hold.
      if (Math.hypot(e.clientX - hold.start.x, e.clientY - hold.start.y) > WINNOW_HOLD_SLOP) winnowEndHold();
      else hold.last = e;
      return;
    }
    winnowPan(hold.points, e.clientX - hold.last.clientX, e.clientY - hold.last.clientY, 1);
    hold.last = e;
    if (!hold.raf) hold.raf = requestAnimationFrame(() => { hold.raf = 0; if (winnowGesture.hold === hold) winnowShowCrops(hold.points); });
  });
  for (const type of ["pointerup", "pointercancel"]) document.addEventListener(type, () => winnowEndHold());
  // Zoomed and latched, the pointer over any frame pans them all; a held button is a drag, not a pan.
  document.addEventListener("pointermove", (e) => {
    const over = e.target.closest && e.target.closest(".stack-loupe .frame-grid.winnow figure");
    winnowGesture.pointer = { clientX: e.clientX, clientY: e.clientY, fig: over };
    const latch = winnowGesture.latch;
    if (!latch) return;
    const last = latch.last;
    latch.last = over && !e.buttons ? winnowGesture.pointer : null;
    if (!latch.last || !last) return;
    winnowPan(latch.points, e.clientX - last.clientX, e.clientY - last.clientY, latch.z);
    winnowShowCrops(latch.points, latch.z); // (pointer moves already come once a frame)
  });
  document.addEventListener("dblclick", (e) => {
    if (!winnowState.on) return;
    const fig = e.target.closest && e.target.closest(".stack-loupe .frame-grid.winnow figure");
    if (fig && !winnowEndZoom()) winnowZoomAt(fig, e, 1);
  });
  document.addEventListener("wheel", (e) => {
    if (!winnowState.on || e.ctrlKey) return;
    const fig = e.target.closest && e.target.closest(".stack-loupe .frame-grid.winnow figure");
    if (!fig) return;
    e.preventDefault();
    winnowGesture.travel += e.deltaY;
    if (Math.abs(winnowGesture.travel) < WINNOW_WHEEL_STEP) return;
    const dir = winnowGesture.travel < 0 ? 1 : -1;
    winnowGesture.travel = 0;
    winnowWheelStep(fig, e, dir);
  }, { passive: false });
}
