// "Auto color still coming" (#995). After an import, Auto color is read for every photo in the background and put on all of them in ONE change
// at the end, so a photo opened before then has none yet. The backend keeps which photos are still waiting (auto_pending.rs) and says every
// change as an `auto.pending` fact, {add: [paths], remove: [paths]}. This keeps the same set here and shows one quiet line on the photo that is
// open in Develop or in full view while it is in the set, so the picture changing under JW is no surprise.
//
// The line is one fixed element over the screen's bottom edge, so showing and hiding it moves nothing (the no-jump rule, #960). It goes when the
// photo's own Auto lands (the `develop.changed` fact for it, which also redraws the picture in place), when the backend says the photo is no
// longer waiting (skipped, or the task ended), or when the photo shown changes. The words are a placeholder until JW picks them (question store 232).
//
// A set of path keys (pathKey: the backend's canonical key). An overlap of two Auto tasks on one photo is not counted: the first to end clears it.

const AUTO_PENDING_WORDS = "Auto color still coming";

// The set and the timer are private to this closure (bookkeeping of one fact stream, not page state: nothing else reads or writes them), so they
// are not top-level variables; the functions below are the module's whole surface.
const { autoPendingHas, autoPendingCount, paintAutoPending } = (() => {
  const keys = new Set();
  let timer = null;

  /// The photo open in Develop or in full view, or null.
  function autoPendingOpenPath() {
    const st = SL.getState();
    if (st.view.screen === "develop") return typeof currentDevelopPath === "string" && currentDevelopPath ? currentDevelopPath : null;
    const f = st.view.library.full;
    return f && f.paths ? f.paths[f.index] || null : null;
  }

  /// Whether `path` is waiting for its Auto color.
  const autoPendingHas = (path) => !!path && keys.has(pathKey(path));

  /// Show the line when the open photo (or `openPath`, for a test) is waiting, hide it otherwise. It writes only when something changes.
  function paintAutoPending(openPath) {
    const path = openPath === undefined ? (keys.size ? autoPendingOpenPath() : null) : openPath;
    const show = autoPendingHas(path);
    let el = document.getElementById("auto-pending-line");
    if (!show) {
      if (el && !el.hidden) el.hidden = true;
      return;
    }
    if (!el) {
      el = document.createElement("div");
      el.id = "auto-pending-line";
      el.className = "auto-pending-line";
      el.setAttribute("role", "status");
      el.textContent = AUTO_PENDING_WORDS;
      document.body.appendChild(el);
    }
    if (el.hidden) el.hidden = false;
  }

  /// While anything waits, look at which photo is open a few times a second (the photo changes from many places: arrows, the filmstrip, Back);
  /// when nothing waits, stop looking.
  function autoPendingSync() {
    if (keys.size && timer === null) timer = setInterval(() => paintAutoPending(), 400);
    if (!keys.size && timer !== null) {
      clearInterval(timer);
      timer = null;
    }
    paintAutoPending();
  }

  if (window.Bus) {
    window.Bus.on("auto.pending", (p) => {
      if (!p) return;
      for (const x of p.add || []) keys.add(pathKey(x));
      for (const x of p.remove || []) keys.delete(pathKey(x));
      autoPendingSync();
    });
    // its Auto landed (or any edit did: either way nothing is coming for it)
    window.Bus.on("develop.changed", (p) => {
      if (p && p.path && keys.delete(pathKey(p.path))) autoPendingSync();
    });
  }

  // A page that was not there for the start (reloaded while the task runs) asks for what is waiting.
  try {
    Promise.resolve(invoke("auto_pending_list"))
      .then((list) => {
        if (!Array.isArray(list) || !list.length) return;
        for (const x of list) keys.add(pathKey(x));
        autoPendingSync();
      })
      .catch(() => {});
  } catch {}

  return { autoPendingHas, autoPendingCount: () => keys.size, paintAutoPending };
})();
