// Storylight UI shell: the window chrome, the health pill and the Tasks panel, screen navigation,
// the Import screen and the Settings dialog. Library, Develop and Analysis have their own files.
const { invoke } = window.__TAURI__.core;
const { open } = window.__TAURI__.dialog;
const { listen } = window.__TAURI__.event;

/// Ask a yes/no question; resolves true only for an explicit OK. Shared with
/// library.js. Any failure answers no: a question that guards something
/// destructive must never default to yes.
async function askUser(message, { title = "Storylight", kind = "warning", okLabel, cancelLabel } = {}) {
  try {
    return (await window.__TAURI__.dialog.confirm(message, { title, kind, okLabel, cancelLabel })) === true;
  } catch (e) {
    Bus.send("ui.log.add", { level: "error", msg: `askUser failed, answering no: ${e}` });
    return false;
  }
}
// The dialog plugin's window.confirm is an async function over a command the plugin no longer
// has: it returns a Promise, which is truthy, so `if (!confirm(..)) return` would proceed
// without asking, and then rejects. window.confirm is therefore replaced: a call is logged and
// answers no. Use askUser.
window.confirm = (message) => {
  Bus.send("ui.log.add", { level: "error", msg: `window.confirm called (answering no; use askUser): ${String(message).slice(0, 80)}` });
  return false;
};

const $ = (id) => document.getElementById(id);
// "1 photo" / "2 photos". Shared with library.js (classic scripts, one global
// scope). Keeps counts from reading "1 photos".
function plural(n, word) {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}
const esc = (s) =>
  String(s).replace(/[&<>"']/g, (c) =>
    ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c])
  );

/// Set the OS window title to say where you are.
///
/// The title bar is the one piece of chrome that costs no layout, which makes it the right
/// home for "which photo is open". It shows in the taskbar and Alt-Tab too, so the app can say
/// which frame is open without being focused.
///
/// The app name comes first, then the page from general to specific. In developer
/// mode the build goes last: `main@a060077+ · built 2026-09-13 11:36` (the git branch and
/// short hash, `+` when the tree was dirty, and the build time in local time).
function windowTitleFor(parts, devMode, info) {
  const title = ["Storylight", ...parts.filter(Boolean)].join(" — ");
  if (!devMode || !info) return title;
  const when = info.epoch ? new Date(info.epoch * 1000) : null;
  const pad = (n) => String(n).padStart(2, "0");
  const built = when ? ` · built ${when.getFullYear()}-${pad(when.getMonth() + 1)}-${pad(when.getDate())} ${pad(when.getHours())}:${pad(when.getMinutes())}` : "";
  return `${title} — ${[info.branch, info.hash].filter(Boolean).join("@")}${built}`;
}

// loose: the title last set, to skip a repeat write
let lastWindowTitle = "";
// (titleParts, the window title's parts, is view.titleParts)
// (devModeOn, set by applyDevMode in ui/devboard.js, is data.app.devModeOn)
function setWindowTitle(...parts) {
  titleParts = parts.filter(Boolean);
  refreshWindowTitle();
}

/// Send the title again: the page has not changed, but the developer-mode setting or
/// the build identity has.
function refreshWindowTitle() {
  const title = windowTitleFor(titleParts, devModeOn, buildInfo);
  if (title === lastWindowTitle) return; // stepping frames fires this a lot
  lastWindowTitle = title;
  invoke("set_window_title", { title }).catch(() => {});
}

/// File version per path — the frame's `mtime` (seconds), which a frame from a
/// scan carries; a frame read back from the catalog has none and falls back to its
/// `epoch`. (A scan's epoch is the capture time, which an edit does not change.)
/// Used only to version the thumbnail URL below; unknown paths simply get no version.
// loose: a cache of backend answers, rebuilt when asked: not view or data
const thumbVersions = new Map();

/// Record the versions of a batch of frames (anything with `path` and `mtime` or `epoch`).
/// Called wherever a frame list lands, so `thumbSrc` can stay a plain
/// path-in/URL-out helper instead of every caller having to thread a version
/// it mostly doesn't have.
function noteThumbVersions(frames) {
  if (!frames) return;
  for (const f of frames) {
    const v = f && (f.mtime || f.epoch);
    if (v == null || !f.path) continue;
    const k = pathKey(f.path);
    if (thumbVersions.get(k) !== v) {
      thumbVersions.set(k, v);
      thumbVersionsEpoch++;
    }
  }
}
/// Counts the changes to thumbVersions, so a drawing that depends on thumbSrc (a stack card's pictures) can tell its URLs are as they were.
// loose: a timer or a request token: bookkeeping for one async job, not state
let thumbVersionsEpoch = 0;

/// Thumbnail URL on the thumb:// protocol (the webview addresses it as
/// http://thumb.localhost/). The on-disk JPEG cache serves it; the browser's
/// image cache handles eviction. Interpolated into HTML, so pass through esc()
/// there — the URL contains "&".
///
/// `v` is the file's mtime. The response is served `immutable`, and the
/// webview's per-document image cache dedups by URL for the life of the page —
/// which never reloads — so without a version in the URL a file that changes on
/// disk keeps showing its old thumbnail for the whole session even though our
/// own disk cache (keyed by path+mtime+size) has already regenerated it.
/// Backend side the extra parameter is ignored, so an unversioned URL still
/// works.
const thumbSrc = (path, px = tileDefaultPx(), blur = false) => {
  const v = thumbVersions.get(pathKey(path));
  const r = renderTicks.get(renderTickKey(path));
  // the path in its one spelling (the backend's canon): the same photo from the catalog or from a scan is one address, so one
  // cache entry (#264)
  return `http://thumb.localhost/?path=${encodeURIComponent(pathKey(path))}&px=${px}${v != null ? `&v=${v}` : ""}${r ? `&r=${r}` : ""}${blur ? "&blur=1" : ""}`;
};

// ---- a tile picture that did not come (#841) ------------------------------------------------------------------------------
// The merged HDR DNG's tile stayed blank for hours (JW, 2026-11-01): the backend had made its thumbnails within half a second of the
// file being written (the cache has them, they decode), yet the page never showed one, and nothing in the log said so. An <img> that fails
// (a 404, a file that was locked a moment) shows as nothing, and the webview keeps a failed address for the page's life, so the tile never
// asks again. Now the failure is logged, once per address, and the tile asks again under a fresh one (`&t=n`, which the backend ignores) after a
// moment, up to THUMB_RETRIES times; the log says when a retry brought the picture.
const THUMB_RETRIES = 2;
const THUMB_RETRY_MS = 1500;
const thumbName = (src) => {
  try {
    return decodeURIComponent(/[?&]path=([^&]*)/.exec(src)[1]).split("/").pop();
  } catch (e) {
    return String(src).slice(-40);
  }
};
document.addEventListener("error", (e) => {
  const img = e.target;
  if (!(img instanceof HTMLImageElement) || !img.classList.contains("thumb")) return;
  const src = img.getAttribute("src") || "";
  if (!src.startsWith("http://thumb.localhost/")) return;
  const tried = +img.dataset.thumbRetry || 0;
  const px = (/[?&]px=(\d+)/.exec(src) || [])[1];
  if (tried >= THUMB_RETRIES) {
    slog(`tile picture failed to load after ${tried} more ask(s): ${thumbName(src)} @${px}px`, "error");
    return;
  }
  slog(`tile picture failed to load: ${thumbName(src)} @${px}px; asking again in ${THUMB_RETRY_MS} ms`, "warn");
  setTimeout(() => {
    if (!img.isConnected || img.getAttribute("src") !== src) return; // the tile moved on to another address by itself
    img.dataset.thumbRetry = String(tried + 1);
    img.src = src.replace(/&t=\d+/, "") + `&t=${tried + 1}`;
  }, THUMB_RETRY_MS);
}, true);
document.addEventListener("load", (e) => {
  const img = e.target;
  if (!(img instanceof HTMLImageElement) || !img.dataset.thumbRetry) return;
  slog(`tile picture came after ${img.dataset.thumbRetry} more ask(s): ${thumbName(img.getAttribute("src") || "")}`, "info");
  delete img.dataset.thumbRetry;
}, true);

// ---- face-aware crops (#758) ---------------------------------------------------------------------------------------
// Wherever a thumbnail is cropped to fill a box (`object-fit: cover`), the crop window is placed so the eyes in the photo
// are inside it, then the faces, then the heads, using the detections already stored. The rule is `cropFocus`, one pure
// function; the rest finds the thumbnails, asks the backend for what is stored, and sets `object-position`. A photo with
// nothing stored crops as its CSS says, and is looked at again when something arrives.

/// The `object-position` (percent x and y) that keeps what `hints` holds inside the window an `object-fit: cover` crop
/// leaves, for a picture of aspect `imgAspect` (w/h) in a box of `boxAspect`; null when nothing is cropped on either
/// axis or the hints give nothing to keep. Never moves the picture out of its box: only the window slides, along the
/// axis that is cropped. Priority, as many of each as fit: the eyes (largest face first), then the faces (largest first),
/// then the heads (the top of a person's box).
function cropFocus(hints, imgAspect, boxAspect) {
  if (!hints || !(imgAspect > 0) || !(boxAspect > 0)) return null;
  const horizontal = imgAspect > boxAspect * 1.001; // wider than the box: the sides are cut
  const vertical = imgAspect < boxAspect / 1.001; // taller than the box: the top and bottom are cut
  if (!horizontal && !vertical) return null;
  const axis = horizontal ? 0 : 1;
  const win = horizontal ? boxAspect / imgAspect : imgAspect / boxAspect; // the visible share of that axis
  const lo = (b) => b[axis];
  const hi = (b) => b[axis + 2];
  const margin = win * 0.15; // some forehead, some cheek around an eye
  const wanted = [];
  for (const e of hints.eyes || []) wanted.push([e[axis] - margin, e[axis] + margin]);
  for (const f of hints.faces || []) wanted.push([lo(f), hi(f)]);
  for (const p of hints.persons || []) {
    const top = lo(p), size = hi(p) - lo(p);
    // vertical crop: the head is at the top of the box; horizontal: the middle of the box stands for the person
    wanted.push(axis === 1 ? [top, top + Math.min(size, 0.18 * size + 0.02)] : [lo(p) + size / 2 - 0.02, lo(p) + size / 2 + 0.02]);
  }
  let from = Infinity, to = -Infinity;
  for (const [a, b] of wanted) {
    const nf = Math.min(from, a), nt = Math.max(to, b);
    if (nt - nf <= win + 1e-9) { from = nf; to = nt; } // fits with what is already kept: keep it too
  }
  if (!isFinite(from)) {
    // not even one thing fits whole (a face taller than the window): centre on the first and largest
    const first = wanted[0];
    if (!first) return null;
    from = first[0]; to = first[1];
  }
  const start = Math.min(1 - win, Math.max(0, (from + to) / 2 - win / 2)); // where the window begins, 0..1-win
  const pct = win >= 1 ? 50 : (start / (1 - win)) * 100;
  return horizontal ? { x: pct, y: 50 } : { x: 50, y: pct };
}

// loose: a cache of backend answers, rebuilt when asked: not view or data
const cropHintsOf = new Map(); // path key -> hints, or null when none were stored when last asked (kept for the session)
// loose: a queue or set of work in flight: bookkeeping, not state
const cropAsked = new Set(); // path keys whose answer is in or on its way
// loose: the thumbnails in the page that are cropped: DOM bookkeeping
const cropImgs = new Set(); // the thumbnails in the page that crop
// loose: a queue or set of work in flight: bookkeeping, not state
const cropWaiting = new Set(); // the ones held back (invisible) until their hints arrive or CROP_WAIT_MS pass
const CROP_WAIT_MS = 150;
// loose: a timer or a request token: bookkeeping for one async job, not state
let cropAskQueued = false;
// loose: a timer or a request token: bookkeeping for one async job, not state
let cropReleaseTimer = null;

/// The path key a `thumb://` address was made for (`thumbSrc`), or null for any other picture.
function cropKeyOf(src) {
  const m = /^http:\/\/thumb\.localhost\/\?path=([^&]+)/.exec(src || "");
  if (!m) return null;
  try { return decodeURIComponent(m[1]); } catch (e) { return null; }
}

/// Where a photo with NOTHING stored is cropped from (#758): a portrait photo in a box wider or squarer than it is takes
/// its upper part, since faces sit there far more often than in the middle; a landscape photo stays centred. When
/// detections arrive the real hint replaces it. Null leaves the CSS as it is.
function cropFallback(imgAspect, boxAspect) {
  if (!(imgAspect > 0) || !(boxAspect > 0)) return null;
  return imgAspect < 1 && imgAspect < boxAspect / 1.001 ? { x: 50, y: 25 } : null;
}

/// Place one thumbnail's crop window (does nothing until it has loaded and its hints, or their absence, are known).
function applyCropFocus(img) {
  const key = cropKeyOf(img.getAttribute("src"));
  if (!key || !cropHintsOf.has(key) || img.dataset.noCropFocus) return;
  // not loaded: nothing to place yet (its load comes back here). Said before anything that reads layout: a page can hold thousands of these (#1136)
  if (!img.naturalWidth) { img.style.objectPosition = ""; return; }
  if (getComputedStyle(img).objectFit !== "cover") return;
  const imgAspect = img.naturalWidth / img.naturalHeight, boxAspect = img.clientWidth / img.clientHeight;
  const hints = cropHintsOf.get(key);
  const pos = hints ? cropFocus(hints, imgAspect, boxAspect) : cropFallback(imgAspect, boxAspect);
  img.style.objectPosition = pos ? `${pos.x.toFixed(1)}% ${pos.y.toFixed(1)}%` : "";
}

/// Show the thumbnails held back (their hints are in, or the wait is over).
function releaseCropWaiting() {
  clearTimeout(cropReleaseTimer);
  cropReleaseTimer = null;
  for (const img of cropWaiting) {
    applyCropFocus(img);
    img.classList.remove("crop-wait");
  }
  cropWaiting.clear();
}

/// Ask the backend, in one batch, for the hints of the thumbnails not asked about yet. Only the ones that came since the last ask are walked
/// (`pending`): a page can hold thousands, and walking them all for every batch held it (#1136).
function askCropHints() {
  cropAskQueued = false;
  const { pending, inFlight } = askCropHints;
  const keys = [];
  for (const img of pending) {
    if (keys.length >= 400) break; // the rest go in the next batch
    pending.delete(img);
    if (!img.isConnected) { cropImgs.delete(img); cropWaiting.delete(img); continue; }
    const key = cropKeyOf(img.getAttribute("src"));
    if (!key) continue;
    if (inFlight.has(key)) { inFlight.get(key).push(img); continue; } // placed when that answer comes
    if (cropAsked.has(key)) { applyCropFocus(img); continue; }
    if (getComputedStyle(img).objectFit !== "cover") { // shown whole: nothing to place
      cropImgs.delete(img);
      img.classList.remove("crop-wait");
      cropWaiting.delete(img);
      continue;
    }
    keys.push(key);
    inFlight.set(key, [img]);
  }
  if (pending.size) queueCropAsk();
  // the ones that left the page are dropped each time the set has doubled: cheap over any number of them
  if (cropImgs.size > 2 * askCropHints.kept) {
    for (const img of cropImgs) if (!img.isConnected) { cropImgs.delete(img); cropWaiting.delete(img); }
    askCropHints.kept = Math.max(100, cropImgs.size);
  }
  if (!keys.length) { releaseCropWaiting(); return; }
  for (const k of keys) cropAsked.add(k);
  const place = () => {
    for (const k of keys) {
      for (const img of inFlight.get(k) || []) applyCropFocus(img);
      inFlight.delete(k);
    }
    releaseCropWaiting();
  };
  Bus.request("crop.hints.get", { paths: keys })
    .then((r) => r.hints)
    .then((found) => {
      for (const k of keys) cropHintsOf.set(k, (found && found[k]) || null);
      place();
    })
    .catch(place);
}
askCropHints.pending = new Set(); // thumbnails to look at in the next ask
askCropHints.inFlight = new Map(); // path key asked and not yet answered -> the thumbnails to place when it is
askCropHints.kept = 100; // how many were in the page when the gone ones were last dropped

function queueCropAsk() {
  if (cropAskQueued) return;
  cropAskQueued = true;
  Promise.resolve().then(askCropHints); // right after the images that were just added, before they have loaded
}

/// Start watching a thumbnail (an `img` whose address is a `thumb://` one): it is placed when it loads and when hints
/// arrive. One whose hints are not known yet stays invisible for at most CROP_WAIT_MS, so a face never slides into place
/// after the picture has been seen.
function trackCropImg(img) {
  const key = cropKeyOf(img.getAttribute("src"));
  if (cropImgs.has(img) || !key) return;
  cropImgs.add(img);
  img.addEventListener("load", () => {
    const now = cropKeyOf(img.getAttribute("src")); // a picture given another photo's address is asked about then
    if (now && !cropHintsOf.has(now)) { askCropHints.pending.add(img); queueCropAsk(); }
    applyCropFocus(img);
  });
  askCropHints.pending.add(img);
  if (!cropAsked.has(key)) {
    img.classList.add("crop-wait");
    cropWaiting.add(img);
    if (!cropReleaseTimer) cropReleaseTimer = setTimeout(releaseCropWaiting, CROP_WAIT_MS);
  } else if (cropHintsOf.has(key)) {
    applyCropFocus(img);
  }
  if (img.complete && img.naturalWidth) applyCropFocus(img);
  queueCropAsk();
}

// Only the views that draw thumbnails are watched: the grid, Home, the palette and the drawer (which is added to the library
// view). Pictures shown whole (winnow-view, preview-view, full-view) are not cropped and are skipped when asked about.
const cropObserver = new MutationObserver((records) => {
  for (const r of records) {
    for (const n of r.addedNodes) {
      if (n.nodeType !== 1) continue;
      if (n.tagName === "IMG") trackCropImg(n);
      else for (const img of n.querySelectorAll("img")) trackCropImg(img);
    }
  }
});
for (const id of ["view-home", "view-library", "palette"]) {
  const el = document.getElementById(id);
  if (el) cropObserver.observe(el, { childList: true, subtree: true });
}
// the box changes shape with the window: the window slides again
// loose: a timer or a request token: bookkeeping for one async job, not state
let cropResizeTimer = null;
window.addEventListener("resize", () => {
  clearTimeout(cropResizeTimer);
  cropResizeTimer = setTimeout(() => { for (const img of cropImgs) applyCropFocus(img); }, 150);
});
// A photo's detections arrived (the quality pass's per-photo fact, or its done fact): ask again for the thumbnails of that
// photo (of that collection, on done) that had none. There is no clock: nothing is asked twice otherwise.
function cropHintsArrived(collection, filenames) {
  const prefix = pathKey(collection) + "/";
  const wanted = filenames ? new Set(filenames.map((f) => pathKey(prefix + f))) : null;
  for (const k of [...cropAsked]) {
    if (cropHintsOf.get(k) || !k.startsWith(prefix) || (wanted && !wanted.has(k))) continue;
    cropAsked.delete(k);
  }
  for (const img of cropImgs) {
    const key = cropKeyOf(img.getAttribute("src"));
    if (key && !cropAsked.has(key)) askCropHints.pending.add(img);
  }
  queueCropAsk();
}
if (window.Bus) window.Bus.on("quality/ranked", (p) => {
  if (!p || !p.collection) return;
  if (p.frames) cropHintsArrived(p.collection, Object.keys(p.frames));
  else if (p.done) cropHintsArrived(p.collection, null);
});

/// How many times a photo's render has landed this session (#645): part of its tile's address, so
/// a new render is a new address and the webview's per-address image cache cannot hold the old one.
// loose: a cache of backend answers, rebuilt when asked: not view or data
const renderTicks = new Map();
/// The key a path has everywhere in the app: the backend's `pathkey::canon` (slashes forward, no trailing slash,
/// ASCII capitals lowercased and nothing else). JavaScript's toLowerCase also lowercases É, Ö, Å, so a key made
/// with it never matches the catalog's for a folder like "Évora" (#266). Every map keyed by a path and every
/// comparison of two paths goes through this.
function pathKey(path) {
  const trimmed = String(path || "").replace(/\\/g, "/").replace(/\/+$/, "");
  // A bare drive root keeps its separator ("e:/"), as pathkey::canon does: "e:" is not a path.
  const key = /^[A-Za-z]:$/.test(trimmed) ? trimmed + "/" : trimmed;
  return key.replace(/[A-Z]/g, (c) => c.toLowerCase());
}
const renderTickKey = (path) => pathKey(path);
/// How many times a photo's EDIT has settled this session (#834), kept in the same map as the render ticks under `edit:<key>`
/// (no new state). It is part of the rendered picture's address (`renderedSrc`): the response is served `immutable` and the
/// webview dedups images by address for the life of the page, so an address that does not change when the edit does keeps showing
/// the picture from before the crop. A new edit is a new address, and asking for it draws the photo as it is now.
const renderEditTick = (path) => renderTicks.get("edit:" + renderTickKey(path)) || 0;
/// The address's version is `<this launch>.<edit count>` and is on EVERY rendered address, edited or not (the Code Reviewer's restart
/// note on #834): the edit count restarts at 0 each launch, so on its own `&e=1` would name a different picture in a later launch, and an
/// unversioned address could be served from the webview's disk cache from a launch before the crop. A launch stamp in front makes
/// every launch's addresses its own: nothing carries over from an earlier one (the server's render cache answers the first ask at once).
const RENDER_LAUNCH = Date.now().toString(36);
const renderEditVersion = (path) => `&e=${RENDER_LAUNCH}.${renderEditTick(path)}`;

