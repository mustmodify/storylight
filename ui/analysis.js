// ------------------------------------------------------------------ Analysis
//
// Every number Storylight measures or derives about the open photo, grouped
// into sections: name | value (unit) | grade. The report comes from Rust
// (`photo_analysis`, crates/library/src/presenter.rs) already grouped and
// graded, and this draws it without knowing any section, so a new section or
// row is a Rust-only change.
//
// The photo is the one Develop has open: this reads `developContext` (library.js)
// and steps through the same frames. The Develop viewport is not involved; the
// photo on the left is a plain image of the cached thumbnail.
//
// A row's value is a number with its unit, text, or a list of tags (the Tags
// section's rows), drawn as chips.
//
// A grade is on the 0 (worst) .. 4 (best) scale; a dash means nothing grades the
// value (or it could not be measured).
//
// "Show people and faces" draws the report's `overlay` (the detected boxes and
// face landmarks, as fractions of the upright frame) over the photo. The tick
// box appears only when something was detected, and is remembered.

const ANALYSIS_COLLAPSED_KEY = "sl.analysis.collapsed";
const ANALYSIS_PHOTO_PX = 1024;
let analysisAsk = 0; // which photo a late answer belongs to
let analysisPath = null; // the photo the view is showing
const ANALYSIS_BOXES_KEY = "sl.analysis.boxes";
let analysisOverlay = null; // the shown report's detected boxes, or null

function analysisBoxesOn() {
  try { return localStorage.getItem(ANALYSIS_BOXES_KEY) === "1"; } catch (_) { return false; }
}

function setAnalysisBoxes(on) {
  try { localStorage.setItem(ANALYSIS_BOXES_KEY, on ? "1" : "0"); } catch (_) {}
  drawAnalysisBoxes();
}

/// Draw (or remove) the people and face boxes over the photo. The layer sits
/// exactly over the <img>'s box, so percentages of it are fractions of the
/// photo; it is redrawn when the image loads and when the window resizes.
function drawAnalysisBoxes() {
  const host = $("analysis-photo");
  const old = host.querySelector(".an-boxes");
  if (old) old.remove();
  const o = analysisOverlay;
  const img = host.querySelector("img");
  if (!o || !img || !analysisBoxesOn() || !(o.persons.length || o.faces.length)) return;
  const layer = document.createElement("div");
  layer.className = "an-boxes";
  layer.style.left = `${img.offsetLeft}px`;
  layer.style.top = `${img.offsetTop}px`;
  layer.style.width = `${img.offsetWidth}px`;
  layer.style.height = `${img.offsetHeight}px`;
  const pc = (v) => `${(v * 100).toFixed(2)}%`;
  const box = (b, kind) =>
    `<div class="an-box an-box-${kind}${b.tiled ? " an-box-tiled" : ""}" data-box="${esc(b.label)}" ` +
    `style="left:${pc(b.x1)};top:${pc(b.y1)};width:${pc(b.x2 - b.x1)};height:${pc(b.y2 - b.y1)}">` +
    `<span>${esc(b.label)} ${b.score.toFixed(2)}</span></div>` +
    b.landmarks.map(([x, y]) => `<i class="an-mark" style="left:${pc(x)};top:${pc(y)}"></i>`).join("");
  layer.innerHTML = o.persons.map((b) => box(b, "person")).join("") + o.faces.map((b) => box(b, "face")).join("");
  host.appendChild(layer);
}

window.addEventListener("resize", () => {
  if (views.analysis && views.analysis.classList.contains("active")) drawAnalysisBoxes();
});

function analysisCollapsedSet() {
  try {
    const saved = JSON.parse(localStorage.getItem(ANALYSIS_COLLAPSED_KEY) || "[]");
    return new Set(Array.isArray(saved) ? saved : []);
  } catch (_) {
    return new Set();
  }
}

function analysisSetCollapsed(id, collapsed) {
  const set = analysisCollapsedSet();
  if (collapsed) set.add(id);
  else set.delete(id);
  try { localStorage.setItem(ANALYSIS_COLLAPSED_KEY, JSON.stringify([...set])); } catch (_) {}
}

/// The frame Develop has open, or null.
function analysisFrame() {
  if (typeof developContext === "undefined" || !developContext) return null;
  return developContext.frames[developContext.index] || null;
}

/// A value is a number (with its unit), text, or a list of tags (each a chip).
function analysisRowHtml(r) {
  const num = typeof r.value === "number";
  const value =
    r.value == null ? "&mdash;"
    : Array.isArray(r.value) ? r.value.map((t) => `<span class="an-chip">${esc(t)}</span>`).join("")
    : esc(num ? String(r.value) : r.value);
  const unit = num && r.unit ? ` <span class="an-unit">${esc(r.unit)}</span>` : "";
  const grade = r.grade == null ? "&mdash;" : r.grade.toFixed(1);
  return (
    `<div class="an-row" data-row="${esc(r.id)}"${r.note ? ` title="${esc(r.note)}"` : ""}>` +
    `<span class="an-name">${esc(r.name)}</span>` +
    `<span class="an-val">${value}${unit}</span>` +
    `<span class="an-grade">${grade}</span></div>`
  );
}

