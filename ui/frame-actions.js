// --- right-click actions on a frame selection --------------------------

function hideFrameMenu() {
  const m = $("frame-menu");
  if (m) m.remove();
}

/// One item of the right-click menus: a rule, a heading (the Remove group's), or a button (a sub-item is indented, one that cannot be used
/// yet is off and says why).
function ctxItemHtml(it) {
  if (it.sep) return `<div class="ctx-sep"></div>`;
  if (it.head) return `<div class="ctx-head">${esc(it.label)}</div>`;
  const key = it.key ? `<span class="ctx-key">${esc(it.key)}</span>` : "";
  return `<button class="menu-item${it.sub ? " ctx-sub" : ""}" data-mact="${it.act}"${it.disabled ? " disabled" : ""}${it.title ? ` title="${esc(it.title)}"` : ""}>${esc(it.label)}${key}</button>`;
}

/// The Remove group of both menus (#859): a heading and its two choices.
function removeMenuItems(n) {
  return [
    { sep: true },
    { head: true, label: "Remove" },
    { sub: true, label: `Remove ${plural(n, "photo")} from Storylight…`, act: "remove", title: "The files stay on disk; undo puts the photos back" },
    { sub: true, label: `Delete ${plural(n, "photo")} from disk…`, act: "delete", title: "The files go to a holding folder for 30 minutes (undo brings them back), then to the Recycle Bin" },
  ];
}

/// The file names of the photos in the open stack's drawer; null when no stack is open, or when it is the derived Grid view.
function openStackFiles() {
  if (!stackOpen() || gridViewOpen() || !openLoupeG) return null;
  return openLoupeG.frames.map((f) => f.filename);
}

/// Paint after photos left (or came back to) the open collection and `groupings` has been read again: the open stack stays open and shows what is left of it
/// (found by its photos, since its key can change); it closes, and the stack column stays, only when none of its photos is left (#876: nothing done in the
/// open-stack view closes the stack while the stack exists). `was` is openStackFiles() from before; null means no stack was open.
function paintKeepingOpenStack(was) {
  if (!was) {
    openGrouping = null;
    renderCollection();
    return;
  }
  const left = was.filter((fn) => groupings.some((x) => x.frames.some((f) => f.filename === fn)));
  refreshLoupeAfterMove(left, [], null);
}

/// The frames of the open collection called `files` (filenames), as the dialog and the request need them.
function framesNamed(files) {
  const want = new Set(files.map((f) => f.toLowerCase()));
  const out = [];
  for (const g of groupings) for (const f of g.frames) if (want.has(f.filename.toLowerCase())) out.push(f);
  return out;
}

/// Remove photos (filenames in the open collection) from Storylight, their files untouched (#859): ask first, then one request and one undo
/// step; the collection is read again, so they are gone from the grid and the drawer at once. `afterRemove` clears whatever selection named them.
async function removeFromStorylight(files, afterRemove) {
  if (!openCollection || !files.length) return false;
  const frames = framesNamed(files);
  if (!frames.length) return false;
  const path = openCollection.path; // the user may leave while it runs
  if (!(await confirmRemoval(frames, path))) return false;
  removeFromStorylight.own++; // this page's own removals in flight: its own fact is not a reason to read again
  try {
    await Bus.request("photo.remove.run", { collection: path, files: frames.map((f) => f.filename) });
    if (afterRemove) afterRemove();
    if (openCollection && samePath(openCollection.path, path)) {
      groupings = await readAfterMove(path);
      paintKeepingOpenStack(openStackFiles());
    }
    return true;
  } catch (e) {
    alert(`Could not remove these photos: ${e}`);
    return false;
  } finally {
    removeFromStorylight.own--;
  }
}

removeFromStorylight.own = 0;
/// Delete photos (filenames in the open collection) from disk (#859): ask first, then one request and one undo step. The files are held for
/// 30 minutes (undo brings them back) and then go to the Recycle Bin; a file the app skipped is named.
async function deleteFromDisk(files, afterRemove) {
  if (!openCollection || !files.length) return false;
  const frames = framesNamed(files);
  if (!frames.length) return false;
  const path = openCollection.path;
  if (!(await confirmRemoval(frames, path, "delete"))) return false;
  // (#918: a counter here, ownRemovals, was never declared and nothing read it, so this threw before it deleted.)
  try {
    const r = await Bus.request("photo.delete.run", { collection: path, files: frames.map((f) => f.filename) });
    if (afterRemove) afterRemove();
    if (openCollection && samePath(openCollection.path, path)) {
      groupings = await readAfterMove(path);
      paintKeepingOpenStack(openStackFiles());
    }
    const skipped = (r && r.skipped) || [];
    if (skipped.length) alert(`Not deleted: ${skipped.map((s) => `${s.file} (${s.why})`).join("; ")}`);
    return true;
  } catch (e) {
    alert(`Could not delete these photos: ${e}`);
    return false;
  }
}

// Photos removed from Storylight, or put back by an undo, from anywhere but this page's own removal (Ctrl+Z, Ctrl+Y): the open collection
// is read again (#859). The page's own removal repaints itself when it ends.
if (window.Bus) window.Bus.on("photo.remove.changed", (p) => {
  if (removeFromStorylight.own > 0 || !p || !onScreen("library") || !openCollection || !samePath(p.collection, openCollection.path)) return;
  const here = openCollection.path;
  readAfterMove(here).then((g) => {
    if (!openCollection || !samePath(openCollection.path, here)) return; // the user left while it read
    groupings = g;
    paintKeepingOpenStack(openStackFiles());
  }).catch(() => {});
});

