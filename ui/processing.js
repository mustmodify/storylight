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
// The words are a placeholder until JW picks them (question store): the label, the setting's name, and the x's name. They are here and nowhere else.

const PROCESSING_WORDS = {
  label: "Storylight is working on this photo", // PLACEHOLDER (JW to confirm)
  setting: "Show a cover while an agent works on a photo", // PLACEHOLDER (JW to confirm); Settings > Advanced
  close: "Close", // PLACEHOLDER (JW to confirm); the x's name
};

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
    el.innerHTML = `<img class="pc-img" alt="" draggable="false" hidden><div class="pc-label"></div><button type="button" class="pc-close"></button>`;
    el.querySelector(".pc-img").addEventListener("error", (e) => (e.target.hidden = true)); // no picture to blur: a plain dark cover with the label, never a blank
    el.querySelector(".pc-img").addEventListener("load", (e) => (e.target.hidden = false));
    const x = el.querySelector(".pc-close");
    x.textContent = "×";
    x.addEventListener("click", () => closeProcessing());
    document.body.appendChild(el);
    return el;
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
    el.querySelector(".pc-label").textContent = cover.label || PROCESSING_WORDS.label;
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
    cover = { path: f.path, label: f.label || null };
    if (fallback !== null) clearTimeout(fallback);
    fallback = setTimeout(clear, (Number(f.ttl_ms) || 120000) + FALLBACK_EXTRA_MS);
    if (follow === null) follow = setInterval(paintProcessing, FOLLOW_MS);
    paintProcessing();
  }

  if (window.Bus) window.Bus.on("processing.changed", processingFact);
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
