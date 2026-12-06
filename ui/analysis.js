// ------------------------------------------------------------------ Analysis
//
// Every number Storylight measures or derives about the open photo, grouped
// into sections: name | value (unit) | grade. The report comes from Rust
// (`photo_analysis`, crates/library/src/presenter.rs) already grouped and
// graded, and this draws it without knowing any section, so a new section or
// row is a Rust-only change.
//
// The photo is the one Develop has open: this reads `developContext` (open-photo.js)
// and steps through the same frames. The Develop viewport is not involved; the
// photo on the left is a plain image of the cached thumbnail.
//
// A row's value is a number with its unit, text, or a list of tags (the Tags
// section's rows), drawn as chips.
//
// A grade is on the 0 (worst) .. 4 (best) scale; a dash means nothing grades the
// value (or it could not be measured).
//
// The Tags card (a section the report marks `chips`) is one line of coloured chips, no columns. A chip with `boxes`
// (person, face, a class of object) toggles those boxes from the report's `overlay` (as fractions of the upright
// frame) over the photo; the chips that are on are remembered across photos (#677).

const ANALYSIS_COLLAPSED_KEY = "sl.analysis.collapsed";
const ANALYSIS_PHOTO_PX = 1024;
// loose: a timer or a request token: bookkeeping for one async job, not state
let analysisAsk = 0; // which photo a late answer belongs to
// (the pending ask of the latest photo while the stepping is fast, and when renderAnalysis was last called, are renderAnalysis.askTimer
// and renderAnalysis.lastCallAt: #179; no new top-level state)
const ANALYSIS_ASK_GAP_MS = 150; // asks closer together than this are coalesced to the last one
// (analysisPath, the photo the view is showing, and analysisOverlay, the shown report's boxes, are in the store: ui/state/page.js)
const ANALYSIS_CHIPS_KEY = "sl.analysis.chips";

/// The box sets switched on (`person`, `face`, `animal`, an object's class), as a Set: view.analysis.chips, remembered in browser storage
/// (read into the store once, here, when the file loads).
function analysisChipsOn() {
  return new Set(SL.getState().view.analysis.chips);
}
try {
  const saved = JSON.parse(localStorage.getItem(ANALYSIS_CHIPS_KEY) || "[]");
  if (Array.isArray(saved) && saved.length) SL.dispatch({ type: "analysis.chips.set", chips: saved });
} catch (_) {}

function setAnalysisChip(boxes, on) {
  const set = analysisChipsOn();
  if (on) set.add(boxes);
  else set.delete(boxes);
  SL.dispatch({ type: "analysis.chips.set", chips: [...set] });
  try { localStorage.setItem(ANALYSIS_CHIPS_KEY, JSON.stringify([...set])); } catch (_) {}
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
  const on = analysisChipsOn();
  const objects = ((o && o.objects) || []).filter((b) => on.has(b.class) || (b.animal && on.has("animal")));
  const persons = o && on.has("person") ? o.persons : [];
  const faces = o && on.has("face") ? o.faces : [];
  if (!o || !img || !(persons.length || faces.length || objects.length)) return;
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
  layer.innerHTML =
    persons.map((b) => box(b, "person")).join("") +
    faces.map((b) => box(b, "face")).join("") +
    objects.map((b) => box({ ...b, label: b.class, landmarks: [], tiled: false }, "object")).join("");
  host.appendChild(layer);
}