/// The menus' and the palette's "Copy file path" (#916): what the clipboard gets (one path per line: each as the platform writes it, which the backend says,
/// the page keeps no such rule) and the item's words. `offline` is the collection's own flag: a file that is not there still copies its path, and the item says so.
async function copyPathText(paths) {
  const r = await Bus.request("photo.path.shown.get", { paths });
  const shown = (r && r.shown) || {};
  return paths.map((p) => shown[p] || p).join("\n");
}
function copyPathLabel(n, offline) {
  return `${n === 1 ? "Copy file path" : `Copy ${n} file paths`}${offline ? " (offline)" : ""}`;
}
/// Copy `paths` (full paths, one per line) or, with `folder`, the one folder path. A toast says what was copied.
async function copyPathsToClipboard(paths, { folder = false } = {}) {
  if (!paths.length) return;
  try {
    await navigator.clipboard.writeText(await copyPathText(paths));
    showKeyHint(folder ? "Copied folder path" : paths.length === 1 ? "Copied path" : `Copied ${paths.length} paths`);
  } catch (e) {
    showKeyHint(`Couldn't copy: ${String(e).replace(/^Error: /, "")}`);
    slog(`copy path failed: ${e}`, "warn");
  }
}
/// The paths of the photos the drawer's selection names, in the drawer's order (#916).
function drawerSelectedPaths() {
  const every = openLoupeG ? openLoupeG.frames : loupeFrames;
  return every.filter((f) => frameSelection.has(f.filename)).map((f) => f.path);
}
/// The paths of the photos an action on the grid's selection takes, each stack's cover first (#916): the picked photos that are shown now (#1042).
function gridSelectedPaths() {
  return selectedPhotoPaths({ coverFirst: true });
}

/// "Copy image" (#1187), in every menu on one photo, above "Copy file path", with Ctrl+C's key: it copies what Ctrl+C would, the same way.
/// `what` is photoToCopy's shape: { path }, or { many: true } for several (the row is off and says why).
function copyImageItem(what) {
  return { label: "Copy image", act: "copyimage", key: keyLabel((KEYMAP.photoCopy || [""])[0] || ""), disabled: !what.path, title: what.many ? "Select one photo to copy" : "" };
}
function wireCopyImage(menu, what) {
  const b = menu.querySelector('[data-mact="copyimage"]');
  if (b) b.onclick = () => { hideFrameMenu(); copyPhotoToClipboard({ path: what.path }); };
}

// The web view's own menu never shows (#1187: its "Copy image" copied nothing and said nothing), except in a text field or on selected text, where its
// Cut, Copy and Paste are wanted; there the page's own menus stay away too. In developer mode Shift + right-click is the web view's, for its Inspect.
const TEXT_FIELD = "textarea, [contenteditable]:not([contenteditable=false]), input:not([type=checkbox]):not([type=radio]):not([type=range]):not([type=button]):not([type=submit]):not([type=color])";
function nativeMenuWanted(e) {
  const t = e.target;
  if (t.closest && t.closest(TEXT_FIELD)) return true;
  const sel = window.getSelection && window.getSelection();
  if (!sel || sel.isCollapsed || !String(sel).trim() || (t.matches && t.matches("img"))) return false;
  return [...Array(sel.rangeCount).keys()].some((i) => [...sel.getRangeAt(i).getClientRects()].some((r) => e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom));
}
window.addEventListener("contextmenu", (e) => {
  if ((devModeOn && e.shiftKey) || nativeMenuWanted(e)) return e.stopPropagation();
  e.preventDefault();
}, true);

/// A short right-click menu on one photo or folder (#916): the preview-view's and full-view's photo and the Collections view's photos (Copy image,
/// Copy file path), "Copy folder path" on its collection cards. It is the #frame-menu node, so it is dismissed as the others are.
function showPathMenu(x, y, { paths, folder = false, offline = false, rotate = false }) {
  hideFrameMenu();
  const menu = document.createElement("div");
  menu.id = "frame-menu";
  menu.className = "ctx-menu";
  const label = folder ? `Copy folder path${offline ? " (offline)" : ""}` : copyPathLabel(paths.length, offline);
  const what = folder ? null : { path: paths[0] };
  menu.innerHTML = [...(what ? [copyImageItem(what)] : []), { label, act: "copypath" }, ...(rotate ? [{ sep: true }, ...rotateMenuItems(paths.length, offline)] : [])].map(ctxItemHtml).join("");
  document.body.appendChild(menu);
  placePopup(menu, { x, y });
  menu.querySelector('[data-mact="copypath"]').onclick = () => { hideFrameMenu(); copyPathsToClipboard(paths, { folder }); };
  if (what) wireCopyImage(menu, what);
  wireRotateMenu(menu, paths);
}

/// What "copy path" copies (#916): the selection (selected photos, else the photos of the selected stacks), else the photo preview-view shows, else
/// the focused photo.
function copyPathTargets() {
  const sel = drawerSelectedPaths();
  if (sel.length) return sel;
  const grid = gridSelectedPaths();
  if (grid.length) return grid;
  if (typeof previewView !== "undefined" && previewView) return [previewView.path];
  const every = openLoupeG ? openLoupeG.frames : loupeFrames;
  const f = focusFile ? every.find((x) => x.filename === focusFile) : null;
  return f ? [f.path] : [];
}

