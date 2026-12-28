// Back and Forward like a browser's (#877): the Library keeps a history of locations (ui/state/history.js, pure), and Back and Forward walk it.
//
// What is a navigation is read from the store, not from the many places that navigate: whenever the screen, the open collection, the open
// stack, the level or the previewed photo changes, the location the user is at is pushed. Going Back or Forward is a navigation that
// pushes nothing (`going`); it puts the location back through the same functions the user would use (enter the collection, open the stack,
// open the preview), and what is gone is skipped.
//
// goBack() (library.js) first closes whatever is on top (a card, a menu, a mask's settings, the full view, a Develop zoom: closeOnTop), then
// walks the history, and with no history to walk it goes one level out (goOut), so it never does nothing. Esc is not Back: it keeps its
// own job (close the top thing, close the stack) and does not come here.

/// The history and whether a step is in progress. Function-held: the history is a list of where the user has been, not view or data.
function navState() {
  return (navState.v ||= { h: SLState.history.empty(), going: 0, pending: null });
}

/// Where the user is, as a location (see history.js). null when no screen is showing.
function navLocation(view) {
  const screen = view.screen;
  if (!screen) return null;
  const lib = view.library;
  if (screen === "library") {
    const loc = { screen, set: lib.set || "library", coll: openCollection ? openCollection.path : null, stack: null, level: 1, photo: null, view: "stacks" };
    if (loc.coll && lib.stack) {
      loc.stack = lib.stack;
      loc.level = lib.level;
      if (lib.stack === SLState.GRID_KEY) loc.view = lib.view === "bento" ? "bento" : "grid";
      if (lib.level === 3) loc.photo = lib.photo;
    }
    return loc;
  }
  if (screen === "develop") {
    const c = typeof developContext === "object" && developContext ? developContext : null;
    return { screen, coll: c && c.collection ? c.collection.path : null, stack: c ? c.key || null : null, photo: view.develop.photo || null, view: c ? c.gridView : undefined };
  }
  return { screen };
}

/// Push where the user is now, unless a Back or Forward is putting a location back.
function navObserve() {
  const nav = navState();
  nav.pending = null;
  if (nav.going) return;
  const loc = navLocation(SL.getState().view);
  if (loc) nav.h = SLState.history.push(nav.h, loc);
}

SL.render((next, prev) => {
  if (next.view.screen === prev.view.screen && next.view.library === prev.view.library && next.view.develop.photo === prev.view.develop.photo) return;
  const nav = navState();
  // the very first change: where the user was before it is the first place
  if (!nav.h.entries.length && prev.view.screen && prev.view.screen !== "library") {
    const first = navLocation(prev.view);
    if (first) nav.h = SLState.history.push(nav.h, first);
  }
  if (nav.going) return;
  // A switch of stacks, a collection opening, passes through places the user never stopped at (the drawer closes and opens again within a
  // moment): a location is the latest one, and it becomes a place when the next change comes after the screen had been still for a moment (no
  // timer: a pending one is committed by the next change, or by a Back or Forward from it).
  const loc = navLocation(next.view);
  if (!loc) return;
  const now = performance.now();
  if (nav.pending && now - nav.pending.at >= NAV_SETTLE_MS) nav.h = SLState.history.push(nav.h, nav.pending.loc);
  nav.pending = { loc, at: now };
});

/// The scroll of what is showing, when it is a grid or a list: what Back finds when it returns here.
function navScroll() {
  return onScreen("library") && !stackOpen() ? views.library.scrollTop : null;
}

/// Is this location still somewhere to go? A collection that is not in the listing, a stack the open collection no longer has, a screen that
/// cannot be reopened (the HDR merge) are not.
function navCanRestore(loc) {
  if (loc.screen === "hdr") return false;
  if (loc.screen === "develop") return !!(loc.coll && loc.photo);
  if (loc.screen !== "library") return true;
  if (!loc.coll) return true;
  if (openCollection && samePath(openCollection.path, loc.coll)) {
    if (loc.stack && loc.stack !== SLState.GRID_KEY && !groupings.some((g) => g.key === loc.stack)) return false;
    return true;
  }
  if (Array.isArray(collections) && collections.length) return collections.some((c) => samePath(c.path, loc.coll));
  return true;
}

