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

// loose-state: which photos have a render as they are now: data.photos, VS8
const renderedSet = new Set(); // renderTickKey of the photos that have a render of their photo as it is now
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
  });
  // A stack's cover is its top sheet.
  root.querySelectorAll("#library-body .grouping .stack").forEach((stack) => {
    const imgs = stack.querySelectorAll("img.thumb[data-path]");
    const top = imgs[imgs.length - 1];
    if (top) stack.classList.toggle("standin", thumbKind(top.dataset.path) === "thumb-embedded");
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
    if (renderStale.get(k) === true) {
      renderStale.delete(k);
      slog(`render ready after an edit: ${repainted.get(k) || 0} tile(s) repainted for ${k.split("/").pop()}`, "info");
    }
  }
  paintStale();
  paintStandins();
}

/// Ask the backend to draw what the open collection is missing, and learn what it already has.
async function startRenderFill(collectionPath) {
  const paths = (typeof groupings !== "undefined" ? groupings : []).flatMap((g) => (g.frames || []).map((f) => f.path));
  if (!paths.length) return;
  try {
    const have = await invoke("rendered_have", { paths });
    for (const p of have || []) renderedSet.add(renderTickKey(p));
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
// loose-state: photos whose render is out of date: data.photos, VS8
const renderStale = new Map();

function setTileSpin(host, on) {
  let spin = host.querySelector(":scope > .tile-spin");
  if (on && !spin) {
    spin = document.createElement("span");
    spin.className = "tile-spin";
    spin.setAttribute("aria-hidden", "true");
    host.appendChild(spin);
  } else if (!on && spin) spin.remove();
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
  borrowLargerPicture();
  root.querySelectorAll(".stack-loupe figure[data-path]").forEach((fig) => setTileSpin(fig, renderStale.has(renderTickKey(fig.dataset.path))));
  root.querySelectorAll("#library-body .grouping .stack").forEach((stack) => {
    const imgs = stack.querySelectorAll("img.thumb[data-path]");
    const top = imgs[imgs.length - 1];
    if (top) setTileSpin(stack, renderStale.has(renderTickKey(top.dataset.path)));
  });
}

/// An edit settled on `path`: draw it again once it has rested (not on every slider frame).
function scheduleRenderRefresh(path) {
  const k = renderTickKey(path);
  renderStale.set(k, false);
  paintStale();
  clearTimeout(renderRefreshTimers.get(k));
  renderRefreshTimers.set(
    k,
    setTimeout(() => {
      renderRefreshTimers.delete(k);
      if (renderStale.has(k)) renderStale.set(k, true);
      // In Develop on this photo, its tile is read straight off Develop's own picture (one small draw and readback,
      // no decode): the tile updates at once. The full render below follows and replaces it (#699).
      const inDevelop = typeof currentDevelopPath !== "undefined" && currentDevelopPath && renderTickKey(currentDevelopPath) === k && onScreen("develop");
      if (inDevelop) invoke("rendered_tile_from_develop", { path }).catch((e) => slog(`develop tile: ${e}`, "warn"));
      invoke("rendered_refresh", { paths: [path] }).catch(() => {});
    }, RENDER_REFRESH_MS)
  );
}

if (window.Bus) {
  window.Bus.on("rendered/ready", (p) => p && p.path && onRenderedReady([p.path]));
  window.Bus.on("develop.saved", (p) => p && p.path && scheduleRenderRefresh(p.path));
  window.Bus.on("develop.changed", (p) => p && p.path && scheduleRenderRefresh(p.path));
}