function showFrameMenu(x, y, g) {
  hideFrameMenu();
  const n = frameSelection.size;
  const files = [...frameSelection];
  const menu = document.createElement("div");
  menu.id = "frame-menu";
  menu.className = "ctx-menu";
  const synth = gridViewOpen(); // no "New stack from these" in the Grid view: it is not a stack (#839)
  const picked = drawerSelectedPaths();
  const what = picked.length === 1 ? { path: picked[0] } : { many: picked.length > 1 };
  const items = [
    ...(synth ? [] : [{ label: `New stack from ${n} photo${n === 1 ? "" : "s"}`, act: "stack" }]),
    { label: `Move ${n} photo${n === 1 ? "" : "s"} to a new collection…`, act: "collection" },
    { label: shortlistMenuLabel(drawerLabelPaths()), act: "shortlist" },
    copyImageItem(what),
    { label: copyPathLabel(n, openCollection && openCollection.offline), act: "copypath" },
    { label: `Export ${plural(n, "photo")}…`, act: "export" }, // #1043
    { sep: true },
    ...rotateMenuItems(rotateTargets("stack").length, rotateOffline()),
    { sep: true },
    { label: n === 1 ? "Edit this photo" : "Edit first selected", act: "edit" },
    { label: "Clear selection", act: "clear" },
    ...removeMenuItems(n),
  ];
  menu.innerHTML = items.map(ctxItemHtml).join("");
  document.body.appendChild(menu);
  placePopup(menu, { x, y });

  wireCopyImage(menu, what);
  const mkStack = menu.querySelector('[data-mact="stack"]');
  if (mkStack) mkStack.onclick = async () => {
    hideFrameMenu();
    try {
      // Create a stack from the selection; exclusive membership pulls these
      // frames out of whatever stacks they were in.
      const was = openStackFiles();
      await stackUpdate({ uuid: null, images: files, keepLoupe: !!was });
      clearFrameSelection();
      if (was) refreshLoupeAfterMove(was.filter((fn) => !files.includes(fn)), [], null); // what is left of the open stack stays open (#876)
      else openGrouping = null;
    } catch (e) {
      alert(`Could not create stack: ${e}`);
      renderCollection(stackOpen());
    }
  };
  wireRotateMenu(menu, rotateTargets("stack"));
  menu.querySelector('[data-mact="shortlist"]').onclick = () => { hideFrameMenu(); applyShortlist(); };
  menu.querySelector('[data-mact="copypath"]').onclick = () => { hideFrameMenu(); copyPathsToClipboard(drawerSelectedPaths()); };
  menu.querySelector('[data-mact="export"]').onclick = () => { hideFrameMenu(); openExportScreen("selected"); };
  menu.querySelector('[data-mact="collection"]').onclick = () => {
    hideFrameMenu();
    moveToNewCollection(files, clearFrameSelection);
  };
  menu.querySelector('[data-mact="remove"]').onclick = () => {
    hideFrameMenu();
    removeFromStorylight(files, clearFrameSelection);
  };
  menu.querySelector('[data-mact="delete"]').onclick = () => {
    hideFrameMenu();
    deleteFromDisk(files, clearFrameSelection);
  };
  menu.querySelector('[data-mact="edit"]').onclick = () => {
    hideFrameMenu();
    const first = g.frames.find((f) => frameSelection.has(f.filename)) || g.frames[0];
    openInDevelop(first.path, g);
  };
  menu.querySelector('[data-mact="clear"]').onclick = () => {
    hideFrameMenu();
    clearFrameSelection();
    // in place: the drawer stays and the grid is not rebuilt (LIB-80)
    const panel = stackOpen() ? document.querySelector(".stack-loupe .frame-panel") : null;
    if (panel) paintFrameSelection(panel);
    else renderCollection();
  };
}

/// Drill down into a card (double-click, Enter): a real stack flies open into the loupe. A single-image "stack" has nothing to cull inside
/// a drawer, so its photo opens in full-view, stepping through the collection's photos (#928; it opened Develop before, #129).
function drillIntoCard(g, stackEl) {
  if (g.count === 1 && g.frames[0]) {
    if (!openSingleInFullView(g)) openInDevelop(g.frames[0].path, g);
    return;
  }
  expandStack(g, stackEl);
}

/// Move these frames (file names within the open collection) into a new collection the user names: the drawer's
/// frame menu and the grid's menu both come here (#717), one action with one name prompt. `afterMove` runs once the
/// files have moved, to clear whatever selection named them.
async function moveToNewCollection(files, afterMove) {
  const n = files.length;
  const name = await askName(`Name the new collection (${n} photos):`, "");
  if (!name || !name.trim()) return;
  const path = openCollection.path; // the user may leave while the move runs
  // The photos the Filter hides stay (#1042); said so a stack whose shown photos all leave keeps its name (#1178).
  const hidden = [];
  for (const g of groupings) for (const f of g.frames || []) if (!framePassesFilter(flagFilter, f.path)) hidden.push(f.filename);
  ownMoves++; // its own fact is not a reason to read again: this repaints itself below
  try {
    // One request, one history step (#485): `photo.collection.set` with a name and no `to` makes the collection; Ctrl+Z moves them back
    const reply = await Bus.request("photo.collection.set", { from: path, files, name: name.trim(), ...(hidden.length ? { hidden } : {}) });
    const c = reply.collection;
    if (afterMove) afterMove();
    // The frames left this collection; refresh it if it is still the one open.
    if (openCollection && openCollection.path === path) {
      groupings = await readAfterMove(path);
      paintKeepingOpenStack(openStackFiles());
    }
    const skipped = files.length - c.count; // an earlier move out of this folder took them
    alert(
      `Moved ${c.count} photos to “${c.name}”.` +
        (skipped > 0 ? ` (${skipped} of ${files.length} had already been moved by an earlier move.)` : "")
    );
  } catch (e) {
    alert(`Could not create collection: ${e}`);
  } finally {
    ownMoves--;
  }
}

/// The file names of the photos an action on the grid's selection takes (the picked photos shown now, #1042), in the grid's order: what the grid menu moves (#717).
function gridSelectedFiles() {
  const take = new Set(selectedPhotoPaths().map(lcPath));
  const files = [];
  for (const g of groupings) for (const f of g.frames) if (take.has(lcPath(f.path))) files.push(f.filename);
  return files;
}

/// The collection after frames moved out of it: its stored stacks, read as they
/// are. A scan would re-cluster the folder and break its draft stacks up into
/// loose photos for good. A folder with nothing stored (every frame moved, or
/// never scanned) falls back to a scan.
async function readAfterMove(path) {
  const stored = await invoke("library_open", { path });
  if (stored && stored.length) return stored;
  return invoke("library_scan", { path, params: stackingParams });
}

// Dismiss the menu on any outside click or Escape.
window.addEventListener("pointerdown", (e) => {
  const m = $("frame-menu");
  if (m && !m.contains(e.target)) hideFrameMenu();
});
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape") hideFrameMenu();
});

