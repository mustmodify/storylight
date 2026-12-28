// Preview-view (#612): a plain click on a drawer frame shows that photo in the rest of the
// screen, the stack drawer kept. Part of the stack view, not a screen of its own, and not
// full-view (ui/fullview.js): the drawer stays, and the picture is the one the drawer's frame is.
//
// Level 3 of the stack view (#705): the drawer narrows to the frame column (one shrunk stack card wide),
// right of the stack column, and the photo takes the rest of the width. Always called "preview-view" in
// names: a bare "preview" is the raw's embedded JPEG and the rendered picture.

// (previewView, { g, path } while preview-view shows, is DERIVED: level 3 of the open stack, on the photo the cursor is on; ui/state/page.js. Open it with
// library.level.set 3 and library.photo.move; nothing assigns it.)

/// The remembered side/bottom flip of the old dock (#656) is gone with the dock (#705): clear what it left behind.
try {
  Object.keys(localStorage)
    .filter((k) => k.startsWith("storylight.previewLayout:"))
    .forEach((k) => localStorage.removeItem(k));
} catch (e) {}

/// How long a first click waits for a second before preview-view opens. Opening turns the drawer into the frame
/// column, and a double click's second half must land where the first one did.

const previewViewIsOpen = () => !!previewView;
// loose: the path the preview-view pane is showing right now (its picture), so a cursor that moves can tell the pane to follow
let pvShown = null;
const previewViewStackId = (g) => g.uuid || g.key;

// The picture pane (#914 note 2, JW 2026-11-15: "I think I would like the image to be as large as possible"). The photo takes the pane's width and the
// height left by ONE compact line under it (the name, its place in the stack, the caption, the flag control, Edit); the details (Taken, Shutter, ...) are in a
// drawer over the photo's right edge, opened by the (i) button beside the magnifier.
const PV_MARGIN = 12; // from the pane's edges to the photo
const PV_BAR_H = 44; // the line under the photo
const PV_BAR_GAP = 8; // between the photo and the line
/// JW: "Probably should expand to a text area if the text goes above like 15 characters."
const PV_CAPTION_LONG = 15;

