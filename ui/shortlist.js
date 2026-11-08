// The collection shortlist (#839). The key S puts the photos P and X act on on their collection's shortlist, or takes them off: when every
// target is on it already S removes them, else it adds them (the bus has no "toggle", so the request says `on`). The shortlist is its
// own thing: independent of stacks and flags, kept by the catalog (`photo.shortlist.set`, undoable like a flag, never in a sidecar), and
// read into the store as `data.photos[key].shortlisted` beside the flag, label and score. It shows as a small bookmark on the photo's
// tile (the drawer's line under the photo, a single card's top right corner, the preview-view's info line and full-view's bar).

/// pathKey -> true (no entry: not on the shortlist).
const shortlistMap = SL.shortlistProxy; // data.photos[key].shortlisted in the store; this is the old object as a view over it

const shortlistedOf = (path) => !!shortlistMap[pathKey(path)];

/// Does the mark show on the tiles of this view ("stacks" or, one day, "shortlist")? The ONE place that decides: JW is not sure the
/// shortlist and the stacks should mix (board 2468), so dropping the mark from the Stacks view is changing this line.
function shortlistMarkShown(view) {
  return true;
}

/// The mark is a span of class `shortlist-mark` that CSS (index.html) draws as a small bookmark; its title is this.
const SHORTLIST_MARK_TITLE = "On the shortlist";

/// Read a folder's shortlist once (when a collection opens, or for a photo outside the open one).
function loadShortlist(dir, here) {
  return invoke("library_shortlist", { dir })
    .then((list) => {
      if (here && !here()) return;
      const map = {};
      for (const p of Array.isArray(list) ? list : []) map[p] = true;
      SL.dispatch({ type: "fact/shortlists.loaded", shortlist: map, replace: !!here });
      if (here) shortlistReadFor(dir); // a collection left in the Shortlist view opens in it now, if the stacks are in too
    })
    .catch(() => {});
}

/// What S does to these photos: take them off when they are all on, else put them on.
function shortlistToggled(paths) {
  return !(paths.length && paths.every((p) => shortlistedOf(p)));
}

function shortlistSnapshot(paths) {
  return new Map(paths.map((p) => [pathKey(p), shortlistMap[pathKey(p)]]));
}

/// Put these photos on the shortlist (or take them off, with on = false): painted at once, sent as one request, put back if it fails.
function shortlistSet(paths, on, what = "shortlist set") {
  if (!paths.length) return;
  const was = shortlistSnapshot(paths);
  for (const p of paths) {
    if (on) shortlistMap[pathKey(p)] = true;
    else delete shortlistMap[pathKey(p)];
  }
  slog(`shortlist ${on ? "add" : "remove"}: ${paths.length} photo${paths.length === 1 ? "" : "s"}`);
  Bus.request("photo.shortlist.set", { paths, on, actor: "user" }).catch((e) => {
    for (const [k, v] of was) {
      if (!!shortlistMap[k] !== on) continue; // a later press owns it now
      if (v === undefined) delete shortlistMap[k];
      else shortlistMap[k] = v;
    }
    slog(`${what} failed, shortlist put back: ${e}`, "error");
  });
}

/// The right-click item for these photos, by the same rule as S.
/// The grid menu's row for several single photos counts them: "Add 3 photos to shortlist" (one photo: the plain label, #873).
function gridShortlistMenuLabel(paths) {
  const label = shortlistMenuLabel(paths);
  return paths.length > 1 ? label.replace(" to shortlist", ` ${paths.length} photos to shortlist`).replace(" from shortlist", ` ${paths.length} photos from shortlist`) : label;
}

function shortlistMenuLabel(paths) {
  return shortlistToggled(paths) ? "Add to shortlist" : "Remove from shortlist";
}

/// S in the drawer, winnow or preview-view: the frame selection, else the focused frame (the targets of P and X, and of the colour labels).
function applyShortlist() {
  const paths = drawerLabelPaths();
  shortlistSet(paths, shortlistToggled(paths), "shortlist set");
}

/// S on the collection grid: every frame of the selected stacks and singles (a stack is all its frames).
function applyGridShortlist() {
  const paths = gridLabelPaths();
  shortlistSet(paths, shortlistToggled(paths), "grid shortlist set");
}

/// How many photos of the open collection are on the shortlist (the header's "15 on the shortlist").
function shortlistCount() {
  let n = 0;
  for (const g of groupings) for (const f of g.frames || []) if (shortlistedOf(f.path)) n++;
  return n;
}

