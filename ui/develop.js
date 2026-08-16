// Storylight Develop panel — the Basic sliders and friends.
// Loaded after main.js; owns the right-hand panel and the render pump.

/// Every develop control. `k` is the key sent to the backend; `min/max/def`
/// are UI units; `fmt` renders the readout. Labels favour plain language over
/// Lightroom's jargon (JW: "I never understood Detail"), with the Lightroom
/// name kept as a tooltip so muscle memory still finds it.
const DEVELOP_SECTIONS = [
  {
    title: "White balance",
    rows: [
      { k: "temp", label: "Warmth", tip: "Temp — blue ↔ yellow", min: -100, max: 100, def: 0 },
      { k: "tint", label: "Tint", tip: "green ↔ magenta", min: -100, max: 100, def: 0 },
    ],
  },
  {
    title: "Light",
    rows: [
      { k: "exposure", label: "Exposure", tip: "overall brightness, in stops", min: -5, max: 5, step: 0.01, def: 0, fmt: (v) => `${v > 0 ? "+" : ""}${v.toFixed(2)}` },
      { k: "contrast", label: "Contrast", min: -100, max: 100, def: 0 },
      { k: "highlights", label: "Highlights", tip: "the brightest areas", min: -100, max: 100, def: 0 },
      { k: "shadows", label: "Shadows", tip: "the darker areas", min: -100, max: 100, def: 0 },
      { k: "whites", label: "Whites", tip: "the white point", min: -100, max: 100, def: 0 },
      { k: "blacks", label: "Blacks", tip: "the black point", min: -100, max: 100, def: 0 },
    ],
  },
  {
    title: "Presence",
    rows: [
      { k: "texture", label: "Texture", tip: "fine detail, edge-level punch", min: -100, max: 100, def: 0 },
      { k: "clarity", label: "Clarity", tip: "midtone punch", min: -100, max: 100, def: 0 },
      { k: "dehaze", label: "Dehaze", tip: "cut through (or add) haze — one setting for the whole photo", min: -100, max: 100, def: 0 },
      { k: "encrisp", label: "Encrisp", tip: "adaptive dehaze — reads haze density patch by patch instead of applying one setting everywhere", min: -100, max: 100, def: 0 },
      { k: "vibrance", label: "Vibrance", tip: "boosts muted colours, spares skin", min: -100, max: 100, def: 0 },
      { k: "saturation", label: "Saturation", tip: "all colours equally", min: -100, max: 100, def: 0 },
    ],
  },
  {
    title: "Tone curve",
    collapsed: true,
    rows: [
      { k: "curve_highlights", label: "Highlights", min: -100, max: 100, def: 0 },
      { k: "curve_lights", label: "Lights", min: -100, max: 100, def: 0 },
      { k: "curve_darks", label: "Darks", min: -100, max: 100, def: 0 },
      { k: "curve_shadows", label: "Shadows", min: -100, max: 100, def: 0 },
    ],
  },
  {
    // "Effects" in Lightroom; a vignette is literally "a story about an
    // instant", and the corner-shading sense shares the root. JW's call.
    title: "Vignette & grain",
    collapsed: true,
    rows: [
      { k: "vignette_amount", label: "Shading", tip: "darken (−) or lighten (+) the corners", min: -100, max: 100, def: 0 },
      { k: "vignette_midpoint", label: "Spread", tip: "how far in the shading reaches", min: 0, max: 100, def: 50 },
      { k: "vignette_feather", label: "Softness", min: 0, max: 100, def: 50 },
      { k: "vignette_roundness", label: "Roundness", tip: "boxy ↔ circular", min: -100, max: 100, def: 0 },
      { k: "grain_amount", label: "Grain", min: 0, max: 100, def: 0 },
      { k: "grain_size", label: "Grain size", min: 0, max: 100, def: 25 },
    ],
  },
];

const developState = {};
DEVELOP_SECTIONS.forEach((s) => s.rows.forEach((r) => (developState[r.k] = r.def)));