function previewViewEl() {
  let el = document.getElementById("preview-view");
  if (el) return el;
  el = document.createElement("div");
  el.id = "preview-view";
  el.className = "preview-view";
  el.innerHTML =
    `<div class="pv-photo"><img class="pv-thumb" alt="" draggable="false"><img class="pv-pic" alt="" draggable="false">${photoNumberHtml("")}<div class="pv-details" hidden></div>` +
    `<div class="pv-failed" role="status" hidden><span>Couldn't draw this picture.</span><button type="button" class="btn small pv-retry">Retry</button></div></div>` +
    `<div class="pv-line">` +
    `<div class="pv-l1"><span class="pv-name"></span><span class="pv-trophy" title="Best of this stack">🏆</span></div>` +
    `<div class="pv-cap"></div>` +
    `<div class="pv-flagctl"><button class="pv-flagbtn" type="button" aria-haspopup="menu" aria-expanded="false"><span class="pv-flagword">Unflagged</span><span class="pv-chev">▾</span></button>` +
    `<span class="pv-shortlisted" hidden><span class="shortlist-mark" aria-hidden="true"></span>Shortlisted</span>` +
    `<div class="pv-flagmenu" role="menu" hidden></div></div>` +
    `<button class="pv-edit" type="button" title="Open in Develop (Enter, E)">Edit</button>` +
    headerMenuHtml("pv-utilities", "Utilities", "utilities", rotateRowsHtml("preview")) +
    `</div>`;
  // the magnifier on the photo's top-right corner opens full-view, as a double click on the photo does (#881); the (i) beside it opens the details drawer (#914)
  el.querySelector(".pv-photo").insertAdjacentHTML("beforeend", `<button class="pv-magnify mask-ibtn" type="button" title="Full view (double-click the photo)">${maskIcon('<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.35-4.35"/>')}</button>`);
  // the ✕ last in that row closes the photo and nothing else (#1184)
  el.querySelector(".pv-photo").insertAdjacentHTML("beforeend", `<button class="pv-close mask-ibtn" type="button" title="Close the photo (Esc)">${maskIcon('<path d="M6 6l12 12M18 6L6 18"/>')}</button>`);
  el.querySelector(".pv-photo").insertAdjacentHTML("beforeend", `<button class="pv-info-btn mask-ibtn" type="button" title="Info" aria-pressed="false">${maskIcon('<circle cx="12" cy="12" r="9"/><path d="M12 8h.01"/><path d="M11 12h1v4h1"/>')}</button>`);
  document.getElementById("view-library").appendChild(el);
  el.querySelector(".pv-edit").addEventListener("click", () => previewViewEdit());
  wireHeaderMenus(el);
  // right-click the photo: Copy image (#1187), Copy file path (#916), Rotate
  el.querySelector(".pv-photo").addEventListener("contextmenu", (ev) => {
    if (!previewView) return;
    ev.preventDefault();
    showPathMenu(ev.clientX, ev.clientY, { paths: [previewView.path], offline: !!(openCollection && openCollection.offline), rotate: true });
  });
  el.querySelector(".pv-info-btn").addEventListener("click", (ev) => {
    ev.stopPropagation();
    pvInfoModeSet(pvInfoShown() ? "off" : "on");
  });
  el.querySelector(".pv-info-btn").addEventListener("dblclick", (ev) => ev.stopPropagation());
  el.querySelector(".pv-magnify").addEventListener("click", (ev) => {
    ev.stopPropagation();
    if (previewView) fullViewOpen(previewView.path, previewView.g, { fromPreview: true });
  });
  el.querySelector(".pv-magnify").addEventListener("dblclick", (ev) => ev.stopPropagation());
  el.querySelector(".pv-close").addEventListener("click", (ev) => {
    ev.stopPropagation();
    previewViewClose();
  });
  el.querySelector(".pv-close").addEventListener("dblclick", (ev) => ev.stopPropagation());
  // A double click on the picture opens it in full-view; full-view's Back returns here (#743).
  el.querySelector(".pv-photo").addEventListener("dblclick", (ev) => {
    ev.preventDefault();
    if (previewView) fullViewOpen(previewView.path, previewView.g, { fromPreview: true });
  });
  const pic = el.querySelector(".pv-pic");
  const failed = el.querySelector(".pv-failed");
  el.querySelector(".pv-retry").addEventListener("click", (ev) => {
    ev.stopPropagation();
    failed.hidden = true;
    renderPicAsk(pic, renderedSrc(pvShown), true);
    renderPillSyncViews();
  });
  failed.addEventListener("dblclick", (ev) => ev.stopPropagation());
  pic.addEventListener("load", () => {
    failed.hidden = true;
    pic.classList.add("shown");
    pic.dataset.loaded = pic.getAttribute("src"); // the picture asked for has arrived (#837)
    renderPillSyncViews();
    paintStale(); // a stale tile of this photo can borrow this picture (#699)
  });
  pic.addEventListener("error", () => {
    pic.classList.remove("shown");
    pic.dataset.failed = pic.getAttribute("src");
    failed.hidden = false; // it says so and offers Retry (#1172)
    slog(`preview-view: the rendered picture did not load (${(pvShown || "")}); the camera's stays`, "warn");
    renderPillSyncViews();
  });
  // A photo whose dimensions the catalog has not given yet: the thumbnail's own shape sizes the box (once).
  const thumb = el.querySelector(".pv-thumb");
  thumb.addEventListener("load", () => {
    if (previewView && thumb.naturalWidth && thumb.naturalHeight && !pvKnownAspect(previewView.path)) {
      pvThumbAspect = thumb.naturalWidth / thumb.naturalHeight;
      placePreviewView();
    }
  });
  el.querySelector(".pv-flagbtn").addEventListener("click", () => pvFlagMenuToggle());
  el.querySelector(".pv-flagmenu").addEventListener("click", (e) => {
    const b = e.target.closest("[data-flag]");
    if (!b) return;
    pvFlagMenuClose();
    applyFlag(+b.dataset.flag);
  });
  pvCaptionInit(el.querySelector(".pv-cap"));
  return el;
}

// loose: a cache of backend answers, rebuilt when asked: not view or data
let pvThumbAspect = 0; // the shown photo's shape from its thumbnail, only when nothing better is known

/// The shown photo's width / height from the catalog's dimensions, or from the drawer's frame; 0 when neither knows.
function pvKnownAspect(path) {
  orientAsk(); // the crops and turns of this collection, read once (cards.js); a change places the box again
  const shown = shownAspect(path); // #925: the DISPLAYED shape: the crop's, swapped for an odd number of quarter turns
  if (shown > 0) return shown;
  const d = dimsMap[pathKey(path)];
  if (d && d[0] > 0 && d[1] > 0) return d[0] / d[1];
  const fig = document.querySelector(`.stack-loupe figure[data-path="${CSS.escape(path)}"]`);
  const ar = fig ? parseFloat(fig.dataset.ar) : 0;
  return ar > 0 ? ar : 0;
}

