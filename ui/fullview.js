// Full-view (#605): one photo of an open stack at the whole window, shown from the rendered
// picture the backend keeps (`rendered://`, app/src-tauri/src/rendered.rs), so an edited photo
// shows its edits without a raw decode. A sheet over the Library, not a view of its own: the
// stack drawer stays where it was underneath, and Back lands on it with this frame focused.
//
// Opened by a double click on a drawer frame, `/full` in the palette. Arrows step through the
// stack, P / X / U flag the photo shown, Edit (the button, Enter or E) goes into Develop on it,
// S and Esc leave. Develop's Back returns here (library.js, backToGrouping).
//
// Zoom (#605, JW 2026-09-20): a click zooms in 2x on the point clicked, up to 8x of the fitted
// size; a drag pans; Back (Esc, the mouse's side button) zooms out one level before it leaves.
// A percentage of full resolution shows large and half-transparent for 8 s after the zoom
// changes, and while the mouse is in the bottom-left quadrant (#624). The rendered picture is
// 2560 px on its long edge; zoomed past that, the part in view (and a margin around it) is drawn
// from the raw at full resolution, one photosite to a pixel, as Develop's 100% window does
// (#636), and laid over the picture when it arrives.

// Where full-view is, which stack and photos it steps through and whether Back returns to preview-view are in the store (view.library.full); the object only reads them through.
// loose: full-view's plumbing while it is open (the decoded pictures, the timers, the sizes asked for), not state
let fullView = null; // { full, deep, deepAsks, ... } plus frames, g, fromPreview, index, level, cx, cy read from the store

const FV_ZOOM_STEP = 2;     // magnification per click, as Develop's
const FV_ZOOM_MAX = 3;      // 2x, 4x, 8x of the fitted size
const FV_RENDER_PX = 2560;  // the rendered picture's long edge (rendered.rs LONG_EDGE)
const FV_DEEP_MARGIN = 0.2; // the full-resolution window reaches this far past the view, each way
const FV_DRAG_PX = 4;       // a press that moves less than this is a click
// loose: a tuning constant that a test shortens
let FV_PCT_MS = 8000;       // how long the percentage stays after a zoom (a test shortens it)
// loose: a tuning constant that a test shortens
let FV_DEEP_MS = 180;       // how long the view rests before the full-resolution window is asked for
const FV_DEEP_MAX_WAITS = 4; // ...but a view that keeps changing is asked for after this many waits anyway: the wait can never be starved (#958)
// When the detail chip shows (JW 215): 10 s after a photo is first shown; while a better level is loading or might load, and 10 s after it arrives;
// whenever the mouse moves over the picture, until 2 s after it stops. The windows overlap and the latest end wins; otherwise it fades out.
const FV_CHIP_FIRST_MS = 10000, FV_CHIP_AFTER_MS = 10000, FV_CHIP_MOUSE_MS = 2000;
// "preview" is the chip's word for the `rendered` level (the 2560-px picture), not the preview view.
const FV_CHIP_WORDS = { thumb: "thumb", rendered: "preview", full: "full res" };

/// The frames a full-view steps through: the open drawer's order when it is showing, else the
/// stack's own; hidden ones (a Lightroom-merged DNG, a flag the filter hides) are skipped.
function fullViewFrames(g, collection = false, home = false) {
  if (home) return g.frames && g.frames.length ? g.frames : homePhotoFrames(); // one given photo, or Welcome's tiles
  if (collection) return collectionCoverFrames();
  const drawer = stackOpen() && loupeFrames.length ? loupeFrames : g.frames;
  return drawer.filter((f) => !isIgnored(f) && framePasses(f.path));
}

/// The photos full-view steps through when it was opened on a single from the collection's grid (#928): each card's photo, in
/// the grid's order (a stack shows its cover), the ones the flag filter hides left out.
function collectionCoverFrames() {
  const out = [];
  for (const s of visibleStacks(groupings, flagFilter)) {
    // the photo the card shows on top (its last sheet): rankFrames() names its winner by FILENAME, so it is looked up here, never used as a frame (#1094)
    const top = s.frames.length > 1 ? stackCardSheets(s).slice(-1)[0] : null;
    const cover = (top && s.frames.find((x) => x.path === top)) || s.frames[0];
    if (cover && !isIgnored(cover) && framePasses(cover.path)) out.push(cover);
  }
  return out;
}

/// The photos Welcome shows as tiles, in their on-screen order (#928): the list full-view steps through when a tile opened it.
function homePhotoFrames() {
  return [...document.querySelectorAll("#home-body .home-photo[data-path]")].map((el) => ({ path: el.dataset.path, filename: el.dataset.name || el.dataset.path })); // the tile carries the reply's name for its photo
}

/// One photo on its own in full-view, over whatever screen is showing (#942): a search hit in a collection that has not been grouped yet has no
/// stack to open, but the photo is there to look at. Esc leaves it; Edit opens Develop on it.
function openPhotoAloneInFullView(path) {
  const filename = String(path).split(/[\/]/).pop();
  return fullViewOpen(path, { key: HOME_FULL_KEY, frames: [{ path, filename }], count: 1 }, { home: true });
}

/// A click on one of Welcome's photo tiles: full-view on it, stepping through Welcome's tiles; Esc is Welcome again, Edit is Develop (#928).
function openHomePhotoInFullView(path) {
  return fullViewOpen(path, { key: HOME_FULL_KEY, frames: [], count: 0 }, { home: true });
}

/// Double-click or Enter on a single (an unstacked photo): full-view on it, stepping through the collection's photos (#928). False when
/// the photo is not among the ones the grid shows.
function openSingleInFullView(g) {
  return !!g.frames[0] && fullViewOpen(g.frames[0].path, g, { collection: true });
}