const NAV_SETTLE_MS = 250; // how long the screen is still before where the user is counts as a place
const NAV_STEP_MS = 5000; // the longest a Back or Forward waits for its place to come back
const navTick = () => new Promise((r) => setTimeout(r, 0));

/// Wait (a second and a half at most) until `done()`.
async function navUntil(done) {
  for (let i = 0; i < 50 && !done(); i++) await new Promise((r) => setTimeout(r, 30));
}

/// Put a location back; true when the user is there. Goes through the functions the user's own navigation uses.
async function navGoto(loc) {
  if (loc.screen === "home") { await showHome(); return true; }
  if (loc.screen !== "library" && loc.screen !== "develop") {
    if (onScreen("hdr")) hdrClose();
    if (tabs[loc.screen] && tabs[loc.screen].onclick) tabs[loc.screen].onclick();
    else showView(loc.screen);
    return true;
  }
  // leave the screen that is not the Library: Develop through its own way back (it knows its stack and its edit to save)
  if (onScreen("hdr")) hdrClose();
  if (onScreen("develop")) {
    if (loc.screen === "develop") return true; // already in Develop (the photo it shows is its own business)
    await libraryTabBackToDrawer();
    await navTick();
  } else if (!onScreen("library")) {
    showView("library");
  }
  if (!onScreen("library")) return false;
  // the collections list
  if (!loc.coll) {
    if (stackOpen()) closeLoupe();
    if (loc.set && loc.set !== currentCollectionSet()) SL.dispatch({ type: "library.collectionSet.set", set: loc.set });
    if (openCollection || loc.set !== currentCollectionSet() || !$("library-root-head")) {
      await renderLibraryRoot();
    }
    await navTick();
    if (loc.scroll != null) views.library.scrollTop = loc.scroll;
    return true;
  }
  // the collection
  if (!openCollection || !samePath(openCollection.path, loc.coll)) {
    const c = await invoke("library_describe", { path: loc.coll });
    if (!c || !c.path || !c.present) return false;
    if (await collectionIsShut(c.path)) return false; // a Locked collection is not opened by Back
    await enterCollection(c);
    if (!openCollection || !samePath(openCollection.path, c.path)) return false;
  }
  gridViewPending = null; // the place says which view: the one this collection is remembered in does not open over it (#1180)
  if (!loc.stack) {
    if (stackOpen()) closeLoupeByUser();
    await navTick();
    if (loc.scroll != null) views.library.scrollTop = loc.scroll;
    return true;
  }
  if (loc.stack === SLState.GRID_KEY) {
    await navGridPlace(loc);
    if (loc.screen === "develop") await navDevelop(loc, gridViewOpen() ? openLoupeG : null);
    return true;
  }
  let plan = SLState.restore.plan({ path: loc.coll, stack: loc.stack, level: loc.level, photo: loc.photo }, SL.getState().data);
  if (!plan.stack) {
    // the store's stacks do not hold it (not read into it yet): the screen's own list does
    const g = groupings.find((x) => x.key === loc.stack);
    if (!g || !g.frames.length) return false;
    const frame = g.frames.find((f) => loc.photo && pathKey(f.path) === pathKey(loc.photo));
    plan = { stack: g.key, level: loc.level === 3 && frame ? 3 : 2, photo: (frame || g.frames[0]).path, winnow: null };
  }
  if (stackOpen() && openGrouping === plan.stack) {
    // the stack is open: only its level differs
    const g = groupings.find((x) => x.key === plan.stack);
    if (plan.level === 3 && g && !previewViewIsOpen()) previewViewOpen(plan.photo, g);
    else if (plan.level === 2 && previewViewIsOpen()) previewViewClose();
  } else {
    applyRestorePlan(plan);
  }
  // opening another stack in the open drawer is a fade out and a fade in: wait for it, so what is observed afterwards is where the user is
  await navUntil(() => stackOpen() && openGrouping === plan.stack && !switchTarget);
  if (loc.screen === "develop") await navDevelop(loc, groupings.find((x) => x.key === plan.stack));
  return true;
}