// Slider curvature: the DOM <input type="range"> always holds a plain 0..1
// "position" t; posToValue/valueToPos convert to and from the slider's real
// UI-unit value. With gamma>1, position near `def` covers a small slice of
// the value range (fine control for subtle adjustments) and position near
// the ends covers a large slice (coarse -- exact precision out there is
// rarely needed). gamma=1 is the plain linear mapping, unchanged from before
// this existed. A row auto-curves when its default sits at an edge of its
// range (one-sided, e.g. Grain's 0) or at the centre of a symmetric range
// (e.g. Exposure's 0) -- the two shapes where "fine near the default" makes
// sense; anything else (Vignette Spread/Softness, Grain size -- defaults
// that aren't at an extreme) stays linear automatically. `curve: 1` on a row
// opts out explicitly.
const CURVE_GAMMA = 2.0;

function clamp01(x) {
  return Math.max(0, Math.min(1, x));
}

function sliderCurve(row) {
  if (row.curve != null) return row.curve;
  return row.def === row.min || (row.min === -row.max && row.def === 0) ? CURVE_GAMMA : 1;
}

function posToValue(row, t) {
  const gamma = sliderCurve(row);
  let raw;
  if (row.def === row.min || row.def === row.max) {
    const dir = row.def === row.min ? 1 : -1;
    raw = row.def + dir * Math.abs(row.max - row.min) * Math.pow(clamp01(t), gamma);
  } else {
    const s = t * 2 - 1; // -1..1, 0 at `def`
    const half = Math.max(row.def - row.min, row.max - row.def);
    raw = row.def + Math.sign(s) * half * Math.pow(Math.abs(s), gamma);
  }
  const step = row.step || 1;
  return Math.min(row.max, Math.max(row.min, Math.round(raw / step) * step));
}

function valueToPos(row, v) {
  const gamma = sliderCurve(row);
  if (row.def === row.min || row.def === row.max) {
    const dir = row.def === row.min ? 1 : -1;
    const span = Math.abs(row.max - row.min) || 1;
    return Math.pow(clamp01((dir * (v - row.def)) / span), 1 / gamma);
  }
  const half = Math.max(row.def - row.min, row.max - row.def) || 1;
  const s = Math.max(-1, Math.min(1, (v - row.def) / half));
  return (Math.sign(s) * Math.pow(Math.abs(s), 1 / gamma) + 1) / 2;
}

// The colour profile the open photo is rendered with, and what's available for
// its camera. Filled in by every open_image reply.
let currentProfile = null;
let availableProfiles = [];

/// Show which profile rendered this photo, and let the user pick another.
///
/// Sits above the sliders because it is not one: it changes the picture the
/// sliders act on, so a slider position means something different under a
/// different profile. Changing it re-decodes — the profile is applied in the
/// demosaic, and the Bayer data is dropped after load — which is why this is a
/// dropdown you commit to rather than something you scrub through.
function renderProfilePicker() {
  const host = $("profile-picker");
  if (!host) return;
  if (!availableProfiles.length) {
    host.innerHTML = "";
    return;
  }
  const opts = availableProfiles
    .map((n) => `<option value="${esc(n)}"${n === currentProfile ? " selected" : ""}>${esc(n)}</option>`)
    .join("");
  host.innerHTML = `
    <label for="profile-select">Colour profile</label>
    <select id="profile-select">${opts}</select>`;
  $("profile-select").onchange = (e) => setProfile(e.target.value);
}

async function setProfile(name) {
  if (!currentDevelopPath || name === currentProfile) return;
  const path = currentDevelopPath;
  const sel = $("profile-select");
  if (sel) sel.disabled = true;
  try {
    // Re-open with the chosen profile. The stored edit comes back with it and
    // is re-applied, so the sliders keep their positions across the change —
    // only the picture underneath them moves.
    const res = await invoke("open_image", { path, profile: name });
    if (path !== currentDevelopPath) return; // user moved on mid-decode
    noteProfile(res);
    if (res.edit) applyDevelop(res.edit);
    slog(`colour profile: ${name}`);
  } catch (e) {
    slog(`could not switch profile: ${e}`, "warn");
  } finally {
    const s2 = $("profile-select");
    if (s2) s2.disabled = false;
  }
}

/// Record what an open_image reply says about profiles, and redraw the picker.
function noteProfile(res) {
  currentProfile = res?.profile ?? null;
  availableProfiles = res?.profiles ?? [];
  renderProfilePicker();
}

