// Storylight's own pictures on every tile (#645, #605 steps 3-4). The backend draws each photo as
// Develop shows it (the rendered cache) and serves the tile from that (`thumb://`), keeping the
// camera's embedded JPEG only as a stand-in until the photo's render exists. This file is the
// page's side of it:
//   - after a collection is grouped, ask the backend to draw what is missing (the open stack
//     first, then the stacks on screen, then the rest: rendered_fill_start) and learn which photos
//     already have a render (rendered_have);
//   - a tile still on the stand-in carries a small dot (`.standin`), so it is not mistaken for the
//     real look;
//   - when a render lands (`rendered/ready`) the tile asks again, under a new address, and keeps
//     the old picture on screen until the new one has loaded, so it never blanks or moves;
//   - when an edit settles in Develop (`develop.saved`), the photo is drawn again at once; its old
//     render stays on the tile until then.

// (renderedSet, the renderTickKey of the photos that have a render of their photo as it is now, is data.marks.rendered)
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let renderKnown = false;       // rendered_have has answered for this collection: dots are meaningful
// loose: a tuning constant that a test shortens
let RENDER_READY_MS = 200;     // renders landing within this are repainted together
// loose: a tuning constant that a test shortens
let RENDER_REFRESH_MS = 800;   // an edit must rest this long before the photo is drawn again

const hasRender = (path) => renderedSet.has(renderTickKey(path));

/// Which source a photo's tile comes from now (#621): "thumb-generated" (Storylight's render) or
/// "thumb-embedded" (the camera's picture, a stand-in). The Rust side's `ThumbKind`.
const thumbKind = (path) => (hasRender(path) ? "thumb-generated" : "thumb-embedded");

/// The path a tile's address names, in the form renderTickKey gives.
function renderAddressKey(src) {
  const m = /[?&]path=([^&]*)/.exec(src || "");
  if (!m) return null;
  try {
    return renderTickKey(decodeURIComponent(m[1]));
  } catch (e) {
    return null;
  }
}

/// Mark the drawer's frames that still show the camera's picture. Nothing is marked until the
/// backend has said which photos have a render: a dot on every tile for a moment would be noise.
function paintStandins(root = document) {
  if (!renderKnown) return;
  root.querySelectorAll(".stack-loupe figure[data-path]").forEach((fig) => {
    fig.classList.toggle("standin", thumbKind(fig.dataset.path) === "thumb-embedded");
    PhotoPending.syncHit(fig, fig.dataset.path); // the dot's hover target (#1032)
  });
  // A stack's cover is its top sheet.
  root.querySelectorAll("#library-body .grouping .stack").forEach((stack) => {
    const imgs = stack.querySelectorAll("img.thumb[data-path]");
    const top = imgs[imgs.length - 1];
    if (top) {
      stack.classList.toggle("standin", thumbKind(top.dataset.path) === "thumb-embedded");
      PhotoPending.syncHit(stack, top.dataset.path); // the dot's hover target (#1032)
    }
  });
}

// loose: a queue or set of work in flight: bookkeeping, not state
let renderReadyQueue = new Set();
// loose: a timer or a request token: bookkeeping for one async job, not state
let renderReadyTimer = null;

/// Renders landed for these photos: their tiles ask again.
function onRenderedReady(paths) {
  for (const p of paths) {
    const k = renderTickKey(p);
    renderedSet.add(k);
    renderTicks.set(k, (renderTicks.get(k) || 0) + 1);
    renderReadyQueue.add(k);
  }
  if (!renderReadyTimer) renderReadyTimer = setTimeout(flushRenderReady, RENDER_READY_MS);
}

function flushRenderReady() {
  renderReadyTimer = null;
  const ready = renderReadyQueue;
  renderReadyQueue = new Set();
  settleTurned(ready); // (#1164: an older render must not put a turned tile back)
  if (!ready.size) return;
  const repainted = new Map();
  document.querySelectorAll("img.thumb").forEach((img) => {
    const src = img.getAttribute("src");
    if (img.dataset.reuse === "1" && img.dataset.path && ready.has(renderTickKey(img.dataset.path))) {
      // the borrowed picture goes: the real thumbnail, under its new address
      delete img.dataset.reuse;
      img.src = thumbSrc(img.dataset.path, tileDefaultPx());
      repainted.set(renderTickKey(img.dataset.path), (repainted.get(renderTickKey(img.dataset.path)) || 0) + 1);
      return;
    }
    if (!src || !src.startsWith("http://thumb.localhost/")) return;
    const k = renderAddressKey(src);
    if (!k || !ready.has(k)) return;
    const px = +new URL(src).searchParams.get("px") || tileDefaultPx();
    // The old picture stays until the new address has loaded (the browser keeps an <img>'s
    // current picture while its next src loads), so the tile keeps its place and size.
    img.src = thumbSrc(decodeURIComponent(/[?&]path=([^&]*)/.exec(src)[1]), px);
    repainted.set(k, (repainted.get(k) || 0) + 1);
  });
  // An edited photo's render landing is the case that was slow to show (#699): the spinner goes, the log says how many
  // tiles took it.
  for (const k of ready) {
    if (typeof renderStale.get(k) === "string") renderStale.delete(k); // it was drawn after all
    else if (renderStale.get(k) === true) {
      renderStale.delete(k);
      slog(`render ready after an edit: ${repainted.get(k) || 0} tile(s) repainted for ${k.split("/").pop()}`, "info");
    }
  }
  paintStale();
  paintStandins();
  renderPillSyncViews(); // the photo's render is no longer out of date: its pill goes (#837)
}

