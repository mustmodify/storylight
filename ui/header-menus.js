// The collection header's buttons (#593): Filter, Sort, Stack and Utilities, each an icon and a
// label that opens a card. Each control in a card sets one setting. The markup builders are pure
// (state in, HTML out) so ui-smoke can call them; the wiring at the bottom opens and closes the
// cards. What a control does is up to the caller (ui/library.js passes handlers in).
//
// The Sort button is also the open stack's: the drawer carries its own, with the same icon and
// the same four options, sorting the stack's frames instead of the collection's stacks.

const _svg = (body) =>
  `<svg class="hicon" viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${body}</svg>`;

/// 24x24 outline icons, stroke 2, round caps and joins, currentColor (JW picked them).
const HEADER_ICONS = {
  // a 3x3 grid of circles; the 3rd, 6th and 8th are greyed (filtered out)
  filter: _svg(
    [[5, 5], [12, 5], [19, 5, 1], [5, 12], [12, 12], [19, 12, 1], [5, 19], [12, 19, 1], [19, 19]]
      .map(([x, y, off]) => `<circle cx="${x}" cy="${y}" r="2.2"${off ? ' opacity=".3"' : ""}/>`)
      .join("")
  ),
  // three chevrons pointing down, beside a triangle over a rounded square
  sort: _svg(
    '<polyline points="2.5,4.5 6,8 9.5,4.5"/><polyline points="2.5,10.5 6,14 9.5,10.5"/><polyline points="2.5,16.5 6,20 9.5,16.5"/>' +
      '<path d="M16.5 3.5 L20 9.5 H13 Z"/><rect x="13" y="14" width="7" height="7" rx="1"/>'
  ),
  // three rounded squares, turned a little each way: the back one striped, the front one bolder
  stack: _svg(
    '<rect x="5" y="3" width="12" height="12" rx="2" stroke-dasharray="2.5 2" transform="rotate(-12 11 9)"/>' +
      '<rect x="7" y="6" width="12" height="12" rx="2" transform="rotate(10 13 12)"/>' +
      '<rect x="6" y="9" width="12" height="12" rx="2" stroke-width="2.8"/>'
  ),
  // Tabler's ti-restore, ti-copy, ti-clipboard, ti-bookmark-plus, ti-bookmark, ti-eye, ti-eye-off: the rows of
  // Develop's Utilities card and its Before / After button (#681)
  restore: _svg('<path d="M3.06 13a9 9 0 1 0 .49 -4.087"/><path d="M3 4.001v5h5"/><path d="M12 8l0 4l2 2"/>'),
  copy: _svg('<path d="M7 9.667a2.667 2.667 0 0 1 2.667 -2.667h8.666a2.667 2.667 0 0 1 2.667 2.667v8.666a2.667 2.667 0 0 1 -2.667 2.667h-8.666a2.667 2.667 0 0 1 -2.667 -2.667z"/><path d="M4.012 16.737a2.005 2.005 0 0 1 -1.012 -1.737v-10c0 -1.1 .9 -2 2 -2h10c.75 0 1.158 .385 1.5 1"/>'),
  clipboard: _svg('<path d="M9 5h-2a2 2 0 0 0 -2 2v12a2 2 0 0 0 2 2h10a2 2 0 0 0 2 -2v-12a2 2 0 0 0 -2 -2h-2"/><path d="M9 3m0 2a2 2 0 0 1 2 -2h2a2 2 0 0 1 2 2v0a2 2 0 0 1 -2 2h-2a2 2 0 0 1 -2 -2z"/>'),
  bookmarkPlus: _svg('<path d="M12 17l-6 4v-14a4 4 0 0 1 4 -4h4a4 4 0 0 1 4 4v5"/><path d="M16 19h6"/><path d="M19 16v6"/>'),
  // Tabler's ti-wand: Auto (#71)
  wand: _svg('<path d="M6 21l15 -15l-3 -3l-15 15l3 3"/><path d="M15 6l3 3"/><path d="M9 3a2 2 0 0 0 2 2a2 2 0 0 0 -2 2a2 2 0 0 0 -2 -2a2 2 0 0 0 2 -2"/><path d="M19 13a2 2 0 0 0 2 2a2 2 0 0 0 -2 2a2 2 0 0 0 -2 -2a2 2 0 0 0 2 -2"/>'),
  bookmark: _svg('<path d="M18 7v14l-6 -4l-6 4v-14a4 4 0 0 1 4 -4h4a4 4 0 0 1 4 4z"/>'),
  eye: _svg('<path d="M10 12a2 2 0 1 0 4 0a2 2 0 0 0 -4 0"/><path d="M21 12c-2.4 4 -5.4 6 -9 6c-3.6 0 -6.6 -2 -9 -6c2.4 -4 5.4 -6 9 -6c3.6 0 6.6 2 9 6"/>'),
  eyeOff: _svg('<path d="M10.585 10.587a2 2 0 0 0 2.829 2.828"/><path d="M16.681 16.673a8.717 8.717 0 0 1 -4.681 1.327c-3.6 0 -6.6 -2 -9 -6c1.272 -2.12 2.712 -3.678 4.32 -4.674m2.86 -1.146a9.055 9.055 0 0 1 1.82 -.18c3.6 0 6.6 2 9 6c-.666 1.11 -1.379 2.067 -2.138 2.87"/><path d="M3 3l18 18"/>'),
  // Tabler's ti-layout-grid: the stack header's View card (#808)
  view: _svg('<path d="M4 4h6v6h-6z"/><path d="M14 4h6v6h-6z"/><path d="M4 14h6v6h-6z"/><path d="M14 14h6v6h-6z"/>'),
  // Tabler outline icons (MIT), stroke 2: Develop's group buttons (#1083): info-circle, palette, crop, sun, grain, mask, eraser, adjustments-horizontal
  tabInfo: _svg('<path d="M3 12a9 9 0 1 0 18 0a9 9 0 0 0 -18 0"/><path d="M12 9h.01"/><path d="M11 12h1v4h1"/>'),
  tabColor: _svg('<path d="M12 21a9 9 0 0 1 0 -18c4.97 0 9 3.582 9 8c0 1.06 -.474 2.078 -1.318 2.828c-.844 .75 -1.989 1.172 -3.182 1.172h-2.5a2 2 0 0 0 -1 3.75a1.3 1.3 0 0 1 -1 2.25"/><path d="M7.5 10.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/><path d="M11.5 7.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/><path d="M15.5 10.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/>'),
  tabShape: _svg('<path d="M8 5v10a1 1 0 0 0 1 1h10"/><path d="M5 8h10a1 1 0 0 1 1 1v10"/>'),
  tabLight: _svg('<path d="M8 12a4 4 0 1 0 8 0a4 4 0 1 0 -8 0"/><path d="M3 12h1m8 -9v1m8 8h1m-9 8v1m-6.4 -15.4l.7 .7m12.1 -.7l-.7 .7m0 11.4l.7 .7m-12.1 -.7l-.7 .7"/>'),
  tabDetail: _svg('<path d="M3.5 9.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/><path d="M8.5 4.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/><path d="M8.5 14.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/><path d="M3.5 19.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/><path d="M13.5 9.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/><path d="M18.5 4.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/><path d="M13.5 19.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/><path d="M18.5 14.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"/>'),
  tabMasks: _svg('<path d="M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0"/><path d="M4 6a2 2 0 0 1 2 -2h12a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-12a2 2 0 0 1 -2 -2l0 -12"/>'),
  tabRemove: _svg('<path d="M19 20h-10.5l-4.21 -4.3a1 1 0 0 1 0 -1.41l10 -10a1 1 0 0 1 1.41 0l5 5a1 1 0 0 1 0 1.41l-9.2 9.3"/><path d="M18 13.3l-6.3 -6.3"/>'),
  tabArt: _svg('<path d="M7 9a5 5 0 1 0 10 0a5 5 0 1 0 -10 0"/><path d="M3 15a5 5 0 1 0 10 0a5 5 0 1 0 -10 0"/><path d="M11 15a5 5 0 1 0 10 0a5 5 0 1 0 -10 0"/>'),
  tabOther: _svg('<path d="M12 6a2 2 0 1 0 4 0a2 2 0 1 0 -4 0"/><path d="M4 6l8 0"/><path d="M16 6l4 0"/><path d="M6 12a2 2 0 1 0 4 0a2 2 0 1 0 -4 0"/><path d="M4 12l2 0"/><path d="M10 12l10 0"/><path d="M15 18a2 2 0 1 0 4 0a2 2 0 1 0 -4 0"/><path d="M4 18l11 0"/><path d="M19 18l1 0"/>'),
  // Tabler outline icons: the Import card's step buttons and its footer
  stepPhoto: _svg('<path d="M15 8h.01"/><path d="M3 6a3 3 0 0 1 3 -3h12a3 3 0 0 1 3 3v12a3 3 0 0 1 -3 3h-12a3 3 0 0 1 -3 -3v-12"/><path d="M3 16l5 -5c.928 -.893 2.072 -.893 3 0l5 5"/><path d="M14 14l1 -1c.928 -.893 2.072 -.893 3 0l3 3"/>'),
  stepOptions: _svg('<path d="M4 10a2 2 0 1 0 4 0a2 2 0 0 0 -4 0"/><path d="M6 4v4"/><path d="M6 12v8"/><path d="M10 16a2 2 0 1 0 4 0a2 2 0 0 0 -4 0"/><path d="M12 4v10"/><path d="M12 18v2"/><path d="M16 7a2 2 0 1 0 4 0a2 2 0 0 0 -4 0"/><path d="M18 4v1"/><path d="M18 9v11"/>'),
  stepCheck: _svg('<path d="M5 12l5 5l10 -10"/>'),
  arrowLeft: _svg('<path d="M5 12l14 0"/><path d="M5 12l6 6"/><path d="M5 12l6 -6"/>'),
  arrowRight: _svg('<path d="M5 12l14 0"/><path d="M13 18l6 -6"/><path d="M13 6l6 6"/>'),
  importDown: _svg('<path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2 -2v-2"/><path d="M7 11l5 5l5 -5"/><path d="M12 4l0 12"/>'),
  folder: _svg('<path d="M5 4h4l3 3h7a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-11a2 2 0 0 1 2 -2"/>'),
  closeX: _svg('<path d="M18 6l-12 12"/><path d="M6 6l12 12"/>'),
  // Tabler's ti-tool
  utilities: _svg('<path d="M7 10h3v-3l-3.5 -3.5a6 6 0 0 1 8 8l6 6a2 2 0 0 1 -3 3l-6 -6a6 6 0 0 1 -8 -8l3.5 3.5"/>'),
};

