// ===================================================================== stack loupe
// Clicking a stack opens it: the other stacks recede and this stack's frames fly
// out into a grid that takes over the collection area. Only the frames that land
// on-screen animate; the rest fade in as you scroll. Esc / Back / the collection
// crumb returns. The loupe lives inside #view-library; a hop to Develop and back
// re-renders the collection, which closes it, so backToGrouping opens the stack again.

/// Say where the user is, for the work queue (#45 Phase B): the collection, the
/// open stack's frames (measured first), and the frames of the stacks on screen
/// (measured next, in tile order). Everything of a collection the user has left
/// waits behind this one. Send and forget; the next message supersedes this one.
/// `screen: "library"` with no `current` asks the decode list for nothing, as the
/// grid always has. Only publishes; it never touches the page.
function publishLibraryAttention() {
  // Develop says its own position; a stale "library" message must not replace it.
  if (typeof views !== "undefined" && views.library && !onScreen("library")) return;
  const paths = (frames) => (frames || []).map((f) => f.path).filter(Boolean);
  const open = paths(openStackFrames);
  const visible = groupings.filter((g) => visibleKeys.has(g.key)).flatMap((g) => paths(g.frames));
  const collection = openCollection ? openCollection.path : null;
  // Where the user has rested in the open drawer: the decoder gets that frame and
  // its neighbours ready, so Edit is not a cold open (#355). The work queue reads
  // the same message and only needs the lists, which it still carries.
  const focus = stackFocusSettled && loupeFrames.some((f) => f.filename === stackFocusSettled) ? stackFocusSettled : null;
  const at = focus ? loupeFrames.findIndex((f) => f.filename === focus) : -1;
  const window3 = at < 0 ? [] : paths(loupeFrames.slice(Math.max(0, at - 1), at + 2));
  const current = at < 0 ? null : loupeFrames[at].path;
  const key = JSON.stringify([collection, open, visible, current, window3]);
  if (key === lastOpenStack) return; // nothing new to say
  lastOpenStack = key;
  if (current) {
    Bus.publish("attention/set", { screen: "stack", current, sequence: window3, index: window3.indexOf(current), collection, open, visible });
  } else {
    Bus.publish("attention/set", { screen: "library", current: null, sequence: [], index: null, collection, open, visible });
  }
}
// loose: the last attention message sent, to skip a repeat
let lastOpenStack = "";

/// The frame the user has rested on in the open drawer, once they have paused on it
/// (STACK_FOCUS_PAUSE_MS): arrowing through a stack decodes nothing on the way.
const STACK_FOCUS_PAUSE_MS = 400;
// loose: a timer or a request token: bookkeeping for one async job, not state
let stackFocusSettled = null;
// loose: a timer or a request token: bookkeeping for one async job, not state
let stackFocusTimer = null;
function noteStackFocus() {
  clearTimeout(stackFocusTimer);
  stackFocusSettled = null;
  stackFocusTimer = setTimeout(() => {
    stackFocusTimer = null;
    stackFocusSettled = focusFile;
    publishLibraryAttention();
  }, STACK_FOCUS_PAUSE_MS);
}
// (openStackFrames, the open stack's frames in the order shown, is displayedStack().frames)

/// The open stack changed (opened, closed, or the collection left): say so at once.
function publishOpenStack() {
  if (!openStackFrames.length) {
    clearTimeout(stackFocusTimer);
    stackFocusTimer = null;
    stackFocusSettled = null;
  }
  publishLibraryAttention();
}

// The stacks on screen: an observer over the grid's tiles keeps their keys, and
// one message per quiet 150 ms says which frames they hold. It only observes and
// publishes: no repaint, no reflow.
const ATTENTION_DEBOUNCE_MS = 150;
// loose: a framework handle (observer, directive, animation frame): not state
let visibleObserver = null;
// loose: a timer or a request token: bookkeeping for one async job, not state
let attentionTimer = null;
// loose: which cards the IntersectionObserver says are on screen
const visibleKeys = new Set();