/// Where the photo and the line under it go in a pane of `W` x `H` for a photo of shape `ar`: { photo, bar } with rects { x, y, w, h } in the pane's own pixels.
/// The photo is as large as the pane leaves it (its own shape kept, nothing cropped), centred above the line; the line spans the pane. Pure, so the tests read
/// the same numbers.
function pvGeometry(W, H, ar) {
  const availW = Math.max(40, W - 2 * PV_MARGIN);
  const availH = Math.max(40, H - 2 * PV_MARGIN - PV_BAR_H - PV_BAR_GAP);
  const w = Math.max(40, Math.min(availW, Math.floor(availH * ar)));
  const h = Math.max(40, Math.min(availH, Math.floor(w / ar)));
  const top = PV_MARGIN + Math.floor((availH - h) / 2);
  return {
    photo: { x: Math.floor((W - w) / 2), y: top, w, h },
    bar: { x: PV_MARGIN, y: H - PV_MARGIN - PV_BAR_H, w: availW, h: PV_BAR_H },
  };
}

const pvPx = (n) => `${Math.round(n)}px`;
function pvPlaceInside(el) {
  if (!previewView) return;
  const W = el.clientWidth, H = el.clientHeight;
  if (!W || !H) return;
  const ar = pvKnownAspect(previewView.path) || pvThumbAspect || 1.5;
  const g = pvGeometry(W, H, ar);
  const put = (n, r) => Object.assign(n.style, { left: pvPx(r.x), top: pvPx(r.y), width: pvPx(r.w), height: pvPx(r.h) });
  put(el.querySelector(".pv-photo"), g.photo);
  put(el.querySelector(".pv-line"), g.bar);
}

// ---- the caption: reads as text, click to edit (#731) -----------------------------------------------------------
// JW: "the caption should look like normalish text maybe with an underline or something. Click on it and you can edit.
// Not 'hey this is a text box'". The catalog side is develop.js's captionFetch / captionWrite / onCaptionChanged.
// loose: the caption field in preview-view: DOM bookkeeping
let pvCap = null; // { host, path, saved, field }

function pvCaptionInit(host) {
  pvCap = { host, path: null, saved: "", field: null };
  host.tabIndex = 0;
  host.setAttribute("role", "button");
  host.addEventListener("click", () => pvCaptionEdit());
  host.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !pvCap.field) {
      e.preventDefault();
      e.stopPropagation(); // Enter is Develop's key outside the caption
      pvCaptionEdit();
    }
  });
  onCaptionChanged((p) => {
    if (!pvCap.path || pathKey(p.path) !== pathKey(pvCap.path)) return;
    pvCap.saved = p.caption || "";
    if (!pvCap.field) pvCaptionPaint();
  });
}

/// "3 of 27": the shown photo's place in the stack, in stack order. Never saved.
function pvCaptionDefault() {
  const frames = (typeof loupeFrames !== "undefined" && loupeFrames.length ? loupeFrames : previewView && previewView.g.frames) || [];
  const at = previewView ? frames.findIndex((f) => pathKey(f.path) === pathKey(previewView.path)) : -1;
  return at < 0 ? "" : `${at + 1} of ${frames.length}`;
}

function pvCaptionPaint() {
  const { host, saved } = pvCap;
  host.textContent = saved || pvCaptionDefault();
  host.classList.toggle("dim", !saved);
  host.title = "Click to edit the caption";
}

/// A new photo is shown: end any edit on the old one (saving it), load this one's caption.
function pvCaptionShow(path) {
  if (pvCap.field) pvCaptionEnd(true);
  pvCap.path = path;
  pvCap.saved = "";
  pvCaptionPaint();
  captionFetch(path)
    .then((c) => {
      if (pvCap.path !== path) return;
      pvCap.saved = c;
      if (!pvCap.field) pvCaptionPaint();
    })
    .catch(() => {});
}

function pvCaptionField(multi, value) {
  const f = document.createElement(multi ? "textarea" : "input");
  f.className = "pv-cap-edit";
  if (multi) f.rows = 2;
  else f.type = "text";
  f.maxLength = 2000;
  f.value = value;
  f.addEventListener("keydown", (e) => {
    e.stopPropagation(); // typing here is not a Library or Develop key
    if (e.key === "Enter") {
      e.preventDefault();
      if (e.shiftKey) {
        const at = f.selectionStart;
        const v = f.value.slice(0, at) + "\n" + f.value.slice(f.selectionEnd);
        if (f.tagName === "INPUT") pvCaptionSwap(true, v, at + 1);
        else {
          f.value = v;
          f.setSelectionRange(at + 1, at + 1);
          pvCaptionGrow(f);
        }
      } else pvCaptionEnd(true);
    } else if (e.key === "Escape") {
      e.preventDefault();
      pvCaptionEnd(false);
    }
  });
  f.addEventListener("input", () => {
    if (f.tagName === "INPUT" && f.value.length > PV_CAPTION_LONG) pvCaptionSwap(true, f.value, f.selectionStart);
    else if (f.tagName === "TEXTAREA") pvCaptionGrow(f);
  });
  f.addEventListener("blur", () => {
    if (pvCap.field === f) pvCaptionEnd(true); // a swapped-out field's blur is not the end of the edit
  });
  return f;
}

