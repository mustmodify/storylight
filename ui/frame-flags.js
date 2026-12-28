// --- pick / reject flags ------------------------------------------------

const flagOf = (path) => unitFlagOf(path);
/// A photo's flag in words, as Develop's Info card shows it.
const flagWord = (path) => ({ 1: "pick", 2: "keep", "-1": "reject" })[flagOf(path)] || "none";
/// The word a flag value goes by in a request and in the log (undecided: "clear"), and the letter the filter knows it by (#1073: Keep is "k").
const flagRequestWord = (v) => ({ 1: "pick", 2: "keep", "-1": "reject" })[v] || "clear";
const flagLetter = (v) => (v === 1 ? "p" : v === 2 ? "k" : v === -1 ? "r" : "u");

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
/// The filter is a set of flags to show, any of pick (p), keep (k), undecided (u), reject (r) (#592, #642, #1073).
/// "all" and "picks" are presets of it; the Filter card and the palette's /show ask for any other. It is
/// kept as the letters of its flags, with the presets under their names.
const FILTER_LETTERS = { all: "pkur", picks: "p" };
/// The Filter card's Shortlisted box (#839) is one more letter, "s", after the flags: "ps" shows the shortlisted photos that are picked, "purs"
/// all the shortlisted photos whatever their flag, "s" none (no flag chosen), no "s" the shortlist does not narrow anything. It narrows
/// the flag choice (AND), it never widens it.
const filterParts = (filter) => {
  const [head, shapes = "plo"] = String(filter).split("|");
  const l = String(FILTER_LETTERS[head] || head);
  return { flags: l.replace(/s/g, ""), shortlisted: l.includes("s"), orientation: ["p", "l", "o"].filter((c) => shapes.includes(c)).join("") };
};
/// An optional "|" part narrows by the shape the photo shows (#1101), after crop and rotation: p portrait, l landscape, o other (square or nearly).
/// No "|" is every shape. A photo whose size is not stored yet passes under any choice.
function shownShape(path) {
  return { portrait: "p", landscape: "l", square: "o" }[orientationOf(shownAspect(path))] || null;
}
/// The tools (MCP) take this same filter and apply it in Rust, `storylight_library::filter`. The two copies of the rule are run against one case file,
/// crates/library/filter_cases.json (Rust tests; tools/ui-smoke checks.js). A new filter kind goes into both and the cases in ONE change.
/// Is no flag chosen (nothing shown)? The empty filter lasts seconds (below); with Shortlisted on it is "s".
const emptyFlagFilter = (filter) => {
  const p = filterParts(filter);
  return !p.flags || !p.orientation;
};
// `flagFilter` is an accessor over view.library.flagFilter (ui/state/page.js), "all" to start
const filterOn = () => flagFilter !== "all";

/// The filter for these flag letters and shape letters ("pkur" and "plo" = everything): a button's name when one matches.
const filterForLetters = (letters, shapes = "plo") => {
  const l = ["p", "k", "u", "r"].filter((c) => String(letters).replace(/n/g, "u").includes(c)).join(""); // "" = no flag chosen: nothing is shown
  const chosen = ["p", "l", "o"].filter((c) => String(shapes).includes(c)).join("");
  const flags = String(letters).includes("s") ? l + "s" : l; // Shortlisted narrows whatever the flags are (#839)
  if (chosen !== "plo") return `${flags}|${chosen}`;
  return Object.keys(FILTER_LETTERS).find((k) => FILTER_LETTERS[k] === flags) || flags;
};

/// The filter a Filter card's checked boxes say.
const filterOfCard = (card) => {
  const checked = (attr) => [...card.querySelectorAll(`input[${attr}]:checked`)].map((i) => i.getAttribute(attr)).join("");
  return filterForLetters(checked("data-flag"), checked("data-shape"));
};

