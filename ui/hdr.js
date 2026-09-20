// The HDR merge screen, shell only (docs/design/hdr-merge.md section 4, hdr-merge-plan.md
// WP4 step 4a). "Merge HDR..." beside a bracket's badge in the open stack opens it: the
// bracket's mergeable raws in a column on the left (named by their EV offset from the Base),
// the picture beside them, and the sidebar on the right with three tabs. Nothing is
// computed here: the previews are the thumbnails the library already has, and the one
// Merge HDR button does nothing until step 4b (the merge task) gives it work.
//
// 4b: the Merge HDR button asks for `hdr.merge.run`, which answers at once with a task id; the
// screen follows `task/progress` and `task/done` (or `task/error`, whose detail is "cancelled" when
// the user stopped it) for that id on the bus, and Cancel sends `task.cancel`. The result is a
// float DNG next to the sources, and the stack takes it as a new member (the `stack.*` facts repaint
// the stack as for any stack edit); this screen shows its preview.
//
// The screen is exactly the window (no page scroll); every region sizes by the box it sits
// in, not by the picture's width (the `.fit` boxes), so a picture stays registered with
// whatever is drawn over it later (the mosaic of 4c) when it is letterboxed.

// The words JW sees, in one place.
const HDR_WORDS = {
  open: "Merge HDR…",
  openTitle: "Merge this bracket into one HDR picture",
  back: "← Back to the stack",
  backTitle: "Back to the stack (Esc)",
  tabs: [
    { id: "auto", name: "Automatic", hint: "The merge as the app makes it" },
    { id: "elig", name: "Eligibility", hint: "Which exposures each region may use" },
    { id: "contrib", name: "Contribution", hint: "How much each exposure counts" },
  ],
  later: "Available once the merge has been made",
  sources: "Exposures",
  base: "Base",
  baseTitle: "The reference frame: the mid exposure, the one the others are lined up to",
  merge: "Merge HDR",
  mergeNote: "Nothing is computed until you press Merge HDR.",
  mergeTitle: "Merge these exposures into one picture, saved next to them",
  working: "Merging\u2026",
  step: (done, total) => `step ${done} of ${total}`,
  cancel: "Cancel",
  cancelTitle: "Stop the merge; nothing is saved",
  cancelled: "Cancelled. Nothing was saved.",
  failed: (why) => `The merge failed: ${why}`,
  merged: (name) => `Merged: ${name} is in the stack next to its exposures.`,
  result: "Merged",
  resultTitle: "The merged picture, as saved",
  views: [
    { id: "photo", name: "Photo", hint: "The merged picture" },
    { id: "problems", name: "Problems", hint: "Where the merge could not do its job, tinted on the picture" },
    { id: "compare", name: "Compare", hint: "The merge beside the camera's own HDR JPG" },
  ],
  noCamera: "This bracket has no camera JPG to compare with",
  cameraJpg: "Camera's HDR JPG (tone-mapped reference, not an input)",
  mergedCaption: "Merged",
  problemRows: [
    { key: "clipped", color: "#ff2828", text: "Too bright in every frame" },
    { key: "crushed", color: "#3264ff", text: "Too dark in every frame" },
    { key: "moved", color: "#ff961e", text: "Something moved: the Base was kept" },
    { key: "other", color: "#ffe63c", text: "No frame was usable" },
  ],
  problemsNone: "Nothing marked: every part of the picture had a frame to take it from.",
  undoTitle: "Undo the HDR merge?",
  undoSure: "Are you sure? This can't be undone.",
  undoDeletes: (name) => `This deletes ${name} for good (it does not go to the Recycle Bin).`,
  undoDeletesIt: "This deletes the merged file for good (it does not go to the Recycle Bin).",
  undoDont: "Don't show this again",
  undoOk: "Undo and delete",
  undoCancel: "Keep it",
  automaticHelp: "The merge makes one picture from these exposures: it lines them up, leaves out the parts of each that are too dark, too bright or moving, and blends the rest.",
  noEv: "exposure unknown",
  noBracket: "This bracket is not in the open stack.",
  title: (n) => `HDR merge: ${n}`,
};

/// The work area is narrower than this (px) and the exposures go in a row above the picture
/// instead of a column beside it. The switch has hysteresis (below) so a window dragged
/// across the breakpoint does not flicker between the two.
const HDR_TOP_BELOW = 1000;
const HDR_HYSTERESIS = 0.1;

