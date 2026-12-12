// The "processing" cover (#939). While an agent works on a photo it can ask for a cover: the photo blurred, a label over its middle, an x to close
// it. The backend keeps the one cover and says every change as a `processing.changed` fact, {path, label, gen, ttl_ms} (path null = none; one
// fact at every call of the agent, so a renewal re-arms the fallback below). The cover is ONE fixed element laid over the box of the photo where
// it is shown large (Develop, full-view, preview-view): a blurred copy of its thumbnail, not the live picture, so no view needs the renderer.
//
// In Develop the photo is a native window above the page, which no page element can cover: while the cover is up the native window steps aside
// (a zero rectangle, the way overlays do it) and the cover stands where it was. Every way the cover can end goes through ONE function, `hide`,
// which gives the native window back; the rectangle it gets back is the placeholder's own (a placeholder resized under the cover comes back at
// its new size), never one remembered.
//
// It never sticks: the backend's watchdog clears it two minutes after the agent's last call; this page clears it itself 5 s after that; leaving the
// photo hides it (it comes back with the photo while it is still wanted); the x, Esc, the setting turned off and the agent's end all clear it.
// It never blocks: the element takes no clicks except the x, and Esc is the cover's only while it is shown (it is one of the floating things
// `closeTopOverlay` in main.js closes first, by the page's one rule for Esc, #847).
//
// The words (settled by the Tech Lead, 2026-11-29, after JW 282): the label, the setting's name, and the x's name. They are here and nowhere else.
//
// #1029 S4: the label is the TITLE of the status card the cover now holds (owner "cover", drawn by StatusCard.coverCard in the middle of the cover),
// and every call the agent makes on this photo is a row on it (a `processing.step` fact: running, then done or failed), worded by the table below.

const PROCESSING_WORDS = {
  label: "Storylight is working on this photo",
  setting: "Show a cover while an agent works on a photo", // Settings > Advanced
  close: "Close", // the x's name
};

// What each agent tool is called on the card (Tech Lead, store 232). A new tool's words are one line here; a command with no line reads as its row's
// title with any trailing "…" taken off, and anything else reads "Working on it".
const PROCESSING_STEP_WORDS = {
  frame_render: "Looking at the photo",
  frame_metrics_get: "Measuring sharpness and exposure",
  frame_analysis_get: "Finding what's in the photo",
  histogram_get: "Checking the brightness levels",
  crop_get: "Checking the crop",
  sheet_get: "Laying out a contact sheet",
  develop_set: "Adjusting the edit",
  develop_auto_run: "Auto-adjusting the photo",
  develop_wb_eyedropper_run: "Setting the white balance",
  develop_mask_add: "Adding a mask",
  develop_look_run: "Applying a look",
  develop_remove_run: "Removing spots",
  stack_set: "Rearranging the stack",
  hdr_merge_run: "Merging the HDR",
  photo_export_run: "Exporting the photo",
};
function processingStepWords(tool) {
  if (PROCESSING_STEP_WORDS[tool]) return PROCESSING_STEP_WORDS[tool];
  const reg = typeof palette !== "undefined" && palette.registry;
  if (reg) {
    for (const c of reg.values()) {
      if (String(c.id).replace(/\./g, "_") === tool && c.label) return String(c.label).replace(/\s*…$/, "");
    }
  }
  return "Working on it";
}

