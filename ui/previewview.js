// Preview-view (#612): a plain click on a drawer frame shows that photo in the rest of the
// screen, the stack drawer kept. Part of the stack view, not a screen of its own, and not
// full-view (ui/fullview.js): the drawer stays, and the picture is the one the drawer's frame is.
//
// The drawer sits at the bottom with the photo above it, or down the left side with the photo
// beside it, whichever gives the stack's photos the larger average size. That is decided once,
// when preview-view opens, so the layout does not jump while stepping; a flip by hand is
// remembered per stack, like the drawer's height. Always called "preview-view" in names: a bare
// "preview" is the raw's embedded JPEG and the rendered picture.

let previewView = null; // { g, path, layout, manual } while it is showing

/// The mock's proportions: a side drawer takes 30% of the width, a bottom one 34% of the height.
const PV_SIDE_FRAC = 0.3;
const PV_BOTTOM_FRAC = 0.34;
const PV_LAYOUT_KEY = "storylight.previewLayout";
/// How long a first click waits for a second before preview-view opens. Opening moves the
/// drawer, and a double click's second half must land where the first one did.
const PV_DOUBLE_CLICK_MS = 260;

/// "side" or "bottom" for a stack of photos with these aspects (width / height) on a window of
/// w x h: fit each photo into the room each layout leaves and compare the mean areas. Equal
/// (or nothing to judge) is the side.
function previewLayoutFor(ars, w, h) {
  if (!ars.length || !(w > 0) || !(h > 0)) return "side";
  const mean = (bw, bh) =>
    ars.reduce((sum, ar) => {
      const a = ar > 0 ? ar : 1.5;
      const pw = Math.min(bw, bh * a);
      return sum + (pw * pw) / a;
    }, 0) / ars.length;
  const side = mean(w * (1 - PV_SIDE_FRAC), h);
  const bottom = mean(w, h * (1 - PV_BOTTOM_FRAC));
  return bottom > side ? "bottom" : "side";
}

function previewLayoutStored(id) {
  try {
    const v = id && localStorage.getItem(`${PV_LAYOUT_KEY}:${id}`);
    return v === "side" || v === "bottom" ? v : null;
  } catch (e) {
    return null;
  }
}
function previewLayoutSave(id, layout) {
  try {
    if (id) localStorage.setItem(`${PV_LAYOUT_KEY}:${id}`, layout);
  } catch (e) {}
}

const previewViewIsOpen = () => !!previewView;
const previewViewStackId = (g) => g.uuid || g.key;

/// The layout for this stack on this window: the remembered flip, else the rule.
function previewViewChooseLayout(g) {
  const stored = previewLayoutStored(previewViewStackId(g));
  if (stored) return { layout: stored, manual: true };
  const ars = g.frames.map((f) => {
    const d = dimsMap[pathKey((f.path || ""))];
    return d && d[0] > 0 && d[1] > 0 ? d[0] / d[1] : 1.5;
  });
  return { layout: previewLayoutFor(ars, window.innerWidth, window.innerHeight), manual: false };
}

/// A freshly opened drawer goes where preview-view will put it (#656): the stack's layout, the remembered flip or the
/// rule, at once, so the first click on a photo shows preview-view without moving the drawer. Opening a stack does not
/// open preview-view: the first job in a stack is usually fixing its membership, which wants the whole drawer.
function previewViewDock(loupe, g) {
  const { layout } = previewViewChooseLayout(g);
  loupe.classList.toggle("pv-side", layout === "side");
  const top = Math.max(0, Math.round(views.library.getBoundingClientRect().top));
  loupe.style.setProperty("--pv-top", `${top}px`);
  return layout;
}

/// The bar's two buttons, drawn at 16 x 16 px like the flag icon under the photo (#671).
const PV_ICON_SWAP =
  '<svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2 5h11M10 2l3 3-3 3M14 11H3M6 8l-3 3 3 3"/></svg>';
