// Storylight library view — catalog → collection → grouping → image.
// Loaded after main.js and shares its helpers.

// (collections, the listing, and openCollection, the open collection's object, are data.library.collections and .open: ui/state/page.js. Change the
// open collection's fields with patchOpenCollection, never by assignment.)
// Collections that live inside the open one. A collection is a folder, so a
// folder can hold frames of its own and other collections both (Safari has
// 4022 frames and twelve children carved out of the same shoot).
// (childCollections is data.library.children)
// `groupings`, the open collection's stacks, is an accessor over the store (ui/state/page.js).
// `openGrouping`, the open stack's key, is an accessor over view.library.stack (ui/state/page.js).
const selectedGroupings = SL.selectedStacks; // the selected cards' keys: view.library.selection.stacks in the store, with the Set calls this file makes

// #1042 (JW 341): the grid's selection is a set of PHOTOS, made of what is shown when a card is selected. A filter change never changes it
// (widening it adds nothing; narrowing it drops nothing, the photos are kept unseen), and an action takes the picked photos that are shown NOW:
// picked ∩ shown. `view.library.selection.picked` holds the photos (paths); `selection.stacks` stays for the stack-level actions (Merge, naming)
// and for the cards' own look. Every action that takes photos asks `selectedPhotoPaths()`, and nothing else.
const lcPath = (p) => String(p).toLowerCase();
const pickedSet = () => new Set(SL.getState().view.library.selection.picked.map(lcPath)); // (empty while nothing is selected: the common case is free)
/// Does this card look selected: it is selected and a photo of it that is shown now is picked. `g` is the card as drawn (its frames are the shown ones).
const stackLooksSelected = (g) => {
  if (!selectedGroupings.has(g.key)) return false;
  const picked = pickedSet();
  return (g.frames || []).some((f) => picked.has(lcPath(f.path)) && framePassesFilter(flagFilter, f.path));
};
/// The picked photos after the selected cards become `stacks`: a card that stays keeps the photos picked in it, a card that leaves takes its
/// photos with it, and a card that arrives brings the photos of it that are shown now (and none that the filter hides).
function pickedAfter(stacks) {
  const sel = SL.getState().view.library.selection;
  const now = new Set(stacks);
  const was = new Set(sel.stacks);
  const kept = pickedSet();
  const out = [];
  for (const g of groupings) {
    if (!now.has(g.key)) continue;
    const stays = was.has(g.key);
    for (const f of g.frames || []) if (stays ? kept.has(lcPath(f.path)) : framePassesFilter(flagFilter, f.path)) out.push(f.path);
  }
  return out;
}
/// The photos an action takes: the picked photos of the selected cards that the filter shows now, in the frames' order, or with `coverFirst` each
/// card's cover first (what "copy path" lists).
function selectedPhotoPaths({ coverFirst = false } = {}) {
  const picked = pickedSet();
  if (!picked.size) return [];
  const sel = new Set(selectedGroupings);
  const out = [];
  for (const g of groupings) {
    if (!sel.has(g.key)) continue;
    const mine = (g.frames || []).filter((f) => picked.has(lcPath(f.path)) && framePassesFilter(flagFilter, f.path)).map((f) => f.path);
    if (!mine.length) continue;
    const sheets = coverFirst && typeof stackCardSheets === "function" ? stackCardSheets(g) : [];
    const cover = sheets.length ? sheets[sheets.length - 1] : null;
    if (cover && mine.includes(cover)) out.push(cover);
    for (const p of mine) if (p !== cover) out.push(p);
  }
  return out;
}
/// What the selection bar and the menus say the selection is: "N stacks" when every selected card has all its shown photos picked, else "N photos"
/// (the picked photos shown now, #1042), with the counts.
function selectionWords() {
  const keys = stackKeysSelectedNow();
  const photos = selectedPhotoPaths();
  const picked = new Set(photos.map(lcPath));
  let whole = true;
  let hidden = false; // the filter hides a photo of a selected card
  for (const g of groupings) {
    if (!keys.has(g.key)) continue;
    for (const f of g.frames || []) {
      if (!framePassesFilter(flagFilter, f.path)) hidden = true;
      else if (!picked.has(lcPath(f.path))) whole = false;
    }
  }
  return { stacks: keys.size, photos: photos.length, whole, hidden, text: whole ? plural(keys.size, "stack") : plural(photos.length, "photo") };
}
/// The selected cards that have a picked photo shown now: the cards that LOOK selected, and the ones a stack action (Merge) takes.
function stackKeysSelectedNow() {
  const picked = pickedSet();
  const out = new Set();
  if (!picked.size) return out;
  const sel = new Set(selectedGroupings);
  for (const g of groupings) {
    if (sel.has(g.key) && (g.frames || []).some((f) => picked.has(lcPath(f.path)) && framePassesFilter(flagFilter, f.path))) out.add(g.key);
  }
  return out;
}
/// The slider fills this in. Its start must equal the library's default
/// (`StackingParams::default()`; a test checks it): this is what every scan sends.
// (stackingParams is data.library.params)

