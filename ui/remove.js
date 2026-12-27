// The Remove tool (#913): Develop > Remove. The photo's spots (dust, a blemish, a wire, a stray mark), each a circle or a brush stroke, kept in the edit's
// `removals` beside the masks (docs/design/remove.md). The fill is made and drawn by the render thread when the list changes (set_params -> fills_job); this
// file is the page's part: the tab, the gestures on the photo and the list.
//
// The viewport is a native wgpu window, so the spots' outlines are drawn there (`set_spot_guides`, crates/pipeline/src/spot_guides.rs); the page only
// sends the list and the chosen spot. A pointer on the photo reaches the page as `viewport://pointer` (the masks' handles use the same road).
//
// While the Remove tab is open the tool is armed: a click drops a circle, a drag brushes a stroke, a click on a spot chooses it (a drag moves it, a drag from
// the dot on its edge resizes a circle), Delete takes the chosen one away, Esc lets go of it and then leaves the tab. One gesture is one undo step: the
// same develop.set the masks record, so the agent's history_list and history_undo see it too. While a gesture is under way only the outline moves; the
// list (and so the fill) changes once, when the pointer is let go.
//
// State lives on `removeTool` (a function's own properties, not module variables): { sel, drag, size, from }.

const REMOVE_MAX = 64; // the edit's limit (crates/vision removals MAX_SPOTS)
const REMOVE_POINTS_MAX = 512; // and a stroke's (MAX_BRUSH_POINTS)
const REMOVE_GRAB_PX = 14; // how near a spot's edge or dot counts as grabbing it, in client pixels
const REMOVE_CLICK_PX = 6; // a press that travels less than this is a click: a circle, not a stroke
const REMOVE_SIZE_DEFAULT = 0.024; // a new spot's diameter, a fraction of the long edge

const REMOVE_WORDS = {
  help: "Click the photo to take out a spot. Drag across it to brush out a wire or a mark. Click a spot to move it, drag the dot on its edge to resize it, Delete takes it away.",
  paused: "Zoom out and set Straighten to 0 to place spots.",
  full: `A photo takes up to ${REMOVE_MAX} spots.`,
  none: "No spots yet.",
  count: (n) => `${n} of ${REMOVE_MAX} spots`,
  clear: "Clear all",
  cleared: (n) => `Cleared ${n} spot${n === 1 ? "" : "s"} (Ctrl+Z brings ${n === 1 ? "it" : "them"} back)`,
};

function removeSpots() {
  return Array.isArray(developState.removals) ? developState.removals : [];
}

/// The spots as they are drawn now: the list under a gesture while one is under way, else the stored list.
function removeShown() {
  return removeTool.drag && removeTool.drag.list ? removeTool.drag.list : removeSpots();
}

/// The tool takes the pointer: Develop is open on the Remove tab, on the whole unstraightened picture (the same places the masks' handles work in).
function removeActive() {
  return (
    onScreen("develop") &&
    developTab === "remove" &&
    !cropToolOn &&
    !wbEyedropperOn &&
    zoomCentres.length === 0 &&
    Math.abs(developState.straighten || 0) < 1e-6 &&
    !!currentDevelopPath &&
    developEditLoaded === true
  );
}

/// Tell the render thread which outlines to draw (none unless the Remove tab is open). Cheap and idempotent: the command only queues a message.
function removeGuides() {
  removeCursor(); // the chosen spot, a gesture or the tab changed: what is under the pointer may have too
  const open = onScreen("develop") && developTab === "remove" && !!currentDevelopPath;
  const spots = open ? removeShown() : [];
  const sel = open && removeTool.sel >= 0 && removeTool.sel < spots.length ? removeTool.sel : null;
  invoke("set_spot_guides", { spots, selected: sel }).catch(() => {});
}

/// The photo's list changed under the tool (an open, an undo, a redo, the agent's develop.remove.run): the chosen spot may be gone, the outlines are redrawn.
function removeSpotsChanged() {
  if (removeTool.path !== currentDevelopPath) {
    removeTool.path = currentDevelopPath; // another photo: nothing is chosen on it
    removeTool.sel = -1;
  }
  if (removeTool.sel >= removeSpots().length) removeTool.sel = -1;
  removeTool.drag = null;
  removeGuides();
  const host = $("develop-controls");
  if (host && developTab === "remove") renderRemovePanel(host);
}