const PV_ICON_CLOSE =
  '<svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><path d="M3.5 3.5l9 9M12.5 3.5l-9 9"/></svg>';

function previewViewEl() {
  let el = document.getElementById("preview-view");
  if (el) return el;
  el = document.createElement("div");
  el.id = "preview-view";
  el.className = "preview-view";
  el.innerHTML =
    `<img class="pv-thumb" alt="" draggable="false">` +
    `<img class="pv-pic" alt="" draggable="false">` +
    `<div class="pv-bar">` +
    `<button class="pv-flip" type="button" title="Put the stack at the side or the bottom">${PV_ICON_SWAP}</button>` +
    `<button class="pv-close" type="button" title="Close preview-view (Esc)">${PV_ICON_CLOSE}</button></div>` +
    `<div class="pv-foot"><span class="pv-name"></span><span class="pv-flag"></span></div>` +
    `<button class="pv-edit" type="button" title="Open in Develop (Enter, E)">Edit</button>`;
  document.getElementById("view-library").appendChild(el);
  el.querySelector(".pv-edit").addEventListener("click", () => previewViewEdit());
  el.querySelector(".pv-flip").addEventListener("click", () => previewViewFlip());
  el.querySelector(".pv-close").addEventListener("click", () => previewViewClose());
  const pic = el.querySelector(".pv-pic");
  pic.addEventListener("load", () => {
    pic.classList.add("shown");
    paintStale(); // a stale tile of this photo can borrow this picture (#699)
  });
  pic.addEventListener("error", () => pic.classList.remove("shown"));
  return el;
}

/// Put the drawer and the picture where the layout says. Called whenever the drawer changes
/// size: layoutDrawer runs it.
function placePreviewView() {
  const loupe = document.querySelector(".stack-loupe");
  const el = document.getElementById("preview-view");
  if (!el) return;
  if (!previewView || !loupe) {
    el.hidden = true;
    return;
  }
  const full = loupe.classList.contains("full"); // the drawer asked for the whole height
  el.hidden = full;
  loupe.classList.toggle("pv-side", previewView.layout === "side");
  const top = Math.max(0, Math.round(views.library.getBoundingClientRect().top));
  loupe.style.setProperty("--pv-top", `${top}px`);
  const r = loupe.getBoundingClientRect();
  if (previewView.layout === "side" && !full) {
    el.style.cssText = `left:${Math.round(r.right)}px;right:0;top:${top}px;bottom:0`;
  } else {
    el.style.cssText = `left:0;right:0;top:${top}px;bottom:${Math.round(window.innerHeight - r.top)}px`;
  }
  if (typeof padForDrawer === "function") padForDrawer();
}

/// Open preview-view on `path`, a frame of `g` (the open drawer's stack).
function previewViewOpen(path, g) {
  if (!g || !document.querySelector(".stack-loupe")) return false;
  if (!g.frames.some((f) => f.path === path)) return false;
  if (!previewView) {
    // the drawer is docked where the stack's layout says (previewViewDock): preview-view takes that, whatever the rule
    // would say now (the photos' sizes may have arrived since), so nothing moves
    const { layout: ruled, manual } = previewViewChooseLayout(g);
    const loupe = document.querySelector(".stack-loupe");
    const layout = loupe ? (loupe.classList.contains("pv-side") ? "side" : "bottom") : ruled;
    previewView = { g, path, layout, manual };
    previewViewEl();
    document.body.classList.add("preview-view-open");
    slog(`preview-view open: ${layout}${manual ? " (remembered)" : ""}`);
  }
  previewViewShow(path);
  placePreviewView();
  layoutDrawer(); // the drawer's room changed
  return true;
}