/// How many photos of the whole collection carry each flag, how many are shortlisted `s`, and how many show each shape (`shape.p`, `.l`, `.o`, and
/// `.none` not measured yet): the Filter card's counts, not what the filter shows.
function flagCounts() {
  orientAsk(); // the crops the shapes need
  const n = { p: 0, k: 0, u: 0, r: 0, s: 0, shape: { p: 0, l: 0, o: 0, none: 0 } };
  const seen = new Set(), listed = new Set();
  for (const g of groupings) {
    for (const f of g.frames || []) {
      const unit = unitKeyOf(f.path);
      if (shortlistedOf(f.path) && !listed.has(unit)) { listed.add(unit); n.s++; }
      if (seen.has(unit)) continue;
      seen.add(unit);
      n[flagLetter(flagOf(f.path))]++;
      n.shape[shownShape(f.path) || "none"]++;
    }
  }
  return n;
}

/// Does one frame survive `filter`?
const framePassesFilter = (filter, path) => {
  if (filter === "all") return true;
  const { flags, shortlisted, orientation } = filterParts(filter);
  if (shortlisted && !shortlistedOf(path)) return false;
  if (orientation !== "plo") {
    const shape = shownShape(path);
    if (shape ? !orientation.includes(shape) : !orientation) return false;
  }
  const f = flagOf(path);
  return flags.includes(flagLetter(f));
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
  return graceOrder(sortStacks(filterStacks(list, filter), sortKeys.collection, flagOf)); // a rating sort waits a moment before it moves a stack (#1105)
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
    const made = Object.assign({}, g, { frames, count: frames.length, hidden: g.frames.length - frames.length, hiddenPhotos: unitCount(g.frames) - unitCount(frames) });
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
    // the emptied group is ticked again, the rest (a Shortlisted box, the other group) stays
    const p = filterParts(flagFilter);
    const back = filterForLetters((p.flags || "pkur") + (p.shortlisted ? "s" : ""), p.orientation || "plo");
    if (openCollection) setFlagFilter(back);
    else flagFilter = back;
  }, 1000);
}

/// Each collection's own last filter (#1044), by path key, for the session: opening another collection shows ITS filter, or none, so a shortlist
/// filter set on one shoot never carries into the next and shows "0 of 21".
function rememberCollectionFilter(v) {
  if (openCollection) SL.dispatch({ type: "library.filterOf.set", key: pathKey(openCollection.path), filter: v });
}
/// The filter `c` was last left with, "all" when it had none.
const filterOfCollection = (c) => SL.getState().view.library.filters[pathKey(c.path)] || "all";

function setFlagFilter(v) {
  flagFilter = v;
  rememberCollectionFilter(v);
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
    paintShowAll(empty, !anyVisible && filterOn() && !emptyFlagFilter(flagFilter));
    empty.classList.toggle("no-flags", emptyFlagFilter(flagFilter)); // nothing chosen: the empty state says so (index.html)
  }
  paintFilterCounts(flagCounts()); // a flag changed (or a stack arrived): the card's counts follow
  paintCollectionViewCard();
  const slCard = document.getElementById("card-filter-grid"); // the Grid view's own Filter card follows the filter, whoever changed it
  if (slCard) {
    const p = filterParts(flagFilter);
    slCard.querySelectorAll("input[data-flag]").forEach((i) => (i.checked = i.dataset.flag === "s" ? p.shortlisted : p.flags.includes(i.dataset.flag)));
    slCard.querySelectorAll("input[data-shape]").forEach((i) => (i.checked = p.orientation.includes(i.dataset.shape)));
  }
}

/// A photo's size or crop arrived, or changed: under a shape filter the frames that pass may have, so the screen is drawn again; the card's counts
/// follow either way.
function shapesChanged() {
  if (!openCollection) return;
  if (filterParts(flagFilter).orientation === "plo") return paintFilterCounts(flagCounts());
  renderCollectionLive(stackOpen());
  reorderOpenDrawer();
  applyFlagFilter();
}