function observeVisibleStacks() {
  if (visibleObserver) visibleObserver.disconnect();
  visibleObserver = null;
  visibleKeys.clear();
  if (typeof IntersectionObserver === "undefined") return;
  visibleObserver = new IntersectionObserver((entries) => {
    for (const e of entries) {
      const k = e.target.dataset.key;
      if (!k) continue;
      if (e.isIntersecting) visibleKeys.add(k);
      else visibleKeys.delete(k);
    }
    scheduleAttention();
  });
  document.querySelectorAll("#library-body .grouping").forEach((el) => visibleObserver.observe(el));
}

function scheduleAttention() {
  clearTimeout(attentionTimer);
  attentionTimer = setTimeout(publishLibraryAttention, ATTENTION_DEBOUNCE_MS);
}

/// The body's classes that say what is open, written HERE and nowhere else, from the store (view-state step VS5): loupe-open (a stack is
/// open: level 2 or 3), preview-view-open (level 3), fullview-open (full-view is open), winnow-view (Winnow is on) and, for the stack column's
/// geometry (measured, so held by stackCol), stack-col and sc-one-wide. Called where the store changed in a handler that lays out at once
/// (the layout code that follows reads the result), and by a store renderer after every change.
function applyBodyClasses() {
  const v = SL.getState().view.library;
  const cl = document.body.classList;
  cl.toggle("loupe-open", v.level >= 2 && !!v.stack);
  cl.toggle("grid-view", v.stack === SLState.GRID_KEY); // (not the const of ui/shortlist.js: this runs while library.js loads) the Grid view (#839): the drawer is the page, there is no stack column
  cl.toggle("bento-view", v.stack === SLState.GRID_KEY && v.view === "bento"); // the Bento layout of the Grid view (#900)
  cl.toggle("preview-view-open", v.level === 3);
  // the photo pane is on screen (#1159): the frame column's drag handle, fixed on the body, shows only then, not over Settings, Develop or Home
  // with the photo still open behind them
  cl.toggle("pv-onscreen", v.level === 3 && SL.getState().view.screen === "library" && !(v.winnow && v.winnow.on));
  // the stack's head button is ✕ (close the stack) and, in preview-view, » (close the photo; the stack stays), #881
  for (const b of document.querySelectorAll('.stack-loupe [data-act="back"]')) b.title = v.level === 3 ? "Expand: close the photo (Esc)" : "Close the stack (Esc)";
  cl.toggle("fullview-open", !!v.full);
  cl.toggle("winnow-view", !!(v.winnow && v.winnow.on) && SL.getState().view.screen === "library"); // only while the library is the screen: Develop, Settings, Home... keep their header (#846); Winnow stays on underneath and returns on Back
  cl.toggle("stack-col", !!stackCol);
  cl.toggle("sc-one-wide", !!(stackCol && stackCol.oneWide));
  cl.toggle("sc-tiny", !!(stackCol && stackCol.tiny)); // the cards are too small for a badge (#835)
}
SL.render((next, prev) => {
  if (next.view.library === prev.view.library && next.view.screen === prev.view.screen) return;
  applyBodyClasses();
});

function removeLoupe(keepColumn) {
  previewViewClose(true);
  // Winnow cannot outlive its drawer: left on with no drawer, winnow-view hides the library and the screen is blank (#846); a switch still fading out must not open the old collection's stack (#849)
  if (!keepColumn) { winnowRelease(); switchSeq++; }
  document.querySelectorAll(".stack-loupe").forEach((l) => l.remove());
  markOpenStack(null);
  openGrouping = null;
  // the stack column goes, unless another stack is about to be put in the drawer
  if (!keepColumn) leaveStackColumn();
  applyBodyClasses();
  focusFile = null;
  publishOpenStack();
}

