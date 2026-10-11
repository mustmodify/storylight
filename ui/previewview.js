// Preview-view (#612): a plain click on a drawer frame shows that photo in the rest of the
// screen, the stack drawer kept. Part of the stack view, not a screen of its own, and not
// full-view (ui/fullview.js): the drawer stays, and the picture is the one the drawer's frame is.
//
// Level 3 of the stack view (#705): the drawer narrows to the frame column (one shrunk stack card wide),
// right of the stack column, and the photo takes the rest of the width. Always called "preview-view" in
// names: a bare "preview" is the raw's embedded JPEG and the rendered picture.

let previewView = null; // { g, path } while it is showing

/// The remembered side/bottom flip of the old dock (#656) is gone with the dock (#705): clear what it left behind.
try {
  Object.keys(localStorage)
    .filter((k) => k.startsWith("storylight.previewLayout:"))
    .forEach((k) => localStorage.removeItem(k));
} catch (e) {}

/// How long a first click waits for a second before preview-view opens. Opening turns the drawer into the frame
/// column, and a double click's second half must land where the first one did.
const PV_DOUBLE_CLICK_MS = 260;

const previewViewIsOpen = () => !!previewView;
const previewViewStackId = (g) => g.uuid || g.key;

/// The bar's button, drawn at 16 x 16 px like the flag icon under the photo (#671).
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
    `<button class="pv-close" type="button" title="Close preview-view (Esc)">${PV_ICON_CLOSE}</button></div>` +
    `<div class="pv-foot"><span class="pv-name"></span><span class="pv-mark"><span class="pv-trophy" title="Best of this stack">🏆</span><span class="pv-flag"></span></span></div>` +
    `<button class="pv-edit" type="button" title="Open in Develop (Enter, E)">Edit</button>`;
  document.getElementById("view-library").appendChild(el);
  el.querySelector(".pv-edit").addEventListener("click", () => previewViewEdit());
  el.querySelector(".pv-close").addEventListener("click", () => previewViewClose());
  const pic = el.querySelector(".pv-pic");
  pic.addEventListener("load", () => {
    pic.classList.add("shown");
    paintStale(); // a stale tile of this photo can borrow this picture (#699)
  });
  pic.addEventListener("error", () => pic.classList.remove("shown"));
  return el;
}

/// Put the picture in the room right of the frame column (the drawer, narrowed to one column at level 3). Called
/// whenever the drawer changes size: layoutDrawer runs it.
function placePreviewView() {
  const loupe = document.querySelector(".stack-loupe:not(.leaving)");
  const el = document.getElementById("preview-view");
  if (!el) return;
  if (!previewView || !loupe) {
    el.hidden = true;
    return;
  }
  const wasHidden = el.hidden;
  el.hidden = false;
  const r = loupe.getBoundingClientRect();
  el.style.cssText = `left:${Math.round(r.right)}px;right:0;top:${stackColumnTop()}px;bottom:0`;
  if (wasHidden && !prefersReducedMotion()) el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 200, easing: "ease-out" });
}

/// Where the frame that was clicked sits in the frame column once it opens, as a fraction of the column's height. JW
/// 2026-10-11: "the selected one should slide over to be like 1/3rd of the way down the stack images (second bar) and
/// everything else should adjust around that." Closing puts the shown frame there in the drawer too.
const PV_FRAME_FRAC = 1 / 3;

/// The figure of frame `path` in the open drawer.
function frameFigureOf(path) {
  const key = pathKey(path);
  for (const fig of document.querySelectorAll(".stack-loupe .frame-grid figure")) if (pathKey(fig.dataset.path || "") === key) return fig;
  return null;
}

/// Scroll the drawer's frames so the top of frame `path` sits `frac` of the way down the visible height (the browser
/// clamps it to the scroll range: a frame in the first row stays at the top). Set before the slide, so every frame
/// slides straight to its final place (the stack column does the same, enterStackColumn).
function scrollFrameColumnTo(path, frac) {
  const fig = frameFigureOf(path);
  const scroll = document.querySelector(".stack-loupe:not(.leaving) .loupe-scroll");
  if (!fig || !scroll) return;
  const want = scroll.getBoundingClientRect().top + frac * scroll.clientHeight;
  scroll.scrollTop += fig.getBoundingClientRect().top - want;
}