function buildDevelopPanel() {
  const host = $("develop-controls");
  if (!host) return;
  renderProfilePicker();
  host.innerHTML = DEVELOP_SECTIONS.map((s, si) => {
    const rows = s.rows
      .map((r) => {
        const fmt = r.fmt || ((v) => `${v > 0 && r.min < 0 ? "+" : ""}${Math.round(v)}`);
        return `
          <div class="control ${r.soon ? "soon" : ""}" data-k="${r.k}" title="${esc(r.tip || r.label)}">
            <label>
              <span>${esc(r.label)}</span>
              <output data-out="${r.k}">${fmt(r.def)}</output>
            </label>
            <input type="range" data-slider="${r.k}"
                   min="0" max="1" step="0.0002" value="${valueToPos(r, r.def)}">
          </div>`;
      })
      .join("");
    return `
      <section class="dev-section ${s.collapsed ? "collapsed" : ""}" data-si="${si}">
        <div class="dev-section-head" data-toggle="${si}">
          <span>${esc(s.title)}</span>
          <button class="dev-reset" data-reset="${si}" title="Reset this section">reset</button>
          <span class="chev">▾</span>
        </div>
        <div class="dev-section-body">
          ${s.note ? `<div class="dev-note">${esc(s.note)}</div>` : ""}
          ${rows}
        </div>
      </section>`;
  }).join("");

  host.querySelectorAll("input[data-slider]").forEach((sl) => {
    sl.addEventListener("input", () => {
      // One undo entry per drag (or per arrow-key nudge), not per drag-pixel
      // tick: snapshot only on the first "input" since the last commit.
      if (dragUndoSnapshot === null) dragUndoSnapshot = { ...developState };
      const k = sl.dataset.slider;
      const row = DEVELOP_SECTIONS.flatMap((s) => s.rows).find((r) => r.k === k);
      const v = posToValue(row, parseFloat(sl.value));
      developState[k] = v;
      const fmt = row.fmt || ((x) => `${x > 0 && row.min < 0 ? "+" : ""}${Math.round(x)}`);
      host.querySelector(`[data-out="${k}"]`).textContent = fmt(v);
      pushDevelop();
    });
    // Persist on release only — input fires per drag pixel, change once.
    sl.addEventListener("change", () => {
      commitUndoSnapshot(dragUndoSnapshot);
      dragUndoSnapshot = null;
      saveDevelop();
    });
    // Double-click a slider to reset that one control.
    sl.addEventListener("dblclick", () => {
      const row = DEVELOP_SECTIONS.flatMap((s) => s.rows).find((r) => r.k === sl.dataset.slider);
      commitUndoSnapshot({ ...developState });
      developState[row.k] = row.def;
      sl.value = valueToPos(row, row.def);
      const out = host.querySelector(`[data-out="${row.k}"]`);
      const fmt = row.fmt || ((x) => `${x > 0 && row.min < 0 ? "+" : ""}${Math.round(x)}`);
      if (out) out.textContent = fmt(row.def);
      pushDevelop();
      saveDevelop();
    });
  });

  host.querySelectorAll("[data-toggle]").forEach((h) => {
    h.addEventListener("click", (e) => {
      if (e.target.matches("[data-reset]")) return;
      h.closest(".dev-section").classList.toggle("collapsed");
    });
  });
  host.querySelectorAll("[data-reset]").forEach((b) => {
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      const sec = DEVELOP_SECTIONS[Number(b.dataset.reset)];
      commitUndoSnapshot({ ...developState });
      sec.rows.forEach((r) => {
        developState[r.k] = r.def;
        const sl = host.querySelector(`[data-slider="${r.k}"]`);
        if (sl) sl.value = valueToPos(r, r.def);
        const out = host.querySelector(`[data-out="${r.k}"]`);
        const fmt = r.fmt || ((x) => `${x > 0 && r.min < 0 ? "+" : ""}${Math.round(x)}`);
        if (out) out.textContent = fmt(r.def);
      });
      pushDevelop();
      saveDevelop();
    });
  });
}