/// The index a step of `delta` from `index` lands on in a stack of `count`, or -1 at either end.
/// Stepping stops at the ends (the stack is the unit being judged), as the drawer's arrows do.
function fullViewStepTarget(index, delta, count) {
  const to = index + delta;
  return to < 0 || to >= count ? -1 : to;
}

/// The rendered picture's address: the same origin form as `thumbSrc`, long edge by `px`.
/// It carries the photo's edit version (`renderEditVersion`, #834): a new edit is a new address.
const renderedSrc = (path, px = FV_RENDER_PX) => `http://rendered.localhost/?path=${encodeURIComponent(pathKey(path))}&px=${px}${renderEditVersion(path)}`;

/// The full-resolution window `win` (x, y, w, h as fractions of the picture) of a photo, at 1:1.
const renderedWindowSrc = (path, win) => `http://rendered.localhost/?path=${encodeURIComponent(pathKey(path))}&win=${win.map((v) => +v.toFixed(5)).join(",")}`;

/// The key full-view carries when Welcome's tiles opened it: no stack of the catalog has it.
const HOME_FULL_KEY = "(welcome)";

const fullViewIsOpen = () => !!SL.getState().view.library.full;

/// The glow on the big photo (#614): `el` takes the photo's flag and the class that draws it, when
/// the setting is on. Shared by full-view and the preview-view. Never called for Develop.
function flagGlowPaint(el, path) {
  const on = !(typeof settings !== "undefined" && settings && settings.show_flag_in_preview === false);
  el.classList.toggle("flag-glow", on);
  el.dataset.flag = on ? flagWord(path) : "none";
}

// ---- zoom: the arithmetic, apart from the page so a test can drive it -------------------

/// Where the picture sits, fitted into a `vw` x `vh` window at aspect `A` (w/h): CSS px.
function fullViewFit(vw, vh, A) {
  const fw = Math.min(vw, vh * A);
  const fh = fw / A;
  return { fw, fh, left: (vw - fw) / 2, top: (vh - fh) / 2 };
}

/// The stage's transform for zoom `level` centred on (`cx`, `cy`), in picture units (0..1). The
/// centre is clamped so the picture never leaves a gap it did not have when fitted.
function fullViewTransform(vw, vh, A, level, cx, cy) {
  const f = fullViewFit(vw, vh, A);
  const s = Math.pow(FV_ZOOM_STEP, level);
  const halfW = Math.min(1, vw / (s * f.fw)) / 2;
  const halfH = Math.min(1, vh / (s * f.fh)) / 2;
  cx = Math.max(halfW, Math.min(1 - halfW, cx));
  cy = Math.max(halfH, Math.min(1 - halfH, cy));
  return { ...f, s, cx, cy, tx: vw / 2 - s * (f.left + cx * f.fw), ty: vh / 2 - s * (f.top + cy * f.fh) };
}

/// The picture point under window point (`px`, `py`) for a transform from `fullViewTransform`.
function fullViewPointAt(t, px, py) {
  return { x: ((px - t.tx) / t.s - t.left) / t.fw, y: ((py - t.ty) / t.s - t.top) / t.fh };
}

// (The zoom as JW reads it, zoomPercent, and when its badge is on, makeZoomBadge, are ui/zoompct.js: Develop uses the same two.)

/// The photo's full-resolution size as full-view draws it: the catalog's oriented size, turned and
/// cropped by the stored edit. Null when the size is not known.
function fullViewFullSize(dims, edit) {
  if (!dims || !(dims[0] > 0) || !(dims[1] > 0)) return null;
  let [w, h] = dims;
  const e = edit || {};
  if ((((e.rotate_quarters || 0) % 2) + 2) % 2 === 1) [w, h] = [h, w];
  const cw = 1 - (e.crop_left || 0) - (e.crop_right || 0);
  const ch = 1 - (e.crop_top || 0) - (e.crop_bottom || 0);
  return { w: Math.max(1, Math.round(w * cw)), h: Math.max(1, Math.round(h * ch)) };
}

/// Whether what is on screen is finer than the rendered picture can give: the raw is worth asking
/// for. `fullLong` is the photo's own long edge (Infinity when unknown).
const fullViewNeedsDeep = (shownLongDevicePx, fullLong) => shownLongDevicePx > FV_RENDER_PX && fullLong > FV_RENDER_PX;

/// What the window shows of the picture, as fractions (x, y, w, h), for a transform from
/// `fullViewTransform`.
function fullViewVisible(t, vw, vh) {
  const w = Math.min(1, vw / (t.s * t.fw)), h = Math.min(1, vh / (t.s * t.fh));
  return [t.cx - w / 2, t.cy - h / 2, w, h];
}

/// The part to draw at full resolution for a view: the view and `FV_DEEP_MARGIN` of it beyond each
/// side (so a short pan stays covered), kept inside the picture.
function fullViewDeepWindow(vis) {
  const mx = vis[2] * FV_DEEP_MARGIN, my = vis[3] * FV_DEEP_MARGIN;
  const x0 = Math.max(0, vis[0] - mx), y0 = Math.max(0, vis[1] - my);
  const x1 = Math.min(1, vis[0] + vis[2] + mx), y1 = Math.min(1, vis[1] + vis[3] + my);
  return [x0, y0, x1 - x0, y1 - y0];
}

/// Whether the window `have` takes in all of `vis` (a small slack for rounding).
const fullViewCovers = (have, vis) =>
  !!have && have[0] <= vis[0] + 1e-4 && have[1] <= vis[1] + 1e-4 && have[0] + have[2] >= vis[0] + vis[2] - 1e-4 && have[1] + have[3] >= vis[1] + vis[3] - 1e-4;

// ---- the sheet -------------------------------------------------------------------------