// A tile asks for a picture at least as large as it is drawn, on this screen (#645 step 0: the
// drawer's tiles are about 430 x 640 CSS px and were being given the 320 px thumbnail, which
// looked blurry enough that JW could not pick from them). The sizes the thumbnail cache holds
// (ingest THUMB_SIZES), then the 2560 px rendered picture above the largest.
const THUMB_SIZES = [200, 256, 320, 420, 640, 1024];
const THUMB_FLOOR = 320; // no tile asks for less: the sizes in use stay few

/// The smallest thumbnail size covering a `cssW` x `cssH` tile at `dpr` device pixels per CSS
/// pixel (the long edge decides: a thumbnail is sized by its long edge); 0 when even the largest
/// is too small and the rendered picture is the one to ask for. 320 when the size is unknown.
function thumbPxFor(cssW, cssH, dpr = window.devicePixelRatio || 1) {
  const need = Math.max(cssW, cssH) * dpr;
  if (!(need > 0)) return THUMB_FLOOR;
  for (const s of THUMB_SIZES) if (s >= need) return s;
  return 0;
}

/// What a grid tile (a stack card, about 210 CSS px) asks for on this screen.
const tileDefaultPx = () => Math.max(THUMB_FLOOR, thumbPxFor(220, 220));

/// The address of a tile's picture at thumbnail size `px`, or the rendered picture for 0.
const tileSrc = (path, px) => (px ? thumbSrc(path, px) : renderedSrc(path));

/// Point a tile's <img> at the size its drawn size needs. True when that changed its address.
function fitTileImg(img, path, cssW, cssH) {
  if (!img || !path || !(cssW > 0) || !(cssH > 0)) return false;
  const px = thumbPxFor(cssW, cssH);
  const want = px === 0 ? 0 : Math.max(px, THUMB_FLOOR);
  if (img.dataset.px === String(want)) return false;
  img.dataset.px = String(want);
  img.src = tileSrc(path, want);
  return true;
}

// The wait before anything that shouldn't kick off during the app's own initial
// bootstrap (e.g. a fast collection streaming its first few partials before
// the screen has visually settled) — the "flying" stack-merge animation
// waits `flyAnimationDelayMs` past the screen-drawn mark before animating
// (flyAnimationsReady below, used by renderCollectionLive in library.js). Tunable at
// runtime (e.g. from devtools); there is no settings UI for it.
// loose: a tuning constant that a test shortens
let flyAnimationDelayMs = 500;
// loose: when the screen was first drawn: a timing report
let screenDrawnAt = document.readyState === "complete" ? performance.now() : null;
if (screenDrawnAt == null) {
  window.addEventListener("load", () => (screenDrawnAt = performance.now()), { once: true });
}
function flyAnimationsReady() {
  return screenDrawnAt != null && performance.now() - screenDrawnAt >= flyAnimationDelayMs;
}

// Placeholder shimmer removal. load/error don't bubble, so these are
// capture-phase listeners registered once for every current and future thumb.
document.addEventListener(
  "load",
  (e) => {
    // A real picture arrived — drop the waiting shimmer and any earlier
    // failed-state so the image shows clean.
    if (e.target.matches?.("img.thumb")) e.target.classList.remove("ph", "bad", "unsupported");
  },
  true
);
document.addEventListener(
  "error",
  (e) => {
    // A thumb:// load failed. Two cases, told apart by the file's extension:
    //   - a format we don't support (a DNG: Storylight does not claim DNG
    //     support, and the pixels of Lightroom's JPEG XL HDR DNGs cannot be
    //     decoded): a labelled placeholder with a tooltip that says so.
    //     Permanent, so it doesn't shimmer.
    //   - anything else (an unplugged card, a transient 404): the neutral "?"
    //     card, which can still come good on a later re-render.
    // Either way keep the src — a 404 isn't cached, so a re-render retries.
    const img = e.target;
    if (!img.matches?.("img.thumb")) return;
    img.classList.remove("ph");
    let path = img.dataset.path || "";
    if (!path) {
      try { path = new URL(img.src).searchParams.get("path") || ""; } catch (_) {}
    }
    if (path.split(".").pop().toLowerCase() === "dng") {
      img.dataset.ext = "DNG";
      img.title = "Storylight doesn't support this file format";
      img.classList.add("unsupported");
    } else {
      img.classList.add("bad");
    }
  },
  true
);

// ---- diagnostics -------------------------------------------------------
// Forward discrete UI actions (and any error) to the Rust logger, which files
// them under the `ui` bucket. Fire-and-forget: logging must never block or throw
// into the UI. Keep calls to real user actions — never per-pointer-move.
function slog(msg, level = "info") {
  try { Bus.send("ui.log.add", { level, msg }); } catch (_) {}
  if (level === "error") console.error(msg);
  else if (level === "warn") console.warn(msg);
}
window.addEventListener("error", (e) => {
  slog(`JS error: ${e.message} @ ${(e.filename || "").split(/[\\/]/).pop()}:${e.lineno}:${e.colno}`, "error");
});
window.addEventListener("unhandledrejection", (e) => {
  const r = e.reason;
  slog(`unhandled rejection: ${r && r.message ? r.message : r}`, "error");
});

// The header System Health pill: the latest whole-machine score, coloured by
// the shared SLScore mapping (ui/score.js). Fed by the health monitor's live
// `health://tick` (every ~1.5s, its own event so the bus stays milestone-only).
// Three significant figures: 3.0182 → "3.02", 4 → "4.00", 0.3428 → "0.343".
function formatScore(s) {
  return Number(s).toPrecision(3);
}

// loose: the last health report heard: a timing report
let lastHealthTick = null;

/// The one plain line for when the machine is what holds work up ("Waiting: the computer is busy (processor at 95%)."), from the
/// health tick, which takes it from the one helper in the backend (metrics Health::wait_line); "" when the machine is healthy. The
/// Analysis skeleton, the Tasks panel's held rows and the Import screen all show this, so the words cannot drift (#535, #793).
function machineWaitLine() {
  return (lastHealthTick && lastHealthTick.waitLine) || "";
}

/// The lines the machine had for the last hour, one per health tick that had one, so the dev board can say what a request that is
/// already over was waiting on (#802). The words are [`machineWaitLine`]'s own, taken from the same tick.
const machineWaitHistory = (() => {
  const log = []; // {at (unix seconds), line}
  const keep = 3600;
  return {
    note(h, nowSeconds) {
      const now = nowSeconds == null ? Date.now() / 1000 : nowSeconds;
      if (h && h.waitLine) log.push({ at: now, line: h.waitLine });
      while (log.length && log[0].at < now - keep) log.shift();
    },
    /// What the machine said while a request was in flight (`from` to `to`, unix seconds), or "": the first line a health tick (every
    /// second and a half) had in that time, with a tick's width either side. Healthy through the whole request: nothing.
    during(from, to) {
      const hit = log.find((w) => w.at >= from - 1.5 && w.at <= to + 1.5);
      return hit ? hit.line : "";
    },
  };
})();

/// Put `line` in a small note right after `anchor` (made on first use), hidden when `line` is empty.
function setWaitNoteAfter(anchor, role, line) {
  let el = anchor.nextElementSibling;
  if (!el || el.dataset.role !== role) {
    if (!line) return;
    el = document.createElement("div");
    el.className = "an-wait";
    el.dataset.role = role;
    el.setAttribute("role", "status");
    anchor.after(el);
  }
  el.textContent = line;
  el.hidden = !line;
}

/// The Import screen (#793): while a copy or a verify is running and the machine is the hold-up, the same line shows under its progress;
/// with a healthy machine, or nothing running, there is none.
function refreshImportWaitLines() {
  const line = machineWaitLine();
  document.querySelectorAll(".event").forEach((root) => {
    const note = root.querySelector(".progress-note");
    const copying = !!note && note.style.display === "block" && root.querySelector(".progress-block")?.style.display === "block";
    if (note && (copying || (note.nextElementSibling && note.nextElementSibling.dataset.role === "copy-wait"))) {
      setWaitNoteAfter(note, "copy-wait", copying ? line : "");
    }
    const verifying = root.querySelector('[data-role="verifying"]');
    if (verifying) setWaitNoteAfter(verifying, "verify-wait", line);
  });
}