/// The backend could not draw this photo (#1172): a tile waiting for it says so. An edit not yet asked for (false) keeps waiting.
function onRenderedFailed(path, why) {
  const k = renderTickKey(path);
  if (renderStale.get(k) !== true) return;
  renderStale.set(k, why || "drawing failed");
  paintStale();
  renderPillSyncViews();
}

/// Ask the backend to draw what the open collection is missing, and learn what it already has.
async function startRenderFill(collectionPath) {
  const paths = (typeof groupings !== "undefined" ? groupings : []).flatMap((g) => (g.frames || []).map((f) => f.path));
  if (!paths.length) return;
  try {
    const have = await invoke("rendered_have", { paths });
    renderedSet.addMany((have || []).map((p) => renderTickKey(p))); // one change for the whole answer
    renderKnown = true;
    paintStandins();
    await invoke("rendered_fill_start", { collection: collectionPath, paths });
  } catch (e) {
    slog(`render fill: ${e}`, "warn");
  }
}

// loose: a timer or a request token: bookkeeping for one async job, not state
const renderRefreshTimers = new Map();
/// The photos whose tile is out of date (#699): renderTickKey -> whether the backend has been asked to draw them again.
/// An edit adds a key; the render landing (`rendered/ready`, after the ask) removes it. Every tile reads this to show a
/// small spinner, so a tile that is waiting for its new picture says so. An edit after the ask puts it back to unasked,
/// so an older render that lands first does not clear the spinner.
// (renderStale, the photos whose render is out of date, is data.marks.stale)

function setTileSpin(host, on, path, why) {
  let bad = host.querySelector(":scope > .tile-failed");
  if (why && !bad) {
    bad = document.createElement("span");
    bad.className = "tile-failed";
    bad.textContent = "!";
    host.appendChild(bad);
  } else if (!why && bad) bad.remove();
  if (why && bad) bad.title = `Couldn't draw this photo: ${why}`;
  let spin = host.querySelector(":scope > .tile-spin");
  if (on && !spin) {
    spin = document.createElement("span");
    spin.className = "tile-spin";
    spin.setAttribute("aria-hidden", "true");
    host.appendChild(spin);
  } else if (!on && spin) spin.remove();
  if (on && spin) spin.dataset.path = path || ""; // the photo this spinner waits for (the visible-wait report reads it)
}

// ---- what the user is visibly waiting on (#985, docs/design/work-scheduling.md 11.2 place 1) ----------------------------
// A visible wait is a hole on screen where a result goes: a tile's spinner, the "Rendering…" pill, the HDR screen's "Preparing the merge".
// Never the Tasks panel or the health pill. The report is read off what is on screen (a spinner or a lit pill carries its photo's path; the
// HDR screen says so itself), so nothing is kept between reports but the last one sent, on the page's root; it goes out as
// `attention/waiting` when it changes, and the backend ranks work for those photos first.
function reportVisibleWaits() {
  const spinning = [...document.querySelectorAll(".tile-spin, .render-pill.on")].map((e) => e.dataset.path);
  const hdr = typeof hdrState !== "undefined" && hdrState.preview.status === "running" && hdrState.merge.status === "idle" ? hdrState.sources.map((s) => s.path) : [];
  const all = [...new Set([...spinning, ...hdr].filter(Boolean))].sort();
  const front = frontWait();
  const key = JSON.stringify(front ? [all, front] : all);
  const root = document.documentElement;
  if ((root.dataset.visibleWaits || "[]") === key) return;
  root.dataset.visibleWaits = key;
  if (window.Bus) window.Bus.publish("attention/waiting", { paths: all, front });
}