/// The empty state of a filter that leaves nothing shown (#1044): says so and offers one button, "Show all N photos", which clears the
/// filter. `want` is whether it is up.
function paintShowAll(body, want) {
  let box = body.querySelector(":scope > .filter-empty");
  const total = unitCount(groupings.flatMap((g) => g.frames));
  if (!want || !total) {
    if (box) box.remove();
    return;
  }
  const label = `Show all ${total} photo${total === 1 ? "" : "s"}`;
  if (!box) {
    box = document.createElement("div");
    box.className = "filter-empty";
    box.innerHTML = `<div class="filter-empty-msg">0 of ${total} photos shown: nothing matches this filter.</div><button type="button" class="btn small filter-empty-btn"></button>`;
    box.querySelector("button").onclick = () => setFlagFilter("all");
    body.appendChild(box);
  }
  box.querySelector(".filter-empty-msg").textContent = `0 of ${total} photos shown: nothing matches this filter.`;
  box.querySelector("button").textContent = label;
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
  const all = groupings.flatMap((g) => g.frames);
  const total = unitCount(all);
  const sl = shortlistCount(); // "· 15 on the shortlist" (#839), only when there is one
  const onList = sl ? ` \u00b7 ${sl} on the shortlist` : "";
  // the collection's own count is in photos and may run ahead of the frames loaded; once they are all here, they are the count
  const known = openCollection && openCollection.count != null ? openCollection.count : total;
  if (!filterOn()) return plural(all.length >= known ? total : known, "photo") + onList;
  const shown = unitCount(visibleStacks(groupings, flagFilter).flatMap((g) => g.frames));
  return `${shown} of ${total} photos shown${onList}`;
}

/// The open drawer's count under the filter: "3 photos \u00b7 9 hidden".
function loupeSubText(g) {
  const v = visibleStacks([g], flagFilter)[0];
  const shown = v ? unitCount(v.frames) : 0;
  const hidden = unitCount(g.frames) - shown;
  return `${shown} photo${shown === 1 ? "" : "s"}${hidden ? ` \u00b7 ${hidden} hidden` : ""}`;
}