// --- dragging a frame selection ----------------------------------------

/// Drag selected frames: drop on another stack to add them to that stack, or on
/// empty space to make a new stack. Pointer-driven for the same reason stacks are.
// The frame drag in progress (past its 8 px threshold), if any: { fig, ghost, ... }.
// While one is live the drawer is not repainted: replacing the panel removes the
// figure that holds the pointer capture, its release handler never runs, and the
// ghost stays on screen for good (#318). A repaint that arrives meanwhile waits.
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let frameDragLive = null;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let drawerRepaintWaiting = false;

/// Do the drawer repaint that waited for a frame drag to end.
function settleDrawerRepaint() {
  if (!drawerRepaintWaiting) return;
  drawerRepaintWaiting = false;
  reorderOpenDrawer();
}

function wireFrameDrag(fig, g0, panel) {
  const gNow = () => drawerG() || g0; // the drawer's stack as it is when the handler runs: its figures are kept across a re-sort
  let st = null;
  fig.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault(); // suppress native image drag / text selection
    if (gridViewOpen()) return; // the Grid view has no stacks to drop a photo on: nothing is dragged (#839)
    st = { x: e.clientX, y: e.clientY, moved: false, ghost: null, target: null, pid: e.pointerId };
  });
  fig.addEventListener("pointermove", (e) => {
    if (!st) return;
    if (!st.moved && Math.hypot(e.clientX - st.x, e.clientY - st.y) < 8) return;
    if (!st.moved) {
      st.moved = true;
      // If dragging an unselected frame, select just it.
      if (!frameSelection.has(fig.dataset.file)) {
        frameSelection = new Set([fig.dataset.file]);
        frameAnchor = fig.dataset.file;
        paintFrameSelection(panel);
      }
      st.files = [...frameSelection]; // the gesture keeps what it is dragging: a fact that changes the stack, or the selection, mid-drag does not change it
      try {
        fig.setPointerCapture(st.pid);
      } catch (_) {}
      const ghost = document.createElement("div");
      ghost.className = "drag-ghost frame-ghost";
      ghost.textContent = `${frameSelection.size} photo${frameSelection.size === 1 ? "" : "s"}`;
      document.body.appendChild(ghost);
      st.ghost = ghost;
      st.fig = fig;
      frameDragLive = st;
    }
    st.ghost.style.left = `${e.clientX + 8}px`;
    st.ghost.style.top = `${e.clientY + 8}px`;
    st.ghost.style.display = "none";
    const under = document.elementFromPoint(e.clientX, e.clientY);
    st.ghost.style.display = "";
    const stack = under && under.closest ? under.closest(".stack") : null;
    if (st.target && st.target !== stack) st.target.classList.remove("drop-target");
    if (stack) stack.classList.add("drop-target");
    if (st.target !== stack) {
      // decided once per target, from the shapes the grid already knows
      const dest = stack && groupingOfCard(stack.closest(".grouping"));
      const mine = gNow();
      st.mixes = !!dest && dest.key !== mine.key && mixesOrientations(stackOrientations({ frames: mine.frames.filter((f) => st.files.includes(f.filename)) }), stackOrientations(dest));
    }
    st.target = stack;
    showOrientWarning(st.mixes, e.clientX, e.clientY);
  });
  const finish = async (ev) => {
    if (!st) return;
    const s = st;
    st = null;
    if (frameDragLive === s) frameDragLive = null;
    try { fig.releasePointerCapture(s.pid); } catch {}
    if (s.ghost) s.ghost.remove();
    if (s.target) s.target.classList.remove("drop-target");
    showOrientWarning(false);
    if (!s.moved) return; // a plain click; handled by the click listener
    if (ev && ev.type === "pointercancel") {
      settleDrawerRepaint(); // the drag was taken away, not let go: nothing is dropped (#1153)
      return;
    }
    // Released inside the drawer, over its own frames: a short drag while selecting,
    // not a drop on empty space. Nothing to do (#320).
    if (ev && ev.type === "pointerup" && document.elementFromPoint(ev.clientX, ev.clientY)?.closest(".stack-loupe")) {
      settleDrawerRepaint();
      return;
    }
    drawerRepaintWaiting = false; // a drop rebuilds the drawer itself

    const path = openCollection.path; // the collection this drop was made in, kept across the awaits (#303)
    const files = s.files || [...frameSelection];
    // Dropped on a different stack from inside the open drawer: capture what
    // we need to keep the drawer open and fly the moved frame(s) into place,
    // BEFORE the invoke — positions are only valid pre-move.
    const destCard = s.target && s.target.closest(".grouping");
    const destKey = destCard?.dataset.key;
    const dest = groupingOfCard(destCard);
    const movingWithinDrawer = s.target && (!dest || dest.key !== gNow().key);
    let movedRects = null;
    let targetRect = null;
    if (movingWithinDrawer) {
      targetRect = s.target.getBoundingClientRect();
      movedRects = files
        .map((file) => {
          const f = panel.querySelector(`figure[data-file="${CSS.escape(file)}"]`);
          if (!f) return null;
          const r = f.getBoundingClientRect();
          const img = f.querySelector("img");
          return { left: r.left, top: r.top, width: r.width, height: r.height, src: img && img.src };
        })
        .filter(Boolean);
    }

    const was = gNow().frames.map((f) => f.filename);
    let keep = was; // what the open stack still holds after the drop (#876: it stays open unless it is empty)
    const release = await holdBackground(path); // the user's move preempts the scan
    try {
      if (s.target) {
        // Dropped on a stack: add these frames to that stack. Exclusive
        // membership pulls them out of the stack they came from.
        if (!dest) {
          // The stack under the pointer is gone (a streamed partial merged it away):
          // say so rather than close the drawer as if the drop had worked (#319).
          slog(`drop on ${destKey}: that stack no longer exists; nothing moved`, "warn");
          alert("That stack changed while you were dragging; nothing was moved. Try the drop again.");
          return;
        }
        if (dest.key !== gNow().key) {
          const union = Array.from(new Set([...dest.frames.map((f) => f.filename), ...files]));
          const r = await stackRequest({ path, uuid: dest.uuid || null, images: union });
          if (!adoptStacks(path, r)) return; // the user moved on: not painted into the collection now open
          const remainingFilenames = gNow().frames.map((f) => f.filename).filter((fn) => !files.includes(fn));
          refreshLoupeAfterMove(remainingFilenames, movedRects, targetRect);
          return;
        }
      } else {
        // Dropped on empty space: a new stack of just these frames.
        const r = await stackRequest({ path, uuid: null, images: files });
        if (!adoptStacks(path, r)) return;
        keep = was.filter((fn) => !files.includes(fn));
      }
      clearFrameSelection();
    } catch (e) {
      alert(`Could not update stacks: ${e}`);
    } finally {
      release();
    }
    refreshLoupeAfterMove(keep, [], null);
  };
  fig.addEventListener("pointerup", finish);
  fig.addEventListener("pointercancel", finish);
}

