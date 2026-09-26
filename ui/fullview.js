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
// 2560 px on its long edge; zoomed past that, the raw is asked for once (a second render, 4096 px,
// the half-size working image Develop's own full zoom is limited to) and drawn over it.

let fullView = null; // { frames, index, g, level, cx, cy, full, deepAsks } while open

const FV_ZOOM_STEP = 2;     // magnification per click, as Develop's
const FV_ZOOM_MAX = 3;      // 2x, 4x, 8x of the fitted size
const FV_RENDER_PX = 2560;  // the rendered picture's long edge (rendered.rs LONG_EDGE)
const FV_DEEP_PX = 4096;    // the deeper render: the half-size working image of a 45 MP raw
const FV_DRAG_PX = 4;       // a press that moves less than this is a click
let FV_PCT_MS = 8000;       // how long the percentage stays after a zoom (a test shortens it)

/// The frames a full-view steps through: the open drawer's order when it is showing, else the
/// stack's own; hidden ones (a Lightroom-merged DNG, a flag the filter hides) are skipped.
function fullViewFrames(g) {
  const drawer = document.querySelector(".stack-loupe") && loupeFrames.length ? loupeFrames : g.frames;
  return drawer.filter((f) => !isIgnored(f) && framePasses(f.path));
}

/// The index a step of `delta` from `index` lands on in a stack of `count`, or -1 at either end.
/// Stepping stops at the ends (the stack is the unit being judged), as the drawer's arrows do.
function fullViewStepTarget(index, delta, count) {
  const to = index + delta;
  return to < 0 || to >= count ? -1 : to;
}

/// The rendered picture's address: the same origin form as `thumbSrc`, long edge by `px`.
const renderedSrc = (path, px = FV_RENDER_PX) => `http://rendered.localhost/?path=${encodeURIComponent(path)}&px=${px}`;

const fullViewIsOpen = () => !!fullView;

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

/// The zoom as JW reads it: percent of full resolution, 100 meaning one device pixel per photosite
/// of the oriented, cropped picture. Whole percents; one decimal below 10. "" when not known.
function fullViewPercent(shownDevicePx, fullPx) {
  if (!(shownDevicePx > 0) || !(fullPx > 0)) return "";
  const p = (shownDevicePx / fullPx) * 100;
  return p < 10 ? `${p.toFixed(1)}%` : `${Math.round(p)}%`;
}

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

// ---- the sheet -------------------------------------------------------------------------

function fullViewEl() {
  let el = document.getElementById("fullview");
  if (el) return el;
  el = document.createElement("div");
  el.id = "fullview";
  el.className = "fullview";
  el.innerHTML =
    `<div class="fv-stage">` +
    `<img class="fv-thumb" alt="" draggable="false">` +
    `<img class="fv-pic" alt="" draggable="false">` +
    `<img class="fv-deep" alt="" draggable="false">` +
    `</div>` +
    `<div class="fv-bar"><span class="fv-name"></span><span class="fv-pos"></span><span class="fv-flag"></span></div>` +
    `<div class="fv-pct"></div>` +
    `<button class="fv-edit" type="button" title="Open in Develop (Enter, E)">Edit</button>`;
  document.body.appendChild(el);
  el.querySelector(".fv-edit").addEventListener("click", () => fullViewEdit());
  const pic = el.querySelector(".fv-pic");
  pic.addEventListener("load", () => {
    pic.classList.add("shown");
    fullViewApply(false); // its own shape may differ from the stand-in's
  });
  pic.addEventListener("error", () => {
    // Nothing could be drawn (an unplugged card, a format that does not draw): the stand-in stays.
    pic.classList.remove("shown");
  });
  const deep = el.querySelector(".fv-deep");
  deep.addEventListener("load", () => deep.classList.add("shown"));
  deep.addEventListener("error", () => deep.classList.remove("shown"));
  el.addEventListener("pointerdown", fullViewPointerDown);
  el.addEventListener("pointermove", fullViewPointerMove);
  el.addEventListener("pointerup", fullViewPointerUp);
  el.addEventListener("pointercancel", () => (fullViewDrag = null));
  el.addEventListener("pointerleave", () => fullViewPctHover(false));
  return el;
}

