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

async function openInDevelop(path, grouping, { fromFullView = false, fromPreviewView = false, fromFullViewPreview = false } = {}) {
  slog(`develop open: ${path.split(/[\\/]/).pop()}`);
  Bus.send("recent.photo.add", { path });
  if (grouping) {
    // where the user is leaving from, so Back returns to exactly that (#850): a drawer of this stack (and its preview-view) or the grid, and the drawer's sort
    const drawer = openGrouping === grouping.key && stackOpen();
    fromPreviewView = fromPreviewView || (drawer && previewViewIsOpen());
    developContext = {
      stackSort: sortKeys.stack,
      fromGrid: !drawer && !fromFullView && !fromPreviewView,
      collection: openCollection,
      key: grouping.key,
      title: grouping.name || timeRange(grouping.start, grouping.end),
      frames: grouping.frames,
      index: Math.max(0, grouping.frames.findIndex((f) => f.path === path)),
      fromFullView, // Back returns to full-view on the photo being developed (#605)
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
      frames: [{ path, filename: path.split(/[\\/]/).pop() }],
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
        slog(`open ${path.split(/[\\/]/).pop()}: edit on the sliders after ${(performance.now() - t0).toFixed(0)} ms`);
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
        invoke("develop_peek", { path }).catch(() => undefined),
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
    slog(`open ${path.split(/[\\/]/).pop()}: picture ready after ${(performance.now() - t0).toFixed(0)} ms`);
    // (The filename is in the Info card and the window title — renderDevelopNav.)
    statsEl.textContent =
      `Image: ${res.width}×${res.height} (half-res preview)\nDecode: ${res.decode_ms.toFixed(0)} ms` +
      (res.notice ? `\n${res.notice}` : "");
    refreshHistogram();
    prefetchNeighbors(); // their stored edits, so stepping finds the sliders ready (#251)
  } catch (e) {
    // Overtaken by a newer open: that one owns the screen and the stats line,
    // even when it is this same photo (A, B, A; a profile switch mid-open).
    if (e === OPEN_SUPERSEDED) return;
    if (path === currentDevelopPath) {
      pendingDevelopEdit = null; // this open is over; nothing will apply it
      statsEl.textContent = `Open failed: ${e}`;
    }
  } finally {
    clearTimeout(slow);
  }
}

const OPEN_SLOW_MS = 10000;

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
  const fname = (frames[index] && frames[index].path.split(/[\\/]/).pop()) || "";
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
  if (developContext.key === SHORTLIST_KEY) {
    // it was the Shortlist view's: open that view again (it is derived, so there is no real stack to find), on the photo being left (#839)
    openShortlistView();
    const here = loupeFrames.find((f) => cur && f.path === cur.path);
    const sg = shortlistViewOpen() ? openLoupeG : null;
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

// The Library tab from Develop or the HDR screen goes back to the drawer (and preview-view) that was open, not to a closed grid (#850).
tabs.library.onclick = () => {
  if (onScreen("hdr")) { hdrClose(); return; }
  if (onScreen("develop") && developContext && !developContext.home && developContext.collection) { backToGrouping(); return; }
  showLibrary();
};

// Back, as a browser's is (#877): first whatever is on top closes (closeOnTop), then the previous PLACE comes back (ui/navhistory.js: a stack
// that was left for the grid is opened again), and with no place to go back to it is one level out (goOut), so it never does nothing.
// Esc is not Back: in Develop it is goOut, in the Library it is its own handler.
function goBack() {
  if (closeOnTop()) return;
  if (navBack()) return;
  goOut();
}

/// What is on top of the screen takes the Back first: a card, a menu, one mask's settings, the full view (one zoom level), the frame menu.
/// true when it closed something.
function closeOnTop() {
  if (closeTopOverlay()) return true; // a card, the health dropdown or the Tasks panel takes the Back first (#847)
  if (typeof maskDrillBack === "function" && maskDrillBack()) return true; // one mask's settings go back to the list of masks (#853)
  if (fullViewIsOpen()) { fullViewBack(); return true; } // zoomed out one level first (#605)
  if (document.getElementById("frame-menu")) { hideFrameMenu(); return true; }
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
  if (onScreen("library") && stackOpen()) { closeLoupeByUser(); return; }
  // Zoomed in Develop: Back steps out one zoom level before it leaves (JW).
  if (onScreen("develop") && zoomOutOne()) return;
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
          nowGrid().querySelectorAll(".grouping").forEach((el) => {
            el.classList.toggle("selected", selectedGroupings.has(el.dataset.key));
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

// ====================================================================== home
// Larger-tile landing: Import, recent collections, random stacks, recent photos.

/// Home's state is in the store: data.home.data is what home_data answered, data.home.counts the image count of every collection. A fact
/// changes it and a store renderer draws Home from it (below); nothing about Home is kept in a variable.
const homeNow = () => SL.getState().data.home;
SL.render((next, prev) => {
  if (next.data.home === prev.data.home) return;
  if (onScreen("home") && next.data.home.data) {
    renderHome();
    // First real screen is up — dismiss the startup light-field (idempotent).
    try { window.SLLoading && window.SLLoading.finish(); } catch (_) {}
  }
});

/// The population the tile sizes come from, derived from the held counts (once per set of counts).
// loose: a cache of backend answers, rebuilt when asked: not view or data
let homeDerived = { counts: null, byPath: new Map(), hist: null };
function homeCountsDerived() {
  const counts = homeNow().counts;
  if (homeDerived.counts !== counts) {
    const byPath = new Map();
    for (const [p, n] of counts) {
      byPath.set(p, n);
      byPath.set(pathKey(p), n);
    }
    homeDerived = { counts, byPath, hist: counts.length ? buildCountHistogram(counts.map((r) => r[1])) : null };
  }
  return homeDerived;
}

/// One flowing grid of square tiles, filling the screen with no scroll:
/// Import first, then recent collections, then stacks, then recent photos, in
/// priority order — only as many as fit the current window. Square shape gives
/// cohesion; each type is styled differently within it.
async function showHome() {
  showView("home");
  const host = $("home-body");
  // Render whatever we have instantly (no flash), but always refetch so a stack
  // or collection just created in the library shows up without a manual refresh.
  if (homeNow().data) renderHome();
  else host.innerHTML = '<div class="home-empty">Loading…</div>';
  // Home shows tiles from every collection, so it needs the whole catalog's
  // undecodable list — not the per-collection slice the library view uses.
  invoke("library_undecodable", { path: null })
    .then((m) => {
      undecodable = m || {};
      if (onScreen("home")) renderHome();
    })
    .catch(() => {});
  // The whole-catalog image-count population for the tile-size histogram.
  // Fetched, not awaited, so the screen paints immediately; the tiles re-size to
  // their real bins when it lands. Cached across visits (only recomputed here).
  invoke("collection_image_counts")
    .then((rows) => SL.dispatch({ type: "fact/home.counts.loaded", rows: rows || [] }))
    .catch(() => {});
  try {
    SL.dispatch({ type: "fact/home.loaded", home: await invoke("home_data") });
  } catch (e) {
    if (!homeNow().data) host.innerHTML = `<div class="home-empty">${esc(e)}</div>`;
    try { window.SLLoading && window.SLLoading.finish(); } catch (_) {} // don't strand the splash on error
    return;
  }
}

// Rebuild on resize so the column count and fillers match the window — but
// DEBOUNCED, not per-frame. The `1fr` columns already stretch fluidly during a
// drag, so re-running renderHome (which rebuilds the grid and the pack sim) on
// every resize event just makes it jitter. Wait until the drag pauses, then do
// one clean re-render.
// loose: a timer or a request token: bookkeeping for one async job, not state
let homeResizeTimer = null;
window.addEventListener("resize", () => {
  if (!onScreen("home")) return;
  clearTimeout(homeResizeTimer);
  homeResizeTimer = setTimeout(() => {
    if (onScreen("home")) renderHome();
  }, 160);
});

/// Hovering a stack scrubs through it: the top sheet shows the first / middle /
/// last frame as the cursor crosses the left / middle / right third, each at its
/// own jaunty angle so it reads like flipping through loose prints.
function wireStackScrub(tile, samplePaths) {
  // `samplePaths` is a list, or a function that gives it: a card that lit keeps across a re-rank has other sheets and other samples, so the
  // sheets and the frames are looked up when the pointer comes in, not when the card is wired.
  let hover = null;
  const begin = () => {
    const s = (typeof samplePaths === "function" ? samplePaths() : samplePaths || []).filter(Boolean);
    if (s.length < 2) return null;
    // The three frames the thirds swap between, and the index of each within the
    // rendered sheets (so we can read that sheet's remembered angle).
    const idxs = [0, Math.floor((s.length - 1) / 2), s.length - 1];
    const sheets = tile.querySelectorAll(".sheet");
    const topSheet = tile.querySelector(".sheet:last-child");
    const topImg = topSheet && topSheet.querySelector("img");
    if (!topImg) return null;
    return { chosen: idxs.map((i) => s[i]), idxs, sheets, topSheet, topImg, origSrcPath: topImg.dataset.path, origTransform: topSheet.style.transform, last: -1 };
  };
  // Each image's remembered angle comes from its own sheet's data-a, so bringing
  // it to the front shows it at exactly the angle it sits at in the stack.
  const angleFor = (h, third) => {
    const sh = h.sheets[h.idxs[third]];
    const a = sh && sh.dataset.a;
    return a != null ? `${a}deg` : "0deg";
  };
  const show = (h, third) => {
    h.topSheet.style.transform = `rotate(${angleFor(h, third)})`;
    const url = thumbSrc(h.chosen[third]);
    // Only if the pointer is still over this third by the time it can paint.
    whenPaintable(url).then((ok) => {
      if (ok && h.last === third) h.topImg.src = url;
    });
  };

  // Warm the three scrub frames so the first swap is instant.
  tile.addEventListener("pointerenter", () => {
    hover = begin();
    if (hover) hover.chosen.forEach((p) => {
      new Image().src = thumbSrc(p);
    });
  });
  tile.addEventListener("pointermove", (e) => {
    if (e.buttons !== 0) return; // don't scrub mid-drag
    if (!hover) hover = begin();
    if (!hover) return;
    const r = tile.getBoundingClientRect();
    const third = Math.max(0, Math.min(2, Math.floor(((e.clientX - r.left) / r.width) * 3)));
    if (third === hover.last) return;
    hover.last = third;
    show(hover, third);
  });
  tile.addEventListener("pointerleave", () => {
    const h = hover;
    hover = null;
    if (!h) return;
    h.last = -1;
    h.topSheet.style.transform = h.origTransform;
    h.topImg.src = thumbSrc(h.origSrcPath);
  });
}

/// Resolves true once `url` is loaded AND decoded — ready to paint the moment a
/// visible <img> points at it — or false if it fails to load. The one
/// preload-then-swap primitive: never point a visible img at a URL that is not
/// ready, or the tile flashes empty on a cold cache.
///
/// There used to be two hand-rolled loaders here with different cache-hit
/// rules (CODE-REVIEW-FINDINGS #40): the cover scrub swapped on an off-screen
/// `onload`, the slideshow loaded into its hidden layer and special-cased
/// "already cached, onload may not refire". `decode()` settles the same way
/// whether or not the image was cached, so neither special case is needed.
function whenPaintable(url) {
  const im = new Image();
  im.src = url;
  return im.decode().then(
    () => im.naturalWidth > 0,
    () => false
  );
}

// Home presentation style — the collection art treatment, persisted per user.
// Home tiles render in the one "mosaic" style; the old Mosaic/Framed switcher
// was retired.
const homeStyle = "mosaic";

// ---------------------------------------------------------------- home sizing
// A collection tile's size is driven by how many images the collection holds,
// relative to the rest of THIS library: every folder's image count goes into a
// 10-bin quantile histogram (top/bottom 5% trimmed), and a collection's bin
// picks a size tier — small / medium / large. Tiles are laid on a WHOLE-UNIT
// packed grid: every footprint is small integers (see TILE_TIERS) and 1x1 filler
// photos plug any gap, so `grid-auto-flow: dense` composes tightly with no
// unfillable slivers. Orientation swaps medium/large tiles to a portrait
// footprint (detected from the collection's own thumbnails; the catalog stores
// no dimensions). The histogram is sizing-only — nothing histogram-shaped is
// shown in the UI.
const HOME_BINS = 10;
const HOME_UNIT_TARGET = 112; // preferred px per cell; the real cell stretches to fill width
const HOME_GAP = 12; // px gap between cells


// Filler thumbnails are verified to load BEFORE they're drawn, so a broken or
// missing thumbnail never lands in the grid (and there's no flash-then-remove).
// Results are cached across renders so each candidate is checked at most once.
// loose: a cache of backend answers, rebuilt when asked: not view or data
const thumbStatus = new Map(); // path -> "ok" | "bad"
function validateThumb(path) {
  return new Promise((resolve) => {
    const im = new Image();
    im.onload = () => { thumbStatus.set(path, im.naturalWidth > 0 ? "ok" : "bad"); resolve(); };
    im.onerror = () => { thumbStatus.set(path, "bad"); resolve(); };
    im.src = thumbSrc(path);
  });
}

// The frames fit to paint as an actual image on Welcome (covers, nominees, stack
// sheets), best-first: showable, then thumbnails known to load, otherwise
// not-yet-validated ones (optimistic, so a good cover never flashes empty) — but
// NEVER a thumbnail we've test-loaded and found broken. renderHome validates the
// unknowns and re-renders, so a broken thumbnail is dropped, not drawn.
function homeFrames(list) {
  const s = (list || []).filter(homeShowable);
  const ok = s.filter((p) => thumbStatus.get(p) === "ok");
  return ok.length ? ok : s.filter((p) => thumbStatus.get(p) !== "bad");
}

/// Build the 10-bin histogram of per-folder image counts as **equal-frequency
/// (quantile) bins** — each bin holds a similar *number* of collections. This
/// generalizes across libraries: equal-*width* bins made a right-skewed library
/// (many small folders, a few giant shoots) put ~73% of collections in the
/// smallest tile, and the shape swung with whoever's catalog it was. Quantile
/// bins give the same size *mix* for everyone — a few big, some medium, most
/// small. The middle 90% is split into 10 (the top/bottom 5% clamp into the end
/// bins), honouring "10-bin histogram, throw out the highest and lowest 5%".
function buildCountHistogram(counts) {
  const vals = counts.filter((n) => n > 0).sort((a, b) => a - b);
  if (vals.length < 2) {
    return { bin: () => Math.floor(HOME_BINS / 2), edges: [], lo: 0, hi: 0, tally: [], n: vals.length };
  }
  const q = (p) => vals[Math.min(vals.length - 1, Math.max(0, Math.round(p * (vals.length - 1))))];
  // Nine internal boundaries at the deciles of the middle 90%.
  const edges = [];
  for (let k = 1; k < HOME_BINS; k++) edges.push(q(0.05 + (0.9 * k) / HOME_BINS));
  const bin = (n) => {
    let b = 0;
    while (b < edges.length && n >= edges[b]) b++;
    return Math.max(0, Math.min(HOME_BINS - 1, b));
  };
  const tally = new Array(HOME_BINS).fill(0);
  vals.forEach((n) => tally[bin(n)]++);
  return { bin, edges, lo: q(0.05), hi: q(0.95), tally, n: vals.length };
}

// Collection tile footprints in grid cells (w x h): a landscape default and a
// portrait variant, plus how many nominee thumbnails the tile shows. Every
// dimension is a small integer so the tiles pack tightly and 1x1 filler photos
// plug the gaps. Size rises with the histogram bin (tierForBin); orientation
// swaps landscape<->portrait for the medium and large tiers (small stays square,
// which packs cleanest — its cover crop still reads as portrait). Tune this
// table to reshape the layout.
const TILE_TIERS = {
  small:  { wL: 2, hL: 2, wP: 2, hP: 2, thumbs: 0 }, // square; cover only
  medium: { wL: 3, hL: 2, wP: 2, hP: 3, thumbs: 3 },
  large:  { wL: 4, hL: 3, wP: 3, hP: 4, thumbs: 5 },
};

/// Bin 0..9 (low -> high image count) -> size tier. With quantile bins this is
/// ~50% small, ~30% medium, ~20% large, for any library.
function tierForBin(b) {
  if (b <= 4) return "small";
  if (b <= 7) return "medium";
  return "large";
}

/// The image count we size a collection by: its own row in the whole-catalog
/// histogram population (so the metric matches the bins), falling back to the
/// on-disk count the card already carries if the catalog has no row yet.
function countForCollection(c) {
  const key = pathKey(c.path);
  const byPath = homeCountsDerived().byPath;
  const n = byPath.get(c.path);
  return n != null ? n : byPath.get(key) != null ? byPath.get(key) : c.count || 0;
}

/// The size descriptor for one collection tile, from its image count: the tier
/// name plus its landscape/portrait cell spans and nominee count. Falls back to
/// the medium tier until the histogram has been fetched.
function collectionTileSize(c) {
  const hist = homeCountsDerived().hist;
  const tier = hist ? tierForBin(hist.bin(countForCollection(c))) : "medium";
  return { tier, ...TILE_TIERS[tier] };
}

/// Decide a collection tile's orientation from a spread of the collection's own
/// frames, not just its cover. Probe up to six sample thumbnails off-DOM — they
/// are already generated and cached, and physically rotated to their EXIF
/// orientation (see thumbnail_jpeg_inner), so natural width/height reflect how
/// each photo is actually displayed. If most are portrait, swap the tile to its
/// portrait footprint (stashed in data-wport/hport); the dense grid re-packs
/// itself around the new spans. Sampling across the shoot — rather than the two
/// cover frames, which an earlier version used and which are often landscape even
/// in a portrait shoot — is what "if most files in a collection are portrait"
/// actually needs.
///
/// `portrait` is the catalog's own answer, aggregated over the collection's
/// stored display-oriented dimensions (#141). When it is there, use it and load
/// nothing: the probe below is six real image decodes per tile on a screen whose
/// whole job is to paint instantly. The probe stays only as the fallback for a
/// folder the EXIF pass has not reached yet.
function probeOrientation(tile, samplePaths, wPort, hPort, portrait) {
  if (!wPort || !hPort) return;
  const goPortrait = () => {
    if (tile.classList.contains("portrait")) return;
    tile.classList.add("portrait");
    tile.style.gridColumn = `span ${wPort}`;
    tile.style.gridRow = `span ${hPort}`;
  };
  if (portrait != null) {
    if (portrait) goPortrait();
    return;
  }
  const paths = (samplePaths || []).filter(Boolean).slice(0, 6);
  if (paths.length < 2) return;
  let port = 0, land = 0, done = 0;
  const decide = () => {
    const enough = done >= Math.min(3, paths.length) || done === paths.length;
    if (enough && port > land) goPortrait();
  };
  paths.forEach((p) => {
    const im = new Image();
    im.onload = () => {
      done++;
      if (im.naturalHeight > im.naturalWidth * 1.05) port++;
      else if (im.naturalWidth > im.naturalHeight * 1.05) land++;
      decide();
    };
    im.onerror = () => { done++; decide(); };
    im.src = thumbSrc(p);
  });
}

/// Simulate `grid-auto-flow: dense` for a list of [w,h] footprints in a grid of
/// `cols` columns, returning how many rows the pack occupies. Used to size the
/// 1x1 filler count so the layout completes a flush rectangle (no ragged bottom)
/// — the browser does the real packing, this just tells us how many gaps + tail
/// cells there are to fill.
function packHeight(tiles, cols) {
  const grid = [];
  const ensure = (r) => { while (grid.length <= r) grid.push(new Uint8Array(cols)); };
  const fits = (r, c, w, h) => {
    for (let rr = r; rr < r + h; rr++) {
      ensure(rr);
      for (let cc = c; cc < c + w; cc++) if (grid[rr][cc]) return false;
    }
    return true;
  };
  for (const [footprintW, h] of tiles) {
    const w = Math.min(footprintW, cols); // wider than the grid: it takes the whole row, not for ever
    for (let r = 0; ; r++) {
      ensure(r + h - 1);
      let c = 0;
      while (c + w <= cols && !fits(r, c, w, h)) c++;
      if (c + w <= cols) {
        for (let rr = r; rr < r + h; rr++) for (let cc = c; cc < c + w; cc++) grid[rr][cc] = 1;
        break;
      }
    }
  }
  return grid.length;
}

/// A collection tile: double-wide, label below (like stacks). The cover is a
/// crossfading slideshow, and below it a strip of up to four nominee frames —
/// one per stack — so the tile previews what the collection contains. `framed`
/// draws a thin border around the cover.
/// The "collections inside this one" strip. Shared by the early paint (during
/// the scan) and the full render, so they cannot drift.
function childCollectionsHtml() {
  if (!childCollections.length) return "";
  return `<div class="child-colls-head">${childCollections.length} collection${
    childCollections.length === 1 ? "" : "s"
  } in here</div>
   <div class="child-colls">${childCollections
     .map((c, i) => collectionTile(c, i, homeStyle, 3))
     .join("")}</div>`;
}

function wireChildCollections() {
  $("library-body").querySelectorAll(".child-colls .home-coll").forEach((el) => {
    el.onclick = async () => {
      const child = childCollections[Number(el.dataset.i)];
      if (!child) return;
      if (isClosedTile(child) && !(await unlockCollectionIfNeeded(child))) return; // a locked child asks its password first (#707)
      enterCollection(child);
    };
  });
}

function collectionTile(c, i, style, nomineeCount = 4, size = null) {
  if (isClosedTile(c)) {
    // a Locked collection that is not open: its name and a padlock, no frames, no strip (#707)
    return `<div class="home-tile home-coll style-${style}${size ? ` sized tier-${size.tier}` : ""} locked" data-t="coll" data-i="${i}"><div class="art"><div class="cover">${LOCK_ART_HTML}</div></div><div class="cap">${esc(c.name)}</div></div>`;
  }
  const s = homeFrames(c.sample);
  const a = s[0] || "";
  const b = s[1] || a;
  const layers =
    `<img class="thumb ph a on" ${a ? `src="${esc(thumbSrc(a))}"` : ""} data-path="${esc(a)}" alt="">` +
    `<img class="thumb ph b" ${b ? `src="${esc(thumbSrc(b))}"` : ""} data-path="${esc(b)}" alt="">`;
  // On Welcome a collection's size — and how many nominee thumbnails it shows —
  // is driven by its image count via the histogram (see collectionTileSize). In
  // the library's child-collections strip there is no `size`, so it keeps the
  // old fixed count and the fixed-size tile rules.
  const want = size ? size.thumbs : nomineeCount;
  // Welcome is a shop window, not a workbench: a file we can't open is simply
  // left out of the strip rather than shown as a warning the user can't act on
  // from here. The strip shrinks; if too few survive it hides entirely.
  const nominees = homeFrames(c.stacks).slice(0, want);
  // A one- or two-image strip looks odd; only show it once there are a few.
  const strip =
    nominees.length >= 3
      ? `<div class="stack-strip">${nominees
          .map((p) => `<div class="snip"><img class="thumb ph" loading="lazy" decoding="async" src="${esc(thumbSrc(p))}" alt=""></div>`)
          .join("")}</div>`
      : "";
  const sizeStyle = size ? ` style="grid-column:span ${size.w};grid-row:span ${size.h}"` : "";
  const sizeCls = size ? ` sized tier-${size.tier}` : "";
  const portData = size ? ` data-wport="${size.wport}" data-hport="${size.hport}"` : "";
  return `<div class="home-tile home-coll style-${style}${sizeCls}" data-t="coll" data-i="${i}"${sizeStyle}${portData}>
    <div class="art">
      <div class="cover">
        <div class="slideshow">${layers}</div>
        ${strip}
      </div>
    </div>
    <div class="cap">${esc(c.name)}</div></div>`;
}

/// Rotate a collection cover through its frames, crossfading, on a per-tile
/// randomised interval (3–8 s) so the tiles don't pulse in unison. Stops on its
/// own once the tile leaves the DOM (a re-render), so no timers leak.
function wireSlideshow(tile, samplePaths) {
  const s = (samplePaths || []).filter(Boolean).slice(0, 6);
  if (s.length < 2) return;
  const a = tile.querySelector(".slideshow img.a");
  const b = tile.querySelector(".slideshow img.b");
  if (!a || !b) return;
  let idx = 0;
  let front = a; // the layer currently shown
  let back = b;

  // Crossfade only once the next frame can paint, so a cold cache never fades
  // to an empty img (and a broken thumbnail is simply skipped).
  const swapTo = (path) => {
    const url = thumbSrc(path);
    whenPaintable(url).then((ok) => {
      if (!ok || !tile.isConnected) return;
      back.src = url;
      back.classList.add("on");
      front.classList.remove("on");
      [front, back] = [back, front];
    });
  };
  const tick = () => {
    if (!tile.isConnected) return; // re-rendered away — stop
    idx = (idx + 1) % s.length;
    swapTo(s[idx]);
    schedule();
  };
  const schedule = () => setTimeout(tick, (3 + Math.random() * 5) * 1000);
  schedule();
}

function renderHome() {
  const d = homeNow().data;
  const host = $("home-body");
  if (!d) return;
  // Each tile photo's file version, before anything is drawn: a photo changed on disk gets a new thumbnail address (#245).
  noteThumbVersions(Object.entries(d.versions || {}).map(([path, mtime]) => ({ path, mtime })));

  if (!d.has_any) {
    host.innerHTML =
      '<div class="home-empty">Nothing in your library yet. Start by importing a card.</div>';
    return;
  }

  // Import, collections and stacks are the library itself, so they show ahead of
  // filler — but Welcome is a shop window: a tile with NO displayable image is a
  // blank slot, so one whose whole preview set is unsupported/undecodable
  // (e.g. an all-DNG stack) is left off rather than shown empty. `hasFrame`
  // checks showability, not test-loaded status, so a good-but-not-yet-
  // validated tile is never wrongly dropped on first paint.
  const hasFrame = (...lists) => lists.some((l) => (l || []).some(homeShowable));
  const essential = [{ type: "import" }];
  d.recent_collections.forEach((c, i) => { if (hasFrame(c.sample, c.stacks)) essential.push({ type: "coll", i, c }); });
  // Skip single-image "stacks" — a stack of one isn't a stack, and it reads as a
  // stray photo. Keep the original index so the click wiring still resolves.
  d.random_stacks.forEach((p, i) => { if (p.count > 1 && hasFrame(p.sample)) essential.push({ type: "stack", i, p }); });

  // Geometry. The COLUMNS are `1fr` in CSS, so the browser divides the real
  // content width among them — the grid can never overflow the right edge, at any
  // window size. Here we only choose how many columns, and a row height
  // (--home-unit) matching the resulting column width so cells stay ~square.
  // Measure the CONTENT box (clientWidth excludes the scrollbar; subtract
  // padding) — getBoundingClientRect includes padding + scrollbar and was what
  // pushed the grid off the right.
  const gap = HOME_GAP;
  const cs = getComputedStyle(host);
  const padX = parseFloat(cs.paddingLeft) + parseFloat(cs.paddingRight);
  const padY = parseFloat(cs.paddingTop) + parseFloat(cs.paddingBottom);
  const availW = Math.max(240, host.clientWidth - padX);
  const availH = Math.max(240, host.clientHeight - padY);
  const cols = Math.max(4, Math.round((availW + gap) / (HOME_UNIT_TARGET + gap)));
  const unit = (availW - (cols - 1) * gap) / cols; // column width -> row height
  const rowUnits = Math.max(4, Math.floor((availH + gap) / (unit + gap)));

  const collSize = new Map(); // memoize per collection index
  const sizeOf = (i, c) => {
    let s = collSize.get(i);
    if (!s) { s = collectionTileSize(c); collSize.set(i, s); }
    return s;
  };
  // Footprints of the always-shown tiles (import, collections, stacks) in render
  // order. A dense-pack simulation tells us how tall they pack, so we can add
  // exactly enough 1x1 fillers to complete a flush rectangle — and at least fill
  // the viewport (targetRows).
  const bigFoot = essential.map((t) =>
    t.type === "coll" ? [sizeOf(t.i, t.c).wL, sizeOf(t.i, t.c).hL] : [2, 2]
  );
  const bigArea = bigFoot.reduce((n, [w, h]) => n + w * h, 0);
  const targetRows = Math.max(rowUnits, packHeight(bigFoot, cols));
  const fillersNeeded = Math.max(0, cols * targetRows - bigArea);

  // Fillers are 1x1 photos drawn from the collections' and stacks' OWN frames, so
  // a fresh catalog with no develop history still fills (recently-viewed photos
  // alone are often empty). Prefer recent photos, then per-scene stack nominees,
  // then evenly-spread samples; skip frames already on screen as a cover or strip
  // thumbnail so the wall doesn't repeat itself.
  // (not `onScreen`: that is the function the validation below calls to ask whether Home is still the screen)
  const covered = new Set();
  for (const t of essential) {
    if (t.type === "coll") {
      (t.c.sample || []).slice(0, 2).forEach((p) => p && covered.add(p));
      (t.c.stacks || []).slice(0, sizeOf(t.i, t.c).thumbs).forEach((p) => p && covered.add(p));
    } else if (t.type === "stack") {
      (t.p.sample || []).forEach((p) => p && covered.add(p));
    }
  }
  const pool = [];
  const seen = new Set();
  const addFiller = (p) => {
    if (p && !seen.has(p) && !covered.has(p) && homeShowable(p)) { seen.add(p); pool.push(p); }
  };
  d.recent_photos.forEach((ph) => addFiller(ph.path));
  d.recent_collections.forEach((c) => (c.stacks || []).forEach(addFiller));
  d.recent_collections.forEach((c) => (c.sample || []).forEach(addFiller));
  d.random_stacks.forEach((p) => (p.sample || []).forEach(addFiller));

  // Only draw fillers whose thumbnail is known to load; validate the rest in the
  // background and re-render when they resolve, so a broken/missing thumbnail is
  // never drawn (and the grid still fills, since only good ones are counted).
  const shown = [...essential];
  const good = pool.filter((p) => thumbStatus.get(p) === "ok");
  for (let i = 0; i < fillersNeeded && i < good.length; i++) {
    shown.push({ type: "filler", path: good[i] });
  }

  // Validate every image Welcome will actually paint — fillers AND the covers,
  // nominees and stack sheets — then re-render once when they resolve. This is
  // what lets homeFrames drop a broken cover rather than draw it: an unvalidated
  // frame shows optimistically, and if its thumbnail turns out broken this pass
  // marks it `bad` and the re-render swaps it for a good one (or hides it).
  const toValidate = new Set();
  if (good.length < fillersNeeded) {
    pool.filter((p) => !thumbStatus.has(p)).slice(0, fillersNeeded - good.length + 12).forEach((p) => toValidate.add(p));
  }
  for (const t of essential) {
    const lists = t.type === "coll" ? [t.c.sample, t.c.stacks] : t.type === "stack" ? [t.p.sample] : [];
    for (const l of lists) (l || []).filter(homeShowable).slice(0, 8).forEach((p) => { if (!thumbStatus.has(p)) toValidate.add(p); });
  }
  if (toValidate.size) {
    Promise.all([...toValidate].map(validateThumb)).then(() => {
      if (onScreen("home")) renderHome();
    });
  }

  host.style.setProperty("--home-cols", cols);
  host.style.setProperty("--home-unit", unit + "px");
  host.style.setProperty("--home-gap", gap + "px");
  host.innerHTML =
    `<div class="home-grid">` +
    shown
      .map((t) => {
        if (t.type === "import") {
          // an import that was cut off (the app closed or crashed mid-copy) is said here: the Import screen has the
          // one-click Finish (it needs the card), and nothing is copied unasked (#551)
          const cut = (homeNow().data && homeNow().data.unfinished_imports) || 0;
          return `<div class="home-tile home-import" data-t="import"${cut ? ` title="${cut === 1 ? "An import didn't finish" : `${cut} imports didn't finish`}: open Import to finish ${cut === 1 ? "it" : "them"} (the card is needed)"` : ""}>
            <div class="art"><span class="big">+</span></div>
            <div class="cap">Import photos${cut ? `<br><small class="home-unfinished">${cut === 1 ? "1 import didn't finish" : `${cut} imports didn't finish`}</small>` : ""}</div></div>`;
        }
        if (t.type === "coll") {
          const z = sizeOf(t.i, t.c);
          return collectionTile(t.c, t.i, homeStyle, 4, {
            tier: z.tier, thumbs: z.thumbs, w: z.wL, h: z.hL, wport: z.wP, hport: z.hP,
          });
        }
        if (t.type === "stack") {
          const p = t.p;
          // Same scattered treatment as the catalog stacks (shared stackSheets),
          // seeded from the stack's identity so it's stable across visits.
          const seed = strHash(`${p.collection}|${p.name || ""}|${p.count}`);
          const sheets = stackSheets(homeFrames(p.sample), seed);
          return `<div class="home-tile home-stack" data-t="stack" data-i="${t.i}">
            <div class="art">${sheets}</div>
            <div class="cap">${esc(p.name || (p.count === 1 ? "1 image" : p.count + " images"))}</div></div>`;
        }
        // 1x1 filler: a single frame of film — sprocket bands top & bottom, the
        // image inset and the whole frame scaled to ~80% of the cell (JW asked
        // for this look back). The `.holes` bands are painted by CSS.
        return `<div class="home-tile home-photo" data-t="filler" data-path="${esc(t.path)}">
          <div class="art"><div class="holes"></div><div class="frame"><img class="thumb ph" loading="lazy" decoding="async" src="${esc(thumbSrc(t.path))}" alt=""></div><div class="holes"></div></div></div>`;
      })
      .join("") +
    `</div>`;

  const openColl = async (path, focusFrame) => {
    const c = await invoke("library_describe", { path }).catch(() => null);
    if (c) enterCollection(c, focusFrame);
  };
  host.querySelectorAll(".home-tile").forEach((el) => {
    const t = el.dataset.t;
    const i = Number(el.dataset.i);
    if (t === "import") el.onclick = () => showView("import");
    else if (t === "coll") {
      const coll = d.recent_collections[i];
      el.onclick = () => openColl(coll.path);
      wireSlideshow(el, homeFrames(coll.sample));
      if (!el.classList.contains("tier-small"))
        probeOrientation(el, (coll.sample || []).filter(homeShowable), Number(el.dataset.wport || 0), Number(el.dataset.hport || 0), coll.portrait);
    } else if (t === "filler") {
      el.onclick = () => openInDevelop(el.dataset.path);
      // A filler is disposable: if its thumbnail can't load, drop the whole tile
      // rather than leave a broken-image glyph in the grid. The dense layout
      // re-packs to close the hole.
      const im = el.querySelector("img");
      if (im) {
        if (im.complete && im.naturalWidth === 0) el.remove();
        else im.addEventListener("error", () => el.remove(), { once: true });
      }
    }
    else if (t === "stack") {
      const p = d.random_stacks[i];
      const ps = homeFrames(p.sample);
      const anchor = ps[0] && ps[0].split(/[\\/]/).pop();
      el.onclick = () => openColl(p.collection, anchor);
      wireStackScrub(el, ps);
    }
  });

  // Orientation is decided per collection in the wiring loop above
  // (probeOrientation), which grows mostly-portrait tiles taller once their
  // sample thumbnails report real dimensions; the dense grid re-packs itself.
}

tabs.home.onclick = () => showHome(); // showHome always refetches

// ------------------------------------------------ hooks for the command palette
// ui/palette.js is the component; these are the parts only this file can answer: what is
// open, what is selected, which tile a photo is. Nothing here decides anything.

/// The stack that is open, or null. closeLoupe() clears openGrouping but leaves openLoupeG
/// holding the last one, so openGrouping is what says a drawer is up.
/// The photo `/full` opens: the drawer's focused frame, else its first shown one.
function paletteFullTarget(g) {
  const shown = fullViewFrames(g);
  const at = shown.find((f) => f.filename === focusFile) || shown[0];
  return at ? at.path : null;
}

function paletteOpenStack() {
  return openGrouping && stackOpen() ? openLoupeG : null;
}

/// The photos a command or a search may name (docs/design/command-palette.md section 4):
/// in Develop the open photo only (a search there looks through the open collection, since
/// Enter steps to the result); in Library the open stack, else the open collection; nowhere
/// else. Each is { filename, path }.
function paletteTargets(forSearch = false) {
  const develop = onScreen("develop");
  if (develop && !forSearch) {
    return currentDevelopPath ? [{ filename: currentDevelopPath.split(/[\\/]/).pop(), path: currentDevelopPath }] : [];
  }
  if (!develop && !onScreen("library")) return [];
  // Only what the filter leaves on screen: a match must name a photo you can see (#591).
  if (!develop && paletteOpenStack()) return paletteOpenStack().frames.filter((f) => framePasses(f.path)).map((f) => ({ filename: f.filename, path: f.path }));
  return visibleStacks(groupings, flagFilter).flatMap((g) => g.frames.map((f) => ({ filename: f.filename, path: f.path })));
}

/// What "." names, as the keyboard sees it and not expanded: in Develop the open photo;
/// in an open stack the selected frames, else the one under the cursor; on the grid the
/// selected stacks. { stacks: [keys], frames: [paths] }.
function paletteSelection() {
  if (onScreen("develop")) {
    return { stacks: [], frames: currentDevelopPath ? [currentDevelopPath] : [] };
  }
  const open = paletteOpenStack();
  if (open) {
    const files = frameSelection.size ? [...frameSelection] : focusFile ? [focusFile] : [];
    const byFile = new Map(open.frames.map((f) => [f.filename, f.path]));
    return { stacks: [], frames: withBracketMates(files).map((f) => byFile.get(f)).filter(Boolean) };
  }
  return { stacks: [...selectedGroupings], frames: [] };
}

/// The stack a stack command means by ".": the open one, else the selected ones.
function paletteStacks() {
  const open = paletteOpenStack();
  if (open) return [open];
  return groupings.filter((g) => selectedGroupings.has(g.key));
}

/// Border the tiles for these photo paths and scroll the first into view; none clears.
/// A photo inside a stack that is not open gets its stack's tile bordered (the stack opens
/// only when the palette is told to, never as the match narrows).
function markTarget(paths) {
  document.querySelectorAll(".palette-target").forEach((n) => n.classList.remove("palette-target"));
  let first = null;
  for (const p of paths || []) {
    const lower = pathKey(p);
    let el = null;
    const open = paletteOpenStack();
    if (open) {
      const f = open.frames.find((x) => pathKey(x.path) === lower);
      if (f) el = document.querySelector(`.stack-loupe figure[data-file="${CSS.escape(f.filename)}"]`);
    } else {
      const g = groupings.find((x) => x.frames.some((f) => pathKey(f.path) === lower));
      if (g) el = document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"]`);
    }
    if (el) {
      el.classList.add("palette-target");
      first = first || el;
    }
  }
  if (first) first.scrollIntoView({ block: "nearest" });
}

/// Go to a photo and select it: Develop opens it; Library opens its stack if it has one,
/// then selects the frame (or the single's tile) and scrolls to it.
function paletteGoTo(path) {
  const lower = pathKey(path);
  const g = groupings.find((x) => x.frames.some((f) => pathKey(f.path) === lower));
  if (!g) return false;
  const frame = g.frames.find((f) => pathKey(f.path) === lower);
  if (onScreen("develop")) {
    openInDevelop(frame.path, g);
    return true;
  }
  if (g.frames.length > 1 || g.count > 1) {
    if (openGrouping !== g.key || !stackOpen()) {
      const prev = document.querySelector(".stack-loupe:not(.leaving)");
      if (prev && stackOpen()) { // another stack is open: the drawer switches (a timer), and the switch lands on THIS photo, not the stack's first (#851)
        switchStack(g, prev, { focus: "file", file: frame.filename, select: true, preview: previewViewIsOpen() });
        return true;
      }
      const tile = document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"] .stack`);
      expandStack(g, tile);
    }
    const panel = document.querySelector(".stack-loupe .frame-panel");
    focusFile = frame.filename;
    frameSelection = new Set([frame.filename]);
    frameAnchor = frame.filename;
    if (panel) {
      paintFrameSelection(panel);
      panel.querySelector(`figure[data-file="${CSS.escape(frame.filename)}"]`)?.scrollIntoView({ block: "nearest" });
    }
    return true;
  }
  selectedGroupings.clear();
  selectedGroupings.add(g.key);
  paintGroupingSelection();
  updateGroupingMergeBar();
  document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"]`)?.scrollIntoView({ block: "nearest" });
  return true;
}

/// Enter on an "elsewhere" row (docs/design/command-palette.md section 3a): a photo opens its
/// collection and its stack, a stack opens the collection and the stack, a collection opens
/// as it is, with no filter (JW, 2026-10-11, #753; enterCollection clears one left from before). `hit` is a library_search row.
async function paletteGoElsewhere(hit, text) {
  const c = await invoke("library_describe", { path: hit.collection }).catch(() => null);
  if (!c) return false;
  if (hit.kind === "collection") {
    await enterCollection(c);
  } else {
    await enterCollection(c, hit.kind === "photo" ? hit.name : hit.member || undefined);
  }
  return true;
}


// ---- the grid's thumbnails well ahead of the scroll, and a measure of how long they take (#872) ----------------------------------------
// JW (2026-11-08): scrolling up a collection, "the thumbnails are drawing as they are exposed", where he expected them well ahead.
// The browser starts a lazy image (`loading="lazy"`) only about 1250 px from the viewport, which at a fast wheel is half a second: any
// answer slower than that arrives after its tile is in view. (Measured in headless Chrome, 163 stacks and 815 tiles at 2500 px/s: with an
// answer in 3 ms every tile is ready when it appears; with 500 ms a third arrive late, with `content-visibility` or without it.) So the
// tiles within THUMB_AHEAD_VIEWPORTS viewports either side of the grid's scroller are made eager: the request goes out well before it is
// needed, and a tile further off stays lazy, so a big library is never asked for all at once.
const THUMB_AHEAD_VIEWPORTS = 4;

/// Make a tile eager once it is within the look-ahead of the scroller. `scroller` is the element that scrolls the grid, `body` where the
/// tiles are (drawn and redrawn by innerHTML: a MutationObserver finds the new ones).
function thumbAheadWatch(scroller, body) {
  if (!scroller || !body || typeof IntersectionObserver !== "function" || typeof MutationObserver !== "function") return null;
  const io = new IntersectionObserver(
    (entries) => {
      for (const e of entries) {
        if (!e.isIntersecting) continue;
        e.target.loading = "eager";
        io.unobserve(e.target);
      }
    },
    { root: scroller, rootMargin: `${THUMB_AHEAD_VIEWPORTS * 100}% 0px` }
  );
  const lazy = (n) => (n.nodeType !== 1 ? [] : n.matches("img.thumb[loading=lazy]") ? [n] : [...n.querySelectorAll("img.thumb[loading=lazy]")]);
  const mo = new MutationObserver((muts) => muts.forEach((m) => m.addedNodes.forEach((n) => lazy(n).forEach((i) => io.observe(i)))));
  mo.observe(body, { childList: true, subtree: true });
  lazy(body).forEach((i) => io.observe(i));
  return { io, mo };
}

/// How long the thumb:// requests take as the page sees them (from the request to the last byte: the wait for the handler, the handler's own
/// time and the transfer), and how fast the grid was scrolled, as one `thumbs.served` event every THUMB_REPORT_MS while there are any. The
/// handler writes its own `thumb.served` (by how each answer was made): the two together say where a tile's time went.
const THUMB_REPORT_MS = 3000;

function thumbServedWatch(scroller) {
  if (typeof PerformanceObserver !== "function" || typeof EvLog === "undefined") return null;
  let ms = [];
  let fastest = 0; // the fastest scroll in the window, px per second
  let at = 0;
  let top = 0;
  if (scroller) {
    scroller.addEventListener(
      "scroll",
      () => {
        const now = performance.now();
        if (at && now > at) fastest = Math.max(fastest, (Math.abs(scroller.scrollTop - top) / (now - at)) * 1000);
        at = now;
        top = scroller.scrollTop;
      },
      { passive: true }
    );
  }
  const obs = new PerformanceObserver((list) => {
    for (const e of list.getEntries()) if (e.name.startsWith("http://thumb.localhost/")) ms.push(e.responseEnd - e.startTime);
  });
  try {
    obs.observe({ type: "resource", buffered: false });
  } catch (_) {
    return null;
  }
  const report = () => {
    if (!ms.length) return;
    const v = ms.sort((a, b) => a - b);
    const q = (p) => Math.round(v[Math.round((v.length - 1) * p)]);
    EvLog.event("thumbs.served", { n: v.length, extra: { p50: q(0.5), p90: q(0.9), max: q(1), scroll_px_s: Math.round(fastest) } });
    ms = [];
    fastest = 0;
  };
  return { obs, timer: setInterval(report, THUMB_REPORT_MS), report };
}

if (typeof document !== "undefined" && document.getElementById("view-library")) {
  thumbAheadWatch(document.getElementById("view-library"), document.getElementById("library-body"));
  thumbServedWatch(document.getElementById("view-library"));
}