/// The grouping a rendered card stands for: by its key, else by the frames the card
/// holds. A streamed partial re-keys a draft stack (its key is its earliest frame)
/// while the card on screen keeps the old key (#319).
function groupingOfCard(card) {
  if (!card) return null;
  const byKey = groupings.find((x) => x.key === card.dataset.key);
  if (byKey) return byKey;
  const fs = card.__frames;
  if (!fs || !fs.size) return null;
  let best = null, bestN = 0;
  for (const x of groupings) {
    const n = x.frames.reduce((k, f) => k + (fs.has(f.filename) ? 1 : 0), 0);
    if (n > bestN) { best = x; bestN = n; }
  }
  return best;
}

/// Drag one stack onto another to gather them into a single grouping.
///
/// Driven by pointer events rather than HTML5 drag-and-drop: the webview hosts
/// a native file-drop target that swallows dragstart/drop, and pointer events
/// also give us a ghost that actually follows the cursor.
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let dragState = null;

/// Last resort: a drag's cleanup lives on the .stack element, so if that
/// element is ever removed mid-drag (a re-render from a path that does not
/// check `dragState`), its pointerup never fires and the ghost is orphaned —
/// glued to the cursor, droppable on nothing. This catches the release at the
/// window instead and clears up. It is a net, not the fix: the fix is not
/// re-rendering during a drag.
window.addEventListener("pointerup", () => {
  // The same net for a frame drag whose figure was removed under it (#318).
  if (frameDragLive && !frameDragLive.fig.isConnected) {
    if (frameDragLive.ghost) frameDragLive.ghost.remove();
    frameDragLive = null;
    settleDrawerRepaint();
  }
  if (!dragState) return;
  if (dragState.stack.isConnected) return; // its own handler will run
  if (dragState.ghost) dragState.ghost.remove();
  dragState = null;
  if (pendingRegroup) {
    pendingRegroup = false;
    takeMergedHold();
    renderCollectionLive(stackOpen()); // (#876: the open stack stays open)
  }
});

/// The share of a card's width, at each side, where a drop goes between the stacks instead of into one (#1097: JW asked for 20%).
const STACK_INSERT_EDGE = 0.2;

/// Whether dropping what is dragged on a stack mixes portrait and landscape (#1097): each side is all one of the two, and they differ.
/// The arguments are stackOrientations' lists; a mixed or square or unknown side warns of nothing.
function mixesOrientations(dragged, target) {
  return dragged.length === 1 && target.length === 1 && [dragged[0], target[0]].sort().join() === "landscape,portrait";
}

/// The warning at the pointer: a tall box and a wide box over each other. It never stops the drop.
function showOrientWarning(on, x, y) {
  let el = showOrientWarning.el;
  if (!on) {
    if (el) el.remove();
    showOrientWarning.el = null;
    return;
  }
  if (!el) {
    el = showOrientWarning.el = document.createElement("div");
    el.className = "orient-warning";
    el.title = "Portrait and landscape";
    el.innerHTML = '<svg viewBox="0 0 36 36" width="36" height="36" aria-label="Mixing portrait and landscape"><rect x="10" y="3" width="16" height="30" rx="2"/><rect x="3" y="10" width="30" height="16" rx="2"/></svg>';
    document.body.appendChild(el);
  }
  el.style.left = `${x + 14}px`;
  el.style.top = `${y - 44}px`;
}

/// What a drop at (x, y) would do for the dragged grouping `key`: `{ merge }`
/// (the stack under the cursor, as before), `{ card, after }` (insert beside a
/// grid card: its outer fifth on either side, or the gap next to it), or null.
function dropZoneAt(x, y, key) {
  // The stack column one card wide (levels 2 and 3, #750): the cards are stacked, so "beside" is above and below
  const oneWide = !!stackCol && stackCol.oneWide;
  const at = (px, py) => {
    const el = document.elementFromPoint(px, py);
    return el && el.closest ? el.closest(".grouping") : null;
  };
  const under = document.elementFromPoint(x, y);
  const card = under && under.closest ? under.closest(".grouping") : null;
  if (card) {
    if (card.dataset.key === key) return null;
    const r = card.getBoundingClientRect();
    const f = oneWide ? (y - r.top) / Math.max(1, r.height) : (x - r.left) / Math.max(1, r.width);
    if (f < STACK_INSERT_EDGE) return { card, after: false };
    if (f > 1 - STACK_INSERT_EDGE) return { card, after: true };
    const merge = under.closest(".stack");
    return merge ? { merge } : null;
  }
  // In the gap between two cards: insert beside the nearer one.
  if (!under || !under.closest || !under.closest(".groupings")) return null;
  const left = oneWide ? at(x, y - 16) : at(x - 16, y);
  if (left && left.dataset.key !== key) return { card: left, after: true };
  const right = oneWide ? at(x, y + 16) : at(x + 16, y);
  if (right && right.dataset.key !== key) return { card: right, after: false };
  return null;
}