// The last time the screen froze for 2 s or more, kept ten minutes by the backend and sent with each health tick (#960). The wording is
// one place, placeholder until JW rules: "The screen froze for 3.2 s at 10:41". Never "page"; shown in the pill's hover text and the Tasks
// panel, never as a line in or beside the pill (it would change the pill's size). "while a dialog was open" (#1013) when a native dialog stopped the page: placeholder too.
function freezeLine(f) {
  if (!f || typeof f.ms !== "number" || typeof f.endedMs !== "number") return "";
  const at = new Date(f.endedMs - f.ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  return `The screen froze for ${(f.ms / 1000).toFixed(1)} s at ${at}${f.dialog ? " while a dialog was open" : ""}`;
}
function updateHealthPill(h) {
  lastHealthTick = h;
  WaitCard.check(); // the waiting card looks at what waits, on the tick the page already gets (#970)
  machineWaitHistory.note(h);
  if (typeof refreshAnalysisWaitLine === "function") refreshAnalysisWaitLine(); // a measuring skeleton shows the machine's line (#535)
  refreshImportWaitLines();
  const tasksPanel = $("tasks-panel");
  if (tasksPanel && !tasksPanel.hidden && tasksList.some((t) => t.waiting)) renderTasksPanel(); // a held row shows the line as it changes (#793)
  const pill = $("health-pill");
  const dot = $("health-dot");
  const num = $("health-num");
  if (!pill || !dot || !num) return;
  const score = h && typeof h.score === "number" ? h.score : null;
  // The dropdown and the tooltip follow every tick, readable or not (SHL-60: they used to keep the
  // last readable numbers when the score became unreadable).
  if (!$("health-dropdown").hidden) renderHealthDropdown();
  // Tooltip: which subsystem is dragging the score down (the score is the worst).
  const m = h && h.health;
  const grade = (sub) => (sub && sub.score && typeof sub.score.points === "number" ? sub.score.points.toFixed(1) : "—");
  const label = $("health-label");
  if (label) {
    label.title =
      "Whole-machine health = the worst subsystem (0 worst … 4 best)\n" +
      `CPU ${grade(m && m.processor)} · Memory ${grade(m && m.memory)} · Storage ${grade(m && m.disk_free)} · Graphics memory ${grade(m && m.vram_pressure)}` +
      (freezeLine(h && h.lastFreeze) ? `\n${freezeLine(h.lastFreeze)}` : "");
  }
  if (label && h && h.gpuStuck) label.title = `${h.gpuStuck}\n${label.title}`;
  if (score == null) {
    // Nothing readable (e.g. every subsystem Unknown) — neutral placeholder.
    num.textContent = "—";
    dot.style.background = "";
    pill.style.borderColor = "";
    return;
  }
  num.textContent = `${formatScore(score)} / 4`;
  const c = window.SLScore.color(h.gpuStuck ? 0 : score); // red while the graphics driver is not answering (#1165)
  dot.style.background = c;
  pill.style.borderColor = c;
}
listen("health://tick", (ev) => {
  updateHealthPill(ev.payload);
  Diag.health(ev.payload);
});

// The "background work is on hold" banner. Chores never run while the resource
// they need is red (tasks::throttle_for, JW 2026-08-23). When work is waiting, the tick
// carries `redNotice: true` and `redReason`: "disk" (the disk is nearly full,
// at once) or "busy" (low on resources for 15 minutes). Dismissable; a dismissal
// lasts until the notice has stayed clear for RED_NOTICE_REARM_MS, or a
// different reason comes up, so a brief clear doesn't bring it straight back.
/// The #banners notices are warnings in the status card now (#1029 S3): one owner, one entry per notice. `on` puts it (with its `actions`, each a
/// stable object so a repeat call changes nothing), off takes it away.
function setNotice(id, on, text, actions, extra) {
  if (on) StatusModel.put({ id: `notice:${id}`, kind: "warning", state: "running", owner: "notices", text, actions, ...extra });
  else StatusModel.drop(`notice:${id}`);
}
const RED_NOTICE_TEXT = {
  disk: "Disk is nearly full, can't continue.",
  busy: "FYI: machine has been low on resources for 15 minutes. I won't do needed background work until it's better.",
};
const RED_NOTICE_REARM_MS = 10 * 60 * 1000;
// (redNoticeDismissed, the reason the user dismissed, if any, is view.prefs.redNoticeDismissed)
// loose: a timer or a request token: bookkeeping for one async job, not state
let redNoticeClearSince = null; // when the notice last went clear, while dismissed
const RED_NOTICE_ACTIONS = [{
  label: "Dismiss",
  title: "Dismiss (it comes back if the problem returns after clearing for 10 minutes)",
  onclick: () => {
    redNoticeDismissed = (StatusModel.get("notice:red") || {}).reason === "disk" ? "disk" : "busy"; // the entry on screen says which reason it is
    setNotice("red", false);
  },
}];
function updateRedNotice(h, now = Date.now()) {
  const on = !!(h && h.redNotice);
  const reason = on ? (h.redReason === "disk" ? "disk" : "busy") : null;
  if (reason) redNoticeClearSince = null;
  else if (redNoticeClearSince === null) redNoticeClearSince = now;
  const rearmed = !reason && now - redNoticeClearSince >= RED_NOTICE_REARM_MS;
  if ((reason && reason !== redNoticeDismissed) || rearmed) redNoticeDismissed = null;
  setNotice("red", on && redNoticeDismissed === null, RED_NOTICE_TEXT[reason] || "", RED_NOTICE_ACTIONS, { reason });
}
listen("health://tick", (ev) => updateRedNotice(ev.payload));
// The graphics driver stopped answering and previews are no longer drawn (#1165): the backend's words, while it stands
function updateStuckNotice(h) {
  setNotice("stuck", !!(h && h.gpuStuck), h && h.gpuStuck, []);
}
listen("health://tick", (ev) => updateStuckNotice(ev.payload));

// Sidecars Storylight could not write (a locked card, a read-only share): Lightroom will not see those picks
// and edits until it can, so say so (#331). The backend announces the count when it changes, with up to three
// folders; 0 clears it. Dismissable until more fail.
// (sidecarNoticeDismissed, the count the user dismissed, is view.prefs.sidecarNoticeDismissed)
const SIDECAR_ACTIONS = [{
  label: "Dismiss",
  onclick: () => {
    sidecarNoticeDismissed = (StatusModel.get("notice:sidecars") || {}).count || 0; // the count the entry on screen says
    setNotice("sidecars", false);
  },
}];
function updateSidecarNotice(p) {
  const count = (p && p.count) || 0;
  if (count === 0) sidecarNoticeDismissed = 0;
  const folders = ((p && p.folders) || []).join(", ");
  const text = count
    ? `Couldn't write ${count} Lightroom sidecar${count === 1 ? "" : "s"}${folders ? ` (in ${folders})` : ""}. Lightroom won't see those picks and edits yet; Storylight keeps trying.`
    : "";
  setNotice("sidecars", count !== 0 && count > sidecarNoticeDismissed, text, SIDECAR_ACTIONS, { count });
}
Bus.on("sidecars/unwritable", (payload) => updateSidecarNotice(payload));
// New folders were added by themselves (#1138): the backend's words, and an open Library list shows them
Bus.on("library/folders.added", (p) => {
  if (p && p.text) showKeyHint(p.text);
  if (SL.getState().view.screen === "library" && !openCollection && $("library-root-head")) renderLibraryRoot();
});
// The viewport can't be made because the computer has no usable graphics adapter (#1087): say so, in the app's words, not a blank Develop.
Bus.on("render/unavailable", (p) => setNotice("gpu", !!(p && p.message), p && p.message, []));
// Photos moved back with edits on both sides (#1157): the app's words, until OK. It says each photo once.
Bus.on("carry/back", (p) => { if (p && p.text) setNotice(`carry:${p.id}`, true, p.text, [], { ack: true }); });
// A request the app refused for the photos it named (a bare file name, a photo it does not know): say so, naming the entry.
Bus.on("request/refused", (p) => {
  if (p && p.error) showKeyHint(p.error);
});

// A damaged catalog that was set aside and rebuilt (#87): the app keeps a note in the new catalog, and the page shows it on every screen until
// the user dismisses it, with a button to show the damaged copy (never deleted, never restored automatically).
async function startCatalogNotice() {
  let note = null;
  try {
    note = await invoke("catalog_damage_get");
  } catch (_) {
    return; // an older build without the command: nothing to say
  }
  if (!note) {
    setNotice("catalog", false);
    return;
  }
  showCatalogNotice(note);
}

// A catalog check after the launch found damage (#949): the notice shows now, though nothing is set aside until the next start.
Bus.on("catalog.check_failed", (p) => {
  if (p && p.text) showCatalogNotice({ text: p.text, path: null, pending: true });
});

function showCatalogNotice(note) {
  const actions = [];
  if (note.path) actions.push({ label: "Show the damaged copy", title: "Show the damaged copy in the file manager (it is never deleted)", onclick: () => invoke("ingest_reveal", { path: note.path }).catch(() => {}) }); // a pending notice has no damaged copy yet
  actions.push({
    label: "Dismiss",
    title: "Dismiss (it does not come back)",
    onclick: async () => {
      if (note.pending) { setNotice("catalog", false); return; } // nothing stored to dismiss: the marker does its work at the next start
      try {
        await Bus.request("catalog.damage.close");
      } catch (e) {
        slog(`dismissing the catalog notice failed: ${e}`, "warn");
        return;
      }
      setNotice("catalog", false);
    },
  });
  setNotice("catalog", true, note.text, actions);
}

// The component-score dropdown: click the pill to open a small panel listing
// each subsystem's score (coloured by the same SLScore mapping) and its raw
// reading. No nav — just the numbers behind the whole-machine score.
const HEALTH_ROWS = [
  ["processor", "CPU"],
  ["memory", "Memory"],
  ["disk_free", "Storage"],
  ["vram_pressure", "Graphics memory"],
];
// Build identity for the dropdown footer — which git branch + when this exe was
// built, so a worktree build and the main-checkout build (same name, different
// binaries) are obvious. Fetched once; an older build without the command just
// leaves it null and the footer is skipped.
// (buildInfo, the build's version info, is data.app.buildInfo)
async function startBuildInfo() {
  try { buildInfo = await invoke("build_info"); } catch { return; }
  refreshWindowTitle(); // in developer mode the title names the build
  if (!$("health-dropdown").hidden) renderHealthDropdown();
}
function renderHealthDropdown() {
  const dd = $("health-dropdown");
  if (!dd) return;
  const m = lastHealthTick && lastHealthTick.health;
  dd.innerHTML = `<div class="hd-title">Component scores — the machine's is the worst of these</div>`;
  for (const [key, name] of HEALTH_ROWS) {
    const sub = m && m[key];
    const pts = sub && sub.score && typeof sub.score.points === "number" ? sub.score.points : null;
    const color = pts == null ? "var(--dim)" : window.SLScore.color(pts);
    const val = pts == null ? "—" : formatScore(pts);
    let detail = sub && sub.detail ? sub.detail : "unavailable";
    // #1008 (JW 291a): how much of the processor is Storylight's and how much is other programs'; the machine's own line goes to the hover
    const cpu = key === "processor" && m && m.cpu;
    if (cpu && typeof cpu.busy === "number" && typeof cpu.own === "number") {
      const page = typeof cpu.own_page === "number" ? cpu.own_page : 0; // the exe plus its page: the holds read the exe only
      detail = `Storylight ${Math.round(cpu.own + page)}%, other programs ${Math.round(Math.max(0, cpu.busy - cpu.own - page))}%`;
    }
    const row = document.createElement("div");
    row.className = "hd-row";
    row.innerHTML =
      `<span class="hd-dot"></span><span class="hd-name"></span>` +
      `<span class="hd-score"></span><span class="hd-detail"></span>`;
    row.querySelector(".hd-dot").style.background = color;
    row.querySelector(".hd-name").textContent = name;
    row.querySelector(".hd-score").textContent = val;
    row.querySelector(".hd-detail").textContent = detail;
    if (cpu && sub && sub.detail) row.title = `The whole machine: ${sub.detail}`;
    dd.append(row);
  }
  if (buildInfo) {
    const when = buildInfo.epoch ? new Date(buildInfo.epoch * 1000) : null;
    const time = when
      ? when.toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" })
      : "";
    // Branch + hash on one line, build time on the next — laid out as lines so
    // it wraps within the fixed dropdown width instead of widening it.
    const foot = document.createElement("div");
    foot.className = "hd-build";
    // A worktree/feature build (wt/…) is the "am I testing the right thing?"
    // build; highlight it so it's clearly not the plain main-checkout app.
    foot.classList.toggle("working", /^wt\//.test(buildInfo.branch || ""));
    const line1 = [buildInfo.branch, buildInfo.hash].filter(Boolean).join(" · ");
    foot.append(document.createTextNode(`Build: ${line1}`));
    if (time) {
      foot.append(document.createElement("br"));
      foot.append(document.createTextNode(`built ${time}`));
    }
    dd.append(foot);
  }
}
function openHealthDropdown() {
  const dd = $("health-dropdown");
  const pill = $("health-pill");
  if (!dd || !pill) return;
  renderHealthDropdown();
  dd.hidden = false;
  // In Develop the photo is a native window above every DOM element; the viewport
  // steps aside so the dropdown shows over it (STYLE.md "the native viewport").
  suspendViewportForOverlay(true, "health", dd);
  // Anchor under the pill, right-aligned, and kept inside the window (#944).
  placePopup(dd, { rect: pill.getBoundingClientRect(), align: "right" });
}
function closeHealthDropdown() {
  const dd = $("health-dropdown");
  if (!dd || dd.hidden) return; // Esc fires this whether or not it is open
  dd.hidden = true;
  suspendViewportForOverlay(false, "health");
}
$("health-pill")?.addEventListener("click", () => {
  if ($("health-dropdown").hidden) openHealthDropdown();
  else closeHealthDropdown();
});
// A button the mouse pressed shows no focus ring (#1160), also after a key press has made the browser draw one; Tab brings the rings back.
window.addEventListener("pointerdown", (e) => {
  const b = e.target && e.target.closest && e.target.closest("button");
  if (b) b.dataset.pointer = "";
}, true);
window.addEventListener("keydown", (e) => {
  if (e.key === "Tab") for (const b of document.querySelectorAll("button[data-pointer]")) delete b.dataset.pointer;
}, true);

// Close on an outside click or Esc (the Tasks panel closes the same way).
document.addEventListener("pointerdown", (e) => {
  const dd = $("health-dropdown");
  if (!dd || dd.hidden) return;
  if (dd.contains(e.target) || $("health-pill").contains(e.target)) return;
  closeHealthDropdown();
});

// ------------------------------------------------------------------ views

const views = {
  home: $("view-home"),
  import: $("view-import"),
  library: $("view-library"),
  develop: $("view-develop"),
  analysis: $("view-analysis"),
  settings: $("view-settings"), // the Settings tab (#674)
  hdr: $("view-hdr"), // the HDR merge screen (ui/hdr.js): no tab, opened from a bracket's badge
  dev: $("view-dev"),
  export: $("view-export"), // the Export screen (ui/export.js): no tab, opened from the collection's Utilities > Export photos (#954)
};
const tabs = {
  home: $("tab-home"),
  import: $("tab-import"),
  library: $("tab-library"),
  develop: $("tab-develop"),
  analysis: $("tab-analysis"),
  settings: $("tab-settings"),
  dev: $("tab-dev"),
};

function showView(name) {
  slog(`view → ${name}`);
  // Leaving Develop by any route (back link, Esc, a header tab) is a new
  // position (publishAttention in library.js): the backend frees the decodes it
  // kept for the neighbours rather than holding them while browsing. Coming back
  // says the Develop position again.
  const wasDevelop = onScreen("develop");
  const wasExport = onScreen("export");
  // The Copy settings and Vibes cards belong to Develop (#681).
  if (name !== "develop") {
    closeCopyCard();
    closeVibeCard();
    if (typeof closeArtFilters === "function") closeArtFilters();
    closeHeaderMenus(); // Develop's Utilities card
    if (typeof huePick !== "undefined" && huePick) setHuePick(null); // the colour picker's cross cursor does not stay armed after Develop (#851)
  }
  if (name !== "library" && typeof fullViewIsOpen === "function" && fullViewIsOpen() && !(name === "home" && fullView && fullView.home)) fullViewClose(false); // the full-view sheet is the library's: it does not stay over (or under) another screen (#849)
  SL.dispatch({ type: "screen.set", screen: name });
  SL.flush(); // what follows measures the screen that was just shown
  if ((wasExport || name === "export") && typeof updateGroupingMergeBar === "function") updateGroupingMergeBar(); // #1043: the selection bar is away while Export shows, and back with the selection
  publishAttention(name, wasDevelop);
  // The GPU viewport is a native window: hide it when we leave Develop,
  // otherwise it floats above the import screen.
  if (name === "library" && typeof remeasureStackColumnIfStale === "function") remeasureStackColumnIfStale(); // a resize while it was hidden (#844)
  if (name === "develop") syncViewportRect();
  else invoke("set_viewport_rect", { x: 0, y: 0, w: 0, h: 0 }).catch(() => {});
  if (name !== "develop" && typeof removeCursor === "function") removeCursor(); // leaving Develop: the photo window gets the ordinary pointer (#1168)
  // Develop always opens on a full easel — coming back by the tab, without
  // reopening the photo, included (JW 2026-08-23).
  resetZoom();
  // The title tracks where you are. Library and Develop name the collection and
  // the frame from their own render paths (they know more than the view name);
  // these two have nothing more specific to say.
  if (name === "home") setWindowTitle();
  else if (name === "import") {
    setWindowTitle("Import");
    loadDevices().catch((e) => slog(`looking for cards failed: ${e}`, "error")); // each visit looks again (#675)
  }
  else if (name === "settings") setWindowTitle("Settings");
  // #1043: leaving the Export screen for the collection: the title names the collection again, not "Export photos"
  else if (name === "library" && titleParts.length === 1 && titleParts[0] === "Export photos" && typeof openCollection !== "undefined" && openCollection) setWindowTitle(openCollection.name);
  // A key capture armed in Keyboard dies with the tab (#408).
  if (name !== "settings" && typeof keymapCapture !== "undefined") keymapCapture = null;
  // The analysis view draws the open photo's report each time it is shown.
  if (name === "analysis") renderAnalysis();
  // The dev tab reads the dev store each time it is shown (ui/devboard.js).
  if (name === "dev") {
    setWindowTitle("Dev");
    devBoardRefresh();
  }
}

function activeViewName() {
  return SL.getState().view.screen || null;
}

// Swallow the mouse's Back/Forward buttons (X1 = 3, X2 = 4) so the webview
// never tries to navigate its (nonexistent) history and reload the app. What
// Back actually DOES is goBack() in library.js — one place, so Develop's zoom
// can claim it first; handling it here too would handle one press twice.
for (const type of ["mousedown", "mouseup"]) {
  window.addEventListener(type, (e) => {
    if (e.button !== 3 && e.button !== 4) return;
    e.preventDefault();
  });
}

// ------------------------------------------------- screen reporting (for MCP)

// Tell the backend which screen we're on, so the MCP tools can answer
// "what is the user looking at?" without screenshotting.
//
// Derived on a 500 ms ticker rather than pushed from each state change: the Library
// view splits three ways on `openCollection`/`openGrouping`, which library.js sets in
// many places. Reading them costs nothing, and we only
// invoke when the answer actually changes — the backend holds the value in
// memory, so there is nothing to keep warm.
// loose: the screen before this one, for a transition
let lastScreen = null;

/// Which part of an open stack the user is in, for the screen report: the first that holds of full view (over everything), Winnow, the Shortlist
/// view, the preview beside the drawer, else the drawer alone. `s` is the flags, so a check can give every combination.
function stackMode(s = {
  full: typeof fullView !== "undefined" && !!fullView,
  winnow: typeof winnowState !== "undefined" && !!winnowState.on,
  shortlist: typeof gridViewOpen === "function" && gridViewOpen(),
  preview: typeof previewViewIsOpen === "function" && previewViewIsOpen(),
}) {
  if (s.full) return "full view";
  if (s.winnow) return "winnow";
  if (s.shortlist) return "shortlist";
  if (s.preview) return "preview";
  return "drawer";
}

/// Where the user is, beside the screen word (#906): the open collection's uuid, the open stack (its name), the photo in front (a path: in Develop and
/// Analysis the one open, in full view the one shown, in a stack the preview's or the cursor's) and the selected photos (paths, at most SELECTION_CAP).
/// The app turns the paths into names and the uuid into the collection's name for `screen_get`, and `develop_get` and the other per-photo tools use
/// the photo when they are given no ids. A key left out (null) means nothing there.
const SELECTION_CAP = 50;
function derivePlace(view = SL.getState().view) {
  const lib = view.library;
  const develop = view.screen === "develop" || view.screen === "analysis";
  const inLibrary = view.screen === "library";
  const full = inLibrary && lib.full && Array.isArray(lib.full.paths) ? lib.full.paths[lib.full.index] : null;
  const photo = develop ? view.develop.photo : inLibrary ? full || lib.photo : null;
  const sel = inLibrary && lib.selection && Array.isArray(lib.selection.photos) ? lib.selection.photos.map((p) => String(p)) : [];
  const g = inLibrary && lib.stack && typeof displayedStack === "function" ? displayedStack() : null;
  return {
    collection: inLibrary ? lib.collection || null : null,
    stack: g ? g.name || g.title || null : null,
    photo: photo ? String(photo) : null,
    selection: sel.slice(0, SELECTION_CAP),
    selected: sel.length,
  };
}

function deriveScreen() {
  const view = SL.getState().view.screen;
  if (!view) return null;
  const place = derivePlace();
  if (view !== "library") return { screen: view === "home" ? "welcome" : view, detail: null, mode: view === "home" && typeof homeMixMode === "function" ? homeMixMode() : null, place };
  const coll = openCollection;
  const grouping = openGrouping;
  // the screen word first and unchanged; what part of it comes after (screen_get: 'stack (Hike): preview')
  if (grouping) return { screen: "stack", detail: coll ? coll.name : null, mode: stackMode(), place };
  if (coll) return { screen: "collection", detail: coll.name, mode: null, place };
  return { screen: "collections", detail: null, mode: null, place };
}

/// One tick: report the screen if it changed since the last report that WENT THROUGH. A report that failed is asked again on the next tick (#851).
function screenReportTick() {
  const now = deriveScreen();
  if (!now) return;
  const key = JSON.stringify([now.screen, now.detail, now.mode, now.place]);
  if (key === lastScreen) return;
  lastScreen = key;
  invoke("ui_screen_report", { screen: now.screen, detail: now.detail, mode: now.mode, place: now.place }).catch(() => {
    if (lastScreen === key) lastScreen = null;
  });
}
function startScreenReports() {
  setInterval(screenReportTick, 500);
}

tabs.import.onclick = () => showView("import");
// The one handler of the Develop tab (analysis.js and library.js define what it calls, at click time).
tabs.develop.onclick = () => {
  // Coming from a library with a drawer open: Back goes to THAT drawer, as it is now (its preview, its sort), not to where the context was made (#850)
  const cur850 = developContext && developContext.frames[developContext.index];
  if (onScreen("library") && cur850 && !developContext.home && stackOpen() && openLoupeG && openLoupeG.frames.some((f) => f.path === cur850.path)) {
    patchDevelopContext({ fromPreviewView: previewViewIsOpen(), stackSort: sortKeys.stack, fromGrid: false });
  }
  showView("develop");
  syncDevelopToContext(); // a different photo opens itself (and clears the debt below)
  if (viewportReopenOwed && currentDevelopPath) reopenForRebuiltViewport();
};
tabs.analysis.onclick = () => showView("analysis");
tabs.settings.onclick = () => openSettings();
tabs.dev.onclick = () => showView("dev");
tabs.home.onclick = () => showHome();

// ------------------------------------------------------------------ helpers

const fmtBytes = (b) => {
  if (b > 1e9) return (b / 1e9).toFixed(1) + " GB";
  if (b > 1e6) return Math.round(b / 1e6) + " MB";
  return Math.round(b / 1e3) + " KB";
};
const MONTHS = ["January","February","March","April","May","June","July","August","September","October","November","December"];
/// "August 29, 2026 · 4:02pm" from "2026-08-08 12:27:46"; "" for a missing time (dayPart and timePart below degrade the same way).
function prettyDate(s) {
  return [dayPart(s), timePart(s)].filter(Boolean).join(" · ");
}
/// "August 29, 2026 · 4:02pm – 5:30pm", or with both dates when a shoot runs
/// past midnight. The date belongs here even when it is also the title, because
/// once an event is named the title no longer says when it happened.
// A capture-time string is "YYYY-MM-DD HH:MM:SS", but a frame read back from
// storage without a stored capture time is "" — these helpers must degrade to
// "" rather than crash on it (an image with no known time still has to render).
function dayPart(s) {
  const d = String(s || "").split(" ")[0];
  if (!d) return "";
  const [y, m, day] = d.split("-").map(Number);
  if (!m || !day) return "";
  return `${MONTHS[m - 1]} ${day}, ${y}`;
}
function timePart(s) {
  const clock = String(s || "").split(" ")[1];
  if (!clock) return "";
  let [hh, mm] = clock.split(":").map(Number);
  const ap = hh >= 12 ? "pm" : "am";
  hh = hh % 12 || 12;
  return `${hh}:${String(mm).padStart(2, "0")}${ap}`;
}

function dateAndRange(a, b) {
  const da = dayPart(a);
  const db = dayPart(b);
  if (!da && !db) return "";
  if (da !== db) return `${da} · ${timePart(a)} – ${db} · ${timePart(b)}`;
  return timePart(a) === timePart(b)
    ? `${da} · ${timePart(a)}`
    : `${da} · ${timePart(a)} – ${timePart(b)}`;
}

function timeRange(a, b) {
  const ta = timePart(a);
  const tb = timePart(b);
  if (!ta && !tb) return "";
  return ta === tb ? ta : `${ta} – ${tb}`;
}

/// Pick `k` frames spread across the event's *duration*, not its first few
/// seconds. Spacing by time rather than by index matters because a shoot is
/// mostly bursts: index-spacing would return six frames of one burst.
function sampleAcross(shots, k) {
  if (shots.length <= k) return shots;
  const t0 = shots[0].epoch;
  const span = shots[shots.length - 1].epoch - t0;
  if (span <= 0) {
    // All one instant: fall back to even index spacing.
    return Array.from({ length: k }, (_, i) =>
      shots[Math.round((i * (shots.length - 1)) / (k - 1))]
    );
  }
  const picked = [];
  const used = new Set();
  for (let i = 0; i < k; i++) {
    const target = t0 + (span * i) / (k - 1);
    // Nearest unused frame to this moment.
    let best = -1;
    let bestD = Infinity;
    for (let j = 0; j < shots.length; j++) {
      if (used.has(j)) continue;
      const d = Math.abs(shots[j].epoch - target);
      if (d < bestD) {
        bestD = d;
        best = j;
      }
    }
    if (best >= 0) {
      used.add(best);
      picked.push(best);
    }
  }
  return picked.sort((a, b) => a - b).map((i) => shots[i]);
}

// ------------------------------------------------------------------ state

// ------------------------------------------------------------------ devices

async function loadDevices() {
  // Looked for each time the Import screen is shown (#675): a list of cards already on screen stays as it is until the
  // answer comes, instead of flashing "Looking for cards…".
  if (!devices.length && !groups.length) $("groups").innerHTML = `<div class="empty">Looking for cards…</div>`;
  devices = (await invoke("ingest_devices")) || [];
  const el = $("devices");
  if (!devices.length) {
    el.innerHTML = "";
    groups = [];
    $("groups").innerHTML =
      `<div class="empty">No camera card found.<br><small>Insert a card with a DCIM folder; Storylight looks each time you open Import, or use Utilities › Rescan cards.</small></div>`;
    return;
  }
  if (!device || !devices.find((d) => d.volume_id === device.volume_id)) device = devices[0];
  el.innerHTML = `<span class="import-from">Import From:</span>` + devices
    .map(
      (d) => `<div class="device-chip ${d.volume_id === device.volume_id ? "active" : ""}"
                   data-vol="${esc(d.volume_id)}">
        <b>${esc(d.label)}</b>
        <small>${esc(d.root)} · ${plural(d.file_count, "file")} · ${fmtBytes(d.total_bytes)}</small>
      </div>`
    )
    .join("");
  el.querySelectorAll(".device-chip").forEach((c) => {
    c.onclick = () => {
      device = devices.find((d) => d.volume_id === c.dataset.vol);
      groups = []; // another card: the events of the last one are not its own
      loadDevices(); // (it ends by reading the chosen card)
    };
  });
  await scan();
}

/// Events whose copy is running in the backend are busy here too, whatever this page remembers: after a reload
/// (Ctrl+R, a crash recovery) it remembers nothing, and the card read "This import didn't finish" with live
/// buttons while the copy went on. The backend says which are running; their progress repaints them, and
/// `ingest://done` ends them (#252).
async function markRunningImports() {
  try {
    for (const key of (await invoke("ingest_importing")) || []) {
      if (!importing.has(key)) importing.set(key, null);
    }
  } catch (_) {
    // Nothing to mark: the events show as the scan found them.
  }
}

/// The files on the card that an import leaves behind: not raws, pictures or the camera's own kinds
/// (HIF, CRM, WAV), which are copied along (#295).
/// (cardSkipped is data.import.skipped.)

/// The notice above the events for those files: how many, and which, so a card is never formatted with
/// something on it that nothing imported.
function skippedNoticeHtml(list) {
  if (!list || !list.length) return "";
  const names = list.slice(0, 6).map((f) => esc(f.name)).join(", ");
  return `<div class="card-skipped"><b>${list.length} file${list.length === 1 ? "" : "s"} on this card ${list.length === 1 ? "is" : "are"} not imported</b>
    (a kind Storylight does not read or copy): ${names}${list.length > 6 ? `, and ${list.length - 6} more` : ""}.
    They stay on the card, and no import backs them up.</div>`;
}

/// The sentence Delete from card adds when such files are on the card.
function skippedDeleteWarning(list) {
  if (!list || !list.length) return "";
  return `\n\n${list.length} file${list.length === 1 ? "" : "s"} on this card (${list.slice(0, 3).map((f) => f.name).join(", ")}${list.length > 3 ? ", …" : ""}) ` +
    `${list.length === 1 ? "is" : "are"} not imported and not touched here. If you format the card afterwards, ${list.length === 1 ? "it is" : "they are"} lost.`;
}

// loose: a request token: the card read the screen is waiting for, so a slow answer for an earlier read does not land over a later one
let scanSeq = 0;
async function scan() {
  if (!device) return;
  const mine = ++scanSeq;
  if (!groups.length) $("groups").innerHTML = `<div class="empty">Reading ${esc(device.label)}…</div>`; // events already shown stay until the read answers (#675)
  try {
    const read = await invoke("ingest_scan", { root: device.root, volumeId: device.volume_id });
    const skipped = (await invoke("ingest_skipped", { root: device.root }).catch(() => [])) || [];
    if (mine !== scanSeq) return; // a later read has been asked for: its answer is the one to show
    groups = read;
    cardSkipped = skipped;
    await markRunningImports();
    if (mine !== scanSeq) return;
    render();
    loadDuplicates(); // which of these files the library has already (#795): asked after the events are drawn, so the scan itself is no slower
  } catch (e) {
    if (mine !== scanSeq) return;
    $("groups").innerHTML = `<div class="empty">Could not read the card: ${esc(e)}</div>`;
  }
}

// An undo or a redo of an event edit (Ctrl+Z after a merge, a split or a reset, #1048 4d): the card's events group differently, so the screen reads the card again.
if (window.Bus) window.Bus.on("ingest.event.edits.changed", () => { if (onScreen("import")) scan(); });

// Ctrl+Z / Ctrl+Y on the Import screen step the Import screen's own history: its merges, splits and resets (#1057). The library's Ctrl+Z never reaches them.
// Each step records the card it was made for; the screen asks for THIS card's newest one (ingest.event.step.get) and sends its id back as 'expected' (#379), so an edit
// made for another card is never undone from here (Tech Lead 4292). The card repaints from the fact the undo publishes (ingest.event.edits.changed).
/// A line the Import screen's Ctrl+Z says: on screen (the toast) and in the log.
function importSays(text) {
  slog(text);
  StatusModel.news(text);
}
async function stepImportHistory(redo) {
  const verb = redo ? "redo" : "undo";
  if (!device) return;
  try {
    const { step } = await Bus.request("ingest.event.step.get", { volume_id: device.volume_id, redo });
    if (step == null) return importSays(`Nothing to ${verb} for this card`);
    const r = await Bus.request(redo ? "history.redo" : "history.undo", { scope: "import", expected: step });
    if (r.status === "applied") slog(`${verb}: ${r.label}`);
    else if (r.status === "stale") importSays(`Newer edits were made for another card: nothing to ${verb} for this card`);
    else slog(`nothing to ${verb}`);
  } catch (e) {
    slog(`${verb} failed: ${e}`, "error");
  }
}
window.addEventListener("keydown", (e) => {
  if (!onScreen("import") || !(e.ctrlKey || e.metaKey)) return;
  if (e.target.matches && e.target.matches("textarea, input:not([type=range])")) return;
  const k = e.key.toLowerCase();
  if (k === "z" && !e.shiftKey) { e.preventDefault(); stepImportHistory(false); }
  else if ((k === "z" && e.shiftKey) || k === "y") { e.preventDefault(); stepImportHistory(true); }
});

// ------------------------------------------------------------------ render

function render() {
  doneCards.clear(); // every done card is wiped with the rest of the screen
  // A card's files have no version until told: without one a thumbnail's address is only its path, the
  // webview keeps the first picture it fetched for it for the life of the page, and a second card with the
  // same file names (the counter restarted, another body) showed the first card's pictures (#292). The
  // shot's `epoch` is its file's time. Every path that reloads the groups ends here.
  noteThumbVersions(groups.flatMap((g) => g.shots || []));
  if (!groups.length) {
    $("groups").innerHTML = skippedNoticeHtml(cardSkipped) + `<div class="empty">No photos on this card.</div>`;
    renderBasket();
    return;
  }
  $("groups").innerHTML = skippedNoticeHtml(cardSkipped) + groups.map(groupHtml).join("");
  groups.forEach(wireGroup);
  renderBasket();
}

/// An import of `g` broke off: it never finished (no finish time: the app
/// closed or crashed mid-copy), or it finished without some of the event's
/// files (a copy failed). A finished, complete import that just isn't verified
/// (its verify is still running, or ended without marking it, or the setting is
/// off) is not unfinished.
function importUnfinished(g) {
  const r = g.imported;
  if (importing.has(g.key)) return false; // a running import has no finish time yet: it has not broken off
  return !!r && !r.verified && (!r.imported_at || r.file_count < g.count - dupSkippedCount(g)); // (#795: the duplicates an import left out are not missing)
}

/// The kinds the Library lists as photos: the camera's other kinds an import copies along (HIF, CRM, WAV,
/// video) are files, not photos (#295).
const PHOTO_EXT = /\.(cr2|cr3|nef|nrw|arw|srf|sr2|raf|orf|rw2|dng|pef|srw|3fr|iiq|jpe?g|png|tiff?)$/i;

function groupHtml(g) {
  const title = g.name || prettyDate(g.start);
  const imported = g.imported;
  const isOpen = expanded.has(g.key);
  const shown = isOpen ? g.shots : sampleAcross(g.shots, 6);
  const raws = g.shots.filter((s) => s.is_raw).length;
  const others = g.shots.filter((s) => !PHOTO_EXT.test(s.filename || "")).length;
  const photos = g.count - others;

  let badges = "";
  if (imported) {
    badges += imported.verified
      ? `<span class="badge ok">Imported &amp; verified</span>`
      : verifyRunning(g.key, imported.destination)
      ? `<span class="badge">Copied, verifying…</span>`
      : `<span class="badge err">Imported, NOT verified</span>`;
    if (g.changed_since_import)
      badges += `<span class="badge warn">Card changed since import</span>`;
    if (imported.copies.length)
      badges += `<span class="badge">${imported.copies.length} extra cop${
        imported.copies.length === 1 ? "y" : "ies"
      }</span>`;
  }

  const meta = `
    <div class="event-meta">
      <span>${esc(dateAndRange(g.start, g.end))}</span>
      <span>${photos} photo${photos === 1 ? "" : "s"}${
    raws && raws !== photos ? ` (${raws} raw)` : ""
  }${others ? `, ${others} other file${others === 1 ? "" : "s"}` : ""}</span>
      <span>${fmtBytes(g.total_bytes)}</span>
      ${imported ? "" : dupNoteHtml(g)}
      ${badges}
    </div>`;

  const thumbs = `
    <div class="thumbs ${isOpen ? "all" : ""}" data-key="${esc(g.key)}">
      ${shown
        .map(
          (s) =>
            `<img class="thumb ph${dupSkipped(g.key, s) ? " dup" : ""}" loading="lazy" decoding="async" src="${esc(thumbSrc(s.path))}"
                  data-path="${esc(s.path)}" data-file="${esc(s.filename)}"
                  title="${esc(s.filename)}${dupOf(s.path) ? ` — ${esc(dupTitle(dupOf(s.path)))}${dupAnyway(g.key) ? " (importing it anyway)" : ""}` : ""}${isOpen ? " — shift-click to split the event here" : ""}" alt="">`
        )
        .join("")}
    </div>`;

  const splitHint =
    isOpen && !imported
      ? `<div class="dest" style="margin-top:6px">Shift-click a photo to split the event there</div>`
      : "";
  const more =
    g.count > 6
      ? `<button class="link" data-act="expand">${
          isOpen ? "Show fewer" : `See all ${plural(g.count, "image")}`
        }</button>`
      : "";

  let actions;
  if (importUnfinished(g)) {
    // The import broke off (closed, crashed, a copy failed): the folder may
    // be missing photos or hold incomplete ones. Finishing copies only what is
    // missing or wrong and checks every file; nothing is duplicated.
    actions = `
      <div class="import-unfinished" style="flex-basis:100%;color:var(--bad)">This import didn't finish. Some photos may be missing or incomplete in the folder.</div>
      <button class="btn primary" data-act="finish" title="Copies again what is missing or wrong and checks every file against the card (verify again); nothing is duplicated.">Finish import</button>
      <button class="btn" data-act="open">Open collection</button>
      <button class="btn danger" data-act="delete-copied" title="Counts the photos on the card that have an identical copy in the folder, asks, and deletes only those. The rest stay on the card.">Delete the copied photos from card</button>
      ${more}
      <span class="dest">${esc(imported.destination)}</span>`;
  } else if (imported) {
    // Finished and complete but not verified, and no verify running: it never
    // ran (the setting was off, the app closed), ended without marking it, or
    // found a bad copy. Verifying again compares every file with the card's.
    const verifiable = !imported.verified && !verifyRunning(g.key, imported.destination);
    // Frames shot into the event since the import (the card has more than the record counted): import them
    // into the same folder. The copy skips what is already there and the record is written again (#291).
    const added = g.count - imported.file_count;
    const importMore = g.changed_since_import
      ? `<button class="btn primary" data-act="more" title="Copies the new files into ${esc(imported.destination)}; the ones already there are skipped">${
          added > 0 ? `Import ${added} new ${others ? "file" : "photo"}${added === 1 ? "" : "s"}` : "Import again"
        }</button>`
      : "";
    actions = `
      ${importMore}
      <button class="btn" data-act="open">Open collection</button>
      ${
        verifiable
          ? `<button class="btn" data-act="verify" title="Compares every file on the card with its copy in the folder. A copy that differs is copied again under a numbered name; nothing is overwritten.">Verify</button>`
          : ""
      }
      <button class="btn" data-act="copy">Make another copy</button>
      <button class="btn danger" data-act="delete">Delete from card</button>
      ${more}
      <span class="dest">${esc(imported.destination)}</span>`;
  } else {
    // "Add to Import" collects the event into the import-action-view's basket (ui/import_basket.js, #794); the Import itself is
    // started from the panel, once, for everything collected.
    const inBasket = basketState().keys.includes(g.key);
    // an event whose every photo is already in the library has nothing to add (#795): greyed, with the per-set choice
    actions = `
      ${
        inBasket
          ? `<button class="btn choice on in-import-btn" data-act="basket-remove" title="Take this event out of the import">In the import · remove</button>`
          : dupAllSkipped(g)
          ? ""
          : `<button class="btn primary" data-act="basket-add" title="Collect this event, with the others you add, into one import">${basketState().keys.length ? "Add to import" : "Import"}</button>`
      }
      ${dupActionsHtml(g)}
      ${more}
      <button class="link" data-act="forget" title="Undo merges and splits for this event">reset</button>
      <span class="dest" data-role="dest"></span>`;
  }

  return `
    <div class="event ${imported && !g.changed_since_import ? "imported" : ""}${!imported && dupAllSkipped(g) ? " all-dup" : ""}" data-key="${esc(g.key)}">
      <div class="event-title ${g.name ? "named" : ""}" data-act="rename"
           title="Click to name this event">${esc(title)}</div>
      ${meta}
      <div class="actions">${actions}</div>
      ${thumbs}
      ${splitHint}
      <div class="progress-block" style="display:none">
        <div class="bar-label">Copying</div>
        <div class="progress" data-bar="copy"><div></div></div>
        <div class="bar-label">Verifying</div>
        <div class="progress verify" data-bar="verify"><div></div></div>
      </div>
      <div class="progress-note" style="display:none"></div>
      <div class="done-slot"></div>
    </div>`;
}

function wireGroup(g) {
  const root = document.querySelector(`.event[data-key="${CSS.escape(g.key)}"]`);
  if (!root) return;
  const act = (name) => root.querySelector(`[data-act="${name}"]`);
  // Importing: a re-render (coming back to this screen, a rescan) must show
  // the running import, not a fresh Import button to click again.
  if (importing.has(g.key)) {
    root.querySelectorAll("button, input").forEach((b) => (b.disabled = true));
    const p = importing.get(g.key);
    if (p) paintProgress(root, p);
  }

  act("rename").onclick = () => beginRename(g, root);

  const exp = act("expand");
  if (exp)
    exp.onclick = () => {
      expanded.has(g.key) ? expanded.delete(g.key) : expanded.add(g.key);
      render();
    };

  const add = act("basket-add");
  if (add) add.onclick = () => basketAdd(g.key);
  for (const name of ["dup-anyway", "dup-skip"]) {
    const b = act(name);
    if (b) b.onclick = () => {
      SL.dispatch({ type: "import.anyway.toggle", key: g.key });
      render();
    };
  }
  const out = act("basket-remove");
  if (out) out.onclick = () => basketRemove(g.key);
  const fin = act("finish");
  if (fin) fin.onclick = () => runImport(g, root, false, g.imported.destination);
  const more = act("more");
  if (more) more.onclick = () => runImport(g, root, false, g.imported.destination);
  const ver = act("verify");
  if (ver) ver.onclick = () => runImport(g, root, false, g.imported.destination);

  const forget = act("forget");
  if (forget)
    forget.onclick = async () => {
      try {
        groups = (await Bus.request("ingest.event.edits.reset", { root: device.root, volume_id: device.volume_id, key: g.key })).groups;
      } catch (e) {
        importNotice(`Could not reset this event: ${e}`);
        return;
      }
      render();
    };

  const cp = act("copy");
  if (cp) cp.onclick = () => runImport(g, root, true);

  const op = act("open");
  if (op)
    op.onclick = async () => {
      let c;
      try {
        c = await invoke("library_describe", { path: g.imported.destination });
        if (c.present) {
          await enterCollection(c);
          showView("library");
          return;
        }
      } catch (e) {
        // not a missing folder: nothing moved, so there is nothing to relink
        importNotice(`Could not open the collection: ${e}`);
        return;
      }
      // A moved or renamed folder is recoverable — offer to relink it.
      const relink = await askUser(
        `Folder is missing:
${g.imported.destination}

Has this collection moved? Choose its new folder to relink it.`,
        { kind: "info", okLabel: "Choose folder", cancelLabel: "Not now" }
      );
      if (!relink) return;
      const dir = await open({ directory: true, title: "Locate this collection" });
      if (!dir) return;
      try {
        await Bus.request("ingest.event.folder.set", { key: g.key, new_path: dir });
        await scan();
      } catch (e2) {
        importNotice(e2);
      }
    };

  const del = act("delete");
  if (del) del.onclick = () => confirmDelete(g);
  const delCopied = act("delete-copied");
  if (delCopied) delCopied.onclick = () => confirmDelete(g);

  // Show where an un-imported group would land.
  // Shift-click inside the expanded grid splits the event at that frame.
  if (expanded.has(g.key) && !g.imported) {
    root.querySelectorAll(".thumbs.all img.thumb").forEach((img) => {
      img.onclick = async (ev) => {
        if (!ev.shiftKey) return;
        try {
          groups = (await Bus.request("ingest.event.split.run", { root: device.root, volume_id: device.volume_id, key: g.key, filename: img.dataset.file })).groups;
        } catch (e) {
          importNotice(`Could not split this event: ${e}`);
          return;
        }
        expanded.delete(g.key);
        render();
      };
    });
  }

  const destEl = root.querySelector('[data-role="dest"]');
  if (destEl) askDestination(g, destEl);
}

// The latest ingest_destination question per event (by group key). The command
// is async, so two answers for one event can arrive in either order; only the
// answer to the latest question is shown.
// loose: a cache of backend answers, rebuilt when asked: not view or data
const destinationAsked = new Map();
function askDestination(g, destEl) {
  const n = (destinationAsked.get(g.key) || 0) + 1;
  destinationAsked.set(g.key, n);
  return invoke("ingest_destination", { name: g.name || "", start: g.start })
    .then((d) => {
      if (destinationAsked.get(g.key) !== n) return; // a newer answer is on its way
      destEl.textContent = g.name ? `→ ${d}` : "Name this event to choose its folder";
    })
    .catch(() => {});
}

function beginRename(g, root) {
  const el = root.querySelector(".event-title");
  const input = document.createElement("input");
  input.className = "event-title-input";
  input.value = g.name || "";
  input.placeholder = prettyDate(g.start);
  el.replaceWith(input);
  input.focus();
  input.select();
  let settled = false; // Enter, Escape and the blur of the input being removed all end the edit: the first one counts (as in the Library's renames)
  const commit = async (save) => {
    if (settled) return;
    settled = true;
    input.onblur = null;
    if (save) {
      try {
        await Bus.request("ingest.name.set", { key: g.key, name: input.value });
        g.name = input.value.trim() || null;
        basketNameFromEvent(g.key, input.value); // the import's name follows its first event (ui/import_basket.js)
      } catch (e) {
        importNotice(`Could not rename this event: ${e}`);
      }
    }
    render();
  };
  input.onkeydown = (e) => {
    if (e.key === "Enter") commit(true);
    if (e.key === "Escape") commit(false);
  };
  input.onblur = () => commit(true);
}

// (the old merge bar is gone: an event is added to the import-action-view instead, ui/import_basket.js, #794)

// ------------------------------------------------------------------ import

/// Groups with an import running, by key -> its latest progress (null before
/// the first). Outlives render(), which rebuilds every group's DOM.
/// (importing is a Map-like over data.import.importing; see ui/state/page.js.)
/// The background verify of fresh copies, by `verifyKey(key, destination)`:
/// `{ done, total, ended: null }` while it runs (`done` is the file it is on,
/// counted from 0), then `{ ended: <the ingest://verified event> }`. An
/// import's reply starts one when the setting is on and files were copied.
/// Outlives render().
// (verifies, the background verify of each import by verifyKey, is data.import.verifies)
const verifyKey = (key, destination) => `${key}\n${destination}`;
const verifyRunning = (key, destination) => {
  const v = verifies.get(verifyKey(key, destination));
  return !!v && !v.ended;
};
const verifyingText = (v) => `verifying file ${Math.min(v.done + 1, v.total)} of ${v.total}`;
/// Forget the verifies of `key` that have ended, before it is imported again,
/// so the new run's reply is not taken for one that already ended.
function forgetEndedVerifies(key) {
  for (const [k, v] of verifies) if (v.ended && k.startsWith(`${key}\n`)) verifies.delete(k);
}
/// The done card on screen for each event, `{ outcome, wasCopy }`: what is put
/// back when its verify ends.
// (doneCards, the finished-import cards by event key, is data.import.doneCards)

listen("ingest://verify-progress", (e) => {
  const p = e.payload;
  const k = verifyKey(p.key, p.destination);
  if (verifies.get(k)?.ended) return;
  const v = { done: p.done, total: p.total, ended: null };
  verifies.set(k, v);
  // Only the line moves: rebuilding the card for every file would lose a click.
  const card = doneCards.get(p.key);
  const line =
    card?.outcome.destination === p.destination &&
    document.querySelector(`.event[data-key="${CSS.escape(p.key)}"] [data-role="verifying"]`);
  if (line) {
    line.textContent = verifyingText(v);
    refreshImportWaitLines();
  }
});

listen("ingest://verified", async (e) => {
  const ev = e.payload;
  verifies.set(verifyKey(ev.key, ev.destination), { ended: ev });
  const g = groups.find((x) => x.key === ev.key);
  if (!g) return;
  await refreshImported(g);
  repaintEvent(g);
});

/// Read `g`'s import record again: the verify marks it after the import's reply
/// was sent. A scan is the only command that returns it.
async function refreshImported(g) {
  if (!device) return;
  try {
    const found = (await invoke("ingest_scan", { root: device.root, volumeId: device.volume_id })).find(
      (x) => x.key === g.key
    );
    if (found) {
      g.imported = found.imported;
      g.changed_since_import = found.changed_since_import;
    }
  } catch (_) {
    // The card is gone: the next scan shows the record.
  }
}

/// Redraw one event in place, with its done card; render() would wipe the done
/// cards of every event.
function repaintEvent(g) {
  const at = () => document.querySelector(`.event[data-key="${CSS.escape(g.key)}"]`);
  if (!at()) return;
  at().outerHTML = groupHtml(g);
  wireGroup(g);
  const card = doneCards.get(g.key);
  if (card && at()) {
    showDone(g, at(), card.outcome, card.wasCopy);
    if (importing.has(g.key)) at().querySelectorAll("button, input").forEach((b) => (b.disabled = true));
  }
}

listen("ingest://progress", (e) => {
  const p = e.payload;
  if (importing.has(p.key)) importing.set(p.key, p);
  const root = document.querySelector(`.event[data-key="${CSS.escape(p.key)}"]`);
  if (root) paintProgress(root, p);
});

function paintProgress(root, p) {
  const copyBar = root.querySelector('[data-bar="copy"] > div');
  const verifyBar = root.querySelector('[data-bar="verify"] > div');
  const note = root.querySelector(".progress-note");
  root.querySelectorAll(".progress-block").forEach((b) => (b.style.display = "block"));
  note.style.display = "block";

  const pct = (n) => `${(n / Math.max(p.bytes_total, 1)) * 100}%`;
  copyBar.style.width = pct(p.bytes_done);
  verifyBar.style.width = pct(p.bytes_verified);
  refreshImportWaitLines();

  if (p.phase === "done") {
    note.textContent = `${p.total} of ${p.total} — finishing…`;
  } else {
    const verb = p.phase === "verify" ? "Verifying" : "Copying";
    note.textContent = `${verb} ${p.done + 1} of ${p.total} — ${p.current} · copied ${fmtBytes(
      p.bytes_done
    )} / verified ${fmtBytes(p.bytes_verified)} of ${fmtBytes(p.bytes_total)}`;
  }
}

/// `finishInto`: finish an import that broke off, into the folder it was
/// going to (the group's name may have changed since).
async function runImport(g, root, extraCopy, finishInto = null, opts = {}) {
  if (importing.has(g.key)) return; // already running; its progress is showing
  // opts (the import-action-view, #794): `dest` is a folder the user chose for a new import, `forceVerify` asks for the verify
  // whatever the setting says (an import that deletes from the card afterwards).
  let dest = finishInto || opts.dest || null;
  if (extraCopy) {
    dest = await open({ directory: true, title: "Choose a folder for the extra copy" });
    if (!dest) return;
  } else if (!finishInto) {
    if (!importBase() && !(await chooseLibraryFolder())) return; // no library folder yet: the same question Welcome asks first (#1123)
    if (!g.name) {
      alert("Name this event first — click the date heading. The name becomes its folder.");
      return;
    }
  }

  importing.set(g.key, null);
  forgetEndedVerifies(g.key);
  root.querySelectorAll("button, input").forEach((b) => (b.disabled = true));
  // The screen may have been re-rendered while this ran: report into the
  // group as it is on screen now.
  const live = () => ({
    root: document.querySelector(`.event[data-key="${CSS.escape(g.key)}"]`),
    group: groups.find((x) => x.key === g.key) || g,
  });
  let res = null;
  let failed = null;
  try {
    // The one command (#1074): it answers at once with where the copy goes, and every import, an extra copy too, ends on ingest://done.
    res = await Bus.request("ingest.import.run", {
      key: g.key,
      name: g.name || "",
      start: g.start,
      content_hash: g.content_hash,
      shots: opts.shots || (extraCopy || finishInto ? g.shots : importShots(g)), // a new import leaves out the duplicates (#795)
      dest,
      extra_copy: extraCopy,
      force_verify: !!opts.forceVerify,
      rename: opts.rename || null,
      auto_color: !!opts.autoColor,
      auto_wb: !!opts.autoWb,
      actor: "user",
    }, { giveUpMs: IMPORT_START_WAIT_MS });
  } catch (e) {
    failed = e;
  }
  // A primary import answers at once with where it is going and carries on
  // without us (#559): it stays busy until its ingest://done arrives, and the
  // Library opens on its collection now. Anything else has ended.
  const started = !!res && !res.outcome;
  if (!started) importing.delete(g.key);
  const { root: now } = live();
  if (started) {
    // "Import and: go to the new collection" (the default) opens it as the copy starts; "stay" leaves the Import screen as it is, its
    // panel showing the import until it ends (#794 S5).
    if (!opts.stay && !extraCopy) await openImportingCollection(res.destination, g.key, g.count);
  } else if (res) {
    await importFinished(g, res, extraCopy);
  } else if ((await invoke("ingest_importing").catch(() => [])).includes(g.key)) {
    // Started before a reload of this page, or from another window: the backend is still copying. Keep
    // the event busy; its progress events repaint it and its ingest://done ends it.
    importing.set(g.key, null);
    if (now) {
      now.querySelectorAll("button, input").forEach((b) => (b.disabled = true));
      const note = now.querySelector(".progress-note");
      note.style.display = "block";
      note.textContent = "Already importing — its progress will show here.";
    }
  } else if (now) {
    now.querySelectorAll(".progress-block").forEach((b) => (b.style.display = "none"));
    const note = now.querySelector(".progress-note");
    note.style.display = "block";
    note.textContent = `Import failed: ${failed}`;
    now.querySelectorAll("button, input").forEach((b) => (b.disabled = false));
  }
  return { started, failed: started ? null : failed };
}

/// An import has ended: `res` is `{ outcome, record }`, the awaited reply of an
/// extra copy or the payload of a primary import's `ingest://done`. Put the record
/// on the event and show its done card.
async function importFinished(g, res, extraCopy) {
  const live = () => ({
    root: document.querySelector(`.event[data-key="${CSS.escape(g.key)}"]`),
    group: groups.find((x) => x.key === g.key) || g,
  });
  const { group } = live();
  g.imported = group.imported = res.record;
  g.changed_since_import = group.changed_since_import = false;
  // The fresh copies are verified next, as a background job (a setting).
  const vk = verifyKey(g.key, res.outcome.destination);
  if ((settings.verify_after_copy || deleteAfter.has(g.key)) && res.outcome.copied > 0 && !verifies.has(vk))
    verifies.set(vk, { done: 0, total: res.outcome.copied, ended: null });
  // The verify may have ended before this was handled: the record it marked is
  // newer than the one in the reply.
  if (verifies.get(vk)?.ended) await refreshImported(group);
  const shown = live().root;
  if (shown) showDone(group, shown, res.outcome, extraCopy);
}

/// Go to the collection a primary import is filling (#559): the Library opens it
/// at once, and marks it as importing so it shows the copy's progress and takes
/// the photos as they land.
async function openImportingCollection(destination, key, total) {
  try {
    const c = await invoke("library_describe", { path: destination });
    markImporting(c.path, key, total);
    await enterCollection(c);
    showView("library");
  } catch (e) {
    slog(`could not open ${destination} while importing: ${e}`, "error");
  }
}

// A primary import has ended (it answered at once and went on): its outcome.
listen("ingest://done", async (e) => {
  const d = e.payload;
  importing.delete(d.key);
  importEnded(d.destination, d.key);
  if (typeof basketImportEnded === "function") basketImportEnded(d.key, !!d.error); // a panel that stayed to show it closes (ui/import_basket.js)
  const g = groups.find((x) => x.key === d.key);
  if (!g) return; // this screen was reloaded meanwhile: the next scan shows the record
  const root = document.querySelector(`.event[data-key="${CSS.escape(d.key)}"]`);
  if (d.error) {
    if (root) {
      root.querySelectorAll(".progress-block").forEach((b) => (b.style.display = "none"));
      const note = root.querySelector(".progress-note");
      note.style.display = "block";
      note.textContent = `Import failed: ${d.error}`;
      root.querySelectorAll("button, input").forEach((b) => (b.disabled = false));
    }
    return;
  }
  await importFinished(g, d, !!d.extra_copy);
});

/// The done card of an import: what was copied, what went wrong, and where its
/// background verify (`verifies`) stands. `outcome` is the import's reply.
/// A fresh copy is verified once the record says so (an extra copy never
/// changes the record, so its own verify says); a file found already there was
/// compared with the card during the import.
function showDone(g, root, outcome, wasCopy) {
  doneCards.set(g.key, { outcome, wasCopy });
  root.querySelectorAll(".progress-block").forEach((b) => (b.style.display = "none"));
  root.querySelector(".progress-note").style.display = "none";
  const run = verifies.get(verifyKey(g.key, outcome.destination));
  const ended = run?.ended || null;
  const bad = ended ? ended.bad : [];
  const problems = outcome.failures.length > 0 || bad.length > 0;
  const verified = !problems && (ended ? (wasCopy ? ended.ok && ended.checked > 0 : !!g.imported?.verified) : outcome.verified);
  const head = problems ? "Imported with problems" : verified ? "Imported and verified" : ended ? "Copied, not verified" : "Copied";
  const names = ended && Array.isArray(ended.bad_leaves) && ended.bad_leaves.length === bad.length ? ended.bad_leaves : bad; // the fact names each file; without, the key whole
  const amber = `style="color:var(--accent)"`;
  const slot = root.querySelector(".done-slot");
  slot.innerHTML = `
    <div class="done-card">
      <div class="msg">
        <b>${head}</b>
        <small>${outcome.copied} copied${
    outcome.skipped ? `, ${outcome.skipped} already there` : ""
  } → ${esc(outcome.destination)}</small>
        ${
          outcome.failures.length
            ? `<small style="color:var(--bad)">${esc(outcome.failures.slice(0, 3).join("; "))}</small>`
            : ""
        }
        ${
          bad.length
            ? `<small style="color:var(--bad)">${bad.length} cop${bad.length === 1 ? "y" : "ies"} failed verification: ${esc(
                names.slice(0, 5).join(", ")
              )}${names.length > 5 ? `, and ${names.length - 5} more` : ""}</small>`
            : ""
        }
        ${outcome.warnings.slice(0, 3).map((w) => `<small ${amber}>${esc(w)}</small>`).join("")}
        ${outcome.warnings.length > 3 ? `<small ${amber}>and ${outcome.warnings.length - 3} more</small>` : ""}
        ${
          ended?.moved.length
            ? `<small>${ended.moved.length} moved or removed since the copy, not checked</small>`
            : ""
        }
        ${
          ended?.replaced?.length
            ? `<small data-role="replaced">${ended.replaced.length === 1 ? "A bad copy is" : `${ended.replaced.length} bad copies are`} replaced by a clean one (${esc(
                ended.replaced.slice(0, 3).map((r) => `${r.old} by ${r.new}`).join(", ")
              )}${ended.replaced.length > 3 ? `, and ${ended.replaced.length - 3} more` : ""}); the old file is still in the folder, without its mark</small>`
            : ""
        }
        ${run && !ended ? `<small data-role="verifying">${verifyingText(run)}</small>` : ""}
      </div>
      ${
        verified && !wasCopy
          ? `<button class="btn danger" data-done="delete">Delete from card</button>`
          : ""
      }
      ${
        bad.length && !wasCopy
          ? `<button class="btn" data-done="again" title="Compares every file on the card with its copy in the folder again. A copy that differs is copied again under a numbered name (like IMG_0001-2.CR3); nothing is overwritten.">Copy again</button>`
          : ""
      }
      <button class="btn" data-done="copy">Make another copy</button>
      <button class="btn primary" data-done="done">Done</button>
    </div>`;
  const q = (n) => slot.querySelector(`[data-done="${n}"]`);
  if (q("delete")) q("delete").onclick = () => confirmDelete(g);
  if (q("again")) q("again").onclick = () => runImport(g, root, false, outcome.destination);
  q("copy").onclick = () => runImport(g, root, true);
  q("done").onclick = () => render();
}

async function confirmDelete(g) {
  if (!g.imported) return;
  if (!g.imported.verified) return confirmDeleteCopied(g); // not verified as a whole (#132): only the photos that have an identical copy
  if (deletingFromCard.has(g.key)) return; // the check takes a while; a second click must not start another
  const ok = await askUser(
    `Delete from the card the photos that have an identical copy at:\n${g.imported.destination}\n\n` +
      `Each is compared with its copy first, which can take a few minutes for a full card. ` +
      `Any photo without a copy stays on the card.` +
      skippedDeleteWarning(cardSkipped) +
      `\n\nCards have no Recycle Bin — this cannot be undone.`,
    { title: "Delete from card", okLabel: "Delete from card", cancelLabel: "Keep them" }
  );
  if (!ok) return;
  deletingFromCard.add(g.key);
  try {
    const r = await Bus.request("ingest.card.delete.run", { key: g.key, shots: g.shots }, { giveUpMs: CARD_DELETE_WAIT_MS });
    sayDeleted(r);
    await loadDevices();
  } catch (e) {
    importNotice(cardDeleteNotDone(e));
  } finally {
    deletingFromCard.delete(g.key);
  }
}

/// An import that is not verified as a whole (a file failed to copy, or its verify never finished) leaves the whole group refused (#132). The way
/// forward is the per-file check the delete always makes: count the photos on the card that have an identical copy in the folder (nothing is
/// deleted by the count), name that number and the ones that would stay, and delete only those after a yes. A photo with no identical copy
/// is never deleted, whatever the record says.
async function confirmDeleteCopied(g) {
  if (deletingFromCard.has(g.key)) return;
  deletingFromCard.add(g.key);
  try {
    const dest = g.imported.destination;
    let plan;
    try {
      plan = await invoke("ingest_delete_preview", { key: g.key, shots: g.shots });
    } catch (e) {
      importNotice(`Nothing was deleted: ${e}`);
      return;
    }
    const list = (names) => names.slice(0, 5).join(", ") + (names.length > 5 ? `, and ${names.length - 5} more` : "");
    const stay = [...plan.missing, ...(plan.unreadable || []).map((u) => u.filename)];
    if (!plan.deleted) {
      importNotice(`No photo on this card has an identical copy in ${dest}, so nothing can be deleted.${stay.length ? ` ${plural(stay.length, "photo")} stay on the card: ${list(stay)}.` : ""}`);
      return;
    }
    const ok = await askUser(
      `This import is not verified as a whole.

` +
        `${plural(plan.deleted, "photo")} on the card ${plan.deleted === 1 ? "has" : "have"} an identical copy in:
${dest}

` +
        (stay.length ? `${plural(stay.length, "other photo")} ${stay.length === 1 ? "has" : "have"} no identical copy and will stay on the card: ${list(stay)}.

` : "") +
        `Delete those ${plan.deleted} from the card? Each is compared with its copy once more as it goes, and one that does not match stays.` +
        skippedDeleteWarning(cardSkipped) +
        `

Cards have no Recycle Bin — this cannot be undone.`,
      { title: "Delete the copied photos from the card", okLabel: `Delete ${plan.deleted} from card`, cancelLabel: "Keep them" }
    );
    if (!ok) return;
    const r = await Bus.request("ingest.card.delete.run", { key: g.key, shots: g.shots, partial: true }, { giveUpMs: CARD_DELETE_WAIT_MS });
    sayDeleted(r);
    await loadDevices();
  } catch (e) {
    importNotice(cardDeleteNotDone(e));
  } finally {
    deletingFromCard.delete(g.key);
  }
}

/// Events whose delete is running (one at a time per event; another event may go).
// loose: a queue or set of work in flight: bookkeeping, not state
const deletingFromCard = new Set();

// ------------------------------------------------------------------ settings

// The card delete reads every card file and its copy: a full card takes minutes, so its request waits far longer than the bus default of 60 s (#1048 step 6).
const CARD_DELETE_WAIT_MS = 30 * 60 * 1000;
// The import row checks the room and makes the folder before it answers; a drive that stalls can hold it up to the lane's 300 s turn. The page waits longer than that, so a
// failure after a long wait is still heard (a reply given up on leaves the event disabled as importing until a reload).
const IMPORT_START_WAIT_MS = 10 * 60 * 1000;

// What a failed card delete says. When the long wait ends and the delete is still going (the bus's "no reply yet": the work may still finish), it is NOT "Not deleted":
// the files are still being deleted, and the Tasks panel shows how far it has got.
function cardDeleteNotDone(e) {
  if (/^no reply to ingest\.card\.delete\.run yet/.test(String(e))) return "Still deleting from the card: see Tasks for how far it has got.";
  return `Not deleted: ${e}`;
}

/// What the Import screen has to say and nothing to ask (#1110, JW 437): in the card at the bottom of the window, where it stays until OK. A question is still a dialog.
function importNotice(text) {
  setNotice(`import:${text}`, true, text, [], { ack: true });
}

/// A card delete's result: all went and nothing to read is a line that goes by itself; anything kept or not removed stays until OK.
function sayDeleted(r) {
  const clean = !r.missing.length && !r.failed.length && !(r.unreadable || []).length && !(r.not_on_card || []).length;
  if (clean) StatusModel.news(deleteSummary(r));
  else importNotice(deleteSummary(r));
}

/// What a delete from the card did, in words: how many went, and which were
/// kept because no identical copy was found, or could not be removed.
function deleteSummary(r) {
  const list = (names) => names.slice(0, 5).join(", ") + (names.length > 5 ? `, and ${names.length - 5} more` : "");
  let msg = `Deleted ${plural(r.deleted, "file")} from the card.`;
  if (r.missing.length)
    msg += `\n\nKept ${r.missing.length} on the card, because there is no identical copy of them in the imported folder: ${list(r.missing)}. They were left on the card.`;
  if ((r.unreadable || []).length)
    msg += `

Kept ${r.unreadable.length} on the card, because they or their copies could not be read to compare, so nobody knows whether a copy is there: ${list(r.unreadable.map((u) => u.filename))}. ${r.unreadable[0].why}`;
  if ((r.not_on_card || []).length)
    msg += `\n\nSkipped ${r.not_on_card.length} that are not on a card: ${list(r.not_on_card)}.`;
  if (r.failed.length) msg += `\n\nCould not remove ${r.failed.length} from the card: ${list(r.failed)}.`;
  return msg;
}

async function loadSettings() {
  SL.dispatch({ type: "fact/settings.loaded", settings: await invoke("ingest_settings") });
  applyBorderSettings();
  applyTextSize();
}

// --- font size (#1104) ------------------------------------------------------------------------------------------------------
// Normal or Large: one variable on <html> that every text size of the page is multiplied by.
const LARGE_TEXT_SCALE = 1.2;
function applyTextSize() {
  const large = !!(settings && settings.large_text);
  document.documentElement.style.setProperty("--text-scale", String(large ? LARGE_TEXT_SCALE : 1));
  document.querySelectorAll(".size-choice button").forEach((b) => {
    const on = (b.dataset.large === "1") === large;
    b.classList.toggle("on", on);
    b.setAttribute("aria-pressed", String(on));
  });
}
/// The size chosen in Settings > Appearance, as the buttons show it.
const largeTextChosen = () => !!document.querySelector('.size-choice button[data-large="1"].on');
document.querySelectorAll(".size-choice button").forEach((b) => (b.onclick = () => {
  document.querySelectorAll(".size-choice button").forEach((o) => o.classList.toggle("on", o === b));
  return saveSettings();
}));

// --- photo borders (#773) ---------------------------------------------------------------------------------------------------
// Settings > Culling and the palette's `/border` set four numbers: the border of a flagged, a selected and the active photo (1-4 px)
// and the wash over a selected one (0-60 %). They drive #772's CSS variables on <html>, so the drawer, the frame column and Winnow
// change at once; the photo's inset in its tile follows the widest border (index.html), so nothing moves.
const BORDER_FIELDS = { border_flagged: ["border-flagged", 2], border_selected: ["border-selected", 3], border_active: ["border-active", 3], select_wash: ["select-wash", 32] }; // 2 / 3 / 3: #914
const borderValue = (key) => {
  const [, dflt] = BORDER_FIELDS[key];
  const n = Number(settings && settings[key]);
  const v = Number.isFinite(n) && settings && settings[key] !== undefined ? Math.round(n) : dflt;
  return key === "select_wash" ? Math.min(60, Math.max(0, v)) : Math.min(4, Math.max(1, v));
};
function applyBorderSettings() {
  const root = document.documentElement.style;
  root.setProperty("--photo-border-w-flagged", `${borderValue("border_flagged")}px`);
  root.setProperty("--photo-border-w-selected", `${borderValue("border_selected")}px`);
  root.setProperty("--photo-border-w-active", `${borderValue("border_active")}px`);
  root.setProperty("--select-wash", String(borderValue("select_wash") / 100));
  applyStackFan();
}
// Settings > Culling > Stack fan (#1107): one factor on every stack card's angles, so it changes at once and goes back with a click.
const NARROW_FAN = 0.6;
function applyStackFan() {
  const wide = !!(settings && settings.stack_fan_wide);
  document.documentElement.style.setProperty("--stack-fan", String(wide ? 1 : NARROW_FAN));
  document.querySelectorAll(".fan-choice button").forEach((b) => {
    const on = (b.dataset.wide === "1") === wide;
    b.classList.toggle("on", on);
    b.setAttribute("aria-pressed", String(on));
  });
}
const wideFanChosen = () => !!document.querySelector('.fan-choice button[data-wide="1"].on');
document.querySelectorAll(".fan-choice button").forEach((b) => (b.onclick = () => {
  document.querySelectorAll(".fan-choice button").forEach((o) => o.classList.toggle("on", o === b));
  return saveSettings();
}));
/// The four values in words, for the palette's `/border` alone.
function borderSettingsSummary() {
  return `borders: flagged ${borderValue("border_flagged")} px, selected ${borderValue("border_selected")} px, active ${borderValue("border_active")} px, wash ${borderValue("select_wash")}%`;
}
/// The palette's `/border <kind> <n>`: the value goes into the Settings control and is saved the way a change there is, so the two stay one.
function setBorderSetting(key, value) {
  $(BORDER_FIELDS[key][0]).value = String(value);
  return saveSettings();
}
const SETTINGS_SECTIONS = ["import", "organize", "culling", "develop", "quality", "images", "export", "appearance", "keyboard", "integrations", "downloads", "advanced"];

/// The sections' icons: outline, stroke 2, round caps, the family of the header menus' icons (header-menus.js).
const SETTINGS_ICONS = {
  import: '<rect x="6" y="3" width="12" height="18" rx="2"/><path d="M10 7v3M14 7v3"/>',
  organize: '<path d="M3 7a2 2 0 0 1 2 -2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2z"/>',
  culling: '<path d="M5 21v-16"/><path d="M5 5h13l-2.5 4l2.5 4h-13"/>',
  develop: '<path d="M6 4v4M6 12v8M12 4v10M12 18v2M18 4v2M18 10v10"/><circle cx="6" cy="10" r="2"/><circle cx="12" cy="16" r="2"/><circle cx="18" cy="8" r="2"/>',
  quality: '<circle cx="12" cy="12" r="9"/><path d="M12 3v18M3 12h18"/><path d="M7.5 7.5l9 9"/>',
  images: '<path d="M3 12V4h8l10 10l-8 8z"/><circle cx="7.5" cy="8.5" r="1"/>',
  export: '<path d="M12 4v11"/><path d="M8 8l4 -4l4 4"/><path d="M5 14v4a2 2 0 0 0 2 2h10a2 2 0 0 0 2 -2v-4"/>',
  appearance: '<path d="M4 19l6 -14l6 14M6.5 14h7"/><path d="M16 19l2.5 -6l2.5 6M17 17h3"/>',
  keyboard: '<rect x="3" y="6" width="18" height="12" rx="2"/><path d="M7 10h.01M11 10h.01M15 10h.01M7 14h10"/>',
  integrations: '<path d="M9 7v-3M15 7v-3M7 7h10v4a5 5 0 0 1 -10 0z"/><path d="M12 16v4"/>',
  downloads: '<path d="M12 4v11"/><path d="M8 11l4 4l4 -4"/><path d="M5 20h14"/>',
  advanced: '<path d="M7 10h3v-3l-3.5 -3.5a6 6 0 0 1 8 8l6 6a2 2 0 0 1 -3 3l-6 -6a6 6 0 0 1 -8 -8l3.5 3.5"/>',
};
document.querySelectorAll("#settings-nav button").forEach((b) => {
  const icon = b.querySelector(".settings-icon");
  if (icon) icon.innerHTML = `<svg class="hicon" viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${SETTINGS_ICONS[b.dataset.section]}</svg>`;
  b.onclick = () => showSettingsSection(b.dataset.section);
});

/// The section last shown, kept in browser storage (a per-viewer choice); Import the first time.
try {
  const saved = localStorage.getItem("settingsSection");
  if (SETTINGS_SECTIONS.includes(saved)) SL.dispatch({ type: "settings.section.set", section: saved });
} catch (e) {}

/// The Settings tab shows the section the store names: the panes and the nav follow it.
function paintSettingsSection() {
  const name = SL.getState().view.settings.section;
  document.querySelectorAll(".settings-pane").forEach((p) => (p.hidden = p.dataset.section !== name));
  document.querySelectorAll("#settings-nav button").forEach((b) => b.classList.toggle("active", b.dataset.section === name));
}
SL.render((next, prev) => {
  if (next.view.settings !== prev.view.settings) paintSettingsSection();
});

function showSettingsSection(name) {
  if (!SETTINGS_SECTIONS.includes(name)) return;
  SL.dispatch({ type: "settings.section.set", section: name });
  try { localStorage.setItem("settingsSection", name); } catch (e) {}
}
paintSettingsSection();

/// How many runs of Auto are kept (#864), under the 'Store data to train Auto' setting; the button deletes them all, after asking.
async function paintAutoRuns() {
  const out = $("auto-runs-count"), btn = $("auto-runs-delete");
  if (!out || !btn) return;
  let n = 0;
  try {
    const r = await Bus.request("auto.runs.list", { limit: 0 });
    n = (r && Number(r.count)) || 0;
  } catch (e) {
    out.textContent = "";
    btn.disabled = true;
    return;
  }
  out.textContent = n ? `${n} Auto run${n === 1 ? "" : "s"} stored` : "No Auto runs stored";
  btn.disabled = n === 0;
  btn.dataset.count = String(n);
}
$("auto-runs-delete").onclick = async () => {
  const n = Number($("auto-runs-delete").dataset.count) || 0;
  if (!n) return;
  if (!(await askUser(`Delete ${n} stored Auto run${n === 1 ? "" : "s"}? This can't be undone.`, { okLabel: "Delete", cancelLabel: "Keep" }))) return;
  try {
    await Bus.request("auto.runs.remove", {});
  } catch (e) {
    slog(`Auto runs not deleted: ${e}`, "warn");
  }
  paintAutoRuns();
};

/// Settings > Image quality > Trained denoise (#933 S6): what the kept cleaned pictures hold, and the button that sends them to the Recycle Bin.
/// Both ask the backend off the page's thread and say nothing until it answers.
async function paintTrainedCache() {
  const out = $("trained-cache-size"), btn = $("trained-cache-clear");
  if (!out || !btn) return;
  let info = null;
  try {
    info = await invoke("trained_denoise_cache");
  } catch (e) {
    out.textContent = "";
    btn.disabled = true;
    return;
  }
  const bytes = (info && Number(info.bytes)) || 0;
  out.textContent = bytes ? `${fmtBytes(bytes)} kept` : "None kept";
  btn.disabled = bytes === 0;
  btn.dataset.bytes = String(bytes);
}
$("trained-cache-clear").onclick = async () => {
  const btn = $("trained-cache-clear");
  const bytes = Number(btn.dataset.bytes) || 0;
  if (!bytes) return;
  if (!(await askUser(`Send the ${fmtBytes(bytes)} of kept Trained denoise pictures to the Recycle Bin? An export makes one again when it needs it.`, { okLabel: "Clear", cancelLabel: "Keep" }))) return;
  btn.disabled = true;
  $("trained-cache-size").textContent = "Clearing…";
  try {
    await invoke("trained_denoise_cache_clear");
  } catch (e) {
    slog(`Trained denoise pictures not cleared: ${e}`, "warn");
  }
  paintTrainedCache();
};

// ------------------------------------------------------------------ Settings > Images & Analysis (#1064; was Organize > Words for photos, #790 step 2)
// The tag words of the image-text model as a table: a word, the other phrasings it matches (chips), Tag photos (a cut, or none: search only) and its strictness.
// The list is the catalog's (`describe.words.set`); the table is on the page only where the model's text side is installed (`describe_words_get` says).

const WORD_CUT_MIN = 0.5, WORD_CUT_MAX = 5, WORD_CUT_FIRST = 1.5;
/// The model card the "model card" link opens (`app.link.open` opens only the pages the backend lists: this one is listed).
const TAG_MODEL_CARD = "https://huggingface.co/Xenova/clip-vit-base-patch32";
// The list lives on the table itself (dataset.words, dataset.defaults, dataset.timer): no page-level state of its own.
const wordsOf = () => JSON.parse($("word-table").dataset.words || "[]");
const putWords = (list) => { $("word-table").dataset.words = JSON.stringify(list); };

function describeWordsRender() {
  const host = $("word-table");
  host.textContent = "";
  const list = wordsOf();
  const keep = () => putWords(list);
  list.forEach((w, i) => {
    const row = document.createElement("div");
    row.className = "word-row";
    row.dataset.index = String(i);
    const tag = w.cut != null;
    row.innerHTML =
      `<input type="text" class="word-name" maxlength="40" spellcheck="false" aria-label="Word" value="${esc(w.word)}">` +
      `<div class="word-phrases">${(w.phrases || []).map((p, k) => `<span class="chip">${esc(p)}<button type="button" class="icon-btn chip-x" data-k="${k}" aria-label="Remove ${esc(p)}">×</button></span>`).join("")}<input type="text" class="chip-add" maxlength="80" placeholder="Also matches…" aria-label="Another phrasing for ${esc(w.word)}"></div>` +
      `<label class="word-tag"><input type="checkbox" class="word-tagbox"${tag ? " checked" : ""}> Tag photos</label>` +
      (tag ? `<span class="word-strict"><input type="range" class="word-cut" min="${WORD_CUT_MIN}" max="${WORD_CUT_MAX}" step="0.1" value="${w.cut}" aria-label="Strictness of ${esc(w.word)}"> <span class="word-cut-value">${Number(w.cut).toFixed(1)}</span></span>` : "") +
      `<button type="button" class="icon-btn word-remove" aria-label="Remove ${esc(w.word)}" title="Remove">×</button>`;
    const name = row.querySelector(".word-name");
    name.oninput = () => { w.word = name.value; keep(); describeWordsSoon(); };
    row.querySelectorAll(".chip-x").forEach((x) => (x.onclick = () => { w.phrases.splice(Number(x.dataset.k), 1); keep(); describeWordsRender(); describeWordsSoon(); }));
    const add = row.querySelector(".chip-add");
    add.onkeydown = (e) => {
      e.stopPropagation(); // typing is not a key of the app
      if (e.key !== "Enter" && e.key !== ",") return;
      e.preventDefault();
      const t = add.value.trim();
      if (!t) return;
      w.phrases = [...(w.phrases || []), t];
      keep();
      describeWordsRender();
      describeWordsSoon();
      const again = $("word-table").querySelectorAll(".word-row")[i];
      if (again) again.querySelector(".chip-add").focus();
    };
    name.onkeydown = (e) => e.stopPropagation();
    row.querySelector(".word-tagbox").onchange = (e) => {
      w.cut = e.target.checked ? (w.cut != null ? w.cut : WORD_CUT_FIRST) : null;
      keep();
      describeWordsRender();
      describeWordsSoon();
    };
    const cut = row.querySelector(".word-cut");
    if (cut) cut.oninput = () => { w.cut = Number(cut.value); keep(); row.querySelector(".word-cut-value").textContent = w.cut.toFixed(1); describeWordsSoon(); };
    row.querySelector(".word-remove").onclick = () => { list.splice(i, 1); keep(); describeWordsRender(); describeWordsSoon(); };
    host.append(row);
  });
}

/// A change was made: save after a short pause, so one drag of a strictness slider is one save.
function describeWordsSoon() {
  const t = $("word-table");
  clearTimeout(Number(t.dataset.timer));
  t.dataset.timer = String(setTimeout(saveDescribeWords, 500));
}

async function paintDescribeWords() {
  const section = $("describe-words-section");
  if (!section) return;
  let r = null;
  try {
    r = await invoke("describe_words_get");
  } catch (e) {
    r = null;
  }
  section.hidden = !(r && r.available);
  if (!r || !r.available) return;
  $("word-table").dataset.defaults = JSON.stringify(r.defaults || []); // what "Reset to the defaults" puts back
  putWords(r.words || []);
  $("describe-words-note").textContent = "";
  describeWordsRender();
}

async function saveDescribeWords() {
  clearTimeout(Number($("word-table").dataset.timer));
  const err = document.querySelector('.field-error[data-error="describe_words"]');
  const note = $("describe-words-note");
  err.hidden = true;
  note.textContent = "";
  const list = wordsOf();
  if (list.some((w) => !String(w.word).trim())) {
    note.textContent = "A word needs a name before the list is saved.";
    return;
  }
  const words = list.map((w) => ({ word: w.word, cut: w.cut == null ? null : w.cut, phrases: w.phrases || [] }));
  try {
    await Bus.request("describe.words.set", { words });
    note.textContent = "Saved. The tags are being written again.";
  } catch (e) {
    err.textContent = String((e && e.message) || e).replace(/^Error:\s*/, "");
    err.hidden = false;
  }
}

$("word-add").onclick = () => {
  putWords([...wordsOf(), { word: "", cut: null, phrases: [] }]);
  describeWordsRender();
  const rows = $("word-table").querySelectorAll(".word-row");
  rows[rows.length - 1].querySelector(".word-name").focus();
};
$("describe-words-reset").onclick = () => {
  putWords(JSON.parse($("word-table").dataset.defaults || "[]"));
  describeWordsRender();
  saveDescribeWords();
};
$("open-model-card").onclick = () => Bus.request("app.link.open", { url: TAG_MODEL_CARD }).catch((e) => slog(`the model card did not open: ${e}`, "warn"));

/// Fill every field from the settings in force.
function fillSettingsForm() {
  applyTextSize();
  $("lib-root").value = importBase();
  $("tmpl").value = settings.folder_template;
  $("gap").value = settings.gap_secs;
  syncGapPreset();
  $("verify").checked = settings.verify_after_copy;
  $("xmp-sidecars").checked = settings.store_lightroom_sidecars !== false;
  $("hdr-confirm-undo").checked = settings.hdr_confirm_undo !== false;
  $("store-auto-training").checked = settings.store_auto_training !== false;
  $("auto-tag-images").checked = settings.auto_tag_images !== false;
  $("render-above-normal").checked = settings.render_above_normal !== false;
  paintAutoRuns();
  paintTrainedCache();
  $("show-flag-in-preview").checked = settings.show_flag_in_preview !== false;
  $("processing-cover").checked = settings.processing_cover !== false; // on unless turned off (#939)
  $("check-for-updates").checked = settings.check_for_updates !== false; // on unless turned off (#1090)
  $("advance-on-flag").checked = settings.advance_on_flag === true;
  $("auto-wb").checked = settings.auto_wb !== false; // on unless turned off (#1069)
  $("allow-archiving").checked = settings.allow_archiving !== false;
  $("allow-sensitive").checked = settings.allow_sensitive !== false;
  $("allow-locked").checked = settings.allow_locked === true;
  $("unlock-minutes").value = String(Number.isFinite(settings.unlock_minutes) ? settings.unlock_minutes : 10);
  $("wait-card-on").checked = settings.wait_card !== false;
  $("wait-card-secs").value = String(Number.isFinite(settings.wait_card_secs) ? settings.wait_card_secs : 5);
  $("advance-on-flag-help").textContent = advanceHelpText();
  for (const key of Object.keys(BORDER_FIELDS)) $(BORDER_FIELDS[key][0]).value = String(borderValue(key));
  $("export-folder").value = settings.export_folder || "";
  $("lensfun-folder").value = settings.lensfun_folder || "";
  $("lens-correction-default").checked = settings.lens_correction_default !== false;
  $("rcd-preview-view").checked = settings.rcd_preview_view !== false;
  $("rcd-develop").checked = settings.rcd_develop !== false;
  $("rcd-export").checked = settings.rcd_export !== false;
  document.querySelectorAll(".field-error").forEach((e) => (e.hidden = true));
  updateTmplPreview();
  paintFolders();
  paintDescribeWords();
}

/// Settings > Organize > Removed from Storylight (#859): the photos removed with Remove, grouped by collection, each with Bring back.
/// A photo whose file is no longer in the folder cannot come back and says so.
function removedListHtml(removed) {
  if (!removed.length) return `<p class="hint">Nothing has been removed.</p>`;
  const by = new Map();
  for (const r of removed) {
    if (!by.has(r.collection)) by.set(r.collection, { name: r.collection_name, rows: [] });
    by.get(r.collection).rows.push(r);
  }
  let html = "";
  for (const [path, g] of by) {
    const back = g.rows.filter((r) => r.on_disk).map((r) => r.filename);
    html += `<h4><span>${esc(g.name || path)}</span>` +
      (back.length > 1 ? `<button type="button" class="btn" data-bb-coll="${esc(path)}" data-bb-files="${esc(JSON.stringify(back))}">Bring back all ${back.length}</button>` : "") + `</h4>`;
    for (const r of g.rows) {
      const when = r.removed_at ? new Date(r.removed_at * 1000).toLocaleDateString() : "";
      html += `<div class="rm-row"><span class="rm-name" title="${esc(path)}">${esc(r.filename)}</span><span class="rm-when">${esc(when)}</span>` +
        (r.on_disk
          ? `<button type="button" class="btn" data-bb-coll="${esc(path)}" data-bb-files="${esc(JSON.stringify([r.filename]))}">Bring back</button>`
          : `<span class="rm-gone">its file is no longer in the folder</span>`) + `</div>`;
    }
  }
  return html;
}

async function loadRemovedList() {
  const box = $("removed-list");
  if (!box) return;
  try {
    const r = await Bus.request("photo.removed.list", {});
    box.innerHTML = removedListHtml((r && r.removed) || []);
  } catch (e) {
    box.textContent = `Could not read the list: ${e}`;
  }
}

if ($("removed-list")) {
  $("removed-list").addEventListener("click", async (e) => {
    const b = e.target.closest("[data-bb-coll]");
    if (!b) return;
    b.disabled = true;
    try {
      await Bus.request("photo.restore.run", { collection: b.dataset.bbColl, files: JSON.parse(b.dataset.bbFiles) });
    } catch (err) {
      alert(`Could not bring these photos back: ${err}`);
    }
    loadRemovedList();
  });
}
if (window.Bus) window.Bus.on("photo.remove.changed", () => { if ($("removed-list") && onScreen("settings")) loadRemovedList(); });

/// Show the Settings tab, at `section` when one is named (and the one last shown otherwise).
function openSettings(section) {
  if (section) showSettingsSection(section);
  fillSettingsForm();
  loadRemovedList();
  refreshClaudeStatus();
  loadDevSettings();
  // Bindings save the moment they are pressed. Defined in library.js, which loads after this file.
  renderKeymapEditor();
  // develop.js, likewise loaded after this file.
  renderTechOrderEditor();
  // labels.js, likewise: the names of the five color labels.
  renderLabelNames();
  // collection-status.js, likewise: the list of collection statuses.
  renderCollectionStatusSettings();
  showView("settings");
}
// Ctrl+, (the keymap's openSettings, rebindable) and the openSettings command open the tab.
window.addEventListener("keydown", (e) => {
  if (typeof keyAction !== "function" || (typeof keymapCapture !== "undefined" && keymapCapture)) return;
  if (keyAction(e) !== "openSettings") return;
  e.preventDefault();
  openSettings();
});
Bus.on("settings.requested", (p) => openSettings(p && SETTINGS_SECTIONS.includes(p.section) ? p.section : undefined));

// Keys pressed inside a modal dialog stay in it (#410). The shortcuts (flags, arrows, Enter, Escape, the crop tool) are
// listeners on the window and the document; without this, a key on a Settings control also drove the screen behind
// it (P flagged a photo, Enter on Save opened Develop). A listener on the dialog itself stops the event bubbling
// out of it; the controls' own handling and the dialog's own Escape are untouched. The message panel's
// Ctrl+Shift+M works everywhere, so it passes.
for (const dlg of document.querySelectorAll("dialog")) {
  dlg.addEventListener("keydown", (e) => {
    if (e.ctrlKey && e.shiftKey && e.code === "KeyM") return;
    e.stopPropagation();
  });
}

// ------------------------------------------------- Advanced: Claude Code

/// Label the Advanced button for whatever is actually true on this machine:
/// Claude Code missing, Node missing, already registered, or ready to go.
async function refreshClaudeStatus() {
  const btn = $("claude-setup");
  const out = $("claude-status");
  btn.disabled = true;
  out.textContent = "Checking…";
  let st;
  try {
    st = await invoke("claude_code_status");
  } catch (e) {
    out.textContent = `Could not check: ${e}`;
    return;
  }
  if (!st.installed) {
    out.textContent = "Claude Code not detected on this machine.";
  } else if (st.registered && st.current && st.skills_current) {
    out.textContent = "Already set up.";
    btn.disabled = false; // re-running is harmless and refreshes the path
    btn.textContent = "Re-register";
  } else if (st.registered && st.current) {
    // Registered, but the skills are missing or from an older build.
    out.textContent = "Set up, but the Storylight skills are missing or out of date.";
    btn.disabled = false;
    btn.textContent = "Update skills";
  } else if (st.registered) {
    out.textContent = "Registered, but pointing at a different copy of Storylight.";
    btn.disabled = false;
    btn.textContent = "Set up MCP for Claude Code";
  } else {
    out.textContent = "";
    btn.disabled = false;
    btn.textContent = "Set up MCP for Claude Code";
  }
}

$("claude-setup").onclick = async () => {
  const btn = $("claude-setup");
  const out = $("claude-status");
  btn.disabled = true;
  out.textContent = "Setting up…";
  try {
    out.textContent = await invoke("claude_code_setup");
    slog("registered MCP server with Claude Code");
  } catch (e) {
    out.textContent = String(e);
    slog(`Claude Code setup failed: ${e}`, "warn");
    btn.disabled = false;
  }
};
// ------------------------------------------------- Advanced: developer mode

/// The dev settings as last read, or null when they could not be read, in
/// which case Save leaves them alone rather than overwrite them with blanks.
// (devSettings, the developer settings in force, is data.app.devSettings)

async function loadDevSettings() {
  devSettings = null;
  try {
    paintDevSettings(await invoke("dev_settings_get"));
  } catch (e) {
    $("dev-paths").textContent = `Could not read the developer settings: ${e}`;
  }
}

// Where the dev-tools MCP server stands on this machine (SettingsView.server).
// (devServer, the dev server's status, is data.app.devServer)

/// The reminder under "Developer mode" (JW, 2026-09-06): Claude Code needs the
/// dev tools server added as its own MCP server. Shown only while the box is
/// ticked, and says what is missing: not installed, or not in this repo's .mcp.json.
function paintDevServerNote() {
  const note = $("dev-server-note");
  if (!note) return;
  const on = $("dev-mode").checked;
  note.hidden = !on;
  if (!on) return;
  const sv = devServer;
  const parts = [
    "Claude Code also needs the dev tools server added as its own MCP server, storylight-dev. It is separate from the Storylight server, so it works with this app closed.",
  ];
  if (!sv || !sv.installed) {
    parts.push("It is not installed yet: run cargo build -p storylight-devtools, then scripts\\install-dev-mcp.ps1.");
  } else {
    parts.push(`Installed at ${sv.path}.`);
  }
  if (sv && !sv.registered) {
    parts.push(`This repo's .mcp.json does not list storylight-dev, so sessions started in it won't have the tools. Add it there, or elsewhere with: claude mcp add storylight-dev -- ${sv.path || "<path to storylight-dev-mcp.exe>"}`);
  } else {
    parts.push("This repo's .mcp.json lists it, so a Claude session started in the repo has the tools after it restarts.");
  }
  note.textContent = parts.join(" ");
}

/// Fill the fields from a SettingsView; an empty field shows the folder it
/// resolves to as its placeholder.
function paintDevSettings(view) {
  const s = view.settings;
  devSettings = s;
  applyDevMode(!!s.dev_mode);
  $("dev-mode").checked = !!s.dev_mode;
  devServer = view.server || null;
  $("dev-mode").onchange = paintDevServerNote;
  paintDevServerNote();
  $("dev-repo").value = s.repo || "";
  $("dev-wt-root").value = s.worktree_root || "";
  $("dev-max-builds").value = s.max_builds || 1;
  $("dev-repo").placeholder = view.paths ? view.paths.repo : "the checkout this app was built in";
  $("dev-wt-root").placeholder = view.paths ? view.paths.worktree_root : "beside the checkout, named <checkout>-wt";
  $("dev-paths").textContent = view.problem || `Dev data is kept in ${view.paths.db}`;
}

function devSettingsFromForm() {
  const n = Math.round(Number($("dev-max-builds").value)) || 1;
  return {
    dev_mode: $("dev-mode").checked,
    repo: $("dev-repo").value.trim(),
    worktree_root: $("dev-wt-root").value.trim(),
    max_builds: Math.min(3, Math.max(1, n)),
  };
}

/// The example folder under the pattern: the backend works it out with the import's own rule (import.template.example.get), so the page keeps no copy of it. The answer
/// is dropped if the boxes changed while it was coming.
// loose-state: #1070 (Code Reviewer's yes): which ask of the example the page waits for, so a stale answer is dropped
let tmplAsk = 0;
async function updateTmplPreview() {
  const ask = ++tmplAsk;
  const template = $("tmpl").value, root = $("lib-root").value;
  try {
    const r = await Bus.request("import.template.example.get", { template, root });
    if (ask === tmplAsk) $("tmpl-preview").textContent = `Example: ${r.example}`;
  } catch (e) {
    if (ask === tmplAsk) $("tmpl-preview").textContent = "";
  }
}
/// The gap is stored in seconds (#gap, a hidden field); a person sees a preset, or "Custom…" with a box in minutes under it (#1061).
/// `keepCustom`: the minutes box is being typed in, so a number that happens to equal a preset leaves it showing.
function syncGapPreset(keepCustom) {
  const secs = Number($("gap").value);
  const sel = $("gap-preset");
  const preset = [...sel.options].some((o) => o.value !== "" && o.value === String(secs));
  sel.value = preset && keepCustom !== true ? String(secs) : "";
  $("gap-custom").hidden = sel.value !== "";
  if (document.activeElement !== $("gap-minutes")) $("gap-minutes").value = Number.isFinite(secs) && secs > 0 ? String(Math.round((secs / 60) * 100) / 100) : "";
}
$("gap-preset").onchange = () => {
  if ($("gap-preset").value) {
    $("gap").value = $("gap-preset").value;
    syncGapPreset();
    $("gap").dispatchEvent(new Event("change"));
  } else {
    $("gap-custom").hidden = false; // "Custom…": the minutes box shows, with the gap it has now
    $("gap-minutes").focus();
  }
};
$("gap-minutes").oninput = () => {
  const m = $("gap-minutes").value === "" ? NaN : Number($("gap-minutes").value);
  $("gap").value = Number.isFinite(m) ? String(Math.round(m * 60)) : "";
  syncGapPreset(true);
};
$("gap-minutes").onchange = () => $("gap").dispatchEvent(new Event("change"));
/// The token buttons under the subfolder pattern put their token at the cursor (#1061: no list of tokens to type from memory).
$("import-tokens").onclick = (e) => {
  const b = e.target.closest("[data-token]");
  if (!b) return;
  const t = $("tmpl");
  const at = t.selectionStart ?? t.value.length;
  t.setRangeText(b.dataset.token, at, t.selectionEnd ?? at, "end");
  t.focus();
  t.dispatchEvent(new Event("input"));
  t.dispatchEvent(new Event("change"));
};
// loose-state: #1070 (Code Reviewer's yes): the pause timer of typing in the pattern box
let tmplTimer = null;
const tmplPreviewSoon = () => { clearTimeout(tmplTimer); tmplTimer = setTimeout(updateTmplPreview, 150); }; // typing asks once it pauses
$("tmpl").oninput = tmplPreviewSoon;
$("lib-root").oninput = tmplPreviewSoon;
$("browse-root").onclick = async () => {
  const d = await open({ directory: true, title: "Choose the folder imports go into (inside one of your listed folders)", defaultPath: $("lib-root").value || (settings.folders && settings.folders[0] ? settings.folders[0].path : undefined) });
  if (d) {
    $("lib-root").value = d;
    updateTmplPreview();
    $("lib-root").dispatchEvent(new Event("change"));
  }
};
$("browse-export").onclick = async () => {
  const d = await open({ directory: true, title: "Choose the folder exports go to", defaultPath: $("export-folder").value || undefined });
  if (d) {
    $("export-folder").value = d;
    $("export-folder").dispatchEvent(new Event("change"));
  }
};
$("browse-lensfun").onclick = async () => {
  const d = await open({ directory: true, title: "Choose the lensfun database folder (its data/db)", defaultPath: $("lensfun-folder").value || undefined });
  if (d) {
    $("lensfun-folder").value = d;
    $("lensfun-folder").dispatchEvent(new Event("change"));
  }
};
// No link opener is wired into the app, so the address is shown and copied.
$("copy-lensfun-url").onclick = async () => {
  try { await navigator.clipboard.writeText($("lensfun-url").textContent.trim()); } catch (e) { slog(`lensfun link not copied: ${e}`, "warn"); }
};
// ------------------------------------------------------------------ Settings > Organize > Folders (#896; was Settings > Overflow, #884)
// The folders Storylight looks in for photos (JW: "a list of all folders where it looks for images"): a folder each, the Online or Offline word (asked of
// the backend, which looks at the drive), add and remove, and a Read now for each (Synchronize of that one folder, `library.sync.run` with its path:
// progress, Cancel, one report line). The folders a folder skips and the ones it marks Sensitive are shown as they are and
// not edited here. Each change saves as every setting does, so a refusal is said under the list and a folder on a drive that is not there saves.

// What `folder_states` last said, [{path, online, writable}] in the saved order, and the running read's task id, are kept on the page's own elements (no
// state of their own to keep honest): the words of the rows read the first, the buttons the second.
function folderStatesGet() {
  try {
    return JSON.parse($("folder-list").dataset.states || "[]");
  } catch (e) {
    return [];
  }
}
function folderTaskGet() {
  const v = $("folder-list").dataset.task;
  return v ? Number(v) : null;
}
function folderTaskSet(id) {
  if (id === null) delete $("folder-list").dataset.task;
  else $("folder-list").dataset.task = String(id);
}

/// Where an import goes by default: the import destination, else the default folder itself (a screen not yet filled).
const importBase = () => ((settings && (settings.import_destination || (defaultFolder(settings) || {}).path)) || "").trim();

function folderRowHtml(f, i) {
  const list = (a) => (a && a.length ? a.map((p) => esc(p)).join("; ") : "none");
  return (
    `<div class="ov-place" data-ov="${i}">` +
    `<div class="ov-top"><b class="ov-name">${esc(f.name || "New folder")}</b><span class="ov-state"></span><span class="ov-role"></span>` +
    `<button type="button" class="btn ov-read">Read now</button><button type="button" class="btn ov-remove">Remove</button></div>` +
    `<div class="row"><input type="text" class="ov-path" value="${esc(f.path || "")}" placeholder="M:\\media" aria-label="Folder"><button type="button" class="btn ov-browse">Browse&hellip;</button></div>` +
    `<label class="ov-ro" title="Storylight writes nothing in a Read-only folder: no sidecars, no moves, no HDR output, and imports cannot go into it."><input type="checkbox" class="ov-readonly"${f.read_only ? " checked" : ""}> Read-only</label>` +
    `<label class="ov-ro" title="A folder that appears in here is added to the Library. One that disappears is not removed."><input type="checkbox" class="ov-addnew"${f.add_new === false ? "" : " checked"}> Add new folders automatically</label>` +
    `<div class="ov-list">Skipped: ${list(f.exclude)}</div><div class="ov-list">Sensitive: ${list(f.sensitive)}</div></div>`
  );
}

/// The folders the form shows, as settings: a row with no path yet (just added) is not saved until it has one. With none listed and an import folder
/// typed, that folder is the first one listed (the old "library folder": typing it was adding it).
function foldersFromForm() {
  const host = $("folder-list");
  const saved = settings.folders || [];
  let list;
  if (!host || host.dataset.painted !== "1") list = saved; // not drawn yet: the saved ones travel as they were
  else {
    list = [...host.querySelectorAll(".ov-place")]
      .map((r) => {
        const old = saved[Number(r.dataset.ov)] || null; // a row added now has no saved self (index -1)
        const path = r.querySelector(".ov-path").value.trim();
        return { path, name: old && old.path === path ? old.name || "" : "", exclude: old ? old.exclude || [] : [], sensitive: old ? old.sensitive || [] : [], read_only: r.querySelector(".ov-readonly").checked, add_new: r.querySelector(".ov-addnew").checked };
      })
      .filter((f) => f.path !== "");
  }
  const dest = ($("lib-root") && $("lib-root").value.trim()) || "";
  if (!list.length && dest) list = [{ path: dest, name: "", exclude: [], sensitive: [], read_only: false }];
  return list;
}

/// Draw each saved folder, then ask which are there.
function paintFolders() {
  const host = $("folder-list");
  if (!host) return;
  const list = settings.folders || [];
  host.innerHTML = list.length ? list.map(folderRowHtml).join("") : `<p class="hint" id="folder-none">No folder yet. Add one, like E:\\Photography.</p>`;
  host.dataset.painted = "1";
  host.querySelectorAll(".ov-place").forEach(wireFolderRow);
  paintFolderButtons();
  refreshFolderStates();
}

async function refreshFolderStates() {
  try {
    $("folder-list").dataset.states = JSON.stringify((await invoke("folder_states")) || []);
  } catch (e) {
    $("folder-list").dataset.states = "[]";
  }
  paintFolderStates();
}

/// The Online / Offline word of each row (of the folder as saved; a row not saved yet says so), and which one imports go into.
function paintFolderStates() {
  document.querySelectorAll("#folder-list .ov-place").forEach((r) => {
    const el = r.querySelector(".ov-state");
    const st = folderStatesGet()[Number(r.dataset.ov)];
    const here = r.querySelector(".ov-path").value.trim();
    const known = st && here !== "" && st.path.trim() === here;
    el.textContent = known ? (st.online ? "Online" : "Offline") : "Not saved yet";
    el.classList.toggle("online", !!known && st.online);
    el.classList.toggle("offline", !!known && !st.online);
    r.querySelector(".ov-role").textContent = known && st.writable ? "imports go here" : "";
    // the folder imports go into stays writable until another import folder is chosen (the backend refuses a Read-only import folder too)
    const ro = r.querySelector(".ov-readonly");
    ro.disabled = !!known && st.writable;
    ro.title = ro.disabled ? "Imports go into this folder. Choose another import folder under Settings > Import first." : "";
  });
}

function wireFolderRow(row) {
  const changed = async () => {
    const before = JSON.stringify(foldersFromForm().map((f) => f.path));
    await saveSettings();
    // saved as typed: draw again from the saved folders (rows are numbered by them); a refusal leaves what was typed where it is
    if (JSON.stringify((settings.folders || []).map((f) => f.path)) === before && ![...document.querySelectorAll("#folder-list .ov-path")].some((i) => i.value.trim() === "")) paintFolders();
    else paintFolderStates();
    paintFolderButtons();
  };
  row.querySelector(".ov-path").addEventListener("change", changed);
  row.querySelector(".ov-readonly").addEventListener("change", changed);
  row.querySelector(".ov-addnew").addEventListener("change", changed);
  row.querySelector(".ov-browse").onclick = async () => {
    const p = row.querySelector(".ov-path");
    const d = await open({ directory: true, title: "Choose a folder Storylight looks in", defaultPath: p.value || undefined });
    if (d) {
      p.value = d;
      p.dispatchEvent(new Event("change"));
    }
  };
  row.querySelector(".ov-remove").onclick = async () => {
    const saved = Number(row.dataset.ov) >= 0;
    const path = row.querySelector(".ov-path").value.trim();
    if (saved && !(await askUser(`Remove the folder “${((settings.folders || [])[Number(row.dataset.ov)] || {}).name || path}”? Its collections stay in Storylight; the photos are not touched.`, { okLabel: "Remove", cancelLabel: "Keep" }))) return;
    row.remove();
    if (saved) {
      await changed();
      if ((settings.folders || []).some((f) => f.path === path)) paintFolders(); // the backend refused (the import folder is in it): the row comes back
    }
    else if (!document.querySelector("#folder-list .ov-place")) paintFolders();
  };
  row.querySelector(".ov-read").onclick = () => readFolder(row.querySelector(".ov-path").value.trim(), Number(row.dataset.ov));
}

$("folder-add").onclick = () => {
  const host = $("folder-list");
  const none = $("folder-none");
  if (none) none.remove();
  host.dataset.painted = "1";
  host.insertAdjacentHTML("beforeend", folderRowHtml({ name: "", path: "", exclude: [], sensitive: [], read_only: false }, -1));
  const row = host.lastElementChild;
  wireFolderRow(row);
  paintFolderStates();
  paintFolderButtons();
  row.querySelector(".ov-path").focus();
};

/// Each row's Read now button's face: its word, the progress while a read runs (on the row that runs it, Cancel); off for a folder not saved yet and
/// for every other row while one runs.
function paintFolderButtons() {
  const host = $("folder-list");
  if (!host) return;
  const running = folderTaskGet();
  const t = running === null ? null : (typeof tasksList !== "undefined" ? tasksList : []).find((x) => x.id === running);
  host.querySelectorAll(".ov-place").forEach((r) => {
    const b = r.querySelector(".ov-read");
    const saved = Number(r.dataset.ov) >= 0 && r.querySelector(".ov-path").value.trim() !== "";
    const mine = running !== null && String(r.dataset.reading) === "1";
    if (running === null) {
      b.textContent = "Read now";
      b.disabled = !saved;
      b.title = "Walk this folder and add the collections found. Nothing is copied or written to it.";
    } else if (mine) {
      b.disabled = false;
      b.textContent = t && t.done ? `Cancel · ${t.done} folder${t.done === 1 ? "" : "s"} read` : "Cancel · reading folders…";
      b.title = "Stop reading. What it has added stays; read it again to finish.";
    } else {
      b.disabled = true;
      b.textContent = "Read now";
    }
  });
}

/// Read one folder: Synchronize of that folder alone.
async function readFolder(path, index) {
  if (folderTaskGet() !== null) {
    cancelTask(folderTaskGet());
    return;
  }
  try {
    const r = await Bus.request("library.sync.run", { path });
    folderTaskSet(r.task);
    document.querySelectorAll("#folder-list .ov-place").forEach((x) => (x.dataset.reading = Number(x.dataset.ov) === index ? "1" : ""));
    $("folder-report").textContent = "";
    paintFolderButtons();
  } catch (e) {
    showKeyHint(`Couldn't read the folder: ${String(e).replace(/^Error: /, "")}`);
  }
}

Bus.on("task/", (payload, msg) => {
  if (folderTaskGet() === null || !payload || payload.id !== folderTaskGet()) return;
  if (msg.topic === "task/progress") return void paintFolderButtons();
  if (msg.topic !== "task/done" && msg.topic !== "task/error") return;
  folderTaskSet(null);
  document.querySelectorAll("#folder-list .ov-place").forEach((x) => (x.dataset.reading = ""));
  const text = payload.detail === "cancelled" ? "Stopped. What was read stays; read again to finish." : String(payload.detail || "");
  $("folder-report").textContent = text;
  slog(`folder read: ${text}`);
  paintFolderButtons();
  refreshFolderStates();
  if (typeof openCollection !== "undefined" && !openCollection && onScreen("library")) renderLibraryRoot(); // the new collections show
});

/// The settings as the form has them now.
function settingsFromForm() {
  return {
    // the folder list and where imports go (#896): the library root and the read-in-place places are derived from them by the backend
    folders: foldersFromForm(),
    import_destination: $("lib-root").value.trim(),
    folder_template: $("tmpl").value,
    gap_secs: Number($("gap").value),
    verify_after_copy: $("verify").checked,
    store_lightroom_sidecars: $("xmp-sidecars").checked,
    hdr_confirm_undo: $("hdr-confirm-undo").checked,
    store_auto_training: $("store-auto-training").checked,
    auto_tag_images: $("auto-tag-images").checked,
    render_above_normal: $("render-above-normal").checked,
    show_flag_in_preview: $("show-flag-in-preview").checked,
    processing_cover: $("processing-cover").checked,
    check_for_updates: $("check-for-updates").checked,
    advance_on_flag: $("advance-on-flag").checked,
    auto_wb: $("auto-wb").checked,
    allow_archiving: $("allow-archiving").checked,
    allow_sensitive: $("allow-sensitive").checked,
    allow_locked: $("allow-locked").checked,
    unlock_minutes: Number($("unlock-minutes").value),
    wait_card: $("wait-card-on").checked,
    wait_card_secs: Number($("wait-card-secs").value),
    border_flagged: Number($("border-flagged").value),
    border_selected: Number($("border-selected").value),
    border_active: Number($("border-active").value),
    select_wash: Number($("select-wash").value),
    large_text: largeTextChosen(),
    stack_fan_wide: wideFanChosen(),
    export_folder: $("export-folder").value.trim(),
    lensfun_folder: $("lensfun-folder").value.trim(),
    lens_correction_default: $("lens-correction-default").checked,
    rcd_preview_view: $("rcd-preview-view").checked,
    rcd_develop: $("rcd-develop").checked,
    rcd_export: $("rcd-export").checked,
  };
}

/// Where a refusal is said: under the field the message names ("folders: this folder does not exist"), or in the
/// log when it names none.
function showSettingsProblem(e) {
  const msg = String((e && e.message) || e);
  const m = /^(\w+): (.*)$/s.exec(msg);
  const at = m && document.querySelector(`.field-error[data-error="${m[1]}"]`);
  if (at) {
    at.textContent = m[2];
    at.hidden = false;
  } else {
    slog(`settings not saved: ${msg}`, "error");
  }
}

// Each setting saves when it changes (#674): no Save button. A refusal is said next to the field, the field keeps
// what was typed, and the settings in force stay as they were (SHL-32: they are the app's only once the save succeeded).
// loose: the settings save queue: a promise chain
let settingsSaving = Promise.resolve();
function saveSettings() {
  settingsSaving = settingsSaving.then(async () => {
    const prevGap = settings.gap_secs;
    const next = settingsFromForm();
    document.querySelectorAll(".field-error").forEach((e) => (e.hidden = true));
    let stored;
    try {
      stored = await Bus.request("ingest.settings.set", { settings: next }); // a merge: the fields the form owns; the backend keeps the rest (#1062)
    } catch (e) {
      showSettingsProblem(e);
      return;
    }
    SL.dispatch({ type: "fact/settings.loaded", settings: stored && typeof stored === "object" ? stored : { ...settings, ...next } }); // the page's copy is the backend's reply, already normalized (its derived folder fields too) derived as before
    applyBorderSettings();
    applyTextSize();
    if (settings.gap_secs !== prevGap) await scan();
    else render();
  });
  return settingsSaving;
}
for (const id of ["lib-root", "tmpl", "gap", "verify", "xmp-sidecars", "hdr-confirm-undo", "store-auto-training", "auto-tag-images", "render-above-normal", "show-flag-in-preview", "processing-cover", "check-for-updates", "export-folder", "lensfun-folder", "lens-correction-default", "rcd-preview-view", "rcd-develop", "rcd-export", "border-flagged", "border-selected", "border-active", "select-wash", "allow-archiving", "allow-sensitive", "allow-locked", "unlock-minutes", "wait-card-on", "wait-card-secs"]) {
  $(id).addEventListener("change", saveSettings);
}
async function saveDevSettings() {
  if (!devSettings) return; // unread: do not overwrite them with blanks
  try {
    // What was saved comes back; the fields are what the person typed, so only the state around them is taken.
    const view = await Bus.request("dev.settings.set", { settings: devSettingsFromForm() });
    devSettings = view.settings;
    devServer = view.server || null;
    applyDevMode(!!view.settings.dev_mode);
    paintDevServerNote();
    $("dev-paths").textContent = view.problem || `Dev data is kept in ${view.paths.db}`;
  } catch (e) {
    slog(`developer settings not saved: ${e}`, "warn");
  }
}
for (const id of ["dev-mode", "dev-repo", "dev-wt-root", "dev-max-builds"]) $(id).addEventListener("change", saveDevSettings);
{
  // The Import screen's Utilities menu (#675): the top bar's Rescan moved here.
  $("import-actions").innerHTML = headerMenuHtml("import-utilities", "Utilities", "utilities", importUtilitiesCardHtml());
  wireHeaderMenus($("import-actions"));
  $("rescan-cards").onclick = () => {
    closeHeaderMenus();
    loadDevices();
  };
}

// ------------------------------------------------------------------ develop

const viewportEl = $("viewport");
const statsEl = $("stats");

// Overlays currently open over Develop, by name (and the element each draws in, when it gave one) — see
// suspendViewportForOverlay.
// loose: overlay elements of the viewport: DOM bookkeeping
const viewportOverlays = new Map();
// loose: a framework handle (observer, directive, animation frame): not state
const overlayWatchers = new Map(); // name -> the ResizeObserver on its element

/// Whether two boxes (anything with left, top, right and bottom) share any area: boxes that only touch do not (#718).
function rectsOverlap(a, b) {
  return a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
}

/// Whether any open overlay is over the photo's rectangle `r`. An overlay that gave no element is taken to cover it (the
/// safe answer: the photo steps aside); one that gave an element covers it only where that element's box overlaps.
function overlayOverPhoto(r) {
  for (const el of viewportOverlays.values()) {
    if (!el) return true;
    if (el.hidden) continue;
    const b = el.getBoundingClientRect();
    if (b.width > 0 && b.height > 0 && rectsOverlap(b, r)) return true;
  }
  return false;
}

/// Whether the photo's still is wanted for rectangle `r`: some overlay over the photo does not bring its own picture. An overlay whose element says
/// `data-own-picture` (the "processing" cover, #939: a blurred thumbnail) stands in for the photo itself, so the renderer draws no still for it.
function overlayNeedsStill(r) {
  for (const el of viewportOverlays.values()) {
    if (!el) return true;
    if (el.hidden || el.dataset.ownPicture === "1") continue;
    const b = el.getBoundingClientRect();
    if (b.width > 0 && b.height > 0 && rectsOverlap(b, r)) return true;
  }
  return false;
}

/// The still of the picture that stands where the native photo was, while an overlay is over it (#718): the photo is a
/// native window that paints above every HTML element, so it is taken out of the way, and this picture of it (one fit
/// draw and readback on the render thread) is shown in its place so the photo seems to stay.
// loose: a timer or a request token: bookkeeping for one async job, not state
let stillSeq = 0;
function showViewportStill(r) {
  const img = $("viewport-still");
  if (!img) return;
  const mine = ++stillSeq;
  img.style.left = `${r.x}px`;
  img.style.top = `${r.y}px`;
  img.style.width = `${r.width}px`;
  img.style.height = `${r.height}px`;
  if (img.dataset.for === `${Math.round(r.width)}x${Math.round(r.height)}:${currentDevelopPath}` && img.src) {
    img.hidden = false;
    return;
  }
  const t = performance.now();
  invoke("develop_still", { longEdge: Math.max(64, Math.round(Math.max(r.width, r.height))) })
    .then((url) => {
      if (mine !== stillSeq || !url) return; // closed or moved on: a newer answer decides
      img.src = url;
      img.dataset.for = `${Math.round(r.width)}x${Math.round(r.height)}:${currentDevelopPath}`;
      img.hidden = false;
      slog(`develop still shown in ${Math.round(performance.now() - t)} ms`, "info");
    })
    .catch(() => {});
}
function hideViewportStill() {
  stillSeq++;
  const img = $("viewport-still");
  if (img) {
    img.hidden = true;
    img.dataset.for = ""; // the photo may be edited before the next time: draw it again then
  }
}

function syncViewportRect() {
  if (typeof removeCursor === "function") removeCursor(); // a resize or leaving Develop (#1168)
  if (!onScreen("develop")) {
    hideViewportStill();
    return;
  }
  const r = viewportEl.getBoundingClientRect();
  if (viewportOverlays.size && overlayOverPhoto(r)) {
    // An overlay is open over the photo: keep the native photo out of its way, and show a still of it.
    invoke("set_viewport_rect", { x: 0, y: 0, w: 0, h: 0 }).catch(() => {});
    if (overlayNeedsStill(r)) showViewportStill(r);
    else hideViewportStill();
    return;
  }
  hideViewportStill();
  invoke("set_viewport_rect", { x: r.x, y: r.y, w: r.width, h: r.height }).catch(
    (e) => (statsEl.textContent = `viewport error: ${e}`)
  );
}
const startViewportObserver = () => new ResizeObserver(syncViewportRect).observe(viewportEl);

// Moving the window to a monitor of another scale changes `devicePixelRatio` but not #viewport's size in CSS pixels, so
// the observer above stays quiet and the native photo window would keep its old pixel size and place (#359). The
// ratio's media query changes when the ratio does; the photo is placed again, and the query armed for the new ratio.
// `media` is `matchMedia`, passed so a check can stand in for the display.
function watchDevicePixelRatio(media = matchMedia, ratio = () => devicePixelRatio) {
  const query = media(`(resolution: ${ratio()}dppx)`);
  query.addEventListener(
    "change",
    () => {
      syncViewportRect();
      watchDevicePixelRatio(media, ratio);
    },
    { once: true }
  );
}
watchDevicePixelRatio();

// The Develop photo is a native Win32 window composited ABOVE the webview, so no
// DOM overlay's z-index can sit on top of it (docs/app.md "traps"). A top-bar
// dropdown (the Tasks panel) that extends over the viewport rectangle is clipped
// by it. Fix the same way we hide the viewport when leaving Develop: give it a
// zero rect while the overlay is open, and restore it (to the real element rect)
// when it closes. A no-op outside Develop, where there's no viewport to cover.
//
// Counted by name, not toggled: with the Tasks panel AND the health dropdown
// open, closing one must not bring the photo back over the other. And
// `syncViewportRect` honours the set too, so a resize, or arriving in Develop
// with a panel already open, doesn't restore the photo underneath it either.
// (`viewportOverlays` is declared above syncViewportRect, which reads it.)
//
// Only an overlay that overlaps the photo hides it (#718): pass the element the overlay draws in as `el`, and the photo
// stays where it is while that element is clear of it (the Utilities card on the right-hand panel); an overlay with no
// element is taken to cover it. The element is watched, so a panel that grows over the photo later still moves it.
function suspendViewportForOverlay(suspend, who = "overlay", el = null) {
  if (suspend) {
    viewportOverlays.set(who, el);
    if (el && !overlayWatchers.has(who) && typeof ResizeObserver !== "undefined") {
      const ro = new ResizeObserver(syncViewportRect);
      ro.observe(el);
      overlayWatchers.set(who, ro);
    }
  } else {
    viewportOverlays.delete(who);
    const ro = overlayWatchers.get(who);
    if (ro) ro.disconnect();
    overlayWatchers.delete(who);
  }
  syncViewportRect();
}

// Develop is entered from the Library (openInDevelop/stepDevelop in
// library.js) — sliders live in develop.js (buildDevelopPanel / pushDevelop).

// ------------------------------------------------------------------ export (#84)
// "Export..." saves photos with their Develop edits as full-size JPEGs (quality 100) in the one
// export folder, a setting (settings.export_folder; JW item 143). The first export asks for it
// when it is not set; "Change folder..." and the Settings screen set the same value. The backend
// runs the export as a task; the Tasks panel shows it, and when it ends a dialog says what happened.
// (exportsRunning, task id -> the folder it writes to, is data.tasks.exports)

// Ask where photos are kept and save it as the library folder (#1123): the picker starts in the user's Pictures folder. Welcome's first question
// and an import with no library folder are this one flow. Resolves true when it was saved; false when the picker was closed or the save refused.
async function chooseLibraryFolder() {
  let start;
  try { start = await window.__TAURI__.path.pictureDir(); } catch (_) {} // no Pictures folder: the picker starts where the system puts it
  const dir = await open({ directory: true, title: "Where do you want to store your photos?", defaultPath: start });
  if (!dir) return false;
  // the list gains the folder (unless a writable one already holds it) and imports go into it: only the fields this owns (#1062)
  const listed = (settings && settings.folders) || [];
  const held = listed.some((f) => !f.read_only && folderHolds(f.path, dir));
  const change = { folders: held ? listed : [...listed, { path: dir }], import_destination: dir };
  let stored;
  try {
    stored = await Bus.request("ingest.settings.set", { settings: change });
  } catch (e) {
    slog(`library folder not saved: ${e}`, "error");
    try { await window.__TAURI__.dialog.message(`The folder was not saved: ${(e && e.message) || e}`, { title: "Your photos", kind: "error" }); } catch (_) {}
    return false;
  }
  SL.dispatch({ type: "fact/settings.loaded", settings: stored && typeof stored === "object" ? stored : { ...settings, ...change } });
  return true;
}

// Ask for the export folder and save it as the setting. The folder, or null when the person
// cancelled or it could not be saved (that is said).
async function chooseExportFolder() {
  const dest = await open({
    directory: true,
    defaultPath: settings.export_folder || undefined,
    title: "Choose the folder exports go to",
  });
  if (!dest) return null;
  let stored;
  try {
    stored = await Bus.request("ingest.settings.set", { settings: { export_folder: dest } }); // only the field this owns (#1062)
  } catch (e) {
    slog(`export folder not saved: ${e}`, "error");
    try { await window.__TAURI__.dialog.message(`The export folder was not saved: ${(e && e.message) || e}`, { title: "Export", kind: "error" }); } catch (_) {}
    return null;
  }
  SL.dispatch({ type: "fact/settings.loaded", settings: stored && typeof stored === "object" ? stored : { ...settings, export_folder: dest } });
  return dest;
}

// Export `paths` to the export folder. `change` asks for a folder first (the "Change folder..."
// control: it sets the setting, then exports); so does an export with no folder set yet.
async function exportPhotos(paths, { change = false } = {}) {
  if (!paths || !paths.length) return;
  if (change || !settings.export_folder) {
    if (!(await chooseExportFolder())) return;
  }
  const dest = settings.export_folder;
  try {
    const id = (await Bus.request("photo.export.run", { paths })).task;
    exportsRunning.set(id, dest);
    slog(`export started: ${paths.length} photo(s) to ${dest}`);
  } catch (e) {
    slog(`export refused: ${e}`, "error");
    try { await window.__TAURI__.dialog.message(String(e), { title: "Export", kind: "error" }); } catch (_) {}
  }
}

Bus.on("task/", async (payload, msg) => {
  const ended = msg.topic === "task/done" || msg.topic === "task/error";
  const dest = ended && payload ? exportsRunning.get(payload.id) : undefined;
  if (dest === undefined) return;
  exportsRunning.delete(payload.id);
  if (msg.topic === "task/error") {
    slog(`export did not finish: ${payload.detail}`, "error");
    try { await window.__TAURI__.dialog.message(`${payload.label}: ${payload.detail}`, { title: "Export", kind: "error" }); } catch (_) {}
    return;
  }
  slog(`export finished: ${payload.detail} in ${dest}`);
  if (await askUser(`${payload.detail}.\n\n${dest}`, { title: "Export", kind: "info", okLabel: "Show folder", cancelLabel: "Close" })) {
    invoke("ingest_reveal", { path: dest }).catch(() => {});
  }
});

// ------------------------------------------------------------- background tasks
// The tasks button mirrors the backend task registry: a spinner + count while
// anything runs, and a dropdown panel listing every queued/running/finished
// task with live progress. Everything here is fed by `tasks://changed` events.

// (tasksList, the task registry's list, is data.tasks.list)
/// Tasks whose Cancel was pressed (ids), so the button says so until the task ends.
// loose: a queue or set of work in flight: bookkeeping, not state
const tasksCancelling = new Set();

/// Ask the backend to stop task `id` (the generic task.cancel).
function cancelTask(id) {
  tasksCancelling.add(id);
  renderTasksPanel();
  Bus.request("task.cancel", { task: id }).catch((e) => {
    tasksCancelling.delete(id);
    renderTasksPanel();
    slog(`cancel task ${id} failed: ${e}`, "warn");
  });
}

function renderTasksButton() {
  const btn = $("tasks-btn");
  if (!btn) return;
  const running = tasksList.filter((t) => t.state === "running").length;
  btn.classList.toggle("busy", running > 0);
  // Built once: rebuilding it on every update restarted the spinner's turn (SHL-35). Only the text
  // changes, and the spinner is shown while anything runs.
  let spin = btn.querySelector(".spin");
  let label = btn.querySelector(".tasks-label");
  if (!spin || !label) {
    btn.innerHTML = `<span class="spin" style="visibility:hidden"></span><span class="tasks-label">Tasks</span>`;
    spin = btn.querySelector(".spin");
    label = btn.querySelector(".tasks-label");
  }
  spin.style.visibility = running ? "" : "hidden"; // (it keeps its room: the button does not change width when a task starts, #973)
  label.textContent = running ? `${running} task${running === 1 ? "" : "s"}` : "Tasks";
  const panel = $("tasks-panel");
  if (panel && !panel.hidden) renderTasksPanel();
}

/// The icons of the panel's left column (#1166): the word each carries as its tooltip and accessible name, and its glyph.
const TASK_ICONS = {
  running: ["Running", ""],
  waiting: ["Waiting", ""],
  done: ["Done", "\u2713"],
  failed: ["Failed", "\u2715"],
  cancelled: ["Cancelled", "\u2013"],
};
const taskIcon = (t) => (t.state === "running" ? (t.waiting ? "waiting" : "running") : t.state === "done" ? "done" : t.detail === "cancelled" ? "cancelled" : "failed");
/// Running first, then waiting, both in the order they started (so rows don't swap places while they work), then the finished, newest first.
const taskRank = (t) => (t.state !== "running" ? 2 : t.waiting ? 1 : 0);
const tasksInOrder = (list) => [...list].sort((a, b) => taskRank(a) - taskRank(b) || (taskRank(a) === 2 ? (b.finished_ms || 0) - (a.finished_ms || 0) : a.started_ms - b.started_ms) || a.id - b.id);

/// What a task's row says beside its icon.
function taskBody(t) {
  const pct = t.total ? Math.round((t.done / t.total) * 100) : 0;
  const secs = (((t.finished_ms || Date.now()) - t.started_ms) / 1000).toFixed(1);
  // A chore the throttle is holding at red hasn't started its work: say
  // it is waiting and why, rather than "running 0 / N" (tasks.rs `waiting`).
  const waiting = t.state === "running" && t.waiting;
  // a task with no total shows what it has counted, alone
  const count = waiting ? "waiting" : t.state !== "running" ? "" : t.total ? `${t.done} / ${t.total}` : t.done ? String(t.done) : "";
  const body = waiting
    ? `<div class="task-detail">${esc(machineWaitLine() || "Waiting until the machine is less busy")} · ${secs}s</div>`
    : t.state === "running"
      ? (t.total ? `<div class="scan-track"><div class="scan-fill" style="width:${pct}%"></div></div>` : "")
      : `<div class="task-detail">${esc(taskIcon(t) === "cancelled" ? "Cancelled" : t.detail || "")} · ${secs}s</div>`;
  // A running task that can be stopped has a Cancel button (task.cancel, #588 4b). It reads "Cancelling..." once
  // pressed, until the task ends and the row changes.
  const cancel = t.state === "running" && t.cancellable
    ? `<button type="button" class="task-cancel link" data-task="${t.id}"${tasksCancelling.has(t.id) ? " disabled" : ""}>${tasksCancelling.has(t.id) ? "Cancelling..." : "Cancel"}</button>`
    : "";
  return `<div class="task-top"><span class="task-label">${esc(t.label)}</span><span class="task-state">${count}</span>${cancel}</div>${body}`;
}

/// The panel is drawn again several times a second while anything works, so a row is kept and only what changed in it is changed: a
/// rebuilt (or moved) ring starts its turn again (SHL-35).
function renderTasksPanel() {
  const panel = $("tasks-panel");
  if (!panel) return;
  const have = new Map([...panel.children].map((el) => [el.dataset.key, el]));
  const wanted = tasksInOrder(tasksList).map((t) => {
    const key = `t${t.id}`;
    let row = have.get(key);
    if (!row) {
      row = document.createElement("div");
      row.dataset.key = key;
      row.dataset.task = t.id;
      row.innerHTML = `<span class="task-icon" role="img"></span><div class="task-main"></div>`;
    }
    const kind = taskIcon(t);
    const [icon, main] = row.children;
    if (icon.dataset.icon !== kind) {
      icon.dataset.icon = kind;
      icon.title = TASK_ICONS[kind][0];
      icon.setAttribute("aria-label", TASK_ICONS[kind][0]);
      icon.textContent = TASK_ICONS[kind][1];
    }
    const cls = `task-row ${t.state}${kind === "waiting" ? " waiting" : ""}`;
    if (row.className !== cls) row.className = cls;
    const body = taskBody(t);
    if (main._html !== body) main.innerHTML = main._html = body;
    return row;
  });
  const freeze = freezeLine(lastHealthTick && lastHealthTick.lastFreeze);
  if (freeze) {
    const row = have.get("freeze") || document.createElement("div");
    row.dataset.key = "freeze";
    row.className = "task-row done";
    const html = `<span class="task-icon"></span><div class="task-main"><div class="task-top"><span class="task-label">${esc(freeze)}</span></div></div>`;
    if (row._html !== html) row.innerHTML = row._html = html;
    wanted.push(row); // at the bottom: the rows above it keep their places (the no-jump rule, #960)
  }
  if (!wanted.length) {
    const empty = document.createElement("div");
    empty.className = "task-empty";
    empty.textContent = "No background tasks yet this session.";
    panel.replaceChildren(empty);
    return;
  }
  const keep = new Set(wanted);
  [...panel.children].forEach((el) => keep.has(el) || el.remove());
  // placed from the last up, so a row that keeps its neighbour below is never taken out of the page
  let below = null;
  for (let i = wanted.length - 1; i >= 0; i--) {
    const row = wanted[i];
    if (row.parentNode !== panel || row.nextSibling !== below) panel.insertBefore(row, below);
    below = row;
  }
}
$("tasks-panel") && $("tasks-panel").addEventListener("click", (e) => {
  const b = e.target.closest(".task-cancel");
  if (b) cancelTask(Number(b.dataset.task));
});

listen("tasks://changed", (ev) => {
  tasksList = ev.payload || [];
  renderTasksButton();
  paintSyncButton();
  homeTasksChanged();
});

$("tasks-btn").onclick = async () => {
  const panel = $("tasks-panel");
  if (panel.hidden) {
    try {
      tasksList = await invoke("tasks_list");
    } catch {}
    renderTasksPanel();
    panel.hidden = false;
    suspendViewportForOverlay(true, "tasks", panel); // let the panel show over the Develop photo, if it is over it
  } else {
    panel.hidden = true;
    suspendViewportForOverlay(false, "tasks");
  }
};

// Click-away or Esc closes the panel.
function closeTasksPanel() {
  const panel = $("tasks-panel");
  if (!panel || panel.hidden) return;
  panel.hidden = true;
  suspendViewportForOverlay(false, "tasks");
}
window.addEventListener("pointerdown", (e) => {
  const btn = $("tasks-btn");
  if (!$("tasks-panel").contains(e.target) && !(btn && btn.contains(e.target))) closeTasksPanel();
});

/// ONE rule for Esc (#847): whatever consumes an Esc says so, so no screen also goes back on the same key. A floating thing that is open
/// (the "processing" cover, a header card, the health dropdown, the Tasks panel, the Copy settings or Vibes card) takes the Esc FIRST, here, in the capture
/// phase, and stops it for every other handler; the screen's own back handlers (Develop, HDR, the drawer, preview-view, Winnow) never
/// see that key. True when one closed. goBack asks it too, so the mouse's Back button closes the overlay before it leaves the screen.
function closeTopOverlay() {
  if (typeof basketPreviewClose === "function" && basketPreviewClose()) return true; // the Import card's photo preview (R21)
  if (typeof processingShown === "function" && processingShown()) { closeProcessing(); return true; } // the "processing" cover (#939) is over everything else
  if (document.getElementById("art-filters")) { closeArtFilters(); return true; } // it covers everything else (#1145)
  if (headerMenuOpen()) { closeHeaderMenus(); return true; }
  const dd = $("health-dropdown");
  if (dd && !dd.hidden) { closeHealthDropdown(); return true; }
  const tp = $("tasks-panel");
  if (tp && !tp.hidden) { closeTasksPanel(); return true; }
  if (document.getElementById("copy-card")) { closeCopyCard(); return true; }
  if (document.getElementById("vibe-card")) { closeVibeCard(); return true; }
  return false;
}
window.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || e.isComposing) return;
  if (SL.getState().view.palette.open) return; // the palette has its own Esc (palette.js), first among equals
  if (closeTopOverlay()) {
    e.preventDefault();
    e.stopImmediatePropagation();
  }
}, true);