// Every change, whoever made it (this screen, Claude, an undo, a redo), arrives as one photo.shortlist.changed fact { path, on }.
if (window.Bus) window.Bus.on("photo.shortlist.changed", (p) => {
  if (!p || !p.path) return;
  if (p.on) shortlistMap[pathKey(p.path)] = true;
  else delete shortlistMap[pathKey(p.path)];
});

// Develop: the key acts on the photo that is open.
window.addEventListener("keydown", (e) => {
  if (!onScreen("develop") || !currentDevelopPath) return;
  if (e.target.matches("input, textarea") || e.ctrlKey || e.metaKey || e.altKey) return;
  if (keyAction(e) !== "shortlist") return;
  e.preventDefault();
  shortlistSet([currentDevelopPath], shortlistToggled([currentDevelopPath]), "shortlist set in Develop");
});

// ------------------------------------------------------------------ the Shortlist view (slice 2)
// The collection can be shown as Stacks (today's grid) or as the Shortlist: the stack drawer opened wide on a SYNTHETIC stack that holds the shortlisted
// photos' own frame objects, in the collection's Sort order, flat and with no stack tiles. It is a view of the drawer, not a second grid: flags, labels,
// scores, the selection, the preview (a double click) with the shortlist as its rail, next and previous all work as they do in a stack. The synthetic
// stack is DERIVED from the store (SLState.shortlistStack) and is never put among data.stacks or into data.stackOf, so nothing that reads those (reconcile,
// merges, restore) can see it; what a stack does that makes no sense for it (rename, Dissolve, Auto fix of "the stack", Winnow, Ctrl+Left/Right to the
// next stack, dragging photos to another stack, "New stack from these") is absent or inert while it is open. `view.library.view` says which view the
// collection is in ("shortlist" exactly while the synthetic stack is open).

const SHORTLIST_KEY = SLState.SHORTLIST_KEY;
/// Is the Shortlist view the open one?
const shortlistViewOpen = () => SL.getState().view.library.stack === SHORTLIST_KEY;
const isShortlistStack = (g) => !!g && g.key === SHORTLIST_KEY;

// The choice is remembered per collection, in the browser's storage (a per-viewer convenience, like the drawer's size): path key -> "shortlist".
const COLLECTION_VIEW_STORE = "collectionView";
function rememberedCollectionView(path) {
  try {
    const m = JSON.parse(localStorage.getItem(COLLECTION_VIEW_STORE) || "{}");
    return m[pathKey(path)] === "shortlist" ? "shortlist" : "stacks";
  } catch (e) {
    return "stacks";
  }
}
function rememberCollectionView(path, view) {
  try {
    let m = {};
    try { m = JSON.parse(localStorage.getItem(COLLECTION_VIEW_STORE) || "{}") || {}; } catch (e) { m = {}; }
    if (view === "shortlist") m[pathKey(path)] = "shortlist";
    else delete m[pathKey(path)];
    localStorage.setItem(COLLECTION_VIEW_STORE, JSON.stringify(m));
  } catch (e) {}
}

// loose: the collection whose remembered view is waiting for its shortlist and stacks to arrive: { key, loaded }, or null
let shortlistViewPending = null;
/// A collection was entered: if it was left in the Shortlist view, that view is opened once the shortlist and the stacks are in (see tryRememberedView).
function armRememberedView(c) {
  shortlistViewPending = rememberedCollectionView(c.path) === "shortlist" ? { key: pathKey(c.path), loaded: false } : null;
}
/// The shortlist of the collection at `dir` has been read.
function shortlistReadFor(dir) {
  if (shortlistViewPending && openCollection && pathKey(dir) === shortlistViewPending.key) {
    shortlistViewPending.loaded = true;
    tryRememberedView();
  }
}
/// Open the Shortlist view if the collection was left in it and there is something on the shortlist; a collection with an empty shortlist stays on Stacks.
function tryRememberedView() {
  const p = shortlistViewPending;
  if (!p || !p.loaded || !openCollection || pathKey(openCollection.path) !== p.key) return;
  if (!onScreen("library") || openGrouping || !groupings.length) return; // the stacks are not in yet (or the user has opened one)
  shortlistViewPending = null;
  if (shortlistCount() > 0) openShortlistView();
}
SL.render((next, prev) => {
  if (!shortlistViewPending || (next.data.open === prev.data.open && next.data.photos === prev.data.photos)) return;
  tryRememberedView();
});