function wireStackDrag(g0, stack) {
  if (!stack) return;
  // The grouping this card shows when a handler runs. A stack can grow, or change
  // key (its anchor is its earliest frame), while a scan streams, and the card is
  // then updated in place without being wired again; handlers that kept the
  // grouping they were wired with would act on the stack as it was (#310).
  const cur = () => groupings.find((x) => x.key === stack.closest(".grouping")?.dataset.key) || g0;

  stack.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    const g = cur();
    dragState = {
      key: g.key,
      stack,
      startX: e.clientX,
      startY: e.clientY,
      moved: false,
      ghost: null,
      target: null,
      pointerId: e.pointerId,
    };
    try {
      stack.setPointerCapture(e.pointerId); // throws when the pointer is no longer active (a touch lifted first)
    } catch (_) {}
  });

  stack.addEventListener("pointermove", (e) => {
    const g = cur();
    if (!dragState || dragState.key !== g.key) return;
    const dx = e.clientX - dragState.startX;
    const dy = e.clientY - dragState.startY;
    if (!dragState.moved && Math.hypot(dx, dy) < 6) return;

    if (!dragState.moved) {
      dragState.moved = true;
      stack.classList.add("dragging");
      const ghost = stack.cloneNode(true);
      ghost.className = "stack drag-ghost";
      const r = stack.getBoundingClientRect();
      ghost.style.width = `${r.width}px`;
      ghost.style.height = `${r.height}px`;
      document.body.appendChild(ghost);
      dragState.ghost = ghost;
      dragState.offX = dragState.startX - r.left;
      dragState.offY = dragState.startY - r.top;
    }

    dragState.ghost.style.left = `${e.clientX - dragState.offX}px`;
    dragState.ghost.style.top = `${e.clientY - dragState.offY}px`;

    // The ghost sits under the cursor, so hide it while hit-testing.
    dragState.ghost.style.display = "none";
    const hit = dropZoneAt(e.clientX, e.clientY, g.key);
    dragState.ghost.style.display = "";
    const targetStack = hit && hit.merge ? hit.merge : null;
    const insert = hit && hit.card ? hit : null;

    if (dragState.target && dragState.target !== targetStack) {
      dragState.target.classList.remove("drop-target");
      dragState.target = null;
    }
    if (targetStack && targetStack !== stack) {
      targetStack.classList.add("drop-target");
      if (dragState.target !== targetStack) {
        // what would go in: this stack, and the rest of the selection it belongs to
        const moved = selectedGroupings.has(g.key) ? groupings.filter((x) => x.key === g.key || selectedGroupings.has(x.key)) : [g];
        const dest = groupingOfCard(targetStack.closest(".grouping"));
        dragState.mixes = !!dest && !moved.includes(dest) && mixesOrientations(stackOrientations({ frames: moved.flatMap((x) => x.frames) }), stackOrientations(dest));
      }
      dragState.target = targetStack;
    }
    showOrientWarning(!!dragState.target && dragState.mixes, e.clientX, e.clientY);
    // Near a card's edge (or in the gap beside it) the drop is an
    // insertion, shown as a bar in the gap, not a merge.
    const same = (a, b) => a && b && a.card === b.card && a.after === b.after;
    if (dragState.insert && !same(dragState.insert, insert)) {
      dragState.insert.card.classList.remove("insert-before", "insert-after");
      dragState.insert = null;
    }
    if (insert) {
      insert.card.classList.add(insert.after ? "insert-after" : "insert-before");
      dragState.insert = insert;
    }
  });

  // Double-click drills down (#129, #928)
  stack.addEventListener("dblclick", () => {
    // with a stack open the cards are the stack column, where a click already switches: no second act (#705)
    if (!!stackCol) return;
    drillIntoCard(cur(), stack);
  });

  const finish = async (e) => {
    const g = cur();
    if (!dragState || dragState.key !== g.key) return;
    const state = dragState;
    dragState = null;
    try {
      stack.releasePointerCapture(state.pointerId);
    } catch {}
    stack.classList.remove("dragging");
    if (state.ghost) state.ghost.remove();
    if (state.target) state.target.classList.remove("drop-target");
    showOrientWarning(false);
    if (state.insert) state.insert.card.classList.remove("insert-before", "insert-after");

    // A scan partial that arrived mid-drag was held back; apply it now,
    // unless this drag is about to re-render anyway by merging.
    const applyDeferred = () => {
      if (pendingRegroup) {
        pendingRegroup = false;
        takeMergedHold();
        renderCollectionLive(stackOpen()); // (#876: the open stack stays open)
      }
    };

    // A cancelled drag (alt-tab, an interrupted touch) is not a drop: nothing moves or merges, and nothing is selected (#1153).
    if (e.type === "pointercancel") {
      applyDeferred();
      return;
    }

    if (!state.moved) {
      // A click selects (Ctrl/Shift adds to or toggles the selection); opening
      // is the double-click handler below.
      if (gridClickSelect(g.key, e)) {
        // with a stack open, a click on another stack switches the drawer to it (#655)
        if (stackOpen() && openGrouping && openGrouping !== g.key) expandStack(g, stack);
      }
      paintGroupingSelection();
      return;
    }
    if (state.insert) {
      const moved = new Set([g.key]);
      // A dragged member of a selection brings the rest of the selection along.
      if (selectedGroupings.has(g.key)) selectedGroupings.forEach((k) => moved.add(k));
      const targetKey = state.insert.card.dataset.key;
      if (!targetKey || moved.has(targetKey)) {
        applyDeferred();
        return;
      }
      pendingRegroup = false;
      // in the stack column (levels 2 and 3) the drop is the column's: the level and the open stack stay (#750)
      // A drag in a view sorted by time, rating or flag starts from the order on screen, not the stored hand order, so no other stack
      // jumps (#620); in hand order the two are the same.
      const shown = adoptDisplayedOrder(groupings, visibleStacks(groupings));
      await reorderTo(reorderGroupings(shown, moved, targetKey, state.insert.after), !!stackCol, shown);
      selectedGroupings.clear();
      return;
    }
    if (!state.target) {
      applyDeferred();
      return;
    }

    const targetKey = state.target.closest(".grouping")?.dataset.key;
    if (!targetKey || targetKey === g.key) {
      applyDeferred();
      return;
    }

    const keys = new Set([g.key, targetKey]);
    // A dragged member of a selection brings the rest of the selection along.
    if (selectedGroupings.has(g.key)) selectedGroupings.forEach((k) => keys.add(k));

    // Dropped onto the target, so the target is the survivor.
    await mergeAndActivate([...keys], targetKey);
  };

  stack.addEventListener("pointerup", finish);
  stack.addEventListener("pointercancel", finish);
}