/// `"left"` or `"top"` for a work area `width` px wide that is now `current`: top below
/// 90% of the breakpoint, left above 110% of it, and whatever it was in between.
function hdrLayoutFor(width, current) {
  if (width < HDR_TOP_BELOW * (1 - HDR_HYSTERESIS)) return "top";
  if (width > HDR_TOP_BELOW * (1 + HDR_HYSTERESIS)) return "left";
  return current === "top" ? "top" : "left";
}

/// "-2 EV", "0", "+1.5 EV": the exposure offset of a source from the Base, in stops, with a
/// real minus sign. A dark frame is negative (it holds the highlights).
function hdrOffsetLabel(offset) {
  if (offset == null || !Number.isFinite(offset)) return HDR_WORDS.noEv;
  const r = Math.round(offset * 10) / 10;
  if (r === 0) return "0";
  const mag = Number.isInteger(r) ? String(Math.abs(r)) : Math.abs(r).toFixed(1);
  return `${r < 0 ? "−" : "+"}${mag} EV`;
}

/// The mergeable raws of one bracket, darkest first, each with its offset from the Base.
/// `frames` are the open stack's frames (path, filename); `bracketFor(frame)` is the
/// bracket tag the library holds for it ({ id, role, ev }). A finished picture (the
/// camera's JPG) and a file Storylight cannot read are not sources.
function hdrSources(frames, bracketFor, bracketId) {
  const mine = [];
  for (const f of frames) {
    const b = bracketFor(f);
    if (!b || b.id !== bracketId) continue;
    if (b.role !== "base" && b.role !== "wing") continue;
    mine.push({ path: f.path, filename: f.filename, base: b.role === "base", ev: typeof b.ev === "number" ? b.ev : null });
  }
  const baseEv = (mine.find((s) => s.base) || {}).ev;
  for (const s of mine) s.offset = s.ev != null && baseEv != null ? baseEv - s.ev : null; // a darker frame has the higher ev
  mine.sort((a, b) => (a.offset == null || b.offset == null ? 0 : a.offset - b.offset) || a.filename.localeCompare(b.filename));
  return mine;
}

const hdrState = {
  bracketId: null, sources: [], shown: null, tab: "auto", layout: "left", watching: false,
  // The merge: idle, running (a task id and its last progress), done (the file) or failed.
  merge: { status: "idle", task: null, by: null, done: 0, total: 0, message: "", result: null, problems: null },
  // Which picture the main area shows once there is a merge: photo, problems or compare.
  view: "photo",
  // The camera's own HDR JPG of the bracket, if it has one (a finished picture: role "result").
  camera: null,
};

const hdrNewMerge = () => ({ status: "idle", task: null, by: null, done: 0, total: 0, message: "", result: null, problems: null });

function hdrEl() {
  return $("hdr");
}

function hdrSourceHtml(s) {
  const label = hdrOffsetLabel(s.offset);
  return `<button type="button" class="hdr-source${s.path === hdrState.shown ? " shown" : ""}${s.base ? " base" : ""}" data-path="${esc(s.path)}"
            title="${esc(s.filename)}${s.base ? ` — ${esc(HDR_WORDS.baseTitle)}` : ""}">
      <span class="hdr-source-head"><b class="hdr-ev">${esc(label)}</b><span class="hdr-name">${esc(s.filename)}</span>${s.base ? `<i class="hdr-base-tag">${esc(HDR_WORDS.base)}</i>` : ""}</span>
      <span class="fit"><img alt="${esc(s.filename)}" draggable="false" src="${esc(thumbSrc(s.path, 420))}"></span>
    </button>`;
}

/// Each picture is sized by its box (`.fit`) from its own aspect, once it knows it.
function hdrFitImages(root) {
  for (const img of root.querySelectorAll(".fit img")) {
    const set = () => {
      if (img.naturalWidth && img.naturalHeight) img.style.setProperty("--ar", String(img.naturalWidth / img.naturalHeight));
    };
    if (img.complete) set();
    else img.addEventListener("load", set, { once: true });
  }
}

/// The merged picture's own card at the top of the column, once there is one.
function hdrFileName(path) {
  return String(path).split(/[\\/]/).pop();
}

function hdrResultHtml(path) {
  const name = hdrFileName(path);
  return `<button type="button" class="hdr-source result${path === hdrState.shown ? " shown" : ""}" data-path="${esc(path)}" title="${esc(HDR_WORDS.resultTitle)}">
      <span class="hdr-source-head"><b class="hdr-ev">${esc(HDR_WORDS.result)}</b><span class="hdr-name">${esc(name)}</span></span>
      <span class="fit"><img alt="${esc(name)}" draggable="false" src="${esc(thumbSrc(path, 420))}"></span>
    </button>`;
}