/// A new list as ONE step: the undo snapshot, the edit (the fills start on the render thread), the save.
function removeCommit(next, sel) {
  const before = { ...developState };
  developState.removals = next;
  removeTool.sel = sel;
  removeTool.drag = null;
  commitUndoSnapshot(before);
  pushDevelop();
  saveDevelop();
  removeGuides();
  const host = $("develop-controls");
  if (host && developTab === "remove") renderRemovePanel(host);
}

// ---- where things are on the screen ---------------------------------------------------------------------------------------------------------------------

/// A spot's radius (or half the brush's size) in the picture's own space: a fraction of the long edge, as an x and a y of the picture.
function removeRadiusUv(frac) {
  const A = maskAspect();
  return { x: frac * Math.max(1, 1 / A), y: frac * Math.max(A, 1) };
}

/// The same in client pixels at the viewport `e`.
function removeRadiusPx(uv, frac, e) {
  const r = removeRadiusUv(frac);
  const a = maskUvToClient(uv, e);
  const b = maskUvToClient({ x: uv.x + r.x, y: uv.y }, e);
  return Math.hypot(b.x - a.x, b.y - a.y);
}

function removeDist(p, a, b) {
  const abx = b.x - a.x, aby = b.y - a.y;
  const t = Math.max(0, Math.min(1, ((p.x - a.x) * abx + (p.y - a.y) * aby) / Math.max(abx * abx + aby * aby, 1e-9)));
  return Math.hypot(p.x - (a.x + abx * t), p.y - (a.y + aby * t));
}

/// How far the pointer `p` (client pixels) is from the spot's body, in pixels: 0 or less inside it.
function removeDistanceTo(s, p, e) {
  if (s.kind === "circle") {
    const c = maskUvToClient({ x: s.cx, y: s.cy }, e);
    return Math.hypot(p.x - c.x, p.y - c.y) - removeRadiusPx({ x: s.cx, y: s.cy }, s.r, e);
  }
  const pts = (s.points || []).map((q) => maskUvToClient({ x: q[0], y: q[1] }, e));
  if (!pts.length) return Infinity;
  const first = { x: s.points[0][0], y: s.points[0][1] };
  let d = pts.length === 1 ? Math.hypot(p.x - pts[0].x, p.y - pts[0].y) : Infinity;
  for (let i = 1; i < pts.length; i++) d = Math.min(d, removeDist(p, pts[i - 1], pts[i]));
  return d - removeRadiusPx(first, s.size / 2, e);
}

/// The dot on a circle's edge that resizes it, in client pixels.
function removeHandle(s, e) {
  const r = removeRadiusUv(s.r);
  return maskUvToClient({ x: s.cx + r.x, y: s.cy }, e);
}

function removeClamp01(v) {
  return Math.max(0, Math.min(1, v));
}

const removeRound = (v) => Math.round(v * 1e6) / 1e6;

// ---- the pointer ---------------------------------------------------------------------------------------------------------------------------------------

/// Which spot the pointer is on (the last drawn wins), or -1.
function removeHit(p, e) {
  const list = removeSpots();
  for (let i = list.length - 1; i >= 0; i--) if (removeDistanceTo(list[i], p, e) <= REMOVE_GRAB_PX) return i;
  return -1;
}