function fullViewEl() {
  let el = document.getElementById("fullview");
  if (el) return el;
  el = document.createElement("div");
  el.id = "fullview";
  el.className = "fullview";
  // STYLE.md "Screen layout" exception (#673): full-view is the bare photo; its bar is an overlay on the picture (name,
  // place in the stack, flag), not a header with rows, and Esc leaves it.
  el.innerHTML =
    `<div class="fv-glow"></div>` +
    `<div class="fv-stage">` +
    `<img class="fv-thumb" alt="" draggable="false">` +
    `<img class="fv-pic" alt="" draggable="false">` +
    `<img class="fv-deep" alt="" draggable="false">` +
    `</div>` +
    `<div class="fv-bar"><span class="fv-name"></span><span class="fv-pos"></span><span class="fv-flag"></span><span class="fv-sl" title="${SHORTLIST_MARK_TITLE}" hidden>Shortlisted</span></div>` +
    `<div class="fv-pct"></div>` +
    `<div class="fv-chip" role="status" hidden></div>` +
    `<button class="btn small fv-edit" type="button" title="Open in Develop (Enter, E)">Edit</button>`;
  document.body.appendChild(el);
  el.querySelector(".fv-edit").addEventListener("click", () => fullViewEdit());
  // right-click: preview-view's menu (#1187)
  el.addEventListener("contextmenu", (ev) => {
    if (!fullView) return;
    ev.preventDefault();
    const path = fullView.frames[fullView.index].path;
    showPathMenu(ev.clientX, ev.clientY, { paths: [path], offline: !fullView.home && !!(openCollection && openCollection.offline), rotate: true });
  });
  el.addEventListener("pointermove", () => { if (fullView) { fullViewChipHold(FV_CHIP_MOUSE_MS); fullViewChipPaint(); } }); // the chip is up while the mouse moves, then 2 s (#958)
  el.querySelector(".fv-thumb").addEventListener("load", () => fullViewChipPaint());
  el.querySelector(".fv-chip").addEventListener("click", (e) => {
    if (e.target.closest("[data-chip-retry]")) fullViewChipRetry();
  });
  el.querySelector(".fv-chip").addEventListener("pointerdown", (e) => e.stopPropagation()); // a click on the chip is not a click on the picture
  el.querySelector(".fv-chip").addEventListener("pointerup", (e) => e.stopPropagation());
  const pic = el.querySelector(".fv-pic");
  pic.addEventListener("load", () => {
    pic.classList.add("shown");
    pic.dataset.loaded = pic.getAttribute("src"); // the picture asked for has arrived (#837: the "Rendering…" pill goes)
    renderPillSyncViews();
    fullViewApply(false); // its own shape may differ from the stand-in's
  });
  pic.addEventListener("error", () => {
    // Nothing could be drawn (an unplugged card, a format that does not draw): the stand-in stays.
    pic.classList.remove("shown");
    pic.dataset.failed = pic.getAttribute("src");
    slog(`full-view: the rendered picture did not load (${(fvShown || "")}); the camera's stays`, "warn");
    fullViewAskGone(pic);
    renderPillSyncViews();
    fullViewChipPaint();
  });
  const deep = el.querySelector(".fv-deep");
  deep.style.inset = "auto"; // placed by fullViewApply, over the part of the picture it was drawn for
  deep.style.objectFit = "fill";
  el.addEventListener("pointerdown", fullViewPointerDown);
  el.addEventListener("pointermove", fullViewPointerMove);
  el.addEventListener("pointerup", fullViewPointerUp);
  el.addEventListener("pointercancel", () => (fullViewDrag = null));
  el.addEventListener("pointerleave", () => fullViewBadge.hover(false));
  return el;
}

/// Open full-view on `path`, a frame of `g`. False when the photo is not in the stack.
function fullViewOpen(path, g, { fromPreview = false, collection = false, home = false } = {}) {
  if (!g) return false;
  const frames = fullViewFrames(g, collection, home);
  const index = frames.findIndex((f) => f && f.path === path);
  if (index < 0) return false;
  // one frame without a path would make every read of the list throw and the viewer unleavable: refuse the list and stay closed
  if (frames.some((f) => !f || typeof f.path !== "string" || !f.path)) {
    slog(`full-view not opened: a frame of its list has no path (${frames.filter((f) => !f || !f.path).length} of ${frames.length})`, "error");
    return false;
  }
  // fromPreview: it was opened from preview-view (level 3), which is where Back returns to (#743)
  // The plumbing (the frames, the decoded pictures, the timers) is this object; where the viewer is (the photo's index, the zoom level
  // and the centre) is in the store, view.library.full, and reads and writes of those four go there.
  if (g.key !== SLState.GRID_KEY && !home && !SL.getState().data.stacks[g.key]) SL.dispatch({ type: "fact/stack.put", stack: g }); // the stack it steps through is among the stacks (the Grid view's synthetic one is derived instead, #839)
  if (fullView) { fullViewDeepRelease(); fullViewDeepReset(); } // one already open (/full again): the backend's hold on its photo goes first (#849)
  fullView = { collection, home, full: null, deep: null, deepAsks: 0, deepUrl: "", deepTimer: null, deepSeq: 0, deepHeld: false };
  let fvMemo = { g: null, paths: null, frames: null };
  Object.defineProperty(fullView, "g", { enumerable: true, configurable: true, get: () => { const st = SL.getState(); return SLState.stackByKey(st.view, st.data, (st.view.library.full || {}).stack); } });
  Object.defineProperty(fullView, "fromPreview", { enumerable: true, configurable: true, get: () => !!(SL.getState().view.library.full || {}).fromPreview });
  Object.defineProperty(fullView, "frames", {
    enumerable: true,
    configurable: true,
    get: () => {
      const f = SL.getState().view.library.full || {};
      const sg = fullView.g;
      if (fvMemo.g === sg && fvMemo.paths === f.paths) return fvMemo.frames;
      const byPath = new Map(((sg && sg.frames) || []).map((fr) => [fr.path, fr]));
      // a photo that left the stack while full-view is open keeps its place in the list (the index stays right)
      const frames = (f.paths || []).map((p) => byPath.get(p) || { path: p, filename: Places.leaf(String(p || "")) });
      fvMemo = { g: sg, paths: f.paths, frames };
      return frames;
    },
  });
  for (const k of ["index", "level", "cx", "cy"]) {
    Object.defineProperty(fullView, k, {
      enumerable: true,
      configurable: true,
      get: () => (SL.getState().view.library.full || {})[k],
      set: (v) => SL.dispatch({ type: "full.patch", patch: { [k]: v } }),
    });
  }
  SL.dispatch({ type: "full.open", stack: g.key, paths: frames.map((f) => f.path), index, level: 0, cx: 0.5, cy: 0.5, fromPreview });
  EvLog.click("open.fullview", { path: openCollection ? openCollection.path : undefined, photo: path.split(/[\\/]/).pop() });
  fullViewEl().hidden = false;
  applyBodyClasses();
  slog(`full-view open: ${path}`);
  fullViewShow();
  return true;
}

