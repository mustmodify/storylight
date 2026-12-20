// The HDR merge screen, shell only (docs/design/hdr-merge.md section 4, hdr-merge-plan.md
// WP4 step 4a). A mergeable bracket's one HDR badge in the open stack opens it (#1033): the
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
  // the one badge on a bracket's tile (#1033, JW 333: "just one, which goes to the HDR screen"): its words, and its title for a bracket that can be merged
  badge: (raws, extra) => `HDR ${raws}${extra ? `+${extra}` : ""}`,
  badgeOpenTitle: (raws, extra) => `HDR bracket: ${raws} raws${extra ? ` + ${extra} finished` : ""}. Click to open it in the HDR screen.`,
  back: "← Back to the stack",
  backTitle: "Back to the stack (Esc)",
  tabs: [
    { id: "auto", name: "Automatic", hint: "The merge as the app makes it" },
    { id: "elig", name: "Eligibility", hint: "Which exposures each region may use" },
    { id: "contrib", name: "Contribution", hint: "How much each exposure counts" },
  ],
  // Ruling (Tech Lead, 2026-10-11): the region tabs edit the saved merge; the preview is for looking only.
  mergeFirst: "Merge HDR first, then choose which exposures to use where.",
  sources: "Exposures",
  base: "Base",
  baseTitle: "The reference frame: the mid exposure, the one the others are lined up to",
  merge: "Merge HDR",
  mergeElsewhere: (name) => `A merge is running for ${name}. Merge is here once it ends.`,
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
    { id: "compare", name: "Compare", hint: "The merge beside the Base frame it was built on (and the camera's own HDR JPG, when there is one)" },
  ],
  baseCaption: "Base (0 EV), the frame the merge was built on",
  cameraJpg: "Camera's HDR JPG (tone-mapped reference, not an input)",
  mergedCaption: "Merged",
  problemRows: [
    { key: "clipped", color: "#ff2828", text: "Too bright in every frame" },
    { key: "crushed", color: "#3264ff", text: "Too dark in every frame" },
    { key: "moved", color: "#ff961e", text: "Something moved: only the Base (0 EV) was used here" },
    { key: "other", color: "#ffe63c", text: "No frame was usable" },
  ],
  problemFix: "To change which exposures this area uses, open the Eligibility tab.",
  problemAtNone: "Nothing marked here: the merge had a frame to take this place from.",
  problemsHint: "These areas got no extra range from the other exposures. Click the picture to see what the merge did at a place.",
  problemsNone: "Nothing marked: every part of the picture had a frame to take it from.",
  undoTitle: "Undo the HDR merge?",
  undoSure: "Are you sure?",
  undoDeletes: (name) => `${name} goes to the Recycle Bin.`,
  undoDeletesIt: "The merged file goes to the Recycle Bin.",
  undoDont: "Don't show this again",
  undoOk: "Undo and delete",
  undoCancel: "Keep it",
  previewCard: "Preview",
  previewCardTitle: "The merge at lower resolution, made while you look; Merge HDR saves the full picture",
  previewPreparing: "Preparing the merge…",
  previewNote: "This is a preview of the merge at lower resolution. Merge HDR saves the full picture.",
  previewCaption: "Merge preview (lower resolution)",
  automaticHelp: "The merge makes one picture from these exposures: it lines them up, leaves out the parts of each that are too dark, too bright or moving, and blends the rest.",
  noEv: "exposure unknown",
  noBracket: "This bracket is not in the open stack.",
  title: (n) => `HDR merge: ${n}`,
  // The Eligibility tab (4c): which exposures each region of the picture may use.
  eligHelp: "Each region of the picture says which exposures it may use. Click the picture to pick a region, then say what each exposure may do there.",
  eligOpening: "Preparing the Draft\u2026",
  eligOpeningStep: (done, total) => `step ${done} of ${total}`,
  eligNone: "no exposure",
  eligNoRegions: "This merge has no regions to edit.",
  contribHelp: "How much each exposure counts in a region. A bias scales the weight the merge computed there; it never sets a share, and an exposure the merge cannot use stays at nothing.",
  contribNow: (share) => `counts ${Math.round(share * 100)}%`,
  contribBias: (b) => (Math.abs(b - 1) < 0.005 ? "as computed" : `x${b >= 1 ? b.toFixed(b >= 4 ? 0 : 1).replace(/\.0$/, "") : b.toFixed(2).replace(/0$/, "")}`),
  contribOff: "not usable here",
  contribResetRegion: "Reset region",
  contribResetAll: "Reset all",
  contribResetTitle: "Put this region's exposures back to the weights the merge computed",
  contribResetAllTitle: "Put every region back to the weights the merge computed",
  eligCropAlt: "The region with its surroundings, as the Draft has it now",
  eligCropNote: "The picked region and what is round it (no outline).",
  eligCounts: (share) => `counts ${Math.round(share * 100)}%`,
  eligMarqueeHint: "Drag on the picture to pick every region it mostly covers.",
  eligCondLead: "Pick the regions where",
  eligCondKinds: [
    { id: "clipped", name: "is too bright" },
    { id: "crushed", name: "is too dark" },
    { id: "moved", name: "has moved" },
    { id: "unusable", name: "is not usable" },
  ],
  eligCondPick: "Pick",
  eligCondNone: "No region matches.",
  eligMulti: (n, share) => `${n} regions \u00b7 ${share} of the picture`,
  eligMixed: "mixed",
  eligMultiRefine: "Refine works on one region at a time",
  eligBehind: "The saved picture was made with other choices than these.",
  eligUpdate: "Update the saved picture",
  eligSaving: "Making the saved picture",
  eligFailed: (why) => `The Draft could not be made: ${why}`,
  hideSources: "Hide sources",
  showSources: "Show sources",
  eligPick: "No region picked yet.",
  eligFilterOn: (name) => `May use ${name}`,
  eligProblemKey: "Problem",
  eligFilterHint: "Click an exposure on the left to see where it may be used; click it again to clear.",
  eligAllow: (name) => `Allow ${name} here`,
  eligLead: "You only need this tab to fix a problem area. The Automatic merge is usually enough.",
  eligProblemsHead: "What the automatic merge had trouble with",
  eligNoProblems: "Nothing: the automatic merge found a frame to take every part of the picture from.",
  eligAll: "All regions",
  eligProblemNames: { moved: "Something moved", clipped: "Too bright", crushed: "Too dark" },
  eligOnly: (names) => `${names} only`,
  eligAuto: "automatic",
  eligNameOf: (problem, allowed, area) => `${problem ? `${problem} · ` : ""}${allowed} · ${area}`,
  eligRegion: (id) => `Region ${id}`,
  eligShare: (v) => `${hdrPercent(v)} of the picture`,
  eligTiles: (n) => (n === 1 ? "1 tile" : `${n} tiles`),
  eligUsable: "usable here",
  eligReasons: { clipped: (p) => `${p}% too bright`, crushed: (p) => `${p}% too dark`, moved: (p) => `${p}% moved` },
  eligChoices: [
    { id: "auto", name: "Auto", hint: "Let the merge decide where this exposure counts" },
    { id: "include", name: "Include", hint: "Make sure this exposure counts here, where it is usable" },
    { id: "exclude", name: "Exclude", hint: "Do not use this exposure here" },
  ],
  eligBaseOnly: "Use Base only",
  eligBaseOnlyTitle: "Leave out every exposure but the Base in this region",
  eligRefine: "Refine",
  eligRefineTitle: "Split this region into parts to choose for separately",
  eligRefineOne: "A region of one tile has nothing to split along",
  eligRecombine: "Recombine",
  eligRecombineTitle: "Put the parts of the region this came from back together",
  eligOutOfRange: "Pick a region by clicking the picture.",
  eligWarned: (why) => why,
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