/// Keep `fig` in view in its scroll box. At level 3 with a margin of one frame, so the focused frame never sits at the
/// very edge; otherwise the browser's "nearest".
function scrollFrameNear(fig) {
  if (!previewViewIsOpen()) return fig.scrollIntoView({ block: "nearest" });
  const scroll = fig.closest(".loupe-scroll");
  if (!scroll) return fig.scrollIntoView({ block: "nearest" });
  const box = scroll.getBoundingClientRect();
  const r = fig.getBoundingClientRect();
  const margin = Math.min(r.height, box.height / 3);
  if (r.top < box.top + margin) scroll.scrollTop -= box.top + margin - r.top;
  else if (r.bottom > box.bottom - margin) scroll.scrollTop += r.bottom - (box.bottom - margin);
}

/// Open preview-view on `path`, a frame of `g` (the open drawer's stack): the drawer's frames become the frame column
/// and the picture takes the rest (level 3, #705).
function previewViewOpen(path, g) {
  if (!g || !document.querySelector(".stack-loupe")) return false;
  if (!g.frames.some((f) => f.path === path)) return false;
  if (!previewView && winnowState.on) return false; // Winnow is level 2's (#705)
  if (!previewView) {
    const loupe = document.querySelector(".stack-loupe:not(.leaving)");
    const first = loupe ? frameRects(loupe) : null;
    previewView = { g, path };
    previewViewEl();
    document.body.classList.add("preview-view-open");
    slog("preview-view open");
    previewViewShow(path);
    layoutDrawer(); // the drawer is the frame column now
    placePreviewView();
    scrollFrameColumnTo(path, PV_FRAME_FRAC); // before the slide: the clicked frame slides to a third of the way down
    if (first) flipFrames(loupe, first);
    return true;
  }
  previewViewShow(path);
  placePreviewView();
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
  // the photo shown is the active one: its border (green for a pick and the trophy, red for a reject, gold unflagged) and
  // the trophy on the line under it follow the flag and the stack's winner (#719)
  const root = document.getElementById("preview-view");
  if (root) {
    root.dataset.flag = word;
    const g = typeof openLoupeG !== "undefined" ? openLoupeG : null;
    const name = frameNameOf(previewView.path);
    const win = g && g.frames ? rankFrames(g.frames).winner : null;
    root.dataset.trophy = win && win === name ? "1" : "0";
  }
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

/// Back to level 2: the frame column is the drawer again, the frames slide back out to its grid. `quiet` when the drawer
/// itself is going (nothing to lay out).
function previewViewClose(quiet) {
  previewViewCancelOpen();
  if (!previewView) return;
  const loupe = quiet ? null : document.querySelector(".stack-loupe:not(.leaving)");
  const first = loupe ? frameRects(loupe) : null;
  const shown = previewView.path;
  previewView = null;
  const el = document.getElementById("preview-view");
  if (el) {
    el.hidden = true;
    const pic = el.querySelector(".pv-pic");
    pic.removeAttribute("src");
    pic.classList.remove("shown");
  }
  document.body.classList.remove("preview-view-open");
  if (loupe) {
    layoutDrawer();
    scrollFrameColumnTo(shown, PV_FRAME_FRAC); // the shown frame a third of the way down the drawer, then the slide
    flipFrames(loupe, first);
  }
}

/// Into Develop on the photo shown, as full-view does: the rendered picture goes onto the viewport
/// first, and Develop's Back returns here.
async function previewViewEdit() {
  if (!previewView) return;
  const { g, path } = previewView;
  await invoke("open_preview", { path }).catch(() => {});
  openInDevelop(path, g, { fromPreviewView: true });
}

window.addEventListener("resize", () => placePreviewView());