/// The photo full view or preview-view is waiting to show (#1172): from the ask until its picture loads or fails, however long, and
/// gone when the view closes or moves on. The backend draws it before anything else.
function frontWait() {
  const fv = document.getElementById("fullview");
  if (fv && typeof fullViewIsOpen === "function" && fullViewIsOpen()) {
    return fvShown && (renderPicPending(fv.querySelector(".fv-pic")) || (fullView && fullView.deepLoading)) ? fvShown : null;
  }
  const pv = document.getElementById("preview-view");
  return pv && typeof previewView !== "undefined" && previewView && pvShown && renderPicPending(pv.querySelector(".pv-pic")) ? pvShown : null;
}

/// A stale tile borrows a larger picture of its photo that is already in the page (#699): the preview-view's, which
/// shows the edit. The tile points at the same address and the browser scales it down, so no render and no wait; the
/// real thumbnail replaces it when the render lands (`flushRenderReady`).
function borrowLargerPicture() {
  const pic = typeof previewView !== "undefined" && previewView ? document.querySelector("#preview-view .pv-pic") : null;
  if (!pic || !pic.classList.contains("shown") || !pic.getAttribute("src")) return;
  const key = renderTickKey(previewView.path);
  if (!renderStale.has(key)) return;
  document.querySelectorAll("img.thumb[data-path]").forEach((img) => {
    if (renderTickKey(img.dataset.path) !== key || img.dataset.reuse === "1") return;
    img.dataset.reuse = "1";
    img.src = pic.getAttribute("src");
  });
}

/// Show the spinner on every tile of a stale photo: the drawer's frames, and a stack's cover (its top sheet).
function paintStale(root = document) {
  paintTurned();
  borrowLargerPicture();
  // a stale entry is false (not asked yet), true (asked) or why its draw failed (#1172)
  const paint = (host, path) => {
    const v = renderStale.get(renderTickKey(path));
    const why = typeof v === "string" ? v : "";
    setTileSpin(host, v !== undefined && !why, path, why);
  };
  root.querySelectorAll(".stack-loupe figure[data-path]").forEach((fig) => paint(fig, fig.dataset.path));
  root.querySelectorAll("#library-body .grouping .stack").forEach((stack) => {
    const imgs = stack.querySelectorAll("img.thumb[data-path]");
    const top = imgs[imgs.length - 1];
    if (top) paint(stack, top.dataset.path);
  });
  // every spinner on the page, whichever part of it was just painted
  reportVisibleWaits();
}

/// An edit settled on `path`: draw it again once it has rested (not on every slider frame).
function scheduleRenderRefresh(path) {
  const k = renderTickKey(path);
  renderStale.set(k, false);
  // the rendered picture's address changes with the edit (#834): the big picture on screen asks again at once, under the new
  // address, and keeps the old one until it has loaded (with the "Rendering…" pill meanwhile)
  renderTicks.set("edit:" + k, renderEditTick(path) + 1);
  renderPicturesAsk(path);
  paintStale();
  clearTimeout(renderRefreshTimers.get(k));
  renderRefreshTimers.set(
    k,
    setTimeout(() => {
      renderRefreshTimers.delete(k);
      if (renderStale.has(k)) renderStale.set(k, true);
      // In Develop on this photo, its tile is read straight off Develop's own picture (one small draw and readback, no decode): the tile
      // updates at once. The full render below follows and replaces it (#699). The readback is a fit render into a temporary offscreen
      // target of the windowed viewport, proved pixel-equal to an offscreen export (#852); before that it always failed.
      const inDevelop = typeof currentDevelopPath !== "undefined" && currentDevelopPath && renderTickKey(currentDevelopPath) === k && views.develop.classList.contains("active");
      if (inDevelop) invoke("rendered_tile_from_develop", { path }).catch((e) => slog(`develop tile: ${e}`, "warn"));
      invoke("rendered_refresh", { paths: [path] }).catch(() => {});
    }, RENDER_REFRESH_MS)
  );
}

// ---- the big picture asks again, and says it is coming (#834, #837) --------------------------------------------------

/// Point `pic` (the full view's or the preview view's rendered picture) at `src`. The old picture stays on screen until the new
/// address has loaded: an <img> keeps what it shows while its next src loads. `force` sets it even when it is the address asked
/// for already (a view being shown again waits for its own load event).
function renderPicAsk(pic, src, force = false) {
  if (!pic || (!force && pic.dataset.asked === src)) return false;
  pic.dataset.asked = src;
  delete pic.dataset.loaded;
  delete pic.dataset.failed;
  delete pic.dataset.gone; // it may be back since it was last asked for (#1157)
  pic.src = src;
  return true;
}