// The screen's session is view.hdr in the store (its shape and defaults: ui/state/transforms.js): the bracket, its sources, the tab and layout,
// the merge (idle, running with a task id and its last progress, done with the file, or failed), which picture the main area shows once there is a
// merge (photo, problems or compare), the lower-resolution merge made on opening (#723 step 6), and the camera's own HDR JPG of the bracket if it
// has one. `hdrState` is a deep proxy over it, so the code below reads and changes it as it always did and every change is a dispatch.
const hdrState = SL.hdrProxy;
/// The merge that is running (#848), ONE record in the store, whichever bracket is open: { bracket, task, by, title, done, total } or null. It is written
/// only by the start's answer and the task facts, matched by TASK ID; the open screen's merge (hdrState.merge) is DERIVED from it by hdrSyncMerge.
const hdrRunningFor = () => { const r = hdrState.running; return r && r.bracket === hdrState.bracketId ? r : null; };
/// A merge running for ANOTHER bracket than the open one (Merge waits, and says which).
const hdrRunningElsewhere = () => { const r = hdrState.running; return r && r.bracket !== hdrState.bracketId ? r : null; };
/// The open screen's merge, from the running record: running (with its task and progress) when the record is for this bracket, never running otherwise.
function hdrSyncMerge() {
  const r = hdrRunningFor();
  if (r) Object.assign(hdrState.merge, { status: "running", bracket: r.bracket, title: r.title, task: r.task, by: r.by, done: r.done, total: r.total });
  else if (hdrState.merge.status === "running") hdrState.merge = hdrNewMerge();
}

/// The Eligibility tab's state: which merge's mosaic it shows, the regions, the picture, the pick.
const hdrNewElig = () => ({ merge: null, status: "idle", task: null, done: 0, total: 0, regions: [], limits: { clipped: 20, crushed: 20, moved: 25 }, map: null, image: null, crop: null, selected: null, picked: [], dragUntil: 0, note: "", sources: 0, filter: null, weights: null, bias: [1, 1], behind: false, saving: null, savingDone: 0, savingTotal: 0 });
hdrState.elig = hdrNewElig();

const hdrNewMerge = () => ({ status: "idle", task: null, bracket: null, title: "", by: null, done: 0, total: 0, message: "", result: null, problems: null });

function hdrEl() {
  return $("hdr");
}