// Files the decoder refused: lowercased full canonical PATH (never the file name) -> reason.
// Filled per collection in Library (the open collection's files) and with the whole catalog's
// on Home (`library_undecodable` with no path). No thumbnail will ever appear for these, and a
// bare placeholder just looks broken.
// (undecodable, the files that cannot be decoded, canonical path -> reason, is data.photos[path].undecodable: ui/state/page.js)
/// Photos whose copy failed the background verify after an import (#565): canonical path -> reason. A bad
/// copy is still the best file there is, so nothing is blocked; the badge says so and offers to copy again.
// (verifyFailed is data.photos[path].verifyFailed)

/// Plain-language explanation for a file we can't open, and an honest guess at
/// whose fault it is. The stored reason is a decoder message ("thumbnail decode
/// panicked...") — true, useless to a photographer, and alarming. The catalog
/// and the log still have it for diagnosis.
///
/// The two cases differ in who can fix them, which is the only part a user
/// actually needs: our raw decoder is the weak link for camera files (rawler
/// cannot decode the pixels of Lightroom's JPEG XL HDR DNGs), whereas JPEG and
/// PNG decoding is well-trodden, so a failure there really is a damaged file.
function decodeExcuse(path) {
  const ext = String(path).split(".").pop().toLowerCase();
  const lines = ["I'm having trouble opening this file."];
  if (ext === "dng") {
    lines.push(
      "DNGs usually come from Lightroom, and there are kinds I can't read yet — " +
        "so this is most likely a limitation on my end, not a problem with your photo."
    );
  } else if (RAW_EXTS.includes(ext)) {
    lines.push(
      "It's a camera raw file, so this is most likely a limitation on my end, " +
        "not a problem with your photo."
    );
  } else {
    lines.push(
      "This is an everyday picture format that I read reliably, so the file itself " +
        "has probably been damaged at some point. Other programs are likely to have " +
        "the same trouble with it."
    );
  }
  return lines;
}

// Exactly ingest's RAW_EXTS (crates/ingest/src/lib.rs); main.rs test library_js_raw_exts_match_ingest checks it.
const RAW_EXTS = ["cr2","cr3","nef","nrw","arw","srf","sr2","raf","orf","rw2","dng","pef","srw","3fr","iiq"];

/// Is this file one we know we can't open?
function isUndecodable(path) {
  return !!(path && undecodable[pathKey(String(path))]);
}

// Welcome is a shop window: it shows ONLY images that actually display. That
// rules out files we've recorded as undecodable AND formats we don't support
// (DNG — the one unsupported extension, mirroring the thumb error handler in
// main.js). Used for collection covers, stack strips, and filler photos.
function homeShowable(path) {
  if (!path || isUndecodable(path)) return false;
  return String(path).split(".").pop().toLowerCase() !== "dng";
}

/// Why this photo's copy failed the verify, or "" when it did not.
function verifyFailedOf(path) {
  return path ? verifyFailed[pathKey(String(path))] || "" : "";
}

/// The corner badge of a photo whose copy did not match what came off the card (#565), bottom left, so it
/// never sits on the undecodable badge. Click: copy again, or dismiss.
function verifyBadge(path) {
  const why = verifyFailedOf(path);
  if (!why) return "";
  return `<button class="verify-warn" data-path="${esc(path)}" tabindex="-1"
            title="${esc(`This copy did not match what came off the card (${why}). Click for options.`)}">&ne;</button>`;
}

/// Marker overlaid on a tile whose file cannot be decoded. Rendered next to
/// the img so it survives the innerHTML rebuilds the grids do. Keyed by full
/// path: the same filename recurs across shoots.
function decodeBadge(path) {
  if (!isUndecodable(path)) return "";
  return `<button class="decode-warn" data-path="${esc(path)}" tabindex="-1"
            title="${esc(decodeExcuse(path).join(" "))}">&#9888;</button>`;
}