/// One header button and the card it opens. `cls` goes on the wrapper (`frame-only` hides it
/// from a folder with no photos).
function headerMenuHtml(id, label, icon, cardHtml, cls = "") {
  return `<div class="hmenu ${cls}" data-menu="${id}">
    <button type="button" class="hbtn" id="menu-${id}" aria-haspopup="true" aria-expanded="false">${HEADER_ICONS[icon]}<span>${label}</span></button>
    <div class="hcard" id="card-${id}" role="group" aria-label="${label}" hidden>${cardHtml}</div>
  </div>`;
}

/// The Filter card: a checkbox per flag, any number at once, none disabled, and under them Shortlisted (#839), which narrows the flags
/// chosen (Shortlisted + Picked = the shortlisted photos that are picked). `letters` is the filter ("pkur" = everything, "" =
/// nothing: with no box checked no photo is shown; an "s" among them is the Shortlisted box). Each row shows how many photos of the
/// whole collection have that flag (`counts` = { p, u, r, s }; kept current by `paintFilterCounts`), and the key at the right toggles
/// the row while the card is open.
function filterCardHtml(letters, counts = {}) {
  const parts = filterParts(letters);
  const on = (c) => (c === "s" ? parts.shortlisted : parts.flags.includes(c));
  const shape = ([c, name]) =>
    `<label class="hrow"><input type="checkbox" data-shape="${c}"${parts.orientation.includes(c) ? " checked" : ""}> ${name} <span class="hcount" data-shape-count="${c}">${counts.shape?.[c] ?? ""}</span></label>`;
  const unmeasured = counts.shape?.none || 0;
  const row = ([c, name, key]) =>
    `<label class="hrow"><input type="checkbox" data-flag="${c}"${on(c) ? " checked" : ""}> ${name} <span class="hcount" data-count="${c}">${counts[c] ?? ""}</span><kbd>${key}</kbd></label>`;
  return [["p", "Picked", "P"], ["k", "Kept", "K"], ["u", "Undecided", "U"], ["r", "Rejected", "X"]].map(row).join("") + `<div class="hsep"></div>` + row(["s", "Shortlisted", "S"])
    + `<div class="hsep"></div>` + [["p", "Portrait"], ["l", "Landscape"], ["o", "Other"]].map(shape).join("")
    + `<div class="hrow hnote" data-shape-note${unmeasured ? "" : " hidden"}>${unmeasuredText(unmeasured)}</div>`;
}