// ------------------------------------------- Lightroom-is-also-running warning

// Both apps write the same .xmp sidecars and neither is a live sync partner
// for the other, so concurrent editing silently loses whichever change was
// written first. Checked on every focus rather than once at startup: Lightroom
// is usually launched *after* Storylight is already open, and focus is exactly
// the moment the user came back from doing something else.
// (lrWarningDismissed is view.prefs.lrWarningDismissed)

async function checkLightroom() {
  let running = false;
  try {
    running = await invoke("lightroom_running");
  } catch (e) {
    return; // never let a heuristic break the app
  }
  if (!running) lrWarningDismissed = false; // re-arm once it goes away
  setNotice("lightroom", running && !lrWarningDismissed, LR_WARNING_TEXT, LR_ACTIONS);
}

const LR_WARNING_TEXT = "Lightroom seems to also be running. If that's true, PLEASE don't edit files in both Lightroom and Storylight. It's not clear what would happen, and we don't feel like handling that in the code \u2014 we'd rather write features.";
const LR_ACTIONS = [{
  label: "Dismiss",
  title: "Dismiss until it next regains focus",
  onclick: () => {
    lrWarningDismissed = true;
    setNotice("lightroom", false);
  },
}];
window.addEventListener("focus", checkLightroom);
checkLightroom();