/// Mark the card of the open stack (outline and full brightness; the rest are dimmed by `body.loupe-open`), or clear
/// the mark. A card is found by its key, so the mark holds when the grid is drawn again.
function markOpenStack(key) {
  document.querySelectorAll(".grouping.open-stack").forEach((el) => el.classList.remove("open-stack"));
  let style = document.getElementById("open-stack-style");
  if (!key) {
    if (style) style.remove();
    return;
  }
  if (!style) {
    style = document.createElement("style");
    style.id = "open-stack-style";
    document.head.appendChild(style);
  }
  const k = CSS.escape(key);
  style.textContent = `body.loupe-open .grouping[data-key="${k}"] { opacity: 1; } .grouping[data-key="${k}"] .stack { outline: 2px solid var(--accent); outline-offset: 4px; border-radius: 4px; }`;
  const el = document.querySelector(`.grouping[data-key="${k}"]`);
  if (el) el.classList.add("open-stack");
}

/// How long the stack cards take to shrink into the stack column, and the drawer to slide in (#705, was #668's slide).
const SC_SLIDE_MS = 250;
const prefersReducedMotion = () => !!(window.matchMedia && window.matchMedia("(prefers-reduced-motion)").matches);

/// The stack column (#705): opening a stack shrinks every stack card to half its width and half its height and
/// stacks them one or two wide down the far left; the drawer takes the rest. These are the column's numbers.
const SC_GAP_X = 18;
const SC_GAP_Y = 26;
const SC_PAD = 16;
/// Room for the column's own scrollbar (a thin one), so the cards keep their padding beside it.
const SC_SBAR = 10;
/// Two cards wide when that column is at most this much of the Library view's width, else one (a first guess; JW judges it).
const SC_MAX_FRAC = 0.22;
/// A stack card in the column narrower than this is too small for a count badge over its photo, or for its name (#835, JW: "if they were going
/// to be that size, the 'flagged' bits should be gone"): the badge shrinks to a small corner dot of its colour and the name goes. The column's
/// cards are half a level-1 card (at least about 117 px by `level1CardWidth`), so this is for a window or a Size setting that makes them smaller.
const SC_TINY = 64;
/// The smallest a stack card in the column is ever sized to: a measure that came back 0 or negative (a hidden view) is clamped to this, never written (#844).
const SC_MIN_CARD = 24;
/// The collection grid's own numbers (.groupings in ui/index.html): the gap, the smallest card, the wrap's padding.
const SC_L1_GAP = 36;
const SC_L1_MIN = 235;
const SC_L1_WRAP_PAD = 52;

/// The width of a stack card at level 1 on a Library view `viewW` wide: what `.groupings` makes of its content width.
function level1CardWidth(viewW) {
  const content = Math.min(viewW >= 1440 ? 1480 : 1100, viewW) - SC_L1_WRAP_PAD;
  const min = Math.max(SC_L1_MIN, (content - 4 * SC_L1_GAP) / 5 - 1);
  const n = Math.max(1, Math.floor((content + SC_L1_GAP) / (min + SC_L1_GAP)));
  return (content - (n - 1) * SC_L1_GAP) / n;
}

/// The column for cards `l1w` wide at level 1 on a view `viewW` wide: how many cards across, one card's width, the
/// column's width.
function stackColumnPlan(viewW, l1w) {
  const card = Math.max(SC_MIN_CARD, l1w / 2); // never zero or negative: a 0 measure (a hidden view, a tile not laid out) must not size the column (#844)
  const wide = (n) => n * card + (n - 1) * SC_GAP_X + 2 * SC_PAD + SC_SBAR;
  const n = wide(2) <= viewW * SC_MAX_FRAC ? 2 : 1;
  return { n, card, w: wide(n) };
}

/// Where the stack column and the drawer start: the top of the Library view at levels 2 and 3 (no crumbs there, #729),
/// otherwise just under the crumbs.
function stackColumnTop() {
  if (!!stackCol) return Math.max(0, Math.round(views.library.getBoundingClientRect().top));
  const crumbs = document.getElementById("library-crumbs");
  const r = crumbs && crumbs.getBoundingClientRect();
  return r ? Math.max(0, Math.round(r.bottom + 8)) : 0;
}

/// While the stacks are a column: { l1, sb, viewScroll } (a card's width at level 1, the view's scrollbar, where the
/// view was scrolled); null at level 1.
// loose: the stack column's measured geometry: layout, not view
let stackCol = null;