const unmeasuredText = (n) => (n ? `${n} not measured yet` : "");

/// Keep the Filter card's counts current: the number of photos of the whole collection with each flag, not what the filter shows.
function paintFilterCounts(counts) {
  const cards = (sel) => document.querySelectorAll(`#card-filter ${sel}, #card-filter-grid ${sel}`);
  for (const c of ["p", "l", "o"]) for (const el of cards(`.hcount[data-shape-count="${c}"]`)) el.textContent = String(counts.shape?.[c] ?? "");
  const unmeasured = counts.shape?.none || 0;
  for (const el of cards("[data-shape-note]")) {
    el.hidden = !unmeasured;
    el.textContent = unmeasuredText(unmeasured);
  }
  for (const c of ["p", "k", "u", "r", "s"]) {
    // the collection header's card, and the Grid view's own copy in its drawer header (#839)
    for (const el of document.querySelectorAll(`#card-filter .hcount[data-count="${c}"], #card-filter-grid .hcount[data-count="${c}"]`)) el.textContent = String(counts[c] ?? "");
  }
}

/// The collection's views and their labels, in the one place (#900): Stacks (the stack cards), Grid (every photo, no stacks, an even grid) and Bento
/// (every photo, no stacks, tiles of different sizes). None of them filters; the Filter card does that, in any of the three. "Grid" is the one word for
/// "just photos in a grid" (#902: the Library page's View card says it too).
const COLLECTION_VIEWS = [
  { id: "stacks", label: "Stacks" },
  { id: "grid", label: "Grid" },
  { id: "bento", label: "Bento" },
];