// Options menu for an undecodable file. Capture phase and stopPropagation:
// these badges sit inside stacks and drawer figures that have their own click
// handlers (open stack, select frame), and neither should fire here.
document.addEventListener(
  "click",
  (e) => {
    const badge = e.target.closest?.(".decode-warn, .verify-warn");
    if (!badge) {
      document.querySelectorAll(".decode-menu").forEach((m) => m.remove());
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (badge.classList.contains("verify-warn")) openVerifyMenu(badge);
    else openDecodeMenu(badge);
  },
  true
);

/// Options for a copy that failed the verify: copy again (the Import screen, where the card is) or dismiss.
function openVerifyMenu(badge) {
  document.querySelectorAll(".decode-menu").forEach((m) => m.remove());
  const full = badge.dataset.path;
  const file = String(full || "").split(/[\\/]/).pop();
  const menu = document.createElement("div");
  menu.className = "decode-menu";
  menu.innerHTML = `
    <div class="decode-why"><b>This copy did not match the card.</b><br>${esc(verifyFailedOf(full))}<br>
      It is still the file you have, so nothing is blocked.</div>
    <button class="btn small" data-act="again" title="Opens the Import screen: with the card in, its event has a Copy again button that compares every file with its copy and copies a differing one again under a numbered name">Copy again&hellip;</button>
    <button class="btn small" data-act="dismiss">Dismiss</button>`;
  document.body.appendChild(menu);
  placePopup(menu, { rect: badge.getBoundingClientRect(), align: "left" });
  menu.querySelector('[data-act="again"]')?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    menu.remove();
    showView("import");
  });
  menu.querySelector('[data-act="dismiss"]')?.addEventListener("click", async (ev) => {
    ev.stopPropagation();
    menu.remove();
    try {
      await Bus.request("library.verify.remove", { path: full });
      delete verifyFailed[pathKey(String(full))];
      slog(`dismissed the failed-copy badge: ${file}`);
      if (openCollection) renderCollectionLive(true);
      else if (onScreen("home")) renderHome("failed-copy badge dismissed");
    } catch (err) {
      alert(`Could not dismiss it: ${err}`);
    }
  });
}

function openDecodeMenu(badge) {
  document.querySelectorAll(".decode-menu").forEach((m) => m.remove());
  const full = badge.dataset.path;
  const file = String(full || "").split(/[\/]/).pop();
  const [headline, why] = decodeExcuse(full);

  const menu = document.createElement("div");
  menu.className = "decode-menu";
  menu.innerHTML = `
    <div class="decode-why"><b>${esc(headline)}</b><br>${esc(why)}</div>
    <button class="btn small" data-act="reject">Flag it as rejected</button>
    <button class="btn small" data-act="delete"${full ? "" : " disabled"}>Delete&hellip;</button>
    <button class="btn small" data-act="forget" disabled title="Not built yet">Forget <small>(coming soon)</small></button>`;
  document.body.appendChild(menu);
  placePopup(menu, { rect: badge.getBoundingClientRect(), align: "left" });

  menu.querySelector('[data-act="reject"]')?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    menu.remove();
    // The photo.flag.changed fact repaints it (see the Bus.on("photo.flag.changed") below).
    Bus.request("photo.flag.set", { paths: [full], flag: flagForRequest(-1) }).then(
      () => {
        slog(`flagged undecodable file as rejected: ${file}`);
        if (openCollection) renderCollectionLive(true);
      },
      (err) => {
        alert(`Could not flag it: ${err}`);
      }
    );
  });

  menu.querySelector('[data-act="delete"]')?.addEventListener("click", async (ev) => {
    ev.stopPropagation();
    menu.remove();
    // Destructive, so it asks. It is the delete every photo gets (#1048 4b): kept 30 minutes so Ctrl+Z brings it back (with its sidecar), then the Recycle Bin.
    if (
      !(await askUser(`Delete ${file}?

It is kept for 30 minutes, so Ctrl+Z brings it back, and then goes to the Recycle Bin.`, { okLabel: "Delete", cancelLabel: "Keep" }))
    )
      return;
    try {
      await deleteUndecodable(full);
      slog(`deleted undecodable file: ${file}`);
      await afterRecycle(full);
    } catch (err) {
      alert(`Could not recycle it: ${err}`);
    }
  });
}

/// Delete one undecodable file the way any photo is deleted: the row photo.delete.run with the folder it is in and its name (the sidecar it owns goes with it).
function deleteUndecodable(full) {
  const p = String(full);
  const file = p.split(/[\\/]/).pop();
  return Bus.request("photo.delete.run", { collection: p.slice(0, p.length - file.length).replace(/[\\/]+$/, ""), files: [file] });
}

