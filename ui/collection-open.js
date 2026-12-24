// ---------------------------------------------------------- manual order (#131/#140)
// JW, 2026-08-29: the order the user drags the grid into persists per
// collection and overrides capture order. A drop sends the whole new order of
// the collection's stacks and loose photos as one `stack.order.set` request.

/// The stored sizes of the open collection's photos arrived: the shape filter and its counts follow (#1101).
function dimsLoaded(m) {
  SL.dispatch({ type: "fact/dims.loaded", dims: m || {} });
  shapesChanged();
}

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
  if (flagFilter !== filterOfCollection(c)) setFlagFilter(filterOfCollection(c)); // the filter is the collection's own, not the last one's (#1044)
  armRememberedView(c); // a collection left in the Grid view opens in it again, once its shortlist and stacks are read (#839)
  sortKeys.collection = SORT_DEFAULTS.collection; // a collection opens by shoot time
  selectedGroupings.clear();
  updateGroupingMergeBar(); // the old collection's "2 stacks selected · Merge" goes now, not when the new stacks are drawn (#1044)
  unmountCompactHeader(); // and its docked header: the new one is mounted with the new stacks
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
          if (openCollection && openCollection.path === c.path) dimsLoaded(m);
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
    if (g.count === 1) { if (!openSingleInFullView(g)) expandStack(g, stackEl); } // a single opens in full-view (#928)
    else expandStack(g, stackEl);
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
    invoke("library_dims", { dir: c.path }).then((m) => here() && dimsLoaded(m)).catch(() => {});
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
      startBuildUp(c); // a folder never opened builds itself up on screen while the scan works (#1044)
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
    invoke("library_dims", { dir: c.path }).then((m) => here() && dimsLoaded(m)).catch(() => {});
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
  const base = Places.leaf(path); // the folder's own name: the job's task label carries it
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
  if (m.topic === "stacking/merged") return applyStackingMerged(p); // a later pass joined stacks (#1031): not a job's own fact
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

// --- a never-opened folder builds itself up on screen (#1044 step 2, JW 382) -------------------------------------------------------
// "A folder I've never opened starts showing some images at once. Preferably 2 to 5 at a time so it seems like there is a sense of this
// is being built. And then eventually they start stacking." The row library.listing.get lists the folder (off the command lane, answered
// as the fact library/listing); the photos are added as single tiles, the first few at once, then 2 to 5 a step at most every
// BUILD_UP_EVERY_MS, at the END of the grid so nothing already shown moves. The scan's first partial ends it: the singles then gather
// into stacks through applyPartialLive (the stacks' frames slide together), and the partial carries every photo the scan has placed.
const BUILD_UP_FIRST = 3;
const BUILD_UP_MIN = 2;
const BUILD_UP_MAX = 5;
const BUILD_UP_EVERY_MS = 150;
const BUILD_UP_PRELOAD_MS = 400; // a thumbnail not decoded by then does not hold the step: it is drawn and fills in
// The sequence's state is view.library.buildUp (ui/state/transforms.js): start, listed, shown, stop. A step is a timer that reads it and dispatches.
const buildUpNow = () => SL.getState().view.library.buildUp;

/// Still this folder, on screen, with its scan running?
const buildUpLive = (gen) => { const b = buildUpNow(); return b.gen === gen && b.path !== null && !!openCollection && samePath(openCollection.path, b.path) && scanActive; };

function startBuildUp(c) {
  SL.dispatch({ type: "library.buildUp.start", path: c.path });
  Promise.resolve(Bus.send("library.listing.get", { path: c.path })).catch(() => {});
}

function stopBuildUp() {
  if (buildUpNow().path !== null) SL.dispatch({ type: "library.buildUp.stop" });
}

/// The single-photo tile a listed photo is drawn as, the shape of a stored singleton, until the scan places it.
function provisionalSingle(dir, f) {
  const key = `${pathKey(dir)}|${f.name}`; // the backend's singleton key: pathkey::canon(dir)|anchor
  const taken = f.taken || 0;
  const frame = { path: f.path, filename: f.name, captured: "", epoch: taken, mtime: taken, size: 0, phash: "", raw: !/\.(jpe?g|png|tiff?|heic|webp|avif)$/i.test(f.name) };
  return { key, anchor_file: f.name, start: "", end: "", count: 1, name: null, seed: 0, is_stack: false, uuid: null, frames: [frame], provisional: true };
}

function preloadThumbs(files) {
  const one = (f) => new Promise((resolve) => {
    const img = new Image();
    img.onload = img.onerror = () => resolve();
    img.src = thumbSrc(f.path);
    if (img.decode) img.decode().then(resolve, resolve);
  });
  return Promise.race([Promise.all(files.map(one)), new Promise((r) => setTimeout(r, BUILD_UP_PRELOAD_MS))]);
}

function buildUpStep() {
  const b = buildUpNow();
  if (b.path === null || !b.files || !buildUpLive(b.gen) || b.shown >= b.files.length) return stopBuildUp();
  const n = b.shown === 0 ? BUILD_UP_FIRST : [4, 2, 5, 3][b.shown % 4]; // 2 to 5, the same every time
  const batch = b.files.slice(b.shown, b.shown + n);
  const gen = b.gen;
  preloadThumbs(batch).then(() => {
    const now = buildUpNow();
    if (!buildUpLive(gen)) return;
    const known = new Set((groupings || []).flatMap((g) => g.frames.map((f) => f.filename)));
    const fresh = batch.filter((f) => !known.has(f.name)).map((f) => provisionalSingle(now.path, f));
    SL.dispatch({ type: "library.buildUp.shown", n: now.shown + batch.length });
    if (fresh.length) {
      groupings = [...(groupings || []), ...fresh];
      if (openCollection) groupingsCache.set(openCollection.path, groupings);
      if (stackOpen() || dragState) pendingRegroup = true; // not under the user's hands: the grid catches up when they let go
      else applyPartialLive(groupings);
    }
    setTimeout(buildUpStep, BUILD_UP_EVERY_MS);
  });
}

Bus.on("library/", (p, m) => {
  if (m.topic !== "library/listing" || !p || !Array.isArray(p.files)) return;
  SL.dispatch({ type: "library.buildUp.listed", path: p.path, files: p.files });
  if (buildUpNow().files) buildUpStep();
});

// Partial groupings streamed while the scan runs: stacks appear and merge live,
// so a 1300-frame import is browsable within seconds. Fully interactive — the
// user can open a stack and start culling while the rest keeps arriving.
function applyStackingPartial(p) {
  if (!scanActive) return;
  stopBuildUp(); // the scan has placed photos: the partial carries them, and the singles gather into stacks here (#1044)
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