/// The collection header's View card (#839, #900): how the collection is shown. `view` is one of COLLECTION_VIEWS' ids. `name` is the radios'
/// group, so the card in the collection header and the copy in the Grid view's drawer header never share one. These are NOT the stack drawer's
/// View card (viewCardHtml: size and grid/winnow, data-view-size / data-view-mode), which is another card with other radios.
function collectionViewCardHtml({ view = "stacks", name = "view-collection" } = {}) {
  return COLLECTION_VIEWS.map((v) => `<label class="hrow"><input type="radio" name="${name}" data-view-collection="${v.id}"${view === v.id ? " checked" : ""}> ${v.label}</label>`).join("");
}

/// The Sort card: one radio per order. `which` says which list it sorts ("collection" or "stack").
function sortCardHtml(which, key) {
  return SORT_KEYS.map(
    ({ key: k, label }) =>
      `<label class="hrow"><input type="radio" name="sort-${which}" data-sort="${k}"${k === key ? " checked" : ""}> ${label}</label>`
  ).join("");
}

/// The View card of the stack header (#808), beside Sort: how the open stack is shown. Size (the photos' size, Small / Medium / Large) and
/// Grid or Winnow (the normal layout against winnow-view, which the W key also toggles). `size` is "s", "m" or "l"; `winnow` whether
/// winnow-view is on. A third control, Show Sharpness (a colour layer of where each photo is sharp), goes at the end of this card the day a
/// measure passes #187's bar, as one more row: there is no box that does nothing until then (#798's rule).
function viewCardHtml({ size = "s", winnow = false, modes = true } = {}) {
  const sizes = [["s", "Small"], ["m", "Medium"], ["l", "Large"]]
    .map(([k, name]) => `<label class="hrow"><input type="radio" name="view-size" data-view-size="${k}"${k === size ? " checked" : ""}> ${name}</label>`)
    .join("");
  if (!modes) return `<div class="hgroup-title">Size</div>${sizes}`; // the Grid view has no Winnow (#839)
  return `<div class="hgroup-title">Size</div>${sizes}<div class="hsep"></div>` +
    `<label class="hrow"><input type="radio" name="view-mode" data-view-mode="grid"${winnow ? "" : " checked"}> Grid</label>` +
    `<label class="hrow"><input type="radio" name="view-mode" data-view-mode="winnow"${winnow ? " checked" : ""}> Winnow <kbd>W</kbd></label>`;
}

