// ====================================================================== home
// Larger-tile landing: Import, recent collections, random stacks, recent photos.

/// Home's state is in the store: data.home.data is what home_data answered, data.home.counts the image count of every collection (it comes in the same answer, #1059). A fact
/// changes it and a store renderer draws Home from it (below); nothing about Home is kept in a variable.
const homeNow = () => SL.getState().data.home;
SL.render((next, prev) => {
  if (next.data.home === prev.data.home) return;
  // a plan the page patched in place (#1041) is already on screen: only a new plan, or new counts, are drawn
  if (homeRun.skip && next.data.home.data === homeRun.skip && next.data.home.counts === prev.data.home.counts) { homeRun.skip = null; return; }
  if (onScreen("home") && next.data.home.data) {
    renderHome(next.data.home.data !== prev.data.home.data ? "plan" : "counts");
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
/// Welcome's tiles are planned ONCE per run (#971, #1012): the first `home_data` of the run (asked during the splash) is the plan, and every later visit
/// draws that plan as it is, with no new draw and no stand-in swap. The seed alone did not keep it: the draw reads what moved since (collections opened,
/// photos moved, covers), so the same seed gave other tiles. A new launch plans anew.
/// A later visit only asks what is GONE from the plan (`home_gone`: a removed collection or file, or a collection that became Archived, Sensitive or
/// Locked): when nothing is gone nothing is redrawn; when something is, the plan is drawn again once (the easy version of JW's 247, not tile by tile).
/// A collection or stack made during the run therefore waits for the next launch. An EMPTY plan is the exception (#1127): it never stands. It is asked
/// again at every visit, and at once when Welcome shows and photos may have arrived (a library walk, Synchronize, an import, a collection added).
/// `slotSize`: the size of a slot whose tile was replaced (#1041), so the replacement fills the same box. `fillers`: the filler photos as last drawn (a
/// path, or "" for an empty slot), so a later full draw keeps each where it was. `skip`: the plan the page patched on screen already.
const homeRun = { seed: 0, plan: null, checking: false, again: false, slotSize: new Map(), fillers: null, skip: null, dirty: false, factTimer: 0, asked: 0, reading: false, againTimer: 0 };
function homeRunSeed() {
  if (!homeRun.seed) homeRun.seed = 1 + Math.floor(Math.random() * (2 ** 52 - 1));
  return homeRun.seed;
}

/// The collections and photos the plan draws, for the gone check: only what Welcome shows.
function homePlanPaths(d) {
  const colls = new Set();
  const photos = new Set();
  for (const c of d.recent_collections || []) {
    colls.add(c.path);
    for (const p of [...(c.sample || []), ...(c.stacks || [])]) photos.add(p);
  }
  for (const s of d.random_stacks || []) {
    colls.add(s.collection);
    for (const p of s.sample || []) photos.add(p);
  }
  for (const p of d.recent_photos || []) {
    colls.add(p.collection);
    photos.add(p.path);
  }
  return { collections: [...colls].filter(Boolean), photos: [...photos].filter(Boolean) };
}

/// Ask what is gone from the plan, and put the reserve in the place of each tile that is (#1041): only those tiles change. Never twice at once; a
/// fact that arrives while it asks makes it ask again, so a change made just after the question is not missed.
async function homeCheckGone() {
  if (homeRun.checking) { homeRun.again = true; return; }
  homeRun.checking = true;
  try {
    do {
      homeRun.again = false;
      homeRun.dirty = false;
      const d = homeRun.plan;
      if (!d) break;
      const gone = await invoke("home_gone", homePlanPaths(d));
      if (Array.isArray(gone) && gone.length && homeRun.plan === d) homeApplyGone(gone);
    } while (homeRun.again);
  } catch (e) {
    // a failed check leaves the plan as it is
  } finally {
    homeRun.checking = false;
  }
}

/// The facts that can pull something out of Welcome: a collection archived, made sensitive, locked, removed or renamed; a photo moved or removed.
/// The check runs on the FACT (it comes after the change is written), not on the visit: at 21:06:02.185 on 12-13 the visit's check ran 12 ms before the
/// archive was written and nothing asked again. Showing: after 150 ms (one question for a burst); not showing: the next visit asks (the dirty flag).
const homePlanEmpty = (d) => !d || !d.has_any || !((d.recent_collections || []).length || (d.random_stacks || []).length || (d.recent_photos || []).length);
function homeArrived() {
  clearTimeout(homeRun.againTimer);
  homeRun.againTimer = setTimeout(() => { if (homeRun.plan && homePlanEmpty(homeRun.plan) && onScreen("home")) showHome(); }, 150);
}

/// A walk or a Synchronize is taking photos in right now: an empty Welcome says so.
const homeReadingNow = () => (typeof tasksList !== "undefined" ? tasksList || [] : []).some((t) => t.state === "running" && (t.kind === "library-walk" || t.kind === "sync"));
/// The task list changed: an empty Welcome is drawn again when the reading line should come or go (main.js).
function homeTasksChanged() {
  const d = homeNow().data;
  if (d && !d.has_any && onScreen("home") && homeReadingNow() !== homeRun.reading) renderHome("reading");
}

function homeFact() {
  if (homeRun.plan && homePlanEmpty(homeRun.plan)) homeArrived();
  homeRun.dirty = true;
  clearTimeout(homeRun.factTimer);
  homeRun.factTimer = setTimeout(() => { if (homeRun.plan && onScreen("home")) homeCheckGone(); }, 150);
}
if (window.Bus) for (const topic of ["collection.privacy.changed", "collection.changed", "photo.collection.changed", "photo.remove.changed"]) window.Bus.on(topic, homeFact);
if (window.Bus) window.Bus.on("task/done", homeArrived);

/// The plan with what is gone taken out, each gone tile's place filled from the reserve (#1041). Pure: gives { plan, changes, slotSize, fillers }, where
/// `changes` names the tiles that differ ({ kind: "coll" | "stack", i } or { kind: "filler", from, to }) and `fillers` is the filler list after (a path, or "" for an
/// empty slot). A collection's tile is replaced by the next reserve collection, a stack's by the next reserve stack, a filler by the next reserve photo, else a photo
/// of a collection that is shown and not already on screen, else it stays empty. A photo gone from a collection's strip takes that tile alone to be drawn again.
function homePatchPlan(plan, goneList, fillers, sizeOfGone) {
  const gone = new Set((goneList || []).map(pathKey));
  const isGone = (p) => !!p && gone.has(pathKey(p));
  const res = { plan: { ...plan }, changes: [], slotSize: new Map(), fillers: fillers ? [...fillers] : null };
  const reserve = {
    collections: [...((plan.reserve && plan.reserve.collections) || [])],
    stacks: [...((plan.reserve && plan.reserve.stacks) || [])],
    photos: [...((plan.reserve && plan.reserve.photos) || [])],
  };
  const next = (list, ok) => { while (list.length) { const r = list.shift(); if (ok(r)) return r; } return null; };
  res.plan.recent_collections = (plan.recent_collections || []).map((c, i) => {
    if (c.blank) return c;
    if (isGone(c.path)) {
      res.slotSize.set(i, sizeOfGone(i, c));
      res.changes.push({ kind: "coll", i });
      const r = next(reserve.collections, (x) => !isGone(x.path) && !(x.sample || []).some(isGone));
      return r || { ...c, blank: true, name: "", sample: [], stacks: [] };
    }
    const sample = (c.sample || []).filter((x) => !isGone(x));
    const stacks = (c.stacks || []).filter((x) => !isGone(x));
    if (sample.length !== (c.sample || []).length || stacks.length !== (c.stacks || []).length) {
      res.changes.push({ kind: "coll", i });
      return { ...c, sample, stacks };
    }
    return c;
  });
  res.plan.random_stacks = (plan.random_stacks || []).map((s, i) => {
    if (s.blank) return s;
    if (!isGone(s.collection) && !(s.sample || []).some(isGone)) return s;
    res.changes.push({ kind: "stack", i });
    const r = next(reserve.stacks, (x) => !isGone(x.collection) && !(x.sample || []).some(isGone));
    return r || { ...s, blank: true, name: "", count: 2, sample: [] };
  });
  // the photos: the filler list as drawn, then the pool the plan keeps
  const onScreen = new Set((res.fillers || []).filter(Boolean).map(pathKey));
  for (const c of res.plan.recent_collections) {
    (c.sample || []).slice(0, 2).forEach((x) => onScreen.add(pathKey(x)));
    (c.stacks || []).slice(0, 6).forEach((x) => onScreen.add(pathKey(x)));
  }
  for (const s of res.plan.random_stacks) (s.sample || []).forEach((x) => onScreen.add(pathKey(x)));
  const pool = (plan.recent_photos || []).filter((ph) => !isGone(ph.path) && !isGone(ph.collection));
  const added = [];
  const replacement = () => {
    const r = next(reserve.photos, (x) => !isGone(x.path) && !isGone(x.collection) && !onScreen.has(pathKey(x.path)));
    if (r) { added.push(r); onScreen.add(pathKey(r.path)); return r.path; }
    for (const c of res.plan.recent_collections) {
      if (c.blank) continue;
      for (const x of [...(c.sample || []), ...(c.stacks || [])]) {
        if (x && !onScreen.has(pathKey(x))) { onScreen.add(pathKey(x)); return x; }
      }
    }
    return "";
  };
  if (res.fillers) {
    res.fillers = res.fillers.map((p) => {
      if (!p || (!isGone(p) && !isGone(((plan.recent_photos || []).find((ph) => ph.path === p) || {}).collection))) return p;
      const to = replacement();
      res.changes.push({ kind: "filler", from: p, to });
      return to;
    });
  }
  res.plan.recent_photos = pool.concat(added);
  res.plan.reserve = { collections: reserve.collections, stacks: reserve.stacks, photos: reserve.photos };
  return res;
}

/// Put what is gone out of Welcome, in place (#1041). The plan changes; if Welcome is drawn, only the tiles that changed are replaced (the same box, no other
/// tile touched); if not, the next draw has the changed plan.
function homeApplyGone(goneList) {
  const host = $("home-body");
  const drawn = !!host && !!host.querySelector(".home-tile");
  const fillers = homeRun.fillers || (drawn ? [...host.querySelectorAll(".home-photo")].map((e) => e.dataset.path) : null);
  const res = homePatchPlan(homeRun.plan, goneList, fillers, (i, c) => homeRun.slotSize.get(i) || collectionTileSize(c));
  if (!res.changes.length && JSON.stringify(res.plan.recent_photos) === JSON.stringify(homeRun.plan.recent_photos)) return false;
  for (const [i, s] of res.slotSize) homeRun.slotSize.set(i, s);
  if (res.fillers) homeRun.fillers = res.fillers;
  homeRun.plan = res.plan;
  if (drawn && onScreen("home")) {
    const sizeOf = (i, c) => homeRun.slotSize.get(i) || collectionTileSize(c);
    for (const ch of res.changes) {
      const sel = ch.kind === "filler" ? `.home-photo[data-path="${CSS.escape(ch.from)}"]` : `.home-tile[data-t="${ch.kind}"][data-i="${ch.i}"]`;
      const old = host.querySelector(sel);
      if (!old) continue;
      const spec = ch.kind === "coll" ? { type: "coll", i: ch.i, c: res.plan.recent_collections[ch.i] }
        : ch.kind === "stack" ? { type: "stack", i: ch.i, p: res.plan.random_stacks[ch.i] }
        : { type: "filler", path: ch.to };
      const box = document.createElement("template");
      box.innerHTML = homeTileHtml(spec, sizeOf, res.plan).trim();
      const fresh = box.content.firstElementChild;
      // the same box: whatever the old tile had grown to (a portrait shoot's taller tile) the new one fills
      if (old.getAttribute("style")) fresh.setAttribute("style", old.getAttribute("style"));
      for (const k of ["wport", "hport"]) if (old.dataset[k] != null) fresh.dataset[k] = old.dataset[k];
      for (const c of [...old.classList]) if (/^(sized|tier-)/.test(c)) fresh.classList.add(c);
      old.replaceWith(fresh);
      homeWireTile(fresh, res.plan, true);
    }
  }
  homeRun.skip = res.plan;
  SL.dispatch({ type: "fact/home.loaded", home: res.plan });
  return true;
}

async function showHome() {
  showView("home");
  const host = $("home-body");
  if (homeRun.plan && !homePlanEmpty(homeRun.plan)) {
    // a later visit of the run: the plan stands (#1012). It is drawn only if the page does not already hold it.
    if (homeNow().data !== homeRun.plan) SL.dispatch({ type: "fact/home.loaded", home: homeRun.plan });
    if (!host.querySelector(".home-tile") && onScreen("home")) renderHome("visit, nothing drawn yet");
    homeLoadUndecodable();
    homeCheckGone(); // (the fallback: the facts ask too, while Welcome shows; a fact that came while it did not leaves homeRun.dirty)
    return;
  }
  const asked = performance.now();
  slog("welcome: asking for the plan (home_data)");
  const ask = ++homeRun.asked; // only the newest answer is taken: an older, emptier one may come after it
  const fresh = invoke("home_data", { seed: homeRunSeed() });
  if (!homeNow().data) host.innerHTML = '<div class="home-empty">Loading…</div>';
  try {
    const plan = await fresh;
    if (ask !== homeRun.asked) return;
    slog(`welcome: the plan came after ${Math.round(performance.now() - asked)} ms (${(plan.recent_collections || []).length} collections, ${(plan.random_stacks || []).length} stacks, ${(plan.recent_photos || []).length} photos)`);
    homeRun.plan = plan;
    // the answer carries the image counts and the undecodable list (#1059): they are in place before the one draw, so nothing later lays Welcome out again
    undecodable = plan.undecodable || {};
    SL.dispatch({ type: "fact/home.loaded", home: plan });
  } catch (e) {
    if (!homeNow().data) host.innerHTML = `<div class="home-empty">${esc(e)}</div>`;
    try { window.SLLoading && window.SLLoading.finish(); } catch (_) {} // don't strand the splash on error
    return;
  }
}

/// What a later visit reads besides the plan: the whole catalog's undecodable list (the first visit's came with the plan). Fetched, not awaited. A file that
/// became undecodable since is taken out of Welcome in place, the way a gone file is (#1041, #1059): Welcome is not drawn again for it.
function homeLoadUndecodable() {
  const asked = performance.now();
  invoke("library_undecodable", { path: null })
    .then((m) => {
      slog(`welcome: the undecodable list came after ${Math.round(performance.now() - asked)} ms (${Object.keys(m || {}).length} entries)`);
      const next = m || {};
      const added = Object.keys(next).filter((k) => !(k in undecodable));
      undecodable = next;
      if (added.length && homeRun.plan && onScreen("home")) homeApplyGone(added);
    })
    .catch(() => {});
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
    if (onScreen("home")) renderHome("resize");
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

function renderHome(reason = "unnamed") {
  const d = homeNow().data;
  const host = $("home-body");
  if (!d) return;
  const tilesBefore = host.querySelectorAll(".home-tile").length; // #1059: every full redraw says why, and what it did to the tile count
  // Each tile photo's file version, before anything is drawn: a photo changed on disk gets a new thumbnail address (#245).
  noteThumbVersions(Object.entries(d.versions || {}).map(([path, mtime]) => ({ path, mtime })));

  if (!d.has_any) {
    // A first start: the first question is where photos are kept (#1123, JW 2026-12-23), and every later import goes under that folder. Only then
    // the two ways to bring some in (#1087): from a card or camera, or a folder already on the computer. A closed picker leaves the question up.
    if (!((settings && settings.library_root) || "").trim()) {
      host.innerHTML =
        '<div class="home-empty home-first"><p>Where do you want to store your photos?</p>' +
        '<div><button type="button" class="btn" id="home-first-folder">Choose a folder</button></div></div>';
      $("home-first-folder").onclick = () => chooseLibraryFolder().then((chosen) => chosen && renderHome("library folder chosen"));
      return;
    }
    homeRun.reading = homeReadingNow();
    const folder = (settings.folders || []).find((f) => f.path === settings.library_root);
    const line = homeRun.reading ? `Reading your photos in ${esc((folder && folder.name) || settings.library_root)}…` : "Nothing in your library yet. Where are your photos?";
    host.innerHTML =
      `<div class="home-empty home-first"><p>${line}</p>` +
      '<div><button type="button" class="btn" id="home-first-import">Import from a card or camera</button> ' +
      '<button type="button" class="btn" id="home-first-add">Add a folder you already have</button></div></div>';
    $("home-first-import").onclick = () => showView("import");
    $("home-first-add").onclick = () => addCollectionFromFolder().then((added) => added && showView("library"));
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
  d.recent_collections.forEach((c, i) => { if (c.blank || hasFrame(c.sample, c.stacks)) essential.push({ type: "coll", i, c }); });
  // Skip single-image "stacks" — a stack of one isn't a stack, and it reads as a
  // stray photo. Keep the original index so the click wiring still resolves.
  d.random_stacks.forEach((p, i) => { if (p.blank || (p.count > 1 && hasFrame(p.sample))) essential.push({ type: "stack", i, p }); });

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
    if (!s) { s = homeRun.slotSize.get(i) || collectionTileSize(c); collSize.set(i, s); }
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

  // Welcome is drawn once (#1059), so a photo not yet test-loaded is drawn too (#1102: drawing only known-good ones left the first Welcome with none,
  // and a later draw gave another layout). One that turns out broken is swapped in place, below.
  const shown = [...essential];
  const good = pool.filter((p) => thumbStatus.get(p) !== "bad");
  // (#1041) the fillers as last drawn keep their places, in order; the pool fills what is left
  const kept = (homeRun.fillers || []).filter((p) => p === "" || (homeShowable(p) && thumbStatus.get(p) !== "bad"));
  const keptSet = new Set(kept.filter(Boolean));
  kept.slice(0, fillersNeeded).forEach((p) => shown.push({ type: "filler", path: p }));
  let drawnFillers = Math.min(kept.length, fillersNeeded);
  for (let i = 0; drawnFillers < fillersNeeded && i < good.length; i++) {
    if (keptSet.has(good[i])) continue;
    shown.push({ type: "filler", path: good[i] });
    drawnFillers++;
  }
  homeRun.fillers = shown.filter((x) => x.type === "filler").map((x) => x.path);

  // Validate every image Welcome will actually paint — fillers AND the covers,
  // nominees and stack sheets — then re-render once when they resolve. This is
  // what lets homeFrames drop a broken cover rather than draw it: an unvalidated
  // frame shows optimistically, and if its thumbnail turns out broken this pass
  // marks it `bad` and the re-render swaps it for a good one (or hides it).
  const toValidate = new Set();
  homeRun.fillers.filter((p) => p && !thumbStatus.has(p)).forEach((p) => toValidate.add(p));
  for (const t of essential) {
    const lists = t.type === "coll" ? [t.c.sample, t.c.stacks] : t.type === "stack" ? [t.p.sample] : [];
    for (const l of lists) (l || []).filter(homeShowable).slice(0, 8).forEach((p) => { if (!thumbStatus.has(p)) toValidate.add(p); });
  }
  if (toValidate.size) {
    Promise.all([...toValidate].map(validateThumb)).then(() => {
      // a picture that turned out broken is taken out in place (#1059, #1041's way); Welcome is not drawn again for it
      const bad = [...toValidate].filter((p) => thumbStatus.get(p) === "bad");
      if (bad.length && homeRun.plan && onScreen("home")) homeApplyGone(bad);
    });
  }

  host.style.setProperty("--home-cols", cols);
  host.style.setProperty("--home-unit", unit + "px");
  host.style.setProperty("--home-gap", gap + "px");
  host.innerHTML = `<div class="home-grid">` + shown.map((x) => homeTileHtml(x, sizeOf, d)).join("") + `</div>`;
  host.querySelectorAll(".home-tile").forEach((el) => homeWireTile(el, d, false));
  homeRun.skip = null;
  slog(`welcome: full redraw (${reason}): ${tilesBefore} tiles before, ${host.querySelectorAll(".home-tile").length} after, ${cols} columns`);

  // Orientation is decided per collection in the wiring (probeOrientation), which grows mostly-portrait tiles taller once their
  // sample thumbnails report real dimensions; the dense grid re-packs itself.
}

/// One Welcome tile's markup, from the plan: `x` is { type: "import" } | { type: "coll", i, c } | { type: "stack", i, p } | { type: "filler", path }. A blank (a place
/// whose tile went with nothing left to put in it, #1041) keeps its box and shows nothing.
function homeTileHtml(x, sizeOf, d) {
  if (x.type === "import") {
    // an import that was cut off (the app closed or crashed mid-copy) is said here: the Import screen has the
    // one-click Finish (it needs the card), and nothing is copied unasked (#551)
    const cut = (d && d.unfinished_imports) || 0;
          return `<div class="home-tile home-import" data-t="import"${cut ? ` title="${cut === 1 ? "An import didn't finish" : `${cut} imports didn't finish`}: open Import to finish ${cut === 1 ? "it" : "them"} (the card is needed)"` : ""}>
            <div class="art"><span class="big">+</span></div>
            <div class="cap">Import photos${cut ? `<br><small class="home-unfinished">${cut === 1 ? "1 import didn't finish" : `${cut} imports didn't finish`}</small>` : ""}</div></div>`;
  }
  if (x.type === "coll") {
    const z = sizeOf(x.i, x.c);
    if (x.c.blank) return `<div class="home-tile home-blank" data-t="coll" data-i="${x.i}" style="grid-column:span ${z.wL};grid-row:span ${z.hL}"></div>`;
    return collectionTile(x.c, x.i, homeStyle, 4, { tier: z.tier, thumbs: z.thumbs, w: z.wL, h: z.hL, wport: z.wP, hport: z.hP });
  }
  if (x.type === "stack") {
    const p = x.p;
    if (p.blank) return `<div class="home-tile home-blank" data-t="stack" data-i="${x.i}"></div>`;
    // Same scattered treatment as the catalog stacks (shared stackSheets), seeded from the stack's identity so it's stable across visits.
    const seed = strHash(`${p.collection}|${p.name || ""}|${p.count}`);
    const sheets = stackSheets(homeFrames(p.sample), seed);
    return `<div class="home-tile home-stack" data-t="stack" data-i="${x.i}">
      <div class="art">${sheets}</div>
      <div class="cap">${esc(p.name || (p.count === 1 ? "1 image" : p.count + " images"))}</div></div>`;
  }
  if (!x.path) return `<div class="home-tile home-blank" data-t="filler" data-path=""></div>`;
  // 1x1 filler: a single frame of film — sprocket bands top & bottom, the image inset and the whole frame scaled to ~80% of the cell. The `.holes` bands are painted by CSS.
  return `<div class="home-tile home-photo" data-t="filler" data-path="${esc(x.path)}" data-name="${esc(x.filename || "")}">
    <div class="art"><div class="holes"></div><div class="frame"><img class="thumb ph" loading="lazy" decoding="async" src="${esc(thumbSrc(x.path))}" alt=""></div><div class="holes"></div></div></div>`;
}

async function homeOpenColl(path, focusFrame) {
  const c = await invoke("library_describe", { path }).catch(() => null);
  if (c) enterCollection(c, focusFrame);
}

/// What a tile does: its tier, its click, its slideshow, its orientation probe. `fixed`: the tile stands in the box of the one it replaced, so it is not grown
/// by the probe (the others would move).
function homeWireTile(el, d, fixed) {
  const t = el.dataset.t;
  const i = Number(el.dataset.i);
  if (el.classList.contains("home-blank")) return;
  // how recently its collection was shot (#919), for the mix line of screen_get and the checks
  const tier = t === "coll" ? (d.recent_collections[i] || {}).tier : t === "stack" ? (d.random_stacks[i] || {}).tier : t === "filler" ? ((d.recent_photos || []).find((ph) => ph.path === el.dataset.path) || {}).tier : "";
  if (tier) el.dataset.tier = tier;
  if (t === "import") el.onclick = () => showView("import");
  else if (t === "coll") {
    const coll = d.recent_collections[i];
    el.onclick = () => homeOpenColl(coll.path);
    wireSlideshow(el, homeFrames(coll.sample));
    if (!fixed && !el.classList.contains("tier-small"))
      probeOrientation(el, (coll.sample || []).filter(homeShowable), Number(el.dataset.wport || 0), Number(el.dataset.hport || 0), coll.portrait);
  } else if (t === "filler") {
    el.onclick = () => { if (!openHomePhotoInFullView(el.dataset.path)) openInDevelop(el.dataset.path, null, { name: el.dataset.name }); }; // looking at a photo is not editing it (#928)
    // A filler whose thumbnail can't load gives its box to another photo (#1102: removing it moved every tile after it), never a broken-image glyph.
    const im = el.querySelector("img");
    const drop = () => {
      const path = el.dataset.path;
      thumbStatus.set(path, "bad");
      if (!homeRun.plan || !homeApplyGone([path])) el.remove();
    };
    if (im) {
      if (im.complete && im.naturalWidth === 0) queueMicrotask(drop); // (not while the tiles are still being wired)
      else im.addEventListener("error", drop, { once: true });
    }
  } else if (t === "stack") {
    const p = d.random_stacks[i];
    const ps = homeFrames(p.sample);
    const at = ps[0] ? (p.sample || []).indexOf(ps[0]) : -1;
    const anchor = ps[0] && ((p.sample_leaves || [])[at] || ps[0]); // the reply names each sample frame; without, the key whole
    el.onclick = () => homeOpenColl(p.collection, anchor);
    wireStackScrub(el, ps);
  }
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
    return currentDevelopPath ? [{ filename: Places.leaf(currentDevelopPath), path: currentDevelopPath }] : [];
  }
  if (!develop && !onScreen("library")) return [];
  // Only what the filter leaves on screen: a match must name a photo you can see (#591).
  // A command names a photo of the open stack. A search looks through the whole collection with the open stack's photos first, so a number typed
  // with a stack open still finds a photo of another stack (#1094; #929: this collection first).
  if (!develop && paletteOpenStack() && !forSearch) return paletteOpenStack().frames.filter((f) => framePasses(f.path)).map((f) => ({ filename: f.filename, path: f.path }));
  if (!develop && paletteOpenStack()) {
    const inStack = paletteOpenStack().frames.filter((f) => framePasses(f.path)).map((f) => ({ filename: f.filename, path: f.path }));
    const seen = new Set(inStack.map((f) => pathKey(f.path)));
    return [...inStack, ...visibleStacks(groupings, flagFilter).flatMap((g) => g.frames.map((f) => ({ filename: f.filename, path: f.path }))).filter((f) => !seen.has(pathKey(f.path)))];
  }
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
  return { stacks: [...stackKeysSelectedNow()], frames: [] }; // the cards that have a picked photo shown now (#1042)
}

/// The stack a stack command means by ".": the open one, else the selected ones.
function paletteStacks() {
  const open = paletteOpenStack();
  if (open) return [open];
  const now = stackKeysSelectedNow();
  return groupings.filter((g) => now.has(g.key));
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
  if (g.count === 1) openSingleInFullView(g); // a single opens in full-view, as a double-click does (#928)
  return true;
}

/// Enter on an "elsewhere" row (docs/design/command-palette.md section 3a): a photo opens its
/// collection and its stack, a stack opens the collection and the stack, a collection opens
/// as it is, with no filter (JW, 2026-10-11, #753; enterCollection clears one left from before). `hit` is a library_search row.
/// How long a search hit on a photo waits for its collection's stacks before the photo is shown on its own (#942).
const PALETTE_FOCUS_WAIT_MS = 1500;

async function paletteGoElsewhere(hit, text) {
  const c = await invoke("library_describe", { path: hit.collection }).catch(() => null);
  if (!c) return false;
  if (hit.kind === "collection") {
    await enterCollection(c);
  } else {
    const focus = hit.kind === "photo" ? hit.name : hit.member || undefined;
    const entering = enterCollection(c, focus); // not awaited: it returns when the collection's scan is done, minutes for one never grouped (#942)
    if (hit.kind === "photo" && hit.path) {
      // The photo's stack opens when its collection's stacks are known; a collection with none yet (its first scan is running) would
      // leave JW on a grid with nothing selected, so after a moment the photo is shown on its own and the stack request is dropped.
      const settled = await Promise.race([entering.then(() => true), new Promise((r) => setTimeout(() => r(false), PALETTE_FOCUS_WAIT_MS))]);
      if (!settled && pendingFocus.has(c.path) && openCollection && pathKey(openCollection.path) === pathKey(c.path)) {
        pendingFocus.delete(c.path);
        openPhotoAloneInFullView(hit.path);
      }
    }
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

/// The tiles on Welcome by how recently their collections were shot (#919): { recent, less_recent, older } of what is drawn now.
function homeMixDrawn(host = document.getElementById("home-body")) {
  const n = { recent: 0, less_recent: 0, older: 0 };
  if (host) host.querySelectorAll(".home-tile[data-tier]").forEach((el) => { if (el.dataset.tier in n) n[el.dataset.tier]++; });
  return n;
}
/// What screen_get says after "welcome:" (#919): the mix on screen, or nothing when no tile has a tier.
function homeMixMode() {
  const n = homeMixDrawn();
  const all = n.recent + n.less_recent + n.older;
  return all ? `${all} tiles: ${n.recent} from the most recent shoots, ${n.less_recent} from the year before them, ${n.older} older` : null;
}