// ---- persistence -------------------------------------------------------
// Edits save per photo into the catalog: debounced ~400 ms after a slider
// release (never per drag pixel), flushed before switching photos.

let currentDevelopPath = null;
let saveTimer = null;

function saveDevelop() {
  if (!currentDevelopPath) return;
  clearTimeout(saveTimer);
  const path = currentDevelopPath;
  saveTimer = setTimeout(() => {
    saveTimer = null;
    invoke("develop_save", { path, edit: { ...developState } }).catch((e) =>
      slog(`develop_save failed: ${e}`, "warn")
    );
  }, 400);
}

/// Send any pending save NOW (with the state as it stands), then clear the
/// timer. Callers switch photos right after, so this must run before
/// resetDevelop/applyDevelop touch developState.
function flushDevelopSave() {
  // Drop any render queued for the photo we are leaving. Without this the
  // in-flight set_params for the OLD photo can land after open_image has
  // already drawn the new one, flashing the wrong image until the re-fire
  // corrects it (CODE-REVIEW-FINDINGS.md #16).
  devPending = false;
  if (!saveTimer) return;
  clearTimeout(saveTimer);
  saveTimer = null;
  if (currentDevelopPath) {
    invoke("develop_save", { path: currentDevelopPath, edit: { ...developState } }).catch(() => {});
  }
}

// A slider moved and the window closed inside the 400 ms debounce used to
// lose that adjustment: it was rendered but never saved. `pagehide` fires on
// window close in WebView2 where `unload` is unreliable, and the flush is
// synchronous-enough for a fire-and-forget invoke.
window.addEventListener("pagehide", flushDevelopSave);
window.addEventListener("beforeunload", flushDevelopSave);

/// Set sliders + readouts + state from a stored edit WITHOUT invoking
/// set_params — the backend already rendered with it in open_image.
function applyDevelop(edit) {
  DEVELOP_SECTIONS.forEach((s) =>
    s.rows.forEach((r) => {
      const v = edit && edit[r.k] != null ? edit[r.k] : r.def;
      developState[r.k] = v;
      const sl = document.querySelector(`[data-slider="${r.k}"]`);
      if (sl) sl.value = valueToPos(r, v);
      const out = document.querySelector(`[data-out="${r.k}"]`);
      if (out) {
        const fmt = r.fmt || ((x) => `${x > 0 && r.min < 0 ? "+" : ""}${Math.round(x)}`);
        out.textContent = fmt(v);
      }
    })
  );
}

// ---- undo/redo -----------------------------------------------------------
// Per photo, kept for the life of the app session — leave a photo and come
// back, and its undo/redo history is still there (developHistory, keyed by
// path). Not persisted across an app restart: that would mean storing a real
// edit *history* per photo rather than just the latest edit, which is a
// bigger backend change (the catalog's develop_edits table has one row per
// photo, by design — see docs/architecture/data.md).

const developHistory = new Map(); // path -> { undo: [...], redo: [...] }
let undoStack = [];
let redoStack = [];
let dragUndoSnapshot = null; // captured at drag-start, committed at drag-end
let historyPath = null; // which path undoStack/redoStack currently belong to

/// Called from resetDevelop, which runs after currentDevelopPath has already
/// been updated to the photo being opened — so this both banks the outgoing
/// photo's stacks under its (still current, about-to-change) historyPath and
/// loads the incoming photo's.
function switchDevelopHistory(newPath) {
  if (historyPath) developHistory.set(historyPath, { undo: undoStack, redo: redoStack });
  historyPath = newPath;
  const h = newPath && developHistory.get(newPath);
  undoStack = h ? h.undo : [];
  redoStack = h ? h.redo : [];
  dragUndoSnapshot = null;
}

function commitUndoSnapshot(before) {
  if (!before) return;
  undoStack.push(before);
  if (undoStack.length > 100) undoStack.shift();
  redoStack = []; // a new change invalidates the redo branch
}

function undoDevelop() {
  if (!undoStack.length) return;
  const prev = undoStack.pop();
  redoStack.push({ ...developState });
  applyDevelop(prev);
  pushDevelop();
  saveDevelop();
}

function redoDevelop() {
  if (!redoStack.length) return;
  const next = redoStack.pop();
  undoStack.push({ ...developState });
  applyDevelop(next);
  pushDevelop();
  saveDevelop();
}