// ------------------------------------------------------------------ boot

/// Show a fatal-startup error on the intro screen itself: the loader replaces its
/// status line with the message and holds the splash (no outro), with an OK button
/// that quits — there is nothing to recover to when the library could not open.
function showStartupError(msg) {
  if (window.SLLoading && SLLoading.error) {
    SLLoading.error(msg || "Storylight couldn't start.", () => invoke("quit_app").catch(() => {}));
  }
}

async function startApp() {
  // A fatal backend startup error (most likely: the catalog is a newer schema
  // than this build understands) means the catalog never came up, so normal init
  // would fail. Show the error over the intro screen and stop.
  let startupErr = null;
  try { startupErr = await invoke("startup_error"); } catch { /* command missing on older build */ }
  if (startupErr) { showStartupError(startupErr); return; }
  try {
    await loadSettings();
  } catch (e) {
    // Without its settings the app cannot start; say so on the splash instead of leaving it up for ever (SHL-36).
    showStartupError(`Storylight couldn't read its settings: ${(e && e.message) || e}`);
    return;
  }
  // Land on Home; scan for cards in the background so the Import tab is ready.
  showHome();
  loadDevices();
}

// Everything that starts work of its own (timers, observers, the first requests) starts here, once, when the page has finished loading:
// by then every classic script has run, so what a timer or an IPC reply asks for is defined. (Started from main.js's own top level these
// ran between two script tags, and a call into a later file threw a ReferenceError that the code then had to guard against.)
function startMain() {
  buildDevelopPanel();
  startBuildInfo();
  startCatalogNotice();
  startScreenReports();
  startViewportObserver();
  startApp();
}
if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", startMain);
else startMain();