/// Open the Shortlist view: the drawer on the synthetic stack, wide, with no stack column.
function openShortlistView() {
  if (!openCollection || shortlistViewOpen()) return;
  const st = SL.getState();
  const g = SLState.shortlistStack(st.view, st.data);
  if (!g.frames.length) {
    showKeyHint("Nothing is on the shortlist yet (S puts a photo on it)");
    paintCollectionViewCard();
    return;
  }
  rememberCollectionView(openCollection.path, "shortlist");
  expandStack(g, null);
}

/// The user leaves the Shortlist view (Esc, the close button, the collection link, or Stacks in the View card): back to the stacks, remembered.
function leaveShortlistView() {
  if (openCollection) rememberCollectionView(openCollection.path, "stacks");
  closeLoupe();
}
/// closeLoupe for a close the user asked for: the Shortlist view's close is a choice of Stacks (remembered); a stack's is as it was.
function closeLoupeByUser() {
  if (shortlistViewOpen()) leaveShortlistView();
  else closeLoupe();
}

/// The View card's choice, from the collection header or from the Shortlist view's own header.
function setCollectionView(view) {
  if (view === "shortlist") return openShortlistView();
  if (shortlistViewOpen()) return leaveShortlistView();
  if (openCollection) rememberCollectionView(openCollection.path, "stacks");
  paintCollectionViewCard();
}

/// The View cards say which view is on and how many photos are on the shortlist (Shortlist is disabled with none).
function paintCollectionViewCard() {
  const n = openCollection ? shortlistCount() : 0;
  const view = shortlistViewOpen() ? "shortlist" : "stacks";
  document.querySelectorAll("[data-view-collection]").forEach((r) => {
    const sl = r.dataset.viewCollection === "shortlist";
    r.checked = r.dataset.viewCollection === view;
    if (sl) r.disabled = n === 0 && view !== "shortlist";
  });
  document.querySelectorAll('[data-count="view-shortlist"]').forEach((el) => (el.textContent = n ? String(n) : "0 on the shortlist"));
}
document.addEventListener("change", (e) => {
  const r = e.target && e.target.closest && e.target.closest("[data-view-collection]");
  if (!r) return;
  closeHeaderMenus();
  setCollectionView(r.dataset.viewCollection);
});
SL.render((next, prev) => {
  if (next.view.library.view !== prev.view.library.view || next.view.library.collection !== prev.view.library.collection) paintCollectionViewCard();
});

/// The Shortlist view follows the store: a photo put on the shortlist appears in it, one taken off leaves it (the cursor and the selection move on to a
/// neighbour, the preview with them), and when the last one goes the view goes back to the stacks. The drawer's order is settled afresh only when the
/// SET of photos changed, so a flag does not move a photo under the user's hand.
function syncShortlistDrawer() {
  if (!shortlistViewOpen() || !onScreen("library")) return;
  const loupe = document.querySelector(".stack-loupe:not(.leaving)");
  const g = openLoupeG;
  if (!loupe || !g) return;
  if (!g.frames.length) {
    if (fullViewIsOpen()) fullViewClose(false);
    leaveShortlistView();
    return;
  }
  const have = SL.getState().view.library.drawerOrder; // the photos as the drawer was last settled, the one that left included
  const want = drawerFrames(g.frames).map((f) => f.filename);
  const same = have.length === want.length && want.every((n) => have.includes(n));
  const lost = !!focusFile && !want.includes(focusFile);
  if (same && !lost) return;
  if (lost) {
    // the photo the cursor was on left the list: the next one in the order shown, else the one before
    const at = have.indexOf(focusFile);
    focusFile = want.find((n) => have.indexOf(n) > at) || want.filter((n) => have.indexOf(n) < at).pop() || want[0] || null;
  }
  frameSelection = new Set([...frameSelection].filter((n) => want.includes(n)));
  if (frameAnchor && !want.includes(frameAnchor)) frameAnchor = null;
  reorderOpenDrawer();
  if (focusFile) noteStackFocus();
  if (lost) previewViewFollow();
  applyFlagFilter();
}
SL.render((next, prev) => {
  if (next.view.library.stack !== SHORTLIST_KEY) return;
  if (next.data.open !== prev.data.open) syncShortlistDrawer(); // a scan or a regroup landed under the open view
});