function hdrRenderSources() {
  const host = $("hdr-sources");
  const m = hdrState.merge;
  host.innerHTML = (m.result ? hdrResultHtml(m.result) : "") + hdrState.sources.map(hdrSourceHtml).join("");
  hdrFitImages(host);
  host.querySelectorAll(".hdr-source").forEach((b) => {
    b.onclick = () => {
      hdrState.shown = b.dataset.path;
      hdrRenderSources();
      hdrRenderMain();
    };
  });
}

function hdrRenderMain() {
  const s = hdrState.sources.find((x) => x.path === hdrState.shown);
  const host = $("hdr-main");
  const m = hdrState.merge;
  const merged = m.status === "done" && m.result;
  host.classList.toggle("compare", !!merged && hdrState.view === "compare" && !!hdrState.camera);
  if (merged && hdrState.view === "problems" && m.problems && m.problems.image) {
    host.innerHTML = `<img alt="Problems" draggable="false" src="${esc(thumbSrc(m.problems.image, 1024))}">`;
  } else if (merged && hdrState.view === "compare" && hdrState.camera) {
    const cam = hdrState.camera;
    host.innerHTML = `<figure class="hdr-cmp"><span class="fit"><img alt="${esc(hdrFileName(m.result))}" draggable="false" src="${esc(thumbSrc(m.result, 1024))}"></span><figcaption>${esc(HDR_WORDS.mergedCaption)}</figcaption></figure>
      <figure class="hdr-cmp"><span class="fit"><img alt="${esc(cam.filename)}" draggable="false" src="${esc(thumbSrc(cam.path, 1024))}"></span><figcaption>${esc(HDR_WORDS.cameraJpg)}</figcaption></figure>`;
  } else {
    const shown = s ? { path: s.path, name: s.filename } : hdrState.shown && hdrState.shown === m.result ? { path: hdrState.shown, name: hdrFileName(hdrState.shown) } : null;
    host.innerHTML = shown ? `<img alt="${esc(shown.name)}" draggable="false" src="${esc(thumbSrc(shown.path, 1024))}">` : "";
  }
  hdrFitImages(host);
}

/// "Photo | Problems | Compare" and, in the Problems view, what the colours mean and how much each covers.
function hdrViewsHtml() {
  const m = hdrState.merge;
  if (m.status !== "done") return "";
  const buttons = HDR_WORDS.views
    .map((v) => {
      const off = v.id === "compare" && !hdrState.camera;
      return `<button type="button" class="hdr-view${v.id === hdrState.view ? " active" : ""}" data-view="${v.id}"${off ? ` disabled title="${esc(HDR_WORDS.noCamera)}"` : ` title="${esc(v.hint)}"`}>${esc(v.name)}</button>`;
    })
    .join("");
  let legend = "";
  if (hdrState.view === "problems") {
    const p = m.problems;
    const rows = p ? HDR_WORDS.problemRows.filter((r) => (p[r.key] || 0) > 0) : [];
    legend = rows.length
      ? `<ul class="hdr-legend">${rows.map((r) => `<li><i style="background:${r.color}"></i>${esc(r.text)} <b>${esc(hdrPercent(p[r.key]))}</b></li>`).join("")}</ul>`
      : `<p>${esc(HDR_WORDS.problemsNone)}</p>`;
  }
  return `<div class="hdr-views" role="tablist">${buttons}</div>${legend}`;
}

/// A share of the picture as a percentage, with two significant figures at least ("0.39%", "12%").
function hdrPercent(share) {
  const v = share * 100;
  return `${v >= 10 ? v.toFixed(0) : v >= 1 ? v.toFixed(1) : v.toFixed(2)}%`;
}

