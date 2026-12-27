// Rotate left and Rotate right (#1164, JW 12-24): the rows of the Utilities cards and of the right-click menus, and the picture that
// turns at once. The turn itself is the backend's (`develop.rotate.run`): each photo from its own edit, one undo step for them all.

const ROTATE_WAYS = ["left", "right"];
const ROTATE_NONE = "Select photos to rotate";
const rotateLabel = (way, n) => (n > 1 ? `Rotate ${n} photos ${way}` : `Rotate ${way}`);
const rotateOffline = () => !!(typeof openCollection !== "undefined" && openCollection && openCollection.offline);

/// The photos a view's rows act on: the ones P would flag there.
function rotateTargets(view) {
  if (view === "preview") return previewView ? [previewView.path] : [];
  if (view === "collection") return selectedPhotoPaths();
  // a stack, and the Grid and Bento views: the selected photos, else the focused one, each with its bracket
  const files = frameSelection.size ? [...frameSelection] : focusFile ? [focusFile] : [];
  const every = openLoupeG ? openLoupeG.frames : loupeFrames;
  const byFile = new Map(every.map((f) => [f.filename, f.path]));
  return withBracketMates(files).map((f) => byFile.get(f)).filter(Boolean);
}

// ---- the Utilities cards -------------------------------------------------

function rotateRowsHtml(view) {
  return ROTATE_WAYS.map((w) => `<button type="button" class="btn hrow-btn" data-rotate="${w}" data-rotate-view="${view}">${rotateLabel(w, 1)}</button>`).join("");
}

/// A card opened: its rows count the photos they would turn, or say why they are off.
function paintRotateRows(card) {
  card.querySelectorAll("[data-rotate]").forEach((b) => {
    const paths = rotateTargets(b.dataset.rotateView);
    const offline = rotateOffline();
    b.textContent = rotateLabel(b.dataset.rotate, paths.length);
    b.disabled = offline || !paths.length;
    b.title = offline ? "Its drive is not there" : paths.length ? "" : ROTATE_NONE;
  });
}

// The card stays open after a click, so a second click turns another 90 degrees.
document.addEventListener("click", (e) => {
  const b = e.target.closest && e.target.closest("[data-rotate]");
  if (b && !b.disabled) rotatePhotos(rotateTargets(b.dataset.rotateView), b.dataset.rotate);
});

// ---- the right-click menus -------------------------------------------------

function rotateMenuItems(n, offline) {
  return ROTATE_WAYS.map((w) => ({ label: rotateLabel(w, n) + (offline ? " (offline)" : ""), act: `rotate-${w}`, disabled: !!offline || !n }));
}

function wireRotateMenu(menu, paths) {
  for (const way of ROTATE_WAYS) {
    const b = menu.querySelector(`[data-mact="rotate-${way}"]`);
    if (b) b.onclick = () => { hideFrameMenu(); rotatePhotos(paths, way); };
  }
}

// ---- turning ---------------------------------------------------------------

// loose: the queue of turns (the menus' and Develop's), so a second click turns what the first left
let rotateChain = Promise.resolve();
const inTurn = (job) => (rotateChain = rotateChain.then(job));

function rotatePhotos(paths, way) {
  if (!paths.length) return rotateChain;
  return inTurn(async () => {
    // the pixels are read BEFORE the turn is stored: afterwards the thumbnail's address may already answer with the turned render
    await turnOnScreen(paths, way);
    try {
      await window.Bus.request("develop.rotate.run", { paths, direction: way });
    } catch (e) {
      dropTurned(paths.map(renderTickKey));
      showKeyHint(`Couldn't rotate: ${String(e).replace(/^Error: /, "")}`);
      slog(`rotate failed: ${e}`, "warn");
    }
  });
}

/// The turned stand-in of each photo being drawn again: renderTickKey -> a blob address. A tile takes it until its new render has landed.
// loose: pictures of work in flight, not state
const turnedPictures = new Map();
const TURN_PICTURE_WAIT_MS = 700;