/// A file was sent to the Recycle Bin (#314). The catalog has dropped it from its
/// stack and collection, so read the stacks again: the stack on screen still named
/// it, and its tile stayed, picture-less, until the next rescan.
async function afterRecycle(full) {
  delete undecodable[pathKey(String(full))];
  if (!openCollection) return showHome();
  const path = openCollection.path;
  try {
    if (!adoptStacks(path, await invoke("library_open", { path }))) return;
  } catch (e) {
    slog(`reload after recycling failed: ${e}`, "error");
  }
  renderCollectionLive(true);
}

/// Load the failed-copy list for a collection (#565), and redraw when it changed.
async function refreshVerifyFailed(path, gen) {
  let m;
  try {
    m = await invoke("library_verify_failures", { path: path || null });
  } catch {
    return;
  }
  if (gen !== undefined && gen !== scanGen) return; // user moved on
  const changed = JSON.stringify(m || {}) !== JSON.stringify(verifyFailed);
  verifyFailed = m || {};
  if (changed && openCollection) renderCollectionLive(true);
}

/// Load the undecodable-file list for a collection. `rerender` redraws the
/// grid, but only when the list actually changed — the delayed re-check runs
/// on every collection open and must not cause a gratuitous repaint.
async function refreshUndecodable(path, gen, rerender) {
  let m;
  try {
    m = await invoke("library_undecodable", { path: path || null });
  } catch {
    return;
  }
  if (gen !== scanGen) return; // user moved on
  const before = new Set(Object.keys(undecodable));
  undecodable = m || {};
  // a file fixed while another fails keeps the count and changes the list: compare the files
  const now = Object.keys(undecodable);
  const changed = now.length !== before.size || now.some((k) => !before.has(k));
  if (rerender && changed) renderCollectionLive(true);
}

// Pick/reject flags for the open collection: lowercased path -> 1 (pick) or -1
// (reject). Loaded when a collection opens; kept in sync as the user flags.
// The mirror lives in the store (SL.getState().data.photos); this is the page's name for it, a view over the store that reads and writes by key.
const flagMap = SL.flagProxy;
// Stored, display-oriented dimensions for the open collection: lowercased path
// -> [w, h] (#141). Loaded beside the flags; lets the drawer and the Welcome
// grid know a frame's shape without loading a thumbnail to measure it.
const dimsMap = SL.dimsProxy; // the stored dimensions: data.photos[key].dims in the store, this is the old object as a view over it
// Exposure brackets in the open collection: lowercased path -> { id, role, size }
// (library_brackets). A bracket is one picture to the eye: the drawer shows its
// base frame with a badge and keeps the rest tucked behind it.
// (bracketMap, a photo's bracket role, is data.photos[path].bracket)
const expandedBrackets = new SL.StoreSet( // the bracket ids the user opened: view.library.expandedBrackets in the store, with the Set calls this file makes
  () => SL.getState().view.library.expandedBrackets,
  (ids) => SL.dispatch({ type: "library.brackets.set", ids })
);
const bracketOf = (f) => bracketMap[pathKey((f.path || ""))];
// A file Storylight cannot read (Lightroom's merged -HDR.dng): pretend it is not there.
const isIgnored = (f) => (bracketOf(f) || {}).role === "ignored";
/// Adobe's DNG, Lightroom's or a camera's: it gets a "DNG" label (JW, 2026-09-06).
const isDngPath = (p) => /\.dng$/i.test(p || "");
/// The frames an AUTOMATIC cover or card sheet may come from (#792): the non-DNG ones, unless the stack has nothing else.
function preferNonDng(frames) {
  const other = frames.filter((f) => !isDngPath(f.filename || f.path));
  return other.length ? other : frames;
}
function loadBrackets(dir, still) {
  invoke("library_brackets", { dir })
    .then((m) => {
      if (!still()) return;
      bracketMap = m || {};
      // The UI never regroups: a bracket split across stacks is the
      // clustering's to fix (docs/design/hdr-merge-plan.md WP2). Here only the
      // covers and badges change, so re-render the grid when no stack is open
      // (a re-render would close it) and reorder the open drawer otherwise.
      const loupe = document.querySelector(".stack-loupe");
      if (!loupe && groupings.length) renderCollection();
      if (loupe) reorderOpenDrawer();
    })
    .catch(() => {});
}
// The loupe's single "current image" cursor (a filename), moved by the arrow
// keys. Distinct from the multi-frame `frameSelection` used for stacks: pick and
// reject act on the selection if there is one, otherwise on this cursor.
// `focusFile`, the cursor's file name, is an accessor over view.library.photo (ui/state/page.js).
// (loupeFrames, the frame objects of the open stack in display order, is displayedStack().frames: derived and live; ui/state/page.js)

