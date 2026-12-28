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
/// `dir` is a collection's folder, or `{ photo }`: the folder of that photo (the backend finds it).
function loadShortlist(dir, here) {
  return invoke("library_shortlist", typeof dir === "string" ? { dir } : dir)
    .then((list) => {
      if (here && !here()) return;
      const map = {};
      for (const p of Array.isArray(list) ? list : []) map[p] = true;
      SL.dispatch({ type: "fact/shortlists.loaded", shortlist: map, replace: !!here });
      if (here && typeof dir === "string") shortlistReadFor(dir); // a collection left in the Grid view opens in it now, if the stacks are in too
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
  return unitCount(groupings.flatMap((g) => g.frames || []).filter((f) => shortlistedOf(f.path)));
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

// ------------------------------------------------------------------ the Grid and Bento views (#839 slice 2, reshaped by #900)
// The collection can be shown as Stacks (the stack cards), as a Grid or as a Bento: the stack drawer opened wide on a SYNTHETIC stack that holds EVERY
// photo's own frame object, in the collection's Sort order, flat and with no stack tiles. The Filter narrows what the drawer shows (a Shortlisted box
// among its letters); no view filters by itself: the shortlist is a Filter, not a view (#900). A Grid lays the photos out as even cells, a Bento as tiles of
// different sizes (ui/bento.js). It is a view of the drawer, not a second grid: flags, labels, scores, the selection, the preview (a
// double click) with the photos as its rail, next and previous all work as they do in a stack. The synthetic stack is DERIVED from the store
// (SLState.gridStack) and is never put among data.stacks or into data.stackOf, so nothing that reads those (reconcile, merges, restore) can see it; what a
// stack does that makes no sense for it (rename, Dissolve, Auto fix of "the stack", Winnow, Ctrl+Left/Right to the next stack, dragging photos to
// another stack, "New stack from these") is absent or inert while it is open. `view.library.view` says which view the collection is in ("grid" or
// "bento" exactly while the synthetic stack is open).

const GRID_KEY = SLState.GRID_KEY;
/// Is the Grid or Bento view the open one?
const gridViewOpen = () => SL.getState().view.library.stack === GRID_KEY;
const isGridStack = (g) => !!g && g.key === GRID_KEY;
/// Which of the two ("grid" or "bento"); "stacks" while neither is open.
const collectionViewNow = () => (gridViewOpen() ? (SL.getState().view.library.view === "bento" ? "bento" : "grid") : "stacks");

// The choice is remembered per collection, in the browser's storage (a per-viewer convenience, like the drawer's size): path key -> "grid" | "bento".
const COLLECTION_VIEW_STORE = "collectionView";
function rememberedCollectionView(path) {
  try {
    const v = JSON.parse(localStorage.getItem(COLLECTION_VIEW_STORE) || "{}")[pathKey(path)];
    return v === "grid" || v === "bento" ? v : "stacks"; // (a stored "shortlist" from before #900 is Stacks again)
  } catch (e) {
    return "stacks";
  }
}
function rememberCollectionView(path, view) {
  try {
    let m = {};
    try { m = JSON.parse(localStorage.getItem(COLLECTION_VIEW_STORE) || "{}") || {}; } catch (e) { m = {}; }
    if (view === "grid" || view === "bento") m[pathKey(path)] = view;
    else delete m[pathKey(path)];
    localStorage.setItem(COLLECTION_VIEW_STORE, JSON.stringify(m));
  } catch (e) {}
}

// loose: the collection whose remembered view is waiting for its stacks to arrive: { key, view }, or null
let gridViewPending = null;
/// A collection was entered: if it was left in the Grid or the Bento, that view is opened once the stacks are in (see tryRememberedView).
function armRememberedView(c) {
  const view = rememberedCollectionView(c.path);
  gridViewPending = view === "stacks" ? null : { key: pathKey(c.path), view };
}
/// The shortlist of the collection at `dir` has been read (nothing waits for it any more: the views no longer depend on it).
function shortlistReadFor(dir) {}
/// Open the remembered view when the collection's stacks are in.
function tryRememberedView() {
  const p = gridViewPending;
  if (!p || !openCollection || pathKey(openCollection.path) !== p.key) return;
  if (!onScreen("library") || openGrouping || !groupings.length) return; // the stacks are not in yet (or the user has opened one)
  gridViewPending = null;
  openGridView(p.view);
}
SL.render((next, prev) => {
  if (!gridViewPending || (next.data.open === prev.data.open && next.data.photos === prev.data.photos)) return;
  tryRememberedView();
});

/// Open the Grid or the Bento view: the drawer on the synthetic stack, wide, with no stack column.
function openGridView(view = "grid") {
  if (!openCollection || gridViewOpen()) return;
  const st = SL.getState();
  const g = SLState.gridStack(st.view, st.data);
  if (!g.frames.length) {
    showKeyHint("There are no photos to show yet");
    paintCollectionViewCard();
    return;
  }
  rememberCollectionView(openCollection.path, view);
  // An open stack is closed first: a switch of contents finishes later, and left the view a Grid with the photo showing (#1177).
  if (view === "bento" && openGrouping) {
    if (previewViewIsOpen()) previewViewClose();
    closeLoupe();
  }
  expandStack(g, null, undefined, view);
}

/// The user leaves the Grid or Bento view (Esc, the close button, the collection link, or Stacks in the View card): back to the stacks, remembered.
function leaveGridView() {
  if (openCollection) rememberCollectionView(openCollection.path, "stacks");
  closeLoupe();
}
/// closeLoupe for a close the user asked for: the Grid view's close is a choice of Stacks (remembered); a stack's is as it was.
function closeLoupeByUser() {
  if (gridViewOpen()) leaveGridView();
  else closeLoupe();
}

/// The View card's choice, from the collection header or from the Grid view's own header.
function setCollectionView(view) {
  if (view === "grid" || view === "bento") {
    if (!gridViewOpen()) return openGridView(view);
    if (openCollection) rememberCollectionView(openCollection.path, view);
    SL.dispatch({ type: "library.view.set", view });
    applyBodyClasses();
    setWindowTitle(openCollection.name, collectionViewLabel());
    scheduleDrawerLayout();
    return paintCollectionViewCard();
  }
  if (gridViewOpen()) return leaveGridView();
  if (openCollection) rememberCollectionView(openCollection.path, "stacks");
  paintCollectionViewCard();
}

/// "Grid" or "Bento": what the window's title and the log call the view.
function collectionViewLabel() {
  return COLLECTION_VIEWS.find((v) => v.id === collectionViewNow()).label;
}

/// Bento's and Grid's header is the collection's name (#1181).
function renameGridTitle() {
  const h = document.querySelector(".stack-loupe .loupe-collname");
  if (h && openCollection && !h.querySelector("input")) h.textContent = openCollection.name;
}

/// The View cards say which view is on.
function paintCollectionViewCard() {
  const view = collectionViewNow();
  document.querySelectorAll("[data-view-collection]").forEach((r) => {
    r.checked = r.dataset.viewCollection === view;
  });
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

/// The Grid and Bento views follow the store: a photo that arrives in the collection appears in them, one that leaves (or that the Filter now hides) goes (the
/// cursor and the selection move on to a neighbour, the preview with them), and when the last one goes the view goes back to the stacks. The drawer's order
/// is settled afresh only when the SET of photos changed, so a flag does not move a photo under the user's hand.
function syncGridDrawer() {
  if (!gridViewOpen() || !onScreen("library")) return;
  const loupe = document.querySelector(".stack-loupe:not(.leaving)");
  const g = openLoupeG;
  if (!loupe || !g) return;
  if (!g.frames.length) {
    if (fullViewIsOpen()) fullViewClose(false);
    leaveGridView();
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
  if (next.view.library.stack !== GRID_KEY) return;
  if (next.data.open !== prev.data.open) syncGridDrawer(); // a scan or a regroup landed under the open view
});
