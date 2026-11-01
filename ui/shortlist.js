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

/// The mark is a span of class `sl-mark` that CSS (index.html) draws as a small bookmark; its title is this.
const SHORTLIST_MARK_TITLE = "On the shortlist";

/// Read a folder's shortlist once (when a collection opens, or for a photo outside the open one).
function loadShortlist(dir, here) {
  return invoke("library_shortlist", { dir })
    .then((list) => {
      if (here && !here()) return;
      const map = {};
      for (const p of Array.isArray(list) ? list : []) map[p] = true;
      SL.dispatch({ type: "fact/shortlists.loaded", shortlist: map, replace: !!here });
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