// The cover's state is private to this closure (bookkeeping of one fact stream, not page state: nothing else reads or writes it).
const { processingShown, processingUp, paintProcessing, closeProcessing, processingFact } = (() => {
  const FALLBACK_EXTRA_MS = 5000; // the page clears itself this long after the backend's own two minutes
  const FOLLOW_MS = 400; // while a cover is wanted: how often to look at which photo is open
  let cover = null; // {path, label} while the agent wants one
  let fallback = null;
  let follow = null;
  let develop = false; // the native photo window has been put aside for the cover
  let watch = null; // ResizeObserver on the photo's box
  let watched = null;
  let shownKind = null;

  const key = (p) => (typeof pathKey === "function" ? pathKey(p || "") : p || "");

  /// Where the wanted photo is shown large now: {kind, el}, or null (it is not in front, or in a small place).
  function target() {
    if (!cover) return null;
    const k = key(cover.path);
    const st = SL.getState();
    const full = st.view.library.full;
    if (full && full.paths && key(full.paths[full.index]) === k) {
      const el = document.getElementById("fullview");
      return el ? { kind: "full", el } : null;
    }
    if (st.view.screen === "develop" && typeof currentDevelopPath === "string" && key(currentDevelopPath) === k) return { kind: "develop", el: viewportEl };
    if (st.view.screen === "library" && typeof previewViewIsOpen === "function" && previewViewIsOpen() && key(previewView.path) === k) {
      const el = document.querySelector("#preview-view .pv-photo");
      return el && el.getBoundingClientRect().width > 0 ? { kind: "preview", el } : null;
    }
    return null;
  }

  function coverEl() {
    let el = document.getElementById("processing-cover-layer");
    if (el) return el;
    el = document.createElement("div");
    el.id = "processing-cover-layer";
    el.className = "processing-cover";
    el.setAttribute("role", "status");
    el.hidden = true;
    el.dataset.ownPicture = "1"; // it brings its own picture of the photo: Develop asks the renderer for no still
    el.innerHTML = `<img class="pc-img" alt="" draggable="false" hidden><button type="button" class="pc-close"></button>`;
    el.querySelector(".pc-img").addEventListener("error", (e) => (e.target.hidden = true)); // no picture to blur: a plain dark cover with the label, never a blank
    el.querySelector(".pc-img").addEventListener("load", (e) => (e.target.hidden = false));
    const x = el.querySelector(".pc-close");
    x.textContent = "×";
    x.addEventListener("click", () => closeProcessing());
    document.body.appendChild(el);
    StatusCard.coverCard(el); // the card sits in the cover, over the picture
    return el;
  }

  /// The model's entries for the cover (owner "cover"): the title (the agent's label, or ours) and one row per agent call, in order.
  const steps = new Map(); // fact id -> entry fields
  function say() {
    if (!cover) return StatusModel.sync("cover", []);
    const list = [{ id: "cover:title", kind: "task", photo: cover.path, text: cover.label || PROCESSING_WORDS.label, state: "running", started: null }];
    for (const [id, s] of steps) list.push({ id: `cover:step:${id}`, kind: "step", photo: cover.path, text: s.text, state: s.state, started: s.started, done: s.done });
    StatusModel.sync("cover", list);
  }
  /// A `processing.step` fact: one row per call, ticked when it ends.
  function stepFact(f) {
    if (!f || !cover || key(f.path) !== key(cover.path)) return;
    const was = steps.get(f.id);
    const now = Date.now();
    steps.set(f.id, { text: processingStepWords(f.tool), state: f.state, started: was ? was.started : now, done: f.state === "running" ? null : now });
    if (steps.size > 40) steps.delete(steps.keys().next().value); // a long job keeps the latest rows only
    say();
  }

  /// THE way the cover comes off the screen, for every reason: it is hidden, the native photo window is given back (to the placeholder's own
  /// rectangle), the box watcher is gone. Safe to call at any time.
  function hide() {
    const el = document.getElementById("processing-cover-layer");
    if (el && !el.hidden) el.hidden = true;
    if (develop) {
      develop = false;
      suspendViewportForOverlay(false, "processing");
    }
    shownKind = null;
    if (watch) {
      watch.disconnect();
      watched = null;
    }
  }

  function show(t) {
    const el = coverEl();
    const r = t.el.getBoundingClientRect();
    el.style.left = `${r.left}px`;
    el.style.top = `${r.top}px`;
    el.style.width = `${r.width}px`;
    el.style.height = `${r.height}px`;
    const x = el.querySelector(".pc-close");
    x.title = PROCESSING_WORDS.close;
    x.setAttribute("aria-label", PROCESSING_WORDS.close);
    const img = el.querySelector(".pc-img");
    const src = thumbSrc(cover.path, 1024, true); // the blurred copy of the thumbnail the app already keeps
    if (img.dataset.src !== src) {
      img.dataset.src = src;
      img.hidden = true; // until it arrives
      img.src = src;
    }
    shownKind = t.kind;
    el.hidden = false;
    if (t.kind === "develop") {
      if (!develop) {
        develop = true;
        suspendViewportForOverlay(true, "processing", el);
      }
    } else if (develop) {
      develop = false;
      suspendViewportForOverlay(false, "processing");
    }
    if (typeof ResizeObserver !== "undefined" && watched !== t.el) {
      // painted on the next frame, not inside the observer's own delivery: a callback that changes layout there is the "ResizeObserver loop" error
      if (!watch) watch = new ResizeObserver(() => requestAnimationFrame(() => paintProcessing()));
      watch.disconnect();
      watch.observe(t.el);
      watched = t.el;
    }
  }

  /// Draw the cover where the wanted photo is, or take it off the screen. Cheap when nothing changed.
  function paintProcessing() {
    const on = typeof settings === "undefined" || !settings || settings.processing_cover !== false;
    const t = on ? target() : null;
    if (t) show(t);
    else hide();
  }

  /// Everything about the cover ends: the state, the timers, and what is on the screen.
  function clear() {
    cover = null;
    steps.clear();
    say();
    if (fallback !== null) clearTimeout(fallback);
    fallback = null;
    if (follow !== null) clearInterval(follow);
    follow = null;
    hide();
  }

  /// The person's x or Esc: the cover goes at once, and the backend is told so the agent's next call hears of it.
  function closeProcessing() {
    clear();
    try {
      Promise.resolve(invoke("processing_close")).catch(() => {});
    } catch {}
  }

  /// A `processing.changed` fact (or the answer of a page that was reloaded under one).
  function processingFact(f) {
    if (!f || !f.path) return clear();
    if (!cover || key(cover.path) !== key(f.path)) steps.clear(); // another photo: its own rows
    cover = { path: f.path, label: f.label || null };
    say();
    if (fallback !== null) clearTimeout(fallback);
    fallback = setTimeout(clear, (Number(f.ttl_ms) || 120000) + FALLBACK_EXTRA_MS);
    if (follow === null) follow = setInterval(paintProcessing, FOLLOW_MS);
    paintProcessing();
  }

  if (window.Bus) window.Bus.on("processing.changed", processingFact);
  if (window.Bus) window.Bus.on("processing.step", stepFact);
  const label = document.getElementById("processing-cover-label");
  if (label) label.textContent = PROCESSING_WORDS.setting;
  // A page that was not there for the start (reloaded while a cover is up) asks for it.
  try {
    Promise.resolve(invoke("processing_current")).then(processingFact).catch(() => {});
  } catch {}

  return {
    processingShown: () => shownKind,
    processingUp: () => !!cover,
    paintProcessing,
    closeProcessing,
    processingFact,
  };
})();