function paintFlags(panel, { selectionOnly = false } = {}) {
  if (drawerOwnsFigures(panel)) {
    drawerRefresh(panel);
  } else {
    panel.querySelectorAll("figure").forEach((fig) => {
      const f = flagOf(fig.dataset.path);
      fig.classList.toggle("pick", f === 1);
      fig.classList.toggle("keep", f === 2);
      fig.classList.toggle("reject", f === -1);
      fig.classList.toggle("shortlisted", shortlistedOf(fig.dataset.path) && shortlistMarkShown("stacks"));
      const badge = fig.querySelector(".flag-badge");
      if (badge) badge.textContent = f === 1 ? "⚑" : f === 2 ? "✓" : f === -1 ? "✕" : "";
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
  slog(`flag ${flagRequestWord(flag)}: ${paths.length} frame${paths.length === 1 ? "" : "s"}`);
  // Auto-advance (#83): culling a stack becomes P P X P instead of alternating
  // with the arrow keys. Only when exactly ONE photo was flagged (a bracket is one), not when the
  // selection is empty — `moveFocus` sets the selection to the focused
  // frame, so after the first advance the selection is never empty again.
  // Flagging a real multi-frame selection is a deliberate batch, and moving the
  // cursor afterwards would be surprising.
  if (advance || (advanceOnFlag() && photoCount(files) === 1)) advanceAfterFlag();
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
  const [n, k, y] = [key("rejectNext"), key("keepNext"), key("pickNext")];
  const word = (letter, rest) => (letter === rest[0].toUpperCase() ? `(${letter})${rest.slice(1)}` : `${letter} (${rest})`);
  return `Alternately, you can use ${y} (Yes), ${word(k, "Keep")} or ${word(n, "Nope")} to flag and move on.`;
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
    const { pick, keep, rej, undecided } = stackFlagCounts(g);
    if (isStackTile(g)) {
      // A stack: the bar, the corner badge and the numbers the bar's hover shows.
      const badge = stackBadge({ pick, keep, rej, undecided });
      const count = stack.querySelector(".count");
      if (count) {
        count.textContent = badge.text;
        count.className = `count ${badge.cls}`;
      }
      const bar = n.querySelector(".flag-bar");
      if (bar) bar.innerHTML = stackBarHtml({ pick, keep, rej, undecided });
      const stats = stack.querySelector(":scope > .card-stats");
      if (stats) stats.innerHTML = stackStatsHtml(g, { pick, keep, rej, undecided }, timeRange(g.start, g.end));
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
    if (!pick && !keep && !rej) {
      if (badge) badge.remove();
      return;
    }
    if (!badge) {
      badge = document.createElement("span");
      stack.appendChild(badge);
    }
    badge.textContent = pick ? "\u2691" : keep ? "\u2713" : "\u2715";
    badge.className = `count ${pick || keep ? "done" : "rejected"}`;
    badge.dataset.single = "1"; // a single's flag, not a stack's count
    badge.title = pick ? "Picked" : keep ? "Kept" : "Rejected";
  });
}

/// Flag every frame in the given grouping keys (default: the grid selection) as
/// pick (1), reject (-1) or clear (0), and persist. Optimistic like applyFlag.
async function applyGridFlag(flag, keys) {
  // the picked photos that are shown now (#1042); `keys` names cards, for a caller that flags whole cards by key
  const paths = keys && keys.length ? [...new Set(groupings.filter((g) => keys.includes(g.key)).flatMap((g) => g.frames.map((f) => f.path)))] : selectedPhotoPaths();
  if (!paths.length) return;
  flagSet(paths, flag, "grid flag set");
  slog(`flag ${flagRequestWord(flag)}: ${paths.length} frame${paths.length === 1 ? "" : "s"} (grid)`);
}

// Every flag change, whoever made it — this screen, Claude over MCP, an undo or
// a redo — arrives as one photo.flag.changed fact. Repaint from it, so the screen
// always shows what the catalog now holds. Keys are canonical paths, the same
// keys library_flags returns.
// A decode refused a camera we can't develop yet (#1087): its tile says so, in the engine's words.
if (window.Bus) window.Bus.on("library/undevelopable", (p) => {
  if (p && p.path && p.why) SL.dispatch({ type: "fact/photo.undevelopable", path: p.path, why: p.why });
});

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
    if ((a.flag || 0) !== (b.flag || 0) || !!a.shortlisted !== !!b.shortlisted || (a.undevelopable || "") !== (b.undevelopable || "")) changed.push(k);
  }
  if (!changed.length) return;
  syncGridDrawer(); // the Grid view with Shortlisted ticked: a photo that came on or off the shortlist comes into or leaves it (first: it reads the order the drawer was settled in, which a re-rank below would replace)
  rankingAfterFlag(changed);
  const panel = document.querySelector(".stack-loupe .frame-panel");
  if (panel) paintFlags(panel);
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
        Bus.request("ingest.settings.set", { settings: { hdr_confirm_undo: false } }) // only the field this owns (#1062)
          .then((stored) => { if (stored && typeof stored === "object") SL.dispatch({ type: "fact/settings.loaded", settings: stored }); })
          .catch((e) => slog(`settings not saved: ${e}`, "warn"));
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
  if (!stackKeysSelectedNow().has(g.key)) {
    selectedGroupings.clear();
    selectedGroupings.add(g.key);
    paintGroupingSelection();
    updateGroupingMergeBar();
  }
  // What the flags take is the picked photos that are shown now (#1042): "2 stacks" while nothing of them is hidden, else the photos.
  const words = selectionWords();
  const n = words.stacks;
  const noun = n === 1 ? (g.count === 1 ? "photo" : "stack") : "stacks";
  const flagWhat = words.hidden || !words.whole ? plural(words.photos, "photo") : `${n} ${noun}`;
  const items = [
    { label: `Pick ${flagWhat}`, act: "pick" },
    { label: `Keep ${flagWhat}`, act: "keep" },
    { label: `Reject ${flagWhat}`, act: "reject" },
    { label: "Clear flag", act: "unflag" },
    { sep: true },
    ...rotateMenuItems(words.photos, rotateOffline()),
  ];
  // One card selected: it can be named from here (a single photo too, JW 2026-11-08: "name stack should only be an option for one
  // stack (or one photo)"). Several selected: no name, a name belongs to one. Clicking a card's label names it as well.
  if (n === 1) items.push({ sep: true }, { label: g.name ? "Rename…" : g.count > 1 ? "Name stack…" : "Name photo…", act: "rename" });
  if (n >= 2) items.push({ label: `Merge ${n} stacks`, act: "merge" });
  // The photos inside the selected stacks, not the stacks: the same move as the drawer's frame menu (#717).
  const photos = gridSelectedFiles();
  // The shortlist is for photos: offered only when every selected card is a single photo (#873); a stack is not shortlisted as a whole.
  const allSingles = [...stackKeysSelectedNow()].every((k) => { const c = groupings.find((x) => x.key === k); return c && c.count === 1; });
  items.push({ sep: true }, { label: `Move ${photos.length} photo${photos.length === 1 ? "" : "s"} to a new collection…`, act: "collection" });
  if (allSingles) items.push({ label: gridShortlistMenuLabel(gridLabelPaths()), act: "shortlist" });
  const what = cardPhotoToCopy(); // a photo's card: the photo; a stack's: its cover (#1187)
  items.push(copyImageItem(what), { label: copyPathLabel(gridSelectedPaths().length, openCollection && openCollection.offline), act: "copypath" });
  items.push({ label: `Export ${plural(photos.length, "photo")}…`, act: "export" }); // #1043: the selected photos (those shown now), on the Export screen
  items.push(...removeMenuItems(photos.length));
  const menu = document.createElement("div");
  menu.id = "frame-menu";
  menu.className = "ctx-menu";
  menu.innerHTML = items.map(ctxItemHtml).join("");
  document.body.appendChild(menu);
  placePopup(menu, { x, y });

  wireCopyImage(menu, what);
  menu.querySelector('[data-mact="pick"]').onclick = () => { hideFrameMenu(); applyGridFlag(1); };
  menu.querySelector('[data-mact="keep"]').onclick = () => { hideFrameMenu(); applyGridFlag(2); };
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
  wireRotateMenu(menu, selectedPhotoPaths());
  menu.querySelector('[data-mact="copypath"]').onclick = () => { hideFrameMenu(); copyPathsToClipboard(gridSelectedPaths()); };
  menu.querySelector('[data-mact="export"]').onclick = () => { hideFrameMenu(); openExportScreen("selected"); };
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
      await mergeAndActivate([...stackKeysSelectedNow()]);
    } catch (e) {
      alert(`Could not merge these stacks: ${e}`);
    }
  };
}