function onRemovePointer(e) {
  if (e.kind === "down" && removeNeedsDownload()) return;
  const p = { x: e.x, y: e.y };
  const list = removeSpots();
  if (e.kind === "down") {
    // the dot on the chosen circle's edge resizes it
    const sel = removeTool.sel;
    if (sel >= 0 && list[sel] && list[sel].kind === "circle") {
      const h = removeHandle(list[sel], e);
      if (Math.hypot(h.x - p.x, h.y - p.y) <= REMOVE_GRAB_PX) {
        removeTool.drag = { mode: "resize", i: sel, list };
        return;
      }
    }
    const hit = removeHit(p, e);
    if (hit >= 0) {
      removeTool.sel = hit;
      removeTool.drag = { mode: "move", i: hit, from: maskClientToUv(p, e), list, moved: false };
      removeGuides();
      renderRemovePanel($("develop-controls"));
      return;
    }
    if (list.length >= REMOVE_MAX) {
      showKeyHint(REMOVE_WORDS.full);
      return;
    }
    removeTool.drag = { mode: "stroke", start: p, client: [p], list, travelled: 0 };
    return;
  }
  const d = removeTool.drag;
  if (!d) return;
  if (e.kind === "move") {
    if (d.mode === "resize") {
      const s = d.list[d.i];
      const c = maskUvToClient({ x: s.cx, y: s.cy }, e);
      const perFrac = removeRadiusPx({ x: s.cx, y: s.cy }, 1, e);
      const r = Math.max(0.0005, Math.min(0.5, Math.hypot(p.x - c.x, p.y - c.y) / Math.max(perFrac, 1e-6)));
      removeTool.drag = { ...d, list: removeSpots().map((q, i) => (i === d.i ? { ...q, r: removeRound(r) } : q)), changed: true };
    } else if (d.mode === "move") {
      const u = maskClientToUv(p, e);
      const dx = u.x - d.from.x, dy = u.y - d.from.y;
      const base = removeSpots()[d.i];
      const moved = base.kind === "circle"
        ? { ...base, cx: removeRound(removeClamp01(base.cx + dx)), cy: removeRound(removeClamp01(base.cy + dy)) }
        : { ...base, points: base.points.map((q) => [removeRound(removeClamp01(q[0] + dx)), removeRound(removeClamp01(q[1] + dy))]) };
      removeTool.drag = { ...d, list: removeSpots().map((q, i) => (i === d.i ? moved : q)), moved: Math.hypot(p.x - maskUvToClient(d.from, e).x, p.y - maskUvToClient(d.from, e).y) > 2 };
    } else {
      const last = d.client[d.client.length - 1];
      d.travelled += Math.hypot(p.x - last.x, p.y - last.y);
      d.client.push(p);
      if (d.travelled >= REMOVE_CLICK_PX) {
        const pts = removeStrokeUv(d.client, e);
        removeTool.drag = { ...d, list: [...removeSpots(), { kind: "brush", points: pts, size: removeTool.size, feather: 20 }] };
      }
    }
    removeGuides();
    return;
  }
  if (e.kind === "up" || e.kind === "cancel") {
    removeTool.drag = null;
    if (e.kind === "cancel") {
      removeGuides();
      return;
    }
    if (d.mode === "resize") {
      const now = d.list.find((_, i) => i === d.i);
      if (d.changed && now) removeCommit(removeSpots().map((q, i) => (i === d.i ? d.list[d.i] : q)), d.i);
    } else if (d.mode === "move") {
      if (d.moved) removeCommit(removeSpots().map((q, i) => (i === d.i ? d.list[d.i] : q)), d.i);
    } else {
      const spots = removeSpots();
      let spot;
      if (d.travelled < REMOVE_CLICK_PX) {
        const u = maskClientToUv(p, e);
        spot = { kind: "circle", cx: removeRound(removeClamp01(u.x)), cy: removeRound(removeClamp01(u.y)), r: removeRound(removeTool.size / 2), feather: 20 };
      } else {
        spot = { kind: "brush", points: removeStrokeUv([...d.client, p], e), size: removeTool.size, feather: 20 };
      }
      removeCommit([...spots, spot], spots.length);
    }
  }
}

