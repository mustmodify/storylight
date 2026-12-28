// --- opening an image, with a way back to its grouping -----------------
// Where Develop was opened from, so there is a back-link and prev/next through
// the stack without returning to the grid each time.
// (developContext is view.develop.context in the store: ui/state/page.js. Change its fields with patchDevelopContext, never by assignment.)

/// Edit: put the rendered picture on the viewport (open_preview), THEN open Develop. The user may have moved on while that was asked (Esc, the
/// drawer closed, Home, or Edit on another photo): then Develop is not opened (#851). `still` says whether what the Edit came from is still up.
async function editInDevelop(path, g, flags, still) {
  const mine = ++editInDevelop.seq;
  const key = openGrouping;
  const screen = SL.getState().view.screen;
  await invoke("open_preview", { path }).catch(() => {});
  if (mine !== editInDevelop.seq || SL.getState().view.screen !== screen || openGrouping !== key || (still && !still())) return;
  openInDevelop(path, g, flags);
}
editInDevelop.seq = 0;

async function openInDevelop(path, grouping, { fromFullView = false, fromPreviewView = false, fromFullViewPreview = false, fromFullViewCollection = false, name = "" } = {}) {
  slog(`develop open: ${path}`);
  Bus.send("recent.photo.add", { path });
  if (grouping) {
    // where the user is leaving from, so Back returns to exactly that (#850): a drawer of this stack (and its preview-view) or the grid, and the drawer's sort
    const drawer = openGrouping === grouping.key && stackOpen();
    fromPreviewView = fromPreviewView || (drawer && previewViewIsOpen());
    developContext = {
      stackSort: sortKeys.stack,
      gridView: grouping.key === GRID_KEY ? collectionViewNow() : undefined, // Grid or Bento: the one to come back to (#1180)
      fromGrid: !drawer && !fromFullView && !fromPreviewView,
      collection: openCollection,
      key: grouping.key,
      title: grouping.name || timeRange(grouping.start, grouping.end),
      frames: grouping.frames,
      index: Math.max(0, grouping.frames.findIndex((f) => f.path === path)),
      fromFullView, // Back returns to full-view on the photo being developed (#605)
      fromFullViewCollection, // ...and that full-view was a single's, over the collection's photos (#928)
      fromFullViewPreview, // ...and that full-view came from preview-view, which Back from it returns to (#743)
      fromPreviewView, // ...or to preview-view (#612)
    };
  } else {
    // A photo opened on its own gets its own one-frame context: its title, Info
    // card, arrows, wanted-list decodes, Esc target and Analysis photo all refer to it
    // (#212).
    developContext = {
      collection: null,
      key: null,
      title: "This photo",
      frames: [{ path, filename: name || Places.leaf(path) }], // the name the caller was told (a Welcome tile's), else the page's own row for the photo, else its key whole
      index: 0,
      home: true, // it came from Home, so Esc and Back go back there
    };
  }
  showView("develop");
  renderDevelopNav();
  await loadDevelopPhoto(path);
}

