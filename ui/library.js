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
    <button data-act="again" title="Opens the Import screen: with the card in, its event has a Copy again button that compares every file with its copy and copies a differing one again under a numbered name">Copy again&hellip;</button>
    <button data-act="dismiss">Dismiss</button>`;
  const r = badge.getBoundingClientRect();
  menu.style.left = `${Math.min(r.left, window.innerWidth - 340)}px`;
  menu.style.top = `${r.bottom + 4}px`;
  document.body.appendChild(menu);
  menu.querySelector('[data-act="again"]')?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    menu.remove();
    showView("import");
  });
  menu.querySelector('[data-act="dismiss"]')?.addEventListener("click", async (ev) => {
    ev.stopPropagation();
    menu.remove();
    try {
      await invoke("library_verify_dismiss", { path: full });
      delete verifyFailed[pathKey(String(full))];
      slog(`dismissed the failed-copy badge: ${file}`);
      if (openCollection) renderCollectionLive(true);
      else if (onScreen("home")) renderHome();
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
    <button data-act="reject">Flag it as rejected</button>
    <button data-act="delete"${full ? "" : " disabled"}>Delete&hellip;</button>
    <button data-act="forget" disabled title="Not built yet">Forget <small>(coming soon)</small></button>`;
  const r = badge.getBoundingClientRect();
  menu.style.left = `${Math.min(r.left, window.innerWidth - 340)}px`;
  menu.style.top = `${r.bottom + 4}px`;
  document.body.appendChild(menu);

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
    // Destructive and outside the app's own library discipline, so it asks —
    // and it recycles rather than hard-deletes, which is what makes a wrong
    // answer here recoverable.
    if (
      !(await askUser(`Send ${file} to the Recycle Bin?

This can be undone from the Recycle Bin.`, { okLabel: "Recycle", cancelLabel: "Keep" }))
    )
      return;
    try {
      await invoke("library_recycle_file", { path: full });
      slog(`recycled undecodable file: ${file}`);
      await afterRecycle(full);
    } catch (err) {
      alert(`Could not recycle it: ${err}`);
    }
  });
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
  pickNext: ["k"],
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
/// How a flag value (1, -1, 0) is named in a `photo.flag.set` request: "pick",
/// "reject", or null for none.
function flagForRequest(n) {
  return n === 1 ? "pick" : n === -1 ? "reject" : null;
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
// Deliberately one key per action rather than the list the table can hold:
// every default that has two (next/prev's arrows, edit's Enter and E) keeps
// both, and rebinding replaces the *primary* while leaving the rest intact.
// A full multi-binding editor is SPEC C-9.2 and wants its own screen.
const KEYMAP_LABELS = {
  pick: "Pick",
  reject: "Reject",
  unflag: "Unflag",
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
let keymapCapture = null; // the action currently listening for a keypress

/// The culling actions: what Settings > Culling shows of the keymap (all of it is under Keyboard).
const CULLING_ACTIONS = ["pick", "reject", "unflag", "pickNext", "rejectNext", "red", "yellow", "green", "blue", "purple", "unlabel", "score0", "score1", "score2", "score3", "score4", "shortlist"];

/// Paint every keymap editor on the screen (Culling's and Keyboard's): one keymap, both live.
function renderKeymapEditor() {
  document.querySelectorAll("[data-keymap-editor]").forEach((host) => {
    renderKeymapEditorInto(host, host.dataset.keymapEditor === "culling" ? CULLING_ACTIONS : Object.keys(KEYMAP_LABELS));
  });
}

function renderKeymapEditorInto(host, actions) {
  host.innerHTML = actions
    .map((act) => {
      const keys = KEYMAP[act] || [];
      const extra = keys.slice(1).map(keyLabel).join(" ");
      return `<div class="keymap-row">
        <span class="keymap-act">${esc(KEYMAP_LABELS[act])}</span>
        <button type="button" class="keymap-key${keymapCapture === act ? " capturing" : ""}"
                data-bind="${act}">${keymapCapture === act ? "press a key…" : esc(keyLabel(keys[0] || "—"))}</button>
        <span class="keymap-alt">${extra ? `also ${esc(extra)}` : ""}</span>
      </div>`;
    })
    .join("");
  host.querySelectorAll("[data-bind]").forEach((b) => {
    b.onclick = () => {
      keymapCapture = keymapCapture === b.dataset.bind ? null : b.dataset.bind;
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
    const act = keymapCapture;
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
    keymapCapture = null;
    setKeyBinding(act, [k, ...(KEYMAP[act] || []).slice(1)]);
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

// --- where you were last (#112) ------------------------------------------
// Library state lived in memory only, so a restart always dropped you at the
// root — even three thousand frames into a shoot. The last collection is
// remembered in the catalog and restored the FIRST time you open Library in a
// session. Not on app start: Welcome is a designed landing screen and this is
// not the place to override it (that would be JW's call, not this fix's).
//
// Restoring is best-effort by design. A remembered folder can be gone, renamed
// or on an unplugged drive, and the right answer then is the root, silently —
// the same place you would have landed before this existed.
// loose: one restore attempt per session (VS7 replaces it)
let restoredLocation = false;

// loose: the last location blob sent to the catalog, to skip a repeat
let locationSent = "";
// loose: the 1 s debounce of the location save
let locationTimer = null;

/// Save where the user is (the identity only: collection, stack, level, photo, Winnow's page and pass; ui/state/restore.js) to the catalog.
/// Opening or leaving a collection saves at once; any other change of the view saves after a second without another.
function sendLocation() {
  clearTimeout(locationTimer);
  locationTimer = null;
  const json = JSON.stringify(SLState.restore.identity(SL.getState().view, openCollection && openCollection.path));
  if (json === locationSent) return;
  locationSent = json;
  Bus.send("ui.location.set", { json });
}
function rememberLocation() {
  sendLocation();
}
SL.render((next, prev) => {
  if (next.view.library === prev.view.library) return;
  if (!restoredLocation) return; // until the saved location has been read (or the user went somewhere), what is on screen is not where they were
  clearTimeout(locationTimer);
  locationTimer = setTimeout(sendLocation, 1000);
});

/// Put back what a saved location says inside the collection that is now open: the stack, its level, the photo, Winnow's page and pass. A piece
/// that is gone was already dropped by the plan.
function applyRestorePlan(plan) {
  if (!plan.stack) return;
  const g = groupings.find((x) => x.key === plan.stack);
  if (!g) return;
  const frame = g.frames.find((f) => pathKey(f.path) === pathKey(plan.photo));
  expandStack(g, null);
  if (frame) focusFile = frame.filename;
  if (plan.level === 3 && frame) {
    previewViewOpen(frame.path, g);
  } else if (plan.winnow) {
    winnowToggle(true);
    if (plan.winnow.pass === 2) winnowSetPass(2);
    if (plan.winnow.page > 0) winnowMovePage(plan.winnow.page);
  }
}

async function restoreLocationOnce() {
  if (restoredLocation) return false;
  restoredLocation = true; // one attempt per session, success or not
  // The user may go somewhere while the saved location is being read: a collection opened, or
  // another screen. Then the saved location has no claim on the screen (true: nothing to draw).
  const wentElsewhere = () => !!openCollection || !onScreen("library");
  let saved = null;
  try {
    saved = SLState.restore.parse(await invoke("ui_location_get"));
  } catch (_) {
    return false;
  }
  if (wentElsewhere()) return true;
  if (!saved || !saved.path) return false;
  // Ask the backend for the collection rather than trusting the stored blob:
  // its name, count and dates may all have changed since, and a folder that no
  // longer exists must not become a card pointing at nothing.
  try {
    const c = await invoke("library_describe", { path: saved.path });
    if (wentElsewhere()) return true;
    if (!c || !c.path) return false;
    // A folder that is gone (an unplugged drive) lands at the root, not in a
    // collection of dead thumbnails with no message (#325).
    if (!c.present) return false;
    // A Locked collection is not opened by itself at start-up: nobody has typed its password (#707)
    if (await collectionIsShut(c.path)) return false;
    if (wentElsewhere()) return true; // the user moved on while the lock was asked about: the saved place does not pull them back (#851)
    await enterCollection(c);
    slog(`restored last location: ${c.name}`);
    if (onScreen("library") && openCollection && openCollection.path === c.path && !stackOpen()) { // a stack the user opened meanwhile is theirs: the saved one does not toggle it shut or switch it (#851)
      const plan = SLState.restore.plan(saved, SL.getState().data);
      try {
        applyRestorePlan(plan);
        if (plan.stack) slog(`restored the stack and ${plan.level === 3 ? "its preview" : "its drawer"}`);
      } catch (e) {
        slog(`the saved stack could not be opened again: ${e}`, "warn");
      }
    }
    return true;
  } catch (e) {
    slog(`last location no longer available (${saved.path}); showing the library root`);
    return false;
  }
}

async function showLibrary() {
  showView("library");
  if (openCollection) renderCollection();
  else if (await restoreLocationOnce()) return;
  else await renderLibraryRoot();
}

// ------------------------------------------------------------------ the Library's View button (#871)
// Three ways to show the collections: Covers (a card with one cover, today's), Prints (each collection drawn as a fanned stack of a few of its photos,
// the way a stack is drawn) and Photos (every photo, under a header per collection: ui/libphotos.js). The choice is remembered
// per collection set (Library, Archived, Sensitive) and Covers is the default.

const LIBRARY_VIEWS = [
  { id: "covers", label: "Covers", tip: "One cover for each collection" },
  { id: "prints", label: "Prints", tip: "Each collection as a stack of a few of its photos" },
  { id: "photos", label: "Photos", tip: "Every photo, a header for each collection" },
];

/// The Library view the set `set` is shown in: the remembered one, Covers when there is none or it is one that cannot be chosen.
function libraryViewOf(set) {
  let v = "";
  try {
    v = localStorage.getItem(`sl.libraryView.${set}`) || "";
  } catch (_) {}
  const ok = LIBRARY_VIEWS.find((x) => x.id === v && !x.disabled);
  return ok ? ok.id : "covers";
}

function libraryViewSet(set, view) {
  try {
    localStorage.setItem(`sl.libraryView.${set}`, view);
  } catch (_) {}
}

/// The View card of the Library's header: one radio per view; a view with `disabled: true` is shown and cannot be chosen.
function libraryViewCardHtml(view) {
  return LIBRARY_VIEWS.map(
    (v) =>
      `<label class="hrow" title="${esc(v.tip)}"><input type="radio" name="view-library" data-library-view="${v.id}"${v.id === view ? " checked" : ""}${v.disabled ? " disabled" : ""}> ${v.label}${v.disabled ? ' <span class="hcount">not yet</span>' : ""}</label>`
  ).join("");
}

/// One Prints card's stack: the photos the backend picked (`photos`), drawn as the stack tile draws its sheets (stackSheets, the shared scatter).
/// Until they have come the cover stands in as a single sheet.
function printStackHtml(c, photos, sensitive) {
  const list = photos && photos.length ? photos : c.cover ? [c.cover] : [];
  const sheets = stackSheets(list, c.path)
    // a Sensitive collection in the Sensitive set is blurred as its cover is (#707)
    .replace(/src="([^"]*)"/g, (m, src) => (sensitive ? `src="${src}&amp;blur=1"` : m));
  return sheets;
}

/// Ask for the stacks of the Prints cards on screen, a few collections at a time, and draw each as it comes.
async function fillPrints(body, list) {
  const need = list.map((c, i) => ({ c, i })).filter(({ c }) => !isClosedTile(c) && c.present);
  const showing = currentCollectionSet();
  for (let at = 0; at < need.length; at += 16) {
    const chunk = need.slice(at, at + 16);
    let got = {};
    try {
      got = await invoke("library_prints", { paths: chunk.map(({ c }) => c.path) });
    } catch (e) {
      slog(`library_prints failed: ${e}`, "error");
      return;
    }
    if (!body.isConnected || openCollection || libraryViewOf(currentCollectionSet()) !== "prints") return; // the user went on while it was read
    for (const { c, i } of chunk) {
      const tile = body.querySelector(`.coll-card[data-i="${i}"] .print`);
      const photos = got[c.path];
      if (tile && photos && photos.length) tile.innerHTML = printStackHtml(c, photos, showing === "sensitive" && c.sensitive);
    }
  }
}

// ------------------------------------------------------------------ the Library's two places (#884)
// A collection read in place from an Overflow folder (#870) shows in the Overflow place, every other in the Library place; a switch of two buttons
// under the name chooses, in every collection set, and is there only when there is an Overflow place set or an Overflow collection to show.
// The choice is remembered per set. (The sets are Library, Archived and Sensitive: this is not a fourth set, the collection list is the same.)

const LIBRARY_PLACES = [
  { id: "library", label: "Library", tip: "Collections in the library folder" },
  { id: "overflow", label: "Overflow", tip: "Collections read in place from the Overflow folders" },
];

function overflowPlaceSet() {
  const s = typeof settings === "object" && settings ? settings : {};
  return (s.overflow || []).some((o) => (o.path || "").trim() !== "");
}

/// The place `set` shows: the remembered one, the Library place unless Overflow was chosen and there is an Overflow to show.
function libraryPlaceOf(set, anyOverflow) {
  let v = "";
  try {
    v = localStorage.getItem(`sl.libraryPlace.${set}`) || "";
  } catch (_) {}
  return v === "overflow" && (anyOverflow || overflowPlaceSet()) ? "overflow" : "library";
}

function libraryPlaceSet(set, place) {
  try {
    localStorage.setItem(`sl.libraryPlace.${set}`, place);
  } catch (_) {}
}

function libraryPlaceSwitchHtml(anyOverflow, place) {
  if (!anyOverflow && !overflowPlaceSet()) return "";
  return (
    `<div class="place-switch" role="group" aria-label="Place">` +
    LIBRARY_PLACES.map((p) => `<button type="button" class="btn" data-library-place="${p.id}" aria-pressed="${p.id === place}" title="${esc(p.tip)}">${p.label}</button>`).join("") +
    `</div>`
  );
}

/// The Library list's head (STYLE.md "Screen layout", #673): the name, then the actions; under it the places switch when there is an Overflow.
function libraryRootHeadHtml(anyOverflow = false, place = "library") {
  // The name is the collection-set-view showing (#707): Library, Archived or Sensitive; Utilities > View Collections switches it.
  return (
    `<div class="screen-head"><h2 class="screen-name">${esc(collectionSetLabel(currentCollectionSet()))}</h2>` +
    // The everyday actions on the left, Utilities alone at the right end of the row, as on every screen (#804, STYLE.md).
    `<div class="actions actions-split"><div class="actions-main"><button class="btn" id="add-collection">+ Add collection</button>` +
    `<button class="btn" id="sync-library">Synchronize</button>` +
    headerMenuHtml("library-view", "View", "view", libraryViewCardHtml(libraryViewOf(currentCollectionSet()))) +
    `</div>` +
    `<div class="actions-more">${headerMenuHtml("library-utilities", "Utilities", "utilities", viewCollectionsCardHtml())}</div>` +
    `</div></div>` +
    libraryPlaceSwitchHtml(anyOverflow, place)
  );
}

/// The root's header is drawn more than once while it reads: wire what it holds each time.
function wireLibraryRootHead() {
  wireAddCollection();
  wireHeaderMenus($("library-body"));
  wireViewCollections($("library-body"));
  $("library-body").querySelectorAll("[data-library-view]").forEach((r) => {
    r.onchange = () => {
      if (!r.checked) return;
      libraryViewSet(currentCollectionSet(), r.dataset.libraryView);
      closeHeaderMenus();
      renderLibraryRoot();
    };
  });
  $("library-body").querySelectorAll("[data-library-place]").forEach((b) => {
    b.onclick = () => {
      libraryPlaceSet(currentCollectionSet(), b.dataset.libraryPlace);
      renderLibraryRoot();
    };
  });
}

async function renderLibraryRoot() {
  const showing = currentCollectionSet();
  setWindowTitle(collectionSetLabel(showing));
  unmountCompactHeader(); // the collection's docked bar and its open menu go with the collection (#803)
  openCollection = null;
  scanActive = false; // no open collection: no scan of one is showing (a late partial for the one left is dropped by its guards)
  visibleKeys.clear();
  publishOpenStack(null); // no collection now: nothing is held behind another
  invoke("library_exif_idle").catch(() => {}); // the list of collections: paused camera-info passes may run (#692)
  // After the clear, not before: this records "the root", and going up is an
  // explicit choice that should survive a restart like any other.
  rememberLocation();
  undecodable = {};
  verifyFailed = {};
  // STYLE.md "Screen layout" (#673): no breadcrumbs at the top level; the name row, then the actions row.
  $("library-crumbs").innerHTML = "";
  let rootHead = libraryRootHeadHtml(false, libraryPlaceOf(showing, false));
  $("library-body").innerHTML = rootHead + '<div class="empty">Reading library…</div>';
  wireLibraryRootHead();
  let listed;
  try {
    listed = await invoke("library_collections", { set: showing });
  } catch (e) {
    slog(`library_collections failed: ${e}`, "error");
    if (!openCollection) {
      $("library-body").innerHTML = rootHead + `<div class="empty">Couldn’t read the library.<br><small>${esc(String(e))}</small></div>`;
      wireLibraryRootHead();
    }
    return;
  }
  // The user opened a collection while this was reading: its screen is not for the list to draw over.
  if (openCollection) return;
  // The two places (#884): the same list, the Overflow collections apart from the rest
  const anyOverflow = listed.some((c) => c.overflow);
  const place = libraryPlaceOf(showing, anyOverflow);
  rootHead = libraryRootHeadHtml(anyOverflow, place);
  collections = listed.filter((c) => (place === "overflow" ? !!c.overflow : !c.overflow));
  if (!collections.length) {
    $("library-body").innerHTML =
      rootHead +
      (place === "overflow"
        ? `<div class="empty">No Overflow ${esc(collectionSetLabel(showing))} collections.<br><small>Settings &rsaquo; Overflow: “Read Overflow now” adds the collections of each place.</small></div>`
        : listed.length
        ? `<div class="empty">Every ${esc(collectionSetLabel(showing))} collection is in Overflow.<br><small>Choose Overflow above.</small></div>`
        : showing === "library"
        ? '<div class="empty">No collections yet.<br><small>Import a card, or “+ Add collection” to point at an existing folder.</small></div>'
        : `<div class="empty">No ${esc(collectionSetLabel(showing))} collections.<br><small>Tick ${esc(collectionSetLabel(showing))} in a collection's Utilities card to put it here.</small></div>`);
    wireLibraryRootHead();
    return;
  }
  const prints = libraryViewOf(showing) === "prints";
  libraryPhotosStop();
  if (libraryViewOf(showing) === "photos") {
    $("library-body").innerHTML = rootHead + '<div id="library-photos"></div>';
    wireLibraryRootHead();
    libraryPhotosView = libraryPhotosMount({ wrap: $("library-photos"), scroller: views.library, list: collections, showing, open: libraryOpenCollection });
    if (renderLibraryRoot.keep != null) { views.library.scrollTop = renderLibraryRoot.keep; renderLibraryRoot.keep = null; libraryPhotosView.update(); }
    return;
  }
  $("library-body").innerHTML =
    rootHead +
    `<div class="collections${prints ? " prints" : ""}">` +
    collections
      .map(
        (c, i) =>
          `<div class="coll-card ${c.present ? "" : "missing"}${isClosedTile(c) ? " locked" : ""}" data-i="${i}">
             ${isClosedTile(c) ? LOCK_ART_HTML : prints ? `<div class="stack print">${printStackHtml(c, null, showing === "sensitive" && c.sensitive)}</div>` : `<img class="thumb${c.cover ? " ph" : ""}" loading="lazy" decoding="async" ${c.cover ? `src="${esc(thumbSrc(c.cover, undefined, showing === "sensitive" && c.sensitive))}"` : ""} alt="">`}
             <h3>${c.locked ? `<span class="lock-mark" title="${c.unlocked_secs ? "Locked; open for now" : "Locked"}">🔒</span> ` : ""}${esc(c.name)}</h3>
             <small>${c.present ? "" : "Not found on disk · "}${c.offline ? `<span class="offline-word">Offline</span>${c.start ? " · " : ""}` : ""}${
            c.start ? esc(dateAndRange(c.start, c.end)) : ""
          }</small>
             <small>${plural(c.count, "photo")} · ${fmtBytes(c.total_bytes)}</small>
           </div>`
      )
      .join("") +
    "</div>";
  wireLibraryRootHead();
  if (prints) fillPrints($("library-body"), collections);
  if (renderLibraryRoot.keep != null) { views.library.scrollTop = renderLibraryRoot.keep; renderLibraryRoot.keep = null; }
  document.querySelectorAll(".coll-card").forEach((el) => {
    el.onclick = () => libraryOpenCollection(collections[Number(el.dataset.i)]);
  });
}

// loose: the Photos view showing on the Library root (ui/libphotos.js), so a redraw of the root can take its scroll listener off
let libraryPhotosView = null;
function libraryPhotosStop() {
  if (libraryPhotosView) libraryPhotosView.stop();
  libraryPhotosView = null;
}

/// A click on a collection of the Library root (a card, a Photos header) or on one of its photos (`fileName`): the collection opens, at that photo.
async function libraryOpenCollection(c, fileName) {
  if (!c.present) {
    alert(`This folder is no longer at:\n${c.path}`);
    return;
  }
  // A locked collection asks its password first (the backend keeps the unlock window; the page only asks)
  if (!(await unlockCollectionIfNeeded(c))) return;
  renderLibraryRoot.keep = views.library.scrollTop; // Back from the collection finds the list where it was left (#850)
  enterCollection(c, fileName);
}

// ------------------------------------------------------------------ Synchronize (#686)
// The Library's Synchronize button asks `library.sync.run` (the palette's "Synchronize" is the same command): the catalog
// takes in every folder of photos under the library folder. It runs as a task; while it does the button shows "folder N of
// M" and is Cancel. The report is a toast when the task ends.

/// The running Synchronize's task id, or null.
// (syncTask, the running library sync task, is data.tasks.sync)
const SYNC_LAST_KEY = "sl.sync.last";

function syncLastRun() {
  try {
    return localStorage.getItem(SYNC_LAST_KEY) || "";
  } catch (_) {
    return "";
  }
}

/// The button's face: its word, the progress while it runs.
function paintSyncButton() {
  const b = document.getElementById("sync-library");
  if (!b) return;
  if (syncTask === null) {
    b.textContent = "Synchronize";
    const last = syncLastRun();
    b.title = last ? `Take in every folder of photos under the library folder. Last run ${last}.` : "Take in every folder of photos under the library folder.";
    return;
  }
  const t = (typeof tasksList !== "undefined" ? tasksList : []).find((x) => x.id === syncTask);
  b.textContent = t && t.total ? `Cancel · folder ${Math.min(t.done + 1, t.total)} of ${t.total}` : "Cancel · reading folders…";
  b.title = "Stop Synchronize. What it has taken in stays; run it again to finish.";
}

/// Start Synchronize, or cancel it when it is running.
async function syncLibrary() {
  if (syncTask !== null) {
    cancelTask(syncTask);
    return;
  }
  try {
    const r = await Bus.request("library.sync.run", {});
    syncTask = r.task;
    paintSyncButton();
  } catch (e) {
    showKeyHint(`Couldn't synchronize: ${String(e).replace(/^Error: /, "")}`);
  }
}

Bus.on("task/", (payload, msg) => {
  if (syncTask === null || !payload || payload.id !== syncTask) return;
  if (msg.topic === "task/progress") return void paintSyncButton();
  if (msg.topic !== "task/done" && msg.topic !== "task/error") return;
  syncTask = null;
  if (msg.topic === "task/done") {
    try {
      localStorage.setItem(SYNC_LAST_KEY, new Date().toLocaleString());
    } catch (_) {}
    showKeyHint(`Synchronize: ${payload.detail}`);
    slog(`synchronize: ${payload.detail}`);
  } else if (payload.detail === "cancelled") {
    showKeyHint("Synchronize stopped. Run it again to finish.");
  } else {
    showKeyHint(`Synchronize: ${payload.detail}`);
  }
  paintSyncButton();
  if (!openCollection && onScreen("library")) renderLibraryRoot();
});

function wireAddCollection() {
  const sync = $("sync-library");
  if (sync) {
    sync.onclick = syncLibrary;
    paintSyncButton();
  }
  const b = $("add-collection");
  if (!b) return;
  b.onclick = async () => {
    const dir = await open({ directory: true, title: "Choose a folder of photos to add as a collection" });
    if (!dir) return;
    try {
      // the same request Claude's collection_add sends: one undoable step in the library history (#55)
      await Bus.request("collection.add", { path: dir, actor: "user" });
      await renderLibraryRoot();
    } catch (e) {
      alert(`Could not add collection: ${e}`);
    }
  };
}

// Generation token for scans. Every enterCollection bumps it; every scan event
// and result carries the generation it belongs to, so a collection the user has
// left can never repaint the current view — while its scan still runs to
// completion in the background and banks the fingerprint cache.
// loose: a timer or a request token: bookkeeping for one async job, not state
let scanGen = 0;
// Issues scan ids and nothing else. scanGen is the id the screen is showing: going
// back to a collection whose scan is running sets it back to that scan's id, so
// issuing the next id from scanGen could hand out one another running scan owns,
// and that scan's events would then paint into the new collection (#306).
// loose: a timer or a request token: bookkeeping for one async job, not state
let nextScanId = 0;
// scanActive (a scan of the open collection is running) is data.library.scanning, read and written through page.js

/// What an open collection with nothing to group says, in one place to reword.
const EMPTY_COLLECTION_TEXT = {
  noPhotos: "No photos in this folder",
  onlySubCollections: "Only sub-collections here",
};

/// A Map keyed by a folder path, where every spelling of the path is one key:
/// slashes either way, any case, a trailing slash or not. A collection's path
/// reaches the UI in several spellings (Import: backslashed keep-case; Home:
/// lowercase canonical; the Library root: forward-slash keep-case) (#214).
class PathMap extends Map {
  static key(path) {
    return pathKey(path);
  }
  get(path) { return super.get(PathMap.key(path)); }
  set(path, value) { return super.set(PathMap.key(path), value); }
  has(path) { return super.has(PathMap.key(path)); }
  delete(path) { return super.delete(PathMap.key(path)); }
}
// Last stacks seen per collection path, so re-entering a collection shows them
// immediately instead of a blank "Grouping 0/N" while it re-scans. Updated on
// every partial and on completion.
const groupingsCache = SL.stackCache; // data.cache in the store, with the Map calls this file makes
// Scans currently running, path -> generation. Re-entering a collection whose
// scan is still going re-adopts that generation instead of starting a second,
// competing scan (which starved the first and left the grid stuck at 0).
const inflightScans = new PathMap();

/// The Similarity value (and the time gap) this collection was last grouped with, kept by the core per collection (#304); the default
/// when none was chosen. It becomes the params every scan and the slider use, and the slider shows it.
async function loadStackingParams(path, here) {
  const gp = await invoke("library_stacking_params", { path }).catch(() => null);
  if (!gp || (here && !here())) return;
  stackingParams = { gap_secs: gp.gap_secs, max_distance: gp.max_distance };
  paintSimilarity();
}
/// The Stack card's slider and its word, from stackingParams.
function paintSimilarity() {
  const sim = document.getElementById("similarity");
  if (sim) sim.value = stackingParams.max_distance;
  const label = document.getElementById("similarity-label");
  if (label) label.textContent = similarityWord(stackingParams.max_distance);
}

function libraryCrumbs(c) {
  $("library-crumbs").innerHTML =
    `<button id="crumb-catalog">Library</button><span>›</span><span>${esc(c.name)}</span>`;
  $("crumb-catalog").onclick = () => renderLibraryRoot();
}

/// Sub-collections are known in milliseconds while the scan takes seconds, so
/// paint them as soon as they land rather than holding them behind the scan.
function loadChildStrip(c) {
  childCollections = [];
  invoke("library_child_collections", { path: c.path })
    .then((list) => {
      if (openCollection !== c) return; // navigated away mid-flight
      childCollections = list || [];
      const strip = childCollectionsHtml();
      if (strip && !$("library-body").querySelector(".child-colls")) {
        $("library-body").insertAdjacentHTML("afterbegin", strip);
        wireChildCollections();
      }
    })
    .catch(() => {});
}
// A structural change (or the final result) arrived while a loupe was open —
// re-render the grid underneath when the loupe closes.
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let pendingRegroup = false;

/// Tell the background scan of the open collection to pause (the user is acting)
/// or resume. Fire-and-forget; a stale collection just has no live scan to hear.
function pauseBackground(paused, path = openCollection && openCollection.path) {
  if (!path) return Promise.resolve();
  return invoke("library_pause_background", { path, paused }).catch(() => {});
}

/// How often a held pause is renewed. The backend lets a pause lapse after 10 s without a renewal (#255), so a screen
/// that goes away mid-request cannot leave the scan parked; while the request is out this keeps the pause up.
// loose: a tuning constant that a test shortens
let PAUSE_RENEW_MS = 3000;

/// Pause the collection's background work and keep it paused until the returned function is called (the resume).
async function holdBackground(path) {
  await pauseBackground(true, path);
  const timer = setInterval(() => pauseBackground(true, path), PAUSE_RENEW_MS);
  return () => {
    clearInterval(timer);
    return pauseBackground(false, path);
  };
}

/// Fold the backend's authoritative stacks into the on-screen ones DURING a scan.
/// Mid-scan the backend only knows the *persisted* stacks (the streamed clusters
/// aren't saved yet), so adopting it wholesale would wipe everything still
/// streaming. Instead: persisted stacks win for the frames they own (they're
/// user-decided), and each on-screen stack keeps whatever frames weren't claimed;
/// a stack emptied by the claim drops out. The scan's final render reconciles the
/// rest.
function reconcileMidScan(local, persisted) {
  const claimed = new Set();
  const out = [];
  for (const g of persisted) {
    out.push(g);
    for (const f of g.frames) claimed.add(f.filename);
  }
  for (const g of local) {
    if (persisted.some((p) => p.key === g.key)) continue; // already represented
    const remaining = g.frames.filter((f) => !claimed.has(f.filename));
    if (remaining.length === g.frames.length) {
      out.push(g); // untouched
    } else if (remaining.length) {
      out.push({ ...g, frames: remaining, count: remaining.length }); // shrunk
    } // else fully claimed → drop
  }
  return out;
}

// Stack edits are requests (JW, 2026-08-23): the stack receiver applies the
// edit, records it for undo, and replies with the collection's new stack-state.
// While one of ours is in flight, its own stack.changed fact is ignored — the
// reply already carries the state and the caller renders it.
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let stackRequestsInFlight = 0;
// Ids of this screen's own requests whose reply has not arrived. A fact whose
// `by` is one of them was caused by this screen, which has already painted it;
// reading the catalog for it could show an older state of a later, unsaved
// change (two quick drops: A's fact arrives while B is painted but not yet
// committed). The fact is published before the reply, so the id is still here.
// loose: a queue or set of work in flight: bookkeeping, not state
const ownStackRequests = new Set();
function sendOwnStackRequest(topic, payload) {
  const p = Bus.request(topic, payload);
  ownStackRequests.add(p.id);
  const forget = () => ownStackRequests.delete(p.id);
  p.then(forget, forget);
  return p;
}
async function stackRequest({ path, uuid = null, images = null, key = null, name = null }) {
  stackRequestsInFlight++;
  try {
    const r = await Bus.request("stack.set", { path, actor: "user", uuid, images, ...(key && name ? { key, name } : {}) });
    return r.groupings;
  } finally {
    stackRequestsInFlight--;
  }
}

const samePath = (a, b) =>
  pathKey(a) === pathKey(b);

/// Take stacks the backend sent for `path` (the collection the request was made
/// for, captured BEFORE the await). They are remembered for that collection
/// whatever is open now; they become the screen's data, and the caller paints,
/// only if that collection is still the open one (returns true then). A reply
/// that arrives after the user opened another collection must not be painted
/// into it or cached under it (#303); sendOrder guards the same way.
function adoptStacks(path, stacks) {
  const here = !!openCollection && samePath(openCollection.path, path);
  const next = here && scanActive ? reconcileMidScan(groupings, stacks) : stacks;
  groupingsCache.set(path, next);
  if (here) groupings = next;
  return here;
}

// Stacks changed by anything else — an undo or redo (Ctrl+Z), or Claude — reload
// the open collection from the catalog (a cheap read, no clustering). A change
// to a collection's stacks is announced as the kinds that happened: stack.added,
// stack.removed, stack.changed (a rename or a reorder is a stack.changed naming no
// stack). This screen repaints the same for all three; the topics are listed
// out, not a "stack." prefix, which would also hear the stack.set request.
// One change can announce itself as two facts (a stack made from frames is a
// stack.added and a stack.changed, both published after the commit): the first
// reload already sees the whole change, so a fact from the same message for the
// same collection does not read and repaint again.
// loose: the last stack fact heard, to tell our own from another's
let lastStackFact = { by: null, path: null };
async function onStackFact(p) {
  if (!p || !openCollection || !samePath(p.path, openCollection.path)) return;
  if ((p.cause === "update" || p.cause === "order") && stackRequestsInFlight > 0) return;
  if (p.by && ownStackRequests.has(p.by)) return;
  if (p.by && p.by === lastStackFact.by && samePath(p.path, lastStackFact.path)) return;
  lastStackFact = { by: p.by || null, path: p.path };
  const path = openCollection.path;
  // The stack changed (an HDR merge adds a member): the brackets are read again, so the new file has its role at once (a result, not a frame with none
  // until the next launch: the badge said 3+1 before a restart and 3+2 after, and the tucking differed with it; #841)
  loadBrackets(path, () => !!openCollection && samePath(openCollection.path, path));
  try {
    const persisted = await invoke("library_open", { path });
    const wasOpen = stackOpen();
    if (adoptStacks(path, persisted)) {
      if (stackOpen()) refreshOpenDrawer(); // (the stack's key may be gone: reconcile has moved the view to the stack that holds its photos)
      else {
        // the facts closed the open stack (no stack holds its frames any more): the drawer that showed it goes with it
        if (wasOpen) {
          closeLoupe();
          renderCollectionLive();
        } else renderCollection(true);
      }
    }
  } catch (e) {
    slog(`reload after stack change failed: ${e}`, "error");
  }
}
if (window.Bus) for (const topic of ["stack.added", "stack.changed", "stack.removed"]) window.Bus.on(topic, onStackFact);

// ========================================================== importing (#559)
// While an import fills a collection the Library shows it as the files land
// (docs/design/import-flow.md section 3): each `photo.added` fact appends its
// photos to the end of the grid as loose singles, in capture order and without
// moving a tile that is already on screen, each fading in a moment after the one
// before. Grouping them waits for the first ARRIVE_FIRST_PASS_AT photos, then
// runs at most once per ARRIVE_REGROUP_EVERY_MS, and once more when the import
// ends. The two numbers are meant to be tuned; they sit side by side.
const ARRIVE_FIRST_PASS_AT = 10;
// loose: a tuning constant that a test shortens
let ARRIVE_REGROUP_EVERY_MS = 2000;
/// Collections an import is filling, by path: { key (the event), done, total
/// (files copied of files to copy), frames (path -> frame of each photo that has
/// landed), lastPass, passed (frames the last pass knew), pass (one is running),
/// timer, ended }. Gone once the import has ended and its last pass is done.
const importingColls = new PathMap();

/// The Import screen has started an import into `path` (event `key`, `total` files).
function markImporting(path, key, total = 0) {
  importingColls.set(path, { key, done: 0, total, frames: new Map(), lastPass: 0, passed: 0, pass: false, timer: null, ended: false });
}

const importStatusText = (st) => `importing ${st.done} of ${st.total}`;

function paintImportStatus() {
  const st = openCollection && importingColls.get(openCollection.path);
  const el = document.getElementById("import-status");
  if (st && el) el.textContent = importStatusText(st);
}

// A verify that found bad copies has marked their photos: read the marks again (#565).
listen("ingest://verified", (e) => {
  if (e.payload && Array.isArray(e.payload.bad) && e.payload.bad.length) {
    refreshVerifyFailed(openCollection ? openCollection.path : null);
  }
});

listen("ingest://progress", (e) => {
  const p = e.payload;
  for (const st of importingColls.values()) {
    if (st.key !== p.key) continue;
    st.done = p.phase === "done" ? p.total : p.done;
    st.total = p.total;
  }
  paintImportStatus();
});

const two = (n) => String(n).padStart(2, "0");
const localStamp = (sec) => {
  const d = new Date(sec * 1000);
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} ${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}`;
};

/// A frame for a photo that has just landed. The mtime stands in for the capture
/// time until the EXIF pass finds the real one, as it does for the scan.
function landedFrame(path, mtime) {
  const filename = String(path).split(/[\\/]/).pop();
  const ext = filename.split(".").pop().toLowerCase();
  const stamp = localStamp(mtime || 0);
  return { path, filename, captured: stamp, epoch: mtime || 0, mtime: mtime || 0, size: 0, phash: "", raw: RAW_EXTS.includes(ext) };
}

/// A loose single for a landed frame, as the scan would make it.
function landedGrouping(f, dir) {
  return { key: `${PathMap.key(dir)}|${f.filename}`, uuid: null, name: null, count: 1, is_stack: false, seed: 1, start: f.captured, end: f.captured, frames: [f] };
}

/// `list` plus a single for every landed photo it does not have: a pass or a
/// reload that began before a photo landed does not know it.
function withLanded(st, list) {
  const have = new Set(list.flatMap((g) => g.frames.map((f) => PathMap.key(f.path))));
  const dir = openCollection ? openCollection.path : "";
  return list.concat([...st.frames.values()].filter((f) => !have.has(PathMap.key(f.path))).map((f) => landedGrouping(f, dir)));
}

/// A `photo.added` fact: photos have landed in a collection (`paths`, with their
/// `mtimes`). Always remembered; shown at once only when the collection's grid is
/// what is on screen (a drawer or Develop ignores it, and the grid is drawn from
/// the remembered photos when it comes back).
function onPhotoAdded(p) {
  const st = p && importingColls.get(p.collection);
  if (!st) return;
  const fresh = [];
  (p.paths || []).forEach((path, i) => {
    if (st.frames.has(PathMap.key(path))) return;
    const f = landedFrame(path, (p.mtimes || [])[i]);
    st.frames.set(PathMap.key(path), f);
    fresh.push(f);
  });
  if (!fresh.length || !openCollection || !samePath(openCollection.path, p.collection)) return;
  const singles = fresh.map((f) => landedGrouping(f, p.collection));
  groupings = groupings.concat(singles);
  groupingsCache.set(p.collection, groupings);
  const container = document.querySelector("#library-body .groupings");
  if (!container || stackOpen() || !onScreen("library")) {
    pendingRegroup = true; // drawn from `groupings` when the drawer closes or the grid comes back
  } else {
    // The batch fades in one tile after another: 50 ms apart, or squeezed into a
    // quarter second when it is bigger than five (index.html: --arrive-fade/-step).
    // Only the stacks that pass the filter are drawn (#591: the UI stays dumb);
    // `groupings` above has all of them.
    const shown = visibleStacks(singles, flagFilter);
    releaseGrid(container);
    shown.forEach((g, i) => {
      const el = document.createElement("div");
      el.className = "grouping landing";
      el.dataset.key = g.key;
      el.__frames = frameSetOf(g);
      el.style.setProperty("--n", String(i));
      if (shown.length > 5) el.style.setProperty("--arrive-step", `${250 / shown.length}ms`);
      el.innerHTML = groupingInnerHtml(g);
      container.appendChild(el);
      wireGrouping(g, el);
    });
    updateGroupingMergeBar();
    paintGridFlags();
    applyFlagFilter();
    paintStacksCount(container);
  }
  scheduleRegroup(p.collection);
}
if (window.Bus) window.Bus.on("photo.added", onPhotoAdded);

/// The header's count of stacks, from the cards in `container` that are not going away (a card collapsed into another stays in the
/// list until the next render, hidden and marked `__away`).
function paintStacksCount(container) {
  const stacksEl = document.querySelector(".collection-head .event-meta span:nth-child(3)");
  if (!stacksEl) return;
  const n = [...container.children].filter((c) => !c.__away).length;
  stacksEl.textContent = plural(n, "stack");
}

/// Group what has landed: once ARRIVE_FIRST_PASS_AT photos are in, then at most
/// one pass per ARRIVE_REGROUP_EVERY_MS, and one when the import has ended.
function scheduleRegroup(path) {
  const st = importingColls.get(path);
  if (!st || st.pass || st.frames.size === st.passed) return;
  if (!st.ended && st.frames.size < ARRIVE_FIRST_PASS_AT) return;
  const wait = st.ended ? 0 : Math.max(0, st.lastPass + ARRIVE_REGROUP_EVERY_MS - Date.now());
  clearTimeout(st.timer);
  st.timer = setTimeout(() => regroupImporting(path), wait);
}

/// One incremental grouping pass over a collection being imported into: the
/// photos with no stack yet are clustered and the result replaces the loose
/// singles on screen (the grid settles them into stacks).
async function regroupImporting(path) {
  const st = importingColls.get(path);
  if (!st || st.pass) return;
  const open = () => !!openCollection && samePath(openCollection.path, path);
  st.pass = true;
  st.lastPass = Date.now();
  st.passed = st.frames.size;
  try {
    if (open()) {
      const gen = ++nextScanId;
      scanGen = gen;
      inflightScans.set(path, gen);
      const result = await ensureStacking(path, stackingParams);
      if (inflightScans.get(path) === gen) inflightScans.delete(path);
      const next = withLanded(st, result || []);
      groupingsCache.set(path, next);
      if (open()) {
        groupings = next;
        if (stackOpen() || !onScreen("library")) pendingRegroup = true;
        else renderCollectionLive();
      }
    }
  } catch (e) {
    slog(`grouping pass during the import failed: ${e}`, "error");
  } finally {
    st.pass = false;
    if (st.ended && st.frames.size === st.passed) finishImporting(path);
    else scheduleRegroup(path);
  }
}

/// The import has ended and its last pass is done: this is an ordinary collection again.
function finishImporting(path) {
  const st = importingColls.get(path);
  if (!st) return;
  clearTimeout(st.timer);
  importingColls.delete(path);
  if (openCollection && samePath(openCollection.path, path)) {
    patchOpenCollection({ count: groupings.reduce((n, g) => n + g.frames.length, 0) });
    renderCollection(stackOpen());
    afterStacking(path); // ranking and the develop-state stats, as after any scan
  }
}

/// The import into `path` has ended (the Import screen heard ingest://done).
function importEnded(path, key) {
  const st = importingColls.get(path);
  if (!st) return;
  st.ended = true;
  st.done = st.total;
  if (st.frames.size === st.passed && !st.pass) finishImporting(path);
  else scheduleRegroup(path);
  paintImportStatus();
}

/// The Library for a collection an import is filling: its stored stacks and the
/// photos landed so far, with no scan of the half-copied folder; the passes
/// above group it as it grows.
async function enterImporting(c) {
  const st = importingColls.get(c.path);
  const gen = ++nextScanId;
  scanGen = gen;
  scanActive = false;
  const here = () => gen === scanGen && openCollection && openCollection.path === c.path;
  Bus.send("recent.collection.add", { path: c.path });
  groupings = withLanded(st, groupingsCache.get(c.path) || []);
  renderCollection();
  loadChildStrip(c);
  try {
    const opened = await invoke("library_open", { path: c.path });
    if (!here()) return;
    groupings = withLanded(st, opened || []);
    groupingsCache.set(c.path, groupings);
    renderCollection();
  } catch (e) {
    slog(`library_open failed for ${c.name} while importing: ${e}`, "error");
  }
  if (!here()) return;
  invoke("library_flags", { dir: c.path }).then((m) => here() && SL.dispatch({ type: "fact/flags.loaded", flags: m || {} })).catch(() => {});
  loadLabels(c.path, here);
  loadScores(c.path, here);
  loadShortlist(c.path, here);
  scheduleRegroup(c.path);
}

// A collection added, renamed or removed from anywhere (the list's own button, Claude, an undo): the Library list, if it is
// what is showing, reads again (#55). Inside a collection nothing moves under the user; the list is read when it is next shown.
if (window.Bus) window.Bus.on("collection.changed", () => {
  if (onScreen("library") && !openCollection && $("add-collection")) renderLibraryRoot();
});

// Photos moved between collections from anywhere but this page's own move (Ctrl+Z or Ctrl+Y of a move, Claude's `photo.collection.set`):
// what is showing is read again, so the photos come back into (or leave) the open collection's grid and the collection the move made
// appears on (or goes from) the Library list, with no reload (#485). The page's own move repaints itself when it ends.
// loose: a count of this page's own moves in flight: bookkeeping, not state
let ownMoves = 0;
if (window.Bus) window.Bus.on("photo.collection.changed", (p) => {
  if (ownMoves > 0 || !p || !onScreen("library")) return;
  if (!openCollection) {
    if ($("add-collection")) renderLibraryRoot();
    return;
  }
  const here = openCollection.path;
  if (!samePath(p.from, here) && !samePath(p.to, here)) return;
  readAfterMove(here).then((g) => {
    if (!openCollection || !samePath(openCollection.path, here)) return; // the user left while it read
    groupings = g;
    paintKeepingOpenStack(openStackFiles());
  }).catch(() => {});
});

// A cover change from anywhere (an undo, Claude) — keep the in-memory copies
// in step; the tiles themselves refetch whenever Home / the library root open.
if (window.Bus) window.Bus.on("collection.cover.changed", (p) => {
  if (!p) return;
  if (openCollection && samePath(p.collection, openCollection.path)) patchOpenCollection({ cover: p.cover });
  for (const c of collections) if (samePath(c.path, p.collection)) c.cover = p.cover;
});

/// One stack mutation — merge, carve, drag, dissolve are all this. `uuid` names
/// the stack to change (null creates one); `images` its new members (null
/// deletes it). Exclusive membership on the backend means the sources take care
/// of themselves. Pauses the scan first (the action preempts the chore), then
/// adopts the new stack-state — reconciled into the streamed view if a scan is
/// mid-flight — re-renders, and resumes.
async function stackUpdate({ uuid = null, images = null, keepLoupe = false }) {
  if (!openCollection) return;
  const path = openCollection.path;
  const release = await holdBackground(path);
  try {
    const persisted = await stackRequest({ path, uuid, images });
    if (adoptStacks(path, persisted)) renderCollection(keepLoupe);
  } finally {
    release();
  }
}

/// Naming a draft keeps it (#321): ONE `stack.set` carrying the name, so one Ctrl+Z undoes both, held like any stack
/// edit (the scan stands aside and the stacks it streamed are reconciled), and filed under the collection that was
/// open when the name was typed, not the one open when the reply came. Returns whether that collection is still the
/// one on screen (then `groupings` is the new state and the caller paints).
async function keepDraftNamed(g, name) {
  if (!openCollection) return false;
  const path = openCollection.path;
  const release = await holdBackground(path);
  try {
    const persisted = await stackRequest({ path, uuid: g.uuid, images: g.frames.map((f) => f.filename), key: g.key, name });
    return adoptStacks(path, persisted);
  } finally {
    release();
  }
}

/// Merge the groupings named by `keys` into one. The survivor keeps its stack
/// identity (prefer `preferKey`, else the first that is already a stack); loose
/// singletons in the set just fold their frames in. Nothing needs the sources'
/// ids — the survivor is set to the union and exclusive membership empties the
/// rest.
async function mergeStacks(keys, preferKey, keepLoupe = false) {
  const involved = keys.map((k) => groupings.find((g) => g.key === k)).filter(Boolean);
  if (involved.length < 2) return;
  const survivor =
    (preferKey && involved.find((g) => g.key === preferKey && g.uuid)) ||
    involved.find((g) => g.uuid) ||
    null;
  const seen = new Set();
  const files = [];
  for (const g of involved) {
    for (const f of g.frames) {
      if (!seen.has(f.filename)) {
        seen.add(f.filename);
        files.push(f.filename);
      }
    }
  }
  await stackUpdate({ uuid: survivor ? survivor.uuid : null, images: files, keepLoupe });
  return stackHolding(files);
}

/// Merge, then make the merged stack the active one (#720): the only selected stack, scrolled into view, and shown in the
/// drawer when a stack was open when the merge was asked for (the re-drawn grid closes the drawer it had). Used by a drag of
/// one stack onto another, the frame menu's "Merge N stacks" and the merge bar.
async function mergeAndActivate(keys, preferKey) {
  const hadDrawer = !!openGrouping && stackOpen();
  // In the stack column (levels 2 and 3) the drawer stays where it is and takes the merged stack (the survivor, if the
  // open stack was the one dragged onto another), on the same level and the same photo (#750).
  const inColumn = hadDrawer && !!stackCol;
  const merged = await mergeStacks(keys, preferKey, inColumn);
  selectedGroupings.clear();
  if (!merged) {
    paintGroupingSelection();
    if (inColumn) keepColumnOpenStack();
    return null;
  }
  selectedGroupings.add(merged.key);
  paintGroupingSelection();
  if (inColumn) {
    refreshOpenDrawer();
    keepColumnOpenStack();
    return merged;
  }
  const card = document.querySelector(`#library-body .grouping[data-key="${CSS.escape(merged.key)}"]`);
  if (hadDrawer) expandStack(merged, card ? card.querySelector(".stack") : null);
  else if (card) card.scrollIntoView({ block: "nearest" });
  return merged;
}

// ---------------------------------------------------------- manual order (#131/#140)
// JW, 2026-08-29: the order the user drags the grid into persists per
// collection and overrides capture order. A drop sends the whole new order of
// the collection's stacks and loose photos as one `stack.order.set` request.

/// How `stack.order.set` names a grouping: a stored stack by uuid, a loose photo by
/// filename. A cluster the scan hasn't stored yet has neither, so it isn't sent.
function orderElement(g) {
  if (g.uuid) return { stack: g.uuid };
  if (g.frames && g.frames.length === 1) return { photo: g.frames[0].filename };
  return null;
}

/// `list` with the groupings in `movedKeys` taken out and put back, in their
/// own order, just before (or `after`) the grouping `targetKey`.
function reorderGroupings(list, movedKeys, targetKey, after) {
  const moved = list.filter((g) => movedKeys.has(g.key));
  const rest = list.filter((g) => !movedKeys.has(g.key));
  let i = rest.findIndex((g) => g.key === targetKey);
  if (i < 0 || !moved.length) return list;
  if (after) i += 1;
  return [...rest.slice(0, i), ...moved, ...rest.slice(i)];
}

/// While grouping is still running, a reorder lives only here (JW: "keep the
/// order info in the UI until you're done" — no entry is made for a photo
/// grouping hasn't handled): per collection path (lowercased), each
/// grouping's filenames in the order the user left them.
// (heldOrders, the hand orders held during a scan by collection path key, is data.library.held)
const heldKey = (path) => pathKey(path);

/// Re-impose a held order on a fresh list of groupings (a partial, or the
/// scan's result): the ones that share a photo with a held grouping take the
/// slots those groupings fill, in the held order; the rest stay where they
/// are. A grouping the scan rebuilt can lose its place; JW: "losing a position
/// or three isn't as big a deal".
function applyHeldOrder(list, held) {
  const slotOf = (g) => held.findIndex((fs) => g.frames.some((f) => fs.includes(f.filename)));
  const matched = list.map((g, i) => ({ g, i, s: slotOf(g) })).filter((m) => m.s >= 0);
  const sorted = [...matched].sort((a, b) => a.s - b.s);
  const out = [...list];
  matched.forEach((m, k) => {
    out[m.i] = sorted[k].g;
  });
  return out;
}

/// Show `next` as the collection's order, and keep it: sent now, or held until
/// the grouping scan is done. `shown` is the order the screen shows now (the stored order unless the view is sorted, #620): a drop
/// that leaves it as it is sends nothing.
async function reorderTo(next, keepLoupe = false, shown = groupings) {
  if (!openCollection) return;
  const path = openCollection.path;
  if (next.length === shown.length && next.every((g, i) => g.key === shown[i].key)) return; // dropped where it was
  const prev = groupings;
  groupings = next;
  groupingsCache.set(path, groupings);
  sortKeys.collection = "hand"; // the order just made is the one to show
  renderCollectionLive(keepLoupe);
  if (keepLoupe) keepColumnOpenStack(); // a drop in the stack column keeps the level and the open stack (#750)
  if (scanActive) {
    heldOrders.set(heldKey(path), next.map((g) => g.frames.map((f) => f.filename)));
    return;
  }
  sendOrder(path, next, prev);
}

/// After the stack column's cards were drawn again with the drawer kept: the open stack's card is marked and in view.
function keepColumnOpenStack() {
  if (!openGrouping) return;
  markOpenStack(openGrouping);
  scrollColumnToOpenStack();
}

/// Send `list`'s order as one `stack.order.set` request, without waiting. The
/// screen already shows `list`; the stack.changed fact the receiver publishes
/// reloads the collection from the catalog, which is the order that was kept.
/// If the request is refused the order before the drop (`prev`) goes back, unless
/// the screen has moved on since.
function sendOrder(path, list, prev) {
  const order = list.map(orderElement).filter(Boolean);
  sendOwnStackRequest("stack.order.set", { path, order, actor: "user" }).catch((e) => {
    if (prev && openCollection && samePath(openCollection.path, path) && groupings === list) {
      groupings = prev;
      groupingsCache.set(path, prev);
      renderCollectionLive(stackOpen()); // (#876: the open stack stays open)
    }
    slog(`reorder failed, order put back: ${e}`, "error");
  });
}

/// The frame whose stack a visit to a collection wants opened, by collection path,
/// until the first stack holding it is seen.
const pendingFocus = new PathMap();

/// `focusFrame`, if given (a filename), opens that frame's stack drawer as
/// soon as the scan resolves — the Home "stack" tile uses this so clicking a
/// stack there jumps straight to it instead of landing on the collection root.
async function enterCollection(c, focusFrame) {
  // A Locked collection asks its password before it is shown, however it was reached (#707)
  if (!(await collectionGate(c))) return;
  // Entry points include the Home tiles, which are on another view — make sure
  // the Library view is the one showing.
  showView("library");
  EvLog.click("open.collection", { path: c.path, n: c.count });
  removeLoupe(); // the old collection's drawer, preview and stack column go at once, whether or not the new one's stacks are cached (#849)
  openCollection = c;
  openGrouping = null;
  armRememberedView(c); // a collection left in the Shortlist view opens in it again, once its shortlist and stacks are read (#839)
  sortKeys.collection = SORT_DEFAULTS.collection; // a collection opens by shoot time
  selectedGroupings.clear();
  SL.dispatch({ type: "fact/quality.loaded", scores: {} });
  userScrolled = false; // re-enable auto-follow of the growing edge for this scan
  restoredLocation = true; // an explicit open supersedes any pending restore
  rememberLocation();
  libraryCrumbs(c);
  setWindowTitle(c.name); // before any stack is drawn: renderCollection names it only once there are stacks (#692)
  // Read camera facts (EXIF) into the catalog in the background — incremental, a
  // below-normal chore. Fire-and-forget; nothing on screen waits on it.
  // When it stored anything new, re-read the dimensions: on a first visit the
  // fetch below runs before this pass has written any, so without this the
  // drawer probes thumbnails instead of using #141's stored sizes until the
  // NEXT visit (#165).
  invoke("library_exif", { path: c.path })
    .then((n) => {
      if (n > 0 && openCollection && openCollection.path === c.path) {
        loadBrackets(c.path, () => openCollection && openCollection.path === c.path);
        return invoke("library_dims", { dir: c.path }).then((m) => {
          if (openCollection && openCollection.path === c.path) SL.dispatch({ type: "fact/dims.loaded", dims: m || {} });
        });
      }
    })
    .catch(() => {});

  // Never a blank "Grouping 0/N" on a collection we already know: show the last
  // stacks we have for it (from a prior visit or a partial), and fall back to the
  // progress screen only for one never grouped this session.
  const showKnownOrProgress = () => {
    const cached = groupingsCache.get(c.path);
    if (cached && cached.length) {
      groupings = cached;
      renderCollection();
    } else {
      groupings = []; // none known for THIS collection: the last one's stacks are not its own
      $("library-body").innerHTML = scanProgressHtml(c.count);
      armScanWaiting(scanGen);
    }
  };

  // Open the focus stack's drawer, once. expandStack toggles, so asking again
  // after the scan would shut the drawer the first call opened (#218); the
  // request is consumed by the first stack that matches.
  // The request is kept per collection, not in this call: a scan that is still
  // running belongs to an EARLIER visit, and the handler that sees its stacks is
  // that visit's, so a later visit's request must be findable from there (#491).
  if (focusFrame) pendingFocus.set(c.path, focusFrame);
  else pendingFocus.delete(c.path);
  const focusStack = () => {
    const focus = pendingFocus.get(c.path);
    if (!focus) return;
    const g = groupings.find((x) => x.frames.some((f) => f.filename === focus));
    if (!g) return;
    pendingFocus.delete(c.path);
    const stackEl = document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"] .stack`);
    expandStack(g, stackEl);
  };

  // If a scan for this collection is already running (we left it to continue in
  // the background, @docs/async.md), re-adopt its generation instead of starting
  // a second scan that would compete with it and leave both crawling — the cause
  // of the stuck "Grouping 0/678" on re-entry. Its partials render here.
  // A collection an import is filling is not scanned as a whole: it shows what has
  // landed, and the grouping passes of `regroupImporting` take it from there (#559).
  if (importingColls.has(c.path)) return enterImporting(c);
  const running = inflightScans.get(c.path);
  if (running != null) {
    scanGen = running;
    scanActive = true;
    showKnownOrProgress();
    focusStack(); // from the stacks already known; none yet means the grid, as before
    loadChildStrip(c);
    const here = () => openCollection && openCollection.path === c.path;
    invoke("library_flags", { dir: c.path }).then((m) => here() && SL.dispatch({ type: "fact/flags.loaded", flags: m || {} })).catch(() => {});
  loadLabels(c.path, here);
  loadScores(c.path, here);
  loadShortlist(c.path, here);
    // Stored dimensions alongside the flags (#141) — the drawer and Welcome use
    // them instead of probing a thumbnail for its aspect.
    invoke("library_dims", { dir: c.path }).then((m) => here() && SL.dispatch({ type: "fact/dims.loaded", dims: m || {} })).catch(() => {});
    loadStackingParams(c.path, here);
    loadBrackets(c.path, here);
    return;
  }

  const gen = ++nextScanId;
  scanGen = gen;
  // Registered now, before the first await: coming back while library_open is
  // still out re-adopts this visit instead of starting a second scan (#306).
  inflightScans.set(c.path, gen);
  scanActive = true;
  // Still looking at this collection? Replies can arrive after the user has
  // moved on; they still finish their work, but only paint while this is true.
  const here = () => gen === scanGen && openCollection && openCollection.path === c.path;
  Bus.send("recent.collection.add", { path: c.path });
  showKnownOrProgress();
  loadChildStrip(c);

  // Show persisted stacks immediately (a read, no clustering) for instant
  // feedback — then always run the incremental pass below.
  try {
    // The stored stacks first: a read of a few ms. The folder's .xmp sidecars are seeded after they are on screen
    // (the slow part of a first open on a big folder, #256), not before.
    const opened = await invoke("library_open", { path: c.path });
    // Moved on before the scan started: start nothing more for this visit.
    // The stacks are stored; the scan and the chores after it run, in order,
    // on the next visit. Starting them now would run a full-priority scan of
    // a collection nobody is looking at ahead of the one they are, hold every
    // analysis chore behind it, and race a second scan of the same folder if
    // the user comes back. A scan that HAS started still
    // carries on in the background (@docs/async.md).
    if (!here()) {
      if (inflightScans.get(c.path) === gen) inflightScans.delete(c.path); // no scan was started for this visit
      return;
    }
    if (opened && opened.length) {
      groupings = opened;
      groupingsCache.set(c.path, opened);
      // A drawer already open on this collection is not rebuilt under the user's hands (#259); the same hold the
      // scan's result takes.
      if (stackOpen()) pendingRegroup = true;
      else renderCollection();
      focusStack();
      slog(`opened ${c.name} from storage — ${groupings.length} stacks`);
    } else {
      showScanPhase("sidecars"); // nothing to show yet: the bar says what the wait is (#113)
    }
    await invoke("library_seed_sidecars", { path: c.path });
    if (!here()) {
      if (inflightScans.get(c.path) === gen) inflightScans.delete(c.path);
      return;
    }
  } catch (e) {
    slog(`library_open failed for ${c.name}, scanning: ${e}`, "error");
  }

  // Always run the incremental pass. It clusters ONLY images not already in a
  // stack, so it's a fast no-op on a fully-grouped collection and it incorporates
  // any ungrouped images — new files, or a collection whose first scan was
  // interrupted (as here: 2 merged stacks saved, ~1200 images never grouped). The
  // pulse and merge-during-scan fixes keep it from disrupting the shown stacks.
  slog(`open collection: ${c.name} (${c.count} photos)`);
  const t = performance.now();
  try {
    const flagsP = invoke("library_flags", { dir: c.path }).catch(() => ({}));
    invoke("library_dims", { dir: c.path }).then((m) => here() && SL.dispatch({ type: "fact/dims.loaded", dims: m || {} })).catch(() => {});
    loadBrackets(c.path, here);
    refreshUndecodable(c.path, gen);
    refreshVerifyFailed(c.path, gen);
    setTimeout(() => refreshUndecodable(c.path, gen, true), 2500);
    await loadStackingParams(c.path, here); // the Similarity value this collection was last grouped with (#304), before the scan asks
    const scanP = ensureStacking(c.path, stackingParams);
    const flags = await flagsP;
    if (here()) SL.dispatch({ type: "fact/flags.loaded", flags: flags || {} });
    loadLabels(c.path, here);
  loadScores(c.path, here);
  loadShortlist(c.path, here);
    const result = await scanP;
    // Only this visit's own entry: a later visit may have replaced it.
    if (inflightScans.get(c.path) === gen) inflightScans.delete(c.path);
    afterStacking(c.path);
    let ready = result;
    const held = heldOrders.get(heldKey(c.path));
    if (held) {
      ready = applyHeldOrder(result, held);
      heldOrders.delete(heldKey(c.path));
      sendOrder(c.path, ready);
    }
    groupingsCache.set(c.path, ready);
    if (!here()) return; // user moved on
    scanActive = false;
    groupings = ready;
    slog(`collection ready: ${c.name} — ${groupings.length} groupings in ${Math.round(performance.now() - t)} ms (ui)`);
    if (stackOpen()) pendingRegroup = true;
    else renderCollectionLive();
    focusStack();
  } catch (e) {
    if (inflightScans.get(c.path) === gen) inflightScans.delete(c.path);
    afterStacking(c.path);
    if (!here()) return;
    scanActive = false;
    slog(`open collection failed: ${c.name} — ${e}`, "error");
    // Only fall back to an error screen if nothing was shown from storage.
    if (!groupings || !groupings.length) {
      $("library-body").innerHTML = `<div class="empty">${esc(e)}</div>`;
    }
  }
}

/// The chores that wait for the stacks (#165): ranking (winner covers, trophies;
/// the backend's quality/ranked bus message repaints whatever is on screen) and
/// the develop-state stats for #120 tags. They start when the grouping scan
/// replies, so they never share the index pool with the scan the user is
/// waiting on. Both are cheap on a collection measured at import; otherwise
/// they share one decode per frame. Runs even if the user has moved on: the
/// passes still store their results.
function afterStacking(path) {
  ensureQuality(path);
  invoke("library_image_stats", { path }).catch(() => {});
  startRenderFill(path); // draw Storylight's own picture for every tile (#645)
}

// A determinate bar the first fingerprinting pass fills. Re-opening a collection
// is near-instant (fingerprints are cached), so this mostly flashes; on a fresh
// collection the first partial groupings replace it within a second or two.
function scanProgressHtml(count) {
  return `
    <div class="scan-progress">
      <div class="scan-label" id="scan-label" data-count="${count}">Stacking <b id="scan-num">0</b> / ${count} photos by similarity…</div>
      <div class="scan-track"><div class="scan-fill" id="scan-fill"></div></div>
    </div>`;
}

// Opening a collection has two phases and they used to share one label, so a
// big folder sat on "Grouping 0 / 4097 photos by similarity…" for the whole
// sidecar read — naming a step that had not started (#113). The backend now
// says which phase it is in; this swaps the wording, and the bar goes
// indeterminate while there is no count to show.
// (the grouping facts are heard below, by folder)

/// A bar that has counted nothing after this long is waiting behind other work (the first open of folders just
/// registered by Synchronize reads camera info first, and the machine-load throttle holds background work), not
/// grouping: say so, so "0 / 115" is not mistaken for a stuck scan (#692). The next count puts the numbers back.
const SCAN_WAITING_AFTER_MS = 1500;
function armScanWaiting(gen) {
  setTimeout(() => {
    const label = $("scan-label");
    const num = $("scan-num");
    if (gen !== scanGen || !label || !num || Number(num.textContent) > 0 || label.dataset.waiting) return;
    if (label.textContent.startsWith("Reading")) return; // the sidecar phase already says what it waits for
    label.dataset.waiting = "1";
    label.textContent = "Waiting for other work…";
    const fill = $("scan-fill");
    if (fill) fill.classList.add("indeterminate");
  }, SCAN_WAITING_AFTER_MS);
}

/// Name the phase on the big progress bar, if it is showing: "sidecars" while
/// `library_seed_sidecars` reads the .xmp files (set by enterCollection), anything else
/// restores the determinate "Grouping N / M" bar.
function showScanPhase(phase) {
  const label = $("scan-label");
  const fill = $("scan-fill");
  if (label) delete label.dataset.waiting;
  if (phase === "sidecars") {
    if (label) label.textContent = "Reading Lightroom sidecars…";
    if (fill) fill.classList.add("indeterminate");
  } else if (label) {
    // Restore the determinate label; the progress listener fills in the count.
    const n = label.dataset.count || "";
    label.innerHTML = `Stacking <b id="scan-num">0</b> / ${esc(n)} photos by similarity…`;
    if (fill) fill.classList.remove("indeterminate");
  }
}

// Grouping by message (#168). One request, `stacking.ensure {path, params}`, asks for a folder's grouping to be made sure of; the
// owner (stacking.rs) answers with facts keyed by the folder and its job number: stacking/phase, progress, partial (a whole
// snapshot of the stacks so far), alive (a heartbeat every 2 s while the job runs), and the end, stacking/done or stacking/failed.
// This screen listens for the folder it shows. Bus.request is not used: it gives up at 60 s and a scan can take minutes.
const stackingWaits = new PathMap(); // folder -> { resolvers, heard, strikes, timer, params }: asked, no end yet
const stackingEnded = new PathMap(); // folder -> the number of the last job whose end was heard; anything older is late
/// A silent job is looked into after this long without a word from it, and the ask is repeated (harmless: the owner joins).
const GROUPING_SILENCE_MS = 10000;
/// After this many silent spells in a row the bar says it stalled and the wait ends in an error.
const GROUPING_STALL_STRIKES = 3;

/// Ask for `path` to be grouped; resolves with its stacks at stacking/done, rejects with stacking/failed's error.
function ensureStacking(path, params) {
  return new Promise((resolve, reject) => {
    let w = stackingWaits.get(path);
    if (!w) {
      w = { resolvers: [], heard: performance.now(), strikes: 0, timer: null, params };
      w.timer = setInterval(() => checkStackingAlive(path), GROUPING_SILENCE_MS / 4);
      stackingWaits.set(path, w);
    }
    w.resolvers.push({ resolve, reject });
    Bus.send("stacking.ensure", { path, params });
  });
}

function endStackingWait(path) {
  const w = stackingWaits.get(path);
  if (!w) return null;
  clearInterval(w.timer);
  stackingWaits.delete(path);
  return w;
}

/// Quiet for GROUPING_SILENCE_MS: say so, ask the task list whether the job is alive, ask again if it is not, and give up after
/// GROUPING_STALL_STRIKES such spells.
async function checkStackingAlive(path) {
  const w = stackingWaits.get(path);
  if (!w || performance.now() - w.heard < GROUPING_SILENCE_MS) return;
  w.heard = performance.now();
  w.strikes++;
  const base = String(path).split(/[\\/]/).filter(Boolean).pop() || path;
  slog(`grouping ${base}: no word from the job for ${GROUPING_SILENCE_MS / 1000} s (${w.strikes} of ${GROUPING_STALL_STRIKES})`, "warn");
  if (w.strikes >= GROUPING_STALL_STRIKES) {
    endStackingWait(path);
    if (openCollection && samePath(openCollection.path, path)) {
      const label = $("scan-label");
      if (label) label.textContent = "Stacking stalled";
      const fill = $("scan-fill");
      if (fill) fill.classList.add("indeterminate");
    }
    slog(`grouping ${base} stalled: ${GROUPING_STALL_STRIKES} silent spells in a row`, "error");
    for (const r of w.resolvers) r.reject(`grouping stalled: no word from the job for ${(GROUPING_SILENCE_MS * GROUPING_STALL_STRIKES) / 1000} s`);
    return;
  }
  let running = false;
  try {
    const tasks = await invoke("tasks_list");
    running = (tasks || []).some((t) => t.kind === "stacking" && t.state === "running" && String(t.label || "").includes(base));
  } catch (_) {}
  if (!stackingWaits.get(path)) return; // it ended while we asked
  if (running) {
    slog(`grouping ${base}: the job is still running, waiting`, "info");
  } else {
    slog(`grouping ${base}: no job is running, asking again`, "warn");
    Bus.send("stacking.ensure", { path, params: w.params });
  }
}

// A fact about a folder that is not on screen is for a scan going on in the background: nothing to paint. Said once per folder and
// kind in the log, so a bar stuck at "Grouping 0 of N" with a job running shows what the screen was listening to (#186).
// loose: a queue or set of work in flight: bookkeeping, not state
const droppedScanIds = new Set();
function noteDroppedScan(what, path) {
  const k = `${what}:${path}`;
  if (droppedScanIds.has(k) || droppedScanIds.size > 50) return;
  droppedScanIds.add(k);
  try { Bus.send("ui.log.add", { level: "info", msg: `${what} for ${path} dropped: the screen is on ${openCollection ? openCollection.path : "no collection"}` }); } catch (_) {}
}

Bus.on("stacking/", (p, m) => {
  const path = p && p.path;
  if (!path) return;
  const w = stackingWaits.get(path);
  const last = stackingEnded.get(path) || 0;
  const late = (p.job || 0) <= last;
  const isEnd = m.topic === "stacking/done" || m.topic === "stacking/failed";
  if (w && (isEnd || !late)) {
    w.heard = performance.now();
    w.strikes = 0;
  }
  if (isEnd) {
    if (!late) stackingEnded.set(path, p.job || 0);
    const asked = endStackingWait(path);
    if (!asked) return; // a job nobody here asked for (a reset, MCP): its own flow shows it
    for (const r of asked.resolvers) m.topic === "stacking/done" ? r.resolve(p.stacks || []) : r.reject(p.error || "grouping failed");
    return;
  }
  if (late) return; // a job that has already ended: whatever it still says is old
  const shown = openCollection && samePath(openCollection.path, path);
  if (m.topic === "stacking/phase") {
    if (shown) showScanPhase(p.phase);
  } else if (m.topic === "stacking/progress") {
    if (!shown) return noteDroppedScan("stacking/progress", path);
    const done = p.done || 0;
    const total = p.total || 0;
    if (done > 0 && $("scan-label") && $("scan-label").dataset.waiting) showScanPhase("stacking"); // counting at last
    // The big bar (before the first partial) and the slim strip (after) — update
    // whichever is on screen.
    for (const [fillId, numId] of [
      ["scan-fill", "scan-num"],
      ["scan-strip-fill", "scan-strip-num"],
      ["scan-compact-fill", "scan-compact-num"],
    ]) {
      const fill = document.getElementById(fillId);
      const num = document.getElementById(numId);
      if (fill && total) fill.style.width = `${Math.round((done / total) * 100)}%`;
      if (num) num.textContent = done;
    }
  } else if (m.topic === "stacking/partial") {
    if (!shown) return noteDroppedScan("stacking/partial", path);
    applyStackingPartial(p);
  }
});

// Partial groupings streamed while the scan runs: stacks appear and merge live,
// so a 1300-frame import is browsable within seconds. Fully interactive — the
// user can open a stack and start culling while the rest keeps arriving.
function applyStackingPartial(p) {
  if (!scanActive) return;
  if (!Array.isArray(p.groupings) || !p.groupings.length) return;
  const held = openCollection && heldOrders.get(heldKey(openCollection.path));
  // An incremental scan's partial holds only the photos it is adding: fold it into
  // the stacks already on screen instead of replacing them, or drops onto an old
  // stack, and the grid after a drawer closes, lose them until the scan ends (#322).
  const merged = reconcileMidScan(groupings, p.groupings).sort((x, y) => (x.start || "").localeCompare(y.start || ""));
  groupings = held ? applyHeldOrder(merged, held) : merged;
  if (openCollection) groupingsCache.set(openCollection.path, groupings); // for instant re-entry
  if (stackOpen()) {
    // Don't yank a loupe out from under the user mid-cull; catch up on close.
    pendingRegroup = true;
    return;
  }
  if (dragState) {
    // Nor out from under a drag. Re-rendering replaces the .stack being
    // dragged, so its pointerup listener dies with it and `finish` never
    // runs — leaving the ghost stuck to the cursor with nothing to drop on.
    // A big collection streams a partial about once a second for as long as
    // the scan lasts, so this is the common case, not a rare race.
    pendingRegroup = true;
    return;
  }
  // Update the grid in place: no global reflow, arrivals at the edge, merges
  // highlight-then-collapse. (renderCollectionLive still does the full-rebuild
  // FLIP settle for the final render and one-off post-edit re-renders.)
  applyPartialLive(groupings);
}

/// Above this many stacks the fly-together animation is skipped: it reads two
/// getBoundingClientRect() per stack (forced layout, twice over) plus a ghost
/// per merged stack, and at several hundred stacks the motion is illegible
/// anyway — you cannot follow 300 things moving at once. Still used by the
/// one-off settle renders (renderCollectionLive); streaming partials go through
/// applyPartialLive, which never rebuilds the whole grid.
const LIVE_ANIM_MAX_STACKS = 60;

/// Re-render the groupings grid with motion: surviving stacks slide to their new
/// spot, newly formed stacks materialize, and stacks that were absorbed into
/// another fly into their new home — so live regrouping reads as "images flying
/// together into stacks" rather than a blink.
function renderCollectionLive(keepLoupe = false) {
  noteThumbVersions(groupings.flatMap((g) => g.frames || []));
  if (!flyAnimationsReady()) {
    // The app's own bootstrap can stream a fast collection's first few
    // partials before the screen has visually settled (flyAnimationDelayMs
    // past the load mark, default 500ms) — no flying-stacks this early, just
    // render plainly. Every render after that gets the full animated
    // treatment.
    renderCollection(keepLoupe);
    return;
  }
  if (groupings.length > LIVE_ANIM_MAX_STACKS) {
    // Too many to animate legibly, and the measuring alone would cost more
    // than the render — see LIVE_ANIM_MAX_STACKS.
    renderCollection(keepLoupe);
    return;
  }
  const prev = new Map();
  document.querySelectorAll("#library-body .grouping").forEach((el) => {
    if (!el.dataset.key) return; // a keyless node can't be matched or animated
    const img = el.querySelector(".sheet:last-child img");
    prev.set(el.dataset.key, {
      rect: el.getBoundingClientRect(),
      src: img && img.src && !img.classList.contains("ph") ? img.src : "",
    });
  });
  renderCollection(keepLoupe);
  if (!prev.size) return; // first paint — nothing to animate from

  const now = new Map();
  document.querySelectorAll("#library-body .grouping").forEach((el) => {
    if (el.dataset.key) now.set(el.dataset.key, el);
  });

  for (const [key, el] of now) {
    const old = prev.get(key);
    if (old) {
      prev.delete(key);
      const r = el.getBoundingClientRect();
      const dx = old.rect.left - r.left;
      const dy = old.rect.top - r.top;
      if (Math.abs(dx) > 1 || Math.abs(dy) > 1) {
        el.style.transition = "none";
        el.style.transform = `translate(${dx}px, ${dy}px)`;
        requestAnimationFrame(() => {
          el.style.transition = "transform .34s cubic-bezier(.2,.75,.25,1)";
          el.style.transform = "";
          el.addEventListener("transitionend", () => (el.style.transition = ""), { once: true });
        });
      }
    } else {
      // A stack that didn't exist last render: materialize.
      el.style.opacity = "0";
      el.style.transform = "scale(.7)";
      requestAnimationFrame(() => {
        el.style.transition = "opacity .3s ease, transform .3s ease";
        el.style.opacity = "";
        el.style.transform = "";
        setTimeout(() => (el.style.transition = ""), 350);
      });
    }
  }

  // Vanished stacks were merged into another: fly a ghost of their top sheet
  // from where they were into the stack that now holds their anchor frame.
  for (const [key, old] of prev) {
    const file = key.split("|").pop();
    const host = groupings.find((g) => g.frames.some((f) => f.filename === file));
    const target = host && now.get(host.key);
    if (!target) continue;
    flyGhost(old.rect, target.getBoundingClientRect(), old.src);
  }
}

/// Solitaire-style flight: an arc (the .fly-ghost keyframes lift through a
/// midpoint) plus a little tumble — sign/magnitude randomized per call so a
/// burst of several flying at once doesn't look identical. `from`/`to` are
/// DOMRects (or plain {left,top,width,height} objects); `src` is an optional
/// thumbnail image URL for the ghost's face.
function flyGhost(from, to, src) {
  const ghost = document.createElement("div");
  ghost.className = "fly-ghost";
  ghost.style.left = `${from.left}px`;
  ghost.style.top = `${from.top}px`;
  ghost.style.width = `${from.width}px`;
  ghost.style.height = `${from.height}px`;
  if (src) ghost.style.backgroundImage = `url("${src}")`;
  ghost.style.setProperty("--dx", `${to.left - from.left + (to.width - from.width) / 2}px`);
  ghost.style.setProperty("--dy", `${to.top - from.top + (to.height - from.height) / 2}px`);
  ghost.style.setProperty("--rot", `${(Math.random() < 0.5 ? -1 : 1) * (8 + Math.random() * 10)}deg`);
  document.body.appendChild(ghost);
  ghost.style.animation = "fly-ghost 650ms cubic-bezier(.3,.7,.4,1) forwards";
  setTimeout(() => ghost.remove(), 700);
}

// ---------------------------------------------------------------- stack cards

/// The stack's visible sheets (bottom → top). Once the stack is ranked, the TOP
/// card (highest z) is the best-of-stack **winner**; the cards behind it are a
/// time-spread sample of the rest — variety, not near-duplicates of the winner
/// (JW: the 2nd/3rd cards should show the stack's diversity, or mid/final). Before
/// ranking, all sheets are the time-spread sample (the original behaviour).
function stackCardSheets(g0) {
  // Frames Storylight cannot read are not shown, so they are never a stack's face.
  // A DNG is never a stack's face while it has another kind of frame (#792).
  const g = Object.assign({}, g0, { frames: preferNonDng(g0.frames.filter((f) => !isIgnored(f))) });
  const n = g.frames.length;
  // A bracket's picture is its mid-exposure raw, whichever frame was sampled or
  // ranked best (an underexposed wing is never the face of a stack).
  const lead = (f) => {
    const b = bracketOf(f);
    if (!b || b.role === "base") return f;
    return g.frames.find((x) => { const c = bracketOf(x); return c && c.id === b.id && c.role === "base"; }) || f;
  };
  const uniq = (paths) => [...new Set(paths)];
  const base = uniq(sampleAcross(g.frames, Math.min(5, n)).map((f) => lead(f).path));
  if (n <= 1) return base;
  const { cover: coverName } = rankFrames(g.frames);
  const winFrame = coverName && g.frames.find((f) => f.filename === coverName);
  if (!winFrame) return base;
  const cover = lead(winFrame);
  const coverId = (bracketOf(cover) || {}).id;
  const others = uniq(
    sampleAcross(
      g.frames.filter((f) => f.filename !== cover.filename && !(coverId && (bracketOf(f) || {}).id === coverId)),
      Math.min(4, n - 1)
    ).map((f) => lead(f).path)
  ).filter((p) => p !== cover.path);
  return [...others, cover.path]; // winner last = on top (the cover)
}

/// The inside of a `.grouping` card — the stack visual and its caption. Factored
/// out so the full render and the live streaming update build identical cards.
/// How many of a stack's photos are picked, rejected, and not flagged yet
/// ("unflagged", JW's word for a photo with no flag, #642).
function stackFlagCounts(g) {
  let pick = 0, rej = 0;
  for (const f of g.frames) {
    const v = flagOf(f.path);
    if (v === 1) pick++;
    else if (v === -1) rej++;
  }
  return { pick, rej, unflagged: g.frames.length - pick - rej };
}

/// The thin bar under a stack: green picks, red rejects, grey unflagged, each as wide
/// as its share of the stack.
function stackBarHtml(c) {
  const total = c.pick + c.rej + c.unflagged;
  if (!total) return "";
  const seg = (cls, n) => (n ? `<i class="${cls}" style="width:${((n / total) * 100).toFixed(2)}%"></i>` : "");
  return seg("pk", c.pick) + seg("rj", c.rej) + seg("uf", c.unflagged);
}

/// The corner badge says what still needs a decision: how many are unflagged; once
/// every photo is flagged, a check and the pick count; if every one is rejected,
/// a dim x.
function stackBadge(c) {
  if (c.unflagged > 0) return { text: `${c.unflagged} unflagged`, cls: "unflagged" };
  if (c.pick > 0) return { text: `\u2713 ${c.pick}`, cls: "done" };
  return { text: "\u2715", cls: "rejected" };
}

/// The caption's second line: the counts, in the bar's colours, then the time.
/// A named stack has no "N images" label above it, so it leads with the total.
function stackMetaHtml(g, c, tr) {
  const parts = [];
  if (g.name) parts.push(esc(plural(g.count, "photo")));
  if (c.pick) parts.push(`<span class="pk">${c.pick} picked</span>`);
  if (c.rej) parts.push(`<span class="rj">${c.rej} rejected</span>`);
  if (c.unflagged) parts.push(`<span class="uf">${c.unflagged} unflagged</span>`);
  if (g.hidden) parts.push(`<span class="hd">${g.hidden} hidden</span>`);
  if (tr) parts.push(esc(tr));
  return parts.join(" \u00b7 ");
}

/// The HDR badge on a stack tile (the open drawer has its own, per bracket): one
/// bracket says `HDR 3+1` like the drawer, several say `HDR ×N`, and a stack
/// holding only some of a bracket's frames says `HDR 2/4`, marked split, so a stack
/// made by hand that divides a bracket is visible without being rewritten. Empty
/// until the brackets are loaded, and for a stack with none.
/// A single photo's flag, in the corner a stack's count has (#752): a pick is the green done badge with a flag, a reject the white-on-red cross, an
/// unflagged photo has none.
function singleFlagMark(c) {
  if (!c.pick && !c.rej) return null;
  return c.pick ? { text: "⚑", cls: "done", title: "Picked" } : { text: "✕", cls: "rejected", title: "Rejected" };
}
function singleFlagMarkHtml(c) {
  const m = singleFlagMark(c);
  return m ? `<span class="count ${m.cls}" data-single="1" title="${m.title}">${m.text}</span>` : "";
}
/// A single photo's shortlist mark (#839), in the top right group left of its flag badge: the bookmark, or nothing. `g` is the tile's stack.
function singleShortlistMarkHtml(g) {
  return g.frames.length === 1 && shortlistedOf(g.frames[0].path) && shortlistMarkShown("stacks") ? `<span class="shortlist-mark" title="${SHORTLIST_MARK_TITLE}"></span>` : "";
}

/// What a stack's HDR badge says, or null when it holds no bracket: { cls, text, title }.
function stackHdrInfo(g) {
  const held = new Map(); // bracket id -> { tag, frames, raws } in this stack
  for (const f of g.frames) {
    const b = bracketOf(f);
    if (!b || !b.id || b.role === "ignored") continue;
    const h = held.get(b.id) || { tag: b, frames: 0, raws: 0 };
    h.frames++;
    if (b.role !== "result") h.raws++;
    held.set(b.id, h);
  }
  const all = [...held.values()];
  if (!all.length) return null;
  const cut = all.find((h) => h.frames < h.tag.size);
  if (cut) return { cls: " split", text: `HDR ${cut.frames}/${cut.tag.size}`, title: "This bracket is split across stacks" };
  if (all.length > 1) return { cls: "", text: `HDR ×${all.length}`, title: `${all.length} exposure brackets` };
  const [h] = all;
  const extra = h.frames - h.raws;
  return { cls: "", text: `HDR ${h.raws}${extra ? `+${extra}` : ""}`, title: `HDR bracket: ${h.raws} raws${extra ? ` + ${extra} finished` : ""}` };
}
function stackHdrBadge(g) {
  const b = stackHdrInfo(g);
  return b ? `<span class="bracket-badge tile-hdr${b.cls}" title="${esc(b.title)}">${b.text}</span>` : "";
}

/// A tile is a stack's (counts, bar, badge) when it holds several frames, or held
/// several before a filter hid some.
const isStackTile = (g) => g.count > 1 || g.hidden > 0;

/// What a tile's markup depends on besides the flag counts: how many frames it shows
/// of how many. A change (the filter, a flag moving a frame in or out) rebuilds it.
const stackSig = (g) => `${g.hidden || 0}/${(g.frames || []).length}`;

function groupingInnerHtml(g) {
  // Up to 5 sheets so a big stack reads as a stack; cover = the ranked winner.
  const sheets = stackCardSheets(g);
  const stack = stackSheets(sheets, g.seed);
  // The cover is the last sheet (on top): a DNG cover says so, like its frame in the drawer.
  const dngCover = isDngPath(sheets[sheets.length - 1]) ? `<span class="dng-badge" title="Adobe DNG file">DNG</span>` : "";
  // A stack shows its count as the label (naming one keeps it); a single image
  // needs no "1 image" label.
  const label = g.name
    ? `<span class="grouping-name named">${esc(g.name)}</span>`
    : g.count > 1
      ? `<span class="grouping-name unnamed" title="Draft stack — naming it keeps it">${plural(g.count, "image")}</span>`
      : "";
  const tr = timeRange(g.start, g.end);
  const isStack = isStackTile(g);
  const c = stackFlagCounts(g);
  const badge = stackBadge(c);
  const meta = isStack ? stackMetaHtml(g, c, tr) : esc(tr);
  return `
      <div class="stack" data-act="open">
        ${isStack ? `<span class="count ${badge.cls}" title="${plural(g.count, "photo")}">${badge.text}</span>` : singleFlagMarkHtml(c)}${isStack ? "" : singleShortlistMarkHtml(g)}
        ${dngCover}
        ${isStack ? stackHdrBadge(g) : ""}
        ${stack}
      </div>
      ${isStack ? `<div class="flag-bar">${stackBarHtml(c)}</div>` : ""}
      <div class="grouping-cap">
        <div class="grouping-title"><span data-act="rename">${label}</span>${orientIconsHtml(g)}</div>
        <small>${meta}</small>
      </div>`;
}

function groupingCardHtml(g) {
  return `<div class="grouping" data-key="${esc(g.key)}" data-sig="${stackSig(g)}">${groupingInnerHtml(g)}</div>`;
}

/// Stamp each rendered card with the set of filenames it holds, so the next
/// streaming partial can match stacks by membership overlap even though the
/// stack's key (its earliest-frame anchor) shifts as frames join.
function tagGroupingFrames() {
  const byKey = new Map(groupings.map((g) => [g.key, new Set(g.frames.map((f) => f.filename))]));
  document.querySelectorAll("#library-body .grouping").forEach((n) => {
    n.__frames = byKey.get(n.dataset.key) || new Set();
  });
}

// -------------------------------------------------- live streaming (no reflow)
//
// The scan streams a fresh clustering snapshot ~once a second. Re-rendering the
// whole grid from it reshuffles every tile (a re-cluster near the front of the
// timeline shoves everything down a cell), which reads as "the screen jumps
// every couple of seconds" with no story. Instead we update the grid IN PLACE:
//
//   • stacks already on screen keep their slot and update where they changed;
//   • genuinely new stacks ARRIVE in capture order (at the growing edge when they
//     are the latest, and then the view follows them, until the user scrolls —
//     then we leave the scroll alone);
//   • a stack absorbed into another is HIGHLIGHTED, then collapses into it,
//     so "these are being stacked" is a legible beat rather than a silent swap.
//
// Stacks are matched across snapshots by frame-set overlap, not by key: the key
// is the stack's earliest-frame anchor, which changes the moment an earlier
// frame joins, so key equality is not stack identity.

// Timings are tunable — the story should read, not stall. JW's "highlight for
// 3–5s" is the feel we want, but it can't apply to every merge on a 4000-frame
// import (the scan would finish first), so the beat plays for merges in view, a
// few at a time; the rest collapse quietly.
const STACK_HIGHLIGHT_MS = 2200; // how long a to-be-stacked stack glows first
const MAX_LIVE_HIGHLIGHTS = 3;   // concurrent highlight-then-collapse beats
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let liveHighlights = 0;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let userScrolled = false; // set once the user takes over scrolling mid-scan
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let autoScrolling = false; // guards our own smooth-scrolls from tripping the above

function frameSetOf(g) {
  return new Set(g.frames.map((f) => f.filename));
}

function isInViewport(el) {
  const r = el.getBoundingClientRect();
  const h = window.innerHeight || document.documentElement.clientHeight;
  return r.bottom > 0 && r.top < h;
}

/// Follow the growing edge: bring the newest arrivals into view, unless the
/// user has taken over scrolling.
function autoScrollToEdge(container) {
  const view = document.getElementById("view-library");
  if (!view) return;
  autoScrolling = true;
  const last = container.lastElementChild;
  const target = last
    ? Math.min(view.scrollHeight, last.offsetTop + last.offsetHeight - view.clientHeight + 30)
    : view.scrollHeight;
  view.scrollTo({ top: Math.max(0, target), behavior: "smooth" });
  // Release the guard after the smooth scroll settles.
  clearTimeout(autoScrollToEdge._t);
  autoScrollToEdge._t = setTimeout(() => (autoScrolling = false), 600);
}

/// Highlight `source` (the stack about to be stacked), then fly it into `target`
/// and remove it. Over the concurrency cap, or off-screen, it collapses at once
/// without the hold — nobody is watching those, and a flood of merges must not
/// stall behind a queue of 2-second holds.
/// A stack that merged into another leaves the grid at once, and a COPY of its card does the leaving: it is put over the page where the card was,
/// highlights, flies its picture to the target and fades. No timer ever touches a node the grid owns: the real card's fate is decided by the
/// data alone (gone from the list: removed now; back inside the hold, an undo: a fresh card).
function collapseInto(source, target) {
  if (!source.parentNode || source.__away) return; // already gone from the grid
  const rect = source.getBoundingClientRect();
  const inView = isInViewport(source);
  const clone = source.cloneNode(true);
  clone.classList.add("collapsing-copy");
  clone.removeAttribute("data-key"); // it is not the stack's card, and nothing may look it up by key
  Object.assign(clone.style, { position: "fixed", left: `${rect.left}px`, top: `${rect.top}px`, width: `${rect.width}px`, margin: "0", pointerEvents: "none", zIndex: "var(--z-drag)" });
  document.body.appendChild(clone);
  if (source.parentNode.__lit) {
    // lit's card: it is taken out of the layout at once but stays where lit put it, so lit's record of the grid stays true. It goes for good
    // when the stack leaves the grid (the next render), and comes back as it was if the stack is still there (renderGridCards).
    source.__away = true;
    source.style.display = "none";
  } else {
    source.remove();
  }
  const stack = clone.querySelector(".stack");
  const finish = () => {
    const from = clone.getBoundingClientRect();
    const img = clone.querySelector(".sheet:last-child img");
    const to = target.getBoundingClientRect();
    if (to.width) flyGhost(from, to, img && !img.classList.contains("ph") ? img.src : "");
    clone.style.transition = "opacity .25s ease, transform .25s ease";
    clone.style.opacity = "0";
    clone.style.transform = "scale(.72)";
    setTimeout(() => clone.remove(), 260);
  };
  if (stack && inView && liveHighlights < MAX_LIVE_HIGHLIGHTS) {
    liveHighlights++;
    stack.classList.add("stacking");
    setTimeout(() => {
      liveHighlights--;
      stack.classList.remove("stacking");
      finish();
    }, STACK_HIGHLIGHT_MS);
  } else {
    finish();
  }
}

/// Update just an existing stack's counts in place — no thumbnail reload, no
/// pulse. Used when a stack grows during a scan: the frames joining came from
/// off-screen (the scan buffer), so there is nothing to animate flying in and a
/// full rebuild would only flash. Returns false when the DOM shape must change
/// (a singleton gaining its first count badge), so the caller rebuilds instead.
function updateStackCountInPlace(el, g) {
  const small = el.querySelector(".grouping-cap small");
  if (!small) return false;
  const badge = el.querySelector(".stack .count");
  if (g.count > 1 && (!badge || badge.dataset.single)) return false; // needs a count badge (a single's flag badge is not one)
  if (badge && !badge.dataset.single) badge.textContent = g.count;
  const nameEl = el.querySelector(".grouping-cap .grouping-name.unnamed");
  if (nameEl && !g.name) nameEl.textContent = `${g.count} image${g.count === 1 ? "" : "s"}`;
  const tr = timeRange(g.start, g.end);
  small.textContent = `${tr ? tr + " · " : ""}${g.count} photo${g.count === 1 ? "" : "s"}`;
  return true;
}

/// Apply one streaming snapshot to the live grid without reflowing it.
function applyPartialLive(next0) {
  const next = visibleStacks(next0, flagFilter);
  const container = document.querySelector("#library-body .groupings");
  if (!container) {
    // No grid yet (first partial): establish it with a normal render.
    renderCollection();
    return;
  }
  releaseGrid(container);
  const nodes = [...container.children].filter(
    (n) => n.classList && n.classList.contains("grouping")
  );
  const frameToNode = new Map();
  for (const n of nodes) if (n.__frames) for (const f of n.__frames) frameToNode.set(f, n);
  const placeBefore = new Map(nodes.map((n) => [n, n.getBoundingClientRect()])); // where each card is now, for the glide after the changes (#115)

  const used = new Set();
  const merges = []; // {source, target}
  const arrivals = []; // grouping objects with no existing home
  const touched = []; // grouping objects to (re)wire
  const homeOf = new Map(); // grouping object -> its node on screen (for placing arrivals)

  for (const g of next) {
    const fs = frameSetOf(g);
    // Best existing node by how many of g's frames it already holds.
    const overlap = new Map();
    for (const f of fs) {
      const n = frameToNode.get(f);
      if (n) overlap.set(n, (overlap.get(n) || 0) + 1);
    }
    let best = null;
    let bestC = 0;
    for (const [n, c] of overlap) if (!used.has(n) && c > bestC) ((best = n), (bestC = c));

    if (best) {
      used.add(best);
      homeOf.set(g, best);
      // Only touch the DOM if this stack actually changed since last tick.
      // Re-rendering an unchanged stack every partial reloads its thumbnails and
      // reads as a pulse — a stable stack flashed dozens of times over a long
      // scan. "Touch only what changed" (docs/async.md).
      const prevFs = best.__frames || new Set();
      const changed = fs.size !== prevFs.size || [...fs].some((f) => !prevFs.has(f));
      if (changed) {
        best.dataset.key = g.key;
        best.__frames = fs;
        // Frames joined from the scan (off-screen) — bump the count in place, no
        // pulse, no thumbnail reload. Only rebuild if the DOM shape must change.
        if (!updateStackCountInPlace(best, g)) {
          best.innerHTML = groupingInnerHtml(g);
          touched.push(g);
        }
        best.dataset.sig = stackSig(g);
      }
      // Other on-screen stacks that fed frames into g are being merged into it —
      // process these whether or not g's own node changed.
      for (const [n] of overlap) if (n !== best && !used.has(n)) ((used.add(n), merges.push({ source: n, target: best })));
    } else {
      arrivals.push(g);
    }
  }

  // A node that matched nothing was absorbed somewhere — find its new home.
  for (const n of nodes) {
    if (used.has(n)) continue;
    const host = next.find((g) => g.frames.some((f) => n.__frames && n.__frames.has(f.filename)));
    const target = host && container.querySelector(`.grouping[data-key="${CSS.escape(host.key)}"]`);
    if (target && target !== n) merges.push({ source: n, target });
    // else: this stack's frames aren't in the partial at all — during an
    // incomplete scan that means "not re-scanned yet" (e.g. the grid was
    // pre-filled from cache on re-entry), so keep the node; the final render
    // reconciles anything genuinely gone.
  }

  for (const m of merges) collapseInto(m.source, m.target);

  // An arrival goes where capture order puts it: before the first stack after it
  // in the snapshot (which is in time order) that is on screen. The scan
  // fingerprints several stretches of the shoot at once, so a new stack is often
  // earlier than ones already shown (audit LIB-10, #225); appending it would
  // list late stacks above early ones until the final render. Only the stacks
  // after it move, by one cell. Only an arrival after everything else is at the
  // growing edge, and only that one is followed.
  const position = new Map(next.map((g, i) => [g, i]));
  let atEdge = false;
  for (const g of arrivals) {
    const el = document.createElement("div");
    el.className = "grouping arriving";
    el.dataset.key = g.key;
    el.dataset.sig = stackSig(g);
    el.__frames = frameSetOf(g);
    el.innerHTML = groupingInnerHtml(g);
    let before = null;
    for (let j = position.get(g) + 1; j < next.length && !before; j++) {
      const n = homeOf.get(next[j]);
      if (n && n.parentNode === container) before = n;
    }
    if (before) {
      container.insertBefore(el, before);
    } else {
      container.appendChild(el);
      atEdge = true;
    }
    homeOf.set(g, el);
    touched.push(g);
    requestAnimationFrame(() => el.classList.remove("arriving"));
  }

  for (const g of touched) wireGrouping(g, homeOf.get(g));
  updateGroupingMergeBar();
  paintQualityBadges();
  paintGridFlags();
  applyFlagFilter();
  paintStacksCount(container);
  paintShownCount();

  glideCardsFrom(container, placeBefore);
  if (atEdge && !userScrolled) autoScrollToEdge(container);
}

/// #115: a stack that merged away leaves the layout at once (its copy flies off), and an arrival is put in its slot: every card after the change
/// would jump a cell. Each card that was on screen and is still in the grid slides from where it was to where it is now (FLIP: put it back with
/// no transition, then let the .grouping transition carry it). Only cards that were or are in view move; the rest are not worth a style.
function glideCardsFrom(container, before) {
  const h = window.innerHeight || document.documentElement.clientHeight;
  const inView = (r) => r.bottom > -40 && r.top < h + 40;
  const moving = [];
  for (const n of container.querySelectorAll(":scope > .grouping")) {
    const old = before.get(n);
    if (!old || n.__away || n.style.display === "none" || n.classList.contains("arriving")) continue; // new, or leaving
    const r = n.getBoundingClientRect();
    const dx = old.left - r.left;
    const dy = old.top - r.top;
    if (Math.abs(dx) < 1 && Math.abs(dy) < 1) continue;
    if (!inView(old) && !inView(r)) continue;
    n.style.transition = "none";
    n.style.transform = `translate(${dx}px, ${dy}px)`;
    moving.push(n);
  }
  if (!moving.length) return;
  requestAnimationFrame(() => {
    for (const n of moving) {
      n.style.transition = "";
      n.style.transform = "";
    }
  });
}

// The user taking over scrolling mid-scan stops the auto-follow; a fresh
// collection re-enables it (reset in enterCollection).
(function wireLibraryScroll() {
  const view = document.getElementById("view-library");
  if (view) {
    view.addEventListener(
      "scroll",
      () => {
        if (!autoScrolling && scanActive) userScrolled = true;
      },
      { passive: true }
    );
  }
})();

/// A DOMRect is "visible" if it overlaps the given viewport rect, with a
/// little slack — used to skip FLIP animation on drawer figures that were
/// (and remain) off-screen: with hundreds of frames in a stack, only what's
/// actually on screen should visibly move.
function rectIsVisible(r, viewport) {
  return r.bottom > viewport.top - 40 && r.top < viewport.bottom + 40;
}

/// The stack (two frames or more) that holds most of `names`, or null.
function stackHolding(names) {
  const set = new Set(names);
  let best = null;
  let bestN = 0;
  for (const x of groupings) {
    if (x.frames.length < 2) continue;
    const n = x.frames.filter((f) => set.has(f.filename)).length;
    if (n > bestN) ((best = x), (bestN = n));
  }
  return best;
}

/// The stacks were changed from outside (an undo or redo, Claude): bring the open
/// drawer in step with the stack that now holds its frames, found by membership
/// since the key can change; close it when no stack does. A drawer whose stack came
/// out the same is left alone, so a change elsewhere does not clear the user's
/// selection in it (#584).
function refreshOpenDrawer() {
  if (shortlistViewOpen()) return syncShortlistDrawer(); // the Shortlist view is derived: it follows the photos, not a stack's membership (#839)
  // What is on the drawer's screen, against the live stack: the open stack is read from the store, which has already taken the change, so the
  // comparison is with the figures the drawer is showing.
  const loupe = document.querySelector(".stack-loupe");
  const drawn = loupe ? [...loupe.querySelectorAll(".frame-grid figure[data-file]")].map((f) => f.dataset.file) : [];
  const live = openLoupeG;
  const g = live && live.frames.length >= 2 ? live : null; // (a stack whose key changed is already the open one: reconcile moved the view to the stack holding its photos)
  if (!g) {
    closeLoupe();
    renderCollectionLive();
    return;
  }
  const want = drawerFrames(g.frames).map((f) => f.filename);
  const same = want.length === drawn.length && want.every((f) => drawn.includes(f));
  if (same) {
    openGrouping = g.key;
    renderCollection(true);
  } else {
    refreshLoupeAfterMove(g.frames.map((f) => f.filename), [], null);
  }
}

/// After dragging frame(s) out of the OPEN drawer onto a different stack:
/// keep the drawer open showing what's left of its stack (full close+reopen
/// would be jarring for a same-drawer edit), with the moved frame(s) flying
/// out to their new stack and the remaining on-screen frames sliding to fill
/// the gap. `remainingFilenames` are the source stack's OTHER frames (from
/// before the move) — the post-move grouping is found by content (does any
/// new grouping contain one of them), not by the source's old key, because a
/// plain auto-drafted stack can get a brand new key on reclustering; a moved
/// frame simply changing which key represents "the rest of this stack" isn't
/// the same as the stack no longer existing. Falls back to a normal close
/// only if no grouping now holds any of those frames, or none remain.
function refreshLoupeAfterMove(remainingFilenames, movedRects, targetRect) {
  const loupe = document.querySelector(".stack-loupe");
  const g = remainingFilenames.length
    ? groupings.find((x) => x.frames.some((f) => remainingFilenames.includes(f.filename)))
    : null;
  if (!loupe || !g) {
    closeLoupe();
    renderCollectionLive();
  } else {
    const scroll = loupe.querySelector(".loupe-scroll");
    const viewport = scroll.getBoundingClientRect();
    const before = new Map();
    loupe.querySelectorAll(".frame-grid figure[data-file]").forEach((fig) => {
      before.set(fig.dataset.file, fig.getBoundingClientRect());
    });
    const scrollTop = scroll.scrollTop;

    openGrouping = g.key; // the open stack is now this one (openLoupeG follows the key; #316)
    if (!openLoupeG) SL.dispatch({ type: "fact/stack.put", stack: g });
    settleDrawerOrder();
    const gd = displayedStack();
    frameSelection = new Set();
    frameAnchor = null;
    if (focusFile && !g.frames.some((f) => f.filename === focusFile)) {
      // the cursor's photo is not in this stack: at level 3 preview-view stays open on the stack's first photo, otherwise there is no cursor
      focusFile = previewViewIsOpen() && gd.frames.length ? gd.frames[0].filename : null;
    }

    const newPanel = drawerRender(loupe, gd);
    loupe.querySelector(".loupe-scroll").scrollTop = scrollTop;
    loupe.querySelector(".loupe-sub").textContent = loupeSubText(g);
    // the drawer is the stack that now holds these frames (a merge in the stack column can make it another stack)
    const title = g.name || timeRange(g.start, g.end);
    const titleEl = loupe.querySelector(".loupe-title");
    if (titleEl) titleEl.textContent = title;
    setWindowTitle(openCollection.name, title);
    wireFrameFigures(gd, newPanel);
    probeDrawerAspects(newPanel);
    layoutDrawer();
    paintQualityBadges();
    paintTrophy(newPanel);
    previewViewFollow(); // an open preview-view shows the photo the cursor is on

    newPanel.querySelectorAll("figure[data-file]").forEach((fig) => {
      const old = before.get(fig.dataset.file);
      if (!old) return; // scrolled in to fill the gap — no "from" position to FLIP from
      const r = fig.getBoundingClientRect();
      if (!rectIsVisible(old, viewport) && !rectIsVisible(r, viewport)) return; // never on screen
      const dx = old.left - r.left;
      const dy = old.top - r.top;
      if (Math.abs(dx) < 1 && Math.abs(dy) < 1) return;
      fig.style.transition = "none";
      fig.style.transform = `translate(${dx}px, ${dy}px)`;
      requestAnimationFrame(() => {
        fig.style.transition = "transform .32s cubic-bezier(.2,.75,.25,1)";
        fig.style.transform = "";
        fig.addEventListener("transitionend", () => (fig.style.transition = ""), { once: true });
      });
    });

    renderCollectionLive(true); // background grid updates too (target stack grew), drawer stays open
  }

  for (const rect of movedRects) flyGhost(rect, targetRect, rect.src);
}

/// The settled grid's cards (view-state step VS5): lit draws `shown`, the stacks in their order, with `repeat` keyed by stack key. A card is
/// one element for as long as its stack is in the grid: a flag, a rename or a re-ranked cover changes the bindings that depend on it and
/// nothing else, so its handlers, its decoded pictures and its place in a running animation stay. No code writes into a card's lit parts.
/// While a scan runs (or if lit did not load) the streaming code owns the cards: the grid is let go of and drawn as markup, as before.
// loose: wired-once marker: which DOM nodes already have their handlers
const wiredCards = new WeakSet();

/// Let go of a grid lit drew: the streaming code (a landing, a partial) is about to change its cards by hand. lit's record of the grid and its
/// comment markers go; the cards stay as they are, and the next settled render draws the grid again.
function releaseGrid(grid) {
  if (!grid || !grid.__lit) return;
  delete grid._$litPart$;
  grid.__lit = false;
  grid.__tpl = null;
  for (const n of [...grid.childNodes]) if (n.nodeType === 8) n.remove();
}

/// A card's template, remembered while its inputs are the same objects (view-state step VS6): the stack itself, the photos' entries for its frames
/// (flags, hand scores, brackets, files that cannot be decoded, failed verifies: each a field of data.photos[path], so an entry's identity changes when
/// any of them does), the quality scores, the opened brackets, the flag filter and the thumbnail versions. An unchanged stack costs those
/// comparisons and nothing more; lit then sees the very same template object and skips it.
// loose: a cache of backend answers, rebuilt when asked: not view or data
const cardMemo = new Map();
function memoCardT(g) {
  const st = SL.getState();
  const photos = st.data.photos;
  const q = st.data.quality;
  const ex = st.view.library.expandedBrackets;
  const epoch = thumbVersionsEpoch;
  const oe = orientEpoch(); // the crops read for the orientation icons (#875)
  const frames = g.frames || [];
  const m = cardMemo.get(g.key);
  if (m && m.g === g && m.q === q && m.ex === ex && m.filter === flagFilter && m.epoch === epoch && m.oe === oe && m.entries.length === frames.length) {
    let same = true;
    for (let i = 0; i < frames.length; i++) if (photos[SLState.keyOf(frames[i].path)] !== m.entries[i]) { same = false; break; }
    if (same) return m.tpl;
  }
  const tpl = groupingCardT(g);
  cardMemo.set(g.key, { g, q, ex, filter: flagFilter, epoch, oe, entries: frames.map((f) => photos[SLState.keyOf(f.path)]), tpl });
  return tpl;
}

function renderGridCards(grid, shown, only = null) {
  const lit = window.lit;
  if (scanActive || !lit) {
    releaseGrid(grid);
    grid.innerHTML = shown.map(groupingCardHtml).join("");
    shown.forEach(wireGrouping);
    return;
  }
  if (!grid.__lit) {
    delete grid._$litPart$;
    grid.__tpl = null;
    grid.replaceChildren(); // cards the streaming code made are not lit's
    grid.__lit = true;
  }
  // `only`: the keys whose stacks may have changed (a flag press). The other cards are given the template they were last given, the same
  // object, which lit sees is the value it already drew: building 156 templates to find out that 155 are the same was most of a key press.
  const made = new Map();
  const was = grid.__tpl || new Map();
  const card = (g) => {
    const t = only && !only.has(g.key) && was.has(g.key) ? was.get(g.key) : memoCardT(g);
    made.set(g.key, t);
    return t;
  };
  lit.render(lit.html`${lit.repeat(shown, (g) => g.key, card)}`, grid);
  if (cardMemo.size > shown.length + 64) {
    const keep = new Set(shown.map((g) => g.key));
    for (const k of [...cardMemo.keys()]) if (!keep.has(k)) cardMemo.delete(k);
  }
  grid.__tpl = made;
  const byKey = new Map(shown.map((x) => [x.key, x]));
  for (const n of grid.children) {
    if (wiredCards.has(n)) continue;
    wiredCards.add(n);
    const g = byKey.get(n.dataset.key);
    if (g) wireGrouping(g, n);
  }
  for (const n of grid.children) {
    n.classList.toggle("selected", selectedGroupings.has(n.dataset.key));
    n.parentElement.closest("#library-body")?.classList.toggle("multi", selectedGroupings.size >= 2);
    if (n.__away) {
      n.__away = false; // a stack that was taken out for a merge and is still here (the merge was undone)
      n.style.display = "";
    }
  }
  tagGroupingFrames();
}

/// The grid drawn, timed for the event log (#818): how long the page took to draw it, and (the first time after a click) how long after the
/// click the stacks were on screen.
function renderCollection(keepLoupe = false) {
  const t0 = performance.now();
  renderCollectionNow(keepLoupe);
  if (!openCollection) return;
  EvLog.event("draw.grid", { ms: performance.now() - t0, path: openCollection.path, n: groupings.length });
  if (groupings.length) EvLog.sinceOnce("stacks.shown", { path: openCollection.path, n: groupings.length });
}

function renderCollectionNow(keepLoupe = false) {
  if (!openCollection) return; // the user left the collection while a rename or a request was pending: nothing to draw
  // A render in the background (a partial, a ranking) must not take the title from the screen
  // the user is on.
  if (openCollection && onScreen("library")) setWindowTitle(openCollection.name);
  // Every frame the backend sends carries its mtime as `epoch`; bank those so
  // thumbSrc can version its URLs (#99) without threading a version through a
  // dozen call sites that only have a path.
  noteThumbVersions(groupings.flatMap((g) => g.frames || []));
  const c = openCollection;
  // A re-render (merge, stack, regroup) tears down any open stack loupe —
  // unless the caller is specifically preserving it (see refreshLoupeAfterMove:
  // a frame dragged out of the open drawer onto another stack shouldn't close
  // the drawer it was dragged out of).
  if (!keepLoupe) removeLoupe();
  const openMenu = SL.getState().view.library.menu; // the header menu that was open: the store knows, the page is not asked
  const shown = visibleStacks(groupings, flagFilter);
  const head = `
    <div class="collection-head">
      <h2>${esc(c.name)}</h2>
      <div class="event-meta">
        <span>${c.start ? esc(dateAndRange(c.start, c.end)) : ""}</span>
        <span>${importingColls.has(c.path) ? `<span id="import-status">${esc(importStatusText(importingColls.get(c.path)))}</span>` : shownCountText()}</span>
        <span>${plural(shown.length, "stack")}</span>
        <span>${fmtBytes(c.total_bytes)}</span>
        ${c.offline ? `<span class="offline-word" title="Its drive is not there. Everything the catalog holds is shown; it comes back when the drive does.">Offline</span>` : ""}
      </div>
      ${scanActive ? `
      <div class="scan-strip">
        <span>Still grouping — <b id="scan-strip-num">…</b> / ${c.count}</span>
        <div class="scan-track"><div class="scan-fill" id="scan-strip-fill"></div></div>
      </div>` : ""}
      <!-- STYLE.md "Screen layout" (#673): actions | secondary and tertiary actions; the secondary group ends at the
           header's right edge. -->
      <div class="actions actions-split">
        <div class="actions-main">
          ${headerMenuHtml("filter", "Filter", "filter", filterCardHtml(FILTER_LETTERS[flagFilter] || flagFilter, flagCounts()), "frame-only")}
          ${headerMenuHtml("sort", "Sort", "sort", sortCardHtml("collection", sortKeys.collection), "frame-only")}
          ${headerMenuHtml("view-collection", "View", "view", collectionViewCardHtml({ view: "stacks", shortlisted: shortlistCount() }), "frame-only")}
          ${headerMenuHtml("stack", "Stack", "stack", stackCardHtml({
            distance: stackingParams.max_distance,
            word: similarityWord(stackingParams.max_distance),
            total: groupings.length,
            drafts: groupings.filter((g) => !g.is_stack).length,
            kept: groupings.filter((g) => g.is_stack).length,
          }), "frame-only")}
        </div>
        <div class="actions-more">
          ${headerMenuHtml("utilities", "Utilities", "utilities", utilitiesCardHtml())}
        </div>
      </div>
    </div>`;

  const childSection = childCollectionsHtml();

  // A folder with no photos of its own (the count is the scan's input, so this is no flash before
  // grouping): say so, and the head's frame-only controls go away.
  const noPhotos = c.count === 0 && !scanActive;
  const emptyNote = noPhotos
    ? `<div class="empty">${esc(childSection ? EMPTY_COLLECTION_TEXT.onlySubCollections : EMPTY_COLLECTION_TEXT.noPhotos)}</div>`
    : "";

  // The header, the sub-collections and the note are drawn fresh; the grid of cards is kept and patched by stack key (below), so a card
  // whose markup has not changed stays the same element: its handlers, its decoded pictures, its place in a running animation.
  const lb = $("library-body");
  let grid = lb.querySelector(":scope > .groupings");
  if (grid && grid.dataset.coll !== c.path) grid = null; // another collection's cards are not this one's, whatever their keys
  for (const n of [...lb.children]) if (n !== grid) n.remove();
  lb.insertAdjacentHTML("afterbegin", head + childSection + emptyNote);
  if (!grid) {
    grid = document.createElement("div");
    grid.className = "groupings";
    grid.dataset.coll = c.path;
  }
  if (grid.parentNode !== lb) lb.appendChild(grid);
  renderGridCards(grid, shown);
  lb.querySelector(".collection-head").classList.toggle("no-frames", noPhotos);
  wireChildCollections();
  $("reset-groupings").onclick = async () => {
    // A request: the reset receiver records every kept stack first, so Ctrl+Z
    // brings them all back. Counted as in flight so its own stack.changed fact
    // doesn't trigger a second reload.
    stackRequestsInFlight++;
    try {
      const r = await Bus.request("stack.reset", { path: c.path, params: stackingParams, actor: "user" });
      slog("reset to drafts — Ctrl+Z brings the kept stacks back");
      if (!openCollection || !samePath(openCollection.path, c.path)) {
        groupingsCache.set(c.path, r.groupings); // the user opened another collection meanwhile (#303)
        return;
      }
      groupings = r.groupings;
    } catch (e) {
      slog(`reset failed: ${e}`, "error");
      return;
    } finally {
      stackRequestsInFlight--;
    }
    selectedGroupings.clear();
    renderCollection();
  };
  const sim = $("similarity");
  sim.oninput = () => {
    $("similarity-label").textContent = similarityWord(Number(sim.value));
  };
  sim.onchange = async () => {
    // A request, like Reset to drafts: only the draft photos are grouped again with the new value, every kept stack stays as it was,
    // and one Ctrl+Z brings the old drafts back (#304). The reply is the full list of stacks.
    const sent = { ...stackingParams, max_distance: Number(sim.value) };
    stackRequestsInFlight++;
    try {
      const r = await Bus.request("stack.reset", { path: c.path, params: sent, keep_kept: true, actor: "user" });
      stackingParams = sent;
      if (!openCollection || !samePath(openCollection.path, c.path)) {
        groupingsCache.set(c.path, r.groupings); // the user opened another collection meanwhile (#303)
        return;
      }
      SL.dispatch({ type: "fact/stacks.loaded", collection: c.path, stacks: r.groupings });
    } catch (e) {
      slog(`similarity change failed: ${e}`, "error");
      paintSimilarity(); // the slider goes back to the value in use
      return;
    } finally {
      stackRequestsInFlight--;
    }
    selectedGroupings.clear();
    renderCollection();
  };
  $("reveal-collection").onclick = () => invoke("ingest_reveal", { path: c.path });
  // The header's cards (#593): the flag filter (#82), the sort and the rest.
  wireHeaderMenus($("library-body"));
  loadPrivacyRows(c); // the Archived / Sensitive / Locked boxes of the Utilities card (#707)
  $("card-filter").onchange = () => {
    const letters = [...$("card-filter").querySelectorAll("input:checked")].map((i) => i.dataset.flag).join("");
    setFlagFilter(filterForLetters(letters));
  };
  $("card-sort").onchange = (e) => e.target.dataset.sort && setSortKey("collection", e.target.dataset.sort);
  if (openMenu) {
    const card = $(`card-${openMenu}`);
    if (card) {
      card.hidden = false;
      $(`menu-${openMenu}`).setAttribute("aria-expanded", "true");
    }
  }
  mountCompactHeader(c);
  updateGroupingMergeBar();
  // Re-apply badges to any expanded grid after a re-render.
  paintQualityBadges();
  paintGridFlags();
  applyFlagFilter();
  observeVisibleStacks();
  tryRememberedView(); // a collection left in the Shortlist view opens in it once its stacks and shortlist are here (#839)
}

// Selection lives within the currently open grouping's frame grid.
// `frameSelection` (a Set of file names) and `frameAnchor` (the last plain click's name, for shift-range) are view.library.selection.photos and
// .anchor in the store, as paths (ui/state/page.js).
// `gridAnchor` is an accessor over view.library.selection.stackAnchor (ui/state/page.js): the key of the stack card last clicked plainly (or with Ctrl) in the collection grid, for shift-range (#717)

/// The keys from `anchor` to `key` inclusive, in the order of `keys` (the cards as displayed), either way round; null
/// when either is not among them, so a shift-click with no usable anchor acts as a plain click (#717).
function gridRangeKeys(keys, anchor, key) {
  const a = keys.indexOf(anchor);
  const b = keys.indexOf(key);
  if (a < 0 || b < 0) return null;
  const [lo, hi] = a < b ? [a, b] : [b, a];
  return keys.slice(lo, hi + 1);
}

/// What a click on a grid card does to the selection, by the drawer's rules (#717): a plain click selects just it and sets the
/// anchor; Ctrl toggles it and moves the anchor; Shift adds every card from the anchor to it, in the order the grid shows
/// them (the flag filter and the sort count), and leaves the anchor; Shift with no anchor is a plain click. Returns true
/// for a plain click (the caller then also switches an open drawer to it).
function gridClickSelect(key, e) {
  const shown = visibleStacks(groupings, flagFilter).map((x) => x.key);
  const range = e && e.shiftKey && !(e.ctrlKey || e.metaKey) && gridAnchor ? gridRangeKeys(shown, gridAnchor, key) : null;
  if (range) {
    for (const k of range) selectedGroupings.add(k);
    return false;
  }
  if (e && (e.ctrlKey || e.metaKey)) {
    if (selectedGroupings.has(key)) selectedGroupings.delete(key);
    else selectedGroupings.add(key);
    gridAnchor = key;
    return false;
  }
  selectedGroupings.clear();
  selectedGroupings.add(key);
  gridAnchor = key;
  return true;
}

// Sharpness scores for the open collection: filename -> 0(useless)..4(sharp).
const qualityScores = SL.qualityProxy; // data.quality in the store; this is the old object as a view over it
// Collections whose sharpness pass is in flight. Per collection, not one global
// flag: with a single flag, opening collection B while A's pass ran started
// nothing for B (#165).
// loose: a queue or set of work in flight: bookkeeping, not state
const qualityRunning = new Set();
// Collections whose pass was asked for once more because scores were missing.
// loose: a queue or set of work in flight: bookkeeping, not state
const qualityRerun = new Set();

/// Kick off (or reuse) the sharpness pass for the open collection. The backend
/// queues it and answers at once (#45 Phase B); the scores come back as
/// `quality/ranked` messages, a stack's frames at a time (`qualityPartial`), and a
/// last one saying the pass is done (`qualityDone`). The first pass on a big
/// collection decodes every preview, so it can take a bit; scores cache after that.
async function ensureQuality(path) {
  if (qualityRunning.has(path)) return;
  qualityRunning.add(path);
  try {
    await invoke("library_quality", { path });
  } catch (e) {
    // Nothing on screen waits for this pass (it runs by itself since #535): a failure is for the log, and a later open asks again.
    qualityRunning.delete(path);
    slog(`sharpness pass failed for ${path}: ${e}`, "error");
    console.error(e);
  }
}

/// The last `quality/ranked` message of a pass: it is over, so the button says so
/// and everything on screen is repainted from the scores in hand.
function qualityDone(path) {
  qualityRunning.delete(path);
  // Scores that arrived while this collection was not open were not kept (and
  // opening a collection empties them): one more pass is quick, since the
  // frames are measured, and sends every stack again. Once, so a frame the pass
  // cannot score doesn't make it loop.
  if (openCollection && openCollection.path === path) {
    const have = groupings.reduce((n, g) => n + g.frames.filter((f) => qualityScores[f.filename]).length, 0);
    const all = groupings.reduce((n, g) => n + g.frames.length, 0);
    if (have < all && !qualityRerun.has(path)) {
      qualityRerun.add(path);
      ensureQuality(path);
      return;
    }
    qualityRerun.delete(path);
  }
  refreshRanking(path);
}

/// A stack's (or a lone frame's) scores arrived mid-pass: merge them and repaint
/// only the stacks they belong to, and the drawer if it is one of them.
function qualityPartial(path, frames) {
  // Stale guard: scores for a collection the user has left are not painted onto
  // the one now open. The pass still runs and caches its results.
  if (!openCollection || openCollection.path !== path) return;
  SL.dispatch({ type: "fact/quality.loaded", scores: frames, replace: false });
  updateCoversFor(frames);
  if (openLoupeG && openLoupeG.frames.some((f) => frames[f.filename])) reorderOpenDrawer();
  paintQualityBadges();
  paintTrophy();
}

function paintQualityBadges() {
  document.querySelectorAll(".frame-grid figure").forEach((fig) => {
    const q = qualityOf({ filename: fig.dataset.file, path: fig.dataset.path });
    // score is a decimal 0.0–4.0; 0 is a real (worst) value, so guard on
    // presence, not truthiness. Round to a whole point for the discrete badge.
    const hasScore = q && typeof q.score === "number";
    const s = hasScore ? q.score : undefined;
    const r = hasScore ? Math.round(s) : undefined;
    const hand = !!(q && q.hand != null);
    let badge = fig.querySelector(".q-badge");
    // Badge only the three worst bands (rounds to 0,1,2); 3–4 pass unmarked. A hand score always shows, with a pencil,
    // so the user can see it took (#710).
    if (hasScore && (r <= 2 || hand)) {
      if (!badge) {
        badge = document.createElement("span");
        badge.className = "q-badge";
        fig.appendChild(badge);
      }
      badge.dataset.q = r <= 2 ? r : "ok";
      badge.classList.toggle("hand", hand);
      if (hand) {
        badge.textContent = scoreText(s);
        badge.title = `Your score ${scoreText(s)} (measured ${q.measured ? scoreText(q.measured.score) : "none"})`;
      } else {
        badge.textContent = r === 0 ? "⚠" : r;
        const reasons = (q.issues || []).map((i) => i.detail).join("; ");
        const shown = Number.isInteger(s) ? s : s.toFixed(1);
        badge.title = `Quality ${shown}/4${reasons ? " — " + reasons : ""}`;
      }
    } else if (badge) {
      badge.remove();
    }
  });
  paintSoftCount();
  if (typeof paintInfoQuality === "function") paintInfoQuality(); // the Info card's Quality row follows the scores
}

/// How many of the open collection's frames score 0-2 of 4: the same cut as the drawer's badges (a score rounds to 0, 1 or 2), so the
/// collection and the stacks agree on what "soft" is (#807).
function softCount() {
  let n = 0;
  for (const g of groupings) {
    for (const f of g.frames || []) {
      const q = qualityOf(f);
      if (q && typeof q.score === "number" && Math.round(q.score) <= 2) n++;
    }
  }
  return n;
}

/// The collection's meta line says "N soft" when any frame is, and nothing when none is. Measuring is automatic, so this is the whole
/// result of the sharpness pass at collection level: the badges, the trophy and the covers live in the stacks (#807).
function paintSoftCount() {
  const meta = document.querySelector("#library-body .collection-head .event-meta");
  if (!meta) return;
  const n = openCollection ? softCount() : 0;
  let el = meta.querySelector("#soft-count");
  if (!n) {
    if (el) el.remove();
    return;
  }
  if (!el) {
    el = document.createElement("span");
    el.id = "soft-count";
    meta.append(el);
  }
  el.textContent = `${n} soft`;
}

// Best-of-stack ranking (docs/design/best-of-stack.md). Order a stack's frames
// best-first by rank_score, keeping capture order as the stable tiebreak and for
// any unscored frames; returns { frames, winner, cover }. No scores yet -> unchanged.
//
// ONE rule for who wins (#710; crates/library/src/winner.rs is the same rule for the Rust side): the winner, which gets the
// trophy, is the highest-ranked frame that was measured and is not rejected. When every measured frame is rejected there
// is no winner, but the stack still has a cover, its highest-ranked frame, rejects included: a stack card never shows
// nothing. A hand score (scores.js) stands in for the measured one.
/// A frame that could not be measured (#373): it ranks last and never wins the trophy or the cover.
function isUnmeasured(q) {
  return !!q && Array.isArray(q.issues) && q.issues.some((i) => i.kind === "unmeasured");
}

function rankFrames(frames) {
  const rankOf = (f) => {
    const q = qualityOf(f);
    return q && typeof q.rank_score === "number" && !isUnmeasured(q) ? q.rank_score : null;
  };
  if (!frames.some((f) => rankOf(f) != null)) return { frames, winner: null, cover: null };
  const ordered = frames
    .map((f, i) => ({ f, i, r: rankOf(f) }))
    .sort((a, b) => {
      const ar = a.r == null ? -1 : a.r;
      const br = b.r == null ? -1 : b.r;
      return br - ar || a.i - b.i; // stable: capture order breaks ties / trails unscored
    })
    .map((x) => x.f);
  const measured = ordered.filter((f) => rankOf(f) != null);
  const winner = measured.find((f) => !f.path || flagOf(f.path) !== -1) || null;
  // The cover is the winner or the best reject, but never a DNG while the stack has another kind of frame (#792; winner.rs).
  const hasOther = frames.some((f) => !isDngPath(f.filename || f.path));
  const pool = hasOther ? measured.filter((f) => !isDngPath(f.filename || f.path)) : measured;
  const cover = (hasOther ? pool.find((f) => !f.path || flagOf(f.path) !== -1) || pool[0] : winner || measured[0]) || null;
  return { frames: ordered, winner: winner ? winner.filename : null, cover: cover ? cover.filename : null };
}

// How the collection's stacks and the open stack's frames are ordered (ui/sort.js): a screen
// opens on its default (the collection by shoot time, a stack picks first) and the Sort card
// changes it for as long as that screen stays. Display only: dragging a stack is what saves
// an order, and switches the collection to "hand".
const sortKeys = SL.sortProxy; // view.library.sort in the store
Object.assign(sortKeys, SORT_DEFAULTS);
/// Sort the collection ("collection") or the open stack ("stack") by `key`.
function setSortKey(which, key) {
  if (sortKeys[which] === key) return;
  sortKeys[which] = key;
  slog(`sort ${which}: ${key}`);
  if (which === "stack") {
    reorderOpenDrawer();
  } else {
    renderCollectionLive(stackOpen());
    if (shortlistViewOpen()) reorderOpenDrawer(); // the Shortlist view is sorted by the collection's Sort (#839)
  }
}
// loose: a memo of the open stack as the drawer shows it, so reading it costs nothing until the stack or the order shown changes
let displayedMemo = { g: null, order: null, gd: null };
/// The open stack as the drawer shows it: the LIVE stack's frames in the order the drawer was last sorted into (view.library.drawerOrder), or null when
/// no stack is open. The frames are live (a frame that left the stack is gone from it); the ORDER changes only when the drawer is built or sorted again
/// (settleDrawerOrder), so a flag does not move a photo under the user's hand.
function displayedStack() {
  const g = openLoupeG;
  if (!g) return null;
  const order = SL.getState().view.library.drawerOrder;
  const m = displayedMemo;
  if (m.gd && m.g === g && m.order === order) return m.gd;
  const byName = new Map(g.frames.map((f) => [f.filename, f]));
  const gd = Object.assign({}, g, { frames: order.map((n) => byName.get(n)).filter(Boolean) });
  displayedMemo = { g, order, gd };
  return gd;
}
/// Sort the open stack's frames afresh (the sort, the flag filter, tucked brackets, the ranks) and keep that as the order the drawer shows. Called where the
/// drawer is built, sorted again or rebuilt; the drawer is drawn from displayedStack() after it.
function settleDrawerOrder() {
  const g = openLoupeG;
  SL.dispatch({ type: "library.drawerOrder.set", names: g ? drawerFrames(g.frames).map((f) => f.filename) : [] });
}
function drawerFrames(frames) {
  frames = frames.filter((f) => !isIgnored(f) && framePasses(f.path));
  // The Shortlist view's frames come in the collection's Sort order already (the derived stack is sorted by it), and every shortlisted photo shows: no stack
  // sort, no bracket tucked behind its base (#839)
  if (shortlistViewOpen()) return frames;
  const ordered = sortFrames(frames, sortKeys.stack, flagOf, rankFrames);
  // Tuck a bracket's other RAWS behind its base, unless the user opened it. A bracket's result (the merged DNG, the camera's JPEG) is what the
  // bracket is for, and never tucked (#841: it vanished behind the badge after a restart, "merge is gone").
  // A bracket whose base is not in this stack (it was split) stays as it is.
  const bases = new Set();
  for (const f of frames) {
    const b = bracketOf(f);
    if (b && b.role === "base") bases.add(b.id);
  }
  return ordered.filter((f) => {
    const b = bracketOf(f);
    return !b || b.role === "base" || b.role === "result" || !bases.has(b.id) || expandedBrackets.has(b.id);
  });
}
/// Every frame of the open stack that is part of the same bracket as one of
/// `files` (filenames), so a flag on a bracket's picture lands on all of it.
function withBracketMates(files) {
  const all = openLoupeG ? openLoupeG.frames : loupeFrames;
  const ids = new Set();
  for (const f of all) {
    const b = bracketOf(f);
    if (b && files.includes(f.filename)) ids.add(b.id);
  }
  const out = new Set(files);
  for (const f of all) {
    const b = bracketOf(f);
    if (b && ids.has(b.id)) out.add(f.filename);
  }
  return [...out];
}

// Crown the best-of-stack frame: the highest rank_score among the frames shown
// gets a trophy. Painted next to the quality badges (same trigger points). Scope
// to a panel when given, else the whole document.
function paintTrophy(panel) {
  if (drawerOwnsFigures(panel)) {
    drawerRefresh(panel); // the trophy is part of each figure's template
    if (typeof previewViewPaintFlag === "function") previewViewPaintFlag();
    return;
  }
  const scope = panel || document;
  const figs = [...scope.querySelectorAll(".frame-grid figure")];
  // The same rule as the stack card's cover (#710): the best frame that is not rejected.
  const frames = figs.map((fig) => ({ filename: fig.dataset.file, path: fig.dataset.path }));
  const { winner } = rankFrames(frames);
  const bestFile = winner;
  const wq = winner ? qualityOf(frames.find((f) => f.filename === winner)) : null;
  const best = wq && typeof wq.rank_score === "number" ? wq.rank_score : -1;
  const bestHand = !!(wq && wq.hand != null);
  figs.forEach((fig) => {
    const win = bestFile != null && fig.dataset.file === bestFile;
    fig.classList.toggle("trophy", win);
    let t = fig.querySelector(".trophy-badge");
    if (win) {
      if (!t) {
        t = document.createElement("span");
        t.className = "trophy-badge";
        t.textContent = "🏆";
        // the trophy is the first icon at the right end of the line under the photo (#719)
        const mark = fig.querySelector(".tl-mark");
        if (mark) mark.insertBefore(t, mark.firstChild);
        else fig.appendChild(t);
      }
      t.title = bestHand ? `Best of this stack (your score ${scoreText(best)}/4)` : `Best of this stack (rank ${best.toFixed(2)}/4)`;
    } else if (t) {
      t.remove();
    }
  });
  // preview-view shows one photo: its trophy and border follow the winner too (#719)
  if (typeof previewViewPaintFlag === "function") previewViewPaintFlag();
}

// The grid of frames shown inside an open stack loupe. Chrome (title, back,
// flag legend, selection count) lives on the loupe header, so this is just the
// scrollable grid. Each figure carries a flag badge slot painted by paintFlags.
/// A bracket's frames that this stack holds, for the badge.
function bracketMates(b) {
  const all = openLoupeG ? openLoupeG.frames : [];
  return all.filter((x) => (bracketOf(x) || {}).id === b.id);
}
function bracketAttrs(f) {
  const b = bracketOf(f);
  if (!b) return "";
  return ` data-bracket="${esc(b.id)}"`;
}
/// What a bracket's base frame says about it (both the string badge and the template draw from this), or null for any other frame.
function bracketBadgeInfo(f) {
  const b = bracketOf(f);
  if (!b || b.role !== "base") return null;
  const mates = bracketMates(b);
  if (mates.length < 2) return null;
  const raws = mates.filter((x) => bracketOf(x).role !== "result").length;
  const extra = mates.length - raws;
  // "Merge HDR..." beside the badge (ui/hdr.js): only when two or more of the bracket's frames are
  // raws that can be merged.
  const mergeable = mates.filter((x) => ["base", "wing"].includes(bracketOf(x).role)).length >= 2;
  return { id: b.id, raws, extra, open: expandedBrackets.has(b.id), mergeable };
}
function bracketBadge(f) {
  const info = bracketBadgeInfo(f);
  if (!info) return "";
  const { id, raws, extra, open, mergeable } = info;
  const merge = mergeable
    ? `<button class="bracket-badge merge-open" data-merge-open="${esc(id)}" title="${esc(HDR_WORDS.openTitle)}">${esc(HDR_WORDS.open)}</button>`
    : "";
  return `<button class="bracket-badge${open ? " open" : ""}" data-bracket-toggle="${esc(id)}"
            title="HDR bracket: ${raws} raws${extra ? ` + ${extra} finished` : ""}. Click to ${open ? "tuck away" : "show"} the other frames.">HDR ${raws}${extra ? `+${extra}` : ""}</button>${merge}`;
}

/// The labels on a frame's tile, side by side: DNG (for any .dng) and, when the
/// frame is the base of a bracket, the HDR badge beside it. Empty when neither.
function badgeRow(f) {
  const dng = isDngPath(f.filename || f.path) ? `<span class="dng-badge" title="Adobe DNG file">DNG</span>` : "";
  const hdr = bracketBadge(f);
  return dng || hdr ? `<span class="badge-row">${dng}${hdr}</span>` : "";
}

/// The number over a photo (the palette's /numbers): its place in the stack's order, drawn as an SVG so it scales with the tile (40 units of a
/// 100 x 100 box that fits the tile's shorter side). Hidden unless body.show-numbers.
function photoNumberHtml(n) {
  return `<svg class="photo-num" viewBox="0 0 100 100" preserveAspectRatio="xMidYMid meet" aria-hidden="true"><text x="50" y="50" text-anchor="middle" dominant-baseline="central" font-size="40">${n}</text></svg>`;
}

// The screen follows the numbers switch.
// The choice is remembered on this machine (localStorage "numbers"), read into the store once when the file loads.
SL.render((next, prev) => {
  if (next.view.library.numbers === prev.view.library.numbers) return;
  document.body.classList.toggle("show-numbers", next.view.library.numbers);
  try { localStorage.setItem("numbers", next.view.library.numbers ? "1" : "0"); } catch (e) {}
});
try {
  if (localStorage.getItem("numbers") === "1") SL.dispatch({ type: "library.numbers.set", on: true });
} catch (e) {}

/// The drawer's frame panel, drawn by lit into the drawer's scroll area (view-state step VS5): one figure per frame, kept by file name, so a
/// re-sort moves figures and a flag, a rank or a filter changes the ones that differ; their handlers, pictures and winnow state stay.
/// Returns the panel. Without lit the markup of framePanel is used.
function drawerRender(loupe, gd) {
  const scroll = loupe.querySelector(".loupe-scroll");
  if (!window.lit) scroll.innerHTML = framePanel(gd);
  else window.lit.render(framePanelT(gd), scroll);
  return scroll.querySelector(".frame-panel");
}

/// What the store says about the drawer as a whole, once per render: who is selected and on the cursor, and who wears the trophy.
function figureCtx(gd) {
  const { winner } = rankFrames(gd.frames);
  const wq = winner ? qualityOf(gd.frames.find((f) => f.filename === winner)) : null;
  const best = wq && typeof wq.rank_score === "number" ? wq.rank_score : -1;
  const hand = !!(wq && wq.hand != null);
  return {
    winner,
    trophyTitle: hand ? `Best of this stack (your score ${scoreText(best)}/4)` : `Best of this stack (rank ${best.toFixed(2)}/4)`,
    selected: frameSelection,
    focus: focusFile,
  };
}

/// What the store says about one frame's figure: the classes it owns (selected, focus, pick, reject, trophy, bracket-member), the flag mark,
/// the trophy. The figure's state classes come from here and nowhere else; winnow, the flag filter and the stand-in dot still add theirs by hand.
function figureState(f, ctx) {
  const b = bracketOf(f);
  const fl = flagOf(f.path);
  const trophy = ctx.winner != null && f.filename === ctx.winner;
  return {
    classes: { selected: ctx.selected.has(f.filename), focus: f.filename === ctx.focus, pick: fl === 1, reject: fl === -1, trophy, shortlisted: shortlistedOf(f.path) && shortlistMarkShown("stacks"), "bracket-member": !!b && b.role !== "base" },
    mark: fl === 1 ? "⚑" : fl === -1 ? "✕" : "",
    trophy,
    trophyTitle: ctx.trophyTitle,
  };
}

/// True when the open drawer's figures are lit's: their state classes, flag marks and trophy are drawn by the template.
function drawerOwnsFigures(panel) {
  const scroll = panel && panel.closest ? panel.closest(".loupe-scroll") : document.querySelector(".stack-loupe .loupe-scroll");
  return !!(window.lit && openDrawerGd && scroll && scroll._$litPart$);
}

/// Draw the drawer's figures again from the store (a selection, a flag, a rank changed); lit changes the bindings that differ.
function drawerRefresh(panel) {
  const loupe = (panel && panel.closest && panel.closest(".stack-loupe")) || document.querySelector(".stack-loupe");
  drawerRender(loupe, openDrawerGd);
}

function framePanel(g) {
  const ctx = figureCtx(g);
  return `
    <div class="frame-panel" data-panel="${esc(g.key)}">
      <div class="frame-grid" data-grid="${esc(g.key)}">
        ${g.frames
          .map(
            (f, i) => {
              const st = figureState(f, ctx);
              const cls = Object.keys(st.classes).filter((k) => st.classes[k]).join(" ");
              return `<figure data-path="${esc(f.path)}" data-file="${esc(f.filename)}" data-ar="1.5"${bracketAttrs(f)}${cls ? ` class="${cls}"` : ""}>
                 ${photoNumberHtml(i + 1)}${badgeRow(f)}
                 <img class="thumb ph" loading="lazy" decoding="async" src="${esc(thumbSrc(f.path))}" draggable="false" data-path="${esc(f.path)}" alt="">
                 ${decodeBadge(f.path)}${verifyBadge(f.path)}
                 <div class="tile-line"><span class="tl-name">${esc(f.filename)}</span><span class="tl-mark">${st.trophy ? `<span class="trophy-badge" title="${esc(st.trophyTitle)}">🏆</span>` : ""}<span class="shortlist-mark" title="${SHORTLIST_MARK_TITLE}" aria-hidden="true"></span><span class="flag-badge" aria-hidden="true">${st.mark}</span></span></div>
               </figure>`;
            }
          )
          .join("")}
      </div>
    </div>`;
}

// Wire a compact stack: rename, drag-to-merge, hover-scrub. Click-to-open the
// loupe is handled inside wireStackDrag (a click is a drag that never moved).
function wireGrouping(g, card) {
  const root = card instanceof Element ? card : document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"]`); // (`card`: the caller has the element, so no search of the document)
  if (!root) return;
  // The stack as it is when the handler runs, not as it was when wired (#310; see wireStackDrag).
  const cur = () => groupings.find((x) => x.key === root.dataset.key) || g;
  root.querySelector('[data-act="rename"]').onclick = () => beginGroupingRename(cur(), root);
  const stack = root.querySelector(".stack");
  // Dragging and opening act on the real stack; the scrub shows what the tile shows.
  wireStackDrag(groupings.find((x) => x.key === g.key) || g, stack);
  // The scrub samples the frames that pass the flag filter, as the tile was drawn from (#836: with picks only, a stack of three with one pick
  // showed all three); read when the pointer comes in, so a filter changed since the wiring counts.
  wireStackScrub(stack, () => {
    const x = filterStacks([cur()], flagFilter)[0];
    return x ? sampleAcross(x.frames, Math.min(5, x.count)).map((f) => f.path) : [];
  });
  // Right-click for grid actions: flag the selection, rename, merge (#130).
  stack.addEventListener("contextmenu", (ev) => {
    ev.preventDefault();
    showGridMenu(ev.clientX, ev.clientY, cur());
  });
  // Selection is by rubber-band drag over the grid (see the marquee handler),
  // not a per-card checkbox — the checkbox was removed.
  root.classList.toggle("selected", selectedGroupings.has(g.key));
}

/// Wire the figures inside an open stack loupe: click/shift/ctrl selection (which
/// also moves the focus cursor), double-click to edit, right-click for actions,
/// and drag-to-stack. Shared shape with the old inline panel so stacks etc. work.
// loose: wired-once marker: which DOM nodes already have their handlers
const wiredFigures = new WeakSet();
/// The stack the drawer shows now (its frames in the order shown): what a figure's handler acts on. The drawer's figures are lit's and are kept
/// across a re-sort, a re-rank or a filter, so a handler reads this when it runs, not the stack it was wired with.
// (openDrawerGd, the drawer's stack with its frames in the order shown, is displayedStack(); derived and live)
function drawerG() {
  return openDrawerGd;
}

function wireFrameFigures(g0, panel) {
  panel.querySelectorAll("figure").forEach((fig) => {
    if (wiredFigures.has(fig)) return;
    wiredFigures.add(fig);
    const G = () => drawerG() || g0;
    const file = fig.dataset.file;

    fig.addEventListener("click", (ev) => {
      ev.preventDefault();
      const order = G().frames.map((f) => f.filename);
      let plain = false;
      if (ev.shiftKey && frameAnchor) {
        // Range from the anchor to here, in displayed order.
        const a = order.indexOf(frameAnchor);
        const b = order.indexOf(file);
        if (a >= 0 && b >= 0) {
          const [lo, hi] = a < b ? [a, b] : [b, a];
          for (let i = lo; i <= hi; i++) frameSelection.add(order[i]);
        }
      } else if (ev.ctrlKey || ev.metaKey) {
        if (frameSelection.has(file)) frameSelection.delete(file);
        else frameSelection.add(file);
        frameAnchor = file;
      } else {
        frameSelection = new Set([file]);
        frameAnchor = file;
        plain = true;
      }
      focusFile = file;
      noteStackFocus();
      paintFrameSelection(panel);
      // A click SELECTS (#881, JW 2026-11-08), and nothing opens, so nothing waits for a second click. Once preview-view is open, a plain click on
      // another frame shows that photo in it. The Shortlist view (#839) always worked this way: now a stack does too.
      if (plain && previewViewIsOpen()) previewViewShow(fig.dataset.path);
    });

    // A double click opens preview-view on the frame; inside preview-view it opens full-view (#605, #881), whose Back returns to preview-view (#743).
    // A middle click goes straight to Develop. The middle button's default (WebView2's autoscroll) is cancelled on press.
    fig.addEventListener("dblclick", (ev) => {
      ev.preventDefault();
      if (previewViewIsOpen()) fullViewOpen(fig.dataset.path, G(), { fromPreview: true });
      else previewViewOpen(fig.dataset.path, G());
    });
    fig.addEventListener("mousedown", (ev) => {
      if (ev.button === 1) ev.preventDefault();
    });
    fig.addEventListener("auxclick", (ev) => {
      if (ev.button !== 1) return;
      ev.preventDefault();
      openInDevelop(fig.dataset.path, G());
    });

    // The bracket's badges are lit's and come and go with the bracket: one handler on the figure finds them when it is clicked.
    fig.addEventListener("click", (ev) => {
      const tog = ev.target.closest && ev.target.closest("[data-bracket-toggle]");
      if (tog && fig.contains(tog)) {
        ev.stopPropagation();
        const id = tog.dataset.bracketToggle;
        if (expandedBrackets.has(id)) expandedBrackets.delete(id);
        else expandedBrackets.add(id);
        reorderOpenDrawer();
        return;
      }
      const mergeBtn = ev.target.closest && ev.target.closest("[data-merge-open]");
      if (mergeBtn && fig.contains(mergeBtn)) {
        ev.stopPropagation();
        hdrOpen(mergeBtn.dataset.mergeOpen);
      }
    }, true);
    for (const type of ["dblclick", "pointerdown"]) {
      fig.addEventListener(type, (ev) => {
        if (ev.target.closest && ev.target.closest("[data-bracket-toggle], [data-merge-open]")) ev.stopPropagation();
      }, true);
    }

    fig.addEventListener("contextmenu", (ev) => {
      ev.preventDefault();
      // Right-clicking a frame that is not selected selects just it first.
      if (!frameSelection.has(file)) {
        frameSelection = new Set([file]);
        frameAnchor = file;
        focusFile = file;
        paintFrameSelection(panel);
      }
      showFrameMenu(ev.clientX, ev.clientY, G());
    });

    wireFrameDrag(fig, g0, panel);
  });

  paintFrameSelection(panel);
}

function clearFrameSelection() {
  frameSelection = new Set();
  frameAnchor = null;
  hideFrameMenu();
}

// #805: the selection wash shows only when MORE THAN ONE item is selected (one selected item has its border alone). The renderer sets
// one class from the store's selection count: `multi` on #library-body for stack cards, on every .stack-loupe for photos.
function syncMulti() {
  const lb = document.getElementById("library-body");
  if (lb) lb.classList.toggle("multi", selectedGroupings.size >= 2);
  document.querySelectorAll(".stack-loupe").forEach((l) => l.classList.toggle("multi", frameSelection.size >= 2));
}
function paintFrameSelection(panel) {
  syncMulti();
  if (!drawerOwnsFigures(panel)) {
    panel.querySelectorAll("figure").forEach((fig) => {
      fig.classList.toggle("selected", frameSelection.has(fig.dataset.file));
      fig.classList.toggle("focus", fig.dataset.file === focusFile);
    });
  } // else paintFlags below draws the figures again, the selection and the cursor with them
  const c = document.querySelector(".stack-loupe [data-sel-count]");
  if (c) c.textContent = frameSelection.size ? `${frameSelection.size} selected` : "";
  if (typeof updatePasteBar === "function") updatePasteBar(); // ...and on the selected photos (#647)
  paintFlags(panel, { selectionOnly: true });
}

// ===================================================================== stack loupe
// Clicking a stack opens it: the other stacks recede and this stack's frames fly
// out into a grid that takes over the collection area. Only the frames that land
// on-screen animate; the rest fade in as you scroll. Esc / Back / the collection
// crumb returns. The loupe lives inside #view-library; a hop to Develop and back
// re-renders the collection, which closes it, so backToGrouping opens the stack again.

/// Say where the user is, for the work queue (#45 Phase B): the collection, the
/// open stack's frames (measured first), and the frames of the stacks on screen
/// (measured next, in tile order). Everything of a collection the user has left
/// waits behind this one. Send and forget; the next message supersedes this one.
/// `screen: "library"` with no `current` asks the decode list for nothing, as the
/// grid always has. Only publishes; it never touches the page.
function publishLibraryAttention() {
  // Develop says its own position; a stale "library" message must not replace it.
  if (typeof views !== "undefined" && views.library && !onScreen("library")) return;
  const paths = (frames) => (frames || []).map((f) => f.path).filter(Boolean);
  const open = paths(openStackFrames);
  const visible = groupings.filter((g) => visibleKeys.has(g.key)).flatMap((g) => paths(g.frames));
  const collection = openCollection ? openCollection.path : null;
  // Where the user has rested in the open drawer: the decoder gets that frame and
  // its neighbours ready, so Edit is not a cold open (#355). The work queue reads
  // the same message and only needs the lists, which it still carries.
  const focus = stackFocusSettled && loupeFrames.some((f) => f.filename === stackFocusSettled) ? stackFocusSettled : null;
  const at = focus ? loupeFrames.findIndex((f) => f.filename === focus) : -1;
  const window3 = at < 0 ? [] : paths(loupeFrames.slice(Math.max(0, at - 1), at + 2));
  const current = at < 0 ? null : loupeFrames[at].path;
  const key = JSON.stringify([collection, open, visible, current, window3]);
  if (key === lastOpenStack) return; // nothing new to say
  lastOpenStack = key;
  if (current) {
    Bus.publish("attention/set", { screen: "stack", current, sequence: window3, index: window3.indexOf(current), collection, open, visible });
  } else {
    Bus.publish("attention/set", { screen: "library", current: null, sequence: [], index: null, collection, open, visible });
  }
}
// loose: the last attention message sent, to skip a repeat
let lastOpenStack = "";

/// The frame the user has rested on in the open drawer, once they have paused on it
/// (STACK_FOCUS_PAUSE_MS): arrowing through a stack decodes nothing on the way.
const STACK_FOCUS_PAUSE_MS = 400;
// loose: a timer or a request token: bookkeeping for one async job, not state
let stackFocusSettled = null;
// loose: a timer or a request token: bookkeeping for one async job, not state
let stackFocusTimer = null;
function noteStackFocus() {
  clearTimeout(stackFocusTimer);
  stackFocusSettled = null;
  stackFocusTimer = setTimeout(() => {
    stackFocusTimer = null;
    stackFocusSettled = focusFile;
    publishLibraryAttention();
  }, STACK_FOCUS_PAUSE_MS);
}
// (openStackFrames, the open stack's frames in the order shown, is displayedStack().frames)

/// The open stack changed (opened, closed, or the collection left): say so at once.
function publishOpenStack() {
  if (!openStackFrames.length) {
    clearTimeout(stackFocusTimer);
    stackFocusTimer = null;
    stackFocusSettled = null;
  }
  publishLibraryAttention();
}

// The stacks on screen: an observer over the grid's tiles keeps their keys, and
// one message per quiet 150 ms says which frames they hold. It only observes and
// publishes: no repaint, no reflow.
const ATTENTION_DEBOUNCE_MS = 150;
// loose: a framework handle (observer, directive, animation frame): not state
let visibleObserver = null;
// loose: a timer or a request token: bookkeeping for one async job, not state
let attentionTimer = null;
// loose: which cards the IntersectionObserver says are on screen
const visibleKeys = new Set();

function observeVisibleStacks() {
  if (visibleObserver) visibleObserver.disconnect();
  visibleObserver = null;
  visibleKeys.clear();
  if (typeof IntersectionObserver === "undefined") return;
  visibleObserver = new IntersectionObserver((entries) => {
    for (const e of entries) {
      const k = e.target.dataset.key;
      if (!k) continue;
      if (e.isIntersecting) visibleKeys.add(k);
      else visibleKeys.delete(k);
    }
    scheduleAttention();
  });
  document.querySelectorAll("#library-body .grouping").forEach((el) => visibleObserver.observe(el));
}

function scheduleAttention() {
  clearTimeout(attentionTimer);
  attentionTimer = setTimeout(publishLibraryAttention, ATTENTION_DEBOUNCE_MS);
}

/// The body's classes that say what is open, written HERE and nowhere else, from the store (view-state step VS5): loupe-open (a stack is
/// open: level 2 or 3), preview-view-open (level 3), fullview-open (full-view is open), winnow-view (Winnow is on) and, for the stack column's
/// geometry (measured, so held by stackCol), stack-col and sc-one-wide. Called where the store changed in a handler that lays out at once
/// (the layout code that follows reads the result), and by a store renderer after every change.
function applyBodyClasses() {
  const v = SL.getState().view.library;
  const cl = document.body.classList;
  cl.toggle("loupe-open", v.level >= 2 && !!v.stack);
  cl.toggle("shortlist-view", v.stack === SLState.SHORTLIST_KEY); // (not the const of ui/shortlist.js: this runs while library.js loads) the Shortlist view (#839): the drawer is the page, there is no stack column
  cl.toggle("preview-view-open", v.level === 3);
  // the stack's head button is ✕ (close the stack) and, in preview-view, » (close the photo; the stack stays), #881
  for (const b of document.querySelectorAll('.stack-loupe [data-act="back"]')) b.title = v.level === 3 ? "Expand: close the photo (Esc)" : "Close the stack (Esc)";
  cl.toggle("fullview-open", !!v.full);
  cl.toggle("winnow-view", !!(v.winnow && v.winnow.on) && SL.getState().view.screen === "library"); // only while the library is the screen: Develop, Settings, Home... keep their header (#846); Winnow stays on underneath and returns on Back
  cl.toggle("stack-col", !!stackCol);
  cl.toggle("sc-one-wide", !!(stackCol && stackCol.oneWide));
  cl.toggle("sc-tiny", !!(stackCol && stackCol.tiny)); // the cards are too small for a badge (#835)
}
SL.render((next, prev) => {
  if (next.view.library === prev.view.library && next.view.screen === prev.view.screen) return;
  applyBodyClasses();
});

function removeLoupe(keepColumn) {
  previewViewClose(true);
  // Winnow cannot outlive its drawer: left on with no drawer, winnow-view hides the library and the screen is blank (#846); a switch still fading out must not open the old collection's stack (#849)
  if (!keepColumn) { winnowRelease(); switchSeq++; }
  document.querySelectorAll(".stack-loupe").forEach((l) => l.remove());
  markOpenStack(null);
  openGrouping = null;
  // the stack column goes, unless another stack is about to be put in the drawer
  if (!keepColumn) leaveStackColumn();
  applyBodyClasses();
  focusFile = null;
  publishOpenStack();
}

/// Mark the card of the open stack (outline and full brightness; the rest are dimmed by `body.loupe-open`), or clear
/// the mark. A card is found by its key, so the mark holds when the grid is drawn again.
function markOpenStack(key) {
  document.querySelectorAll(".grouping.open-stack").forEach((el) => el.classList.remove("open-stack"));
  let style = document.getElementById("open-stack-style");
  if (!key) {
    if (style) style.remove();
    return;
  }
  if (!style) {
    style = document.createElement("style");
    style.id = "open-stack-style";
    document.head.appendChild(style);
  }
  const k = CSS.escape(key);
  style.textContent = `body.loupe-open .grouping[data-key="${k}"] { opacity: 1; } .grouping[data-key="${k}"] .stack { outline: 2px solid var(--accent); outline-offset: 4px; border-radius: 4px; }`;
  const el = document.querySelector(`.grouping[data-key="${k}"]`);
  if (el) el.classList.add("open-stack");
}

/// How long the stack cards take to shrink into the stack column, and the drawer to slide in (#705, was #668's slide).
const SC_SLIDE_MS = 250;
const prefersReducedMotion = () => !!(window.matchMedia && window.matchMedia("(prefers-reduced-motion)").matches);

/// The stack column (#705): opening a stack shrinks every stack card to half its width and half its height and
/// stacks them one or two wide down the far left; the drawer takes the rest. These are the column's numbers.
const SC_GAP_X = 18;
const SC_GAP_Y = 26;
const SC_PAD = 16;
/// Room for the column's own scrollbar (a thin one), so the cards keep their padding beside it.
const SC_SBAR = 10;
/// Two cards wide when that column is at most this much of the Library view's width, else one (a first guess; JW judges it).
const SC_MAX_FRAC = 0.22;
/// A stack card in the column narrower than this is too small for a count badge over its photo, or for its name (#835, JW: "if they were going
/// to be that size, the 'flagged' bits should be gone"): the badge shrinks to a small corner dot of its colour and the name goes. The column's
/// cards are half a level-1 card (at least about 117 px by `level1CardWidth`), so this is for a window or a Size setting that makes them smaller.
const SC_TINY = 64;
/// The smallest a stack card in the column is ever sized to: a measure that came back 0 or negative (a hidden view) is clamped to this, never written (#844).
const SC_MIN_CARD = 24;
/// The collection grid's own numbers (.groupings in ui/index.html): the gap, the smallest card, the wrap's padding.
const SC_L1_GAP = 36;
const SC_L1_MIN = 235;
const SC_L1_WRAP_PAD = 52;

/// The width of a stack card at level 1 on a Library view `viewW` wide: what `.groupings` makes of its content width.
function level1CardWidth(viewW) {
  const content = Math.min(viewW >= 1440 ? 1480 : 1100, viewW) - SC_L1_WRAP_PAD;
  const min = Math.max(SC_L1_MIN, (content - 4 * SC_L1_GAP) / 5 - 1);
  const n = Math.max(1, Math.floor((content + SC_L1_GAP) / (min + SC_L1_GAP)));
  return (content - (n - 1) * SC_L1_GAP) / n;
}

/// The column for cards `l1w` wide at level 1 on a view `viewW` wide: how many cards across, one card's width, the
/// column's width.
function stackColumnPlan(viewW, l1w) {
  const card = Math.max(SC_MIN_CARD, l1w / 2); // never zero or negative: a 0 measure (a hidden view, a tile not laid out) must not size the column (#844)
  const wide = (n) => n * card + (n - 1) * SC_GAP_X + 2 * SC_PAD + SC_SBAR;
  const n = wide(2) <= viewW * SC_MAX_FRAC ? 2 : 1;
  return { n, card, w: wide(n) };
}

/// Where the stack column and the drawer start: the top of the Library view at levels 2 and 3 (no crumbs there, #729),
/// otherwise just under the crumbs.
function stackColumnTop() {
  if (!!stackCol) return Math.max(0, Math.round(views.library.getBoundingClientRect().top));
  const crumbs = document.getElementById("library-crumbs");
  const r = crumbs && crumbs.getBoundingClientRect();
  return r ? Math.max(0, Math.round(r.bottom + 8)) : 0;
}

/// While the stacks are a column: { l1, sb, viewScroll } (a card's width at level 1, the view's scrollbar, where the
/// view was scrolled); null at level 1.
// loose: the stack column's measured geometry: layout, not view
let stackCol = null;

function setStackColumnVars(l1) {
  // The library view is hidden (another screen is up) or the card measured 0: the numbers below are clamped, never 0 or negative, but they are not
  // a real measure: say so, and mark the column stale so that showing the library measures it again (#844)
  if (!(views.library.offsetWidth > 0) || !(l1 > 0)) {
    if (stackCol && !stackCol.stale) slog(`stack column: measured ${views.library.offsetWidth} px for the view and ${Math.round(l1)} px for a card; sized at the minimum and re-measured when the library shows`, "warn");
    if (stackCol) stackCol.stale = true;
  }
  const plan = stackColumnPlan(views.library.offsetWidth, l1);
  const st = document.body.style;
  st.setProperty("--sc-n", String(plan.n));
  if (stackCol) stackCol.oneWide = plan.n === 1; // the cards are stacked: a drop beside one is above or below (#750); asked of this, not of the class
  if (stackCol) stackCol.tiny = plan.card < SC_TINY;
  applyBodyClasses();
  st.setProperty("--sc-card", `${plan.card}px`);
  st.setProperty("--sc-w", `${plan.w}px`);
  st.setProperty("--sc-pad", `${SC_PAD}px`);
  st.setProperty("--sc-gap-x", `${SC_GAP_X}px`);
  st.setProperty("--sc-gap-y", `${SC_GAP_Y}px`);
  st.setProperty("--sc-top", `${stackColumnTop()}px`);
  return plan;
}

/// The cards near the viewport and where they are, for the slide.
function cardRects() {
  const near = (r) => r.bottom > -window.innerHeight && r.top < 2 * window.innerHeight;
  const first = new Map();
  for (const card of document.querySelectorAll("#library-body .grouping")) {
    const r = card.getBoundingClientRect();
    if (near(r)) first.set(card, r);
  }
  return first;
}

/// Play each element in `first` from the box it had to the box it has now: a translate and a scale (FLIP). Reduced
/// motion plays nothing.
function flipFrom(first, ms = SC_SLIDE_MS) {
  if (prefersReducedMotion()) return;
  for (const [el, a] of first) {
    const b = el.getBoundingClientRect();
    if (!(b.width > 0) || !(b.height > 0)) continue;
    const dx = a.left - b.left;
    const dy = a.top - b.top;
    const sx = a.width / b.width;
    const sy = a.height / b.height;
    if (Math.abs(dx) < 1 && Math.abs(dy) < 1 && Math.abs(sx - 1) < 0.01 && Math.abs(sy - 1) < 0.01) continue;
    el.animate(
      [{ transformOrigin: "0 0", transform: `translate(${dx}px, ${dy}px) scale(${sx}, ${sy})` }, { transformOrigin: "0 0", transform: "none" }],
      { duration: ms, easing: "ease-out" }
    );
  }
}

// How long a photo that left the flag filter takes to shrink away, and the others to slide into its place.
const FLAG_SLIDE_MS = 200;
/// A tile that left the filter, shrinking to nothing where it was: `node` is a clone of its figure (it has no data-file or data-key, so nothing
/// looks it up), put in the body at `rect`, and removed when it has finished. Nothing renderer-owned is touched.
function shrinkAway(rect, node) {
  if (prefersReducedMotion()) return;
  node.removeAttribute("data-file");
  node.removeAttribute("data-path");
  node.removeAttribute("data-key");
  node.classList.add("flag-shrink");
  Object.assign(node.style, { position: "fixed", left: `${rect.left}px`, top: `${rect.top}px`, width: `${rect.width}px`, height: `${rect.height}px`, margin: "0", pointerEvents: "none", zIndex: "var(--z-drag)", transformOrigin: "50% 50%" });
  document.body.appendChild(node);
  const a = node.animate([{ transform: "scale(1)", opacity: 1 }, { transform: "scale(0)", opacity: 0 }], { duration: FLAG_SLIDE_MS, easing: "ease-out", fill: "forwards" });
  a.onfinish = () => node.remove();
  setTimeout(() => node.remove(), FLAG_SLIDE_MS + 100);
}

/// The drawer's frames and where they are, for the move between the drawer and the frame column.
function frameRects(loupe) {
  const m = new Map();
  for (const fig of loupe.querySelectorAll(".frame-grid figure")) {
    if (fig.classList.contains("filtered-out") || fig.classList.contains("winnow-off")) continue;
    m.set(fig, fig.getBoundingClientRect());
  }
  return m;
}
function flipFrames(loupe, first) {
  const near = new Map();
  for (const [fig, r] of first) if (r.bottom > -40 && r.top < window.innerHeight + 120) near.set(fig, r);
  flipFrom(near);
  // frames that were out of sight and now are in view fade in instead of popping
  const scroll = loupe.querySelector(".loupe-scroll");
  if (!scroll || prefersReducedMotion()) return;
  const box = scroll.getBoundingClientRect();
  for (const fig of loupe.querySelectorAll(".frame-grid figure")) {
    if (near.has(fig) || fig.classList.contains("filtered-out") || fig.classList.contains("winnow-off")) continue;
    const r = fig.getBoundingClientRect();
    if (r.bottom > box.top && r.top < box.bottom) fig.animate([{ opacity: 0 }, { opacity: 1 }], { duration: SC_SLIDE_MS, easing: "ease-out" });
  }
}

/// Level 1 to 2: every stack card shrinks and slides into the column at the left, together with the drawer sliding in.
function enterStackColumn() {
  if (stackCol) return;
  const body = document.getElementById("library-body");
  const view = views.library;
  if (!body) return;
  const stackTile = body.querySelector(".grouping .stack");
  const sb = view.offsetWidth - view.clientWidth;
  // the LAYOUT width (offsetWidth), never the painted rect: Back re-renders the grid and its FLIP scales every card to about half for the first frames, and a
  // rect measured then halved the column on each Develop -> Back (120 -> 60 -> 30 -> 15 px: slivers, and the frameColumnPlan hang of #842) (#844)
  const measured = stackTile ? stackTile.offsetWidth : 0;
  const l1 = measured > 0 ? measured : level1CardWidth(view.offsetWidth - sb); // a tile not laid out (0 wide) falls back to what the grid would give
  const first = cardRects();
  stackCol = { l1, sb, viewScroll: view.scrollTop };
  applyBodyClasses();
  view.scrollTop = 0; // the crumbs come back into view: the column starts under them
  setStackColumnVars(l1);
  scrollColumnToOpenStack(true);
  flipFrom(first);
}

/// The Shortlist view's counterpart of enterStackColumn (#839): the column's geometry (its variables, which the preview's frame column and the picture's
/// place are measured from) is set, but the stack cards are not shown (body.shortlist-view hides them), so there is nothing to slide.
function enterShortlistColumn() {
  if (stackCol) return;
  const view = views.library;
  const sb = view.offsetWidth - view.clientWidth;
  const l1 = level1CardWidth(view.offsetWidth - sb);
  stackCol = { l1, sb, viewScroll: view.scrollTop };
  applyBodyClasses();
  view.scrollTop = 0;
  setStackColumnVars(l1);
}

/// Level 2 to 1: the cards grow back into the grid and the collection is where it was scrolled to.
function leaveStackColumn() {
  if (!stackCol) return;
  const colBody = document.getElementById("library-body");
  if (colBody && openCollection) SL.dispatch({ type: "library.columnScroll.set", path: openCollection.path, top: colBody.scrollTop }); // where the column was left, for the next open (#879)
  const first = cardRects();
  const { viewScroll } = stackCol;
  stackCol = null;
  applyBodyClasses();
  const st = document.body.style;
  for (const k of ["--sc-n", "--sc-card", "--sc-w", "--sc-pad", "--sc-gap-x", "--sc-gap-y", "--sc-top"]) st.removeProperty(k);
  views.library.scrollTop = viewScroll;
  flipFrom(first);
}

/// The stack column keeps its LAST position (#879, JW 2026-11-08: "keep the ... 'last used' position unless we drill into a stack that wouldn't be on
/// screen"). A column that opens (`restore`) starts where this collection's column was left; then, on every open and every switch, it scrolls ONLY
/// when the open stack's card is not wholly in view, and only as far as the nearest edge shows it whole with a margin of a third of a card. It never
/// centres, and a card already on screen never moves the column.
function scrollColumnToOpenStack(restore = false) {
  const body = document.getElementById("library-body");
  if (!body || !stackCol) return;
  if (restore && openCollection) {
    const last = SL.getState().view.library.columnScroll[pathKey(openCollection.path)];
    if (last != null) body.scrollTop = last;
  }
  const card = openGrouping && body.querySelector(`.grouping[data-key="${CSS.escape(openGrouping)}"]`);
  if (!card) return;
  const top = card.offsetParent === body ? card.offsetTop : card.offsetTop - body.offsetTop, bottom = top + card.offsetHeight; // layout positions (not rects: a card may be mid-slide)
  const margin = Math.round(card.offsetHeight / 3);
  const shown = body.clientHeight;
  if (top < body.scrollTop) body.scrollTop = Math.max(0, top - margin);
  else if (bottom > body.scrollTop + shown) body.scrollTop = Math.max(0, bottom + margin - shown);
}

window.addEventListener("resize", () => {
  if (!stackCol) return;
  const view = views.library;
  // Behind Develop (or any other screen) the library view is display:none and measures 0 wide: a stack column sized from that is a negative
  // card width (--sc-card -26px, --sc-w 16px), which draws the preview view's rail as slivers and is still there when Back shows the view (#844).
  // So it only marks the column stale here; showView measures it once when the library shows (remeasureStackColumnIfStale).
  if (!(view.offsetWidth > 0)) {
    if (!stackCol.stale) slog("stack column: a window resize while the library is hidden: the column is measured again when it shows", "info");
    stackCol.stale = true;
    return;
  }
  setStackColumnVars(level1CardWidth(view.offsetWidth - stackCol.sb));
  placePreviewView();
});

/// Showing the library (showView) measures the stack column once if a resize came while it was hidden, or if it was last sized from a 0 measure (#844).
function remeasureStackColumnIfStale() {
  const view = views.library;
  if (!stackCol || !stackCol.stale || !(view.offsetWidth > 0)) return;
  stackCol.stale = false;
  stackCol.sb = view.offsetWidth - view.clientWidth;
  setStackColumnVars(level1CardWidth(view.offsetWidth - stackCol.sb));
  placePreviewView();
  if (stackOpen()) layoutDrawer();
}

function closeLoupe() {
  const l = document.querySelector(".stack-loupe");
  if (l) {
    // the drawer leaves where it is (the columns have gone when it has finished sliding out)
    const r = l.getBoundingClientRect();
    l.style.left = `${Math.round(r.left)}px`;
    l.style.width = `${Math.round(r.width)}px`;
    l.style.right = "auto";
  }
  previewViewClose(true);
  winnowRelease(); // the held previews go with the drawer (ui/winnow.js)
  if (openCollection && onScreen("library")) setWindowTitle(openCollection.name);
  clearFrameSelection();
  markOpenStack(null);
  switchSeq++; // a switch still fading out does not open anything after this
  switchTarget = null;
  openGrouping = null;
  applyBodyClasses();
  focusFile = null;
  publishOpenStack();
  leaveStackColumn(); // the cards grow back as the drawer leaves
  // Restore the two-level crumb.
  if (openCollection) {
    $("library-crumbs").innerHTML =
      `<button id="crumb-catalog">Library</button><span>›</span><span>${esc(openCollection.name)}</span>`;
    $("crumb-catalog").onclick = () => renderLibraryRoot();
  }
  if (l) {
    l.classList.add("leaving");
    l.addEventListener("transitionend", () => l.remove(), { once: true });
    setTimeout(() => l.remove(), 400); // fallback if the transition never fires
  }
  // Grouping moved on while the loupe was open (a scan finished or streamed
  // new partials): bring the grid underneath up to date now.
  if (pendingRegroup) {
    pendingRegroup = false;
    renderCollectionLive();
  }
}

// ---- drawer (stack loupe) sizing: aspect-aware justified layout + resize -----

// ---- drawer (stack loupe) sizing: aspect-aware justified layout ---------------

// Each frame's true aspect, for the justified-rows layout.
//
// The catalog stores display-oriented dimensions (schema v12), so the common
// case is answered before anything paints and the drawer lays out ONCE (#141).
// Reading `naturalWidth` off the loaded thumbnail is the fallback now, not the
// mechanism: it only runs for frames the EXIF pass has not reached, and it is
// what produced the visible reflow — every row re-justifying as thumbs trickled
// in. Default 1.5 (3:2) until something better arrives.
function probeDrawerAspects(panel) {
  let needsLayout = false;
  panel.querySelectorAll("figure").forEach((fig) => {
    const d = dimsMap[pathKey((fig.dataset.path || ""))];
    if (d && d[0] > 0 && d[1] > 0) {
      fig.dataset.ar = (d[0] / d[1]).toFixed(4);
      needsLayout = true;
      return;
    }
    const img = fig.querySelector("img");
    if (!img) return;
    const set = () => {
      if (img.naturalWidth && img.naturalHeight) {
        fig.dataset.ar = (img.naturalWidth / img.naturalHeight).toFixed(4);
        scheduleDrawerLayout();
      }
    };
    if (img.complete) set();
    else img.addEventListener("load", set, { once: true });
  });
  if (needsLayout) scheduleDrawerLayout();
}

// loose: a framework handle (observer, directive, animation frame): not state
let _drawerLayoutRaf = 0;
function scheduleDrawerLayout() {
  if (_drawerLayoutRaf) return;
  _drawerLayoutRaf = requestAnimationFrame(() => { _drawerLayoutRaf = 0; layoutDrawer(); });
}

// Justified-rows layout: each full row is scaled so its true-aspect tiles exactly
// fill the width; the target row height scales with the drawer's area / frame
// count, so a small stack shows large frames and a big stack packs into a
// scrollable grid. DOM order is preserved (no reflow reorder) -> selection stays
// intuitive. A trailing partial row is left-aligned at the target height, not
// stretched. Runs only against the single open drawer.
// `loupeSize` is an accessor over view.library.size (ui/state/page.js); the remembered size, else small
loupeSize = "s";
try { loupeSize = localStorage.getItem("loupeSize") || "s"; } catch (e) {}
/// Set the open stack's photo size (S, M or L) and remember it: the View card's Size choice comes through here (#808).
function setLoupeSize(size) {
  loupeSize = size;
  try { localStorage.setItem("loupeSize", loupeSize); } catch (e) {}
  paintViewCard();
  layoutDrawer();
}

/// Keep the View card's choices equal to the state: the drawer's size, and whether winnow-view is on (the W key moves the second).
function paintViewCard() {
  const card = document.querySelector("#card-view-stack");
  if (!card) return;
  card.querySelectorAll("[data-view-size]").forEach((r) => (r.checked = r.dataset.viewSize === loupeSize));
  card.querySelectorAll("[data-view-mode]").forEach((r) => (r.checked = (r.dataset.viewMode === "winnow") === !!winnowState.on));
}

/// The Utilities card of the stack drawer (#672): Winnow, like the W key, and Dissolve stack, for a stack that has
/// a uuid (a kept stack and an automatic one both have one; a loose photo has not).
function stackUtilitiesCardHtml(g) {
  return `<button type="button" class="btn hrow-btn" data-act="auto-stack" title="Auto fix on every frame of the stack, one set of values for all of them so the frames do not flicker against each other (white balance is left alone; Ctrl+Z undoes it)">Auto fix: whole stack</button>` +
    `<button type="button" class="btn hrow-btn" data-act="auto-selected" title="Auto fix on the selected frames, each its own values (white balance is left alone; Ctrl+Z undoes it)">Auto fix: selected photos</button>` +
    `<label class="hrow auto-fix-strength" title="${esc(AUTO_WORDS.strengthTitle)}">${esc(AUTO_WORDS.strength)} <input type="range" data-util="auto-strength" min="0" max="100" step="5" value="${autoFixStrength}"> <output data-util="auto-strength-out">${autoFixStrength}%</output></label>` +
    (g.uuid
      ? `<button type="button" class="btn hrow-btn" data-act="dissolve" title="Break this stack apart: its frames become single photos (Ctrl+Z brings it back)">Dissolve stack</button>`
      : "");
}

/// How far the right edge of `els` (the photos or tiles of a screen) ends from the right edge of `box`: where the
/// pagination ends (STYLE.md "Screen layout": lined up with the right-most photo, not the panel's edge; #672, #673).
/// Never so far in that the row cannot hold `keep` pixels of its own (a narrow panel whose widest row is narrower than
/// the panel), and `fallback` when nothing is laid out yet.
function rightmostInset(box, els, keep = 0, fallback = 20) {
  let right = 0;
  for (const el of els) {
    const r = el.getBoundingClientRect();
    if (r.width > 0) right = Math.max(right, r.right);
  }
  if (right <= 0) return fallback;
  const room = keep ? Math.max(fallback, Math.round(box.width - keep)) : Infinity;
  return Math.min(Math.max(0, Math.round(box.right - right)), room);
}

/// Line Winnow's pages up with the drawer's photos (STYLE.md, #672): they end where the right-most photo ends, not at
/// the drawer's edge. The header's buttons do not: the close button ends at the header's edge (#736). Runs after every
/// layout, so S/M/L, a resize, a Winnow page and a stack switch all re-align it.
function alignDrawerChrome() {
  const loupe = document.querySelector(".stack-loupe");
  const grid = loupe && loupe.querySelector(".frame-grid");
  if (!loupe || !grid) return;
  const photos = [...grid.children].filter((el) => el.tagName === "FIGURE" && !el.classList.contains("filtered-out") && !el.classList.contains("winnow-off"));
  loupe.style.setProperty("--chrome-inset", `${rightmostInset(loupe.getBoundingClientRect(), photos)}px`);
}

/// A shrunk stack card's width (and height: the tile is square), 0 at level 1.
function stackColumnCardWidth() {
  const tile = document.querySelector("body.stack-col #library-body .grouping .stack");
  const w = tile ? tile.offsetWidth : parseFloat(document.body.style.getPropertyValue("--sc-card")) || 0; // layout width: a card mid enter-FLIP reads about 2x as a painted rect (#844)
  return w;
}

/// The line under every photo tile (name, trophy, flag; --tile-line in index.html, #719): a tile is the photo and this much.
const TILE_LINE = 22;

/// A pair of vertical frames in the level-3 column is never narrower than this each; narrower, they go one per row
/// (a one-card stack column on a narrow window, #728).
const FRAME_PAIR_MIN = 120;

/// The rows of the level-3 frame column, for frames of the aspect ratios `ars` in stack order (#722, #728). The column
/// is exactly as wide as the stack column (JW 2026-10-11: "let's start by having the second column be the same width
/// as the first column. Wide images fit to width with a padding. Tall images -- what? two per?"). A horizontal frame
/// (ratio 1 or more, squares too) fills the column's inner width. Two vertical frames that come next to each other share
/// a row, each half the width less the gap; a vertical frame with no vertical neighbour after it sits alone at half
/// width, left-aligned. When a half would be under FRAME_PAIR_MIN the verticals go one per row at full width. The order
/// is never changed to make pairs. Each row is { at: [frame indexes], w: [widths], h } with h the photo height of its
/// tallest frame, the line under the photo not included.
function frameColumnRows(ars, colW, gap) {
  const rows = [];
  const half = Math.floor((colW - gap) / 2);
  const pairs = half >= FRAME_PAIR_MIN;
  for (let i = 0; i < ars.length; ) {
    if (ars[i] >= 1 || !pairs) {
      rows.push({ at: [i], w: [colW], h: Math.floor(colW / ars[i]) });
      i += 1;
    } else if (i + 1 < ars.length && ars[i + 1] < 1) {
      rows.push({ at: [i, i + 1], w: [half, half], h: Math.max(Math.floor(half / ars[i]), Math.floor(half / ars[i + 1])) });
      i += 2;
    } else {
      rows.push({ at: [i], w: [half], h: Math.floor(half / ars[i]) });
      i += 1;
    }
  }
  return rows;
}

/// How many photos S, M and L put across the frame column (#742), and the shape the justified rows count them in.
const DRAWER_ACROSS = { s: 7, m: 5, l: 3 };
const DRAWER_AR = 1.5;
/// The justified rows of before #742 (each photo its own height, rows filled by photos), kept for comparison (JW, 2026-10-11:
/// "Normally I would have said to have the same size for all images. This isn't terrible, though."). The default is the same
/// size cell for every photo; set localStorage "drawerJustified" to "1" to see the rows.
// `drawerJustified` is an accessor over view.library.justified (ui/state/page.js)
drawerJustified = false;
try { drawerJustified = localStorage.getItem("drawerJustified") === "1"; } catch (e) {}
/// A photo inside its cell: the box it is drawn in (whole, centred, its own shape) and how far that box sits in from the
/// cell's own, for the border (--pb-x, --pb-y in index.html). Cleared whenever a layout does not use cells.
function seatPhoto(fig, cw, ch, ar) {
  const img = fig.querySelector(":scope > img.thumb");
  if (!img) return;
  const availW = Math.max(1, cw - 8), availCH = Math.max(1, ch - 8);
  let pw = availW, ph = pw / ar;
  if (ph > availCH) { ph = availCH; pw = ph * ar; }
  pw = Math.floor(pw); ph = Math.floor(ph);
  const x = Math.floor((availW - pw) / 2), y = Math.floor((availCH - ph) / 2);
  img.style.width = pw + "px";
  img.style.height = ph + "px";
  img.style.margin = `${4 + y}px 0 0 ${4 + x}px`;
  fig.style.setProperty("--pb-x", x + "px");
  fig.style.setProperty("--pb-y", y + "px");
}
function unseatPhotos(grid) {
  for (const fig of grid.children) {
    if (fig.tagName !== "FIGURE") continue;
    fig.style.removeProperty("--pb-x");
    fig.style.removeProperty("--pb-y");
    const img = fig.querySelector(":scope > img.thumb");
    if (img && (img.style.width || img.style.height || img.style.margin)) { img.style.width = ""; img.style.height = ""; img.style.margin = ""; }
  }
}

/// The level-3 frame column (#745, re-ruled by #885: JW 2026-11-08, "we need to shoot for a consistent width ... the step down is a bit extreme ...
/// thumbs scale down as I was sliding", "and those thumbs are way too small").
///
/// Its width depends ONLY on the window, never on the stack's photos, so every stack looks the same at the same window size, and a shape or a crop
/// arriving late changes a tile's height, never the column:
///   - the column is a SHARE of `room` (the pixels from the stack column's right edge to the view's right edge): 45% at JW's full window (about 2000 px
///     wide), easing to 40% as the window narrows to about 1200 px, continuously, with no steps; the picture gets the rest;
///   - it is never narrower than the stack column was (`s`, the one-column width of #728), so a very small window keeps today's column;
///   - across the column the tiles are as many as keep every tile at least one stack card wide (`card`), so a tile is never narrower than the card
///     and, as the window slides, the tiles grow and shrink smoothly between the card's width and about 1.3 times it (2:23pm's look: three across at
///     about 240 px). It goes to one across at the column's full width rather than shrink a tile under the card.
/// `win` is the view's width, `over` the column's width less its content width (padding, scrollbar), `gap` between tiles. Pure, so a window sweep is a loop.
const FRAME_COLUMNS_MAX = 24; // (#842: a bound on the loop, far above what a window holds)
const FRAME_SHARE_FULL = 0.45, FRAME_SHARE_NARROW = 0.4, FRAME_WIN_FULL = 2000, FRAME_WIN_NARROW = 1200;
function frameColumnPlan({ room, over, card, s, gap, win }) {
  const k = Math.max(0, Math.min(1, (win - FRAME_WIN_NARROW) / (FRAME_WIN_FULL - FRAME_WIN_NARROW)));
  const share = FRAME_SHARE_NARROW + (FRAME_SHARE_FULL - FRAME_SHARE_NARROW) * (Number.isFinite(k) ? k : 1);
  const w = Math.max(Math.floor(room * share), Math.ceil(over + Math.max(0, s))); // outer width: the share, and never under today's one column
  const inner = w - over;
  const min = card > 0 ? Math.floor(card) : Math.floor(s);
  let n = 1;
  // #842: with no tile width (min <= 0) or no room each extra column takes no room and the sum never passed `inner`: the plan is one column, and the
  // count is capped whatever the numbers are
  if (min > 0 && inner > 0) while (n < FRAME_COLUMNS_MAX && (n + 1) * min + n * gap <= inner) n++;
  return { n, c: Math.max(0, Math.floor((inner - (n - 1) * gap) / n)), w, share };
}

function layoutDrawer() {
  const grid = document.querySelector(".stack-loupe .frame-grid");
  if (!grid) return;
  unseatPhotos(grid); // a cell layout seats each photo again below; level 3, Winnow and the rows draw them filling the tile
  placePreviewView(); // the drawer's width (the frame column, at level 3) decides where the picture starts
  // Level 3: the frames are one column, each one shrunk-stack-card wide, in stack order.
  if (previewViewIsOpen() && !winnowState.on) {
    grid.classList.remove("winnow");
    grid.querySelectorAll(".winnow-off").forEach((f) => f.classList.remove("winnow-off"));
    const colFigs = Array.prototype.filter.call(grid.children, (el) => el.tagName === "FIGURE" && !el.classList.contains("filtered-out"));
    // the column is as wide as the stack column (--sc-w, CSS) with the same padding; its photos fill what is inside
    const cs3 = getComputedStyle(grid);
    const padX = (parseFloat(cs3.paddingLeft) || 0) + (parseFloat(cs3.paddingRight) || 0);
    const loupe3 = grid.closest(".stack-loupe");
    const contentNow = Math.floor(grid.clientWidth - padX);
    if (contentNow <= 0) return;
    // the room for more columns (#745): worked out from the whole stack, not from the photo shown
    const allFigs = Array.prototype.filter.call(grid.children, (el) => el.tagName === "FIGURE");
    const arOf = (fig) => Math.max(0.3, Math.min(3, (typeof pvKnownAspect === "function" && pvKnownAspect(fig.dataset.path || "")) || +fig.dataset.ar || 1.5));
    const allArs = allFigs.map(arOf);
    const lr = loupe3.getBoundingClientRect();
    const over = lr.width - contentNow;
    const sc = parseFloat(document.body.style.getPropertyValue("--sc-w")) || lr.width;
    // room from the drawer's CSS left, not its box: the slide-in's transform moves the box, not the place it is going to
    const winW = views.library.getBoundingClientRect().width;
    const card = parseFloat(document.body.style.getPropertyValue("--sc-card")) || 0;
    const plan = frameColumnPlan({ room: views.library.getBoundingClientRect().right - (parseFloat(getComputedStyle(loupe3).left) || lr.left), over, card, s: Math.floor(sc - over), gap: SC_GAP_X, win: winW });
    // always set: the column is the share, not the stack column's width, even for one across (the whole stack looks the same at one window size)
    loupe3.style.setProperty("--fc-w", `${Math.ceil(plan.w)}px`);
    placePreviewView(); // the picture starts where the (now wider) frame column ends
    const colW = Math.floor(grid.clientWidth - padX);
    if (colW <= 0) return;
    const ars = colFigs.map(arOf);
    if (plan.n >= 2) {
      // two or more columns: the same-size cells of #742, a column wide, in the shape of the stack's median photo
      const sorted = allArs.slice().sort((a, b) => a - b);
      const medAr = allArs.length % 2 ? sorted[(allArs.length - 1) / 2] : (sorted[allArs.length / 2 - 1] + sorted[allArs.length / 2]) / 2;
      const cellH = Math.floor(plan.c / medAr);
      colFigs.forEach((fig, k) => {
        fig.style.width = plan.c + "px";
        fig.style.height = cellH + TILE_LINE + "px";
        seatPhoto(fig, plan.c, cellH, ars[k]);
      });
    } else {
      for (const row of frameColumnRows(ars, colW, SC_GAP_X)) {
        row.at.forEach((k, n) => {
          // each frame keeps its own shape; a pair's row is as tall as the taller one
          colFigs[k].style.width = row.w[n] + "px";
          colFigs[k].style.height = Math.floor(row.w[n] / ars[k]) + TILE_LINE + "px";
        });
      }
    }
    fitDrawerTiles(grid);
    alignDrawerChrome();
    return;
  }
  grid.closest(".stack-loupe").style.removeProperty("--fc-w"); // level 3's wider frame column is level 3's
  // Winnow lays out one page of the frames itself (ui/winnow.js); otherwise undo its marks.
  if (winnowLayout(grid)) {
    fitDrawerTiles(grid);
    alignDrawerChrome();
    return;
  }
  grid.classList.remove("winnow");
  grid.querySelectorAll(".winnow-off").forEach((f) => f.classList.remove("winnow-off"));
  // Frames hidden by the flag filter take no room, so they take no place in a row.
  const figs = Array.prototype.filter.call(grid.children, (el) => el.tagName === "FIGURE" && !el.classList.contains("filtered-out"));
  if (!figs.length) return;
  const GAP = 8;
  // The room tiles actually have: clientWidth includes the grid's padding, and a
  // justified row fills the width exactly, so a row laid out to clientWidth is
  // wider than the content box by the padding and its last tile wraps into the
  // next row, keeping its own row's height (#531).
  const cs = getComputedStyle(grid);
  const W = grid.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
  if (W <= 0) return;
  // clientWidth is a whole number, rounded: a fractional width rounded up is a pixel the tiles do not have
  const Wfit = Math.min(grid.clientWidth, grid.getBoundingClientRect().width) - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
  const scroll = grid.closest(".loupe-scroll");
  // the room for a tile, less the line under its photo (#719), so a row of tiles fits what is visible
  const availH = scroll ? Math.max(160, scroll.clientHeight - 40 - TILE_LINE) : 400 - TILE_LINE;
  const ars = figs.map((f) => Math.max(0.3, Math.min(3, +f.dataset.ar || 1.5)));
  const N = figs.length;
  // S, M and L are a whole number of landscape (3:2) photos across the frame column (JW, 2026-10-11, #742; the Tech Lead's
  // counts, 1066). A row is justified to the full width and takes photos while its height stays at or above the height
  // n landscape photos would have, so a portrait-heavy row holds more photos and every full row ends at the right edge.
  // MIN: a tile is never narrower than the stack card (the column at the left); fewer across until it is not. MAX: a row
  // is never taller than what is visible; the width left over then stays empty. The last row is left-aligned at that height.
  const tileAt = (k) => (W - GAP * (k - 1)) / k;
  const minW = stackColumnCardWidth();
  let n = DRAWER_ACROSS[loupeSize] || DRAWER_ACROSS.s;
  while (n > 1 && tileAt(n) < minW) n--;
  if (!drawerJustified) {
    // Every photo in a cell of the same size (JW, 2026-10-11, #742; the Tech Lead's 1070): n cells across fill the row exactly,
    // the cell has the shape of the stack's median photo, and each photo sits whole inside it, centred, in its own shape.
    // MIN and MAX as above: fewer across when a cell would be narrower than the stack card; a cell never taller than what is
    // visible, then narrower, and the rest of the row stays empty.
    const sorted = ars.slice().sort((a, b) => a - b);
    const medAr = N % 2 ? sorted[(N - 1) / 2] : (sorted[N / 2 - 1] + sorted[N / 2]) / 2;
    const room = Math.floor(Wfit) - GAP * (n - 1);
    let cellH = Math.min(tileAt(n) / medAr, availH);
    const capped = tileAt(n) / medAr > availH;
    const colW = (c) => (capped ? Math.floor(cellH * medAr) : Math.round(((c + 1) * room) / n) - Math.round((c * room) / n));
    figs.forEach((fig, k) => {
      const cw = colW(k % n);
      fig.style.width = cw + "px";
      fig.style.height = Math.floor(cellH) + TILE_LINE + "px";
      seatPhoto(fig, cw, Math.floor(cellH), ars[k]);
    });
    fitDrawerTiles(grid);
    alignDrawerChrome();
    return;
  }
  const h = Math.min(tileAt(n) / DRAWER_AR, availH);
  let i = 0;
  while (i < N) {
    let j = i, sumAr = ars[i];
    while (j + 1 < N && (W - GAP * (j + 1 - i)) / (sumAr + ars[j + 1]) >= h - 0.01) {
      j++;
      sumAr += ars[j];
    }
    const rowH = (W - GAP * (j - i)) / sumAr;
    const rowIsLast = j === N - 1;
    const rowTall = rowIsLast ? Math.min(h, rowH) : Math.min(rowH, availH);
    // A row that is full and not capped by MAX ends exactly at the right edge: the whole pixels it has (the grid's width
    // less the gaps) are shared out by cumulative rounding, so no tile is a pixel over (#531: an overflowing tile wraps
    // into the next row, keeping its own row's height) and the leftover is not a few pixels per tile.
    const fills = !rowIsLast && rowH <= availH;
    const room = Math.floor(Wfit) - GAP * (j - i);
    let cum = 0, used = 0;
    for (let k = i; k <= j; k++) {
      cum += ars[k];
      const w = fills ? Math.round((cum / sumAr) * room) - used : Math.floor(rowTall * ars[k]);
      used += w;
      figs[k].style.height = Math.floor(rowTall) + TILE_LINE + "px";
      figs[k].style.width = w + "px";
    }
    i = j + 1;
  }
  fitDrawerTiles(grid);
  alignDrawerChrome();
}

/// Each drawer tile asks for the picture size its drawn size needs (#645 step 0), again whenever
/// the layout changes it: a bigger drawer, the L size, a resized window or Winnow's page.
function fitDrawerTiles(grid) {
  paintStandins(grid.closest(".stack-loupe") || document);
  paintStale(grid.closest(".stack-loupe") || document);
  paintChangeDots(); // after every layout: a size change, a switch and level 3 keep the "marked for change" dots (#747)
  for (const fig of grid.children) {
    if (fig.tagName !== "FIGURE" || fig.classList.contains("filtered-out")) continue;
    const r = fig.getBoundingClientRect();
    fitTileImg(fig.querySelector("img.thumb"), fig.dataset.path, r.width, r.height - TILE_LINE);
  }
}

window.addEventListener("resize", () => {
  if (stackOpen()) scheduleDrawerLayout();
});

// (openLoupeG, the open stack, is the whole stack data.stacks[view.library.stack], not its best-of-stack winner: ui/state/page.js. It is
// derived and live; nothing assigns it, and it is null when no stack is open.)

// The ranks of the collection on screen are ready (the `quality/ranked` message with neither frames nor done, below): repaint the winner
// covers on the grid and re-order + re-trophy the open drawer. Uses the scores already in hand, it fetches none: a message from another
// sender repaints with the scores this page already holds.
function refreshRanking(path) {
  if (!openCollection || openCollection.path !== path) return;
  updateCovers();
  reorderOpenDrawer();
  paintQualityBadges();
  paintTrophy();
}

// Repaint each stack card's cover in place (winner on top) without reflowing the
// grid or losing scroll; re-wire the card since its sheets changed.
function updateCovers() {
  if (!Object.keys(qualityScores).length) return;
  repaintCovers(groupings);
}

// As [`updateCovers`], for only the stacks holding one of `frames` (a map keyed by
// file name): a stack's scores arriving mid-pass repaint that stack's card, not
// every card once per stack.
function updateCoversFor(frames) {
  repaintCovers(groupings.filter((g) => g.frames.some((f) => frames[f.filename])));
}

function repaintCovers(gs) {
  const grid = document.querySelector("#library-body > .groupings");
  if (!scanActive && grid && grid.__lit) {
    paintGridFlags(); // the cards are drawn from the stacks: a re-ranked cover moves a sheet, nothing is rebuilt
    applyFlagFilter();
    return;
  }
  gs.forEach((g) => {
    const card = document.querySelector(`#library-body .grouping[data-key="${CSS.escape(g.key)}"]`);
    const v = visibleStacks([g], flagFilter)[0];
    if (!card || !v) return;
    card.innerHTML = groupingInnerHtml(v);
    card.dataset.sig = stackSig(v);
    wireGrouping(v);
  });
  // The rebuilt cards have no flag badge: put the counts (and the flag filter)
  // back, or every ranking reply makes the picks and rejects look lost (#217).
  paintGridFlags();
  applyFlagFilter();
}

// If a drawer is open, rebuild its frame panel best-first — ranks may have
// arrived after it opened (the "no trophy / not sorted" case). Preserves scroll.
function reorderOpenDrawer() {
  const loupe = document.querySelector(".stack-loupe");
  if (!loupe || !openLoupeG) return;
  if (frameDragLive) {
    drawerRepaintWaiting = true; // after the release (#318)
    return;
  }
  const panel = loupe.querySelector(".frame-panel");
  if (!panel) return;
  settleDrawerOrder(); // ranks arrived, a filter or a sort changed: sort afresh
  const gd = displayedStack();
  const scrollEl = loupe.querySelector(".loupe-scroll");
  const st = scrollEl ? scrollEl.scrollTop : 0;
  const newPanel = drawerRender(loupe, gd);
  wireFrameFigures(gd, newPanel);
  probeDrawerAspects(newPanel);
  layoutDrawer();
  if (scrollEl) scrollEl.scrollTop = st;
  // At level 3 the frame on show keeps its place in the column: a third of the way down, as when it opened (#741, #730).
  if (previewViewIsOpen()) scrollFrameColumnTo(previewView.path, PV_FRAME_FRAC);
}

// Subscribe once: the backend publishes quality/ranked when a collection's scores
// are ready (app/src-tauri/src/library_cmds.rs). Bus-triggered ranking.
if (window.Bus) window.Bus.on("quality/ranked", (p) => {
  if (!p || !p.collection) return;
  if (p.frames) qualityPartial(p.collection, p.frames);
  else if (p.done) qualityDone(p.collection);
  else refreshRanking(p.collection);
});
// A library walk ended (#324): one notice with the count, and the lists show what it found.
if (window.Bus) window.Bus.on("library/collections.found", (p) => {
  if (!p) return;
  const n = Number(p.count) || 0;
  if (n > 0 || p.cancelled) showKeyHint(`${p.cancelled ? "Stopped after finding" : "Found"} ${n} collection${n === 1 ? "" : "s"} in ${p.root}`);
  if (n > 0) {
    const view = activeViewName();
    if (view === "home") showHome();
    else if (view === "library" && !openCollection) renderLibraryRoot();
  }
});
// The raw check (library_cmds.rs spawn_raw_check) judged more frames on their
// raw: re-read the open collection's scores. ensureQuality skips a pass already
// in flight.
if (window.Bus) window.Bus.on("quality/stale", (p) => {
  if (p && openCollection && openCollection.path === p.collection) ensureQuality(p.collection);
});

/// The stack Ctrl+Right (dir 1) or Ctrl+Left (dir -1) goes to from `fromKey`: the next one in the grid's order, among
/// the ones the filter shows (the current one need not be shown), or null at the end (#657).
function neighbourStack(fromKey, dir) {
  const order = groupings.map((g) => g.key);
  const at = order.indexOf(fromKey);
  const shown = visibleStacks(groupings, flagFilter);
  const after = (g) => (dir > 0 ? order.indexOf(g.key) > at : order.indexOf(g.key) < at);
  const candidates = shown.filter(after);
  return (dir > 0 ? candidates[0] : candidates[candidates.length - 1]) || null;
}

/// The screen follows a move the store made under a flag filter (#783; the rule is in ui/state/reconcile.js): a flag took the cursor's photo
/// out of the filter, so the next photo has the cursor (and the preview and the full picture), or took the last passing photo out of the
/// open stack, so the next stack is open on its first photo, in the same view. Only what the screen does not already show is done: a switch
/// the user made has set the drawer's key (or `switchTarget`) already.
SL.render((next, prev) => {
  const L = next.view.library, P = prev.view.library;
  if (L.flagFilter === "all" && P.flagFilter === "all") return;
  if (L.stack === P.stack && L.photo === P.photo && L.full === P.full) return;
  if (!onScreen("library")) return;
  const drawn = document.querySelector(".stack-loupe:not(.leaving)");
  if (P.stack && L.stack !== P.stack) {
    if (!drawn) return;
    if (!L.stack) {
      // no stack has a photo that passes: back to the grid, which says so
      if (fullViewIsOpen()) fullViewClose(false);
      closeLoupe();
      renderCollectionLive();
      return;
    }
    if (switchTarget === L.stack || drawn.dataset.key === L.stack) return; // the screen is there, or on its way
    const target = groupings.find((x) => x.key === L.stack);
    if (!target) return;
    if (fullViewIsOpen()) {
      // the drawer behind is switched at once, then full-view opens on the photo it landed on (Back returns to this stack)
      const fromPreview = !!(P.full && P.full.fromPreview);
      fullViewClose(false);
      expandStack(target, null, { focus: "first", instant: true, select: true });
      if (L.photo) fullViewOpen(L.photo, target, { fromPreview });
      return;
    }
    switchStack(target, drawn, { focus: "first", preview: L.level === 3, select: true, winnow: !!P.winnow.on });
    return;
  }
  // the same stack: the cursor moved to the next photo (Winnow shows the page that holds it)
  if (L.photo !== P.photo) {
    previewViewFollow();
    if (winnowOn()) winnowShowFocus();
  }
  if (fullViewIsOpen()) fullViewFollow();
});

/// Say that Ctrl+Right or Ctrl+Left has nowhere to go: in the drawer's header, and as a hint.
function sayStackEnd(dir) {
  const text = dir > 0 ? "Last stack" : "First stack";
  showKeyHint(text);
  const sub = document.querySelector(".stack-loupe:not(.leaving) .loupe-sub");
  if (!sub) return;
  const was = sub.innerHTML;
  sub.textContent = text.toLowerCase();
  setTimeout(() => { if (sub.isConnected && sub.textContent === text.toLowerCase()) sub.innerHTML = was; }, 1500);
}

/// Ctrl+Right / Ctrl+Left: to the next / previous stack from the drawer, preview-view or full-view (#657). The drawer
/// switches in place as a click on the stack would; the photo it lands on is the first (next) or the last (previous),
/// and preview-view and full-view show it.
function goToStack(dir) {
  if (shortlistViewOpen()) return; // the shortlist is one list: there is no neighbouring stack (#839)
  const current = switchTarget || (fullViewIsOpen() ? fullView.g.key : openGrouping);
  if (!current) return;
  const target = neighbourStack(current, dir);
  if (!target) return void sayStackEnd(dir);
  const focus = dir > 0 ? "first" : "last";
  const prev = document.querySelector(".stack-loupe:not(.leaving)");
  if (fullViewIsOpen()) {
    // the drawer behind is switched at once (no fade, nothing to see), then full-view opens on the photo it landed on
    // there, so Back returns to this stack's drawer
    fullViewClose(false);
    const keep = { focus, instant: true };
    expandStack(target, null, keep);
    const shown = loupeFrames.filter((f) => !isIgnored(f) && framePasses(f.path));
    const photo = focus === "last" ? shown[shown.length - 1] : shown[0];
    if (photo) fullViewOpen(photo.path, target);
    return;
  }
  if (!prev) return;
  switchStack(target, prev, { focus, preview: previewViewIsOpen() });
}

// The keys: the keymap's (Settings > Keyboard rebinds them). Capture phase, before the drawer's own arrow handling.
// In a text field Ctrl+arrows keep their word-jump meaning.
window.addEventListener(
  "keydown",
  (e) => {
    if (e.target && e.target.matches && e.target.matches("input, textarea, select, [contenteditable]")) return;
    const act = keyAction(e);
    if (act !== "nextStack" && act !== "prevStack") return;
    if (!onScreen("library")) return;
    if (!(stackOpen() || fullViewIsOpen())) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    goToStack(act === "nextStack" ? 1 : -1); // (it does nothing in the Shortlist view, #839)
  },
  true
);

// ------------------------------------------------------------------ copy the photo (#682)
// Ctrl+C on the photo that is on the screen puts it on the clipboard, as Storylight shows it (edits and crop), 2560 px
// on the long edge, as a bitmap and a PNG: `photo_clipboard_set`. One photo only; text keeps its own copy.

/// The photo Ctrl+C means on the screen that is showing: `{ path }`, `{ many: true }` for several selected, or `{}`
/// when nothing is there to copy.
function photoToCopy() {
  if (onScreen("develop")) return currentDevelopPath ? { path: currentDevelopPath, develop: true } : {};
  if (onScreen("analysis")) {
    const f = typeof developContext !== "undefined" && developContext ? developContext.frames[developContext.index] : null;
    return f ? { path: f.path } : {};
  }
  if (!onScreen("library")) return {};
  if (fullViewIsOpen()) return { path: fullView.frames[fullView.index].path };
  if (previewViewIsOpen()) return { path: previewView.path };
  if (stackOpen()) {
    // the drawer: the one selected frame, or the cursor's when nothing is selected
    const sel = [...frameSelection];
    if (sel.length > 1) return { many: true };
    const frame = loupeFrames.find((f) => f.filename === (sel[0] || focusFile));
    return frame ? { path: frame.path } : {};
  }
  // the collection: one selected photo, or one selected stack (the picture on its tile)
  const keys = [...selectedGroupings];
  if (keys.length > 1) return { many: true };
  const g = keys.length ? groupings.find((x) => x.key === keys[0]) : null;
  if (!g || !g.frames.length) return {};
  const sheets = stackCardSheets(g);
  return sheets.length ? { path: sheets[sheets.length - 1] } : {};
}

/// Copy `path`'s picture to the clipboard, with a toast for each stage.
async function copyPhotoToClipboard({ path, develop }) {
  showKeyHint("Copying\u2026");
  try {
    // an edit still waiting for its save (the 400 ms delay) belongs in the copy
    if (develop && typeof flushDevelopSave === "function") {
      flushDevelopSave();
      await writesSettled(path);
    }
    const r = await invoke("photo_clipboard_set", { path });
    showKeyHint(`Copied to the clipboard (${Math.max(r.width, r.height)} px, with edits)`);
  } catch (e) {
    showKeyHint(`Couldn't copy: ${String(e).replace(/^Error: /, "")}`);
    slog(`copy to the clipboard failed: ${e}`, "warn");
  }
}

/// Is Ctrl+C meant for text? In a field, or with some text selected on the page, the browser's copy keeps the key.
function textOwnsCopy(e) {
  if (e.target && e.target.matches && e.target.matches("input, textarea, select, [contenteditable]")) return true;
  const sel = window.getSelection && window.getSelection();
  return !!sel && !sel.isCollapsed && String(sel).length > 0;
}

window.addEventListener(
  "keydown",
  (e) => {
    if (keymapCapture) return; // the keyboard editor is listening for a key: it takes this one
    if (keyAction(e) !== "photoCopy") return;
    if (textOwnsCopy(e)) return;
    const what = photoToCopy();
    if (what.many) {
      e.preventDefault();
      return void showKeyHint("Select one photo to copy");
    }
    if (!what.path) return; // nothing here to copy: the key is the page's
    e.preventDefault();
    copyPhotoToClipboard(what);
  },
  true
);

/// A switch's number: a click on another stack while one is fading goes to the newest.
// loose: a timer or a request token: bookkeeping for one async job, not state
let switchSeq = 0;
/// The stack a switch in progress is going to (a second click on it does nothing).
// loose: a timer or a request token: bookkeeping for one async job, not state
let switchTarget = null;
/// When the last switch began: a double-click on a stack is a click (which switches) and then a dblclick (which opens,
/// or closes the stack that is open); the second half must not close what the first just opened.
// loose: a timer or a request token: bookkeeping for one async job, not state
let lastSwitchAt = -1e9;
const SWITCH_OUT_MS = 150;
const SWITCH_IN_MS = 200;

/// The drawer is open on another stack: fade its photos out, then (the header changing while they are out) put the
/// new stack in the same drawer at the same height and fade its photos in once its first tiles have loaded.
function switchStack(g, prev, extra) {
  const mine = ++switchSeq;
  switchTarget = g.key;
  lastSwitchAt = performance.now();
  const out = prev.querySelector(".loupe-scroll");
  if (out) {
    out.style.transition = `opacity ${SWITCH_OUT_MS}ms ease`;
    out.style.opacity = "0";
  }
  setTimeout(() => {
    if (mine !== switchSeq) return; // a newer click took over, or the drawer was closed
    const now = document.querySelector(".stack-loupe:not(.leaving)");
    if (!now) return;
    const keep = { ...(extra || {}) };
    switchTarget = null;
    expandStack(g, null, keep);
  }, SWITCH_OUT_MS);
}

// The entry of a stack's photos (#886): each photo that lands on screen flies from the box of the card that was clicked to its own tile, a few
// at a time. The drawer itself no longer slides in from the right (that read as the photos coming from the right): it fades in.
const ENTRY_MAX = 36; // photos that fly: the rest are just there
const ENTRY_STAGGER_MS = 16; // the start of each photo after the one before it
const ENTRY_STAGGERED = 10; // ...up to this many in a row, so the last one starts about 160 ms in
const ENTRY_MS = SC_SLIDE_MS + 70;

/// The box the photos fly out from: the clicked stack's card (`stackEl`, or the card of stack `g` while it is on screen), else where the pointer is
/// when the open was a click, else `{ edge: true }` (the drawer's own left edge). Taken before the stack column forms and moves the cards.
/// `null` when motion is reduced: nothing flies.
function entryOrigin(g, stackEl) {
  if (prefersReducedMotion()) return null;
  const el = stackEl && stackEl.isConnected ? stackEl : document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"] .stack`);
  if (el) {
    const r = el.getBoundingClientRect();
    if (r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < window.innerHeight && r.right > 0 && r.left < window.innerWidth) {
      return { left: r.left, top: r.top, width: r.width, height: r.height };
    }
  }
  const ev = window.event; // the click that is being handled, if there is one
  if (ev && typeof ev.clientX === "number" && /click|pointer|mouse/.test(ev.type || "")) return { left: ev.clientX - 30, top: ev.clientY - 30, width: 60, height: 60 };
  return { edge: true };
}

/// Fly each on-screen photo of the new drawer from the box `from` to its tile. A ghost of the tile's picture does the flying (the drawer's scroll box
/// would cut a tile off at its edge); the real tile waits, hidden, until its ghost lands.
function flyFramesFrom(loupe, from) {
  const scroll = loupe.querySelector(".loupe-scroll");
  if (!scroll) return;
  const box = scroll.getBoundingClientRect();
  const lr = loupe.getBoundingClientRect();
  const o = from.edge ? { left: lr.left - 30, top: lr.top + lr.height / 3, width: 60, height: 60 } : from;
  const ox = o.left + o.width / 2;
  const oy = o.top + o.height / 2;
  let n = 0;
  for (const fig of loupe.querySelectorAll(".frame-grid figure")) {
    if (n >= ENTRY_MAX) break;
    if (fig.classList.contains("filtered-out") || fig.classList.contains("winnow-off")) continue;
    const img = fig.querySelector("img");
    const r = (img || fig).getBoundingClientRect();
    if (!(r.width > 0) || !(r.height > 0) || r.bottom < box.top || r.top > box.bottom) continue;
    const ghost = document.createElement("div");
    ghost.className = "entry-ghost";
    const src = img && (img.currentSrc || img.getAttribute("src"));
    if (src) ghost.style.backgroundImage = `url("${src}")`;
    Object.assign(ghost.style, { left: `${r.left}px`, top: `${r.top}px`, width: `${r.width}px`, height: `${r.height}px` });
    document.body.appendChild(ghost);
    const s = Math.max(0.05, Math.min(o.width / r.width, o.height / r.height));
    const dx = ox - (r.left + r.width / 2);
    const dy = oy - (r.top + r.height / 2);
    fig.style.visibility = "hidden";
    const land = () => {
      fig.style.visibility = "";
      ghost.remove();
    };
    const a = ghost.animate(
      [{ transform: `translate(${dx}px, ${dy}px) scale(${s})`, opacity: 0 }, { opacity: 1, offset: 0.3 }, { transform: "none", opacity: 1 }],
      { duration: ENTRY_MS, delay: Math.min(n, ENTRY_STAGGERED) * ENTRY_STAGGER_MS, easing: "cubic-bezier(.22,.7,.3,1)", fill: "backwards" }
    );
    a.onfinish = land;
    a.oncancel = land;
    setTimeout(land, ENTRY_MS + ENTRY_STAGGERED * ENTRY_STAGGER_MS + 400); // a frame that never reports its end still lands
    n++;
  }
}

function expandStack(g0, stackEl, keep) {
  // The real stack, whatever reduced one the tile was drawn from (#591).
  const g = groupings.find((x) => x.key === g0.key) || g0;
  const synth = isShortlistStack(g); // the Shortlist view (#839): the same drawer on the derived stack, which is none of the real ones
  if (!synth) shortlistViewPending = null; // the user opened a stack: a remembered Shortlist view no longer opens by itself
  const prev = document.querySelector(".stack-loupe:not(.leaving)");
  // opening one (not closing the open one) is a click for the event log (#818)
  if (!keep && !(openGrouping === g.key && prev)) EvLog.click("open.stack", { path: openCollection ? openCollection.path : undefined, n: (g.frames || []).length });
  // Clicking the stack that is already open closes it.
  if (!keep && openGrouping === g.key && prev) {
    if (performance.now() - lastSwitchAt < 700) return; // the other half of a double-click that just switched to it
    closeLoupe();
    return;
  }
  // Another stack is open: the drawer stays and changes its contents (#655).
  if (!keep && prev && openGrouping) {
    // preview-view stays open (level 3) on the new stack's first photo; at level 2 it stays closed (#705)
    if (switchTarget !== g.key) switchStack(g, prev, previewViewIsOpen() ? { preview: true, focus: "first" } : undefined);
    return;
  }
  removeLoupe(true);
  openGrouping = g.key;
  // A stack that is not among the open collection's (one built outside the scan: a lone photo's) is put there, so the open stack is always the store's.
  if (!openLoupeG) SL.dispatch({ type: "fact/stack.put", stack: g });
  sortKeys.stack = keep && keep.sort ? keep.sort : SORT_DEFAULTS.stack; // a stack opens picks first (Back from Develop: the order the user left, #850)
  publishOpenStack();
  // Best-of-stack: render the stack best-first when scores exist (trophy + order
  // appear on the open after scoring completes). g stays in canonical capture
  // order; gd is the re-ordered view used for rendering + selection.
  settleDrawerOrder();
  const gd = displayedStack();
  frameSelection = new Set();
  frameAnchor = null;
  // Ctrl+Left arrives on the previous stack's LAST photo (the ones the filter hides do not count), Ctrl+Right and a
  // plain open on the first (#657)
  const shownFrames = gd.frames.filter((f) => !isIgnored(f) && framePasses(f.path));
  const landOn = keep && keep.file ? shownFrames.find((f) => f.filename === keep.file) || shownFrames[0] : keep && keep.focus === "last" ? shownFrames[shownFrames.length - 1] : shownFrames[0]; // keep.file: the palette went to this photo of another stack (#851)
  focusFile = landOn ? landOn.filename : gd.frames[0] ? gd.frames[0].filename : null;
  if (keep && keep.select && landOn) frameSelection = new Set([landOn.filename]); // a flag emptied the last stack: the landing photo is selected alone (#783)
  noteStackFocus(); // the frame it opens on is the likeliest Edit
  const entryFrom = keep ? null : entryOrigin(g, stackEl); // where the photos fly out from (#886): taken now, before the column makes the cards move

  if (!synth) markOpenStack(g.key);
  applyBodyClasses();
  if (synth) enterShortlistColumn(); // no cards in the column: the drawer is the page
  else enterStackColumn(); // level 2: the cards shrink into the column as the drawer slides in (a switch keeps it)

  const title = g.name || timeRange(g.start, g.end);
  slog(`open stack: ${title} (${g.count} frames)`);
  setWindowTitle(openCollection.name, title); // the stack is part of where you are (#586)
  $("library-crumbs").innerHTML =
    `<button id="crumb-catalog">Library</button><span>›</span>` +
    `<button id="crumb-coll">${esc(openCollection.name)}</button><span>›</span>` +
    `<span>${esc(title)}</span>`;
  $("crumb-catalog").onclick = () => { closeLoupe(); renderLibraryRoot(); };
  $("crumb-coll").onclick = () => closeLoupeByUser();

  const loupe = document.createElement("div");
  loupe.dataset.key = g.key; // which stack this drawer shows (the store's open stack is compared with it)
  // a switch puts the new stack in the drawer as it was: no slide in, the same height, the photos faded in below
  loupe.className = keep ? "stack-loupe" : "stack-loupe entering";
  loupe.innerHTML = `
    <header class="loupe-head">
      <!-- STYLE.md "Screen layout": name row (the close button right-aligned on it, at the header's edge), then
           metadata, then actions | secondary actions. Only Winnow's pages follow the right-most photo (alignDrawerChrome). -->
      <div class="loupe-row loupe-collrow"><button type="button" class="loupe-coll" title="Back to the collection (Esc)">${esc(openCollection.name)}</button><span>›</span></div>
      <div class="loupe-row loupe-namerow">
        ${synth
          ? `<h2 class="loupe-title" title="The photos you put on this collection's shortlist">${esc(title)}</h2>`
          : `<h2 class="loupe-title" title="Click to name this stack">${esc(title)}</h2>
        <button class="icon-btn loupe-rename" title="Rename this stack">✎</button>`}
        <span style="flex:1"></span>
        <button class="icon-btn" data-act="back" title="${previewViewIsOpen() ? "Expand: close the photo (Esc)" : "Close the stack (Esc)"}"><span class="hb-x">✕</span><span class="hb-exp">${maskIcon('<path d="M6 6l6 6-6 6M13 6l6 6-6 6"/>')}</span></button>
      </div>
      <div class="loupe-row loupe-meta">
        <span class="loupe-line"><span class="loupe-sub">${loupeSubText(g)}</span><span class="flag-legend">${flagLegendHtml()}</span></span>
        <span style="flex:1"></span>
        <span class="sel-count" data-sel-count></span>
      </div>
      <div class="loupe-row loupe-actions">
        ${synth
          ? `${headerMenuHtml("sort-shortlist", "Sort", "sort", sortCardHtml("shortlist", sortKeys.collection))}
        ${headerMenuHtml("filter-shortlist", "Filter", "filter", filterCardHtml(FILTER_LETTERS[flagFilter] || flagFilter, flagCounts()))}
        ${headerMenuHtml("view-stack", "View", "view", collectionViewCardHtml({ view: "shortlist", shortlisted: g.frames.length, name: "view-collection-drawer" }) + '<div class="hsep"></div>' + viewCardHtml({ size: loupeSize, modes: false }))}`
          : `${headerMenuHtml("sort-stack", "Sort", "sort", sortCardHtml("stack", sortKeys.stack))}
        ${headerMenuHtml("view-stack", "View", "view", viewCardHtml({ size: loupeSize, winnow: winnowState.on }))}
        <span style="flex:1"></span>
        ${headerMenuHtml("stack-utilities", "Utilities", "utilities", stackUtilitiesCardHtml(g))}`}
      </div>
    </header>
    <div class="loupe-scroll"></div>
    <footer class="loupe-foot" hidden><span class="winnow-nav" hidden></span></footer>
    <div class="wv-counts" hidden></div>
    <div class="wv-top" hidden></div>`;
  document.getElementById("view-library").appendChild(loupe);
  drawerRender(loupe, gd);
  winnowMount(loupe, g); // (not for the Shortlist view: it has no Winnow, winnowMount only turns it off)
  if (keep && !keep.instant) {
    // the new photos start faded out; they fade in once the first screenful of tiles has loaded
    const scroll = loupe.querySelector(".loupe-scroll");
    if (scroll) scroll.style.opacity = "0";
    const mineIn = switchSeq;
    const shown = [...loupe.querySelectorAll("figure img")].slice(0, 24).filter((im) => !im.complete);
    const loaded = Promise.all(shown.map((im) => new Promise((r) => { im.addEventListener("load", r, { once: true }); im.addEventListener("error", r, { once: true }); })));
    Promise.race([loaded, new Promise((r) => setTimeout(r, 700))]).then(() => {
      if (mineIn !== switchSeq || !loupe.isConnected || !scroll) return;
      scroll.style.opacity = "";
      // an animation, not a transition: the element was inserted a moment ago, and a transition from a style that
      // was never drawn does not always start
      scroll.animate([{ opacity: 0 }, { opacity: 1 }], { duration: SWITCH_IN_MS, easing: "ease" });
    });
  }

  const panel = loupe.querySelector(".frame-panel");
  // the close button goes out one level: preview-view first (level 3 to 2), then the drawer (2 to 1)
  loupe.querySelector(".loupe-coll").onclick = () => closeLoupeByUser();
  loupe.querySelector('[data-act="back"]').onclick = () => (previewViewIsOpen() ? previewViewClose() : closeLoupeByUser());
  wireHeaderMenus(loupe);
  if (synth) {
    // the Shortlist view's Sort is the collection's, and so is its Filter (a Filter that hides photos says so in the header)
    loupe.querySelector("#card-sort-shortlist").onchange = (e) => e.target.dataset.sort && setSortKey("collection", e.target.dataset.sort);
    loupe.querySelector("#card-filter-shortlist").onchange = () => {
      const letters = [...loupe.querySelector("#card-filter-shortlist").querySelectorAll("input:checked")].map((i) => i.dataset.flag).join("");
      setFlagFilter(filterForLetters(letters));
    };
  } else {
    loupe.querySelector("#card-sort-stack").onchange = (e) => e.target.dataset.sort && setSortKey("stack", e.target.dataset.sort);
  }
  // the View card (#808): Size sets the photos' size, Grid / Winnow the layout (the W key and the card agree: paintViewCard)
  loupe.querySelector("#card-view-stack").onchange = (e) => {
    const t = e.target;
    if (t.dataset.viewSize) setLoupeSize(t.dataset.viewSize);
    else if (t.dataset.viewMode) {
      closeHeaderMenus();
      winnowToggle(t.dataset.viewMode === "winnow");
    }
  };
  paintViewCard();
  // Click the title to name/rename the stack — the same act as on the grid.
  // (the Shortlist view's title is not a stack's name: nothing to rename, no Utilities card with Auto fix of the whole stack or Dissolve)
  if (!synth) {
  loupe.querySelector(".loupe-title").onclick = () => beginLoupeRename(g, loupe);
  loupe.querySelector(".loupe-rename").onclick = () => {
    if (loupe.querySelector(".loupe-title")) beginLoupeRename(g, loupe);
  };
  // Auto fix (#71) from the drawer: the whole stack pooled, or the selected frames one by one, at the strength beside them
  const afs = loupe.querySelector('[data-util="auto-strength"]');
  afs.oninput = () => {
    setAutoFixStrength(Number(afs.value));
    loupe.querySelector('[data-util="auto-strength-out"]').textContent = `${autoFixStrength}%`;
  };
  loupe.querySelector('[data-act="auto-stack"]').onclick = () => {
    closeHeaderMenus();
    const paths = (g.frames || []).map((f) => f.path);
    autoRun(paths, paths.length > 1, "drawer");
  };
  loupe.querySelector('[data-act="auto-selected"]').onclick = () => {
    closeHeaderMenus();
    if (!frameSelection.size) return showKeyHint("Select some frames of the stack to run Auto fix on, or use Auto fix: whole stack.");
    autoRun(selectedFramePaths(), false, "drawer"); // the paths: the Set holds file names, and the request wants paths
  };
  const dissolve = loupe.querySelector('[data-act="dissolve"]');
  if (dissolve) {                   // a kept stack and an automatic one both have a uuid
    dissolve.onclick = async () => {
      closeHeaderMenus();
      // Delete the stack; its frames become single photos and stay that way
      // (grouping does not take them back). One Ctrl+Z restores the stack.
      // stackUpdate re-renders, which tears the loupe down.
      try {
        await stackUpdate({ uuid: g.uuid, images: null });
      } catch (e) {
        alert(`Could not dissolve this stack: ${e}`);
      }
    };
  }
  } // !synth
  wireFrameFigures(gd, panel);
  probeDrawerAspects(panel); // learn each frame's true aspect from its thumbnail
  layoutDrawer(); // initial justified layout (defaults until aspects load)
  if (entryFrom) flyFramesFrom(loupe, entryFrom); // the photos fly out of the clicked card to their tiles (#886)
  paintQualityBadges(); // show sharpness marks if the pass has already run
  paintTrophy(panel); // crown the best-of-stack frame if scores exist
  // Score in the background if this collection isn't scored yet, so the trophy +
  // best-first order appear "by default" without the Check-sharpness click
  // (idempotent + cached; paints when the pass finishes).
  if (!Object.keys(qualityScores).length) ensureQuality(openCollection.path);

  scrollColumnToOpenStack(); // the open stack's card in view in the column, on a fresh open and after each switch
  if (keep && keep.focus) {
    // the photo it landed on is the one shown focused, in view; preview-view, if it was showing, shows it (#657)
    paintFrameSelection(panel);
    const fig = panel.querySelector(`figure[data-file="${CSS.escape(focusFile || "")}"]`);
    if (fig) fig.scrollIntoView({ block: "nearest" });
    const landed = loupeFrames.find((f) => f.filename === focusFile);
    if (keep.preview && landed) previewViewOpen(landed.path, g);
    if (keep.winnow) winnowToggle(true); // Winnow stays on, on its first page (#783)
  }
  // the drawer slides in from the right (its `entering` class comes off a frame later)
  requestAnimationFrame(() => loupe.classList.remove("entering"));
}

// --- pick / reject flags ------------------------------------------------

const flagOf = (path) => SL.flagOf(path);
/// A photo's flag in words, as Develop's Info card shows it.
const flagWord = (path) => ({ 1: "pick", "-1": "reject" })[flagOf(path)] || "none";

// --- the flag filter (#82) ----------------------------------------------
// Flags persisted but paid off nowhere: you could mark a reject and still had
// to look at it. This is the payoff — the cull loop's missing half.
//
// It filters by HIDING, never by re-rendering. Rebuilding the grid would
// discard every in-flight thumbnail load, which is the exact failure
// @docs/async.md records from 2026-08-09 ("a wall of blank tiles"), and it
// would also drop the selection. So the filter only toggles a class.
//
// Session state, not persisted: a filter you forgot you left on is a bug
// report ("half my photos are missing"), and re-applying it is one click.
/// The filter is a set of flags to show, any of pick (p), unflagged (u), reject (r) (#592, #642).
/// The three buttons are presets of it; the palette's /show can ask for the others. It is
/// kept as the letters of its flags, with the presets under their button names.
const FILTER_LETTERS = { all: "pur", picks: "p", keep: "pu" };
/// The Filter card's Shortlisted box (#839) is one more letter, "s", after the flags: "ps" shows the shortlisted photos that are picked, "purs"
/// all the shortlisted photos whatever their flag, "s" none (no flag chosen), no "s" the shortlist does not narrow anything. It narrows
/// the flag choice (AND), it never widens it.
const filterParts = (filter) => {
  const l = String(FILTER_LETTERS[filter] || filter);
  return { flags: l.replace(/s/g, ""), shortlisted: l.includes("s") };
};
/// Is no flag chosen (nothing shown)? The empty filter lasts seconds (below); with Shortlisted on it is "s".
const emptyFlagFilter = (filter) => filter === "" || filter === "s";
// `flagFilter` is an accessor over view.library.flagFilter (ui/state/page.js), "all" to start
const filterOn = () => flagFilter !== "all";

/// The filter for these letters ("pur" = everything): a button's name when one matches.
const filterForLetters = (letters) => {
  const l = ["p", "u", "r"].filter((c) => String(letters).replace(/n/g, "u").includes(c)).join(""); // "" = no flag chosen: nothing is shown
  if (String(letters).includes("s")) return l + "s"; // Shortlisted narrows whatever the flags are (#839)
  return Object.keys(FILTER_LETTERS).find((k) => FILTER_LETTERS[k] === l) || l;
};

/// How many photos of the whole collection carry each flag, and how many are shortlisted `s` (the Filter card's counts: not what the filter shows).
function flagCounts() {
  const n = { p: 0, u: 0, r: 0, s: 0 };
  for (const g of groupings) {
    for (const f of g.frames || []) {
      const v = flagOf(f.path);
      n[v === 1 ? "p" : v === -1 ? "r" : "u"]++;
      if (shortlistedOf(f.path)) n.s++;
    }
  }
  return n;
}

/// Does one frame survive `filter`?
const framePassesFilter = (filter, path) => {
  if (filter === "all") return true;
  const { flags, shortlisted } = filterParts(filter);
  if (shortlisted && !shortlistedOf(path)) return false;
  const f = flagOf(path);
  return flags.includes(f === 1 ? "p" : f === -1 ? "r" : "u");
};

/// The stacks the screen renders under `filter` (#591): each reduced to the frames
/// that pass, with `hidden` = how many were dropped; a stack with no passing frame is
/// left out; with the filter off the list comes back as it is. A reduced stack keeps its
/// real key, uuid and everything else, so every action still addresses the real stack
/// (look it up in `groupings` by key); the renderers draw what they are given and do
/// not know a filter exists, apart from printing "N hidden". The cover is the ranked
/// winner of the frames that pass, so a rejected cover is never shown under a filter
/// (display only: nothing saved changes).
function visibleStacks(list, filter = flagFilter) {
  return sortStacks(filterStacks(list, filter), sortKeys.collection, flagOf);
}
/// The reduced copy of a stack that a filter made, remembered per stack: while the frames that pass are the same, the copy is the same object, so a
/// card drawn from it keeps its template (cardMemo compares the stack by identity).
// loose: a cache of backend answers, rebuilt when asked: not view or data
const filteredStacks = new WeakMap();
function filterStacks(list, filter) {
  if (filter === "all") return list;
  const out = [];
  for (const g of list) {
    const frames = (g.frames || []).filter((f) => framePassesFilter(filter, f.path));
    if (!frames.length) continue;
    if (frames.length === g.frames.length) {
      out.push(g);
      continue;
    }
    const prev = filteredStacks.get(g);
    if (prev && prev.filter === filter && prev.frames.length === frames.length && prev.frames.every((f, i) => f === frames[i])) {
      out.push(prev.out);
      continue;
    }
    const made = Object.assign({}, g, { frames, count: frames.length, hidden: g.frames.length - frames.length });
    filteredStacks.set(g, { filter, frames, out: made });
    out.push(made);
  }
  return out;
}

/// Does one frame survive the current filter?
const framePasses = (path) => framePassesFilter(flagFilter, path);

// The EMPTY filter (nothing ticked) lasts EMPTY_FILTER_SECONDS and then everything is ticked again (#784, JW: "let a 'nothing selected' filter
// apply for seven seconds ... that way if a user really does want to switch from A to B they will have plenty of time"). Ticking any box cancels it.
// loose: a tuning constant that a test shortens
let EMPTY_FILTER_SECONDS = 7;
// loose: the empty filter's countdown (its timer and the seconds left): mechanics, the empty filter itself is view state
let emptyFilter = null;
function stopEmptyFilter() {
  if (emptyFilter) clearInterval(emptyFilter.timer);
  emptyFilter = null;
  document.getElementById("library-body")?.style.removeProperty("--empty-secs");
}
function startEmptyFilter() {
  stopEmptyFilter();
  const state = { left: EMPTY_FILTER_SECONDS, timer: 0 };
  emptyFilter = state;
  const paint = () => document.getElementById("library-body")?.style.setProperty("--empty-secs", `"${state.left}"`);
  paint();
  state.timer = setInterval(() => {
    state.left -= 1;
    if (state.left > 0) return paint();
    stopEmptyFilter();
    if (!emptyFlagFilter(flagFilter)) return;
    const back = flagFilter === "s" ? "purs" : "all"; // every flag ticked again; a Shortlisted box that was ticked stays ticked
    if (openCollection) setFlagFilter(back);
    else flagFilter = back;
  }, 1000);
}

function setFlagFilter(v) {
  flagFilter = v;
  if (emptyFlagFilter(v)) startEmptyFilter();
  else stopEmptyFilter();
  // The grid is drawn from the stacks that pass; so is an open drawer (#591).
  renderCollectionLive(stackOpen());
  reorderOpenDrawer();
  applyFlagFilter();
  slog(`flag filter: ${FILTER_LETTERS[v] || v}`);
}

/// Apply the current filter to whatever is on screen — the collection grid and
/// any open drawer. Called after every flag change so a frame you just rejected
/// leaves the view immediately when rejects are filtered out.
function applyFlagFilter() {
  // The header and an open drawer say what is shown, not what is there (#591).
  paintShownCount();
  if (openLoupeG) {
    const sub = document.querySelector(".stack-loupe .loupe-sub");
    if (sub) sub.textContent = loupeSubText(openLoupeG);
  }
  const empty = document.querySelector("#library-body");
  if (empty) {
    const anyVisible = !!empty.querySelector(".grouping");
    empty.classList.toggle("all-filtered", !anyVisible && filterOn());
    empty.classList.toggle("no-flags", emptyFlagFilter(flagFilter)); // nothing chosen: the empty state says so (index.html)
  }
  paintFilterCounts(flagCounts()); // a flag changed (or a stack arrived): the card's counts follow
  paintCollectionViewCard(); // ...and the View card's shortlist count (#839)
  const slCard = document.getElementById("card-filter-shortlist"); // the Shortlist view's own Filter card follows the filter, whoever changed it
  if (slCard) {
    const letters = FILTER_LETTERS[flagFilter] || flagFilter;
    slCard.querySelectorAll("input[data-flag]").forEach((i) => (i.checked = String(letters).includes(i.dataset.flag)));
  }
}

/// The collection header's photo count: "312 of 1797 photos shown" while a filter is
/// on, the plain count otherwise (#591).
/// The header's photo count, as shown. While an import is filling the collection that cell is the
/// import's own status (#import-status, kept by paintImportStatus), which a count must not replace.
function paintShownCount() {
  const photosEl = document.querySelector(".collection-head .event-meta span:nth-child(2)");
  if (photosEl && !photosEl.querySelector("#import-status")) photosEl.textContent = shownCountText();
}

function shownCountText() {
  const total = groupings.reduce((n, g) => n + g.frames.length, 0);
  const sl = shortlistCount(); // "· 15 on the shortlist" (#839), only when there is one
  const onList = sl ? ` \u00b7 ${sl} on the shortlist` : "";
  if (!filterOn()) return plural(openCollection && openCollection.count != null ? openCollection.count : total, "photo") + onList;
  const shown = visibleStacks(groupings, flagFilter).reduce((n, g) => n + g.frames.length, 0);
  return `${shown} of ${total} photos shown${onList}`;
}

/// The open drawer's count under the filter: "3 photos \u00b7 9 hidden".
function loupeSubText(g) {
  const v = visibleStacks([g], flagFilter)[0];
  const shown = v ? v.frames.length : 0;
  const hidden = g.frames.length - shown;
  // the Shortlist view's header: "15 on the shortlist", and what a filter hides (#839)
  if (isShortlistStack(g)) return hidden ? `${shown} of ${g.frames.length} on the shortlist \u00b7 ${hidden} hidden` : `${shown} on the shortlist`;
  return `${shown} photo${shown === 1 ? "" : "s"}${hidden ? ` \u00b7 ${hidden} hidden` : ""}`;
}

function paintFlags(panel, { selectionOnly = false } = {}) {
  if (drawerOwnsFigures(panel)) {
    drawerRefresh(panel);
  } else {
    panel.querySelectorAll("figure").forEach((fig) => {
      const f = flagOf(fig.dataset.path);
      fig.classList.toggle("pick", f === 1);
      fig.classList.toggle("reject", f === -1);
      fig.classList.toggle("shortlisted", shortlistedOf(fig.dataset.path) && shortlistMarkShown("stacks"));
      const badge = fig.querySelector(".flag-badge");
      if (badge) badge.textContent = f === 1 ? "⚑" : f === -1 ? "✕" : "";
    });
  }
  paintLabels();
  previewViewPaintFlag(); // the icon under preview-view's photo follows P, X and U at once (#670)
  winnowRefresh(); // pass 2 is the picks: a flag moves a frame in or out of it
  // A change of selection or cursor moves no flag: the filter (a pass over the whole collection) is for flag and filter changes (LIB-110).
  if (selectionOnly) return;
  // Under a filter the drawer holds only the frames that pass: a flag that moves one
  // in or out redraws it (#591).
  if (filterOn() && openLoupeG) {
    const wantNames = drawerFrames(openLoupeG.frames).map((f) => f.filename);
    const want = wantNames.join("|");
    const have = [...panel.querySelectorAll("figure[data-file]")].map((f) => f.dataset.file).join("|");
    if (want !== have) {
      // A photo that left the filter shrinks away and the ones after it slide into the space (#783). The shrinking tile is a CLONE in an
      // overlay (the real figure leaves the list now, so no timer ever removes a node the renderer owns); the slide is the others' FLIP.
      const loupeEl = panel.closest(".stack-loupe");
      const first = loupeEl && !prefersReducedMotion() ? frameRects(loupeEl) : null;
      const leaving = first ? [...panel.querySelectorAll("figure[data-file]")].filter((f) => !wantNames.includes(f.dataset.file)).map((f) => ({ rect: f.getBoundingClientRect(), node: f.cloneNode(true) })) : [];
      reorderOpenDrawer();
      for (const l of leaving) shrinkAway(l.rect, l.node);
      if (first) flipFrom(first, FLAG_SLIDE_MS);
      if (focusFile && !loupeFrames.some((f) => f.filename === focusFile)) focusFile = loupeFrames[0] ? loupeFrames[0].filename : null;
    }
  }
  applyFlagFilter();
}

/// Flag the current target — the frame selection if there is one, else the
/// focused frame — as pick (1), reject (-1) or clear (0), and persist it. `advance` goes on to
/// the next visible frame afterwards, as the arrow key would (the pick-and-next and
/// reject-and-next keys), even when the Auto-advance toggle is off or a batch was flagged.
async function applyFlag(flag, advance = false) {
  const panel = document.querySelector(".stack-loupe .frame-panel");
  if (!panel) return;
  const files = frameSelection.size
    ? [...frameSelection]
    : focusFile
    ? [focusFile]
    : [];
  if (!files.length) return;
  const everyFrame = openLoupeG ? openLoupeG.frames : loupeFrames;
  const byFile = new Map(everyFrame.map((f) => [f.filename, f.path]));
  const paths = withBracketMates(files).map((f) => byFile.get(f)).filter(Boolean);
  flagSet(paths, flag, "flag set");
  slog(`flag ${flag === 1 ? "pick" : flag === -1 ? "reject" : "clear"}: ${paths.length} frame${paths.length === 1 ? "" : "s"}`);
  // Auto-advance (#83): culling a stack becomes P P X P instead of alternating
  // with the arrow keys. Only when exactly ONE frame was flagged, not when the
  // selection is empty — `moveFocus` sets the selection to the focused
  // frame, so after the first advance the selection is never empty again.
  // Flagging a real multi-frame selection is a deliberate batch, and moving the
  // cursor afterwards would be surprising.
  if (advance || (advanceOnFlag() && paths.length === 1)) advanceAfterFlag();
  // A request, not a call: the flag receiver applies it and records it for
  // undo. The optimistic paint above is what you see; the receiver's
  // photo.flag.changed fact confirms it.
}

// --- advance when pressing P and X (#83, #701) ----------------------------
// Off by default: it is exactly wrong when you are re-reviewing your own
// picks, and a cursor that moves when you did not ask is worse than one that
// does not move when you wanted it to. A setting (Settings > Culling), kept
// with the others; the toolbar button it was is gone.
const advanceOnFlag = () => !!(typeof settings !== "undefined" && settings && settings.advance_on_flag === true);

/// The help line under the setting: the keys that always advance, as the keymap has them now. With the default keys it
/// spells the mnemonic, (N)ope and (K)eep.
function advanceHelpText() {
  const key = (act) => keyLabel((KEYMAP[act] || [""])[0] || "");
  const [n, k] = [key("rejectNext"), key("pickNext")];
  const word = (letter, rest) => (letter === rest[0].toUpperCase() ? `(${letter})${rest.slice(1)}` : `${letter} (${rest})`);
  return `Alternately, you can use ${word(n, "Nope")} or ${word(k, "Keep")} to flag and move on.`;
}

/// Step to the next frame that is still VISIBLE. With rejects filtered out,
/// rejecting the focused frame makes it vanish, and every frame between here
/// and the next keeper may be hidden too — landing on one of those would
/// strand the cursor somewhere nobody can see. Stops at the end of the stack
/// rather than rolling into the next one (Lightroom's behaviour, and the stack
/// boundary is the unit you are actually judging).
function advanceAfterFlag() {
  if (!loupeFrames.length || !focusFile) return;
  const i = loupeFrames.findIndex((f) => f.filename === focusFile);
  if (i < 0) return;
  for (let j = i + 1; j < loupeFrames.length; j++) {
    if (framePasses(loupeFrames[j].path)) {
      moveFocus(j - i);
      return;
    }
  }
  // Nothing left below: stay put. The last frame of a stack is a fine place to
  // stop, and it tells you the stack is done.
}

// --- flags on the collection grid (#130) --------------------------------
// Flagging without opening a stack: P/X/U (or the right-click menu) flag every
// frame in the selected stacks/singles. A stack shows an aggregate of its
// members' flags; a single shows its own flag, mirroring the drawer glyphs.


/// Paint each grid card's flag state from flagMap: a single gets ⚑/✕; a stack
/// gets counts of picks/rejects (only the nonzero ones). Cheap — flagMap is
/// already loaded for the whole collection (enterCollection).
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let gridRepainting = false;
function paintGridFlags(onlyKeys) {
  // A SETTLED grid (no scan running, drawn by renderCollection for this collection, so lit's) is drawn from the stacks: what a card says
  // about flags (count badge or flag mark, bar, caption) is part of its template, so the grid is rendered again from the stacks and lit
  // changes only the bindings whose values changed. A flag filter that hides or shows stacks is the same render: cards come and go.
  // While a scan runs the grid is built by the streaming code, which tracks its stacks by their frames (their keys change as they grow),
  // so it keeps the in-place version below.
  const grid = document.querySelector("#library-body > .groupings");
  if (!scanActive && grid && grid.__lit && openCollection && grid.dataset.coll === openCollection.path) {
    renderGridCards(grid, visibleStacks(groupings, flagFilter), onlyKeys || null);
    paintLabels();
    paintStandins(); // covers still on the camera's picture carry the dot (#645)
    paintStale(); // and the spinner while an edited photo's new picture is drawn (#699)
    paintChangeDots(); // and a stack's card shows the "marked for change" dot while any of its photos is marked (#747)
    return;
  }
  paintGridFlagsInPlace(onlyKeys);
}

function paintGridFlagsInPlace(onlyKeys) {
  paintLabels();
  paintStandins(); // covers still on the camera's picture carry the dot (#645)
  paintStale(); // and the spinner while an edited photo's new picture is drawn (#699)
  paintChangeDots(); // and a stack's card shows the "marked for change" dot while any of its photos is marked (#747)
  // What the grid shows is derived from the flags: when a flag (or the filter) changed
  // which frames a tile shows, or which stacks there are, draw the grid again (#591).
  const shown = visibleStacks(groupings, flagFilter);
  const onScreen = new Map([...document.querySelectorAll("#library-body .grouping")].map((n) => [n.dataset.key, n]));
  // Only while a filter is on, or was when the grid was drawn: with it off the grid
  // follows `groupings` through its own paths (streaming partials, edits).
  const filtering = filterOn() || [...onScreen.values()].some((n) => (n.dataset.sig || "0").split("/")[0] !== "0");
  const stale = filtering && (
    shown.some((g) => { const n = onScreen.get(g.key); return n && n.dataset.sig !== undefined && n.dataset.sig !== stackSig(g); }) ||
    (!scanActive && onScreen.size && (shown.length !== onScreen.size || shown.some((g) => !onScreen.has(g.key)))) ||
    (!scanActive && !onScreen.size && shown.length && document.querySelector("#library-body .groupings")));
  if (stale && !gridRepainting) {
    gridRepainting = true;
    try {
      renderCollectionLive(stackOpen());
    } finally {
      gridRepainting = false;
    }
    return;
  }
  const byKey = new Map(shown.map((g) => [g.key, g]));
  document.querySelectorAll("#library-body .grouping").forEach((n) => {
    if (onlyKeys && !onlyKeys.has(n.dataset.key)) return; // a flag change repaints only the cards it is on (the renderer below)
    const g = byKey.get(n.dataset.key);
    const stack = n.querySelector(".stack");
    if (!g || !stack) return;
    const { pick, rej, unflagged } = stackFlagCounts(g);
    if (isStackTile(g)) {
      // A stack: the bar, the corner badge and the caption's counts.
      const badge = stackBadge({ pick, rej, unflagged });
      const count = stack.querySelector(".count");
      if (count) {
        count.textContent = badge.text;
        count.className = `count ${badge.cls}`;
      }
      const bar = n.querySelector(".flag-bar");
      if (bar) bar.innerHTML = stackBarHtml({ pick, rej, unflagged });
      const small = n.querySelector(".grouping-cap small");
      if (small) small.innerHTML = stackMetaHtml(g, { pick, rej, unflagged }, timeRange(g.start, g.end));
      return;
    }
    // A single photo: its flag is the same badge in the same corner as a stack's (#752, JW: "I'm confused about why the X changes from
    // left to right here"): a pick is the green done badge with a flag, a reject the white-on-red cross, an unflagged photo has none.
    let mk = stack.querySelector(":scope > .shortlist-mark"); // its shortlist mark (#839), left of the flag badge
    const wantMark = singleShortlistMarkHtml(g) !== "";
    if (wantMark && !mk) {
      mk = document.createElement("span");
      mk.className = "shortlist-mark";
      mk.title = SHORTLIST_MARK_TITLE;
      stack.appendChild(mk);
    } else if (!wantMark && mk) {
      mk.remove();
    }
    let badge = stack.querySelector(":scope > .count");
    if (!pick && !rej) {
      if (badge) badge.remove();
      return;
    }
    if (!badge) {
      badge = document.createElement("span");
      stack.appendChild(badge);
    }
    badge.textContent = pick ? "\u2691" : "\u2715";
    badge.className = `count ${pick ? "done" : "rejected"}`;
    badge.dataset.single = "1"; // a single's flag, not a stack's count
    badge.title = pick ? "Picked" : "Rejected";
  });
}

/// Flag every frame in the given grouping keys (default: the grid selection) as
/// pick (1), reject (-1) or clear (0), and persist. Optimistic like applyFlag.
async function applyGridFlag(flag, keys) {
  const sel = keys && keys.length ? keys : [...selectedGroupings];
  if (!sel.length) return;
  const byKey = new Map(groupings.map((g) => [g.key, g]));
  const paths = [];
  for (const k of sel) {
    const g = byKey.get(k);
    if (g) for (const f of g.frames) paths.push(f.path);
  }
  if (!paths.length) return;
  flagSet(paths, flag, "grid flag set");
  slog(`flag ${flag === 1 ? "pick" : flag === -1 ? "reject" : "clear"}: ${paths.length} frame${paths.length === 1 ? "" : "s"} (grid)`);
}

// Every flag change, whoever made it — this screen, Claude over MCP, an undo or
// a redo — arrives as one photo.flag.changed fact. Repaint from it, so the screen
// always shows what the catalog now holds. Keys are canonical paths, the same
// keys library_flags returns.
if (window.Bus) window.Bus.on("photo.flag.changed", (p) => {
  if (!p || !Array.isArray(p.changes)) return;
  SL.dispatch({ type: "fact/photo.flag.changed", changes: p.changes });
});

// The screen follows the flags: one pass per frame in which any flag changed, whoever changed it (a key, Claude, an undo).
SL.render((next, prev) => {
  if (next.data.photos === prev.data.photos) return;
  const changed = [];
  for (const k of new Set([...Object.keys(next.data.photos), ...Object.keys(prev.data.photos)])) {
    const a = next.data.photos[k] || {}, b = prev.data.photos[k] || {};
    // the shortlist (#839) repaints through the same pass: its mark sits beside the flag's, and a filter on it moves photos like a flag does
    if ((a.flag || 0) !== (b.flag || 0) || !!a.shortlisted !== !!b.shortlisted) changed.push(k);
  }
  if (!changed.length) return;
  rankingAfterFlag(changed);
  const panel = document.querySelector(".stack-loupe .frame-panel");
  if (panel) paintFlags(panel);
  syncShortlistDrawer(); // the Shortlist view: a photo that came on or off the shortlist comes into or leaves it (#839)
  // only the cards that hold a changed photo need their flag marks again (the grid's own stale check inside still looks at all)
  const changedSet = new Set(changed);
  const cards = new Set(groupings.filter((g) => g.frames.some((f) => changedSet.has(pathKey(f.path)))).map((g) => g.key));
  paintGridFlags(cards);
  applyFlagFilter();
  paintDevelopFlag();
  fullViewPaintFlag(); // a flag changed by undo or Claude shows on the big photo too (#614)
  previewViewPaintFlag();
});

// Undo / redo for the library (JW, 2026-08-23): one history for the library,
// one per image in Develop (which keeps its own Ctrl+Z there). Ctrl+Z steps back
// the newest change whoever made it; it's a request, and the photo.flag.changed fact
// above repaints whatever it touched.
async function stepLibraryHistory(redo, confirmed = false) {
  try {
    const payload = { scope: "library" };
    // Undoing an HDR merge deletes its file: the history asks first ({ status: "confirm" }), unless
    // Settings has turned the question off or the person just said yes.
    if (!redo && (confirmed || (typeof settings !== "undefined" && settings && settings.hdr_confirm_undo === false))) payload.confirmed = true;
    const r = await Bus.request(redo ? "history.redo" : "history.undo", payload);
    const verb = redo ? "redo" : "undo";
    if (r.status === "confirm") {
      const a = await hdrAskUndo(r.file);
      if (a.dontAsk && typeof settings !== "undefined" && settings) {
        settings = { ...settings, hdr_confirm_undo: false };
        Bus.request("ingest.settings.set", { settings }).catch((e) => slog(`settings not saved: ${e}`, "warn"));
      }
      if (a.yes) return stepLibraryHistory(false, true);
      slog(`undo: kept "${r.label}"`);
      return;
    }
    if (r.status === "working") slog(`${verb}: ${r.label} (making the merged picture again)`);
    else if (r.status === "applied") slog(`${verb}: ${r.label}`);
    else if (r.status === "conflict") slog(`can't ${verb} "${r.label}": those photos changed since, so it was dropped`, "error");
    else slog(`nothing to ${verb}`);
  } catch (e) {
    slog(`${redo ? "redo" : "undo"} failed: ${e}`, "error");
  }
}

window.addEventListener("keydown", (e) => {
  const lib = document.getElementById("view-library");
  if (!lib || !onScreen("library")) return;
  if (!(e.ctrlKey || e.metaKey)) return;
  if (e.target.matches("textarea, input:not([type=range])")) return; // (a range input has no text to undo: Ctrl+Z is the library's, as in Develop)
  const k = e.key.toLowerCase();
  if (k === "z" && !e.shiftKey) { e.preventDefault(); stepLibraryHistory(false); }
  else if ((k === "z" && e.shiftKey) || k === "y") { e.preventDefault(); stepLibraryHistory(true); }
});

/// Right-click a grid card: flag the selection (pick/reject/clear), name it
/// (only when exactly one card is selected: a stack, or a single photo through its stack-of-one, #873), merge when 2+ are
/// selected, and the shortlist when the selection is all single photos. Reuses the #frame-menu node + its outside-click/Escape dismiss.
function showGridMenu(x, y, g) {
  hideFrameMenu();
  // Right-clicking a card outside the current selection selects just it.
  if (!selectedGroupings.has(g.key)) {
    selectedGroupings.clear();
    selectedGroupings.add(g.key);
    paintGroupingSelection();
    updateGroupingMergeBar();
  }
  const n = selectedGroupings.size;
  const noun = n === 1 ? (g.count === 1 ? "photo" : "stack") : "stacks";
  const items = [
    { label: `Pick ${n} ${noun}`, act: "pick" },
    { label: `Reject ${n} ${noun}`, act: "reject" },
    { label: "Unflag", act: "unflag" },
  ];
  // One card selected: it can be named from here (a single photo too, JW 2026-11-08: "name stack should only be an option for one
  // stack (or one photo)"). Several selected: no name, a name belongs to one. Clicking a card's label names it as well.
  if (n === 1) items.push({ sep: true }, { label: g.name ? "Rename…" : g.count > 1 ? "Name stack…" : "Name photo…", act: "rename" });
  if (n >= 2) items.push({ label: `Merge ${n} stacks`, act: "merge" });
  // The photos inside the selected stacks, not the stacks: the same move as the drawer's frame menu (#717).
  const photos = gridSelectedFiles();
  // The shortlist is for photos: offered only when every selected card is a single photo (#873); a stack is not shortlisted as a whole.
  const allSingles = [...selectedGroupings].every((k) => { const c = groupings.find((x) => x.key === k); return c && c.count === 1; });
  items.push({ sep: true }, { label: `Move ${photos.length} photo${photos.length === 1 ? "" : "s"} to a new collection…`, act: "collection" });
  if (allSingles) items.push({ label: gridShortlistMenuLabel(gridLabelPaths()), act: "shortlist" });
  items.push(...removeMenuItems(photos.length));
  const menu = document.createElement("div");
  menu.id = "frame-menu";
  menu.className = "ctx-menu";
  menu.innerHTML = items.map(ctxItemHtml).join("");
  document.body.appendChild(menu);
  const r = menu.getBoundingClientRect();
  menu.style.left = `${Math.min(x, window.innerWidth - r.width - 8)}px`;
  menu.style.top = `${Math.min(y, window.innerHeight - r.height - 8)}px`;

  menu.querySelector('[data-mact="pick"]').onclick = () => { hideFrameMenu(); applyGridFlag(1); };
  menu.querySelector('[data-mact="reject"]').onclick = () => { hideFrameMenu(); applyGridFlag(-1); };
  menu.querySelector('[data-mact="unflag"]').onclick = () => { hideFrameMenu(); applyGridFlag(0); };
  const renameBtn = menu.querySelector('[data-mact="rename"]');
  if (renameBtn) renameBtn.onclick = () => {
    hideFrameMenu();
    const root = document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"]`);
    if (root) beginGroupingRename(g, root);
  };
  const shortlistBtn = menu.querySelector('[data-mact="shortlist"]');
  if (shortlistBtn) shortlistBtn.onclick = () => { hideFrameMenu(); applyGridShortlist(); };
  menu.querySelector('[data-mact="remove"]').onclick = () => {
    hideFrameMenu();
    removeFromStorylight(photos, () => {
      selectedGroupings.clear();
      gridAnchor = null;
    });
  };
  menu.querySelector('[data-mact="delete"]').onclick = () => {
    hideFrameMenu();
    deleteFromDisk(photos, () => {
      selectedGroupings.clear();
      gridAnchor = null;
    });
  };
  menu.querySelector('[data-mact="collection"]').onclick = () => {
    hideFrameMenu();
    moveToNewCollection(photos, () => {
      selectedGroupings.clear();
      gridAnchor = null;
    });
  };
  const mergeBtn = menu.querySelector('[data-mact="merge"]');
  if (mergeBtn) mergeBtn.onclick = async () => {
    hideFrameMenu();
    try {
      await mergeAndActivate([...selectedGroupings]);
    } catch (e) {
      alert(`Could not merge these stacks: ${e}`);
    }
  };
}

/// How many frames Up (dir -1) or Down (+1) moves the focus cursor: to the frame
/// in the next or previous row whose horizontal centre is nearest the focused
/// one's; 0 when there is no such row. The drawer is rows of flex-wrap, so there
/// is no column count to step by (the old gridCols counted the tokens of the
/// grid-template-columns the base .frame-grid rule leaves behind, which is 3
/// whatever a row holds, #305).
function rowStep(panel, dir) {
  const figs = panel ? [...panel.querySelectorAll("figure[data-file]")].filter((f) => f.offsetParent !== null) : [];
  const cur = figs.find((f) => f.dataset.file === focusFile) || figs[0];
  if (!cur) return 0;
  const box = (f) => f.getBoundingClientRect();
  const mid = (f) => box(f).left + box(f).width / 2;
  const beyond = figs.filter((f) => (dir > 0 ? box(f).top > box(cur).top + 1 : box(f).top < box(cur).top - 1));
  if (!beyond.length) return 0;
  const rowTop = (dir > 0 ? Math.min : Math.max)(...beyond.map((f) => box(f).top));
  const best = beyond
    .filter((f) => Math.abs(box(f).top - rowTop) < 2)
    .reduce((a, f) => (Math.abs(mid(f) - mid(cur)) < Math.abs(mid(a) - mid(cur)) ? f : a));
  const order = loupeFrames.map((f) => f.filename);
  return order.indexOf(best.dataset.file) - order.indexOf(cur.dataset.file);
}

/// Move the focus cursor by `delta` frames, select just that frame, scroll to it.
function moveFocus(delta) {
  const panel = document.querySelector(".stack-loupe .frame-panel");
  if (!panel || !loupeFrames.length) return;
  const order = loupeFrames.map((f) => f.filename);
  let i = focusFile ? order.indexOf(focusFile) : -1;
  i = Math.max(0, Math.min(order.length - 1, (i < 0 ? 0 : i) + delta));
  focusFile = order[i];
  noteStackFocus();
  frameSelection = new Set([focusFile]);
  frameAnchor = focusFile;
  paintFrameSelection(panel);
  winnowShowFocus(); // Winnow: the arrows cross page edges
  const fig = panel.querySelector(`figure[data-file="${CSS.escape(focusFile)}"]`);
  if (fig) scrollFrameNear(fig);
  previewViewFollow(); // an open preview-view shows the frame the cursor is on
}

/// A short note near the bottom of the window for a key that had nothing to act on;
/// it goes away by itself.
function showKeyHint(text) {
  document.querySelectorAll(".key-hint").forEach((n) => n.remove());
  const el = document.createElement("div");
  el.className = "key-hint";
  el.textContent = text;
  document.body.appendChild(el);
  setTimeout(() => el.remove(), 2500);
}

/// Pin the collection's tile to show this frame (KEYMAP action "cover",
/// default `c`) — overrides the auto-picked earliest-in-folder frame until
/// cleared. Not visible in the drawer itself; takes effect next time Home or
/// the Library root repaints its tiles (both always refetch on entry). The
/// screen's copies take the pin at once and the request is sent without
/// waiting (the collection.cover.changed fact confirms it); if it is refused
/// the old cover goes back, unless a newer pin has replaced it.
function setCoverFromFrame(filename) {
  if (!filename || !openCollection) return;
  const frame = loupeFrames.find((f) => f.filename === filename);
  if (!frame) return;
  const path = openCollection.path;
  const was = openCollection.cover || null;
  // Each copy takes `cover` only if it still holds what this send expects, so a
  // refusal never undoes a newer pin, and still reaches the list after the user
  // has left the collection.
  const setCopies = (cover, expect) => {
    if (openCollection && samePath(openCollection.path, path) && (expect === undefined || openCollection.cover === expect)) {
      patchOpenCollection({ cover });
    }
    for (const c of collections) if (samePath(c.path, path) && (expect === undefined || c.cover === expect)) c.cover = cover;
  };
  setCopies(frame.path);
  Bus.request("stack.cover.set", { collection: path, cover: frame.path, actor: "user" }).then(
    () => slog(`cover set: ${filename}`),
    (e) => {
      setCopies(was, frame.path);
      slog(`set cover failed, cover put back: ${e}`, "error");
    }
  );
}

function editFocused() {
  // The drawer's own stack: a streamed partial can re-key it in `groupings` (#319).
  const g = openLoupeG || groupings.find((x) => x.key === openGrouping);
  if (!g) return;
  const target = focusFile ? g.frames.find((f) => f.filename === focusFile) : g.frames[0];
  if (target) openInDevelop(target.path, g, { fromPreviewView: previewViewIsOpen() });
}

// Keyboard for the open loupe: arrows move the focus cursor, bindings from
// KEYMAP pick/reject/clear/edit/back act on it (or the multi-selection).
window.addEventListener("keydown", (e) => {
  const loupe = document.querySelector(".stack-loupe:not(.leaving)"); // not one already closing
  if (!loupe) return;
  // Opening a frame in Develop hides the Library but leaves the drawer in the
  // DOM; its keys belong to the Library, or P/X/U/C in Develop would change the
  // drawer's frame instead of the photo on screen (#211).
  if (!onScreen("library")) return;
  if (e.target.matches("input, textarea")) return;
  const panel = loupe.querySelector(".frame-panel");
  const menuOpen = !!document.getElementById("frame-menu");

  // Next and prev are the keymap's (Settings > Keyboard rebinds them; #258). ArrowDown and ArrowUp are in their
  // default lists but keep their own job here, a step by a whole row; any other key of the two moves one frame.
  const move = keyAction(e);
  if (move === "next" || move === "prev") {
    const dir = move === "next" ? 1 : -1;
    e.preventDefault();
    // at level 3 the arrows all step one frame in stack order (a row can hold two verticals, #722)
    return moveFocus((e.key === "ArrowDown" || e.key === "ArrowUp") && !previewViewIsOpen() ? rowStep(panel, dir) : dir);
  }
  switch (e.key) {
    case "PageDown":   if (winnowOn()) { e.preventDefault(); return winnowMovePage(1); } break;
    case "PageUp":     if (winnowOn()) { e.preventDefault(); return winnowMovePage(-1); } break;
  }

  const act = keyAction(e);
  if (act === "pick") { e.preventDefault(); applyFlag(1); }
  else if (act === "reject") { e.preventDefault(); applyFlag(-1); }
  else if (act === "unflag") { e.preventDefault(); applyFlag(0); }
  else if (labelWordOf(act)) { e.preventDefault(); applyLabel(labelWordOf(act)); }
  else if (act === "unlabel") { e.preventDefault(); sendLabel(drawerLabelPaths(), null); }
  else if (act === "shortlist") { e.preventDefault(); applyShortlist(); }
  else if (scoreValueOf(act) != null) { e.preventDefault(); drawerScoreKey(act); }
  else if (act === "pickNext") { e.preventDefault(); applyFlag(1, true); }
  else if (act === "rejectNext") { e.preventDefault(); applyFlag(-1, true); }
  else if (act === "edit") { e.preventDefault(); editFocused(); }
  else if (act === "cover") {
    // A cover is one image — multiple selected is a no-op, not "pick one".
    if (frameSelection.size > 1) return;
    e.preventDefault();
    setCoverFromFrame(frameSelection.size === 1 ? [...frameSelection][0] : focusFile);
  }
  else if (act === "winnow") { e.preventDefault(); winnowToggle(); }
  else if (act === "back" || act === "stack") {
    // Escape closes an open context menu first, then Winnow, the loupe last (the stack action has no default key now: S is the shortlist).
    if (menuOpen) return;
    e.preventDefault();
    if (act === "back" && winnowLeave()) return;
    if (previewViewIsOpen()) { previewViewClose(); return; } // one level out: preview-view, then the drawer
    closeLoupeByUser();
  }
});

// Closing the window while photos are still being moved: the backend cancels the
// close and says so; ask, without blocking, and quit only on a Yes (JW,
// 2026-08-30). Any failure of the dialog answers no (askUser).
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let closePromptOpen = false;
listen("app://close-blocked", async () => {
  if (closePromptOpen) return;
  closePromptOpen = true;
  try {
    const quit = await askUser("Haven't finished moving photos. Quit anyway?", { okLabel: "Quit", cancelLabel: "Keep moving" });
    if (quit) {
      // quit_app exits without a close request, so the Develop edit is saved here first (#411).
      await flushForExit().catch(() => {});
      invoke("quit_app").catch(() => {});
    }
  } finally {
    closePromptOpen = false;
  }
});

// Keyboard in Develop: the keymap's pick / reject / clear act on the photo that
// is open, through the same photo.flag.set request the Library uses (undoable and
// published), and the Info card's Flag row shows the result.
window.addEventListener("keydown", (e) => {
  if (!onScreen("develop") || !currentDevelopPath) return;
  if (e.target.matches("input, textarea") || e.ctrlKey || e.metaKey || e.altKey) return;
  const act = keyAction(e);
  const flag = act === "pick" ? 1 : act === "reject" ? -1 : act === "unflag" ? 0 : null;
  if (flag === null) return;
  e.preventDefault();
  const path = currentDevelopPath;
  flagSet([path], flag, "flag set in Develop");
  slog(`flag ${act} in Develop: ${path.split(/[\\/]/).pop()}`);
});

/// A photo outside the open collection (a Home filler) has no entry in flagMap
/// yet: read its folder's flags once, so the Info card shows the real flag.
function loadFlagFor(path) {
  const dir = path.replace(/[\\/][^\\/]*$/, "");
  if (openCollection && samePath(dir, openCollection.path)) return;
  invoke("library_flags", { dir })
    .then((m) => {
      if (!m) return;
      SL.dispatch({ type: "fact/flags.merged", flags: m }); // the renderer repaints the Info card
    })
    .catch(() => {});
  loadLabels(dir).then(() => { if (path === currentDevelopPath) paintDevelopLabel(); });
  loadScores(dir);
  loadShortlist(dir);
}

/// Redraw the Info card's Flag row for the open photo.
function paintDevelopFlag() {
  const el = $("info-flag");
  if (el && currentDevelopPath) el.textContent = flagWord(currentDevelopPath);
}

// Keyboard on the collection grid (no drawer open): pick/reject/clear flags
// every frame in the selected stacks/singles (#130). The loupe owns keys while
// a drawer is open, and Develop is a different view, so check both.
window.addEventListener("keydown", (e) => {
  if (stackOpen()) return; // drawer handler owns keys
  if (e.defaultPrevented) return; // the drawer handler just used this key (S closed the drawer)
  const lib = document.getElementById("view-library");
  if (!lib || !onScreen("library")) return;
  if (e.target.matches("input, textarea")) return;
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const act = keyAction(e);
  if (act === "stack" || act === "edit") {
    // The stack key (none by default since S became the shortlist, #839; a rebind still works) and the edit key (Enter, JW #839 Q1) open
    // the selected stack; with several selected, the first in grid order (#589). In the drawer, edit still means Edit (its own handler).
    const first = visibleStacks(groupings, flagFilter).find((g) => selectedGroupings.has(g.key));
    if (act === "edit" && !first) return; // nothing selected: Enter is not ours
    e.preventDefault();
    if (!first) return void showKeyHint(`Select a stack first, then press ${keyLabel((KEYMAP.stack || [""])[0] || "")} to open it.`);
    const el = document.querySelector(`.grouping[data-key="${CSS.escape(first.key)}"] .stack`);
    expandStack(first, el);
    return;
  }
  if (!selectedGroupings.size) return;
  if (act === "pick") { e.preventDefault(); applyGridFlag(1); }
  else if (act === "reject") { e.preventDefault(); applyGridFlag(-1); }
  else if (act === "unflag") { e.preventDefault(); applyGridFlag(0); }
  else if (labelWordOf(act)) { e.preventDefault(); applyGridLabel(labelWordOf(act)); }
  else if (act === "unlabel") { e.preventDefault(); sendLabel(gridLabelPaths(), null); }
  else if (act === "shortlist") { e.preventDefault(); applyGridShortlist(); }
  else if (scoreValueOf(act) != null) { e.preventDefault(); gridScoreKey(act); }
});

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
  return `<button data-mact="${it.act}"${it.sub ? ' class="ctx-sub"' : ""}${it.disabled ? " disabled" : ""}${it.title ? ` title="${esc(it.title)}"` : ""}>${esc(it.label)}</button>`;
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

/// The file names of the photos in the open stack's drawer; null when no stack is open, or when it is the derived Shortlist view.
function openStackFiles() {
  if (!stackOpen() || shortlistViewOpen() || !openLoupeG) return null;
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
  ownRemovals++;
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
  } finally {
    ownRemovals--;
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

function showFrameMenu(x, y, g) {
  hideFrameMenu();
  const n = frameSelection.size;
  const files = [...frameSelection];
  const menu = document.createElement("div");
  menu.id = "frame-menu";
  menu.className = "ctx-menu";
  const synth = shortlistViewOpen(); // no "New stack from these" in the Shortlist view: it is not a stack (#839)
  const items = [
    ...(synth ? [] : [{ label: `New stack from ${n} photo${n === 1 ? "" : "s"}`, act: "stack" }]),
    { label: `Move ${n} photo${n === 1 ? "" : "s"} to a new collection…`, act: "collection" },
    { label: shortlistMenuLabel(drawerLabelPaths()), act: "shortlist" },
    { sep: true },
    { label: n === 1 ? "Edit this photo" : "Edit first selected", act: "edit" },
    { label: "Clear selection", act: "clear" },
    ...removeMenuItems(n),
  ];
  menu.innerHTML = items.map(ctxItemHtml).join("");
  document.body.appendChild(menu);
  // Keep the menu on screen.
  const r = menu.getBoundingClientRect();
  menu.style.left = `${Math.min(x, window.innerWidth - r.width - 8)}px`;
  menu.style.top = `${Math.min(y, window.innerHeight - r.height - 8)}px`;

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
  menu.querySelector('[data-mact="shortlist"]').onclick = () => { hideFrameMenu(); applyShortlist(); };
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

/// Move these frames (file names within the open collection) into a new collection the user names: the drawer's
/// frame menu and the grid's menu both come here (#717), one action with one name prompt. `afterMove` runs once the
/// files have moved, to clear whatever selection named them.
async function moveToNewCollection(files, afterMove) {
  const n = files.length;
  const name = prompt(`Name the new collection (${n} photos):`, "");
  if (!name || !name.trim()) return;
  const path = openCollection.path; // the user may leave while the move runs
  ownMoves++; // its own fact is not a reason to read again: this repaints itself below
  try {
    // One request, one history step (#485): `photo.collection.set` with a name and no `to` makes the collection; Ctrl+Z moves them back
    const reply = await Bus.request("photo.collection.set", { from: path, files, name: name.trim() });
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

/// The file names of every photo inside the selected stack cards, in the grid's order: what the grid menu moves (#717).
function gridSelectedFiles() {
  const files = [];
  for (const g of groupings) if (selectedGroupings.has(g.key)) for (const f of g.frames) files.push(f.filename);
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
    if (shortlistViewOpen()) return; // the Shortlist view has no stacks to drop a photo on: nothing is dragged (#839)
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
    st.target = stack;
  });
  const finish = async (ev) => {
    if (!st) return;
    const s = st;
    st = null;
    if (frameDragLive === s) frameDragLive = null;
    try { fig.releasePointerCapture(s.pid); } catch {}
    if (s.ghost) s.ghost.remove();
    if (s.target) s.target.classList.remove("drop-target");
    if (!s.moved) return; // a plain click; handled by the click listener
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
    renderCollectionLive(stackOpen()); // (#876: the open stack stays open)
  }
});

/// What a drop at (x, y) would do for the dragged grouping `key`: `{ merge }`
/// (the stack under the cursor, as before), `{ card, after }` (insert beside a
/// grid card: its outer quarter on either side, or the gap next to it), or null.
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
    if (f < 0.25) return { card, after: false };
    if (f > 0.75) return { card, after: true };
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
      dragState.target = targetStack;
    }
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

  // Double-click drills down. A single-image "stack" has nothing to cull inside
  // a drawer, so open the frame straight into Develop; a real stack flies open
  // into the loupe. (#129)
  stack.addEventListener("dblclick", () => {
    // with a stack open the cards are the stack column, where a click already switches: no second act (#705)
    if (!!stackCol) return;
    const g = cur();
    if (g.count === 1 && g.frames[0]) openInDevelop(g.frames[0].path, g);
    else expandStack(g, stack);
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
    if (state.insert) state.insert.card.classList.remove("insert-before", "insert-after");

    // A scan partial that arrived mid-drag was held back; apply it now,
    // unless this drag is about to re-render anyway by merging.
    const applyDeferred = () => {
      if (pendingRegroup) {
        pendingRegroup = false;
        renderCollectionLive(stackOpen()); // (#876: the open stack stays open)
      }
    };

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
  const commit = async (save) => {
    if (settled) return;
    settled = true;
    holder.style.display = "";
    input.remove();
    if (save) {
      const name = input.value.trim();
      if (name === (g.name || "")) {
        // unchanged: nothing to send
      } else if (name && !g.is_stack && g.uuid) {
        // Naming a draft is the act of keeping it: one request records the name and marks the stack kept (an
        // actor:user edit promotes draft -> kept, so re-clustering won't dissolve it).
        try {
          await keepDraftNamed(g, name);
          slog(`draft promoted to stack: ${name} (${g.frames.length} frames)`);
        } catch (e) {
          slog(`promote to stack failed: ${e}`, "error");
        }
      } else {
        renameGrouping(g, name, () => renderCollection(openGrouping !== null));
      }
    }
    renderCollection(openGrouping !== null); // a stack open (this card is in the stack column): it stays open (#876)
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
        `<button id="crumb-catalog">Library</button><span>›</span>` +
        `<button id="crumb-coll">${esc(openCollection.name)}</button><span>›</span>` +
        `<span>${esc(shown)}</span>`;
      $("crumb-catalog").onclick = () => { closeLoupe(); renderLibraryRoot(); };
      $("crumb-coll").onclick = () => closeLoupe();
    }
  };

  let settled = false;
  const commit = async (save) => {
    if (settled) return;
    settled = true;
    if (save) {
      const name = input.value.trim();
      try {
        if (name && !g.is_stack && g.uuid) {
          // Naming a draft keeps it, in one request (see keepDraftNamed).
          await keepDraftNamed(g, name);
          g.name = name;
        } else {
          renameGrouping(g, name, repaintTitle);
        }
        slog(`stack renamed: ${name || "(cleared)"}`);
      } catch (e) {
        slog(`stack rename failed: ${e}`, "error");
      }
    }
    restoreTitle(g.name || timeRange(g.start, g.end));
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
  document.querySelectorAll("#library-body .grouping").forEach((el) => {
    el.classList.toggle("selected", selectedGroupings.has(el.dataset.key));
  });
  updateGroupingMergeBar();
}

function updateGroupingMergeBar() {
  if (typeof updatePasteBar === "function") updatePasteBar(); // copied settings can go on the selected stacks (#647)
  let bar = $("gmerge-bar");
  if (selectedGroupings.size < 2) {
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
    `<span>${plural(selectedGroupings.size, "stack")} selected</span>` +
    '<button class="btn" id="do-gmerge">Merge</button>' +
    '<button class="link" id="clear-gmerge">Cancel</button>';
  $("do-gmerge").onclick = async () => {
    await mergeAndActivate([...selectedGroupings]);
  };
  $("clear-gmerge").onclick = () => {
    selectedGroupings.clear();
    renderCollection();
  };
}


// --- opening an image, with a way back to its grouping -----------------
// Where Develop was opened from, so there is a back-link and prev/next through
// the stack without returning to the grid each time.
// (developContext is view.develop.context in the store: ui/state/page.js. Change its fields with patchDevelopContext, never by assignment.)

/// Edit: put the rendered picture on the viewport (open_preview), THEN open Develop. The user may have moved on while that was asked (Esc, the
/// drawer closed, Home, or Edit on another photo): then Develop is not opened (#851). `still` says whether what the Edit came from is still up.
async function editInDevelop(path, g, flags, still) {
  const mine = ++editInDevelop.seq;
  const key = openGrouping;
  const screen = SL.getState().view.screen;
  await invoke("open_preview", { path }).catch(() => {});
  if (mine !== editInDevelop.seq || SL.getState().view.screen !== screen || openGrouping !== key || (still && !still())) return;
  openInDevelop(path, g, flags);
}
editInDevelop.seq = 0;

async function openInDevelop(path, grouping, { fromFullView = false, fromPreviewView = false, fromFullViewPreview = false } = {}) {
  slog(`develop open: ${path.split(/[\\/]/).pop()}`);
  Bus.send("recent.photo.add", { path });
  if (grouping) {
    // where the user is leaving from, so Back returns to exactly that (#850): a drawer of this stack (and its preview-view) or the grid, and the drawer's sort
    const drawer = openGrouping === grouping.key && stackOpen();
    fromPreviewView = fromPreviewView || (drawer && previewViewIsOpen());
    developContext = {
      stackSort: sortKeys.stack,
      fromGrid: !drawer && !fromFullView && !fromPreviewView,
      collection: openCollection,
      key: grouping.key,
      title: grouping.name || timeRange(grouping.start, grouping.end),
      frames: grouping.frames,
      index: Math.max(0, grouping.frames.findIndex((f) => f.path === path)),
      fromFullView, // Back returns to full-view on the photo being developed (#605)
      fromFullViewPreview, // ...and that full-view came from preview-view, which Back from it returns to (#743)
      fromPreviewView, // ...or to preview-view (#612)
    };
  } else {
    // A photo opened on its own gets its own one-frame context: its title, Info
    // card, arrows, wanted-list decodes, Esc target and Analysis photo all refer to it
    // (#212).
    developContext = {
      collection: null,
      key: null,
      title: "This photo",
      frames: [{ path, filename: path.split(/[\\/]/).pop() }],
      index: 0,
      home: true, // it came from Home, so Esc and Back go back there
    };
  }
  showView("develop");
  renderDevelopNav();
  await loadDevelopPhoto(path);
}

/// Put `path` into Develop: the one sequence both opening a photo and stepping
/// to the next run (CODE-REVIEW-FINDINGS #34). It was pasted into both, and
/// the copies drifted — the deleted `#filename` write was removed from one and
/// survived in the other, throwing on every arrow-step for nine days. The
/// caller has already set `developContext` and drawn the nav; this owns
/// everything from banking the old photo's edits to reporting the position the
/// backend's decodes follow.
async function loadDevelopPhoto(path) {
  viewportReopenOwed = false; // this open puts a picture on the new viewport
  // Anything read of the photo we are leaving is about to be out of date: its
  // pending edit is sent below, and a read that lands before that save does would
  // be kept (or already is) with the old edit.
  if (currentDevelopPath) dropPeek(currentDevelopPath);
  flushDevelopSave(); // bank pending edits of the photo we're leaving
  currentDevelopPath = path;
  developEditLoaded = false; // nothing is saved for `path` until its edit is applied
  developPictureReady = false;
  touchedBeforePicture = false;
  pendingDevelopEdit = null;
  resetDevelop(); // also resets zoom: every photo starts on a full easel
  loadFlagFor(path);
  // The stored edit is a cheap read: put it on the sliders as soon as it is known,
  // without waiting for the decode (#251). If it never answers, the open reply
  // still carries the edit, as it always did.
  const t0 = performance.now();
  // A save of this very photo still on its way (arrowed away and back): the store
  // would answer with the edit from before it. Skip the early read; the open
  // reply carries the edit, as it did before the early read existed.
  (writePending(path) ? Promise.reject(new Error("a save of this photo is in flight")) : peekEdit(path))
    .then((edit) => {
      if (path === currentDevelopPath && !developEditLoaded) {
        applyPeekedEdit(edit);
        // The timings JW's "progressive" question needs: when the sliders were
        // live, against when the picture was (the next line, at the reply).
        slog(`open ${path.split(/[\\/]/).pop()}: edit on the sliders after ${(performance.now() - t0).toFixed(0)} ms`);
      }
    })
    .catch(() => {});
  statsEl.textContent = "Decoding…";
  // An open is about a second. Past this, say it is still going rather than
  // look stuck; the app gives up at a minute (render.rs REPLY_GIVE_UP).
  const slow = setTimeout(() => {
    if (path === currentDevelopPath && statsEl.textContent === "Decoding…") statsEl.textContent = "Still opening…";
  }, OPEN_SLOW_MS);
  try {
    publishDevelopPosition(path); // before the open: the open decodes the position's current photo
    let res = await invoke("open_image", { path });
    if (path !== currentDevelopPath) return; // user moved on while this was decoding
    // The backend read this photo's edit (and drew it) possibly before a save of
    // it, sent as we arrowed away and back, had been written (#505). Wait for the
    // write, read the edit again, and render it over that picture.
    if (writePending(path)) {
      await writesSettled(path);
      if (path !== currentDevelopPath) return;
      // Bounded like the wait: a read that never answers must not hold the open.
      const fresh = await Promise.race([
        invoke("develop_peek", { path }).catch(() => undefined),
        new Promise((r) => setTimeout(() => r(undefined), WRITE_SETTLE_MS)),
      ]);
      if (path !== currentDevelopPath) return;
      if (fresh !== undefined) {
        if (!developEditLoaded) applyPeekedEdit(fresh);
        else if (!touchedBeforePicture) applyDevelop(fresh);
        res = { ...res, edit: fresh };
        touchedBeforePicture = true; // the picture was drawn from the old edit
      }
    }
    noteProfile(res);
    applyOpenReply(res);
    slog(`open ${path.split(/[\\/]/).pop()}: picture ready after ${(performance.now() - t0).toFixed(0)} ms`);
    // (The filename is in the Info card and the window title — renderDevelopNav.)
    statsEl.textContent =
      `Image: ${res.width}×${res.height} (half-res preview)\nDecode: ${res.decode_ms.toFixed(0)} ms` +
      (res.notice ? `\n${res.notice}` : "");
    refreshHistogram();
    prefetchNeighbors(); // their stored edits, so stepping finds the sliders ready (#251)
  } catch (e) {
    // Overtaken by a newer open: that one owns the screen and the stats line,
    // even when it is this same photo (A, B, A; a profile switch mid-open).
    if (e === OPEN_SUPERSEDED) return;
    if (path === currentDevelopPath) {
      pendingDevelopEdit = null; // this open is over; nothing will apply it
      statsEl.textContent = `Open failed: ${e}`;
    }
  } finally {
    clearTimeout(slow);
  }
}

const OPEN_SLOW_MS = 10000;

/// What `open_image` rejects with when a newer open overtook it (SUPERSEDED
/// in main.rs). Not a failure; callers drop it silently.
const OPEN_SUPERSEDED = "superseded";

/// Say where Develop is: the open photo, its stack and where it sits in it. The
/// backend lists the photos around it, decodes them within a memory budget, and
/// stops the decodes of the ones the position has left behind
/// (docs/design/wanted-list-decodes.md). Send and forget; the next position
/// supersedes this one.
function publishDevelopPosition(path) {
  const frames = developContext ? developContext.frames : [];
  const index = frames.findIndex((f) => f.path === path);
  Bus.publish("attention/set", {
    screen: "develop",
    current: path,
    sequence: index < 0 ? [path] : frames.map((f) => f.path),
    index: Math.max(0, index),
  });
}

/// A view changed (showView in main.js): tell the backend when that is Develop
/// being entered or left. Entering says the Develop position again; leaving says
/// the position is no longer Develop, which keeps only the photo Develop was on
/// ("home": nothing to decode ahead of) and frees the rest.
function publishAttention(view, wasDevelop) {
  if (view === "develop") {
    const frame = developContext && developContext.frames[developContext.index];
    if (frame && !wasDevelop) publishDevelopPosition(frame.path);
  } else if (wasDevelop) {
    Bus.publish("attention/set", { screen: "home", current: currentDevelopPath, sequence: [], index: null });
  }
}

function renderDevelopNav() {
  const el = $("develop-nav");
  if (!el) return;
  if (!developContext) {
    el.innerHTML = "";
    renderInfoCard(null); // no open photo — the card hides rather than going stale
    return;
  }
  // Nothing about the open photo lives in the header any more.
  //
  // JW's contract for the top nav (2026-08-23): it is **three things —
  // branding, the major sections, and status**. A breadcrumb naming the current
  // collection / stack / file is none of them, and neither is a frame stepper;
  // they are about the photo, so they belong beside the photo. Both moved into
  // the Info card in the right panel. Esc and the mouse Back button still leave
  // Develop, and the card's Collection and Stack links do what the old ← and
  // crumb buttons did.
  //
  // This is also what makes the header's width fixed and knowable: three names
  // that could not ellipsize were forcing it to ~1100 px at the 900 px minimum
  // window, which is what pushed the slider panel off the right edge.
  el.innerHTML = "";
  // The label names the photo the viewport is SHOWING, not the one a held key has asked for (#508): `shown` is set only while
  // a held key is previewing, and null otherwise (the label then follows the position, as it always did).
  const index = developShownIndex();
  renderInfoCard({ ...developContext, index });

  // The window title carries the identity instead: filename first (the taskbar
  // truncates from the right), then the position, then the collection.
  const { collection, frames } = developContext;
  const fname = (frames[index] && frames[index].path.split(/[\\/]/).pop()) || "";
  setWindowTitle(collection && collection.name, frames.length > 1 ? `${fname} (${index + 1} of ${frames.length})` : fname);
}

/// Leave Develop for the stack you came from (the ← button, the Stack crumb, and
/// the mouse Back button all land here).
function backToGrouping() {
  if (!developContext) return;
  if (developContext.home) { showHome(); return; }
  openCollection = developContext.collection;
  openGrouping = developContext.key;
  showLibrary();
  // showLibrary re-rendered the grid, which closes any drawer (and cleared
  // openGrouping). Open the stack again: the one that holds the frame being left,
  // found by membership because a scan may have changed its key meanwhile (#312).
  const cur = developContext.frames[developContext.index];
  if (developContext.key === SHORTLIST_KEY) {
    // it was the Shortlist view's: open that view again (it is derived, so there is no real stack to find), on the photo being left (#839)
    openShortlistView();
    const here = loupeFrames.find((f) => cur && f.path === cur.path);
    const sg = shortlistViewOpen() ? openLoupeG : null;
    if (!here || !sg) return;
    focusFile = here.filename;
    frameSelection = new Set([focusFile]);
    frameAnchor = focusFile;
    const sp = document.querySelector(".stack-loupe .frame-panel");
    if (sp) paintFrameSelection(sp);
    if (developContext.fromFullView) {
      if (developContext.fromFullViewPreview) previewViewOpen(cur.path, sg);
      fullViewOpen(cur.path, sg, { fromPreview: !!developContext.fromFullViewPreview });
    } else if (developContext.fromPreviewView) previewViewOpen(cur.path, sg);
    return;
  }
  const g = cur && groupings.find((x) => x.frames.some((f) => f.path === cur.path));
  if (!g) return;
  if (developContext.fromGrid) { // it was opened from the grid (a single photo's card): Back is the grid, the card in view, not a one-photo drawer (#850)
    document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"]`)?.scrollIntoView({ block: "nearest" });
    return;
  }
  expandStack(g, document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"] .stack`), { sort: developContext.stackSort });
  const panel = document.querySelector(".stack-loupe .frame-panel");
  if (panel) {
    focusFile = cur.filename;
    frameSelection = new Set([focusFile]);
    frameAnchor = focusFile;
    paintFrameSelection(panel);
    panel.querySelector(`figure[data-file="${CSS.escape(focusFile)}"]`)?.scrollIntoView({ block: "nearest" }); // a big stack comes back at the photo, not at the top (#850)
  }
  if (developContext.fromFullView) {
    if (developContext.fromFullViewPreview) previewViewOpen(cur.path, g);
    fullViewOpen(cur.path, g, { fromPreview: !!developContext.fromFullViewPreview });
  } else if (developContext.fromPreviewView) previewViewOpen(cur.path, g);
}

/// Leave Develop for the whole collection (the Collection crumb) — no stack
/// context, so the collection grid is what shows.
function backToCollection() {
  if (!developContext) return;
  if (developContext.home) { showHome(); return; }
  openCollection = developContext.collection;
  openGrouping = null;
  showLibrary();
}

async function stepDevelop(delta) {
  if (!developContext) return;
  clearTimeout(heldStepTimer); // a step now supersedes a held key's pending open
  heldStepTimer = null;
  patchDevelopContext({ shown: null });
  const next = developContext.index + delta;
  if (next < 0 || next >= developContext.frames.length) return;
  patchDevelopContext({ index: next });
  const frame = developContext.frames[next];
  Bus.send("recent.photo.add", { path: frame.path });
  renderDevelopNav();
  await loadDevelopPhoto(frame.path);
}

/// A held arrow key (a key repeat) moves the position and the nav at once, and
/// opens a frame only when the key has been quiet for HELD_STEP_MS, so holding
/// never queues decodes for the frames it passes (#227).
const HELD_STEP_MS = 150;
// loose: a timer or a request token: bookkeeping for one async job, not state
let heldStepTimer = null;
function stepDevelopHeld(delta) {
  if (!developContext) return;
  const next = developContext.index + delta;
  if (next < 0 || next >= developContext.frames.length) return;
  // Until a preview lands the viewport still shows the photo it showed when the hold began (#508).
  if (developContext.shown == null) patchDevelopContext({ shown: developContext.index });
  patchDevelopContext({ index: next });
  heldSteps++;
  pumpHeldPreview();
  clearTimeout(heldStepTimer);
  heldStepTimer = setTimeout(() => {
    heldStepTimer = null;
    if (!developContext) return;
    const frame = developContext.frames[developContext.index];
    // The viewport may be showing another photo's preview even when the asked one is the open photo (held away and back).
    const previewing = developContext.shown != null && developContext.shown !== developContext.index;
    patchDevelopContext({ shown: null });
    if (!frame || (frame.path === currentDevelopPath && !previewing && !heldPreviewed)) { renderDevelopNav(); return; }
    slog(`held key: ${heldPreviews} previews shown over ${heldSteps} steps`);
    heldSteps = 0;
    heldPreviews = 0;
    heldPreviewed = false;
    Bus.send("recent.photo.add", { path: frame.path });
    loadDevelopPhoto(frame.path);
    renderDevelopNav();
  }, HELD_STEP_MS);
}

/// Held-key previews (#508): while a key is held, the next photo's cached preview goes onto the Develop viewport through
/// `open_preview` (the path preview-view's Edit uses), at most one per frame and only the latest asked photo, and the label
/// is updated when the viewport has it, so it never names a photo that is not on screen. The full open still waits for the
/// key to be quiet. `heldSteps`/`heldPreviews` are the counts logged at that point.
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let heldSteps = 0;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let heldPreviews = 0;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let heldPreviewed = false;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let heldPumpBusy = false;
// loose: a timer or a request token: bookkeeping for one async job, not state
let heldPumpFrame = 0;
function pumpHeldPreview() {
  if (heldPumpBusy || heldPumpFrame) return;
  // A frame, or 50 ms if none comes (a hidden or occluded page gets no animation frames): the pump never stalls on that.
  let fired = false;
  const turn = async () => {
    if (fired) return;
    fired = true;
    heldPumpFrame = 0;
    if (!developContext || heldStepTimer === null) return; // the key is up: the full open took over
    const i = developContext.index;
    if (developContext.shown === i) return;
    const frame = developContext.frames[i];
    heldPumpBusy = true;
    try {
      await invoke("open_preview", { path: frame.path });
      if (developContext && heldStepTimer !== null) {
        patchDevelopContext({ shown: i });
        heldPreviews++;
        heldPreviewed = true;
        renderDevelopNav();
      }
    } catch (_) {
      // best effort: the label stays on the photo that is still showing
    } finally {
      heldPumpBusy = false;
    }
    if (developContext && heldStepTimer !== null && developContext.shown !== developContext.index) pumpHeldPreview();
  };
  heldPumpFrame = requestAnimationFrame(turn);
  setTimeout(turn, 50);
}

/// The position the Develop label names: the photo the viewport shows (see `stepDevelopHeld`).
function developShownIndex() {
  const c = developContext;
  return c.shown != null ? c.shown : c.index;
}

/// Read the stored edits of the frames one or two arrows from the open one, so
/// stepping to them finds the sliders ready (#251). Edits only: which photos are
/// decoded ahead is the backend's call, from the position publishDevelopPosition
/// reports.
function prefetchNeighbors() {
  if (!developContext) return;
  const { frames, index } = developContext;
  prefetchEdits([-2, -1, 1, 2].map((d) => frames[index + d]).filter(Boolean).map((f) => f.path));
}

// Hovering a frame reads its edit, so opening it has the sliders ready. Edits
// only, and only once the pointer has rested ~120 ms: sweeping across a grid reads
// the one it stops on, and starts no decode (audit DEV-2).
// loose: a timer or a request token: bookkeeping for one async job, not state
let hoverPeekTimer = null;
document.addEventListener("mouseover", (e) => {
  const fig = e.target && e.target.closest && e.target.closest("figure[data-path]");
  if (!fig) return;
  clearTimeout(hoverPeekTimer);
  const path = fig.dataset.path;
  hoverPeekTimer = setTimeout(() => prefetchEdits([path]), 120);
});

// Keyboard: flip through the stack, Esc goes back to it.
window.addEventListener("keydown", (e) => {
  if (!onScreen("develop") || !developContext) return;
  if (e.target.matches("input, textarea")) return;
  const step = e.repeat ? stepDevelopHeld : stepDevelop;
  // The keymap's next, prev and back (Settings > Keyboard rebinds them; #258), not fixed keys. Up and Down are
  // the Library's (next's default list has ArrowDown for the grid): in Develop they never step a photo, as they
  // never did (a surprise mid-edit, and not Lightroom's way).
  const act = e.key === "ArrowUp" || e.key === "ArrowDown" ? null : keyAction(e);
  if (act === "prev") { e.preventDefault(); step(-1); }
  else if (act === "next") { e.preventDefault(); step(1); }
  else if (keyAction(e) === "back") {
    // The crop tool and the eyedropper are the innermost things open: develop.js closes them (its handler runs first).
    if (cropToolOn || wbEyedropperOn) return;
    e.preventDefault();
    goOut(); // Esc is not Back (#877): one zoom level out first (#613), then one level out
  }
});

// The Library tab from Develop or the HDR screen goes back to the drawer (and preview-view) that was open, not to a closed grid (#850).
tabs.library.onclick = () => {
  if (onScreen("hdr")) { hdrClose(); return; }
  if (onScreen("develop") && developContext && !developContext.home && developContext.collection) { backToGrouping(); return; }
  showLibrary();
};

// Back, as a browser's is (#877): first whatever is on top closes (closeOnTop), then the previous PLACE comes back (ui/navhistory.js: a stack
// that was left for the grid is opened again), and with no place to go back to it is one level out (goOut), so it never does nothing.
// Esc is not Back: in Develop it is goOut, in the Library it is its own handler.
function goBack() {
  if (closeOnTop()) return;
  if (navBack()) return;
  goOut();
}

/// What is on top of the screen takes the Back first: a card, a menu, one mask's settings, the full view (one zoom level), the frame menu.
/// true when it closed something.
function closeOnTop() {
  if (closeTopOverlay()) return true; // a card, the health dropdown or the Tasks panel takes the Back first (#847)
  if (typeof maskDrillBack === "function" && maskDrillBack()) return true; // one mask's settings go back to the list of masks (#853)
  if (fullViewIsOpen()) { fullViewBack(); return true; } // zoomed out one level first (#605)
  if (document.getElementById("frame-menu")) { hideFrameMenu(); return true; }
  return false;
}

// One level out, wherever "here" is — the same priority order Escape already
// uses in each context (context menu, then loupe, then develop), extended
// with the two levels those don't cover: a collection's grid back to the
// collections list, and any non-Home view back to Home.
function goOut() {
  if (closeOnTop()) return;
  if (previewViewIsOpen() && onScreen("library")) { previewViewClose(); return; }
  if (onScreen("hdr")) { hdrClose(); return; }
  if (onScreen("library") && stackOpen()) { closeLoupeByUser(); return; }
  // Zoomed in Develop: Back steps out one zoom level before it leaves (JW).
  if (onScreen("develop") && zoomOutOne()) return;
  if (onScreen("develop") && developContext) { backToGrouping(); return; }
  if (onScreen("library") && openCollection) { renderLibraryRoot(); return; }
  // Analysis is a side trip from Develop; Settings, Import and Dev go back to the screen the user came from (#850)
  if (onScreen("analysis") && developContext) { tabs.develop.onclick(); return; }
  const from = SL.getState().view.from;
  if ((onScreen("settings") || onScreen("import") || onScreen("dev") || onScreen("analysis")) && from && from !== SL.getState().view.screen) {
    if (from === "develop") tabs.develop.onclick();
    else if (from === "home") showHome();
    else showView(from);
    return;
  }
  if (!onScreen("home")) { showHome(); return; }
}

// The mouse's side "Back" button (XButton1, event.button === 3). WebView2
// otherwise treats it as browser back/forward navigation, which does nothing
// useful in this single-page app — preventDefault on both mousedown and
// mouseup suppresses that reliably, then goBack() does the actual work.
window.addEventListener("mousedown", (e) => {
  if (e.button === 3 || e.button === 4) e.preventDefault();
});
window.addEventListener("mouseup", (e) => {
  if (e.button !== 3 && e.button !== 4) return; // 3 is Back, 4 is Forward (#877)
  e.preventDefault();
  if (document.activeElement && document.activeElement.matches("input, textarea")) return;
  if (e.button === 3) goBack();
  else goForward();
});
// The Develop viewport is a native Win32 child window (the wgpu photo
// surface), not part of the WebView2 DOM — a mouseup listener never fires
// for clicks over it, which is most of that screen. The Rust side forwards
// the back button from its own window procedure instead (viewport_wndproc in
// main.rs); this is the JS half of that path.
listen("viewport://mouse-back", () => goBack());
listen("viewport://mouse-forward", () => goForward()); // the Forward button over the photo (#877)
// The render thread replaced the viewport after a panic (render.rs): the new
// one is empty, so put the photo on screen back, with its saved edit. Once
// per photo per half minute: a photo that panics every time it loads would
// otherwise reopen, panic and rebuild the GPU device forever.
// loose: a timer or a request token: bookkeeping for one async job, not state
let lastViewportReopen = { path: null, at: 0 };
const VIEWPORT_REOPEN_GAP_MS = 30000;
// A rebuild while Develop is hidden (Library, Analysis) cannot reopen anything the
// user can see: it is owed, and the Develop tab pays it (#340).
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let viewportReopenOwed = false;
listen("viewport://reset", () => {
  if (!currentDevelopPath) return;
  if (!onScreen("develop")) {
    viewportReopenOwed = true;
    return;
  }
  reopenForRebuiltViewport();
});
function reopenForRebuiltViewport() {
  viewportReopenOwed = false;
  const path = currentDevelopPath;
  const now = Date.now();
  if (lastViewportReopen.path === path && now - lastViewportReopen.at < VIEWPORT_REOPEN_GAP_MS) {
    slog(`viewport rebuilt again for ${path}; not reopening it (it keeps failing)`, "error");
    statsEl.textContent = "Couldn't display this photo.";
    return;
  }
  lastViewportReopen = { path, at: now };
  slog(`viewport rebuilt after a render error; reopening ${path}`, "warn");
  loadDevelopPhoto(path);
}

// Click on the collection (outside the open stack drawer) closes the drawer.
// Uses pointerdown, capture-phase, scoped to the collection body: a drag OUT of
// the drawer starts inside it, so it's naturally excluded (and stays open, per
// spec), and header chrome / the cog / tabs / dialogs are untouched. Stopping
// propagation keeps the underlying stack from also opening on this same press;
// a press on empty space (the gaps, the padding) has no stack to protect, so it
// is let through: the same press starts the selection rectangle (#644).
document.addEventListener(
  "pointerdown",
  (e) => {
    if (!stackOpen()) return;
    const loupe = document.querySelector(".stack-loupe");
    if (!loupe || loupe.contains(e.target)) return;
    if (!e.target.closest("#library-body")) return; // only the collection area
    // a press on another stack's picture is that stack's: its click switches the drawer to it (#655)
    if (e.target.closest(".grouping .stack")) return;
    // levels 2 and 3: the cards are the stack column, not the collection under a drawer. A press on its gaps, padding or
    // a card's caption does nothing (#750); closing is the close button, Esc and the collection link.
    if (!!stackCol) return;
    const onSomething = e.target.closest(".grouping, input, textarea, button, a, select");
    if (onSomething) {
      e.stopPropagation();
      closeLoupe();
    } else {
      // Closing draws the grid again and the press lands on a grid that is gone: the rectangle's own handler (below,
      // in this same event) must see the press first, so the drawer closes just after it.
      setTimeout(closeLoupe, 0);
    }
  },
  true
);

// -------------------------------------------------- rubber-band multi-select
// Click-drag over empty space (not on a tile — that gesture belongs to the
// tile's own click/drag-to-stack handlers) selects everything the rectangle
// overlaps: whole stacks on the collection grid, individual frames in the
// open drawer. Shift+drag adds to the existing selection; a plain drag
// replaces it. Ctrl+click toggling a single tile already existed for frames
// (wireFrameFigures) and is inherent to the stacks' own checkboxes.
//
// Wired once via delegation on `document` rather than per-render: both the
// stacks grid and the drawer's frame grid get fully replaced by innerHTML on
// every render, so anything bound directly to them would need re-wiring
// after each one.
(function wireRubberBandSelect() {
  function contextFor(target) {
    // Matched against the whole drawer / library body, not just the grid
    // element itself — the natural place to start a "select multiple" drag
    // is the padding/gutter around the photos, which sits outside the grid's
    // own box (.loupe-scroll has real padding around .frame-grid; the same
    // is true of #library-body around .groupings).
    const loupe = target.closest(".stack-loupe");
    const frameGrid = loupe && loupe.querySelector(".frame-grid");
    if (loupe && frameGrid && !target.closest(".loupe-head")) {
      return {
        getTiles: () => [...frameGrid.querySelectorAll("figure[data-file]")],
        getKey: (el) => el.dataset.file,
        isSelected: (k) => frameSelection.has(k),
        select: (k) => frameSelection.add(k),
        deselect: (k) => frameSelection.delete(k),
        onChange: () => {
          const panel = frameGrid.closest(".frame-panel");
          if (panel) paintFrameSelection(panel);
        },
        tileSelector: "figure",
      };
    }
    const body = target.closest("#library-body");
    const grid = body && body.querySelector(".groupings");
    // no rectangle in the stack column (#705): its cards are too small to aim at, a click selects
    if (grid && !target.closest(".collection-head") && !!!stackCol) {
      // The grid is found again each time: the press that starts the rectangle may close the drawer, and the grid
      // is drawn again when it does (#644), so the element at the press is gone by the first move.
      const nowGrid = () => body.querySelector(".groupings") || grid;
      return {
        getTiles: () => [...nowGrid().querySelectorAll(".grouping")],
        getKey: (el) => el.dataset.key,
        isSelected: (k) => selectedGroupings.has(k),
        select: (k) => selectedGroupings.add(k),
        deselect: (k) => selectedGroupings.delete(k),
        onChange: () => {
          nowGrid().querySelectorAll(".grouping").forEach((el) => {
            el.classList.toggle("selected", selectedGroupings.has(el.dataset.key));
          });
          syncMulti();
          updateGroupingMergeBar();
        },
        tileSelector: ".grouping",
      };
    }
    return null;
  }

  // What scrolls under the tiles: the nearest scrolling ancestor of the first tile, else the page.
  function scrollerOf(ctx) {
    const first = ctx.getTiles()[0];
    for (let el = first && first.parentElement; el && el !== document.body; el = el.parentElement) {
      const o = getComputedStyle(el).overflowY;
      if ((o === "auto" || o === "scroll") && el.scrollHeight > el.clientHeight) return el;
    }
    return document.scrollingElement || document.documentElement;
  }
  const EDGE = 40; // px from the top or bottom of what scrolls where the rectangle starts to scroll it
  const scrollTopOf = (sc) => (sc === document.scrollingElement || sc === document.documentElement ? window.scrollY : sc.scrollTop);
  const viewOf = (sc) => (sc === document.scrollingElement || sc === document.documentElement ? { top: 0, bottom: window.innerHeight } : sc.getBoundingClientRect());

  let rb = null;
  document.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    if (e.target.closest("input, textarea, button, a, select")) return;
    const ctx = contextFor(e.target);
    if (!ctx || e.target.closest(ctx.tileSelector)) return;
    const sc = scrollerOf(ctx);
    rb = {
      ctx,
      sc,
      x: e.clientX,
      // the start is kept in the content's own coordinates: it moves with the tiles when the grid scrolls
      ay: e.clientY + scrollTopOf(sc),
      last: { x: e.clientX, y: e.clientY },
      timer: null,
      moved: false,
      box: null,
      pid: e.pointerId,
      base: e.shiftKey
        ? new Set(ctx.getTiles().filter((t) => ctx.isSelected(ctx.getKey(t))).map(ctx.getKey))
        : new Set(),
    };
  });
  // The rectangle from where the press was to the pointer, and what it crosses.
  function updateRubberBand() {
    const e = rb.last;
    const startY = rb.ay - scrollTopOf(rb.sc);
    const left = Math.min(rb.x, e.x);
    const top = Math.min(startY, e.y);
    const w = Math.abs(e.x - rb.x);
    const h = Math.abs(e.y - startY);
    Object.assign(rb.box.style, { left: `${left}px`, top: `${top}px`, width: `${w}px`, height: `${h}px` });
    const box = { left, top, right: left + w, bottom: top + h };
    const { ctx } = rb;
    const hit = new Set(rb.base);
    for (const tile of ctx.getTiles()) {
      const r = tile.getBoundingClientRect();
      if (r.left < box.right && r.right > box.left && r.top < box.bottom && r.bottom > box.top) {
        hit.add(ctx.getKey(tile));
      }
    }
    for (const tile of ctx.getTiles()) {
      const k = ctx.getKey(tile);
      if (hit.has(k) && !ctx.isSelected(k)) ctx.select(k);
      else if (!hit.has(k) && ctx.isSelected(k)) ctx.deselect(k);
    }
    ctx.onChange();
  }
  // With the pointer near the top or bottom edge the grid scrolls, faster the closer to (or past) the edge, and the
  // rectangle goes on growing over what comes into view.
  function scrollStep() {
    if (!rb || !rb.moved) return;
    const view = viewOf(rb.sc);
    const y = rb.last.y;
    let dy = 0;
    if (y > view.bottom - EDGE) dy = Math.min(24, 4 + (y - (view.bottom - EDGE)) / 2);
    else if (y < view.top + EDGE) dy = -Math.min(24, 4 + (view.top + EDGE - y) / 2);
    if (dy) {
      rb.sc.scrollBy(0, dy);
      updateRubberBand();
    }
  }
  document.addEventListener("pointermove", (e) => {
    if (!rb) return;
    if (!rb.moved && Math.hypot(e.clientX - rb.x, e.clientY - (rb.ay - scrollTopOf(rb.sc))) < 6) return;
    if (!rb.moved) {
      rb.moved = true;
      rb.box = document.createElement("div");
      rb.box.className = "rubber-band";
      document.body.appendChild(rb.box);
      try { document.body.setPointerCapture(rb.pid); } catch {}
      rb.timer = setInterval(scrollStep, 16);
    }
    rb.last = { x: e.clientX, y: e.clientY };
    updateRubberBand();
  });
  const finish = () => {
    if (!rb) return;
    try { document.body.releasePointerCapture(rb.pid); } catch {}
    if (rb.timer) clearInterval(rb.timer);
    if (rb.box) rb.box.remove();
    rb = null;
  };
  document.addEventListener("pointerup", finish);
  document.addEventListener("pointercancel", finish);
})();

// ====================================================================== home
// Larger-tile landing: Import, recent collections, random stacks, recent photos.

/// Home's state is in the store: data.home.data is what home_data answered, data.home.counts the image count of every collection. A fact
/// changes it and a store renderer draws Home from it (below); nothing about Home is kept in a variable.
const homeNow = () => SL.getState().data.home;
SL.render((next, prev) => {
  if (next.data.home === prev.data.home) return;
  if (onScreen("home") && next.data.home.data) {
    renderHome();
    // First real screen is up — dismiss the startup light-field (idempotent).
    try { window.SLLoading && window.SLLoading.finish(); } catch (_) {}
  }
});

/// The population the tile sizes come from, derived from the held counts (once per set of counts).
// loose: a cache of backend answers, rebuilt when asked: not view or data
let homeDerived = { counts: null, byPath: new Map(), hist: null };
function homeCountsDerived() {
  const counts = homeNow().counts;
  if (homeDerived.counts !== counts) {
    const byPath = new Map();
    for (const [p, n] of counts) {
      byPath.set(p, n);
      byPath.set(pathKey(p), n);
    }
    homeDerived = { counts, byPath, hist: counts.length ? buildCountHistogram(counts.map((r) => r[1])) : null };
  }
  return homeDerived;
}

/// One flowing grid of square tiles, filling the screen with no scroll:
/// Import first, then recent collections, then stacks, then recent photos, in
/// priority order — only as many as fit the current window. Square shape gives
/// cohesion; each type is styled differently within it.
async function showHome() {
  showView("home");
  const host = $("home-body");
  // Render whatever we have instantly (no flash), but always refetch so a stack
  // or collection just created in the library shows up without a manual refresh.
  if (homeNow().data) renderHome();
  else host.innerHTML = '<div class="home-empty">Loading…</div>';
  // Home shows tiles from every collection, so it needs the whole catalog's
  // undecodable list — not the per-collection slice the library view uses.
  invoke("library_undecodable", { path: null })
    .then((m) => {
      undecodable = m || {};
      if (onScreen("home")) renderHome();
    })
    .catch(() => {});
  // The whole-catalog image-count population for the tile-size histogram.
  // Fetched, not awaited, so the screen paints immediately; the tiles re-size to
  // their real bins when it lands. Cached across visits (only recomputed here).
  invoke("collection_image_counts")
    .then((rows) => SL.dispatch({ type: "fact/home.counts.loaded", rows: rows || [] }))
    .catch(() => {});
  try {
    SL.dispatch({ type: "fact/home.loaded", home: await invoke("home_data") });
  } catch (e) {
    if (!homeNow().data) host.innerHTML = `<div class="home-empty">${esc(e)}</div>`;
    try { window.SLLoading && window.SLLoading.finish(); } catch (_) {} // don't strand the splash on error
    return;
  }
}

// Rebuild on resize so the column count and fillers match the window — but
// DEBOUNCED, not per-frame. The `1fr` columns already stretch fluidly during a
// drag, so re-running renderHome (which rebuilds the grid and the pack sim) on
// every resize event just makes it jitter. Wait until the drag pauses, then do
// one clean re-render.
// loose: a timer or a request token: bookkeeping for one async job, not state
let homeResizeTimer = null;
window.addEventListener("resize", () => {
  if (!onScreen("home")) return;
  clearTimeout(homeResizeTimer);
  homeResizeTimer = setTimeout(() => {
    if (onScreen("home")) renderHome();
  }, 160);
});

/// Hovering a stack scrubs through it: the top sheet shows the first / middle /
/// last frame as the cursor crosses the left / middle / right third, each at its
/// own jaunty angle so it reads like flipping through loose prints.
function wireStackScrub(tile, samplePaths) {
  // `samplePaths` is a list, or a function that gives it: a card that lit keeps across a re-rank has other sheets and other samples, so the
  // sheets and the frames are looked up when the pointer comes in, not when the card is wired.
  let hover = null;
  const begin = () => {
    const s = (typeof samplePaths === "function" ? samplePaths() : samplePaths || []).filter(Boolean);
    if (s.length < 2) return null;
    // The three frames the thirds swap between, and the index of each within the
    // rendered sheets (so we can read that sheet's remembered angle).
    const idxs = [0, Math.floor((s.length - 1) / 2), s.length - 1];
    const sheets = tile.querySelectorAll(".sheet");
    const topSheet = tile.querySelector(".sheet:last-child");
    const topImg = topSheet && topSheet.querySelector("img");
    if (!topImg) return null;
    return { chosen: idxs.map((i) => s[i]), idxs, sheets, topSheet, topImg, origSrcPath: topImg.dataset.path, origTransform: topSheet.style.transform, last: -1 };
  };
  // Each image's remembered angle comes from its own sheet's data-a, so bringing
  // it to the front shows it at exactly the angle it sits at in the stack.
  const angleFor = (h, third) => {
    const sh = h.sheets[h.idxs[third]];
    const a = sh && sh.dataset.a;
    return a != null ? `${a}deg` : "0deg";
  };
  const show = (h, third) => {
    h.topSheet.style.transform = `rotate(${angleFor(h, third)})`;
    const url = thumbSrc(h.chosen[third]);
    // Only if the pointer is still over this third by the time it can paint.
    whenPaintable(url).then((ok) => {
      if (ok && h.last === third) h.topImg.src = url;
    });
  };

  // Warm the three scrub frames so the first swap is instant.
  tile.addEventListener("pointerenter", () => {
    hover = begin();
    if (hover) hover.chosen.forEach((p) => {
      new Image().src = thumbSrc(p);
    });
  });
  tile.addEventListener("pointermove", (e) => {
    if (e.buttons !== 0) return; // don't scrub mid-drag
    if (!hover) hover = begin();
    if (!hover) return;
    const r = tile.getBoundingClientRect();
    const third = Math.max(0, Math.min(2, Math.floor(((e.clientX - r.left) / r.width) * 3)));
    if (third === hover.last) return;
    hover.last = third;
    show(hover, third);
  });
  tile.addEventListener("pointerleave", () => {
    const h = hover;
    hover = null;
    if (!h) return;
    h.last = -1;
    h.topSheet.style.transform = h.origTransform;
    h.topImg.src = thumbSrc(h.origSrcPath);
  });
}

/// Resolves true once `url` is loaded AND decoded — ready to paint the moment a
/// visible <img> points at it — or false if it fails to load. The one
/// preload-then-swap primitive: never point a visible img at a URL that is not
/// ready, or the tile flashes empty on a cold cache.
///
/// There used to be two hand-rolled loaders here with different cache-hit
/// rules (CODE-REVIEW-FINDINGS #40): the cover scrub swapped on an off-screen
/// `onload`, the slideshow loaded into its hidden layer and special-cased
/// "already cached, onload may not refire". `decode()` settles the same way
/// whether or not the image was cached, so neither special case is needed.
function whenPaintable(url) {
  const im = new Image();
  im.src = url;
  return im.decode().then(
    () => im.naturalWidth > 0,
    () => false
  );
}

// Home presentation style — the collection art treatment, persisted per user.
// Home tiles render in the one "mosaic" style; the old Mosaic/Framed switcher
// was retired.
const homeStyle = "mosaic";

// ---------------------------------------------------------------- home sizing
// A collection tile's size is driven by how many images the collection holds,
// relative to the rest of THIS library: every folder's image count goes into a
// 10-bin quantile histogram (top/bottom 5% trimmed), and a collection's bin
// picks a size tier — small / medium / large. Tiles are laid on a WHOLE-UNIT
// packed grid: every footprint is small integers (see TILE_TIERS) and 1x1 filler
// photos plug any gap, so `grid-auto-flow: dense` composes tightly with no
// unfillable slivers. Orientation swaps medium/large tiles to a portrait
// footprint (detected from the collection's own thumbnails; the catalog stores
// no dimensions). The histogram is sizing-only — nothing histogram-shaped is
// shown in the UI.
const HOME_BINS = 10;
const HOME_UNIT_TARGET = 112; // preferred px per cell; the real cell stretches to fill width
const HOME_GAP = 12; // px gap between cells


// Filler thumbnails are verified to load BEFORE they're drawn, so a broken or
// missing thumbnail never lands in the grid (and there's no flash-then-remove).
// Results are cached across renders so each candidate is checked at most once.
// loose: a cache of backend answers, rebuilt when asked: not view or data
const thumbStatus = new Map(); // path -> "ok" | "bad"
function validateThumb(path) {
  return new Promise((resolve) => {
    const im = new Image();
    im.onload = () => { thumbStatus.set(path, im.naturalWidth > 0 ? "ok" : "bad"); resolve(); };
    im.onerror = () => { thumbStatus.set(path, "bad"); resolve(); };
    im.src = thumbSrc(path);
  });
}

// The frames fit to paint as an actual image on Welcome (covers, nominees, stack
// sheets), best-first: showable, then thumbnails known to load, otherwise
// not-yet-validated ones (optimistic, so a good cover never flashes empty) — but
// NEVER a thumbnail we've test-loaded and found broken. renderHome validates the
// unknowns and re-renders, so a broken thumbnail is dropped, not drawn.
function homeFrames(list) {
  const s = (list || []).filter(homeShowable);
  const ok = s.filter((p) => thumbStatus.get(p) === "ok");
  return ok.length ? ok : s.filter((p) => thumbStatus.get(p) !== "bad");
}

/// Build the 10-bin histogram of per-folder image counts as **equal-frequency
/// (quantile) bins** — each bin holds a similar *number* of collections. This
/// generalizes across libraries: equal-*width* bins made a right-skewed library
/// (many small folders, a few giant shoots) put ~73% of collections in the
/// smallest tile, and the shape swung with whoever's catalog it was. Quantile
/// bins give the same size *mix* for everyone — a few big, some medium, most
/// small. The middle 90% is split into 10 (the top/bottom 5% clamp into the end
/// bins), honouring "10-bin histogram, throw out the highest and lowest 5%".
function buildCountHistogram(counts) {
  const vals = counts.filter((n) => n > 0).sort((a, b) => a - b);
  if (vals.length < 2) {
    return { bin: () => Math.floor(HOME_BINS / 2), edges: [], lo: 0, hi: 0, tally: [], n: vals.length };
  }
  const q = (p) => vals[Math.min(vals.length - 1, Math.max(0, Math.round(p * (vals.length - 1))))];
  // Nine internal boundaries at the deciles of the middle 90%.
  const edges = [];
  for (let k = 1; k < HOME_BINS; k++) edges.push(q(0.05 + (0.9 * k) / HOME_BINS));
  const bin = (n) => {
    let b = 0;
    while (b < edges.length && n >= edges[b]) b++;
    return Math.max(0, Math.min(HOME_BINS - 1, b));
  };
  const tally = new Array(HOME_BINS).fill(0);
  vals.forEach((n) => tally[bin(n)]++);
  return { bin, edges, lo: q(0.05), hi: q(0.95), tally, n: vals.length };
}

// Collection tile footprints in grid cells (w x h): a landscape default and a
// portrait variant, plus how many nominee thumbnails the tile shows. Every
// dimension is a small integer so the tiles pack tightly and 1x1 filler photos
// plug the gaps. Size rises with the histogram bin (tierForBin); orientation
// swaps landscape<->portrait for the medium and large tiers (small stays square,
// which packs cleanest — its cover crop still reads as portrait). Tune this
// table to reshape the layout.
const TILE_TIERS = {
  small:  { wL: 2, hL: 2, wP: 2, hP: 2, thumbs: 0 }, // square; cover only
  medium: { wL: 3, hL: 2, wP: 2, hP: 3, thumbs: 3 },
  large:  { wL: 4, hL: 3, wP: 3, hP: 4, thumbs: 5 },
};

/// Bin 0..9 (low -> high image count) -> size tier. With quantile bins this is
/// ~50% small, ~30% medium, ~20% large, for any library.
function tierForBin(b) {
  if (b <= 4) return "small";
  if (b <= 7) return "medium";
  return "large";
}

/// The image count we size a collection by: its own row in the whole-catalog
/// histogram population (so the metric matches the bins), falling back to the
/// on-disk count the card already carries if the catalog has no row yet.
function countForCollection(c) {
  const key = pathKey(c.path);
  const byPath = homeCountsDerived().byPath;
  const n = byPath.get(c.path);
  return n != null ? n : byPath.get(key) != null ? byPath.get(key) : c.count || 0;
}

/// The size descriptor for one collection tile, from its image count: the tier
/// name plus its landscape/portrait cell spans and nominee count. Falls back to
/// the medium tier until the histogram has been fetched.
function collectionTileSize(c) {
  const hist = homeCountsDerived().hist;
  const tier = hist ? tierForBin(hist.bin(countForCollection(c))) : "medium";
  return { tier, ...TILE_TIERS[tier] };
}

/// Decide a collection tile's orientation from a spread of the collection's own
/// frames, not just its cover. Probe up to six sample thumbnails off-DOM — they
/// are already generated and cached, and physically rotated to their EXIF
/// orientation (see thumbnail_jpeg_inner), so natural width/height reflect how
/// each photo is actually displayed. If most are portrait, swap the tile to its
/// portrait footprint (stashed in data-wport/hport); the dense grid re-packs
/// itself around the new spans. Sampling across the shoot — rather than the two
/// cover frames, which an earlier version used and which are often landscape even
/// in a portrait shoot — is what "if most files in a collection are portrait"
/// actually needs.
///
/// `portrait` is the catalog's own answer, aggregated over the collection's
/// stored display-oriented dimensions (#141). When it is there, use it and load
/// nothing: the probe below is six real image decodes per tile on a screen whose
/// whole job is to paint instantly. The probe stays only as the fallback for a
/// folder the EXIF pass has not reached yet.
function probeOrientation(tile, samplePaths, wPort, hPort, portrait) {
  if (!wPort || !hPort) return;
  const goPortrait = () => {
    if (tile.classList.contains("portrait")) return;
    tile.classList.add("portrait");
    tile.style.gridColumn = `span ${wPort}`;
    tile.style.gridRow = `span ${hPort}`;
  };
  if (portrait != null) {
    if (portrait) goPortrait();
    return;
  }
  const paths = (samplePaths || []).filter(Boolean).slice(0, 6);
  if (paths.length < 2) return;
  let port = 0, land = 0, done = 0;
  const decide = () => {
    const enough = done >= Math.min(3, paths.length) || done === paths.length;
    if (enough && port > land) goPortrait();
  };
  paths.forEach((p) => {
    const im = new Image();
    im.onload = () => {
      done++;
      if (im.naturalHeight > im.naturalWidth * 1.05) port++;
      else if (im.naturalWidth > im.naturalHeight * 1.05) land++;
      decide();
    };
    im.onerror = () => { done++; decide(); };
    im.src = thumbSrc(p);
  });
}

/// Simulate `grid-auto-flow: dense` for a list of [w,h] footprints in a grid of
/// `cols` columns, returning how many rows the pack occupies. Used to size the
/// 1x1 filler count so the layout completes a flush rectangle (no ragged bottom)
/// — the browser does the real packing, this just tells us how many gaps + tail
/// cells there are to fill.
function packHeight(tiles, cols) {
  const grid = [];
  const ensure = (r) => { while (grid.length <= r) grid.push(new Uint8Array(cols)); };
  const fits = (r, c, w, h) => {
    for (let rr = r; rr < r + h; rr++) {
      ensure(rr);
      for (let cc = c; cc < c + w; cc++) if (grid[rr][cc]) return false;
    }
    return true;
  };
  for (const [footprintW, h] of tiles) {
    const w = Math.min(footprintW, cols); // wider than the grid: it takes the whole row, not for ever
    for (let r = 0; ; r++) {
      ensure(r + h - 1);
      let c = 0;
      while (c + w <= cols && !fits(r, c, w, h)) c++;
      if (c + w <= cols) {
        for (let rr = r; rr < r + h; rr++) for (let cc = c; cc < c + w; cc++) grid[rr][cc] = 1;
        break;
      }
    }
  }
  return grid.length;
}

/// A collection tile: double-wide, label below (like stacks). The cover is a
/// crossfading slideshow, and below it a strip of up to four nominee frames —
/// one per stack — so the tile previews what the collection contains. `framed`
/// draws a thin border around the cover.
/// The "collections inside this one" strip. Shared by the early paint (during
/// the scan) and the full render, so they cannot drift.
function childCollectionsHtml() {
  if (!childCollections.length) return "";
  return `<div class="child-colls-head">${childCollections.length} collection${
    childCollections.length === 1 ? "" : "s"
  } in here</div>
   <div class="child-colls">${childCollections
     .map((c, i) => collectionTile(c, i, homeStyle, 3))
     .join("")}</div>`;
}

function wireChildCollections() {
  $("library-body").querySelectorAll(".child-colls .home-coll").forEach((el) => {
    el.onclick = async () => {
      const child = childCollections[Number(el.dataset.i)];
      if (!child) return;
      if (isClosedTile(child) && !(await unlockCollectionIfNeeded(child))) return; // a locked child asks its password first (#707)
      enterCollection(child);
    };
  });
}

function collectionTile(c, i, style, nomineeCount = 4, size = null) {
  if (isClosedTile(c)) {
    // a Locked collection that is not open: its name and a padlock, no frames, no strip (#707)
    return `<div class="home-tile home-coll style-${style}${size ? ` sized tier-${size.tier}` : ""} locked" data-t="coll" data-i="${i}"><div class="art"><div class="cover">${LOCK_ART_HTML}</div></div><div class="cap">${esc(c.name)}</div></div>`;
  }
  const s = homeFrames(c.sample);
  const a = s[0] || "";
  const b = s[1] || a;
  const layers =
    `<img class="thumb ph a on" ${a ? `src="${esc(thumbSrc(a))}"` : ""} data-path="${esc(a)}" alt="">` +
    `<img class="thumb ph b" ${b ? `src="${esc(thumbSrc(b))}"` : ""} data-path="${esc(b)}" alt="">`;
  // On Welcome a collection's size — and how many nominee thumbnails it shows —
  // is driven by its image count via the histogram (see collectionTileSize). In
  // the library's child-collections strip there is no `size`, so it keeps the
  // old fixed count and the fixed-size tile rules.
  const want = size ? size.thumbs : nomineeCount;
  // Welcome is a shop window, not a workbench: a file we can't open is simply
  // left out of the strip rather than shown as a warning the user can't act on
  // from here. The strip shrinks; if too few survive it hides entirely.
  const nominees = homeFrames(c.stacks).slice(0, want);
  // A one- or two-image strip looks odd; only show it once there are a few.
  const strip =
    nominees.length >= 3
      ? `<div class="stack-strip">${nominees
          .map((p) => `<div class="snip"><img class="thumb ph" loading="lazy" decoding="async" src="${esc(thumbSrc(p))}" alt=""></div>`)
          .join("")}</div>`
      : "";
  const sizeStyle = size ? ` style="grid-column:span ${size.w};grid-row:span ${size.h}"` : "";
  const sizeCls = size ? ` sized tier-${size.tier}` : "";
  const portData = size ? ` data-wport="${size.wport}" data-hport="${size.hport}"` : "";
  return `<div class="home-tile home-coll style-${style}${sizeCls}" data-t="coll" data-i="${i}"${sizeStyle}${portData}>
    <div class="art">
      <div class="cover">
        <div class="slideshow">${layers}</div>
        ${strip}
      </div>
    </div>
    <div class="cap">${esc(c.name)}</div></div>`;
}

/// Rotate a collection cover through its frames, crossfading, on a per-tile
/// randomised interval (3–8 s) so the tiles don't pulse in unison. Stops on its
/// own once the tile leaves the DOM (a re-render), so no timers leak.
function wireSlideshow(tile, samplePaths) {
  const s = (samplePaths || []).filter(Boolean).slice(0, 6);
  if (s.length < 2) return;
  const a = tile.querySelector(".slideshow img.a");
  const b = tile.querySelector(".slideshow img.b");
  if (!a || !b) return;
  let idx = 0;
  let front = a; // the layer currently shown
  let back = b;

  // Crossfade only once the next frame can paint, so a cold cache never fades
  // to an empty img (and a broken thumbnail is simply skipped).
  const swapTo = (path) => {
    const url = thumbSrc(path);
    whenPaintable(url).then((ok) => {
      if (!ok || !tile.isConnected) return;
      back.src = url;
      back.classList.add("on");
      front.classList.remove("on");
      [front, back] = [back, front];
    });
  };
  const tick = () => {
    if (!tile.isConnected) return; // re-rendered away — stop
    idx = (idx + 1) % s.length;
    swapTo(s[idx]);
    schedule();
  };
  const schedule = () => setTimeout(tick, (3 + Math.random() * 5) * 1000);
  schedule();
}

function renderHome() {
  const d = homeNow().data;
  const host = $("home-body");
  if (!d) return;
  // Each tile photo's file version, before anything is drawn: a photo changed on disk gets a new thumbnail address (#245).
  noteThumbVersions(Object.entries(d.versions || {}).map(([path, mtime]) => ({ path, mtime })));

  if (!d.has_any) {
    host.innerHTML =
      '<div class="home-empty">Nothing in your library yet. Start by importing a card.</div>';
    return;
  }

  // Import, collections and stacks are the library itself, so they show ahead of
  // filler — but Welcome is a shop window: a tile with NO displayable image is a
  // blank slot, so one whose whole preview set is unsupported/undecodable
  // (e.g. an all-DNG stack) is left off rather than shown empty. `hasFrame`
  // checks showability, not test-loaded status, so a good-but-not-yet-
  // validated tile is never wrongly dropped on first paint.
  const hasFrame = (...lists) => lists.some((l) => (l || []).some(homeShowable));
  const essential = [{ type: "import" }];
  d.recent_collections.forEach((c, i) => { if (hasFrame(c.sample, c.stacks)) essential.push({ type: "coll", i, c }); });
  // Skip single-image "stacks" — a stack of one isn't a stack, and it reads as a
  // stray photo. Keep the original index so the click wiring still resolves.
  d.random_stacks.forEach((p, i) => { if (p.count > 1 && hasFrame(p.sample)) essential.push({ type: "stack", i, p }); });

  // Geometry. The COLUMNS are `1fr` in CSS, so the browser divides the real
  // content width among them — the grid can never overflow the right edge, at any
  // window size. Here we only choose how many columns, and a row height
  // (--home-unit) matching the resulting column width so cells stay ~square.
  // Measure the CONTENT box (clientWidth excludes the scrollbar; subtract
  // padding) — getBoundingClientRect includes padding + scrollbar and was what
  // pushed the grid off the right.
  const gap = HOME_GAP;
  const cs = getComputedStyle(host);
  const padX = parseFloat(cs.paddingLeft) + parseFloat(cs.paddingRight);
  const padY = parseFloat(cs.paddingTop) + parseFloat(cs.paddingBottom);
  const availW = Math.max(240, host.clientWidth - padX);
  const availH = Math.max(240, host.clientHeight - padY);
  const cols = Math.max(4, Math.round((availW + gap) / (HOME_UNIT_TARGET + gap)));
  const unit = (availW - (cols - 1) * gap) / cols; // column width -> row height
  const rowUnits = Math.max(4, Math.floor((availH + gap) / (unit + gap)));

  const collSize = new Map(); // memoize per collection index
  const sizeOf = (i, c) => {
    let s = collSize.get(i);
    if (!s) { s = collectionTileSize(c); collSize.set(i, s); }
    return s;
  };
  // Footprints of the always-shown tiles (import, collections, stacks) in render
  // order. A dense-pack simulation tells us how tall they pack, so we can add
  // exactly enough 1x1 fillers to complete a flush rectangle — and at least fill
  // the viewport (targetRows).
  const bigFoot = essential.map((t) =>
    t.type === "coll" ? [sizeOf(t.i, t.c).wL, sizeOf(t.i, t.c).hL] : [2, 2]
  );
  const bigArea = bigFoot.reduce((n, [w, h]) => n + w * h, 0);
  const targetRows = Math.max(rowUnits, packHeight(bigFoot, cols));
  const fillersNeeded = Math.max(0, cols * targetRows - bigArea);

  // Fillers are 1x1 photos drawn from the collections' and stacks' OWN frames, so
  // a fresh catalog with no develop history still fills (recently-viewed photos
  // alone are often empty). Prefer recent photos, then per-scene stack nominees,
  // then evenly-spread samples; skip frames already on screen as a cover or strip
  // thumbnail so the wall doesn't repeat itself.
  // (not `onScreen`: that is the function the validation below calls to ask whether Home is still the screen)
  const covered = new Set();
  for (const t of essential) {
    if (t.type === "coll") {
      (t.c.sample || []).slice(0, 2).forEach((p) => p && covered.add(p));
      (t.c.stacks || []).slice(0, sizeOf(t.i, t.c).thumbs).forEach((p) => p && covered.add(p));
    } else if (t.type === "stack") {
      (t.p.sample || []).forEach((p) => p && covered.add(p));
    }
  }
  const pool = [];
  const seen = new Set();
  const addFiller = (p) => {
    if (p && !seen.has(p) && !covered.has(p) && homeShowable(p)) { seen.add(p); pool.push(p); }
  };
  d.recent_photos.forEach((ph) => addFiller(ph.path));
  d.recent_collections.forEach((c) => (c.stacks || []).forEach(addFiller));
  d.recent_collections.forEach((c) => (c.sample || []).forEach(addFiller));
  d.random_stacks.forEach((p) => (p.sample || []).forEach(addFiller));

  // Only draw fillers whose thumbnail is known to load; validate the rest in the
  // background and re-render when they resolve, so a broken/missing thumbnail is
  // never drawn (and the grid still fills, since only good ones are counted).
  const shown = [...essential];
  const good = pool.filter((p) => thumbStatus.get(p) === "ok");
  for (let i = 0; i < fillersNeeded && i < good.length; i++) {
    shown.push({ type: "filler", path: good[i] });
  }

  // Validate every image Welcome will actually paint — fillers AND the covers,
  // nominees and stack sheets — then re-render once when they resolve. This is
  // what lets homeFrames drop a broken cover rather than draw it: an unvalidated
  // frame shows optimistically, and if its thumbnail turns out broken this pass
  // marks it `bad` and the re-render swaps it for a good one (or hides it).
  const toValidate = new Set();
  if (good.length < fillersNeeded) {
    pool.filter((p) => !thumbStatus.has(p)).slice(0, fillersNeeded - good.length + 12).forEach((p) => toValidate.add(p));
  }
  for (const t of essential) {
    const lists = t.type === "coll" ? [t.c.sample, t.c.stacks] : t.type === "stack" ? [t.p.sample] : [];
    for (const l of lists) (l || []).filter(homeShowable).slice(0, 8).forEach((p) => { if (!thumbStatus.has(p)) toValidate.add(p); });
  }
  if (toValidate.size) {
    Promise.all([...toValidate].map(validateThumb)).then(() => {
      if (onScreen("home")) renderHome();
    });
  }

  host.style.setProperty("--home-cols", cols);
  host.style.setProperty("--home-unit", unit + "px");
  host.style.setProperty("--home-gap", gap + "px");
  host.innerHTML =
    `<div class="home-grid">` +
    shown
      .map((t) => {
        if (t.type === "import") {
          // an import that was cut off (the app closed or crashed mid-copy) is said here: the Import screen has the
          // one-click Finish (it needs the card), and nothing is copied unasked (#551)
          const cut = (homeNow().data && homeNow().data.unfinished_imports) || 0;
          return `<div class="home-tile home-import" data-t="import"${cut ? ` title="${cut === 1 ? "An import didn't finish" : `${cut} imports didn't finish`}: open Import to finish ${cut === 1 ? "it" : "them"} (the card is needed)"` : ""}>
            <div class="art"><span class="big">+</span></div>
            <div class="cap">Import photos${cut ? `<br><small class="home-unfinished">${cut === 1 ? "1 import didn't finish" : `${cut} imports didn't finish`}</small>` : ""}</div></div>`;
        }
        if (t.type === "coll") {
          const z = sizeOf(t.i, t.c);
          return collectionTile(t.c, t.i, homeStyle, 4, {
            tier: z.tier, thumbs: z.thumbs, w: z.wL, h: z.hL, wport: z.wP, hport: z.hP,
          });
        }
        if (t.type === "stack") {
          const p = t.p;
          // Same scattered treatment as the catalog stacks (shared stackSheets),
          // seeded from the stack's identity so it's stable across visits.
          const seed = strHash(`${p.collection}|${p.name || ""}|${p.count}`);
          const sheets = stackSheets(homeFrames(p.sample), seed);
          return `<div class="home-tile home-stack" data-t="stack" data-i="${t.i}">
            <div class="art">${sheets}</div>
            <div class="cap">${esc(p.name || (p.count === 1 ? "1 image" : p.count + " images"))}</div></div>`;
        }
        // 1x1 filler: a single frame of film — sprocket bands top & bottom, the
        // image inset and the whole frame scaled to ~80% of the cell (JW asked
        // for this look back). The `.holes` bands are painted by CSS.
        return `<div class="home-tile home-photo" data-t="filler" data-path="${esc(t.path)}">
          <div class="art"><div class="holes"></div><div class="frame"><img class="thumb ph" loading="lazy" decoding="async" src="${esc(thumbSrc(t.path))}" alt=""></div><div class="holes"></div></div></div>`;
      })
      .join("") +
    `</div>`;

  const openColl = async (path, focusFrame) => {
    const c = await invoke("library_describe", { path }).catch(() => null);
    if (c) enterCollection(c, focusFrame);
  };
  host.querySelectorAll(".home-tile").forEach((el) => {
    const t = el.dataset.t;
    const i = Number(el.dataset.i);
    if (t === "import") el.onclick = () => showView("import");
    else if (t === "coll") {
      const coll = d.recent_collections[i];
      el.onclick = () => openColl(coll.path);
      wireSlideshow(el, homeFrames(coll.sample));
      if (!el.classList.contains("tier-small"))
        probeOrientation(el, (coll.sample || []).filter(homeShowable), Number(el.dataset.wport || 0), Number(el.dataset.hport || 0), coll.portrait);
    } else if (t === "filler") {
      el.onclick = () => openInDevelop(el.dataset.path);
      // A filler is disposable: if its thumbnail can't load, drop the whole tile
      // rather than leave a broken-image glyph in the grid. The dense layout
      // re-packs to close the hole.
      const im = el.querySelector("img");
      if (im) {
        if (im.complete && im.naturalWidth === 0) el.remove();
        else im.addEventListener("error", () => el.remove(), { once: true });
      }
    }
    else if (t === "stack") {
      const p = d.random_stacks[i];
      const ps = homeFrames(p.sample);
      const anchor = ps[0] && ps[0].split(/[\\/]/).pop();
      el.onclick = () => openColl(p.collection, anchor);
      wireStackScrub(el, ps);
    }
  });

  // Orientation is decided per collection in the wiring loop above
  // (probeOrientation), which grows mostly-portrait tiles taller once their
  // sample thumbnails report real dimensions; the dense grid re-packs itself.
}

tabs.home.onclick = () => showHome(); // showHome always refetches

// ------------------------------------------------ hooks for the command palette
// ui/palette.js is the component; these are the parts only this file can answer: what is
// open, what is selected, which tile a photo is. Nothing here decides anything.

/// The stack that is open, or null. closeLoupe() clears openGrouping but leaves openLoupeG
/// holding the last one, so openGrouping is what says a drawer is up.
/// The photo `/full` opens: the drawer's focused frame, else its first shown one.
function paletteFullTarget(g) {
  const shown = fullViewFrames(g);
  const at = shown.find((f) => f.filename === focusFile) || shown[0];
  return at ? at.path : null;
}

function paletteOpenStack() {
  return openGrouping && stackOpen() ? openLoupeG : null;
}

/// The photos a command or a search may name (docs/design/command-palette.md section 4):
/// in Develop the open photo only (a search there looks through the open collection, since
/// Enter steps to the result); in Library the open stack, else the open collection; nowhere
/// else. Each is { filename, path }.
function paletteTargets(forSearch = false) {
  const develop = onScreen("develop");
  if (develop && !forSearch) {
    return currentDevelopPath ? [{ filename: currentDevelopPath.split(/[\\/]/).pop(), path: currentDevelopPath }] : [];
  }
  if (!develop && !onScreen("library")) return [];
  // Only what the filter leaves on screen: a match must name a photo you can see (#591).
  if (!develop && paletteOpenStack()) return paletteOpenStack().frames.filter((f) => framePasses(f.path)).map((f) => ({ filename: f.filename, path: f.path }));
  return visibleStacks(groupings, flagFilter).flatMap((g) => g.frames.map((f) => ({ filename: f.filename, path: f.path })));
}

/// What "." names, as the keyboard sees it and not expanded: in Develop the open photo;
/// in an open stack the selected frames, else the one under the cursor; on the grid the
/// selected stacks. { stacks: [keys], frames: [paths] }.
function paletteSelection() {
  if (onScreen("develop")) {
    return { stacks: [], frames: currentDevelopPath ? [currentDevelopPath] : [] };
  }
  const open = paletteOpenStack();
  if (open) {
    const files = frameSelection.size ? [...frameSelection] : focusFile ? [focusFile] : [];
    const byFile = new Map(open.frames.map((f) => [f.filename, f.path]));
    return { stacks: [], frames: withBracketMates(files).map((f) => byFile.get(f)).filter(Boolean) };
  }
  return { stacks: [...selectedGroupings], frames: [] };
}

/// The stack a stack command means by ".": the open one, else the selected ones.
function paletteStacks() {
  const open = paletteOpenStack();
  if (open) return [open];
  return groupings.filter((g) => selectedGroupings.has(g.key));
}

/// Border the tiles for these photo paths and scroll the first into view; none clears.
/// A photo inside a stack that is not open gets its stack's tile bordered (the stack opens
/// only when the palette is told to, never as the match narrows).
function markTarget(paths) {
  document.querySelectorAll(".palette-target").forEach((n) => n.classList.remove("palette-target"));
  let first = null;
  for (const p of paths || []) {
    const lower = pathKey(p);
    let el = null;
    const open = paletteOpenStack();
    if (open) {
      const f = open.frames.find((x) => pathKey(x.path) === lower);
      if (f) el = document.querySelector(`.stack-loupe figure[data-file="${CSS.escape(f.filename)}"]`);
    } else {
      const g = groupings.find((x) => x.frames.some((f) => pathKey(f.path) === lower));
      if (g) el = document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"]`);
    }
    if (el) {
      el.classList.add("palette-target");
      first = first || el;
    }
  }
  if (first) first.scrollIntoView({ block: "nearest" });
}

/// Go to a photo and select it: Develop opens it; Library opens its stack if it has one,
/// then selects the frame (or the single's tile) and scrolls to it.
function paletteGoTo(path) {
  const lower = pathKey(path);
  const g = groupings.find((x) => x.frames.some((f) => pathKey(f.path) === lower));
  if (!g) return false;
  const frame = g.frames.find((f) => pathKey(f.path) === lower);
  if (onScreen("develop")) {
    openInDevelop(frame.path, g);
    return true;
  }
  if (g.frames.length > 1 || g.count > 1) {
    if (openGrouping !== g.key || !stackOpen()) {
      const prev = document.querySelector(".stack-loupe:not(.leaving)");
      if (prev && stackOpen()) { // another stack is open: the drawer switches (a timer), and the switch lands on THIS photo, not the stack's first (#851)
        switchStack(g, prev, { focus: "file", file: frame.filename, select: true, preview: previewViewIsOpen() });
        return true;
      }
      const tile = document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"] .stack`);
      expandStack(g, tile);
    }
    const panel = document.querySelector(".stack-loupe .frame-panel");
    focusFile = frame.filename;
    frameSelection = new Set([frame.filename]);
    frameAnchor = frame.filename;
    if (panel) {
      paintFrameSelection(panel);
      panel.querySelector(`figure[data-file="${CSS.escape(frame.filename)}"]`)?.scrollIntoView({ block: "nearest" });
    }
    return true;
  }
  selectedGroupings.clear();
  selectedGroupings.add(g.key);
  paintGroupingSelection();
  updateGroupingMergeBar();
  document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"]`)?.scrollIntoView({ block: "nearest" });
  return true;
}

/// Enter on an "elsewhere" row (docs/design/command-palette.md section 3a): a photo opens its
/// collection and its stack, a stack opens the collection and the stack, a collection opens
/// as it is, with no filter (JW, 2026-10-11, #753; enterCollection clears one left from before). `hit` is a library_search row.
async function paletteGoElsewhere(hit, text) {
  const c = await invoke("library_describe", { path: hit.collection }).catch(() => null);
  if (!c) return false;
  if (hit.kind === "collection") {
    await enterCollection(c);
  } else {
    await enterCollection(c, hit.kind === "photo" ? hit.name : hit.member || undefined);
  }
  return true;
}


// ---- the grid's thumbnails well ahead of the scroll, and a measure of how long they take (#872) ----------------------------------------
// JW (2026-11-08): scrolling up a collection, "the thumbnails are drawing as they are exposed", where he expected them well ahead.
// The browser starts a lazy image (`loading="lazy"`) only about 1250 px from the viewport, which at a fast wheel is half a second: any
// answer slower than that arrives after its tile is in view. (Measured in headless Chrome, 163 stacks and 815 tiles at 2500 px/s: with an
// answer in 3 ms every tile is ready when it appears; with 500 ms a third arrive late, with `content-visibility` or without it.) So the
// tiles within THUMB_AHEAD_VIEWPORTS viewports either side of the grid's scroller are made eager: the request goes out well before it is
// needed, and a tile further off stays lazy, so a big library is never asked for all at once.
const THUMB_AHEAD_VIEWPORTS = 4;

/// Make a tile eager once it is within the look-ahead of the scroller. `scroller` is the element that scrolls the grid, `body` where the
/// tiles are (drawn and redrawn by innerHTML: a MutationObserver finds the new ones).
function thumbAheadWatch(scroller, body) {
  if (!scroller || !body || typeof IntersectionObserver !== "function" || typeof MutationObserver !== "function") return null;
  const io = new IntersectionObserver(
    (entries) => {
      for (const e of entries) {
        if (!e.isIntersecting) continue;
        e.target.loading = "eager";
        io.unobserve(e.target);
      }
    },
    { root: scroller, rootMargin: `${THUMB_AHEAD_VIEWPORTS * 100}% 0px` }
  );
  const lazy = (n) => (n.nodeType !== 1 ? [] : n.matches("img.thumb[loading=lazy]") ? [n] : [...n.querySelectorAll("img.thumb[loading=lazy]")]);
  const mo = new MutationObserver((muts) => muts.forEach((m) => m.addedNodes.forEach((n) => lazy(n).forEach((i) => io.observe(i)))));
  mo.observe(body, { childList: true, subtree: true });
  lazy(body).forEach((i) => io.observe(i));
  return { io, mo };
}

/// How long the thumb:// requests take as the page sees them (from the request to the last byte: the wait for the handler, the handler's own
/// time and the transfer), and how fast the grid was scrolled, as one `thumbs.served` event every THUMB_REPORT_MS while there are any. The
/// handler writes its own `thumb.served` (by how each answer was made): the two together say where a tile's time went.
const THUMB_REPORT_MS = 3000;

function thumbServedWatch(scroller) {
  if (typeof PerformanceObserver !== "function" || typeof EvLog === "undefined") return null;
  let ms = [];
  let fastest = 0; // the fastest scroll in the window, px per second
  let at = 0;
  let top = 0;
  if (scroller) {
    scroller.addEventListener(
      "scroll",
      () => {
        const now = performance.now();
        if (at && now > at) fastest = Math.max(fastest, (Math.abs(scroller.scrollTop - top) / (now - at)) * 1000);
        at = now;
        top = scroller.scrollTop;
      },
      { passive: true }
    );
  }
  const obs = new PerformanceObserver((list) => {
    for (const e of list.getEntries()) if (e.name.startsWith("http://thumb.localhost/")) ms.push(e.responseEnd - e.startTime);
  });
  try {
    obs.observe({ type: "resource", buffered: false });
  } catch (_) {
    return null;
  }
  const report = () => {
    if (!ms.length) return;
    const v = ms.sort((a, b) => a - b);
    const q = (p) => Math.round(v[Math.round((v.length - 1) * p)]);
    EvLog.event("thumbs.served", { n: v.length, extra: { p50: q(0.5), p90: q(0.9), max: q(1), scroll_px_s: Math.round(fastest) } });
    ms = [];
    fastest = 0;
  };
  return { obs, timer: setInterval(report, THUMB_REPORT_MS), report };
}

if (typeof document !== "undefined" && document.getElementById("view-library")) {
  thumbAheadWatch(document.getElementById("view-library"), document.getElementById("library-body"));
  thumbServedWatch(document.getElementById("view-library"));
}