// Key bindings. A lookup table, not hard-coded keys, so it's configurable: persisted
// overrides (catalog meta key "keymap", a JSON {action: [keys]} object of just what
// differs from these defaults) are merged in at startup below, and setKeyBinding()
// rebinds + persists one action at runtime; the Settings dialog's keymap editor calls it.
// Values are matched case-insensitively against KeyboardEvent.key.
const KEYMAP = {
  pick: ["p"],
  // JW (#1073, store 370): "get rid of the other K": K is Keep and move on (keepNext); Keep alone has no key.
  keep: [],
  reject: ["x"],
  unflag: ["u"],
  openSettings: ["ctrl+,"],
  // Flag and go on to the next photo, whatever the Auto-advance toggle says (#643): culling is
  // N N K N instead of X > X > K > X.
  // Color labels, as Lightroom has them (#111): the same key again clears; purple and "unlabel" are in the palette.
  red: ["6"],
  yellow: ["7"],
  green: ["8"],
  blue: ["9"],
  purple: [],
  unlabel: [],
  // Score by hand (#710): the photo's score, in place of the measured one; /rescore takes a decimal.
  score0: ["0"],
  score1: ["1"],
  score2: ["2"],
  score3: ["3"],
  score4: ["4"],
  keepNext: ["k"],
  pickNext: [], // no default key since #1073; still an action in Settings > Keyboard
  rejectNext: ["n"],
  next: ["ArrowRight", "ArrowDown"],
  prev: ["ArrowLeft", "ArrowUp"],
  edit: ["Enter", "e"],
  back: ["Escape"],
  cover: ["c"],
  stack: [],
  // The collection shortlist (#839): S puts the photos P and X act on on the shortlist, or takes them off (it was the stack key).
  shortlist: ["s"],
  winnow: ["w"],
  copySettings: ["ctrl+shift+c"],
  pasteSettings: ["ctrl+shift+v"],
  crop: ["r"],
  eyedropper: ["i"],
  // From the stack drawer, preview-view and full-view: the next stack (its first photo) and the previous one (its last).
  nextStack: ["ctrl+ArrowRight"],
  prevStack: ["ctrl+ArrowLeft"],
  // The photo on the screen, with its edits, to the clipboard (#682). Text still copies as text: see photoCopyKey.
  photoCopy: ["ctrl+c"],
};
/// How a flag value (1, 2, -1, 0) is named in a `photo.flag.set` request: "pick",
/// "reject", or null for none.
function flagForRequest(n) {
  return n === 1 ? "pick" : n === 2 ? "keep" : n === -1 ? "reject" : null;
}

/// Flag these photos: the change is applied to the store at once (the screen shows it on the next frame, from the renderer below),
/// and sent as a request. Nothing waits for the answer; the reply confirms it, and a refusal puts the flags back as they were and
/// logs why, so the screen never keeps a flag the catalog never took. A path is put back only if it still holds the flag this send
/// set: press P then X fast and let the P fail, and the photo keeps the X (request/refused).
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let flagRequests = 0;
function flagSet(paths, flag, what) {
  const id = `flag${++flagRequests}`;
  EvLog.click("flag", { path: openCollection ? openCollection.path : undefined, n: paths.length, extra: { flag: flagForRequest(flag) } });
  SL.dispatch({ type: "request/photo.flag.set", id, paths, flag });
  Bus.request("photo.flag.set", { paths, flag: flagForRequest(flag) }).then(
    () => SL.dispatch({ type: "request/confirmed", id }),
    (e) => {
      SL.dispatch({ type: "request/refused", id });
      slog(`${what} failed, flags put back: ${e}`, "error");
    }
  );
}

/// A rejected frame cannot win the trophy or be a stack's automatic cover (#710): when flags change, the stacks they are
/// in move their trophy and cover at once, and move them back on an un-reject. Only those stacks repaint.
function rankingAfterFlag(paths) {
  if (!openCollection || !Array.isArray(groupings) || typeof repaintCovers !== "function") return;
  const keys = new Set(paths.map((p) => pathKey(p)));
  const touched = groupings.filter((g) => g.frames.some((f) => keys.has(pathKey(f.path))));
  if (touched.length && Object.keys(qualityScores).length + Object.keys(handScores).length) repaintCovers(touched);
  paintTrophy();
}

// The compiled-in table above works from the first frame. The command registry
// (Rust, `command_list`) is its source: when its reply arrives it overlays the
// defaults and labels, then the user's own rebinds go back on top. If the call
// fails or is slow the table stays as it is; the keyboard never waits on it.
// (keymapOverrides, the user's key overrides by action, and registryBindings are data.app: ui/state/page.js)
function applyKeymap() {
  for (const b of registryBindings) {
    KEYMAP[b.action] = b.keys;
    KEYMAP_LABELS[b.action] = b.label;
  }
  Object.assign(KEYMAP, keymapOverrides);
  if (typeof renderKeymapEditor === "function") renderKeymapEditor();
  paintFlagLegends();
}
invoke("keymap_get")
  .then((json) => {
    if (!json) return;
    keymapOverrides = JSON.parse(json);
    applyKeymap();
  })
  .catch(() => {});