function hdrRenderSide() {
  const t = HDR_WORDS.tabs.find((x) => x.id === hdrState.tab) || HDR_WORDS.tabs[0];
  $("hdr-tabs").innerHTML = HDR_WORDS.tabs
    .map((x) => {
      const later = x.id !== "auto";
      return `<button type="button" role="tab" class="hdr-tab${x.id === t.id ? " active" : ""}" data-tab="${x.id}" aria-selected="${x.id === t.id}"
                ${later ? ` disabled title="${esc(HDR_WORDS.later)}"` : ` title="${esc(x.hint)}"`}>${esc(x.name)}</button>`;
    })
    .join("");
  $("hdr-tabs").querySelectorAll(".hdr-tab").forEach((b) => {
    b.onclick = () => {
      hdrState.tab = b.dataset.tab;
      hdrRenderSide();
    };
  });
  const m = hdrState.merge;
  let body = `<p>${esc(HDR_WORDS.automaticHelp)}</p>`;
  if (m.status === "running") {
    const total = Math.max(m.total, 1);
    body += `<p class="hdr-status"><b>${esc(HDR_WORDS.working)}</b> ${esc(HDR_WORDS.step(Math.min(m.done, total), total))}</p>
             <progress max="${total}" value="${Math.min(m.done, total)}"></progress>
             <button type="button" id="hdr-cancel" class="btn" title="${esc(HDR_WORDS.cancelTitle)}">${esc(HDR_WORDS.cancel)}</button>`;
  } else if (m.status === "done") {
    body += `<p class="hdr-status done">${esc(HDR_WORDS.merged(hdrFileName(m.result)))}</p>`;
  } else if (m.message) {
    body += `<p class="hdr-status${m.status === "failed" ? " failed" : ""}">${esc(m.message)}</p>`;
  }
  $("hdr-panel").innerHTML = `<h3>${esc(t.name)}</h3>${body}${hdrViewsHtml()}`;
  $("hdr-panel").querySelectorAll(".hdr-view").forEach((b) => {
    b.onclick = () => {
      hdrState.view = b.dataset.view;
      hdrRenderSide();
      hdrRenderMain();
    };
  });
  const cancel = $("hdr-cancel");
  if (cancel) cancel.onclick = () => hdrCancelMerge();
  const go = $("hdr-merge");
  go.disabled = m.status === "running" || m.status === "done";
  go.title = HDR_WORDS.mergeTitle;
  $("hdr-merge-note").textContent = m.status === "idle" && !m.message ? HDR_WORDS.mergeNote : "";
}

/// Ask for the merge of the open bracket and follow its task.
async function hdrStartMerge() {
  const m = hdrState.merge;
  if (m.status === "running" || !hdrState.sources.length) return;
  const base = hdrState.sources.find((s) => s.base) || hdrState.sources[0];
  Object.assign(m, hdrNewMerge(), { status: "running" });
  hdrState.view = "photo";
  hdrRenderSide();
  try {
    const r = await Bus.request("hdr.merge.run", {
      collection: typeof openCollection !== "undefined" && openCollection ? openCollection.path : "",
      bracket: hdrState.bracketId,
      files: hdrState.sources.map((s) => s.path),
      base: base.path,
    });
    m.task = r && r.task != null ? r.task : null;
    m.by = r && r.by ? r.by : null;
  } catch (e) {
    Object.assign(m, { status: "failed", message: HDR_WORDS.failed(String((e && e.message) || e)) });
    hdrRenderSide();
  }
}

function hdrCancelMerge() {
  const m = hdrState.merge;
  if (m.status !== "running" || m.task == null) return;
  Bus.request("task.cancel", { task: m.task }).catch(() => {});
}

// The task's own facts: progress (a fifth at a time), then done with the file, or error.
Bus.on("task/progress", (p) => {
  const m = hdrState.merge;
  if (!p || m.status !== "running" || p.id !== m.task) return;
  m.done = p.done;
  m.total = p.total;
  hdrRenderSide();
});
Bus.on("task/done", (p) => {
  const m = hdrState.merge;
  if (!p || m.status !== "running" || p.id !== m.task) return;
  Object.assign(m, { status: "done", result: String(p.detail || ""), message: "" });
  hdrState.shown = m.result;
  hdrRenderSources();
  hdrRenderMain();
  hdrRenderSide();
  hdrFetchResult(m);
});

/// What the screen shows beside the picture after a merge: the Problems picture and its shares
/// (`hdr.merge.get`, kept with the merge's recipe).
async function hdrFetchResult(m) {
  if (!m.by) return;
  try {
    const r = await Bus.request("hdr.merge.get", { by: m.by });
    if (hdrState.merge !== m) return; // another merge was started meanwhile
    m.problems = r && r.problems ? r.problems : null;
    hdrRenderSide();
    hdrRenderMain();
  } catch (e) {
    // The picture is there; the Problems view just has nothing to show.
  }
}
Bus.on("task/error", (p) => {
  const m = hdrState.merge;
  if (!p || m.status !== "running" || p.id !== m.task) return;
  const cancelled = p.detail === "cancelled";
  Object.assign(m, { status: cancelled ? "idle" : "failed", message: cancelled ? HDR_WORDS.cancelled : HDR_WORDS.failed(String(p.detail || "")) });
  hdrRenderSide();
});

