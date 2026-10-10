// Winnow: choosing the best frames of a stack side by side (docs/design/compare-view.md,
// #579). A mode of the open stack's drawer, not a screen: the drawer's own figures stay
// (so flags, selection, the cursor, trophies and badges keep working), and in Winnow the
// layout shows one page of at most WINNOW_PAGE_MAX of them, large, in a grid chosen to
// make them as big as the room allows. Pass 2 shows only the stack's picks, paged the
// same way, so the best of each page meet; un-picking or rejecting sends a frame back.
//
// Slice 1 (this file): pages, layout, the toggle, pass 2, "remembered per stack".
// Press-and-hold zoom of all frames is slice 2.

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
  allBack: "All frames",
  allBackTitle: "Back to every frame of the stack",
  none: "no picks yet",
  notMatched: "not matched",
  notMatchedTitle: "This frame could not be lined up with the one you are holding: it shows the same place by position only",
};

/// Hold this long on a frame, without moving, and every frame zooms to 100% (a move first is
/// the drag that makes a stack, a quick click still selects).
const WINNOW_HOLD_MS = 300;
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

/// The grid that makes `aspects` (width / height of each frame) as large as the room
/// allows: columns x rows with equal cells, each frame fitted into its cell keeping its
/// own aspect. Returns { cols, rows, cellW, cellH } for a `w` x `h` area with `gap`.
function winnowGrid(aspects, w, h, gap = 6) {
  const n = aspects.length;
  if (!n || w <= 0 || h <= 0) return { cols: 1, rows: 1, cellW: Math.max(0, w), cellH: Math.max(0, h) };
  let best = null;
  for (let cols = 1; cols <= n; cols++) {
    const rows = Math.ceil(n / cols);
    const cellW = (w - gap * (cols - 1)) / cols;
    const cellH = (h - gap * (rows - 1)) / rows;
    if (cellW <= 0 || cellH <= 0) continue;
    // The area the frames actually cover: each fitted into its cell.
    let area = 0;
    for (const a of aspects) {
      const fw = Math.min(cellW, cellH * a);
      area += fw * (fw / a);
    }
    if (!best || area > best.area + 1e-6) best = { cols, rows, cellW, cellH, area };
  }
  return best ? { cols: best.cols, rows: best.rows, cellW: best.cellW, cellH: best.cellH } : { cols: 1, rows: n, cellW: w, cellH: h / n };
}

/// Does this page mix landscape and portrait frames?
function winnowMixed(aspects) {
  return aspects.some((a) => a > 1.05) && aspects.some((a) => a < 0.95);
}

/// Rows for a page of mixed orientations (the doc, 3.2): frames in order, each row one
/// height shared by its frames, each frame keeping its own aspect, the rows scaled to fit
/// the `w` x `h` room. The number of rows is the one that covers the most picture.
/// Returns [{ h, items: [{ index, w, h }] }].
function winnowRows(aspects, w, h, gap = 6) {
  const n = aspects.length;
  const total = aspects.reduce((s, a) => s + a, 0);
  let best = null;
  for (let r = 1; r <= n; r++) {
    // Cut the frames into r runs of about equal summed aspect (equal row heights).
    const groups = [];
    let cur = [], sum = 0;
    for (let i = 0; i < n; i++) {
      cur.push(i);
      sum += aspects[i];
      const rowsLeft = r - groups.length - 1;
      const framesLeft = n - i - 1;
      if (rowsLeft > 0 && (sum >= total / r || framesLeft === rowsLeft)) {
        groups.push(cur);
        cur = [];
        sum = 0;
      }
    }
    if (cur.length) groups.push(cur);
    const heights = groups.map((g) => (w - gap * (g.length - 1)) / g.reduce((s, i) => s + aspects[i], 0));
    const room = h - gap * (groups.length - 1);
    const scale = Math.min(1, room / heights.reduce((s, x) => s + x, 0));
    if (!(scale > 0)) continue;
    const rows = groups.map((g, k) => ({
      h: heights[k] * scale,
      items: g.map((i) => ({ index: i, w: heights[k] * scale * aspects[i], h: heights[k] * scale })),
    }));
    const area = rows.reduce((s, row) => s + row.items.reduce((t, it) => t + it.w * it.h, 0), 0);
    if (!best || area > best.area + 1e-6) best = { rows, area };
  }
  return best ? best.rows : [];
}

// ---- the view -----------------------------------------------------------------------