window.addEventListener("resize", () => {
  if (views.analysis && onScreen("analysis")) drawAnalysisBoxes();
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
  // A row has a grade cell only if its measure is graded at all; a graded one that could not be measured shows a dash
  // (#678). The view knows no section: it reads the row's flag.
  const grade = r.grade == null ? "&mdash;" : r.grade.toFixed(1);
  return (
    `<div class="an-row${r.graded ? "" : " an-row-plain"}" data-row="${esc(r.id)}"${r.note ? ` title="${esc(r.note)}"` : ""}>` +
    `<span class="an-name">${esc(r.name)}</span>` +
    `<span class="an-val">${value}${unit}</span>` +
    (r.graded ? `<span class="an-grade">${grade}</span>` : "") +
    `</div>`
  );
}

/// A block of rows (the report puts the graded ones first): a small "Grade" header over them when any is graded.
function analysisRowsHtml(rows) {
  return (rows.some((r) => r.graded) ? `<div class="an-gradehead"><span>Grade</span></div>` : "") + rows.map(analysisRowHtml).join("");
}

/// The collapsible subsections the user has opened this session (a subsection the report marks `collapsed` starts
/// shut, #679).
// (analysisSubsOpen is a Set over view.analysis.subsOpen: ui/state/page.js)

function analysisSubHtml(s) {
  const inner = analysisRowsHtml(s.rows) + (s.subsections || []).map(analysisSubHtml).join("");
  if (!s.collapsed) return `<div class="an-sub" data-sub="${esc(s.id)}">${esc(s.title)}</div>` + inner;
  return (
    `<div class="an-subbox${analysisSubsOpen.has(s.id) ? "" : " collapsed"}">` +
    `<div class="an-sub an-sub-toggle" data-sub="${esc(s.id)}" data-an-sub-toggle="${esc(s.id)}"><span>${esc(s.title)}</span><span class="chev">\u25be</span></div>` +
    `<div class="an-subbody">${inner}</div></div>`
  );
}

/// A chips-only section's body: the report's chips on one wrapping line, each coloured by its group, with its own
/// tooltip. A chip that has boxes is a button and reads as on while its boxes show; the rest are plain. A dash when
/// the frame has no tags at all.
function analysisChipsHtml(s) {
  const on = analysisChipsOn();
  const chips = s.rows.flatMap((r) => (Array.isArray(r.value) ? r.value : []));
  // Hand corrections (#691): a removed tag stays, faded and struck through, and a click restores it; every other tag has
  // a small cross on hover; a hand-added one carries a pencil. The "+" chip at the end adds a tag.
  const add = `<span class="an-addchip" data-tag-add role="button" tabindex="0" title="Add a tag" aria-label="Add a tag"></span>`;
  const dash = chips.length ? "" : `<span class="an-dash">&mdash;</span>`;
  return (
    `<div class="an-chips">` +
    dash +
    chips
      .map((c) => {
        if (c.edit === "remove") {
          return `<span class="an-chip an-chip-${esc(c.group)} an-chip-removed" title="${esc(c.tip)}" data-tag-restore="${esc(c.tag)}" role="button" tabindex="0">${esc(c.tag)}</span>`;
        }
        const btn = c.boxes ? ` an-chip-btn${on.has(c.boxes) ? " on" : ""}` : " an-chip-find";
        const hand = c.edit === "add" ? ` an-chip-hand` : "";
        const pencil = c.edit === "add" ? `<span class="an-chip-pencil" aria-hidden="true"></span>` : "";
        // #182: a chip without boxes searches for its tag when clicked; a chip with boxes keeps its click for the boxes and shows a
        // small search mark on hover instead.
        const find = c.boxes ? `<span class="an-chip-search" data-tag-find="${esc(c.tag)}" role="button" tabindex="0" aria-label="Find photos tagged ${esc(c.tag)}" title="Find photos tagged ${esc(c.tag)}"></span>` : "";
        const x = `<span class="an-chip-x" data-tag-remove="${esc(c.tag)}" role="button" aria-label="Remove ${esc(c.tag)}" title="Remove this tag"></span>`;
        return `<span class="an-chip an-chip-${esc(c.group)}${btn}${hand}" title="${esc(c.tip)}"${c.boxes ? ` data-boxes="${esc(c.boxes)}" role="button" tabindex="0"` : ` data-tag-find="${esc(c.tag)}" role="button" tabindex="0"`}>${pencil}${esc(c.tag)}${c.note ? `<span class="an-chip-note">${esc(c.note)}</span>` : ""}${find}${x}</span>`;
      })
      .join("") +
    add +
    `</div>`
  );
}

/// Correct this photo's tags (#691): one request, one undo step. The card repaints from `photo.tag.changed`.
function analysisTagSet(change) {
  if (!analysisPath) return;
  Bus.request("photo.tag.set", { paths: [analysisPath], ...change }).catch((e) => slog(`tag: ${e}`, "warn"));
}

/// The words the "+" chip suggests, asked for once.
// loose: a cache of backend answers, rebuilt when asked: not view or data
let analysisTagWords = null;
function analysisTagVocabulary() {
  if (!analysisTagWords) analysisTagWords = Bus.request("tag.vocabulary.list", {}).then((r) => r.words).catch(() => []);
  return analysisTagWords;
}

/// Turn the "+" chip into a text field with the known words to pick from; Enter adds, Escape cancels.
function analysisTagAddField(chip) {
  const input = document.createElement("input");
  input.className = "an-chip-input";
  input.placeholder = "tag";
  input.setAttribute("list", "an-tag-words");
  chip.replaceWith(input);
  input.focus();
  analysisTagVocabulary().then((words) => {
    let list = $("an-tag-words");
    if (!list) {
      list = document.createElement("datalist");
      list.id = "an-tag-words";
      document.body.appendChild(list);
    }
    list.innerHTML = (words || []).map((w) => `<option value="${esc(w)}"></option>`).join("");
  });
  let done = false;
  const finish = (commit) => {
    if (done) return;
    done = true;
    const word = input.value.trim();
    if (commit && word) analysisTagSet({ add: [word] });
    else input.replaceWith(chip);
  };
  input.onkeydown = (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      finish(true);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      finish(false);
    }
  };
  input.onblur = () => finish(false);
}