function setStackColumnVars(l1) {
  // The library view is hidden (another screen is up) or the card measured 0: the numbers below are clamped, never 0 or negative, but they are not
  // a real measure: say so, and mark the column stale so that showing the library measures it again (#844)
  if (!(views.library.offsetWidth > 0) || !(l1 > 0)) {
    if (stackCol && !stackCol.stale) slog(`stack column: measured ${views.library.offsetWidth} px for the view and ${Math.round(l1)} px for a card; sized at the minimum and re-measured when the library shows`, "warn");
    if (stackCol) stackCol.stale = true;
  }
  const plan = stackColumnPlan(views.library.offsetWidth, l1);
  const st = document.body.style;
  st.setProperty("--sc-n", String(plan.n));
  if (stackCol) stackCol.oneWide = plan.n === 1; // the cards are stacked: a drop beside one is above or below (#750); asked of this, not of the class
  if (stackCol) stackCol.tiny = plan.card < SC_TINY;
  applyBodyClasses();
  st.setProperty("--sc-card", `${plan.card}px`);
  st.setProperty("--sc-w", `${plan.w}px`);
  st.setProperty("--sc-pad", `${SC_PAD}px`);
  st.setProperty("--sc-gap-x", `${SC_GAP_X}px`);
  st.setProperty("--sc-gap-y", `${SC_GAP_Y}px`);
  st.setProperty("--sc-top", `${stackColumnTop()}px`);
  return plan;
}

/// The cards near the viewport and where they are, for the slide.
function cardRects() {
  const near = (r) => r.bottom > -window.innerHeight && r.top < 2 * window.innerHeight;
  const first = new Map();
  for (const card of document.querySelectorAll("#library-body .grouping")) {
    const r = card.getBoundingClientRect();
    if (near(r)) first.set(card, r);
  }
  return first;
}

/// Play each element in `first` from the box it had to the box it has now: a translate and a scale (FLIP). Reduced
/// motion plays nothing. Returns the animations started.
function flipFrom(first, ms = SC_SLIDE_MS) {
  const played = [];
  if (prefersReducedMotion()) return played;
  for (const [el, a] of first) {
    const b = el.getBoundingClientRect();
    if (!(b.width > 0) || !(b.height > 0)) continue;
    const dx = a.left - b.left;
    const dy = a.top - b.top;
    const sx = a.width / b.width;
    const sy = a.height / b.height;
    if (Math.abs(dx) < 1 && Math.abs(dy) < 1 && Math.abs(sx - 1) < 0.01 && Math.abs(sy - 1) < 0.01) continue;
    played.push(el.animate(
      [{ transformOrigin: "0 0", transform: `translate(${dx}px, ${dy}px) scale(${sx}, ${sy})` }, { transformOrigin: "0 0", transform: "none" }],
      { duration: ms, easing: "ease-out" }
    ));
  }
  return played;
}

// How long a photo that left the flag filter takes to shrink away, and the others to slide into its place.
const FLAG_SLIDE_MS = 200;
/// A tile that left the filter, shrinking to nothing where it was: `node` is a clone of its figure (it has no data-file or data-key, so nothing
/// looks it up), put in the body at `rect`, and removed when it has finished. Nothing renderer-owned is touched.
function shrinkAway(rect, node) {
  if (prefersReducedMotion()) return;
  node.removeAttribute("data-file");
  node.removeAttribute("data-path");
  node.removeAttribute("data-key");
  node.classList.add("flag-shrink");
  Object.assign(node.style, { position: "fixed", left: `${rect.left}px`, top: `${rect.top}px`, width: `${rect.width}px`, height: `${rect.height}px`, margin: "0", pointerEvents: "none", zIndex: "var(--z-drag)", transformOrigin: "50% 50%" });
  document.body.appendChild(node);
  const a = node.animate([{ transform: "scale(1)", opacity: 1 }, { transform: "scale(0)", opacity: 0 }], { duration: FLAG_SLIDE_MS, easing: "ease-out", fill: "forwards" });
  a.onfinish = () => node.remove();
  setTimeout(() => node.remove(), FLAG_SLIDE_MS + 100);
}