// State of the open drawer's Winnow. One stack is open at a time.
let winnowState = { on: false, page: 0, pass: 1, id: null, title: "" };

const WINNOW_KEY = "storylight.winnow";
const WINNOW_KEEP_MS = 60 * 24 * 3600 * 1000; // the #524 stopgap: forgotten after 60 days unused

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

function winnowRemember() {
  if (!winnowState.id) return;
  try {
    const k = `${WINNOW_KEY}:${winnowState.id}`;
    if (winnowState.on) localStorage.setItem(k, JSON.stringify({ on: true, at: Date.now() }));
    else localStorage.removeItem(k);
  } catch (e) {}
}

/// Was this stack left in Winnow? Entries unused for 60 days are dropped as the drawer opens.
function winnowRecalled(id) {
  let on = false;
  try {
    const now = Date.now();
    for (let i = localStorage.length - 1; i >= 0; i--) {
      const k = localStorage.key(i);
      if (!k || !k.startsWith(`${WINNOW_KEY}:`)) continue;
      let v = null;
      try { v = JSON.parse(localStorage.getItem(k)); } catch (e) {}
      if (!v || !v.at || now - v.at > WINNOW_KEEP_MS) { localStorage.removeItem(k); continue; }
      if (k === `${WINNOW_KEY}:${id}`) {
        on = !!v.on;
        localStorage.setItem(k, JSON.stringify({ on: v.on, at: now })); // used: the clock restarts
      }
    }
  } catch (e) {}
  return on;
}

/// Called as a drawer opens for `g`: the header button and the remembered mode.
function winnowMount(loupe, g) {
  winnowState = { on: false, page: 0, pass: 1, id: g.uuid || g.key, title: g.name || timeRange(g.start, g.end) };
  // The Utilities card's Winnow row (#672): the same act as the W key.
  const row = loupe.querySelector('[data-util="winnow"]');
  if (row) {
    row.parentElement.title = WINNOW_WORDS.buttonTitle;
    row.onchange = () => winnowToggle(row.checked);
  }
  if (winnowRecalled(winnowState.id)) winnowState.on = true;
  winnowPaintHeader();
  if (winnowState.on) layoutDrawer();
}

function winnowToggle(on = !winnowState.on) {
  if (!document.querySelector(".stack-loupe")) return;
  if (on && previewViewIsOpen()) previewViewClose(); // Winnow is level 2's: W from preview-view goes back there first (#705)
  winnowState.on = !!on;
  if (!winnowState.on) winnowRelease();
  winnowState.page = 0;
  winnowState.pass = 1;
  winnowRemember();
  winnowPaintHeader();
  layoutDrawer();
  if (winnowState.on) winnowShowFocus();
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
  const pages = winnowPages(winnowPassFigures()).length;
  winnowState.page = Math.max(0, Math.min(pages - 1, winnowState.page + delta));
  winnowPaintHeader();
  layoutDrawer();
}

/// Bring the page holding the cursor frame on screen (the arrows cross page edges).
function winnowShowFocus() {
  if (!winnowState.on || !focusFile) return;
  const pages = winnowPages(winnowPassFigures());
  const at = pages.findIndex((p) => p.some((f) => f.dataset.file === focusFile));
  if (at >= 0 && at !== winnowState.page) {
    winnowState.page = at;
    winnowPaintHeader();
    layoutDrawer();
  }
}

