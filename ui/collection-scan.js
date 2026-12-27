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
    `<button class="crumb" id="crumb-catalog">Library</button><span>›</span><span>${esc(c.name)}</span>`;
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

/// Stacks the later pass of the subject merge joined (#1031): `stacking/merged` carries the whole new set. The page is not redrawn under an open stack or a drag: the
/// newest set is held (`applyStackingMerged.held`) and becomes `groupings` just before the grid is drawn again.
function applyStackingMerged(p) {
  if (!p || !p.path || !Array.isArray(p.groupings)) return;
  if (!openCollection || !samePath(openCollection.path, p.path)) {
    groupingsCache.set(p.path, p.groupings); // for instant re-entry
    return;
  }
  if (scanActive) return; // a scan is running: its own result follows
  if (stackOpen() || dragState || !onScreen("library")) {
    applyStackingMerged.held = { path: p.path, groupings: p.groupings };
    pendingRegroup = true;
    return;
  }
  groupings = p.groupings;
  groupingsCache.set(p.path, groupings);
  renderCollectionLive();
}
applyStackingMerged.held = null;
function takeMergedHold() {
  const held = applyStackingMerged.held;
  applyStackingMerged.held = null;
  if (!held || !openCollection || !samePath(openCollection.path, held.path)) return;
  groupings = held.groupings;
  groupingsCache.set(held.path, groupings);
}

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
  // a name typed and not yet saved (#1163) is not undone by stacks read before the save
  for (const g of next) if (naming.saving.has(g.key)) Object.assign(g, { name: naming.saving.get(g.key).name, is_stack: true });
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
function landedFrame(path, mtime, leaf) {
  const filename = leaf || String(path); // the fact names each file (`leaves`); a fact without them shows the key whole, never a split of it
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
    const f = landedFrame(path, (p.mtimes || [])[i], (p.leaves || [])[i]);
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
    patchOpenCollection({ count: unitCount(groupings.flatMap((g) => g.frames)) });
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
  if (onScreen("library") && !openCollection && $("library-root-head")) renderLibraryRoot();
});

// Photos moved between collections from anywhere but this page's own move (Ctrl+Z or Ctrl+Y of a move, Claude's `photo.collection.set`):
// what is showing is read again, so the photos come back into (or leave) the open collection's grid and the collection the move made
// appears on (or goes from) the Library list, with no reload (#485). The page's own move repaints itself when it ends.
// loose: a count of this page's own moves in flight: bookkeeping, not state
let ownMoves = 0;
if (window.Bus) window.Bus.on("photo.collection.changed", (p) => {
  if (ownMoves > 0 || !p || !onScreen("library")) return;
  if (!openCollection) {
    if ($("library-root-head")) renderLibraryRoot();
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
async function keepDraftNamed(g, name, path = openCollection && openCollection.path) {
  if (!path) return false;
  const release = await holdBackground(path);
  try {
    const persisted = await stackRequest({ path, uuid: g.uuid, images: g.frames.map((f) => f.filename), key: g.key, name });
    return adoptStacks(path, persisted);
  } finally {
    release();
  }
}

// Names typed on a draft whose save has not answered (#1163). `saving`: key -> { name, was }, `was` what the card showed before the first of
// them. `chain`: the end of those saves, so they go one at a time, in the order typed.
// loose: a queue or set of work in flight: bookkeeping, not state
const naming = { saving: new Map(), chain: Promise.resolve() };

/// Whether naming `g` is the act of keeping a draft (#321), its first save still out included.
const namesADraft = (g) => !!g.uuid && (!g.is_stack || naming.saving.has(g.key));

/// Name a draft (#1163): the name is on the screen when this returns, and the save follows as a side effect. `paint()` draws what shows the
/// name. A refusal puts back what was there before, and says so. Resolves when this save is over.
function nameDraft(g, name, paint) {
  if (!openCollection) return naming.chain;
  const path = openCollection.path;
  const was = naming.saving.get(g.key)?.was || { name: g.name, is_stack: g.is_stack };
  const mine = { name, was };
  naming.saving.set(g.key, mine);
  Object.assign(g, { name, is_stack: true });
  paint();
  naming.chain = naming.chain.then(async () => {
    try {
      await keepDraftNamed(g, name, path); // the card already shows what the reply says: nothing to draw again
      if (naming.saving.get(g.key) === mine) naming.saving.delete(g.key);
      slog(`draft promoted to stack: ${name} (${g.frames.length} frames)`);
    } catch (e) {
      if (naming.saving.get(g.key) === mine) {
        naming.saving.delete(g.key);
        const shown = openCollection && samePath(openCollection.path, path) ? groupings.filter((x) => x.key === g.key) : [];
        for (const x of [g, ...shown]) Object.assign(x, mine.was);
        paint();
      }
      slog(`promote to stack failed, name put back: ${e}`, "error");
    }
  });
  return naming.chain;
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