/// Put `path` into Develop: the one sequence both opening a photo and stepping
/// to the next run (CODE-REVIEW-FINDINGS #34). It was pasted into both, and
/// the copies drifted — the deleted `#filename` write was removed from one and
/// survived in the other, throwing on every arrow-step for nine days. The
/// caller has already set `developContext` and drawn the nav; this owns
/// everything from banking the old photo's edits to reporting the position the
/// backend's decodes follow.
async function loadDevelopPhoto(path) {
  viewportReopenOwed = false; // this open puts a picture on the new viewport
  // Anything read of the photo we are leaving is about to be out of date: its
  // pending edit is sent below, and a read that lands before that save does would
  // be kept (or already is) with the old edit.
  if (currentDevelopPath) dropPeek(currentDevelopPath);
  flushDevelopSave(); // bank pending edits of the photo we're leaving
  currentDevelopPath = path;
  developEditLoaded = false; // nothing is saved for `path` until its edit is applied
  developPictureReady = false;
  touchedBeforePicture = false;
  pendingDevelopEdit = null;
  resetDevelop(); // also resets zoom: every photo starts on a full easel
  loadFlagFor(path);
  // The stored edit is a cheap read: put it on the sliders as soon as it is known,
  // without waiting for the decode (#251). If it never answers, the open reply
  // still carries the edit, as it always did.
  const t0 = performance.now();
  // A save of this very photo still on its way (arrowed away and back): the store
  // would answer with the edit from before it. Skip the early read; the open
  // reply carries the edit, as it did before the early read existed.
  (writePending(path) ? Promise.reject(new Error("a save of this photo is in flight")) : peekEdit(path))
    .then((edit) => {
      if (path === currentDevelopPath && !developEditLoaded) {
        applyPeekedEdit(edit);
        // The timings JW's "progressive" question needs: when the sliders were
        // live, against when the picture was (the next line, at the reply).
        slog(`open ${path}: edit on the sliders after ${(performance.now() - t0).toFixed(0)} ms`);
      }
    })
    .catch(() => {});
  statsEl.textContent = "Decoding…";
  // An open is about a second. Past this, say it is still going rather than
  // look stuck; the app gives up at a minute (render.rs REPLY_GIVE_UP).
  const slow = setTimeout(() => {
    if (path === currentDevelopPath && statsEl.textContent === "Decoding…") statsEl.textContent = "Still opening…";
  }, OPEN_SLOW_MS);
  try {
    publishDevelopPosition(path); // before the open: the open decodes the position's current photo
    let res = await invoke("open_image", { path });
    if (path !== currentDevelopPath) return; // user moved on while this was decoding
    // The backend read this photo's edit (and drew it) possibly before a save of
    // it, sent as we arrowed away and back, had been written (#505). Wait for the
    // write, read the edit again, and render it over that picture.
    if (writePending(path)) {
      await writesSettled(path);
      if (path !== currentDevelopPath) return;
      // Bounded like the wait: a read that never answers must not hold the open.
      const fresh = await Promise.race([
        Bus.request("develop.edit.get", { path }).then((r) => r.edit).catch(() => undefined),
        new Promise((r) => setTimeout(() => r(undefined), WRITE_SETTLE_MS)),
      ]);
      if (path !== currentDevelopPath) return;
      if (fresh !== undefined) {
        if (!developEditLoaded) applyPeekedEdit(fresh);
        else if (!touchedBeforePicture) applyDevelop(fresh);
        res = { ...res, edit: fresh };
        touchedBeforePicture = true; // the picture was drawn from the old edit
      }
    }
    noteProfile(res);
    applyOpenReply(res);
    slog(`open ${path}: picture ready after ${(performance.now() - t0).toFixed(0)} ms`);
    // (The filename is in the Info card and the window title — renderDevelopNav.)
    statsEl.textContent =
      `Image: ${res.width}×${res.height} (half-res preview)\nDecode: ${res.decode_ms.toFixed(0)} ms` +
      (res.notice ? `\n${res.notice}` : "");
    refreshHistogram("open");
    prefetchNeighbors(); // their stored edits, so stepping finds the sliders ready (#251)
  } catch (e) {
    // Overtaken by a newer open: that one owns the screen and the stats line,
    // even when it is this same photo (A, B, A; a profile switch mid-open).
    if (e === OPEN_SUPERSEDED) return;
    if (path === currentDevelopPath) {
      pendingDevelopEdit = null; // this open is over; nothing will apply it
      // A camera we can't develop yet speaks for itself: the engine's sentence, with the camera named (#1087).
      statsEl.textContent = String(e).startsWith(CANT_DEVELOP) ? String(e) : `Open failed: ${e}`;
    }
  } finally {
    clearTimeout(slow);
  }
}

const OPEN_SLOW_MS = 10000;

/// How the engine's refusal of a raw it cannot demosaic begins (pipeline check_supported_sensor): JW's sentence.
const CANT_DEVELOP = "Storylight can't develop this camera's raw files yet";

/// What `open_image` rejects with when a newer open overtook it (SUPERSEDED
/// in main.rs). Not a failure; callers drop it silently.
const OPEN_SUPERSEDED = "superseded";

/// Say where Develop is: the open photo, its stack and where it sits in it. The
/// backend lists the photos around it, decodes them within a memory budget, and
/// stops the decodes of the ones the position has left behind
/// (docs/design/wanted-list-decodes.md). Send and forget; the next position
/// supersedes this one.
function publishDevelopPosition(path) {
  const frames = developContext ? developContext.frames : [];
  const index = frames.findIndex((f) => f.path === path);
  Bus.publish("attention/set", {
    screen: "develop",
    current: path,
    sequence: index < 0 ? [path] : frames.map((f) => f.path),
    index: Math.max(0, index),
  });
}