/// The aspect (w/h) the picture is drawn at: the rendered picture's own once it has loaded (an
/// edit's crop changes it), else the edit's, else the stand-in's, else 3:2.
function fullViewAspect() {
  const el = fullViewEl();
  const pic = el.querySelector(".fv-pic");
  if (pic.naturalWidth > 0 && pic.naturalHeight > 0) return pic.naturalWidth / pic.naturalHeight;
  if (fullView && fullView.full) return fullView.full.w / fullView.full.h;
  const th = el.querySelector(".fv-thumb");
  if (th.naturalWidth > 0 && th.naturalHeight > 0) return th.naturalWidth / th.naturalHeight;
  return 1.5;
}

/// Put the photo at the current index on screen: the thumbnail at once, the rendered picture
/// over it as it arrives, fitted (a new photo starts unzoomed).
/// The photo full-view is showing right now, so a move of the store's index (a flag took the photo out of the filter) can tell it to follow.
// loose: the path full-view's picture is showing: bookkeeping for the follow, not state
let fvShown = null;
function fullViewFollow() {
  if (!fullView) return;
  const f = fullView.frames[fullView.index];
  if (f && f.path !== fvShown) fullViewShow();
}

function fullViewShow() {
  if (!fullView) return;
  const { frames, index } = fullView;
  const f = frames[index];
  fvShown = f ? f.path : null;
  if (f) EvLog.ask("fullview", { photo: f.filename || f.path.split(/[\\/]/).pop() }); // #959: counts from this ask, not from the view's open
  const el = fullViewEl();
  const pic = el.querySelector(".fv-pic");
  fullViewDeepRelease();
  fullViewDeepReset();
  pic.classList.remove("shown");
  fullView.level = 0;
  fullView.cx = fullView.cy = 0.5;
  fullView.full = null;
  // the picture appearing, for the event log (#818): the thumbnail first, then the rendered one over it
  const seenAs = (src) => () => {
    if (fvShown === f.path) EvLog.visible("fullview", { path: openCollection ? openCollection.path : undefined, photo: f.filename || f.path, extra: { src } });
  };
  el.querySelector(".fv-thumb").addEventListener("load", seenAs("thumb"), { once: true });
  pic.addEventListener("load", seenAs("rendered"), { once: true });
  el.querySelector(".fv-thumb").src = thumbSrc(f.path, 1024);
  renderPicAsk(pic, renderedSrc(f.path), true);
  renderPillSyncViews();
  el.querySelector(".fv-name").textContent = f.filename || Places.leaf(f.path);
  el.querySelector(".fv-pos").textContent = frames.length > 1 ? `${index + 1} of ${frames.length}` : "";
  fullViewPaintFlag();
  Bus.send("recent.photo.add", { path: f.path });
  prefetchEdits([f.path]);
  fullViewApply(true);
  fullViewLoadSize(f.path);
}

/// The photo's full-resolution size, for the percentage and for knowing when the raw is worth
/// asking for; read from the catalog's dimensions and the stored edit.
function fullViewLoadSize(path) {
  const dims = dimsMap[pathKey(path)];
  peekEdit(path)
    .catch(() => null)
    .then((edit) => {
      if (!fullView || fullView.frames[fullView.index].path !== path) return;
      fullView.full = fullViewFullSize(dims, edit);
      fullViewApply(true);
    });
}

