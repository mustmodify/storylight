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
  winnowState.pass = pass;
  winnowState.page = 0;
  winnowPaintHeader();
  layoutDrawer();
}

function winnowMovePage(delta) {
  if (!winnowState.on) return;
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
  const figs = winnowFigures();
  const picks = figs.filter((f) => flagOf(f.dataset.path) === 1).length;
  const rejects = figs.filter((f) => flagOf(f.dataset.path) === -1).length;
  const pass2 = winnowState.pass === 2;
  if (counts) {
    const where = [openCollection && openCollection.name, winnowState.title].filter(Boolean).map(esc).join(" › ");
    counts.innerHTML = pass2
      ? `${where ? where + " · " : ""}the picks: <b class="pick">${picks}</b> · ${esc(WINNOW_WORDS.page(page, pages))}`
      : `${where ? where + " · " : ""}${figs.length} photo${figs.length === 1 ? "" : "s"} · <b class="pick">${picks} picked</b> · <b class="rej">${rejects} rejected</b> · ${figs.length - picks - rejects} unflagged · ${esc(WINNOW_WORDS.page(page, pages))}`;
  }
  if (top) {
    top.innerHTML = `
      <button type="button" class="winnow-details${winnowState.details ? " on" : ""}" title="${esc(WINNOW_WORDS.detailsTitle)}" aria-pressed="${winnowState.details}">${esc(WINNOW_WORDS.details)}</button>
      ${pass2
        ? `<span class="winnow-pass">${esc(WINNOW_WORDS.picksOn(picks))}</span>
           <button type="button" class="winnow-all" title="${esc(WINNOW_WORDS.allBackTitle)}">${esc(WINNOW_WORDS.allBack)}</button>`
        : `<button type="button" class="winnow-picks" title="${esc(WINNOW_WORDS.picksTitle)}"${picks ? "" : " disabled"}>${esc(WINNOW_WORDS.picks(picks))}</button>`}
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

/// A page of photos with aspects `ars`, as large as they fit in `w` x `h` with `gap` between them. A photo's tile is its
/// picture plus `x` across and `y` down (zero for a bare photo; the stack view's margins and name line for a tile). Returns
/// { mode: "grid", cols, cellW, cellH, boxes } (equal cells, each photo fitted into its cell) or { mode: "rows", boxes }
/// (mixed orientations: rows that share a height), `boxes` the width and height of every tile, in order.
function winnowArrange(ars, w, h, gap, x, y) {
  // ONE height for every photo of the page (#904): the tallest at which the photos, flowed in order into rows of the room's width, still fit the room's
  // height. Row after row of a different height made a lone portrait taller than its neighbours, and a landscape on a row of its own could outgrow the room.
  const tileW = (hh, a) => Math.floor(hh * a) + x;
  const flow = (hh) => {
    let rows = 1, cur = 0;
    for (const a of ars) {
      const tw = tileW(hh, a);
      if (cur > 0 && cur + gap + tw > w) { rows++; cur = tw; } else cur += (cur > 0 ? gap : 0) + tw;
    }
    return rows;
  };
  const fits = (hh) => ars.every((a) => tileW(hh, a) <= w) && flow(hh) * (hh + y) + (flow(hh) - 1) * gap <= h;
  let lo = 1, hi = Math.max(1, h - y);
  if (!fits(lo)) hi = lo; // a room too small for any size: the smallest tiles, never bigger than the room allows
  else for (let k = 0; k < 24; k++) { const mid = (lo + hi) / 2; if (fits(mid)) lo = mid; else hi = mid; }
  const hh = Math.max(1, Math.floor(lo));
  return { mode: "rows", rowH: hh, boxes: ars.map((a) => ({ w: tileW(hh, a), h: hh + y })) };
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

/// Fewest picture height a page is worth, and the most photos a page of this room holds at it (#904: fewer per page when the window is small,
/// so a photo is never a thumbnail; WINNOW_PAGE_MAX is still the most).
const WINNOW_MIN_H = 130;
function winnowPageCap(room = winnowRoom()) {
  if (!room || room.w <= 0 || room.h <= 0) return WINNOW_PAGE_MAX;
  const x = winnowState.details ? 8 : 0, y = winnowState.details ? TILE_LINE + 8 : 0, gap = 8;
  const rows = Math.max(1, Math.floor((room.h + gap) / (WINNOW_MIN_H + y + gap)));
  const across = Math.max(1, Math.floor((room.w + gap) / (WINNOW_MIN_H * 1.5 + x + gap)));
  return Math.max(1, Math.min(WINNOW_PAGE_MAX, rows * across));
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
  }
  if (!page.length) {
    grid.style.removeProperty("--winnow-cols");
    return true;
  }
  const w = room ? room.w : grid.clientWidth;
  const h = room ? room.h : 400;
  winnowDeclarePage(page);
  if (w <= 0 || h <= 0) return true;
  const GAP = 8;
  const ars = page.map((f) => Math.max(0.3, Math.min(3, +f.dataset.ar || 1.5)));
  // a tile of the stack view is the picture with 4 px round it and the name line under it (the drawer's own CSS)
  const tile = winnowState.details;
  const a = winnowArrange(ars, w, h, GAP, tile ? 8 : 0, tile ? TILE_LINE + 8 : 0);
  grid.style.minHeight = `${Math.floor(h)}px`;
  grid.classList.toggle("winnow-rows", a.mode === "rows");
  if (a.mode === "grid") {
    grid.style.setProperty("--winnow-cols", String(a.cols));
    grid.style.setProperty("--winnow-cell-w", `${a.cellW}px`);
    grid.style.setProperty("--winnow-cell-h", `${a.cellH}px`);
  }
  page.forEach((f, i) => {
    f.style.width = `${a.boxes[i].w}px`;
    f.style.height = `${a.boxes[i].h}px`;
  });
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

// The hold in progress: { fig, start: {x, y}, timer, active, points: [{fig, path, cx, cy, matched, w, h}] }.
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let winnowHold = null;

/// Where a pointer is on a frame as fractions of the picture (the picture sits letterboxed in its cell).
function winnowFrameFraction(fig, ev) {
  const r = fig.getBoundingClientRect();
  const ar = Math.max(0.3, Math.min(3, +fig.dataset.ar || 1.5));
  const w = Math.min(r.width, r.height * ar), h = w / ar;
  const left = r.left + (r.width - w) / 2, top = r.top + (r.height - h) / 2;
  return { x: Math.max(0, Math.min(1, (ev.clientX - left) / w)), y: Math.max(0, Math.min(1, (ev.clientY - top) / h)) };
}

function winnowEndHold() {
  if (!winnowHold) return;
  clearTimeout(winnowHold.timer);
  if (winnowHold.active) {
    for (const p of winnowHold.points) {
      p.fig.querySelector(".winnow-zoom")?.remove();
      p.fig.querySelector(".winnow-note")?.remove();
      p.fig.classList.remove("winnow-zooming");
    }
  }
  winnowHold = null;
}

/// Show each point's crop in its figure: at 100% (one device pixel per picture pixel), the cell's
/// larger side wide, centred on the matching point; frames that did not line up say so.
function winnowShowCrops() {
  if (!winnowHold) return;
  const dpr = window.devicePixelRatio || 1;
  for (const p of winnowHold.points) {
    const r = p.fig.getBoundingClientRect();
    const side = Math.max(r.width, r.height);
    let img = p.fig.querySelector(".winnow-zoom");
    if (!img) {
      img = document.createElement("img");
      img.className = "winnow-zoom";
      img.draggable = false;
      p.fig.appendChild(img);
    }
    img.src = winnowCropSrc(p.path, p.cx, p.cy, Math.ceil(side * dpr));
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

async function winnowStartHold(hold) {
  const figs = winnowFigures().filter((f) => !f.classList.contains("winnow-off"));
  const f = winnowFrameFraction(hold.fig, hold.last);
  let pts = [];
  try {
    pts = await invoke("winnow_points", { held: hold.fig.dataset.path, x: f.x, y: f.y, paths: figs.map((g) => g.dataset.path) });
  } catch (e) {}
  if (winnowHold !== hold) return; // released while the points were being worked out
  const byPath = new Map((pts || []).map((p) => [p.path, p]));
  hold.points = figs.map((fig) => {
    const p = byPath.get(fig.dataset.path) || {};
    // A frame the backend knows nothing about zooms on the same fractions, marked not matched.
    return { fig, path: fig.dataset.path, cx: p.cx ?? f.x, cy: p.cy ?? f.y, matched: p.matched ?? fig === hold.fig, w: p.w || 0, h: p.h || 0 };
  });
  hold.active = true;
  winnowShowCrops();
}

if (typeof document !== "undefined") {
  document.addEventListener("pointermove", () => { if (winnowState.on) winnowWake(); });
  document.addEventListener("pointerdown", (e) => {
    if (!winnowState.on || e.button !== 0) return;
    const fig = e.target.closest && e.target.closest(".stack-loupe .frame-grid.winnow figure");
    if (!fig) return;
    winnowEndHold();
    const hold = { fig, start: { x: e.clientX, y: e.clientY }, last: e, active: false, points: [], timer: null };
    hold.timer = setTimeout(() => winnowStartHold(hold), WINNOW_HOLD_MS);
    winnowHold = hold;
  });
  document.addEventListener("pointermove", (e) => {
    const hold = winnowHold;
    if (!hold) return;
    if (!hold.active) {
      // Moving first is the drag that makes a stack, not a hold.
      if (Math.hypot(e.clientX - hold.start.x, e.clientY - hold.start.y) > WINNOW_HOLD_SLOP) winnowEndHold();
      else hold.last = e;
      return;
    }
    // Panning: the picture follows the pointer, so the crop centre moves the other way.
    const dx = e.clientX - hold.last.clientX, dy = e.clientY - hold.last.clientY;
    const dpr = window.devicePixelRatio || 1;
    for (const p of hold.points) {
      if (p.w > 0) p.cx = Math.max(0, Math.min(1, p.cx - (dx * dpr) / p.w));
      if (p.h > 0) p.cy = Math.max(0, Math.min(1, p.cy - (dy * dpr) / p.h));
    }
    hold.last = e;
    if (!hold.raf) hold.raf = requestAnimationFrame(() => { hold.raf = 0; winnowShowCrops(); });
  });
  for (const type of ["pointerup", "pointercancel"]) document.addEventListener(type, () => winnowEndHold());
}