/// A view changed (showView in main.js): tell the backend when that is Develop
/// being entered or left. Entering says the Develop position again; leaving says
/// the position is no longer Develop, which keeps only the photo Develop was on
/// ("home": nothing to decode ahead of) and frees the rest.
function publishAttention(view, wasDevelop) {
  if (view === "develop") {
    const frame = developContext && developContext.frames[developContext.index];
    if (frame && !wasDevelop) publishDevelopPosition(frame.path);
  } else if (wasDevelop) {
    Bus.publish("attention/set", { screen: "home", current: currentDevelopPath, sequence: [], index: null });
  }
}

function renderDevelopNav() {
  const el = $("develop-nav");
  if (!el) return;
  if (!developContext) {
    el.innerHTML = "";
    renderInfoCard(null); // no open photo — the card hides rather than going stale
    return;
  }
  // Nothing about the open photo lives in the header any more.
  //
  // JW's contract for the top nav (2026-08-23): it is **three things —
  // branding, the major sections, and status**. A breadcrumb naming the current
  // collection / stack / file is none of them, and neither is a frame stepper;
  // they are about the photo, so they belong beside the photo. Both moved into
  // the Info card in the right panel. Esc and the mouse Back button still leave
  // Develop, and the card's Collection and Stack links do what the old ← and
  // crumb buttons did.
  //
  // This is also what makes the header's width fixed and knowable: three names
  // that could not ellipsize were forcing it to ~1100 px at the 900 px minimum
  // window, which is what pushed the slider panel off the right edge.
  el.innerHTML = "";
  // The label names the photo the viewport is SHOWING, not the one a held key has asked for (#508): `shown` is set only while
  // a held key is previewing, and null otherwise (the label then follows the position, as it always did).
  const index = developShownIndex();
  renderInfoCard({ ...developContext, index });

  // The window title carries the identity instead: filename first (the taskbar
  // truncates from the right), then the position, then the collection.
  const { collection, frames } = developContext;
  const fname = (frames[index] && frames[index].filename || Places.leaf(frames[index].path)) || "";
  setWindowTitle(collection && collection.name, frames.length > 1 ? `${fname} (${index + 1} of ${frames.length})` : fname);
}