function hdrSourceHtml(s) {
  const label = hdrOffsetLabel(s.offset);
  return `<button type="button" class="hdr-source${s.path === hdrState.shown ? " shown" : ""}${s.base ? " base" : ""}${hdrState.tab === "elig" && hdrState.elig.filter != null && hdrState.sources[hdrState.elig.filter] === s ? " filter" : ""}" data-path="${esc(s.path)}"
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
/// The merged file's name is the merge's own (`file_leaf` of hdr.merge.get); any other file is a photo the page holds a row for.
function hdrFileName(path) {
  const m = hdrState.merge;
  return m && m.leaf && m.result === path ? m.leaf : Places.leaf(path);
}

function hdrResultHtml(path) {
  const name = hdrFileName(path);
  return `<button type="button" class="hdr-source result${path === hdrState.shown ? " shown" : ""}" data-path="${esc(path)}" title="${esc(HDR_WORDS.resultTitle)}">
      <span class="hdr-source-head"><b class="hdr-ev">${esc(HDR_WORDS.result)}</b><span class="hdr-name">${esc(name)}</span></span>
      <span class="fit"><img alt="${esc(name)}" draggable="false" src="${esc(thumbSrc(path, 420))}"></span>
    </button>`;
}

const HDR_PREVIEW_KEY = "preview";

/// The preview's card at the top of the column, once it is made and until a merge is.
function hdrPreviewCardHtml() {
  const p = hdrState.preview;
  if (p.status !== "done" || !p.image) return "";
  return `<button type="button" class="hdr-source result${hdrState.shown === HDR_PREVIEW_KEY ? " shown" : ""}" data-path="${HDR_PREVIEW_KEY}" title="${esc(HDR_WORDS.previewCardTitle)}">
      <span class="hdr-source-head"><b class="hdr-ev">${esc(HDR_WORDS.previewCard)}</b></span>
      <span class="fit"><img alt="${esc(HDR_WORDS.previewCaption)}" draggable="false" src="${esc(thumbSrc(p.image, 420))}"></span>
    </button>`;
}

function hdrRenderSources() {
  const host = $("hdr-sources");
  const m = hdrState.merge;
  host.innerHTML = (m.result ? hdrResultHtml(m.result) : hdrPreviewCardHtml()) + hdrState.sources.map(hdrSourceHtml).join("");
  hdrFitImages(host);
  host.querySelectorAll(".hdr-source").forEach((b) => {
    b.onclick = () => {
      if (hdrState.tab === "elig" && hdrState.elig.status === "ready" && !b.classList.contains("result")) {
        // on the Eligibility tab an exposure is a filter: where may it be used
        const i = hdrState.sources.findIndex((x) => x.path === b.dataset.path);
        hdrState.elig.filter = hdrState.elig.filter === i ? null : i;
        hdrRenderSources();
        hdrRenderSide();
        hdrEligRender();
        return;
      }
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
  const elig = hdrState.elig;
  if ((hdrState.tab === "elig" || hdrState.tab === "contrib") && merged && elig.image) {
    host.classList.remove("compare");
    host.innerHTML = `<img class="hdr-draft" alt="Draft" draggable="false" src="${esc(thumbSrc(elig.image, 1600))}">`;
    hdrFitImages(host);
    const img = host.querySelector("img");
    img.onclick = (ev) => {
      // the click that ends a drag is not a pick (the picture is drawn again by then, so the mark is kept apart)
      if (performance.now() < hdrState.elig.dragUntil) return;
      hdrEligPick(ev);
    };
    hdrEligMarquee(img);
    return;
  }
  host.classList.toggle("compare", !!merged && hdrState.view === "compare");
  host.classList.toggle("compare3", !!merged && hdrState.view === "compare" && !!hdrState.camera);
  if (merged && hdrState.view === "problems" && m.problems && m.problems.layer) {
    // the tint on its own, laid over the merged photo: both are the same size and upright, so every pixel lines up
    host.innerHTML = `<div class="hdr-stack"><img alt="${esc(hdrFileName(m.result))}" draggable="false" src="${esc(thumbSrc(m.result, 1024))}"><img class="hdr-tint" alt="Problems" draggable="false" src="${esc(m.problems.layer)}"></div>`;
    const stack = host.querySelector(".hdr-stack");
    const photo = stack.querySelector("img");
    const set = () => photo.naturalWidth && stack.style.setProperty("--ar", String(photo.naturalWidth / photo.naturalHeight));
    if (photo.complete) set();
    else photo.addEventListener("load", set, { once: true });
    stack.onclick = (ev) => hdrProblemAt(ev, stack.querySelector(".hdr-tint"));
    return;
  } else if (merged && hdrState.view === "problems" && m.problems && m.problems.image) {
    host.innerHTML = `<img alt="Problems" draggable="false" src="${esc(thumbSrc(m.problems.image, 1024))}">`;
  } else if (merged && hdrState.view === "compare") {
    // always the merge beside its Base frame (the frame it was built on); the camera's own HDR JPG joins when there is one
    const baseSrc = hdrState.sources.find((x) => x.base) || hdrState.sources[0];
    const fig = (path, name, caption) => `<figure class="hdr-cmp"><span class="fit"><img alt="${esc(name)}" draggable="false" src="${esc(thumbSrc(path, 1024))}"></span><figcaption>${esc(caption)}</figcaption></figure>`;
    host.innerHTML =
      fig(m.result, hdrFileName(m.result), HDR_WORDS.mergedCaption) +
      (baseSrc ? fig(baseSrc.path, baseSrc.filename, HDR_WORDS.baseCaption) : "") +
      (hdrState.camera ? fig(hdrState.camera.path, hdrState.camera.filename, HDR_WORDS.cameraJpg) : "");
  } else {
    if (hdrState.shown === HDR_PREVIEW_KEY && hdrState.preview.status === "done" && hdrState.preview.image) {
      host.innerHTML = `<img alt="${esc(HDR_WORDS.previewCaption)}" draggable="false" src="${esc(thumbSrc(hdrState.preview.image, 1024))}">`;
      hdrFitImages(host);
      return;
    }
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
      return `<button type="button" class="hdr-view${v.id === hdrState.view ? " active" : ""}" data-view="${v.id}" title="${esc(v.hint)}">${esc(v.name)}</button>`;
    })
    .join("");
  let legend = "";
  if (hdrState.view === "problems") {
    const p = m.problems;
    const rows = p ? HDR_WORDS.problemRows.filter((r) => (p[r.key] || 0) > 0) : [];
    legend = rows.length
      ? `<ul class="hdr-legend">${rows.map((r) => `<li><i style="background:${r.color}"></i>${esc(r.text)} — <b>${esc(hdrPercent(p[r.key]))}</b> of the picture</li>`).join("")}</ul>`
      : `<p>${esc(HDR_WORDS.problemsNone)}</p>`;
    legend += `<p class="hdr-problem-hint">${esc(HDR_WORDS.problemsHint)}</p><p id="hdr-problem-at" class="hdr-problem-at"></p>`;
  }
  return `<div class="hdr-views" role="tablist">${buttons}</div>${legend}`;
}

/// A click in the Problems view: what the tint says about the place clicked, shown under the legend.
function hdrProblemAt(ev, tint) {
  const note = $("hdr-problem-at");
  if (!note || !tint.naturalWidth) return;
  const box = tint.getBoundingClientRect();
  const x = Math.min(tint.naturalWidth - 1, Math.max(0, Math.floor(((ev.clientX - box.left) / box.width) * tint.naturalWidth)));
  const y = Math.min(tint.naturalHeight - 1, Math.max(0, Math.floor(((ev.clientY - box.top) / box.height) * tint.naturalHeight)));
  const c = document.createElement("canvas");
  c.width = c.height = 1;
  const cx = c.getContext("2d", { willReadFrequently: true });
  cx.drawImage(tint, x, y, 1, 1, 0, 0, 1, 1);
  const [r, g, b, a] = cx.getImageData(0, 0, 1, 1).data;
  const row = a > 0 ? HDR_WORDS.problemRows.find((k) => hdrColorIs(k.color, r, g, b)) : null;
  note.textContent = row ? `${row.text}. ${HDR_WORDS.problemFix}` : HDR_WORDS.problemAtNone;
}

/// Whether the css colour "#rrggbb" is the one the tint layer holds (within a rounding step).
function hdrColorIs(hex, r, g, b) {
  const v = parseInt(hex.slice(1), 16);
  return Math.abs((v >> 16) - r) < 4 && Math.abs(((v >> 8) & 255) - g) < 4 && Math.abs((v & 255) - b) < 4;
}

/// A share of the picture as a percentage, with two significant figures at least ("0.39%", "12%").
function hdrPercent(share) {
  const v = share * 100;
  return `${v >= 10 ? v.toFixed(0) : v >= 1 ? v.toFixed(1) : v.toFixed(2)}%`;
}

/// The one rule for Eligibility and Contribution (#723): they edit the saved merge, so they have something to show once
/// a merge is finished and has its id. Before that the tabs open on one line saying to merge first (they are never dead
/// buttons); the preview is for looking only (Tech Lead, 2026-10-11).
function hdrHasMerge() {
  const m = hdrState.merge;
  return m.status === "done" && !!m.by;
}

function hdrRenderSide() {
  // "Preparing the merge" is a hole where the preview goes: a visible wait for the bracket's photos (#985)
  reportVisibleWaits();
  const t = HDR_WORDS.tabs.find((x) => x.id === hdrState.tab) || HDR_WORDS.tabs[0];
  $("hdr-tabs").innerHTML = HDR_WORDS.tabs
    .map((x) => {
      return `<button type="button" role="tab" class="hdr-tab${x.id === t.id ? " active" : ""}" data-tab="${x.id}" aria-selected="${x.id === t.id}" title="${esc(x.hint)}">${esc(x.name)}</button>`;
    })
    .join("");
  $("hdr-tabs").querySelectorAll(".hdr-tab").forEach((b) => {
    b.onclick = () => {
      hdrState.tab = b.dataset.tab;
      hdrRenderSide();
      hdrRenderMain();
      if (hdrState.tab === "elig" || hdrState.tab === "contrib") hdrEligOpen();
    };
  });
  const m = hdrState.merge;
  if (hdrState.tab === "elig" || hdrState.tab === "contrib") {
    $("hdr-panel").innerHTML = `<h3>${esc(t.name)}</h3>${hdrEligHtml()}`;
    hdrEligWire();
    const go = $("hdr-merge");
    go.disabled = m.status === "running" || m.status === "done" || !!hdrRunningElsewhere();
    go.title = HDR_WORDS.mergeTitle;
    $("hdr-merge-note").textContent = hdrRunningElsewhere() ? HDR_WORDS.mergeElsewhere(hdrRunningElsewhere().title) : "";
    return;
  }
  let body = `<p>${esc(HDR_WORDS.automaticHelp)}</p>`;
  if (m.status === "idle" && hdrState.preview.status === "running") body += `<p class="hdr-status"><b>${esc(HDR_WORDS.previewPreparing)}</b></p>`;
  else if (m.status === "idle" && hdrState.preview.status === "done") body += `<p class="hdr-note">${esc(HDR_WORDS.previewNote)}</p>`;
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
  go.disabled = m.status === "running" || m.status === "done" || !!hdrRunningElsewhere();
  go.title = HDR_WORDS.mergeTitle;
  $("hdr-merge-note").textContent = hdrRunningElsewhere() ? HDR_WORDS.mergeElsewhere(hdrRunningElsewhere().title) : m.status === "idle" && !m.message ? HDR_WORDS.mergeNote : "";
}

// ------------------------------------------------------------------ the Eligibility tab (4c)

/// The label of exposure `i` (its offset from the Base and its file).
function hdrEligSource(i) {
  const s = hdrState.sources[i];
  return s ? { name: hdrOffsetLabel(s.offset), file: s.filename, base: !!s.base } : { name: `Exposure ${i + 1}`, file: "", base: false };
}

/// Why an exposure is not usable in a region: the shares that are over the engine's limits.
function hdrEligReasons(stat, limits) {
  const out = [];
  for (const k of ["clipped", "crushed", "moved"]) {
    if (stat[k] >= limits[k]) out.push(HDR_WORDS.eligReasons[k](stat[k]));
  }
  return out;
}

/// Colours for the exposures' combinations on the Draft (design 4.3). A region with a problem is orange.
const HDR_COMBO_COLOURS = ["#4aa3ff", "#4dd0a0", "#b084ff", "#ff7ac0", "#d0d04a", "#7ad7e6"];
const HDR_PROBLEM_COLOUR = "#ff961e";

/// Whether region `r` may use exposure `i` now.
function hdrEligMayUse(r, i) {
  return r.choice[i] !== "exclude" && (r.usable[i] || r.choice[i] === "include");
}

/// How the Draft is coloured: with an exposure chosen as the filter, the regions that may use it; else every region by
/// the combination of exposures it may use, problems in orange. `payload` goes with the render request, `legend` is
/// what the colours mean.
function hdrEligTints() {
  const e = hdrState.elig;
  const active = e.regions.filter((r) => r.active);
  if (e.status !== "ready" || !active.length || hdrState.tab !== "elig") return { payload: {}, legend: [] };
  if (e.filter != null) {
    const on = active.filter((r) => hdrEligMayUse(r, e.filter));
    const tints = {};
    for (const r of on) tints[r.id] = HDR_COMBO_COLOURS[1];
    return { payload: { tints, dim_others: true }, legend: [{ colour: HDR_COMBO_COLOURS[1], text: HDR_WORDS.eligFilterOn(hdrEligSource(e.filter).name) }] };
  }
  const tints = {};
  const seen = new Map();
  let problem = false;
  for (const r of active) {
    if (hdrEligProblem(r)) {
      tints[r.id] = HDR_PROBLEM_COLOUR;
      problem = true;
      continue;
    }
    const key = r.choice.map((_, i) => (hdrEligMayUse(r, i) ? 1 : 0)).join("");
    if (!seen.has(key)) seen.set(key, { colour: HDR_COMBO_COLOURS[seen.size % HDR_COMBO_COLOURS.length], text: hdrEligAllowed(r) });
    tints[r.id] = seen.get(key).colour;
  }
  const legend = [...seen.values()];
  if (problem) legend.push({ colour: HDR_PROBLEM_COLOUR, text: HDR_WORDS.eligProblemKey });
  return { payload: { tints }, legend };
}

/// One click that fixes a region with the Base too bright or too dark: let in the exposure that can hold it.
function hdrEligFix(r) {
  const kind = hdrEligProblem(r);
  if (kind !== "clipped" && kind !== "crushed") return null;
  const cands = hdrState.sources
    .map((s, i) => ({ s, i }))
    .filter(({ s, i }) => !s.base && s.offset != null && (kind === "clipped" ? s.offset < 0 : s.offset > 0) && !hdrEligMayUse(r, i));
  if (!cands.length) return null;
  // one the merge can use there first, then the most extreme (it holds the most)
  cands.sort((a, b) => Number(r.usable[b.i]) - Number(r.usable[a.i]) || (kind === "clipped" ? a.s.offset - b.s.offset : b.s.offset - a.s.offset));
  return cands[0].i;
}

/// What went wrong in region `r`, if anything: something moved (in any exposure), else the Base too bright or too dark.
function hdrEligProblem(r) {
  const lim = hdrState.elig.limits;
  const base = Math.max(0, hdrState.sources.findIndex((s) => s.base));
  if (r.stat.some((st) => st && st.moved >= lim.moved)) return "moved";
  const b = r.stat[base];
  if (b && b.clipped >= lim.clipped) return "clipped";
  if (b && b.crushed >= lim.crushed) return "crushed";
  return null;
}

/// Which exposures region `r` may use now, in words: "Base only", "+3 EV, Base" or "automatic" when nothing was changed.
function hdrEligAllowed(r) {
  const names = [];
  r.choice.forEach((c, i) => {
    if (c !== "exclude" && (r.usable[i] || c === "include")) names.push(i);
  });
  const base = hdrState.sources.findIndex((s) => s.base);
  if (names.length === 1 && names[0] === base) return HDR_WORDS.eligOnly(HDR_WORDS.base);
  if (!names.length) return HDR_WORDS.eligNone;
  if (names.length === r.choice.length) return HDR_WORDS.eligAuto;
  return names.map((i) => (i === base ? HDR_WORDS.base : hdrEligSource(i).name)).join(", ");
}

/// A region named by what it is, not by number: the problem, the exposures it may use, and its area.
function hdrEligName(r) {
  const problem = hdrEligProblem(r);
  return HDR_WORDS.eligNameOf(problem ? HDR_WORDS.eligProblemNames[problem] : "", hdrEligAllowed(r), hdrPercent(r.area));
}

/// The picked region cut from the Draft with its surroundings and no outline (plan 4c: a clean zoomed crop).
function hdrEligCropHtml(r) {
  const c = hdrState.elig.crop;
  if (!c || c.region !== r.id) return "";
  return `<figure class="hdr-crop"><img alt="${esc(HDR_WORDS.eligCropAlt)}" draggable="false" src="${esc(thumbSrc(c.image, 640))}"><figcaption>${esc(HDR_WORDS.eligCropNote)}</figcaption></figure>`;
}

function hdrEligRegionHtml(r, sel) {
  const elig = hdrState.elig;
  const head = `<div class="hdr-reg-head"><b title="${esc(HDR_WORDS.eligRegion(r.id))}">${esc(hdrEligName(r))}</b><span>${esc(HDR_WORDS.eligShare(r.area))} \u00b7 ${esc(HDR_WORDS.eligTiles(r.tiles))}</span></div>`;
  if (!sel) return `<button type="button" class="hdr-reg" data-region="${r.id}">${head}</button>`;
  if (hdrState.tab === "contrib") return hdrContribRegionHtml(r, head);
  const at = elig.regions.findIndex((x) => x.id === r.id);
  const weights = elig.weights && elig.weights[at];
  const rows = r.choice
    .map((c, i) => {
      const src = hdrEligSource(i);
      const reasons = r.usable[i] ? [HDR_WORDS.eligUsable] : hdrEligReasons(r.stat[i], elig.limits);
      // read-only: how much it counts here now (Contribution changes it)
      if (weights && r.usable[i] && c !== "exclude") reasons.push(HDR_WORDS.eligCounts(weights[i] || 0));
      const buttons = HDR_WORDS.eligChoices
        .map((o) => `<button type="button" class="hdr-choice${o.id === c ? " active" : ""}" data-source="${i}" data-choice="${o.id}" title="${esc(o.hint)}">${esc(o.name)}</button>`)
        .join("");
      return `<li class="hdr-src-row${r.usable[i] ? "" : " off"}"><div><b>${esc(src.name)}</b>${src.base ? ` <i class="hdr-base-tag">${esc(HDR_WORDS.base)}</i>` : ""}<span class="hdr-why">${esc(reasons.join(", "))}</span></div><div class="hdr-choices">${buttons}</div></li>`;
    })
    .join("");
  const baseIdx = hdrState.sources.findIndex((s) => s.base);
  const canSplit = r.tiles > 1;
  const parent = r.parent;
  return `<div class="hdr-reg selected" data-region="${r.id}">${head}${hdrEligCropHtml(r)}<ul class="hdr-src-rows">${rows}</ul>
    <div class="hdr-reg-actions">
      <button type="button" id="hdr-base-only" class="btn"${baseIdx < 0 ? " disabled" : ""} title="${esc(HDR_WORDS.eligBaseOnlyTitle)}">${esc(HDR_WORDS.eligBaseOnly)}</button>
      <button type="button" id="hdr-refine" class="btn"${canSplit ? "" : " disabled"} title="${esc(canSplit ? HDR_WORDS.eligRefineTitle : HDR_WORDS.eligRefineOne)}">${esc(HDR_WORDS.eligRefine)}</button>
      ${parent != null ? `<button type="button" id="hdr-recombine" class="btn" data-parent="${parent}" title="${esc(HDR_WORDS.eligRecombineTitle)}">${esc(HDR_WORDS.eligRecombine)}</button>` : ""}
    </div></div>`;
}

/// The selected region on the Contribution tab: per exposure the share it counts for now and a bias slider (in
/// stops, three each way; a factor on the computed weight, never a share).
function hdrContribRegionHtml(r, head) {
  const e = hdrState.elig;
  const at = e.regions.findIndex((x) => x.id === r.id);
  const weights = e.weights && e.weights[at];
  const rows = (r.bias || r.choice.map(() => 1))
    .map((b, i) => {
      const src = hdrEligSource(i);
      const share = weights ? weights[i] || 0 : null;
      const on = r.usable[i] && r.choice[i] !== "exclude";
      const stops = Math.log2(b);
      const why = !r.usable[i] ? HDR_WORDS.contribOff : r.choice[i] === "exclude" ? HDR_WORDS.eligChoices.find((o) => o.id === "exclude").name : "";
      return `<li class="hdr-src-row${on ? "" : " off"}"><div><b>${esc(src.name)}</b>${src.base ? ` <i class="hdr-base-tag">${esc(HDR_WORDS.base)}</i>` : ""}<span class="hdr-why">${esc(on ? (share == null ? "" : HDR_WORDS.contribNow(share)) : why)}</span></div>
        <div class="hdr-bias-row"><input type="range" class="hdr-bias" data-source="${i}" min="-3" max="3" step="0.25" value="${stops}"${on ? "" : " disabled"} aria-label="${esc(src.name)}"><output>${esc(HDR_WORDS.contribBias(b))}</output></div>${share == null ? "" : `<div class="hdr-bar"><i style="width:${Math.round(share * 100)}%"></i></div>`}</li>`;
    })
    .join("");
  return `<div class="hdr-reg selected" data-region="${r.id}">${head}${hdrEligCropHtml(r)}<ul class="hdr-src-rows">${rows}</ul>
    <div class="hdr-reg-actions"><button type="button" id="hdr-reset-region" class="btn" title="${esc(HDR_WORDS.contribResetTitle)}">${esc(HDR_WORDS.contribResetRegion)}</button></div></div>`;
}

/// The regions picked, as the mosaic has them now (several, from a marquee or a condition).
function hdrEligPickedRegions() {
  const e = hdrState.elig;
  return e.picked.map((id) => e.regions.find((r) => r.id === id && r.active)).filter(Boolean);
}

/// Who the edits are for: the one region, or the list of them (one step in the history).
function hdrEligTarget() {
  const e = hdrState.elig;
  return e.picked.length > 1 ? e.picked : e.selected;
}

/// "Pick the regions where [exposure] [is too bright] [Pick]".
function hdrEligCondHtml() {
  const e = hdrState.elig;
  const exposures = Array.from({ length: e.sources }, (_, i) => `<option value="${i}">${esc(hdrEligSource(i).name)}</option>`).join("");
  const kinds = HDR_WORDS.eligCondKinds.map((k) => `<option value="${k.id}">${esc(k.name)}</option>`).join("");
  return `<p class="hdr-note">${esc(HDR_WORDS.eligMarqueeHint)}</p><div class="hdr-cond">${esc(HDR_WORDS.eligCondLead)} <select id="hdr-cond-source">${exposures}</select> <select id="hdr-cond-kind">${kinds}</select> <button type="button" id="hdr-cond-pick" class="btn">${esc(HDR_WORDS.eligCondPick)}</button></div>`;
}

/// The regions where exposure `source` meets `kind` (clipped, crushed, moved: over the engine's limit; unusable).
function hdrEligMatching(source, kind) {
  const e = hdrState.elig;
  return e.regions
    .filter((r) => r.active && (kind === "unusable" ? !r.usable[source] : (r.stat[source] ? r.stat[source][kind] : 0) >= e.limits[kind]))
    .map((r) => r.id);
}

/// The regions the rectangle (fractions of the picture) mostly covers: at least half of a region's cells of the
/// coarse map are inside it.
function hdrEligInRect(x0, y0, x1, y1) {
  const e = hdrState.elig;
  if (!e.map) return [];
  const [lx, hx] = [Math.min(x0, x1), Math.max(x0, x1)];
  const [ly, hy] = [Math.min(y0, y1), Math.max(y0, y1)];
  const total = new Map();
  const inside = new Map();
  for (let y = 0; y < e.map.h; y++) {
    for (let x = 0; x < e.map.w; x++) {
      const id = e.map.ids[y * e.map.w + x];
      if (id === 65535) continue;
      total.set(id, (total.get(id) || 0) + 1);
      const [cx, cy] = [(x + 0.5) / e.map.w, (y + 0.5) / e.map.h];
      if (cx >= lx && cx <= hx && cy >= ly && cy <= hy) inside.set(id, (inside.get(id) || 0) + 1);
    }
  }
  return [...total.keys()].filter((id) => (inside.get(id) || 0) * 2 >= total.get(id)).sort((a, b) => a - b);
}

/// Dragging on the Draft draws a rectangle; letting go picks the regions it mostly covers.
function hdrEligMarquee(img) {
  let start = null;
  let box = null;
  const done = () => {
    if (box) box.remove();
    box = null;
    start = null;
  };
  img.onpointerdown = (ev) => {
    if (ev.button !== 0) return;
    start = { x: ev.clientX, y: ev.clientY };
    if (img.setPointerCapture && ev.pointerId != null) {
      try {
        img.setPointerCapture(ev.pointerId);
      } catch (err) {
        /* a synthetic pointer has nothing to capture */
      }
    }
  };
  img.onpointermove = (ev) => {
    if (!start) return;
    if (!box && Math.hypot(ev.clientX - start.x, ev.clientY - start.y) < 6) return;
    if (!box) {
      box = document.createElement("div");
      box.className = "hdr-marquee";
      document.body.appendChild(box);
    }
    Object.assign(box.style, { left: `${Math.min(start.x, ev.clientX)}px`, top: `${Math.min(start.y, ev.clientY)}px`, width: `${Math.abs(ev.clientX - start.x)}px`, height: `${Math.abs(ev.clientY - start.y)}px` });
  };
  img.onpointerup = (ev) => {
    if (!start) return;
    const moved = !!box;
    const from = start;
    done();
    if (!moved) return; // a plain click: the click handler picks the one region
    hdrState.elig.dragUntil = performance.now() + 300;
    const r = img.getBoundingClientRect();
    const f = (x, y) => [(x - r.left) / Math.max(r.width, 1), (y - r.top) / Math.max(r.height, 1)];
    const [ax, ay] = f(from.x, from.y);
    const [bx, by] = f(ev.clientX, ev.clientY);
    hdrEligPickMany(hdrEligInRect(ax, ay, bx, by));
  };
  img.onpointercancel = done;
}

/// Several regions picked at once: one, none or many.
async function hdrEligPickMany(ids) {
  const e = hdrState.elig;
  e.picked = ids.length > 1 ? ids : [];
  e.selected = ids.length === 1 ? ids[0] : null;
  e.note = ids.length ? "" : HDR_WORDS.eligCondNone;
  e.crop = null;
  hdrRenderSide();
  await hdrEligRender();
}

/// The card for several regions: the same exposure rows, for all of them at once (Contribution: the sliders).
function hdrEligMultiHtml(regs) {
  const e = hdrState.elig;
  const px = regs.reduce((a, r) => a + r.area, 0);
  const head = `<div class="hdr-reg-head"><b>${esc(HDR_WORDS.eligMulti(regs.length, hdrPercent(px)))}</b></div>`;
  const same = (f) => (regs.every((r) => f(r) === f(regs[0])) ? f(regs[0]) : undefined);
  const contrib = hdrState.tab === "contrib";
  const rows = Array.from({ length: e.sources }, (_, i) => {
    const src = hdrEligSource(i);
    const label = `<b>${esc(src.name)}</b>${src.base ? ` <i class="hdr-base-tag">${esc(HDR_WORDS.base)}</i>` : ""}`;
    if (contrib) {
      const stops = same((r) => Math.log2((r.bias || [])[i] || 1));
      const out = stops === undefined ? HDR_WORDS.eligMixed : HDR_WORDS.contribBias(2 ** stops);
      return `<li class="hdr-src-row"><div>${label}</div><div class="hdr-bias-row"><input type="range" class="hdr-bias" data-source="${i}" min="-3" max="3" step="0.25" value="${stops === undefined ? 0 : stops}" aria-label="${esc(src.name)}"><output>${esc(out)}</output></div></li>`;
    }
    const cur = same((r) => r.choice[i]);
    const buttons = HDR_WORDS.eligChoices
      .map((o) => `<button type="button" class="hdr-choice${o.id === cur ? " active" : ""}" data-source="${i}" data-choice="${o.id}" title="${esc(o.hint)}">${esc(o.name)}</button>`)
      .join("");
    return `<li class="hdr-src-row"><div>${label}</div><div class="hdr-choices">${buttons}</div></li>`;
  }).join("");
  const baseIdx = hdrState.sources.findIndex((s) => s.base);
  const actions = contrib
    ? `<button type="button" id="hdr-reset-region" class="btn" title="${esc(HDR_WORDS.contribResetTitle)}">${esc(HDR_WORDS.contribResetRegion)}</button>`
    : `<button type="button" id="hdr-base-only" class="btn"${baseIdx < 0 ? " disabled" : ""} title="${esc(HDR_WORDS.eligBaseOnlyTitle)}">${esc(HDR_WORDS.eligBaseOnly)}</button><button type="button" class="btn" disabled title="${esc(HDR_WORDS.eligMultiRefine)}">${esc(HDR_WORDS.eligRefine)}</button>`;
  return `<div class="hdr-reg selected hdr-multi">${head}<ul class="hdr-src-rows">${rows}</ul><div class="hdr-reg-actions">${actions}</div></div>`;
}

function hdrEligHtml() {
  const e = hdrState.elig;
  const m = hdrState.merge;
  if (!hdrHasMerge()) return `<p class="hdr-merge-first">${esc(HDR_WORDS.mergeFirst)}</p>`;
  if (e.status === "opening") {
    const total = Math.max(e.total, 1);
    return `<p class="hdr-status"><b>${esc(HDR_WORDS.eligOpening)}</b> ${esc(HDR_WORDS.eligOpeningStep(Math.min(e.done, total), total))}</p><progress max="${total}" value="${Math.min(e.done, total)}"></progress>`;
  }
  if (e.status === "failed") return `<p class="hdr-status failed">${esc(e.note)}</p>`;
  if (e.status !== "ready") return `<p>${esc(HDR_WORDS.eligHelp)}</p>`;
  const active = e.regions.filter((r) => r.active);
  if (!active.length) return `<p>${esc(HDR_WORDS.eligNoRegions)}</p>`;
  const contrib = hdrState.tab === "contrib";
  const picked = hdrEligPickedRegions();
  const rank = (r) => (hdrEligProblem(r) ? 0 : 1);
  const sorted = active.map((r, i) => [r, i]).sort((a, b) => rank(a[0]) - rank(b[0]) || a[1] - b[1]).map((x) => x[0]);
  const list = (picked.length > 1 ? hdrEligMultiHtml(picked) : "") + sorted.map((r) => hdrEligRegionHtml(r, r.id === e.selected)).join("");
  const problems = sorted.filter((r) => hdrEligProblem(r));
  const probHtml = contrib ? "" : `<h4 class="hdr-sub">${esc(HDR_WORDS.eligProblemsHead)}</h4>${problems.length ? `<ul class="hdr-probs">${problems.map((r) => `<li><button type="button" class="hdr-prob${r.id === e.selected ? " selected" : ""}" data-region="${r.id}">${esc(hdrEligName(r))}</button>${hdrEligFix(r) != null ? `<button type="button" class="btn hdr-fix" data-region="${r.id}" data-source="${hdrEligFix(r)}">${esc(HDR_WORDS.eligAllow(hdrEligSource(hdrEligFix(r)).name))}</button>` : ""}</li>`).join("")}</ul>` : `<p>${esc(HDR_WORDS.eligNoProblems)}</p>`}`;
  const save = e.saving != null
    ? `<p class="hdr-status"><b>${esc(HDR_WORDS.eligSaving)}</b> ${esc(HDR_WORDS.eligOpeningStep(Math.min(e.savingDone, Math.max(e.savingTotal, 1)), Math.max(e.savingTotal, 1)))}</p><progress max="${Math.max(e.savingTotal, 1)}" value="${Math.min(e.savingDone, Math.max(e.savingTotal, 1))}"></progress>`
    : e.behind
      ? `<p class="hdr-note">${esc(HDR_WORDS.eligBehind)} <button id="hdr-save-picture" class="hdr-btn">${esc(HDR_WORDS.eligUpdate)}</button></p>`
      : "";
  const lead = contrib ? HDR_WORDS.contribHelp : HDR_WORDS.eligLead;
  const key = contrib ? "" : `<ul class="hdr-legend hdr-tint-legend">${hdrEligTints().legend.map((l) => `<li><i style="background:${l.colour}"></i>${esc(l.text)}</li>`).join("")}</ul><p class="hdr-problem-hint">${esc(HDR_WORDS.eligFilterHint)}</p>`;
  const open = e.selected != null || picked.length > 1 || contrib;
  const regs = `${e.selected == null && picked.length < 2 ? `<p class="hdr-note">${esc(HDR_WORDS.eligPick)}</p>` : ""}${hdrEligCondHtml()}<div class="hdr-regs">${list}</div>`;
  return `<p>${esc(lead)}</p>${save}${key}${contrib ? `<p><button type="button" id="hdr-reset-all" class="btn" title="${esc(HDR_WORDS.contribResetAllTitle)}">${esc(HDR_WORDS.contribResetAll)}</button></p>` : ""}${probHtml}<details class="hdr-all"${open ? " open" : ""}><summary>${esc(HDR_WORDS.eligAll)} (${active.length})</summary>${regs}</details>${e.note ? `<p class="hdr-status">${esc(e.note)}</p>` : ""}`;
}

function hdrEligWire() {
  const panel = $("hdr-panel");
  const e = hdrState.elig;
  panel.querySelectorAll(".hdr-reg[data-region], .hdr-prob[data-region]").forEach((b) => {
    if (b.classList.contains("selected")) return;
    b.onclick = () => hdrEligSelect(Number(b.dataset.region));
  });
  panel.querySelectorAll(".hdr-choice").forEach((b) => {
    b.onclick = () => hdrEligEdit({ region: hdrEligTarget(), source: Number(b.dataset.source), choice: b.dataset.choice });
  });
  panel.querySelectorAll(".hdr-fix").forEach((b) => {
    b.onclick = () => hdrEligEdit({ region: Number(b.dataset.region), source: Number(b.dataset.source), choice: "include" });
  });
  const baseOnly = $("hdr-base-only");
  if (baseOnly) {
    baseOnly.onclick = async () => {
      const base = hdrState.sources.findIndex((s) => s.base);
      const target = hdrEligTarget();
      if (target == null || base < 0) return;
      // the Base is wanted, every other exposure not: each its own step in the history, so each can be undone
      await hdrEligEdit({ region: target, source: base, choice: "include" });
      for (let i = 0; i < e.sources; i++) if (i !== base) await hdrEligEdit({ region: target, source: i, choice: "exclude" });
    };
  }
  panel.querySelectorAll(".hdr-bias").forEach((b) => {
    // while it moves only the number beside it changes; the edit is made when it is let go
    b.oninput = () => {
      const out = b.parentElement.querySelector("output");
      if (out) out.textContent = HDR_WORDS.contribBias(2 ** Number(b.value));
    };
    b.onchange = () => hdrEligEdit({ region: hdrEligTarget(), source: Number(b.dataset.source), bias: 2 ** Number(b.value) });
  });
  const resetRegion = $("hdr-reset-region");
  if (resetRegion) resetRegion.onclick = () => hdrEligEdit({ region: hdrEligTarget(), reset: true });
  const condPick = $("hdr-cond-pick");
  if (condPick) {
    condPick.onclick = () => {
      const ids = hdrEligMatching(Number($("hdr-cond-source").value), $("hdr-cond-kind").value);
      hdrEligPickMany(ids);
    };
  }
  const resetAll = $("hdr-reset-all");
  if (resetAll) resetAll.onclick = () => hdrEligEdit({ reset: true });
  const savePicture = $("hdr-save-picture");
  if (savePicture) {
    savePicture.onclick = async () => {
      e.note = "";
      try {
        const r = await Bus.request("hdr.output.render", { merge: e.merge });
        if (r && r.task != null) Object.assign(e, { saving: r.task, savingDone: 0, savingTotal: 0 });
      } catch (err) {
        e.note = String((err && err.message) || err);
      }
      hdrRenderSide();
    };
  }
  const refine = $("hdr-refine");
  if (refine) refine.onclick = () => hdrEligEdit({ region: e.selected, refine: true });
  const recombine = $("hdr-recombine");
  if (recombine) recombine.onclick = () => hdrEligEdit({ region: Number(recombine.dataset.parent), recombine: true });
}

/// Which region is under a click on the Draft: the coarse map the backend sent, in the picture's own box.
function hdrEligPick(ev) {
  const e = hdrState.elig;
  const img = ev.currentTarget;
  if (!e.map || !img) return;
  const box = img.getBoundingClientRect();
  const fx = (ev.clientX - box.left) / Math.max(box.width, 1);
  const fy = (ev.clientY - box.top) / Math.max(box.height, 1);
  if (fx < 0 || fx >= 1 || fy < 0 || fy >= 1) return;
  const id = e.map.ids[Math.floor(fy * e.map.h) * e.map.w + Math.floor(fx * e.map.w)];
  if (id !== 65535) hdrEligSelect(id);
}

async function hdrEligSelect(id) {
  const e = hdrState.elig;
  e.selected = id;
  e.picked = [];
  e.note = "";
  hdrRenderSide();
  await hdrEligRender();
}

/// Open the merge's mosaic: the Draft is made by a task (the exposures are read again), then the regions and the picture.
async function hdrEligOpen() {
  const m = hdrState.merge;
  const e = hdrState.elig;
  if (!hdrHasMerge()) return;
  if (e.merge === m.by && (e.status === "ready" || e.status === "opening")) {
    hdrRenderSide();
    // the Draft is coloured on Eligibility and plain on Contribution: draw it again when the tab changed
    if (e.status === "ready" && e.renderedTab && e.renderedTab !== hdrState.tab) hdrEligRender();
    return;
  }
  Object.assign(e, hdrNewElig(), { merge: m.by, status: "opening" });
  hdrRenderSide();
  try {
    const r = await Bus.request("hdr.mosaic.open", { merge: m.by });
    if (hdrState.elig !== e || e.merge !== m.by) return;
    if (r && r.ready) return hdrEligLoad();
    e.task = r && r.task != null ? r.task : null;
  } catch (err) {
    Object.assign(e, { status: "failed", note: HDR_WORDS.eligFailed(String((err && err.message) || err)) });
    hdrRenderSide();
  }
}

/// The regions and the picture, from the backend.
async function hdrEligLoad() {
  const e = hdrState.elig;
  if (!e.merge) return;
  const merge = e.merge;
  try {
    const g = await Bus.request("hdr.mosaic.get", { merge });
    if (hdrState.elig !== e || e.merge !== merge) return;
    e.regions = (g && g.regions) || [];
    e.sources = (g && g.sources) || 0;
    if (g && g.limits) e.limits = g.limits;
    e.behind = !!(g && g.behind);
    e.weights = (g && g.weights) || null;
    if (g && g.map) {
      const bin = atob(g.map.ids);
      const ids = new Uint16Array(g.map.w * g.map.h);
      for (let i = 0; i < ids.length; i++) ids[i] = bin.charCodeAt(2 * i) | (bin.charCodeAt(2 * i + 1) << 8);
      e.map = { w: g.map.w, h: g.map.h, ids };
    }
    // a pick that was refined away is no longer a region
    if (e.selected != null && !e.regions.some((r) => r.id === e.selected && r.active)) e.selected = null;
    e.picked = e.picked.filter((id) => e.regions.some((r) => r.id === id && r.active));
    if (e.picked.length < 2) {
      if (e.picked.length === 1 && e.selected == null) e.selected = e.picked[0];
      e.picked = [];
    }
    e.status = "ready";
    await hdrEligRender();
  } catch (err) {
    Object.assign(e, { status: "failed", note: HDR_WORDS.eligFailed(String((err && err.message) || err)) });
    hdrRenderSide();
  }
}

async function hdrEligRender() {
  const e = hdrState.elig;
  if (!e.merge || e.status !== "ready") return;
  const merge = e.merge;
  try {
    const payload = { merge };
    if (e.picked.length > 1) payload.selected = e.picked;
    else if (e.selected != null) payload.selected = e.selected;
    Object.assign(payload, hdrEligTints().payload);
    e.renderedTab = hdrState.tab;
    const r = await Bus.request("hdr.mosaic.render", payload);
    if (hdrState.elig !== e || e.merge !== merge) return;
    e.image = r && r.image ? r.image : null;
  } catch (err) {
    e.note = HDR_WORDS.eligFailed(String((err && err.message) || err));
  }
  hdrRenderSide();
  hdrRenderMain();
  hdrEligCrop();
}

/// The clean crop of the picked region (no outline): asked after the picture, shown when it comes.
async function hdrEligCrop() {
  const e = hdrState.elig;
  if (!e.merge || e.status !== "ready") return;
  const merge = e.merge;
  const region = e.selected;
  if (region == null) {
    if (e.crop) {
      e.crop = null;
      hdrRenderSide();
    }
    return;
  }
  try {
    const r = await Bus.request("hdr.mosaic.render", { merge, selected: region, crop: true });
    if (hdrState.elig !== e || e.merge !== merge || e.selected !== region) return;
    e.crop = r && r.image ? { region, image: r.image, width: r.width, height: r.height } : null;
  } catch (err) {
    e.crop = null;
  }
  hdrRenderSide();
}

/// One edit of the mosaic (`hdr.region.set`). The fact it publishes repaints the tab; a refusal or a
/// warning says why here.
async function hdrEligEdit(change) {
  const e = hdrState.elig;
  if (!e.merge) return;
  e.note = "";
  try {
    const r = await Bus.request("hdr.region.set", { merge: e.merge, ...change });
    if (r && r.warning) e.note = HDR_WORDS.eligWarned(r.warning);
  } catch (err) {
    e.note = String((err && err.message) || err);
  }
  hdrRenderSide();
}

Bus.on("hdr.regions.changed", (p) => {
  const e = hdrState.elig;
  if (p && e.merge && p.merge === e.merge && e.status === "ready") hdrEligLoad();
});
Bus.on("task/progress", (p) => {
  const e = hdrState.elig;
  if (p && e.saving != null && p.id === e.saving) {
    Object.assign(e, { savingDone: p.done, savingTotal: p.total });
    Bus.afterBucket(hdrRenderSide);
    return;
  }
  if (!p || e.status !== "opening" || p.id !== e.task) return;
  e.done = p.done;
  e.total = p.total;
  Bus.afterBucket(hdrRenderSide);
});
Bus.on("task/done", (p) => {
  const e = hdrState.elig;
  if (p && e.saving != null && p.id === e.saving) {
    e.saving = null;
    hdrEligLoad();
    return;
  }
  if (!p || e.status !== "opening" || p.id !== e.task) return;
  hdrEligLoad();
});
Bus.on("task/error", (p) => {
  const e = hdrState.elig;
  if (p && e.saving != null && p.id === e.saving) {
    Object.assign(e, { saving: null, note: p.detail === "cancelled" ? HDR_WORDS.cancelled : HDR_WORDS.eligFailed(String(p.detail || "")) });
    hdrRenderSide();
    return;
  }
  if (!p || e.status !== "opening" || p.id !== e.task) return;
  Object.assign(e, { status: "failed", note: p.detail === "cancelled" ? HDR_WORDS.cancelled : HDR_WORDS.eligFailed(String(p.detail || "")) });
  hdrRenderSide();
});

/// The lower-resolution merge of the open bracket, made in the background as the screen opens (#723 step 6).
async function hdrStartPreview() {
  const p = hdrState.preview;
  const m = hdrState.merge;
  if (p.status !== "idle" || m.status !== "idle" || !hdrState.sources.length) return;
  const base = hdrState.sources.find((s) => s.base) || hdrState.sources[0];
  p.status = "running";
  hdrRenderSide();
  try {
    const r = await Bus.request("hdr.preview.run", {
      collection: typeof openCollection !== "undefined" && openCollection ? openCollection.path : "",
      bracket: hdrState.bracketId,
      files: hdrState.sources.map((s) => s.path),
      base: base.path,
    });
    if (hdrState.preview !== p) return; // the screen was opened on another bracket meanwhile
    if (p.status !== "running") { // the screen was closed (or a merge began) while the ask was on its way: the task it started is not wanted (#848)
      if (r && r.task != null) Bus.request("task.cancel", { task: r.task }).catch(() => {});
      return;
    }
    p.task = r && r.task != null ? r.task : null;
    if (p.task == null) p.status = "failed";
  } catch (e) {
    if (hdrState.preview === p) p.status = "failed"; // the Base stays; the Merge button still works
  }
  if (hdrState.preview === p) hdrRenderSide();
}

/// Stop the preview that is being made (a merge is about to start, or another bracket is opening).
function hdrStopPreview() {
  const p = hdrState.preview;
  if (p.status === "running" && p.task != null) Bus.request("task.cancel", { task: p.task }).catch(() => {});
  p.status = p.status === "running" ? "idle" : p.status;
  reportVisibleWaits();
}

Bus.on("task/done", (p) => {
  const pv = hdrState.preview;
  if (!p || pv.status !== "running" || p.id !== pv.task) return;
  Object.assign(pv, { status: "done", image: String(p.detail || "") });
  // the screen opens on the Base; the preview takes its place unless a source was picked meanwhile
  const base = hdrState.sources.find((s) => s.base) || hdrState.sources[0];
  if (hdrState.merge.status === "idle" && base && hdrState.shown === base.path) hdrState.shown = HDR_PREVIEW_KEY;
  hdrRenderSources();
  hdrRenderMain();
  hdrRenderSide();
});
Bus.on("task/error", (p) => {
  const pv = hdrState.preview;
  if (!p || pv.status !== "running" || p.id !== pv.task) return;
  pv.status = p.detail === "cancelled" ? "idle" : "failed";
  hdrRenderSide();
});

/// Ask for the merge of the open bracket and follow its task.
async function hdrStartMerge() {
  const m = hdrState.merge;
  if (m.status === "running" || hdrState.running || !hdrState.sources.length) return; // one merge at a time, whichever bracket it is for (#848)
  const base = hdrState.sources.find((s) => s.base) || hdrState.sources[0];
  hdrStopPreview();
  const bracket = hdrState.bracketId;
  hdrState.merge = hdrNewMerge();
  hdrState.running = { bracket, task: null, by: null, title: base.filename || "", done: 0, total: 0 };
  hdrSyncMerge();
  hdrState.view = "photo";
  hdrRenderSide();
  // the record of THIS ask (the screen may have moved to another bracket before the answer: the record is the same one either way)
  const mine = () => (hdrState.running && hdrState.running.bracket === bracket && hdrState.running.task === null ? hdrState.running : null);
  try {
    const r = await Bus.request("hdr.merge.run", {
      collection: typeof openCollection !== "undefined" && openCollection ? openCollection.path : "",
      bracket,
      files: hdrState.sources.map((s) => s.path),
      base: base.path,
    });
    // An answer with no task is a start that did not happen: nothing would ever match or clear the record, and Merge would stay off for good
    // (Code Reviewer 2608). It fails like a refused start.
    if (!(r && r.task != null)) throw new Error("the merge did not start: no task was made");
    if (mine()) {
      Object.assign(hdrState.running, { task: r.task, by: r.by ? r.by : null });
      hdrSyncMerge();
    }
  } catch (e) {
    if (mine()) {
      hdrState.running = null; // it never started: nothing is running
      if (hdrState.bracketId === bracket) Object.assign(hdrState.merge, { status: "failed", message: HDR_WORDS.failed(String((e && e.message) || e)) });
    }
    hdrRenderSide();
  }
}

function hdrCancelMerge() {
  const m = hdrState.merge;
  if (m.status !== "running" || m.task == null) return;
  Bus.request("task.cancel", { task: m.task }).catch(() => {});
}

// The task's own facts: progress (a fifth at a time), then done with the file, or error.
/// The running merge's own facts: matched by task id, not by whichever bracket is open.
const hdrIsRunning = (p) => !!(p && hdrState.running && hdrState.running.task != null && p.id === hdrState.running.task);
/// (one function, so a bucket of progress messages repaints once)
function hdrPaintRunning() {
  if (!hdrRunningFor()) return;
  hdrSyncMerge();
  hdrRenderSide();
}
Bus.on("task/progress", (p) => {
  if (!hdrIsRunning(p)) return;
  Object.assign(hdrState.running, { done: p.done, total: p.total });
  if (hdrRunningFor()) Bus.afterBucket(hdrPaintRunning);
});
Bus.on("task/done", (p) => {
  if (!hdrIsRunning(p)) return;
  const was = { ...hdrState.running }; // (a copy: hdrState.running is a view of the store and reads null once it is cleared)
  hdrState.running = null;
  if (was.bracket !== hdrState.bracketId) { // its file is in that bracket's stack; the open screen is for another bracket and shows nothing of it
    hdrRenderSide();
    return;
  }
  const m = hdrState.merge;
  Object.assign(m, { status: "done", result: String(p.detail || ""), message: "" });
  hdrState.shown = m.result;
  hdrRenderSources();
  hdrRenderMain();
  hdrRenderSide();
  hdrFetchResult(m); // the picture is drawn at once; the merge's own answer names its file (file_leaf) and the names fill in when it arrives
});

/// What the screen shows beside the picture after a merge: the Problems picture and its shares
/// (`hdr.merge.get`, kept with the merge's recipe), and the name of the file it made.
async function hdrFetchResult(m) {
  if (!m.by) return;
  try {
    const r = await Bus.request("hdr.merge.get", { by: m.by });
    if (hdrState.merge !== m) return; // another merge was started meanwhile
    m.problems = r && r.problems ? r.problems : null;
    m.leaf = r && r.file_leaf ? r.file_leaf : null;
    hdrRenderSources();
    hdrRenderSide();
    hdrRenderMain();
  } catch (e) {
    // The picture is there; the Problems view just has nothing to show.
  }
}
Bus.on("task/error", (p) => {
  if (!hdrIsRunning(p)) return;
  const was = { ...hdrState.running }; // (a copy: hdrState.running is a view of the store and reads null once it is cleared)
  hdrState.running = null;
  if (was.bracket !== hdrState.bracketId) {
    hdrRenderSide();
    return;
  }
  const cancelled = p.detail === "cancelled";
  Object.assign(hdrState.merge, { status: cancelled ? "idle" : "failed", message: cancelled ? HDR_WORDS.cancelled : HDR_WORDS.failed(String(p.detail || "")) });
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
  hdrState.elig = hdrNewElig();
  // Opening a bracket starts from before any merge; one still running keeps running.
  // Opening a bracket starts from before any merge; the one that is running (for this bracket or another) is derived from hdrState.running (#848).
  hdrState.merge = hdrNewMerge();
  hdrSyncMerge();
  hdrState.view = "photo";
  hdrStopPreview();
  hdrState.preview = { status: "idle", task: null, image: null };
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
  const heading = HDR_WORDS.title(sources.find((s) => s.base)?.filename || sources[0].filename);
  setWindowTitle(heading);
  $("hdr-name").textContent = heading;
  hdrStartPreview();
  return true;
}

/// Back to the stack the screen was opened from.
function hdrClose() {
  hdrStopPreview(); // a preview still being made is cancelled: a late answer redraws a hidden screen (#848)
  const e = hdrState.elig;
  if (e.status === "opening" && e.task != null) {
    Bus.request("task.cancel", { task: e.task }).catch(() => {});
    Object.assign(e, { status: "idle", task: null });
  }
  showView("library");
  if (typeof setWindowTitle === "function" && typeof openCollection !== "undefined" && openCollection) setWindowTitle(openCollection.name);
}

// Esc leaves the screen like the Back button (the mouse's Back goes through goBack in library.js).
window.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || !onScreen("hdr")) return;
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

/// "Hide sources" (design 4.1): the picture takes the sources column's room.
function hdrSourcesToggleLabel() {
  const hidden = hdrEl().classList.contains("no-sources");
  const b = $("hdr-sources-toggle");
  b.textContent = hidden ? HDR_WORDS.showSources : HDR_WORDS.hideSources;
  b.setAttribute("aria-pressed", String(hidden));
}
$("hdr-sources-toggle").onclick = () => {
  hdrEl().classList.toggle("no-sources");
  hdrSourcesToggleLabel();
};
hdrSourcesToggleLabel();
$("hdr-back").onclick = () => hdrClose();
$("hdr-back").title = HDR_WORDS.backTitle;
$("hdr-back").textContent = HDR_WORDS.back;
$("hdr-merge").textContent = HDR_WORDS.merge;
$("hdr-merge").onclick = () => hdrStartMerge();