/// Pick `left` or `top` from the work area's width and apply it.
function hdrFit() {
  const work = $("hdr-work");
  if (!work) return;
  // The room the contents have: the work area less its own padding.
  const cs = getComputedStyle(work);
  const room = work.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
  const layout = hdrLayoutFor(room, hdrState.layout);
  if (layout !== hdrState.layout || !hdrEl().classList.contains(`layout-${layout}`)) {
    hdrState.layout = layout;
    hdrEl().classList.toggle("layout-left", layout === "left");
    hdrEl().classList.toggle("layout-top", layout === "top");
  }
}

/// Open the merge screen for one bracket of the open stack.
function hdrOpen(bracketId) {
  const frames = typeof openLoupeG !== "undefined" && openLoupeG ? openLoupeG.frames : [];
  const sources = hdrSources(frames, bracketOf, bracketId);
  if (sources.length < 2) return false;
  hdrState.bracketId = bracketId;
  hdrState.sources = sources;
  hdrState.shown = (sources.find((s) => s.base) || sources[0]).path;
  hdrState.tab = "auto";
  // Opening a bracket starts from before any merge; one still running keeps running.
  if (hdrState.merge.status !== "running") hdrState.merge = hdrNewMerge();
  hdrState.view = "photo";
  const cam = frames.find((f) => {
    const b = bracketOf(f);
    return b && b.id === bracketId && b.role === "result" && /\.jpe?g$/i.test(f.filename || "");
  });
  hdrState.camera = cam ? { path: cam.path, filename: cam.filename } : null;
  showView("hdr");
  hdrRenderSources();
  hdrRenderMain();
  hdrRenderSide();
  hdrFit();
  if (!hdrState.watching && typeof ResizeObserver === "function") {
    hdrState.watching = true;
    new ResizeObserver(() => hdrFit()).observe($("hdr-work"));
  }
  setWindowTitle(HDR_WORDS.title(sources.find((s) => s.base)?.filename || sources[0].filename));
  return true;
}

/// Back to the stack the screen was opened from.
function hdrClose() {
  showView("library");
  if (typeof setWindowTitle === "function" && typeof openCollection !== "undefined" && openCollection) setWindowTitle(openCollection.name);
}

// Esc leaves the screen like the Back button (the mouse's Back goes through goBack in library.js).
window.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || !views.hdr.classList.contains("active")) return;
  if (e.target.matches && e.target.matches("input, textarea")) return;
  e.preventDefault();
  hdrClose();
});

/// "Are you sure? This can't be undone." before an undo that deletes a merged file (JW, D1). Resolves
/// `{ yes, dontAsk }`. "Don't show this again" is a setting (Settings, under the gear), on by default;
/// `hdrAskUndo` is only the question, the caller saves the answer.
function hdrAskUndo(file) {
  const dlg = $("hdr-undo-dialog");
  $("hdr-undo-title").textContent = HDR_WORDS.undoTitle;
  $("hdr-undo-text").textContent = `${HDR_WORDS.undoSure} ${file ? HDR_WORDS.undoDeletes(file) : HDR_WORDS.undoDeletesIt}`;
  $("hdr-undo-dont-label").textContent = HDR_WORDS.undoDont;
  $("hdr-undo-dont").checked = false;
  $("hdr-undo-ok").textContent = HDR_WORDS.undoOk;
  $("hdr-undo-cancel").textContent = HDR_WORDS.undoCancel;
  return new Promise((resolve) => {
    const done = (yes) => {
      const dontAsk = $("hdr-undo-dont").checked;
      $("hdr-undo-ok").onclick = $("hdr-undo-cancel").onclick = null;
      dlg.onclose = null;
      if (dlg.open) dlg.close();
      resolve({ yes, dontAsk });
    };
    $("hdr-undo-ok").onclick = () => done(true);
    $("hdr-undo-cancel").onclick = () => done(false);
    // Esc closes it. A close event queued by an earlier question can arrive after this one has opened:
    // the dialog is open then, and the event is not this question's.
    dlg.onclose = () => {
      if (!dlg.open) done(false);
    };
    try {
      dlg.showModal();
    } catch (_) {
      dlg.setAttribute("open", "");
    }
  });
}

$("hdr-back").onclick = () => hdrClose();
$("hdr-back").title = HDR_WORDS.backTitle;
$("hdr-back").textContent = HDR_WORDS.back;
$("hdr-merge").textContent = HDR_WORDS.merge;
$("hdr-merge").onclick = () => hdrStartMerge();