/// Draw the zoom: the stage's transform, the percentage, and the raw when it is now worth asking
/// for. `showPct` when the zoom (or the photo) changed; a pan or a load does not flash the label.
function fullViewApply(showPct) {
  if (!fullView) return;
  const el = fullViewEl();
  const vw = el.clientWidth, vh = el.clientHeight;
  if (!vw || !vh) return;
  const A = fullViewAspect();
  const t = fullViewTransform(vw, vh, A, fullView.level, fullView.cx, fullView.cy);
  fullView.cx = t.cx;
  fullView.cy = t.cy;
  fullView.t = t;
  el.querySelector(".fv-stage").style.transform = `translate(${t.tx}px, ${t.ty}px) scale(${t.s})`;
  el.classList.toggle("fv-zoomed", fullView.level > 0);
  // The flag glow while zoomed (#636): the picture's rectangle where the zoom has put it, in window pixels, behind the
  // stage, so the glow keeps its size (a drop-shadow on the scaled picture would grow with the zoom). Past the window's
  // edge there is nothing to glow around, so it is only seen while the picture's edge is.
  const glow = el.querySelector(".fv-glow");
  glow.style.left = `${t.tx + t.s * t.left}px`;
  glow.style.top = `${t.ty + t.s * t.top}px`;
  glow.style.width = `${t.s * t.fw}px`;
  glow.style.height = `${t.s * t.fh}px`;
  const dpr = window.devicePixelRatio || 1;
  const widthDevice = t.s * t.fw * dpr;
  const label = fullView.full ? zoomPercent(widthDevice, fullView.full.w) : "";
  const pct = el.querySelector(".fv-pct");
  pct.textContent = label;
  if (label && showPct) fullViewBadge.show();
  const longDevice = Math.max(widthDevice, t.s * t.fh * dpr);
  const fullLong = fullView.full ? Math.max(fullView.full.w, fullView.full.h) : Infinity;
  const vis = fullViewVisible(t, vw, vh);
  fullViewDeepPlace();
  if (fullView.level > 0 && fullViewNeedsDeep(longDevice, fullLong)) {
    if (!fullViewCovers(fullView.deep, vis)) fullViewDeepSchedule();
  } else {
    fullViewDeepReset(); // fitted, or nothing finer to show: the rendered picture alone
  }
  fullViewChipPaint();
}

// ---- the detail chip (#958): which level of detail the picture shows, and what is on its way ----------------------------

const FV_EYES = {
  // a heavily pixelated eye, a softer one, a smooth one
  thumb: '<svg class="fv-eye" viewBox="0 0 24 16" aria-hidden="true" shape-rendering="crispEdges"><path d="M8 2h8v2h4v2h2v4h-2v2h-4v2H8v-2H4v-2H2V6h2V4h4z" fill="currentColor"/><path d="M10 6h4v4h-4z" fill="#000" opacity=".55"/></svg>',
  rendered: '<svg class="fv-eye" viewBox="0 0 24 16" aria-hidden="true"><path d="M2 8c3-4 6-6 10-6s7 2 10 6c-3 4-6 6-10 6S5 12 2 8z" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" stroke-dasharray="3 1.5"/><circle cx="12" cy="8" r="3" fill="currentColor"/></svg>',
  full: '<svg class="fv-eye" viewBox="0 0 24 16" aria-hidden="true"><path d="M2 8c3-4 6-6 10-6s7 2 10 6c-3 4-6 6-10 6S5 12 2 8z" fill="none" stroke="currentColor" stroke-width="1.6"/><circle cx="12" cy="8" r="3.4" fill="currentColor"/><circle cx="13.2" cy="6.8" r="1" fill="#000" opacity=".5"/></svg>',
};

/// What the picture shows and what is on its way: { cur, target, failed } (a level is "thumb", "rendered" or "full"). Null before anything shows.
function fullViewChipState() {
  if (!fullView) return null;
  const el = fullViewEl();
  const pic = el.querySelector(".fv-pic"), thumb = el.querySelector(".fv-thumb");
  if (pic.dataset.gone && pic.dataset.gone === pic.dataset.asked) return { cur: null, target: null, failed: false, gone: pic.dataset.goneWords };
  const picLoaded = !!pic.dataset.asked && pic.dataset.loaded === pic.dataset.asked;
  const picFailed = !!pic.dataset.asked && pic.dataset.failed === pic.dataset.asked;
  const thumbLoaded = !!thumb.getAttribute("src") && thumb.complete && thumb.naturalWidth > 0;
  // the photo's own pixels reach no further than the rendered picture (a small photo, a tight crop): the rendered picture IS full resolution
  const nothingFiner = !!fullView.full && Math.max(fullView.full.w, fullView.full.h) <= FV_RENDER_PX;
  const top = nothingFiner ? "full" : "rendered";
  let vis = null;
  if (fullView.t) vis = fullViewVisible(fullView.t, el.clientWidth, el.clientHeight);
  const deepShown = !!fullView.deep && !!vis && fullViewCovers(fullView.deep, vis) && el.querySelector(".fv-deep").classList.contains("shown");
  if (deepShown) return { cur: "full", target: null, failed: false };
  if (picLoaded) {
    const wantsDeep = !nothingFiner && fullView.level > 0 && !!fullView.t;
    const loading = wantsDeep && (!!fullView.deepLoading || fullView.deepTimer !== null);
    const failed = wantsDeep && !!fullView.deepFailed;
    return { cur: top, target: loading || failed ? "full" : null, failed };
  }
  if (thumbLoaded) return { cur: "thumb", target: top, failed: picFailed };
  return null;
}

/// A picture that did not load may be a file that has gone from its folder (#1157): the answer says so, and there is nothing to retry.
async function fullViewAskGone(pic) {
  const src = pic.getAttribute("src");
  try {
    const r = await fetch(src);
    if (r.status !== 410) return;
    pic.dataset.goneWords = await r.text();
    pic.dataset.gone = src;
    fullViewChipPaint();
  } catch (_) { /* no answer: the Retry stays */ }
}

function fullViewChipHtml(s) {
  if (s.gone) return `<span class="fv-gone">${esc(s.gone)}</span>`;
  const one = (lvl, grey) => `<span class="fv-lvl${grey ? " grey" : ""}">${FV_EYES[lvl]}<span class="fv-word">${FV_CHIP_WORDS[lvl]}</span></span>`;
  let h = one(s.cur, false);
  if (s.target) {
    h += `<span class="fv-arrow${s.failed ? " failed" : ""}" aria-hidden="true">\u25B6</span>${one(s.target, true)}`;
    h += s.failed ? `<button type="button" class="btn small fv-retry" data-chip-retry>Retry</button>` : `<span class="fv-working" aria-label="working"></span>`;
  }
  return h;
}