/// The Stack card: the similarity slider, Reset to drafts, and the count of stacks by kind.
function stackCardHtml({ distance, word, total, drafts, kept }) {
  return `<label class="hrow hrow-col" title="How alike frames must look to land in the same draft stack">
      <span>Similarity <b id="similarity-label">${word}</b></span>
      <input type="range" id="similarity" min="8" max="32" step="1" value="${distance}">
    </label>
    <button type="button" class="btn hrow-btn" id="reset-groupings" title="Forget merges, splits and kept stacks — back to fresh drafts">Reset to drafts</button>
    <div class="hstatus" id="stack-status">${stackStatusText(total, drafts, kept)}</div>`;
}

/// "215 stacks: 190 drafts (automatic), 25 kept (yours)".
function stackStatusText(total, drafts, kept) {
  return `${total} ${total === 1 ? "stack" : "stacks"}: ${drafts} ${drafts === 1 ? "draft" : "drafts"} (automatic), ${kept} kept (yours)`;
}

function utilitiesCardHtml() {
  return rotateRowsHtml("collection") + `<button type="button" class="btn hrow-btn" id="export-photos">Export photos…</button><button type="button" class="btn hrow-btn" id="reveal-collection">Show in Explorer</button>` + privacyRowsHostHtml();
}

/// The Import screen's Utilities card (#675): look for camera cards again.
function importUtilitiesCardHtml() {
  return `<button type="button" class="btn hrow-btn" id="rescan-cards">Rescan cards</button>`;
}