/// A condensed collection header for when the real one has scrolled away:
/// the name, whatever progress is running, and the actions worth reaching
/// without scrolling back up. The buttons delegate to the real ones rather
/// than duplicating their handlers, so there is one definition of what
/// each does.
// loose: a framework handle (observer, directive, animation frame): not state
let compactObserver = null;
// loose: the compact header's resize handler, kept so the next bar can remove it
let compactPlace = null;

/// The docked bar goes away with the collection (#803): its observer, its resize handler, the bar itself and any card it had open. It
/// belongs to a collection being shown, so every screen that is not one (the root, a set of collections, Home) calls this, and the bar's
/// own observer does too when the header it watches has left the page. Safe to call when there is no bar.
function unmountCompactHeader() {
  if (compactObserver) {
    compactObserver.disconnect();
    compactObserver = null;
  }
  if (compactPlace) {
    window.removeEventListener("resize", compactPlace);
    compactPlace = null;
  }
  closeHeaderMenus(); // the card the bar had open goes home or goes with it, and view.library.menu is cleared
  document.querySelector(".coll-compact")?.remove();
}

function mountCompactHeader(c) {
  if (compactObserver) {
    compactObserver.disconnect();
    compactObserver = null;
  }
  document.querySelector(".coll-compact")?.remove();

  const view = $("view-library");
  const sentinel = $("library-body").querySelector(".collection-head");
  if (!view || !sentinel) return;

  const bar = document.createElement("div");
  bar.className = "coll-compact";
  bar.hidden = true;
  bar.innerHTML =
    `<span class="title" title="Back to the top">${esc(c.name)}</span>` +
    (scanActive
      ? `<div class="scan-strip">
           <span>Stacking <b id="scan-compact-num">…</b> / ${c.count}</span>
           <div class="scan-track"><div class="scan-fill" id="scan-compact-fill"></div></div>
         </div>`
      : `<span class="spacer"></span>`);
  view.appendChild(bar);
  // The full header's menus, in its order (Filter, Sort, Stack, Utilities): each docked button opens the SAME card (#785)
  for (const home of $("library-body").querySelectorAll(".collection-head .hmenu")) {
    const id = home.dataset.menu;
    if (home.classList.contains("frame-only") && home.closest(".collection-head").classList.contains("no-frames")) continue; // hidden in the full header too
    const wrap = document.createElement("div");
    wrap.className = `hmenu dock-hmenu ${home.className.replace(/\bhmenu\b/, "").trim()}`;
    wrap.dataset.menu = id;
    const btn = home.querySelector(".hbtn").cloneNode(true);
    btn.id = `dock-menu-${id}`;
    btn.setAttribute("aria-expanded", "false");
    btn.onclick = (e) => {
      e.stopPropagation();
      toggleDockedMenu(id, wrap);
    };
    wrap.appendChild(btn);
    bar.appendChild(wrap);
  }
  // A card the docked bar had open stays under its button when the header is drawn again (ticking a box redraws it): the bar is shown now
  // (the observer below sets it right a moment later)
  if (dockedMenu && SL.getState().view.library.menu === dockedMenu) {
    const wrap = bar.querySelector(`.dock-hmenu[data-menu="${dockedMenu}"]`);
    if (wrap && dockCard(dockedMenu, wrap)) bar.hidden = false;
    else dockedMenu = null;
  }

  const place = () => {
    bar.style.top = `${Math.max(0, Math.round(view.getBoundingClientRect().top))}px`;
  };
  place();
  if (compactPlace) window.removeEventListener("resize", compactPlace); // the last bar's handler goes with the bar
  compactPlace = place;
  window.addEventListener("resize", place);

  bar.querySelector(".title").onclick = () => view.scrollTo({ top: 0, behavior: "smooth" });

  // Reveal it exactly when the real header leaves, and hide it when it
  // returns — no scroll-position maths, no threshold to tune.
  compactObserver = new IntersectionObserver(
    ([entry]) => {
      // The header it watches left the page with its collection (the root was drawn): not "scrolled away", so nothing to show (#803).
      if (!sentinel.isConnected || !openCollection) {
        unmountCompactHeader();
        return;
      }
      bar.hidden = entry.isIntersecting;
      if (!bar.hidden) place();
      else returnDockedCards(true); // the full header is back in view: a card open from the bar goes home, still open
    },
    { root: view, threshold: 0 }
  );
  compactObserver.observe(sentinel);
}

/// Rename a grouping without waiting for the receiver: the screen's copy takes
/// the new name at once, and if the request fails the old name goes back (unless
/// a newer rename has replaced it since), `repaint` redraws, and the reason is
/// logged. The receiver trims and clears an empty name.
function renameGrouping(g, name, repaint) {
  const was = g.name;
  const set = name || null;
  g.name = set;
  Bus.request("stack.name.set", { key: g.key, name, actor: "user" }).catch((e) => {
    if (g.name === set) g.name = was;
    repaint();
    slog(`rename failed, name put back: ${e}`, "error");
  });
}

