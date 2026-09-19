// The HDR merge screen, shell only (docs/design/hdr-merge.md section 4, hdr-merge-plan.md
// WP4 step 4a). "Merge HDR..." beside a bracket's badge in the open stack opens it: the
// bracket's mergeable raws in a column on the left (named by their EV offset from the Base),
// the picture beside them, and the sidebar on the right with three tabs. Nothing is
// computed here: the previews are the thumbnails the library already has, and the one
// Merge HDR button does nothing until step 4b (the merge task) gives it work.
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

const hdrState = { bracketId: null, sources: [], shown: null, tab: "auto", layout: "left", watching: false };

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

function hdrRenderSources() {
  const host = $("hdr-sources");
  host.innerHTML = hdrState.sources.map(hdrSourceHtml).join("");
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
  host.innerHTML = s ? `<img alt="${esc(s.filename)}" draggable="false" src="${esc(thumbSrc(s.path, 1024))}">` : "";
  hdrFitImages(host);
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
  $("hdr-panel").innerHTML = `<h3>${esc(t.name)}</h3><p>${esc(HDR_WORDS.automaticHelp)}</p>`;
  $("hdr-merge-note").textContent = HDR_WORDS.mergeNote;
}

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

$("hdr-back").onclick = () => hdrClose();
$("hdr-back").title = HDR_WORDS.backTitle;
$("hdr-back").textContent = HDR_WORDS.back;
$("hdr-merge").textContent = HDR_WORDS.merge;