/// The chip's hover text: what the level is, and for full res the real size ("every pixel this crop has" when nothing finer exists).
function fullViewChipTitle(s) {
  const f = fullView && fullView.full;
  const size = f ? `${Math.round(f.w)} \u00D7 ${Math.round(f.h)} px` : "";
  if (s.cur === "full") {
    const nothingFiner = !!f && Math.max(f.w, f.h) <= FV_RENDER_PX;
    return nothingFiner ? `Full res: ${size}, every pixel this crop has` : "Full res: the photo's own pixels, 1:1";
  }
  if (s.cur === "rendered") return `Preview: the rendered picture, ${FV_RENDER_PX} px on its long edge; full res is loaded when you zoom in`;
  return "Thumb: the small picture, shown while the larger one loads";
}

/// Keep the chip up until `ms` from now (the latest end wins), and repaint then so it fades out.
function fullViewChipHold(ms) {
  if (!fullView) return;
  const until = Date.now() + ms;
  if (until > (fullView.chipUntil || 0)) fullView.chipUntil = until;
  clearTimeout(fullView.chipTimer);
  fullView.chipTimer = setTimeout(() => { if (fullView) fullViewChipPaint(); }, Math.max(0, fullView.chipUntil - Date.now()) + 20);
}

/// Paint the chip from the state of the pictures (called wherever one of them changes).
function fullViewChipPaint() {
  if (!fullView) return;
  const chip = fullViewEl().querySelector(".fv-chip");
  const s = fullViewChipState();
  chip.hidden = !s;
  if (!s) return;
  const key = `${s.cur}|${s.target}|${s.failed}|${s.gone || ""}`;
  if (chip.dataset.state !== key) {
    chip.dataset.state = key;
    chip.innerHTML = fullViewChipHtml(s);
    chip.dataset.cur = s.cur || "";
    chip.dataset.target = s.target || "";
    chip.title = s.gone || fullViewChipTitle(s);
  }
  if (fullView.chipPhoto !== fvShown) { // a photo is first shown
    fullView.chipPhoto = fvShown;
    fullViewChipHold(FV_CHIP_FIRST_MS);
  }
  const busy = !!s.target || !!s.gone; // a better level is on its way (or its ask failed: Retry stays up)
  if (fullView.chipBusy && !busy) fullViewChipHold(FV_CHIP_AFTER_MS); // it arrived
  fullView.chipBusy = busy;
  chip.dataset.visible = busy || Date.now() < (fullView.chipUntil || 0) ? "1" : "0";
}

/// Retry after a failed ask: the rendered picture asks again, or the full-resolution window does.
function fullViewChipRetry() {
  if (!fullView) return;
  const pic = fullViewEl().querySelector(".fv-pic");
  if (pic.dataset.failed && pic.dataset.failed === pic.dataset.asked) {
    renderPicAsk(pic, renderedSrc(fvShown), true);
    renderPillSyncViews();
  } else if (fullView.deepFailed) {
    fullView.deepFailed = false;
    fullViewAskDeep();
  }
  fullViewChipPaint();
}

/// Lay the full-resolution window over the part of the picture it was drawn for.
function fullViewDeepPlace() {
  const deep = fullViewEl().querySelector(".fv-deep");
  const t = fullView && fullView.t;
  if (!t || !fullView.deep) return;
  const w = fullView.deep;
  deep.style.left = `${t.left + w[0] * t.fw}px`;
  deep.style.top = `${t.top + w[1] * t.fh}px`;
  deep.style.width = `${w[2] * t.fw}px`;
  deep.style.height = `${w[3] * t.fh}px`;
}

/// Tell the backend to let go of the photo its windows were drawn from: this photo is done (full-view
/// moved on or closed). Not when the view merely zooms back out: the next zoom reuses it (it lets go
/// of it itself after 30 s).
function fullViewDeepRelease() {
  if (!fullView || !fullView.deepHeld) return;
  fullView.deepHeld = false;
  invoke("fullview_release").catch(() => {});
}

/// Forget the full-resolution window and anything on its way (a new photo, back to fitted).
function fullViewDeepReset() {
  if (!fullView) return;
  clearTimeout(fullView.deepTimer);
  fullView.deepTimer = null;
  fullView.deepSeq++;
  fullView.deep = null;
  fullView.deepAsks = 0;
  fullView.deepFailed = false;
  fullView.deepUrl = "";
  const deep = fullViewEl().querySelector(".fv-deep");
  deep.classList.remove("shown");
  deep.removeAttribute("src");
}

/// Ask for the window once the view has rested a moment: a pan or a run of clicks makes one
/// request, not one per step.
function fullViewDeepSchedule() {
  if (!fullView) return;
  if (fullView.deepTimer) {
    // a wait already running keeps running once it has run for FV_DEEP_MAX_WAITS waits: whatever keeps updating the view, the ask is made (#958)
    if (Date.now() - fullView.deepSince >= FV_DEEP_MS * FV_DEEP_MAX_WAITS) return;
    clearTimeout(fullView.deepTimer);
  } else {
    fullView.deepSince = Date.now();
  }
  fullView.deepTimer = setTimeout(fullViewAskDeep, FV_DEEP_MS);
}