/// A stroke's client points as picture places: fractions, thinned so a slow drag does not fill the 512-point limit, rounded as the edit keeps them.
function removeStrokeUv(client, e) {
  const out = [];
  let last = null;
  for (const c of client) {
    const u = maskClientToUv(c, e);
    const q = [removeRound(removeClamp01(u.x)), removeRound(removeClamp01(u.y))];
    if (!last || Math.hypot(q[0] - last[0], q[1] - last[1]) >= 0.002) {
      out.push(q);
      last = q;
    }
  }
  if (!out.length) out.push([0.5, 0.5]);
  // past the limit: keep every k-th point and the last
  if (out.length > REMOVE_POINTS_MAX) {
    const k = Math.ceil(out.length / REMOVE_POINTS_MAX);
    const thin = out.filter((_, i) => i % k === 0);
    if (thin[thin.length - 1] !== out[out.length - 1]) thin.push(out[out.length - 1]);
    return thin.slice(0, REMOVE_POINTS_MAX);
  }
  return out;
}

/// Delete takes the chosen spot away; Esc lets go of it, then leaves the tab.
function onRemoveKey(e) {
  if (!removeActive()) return;
  const t = e.target;
  if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable)) return;
  if ((e.key === "Delete" || e.key === "Backspace") && removeTool.sel >= 0) {
    e.preventDefault();
    e.stopPropagation();
    removeDelete(removeTool.sel);
  } else if (e.key === "Escape") {
    e.preventDefault();
    e.stopPropagation();
    if (removeTool.sel >= 0) {
      removeTool.sel = -1;
      removeGuides();
      renderRemovePanel($("develop-controls"));
    } else {
      setDevelopTab(removeTool.from && removeTool.from !== "remove" ? removeTool.from : "light");
    }
  }
}

function removeDelete(i) {
  const spots = removeSpots();
  if (i < 0 || i >= spots.length) return;
  removeCommit(spots.filter((_, k) => k !== i), -1);
}

function removeClearAll() {
  const n = removeSpots().length;
  if (!n) return;
  removeCommit([], -1);
  showKeyHint(REMOVE_WORDS.cleared(n));
}

// ---- what the pointer looks like over the photo (#1168) -------------------------------------------------------------------------------------------------
// The photo is a native window, so Rust serves the pointer (set_viewport_cursor); the circle is a real pointer of that size, which the system moves
// without a redraw.

/// The photo window's size in its own pixels, as its pointer events give it; the last event's while the page has no box to measure.
function removeViewport() {
  const r = viewportEl.getBoundingClientRect();
  if (r.width > 0 && r.height > 0) return { w: Math.round(r.width * devicePixelRatio), h: Math.round(r.height * devicePixelRatio) };
  return removeTool.point;
}

/// Whether the client pixel `p` is on the picture, not on the dark round it.
function removeOnPicture(p, e) {
  const { sx, sy } = maskFrameFit(e);
  return Math.abs(p.x / e.w - 0.5) <= sx / 2 && Math.abs(p.y / e.h - 0.5) <= sy / 2;
}

/// The pointer for where the mouse last was, as `set_viewport_cursor` takes it; null while the tool has no say.
function removeCursorWanted() {
  if (!(removeActive() || removeTool.drag) || removeNeedsDownload()) return null;
  const e = removeViewport(), p = removeTool.point, d = removeTool.drag;
  if (d && d.mode !== "stroke") return { kind: d.mode === "resize" ? "we" : "move" };
  if (p && e && !d) {
    const list = removeSpots(), s = list[removeTool.sel];
    if (s && s.kind === "circle") {
      const h = removeHandle(s, e);
      if (Math.hypot(h.x - p.x, h.y - p.y) <= REMOVE_GRAB_PX) return { kind: "we" };
    }
    if (removeHit(p, e) >= 0) return { kind: "move" };
    if (!removeOnPicture(p, e)) return { kind: "default" };
  }
  if (!e) return null;
  return { kind: "brush", size: Math.round(2 * removeRadiusPx({ x: 0.5, y: 0.5 }, removeTool.size / 2, e)) };
}

/// Bring the pointer up to date. Called wherever what decides it changes, so it follows without a mouse move.
function removeCursor() {
  const want = removeCursorWanted();
  if (want) {
    removeTool.holds = true;
    setViewportCursor(want.kind, want.size, true); // follow: every mouse move comes to the page while the tool has the pointer
  } else if (removeTool.holds) {
    removeTool.holds = false;
    setViewportCursor(wbEyedropperOn ? "cross" : "default");
  }
}