invoke("command_list")
  .then((list) => {
    if (!Array.isArray(list)) return;
    registryBindings = list.flatMap((c) => (c.bindings || []).map((b) => ({ ...b, command: c.id })));
    applyKeymap();
  })
  .catch((e) => slog(`command_list failed: ${e}`, "warn"));

/// Redraw every open drawer's flag legend from the keymap (a rebind or the registry's defaults arriving).
function paintFlagLegends() {
  document.querySelectorAll(".flag-legend").forEach((el) => (el.innerHTML = flagLegendHtml()));
}

async function setKeyBinding(action, keys) {
  KEYMAP[action] = keys;
  keymapOverrides[action] = keys; // survives the registry's defaults arriving later
  paintFlagLegends();
  // Persist only what has been rebound (keymapOverrides: what was stored at startup, plus this
  // session's rebinds), so a future change of a default is not shadowed for ever by a snapshot.
  // Written from memory, with no read first: reading the stored map and merging into it let two quick
  // rebinds overwrite each other (SHL-59).
  try {
    await Bus.request("keymap.set", { json: JSON.stringify(keymapOverrides) });
  } catch (e) {
    slog(`keymap save failed: ${e}`, "error");
  }
}

// --- the keymap editor (#110) ---------------------------------------------
// The binding mechanism has existed since the drawer landed, but the only way
// to reach it was the devtools console, which is not a feature. This is the
// press-to-bind UI over the same `setKeyBinding`, living in Settings.
//
// An action holds a LIST of keys (#248): each is a chip that can be pressed to
// replace it or crossed out (never the last one), and "Add another key" adds one.
// A key another action owns, or one this action has already, is refused. The
// lists are stored as the overrides, in the catalog's keymap setting.
// A full multi-binding editor is SPEC C-9.2 and wants its own screen.
const KEYMAP_LABELS = {
  pick: "Pick",
  keep: "Keep",
  reject: "Reject",
  unflag: "Clear flag",
  red: "Red label",
  yellow: "Yellow label",
  green: "Green label",
  blue: "Blue label",
  purple: "Purple label",
  unlabel: "Clear color label",
  score0: "Score 0",
  score1: "Score 1",
  score2: "Score 2",
  score3: "Score 3",
  score4: "Score 4",
  keepNext: "Keep and next",
  pickNext: "Pick and next",
  rejectNext: "Reject and next",
  next: "Next frame",
  prev: "Previous frame",
  edit: "Open in Develop",
  back: "Back",
  cover: "Set as collection cover",
  shortlist: "Shortlist",
  stack: "Open or close the stack",
  winnow: "Winnow the stack",
  copySettings: "Copy settings",
  pasteSettings: "Paste settings",
  openSettings: "Open Settings",
  crop: "Crop tool",
  eyedropper: "White balance eyedropper",
  nextStack: "Next stack",
  prevStack: "Previous stack",
  photoCopy: "Copy photo to clipboard",
};

/// The drawer's flag legend, " · P pick · X reject · U unflag", from the keymap so it says what the keys really are. It follows the
/// photo count on the same line, in the count's dim (#806); the leading dot is part of it so the count alone has none.
function flagLegendHtml() {
  const k = (act) => esc(keyLabel((KEYMAP[act] || [""])[0])).replace(/ /g, "&nbsp;");
  return ` &middot; ${k("pick")}&nbsp;pick &middot; ${k("reject")}&nbsp;reject &middot; ${k("unflag")}&nbsp;unflag`;
}

/// How a stored key reads on screen. The table holds DOM `KeyboardEvent.key`
/// values, which are not all typeable words.
function keyLabel(k) {
  // a combo is "ctrl+shift+c": modifiers first, in this order, then the key
  if (k.length > 1 && k.includes("+") && !k.endsWith("++")) {
    return k.split("+").map((part) => (part === "ctrl" || part === "alt" || part === "shift" ? part[0].toUpperCase() + part.slice(1) : keyLabel(part))).join("+");
  }
  const names = { arrowright: "→", arrowleft: "←", arrowup: "↑", arrowdown: "↓", escape: "Esc", enter: "Enter", " ": "Space" };
  return names[k.toLowerCase()] || k.toUpperCase();
}