/// Draw the part in view at full resolution, from the raw: the window and a margin of it, one
/// photosite to a pixel. The rendered picture, scaled up, shows meanwhile; the old window stays
/// until the new one has arrived.
function fullViewAskDeep() {
  if (!fullView || !fullView.t) return;
  fullView.deepTimer = null;
  const el = fullViewEl();
  const vis = fullViewVisible(fullView.t, el.clientWidth, el.clientHeight);
  if (fullViewCovers(fullView.deep, vis)) return;
  const win = fullViewDeepWindow(vis);
  const path = fullView.frames[fullView.index].path;
  const url = renderedWindowSrc(path, win);
  fullView.deepAsks++;
  fullView.deepFailed = false;
  fullView.deepHeld = true;
  fullView.deepUrl = url;
  const seq = ++fullView.deepSeq;
  slog(`full-view zoom past ${FV_RENDER_PX} px: asking for the raw, ${path}`);
  const img = new Image();
  fullView.deepLoading = true; // the window is being drawn: "Rendering…" (#837)
  renderPillSyncViews();
  fullViewChipPaint();
  img.onload = () => {
    if (!fullView || fullView.deepSeq !== seq) return; // the view moved on, or another photo
    const deep = el.querySelector(".fv-deep");
    fullView.deep = win;
    fullView.deepLoading = false;
    deep.src = url;
    deep.classList.add("shown");
    fullViewDeepPlace();
    renderPillSyncViews();
    fullViewChipPaint();
  };
  img.onerror = () => {
    if (!fullView || fullView.deepSeq !== seq) return;
    fullView.deepLoading = false;
    fullView.deepFailed = true; // the chip says so and offers Retry (#958)
    slog("full-view: the full-resolution window did not load; the rendered picture stays", "warn");
    renderPillSyncViews();
    fullViewChipPaint();
  };
  img.src = url;
}

// The percentage: on for FV_PCT_MS after a change, held on while the mouse is in the
// bottom-left quadrant (the Edit button has the bottom right), and counted again from the moment
// it leaves (makeZoomBadge, ui/zoompct.js). It takes no clicks (CSS pointer-events: none).
const fullViewBadge = makeZoomBadge({
  setOn: (on) => {
    const pct = document.querySelector("#fullview .fv-pct");
    if (pct) pct.classList.toggle("on", on);
  },
  hasText: () => !!document.querySelector("#fullview .fv-pct")?.textContent,
  ms: () => FV_PCT_MS,
});

// Click to zoom in on the point, drag to pan.
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let fullViewDrag = null;

function fullViewPointerDown(e) {
  if (!fullView || e.button !== 0 || e.target.closest("button")) return;
  fullViewDrag = { x: e.clientX, y: e.clientY, cx: fullView.cx, cy: fullView.cy, moved: false };
  try { e.currentTarget.setPointerCapture(e.pointerId); } catch (err) {}
}

function fullViewPointerMove(e) {
  if (!fullView) return;
  const el = fullViewEl();
  fullViewBadge.hover(e.clientX < el.clientWidth / 2 && e.clientY > el.clientHeight / 2);
  const d = fullViewDrag;
  if (!d || !fullView.t) return;
  const dx = e.clientX - d.x, dy = e.clientY - d.y;
  if (!d.moved && Math.hypot(dx, dy) < FV_DRAG_PX) return;
  d.moved = true;
  if (fullView.level === 0) return;
  const t = fullView.t;
  fullView.cx = d.cx - dx / (t.s * t.fw);
  fullView.cy = d.cy - dy / (t.s * t.fh);
  fullViewApply(false);
}

function fullViewPointerUp(e) {
  const d = fullViewDrag;
  fullViewDrag = null;
  if (!fullView || !d || d.moved) return;
  fullViewZoomIn(e.clientX, e.clientY);
}

/// One level in, centred on the window point (`px`, `py`). False at the deepest level.
function fullViewZoomIn(px, py) {
  if (!fullView || fullView.level >= FV_ZOOM_MAX) return false;
  fullViewApply(false); // make sure the transform is current
  const t = fullView.t;
  if (!t) return false;
  const p = fullViewPointAt(t, px, py);
  fullView.level++;
  fullView.cx = p.x;
  fullView.cy = p.y;
  fullViewApply(true);
  return true;
}

/// One level out (Back). False when the photo was not zoomed, so Back goes on to leave.
function fullViewZoomOut() {
  if (!fullView || fullView.level === 0) return false;
  fullView.level--;
  fullViewApply(true);
  return true;
}

window.addEventListener("resize", () => fullViewApply(false));

function fullViewPaintFlag() {
  if (!fullView) return;
  fullViewPaintLabel();
  const sl = document.querySelector("#fullview .fv-sl");
  if (sl) sl.hidden = !(shortlistedOf(fullView.frames[fullView.index].path) && shortlistMarkShown("stacks"));
  const el = document.querySelector("#fullview .fv-flag");
  if (!el) return;
  const word = flagWord(fullView.frames[fullView.index].path);
  el.textContent = word === "none" ? "" : word;
  el.dataset.flag = word;
  flagGlowPaint(document.getElementById("fullview"), fullView.frames[fullView.index].path);
}

/// The colour label on the photo shown, as an edge of the full-view (#111).
function fullViewPaintLabel() {
  const el = document.getElementById("fullview");
  if (!el || !fullView) return;
  const w = labelOf(fullView.frames[fullView.index].path);
  if (w) el.dataset.label = w;
  else delete el.dataset.label;
}

function fullViewLabel(word) {
  if (!fullView) return;
  const path = fullView.frames[fullView.index].path;
  sendLabel([path], word === undefined ? null : labelToggled([path], word), "label set in full-view");
}

/// Score the photo shown by hand (#710), through the same request as the drawer's keys 0 to 4.
function fullViewScore(value) {
  if (!fullView) return;
  sendScore([fullView.frames[fullView.index].path], value, "score set in full-view");
}

/// Put the photo shown on the shortlist, or take it off (#839): S, through the same request as the drawer's.
function fullViewShortlist() {
  if (!fullView) return;
  const path = fullView.frames[fullView.index].path;
  shortlistSet([path], shortlistToggled([path]), "shortlist set in full-view");
}

function fullViewStep(delta) {
  if (!fullView) return;
  const to = fullViewStepTarget(fullView.index, delta, fullView.frames.length);
  if (to < 0) return;
  fullView.index = to;
  fullViewShow();
}

