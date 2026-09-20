// Full-view (#605): one photo of an open stack at the whole window, shown from the rendered
// picture the backend keeps (`rendered://`, app/src-tauri/src/rendered.rs), so an edited photo
// shows its edits without a raw decode. A sheet over the Library, not a view of its own: the
// stack drawer stays where it was underneath, and Back lands on it with this frame focused.
//
// Opened by a double click on a drawer frame, `/full` in the palette. Arrows step through the
// stack, P / X / U flag the photo shown, Edit (the button, Enter or E) goes into Develop on it,
// S and Esc leave. Develop's Back returns here (library.js, backToGrouping).

let fullView = null; // { frames, index, g } while open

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
const renderedSrc = (path, px = 2560) => `http://rendered.localhost/?path=${encodeURIComponent(path)}&px=${px}`;

const fullViewIsOpen = () => !!fullView;

/// The glow on the big photo (#614): `el` takes the photo's flag and the class that draws it, when
/// the setting is on. Shared by full-view and the preview-view. Never called for Develop.
function flagGlowPaint(el, path) {
  const on = !(typeof settings !== "undefined" && settings && settings.show_flag_in_preview === false);
  el.classList.toggle("flag-glow", on);
  el.dataset.flag = on ? flagWord(path) : "none";
}

function fullViewEl() {
  let el = document.getElementById("fullview");
  if (el) return el;
  el = document.createElement("div");
  el.id = "fullview";
  el.className = "fullview";
  el.innerHTML =
    `<img class="fv-thumb" alt="" draggable="false">` +
    `<img class="fv-pic" alt="" draggable="false">` +
    `<div class="fv-bar"><span class="fv-name"></span><span class="fv-pos"></span><span class="fv-flag"></span></div>` +
    `<button class="fv-edit" type="button" title="Open in Develop (Enter, E)">Edit</button>`;
  document.body.appendChild(el);
  el.querySelector(".fv-edit").addEventListener("click", () => fullViewEdit());
  const pic = el.querySelector(".fv-pic");
  pic.addEventListener("load", () => pic.classList.add("shown"));
  pic.addEventListener("error", () => {
    // Nothing could be drawn (an unplugged card, a format that does not draw): the stand-in stays.
    pic.classList.remove("shown");
  });
  return el;
}

/// Open full-view on `path`, a frame of `g`. False when the photo is not in the stack.
function fullViewOpen(path, g) {
  if (!g) return false;
  const frames = fullViewFrames(g);
  const index = frames.findIndex((f) => f.path === path);
  if (index < 0) return false;
  fullView = { frames, index, g };
  fullViewEl().hidden = false;
  document.body.classList.add("fullview-open");
  slog(`full-view open: ${path.split(/[\\/]/).pop()}`);
  fullViewShow();
  return true;
}

/// Put the photo at the current index on screen: the thumbnail at once, the rendered picture
/// over it as it arrives.
function fullViewShow() {
  if (!fullView) return;
  const { frames, index } = fullView;
  const f = frames[index];
  const el = fullViewEl();
  const pic = el.querySelector(".fv-pic");
  pic.classList.remove("shown");
  el.querySelector(".fv-thumb").src = thumbSrc(f.path, 1024);
  pic.src = renderedSrc(f.path);
  el.querySelector(".fv-name").textContent = f.filename || f.path.split(/[\\/]/).pop();
  el.querySelector(".fv-pos").textContent = frames.length > 1 ? `${index + 1} of ${frames.length}` : "";
  fullViewPaintFlag();
  Bus.send("recent.photo.add", { path: f.path });
  prefetchEdits([f.path]);
}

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
  const el = document.getElementById("fullview");
  if (el) {
    el.hidden = true;
    const pic = el.querySelector(".fv-pic");
    pic.removeAttribute("src");
    pic.classList.remove("shown");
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
    else if (act === "edit") fullViewEdit();
    else if (act === "back" || act === "stack") fullViewClose();
    else used = act === "cover" || act === "winnow"; // nothing to act on here, and not the drawer's either
    if (!used) return;
    e.preventDefault();
    e.stopImmediatePropagation();
  },
  true
);