/// The drawer's frames and where they are, for the move between the drawer and the frame column.
function frameRects(loupe) {
  const m = new Map();
  for (const fig of loupe.querySelectorAll(".frame-grid figure")) {
    if (fig.classList.contains("filtered-out") || fig.classList.contains("winnow-off")) continue;
    m.set(fig, fig.getBoundingClientRect());
  }
  return m;
}
function flipFrames(loupe, first) {
  const near = new Map();
  for (const [fig, r] of first) if (r.bottom > -40 && r.top < window.innerHeight + 120) near.set(fig, r);
  flipFrom(near);
  // frames that were out of sight and now are in view fade in instead of popping
  const scroll = loupe.querySelector(".loupe-scroll");
  if (!scroll || prefersReducedMotion()) return;
  const box = scroll.getBoundingClientRect();
  for (const fig of loupe.querySelectorAll(".frame-grid figure")) {
    if (near.has(fig) || fig.classList.contains("filtered-out") || fig.classList.contains("winnow-off")) continue;
    const r = fig.getBoundingClientRect();
    if (r.bottom > box.top && r.top < box.bottom) fig.animate([{ opacity: 0 }, { opacity: 1 }], { duration: SC_SLIDE_MS, easing: "ease-out" });
  }
}

/// Level 1 to 2: every stack card shrinks and slides into the column at the left, together with the drawer sliding in.
function enterStackColumn() {
  if (stackCol) return [];
  const body = document.getElementById("library-body");
  const view = views.library;
  if (!body) return [];
  const stackTile = body.querySelector(".grouping .stack");
  const sb = view.offsetWidth - view.clientWidth;
  // the LAYOUT width (offsetWidth), never the painted rect: Back re-renders the grid and its FLIP scales every card to about half for the first frames, and a
  // rect measured then halved the column on each Develop -> Back (120 -> 60 -> 30 -> 15 px: slivers, and the frameColumnPlan hang of #842) (#844)
  const measured = stackTile ? stackTile.offsetWidth : 0;
  const l1 = measured > 0 ? measured : level1CardWidth(view.offsetWidth - sb); // a tile not laid out (0 wide) falls back to what the grid would give
  const first = cardRects();
  stackCol = { l1, sb, viewScroll: view.scrollTop };
  applyBodyClasses();
  view.scrollTop = 0; // the crumbs come back into view: the column starts under them
  setStackColumnVars(l1);
  scrollColumnToOpenStack(true);
  return flipFrom(first);
}

/// The Grid view's counterpart of enterStackColumn (#839): the column's geometry (its variables, which the preview's frame column and the picture's
/// place are measured from) is set, but the stack cards are not shown (body.grid-view hides them), so there is nothing to slide.
function enterGridColumn() {
  if (stackCol) return;
  const view = views.library;
  const sb = view.offsetWidth - view.clientWidth;
  const l1 = level1CardWidth(view.offsetWidth - sb);
  stackCol = { l1, sb, viewScroll: view.scrollTop };
  applyBodyClasses();
  view.scrollTop = 0;
  setStackColumnVars(l1);
}

/// Level 2 to 1: the cards grow back into the grid and the collection is where it was scrolled to.
function leaveStackColumn() {
  if (!stackCol) return;
  const colBody = document.getElementById("library-body");
  if (colBody && openCollection) SL.dispatch({ type: "library.columnScroll.set", path: openCollection.path, top: colBody.scrollTop }); // where the column was left, for the next open (#879)
  const first = cardRects();
  const { viewScroll } = stackCol;
  stackCol = null;
  applyBodyClasses();
  const st = document.body.style;
  for (const k of ["--sc-n", "--sc-card", "--sc-w", "--sc-pad", "--sc-gap-x", "--sc-gap-y", "--sc-top"]) st.removeProperty(k);
  views.library.scrollTop = viewScroll;
  flipFrom(first);
}

