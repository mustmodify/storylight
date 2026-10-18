// "Marked for change" (#747). JW, 2026-10-11: "when I select "auto fix" from a stack, the images that are to be fixed should show a
// dot in corner, call it the "marked for change" dot (presumably will be used again) that disappears when the operation is done."
//
// An operation that is about to change photos calls markForChange(paths, by) before it asks for the change and unmarkForChange(paths)
// when each photo's change has landed, or on any ending (a reply, an error, a cancel). Auto fix (presets.js autoRun) is the first
// user; a preset applied to a stack or a paste to the selection can call the same two functions with no change here.
//
// The marks are a set of path keys, painted onto every tile of the photo wherever it is drawn: the drawer's frames (level 2), the
// frame column (level 3), preview-view's picture, and a stack's card while any of its photos is marked. They are painted again after
// every layout and every card repaint, so a size change, a stack switch or the move to level 3 keeps them.

// loose-state: which photos are marked for change: data, VS8
const changeMarks = new Map(); // pathKey -> by (the operation's name, for the dot's title)

/// Mark photos `paths` as about to change, by the operation `by` ("Auto fix").
function markForChange(paths, by) {
  for (const p of paths || []) if (p) changeMarks.set(pathKey(p), by || "an operation");
  paintChangeDots();
}

/// The change landed for photos `paths` (or the operation ended): their dots go.
function unmarkForChange(paths) {
  let any = false;
  for (const p of paths || []) if (p && changeMarks.delete(pathKey(p))) any = true;
  if (any) paintChangeDots();
}

/// The operation that has `path` marked for change, or null.
const changeMarkOf = (path) => changeMarks.get(pathKey(path)) || null;

/// Put the dot on `el` (a tile) or take it off.
function setChangeDot(el, by) {
  let dot = el.querySelector(":scope > .change-dot");
  if (!by) {
    if (dot) dot.remove();
    return;
  }
  if (!dot) {
    dot = document.createElement("i");
    dot.className = "change-dot";
    el.appendChild(dot);
  }
  const title = `Marked for change: ${by}`;
  if (dot.title !== title) dot.title = title;
}

/// Paint the dots from the set: every tile of a marked photo, and a stack's card while any of its photos is marked.
function paintChangeDots(root = document) {
  root.querySelectorAll(".stack-loupe figure[data-path]").forEach((fig) => setChangeDot(fig, changeMarkOf(fig.dataset.path)));
  const pv = root.querySelector("#preview-view .pv-photo");
  if (pv) setChangeDot(pv, typeof previewView !== "undefined" && previewView ? changeMarkOf(previewView.path) : null);
  const cards = root.querySelectorAll("#library-body .grouping .stack");
  if (!cards.length) return;
  const byKey = new Map((typeof groupings !== "undefined" ? groupings : []).map((g) => [g.key, g]));
  cards.forEach((stack) => {
    const g = byKey.get(stack.closest(".grouping")?.dataset.key);
    const by = g && changeMarks.size ? (g.frames || []).map((f) => changeMarkOf(f.path)).find(Boolean) : null;
    setChangeDot(stack, by || null);
  });
}

// An edit written for a photo ends its mark (the develop.changed fact, one per photo).
if (window.Bus) window.Bus.on("develop.changed", (p) => p && p.path && unmarkForChange([p.path]));