/// An auto-growing textarea: as tall as its text.
function pvCaptionGrow(f) {
  f.style.height = "auto";
  f.style.height = `${f.scrollHeight}px`;
}

/// One-line input to textarea with the text and the cursor where they were.
function pvCaptionSwap(multi, value, caret) {
  const old = pvCap.field;
  const f = pvCaptionField(multi, value);
  pvCap.field = f;
  old.replaceWith(f);
  f.focus();
  f.setSelectionRange(caret, caret);
  if (multi) pvCaptionGrow(f);
}

function pvCaptionEdit() {
  if (pvCap.field || !pvCap.path) return;
  const f = pvCaptionField(pvCap.saved.length > PV_CAPTION_LONG || pvCap.saved.includes("\n"), pvCap.saved);
  pvCap.field = f;
  pvCap.host.textContent = "";
  pvCap.host.classList.add("editing");
  pvCap.host.appendChild(f);
  f.focus();
  f.setSelectionRange(f.value.length, f.value.length);
  if (f.tagName === "TEXTAREA") pvCaptionGrow(f);
}

/// End the edit: `keep` saves what was typed (a blur, Enter), otherwise it is thrown away (Esc). Nothing typed on an
/// uncaptioned photo writes nothing, so no undo step.
function pvCaptionEnd(keep) {
  const f = pvCap.field;
  if (!f) return;
  pvCap.field = null; // before the field leaves: its blur must find no edit to end
  const text = f.value.trim();
  pvCap.host.classList.remove("editing");
  f.remove();
  if (keep && text !== pvCap.saved) {
    pvCap.saved = text;
    captionWrite(pvCap.path, text);
  }
  pvCaptionPaint();
}