/// An edit settled on `path`: the big picture of that photo, if one is on screen, asks for the new address.
function renderPicturesAsk(path) {
  const k = renderTickKey(path);
  const fv = document.getElementById("fullview");
  if (fv && fullViewIsOpen() && fvShown && renderTickKey(fvShown) === k) renderPicAsk(fv.querySelector(".fv-pic"), renderedSrc(fvShown));
  const pv = document.getElementById("preview-view");
  if (pv && previewView && pvShown && renderTickKey(pvShown) === k) renderPicAsk(pv.querySelector(".pv-pic"), renderedSrc(pvShown));
  renderPillSyncViews();
}

// The "Rendering…" pill: shown while the picture on screen is a stand-in and a better one has been asked for.
const RENDER_PILL_AFTER_MS = 150; // a picture that arrives sooner never shows it
/// How long it may stay: none stays for ever. (A test shortens it by setting window.__SL_RENDER_PILL_GIVE_UP_MS.)
const renderPillGiveUpMs = () => window.__SL_RENDER_PILL_GIVE_UP_MS || 20000;

/// Is the picture `pic` asked for still on its way? (asked, and neither loaded nor failed)
const renderPicPending = (pic) => !!pic && !!pic.dataset.asked && pic.dataset.loaded !== pic.dataset.asked && pic.dataset.failed !== pic.dataset.asked;

/// Show or hide the pill of one view: `root` holds `pic`; `path` is the photo shown; `visible` says the view is on screen; `deep` that its
/// full-resolution window is loading; `host` is where the pill sits. It wants to be on while the rendered picture is pending, or the
/// photo's render is out of date after an edit (`renderStale`), or the window is loading; it appears after RENDER_PILL_AFTER_MS, goes the
/// moment none of those holds, and gives up (hides, and says why in the log) after renderPillGiveUpMs.
function renderPillSync(root, pic, path, visible, deep, host) {
  if (!root || !pic) return;
  const want = () => visible && !!path && (renderPicPending(pic) || typeof renderStale.get(renderTickKey(path)) === "boolean" || !!deep);
  const st = root._renderPill || (root._renderPill = { show: 0, giveUp: 0, gaveUp: false });
  const paint = (on) => {
    let pill = (host || root).querySelector(":scope > .render-pill");
    if (!pill && on) {
      pill = document.createElement("div");
      pill.className = "render-pill";
      pill.setAttribute("role", "status");
      pill.textContent = "Rendering\u2026";
      (host || root).appendChild(pill);
    }
    if (pill) {
      pill.classList.toggle("on", on);
      pill.dataset.path = path || ""; // the photo it waits for (the visible-wait report reads it)
    }
    reportVisibleWaits(); // a pill on screen is a visible wait (#985)
  };
  if (!want()) {
    clearTimeout(st.show);
    clearTimeout(st.giveUp);
    st.show = st.giveUp = 0;
    st.gaveUp = false;
    paint(false);
    return;
  }
  if (st.gaveUp) return;
  const pill = (host || root).querySelector(":scope > .render-pill");
  if (!st.show && !(pill && pill.classList.contains("on"))) {
    st.show = setTimeout(() => {
      st.show = 0;
      if (want() && !st.gaveUp) paint(true);
    }, RENDER_PILL_AFTER_MS);
  }
  if (!st.giveUp) {
    st.giveUp = setTimeout(() => {
      st.giveUp = 0;
      if (!want()) return;
      st.gaveUp = true;
      paint(false);
      slog(`"Rendering..." hidden after ${renderPillGiveUpMs() / 1000} s: ${String(path)} still waits for its picture (asked ${pic.dataset.asked ? "yes" : "no"}, stale ${renderStale.has(renderTickKey(path))})`, "warn");
    }, renderPillGiveUpMs());
  }
}

/// Sync the pill of the full view and of the preview view (each is a no-op when it is not on screen).
function renderPillSyncViews() {
  reportVisibleWaits(); // the photo in front may have changed, whatever the pill does (#1172)
  const fv = document.getElementById("fullview");
  if (fv) renderPillSync(fv, fv.querySelector(".fv-pic"), fvShown, fullViewIsOpen(), !!(fullView && fullView.deepLoading), fv);
  const pv = document.getElementById("preview-view");
  if (pv) renderPillSync(pv, pv.querySelector(".pv-pic"), pvShown, !!previewView, false, pv.querySelector(".pv-photo"));
}

if (window.Bus) {
  window.Bus.on("rendered/ready", (p) => p && p.path && onRenderedReady([p.path]));
  window.Bus.on("rendered/failed", (p) => p && p.path && onRenderedFailed(p.path, p.why));
  window.Bus.on("develop.saved", (p) => p && p.path && scheduleRenderRefresh(p.path));
  window.Bus.on("develop.changed", (p) => p && p.path && scheduleRenderRefresh(p.path));
}
