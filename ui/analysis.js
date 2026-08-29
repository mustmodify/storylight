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
// A grade is on the 0 (worst) .. 4 (best) scale; a dash means nothing grades the
// value (or it could not be measured).

const ANALYSIS_COLLAPSED_KEY = "sl.analysis.collapsed";
const ANALYSIS_PHOTO_PX = 1024;
let analysisAsk = 0; // which photo a late answer belongs to
let analysisPath = null; // the photo the view is showing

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

function analysisRowHtml(r) {
  const num = typeof r.value === "number";
  const value = r.value == null ? "&mdash;" : esc(num ? String(r.value) : r.value);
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
    s.rows.map(analysisRowHtml).join("")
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
  panel.innerHTML =
    (report.status ? `<div class="an-status">${esc(report.status)}</div>` : "") +
    `<div class="an-head"><span>Measure</span><span>Value</span><span>Grade</span></div>` +
    report.sections.map((s) => analysisSectionHtml(s, collapsed)).join("");
  panel.querySelectorAll("[data-an-toggle]").forEach((head) => {
    head.onclick = () => {
      const sec = head.parentElement;
      analysisSetCollapsed(head.dataset.anToggle, sec.classList.toggle("collapsed"));
    };
  });
  // A sharpness measurement shows where the frame is sharp (ui/sharpness.js).
  panel.querySelectorAll('.an-row[data-row^="sharp"]').forEach((row) => {
    row.classList.add("an-clickable");
    row.title = (row.title ? `${row.title}\n` : "") + "Click to show where it is sharp (S)";
    row.onclick = () => toggleSharpness();
  });
}

function analysisEmpty(message) {
  analysisPath = null;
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
  setWindowTitle(fname, frames.length > 1 ? `${index + 1} of ${frames.length}` : "", collection && collection.name);
  if (path !== analysisPath) {
    analysisPath = path;
    $("analysis-photo").innerHTML = `<img alt="${esc(fname)}" data-path="${esc(path)}" src="${esc(thumbSrc(path, ANALYSIS_PHOTO_PX))}">`;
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
  invoke("record_recent_photo", { path: developContext.frames[next].path }).catch(() => {});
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
  syncDevelopToContext();
};

window.addEventListener("keydown", (e) => {
  if (!views.analysis.classList.contains("active")) return;
  if (e.target.matches("input, textarea")) return;
  if (e.key === "ArrowLeft") { e.preventDefault(); stepAnalysis(-1); }
  else if (e.key === "ArrowRight") { e.preventDefault(); stepAnalysis(1); }
});