// ------------------------------------------------------------------ placing a card (#944)
// JW: "Menus open outside the window: the Grid drawer's Sort card hangs off the left edge, because the CSS right-aligns every .hcard in .loupe-head".
// The CSS puts a card under its button (left- or right-aligned); this puts it INSIDE the window, in one place, for every header card: it
// measures the card where the CSS put it, slides it sideways to keep CARD_EDGE px from the window's edges, flips it above the button when
// it does not fit below, caps its height (it then scrolls) when it fits neither way, and caps its width at the window's. Re-run on resize.
const CARD_EDGE = 8, CARD_GAP = 6;
/// Pure: where a card of box `r` (left, right, top, bottom, width, height: as the CSS left it, no adjustment) goes in a window `vw` x `vh`,
/// under a button whose top is `anchorTop`. Returns { dx: slide in px, flip: open above the button, maxH: a height cap in px, or 0 for none }.
function cardPlacement(r, anchorTop, vw, vh) {
  let dx = 0;
  if (r.width > vw - 2 * CARD_EDGE || r.left < CARD_EDGE) dx = CARD_EDGE - r.left;
  else if (r.right > vw - CARD_EDGE) dx = vw - CARD_EDGE - r.right;
  let flip = false, maxH = 0;
  if (r.bottom > vh - CARD_EDGE) {
    const below = vh - CARD_EDGE - r.top, above = anchorTop - CARD_GAP - CARD_EDGE;
    if (above > below) { flip = true; if (r.height > above) maxH = Math.max(0, Math.floor(above)); }
    else maxH = Math.max(0, Math.floor(below));
  }
  return { dx: Math.round(dx), flip, maxH };
}
/// Put the open header card `card` inside the window (see above). Safe to call again: it starts from the CSS place each time.
function placeHeaderCard(card) {
  if (!card || card.hidden) return;
  const st = card.style;
  st.translate = ""; st.top = ""; st.bottom = ""; st.maxHeight = ""; st.overflowY = "";
  st.boxSizing = "border-box"; st.maxWidth = `${Math.max(0, innerWidth - 2 * CARD_EDGE)}px`;
  const r = card.getBoundingClientRect();
  const anchor = (card.parentElement || card).getBoundingClientRect();
  const p = cardPlacement({ left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width, height: r.height }, anchor.top, innerWidth, innerHeight);
  if (p.dx) st.translate = `${p.dx}px 0`;
  if (p.flip) { st.top = "auto"; st.bottom = `calc(100% + ${CARD_GAP}px)`; }
  if (p.maxH) { st.maxHeight = `${p.maxH}px`; st.overflowY = "auto"; }
}
window.addEventListener("resize", () => document.querySelectorAll(".hcard:not([hidden])").forEach(placeHeaderCard));

/// Pure: where a fixed popup of w x h goes in a window vw x vh. `x` is the left edge it would like; it opens at `yBelow` (the pointer's y, or the
/// anchor's bottom + a gap), or above that at `yAbove` (the pointer's y, or the anchor's top - a gap) when it does not fit below. Returns
/// { left, top, maxH } with maxH 0 for no cap: the popup stays CARD_EDGE px inside the window; when it fits on neither side it takes the
/// bigger side, capped (and scrolling).
function popupPlacement(w, h, x, yBelow, yAbove, vw, vh) {
  const left = w > vw - 2 * CARD_EDGE ? CARD_EDGE : Math.max(CARD_EDGE, Math.min(vw - CARD_EDGE - w, x));
  const below = vh - CARD_EDGE - yBelow, above = yAbove - CARD_EDGE;
  if (h <= below) return { left, top: Math.max(CARD_EDGE, yBelow), maxH: 0 };
  if (h <= above) return { left, top: Math.min(yAbove - h, vh - CARD_EDGE - h), maxH: 0 };
  if (above > below) return { left, top: CARD_EDGE, maxH: Math.max(0, Math.floor(above)) };
  return { left, top: Math.max(CARD_EDGE, yBelow), maxH: Math.max(0, Math.floor(below)) };
}
/// Put the fixed popup `el` (already in the page) inside the window, from the pointer ({ x, y }) or from a button ({ rect, align: "left" | "right" }:
/// under it, right edge to right edge for "right"). The one place the context menus, the tool row's menu, the badges' menus and the health
/// dropdown are placed (#944).
function placePopup(el, at) {
  const st = el.style;
  st.maxHeight = ""; st.overflowY = ""; st.right = "auto"; st.bottom = "auto";
  st.boxSizing = "border-box"; st.maxWidth = `${Math.max(0, innerWidth - 2 * CARD_EDGE)}px`;
  const w = el.offsetWidth, h = el.offsetHeight;
  let x, yBelow, yAbove;
  if (at.rect) {
    x = at.align === "right" ? at.rect.right - w : at.rect.left;
    yBelow = at.rect.bottom + 4; yAbove = at.rect.top - 4;
  } else { x = at.x; yBelow = yAbove = at.y; }
  const p = popupPlacement(w, h, x, yBelow, yAbove, innerWidth, innerHeight);
  st.left = `${Math.round(p.left)}px`; st.top = `${Math.round(p.top)}px`;
  if (p.maxH) { st.maxHeight = `${p.maxH}px`; st.overflowY = "auto"; }
}