/// The header's Winnow button and, while it is on, the page strip: where you are, the
/// previous and next page, and the way into (and out of) the second pass.
function winnowPaintHeader() {
  const loupe = document.querySelector(".stack-loupe");
  if (!loupe) return;
  // The title names the page while Winnow is on (#586).
  if (openCollection) {
    const pages = winnowState.on ? winnowPages(winnowPassFigures()).length || 1 : 0;
    const page = Math.min(winnowState.page, Math.max(0, pages - 1)) + 1;
    setWindowTitle(openCollection.name, winnowState.title, winnowState.on ? WINNOW_WORDS.page(page, pages) : "");
  }
  // The Winnow row of the Utilities card reads as on, and so does the Utilities button, so there is a way back
  // besides Esc.
  const row = loupe.querySelector('[data-util="winnow"]');
  if (row) row.checked = winnowState.on;
  loupe.querySelector('[data-menu="stack-utilities"] .hbtn')?.classList.toggle("on", winnowState.on);
  const nav = loupe.querySelector(".winnow-nav");
  if (!nav) return;
  nav.hidden = !winnowState.on;
  const foot = loupe.querySelector(".loupe-foot");
  if (foot) foot.hidden = !winnowState.on; // pages are below the photos, and only while Winnow is on
  if (!winnowState.on) return;
  const pages = winnowPages(winnowPassFigures()).length || 1;
  const page = Math.min(winnowState.page, pages - 1) + 1;
  const picks = winnowFigures().filter((f) => flagOf(f.dataset.path) === 1).length;
  const pass2 = winnowState.pass === 2;
  nav.innerHTML = `
    <button type="button" class="winnow-prev" title="${esc(WINNOW_WORDS.prev)}"${page <= 1 ? " disabled" : ""}>‹</button>
    <span class="winnow-page">${esc(WINNOW_WORDS.page(page, pages))}</span>
    <button type="button" class="winnow-next" title="${esc(WINNOW_WORDS.next)}"${page >= pages ? " disabled" : ""}>›</button>
    ${pass2
      ? `<span class="winnow-pass">${esc(WINNOW_WORDS.picksOn(picks))}</span>
         <button type="button" class="winnow-all" title="${esc(WINNOW_WORDS.allBackTitle)}">${esc(WINNOW_WORDS.allBack)}</button>`
      : `<button type="button" class="winnow-picks" title="${esc(WINNOW_WORDS.picksTitle)}"${picks ? "" : " disabled"}>${esc(WINNOW_WORDS.picks(picks))}</button>`}`;
  nav.querySelector(".winnow-prev").onclick = () => winnowMovePage(-1);
  nav.querySelector(".winnow-next").onclick = () => winnowMovePage(1);
  const p = nav.querySelector(".winnow-picks");
  if (p) p.onclick = () => winnowSetPass(2);
  const a = nav.querySelector(".winnow-all");
  if (a) a.onclick = () => winnowSetPass(1);
}

/// layoutDrawer's Winnow half: one page of the pass's figures, large, in the grid that
/// fills the room; the rest are out of the layout. Returns false when Winnow is off.
function winnowLayout(grid) {
  if (!winnowState.on) return false;
  grid.classList.add("winnow");
  const figs = Array.prototype.filter.call(grid.children, (el) => el.tagName === "FIGURE");
  const inPass = winnowState.pass === 2 ? figs.filter((f) => flagOf(f.dataset.path) === 1) : figs;
  const pages = winnowPages(inPass);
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
    grid.style.removeProperty("--winnow-cell-h");
    return true;
  }
  const scroll = grid.closest(".loupe-scroll");
  const cs = getComputedStyle(grid);
  const w = grid.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
  const h = scroll ? Math.max(160, scroll.clientHeight - 40) : 400;
  winnowDeclarePage(page);
  const ars = page.map((f) => Math.max(0.3, Math.min(3, +f.dataset.ar || 1.5)));
  // Mixed landscape and portrait frames: rows that share a height, each frame its own aspect.
  if (w > 0 && winnowMixed(ars)) {
    grid.classList.add("winnow-rows");
    grid.style.minHeight = `${Math.floor(h)}px`;
    for (const row of winnowRows(ars, w, h, 6)) {
      for (const it of row.items) {
        page[it.index].style.width = `${Math.floor(it.w)}px`;
        page[it.index].style.height = `${Math.floor(it.h)}px`;
      }
    }
    return true;
  }
  grid.classList.remove("winnow-rows");
  grid.style.minHeight = "";
  const g = winnowGrid(ars, w, h, 6);
  grid.style.setProperty("--winnow-cols", String(g.cols));
  grid.style.setProperty("--winnow-cell-h", `${Math.floor(g.cellH)}px`);
  return true;
}

/// A flag changed: the picks of pass 2 (and the picks button) follow it.
function winnowRefresh() {
  if (!winnowState.on) return;
  winnowPaintHeader();
  layoutDrawer();
}

// ---- press and hold: every frame at 100% around the matching point ----------------------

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
  if (!winnowDeclared) return;
  winnowDeclared = "";
  invoke("winnow_release").catch(() => {});
}

/// The crop URL for a frame: `size` px of it at 100% around (cx, cy), fractions of the frame.
const winnowCropSrc = (path, cx, cy, size) =>
  `http://preview.localhost/?path=${encodeURIComponent(pathKey(path))}&cx=${cx.toFixed(5)}&cy=${cy.toFixed(5)}&size=${size}`;

// The hold in progress: { fig, start: {x, y}, timer, active, points: [{fig, path, cx, cy, matched, w, h}] }.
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