/// The Bento's tiles stand in no rows (#1182): of those wholly below (`dir` 1) or above (-1) `cur` and in line with it, the closest, and of
/// equals the one whose horizontal centre is nearest; null when there is none.
function nearestBeyond(els, cur, dir) {
  const c = cur.getBoundingClientRect(), mid = (r) => r.left + r.width / 2;
  let best = null, bestAt = null;
  for (const f of els) {
    const r = f.getBoundingClientRect();
    const away = dir > 0 ? r.top - c.bottom : c.top - r.bottom;
    if (away < -1) continue;
    const aside = r.left < c.right && c.left < r.right ? 0 : 1;
    const at = [aside, Math.round(away / 2), Math.abs(mid(r) - mid(c))];
    if (!bestAt || at[0] - bestAt[0] < 0 || (at[0] === bestAt[0] && (at[1] < bestAt[1] || (at[1] === bestAt[1] && at[2] < bestAt[2])))) { best = f; bestAt = at; }
  }
  return best;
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
  const best = cur && (cur.parentElement.classList.contains("bento") ? nearestBeyond : nearestInNextRow)(figs, cur, dir);
  if (!best) return 0;
  const order = loupeFrames.map((f) => f.filename);
  return order.indexOf(best.dataset.file) - order.indexOf(cur.dataset.file);
}

/// Of `els` (laid out in rows), the one in the next row down (`dir` 1) or up (-1) from `cur` whose horizontal centre is nearest `cur`'s; null when
/// there is no such row. The drawer's frames and the collection's cards share it (#905, #1011).
function nearestInNextRow(els, cur, dir) {
  const box = (f) => f.getBoundingClientRect();
  const mid = (f) => box(f).left + box(f).width / 2;
  const beyond = els.filter((f) => (dir > 0 ? box(f).top > box(cur).top + 1 : box(f).top < box(cur).top - 1));
  if (!beyond.length) return null;
  const rowTop = (dir > 0 ? Math.min : Math.max)(...beyond.map((f) => box(f).top));
  return beyond
    .filter((f) => Math.abs(box(f).top - rowTop) < 2)
    .reduce((a, f) => (Math.abs(mid(f) - mid(cur)) < Math.abs(mid(a) - mid(cur)) ? f : a));
}

