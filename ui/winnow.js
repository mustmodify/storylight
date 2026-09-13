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
};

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

// ---- the view -----------------------------------------------------------------------

// State of the open drawer's Winnow. One stack is open at a time.
let winnowState = { on: false, page: 0, pass: 1, id: null };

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
  winnowState = { on: false, page: 0, pass: 1, id: g.uuid || g.key };
  const btn = loupe.querySelector('[data-act="winnow"]');
  if (btn) {
    btn.textContent = WINNOW_WORDS.button;
    btn.title = WINNOW_WORDS.buttonTitle;
    btn.onclick = () => winnowToggle();
  }
  if (winnowRecalled(winnowState.id)) winnowState.on = true;
  winnowPaintHeader();
  if (winnowState.on) layoutDrawer();
}

function winnowToggle(on = !winnowState.on) {
  if (!document.querySelector(".stack-loupe")) return;
  winnowState.on = !!on;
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
  const btn = loupe.querySelector('[data-act="winnow"]');
  if (btn) btn.classList.toggle("on", winnowState.on);
  const nav = loupe.querySelector(".winnow-nav");
  if (!nav) return;
  nav.hidden = !winnowState.on;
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
  const ars = page.map((f) => Math.max(0.3, Math.min(3, +f.dataset.ar || 1.5)));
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
