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
    note: "Texture, Clarity and Dehaze need a blur pass — coming; sliders are here but inert.",
    rows: [
      { k: "texture", label: "Texture", tip: "fine detail — not yet active", min: -100, max: 100, def: 0, soon: true },
      { k: "clarity", label: "Clarity", tip: "midtone punch — not yet active", min: -100, max: 100, def: 0, soon: true },
      { k: "dehaze", label: "Dehaze", tip: "cut through haze — not yet active", min: -100, max: 100, def: 0, soon: true },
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

function buildDevelopPanel() {
  const host = $("develop-controls");
  if (!host) return;
  host.innerHTML = DEVELOP_SECTIONS.map((s, si) => {
    const rows = s.rows
      .map((r) => {
        const step = r.step || 1;
        const fmt = r.fmt || ((v) => `${v > 0 && r.min < 0 ? "+" : ""}${Math.round(v)}`);
        return `
          <div class="control ${r.soon ? "soon" : ""}" data-k="${r.k}" title="${esc(r.tip || r.label)}">
            <label>
              <span>${esc(r.label)}</span>
              <output data-out="${r.k}">${fmt(r.def)}</output>
            </label>
            <input type="range" data-slider="${r.k}"
                   min="${r.min}" max="${r.max}" step="${step}" value="${r.def}">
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
      const k = sl.dataset.slider;
      const v = parseFloat(sl.value);
      developState[k] = v;
      const row = DEVELOP_SECTIONS.flatMap((s) => s.rows).find((r) => r.k === k);
      const fmt = row.fmt || ((x) => `${x > 0 && row.min < 0 ? "+" : ""}${Math.round(x)}`);
      host.querySelector(`[data-out="${k}"]`).textContent = fmt(v);
      pushDevelop();
    });
    // Persist on release only — input fires per drag pixel, change once.
    sl.addEventListener("change", () => saveDevelop());
    // Double-click a slider to reset that one control.
    sl.addEventListener("dblclick", () => {
      const row = DEVELOP_SECTIONS.flatMap((s) => s.rows).find((r) => r.k === sl.dataset.slider);
      sl.value = row.def;
      sl.dispatchEvent(new Event("input"));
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
      sec.rows.forEach((r) => {
        developState[r.k] = r.def;
        const sl = host.querySelector(`[data-slider="${r.k}"]`);
        if (sl) sl.value = r.def;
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
  if (!saveTimer) return;
  clearTimeout(saveTimer);
  saveTimer = null;
  if (currentDevelopPath) {
    invoke("develop_save", { path: currentDevelopPath, edit: { ...developState } }).catch(() => {});
  }
}

/// Set sliders + readouts + state from a stored edit WITHOUT invoking
/// set_params — the backend already rendered with it in open_image.
function applyDevelop(edit) {
  DEVELOP_SECTIONS.forEach((s) =>
    s.rows.forEach((r) => {
      const v = edit && edit[r.k] != null ? edit[r.k] : r.def;
      developState[r.k] = v;
      const sl = document.querySelector(`[data-slider="${r.k}"]`);
      if (sl) sl.value = v;
      const out = document.querySelector(`[data-out="${r.k}"]`);
      if (out) {
        const fmt = r.fmt || ((x) => `${x > 0 && r.min < 0 ? "+" : ""}${Math.round(x)}`);
        out.textContent = fmt(v);
      }
    })
  );
}

/// Reset every control — used when a new image opens with no stored edit, so
/// edits do not bleed across photos.
function resetDevelop() {
  DEVELOP_SECTIONS.forEach((s) =>
    s.rows.forEach((r) => {
      developState[r.k] = r.def;
      const sl = document.querySelector(`[data-slider="${r.k}"]`);
      if (sl) sl.value = r.def;
      const out = document.querySelector(`[data-out="${r.k}"]`);
      if (out) {
        const fmt = r.fmt || ((x) => `${x > 0 && r.min < 0 ? "+" : ""}${Math.round(x)}`);
        out.textContent = fmt(r.def);
      }
    })
  );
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
}

buildDevelopPanel();