/// Move the focus cursor by `delta` frames, select just that frame, scroll to it. With `extend` (Shift held, #1011) the selection is instead the
/// range from the anchor to the new frame, and the anchor stays: moving back toward it shrinks the range. No usable anchor: the frame the cursor
/// was on becomes the anchor.
function moveFocus(delta, extend = false) {
  const panel = document.querySelector(".stack-loupe .frame-panel");
  if (!panel || !loupeFrames.length) return;
  const order = loupeFrames.map((f) => f.filename);
  const from = focusFile && order.includes(focusFile) ? focusFile : null;
  let i = focusFile ? order.indexOf(focusFile) : -1;
  i = Math.max(0, Math.min(order.length - 1, (i < 0 ? 0 : i) + delta));
  focusFile = order[i];
  noteStackFocus();
  const range = extend ? rangeBetween(order, order.includes(frameAnchor) ? frameAnchor : (from || focusFile), focusFile) : null;
  if (range) {
    if (!order.includes(frameAnchor)) frameAnchor = from || focusFile;
    frameSelection = new Set(range);
  } else {
    frameSelection = new Set([focusFile]);
    frameAnchor = focusFile;
  }
  paintFrameSelection(panel);
  winnowShowFocus(); // Winnow: the arrows cross page edges
  const fig = panel.querySelector(`figure[data-file="${CSS.escape(focusFile)}"]`);
  if (fig) scrollFrameNear(fig);
  previewViewFollow(); // an open preview-view shows the frame the cursor is on
}

/// A short note near the bottom of the window for a key that had nothing to act on;
/// it goes away by itself.
function showKeyHint(text) {
  StatusModel.news(text); // a producer of news: the toast renderer (ui/status-card.js) draws it, one at a time, for 2.5 s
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
  // default lists but keep their own job here, a step to the photo above or below (the nearest horizontal centre in the
  // row above or below, Lightroom's rule; in a one-column list that is the previous or next); any other key of the two
  // moves one frame (#905).
  const move = keyAction(e);
  if (move === "next" || move === "prev") {
    const dir = move === "next" ? 1 : -1;
    e.preventDefault();
    // Up and Down go to the photo above or below, in the drawer's grid and in the level-3 column alike, where a row can
    // hold two verticals (#722, #905); Left and Right (or a rebound key) step one frame.
    return moveFocus(e.key === "ArrowDown" || e.key === "ArrowUp" ? rowStep(panel, dir) : dir, e.shiftKey); // Shift: select the range (#1011)
  }
  switch (e.key) {
    case "PageDown":   if (winnowOn()) { e.preventDefault(); return winnowMovePage(1); } break;
    case "PageUp":     if (winnowOn()) { e.preventDefault(); return winnowMovePage(-1); } break;
  }

  const act = keyAction(e);
  if (act === "pick") { e.preventDefault(); applyFlag(1); }
  else if (act === "keep") { e.preventDefault(); applyFlag(2); }
  else if (act === "reject") { e.preventDefault(); applyFlag(-1); }
  else if (act === "unflag") { e.preventDefault(); applyFlag(0); }
  else if (labelWordOf(act)) { e.preventDefault(); applyLabel(labelWordOf(act)); }
  else if (act === "unlabel") { e.preventDefault(); sendLabel(drawerLabelPaths(), null); }
  else if (act === "shortlist") { e.preventDefault(); applyShortlist(); }
  else if (scoreValueOf(act) != null) { e.preventDefault(); drawerScoreKey(act); }
  else if (act === "keepNext") { e.preventDefault(); applyFlag(2, true); }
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
  else if (act === "winnowZoom") { if (winnowZoomKey()) e.preventDefault(); }
  else if (act === "back" || act === "stack") {
    // Escape closes an open context menu first, then Winnow, the loupe last (the stack action has no default key now: S is the shortlist).
    if (menuOpen) return;
    e.preventDefault();
    if (act === "back" && (winnowEndZoom() || winnowLeave())) return; // Esc: the latched zoom first (#1098)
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
  const flag = act === "pick" ? 1 : act === "keep" ? 2 : act === "reject" ? -1 : act === "unflag" ? 0 : null;
  if (flag === null) return;
  e.preventDefault();
  const path = currentDevelopPath;
  flagSet([path], flag, "flag set in Develop");
  slog(`flag ${act} in Develop: ${path}`);
});