/// The items from `anchor` to `target` inclusive, in the order of `order` (as displayed), either way round; null when either is not in it. ONE rule
/// for shift-click (#717) and Shift+arrow (#1011), in the drawer's frames and the collection's cards.
function rangeBetween(order, anchor, target) {
  const a = order.indexOf(anchor);
  const b = order.indexOf(target);
  if (a < 0 || b < 0) return null;
  const [lo, hi] = a < b ? [a, b] : [b, a];
  return order.slice(lo, hi + 1);
}

/// The key of a keydown as the keymap spells it: "p", "ArrowLeft", or with Ctrl or Alt held "ctrl+shift+c" (Shift
/// counts only with one of those: Shift+P is the P key). Null for a modifier on its own.
function keyOf(e) {
  if (["Shift", "Control", "Alt", "Meta"].includes(e.key)) return null;
  const base = e.key.length === 1 ? e.key.toLowerCase() : e.key;
  const mods = (e.ctrlKey || e.metaKey ? "ctrl+" : "") + (e.altKey ? "alt+" : "");
  return mods ? (mods + (e.shiftKey ? "shift+" : "") + base).toLowerCase() : base;
}
/// A key in the keymap, spelled the way `keyOf` spells it.
const canonKey = (b) => (b.length === 1 || b.includes("+") ? b.toLowerCase() : b);

// loose: the action listening for a keypress in the keymap editor: a modal capture
let keymapCapture = null; // what is listening for a keypress: "act" (the first key of act), "act#2" (its third), "act#+" (a new one)

/// The culling actions: what Settings > Culling shows of the keymap (all of it is under Keyboard).
const CULLING_ACTIONS = ["pick", "keep", "reject", "unflag", "keepNext", "pickNext", "rejectNext", "red", "yellow", "green", "blue", "purple", "unlabel", "score0", "score1", "score2", "score3", "score4", "shortlist"];

/// Paint every keymap editor on the screen (Culling's and Keyboard's): one keymap, both live.
function renderKeymapEditor() {
  document.querySelectorAll("[data-keymap-editor]").forEach((host) => {
    renderKeymapEditorInto(host, host.dataset.keymapEditor === "culling" ? CULLING_ACTIONS : Object.keys(KEYMAP_LABELS));
  });
}

/// The capture name of key `i` of `act` ("act" for the first), or of a new key ("act#+").
const keymapSlot = (act, i) => (i === "+" ? `${act}#+` : i ? `${act}#${i}` : act);

function renderKeymapEditorInto(host, actions) {
  host.innerHTML = actions
    .map((act) => {
      const keys = KEYMAP[act] || [];
      const chips = (keys.length ? keys : [""])
        .map((k, i) => {
          const on = keymapCapture === keymapSlot(act, i);
          return `<span class="keymap-chip"><button type="button" class="keymap-key${on ? " capturing" : ""}" data-bind="${act}" data-idx="${i}" title="Press, then the key that replaces this one">${on ? "press a key…" : esc(keyLabel(k || "—"))}</button>${
            keys.length > 1 ? `<button type="button" class="keymap-x" data-unbind="${act}" data-idx="${i}" title="Remove this key" aria-label="Remove ${esc(keyLabel(k))}">×</button>` : ""
          }</span>`;
        })
        .join("");
      const adding = keymapCapture === keymapSlot(act, "+");
      return `<div class="keymap-row">
        <span class="keymap-act">${esc(KEYMAP_LABELS[act])}</span>
        <span class="keymap-keys">${chips}<button type="button" class="link keymap-add${adding ? " capturing" : ""}" data-add="${act}">${adding ? "press a key…" : "Add another key"}</button></span>
      </div>`;
    })
    .join("");
  host.querySelectorAll("[data-bind]").forEach((b) => {
    b.onclick = () => {
      const slot = keymapSlot(b.dataset.bind, +b.dataset.idx);
      keymapCapture = keymapCapture === slot ? null : slot;
      renderKeymapEditor();
    };
  });
  host.querySelectorAll("[data-add]").forEach((b) => {
    b.onclick = () => {
      const slot = keymapSlot(b.dataset.add, "+");
      keymapCapture = keymapCapture === slot ? null : slot;
      renderKeymapEditor();
    };
  });
  host.querySelectorAll("[data-unbind]").forEach((b) => {
    b.onclick = () => {
      const act = b.dataset.unbind;
      const keys = (KEYMAP[act] || []).filter((_, i) => i !== +b.dataset.idx);
      if (!keys.length) return; // an action keeps at least one key
      keymapCapture = null;
      setKeyBinding(act, keys);
      renderKeymapEditor();
    };
  });
}