function beginGroupingRename(g, root) {
  const holder = root.querySelector('[data-act="rename"]');
  const input = document.createElement("input");
  input.className = "grouping-name-input";
  input.value = g.name || "";
  input.placeholder = timeRange(g.start, g.end);
  holder.style.display = "none"; // the span is the card's (lit's): the input goes beside it, and it comes back when the edit ends
  holder.after(input);
  input.focus();
  input.select();
  // Enter, Esc and the blur of the input being removed all end the edit: the first
  // one counts, as in the drawer's rename (#326).
  let settled = false;
  // Nothing here waits (#1163): the box closes and the name shows now, this card alone is drawn, and the save follows.
  const commit = (save) => {
    if (settled) return;
    settled = true;
    holder.style.display = "";
    input.remove();
    if (!save) return;
    const name = input.value.trim();
    if (name === (g.name || "")) return; // unchanged: nothing to send
    const paint = () => paintGroupingCard(g.key);
    if (name && namesADraft(g)) {
      // Naming a draft is the act of keeping it: one request records the name and marks the stack kept (an
      // actor:user edit promotes draft -> kept, so re-clustering won't dissolve it).
      nameDraft(g, name, paint);
    } else {
      renameGrouping(g, name, paint);
      paint();
    }
  };
  // Whatever consumes a key stops it: the document's Enter (edit/open) and Escape (close the stack) are not for the rename's keys (#876).
  input.onkeydown = (e) => {
    if (e.key !== "Enter" && e.key !== "Escape") return;
    e.preventDefault();
    e.stopImmediatePropagation();
    commit(e.key === "Enter");
  };
  input.onblur = () => commit(true);
}

/// Rename the open stack from its drawer title — the same act as clicking a
/// stack's name on the grid (beginGroupingRename), but it keeps the drawer open
/// and updates the title + crumb in place instead of re-rendering the grid.
function beginLoupeRename(g, loupe) {
  const h2 = loupe.querySelector(".loupe-title");
  if (!h2) return;
  const input = document.createElement("input");
  input.className = "grouping-name-input loupe-title-input";
  input.value = g.name || "";
  input.placeholder = timeRange(g.start, g.end);
  h2.replaceWith(input);
  input.focus();
  input.select();

  // After a refused rename: the title and crumb show the name that came back.
  const repaintTitle = () => {
    const shown = g.name || timeRange(g.start, g.end);
    const h = loupe.querySelector(".loupe-title");
    if (h) h.textContent = shown;
    const last = document.querySelector("#library-crumbs > span:last-child");
    if (last) last.textContent = shown;
  };

  const restoreTitle = (shown) => {
    const nh = document.createElement("h2");
    nh.className = "loupe-title";
    nh.title = "Click to name this stack";
    nh.textContent = shown;
    nh.onclick = () => beginLoupeRename(g, loupe);
    input.replaceWith(nh);
    // Keep the breadcrumb's last segment in step with the title.
    if (openCollection) {
      $("library-crumbs").innerHTML =
        `<button class="crumb" id="crumb-catalog">Library</button><span>›</span>` +
        `<button class="crumb" id="crumb-coll">${esc(openCollection.name)}</button><span>›</span>` +
        `<span>${esc(shown)}</span>`;
      $("crumb-catalog").onclick = () => { closeLoupe(); renderLibraryRoot(); };
      $("crumb-coll").onclick = () => closeLoupe();
    }
  };

  let settled = false;
  const commit = (save) => {
    if (settled) return;
    settled = true;
    const name = input.value.trim();
    restoreTitle((save && name) || (!save && g.name) || timeRange(g.start, g.end));
    if (!save) return;
    const paint = () => {
      paintGroupingCard(g.key);
      repaintTitle();
    };
    if (name && namesADraft(g)) {
      nameDraft(g, name, paint); // keeps the draft, in one request (see keepDraftNamed)
    } else {
      renameGrouping(g, name, paint);
      paint();
    }
    slog(`stack renamed: ${name || "(cleared)"}`);
  };

  input.onkeydown = (e) => {
    if (e.key !== "Enter" && e.key !== "Escape") return;
    e.preventDefault();
    e.stopImmediatePropagation(); // (#876: see beginGroupingRename)
    commit(e.key === "Enter");
  };
  input.onblur = () => commit(true);
}

/// Repaint the selection outline on every card and refresh the merge bar.
function paintGroupingSelection() {
  syncMulti();
  const looks = stackKeysSelectedNow(); // a card looks selected while a photo of it that is shown now is picked (#1042)
  document.querySelectorAll("#library-body .grouping").forEach((el) => {
    el.classList.toggle("selected", looks.has(el.dataset.key));
  });
  updateGroupingMergeBar();
}

function updateGroupingMergeBar() {
  if (typeof updatePasteBar === "function") updatePasteBar(); // copied settings can go on the selected stacks (#647)
  let bar = $("gmerge-bar");
  const words = selectionWords();
  if (words.stacks < 2 || onScreen("export")) { // #1043: not over the Export screen (it comes back with the selection on the way back: showView)
    if (bar) bar.remove();
    return;
  }
  if (!bar) {
    bar = document.createElement("div");
    bar.id = "gmerge-bar";
    bar.style.cssText =
      "position:fixed;left:50%;transform:translateX(-50%);bottom:22px;background:var(--raised);" +
      "border:1px solid var(--accent);border-radius:8px;padding:10px 14px;display:flex;" +
      "gap:10px;align-items:center;z-index:calc(var(--z-drawer) + 5)"; // the merge bar sits just over the drawer (STYLE.md tier)
    document.body.appendChild(bar);
  }
  bar.innerHTML =
    `<span>${words.text} selected</span>` +
    '<button class="btn" id="do-gmerge">Merge</button>' +
    '<button class="link" id="clear-gmerge">Cancel</button>';
  $("do-gmerge").onclick = async () => {
    await mergeAndActivate([...stackKeysSelectedNow()]); // a stack action: the stacks as a whole
  };
  $("clear-gmerge").onclick = () => {
    selectedGroupings.clear();
    renderCollection();
  };
}