/// Flag the photo shown: pick (1), keep (2), reject (-1) or clear (0), through the same request as the
/// drawer and Develop (undoable and published).
function fullViewFlag(flag) {
  if (!fullView) return;
  const path = fullView.frames[fullView.index].path;
  flagSet([path], flag, "flag set in full-view");
  slog(`flag ${flagForRequest(flag) || "clear"} in full-view: ${path}`);
}

/// Leave full-view. `focus` puts the drawer's cursor on the photo that was shown (Back and S);
/// Edit leaves it alone, since Develop's own Back returns here.
function fullViewClose(focus = true) {
  if (!fullView) return;
  const { frames, index, collection } = fullView;
  const toPreview = fullView.fromPreview && typeof previewViewIsOpen === "function" && previewViewIsOpen();
  fullViewDeepRelease();
  fullViewDeepReset();
  clearTimeout(fullView.chipTimer);
  fullView = null;
  SL.dispatch({ type: "full.close" });
  fullViewDrag = null;
  fullViewBadge.reset();
  const el = document.getElementById("fullview");
  if (el) {
    el.hidden = true;
    const pic = el.querySelector(".fv-pic");
    pic.removeAttribute("src");
    pic.classList.remove("shown");
    el.classList.remove("fv-zoomed");
    el.querySelector(".fv-pct").classList.remove("on");
    el.querySelector(".fv-stage").style.transform = "";
  }
  renderPillSyncViews(); // nothing is in front here any more (#1172)
  applyBodyClasses();
  const panel = document.querySelector(".stack-loupe .frame-panel");
  if (focus && panel) {
    focusFile = frames[index].filename;
    frameSelection = new Set([focusFile]);
    frameAnchor = focusFile;
    noteStackFocus();
    paintFrameSelection(panel);
    paintFlags(panel); // a flag set here shows in the drawer
    const fig = panel.querySelector(`figure[data-file="${CSS.escape(focusFile)}"]`);
    if (fig) fig.scrollIntoView({ block: "nearest" });
  }
  // Opened on a single from the grid (#928): Esc is the grid with that photo's card selected and in view
  if (focus && collection && frames[index]) {
    const shown = groupings.find((x) => x.frames.some((f) => f.path === frames[index].path));
    if (shown) {
      selectedGroupings.clear();
      selectedGroupings.add(shown.key);
      paintGroupingSelection();
      document.querySelector(`.grouping[data-key="${CSS.escape(shown.key)}"]`)?.scrollIntoView({ block: "nearest" });
    }
  }
  // Back to preview-view on the photo full-view ended on (#743)
  if (toPreview) {
    const path = frames[index].path;
    if (previewView && pvShown !== path) previewViewShow(path);
    const fig = frameFigureOf(path);
    if (fig) scrollFrameNear(fig);
  }
}

/// Back: one zoom level out, and when the photo is not zoomed, out of full-view. True when it
/// did either (library.js goBack asks here).
function fullViewBack() {
  if (!fullView) return false;
  if (!fullViewZoomOut()) fullViewClose();
  return true;
}

/// Into Develop on the photo shown. The sheet goes, but Develop remembers it came from here, so
/// its Back returns. The rendered picture is put on the viewport first (open_preview reads the
/// cache), so the photo does not blank or turn back into the unedited one while the raw decodes.
async function fullViewEdit() {
  if (!fullView) return;
  const { frames, index, g, fromPreview, collection } = fullView;
  const path = frames[index].path;
  // stepped over the collection (#928): the photo shown may be in another stack than the one it was opened on
  const own = fullView.home ? null : collection ? groupings.find((x) => x.frames.some((f) => f.path === path)) || g : g; // a Welcome tile's photo has no stack: Develop opens it on its own, and Back is Welcome
  fullViewClose(false);
  await editInDevelop(path, own, { fromFullView: true, fromFullViewPreview: fromPreview, fromFullViewCollection: collection });
}

// Keys while it is open. Capture phase and stopped: the drawer's and Develop's handlers, which
// also read arrows and P / X / U, must not see them.
window.addEventListener(
  "keydown",
  (e) => {
    if (!fullView || !(onScreen("library") || (fullView.home && onScreen("home")))) return; // (it is the library's sheet: under another screen it is not the keys' business, #849)
    if (e.target.matches("input, textarea")) return; // the palette and the like
    if (document.getElementById("frame-menu") || headerMenuOpen()) return;
    const act = keyAction(e);
    if (!act) return;
    let used = true;
    if (act === "next") fullViewStep(1);
    else if (act === "prev") fullViewStep(-1);
    else if (act === "pick") fullViewFlag(1);
    else if (act === "keep") fullViewFlag(2);
    else if (act === "reject") fullViewFlag(-1);
    else if (act === "unflag") fullViewFlag(0);
    else if (act === "keepNext") { fullViewFlag(2); fullViewStep(1); }
    else if (act === "pickNext") { fullViewFlag(1); fullViewStep(1); }
    else if (act === "rejectNext") { fullViewFlag(-1); fullViewStep(1); }
    else if (labelWordOf(act)) fullViewLabel(labelWordOf(act));
    else if (act === "unlabel") fullViewLabel();
    else if (act === "shortlist") fullViewShortlist();
    else if (scoreValueOf(act) != null) fullViewScore(scoreValueOf(act));
    else if (act === "edit") fullViewEdit();
    else if (act === "back") fullViewBack();
    else if (act === "stack") fullViewClose();
    else used = act === "cover" || act === "winnow"; // nothing to act on here, and not the drawer's either
    if (!used) return;
    e.preventDefault();
    e.stopImmediatePropagation();
  },
  true
);