async function turnedPicture(src, way) {
  try {
    // (a copy the browser cached before the thumbnails could be fetched is refused: asked again)
    const res = await fetch(src).catch(() => fetch(src, { cache: "reload" }));
    if (!res.ok) return null;
    const bmp = await createImageBitmap(await res.blob());
    const canvas = new OffscreenCanvas(bmp.height, bmp.width);
    const ctx = canvas.getContext("2d");
    ctx.translate(canvas.width / 2, canvas.height / 2);
    ctx.rotate((way === "right" ? 1 : -1) * Math.PI / 2);
    ctx.drawImage(bmp, -bmp.width / 2, -bmp.height / 2);
    bmp.close();
    return URL.createObjectURL(await canvas.convertToBlob({ type: "image/jpeg", quality: 0.9 }));
  } catch (e) {
    slog(`rotate: no stand-in picture: ${e}`, "warn");
    return null;
  }
}

const rotateInWindow = (el) => {
  const r = el.getBoundingClientRect();
  return r.width > 0 && r.bottom > 0 && r.top < innerHeight && r.right > 0 && r.left < innerWidth;
};

/// Turn what is on screen now: the tiles in the window, the preview-view's picture, and the shapes they are laid out in.
async function turnOnScreen(paths, way) {
  const keys = new Set(paths.map(renderTickKey));
  const sources = new Map();
  document.querySelectorAll("img.thumb[data-path]").forEach((img) => {
    const k = renderTickKey(img.dataset.path);
    if (keys.has(k) && !sources.has(k) && img.getAttribute("src") && rotateInWindow(img)) sources.set(k, img.getAttribute("src"));
  });
  const jobs = [...sources].map(async ([k, src]) => {
    const url = await turnedPicture(src, way);
    if (url) turnedPictures.set(k, url);
  });
  const pv = previewView && keys.has(renderTickKey(previewView.path)) ? document.getElementById("preview-view") : null;
  if (pv) {
    pv.querySelectorAll(".pv-pic, .pv-thumb").forEach((img) => {
      const src = img.getAttribute("src");
      if (src) jobs.push(turnedPicture(src, way).then((url) => { if (url && img.getAttribute("src") === src) img.src = url; }));
    });
  }
  await Promise.race([Promise.all(jobs), new Promise((r) => setTimeout(r, TURN_PICTURE_WAIT_MS))]);
  paintTurned();
  turnShapes(paths);
}

/// Give every tile of a turned photo its stand-in, also one drawn again since. `reuse` marks a borrowed picture: `flushRenderReady`
/// puts the photo's own thumbnail back.
function paintTurned() {
  if (!turnedPictures.size) return;
  document.querySelectorAll("img.thumb[data-path]").forEach((img) => {
    const url = turnedPictures.get(renderTickKey(img.dataset.path));
    if (!url || img.getAttribute("src") === url) return;
    img.dataset.reuse = "1";
    img.src = url;
  });
}

/// A render landed for `ready` (renderTickKeys). For a turned photo only the one asked for after the turn counts: an older one still
/// shows the picture unturned, so it is taken out of `ready` and the stand-in stays.
function settleTurned(ready) {
  for (const k of [...ready]) {
    if (!turnedPictures.has(k)) continue;
    if (renderStale.get(k) === true) dropTurned([k]);
    else ready.delete(k);
  }
}

function dropTurned(keys) {
  for (const k of keys) {
    const url = turnedPictures.get(k);
    if (!url) continue;
    turnedPictures.delete(k);
    setTimeout(() => URL.revokeObjectURL(url), 30000); // after every tile has its new picture
  }
}

/// The photos' shapes turn now, before the catalog's edits are read again: tiles, the Filter's orientations, preview-view's box.
function turnShapes(paths) {
  const st = orientState();
  for (const p of paths) {
    const c = st.crops.get(pathKey(p));
    st.crops.set(pathKey(p), { w: c ? c.h : 1, h: c ? c.w : 1, turned: !(c && c.turned), db: true });
  }
  orientRepaintSoon();
  orientRelay();
  shapesChanged();
}
