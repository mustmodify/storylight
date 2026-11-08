// Back and Forward in the Library work like a browser's (#877, JW 2026-11-08: "in library, back should work like a browser does, going back to the
// previous view. If I'm in the stack view, somehow end up back at the full collection, and click my mouse's back button, I'm expecting to be at
// the stack view.").
//
// The history itself is pure (ui/state/history.js) and lives in the store (view.history). This file RECORDS where the user is as it changes, and PUTS
// BACK a place when Back or Forward asks. Recording is from the store, not from each place that navigates: every open of a collection, stack or
// preview-view, every switch to Develop, Settings, Import or Dev, and every return to the list is a change of the same few fields, so it is seen
// here once. The layer above (a card, a menu, the mask drill-in, full view, Develop's zoom) is closed by goBack first and never reaches this.

/// The screens that are places in the history. Analysis and HDR are side trips of Develop and keep their own Back.
const NAV_SCREENS = ["home", "library", "develop", "import", "settings", "dev"];

/// Where the user is now, or null on a screen that is not a place.
function navLocationNow() {
  const v = SL.getState().view;
  if (!NAV_SCREENS.includes(v.screen)) return null;
  const loc = { screen: v.screen, path: null, stack: null, level: 1, photo: null, develop: null };
  if (v.screen === "library") {
    loc.path = openCollection ? openCollection.path : null;
    if (loc.path && v.library.stack) {
      loc.stack = v.library.stack;
      loc.level = v.library.level === 3 ? 3 : 2;
      if (loc.level === 3) loc.photo = v.library.photo;
    }
    const sc = document.getElementById("library-body");
    if (sc) loc.scroll = { grid: Math.round(sc.scrollTop), column: 0, frames: 0 };
  } else if (v.screen === "develop") {
    loc.develop = currentDevelopPath || null;
    if (currentDevelopPath && developContext && !developContext.home) {
      loc.path = developContext.collection ? developContext.collection.path : null;
      loc.stack = developContext.key || null;
      loc.level = 2;
    }
  }
  return loc;
}

/// Put what is on screen into the history: one entry per place, the same place only refreshing its photo and scroll.
function navRecord() {
  const st = SL.getState();
  if (st.view.history.moving) return;
  const loc = navLocationNow();
  if (!loc) return;
  const next = SLState.history.push(st.view.history, loc);
  if (next !== st.view.history) SL.dispatch({ type: "history.set", history: next });
}
SL.render((next, prev) => {
  const a = next.view, b = prev.view;
  if (a.screen === b.screen && a.library.stack === b.library.stack && a.library.level === b.library.level && a.library.collection === b.library.collection && a.library.photo === b.library.photo && a.develop.photo === b.develop.photo) return;
  navRecord();
});
// Where the grid is scrolled is noted when it settles, so Back lands on it.
{
  const body = document.getElementById("library-body");
  body.addEventListener("scroll", () => {
    clearTimeout(body.__navTimer); // the debounce lives on the element it belongs to
    body.__navTimer = setTimeout(navRecord, 300);
  }, { passive: true });
}

/// Can this place still be shown? A stack or photo that is gone is dealt with on arrival (it falls back to the grid), and a collection is checked
/// when it is asked for; what is known here is only that a Develop entry needs its photo.
const navAlive = (loc) => !(loc.screen === "develop" && !loc.develop);

/// Show a place again. Resolves when it is on screen (or as near as what still exists allows), with the history's cursor settled on what really showed.
async function navGo(loc) {
  try {
    if (loc.screen === "home") {
      await showHome();
    } else if (loc.screen === "settings" || loc.screen === "import" || loc.screen === "dev") {
      showView(loc.screen);
    } else if (!loc.path) {
      if (loc.screen === "develop" && loc.develop) {
        await loadDevelopPhoto(loc.develop);
        showView("develop");
      } else {
        showView("library");
        await renderLibraryRoot();
      }
    } else {
      if (!openCollection || openCollection.path !== loc.path) {
        const c = await invoke("library_describe", { path: loc.path });
        if (!c || !c.path || !c.present) throw new Error("the collection is gone");
        if (await collectionIsShut(c.path)) throw new Error("the collection is locked");
        showView("library");
        await enterCollection(c);
      } else if (!onScreen("library")) {
        await showLibrary();
      }
      await navRestoreStack(loc);
      if (loc.screen === "develop" && loc.develop) {
        const g = groupings.find((x) => x.key === loc.stack) || null;
        await openInDevelop(loc.develop, g);
      } else if (loc.scroll && loc.level === 1) {
        const sc = document.getElementById("library-body");
        if (sc) sc.scrollTop = loc.scroll.grid;
      }
    }
  } catch (e) {
    slog(`back/forward: that place could not be shown again (${e}); showing the collections list`, "warn");
    try { showView("library"); await renderLibraryRoot(); } catch (_) { /* nothing more to try */ }
  } finally {
    const h = SL.getState().view.history;
    const now = navLocationNow();
    SL.dispatch({ type: "history.set", history: { list: (now ? SLState.history.settle(h, now) : h).list, at: h.at, moving: false } });
  }
}

/// Inside the open collection: the stack and level the place names, found the way a restart finds them (the photo first, then the key), or the grid.
async function navRestoreStack(loc) {
  const toGrid = () => {
    if (previewViewIsOpen()) previewViewClose(true);
    if (stackOpen()) closeLoupe();
  };
  if (!loc.stack) return toGrid();
  if (loc.stack === SLState.SHORTLIST_KEY) {
    if (!shortlistViewOpen()) openShortlistView();
    return;
  }
  const plan = SLState.restore.plan({ path: loc.path, stack: loc.stack, level: loc.level, photo: loc.photo }, SL.getState().data);
  if (!plan.stack) return toGrid();
  const open = stackOpen() && openGrouping === plan.stack;
  if (!open) {
    if (previewViewIsOpen()) previewViewClose(true);
    applyRestorePlan(plan);
  } else if (plan.level === 3 && !previewViewIsOpen()) {
    const g = groupings.find((x) => x.key === plan.stack);
    if (g && plan.photo) previewViewOpen(plan.photo, g);
  } else if (plan.level === 2 && previewViewIsOpen()) {
    previewViewClose();
  }
}

/// Back (-1) or Forward (+1) one place. False when there is no such place, so the caller keeps its own way (one level out).
function navStep(dir) {
  if (!navLocationNow()) return false;
  if (SL.getState().view.history.moving) return true; // one is on its way
  navRecord(); // what is on screen is the cursor's place before it moves
  const h = SL.getState().view.history;
  const r = dir < 0 ? SLState.history.back(h, navAlive) : SLState.history.forward(h, navAlive);
  if (!r) return false;
  SL.dispatch({ type: "history.set", history: { list: r.history.list, at: r.history.at, moving: true } });
  navGo(r.loc);
  return true;
}

/// Forward: the mouse's Forward button and Alt+Right.
function goForward() {
  if (closeTopOverlay()) return;
  navStep(1);
}