/// Leave Develop for the stack you came from (the ← button, the Stack crumb, and
/// the mouse Back button all land here).
function backToGrouping() {
  if (!developContext) return;
  if (developContext.home) { showHome(); return; }
  openCollection = developContext.collection;
  openGrouping = developContext.key;
  showLibrary();
  // showLibrary re-rendered the grid, which closes any drawer (and cleared
  // openGrouping). Open the stack again: the one that holds the frame being left,
  // found by membership because a scan may have changed its key meanwhile (#312).
  const cur = developContext.frames[developContext.index];
  if (developContext.key === GRID_KEY) {
    // it was the Grid view's: open that view again (it is derived, so there is no real stack to find), on the photo being left (#839)
    openGridView(developContext.gridView);
    const here = loupeFrames.find((f) => cur && f.path === cur.path);
    const sg = gridViewOpen() ? openLoupeG : null;
    if (!here || !sg) return;
    focusFile = here.filename;
    frameSelection = new Set([focusFile]);
    frameAnchor = focusFile;
    const sp = document.querySelector(".stack-loupe .frame-panel");
    if (sp) paintFrameSelection(sp);
    if (developContext.fromFullView) {
      if (developContext.fromFullViewPreview) previewViewOpen(cur.path, sg);
      fullViewOpen(cur.path, sg, { fromPreview: !!developContext.fromFullViewPreview });
    } else if (developContext.fromPreviewView) previewViewOpen(cur.path, sg);
    return;
  }
  const g = cur && groupings.find((x) => x.frames.some((f) => f.path === cur.path));
  if (!g) return;
  if (developContext.fromFullViewCollection) { // full-view over the collection's photos (#928): back to it, with no drawer
    fullViewOpen(cur.path, g, { collection: true });
    return;
  }
  if (developContext.fromGrid) { // it was opened from the grid (a single photo's card): Back is the grid, the card in view, not a one-photo drawer (#850)
    document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"]`)?.scrollIntoView({ block: "nearest" });
    return;
  }
  expandStack(g, document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"] .stack`), { sort: developContext.stackSort });
  const panel = document.querySelector(".stack-loupe .frame-panel");
  if (panel) {
    focusFile = cur.filename;
    frameSelection = new Set([focusFile]);
    frameAnchor = focusFile;
    paintFrameSelection(panel);
    panel.querySelector(`figure[data-file="${CSS.escape(focusFile)}"]`)?.scrollIntoView({ block: "nearest" }); // a big stack comes back at the photo, not at the top (#850)
  }
  if (developContext.fromFullView) {
    if (developContext.fromFullViewPreview) previewViewOpen(cur.path, g);
    fullViewOpen(cur.path, g, { fromPreview: !!developContext.fromFullViewPreview });
  } else if (developContext.fromPreviewView) previewViewOpen(cur.path, g);
}

/// Leave Develop for the whole collection (the Collection crumb) — no stack
/// context, so the collection grid is what shows.
function backToCollection() {
  if (!developContext) return;
  if (developContext.home) { showHome(); return; }
  openCollection = developContext.collection;
  openGrouping = null;
  showLibrary();
}

async function stepDevelop(delta) {
  if (!developContext) return;
  clearTimeout(heldStepTimer); // a step now supersedes a held key's pending open
  heldStepTimer = null;
  patchDevelopContext({ shown: null });
  const next = developContext.index + delta;
  if (next < 0 || next >= developContext.frames.length) return;
  patchDevelopContext({ index: next });
  const frame = developContext.frames[next];
  Bus.send("recent.photo.add", { path: frame.path });
  renderDevelopNav();
  await loadDevelopPhoto(frame.path);
}

/// A held arrow key (a key repeat) moves the position and the nav at once, and
/// opens a frame only when the key has been quiet for HELD_STEP_MS, so holding
/// never queues decodes for the frames it passes (#227).
const HELD_STEP_MS = 150;
// loose: a timer or a request token: bookkeeping for one async job, not state
let heldStepTimer = null;
function stepDevelopHeld(delta) {
  if (!developContext) return;
  const next = developContext.index + delta;
  if (next < 0 || next >= developContext.frames.length) return;
  // Until a preview lands the viewport still shows the photo it showed when the hold began (#508).
  if (developContext.shown == null) patchDevelopContext({ shown: developContext.index });
  patchDevelopContext({ index: next });
  heldSteps++;
  pumpHeldPreview();
  clearTimeout(heldStepTimer);
  heldStepTimer = setTimeout(() => {
    heldStepTimer = null;
    if (!developContext) return;
    const frame = developContext.frames[developContext.index];
    // The viewport may be showing another photo's preview even when the asked one is the open photo (held away and back).
    const previewing = developContext.shown != null && developContext.shown !== developContext.index;
    patchDevelopContext({ shown: null });
    if (!frame || (frame.path === currentDevelopPath && !previewing && !heldPreviewed)) { renderDevelopNav(); return; }
    slog(`held key: ${heldPreviews} previews shown over ${heldSteps} steps`);
    heldSteps = 0;
    heldPreviews = 0;
    heldPreviewed = false;
    Bus.send("recent.photo.add", { path: frame.path });
    loadDevelopPhoto(frame.path);
    renderDevelopNav();
  }, HELD_STEP_MS);
}

/// Held-key previews (#508): while a key is held, the next photo's cached preview goes onto the Develop viewport through
/// `open_preview` (the path preview-view's Edit uses), at most one per frame and only the latest asked photo, and the label
/// is updated when the viewport has it, so it never names a photo that is not on screen. The full open still waits for the
/// key to be quiet. `heldSteps`/`heldPreviews` are the counts logged at that point.
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let heldSteps = 0;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let heldPreviews = 0;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let heldPreviewed = false;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let heldPumpBusy = false;
// loose: a timer or a request token: bookkeeping for one async job, not state
let heldPumpFrame = 0;
function pumpHeldPreview() {
  if (heldPumpBusy || heldPumpFrame) return;
  // A frame, or 50 ms if none comes (a hidden or occluded page gets no animation frames): the pump never stalls on that.
  let fired = false;
  const turn = async () => {
    if (fired) return;
    fired = true;
    heldPumpFrame = 0;
    if (!developContext || heldStepTimer === null) return; // the key is up: the full open took over
    const i = developContext.index;
    if (developContext.shown === i) return;
    const frame = developContext.frames[i];
    heldPumpBusy = true;
    try {
      await invoke("open_preview", { path: frame.path });
      if (developContext && heldStepTimer !== null) {
        patchDevelopContext({ shown: i });
        heldPreviews++;
        heldPreviewed = true;
        renderDevelopNav();
      }
    } catch (_) {
      // best effort: the label stays on the photo that is still showing
    } finally {
      heldPumpBusy = false;
    }
    if (developContext && heldStepTimer !== null && developContext.shown !== developContext.index) pumpHeldPreview();
  };
  heldPumpFrame = requestAnimationFrame(turn);
  setTimeout(turn, 50);
}

/// The position the Develop label names: the photo the viewport shows (see `stepDevelopHeld`).
function developShownIndex() {
  const c = developContext;
  return c.shown != null ? c.shown : c.index;
}

/// Read the stored edits of the frames one or two arrows from the open one, so
/// stepping to them finds the sliders ready (#251). Edits only: which photos are
/// decoded ahead is the backend's call, from the position publishDevelopPosition
/// reports.
function prefetchNeighbors() {
  if (!developContext) return;
  const { frames, index } = developContext;
  prefetchEdits([-2, -1, 1, 2].map((d) => frames[index + d]).filter(Boolean).map((f) => f.path));
}

// Hovering a frame reads its edit, so opening it has the sliders ready. Edits
// only, and only once the pointer has rested ~120 ms: sweeping across a grid reads
// the one it stops on, and starts no decode (audit DEV-2).
// loose: a timer or a request token: bookkeeping for one async job, not state
let hoverPeekTimer = null;
document.addEventListener("mouseover", (e) => {
  const fig = e.target && e.target.closest && e.target.closest("figure[data-path]");
  if (!fig) return;
  clearTimeout(hoverPeekTimer);
  const path = fig.dataset.path;
  hoverPeekTimer = setTimeout(() => prefetchEdits([path]), 120);
});

// Keyboard: flip through the stack, Esc goes back to it.
window.addEventListener("keydown", (e) => {
  if (!onScreen("develop") || !developContext) return;
  if (e.target.matches("input, textarea")) return;
  const step = e.repeat ? stepDevelopHeld : stepDevelop;
  // The keymap's next, prev and back (Settings > Keyboard rebinds them; #258), not fixed keys. Up and Down are
  // the Library's (next's default list has ArrowDown for the grid): in Develop they never step a photo, as they
  // never did (a surprise mid-edit, and not Lightroom's way).
  const act = e.key === "ArrowUp" || e.key === "ArrowDown" ? null : keyAction(e);
  if (act === "prev") { e.preventDefault(); step(-1); }
  else if (act === "next") { e.preventDefault(); step(1); }
  else if (keyAction(e) === "back") {
    // The crop tool and the eyedropper are the innermost things open: develop.js closes them (its handler runs first).
    if (cropToolOn || wbEyedropperOn) return;
    e.preventDefault();
    goOut(); // Esc is not Back (#877): one zoom level out first (#613), then one level out
  }
});

// The Library tab always goes to the top level, the list of collections, from every screen and from inside the Library (#947, JW 216: "When I click
// on the library button, I want to be taken to the top level -- ie the list of collections"). This replaces #850's tab rule (from Develop or the HDR
// screen the tab went back to the drawer); Back and Esc keep #850 and #877. The photo, the stack and the collection that were open are closed.
tabs.library.onclick = async () => {
  if (onScreen("hdr")) hdrClose();
  if (typeof fullViewIsOpen === "function" && fullViewIsOpen()) fullViewClose(false);
  if (previewViewIsOpen()) previewViewClose(true);
  showView("library"); // leaving Develop here is the way every other route out takes, so its edit (stored as it is made) stays
  if (stackOpen()) closeLoupeByUser();
  // the list, as Back from a collection shows it: the same set, and a list already on screen is left as it is
  if (openCollection || !$("library-root-head")) await renderLibraryRoot();
};

// What the Library tab was before #947: from Develop or the HDR screen back to the drawer (and preview-view) that was open (#850). History's
// Back (ui/navhistory.js) still leaves Develop this way when it is returning to a place in the Library.
function libraryTabBackToDrawer() {
  if (onScreen("hdr")) { hdrClose(); return; }
  if (onScreen("develop") && developContext && !developContext.home && developContext.collection) { backToGrouping(); return; }
  showLibrary();
}

// Back, as a browser's is (#877): first whatever is on top closes (closeOnTop), then the previous PLACE comes back (ui/navhistory.js: a stack
// that was left for the grid is opened again), and with no place to go back to it is one level out (goOut), so it never does nothing.
// Esc is not Back: in Develop it is goOut, in the Library it is its own handler.
function goBack() {
  if (closeOnTop()) return;
  if (navBack()) return;
  goOut();
}

/// What is on top of the screen takes the Back first: a card, a menu, one mask's settings, the full view (one zoom level), a zoomed Develop (one zoom
/// level), the frame menu.
/// true when it closed something.
function closeOnTop() {
  if (closeTopOverlay()) return true; // a card, the health dropdown or the Tasks panel takes the Back first (#847)
  if (typeof maskDrillBack === "function" && maskDrillBack()) return true; // one mask's settings go back to the list of masks (#853)
  if (document.getElementById("frame-menu")) { hideFrameMenu(); return true; } // before full view, which it lies over (#1187)
  if (fullViewIsOpen()) { fullViewBack(); return true; } // zoomed out one level first (#605)
  if (onScreen("develop") && typeof zoomOutOne === "function" && zoomOutOne()) return true; // a zoomed Develop steps out one level before any Back leaves it, whatever place is behind it (#1027)
  return false;
}

// One level out, wherever "here" is — the same priority order Escape already
// uses in each context (context menu, then loupe, then develop), extended
// with the two levels those don't cover: a collection's grid back to the
// collections list, and any non-Home view back to Home.
function goOut() {
  if (closeOnTop()) return;
  if (previewViewIsOpen() && onScreen("library")) { previewViewClose(); return; }
  if (onScreen("hdr")) { hdrClose(); return; }
  if (onScreen("export")) { exportBack(); return; } // Back from the Export screen is the collection it came from (#954)
  if (onScreen("library") && stackOpen()) { closeLoupeByUser(); return; }
  if (onScreen("develop") && developContext) { backToGrouping(); return; }
  if (onScreen("library") && openCollection) { renderLibraryRoot(); return; }
  // Analysis is a side trip from Develop; Settings, Import and Dev go back to the screen the user came from (#850)
  if (onScreen("analysis") && developContext) { tabs.develop.onclick(); return; }
  const from = SL.getState().view.from;
  if ((onScreen("settings") || onScreen("import") || onScreen("dev") || onScreen("analysis")) && from && from !== SL.getState().view.screen) {
    if (from === "develop") tabs.develop.onclick();
    else if (from === "home") showHome();
    else showView(from);
    return;
  }
  if (!onScreen("home")) { showHome(); return; }
}

// The mouse's side "Back" button (XButton1, event.button === 3). WebView2
// otherwise treats it as browser back/forward navigation, which does nothing
// useful in this single-page app — preventDefault on both mousedown and
// mouseup suppresses that reliably, then goBack() does the actual work.
window.addEventListener("mousedown", (e) => {
  if (e.button === 3 || e.button === 4) e.preventDefault();
});
window.addEventListener("mouseup", (e) => {
  if (e.button !== 3 && e.button !== 4) return; // 3 is Back, 4 is Forward (#877)
  e.preventDefault();
  if (document.activeElement && document.activeElement.matches("input, textarea")) return;
  if (e.button === 3) goBack();
  else goForward();
});
// The Develop viewport is a native Win32 child window (the wgpu photo
// surface), not part of the WebView2 DOM — a mouseup listener never fires
// for clicks over it, which is most of that screen. The Rust side forwards
// the back button from its own window procedure instead (viewport_wndproc in
// main.rs); this is the JS half of that path.
listen("viewport://mouse-back", () => goBack());
listen("viewport://mouse-forward", () => goForward()); // the Forward button over the photo (#877)
// The render thread replaced the viewport after a panic (render.rs): the new
// one is empty, so put the photo on screen back, with its saved edit. Once
// per photo per half minute: a photo that panics every time it loads would
// otherwise reopen, panic and rebuild the GPU device forever.
// loose: a timer or a request token: bookkeeping for one async job, not state
let lastViewportReopen = { path: null, at: 0 };
const VIEWPORT_REOPEN_GAP_MS = 30000;
// A rebuild while Develop is hidden (Library, Analysis) cannot reopen anything the
// user can see: it is owed, and the Develop tab pays it (#340).
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let viewportReopenOwed = false;
listen("viewport://reset", () => {
  if (!currentDevelopPath) return;
  if (!onScreen("develop")) {
    viewportReopenOwed = true;
    return;
  }
  reopenForRebuiltViewport();
});
function reopenForRebuiltViewport() {
  viewportReopenOwed = false;
  const path = currentDevelopPath;
  const now = Date.now();
  if (lastViewportReopen.path === path && now - lastViewportReopen.at < VIEWPORT_REOPEN_GAP_MS) {
    slog(`viewport rebuilt again for ${path}; not reopening it (it keeps failing)`, "error");
    statsEl.textContent = "Couldn't display this photo.";
    return;
  }
  lastViewportReopen = { path, at: now };
  slog(`viewport rebuilt after a render error; reopening ${path}`, "warn");
  loadDevelopPhoto(path);
}

// Click on the collection (outside the open stack drawer) closes the drawer.
// Uses pointerdown, capture-phase, scoped to the collection body: a drag OUT of
// the drawer starts inside it, so it's naturally excluded (and stays open, per
// spec), and header chrome / the cog / tabs / dialogs are untouched. Stopping
// propagation keeps the underlying stack from also opening on this same press;
// a press on empty space (the gaps, the padding) has no stack to protect, so it
// is let through: the same press starts the selection rectangle (#644).
document.addEventListener(
  "pointerdown",
  (e) => {
    if (!stackOpen()) return;
    const loupe = document.querySelector(".stack-loupe");
    if (!loupe || loupe.contains(e.target)) return;
    if (!e.target.closest("#library-body")) return; // only the collection area
    // a press on another stack's picture is that stack's: its click switches the drawer to it (#655)
    if (e.target.closest(".grouping .stack")) return;
    // levels 2 and 3: the cards are the stack column, not the collection under a drawer. A press on its gaps, padding or
    // a card's caption does nothing (#750); closing is the close button, Esc and the collection link.
    if (!!stackCol) return;
    const onSomething = e.target.closest(".grouping, input, textarea, button, a, select");
    if (onSomething) {
      e.stopPropagation();
      closeLoupe();
    } else {
      // Closing draws the grid again and the press lands on a grid that is gone: the rectangle's own handler (below,
      // in this same event) must see the press first, so the drawer closes just after it.
      setTimeout(closeLoupe, 0);
    }
  },
  true
);

// -------------------------------------------------- rubber-band multi-select
// Click-drag over empty space (not on a tile — that gesture belongs to the
// tile's own click/drag-to-stack handlers) selects everything the rectangle
// overlaps: whole stacks on the collection grid, individual frames in the
// open drawer. Shift+drag adds to the existing selection; a plain drag
// replaces it. Ctrl+click toggling a single tile already existed for frames
// (wireFrameFigures) and is inherent to the stacks' own checkboxes.
//
// Wired once via delegation on `document` rather than per-render: both the
// stacks grid and the drawer's frame grid get fully replaced by innerHTML on
// every render, so anything bound directly to them would need re-wiring
// after each one.
(function wireRubberBandSelect() {
  function contextFor(target) {
    // Matched against the whole drawer / library body, not just the grid
    // element itself — the natural place to start a "select multiple" drag
    // is the padding/gutter around the photos, which sits outside the grid's
    // own box (.loupe-scroll has real padding around .frame-grid; the same
    // is true of #library-body around .groupings).
    const loupe = target.closest(".stack-loupe");
    const frameGrid = loupe && loupe.querySelector(".frame-grid");
    if (loupe && frameGrid && !target.closest(".loupe-head")) {
      return {
        getTiles: () => [...frameGrid.querySelectorAll("figure[data-file]")],
        getKey: (el) => el.dataset.file,
        isSelected: (k) => frameSelection.has(k),
        select: (k) => frameSelection.add(k),
        deselect: (k) => frameSelection.delete(k),
        onChange: () => {
          const panel = frameGrid.closest(".frame-panel");
          if (panel) paintFrameSelection(panel);
        },
        tileSelector: "figure",
      };
    }
    const body = target.closest("#library-body");
    const grid = body && body.querySelector(".groupings");
    // no rectangle in the stack column (#705): its cards are too small to aim at, a click selects
    if (grid && !target.closest(".collection-head") && !!!stackCol) {
      // The grid is found again each time: the press that starts the rectangle may close the drawer, and the grid
      // is drawn again when it does (#644), so the element at the press is gone by the first move.
      const nowGrid = () => body.querySelector(".groupings") || grid;
      return {
        getTiles: () => [...nowGrid().querySelectorAll(".grouping")],
        getKey: (el) => el.dataset.key,
        isSelected: (k) => selectedGroupings.has(k),
        select: (k) => selectedGroupings.add(k),
        deselect: (k) => selectedGroupings.delete(k),
        onChange: () => {
          const looks = stackKeysSelectedNow(); // #1042
          nowGrid().querySelectorAll(".grouping").forEach((el) => {
            el.classList.toggle("selected", looks.has(el.dataset.key));
          });
          syncMulti();
          updateGroupingMergeBar();
        },
        tileSelector: ".grouping",
      };
    }
    return null;
  }

  // What scrolls under the tiles: the nearest scrolling ancestor of the first tile, else the page.
  function scrollerOf(ctx) {
    const first = ctx.getTiles()[0];
    for (let el = first && first.parentElement; el && el !== document.body; el = el.parentElement) {
      const o = getComputedStyle(el).overflowY;
      if ((o === "auto" || o === "scroll") && el.scrollHeight > el.clientHeight) return el;
    }
    return document.scrollingElement || document.documentElement;
  }
  const EDGE = 40; // px from the top or bottom of what scrolls where the rectangle starts to scroll it
  const scrollTopOf = (sc) => (sc === document.scrollingElement || sc === document.documentElement ? window.scrollY : sc.scrollTop);
  const viewOf = (sc) => (sc === document.scrollingElement || sc === document.documentElement ? { top: 0, bottom: window.innerHeight } : sc.getBoundingClientRect());

  let rb = null;
  document.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    if (e.target.closest("input, textarea, button, a, select")) return;
    const ctx = contextFor(e.target);
    if (!ctx || e.target.closest(ctx.tileSelector)) return;
    const sc = scrollerOf(ctx);
    rb = {
      ctx,
      sc,
      x: e.clientX,
      // the start is kept in the content's own coordinates: it moves with the tiles when the grid scrolls
      ay: e.clientY + scrollTopOf(sc),
      last: { x: e.clientX, y: e.clientY },
      timer: null,
      moved: false,
      box: null,
      pid: e.pointerId,
      base: e.shiftKey
        ? new Set(ctx.getTiles().filter((t) => ctx.isSelected(ctx.getKey(t))).map(ctx.getKey))
        : new Set(),
    };
  });
  // The rectangle from where the press was to the pointer, and what it crosses.
  function updateRubberBand() {
    const e = rb.last;
    const startY = rb.ay - scrollTopOf(rb.sc);
    const left = Math.min(rb.x, e.x);
    const top = Math.min(startY, e.y);
    const w = Math.abs(e.x - rb.x);
    const h = Math.abs(e.y - startY);
    Object.assign(rb.box.style, { left: `${left}px`, top: `${top}px`, width: `${w}px`, height: `${h}px` });
    const box = { left, top, right: left + w, bottom: top + h };
    const { ctx } = rb;
    const hit = new Set(rb.base);
    for (const tile of ctx.getTiles()) {
      const r = tile.getBoundingClientRect();
      if (r.left < box.right && r.right > box.left && r.top < box.bottom && r.bottom > box.top) {
        hit.add(ctx.getKey(tile));
      }
    }
    for (const tile of ctx.getTiles()) {
      const k = ctx.getKey(tile);
      if (hit.has(k) && !ctx.isSelected(k)) ctx.select(k);
      else if (!hit.has(k) && ctx.isSelected(k)) ctx.deselect(k);
    }
    ctx.onChange();
  }
  // With the pointer near the top or bottom edge the grid scrolls, faster the closer to (or past) the edge, and the
  // rectangle goes on growing over what comes into view.
  function scrollStep() {
    if (!rb || !rb.moved) return;
    const view = viewOf(rb.sc);
    const y = rb.last.y;
    let dy = 0;
    if (y > view.bottom - EDGE) dy = Math.min(24, 4 + (y - (view.bottom - EDGE)) / 2);
    else if (y < view.top + EDGE) dy = -Math.min(24, 4 + (view.top + EDGE - y) / 2);
    if (dy) {
      rb.sc.scrollBy(0, dy);
      updateRubberBand();
    }
  }
  document.addEventListener("pointermove", (e) => {
    if (!rb) return;
    if (!rb.moved && Math.hypot(e.clientX - rb.x, e.clientY - (rb.ay - scrollTopOf(rb.sc))) < 6) return;
    if (!rb.moved) {
      rb.moved = true;
      rb.box = document.createElement("div");
      rb.box.className = "rubber-band";
      document.body.appendChild(rb.box);
      try { document.body.setPointerCapture(rb.pid); } catch {}
      rb.timer = setInterval(scrollStep, 16);
    }
    rb.last = { x: e.clientX, y: e.clientY };
    updateRubberBand();
  });
  const finish = () => {
    if (!rb) return;
    try { document.body.releasePointerCapture(rb.pid); } catch {}
    if (rb.timer) clearInterval(rb.timer);
    if (rb.box) rb.box.remove();
    rb = null;
  };
  document.addEventListener("pointerup", finish);
  document.addEventListener("pointercancel", finish);
})();