/// The stack column keeps its LAST position (#879, JW 2026-11-08: "keep the ... 'last used' position unless we drill into a stack that wouldn't be on
/// screen"). A column that opens (`restore`) starts where this collection's column was left; then, on every open and every switch, it scrolls ONLY
/// when the open stack's card is not wholly in view, and only as far as the nearest edge shows it whole with a margin of a third of a card. It never
/// centres, and a card already on screen never moves the column.
function scrollColumnToOpenStack(restore = false) {
  const body = document.getElementById("library-body");
  if (!body || !stackCol) return;
  if (restore && openCollection) {
    const last = SL.getState().view.library.columnScroll[pathKey(openCollection.path)];
    if (last != null) body.scrollTop = last;
  }
  const card = openGrouping && body.querySelector(`.grouping[data-key="${CSS.escape(openGrouping)}"]`);
  if (!card) return;
  const top = card.offsetParent === body ? card.offsetTop : card.offsetTop - body.offsetTop, bottom = top + card.offsetHeight; // layout positions (not rects: a card may be mid-slide)
  const margin = Math.round(card.offsetHeight / 3);
  const shown = body.clientHeight;
  if (top < body.scrollTop) body.scrollTop = Math.max(0, top - margin);
  else if (bottom > body.scrollTop + shown) body.scrollTop = Math.max(0, bottom + margin - shown);
}

window.addEventListener("resize", () => {
  if (!stackCol) return;
  const view = views.library;
  // Behind Develop (or any other screen) the library view is display:none and measures 0 wide: a stack column sized from that is a negative
  // card width (--sc-card -26px, --sc-w 16px), which draws the preview view's rail as slivers and is still there when Back shows the view (#844).
  // So it only marks the column stale here; showView measures it once when the library shows (remeasureStackColumnIfStale).
  if (!(view.offsetWidth > 0)) {
    if (!stackCol.stale) slog("stack column: a window resize while the library is hidden: the column is measured again when it shows", "info");
    stackCol.stale = true;
    return;
  }
  setStackColumnVars(level1CardWidth(view.offsetWidth - stackCol.sb));
  placePreviewView();
});

/// Showing the library (showView) measures the stack column once if a resize came while it was hidden, or if it was last sized from a 0 measure (#844).
function remeasureStackColumnIfStale() {
  const view = views.library;
  if (!stackCol || !stackCol.stale || !(view.offsetWidth > 0)) return;
  stackCol.stale = false;
  stackCol.sb = view.offsetWidth - view.clientWidth;
  setStackColumnVars(level1CardWidth(view.offsetWidth - stackCol.sb));
  placePreviewView();
  if (stackOpen()) layoutDrawer();
}

function closeLoupe() {
  const l = document.querySelector(".stack-loupe");
  if (l) {
    // the drawer leaves where it is (the columns have gone when it has finished sliding out)
    const r = l.getBoundingClientRect();
    l.style.left = `${Math.round(r.left)}px`;
    l.style.width = `${Math.round(r.width)}px`;
    l.style.right = "auto";
  }
  previewViewClose(true);
  winnowRelease(); // the held previews go with the drawer (ui/winnow.js)
  if (openCollection && onScreen("library")) setWindowTitle(openCollection.name);
  clearFrameSelection();
  markOpenStack(null);
  switchSeq++; // a switch still fading out does not open anything after this
  switchTarget = null;
  openGrouping = null;
  applyBodyClasses();
  focusFile = null;
  publishOpenStack();
  leaveStackColumn(); // the cards grow back as the drawer leaves
  // Restore the two-level crumb.
  if (openCollection) {
    $("library-crumbs").innerHTML =
      `<button class="crumb" id="crumb-catalog">Library</button><span>›</span><span>${esc(openCollection.name)}</span>`;
    $("crumb-catalog").onclick = () => renderLibraryRoot();
  }
  if (l) {
    l.classList.add("leaving");
    l.addEventListener("transitionend", () => l.remove(), { once: true });
    setTimeout(() => l.remove(), 400); // fallback if the transition never fires
  }
  // Grouping moved on while the loupe was open (a scan finished or streamed
  // new partials): bring the grid underneath up to date now.
  if (pendingRegroup) {
    pendingRegroup = false;
    takeMergedHold();
    renderCollectionLive();
  }
}