/// Put back a place in the Grid or the Bento view: which of the two, and the photo if one was open. A photo that has gone leaves the view.
async function navGridPlace(loc) {
  await navUntil(() => groupings.length > 0); // a collection just entered may still be reading its stacks
  const want = loc.view === "bento" ? "bento" : "grid";
  if (collectionViewNow() !== want) setCollectionView(want);
  await navUntil(() => gridViewOpen() && !switchTarget);
  if (loc.screen !== "library" || !gridViewOpen() || !openLoupeG) return; // on the way to Develop the preview stays as it is
  const f = loc.level === 3 ? openLoupeG.frames.find((x) => pathKey(x.path) === pathKey(loc.photo)) : null;
  if (f) {
    focusFile = f.filename;
    previewViewOpen(f.path, openLoupeG);
  } else if (previewViewIsOpen()) previewViewClose();
}

/// The last part of putting a Develop place back: into Develop from the drawer just restored.
async function navDevelop(loc, g) {
  if (g && loc.photo && onScreen("library")) await openInDevelop(loc.photo, g);
}

/// Put back the place `r` found; where that changes nothing on screen, the one beyond it, so a press is never spent on nothing (#1180).
/// false when a place could not be put back.
async function navWalk(dir, r, ok) {
  const H = SLState.history;
  const before = navLocation(SL.getState().view);
  for (;;) {
    const nav = navState();
    nav.h = r.h;
    if (!(await navGoto(r.loc))) return false;
    const now = navLocation(SL.getState().view);
    const moved = !H.same(before, now);
    // a photo that has gone: the entry becomes the view it was in, so what is ahead stays
    if (moved && r.loc.level === 3 && now && now.level !== 3 && now.coll === r.loc.coll && now.stack === r.loc.stack) nav.h = H.replace(nav.h, now);
    if (moved) return true;
    r = dir < 0 ? H.back(r.h, ok) : H.forward(r.h, ok);
    if (!r) {
      if (dir < 0) goOut(); // nothing further back would change anything: one level out, so Back never does nothing
      return true;
    }
  }
}

/// One step through the history (-1 Back, 1 Forward). false when there is nowhere to go (or a step is already being made), so the caller can fall back.
function navStep(dir) {
  const nav = navState();
  if (nav.going) return true; // one step at a time: a second press while the first is putting its place back is that press, not a skipped place
  if (nav.pending) { // the place the user has just reached counts before they go back from it
    nav.h = SLState.history.push(nav.h, nav.pending.loc);
    nav.pending = null;
  }
  const H = SLState.history;
  const here = H.setScroll(nav.h, navScroll());
  const r = dir < 0 ? H.back(here, navCanRestore) : H.forward(here, navCanRestore);
  if (!r) return false;
  nav.going++;
  // a place that takes more than a few seconds to come back (a collection that never answers) does not hold Back and Forward for ever
  const giveUp = new Promise((res) => setTimeout(() => res(false), NAV_STEP_MS));
  Promise.race([navWalk(dir, r, navCanRestore), giveUp])
    .then((ok) => {
      if (ok) return;
      nav.h = here; // that place could not be put back: the history stays where it was
      slog(`${dir < 0 ? "back" : "forward"}: ${r.loc.screen} ${r.loc.coll || ""} could not be put back`, "warn");
      if (dir < 0) goOut();
    })
    .catch((e) => {
      nav.h = here;
      slog(`${dir < 0 ? "back" : "forward"} failed: ${e}`, "error");
    })
    .finally(() => {
      nav.going--;
      navObserve();
    });
  return true;
}

/// Back: the previous place, as a browser's Back is. true when there was one.
function navBack() { return navStep(-1); }
/// Forward: the place Back came from.
function navForward() { return navStep(1); }

/// The Forward button (the mouse's, Alt+Right).
function goForward() {
  if (closeTopOverlay()) return;
  navForward();
}

// Alt+Left is Back and Alt+Right is Forward, as in a browser, wherever the focus is except a text field.
window.addEventListener("keydown", (e) => {
  if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
  if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
  if (e.target && e.target.matches && e.target.matches("input, textarea, select, [contenteditable]")) return;
  e.preventDefault();
  e.stopImmediatePropagation(); // an arrow with Alt is not a step to the next photo
  if (e.key === "ArrowLeft") goBack();
  else goForward();
}, true);