// ------------------------------------------------------------------ wiring

// loose: which card the docked bar opened (its id), so a re-render of the header (a ticked box redraws it) puts the card under the docked button again
let dockedMenu = null;

/// Close every open card.
function closeHeaderMenus() {
  SL.dispatch({ type: "library.menu.set", id: null });
  document.querySelectorAll(".hmenu .hcard:not([hidden])").forEach((c) => {
    c.hidden = true;
    c.parentElement.querySelector(".hbtn")?.setAttribute("aria-expanded", "false");
  });
  returnDockedCards();
}

/// The docked collection bar (#785) opens the header's OWN cards, not copies: a card is moved under the docked button while it is open and
/// goes back to its place in the full header when it closes (`__home`). With `keepOpen` it stays open there (the full header came back
/// into view while a card was open: the state, view.library.menu, is the same).
function returnDockedCards(keepOpen = false) {
  dockedMenu = null;
  document.querySelectorAll(".dock-hmenu .hcard").forEach((card) => {
    const home = card.__home;
    if (!home || !home.isConnected) {
      card.remove();
      return;
    }
    home.appendChild(card);
    if (keepOpen && !card.hidden) home.querySelector(".hbtn")?.setAttribute("aria-expanded", "true");
  });
}

/// Put the header card `id` under a docked button `wrap` (a `.dock-hmenu`), open: the card of the full header, moved here.
function dockCard(id, wrap) {
  const card = document.getElementById(`card-${id}`);
  if (!card) return false;
  card.__home = card.__home || card.parentElement;
  wrap.appendChild(card);
  card.hidden = false;
  placeHeaderCard(card);
  wrap.querySelector(".hbtn").setAttribute("aria-expanded", "true");
  dockedMenu = id;
  return true;
}

/// Open (or close) the header card `id` under a docked button `wrap`.
function toggleDockedMenu(id, wrap) {
  const card = document.getElementById(`card-${id}`);
  if (!card) return;
  const wasOpen = !card.hidden && card.parentElement === wrap;
  closeHeaderMenus();
  if (wasOpen) return;
  if (dockCard(id, wrap)) SL.dispatch({ type: "library.menu.set", id });
}

/// Is a card open? (Esc closes it before it goes back a level.)
const headerMenuOpen = () => !!SL.getState().view.library.menu;

/// Make the buttons under `root` open their cards: one at a time, closed by a click outside.
function wireHeaderMenus(root) {
  root.querySelectorAll(".hmenu .hbtn").forEach((btn) => {
    btn.onclick = (e) => {
      e.stopPropagation();
      const card = btn.parentElement.querySelector(".hcard");
      const wasOpen = !card.hidden;
      closeHeaderMenus();
      if (!wasOpen) {
        card.hidden = false;
        paintRotateRows(card);
        placeHeaderCard(card);
        btn.setAttribute("aria-expanded", "true");
        SL.dispatch({ type: "library.menu.set", id: card.id.replace(/^card-/, "") });
      }
    };
  });
}
// Escape closes an open card and nothing else: it goes in before the handlers that go back a level.
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && headerMenuOpen()) {
    closeHeaderMenus();
    e.preventDefault();
    e.stopImmediatePropagation();
  }
  // With the Filter card open, P, U and X are its rows' keys: they toggle the row, as a click does (down to none), and flag nothing.
  if (SL.getState().view.library.menu === "filter" && !e.ctrlKey && !e.metaKey && !e.altKey) {
    const flag = { p: "p", k: "k", u: "u", x: "r", s: "s" }[String(e.key).toLowerCase()];
    const box = flag && document.querySelector(`#card-filter input[data-flag="${flag}"]`);
    if (box) {
      box.click();
      e.preventDefault();
      e.stopPropagation();
    }
  }
}, true);
document.addEventListener("click", (e) => {
  if (headerMenuOpen() && !e.target.closest(".hmenu")) closeHeaderMenus();
});