// Ctrl+Z / Ctrl+Shift+Z (or Ctrl+Y). Deliberately not gated on
// "e.target.matches('input, textarea')" the way other Develop shortcuts are —
// a slider (an <input>) typically HAS focus right after you drag it, and
// that's exactly when undo is most likely to be reached for.
window.addEventListener("keydown", (e) => {
  if (!views.develop.classList.contains("active")) return;
  if (!(e.ctrlKey || e.metaKey)) return;
  const isTextEntry = e.target.tagName === "TEXTAREA" || (e.target.tagName === "INPUT" && e.target.type !== "range");
  if (isTextEntry) return;
  const k = e.key.toLowerCase();
  if (k === "z" && e.shiftKey) { e.preventDefault(); redoDevelop(); }
  else if (k === "z") { e.preventDefault(); undoDevelop(); }
  else if (k === "y") { e.preventDefault(); redoDevelop(); }
});

/// Reset every control — used when a new image opens with no stored edit, so
/// edits do not bleed across photos.
/// Back to defaults for the current photo. `applyDevelop(null)` already means
/// "every slider at its default" — this was a second copy of that loop
/// (CODE-REVIEW-FINDINGS.md #34), which is one more place a newly added slider
/// could be forgotten.
function resetDevelop() {
  switchDevelopHistory(currentDevelopPath);
  applyDevelop(null);
}

let devRendering = false;
let devPending = false;
async function pushDevelop() {
  if (devRendering) {
    devPending = true;
    return;
  }
  devRendering = true;
  try {
    const t0 = performance.now();
    const res = await invoke("set_params", { edit: developState });
    statsEl.textContent = `Render: ${res.latency_ms.toFixed(1)} ms core\nRound-trip: ${(
      performance.now() - t0
    ).toFixed(1)} ms`;
  } catch (e) {
    if (!String(e).includes("viewport not ready")) statsEl.textContent = `Render failed: ${e}`;
  } finally {
    devRendering = false;
    if (devPending) {
      devPending = false;
      pushDevelop();
    }
  }
  scheduleHistogram();
}

// ---- histogram ----------------------------------------------------------
// A GPU compute readback (crates/pipeline's histogram()), so it's throttled
// separately from set_params: refreshed once a slider drag settles, not on
// every drag-tick render.

let histogramTimer = null;
function scheduleHistogram() {
  clearTimeout(histogramTimer);
  histogramTimer = setTimeout(refreshHistogram, 150);
}

async function refreshHistogram() {
  const canvas = $("histogram");
  if (!canvas || !currentDevelopPath) return;
  let h;
  try {
    h = await invoke("histogram");
  } catch {
    return; // viewport not ready yet — next call will catch up
  }
  drawHistogram(canvas, h);
}

function drawHistogram(canvas, h) {
  const ctx = canvas.getContext("2d");
  const w = canvas.width;
  const ht = canvas.height;
  ctx.clearRect(0, 0, w, ht);
  const peak = Math.max(1, ...h.r, ...h.g, ...h.b);
  // Log scale: a single saturated spike (e.g. pure-white sky) would otherwise
  // flatten every other bucket to invisible.
  const barH = (v) => (Math.log1p(v) / Math.log1p(peak)) * ht;
  const barW = w / 256;

  const fillChannel = (buckets, color) => {
    ctx.beginPath();
    ctx.moveTo(0, ht);
    for (let i = 0; i < 256; i++) ctx.lineTo(i * barW, ht - barH(buckets[i]));
    ctx.lineTo(w, ht);
    ctx.closePath();
    ctx.fillStyle = color;
    ctx.fill();
  };
  // Additive blending: channel overlap reads as the mixed colour (yellow,
  // cyan, magenta, white), the familiar look from other photo apps.
  ctx.globalCompositeOperation = "lighter";
  fillChannel(h.r, "rgba(255,90,90,0.7)");
  fillChannel(h.g, "rgba(90,255,130,0.7)");
  fillChannel(h.b, "rgba(90,150,255,0.7)");
  ctx.globalCompositeOperation = "source-over";
}

buildDevelopPanel();