function analysisSectionHtml(s, collapsed) {
  if (s.chips) {
    return (
      `<section class="dev-section info-card${collapsed.has(s.id) ? " collapsed" : ""}" data-section="${esc(s.id)}">` +
      `<div class="dev-section-head" data-an-toggle="${esc(s.id)}"><span>${esc(s.title)}</span><span class="chev">▾</span></div>` +
      `<div class="dev-section-body">${analysisChipsHtml(s)}</div></section>`
    );
  }
  return (
    `<section class="dev-section info-card${collapsed.has(s.id) ? " collapsed" : ""}" data-section="${esc(s.id)}">` +
    `<div class="dev-section-head" data-an-toggle="${esc(s.id)}"><span>${esc(s.title)}</span><span class="chev">▾</span></div>` +
    `<div class="dev-section-body">` +
    analysisRowsHtml(s.rows) +
    s.subsections.map(analysisSubHtml).join("") +
    `</div></section>`
  );
}

function paintAnalysis(report) {
  const panel = $("analysis-panel");
  const collapsed = analysisCollapsedSet();
  analysisOverlay = report.overlay || null;
  panel.innerHTML =
    (report.status ? `<div class="an-status">${esc(report.status)}</div>` : "") +
    report.sections.map((s) => analysisSectionHtml(s, collapsed)).join("");
  // A chip with boxes toggles them on the photo; several at once.
  panel.querySelectorAll(".an-chip-btn").forEach((chip) => {
    const toggle = () => {
      const on = !chip.classList.contains("on");
      // every chip of that box set (animal and dog share boxes only by name, so this is one chip's own set)
      panel.querySelectorAll(`.an-chip-btn[data-boxes="${CSS.escape(chip.dataset.boxes)}"]`).forEach((c) => c.classList.toggle("on", on));
      setAnalysisChip(chip.dataset.boxes, on);
    };
    chip.onclick = toggle;
    chip.onkeydown = (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        toggle();
      }
    };
  });
  // Find photos with this tag: the command palette, opened with the tag typed in, so it is the palette's own tag search (current collection
  // first, "+N more" for the rest, Locked and Sensitive as everywhere).
  panel.querySelectorAll("[data-tag-find]").forEach((el) => {
    const find = (e) => {
      e.stopPropagation();
      paletteOpenWith(el.dataset.tagFind);
    };
    el.onclick = find;
    el.onkeydown = (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        find(e);
      }
    };
  });
  panel.querySelectorAll("[data-tag-remove]").forEach((x) => {
    x.onclick = (e) => {
      e.stopPropagation();
      analysisTagSet({ remove: [x.dataset.tagRemove] });
    };
  });
  panel.querySelectorAll("[data-tag-restore]").forEach((chip) => {
    const restore = () => analysisTagSet({ clear: [chip.dataset.tagRestore] });
    chip.onclick = restore;
    chip.onkeydown = (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        restore();
      }
    };
  });
  panel.querySelectorAll("[data-tag-add]").forEach((chip) => {
    chip.onclick = () => analysisTagAddField(chip);
    chip.onkeydown = (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        analysisTagAddField(chip);
      }
    };
  });
  drawAnalysisBoxes();
  panel.querySelectorAll("[data-an-sub-toggle]").forEach((head) => {
    head.onclick = () => {
      const open = !head.parentElement.classList.toggle("collapsed");
      if (open) analysisSubsOpen.add(head.dataset.anSubToggle);
      else analysisSubsOpen.delete(head.dataset.anSubToggle);
    };
  });
  panel.querySelectorAll("[data-an-toggle]").forEach((head) => {
    head.onclick = () => {
      const sec = head.parentElement;
      analysisSetCollapsed(head.dataset.anToggle, sec.classList.toggle("collapsed"));
    };
  });
}