/// Capture runs at the CAPTURE phase on the document so it beats the dialog's
/// own handlers and the app's global shortcuts — otherwise binding "Escape"
/// would close Settings instead of being recorded, and binding "P" would flag
/// a photo behind the dialog.
document.addEventListener(
  "keydown",
  (e) => {
    if (!keymapCapture) return;
    // A capture belongs to the open Settings tab (#408): with it away, nothing is being rebound, and a capture
    // left armed must not swallow keys or bind the first free one.
    if (!onScreen("settings")) {
      keymapCapture = null;
      return;
    }
    // Tab moves between the controls of the dialog; it is not a binding. It ends the capture and goes on.
    if (e.key === "Tab") {
      keymapCapture = null;
      renderKeymapEditor();
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    const [act, slot] = keymapCapture.split("#"); // slot: undefined (the first key), "2" (the third), "+" (a new one)
    if (e.key === "Escape") {
      keymapCapture = null;
      renderKeymapEditor();
      return;
    }
    // Modifiers alone are not a binding; wait for the real key.
    const k = keyOf(e);
    if (k === null) return;
    const clash = Object.entries(KEYMAP).find(
      ([other, keys]) => other !== act && keys.some((b) => canonKey(b) === k)
    );
    if (clash) {
      // Refuse rather than steal: silently unbinding another action is how a
      // user ends up with a keyboard that has quietly stopped working.
      slog(`"${keyLabel(k)}" is already ${KEYMAP_LABELS[clash[0]] || clash[0]} — pick another key`, "warn");
      return;
    }
    const have = KEYMAP[act] || [];
    const at = slot === "+" ? have.length : +(slot || 0);
    if (have.some((b, i) => i !== at && canonKey(b) === k)) {
      slog(`"${keyLabel(k)}" is already one of ${KEYMAP_LABELS[act] || act}'s keys — pick another key`, "warn");
      return;
    }
    keymapCapture = null;
    const next = have.slice();
    next[at] = k; // replaces the key pressed on, or lands after the last
    setKeyBinding(act, next);
    renderKeymapEditor();
  },
  true
);

function keyAction(e) {
  // A key with Ctrl or Alt held is its own key ("ctrl+c"): the bare bindings (cover, pick, reject) never match it,
  // so Ctrl+C and the like stay the browser's and the system's unless a combo is bound to them.
  const k = keyOf(e);
  if (k === null) return null;
  for (const [act, keys] of Object.entries(KEYMAP)) {
    if (keys.some((b) => canonKey(b) === k)) return act;
  }
  return null;
}

function similarityWord(d) {
  if (d <= 12) return "tight";
  if (d <= 19) return "fine";
  if (d <= 24) return "normal";
  if (d <= 28) return "loose";
  return "very loose";
}

/// Deterministic per-stack scatter. Seeded from the grouping so a stack looks
/// identical every render instead of reshuffling as you scroll.
function scatterAngles(seed, n) {
  let s = (seed >>> 0) || 1;
  const rnd = () => {
    s ^= s << 13; s >>>= 0;
    s ^= s >>> 17;
    s ^= s << 5; s >>>= 0;
    return s / 4294967296;
  };
  const out = [];
  for (let i = 0; i < n; i++) {
    // Each sheet leans 4 to 14 degrees, either way, by its own random draw.
    const mag = 4 + rnd() * 10;
    out.push((rnd() < 0.5 ? -1 : 1) * mag);
  }
  // The top sheet sits square to the viewer so the picture stays readable.
  out[out.length - 1] = 0;
  return out;
}

/// Stable 32-bit seed from a string, so a stack scatters the same way every render
/// regardless of its position on screen.
function strHash(str) {
  let h = 2166136261 >>> 0; // FNV-1a
  for (let i = 0; i < str.length; i++) {
    h ^= str.charCodeAt(i);
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h;
}

/// The sheets of a stack, scattered by a stable seed. Shared by the catalog
/// stacks and the home stack tiles so the two can't drift. Each sheet records its
/// angle in data-a (and --a for the hover-lift), so the hover-scrub can put each
/// image back at its own remembered angle when it brings it to the front.
function stackSheets(paths, seed) {
  const p = (paths || []).filter(Boolean);
  const angles = scatterAngles(seed, p.length);
  return p
    .map(
      (path, i) =>
        `<div class="sheet" data-a="${angles[i]}" style="--a:${angles[i]}deg;transform:rotate(${angles[i]}deg);z-index:${i + 1}">
           <img class="thumb ph" loading="lazy" decoding="async" src="${esc(thumbSrc(path))}" draggable="false" data-path="${esc(path)}" alt="">${decodeBadge(path)}${verifyBadge(path)}</div>`
    )
    .join("");
}