/// A photo outside the open collection (a Home filler) has no entry in flagMap
/// yet: read its folder's flags once, so the Info card shows the real flag.
function loadFlagFor(path) {
  if (openCollection && SL.frameOfPath(path)) return; // the open collection holds this photo: its flags are loaded already
  const photo = { photo: path }; // the backend reads the folder from the photo's path
  invoke("library_flags", photo)
    .then((m) => {
      if (!m) return;
      SL.dispatch({ type: "fact/flags.merged", flags: m }); // the renderer repaints the Info card
    })
    .catch(() => {});
  loadLabels(photo).then(() => { if (path === currentDevelopPath) paintDevelopLabel(); });
  loadScores(photo);
  loadShortlist(photo);
}

/// Redraw the Info card's Flag row for the open photo.
function paintDevelopFlag() {
  const el = $("info-flag");
  if (el && currentDevelopPath) el.textContent = flagWord(currentDevelopPath);
}

/// An arrow key on the collection view's cards (#1011): moves the card the arrows are on (`gridFocus`) one card along the displayed order
/// (Left/Right; the flag filter and the sort count), or to the card above or below (Up/Down, the nearest centre in the next row), clamped at the
/// first and last card. A plain arrow selects just that card and makes it the anchor; with `extend` (Shift) the selection becomes the range from
/// the anchor to it, replacing what was selected, and the anchor stays. With no card to start from the first one is selected.
function moveGridCursor(dir, vertical, extend) {
  const shown = visibleStacks(groupings, flagFilter).map((x) => x.key);
  if (!shown.length) return;
  const card = (k) => document.querySelector(`#library-body .grouping[data-key="${CSS.escape(k)}"]`);
  const firstSelected = shown.find((k) => selectedGroupings.has(k));
  const from = shown.includes(gridFocus) && selectedGroupings.has(gridFocus) ? gridFocus : firstSelected || null; // (a cursor left on a card no longer selected is stale)
  let target = shown[0];
  if (from) {
    target = from;
    if (vertical) {
      const cur = card(from);
      const best = cur && nearestInNextRow(shown.map(card).filter((el) => el && el.offsetParent !== null), cur, dir);
      if (best) target = best.dataset.key;
    } else {
      target = shown[Math.max(0, Math.min(shown.length - 1, shown.indexOf(from) + dir))];
    }
  }
  const anchor = shown.includes(gridAnchor) ? gridAnchor : from || target;
  const range = extend && from ? rangeBetween(shown, anchor, target) : null;
  selectedGroupings.clear();
  for (const k of range || [target]) selectedGroupings.add(k);
  gridAnchor = range ? anchor : target;
  gridFocus = target;
  paintGroupingSelection();
  const el = card(target);
  if (el) el.scrollIntoView({ block: "nearest" });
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
  if ((act === "next" || act === "prev") && !fullViewIsOpen() && !previewViewIsOpen() && !document.getElementById("frame-menu")) {
    // The arrows move through the cards, Shift selecting the range from the anchor (#1011).
    e.preventDefault();
    return moveGridCursor(act === "next" ? 1 : -1, e.key === "ArrowDown" || e.key === "ArrowUp", e.shiftKey);
  }
  if (act === "stack" || act === "edit") {
    // The stack key (none by default since S became the shortlist, #839; a rebind still works) and the edit key (Enter, JW #839 Q1) open
    // the selected stack; with several selected, the first in grid order (#589). In the drawer, edit still means Edit (its own handler).
    const first = visibleStacks(groupings, flagFilter).find((g) => selectedGroupings.has(g.key));
    if (act === "edit" && !first) return; // nothing selected: Enter is not ours
    e.preventDefault();
    if (!first) return void showKeyHint(`Select a stack first, then press ${keyLabel((KEYMAP.stack || [""])[0] || "")} to open it.`);
    const el = document.querySelector(`.grouping[data-key="${CSS.escape(first.key)}"] .stack`);
    drillIntoCard(first, el);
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

