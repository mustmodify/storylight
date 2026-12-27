// The Library page's Grid view (#871): every photo of the collection set in one grid, a header for each collection (its name, dates and
// count; clicking it opens the collection), newest collection first. A big library has tens of thousands of photos, so only the rows near the
// window exist: the layout is arithmetic (a header and rows of one cell size), a tile is made when its row comes within LP_AHEAD windows of the
// view and dropped when it goes further, and a collection's photo list is asked for (`library_grid`, from the catalog alone) when its place
// comes near, not all at once. Its thumbnails are eager, so they are asked for well before they show (the look-ahead of #872).
//
// The pure parts (gridLayout, gridWindow) take numbers and give numbers, so ui-smoke can call them; libraryGridMount does the DOM.

const LP_GAP = 6; // between tiles
const LP_MIN = 150; // the narrowest a tile gets
const LP_HEAD = 58; // a collection's header
const LP_SECTION_GAP = 14; // between one collection's rows and the next header
const LP_AHEAD = 3; // windows of look-ahead each side: rows, and photo lists asked for

/// Where everything goes for a width: the columns, the tile size, and each collection's `{ top, gridTop, rows, height }`. `counts[i]` is how many photos
/// collection i has (a Locked or missing one has 0 and is only its header).
function gridLayout(counts, width) {
  const w = Math.max(width, LP_MIN);
  const cols = Math.max(1, Math.floor((w + LP_GAP) / (LP_MIN + LP_GAP)));
  const cell = (w - LP_GAP * (cols - 1)) / cols;
  const sections = [];
  let y = 0;
  for (const n of counts) {
    const rows = Math.ceil(n / cols);
    const height = LP_HEAD + (rows ? rows * (cell + LP_GAP) - LP_GAP : 0);
    sections.push({ top: y, gridTop: y + LP_HEAD, rows, height });
    y += height + LP_SECTION_GAP;
  }
  return { cols, cell, sections, total: Math.max(0, y - LP_SECTION_GAP) };
}

/// The collections that touch the y range `from..to` (in the layout's own coordinates) and, for each, the rows `r0..r1` of it that do (r1 < r0: none,
/// its header only).
function gridWindow(layout, from, to) {
  const rowH = layout.cell + LP_GAP;
  const out = [];
  layout.sections.forEach((s, i) => {
    if (s.top + s.height < from || s.top > to) return;
    out.push({ i, r0: Math.max(0, Math.floor((from - s.gridTop) / rowH)), r1: Math.min(s.rows - 1, Math.floor((to - s.gridTop) / rowH)) });
  });
  return out;
}