// ---- the details: when it was taken and how (the Technical card's rows) --------------------------------------------
/// The type size of the details for a window `w` px wide (#845, JW: "scaled to the screen size"): 13 px up to 1100 px wide, 18 px from 2600, in between on a line.
function pvDetailsFontPx(w) {
  return Math.round(Math.max(13, Math.min(18, 13 + ((w - 1100) * 5) / 1500)) * 10) / 10;
}
/// Sets the details' type size (--pv-fs on the info block, so the name follows too) from the window; again on every resize.
function pvDetailsScale() {
  const info = document.querySelector("#preview-view .pv-line");
  if (!info) return;
  const px = `${pvDetailsFontPx(window.innerWidth)}px`;
  info.style.setProperty("--pv-fs", px);
  const box = document.querySelector("#preview-view .pv-details");
  if (box) box.style.setProperty("--pv-fs", px); // (the box may sit over the photo, outside the info block)
}
window.addEventListener("resize", pvDetailsScale);
/// A file's size the way Explorer's details pane says it: decimal units ("61.4 MB").
function pvFileSize(bytes) {
  if (!(bytes > 0)) return "";
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${(bytes / 1e6).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1e3))} KB`;
}
/// The file type for the details: the extension in capitals; a merge Storylight wrote (-SL-HDR.dng) says so (#845).
function pvFileType(path) {
  const name = String(path || "").split(/[\/]/).pop() || "";
  const ext = (name.match(/\.([A-Za-z0-9]+)$/) || [])[1];
  if (!ext) return "";
  return /-SL-HDR\.dng$/i.test(name) ? "HDR merge (DNG)" : ext.toUpperCase();
}
/// The labelled rows, in the order JW reads them, a row with no value left out (never "undefined" or a dash): [[label, value], ...].
function pvDetailRows(rows, f, path) {
  const val = (k) => (rows.find((r) => r[0] === k) || [])[1];
  const all = [
    ["Taken", f && f.captured],
    ["Shutter", val("Shutter")],
    ["Aperture", val("Aperture")],
    ["ISO", val("ISO")],
    ["Focal length", val("Focal length")],
    ["Lens", val("Lens")],
    ["Camera", val("Camera")],
    ["File type", pvFileType(path)],
    ["File size", f && pvFileSize(f.size)],
  ];
  return all.filter(([, v]) => v !== undefined && v !== null && String(v).trim() !== "");
}
/// Is the details drawer open (the (i) button, JW's /info)? Remembered across photos and runs, as a per-viewer choice: "on" is open, anything else closed.
const pvInfoMode = () => { try { return localStorage.getItem("storylight.pvInfo") === "on" ? "on" : "off"; } catch (e) { return "off"; } };
const pvInfoModeSet = (v) => {
  try { if (v === "on") localStorage.setItem("storylight.pvInfo", "on"); else localStorage.removeItem("storylight.pvInfo"); } catch (e) {}
  pvDrawerPaint();
};
/// Is the drawer open now?
const pvInfoShown = () => !!previewView && pvInfoMode() === "on";
/// The drawer and the (i) button say whether it is open. The rows stay in the drawer either way, so the details can be read when it is shut.
function pvDrawerPaint() {
  const el = document.getElementById("preview-view");
  if (!el) return;
  const open = pvInfoShown();
  el.dataset.info = open ? "open" : "closed";
  const box = el.querySelector(".pv-details");
  if (box) box.hidden = !el._pvRows || !el._pvRows.length;
  const btn = el.querySelector(".pv-info-btn");
  if (btn) { btn.setAttribute("aria-pressed", String(open)); btn.classList.toggle("on", open); }
}
/// Paint the rows into the drawer: all of them, no room to drop them for.
function pvDetailsFit(el) {
  const box = el.querySelector(".pv-details");
  if (!box) return;
  const all = el._pvRows || [];
  box.innerHTML = all.map(([k, v]) => `<div class="pv-drow"><span class="pv-dk">${esc(k)}</span><span class="pv-dv">${esc(v)}</span></div>`).join("");
  pvDrawerPaint();
}
// Esc shuts the drawer (before anything else takes it: it is the topmost thing on the photo)
document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || !pvInfoShown() || e.defaultPrevented) return;
  const t = e.target;
  if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable)) return; // Esc in the caption field ends the edit, not the drawer
  e.preventDefault();
  e.stopPropagation();
  pvInfoModeSet("off");
}, true);
// loose: a cache of backend answers, rebuilt when asked: not view or data
const pvShotCache = new Map(); // path key -> rows of photo_shot_info
// loose: a timer or a request token: bookkeeping for one async job, not state
let pvShotAsk = 0;
function pvDetailsShow(path) {
  const ask = ++pvShotAsk;
  const el = document.getElementById("preview-view");
  const paint = (rows) => {
    const f = frameOf(path);
    pvDetailsScale(); // follows the window (#845)
    el._pvRows = pvDetailRows(rows, f, path); // all the rows with a value, in the drawer
    pvDetailsFit(el);
  };
  const hit = pvShotCache.get(pathKey(path));
  paint(hit || []);
  if (hit) return;
  Bus.request("photo.shot.get", { path })
    .then((r) => r.rows)
    .then((rows) => {
      rows = Array.isArray(rows) ? rows : [];
      pvShotCache.set(pathKey(path), rows);
      if (ask === pvShotAsk && previewView) paint(rows);
    })
    .catch(() => {});
}

// ---- the flag control (#731) ----------------------------------------------------------------------------------
// JW: "We don't need pick/reject icons. We need just Pick or Rejected or Unflagged. Click on one and you get a 'dropdown
// like' situation... including the hotkeys like 'Pick (P)' -- those hotkey letters don't appear unless it's in the
// expanded state."
const pvFlagMenuOpen = () => !document.querySelector("#preview-view .pv-flagmenu").hidden;

function pvFlagMenuToggle() {
  if (pvFlagMenuOpen()) pvFlagMenuClose();
  else pvFlagMenuShow();
}

function pvFlagMenuShow() {
  const menu = document.querySelector("#preview-view .pv-flagmenu");
  const key = (act) => keyLabel((KEYMAP[act] || [""])[0] || "");
  const now = previewView ? flagWord(previewView.path) : "none";
  menu.innerHTML = [["pick", 1, "Pick"], ["keep", 2, "Keep"], ["reject", -1, "Reject"], ["unflag", 0, "Clear flag"]]
    .map(([act, v, word]) => {
      const cur = (act === "pick" && now === "pick") || (act === "keep" && now === "keep") || (act === "reject" && now === "reject") || (act === "unflag" && now !== "pick" && now !== "keep" && now !== "reject");
      return `<button type="button" role="menuitem" class="menu-item${cur ? " current" : ""}" data-flag="${v}"${cur ? ' aria-current="true"' : ""}><span>${word}</span><kbd>${esc(key(act))}</kbd></button>`;
    })
    .join("");
  menu.hidden = false;
  document.querySelector("#preview-view .pv-flagbtn").setAttribute("aria-expanded", "true");
  window.addEventListener("keydown", pvFlagMenuKey, true);
  window.addEventListener("mousedown", pvFlagMenuOutside, true);
}

function pvFlagMenuClose() {
  const menu = document.querySelector("#preview-view .pv-flagmenu");
  if (!menu) return;
  menu.hidden = true;
  const btn = document.querySelector("#preview-view .pv-flagbtn");
  if (btn) btn.setAttribute("aria-expanded", "false");
  window.removeEventListener("keydown", pvFlagMenuKey, true);
  window.removeEventListener("mousedown", pvFlagMenuOutside, true);
}

/// Esc closes the menu and stays in preview-view: the key goes no further.
function pvFlagMenuKey(e) {
  if (e.key !== "Escape") return;
  e.preventDefault();
  e.stopImmediatePropagation();
  pvFlagMenuClose();
}
function pvFlagMenuOutside(e) {
  if (!e.target.closest || !e.target.closest("#preview-view .pv-flagctl")) pvFlagMenuClose();
}

/// Put the picture in the room right of the frame column (the drawer, narrowed to one column at level 3). Called
/// whenever the drawer changes size: layoutDrawer runs it.
// The pane starts where the drawer ends and the picture is placed inside the pane, so both depend on the sizes of two boxes that change after
// preview-view opens (the drawer slides in and settles its layout; Back from Develop opens the drawer and the preview in one go, #1399).
// Placing once at open measured them too early. So the pane is placed again whenever either box changes size.
// loose: a framework handle (observer, directive, animation frame): not state
let pvObserver = null;
function pvWatch(loupe, el) {
  if (typeof ResizeObserver !== "function") return;
  // The pane is placed in the next frame, not inside the observer's own delivery: placing it changes the size of what the observer watches,
  // which in the same delivery is the "ResizeObserver loop completed with undelivered notifications" error (#842: one on every return to
  // the Library over an open preview). One placement per frame however many sizes changed.
  if (!pvObserver) {
    const obs = new ResizeObserver(() => {
      if (obs.queued) return;
      obs.queued = true;
      requestAnimationFrame(() => {
        obs.queued = false;
        placePreviewView();
      });
    });
    pvObserver = obs;
  }
  pvObserver.observe(el);
  pvObserver.observe(loupe);
}
function pvUnwatch() {
  if (pvObserver) pvObserver.disconnect();
}

function placePreviewView() {
  const loupe = document.querySelector(".stack-loupe:not(.leaving)");
  const el = document.getElementById("preview-view");
  if (!el) return;
  if (!previewView || !loupe) {
    el.hidden = true;
    frameColumnHandlePlace(null);
    return;
  }
  pvWatch(loupe, el);
  const wasHidden = el.hidden;
  el.hidden = false;
  // Where the drawer ENDS is its layout box, not its painted rect: while it slides in (.entering is translated by its own width) the painted rect
  // is a drawer-width too far right, and the pane was placed there (JW: the picture at the window's right edge). offsetLeft + offsetWidth are
  // layout, so they ignore any transform (Tech Lead 1418).
  const op = loupe.offsetParent;
  const drawerRight = (op ? op.getBoundingClientRect().left - op.scrollLeft + op.clientLeft : 0) + loupe.offsetLeft + loupe.offsetWidth;
  el.style.cssText = `left:${Math.round(drawerRight)}px;right:0;top:${stackColumnTop()}px;bottom:0`;
  frameColumnHandlePlace(Math.round(drawerRight));
  pvPlaceInside(el);
  if (wasHidden && !prefersReducedMotion()) el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 200, easing: "ease-out" });
}

// ---- the frame column's right edge is a drag handle (#932) ---------------------------------------------------------------------------
// JW: "In 3-panel stack view, I want to be able to drag the right side of the middle panel to resize it, remember size by stack". A 6 px grab zone on
// the border with the photo pane; while dragging the tiles re-plan live (at most once a frame), the width is kept per stack as a share of the view's
// width (drawer-layout.js: frameColumnShareSet), a double click forgets it, Esc during a drag cancels it. The width in play while dragging is on the
// handle (`data-live`), so layoutDrawer reads it from there.
function frameColumnHandle(create) {
  let h = document.getElementById("fc-handle");
  if (!h && create) {
    h = document.createElement("div");
    h.id = "fc-handle";
    h.setAttribute("role", "separator");
    h.setAttribute("aria-orientation", "vertical");
    h.title = "Drag to resize the frames; double-click to reset";
    h.addEventListener("pointerdown", frameColumnDragStart);
    h.addEventListener("dblclick", () => {
      frameColumnShareSet(frameColumnStackId(), 0);
      delete h.dataset.live;
      layoutDrawer();
    });
    document.body.appendChild(h);
  }
  return h;
}
function frameColumnHandlePlace(edgeX) {
  const h = frameColumnHandle(edgeX !== null);
  if (!h) return;
  if (edgeX === null) {
    h.hidden = true;
    return;
  }
  h.hidden = false;
  h.style.cssText = `left:${edgeX - 3}px;top:${stackColumnTop()}px;bottom:0;width:6px`;
}
function frameColumnDragStart(e) {
  if (e.button !== 0) return;
  const h = e.currentTarget;
  const loupe = document.querySelector(".stack-loupe:not(.leaving)");
  if (!loupe) return;
  e.preventDefault();
  const left = loupe.getBoundingClientRect().left;
  const win = views.library.getBoundingClientRect().width;
  let queued = false;
  h.classList.add("dragging");
  try { h.setPointerCapture(e.pointerId); } catch (_) {}
  const move = (ev) => {
    h.dataset.live = String(frameColumnShareOf(ev.clientX - left, win)); // frameColumnPlan clamps it; the plan's width is what is drawn
    if (queued) return;
    queued = true;
    requestAnimationFrame(() => { queued = false; if (h.dataset.live) layoutDrawer(); });
  };
  const end = (ev, cancel) => {
    h.removeEventListener("pointermove", move);
    h.removeEventListener("pointerup", up);
    h.removeEventListener("pointercancel", abort);
    document.removeEventListener("keydown", key, true);
    h.classList.remove("dragging");
    try { h.releasePointerCapture(ev.pointerId); } catch (_) {}
    const live = parseFloat(h.dataset.live || "0");
    if (!cancel && live > 0) {
      // keep what the plan actually drew (clamped), not the raw pointer: lay out at the last pointer position first (the frame's may not have run)
      layoutDrawer();
      const drawn = loupe.getBoundingClientRect().width;
      frameColumnShareSet(frameColumnStackId(), frameColumnShareOf(drawn, win));
    }
    delete h.dataset.live;
    layoutDrawer();
  };
  const up = (ev) => end(ev, false);
  const abort = (ev) => end(ev, true);
  const key = (ev) => {
    if (ev.key !== "Escape") return;
    ev.preventDefault();
    ev.stopPropagation();
    end({ pointerId: e.pointerId }, true);
  };
  h.addEventListener("pointermove", move);
  h.addEventListener("pointerup", up);
  h.addEventListener("pointercancel", abort);
  document.addEventListener("keydown", key, true);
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
  bentoEnsure(fig); // a big Bento places its later tiles between frames (#1182)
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
  if (!g || !stackOpen()) return false;
  if (!g.frames.some((f) => f.path === path)) return false;
  if (!previewView && winnowState.on) return false; // Winnow is level 2's (#705)
  if (!previewView) {
    const loupe = document.querySelector(".stack-loupe:not(.leaving)");
    const first = loupe ? frameRects(loupe) : null;
    SL.dispatch({ type: "library.photo.move", path }); // the photo shown is the cursor's
    SL.dispatch({ type: "library.level.set", level: 3 }); // preview-view open is level 3
    previewViewEl();
    applyBodyClasses();
    EvLog.click("open.preview", { path: openCollection ? openCollection.path : undefined, photo: frameNameOf(path) });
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

/// The frame of `path` in the stacks the library holds, or null.
function frameOf(path) {
  const key = pathKey(path);
  for (const g of typeof groupings !== "undefined" ? groupings : []) {
    const f = (g.frames || []).find((x) => pathKey(x.path) === key);
    if (f) return f;
  }
  return null;
}

/// The photo's own file name, as stored (`_T1A4272.CR3`): the path the focus holds may be the lowercase canonical key,
/// so the name is read from the frame, and only falls back to the path's last part (#699).
function frameNameOf(path) {
  const f = frameOf(path);
  return f && f.filename ? f.filename : Places.leaf(String(path));
}

/// Show `path` in the open preview-view: the thumbnail at once, the rendered picture over it.
function previewViewShow(path) {
  if (!previewView) return;
  SL.dispatch({ type: "library.photo.move", path });
  pvShown = path;
  EvLog.ask("preview", { photo: frameNameOf(path) }); // #959: its figure counts from this ask, not from the view's open
  const el = previewViewEl();
  const pic = el.querySelector(".pv-pic");
  pic.classList.remove("shown");
  el.querySelector(".pv-failed").hidden = true;
  // the picture appearing, for the event log (#818)
  const seenAs = (src) => () => {
    if (pvShown === path) EvLog.visible("preview", { path: openCollection ? openCollection.path : undefined, photo: frameNameOf(path), extra: { src } });
  };
  el.querySelector(".pv-thumb").addEventListener("load", seenAs("thumb"), { once: true });
  pic.addEventListener("load", seenAs("rendered"), { once: true });
  el.querySelector(".pv-thumb").src = thumbSrc(path, 1024);
  renderPicAsk(pic, renderedSrc(path), true);
  renderPillSyncViews();
  el.querySelector(".pv-name").textContent = frameNameOf(path);
  const at = typeof openLoupeG !== "undefined" && openLoupeG && openLoupeG.frames ? openLoupeG.frames.findIndex((f) => f.path === path) : -1;
  el.querySelector(".photo-num text").textContent = at >= 0 ? String(at + 1) : ""; // /numbers: its place in the stack, as on the drawer's tiles
  pvThumbAspect = 0;
  paintChangeDots(); // the picture carries the "marked for change" dot of the photo it shows (#747)
  pvFlagMenuClose();
  pvCaptionShow(path);
  pvDetailsShow(path);
  previewViewPaintFlag();
  pvPlaceInside(el);
  prefetchEdits([path]);
}

function previewViewPaintFlag() {
  if (!previewView) return;
  const root = document.getElementById("preview-view");
  if (!root) return;
  // The flag control says it in words (#731); the photo's outline (green for a pick, red for a reject,
  // none unflagged) and the trophy after the name follow the flag and the stack's winner (#719). No glow here (that is
  // full-view's).
  const word = flagWord(previewView.path);
  root.dataset.flag = word;
  root.querySelector(".pv-flagword").textContent = word === "pick" ? "Picked" : word === "keep" ? "Kept" : word === "reject" ? "Rejected" : "Undecided";
  root.querySelector(".pv-shortlisted").hidden = !(shortlistedOf(previewView.path) && shortlistMarkShown("stacks"));
  const g = typeof openLoupeG !== "undefined" ? openLoupeG : null;
  const name = frameNameOf(previewView.path);
  const win = g && g.frames ? rankFrames(g.frames).winner : null;
  root.dataset.trophy = win && win === name ? "1" : "0";
}

/// The drawer's cursor moved (an arrow, a click): preview-view follows it if it is open.
function previewViewFollow() {
  if (!previewView) return;
  const f = loupeFrames.find((x) => x.filename === focusFile);
  if (f && f.path !== pvShown) previewViewShow(f.path);
}

/// Back to level 2: the frame column is the drawer again, the frames slide back out to its grid. `quiet` when the drawer
/// itself is going (nothing to lay out).
function previewViewClose(quiet) {
  if (!previewView) return;
  const loupe = quiet ? null : document.querySelector(".stack-loupe:not(.leaving)");
  const first = loupe ? frameRects(loupe) : null;
  pvFlagMenuClose();
  if (pvCap && pvCap.field) pvCaptionEnd(true);
  const shown = previewView.path;
  pvShown = null;
  if (openGrouping) SL.dispatch({ type: "library.level.set", level: 2 }); // back to the stack's own level (no stack: openGrouping = null made it 1); preview-view is no longer open
  pvUnwatch();
  frameColumnHandlePlace(null); // #1159: here, since a quiet close lays nothing out
  const el = document.getElementById("preview-view");
  if (el) {
    el.hidden = true;
    const pic = el.querySelector(".pv-pic");
    pic.removeAttribute("src");
    pic.classList.remove("shown");
  }
  renderPillSyncViews(); // nothing is in front here any more (#1172)
  applyBodyClasses();
  if (loupe) {
    layoutDrawer();
    // the shown frame a third of the way down the drawer, then the slide; the Bento comes back to where it was (#1182) while that shows the frame
    if (!(bentoOn() && bentoShows(shown))) scrollFrameColumnTo(shown, PV_FRAME_FRAC);
    flipFrames(loupe, first);
  }
}

/// Into Develop on the photo shown, as full-view does: the rendered picture goes onto the viewport
/// first, and Develop's Back returns here.
async function previewViewEdit() {
  if (!previewView) return;
  const { g, path } = previewView;
  await editInDevelop(path, g, { fromPreviewView: true }, () => !!previewView);
}

window.addEventListener("resize", () => placePreviewView());