/// Open full-view on `path`, a frame of `g`. False when the photo is not in the stack.
function fullViewOpen(path, g) {
  if (!g) return false;
  const frames = fullViewFrames(g);
  const index = frames.findIndex((f) => f.path === path);
  if (index < 0) return false;
  fullView = { frames, index, g, level: 0, cx: 0.5, cy: 0.5, full: null, deepAsks: 0 };
  fullViewEl().hidden = false;
  document.body.classList.add("fullview-open");
  slog(`full-view open: ${path.split(/[\\/]/).pop()}`);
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
function fullViewShow() {
  if (!fullView) return;
  const { frames, index } = fullView;
  const f = frames[index];
  const el = fullViewEl();
  const pic = el.querySelector(".fv-pic");
  const deep = el.querySelector(".fv-deep");
  pic.classList.remove("shown");
  deep.classList.remove("shown");
  deep.removeAttribute("src");
  fullView.level = 0;
  fullView.cx = fullView.cy = 0.5;
  fullView.full = null;
  fullView.deepAsks = 0;
  el.querySelector(".fv-thumb").src = thumbSrc(f.path, 1024);
  pic.src = renderedSrc(f.path);
  el.querySelector(".fv-name").textContent = f.filename || f.path.split(/[\\/]/).pop();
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
  const dims = dimsMap[path.toLowerCase()];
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
  const dpr = window.devicePixelRatio || 1;
  const widthDevice = t.s * t.fw * dpr;
  const label = fullView.full ? fullViewPercent(widthDevice, fullView.full.w) : "";
  const pct = el.querySelector(".fv-pct");
  pct.textContent = label;
  if (label && showPct) fullViewPctShow();
  if (fullView.level > 0) {
    const longDevice = Math.max(widthDevice, t.s * t.fh * dpr);
    const fullLong = fullView.full ? Math.max(fullView.full.w, fullView.full.h) : Infinity;
    if (fullViewNeedsDeep(longDevice, fullLong)) fullViewAskDeep();
  }
}

/// The raw, once per photo shown: the deeper render goes over the rendered picture as it loads.
/// The picture scaled up shows meanwhile.
function fullViewAskDeep() {
  if (!fullView || fullView.deepAsks > 0) return;
  fullView.deepAsks++;
  const path = fullView.frames[fullView.index].path;
  slog(`full-view zoom past ${FV_RENDER_PX} px: asking for the raw, ${path.split(/[\\/]/).pop()}`);
  fullViewEl().querySelector(".fv-deep").src = renderedSrc(path, FV_DEEP_PX);
}

// The percentage: on for FV_PCT_MS after a change, held on while the mouse is in the
// bottom-left quadrant (the Edit button has the bottom right), and counted again from the moment
// it leaves. It takes no clicks (CSS pointer-events: none).
let fullViewPctTimer = null;
let fullViewPctHeld = false;

function fullViewPctShow() {
  const pct = document.querySelector("#fullview .fv-pct");
  if (!pct) return;
  pct.classList.add("on");
  clearTimeout(fullViewPctTimer);
  fullViewPctTimer = fullViewPctHeld ? null : setTimeout(() => pct.classList.remove("on"), FV_PCT_MS);
}

function fullViewPctHover(inside) {
  if (inside === fullViewPctHeld) return;
  fullViewPctHeld = inside;
  const pct = document.querySelector("#fullview .fv-pct");
  if (!pct || !pct.textContent) return;
  if (inside) {
    pct.classList.add("on");
    clearTimeout(fullViewPctTimer);
    fullViewPctTimer = null;
  } else {
    fullViewPctShow(); // eight seconds again from here
  }
}

// Click to zoom in on the point, drag to pan.
let fullViewDrag = null;

function fullViewPointerDown(e) {
  if (!fullView || e.button !== 0 || e.target.closest("button")) return;
  fullViewDrag = { x: e.clientX, y: e.clientY, cx: fullView.cx, cy: fullView.cy, moved: false };
  try { e.currentTarget.setPointerCapture(e.pointerId); } catch (err) {}
}

function fullViewPointerMove(e) {
  if (!fullView) return;
  const el = fullViewEl();
  fullViewPctHover(e.clientX < el.clientWidth / 2 && e.clientY > el.clientHeight / 2);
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
  const el = document.querySelector("#fullview .fv-flag");
  if (!el) return;
  const word = flagWord(fullView.frames[fullView.index].path);
  el.textContent = word === "none" ? "" : word;
  el.dataset.flag = word;
  flagGlowPaint(document.getElementById("fullview"), fullView.frames[fullView.index].path);
}

function fullViewStep(delta) {
  if (!fullView) return;
  const to = fullViewStepTarget(fullView.index, delta, fullView.frames.length);
  if (to < 0) return;
  fullView.index = to;
  fullViewShow();
}

/// Flag the photo shown: pick (1), reject (-1) or clear (0), through the same request as the
/// drawer and Develop (undoable and published).
function fullViewFlag(flag) {
  if (!fullView) return;
  const path = fullView.frames[fullView.index].path;
  const was = flagSnapshot([path]);
  if (flag === 0) delete flagMap[path.toLowerCase()];
  else flagMap[path.toLowerCase()] = flag;
  fullViewPaintFlag();
  slog(`flag ${flagForRequest(flag) || "clear"} in full-view: ${path.split(/[\\/]/).pop()}`);
  sendFlag([path], flag, was, fullViewPaintFlag, "flag set in full-view");
}

/// Leave full-view. `focus` puts the drawer's cursor on the photo that was shown (Back and S);
/// Edit leaves it alone, since Develop's own Back returns here.
function fullViewClose(focus = true) {
  if (!fullView) return;
  const { frames, index } = fullView;
  fullView = null;
  fullViewDrag = null;
  fullViewPctHeld = false;
  clearTimeout(fullViewPctTimer);
  const el = document.getElementById("fullview");
  if (el) {
    el.hidden = true;
    for (const cls of [".fv-pic", ".fv-deep"]) {
      const img = el.querySelector(cls);
      img.removeAttribute("src");
      img.classList.remove("shown");
    }
    el.classList.remove("fv-zoomed");
    el.querySelector(".fv-pct").classList.remove("on");
    el.querySelector(".fv-stage").style.transform = "";
  }
  document.body.classList.remove("fullview-open");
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
  const { frames, index, g } = fullView;
  const path = frames[index].path;
  fullViewClose(false);
  await invoke("open_preview", { path }).catch(() => {});
  openInDevelop(path, g, { fromFullView: true });
}

// Keys while it is open. Capture phase and stopped: the drawer's and Develop's handlers, which
// also read arrows and P / X / U, must not see them.
window.addEventListener(
  "keydown",
  (e) => {
    if (!fullView) return;
    if (e.target.matches("input, textarea")) return; // the palette and the like
    if (document.getElementById("frame-menu") || headerMenuOpen()) return;
    const act = keyAction(e);
    if (!act) return;
    let used = true;
    if (act === "next") fullViewStep(1);
    else if (act === "prev") fullViewStep(-1);
    else if (act === "pick") fullViewFlag(1);
    else if (act === "reject") fullViewFlag(-1);
    else if (act === "unflag") fullViewFlag(0);
    else if (act === "pickNext") { fullViewFlag(1); fullViewStep(1); }
    else if (act === "rejectNext") { fullViewFlag(-1); fullViewStep(1); }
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