function analysisSubHtml(s) {
  return (
    `<div class="an-sub" data-sub="${esc(s.id)}">${esc(s.title)}</div>` +
    s.rows.map(analysisRowHtml).join("") +
    (s.subsections || []).map(analysisSubHtml).join("")
  );
}

function analysisSectionHtml(s, collapsed) {
  return (
    `<section class="dev-section info-card${collapsed.has(s.id) ? " collapsed" : ""}" data-section="${esc(s.id)}">` +
    `<div class="dev-section-head" data-an-toggle="${esc(s.id)}"><span>${esc(s.title)}</span><span class="chev">▾</span></div>` +
    `<div class="dev-section-body">` +
    s.rows.map(analysisRowHtml).join("") +
    s.subsections.map(analysisSubHtml).join("") +
    `</div></section>`
  );
}

function paintAnalysis(report) {
  const panel = $("analysis-panel");
  const collapsed = analysisCollapsedSet();
  analysisOverlay = report.overlay || null;
  const boxes = analysisOverlay && (analysisOverlay.persons.length || analysisOverlay.faces.length);
  panel.innerHTML =
    (report.status ? `<div class="an-status">${esc(report.status)}</div>` : "") +
    (boxes
      ? `<label class="an-tools"><input type="checkbox" id="analysis-boxes"${analysisBoxesOn() ? " checked" : ""}> Show people and faces</label>`
      : "") +
    `<div class="an-head"><span>Measure</span><span>Value</span><span>Grade</span></div>` +
    report.sections.map((s) => analysisSectionHtml(s, collapsed)).join("");
  const tick = $("analysis-boxes");
  if (tick) tick.onchange = () => setAnalysisBoxes(tick.checked);
  drawAnalysisBoxes();
  panel.querySelectorAll("[data-an-toggle]").forEach((head) => {
    head.onclick = () => {
      const sec = head.parentElement;
      analysisSetCollapsed(head.dataset.anToggle, sec.classList.toggle("collapsed"));
    };
  });
}

function analysisEmpty(message) {
  analysisPath = null;
  analysisOverlay = null;
  analysisAsk++;
  $("analysis-photo").innerHTML = `<div class="empty">${esc(message)}</div>`;
  $("analysis-panel").innerHTML = "";
}

/// Draw the view for the open photo. Called whenever the view is shown and
/// after each step. The report is asked for off the window thread (an async
/// command), and a late answer for a photo the user has stepped past is dropped.
function renderAnalysis() {
  const frame = analysisFrame();
  if (!frame || !frame.path) {
    analysisEmpty("Open a photo from the Library to see its analysis.");
    return;
  }
  const path = frame.path;
  const { collection, frames, index } = developContext;
  const fname = path.split(/[\\/]/).pop() || "";
  setWindowTitle(collection && collection.name, frames.length > 1 ? `${fname} (${index + 1} of ${frames.length})` : fname);
  if (path !== analysisPath) {
    analysisPath = path;
    analysisOverlay = null;
    $("analysis-photo").innerHTML = `<img alt="${esc(fname)}" src="${esc(thumbSrc(path, ANALYSIS_PHOTO_PX))}">`;
    $("analysis-photo").querySelector("img").onload = drawAnalysisBoxes;
    $("analysis-panel").innerHTML = `<div class="dev-note">Measuring&hellip;</div>`;
  }
  const ask = ++analysisAsk;
  invoke("photo_analysis", { path })
    .then((report) => {
      if (ask !== analysisAsk) return; // stepped on while this was measuring
      paintAnalysis(report);
    })
    .catch((e) => {
      if (ask !== analysisAsk) return;
      slog(`analysis failed for ${fname}: ${e}`, "error");
      $("analysis-panel").innerHTML = `<div class="an-status">Couldn't analyse this photo: ${esc(String(e))}</div>`;
    });
}

/// Step to the previous or next frame of the same pile Develop is in. Develop's
/// own photo is brought up to date when the user goes back to it
/// (`syncDevelopToContext`), so stepping here costs no GPU open.
function stepAnalysis(delta) {
  if (typeof developContext === "undefined" || !developContext) return;
  const next = developContext.index + delta;
  if (next < 0 || next >= developContext.frames.length) return;
  developContext.index = next;
  Bus.send("recent.photo.add", { path: developContext.frames[next].path });
  renderAnalysis();
}

/// After stepping in Analysis, Develop still holds the photo it had. Open the
/// one the context now points at when the user goes back.
function syncDevelopToContext() {
  const frame = analysisFrame();
  if (!frame || frame.path === currentDevelopPath) return;
  renderDevelopNav();
  loadDevelopPhoto(frame.path);
}

tabs.develop.onclick = () => {
  showView("develop");
  syncDevelopToContext(); // a different photo opens itself (and clears the debt below)
  if (viewportReopenOwed && currentDevelopPath) reopenForRebuiltViewport();
};

window.addEventListener("keydown", (e) => {
  if (!views.analysis.classList.contains("active")) return;
  if (e.target.matches("input, textarea")) return;
  if (e.key === "ArrowLeft") { e.preventDefault(); stepAnalysis(-1); }
  else if (e.key === "ArrowRight") { e.preventDefault(); stepAnalysis(1); }
});