/// While a frame is measured (#535): the cards' shapes without values. When the machine is what holds the measuring up, one plain
/// line says so ("Waiting: the computer is busy (processor at 95%)."), the same line everywhere something waits on the health gate
/// (the health tick carries it); with a healthy machine there is no line, only the skeleton.
function analysisSkeletonHtml() {
  return (
    `<div class="an-wait" id="an-wait" role="status"${analysisWaitLine() ? "" : " hidden"}>${esc(analysisWaitLine())}</div>` +
    `<div class="an-skel" id="an-skel"><div class="an-skel-card"></div><div class="an-skel-card"></div><div class="an-skel-card"></div></div>`
  );
}

function analysisWaitLine() {
  return typeof machineWaitLine === "function" ? machineWaitLine() : "";
}

/// The health tick changed: keep the line on a skeleton that is still showing right.
function refreshAnalysisWaitLine() {
  const el = $("an-wait");
  if (!el || !$("an-skel")) return; // the report is in, or nothing is being measured
  const line = analysisWaitLine();
  el.textContent = line;
  el.hidden = !line;
}

function analysisEmpty(message) {
  analysisPath = null;
  analysisOverlay = null;
  analysisAsk++;
  clearTimeout(renderAnalysis.askTimer); // a pending ask of a photo no longer open
  renderAnalysis.askTimer = null;
  $("analysis-photo").innerHTML = `<div class="empty">${esc(message)}</div>`;
  $("analysis-panel").innerHTML = "";
}

/// A tag correction (this card, `/tag`, Claude, an undo or a redo) repaints the card of the photo it is about.
if (window.Bus) {
  window.Bus.on("photo.tag.changed", (p) => {
    if (p && analysisPath && pathKey(p.path) === pathKey(analysisPath)) renderAnalysis();
  });
  /// The raw's own blown count arrives for a frame after its preview-based rows were drawn (#195): while that frame is on screen in the
  /// Analysis view, ask for the report again (the blown rows now read the raw). Off the Analysis screen nothing is asked: the view asks
  /// when it is shown.
  window.Bus.on("analysis/raw-blown", (p) => {
    if (p && analysisPath && SL.getState().view.screen === "analysis" && pathKey(p.path) === pathKey(analysisPath)) renderAnalysis();
  });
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
    $("analysis-panel").innerHTML = analysisSkeletonHtml();
  }
  const ask = ++analysisAsk;
  const run = () => {
    renderAnalysis.askTimer = null;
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
  };
  // Latest wins (#179): the first call after a pause asks at once; a call soon after the LAST CALL (an arrow held down: one step per key
  // repeat, ~30 ms) only arms a timer for the gap after it, so while the stepping goes on nothing is asked and when it stops one ask goes
  // out, for the photo it stopped on. The time is taken from every call, not from the last ask: measured from the ask, a held arrow still
  // asked every gap. Each ask is a decode the backend cannot take back.
  const now = performance.now();
  const gap = renderAnalysis.gapMs ?? ANALYSIS_ASK_GAP_MS;
  const sinceLastCall = now - (renderAnalysis.lastCallAt ?? -Infinity);
  renderAnalysis.lastCallAt = now;
  clearTimeout(renderAnalysis.askTimer);
  if (sinceLastCall >= gap) run();
  else renderAnalysis.askTimer = setTimeout(run, gap);
}

/// Step to the previous or next frame of the same stack Develop is in. Develop's
/// own photo is brought up to date when the user goes back to it
/// (`syncDevelopToContext`), so stepping here costs no GPU open.
function stepAnalysis(delta) {
  if (typeof developContext === "undefined" || !developContext) return;
  const next = developContext.index + delta;
  if (next < 0 || next >= developContext.frames.length) return;
  patchDevelopContext({ index: next });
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

window.addEventListener("keydown", (e) => {
  if (!onScreen("analysis")) return;
  if (e.target.matches("input, textarea")) return;
  // The keymap's prev and next (#258), not fixed keys.
  const act = e.key === "ArrowUp" || e.key === "ArrowDown" ? null : keyAction(e); // Up and Down stay as they were
  if (act === "prev") { e.preventDefault(); stepAnalysis(-1); }
  else if (act === "next") { e.preventDefault(); stepAnalysis(1); }
});