// ---- the panel -----------------------------------------------------------------------------------------------------------------------------------------

function removeSpotLabel(s, i) {
  return `Spot ${i + 1} · ${s.kind === "circle" ? "circle" : "brush stroke"}`;
}

/// Remove cannot place or move a spot until its download is there (#1169); spots already in the edit stay listed and can be taken away.
function removeNeedsDownload() {
  const m = typeof maskModels !== "undefined" && maskModels ? maskModels.remove : null;
  return !!m && !m.installed;
}

function renderRemovePanel(host) {
  if (!host) return;
  const spots = removeSpots();
  const missing = removeNeedsDownload();
  const sizePct = (removeTool.size * 100).toFixed(1);
  const rows = spots
    .map(
      (s, i) =>
        `<li class="rm-row${i === removeTool.sel ? " on" : ""}" data-rm="${i}"><button class="rm-pick" data-rm-pick="${i}">${removeSpotLabel(s, i)}</button><button class="rm-del" data-rm-del="${i}" title="Take this spot away" aria-label="Take spot ${i + 1} away">×</button></li>`
    )
    .join("");
  host.innerHTML =
    `<div class="rm-panel" id="remove-panel">` +
    downloadCardHtml("remove", ["remove"], { name: "Remove" }) +
    `<p class="rm-help">${removeActive() ? REMOVE_WORDS.help : REMOVE_WORDS.paused}</p>` +
    `<label class="rm-size">Size <input type="range" id="rm-size" min="0.4" max="12" step="0.1" value="${sizePct}"${missing ? " disabled" : ""}><output id="rm-size-out">${sizePct}%</output></label>` +
    (spots.length ? `<ol class="rm-list">${rows}</ol>` : `<p class="rm-none">${REMOVE_WORDS.none}</p>`) +
    `<div class="rm-foot"><span id="rm-count">${REMOVE_WORDS.count(spots.length)}</span><button class="btn small" id="rm-clear"${spots.length ? "" : " disabled"}>${REMOVE_WORDS.clear}</button></div>` +
    `</div>`;
  const size = host.querySelector("#rm-size");
  if (size)
    size.oninput = () => {
      removeTool.size = Math.max(0.004, Math.min(0.12, parseFloat(size.value) / 100));
      host.querySelector("#rm-size-out").textContent = `${(removeTool.size * 100).toFixed(1)}%`;
      removeCursor();
    };
  host.querySelectorAll("[data-rm-pick]").forEach((b) => {
    b.onclick = () => {
      removeTool.sel = +b.dataset.rmPick;
      removeGuides();
      renderRemovePanel(host);
    };
  });
  host.querySelectorAll("[data-rm-del]").forEach((b) => (b.onclick = () => removeDelete(+b.dataset.rmDel)));
  const clear = host.querySelector("#rm-clear");
  if (clear) clear.onclick = () => removeClearAll();
  paintDownloadCards();
  removeCursor(); // the tab opened, or its download landed
  if (!renderRemovePanel.reading) {
    renderRemovePanel.reading = true;
    refreshDownloads().finally(() => (renderRemovePanel.reading = false));
  }
}

/// The palette's "Remove spots…": the Develop screen's Remove tab on the open photo. A view word, it sends no row.
function openRemoveTool() {
  if (!onScreen("develop") || !currentDevelopPath) return false;
  if (developTab !== "remove") setDevelopTab("remove");
  return true;
}

function removeTool() {}
removeTool.sel = -1;
removeTool.drag = null;
removeTool.size = REMOVE_SIZE_DEFAULT;
removeTool.from = "light";
removeTool.path = null;

removeTool.point = null;
removeTool.holds = false;
listen("viewport://pointer", (ev) => {
  const e = ev.payload;
  if (e.kind !== "cancel") removeTool.point = { x: e.x, y: e.y, w: e.w, h: e.h };
  if (removeActive() || removeTool.drag) onRemovePointer(e);
  removeCursor();
});
window.addEventListener("keydown", onRemoveKey, true);