/// The photo's own file name, as stored (`_T1A4272.CR3`): the path the focus holds may be the lowercase canonical key,
/// so the name is read from the frame, and only falls back to the path's last part (#699).
function frameNameOf(path) {
  const key = pathKey(path);
  for (const g of typeof groupings !== "undefined" ? groupings : []) {
    const f = (g.frames || []).find((x) => pathKey(x.path) === key);
    if (f && f.filename) return f.filename;
  }
  return String(path).split(/[\\/]/).pop();
}

/// Show `path` in the open preview-view: the thumbnail at once, the rendered picture over it.
function previewViewShow(path) {
  if (!previewView) return;
  previewView.path = path;
  const el = previewViewEl();
  const pic = el.querySelector(".pv-pic");
  pic.classList.remove("shown");
  el.querySelector(".pv-thumb").src = thumbSrc(path, 1024);
  pic.src = renderedSrc(path);
  el.querySelector(".pv-name").textContent = frameNameOf(path);
  previewViewPaintFlag();
  prefetchEdits([path]);
}

function previewViewPaintFlag() {
  if (!previewView) return;
  const el = document.querySelector("#preview-view .pv-flag");
  if (!el) return;
  // the 16 x 16 icon under the photo: the pick or reject glyph the tiles use, nothing for an unflagged photo (#670).
  // No glow here (that is full-view's).
  const word = flagWord(previewView.path);
  el.textContent = word === "pick" ? "⚑" : word === "reject" ? "✕" : "";
  el.dataset.flag = word;
  el.title = word === "pick" ? "Picked" : word === "reject" ? "Rejected" : "";
}

/// The drawer's cursor moved (an arrow, a click): preview-view follows it if it is open.
function previewViewFollow() {
  if (!previewView) return;
  const f = loupeFrames.find((x) => x.filename === focusFile);
  if (f && f.path !== previewView.path) previewViewShow(f.path);
}

/// A plain click on a frame. Opening it moves the drawer, so a first click waits out a possible
/// second (a double click opens full-view and must not have moved anything); once it is open,
/// clicking another frame shows it at once.
let pvOpenTimer = null;
function previewViewClick(path, g) {
  clearTimeout(pvOpenTimer);
  if (previewView) {
    previewViewShow(path);
    return;
  }
  pvOpenTimer = setTimeout(() => {
    pvOpenTimer = null;
    previewViewOpen(path, g);
  }, PV_DOUBLE_CLICK_MS);
}
/// A double click is on its way to full-view: the pending open is not wanted.
function previewViewCancelOpen() {
  clearTimeout(pvOpenTimer);
  pvOpenTimer = null;
}

function previewViewFlip() {
  if (!previewView) return;
  previewView.layout = previewView.layout === "side" ? "bottom" : "side";
  previewView.manual = true;
  previewLayoutSave(previewViewStackId(previewView.g), previewView.layout);
  placePreviewView();
  layoutDrawer();
}

/// The window changed size: the rule is asked again, unless the user flipped this stack.
function previewViewResized() {
  if (!previewView || previewView.manual) return;
  previewView.layout = previewViewChooseLayout(previewView.g).layout;
  placePreviewView();
}

function previewViewClose() {
  previewViewCancelOpen();
  if (!previewView) return;
  previewView = null;
  const el = document.getElementById("preview-view");
  if (el) {
    el.hidden = true;
    const pic = el.querySelector(".pv-pic");
    pic.removeAttribute("src");
    pic.classList.remove("shown");
  }
  document.body.classList.remove("preview-view-open");
  // the drawer stays where it is docked (#656): leaving preview-view with Esc does not move it
  if (document.querySelector(".stack-loupe")) layoutDrawer();
}

/// Into Develop on the photo shown, as full-view does: the rendered picture goes onto the viewport
/// first, and Develop's Back returns here.
async function previewViewEdit() {
  if (!previewView) return;
  const { g, path } = previewView;
  await invoke("open_preview", { path }).catch(() => {});
  openInDevelop(path, g, { fromPreviewView: true });
}

window.addEventListener("resize", () => previewViewResized());