/// Draw the Grid view into `wrap` (an empty block in the Library's body). `list` is the collections (library_collections rows), `showing` the
/// collection set, `scroller` the element that scrolls, `open(c, fileName)` what a click does. Returns `{ stop, update }`: stop takes its listeners off.
function libraryGridMount({ wrap, scroller, list, showing, open }) {
  const lists = new Map(); // collection index -> [[path, file name], ...] once asked for
  const asked = new Set();
  const els = new Map(); // "h:i" and "t:i:j" -> element
  let layout = null;
  let layoutKey = "";
  let raf = 0;
  let stopped = false;
  wrap.classList.add("lg-wrap");

  const shut = (c) => isClosedTile(c) || !c.present;
  const counts = () => list.map((c, i) => (shut(c) ? 0 : lists.has(i) ? lists.get(i).length : c.count || 0));
  const blur = (c) => showing === "sensitive" && c.sensitive;

  // A collection the catalog has no photos of yet (never opened, so never read) says so; it is not read from its folder here (the list is the
  // catalog's alone), and opening it reads it.
  const unread = (c, i) => !shut(c) && (c.unread || (c.count > 0 && lists.has(i) && lists.get(i).length === 0));
  const headHtml = (c, i) =>
    `<h3>${collStatusDotHtml(c.path)}${c.locked ? `<span class="lock-mark">🔒</span> ` : ""}${esc(c.shown || c.name)}</h3>` +
    `<small>${c.present ? "" : "Not found on disk · "}${c.offline ? `<span class="offline-word">Offline</span> · ` : ""}${c.start ? esc(dateAndRange(c.start, c.end)) : ""}${c.start && !shut(c) ? " · " : ""}${shut(c) ? "" : c.unread ? esc(NOT_READ_YET) : plural(c.count, "photo")}${!c.unread && unread(c, i) ? ` · ${esc(NOT_READ_YET)}` : ""}</small>`;

  function place(el, left, top, width, height) {
    el.style.cssText = `left:${left}px;top:${top}px;width:${width}px;height:${height}px`;
  }

  async function ask(indexes) {
    const want = indexes.filter((i) => !asked.has(i) && !shut(list[i]));
    if (!want.length) return;
    want.forEach((i) => asked.add(i));
    let got = {};
    try {
      got = await invoke("library_grid", { paths: want.map((i) => list[i].path) });
    } catch (e) {
      slog(`library_grid failed: ${e}`, "error");
      return;
    }
    if (stopped) return;
    for (const i of want) {
      lists.set(i, got[list[i].path] || []);
      const h = els.get(`h:${i}`);
      if (h) {
        h.remove(); // redrawn by update with what the list says (an unread collection's header says so)
        els.delete(`h:${i}`);
      }
    }
    update(true);
  }

  function update(relayout) {
    if (stopped || !wrap.isConnected) return;
    const width = wrap.clientWidth || 800;
    const key = `${width}|${counts().join(",")}`;
    if (relayout || key !== layoutKey || !layout) {
      layout = gridLayout(counts(), width);
      layoutKey = key;
      wrap.style.height = `${layout.total}px`;
    }
    const viewH = scroller.clientHeight || 800;
    const top = scroller.getBoundingClientRect().top - wrap.getBoundingClientRect().top; // the window's top in the wrap's own coordinates
    const from = top - LP_AHEAD * viewH;
    const to = top + viewH + LP_AHEAD * viewH;
    const seen = gridWindow(layout, from, to);
    const live = new Set();
    for (const { i, r0, r1 } of seen) {
      const c = list[i];
      const s = layout.sections[i];
      const hk = `h:${i}`;
      live.add(hk);
      let h = els.get(hk);
      if (!h) {
        h = document.createElement("div");
        h.className = `lg-head${shut(c) ? " shut" : ""}`;
        h.dataset.s = String(i);
        h.innerHTML = headHtml(c, i);
        wrap.appendChild(h);
        els.set(hk, h);
      }
      place(h, 0, s.top, layout.cell * layout.cols + LP_GAP * (layout.cols - 1), LP_HEAD - 8);
      const photos = lists.get(i);
      if (!photos) continue;
      for (let r = r0; r <= r1; r++) {
        for (let col = 0; col < layout.cols; col++) {
          const j = r * layout.cols + col;
          if (j >= photos.length) break;
          const tk = `t:${i}:${j}`;
          live.add(tk);
          let t = els.get(tk);
          if (!t) {
            t = document.createElement("div");
            t.className = "lg-tile";
            t.dataset.s = String(i);
            t.dataset.j = String(j);
            t.setAttribute("role", "button");
            t.setAttribute("aria-label", photos[j][1]);
            t.innerHTML = `<img class="thumb ph" decoding="async" src="${esc(thumbSrc(photos[j][0], undefined, blur(c)))}" draggable="false" alt="">`;
            wrap.appendChild(t);
            els.set(tk, t);
          }
          place(t, col * (layout.cell + LP_GAP), s.gridTop + r * (layout.cell + LP_GAP), layout.cell, layout.cell);
        }
      }
    }
    for (const [k, el] of els) {
      if (!live.has(k)) {
        el.remove();
        els.delete(k);
      }
    }
    // the lists of the collections in the window are wanted now
    ask(seen.map((x) => x.i));
  }

  const onScroll = () => {
    if (raf) return;
    raf = requestAnimationFrame(() => {
      raf = 0;
      update(false);
    });
  };
  scroller.addEventListener("scroll", onScroll, { passive: true });
  const ro = typeof ResizeObserver === "function" ? new ResizeObserver(onScroll) : null;
  if (ro) ro.observe(wrap);
  wrap.addEventListener("click", (e) => {
    const t = e.target.closest(".lg-tile, .lg-head");
    if (!t) return;
    const c = list[Number(t.dataset.s)];
    if (!c) return;
    if (t.classList.contains("lg-tile")) open(c, lists.get(Number(t.dataset.s))[Number(t.dataset.j)][1]);
    else open(c);
  });
  // right-click a header: Copy folder path; a photo: Copy file path (#916)
  wrap.addEventListener("contextmenu", (e) => {
    const t = e.target.closest(".lg-tile, .lg-head");
    if (!t) return;
    const c = list[Number(t.dataset.s)];
    if (!c) return;
    e.preventDefault();
    if (t.classList.contains("lg-tile")) showPathMenu(e.clientX, e.clientY, { paths: [lists.get(Number(t.dataset.s))[Number(t.dataset.j)][0]], offline: !!c.offline, rotate: true });
    else showPathMenu(e.clientX, e.clientY, { paths: [c.path], folder: true, offline: !!c.offline });
  });
  update(true);
  return {
    update: () => update(true),
    stop() {
      stopped = true;
      scroller.removeEventListener("scroll", onScroll);
      if (ro) ro.disconnect();
      if (raf) cancelAnimationFrame(raf);
    },
    // for ui-smoke: what is drawn, and what has been asked for
    state: () => ({ tiles: [...els.keys()].filter((k) => k[0] === "t").length, heads: [...els.keys()].filter((k) => k[0] === "h").length, asked: [...asked], layout }),
  };
}
