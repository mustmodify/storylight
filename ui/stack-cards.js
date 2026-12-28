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
/// How many of a stack's photos are picked, kept, rejected, and not decided yet
/// ("undecided": a photo with no flag, #642, #1073).
function stackFlagCounts(g) {
  let pick = 0, keep = 0, rej = 0;
  const units = new Set();
  for (const f of g.frames) {
    const unit = unitKeyOf(f.path);
    if (units.has(unit)) continue;
    units.add(unit);
    const v = flagOf(f.path);
    if (v === 1) pick++;
    else if (v === 2) keep++;
    else if (v === -1) rej++;
  }
  return { pick, keep, rej, undecided: units.size - pick - keep - rej };
}

/// The thin bar under a stack: green picks, blue keeps, red rejects, grey undecided, each as wide
/// as its share of the stack.
function stackBarHtml(c) {
  const total = c.pick + c.keep + c.rej + c.undecided;
  if (!total) return "";
  const seg = (cls, n) => (n ? `<i class="${cls}" style="width:${((n / total) * 100).toFixed(2)}%"></i>` : "");
  return seg("pk", c.pick) + seg("kp", c.keep) + seg("rj", c.rej) + seg("uf", c.undecided);
}

/// The corner badge says what still needs a decision: how many are undecided; once
/// every photo is decided, a check and the pick-and-keep count; if every one is rejected,
/// a dim x.
function stackBadge(c) {
  if (c.undecided > 0) return { text: `${c.undecided} undecided`, cls: "unflagged" };
  if (c.pick + c.keep > 0) return { text: `\u2713 ${c.pick + c.keep}`, cls: "done" };
  return { text: "\u2715", cls: "rejected" };
}


/// What the pointer on a stack's bar shows over its pictures (#1107, JW 434), a line each: [class, words]. A count of 0 is left out.
function stackStatLines(g, c, tr) {
  const short = unitCount(g.frames.filter((f) => shortlistedOf(f.path)));
  const os = stackOrientations(g);
  const n = (cls, v, word) => (v ? [[cls, `${v} ${word}`]] : []);
  return [
    ["st-head", `${plural(unitCount(g.frames), "photo")}:`],
    ...n("st-short", short, "shortlisted"),
    ...n("pk", c.pick, "picked"),
    ...n("kp", c.keep, "kept"),
    ...n("rj", c.rej, "rejected"),
    ...n("uf", c.undecided, "undecided"),
    ...n("hd", g.hidden ? g.hiddenPhotos ?? g.hidden : 0, "hidden"),
    ...(os.length ? [["st-ori", `${os.length > 1 ? "mixed" : os[0]} orientation`]] : []),
    ...(tr ? [["st-time", tr]] : []),
  ];
}
const stackStatsHtml = (g, c, tr) => stackStatLines(g, c, tr).map(([cls, t]) => `<span class="${cls}">${esc(t)}</span>`).join("");

/// Where the lines do not fit over the pictures, the count heading and the orientation go first.
function fitCardStats(card) {
  const box = card && card.querySelector(".card-stats");
  if (!box) return;
  box.classList.remove("tight");
  if (box.scrollHeight > box.clientHeight) box.classList.add("tight");
}
/// The bar's numbers and the darkened pictures come only after the pointer has rested on the bar (#1162, JW: "You have to be there for
/// 0.3s before it starts"), and go as soon as it leaves. The bar keeps its own timer and class, so a redrawn card starts clean.
const BAR_HOVER_MS = 300;
/// The bar the pointer just came onto or left, or null (a move within one bar is neither).
function barCrossed(e) {
  const bar = e.target.closest && e.target.closest(".grouping > .flag-bar");
  return bar && !bar.contains(e.relatedTarget) ? bar : null;
}
document.addEventListener("mouseover", (e) => {
  const bar = barCrossed(e);
  if (bar) bar.restTimer = setTimeout(() => { bar.classList.add("rested"); fitCardStats(bar.parentElement); }, BAR_HOVER_MS);
});
document.addEventListener("mouseout", (e) => {
  const bar = barCrossed(e);
  if (!bar) return;
  clearTimeout(bar.restTimer);
  bar.classList.remove("rested");
});

/// The HDR badge on a stack tile (the open drawer has its own, per bracket): one
/// bracket says `HDR 3+1` like the drawer, several say `HDR ×N`, and a stack
/// holding only some of a bracket's frames says `HDR 2/4`, marked split, so a stack
/// made by hand that divides a bracket is visible without being rewritten. Empty
/// until the brackets are loaded, and for a stack with none.
/// A single photo's flag, in the corner a stack's count has (#752): a pick is the green done badge with a flag, a keep the same badge with a check,
/// a reject the white-on-red cross, an undecided photo has none.
function singleFlagMark(c) {
  if (!c.pick && !c.keep && !c.rej) return null;
  return c.pick ? { text: "⚑", cls: "done", title: "Picked" } : c.keep ? { text: "✓", cls: "done", title: "Kept" } : { text: "✕", cls: "rejected", title: "Rejected" };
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

/// A single photo's note when a decode refused its camera (#1087): the engine's sentence is the tooltip, the words are short.
function cantDevelopWhy(g) {
  const p = g.frames.length === 1 && SL.getState().data.photos[SLState.keyOf(g.frames[0].path)];
  return (p && p.undevelopable) || "";
}
function cantDevelopHtml(g) {
  const why = cantDevelopWhy(g);
  return why ? `<span class="cant-develop" title="${esc(why)}">Can't develop this camera yet</span>` : "";
}

function groupingInnerHtml(g) {
  // Up to 5 sheets so a big stack reads as a stack; cover = the ranked winner.
  const sheets = stackCardSheets(g);
  const stack = stackSheets(sheets, g.seed);
  // The cover is the last sheet (on top): a DNG cover says so, like its frame in the drawer.
  const dngCover = isDngPath(sheets[sheets.length - 1]) ? `<span class="dng-badge" title="Adobe DNG file">DNG</span>` : "";
  // One caption line on every card (#1162): the words (the name; else a stack's count, which naming keeps, or a single photo's time,
  // which only holds the place of a name), then the orientation icons at the right edge.
  const isStack = isStackTile(g);
  const label = g.name
    ? `<span class="grouping-name named">${esc(g.name)}</span>`
    : isStack
      ? `<span class="grouping-name unnamed" title="Draft stack — naming it keeps it">${plural(unitCount(g.frames), "image")}</span>`
      : timeRange(g.start, g.end)
        ? `<span class="grouping-name unnamed">${esc(timeRange(g.start, g.end))}</span>`
        : "";
  const tr = timeRange(g.start, g.end);
  const c = stackFlagCounts(g);
  const badge = stackBadge(c);
  const count = isStack && g.name ? `<span class="grouping-count">(${plural(unitCount(g.frames), "photo")})</span>` : "";
  return `
      <div class="stack" data-act="open">
        ${isStack ? `<span class="count ${badge.cls}" title="${plural(unitCount(g.frames), "photo")}">${badge.text}</span>` : singleFlagMarkHtml(c)}${isStack ? "" : singleShortlistMarkHtml(g)}
        ${dngCover}
        ${isStack ? stackHdrBadge(g) : ""}
        ${isStack ? `<div class="card-stats" aria-hidden="true">${stackStatsHtml(g, c, tr)}</div>` : ""}
        ${stack}
      </div>
      ${isStack ? `<div class="flag-bar">${stackBarHtml(c)}</div>` : ""}
      <div class="grouping-cap">
        <div class="grouping-title"><span data-act="rename">${label}</span>${count}${isStack ? "" : cantDevelopHtml(g)}${orientIconsHtml(g)}</div>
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

/// Apply one streaming snapshot to the live grid without reflowing it.
function applyPartialLive(next0) {
  const next = visibleStacks(next0, flagFilter);
  const container = document.querySelector("#library-body .groupings");
  if (!container) {
    // No grid yet (first partial): establish it with a normal render. While a scan runs that render is plain markup, so the cards are tagged with
    // their frames here, or the next partial would find no card to match and draw every one again (#1044).
    renderCollection();
    tagGroupingFrames();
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
        best.innerHTML = groupingInnerHtml(g);
        touched.push(g);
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
  if (gridViewOpen()) return syncGridDrawer(); // the Grid view is derived: it follows the photos, not a stack's membership (#839)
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

/// One stack's name changed (#1163): draw its card again, and no other.
function paintGroupingCard(key) {
  if (!openCollection) return;
  const status = $("stack-status"); // the Stack menu's count of drafts and kept stacks
  if (status) status.textContent = stackStatusText(groupings.length, groupings.filter((g) => !g.is_stack).length, groupings.filter((g) => g.is_stack).length);
  const grid = $("library-body").querySelector(":scope > .groupings");
  const card = grid && grid.querySelector(`:scope > .grouping[data-key="${CSS.escape(key)}"]`);
  const g = groupings.find((x) => x.key === key);
  if (!card || !g) return;
  cardMemo.delete(key); // the same stack object with another name
  if (grid.__lit && !scanActive) return renderGridCards(grid, visibleStacks(groupings, flagFilter), new Set([key]));
  card.insertAdjacentHTML("afterend", groupingCardHtml(g)); // the streaming code's cards are its own markup
  const next = card.nextElementSibling;
  card.remove();
  wireGrouping(g, next);
  paintMuted();
}

function renderGridCards(grid, shown, only = null) {
  const lit = window.lit;
  if (scanActive || !lit) {
    releaseGrid(grid);
    grid.innerHTML = shown.map(groupingCardHtml).join("");
    shown.forEach(wireGrouping);
    paintMuted();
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
  const looks = stackKeysSelectedNow(); // #1042
  for (const n of grid.children) {
    n.classList.toggle("selected", looks.has(n.dataset.key));
    n.parentElement.closest("#library-body")?.classList.toggle("multi", looks.size >= 2);
    if (n.__away) {
      n.__away = false; // a stack that was taken out for a merge and is still here (the merge was undone)
      n.style.display = "";
    }
  }
  paintMuted(); // #1105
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

/// #901: the collection's title on its page is the rename: a click makes it a text box with the name selected; Enter saves (one
/// `collection.name.set`, one undo step), Esc or a click elsewhere cancels, an empty name is refused (the old one stays). Only the
/// display name changes, never the folder. Inside an open stack the header is not shown; the collection's name there is the link back.
/// Bento's and Grid's header is the same title (#1181), given as `h2`.
function wireCollectionTitle(c, h2 = document.querySelector("#library-body .collection-head h2")) {
  if (!h2) return;
  h2.classList.add("renamable");
  h2.title = "Rename (the name shown here; the folder on disk keeps its name)";
  h2.onclick = () => {
    if (h2.querySelector("input")) return;
    const input = document.createElement("input");
    input.className = "grouping-name-input collection-title-input";
    input.value = c.name;
    input.setAttribute("aria-label", "Collection name");
    h2.textContent = "";
    h2.appendChild(input);
    input.focus();
    input.select();
    let settled = false;
    const end = (save) => {
      if (settled) return;
      settled = true;
      const name = input.value.trim();
      if (save && name && name !== c.name) {
        const was = c.name;
        c.name = name; // the screen takes it at once; a refusal puts the old one back
        Bus.request("collection.name.set", { path: c.path, name, actor: "user" }).catch((e) => {
          if (c.name === name) c.name = was;
          paintCollectionName(c.name);
          slog(`rename failed, name put back: ${e}`, "error");
        });
      }
      h2.textContent = c.name;
      if (save) paintCollectionName(c.name);
    };
    input.onclick = (e) => e.stopPropagation();
    input.onkeydown = (e) => {
      if (e.key !== "Enter" && e.key !== "Escape") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      end(e.key === "Enter" && true);
    };
    input.onblur = () => end(false); // a click elsewhere cancels
  };
}

/// Every place that says the open collection's name, and the window's title.
function paintCollectionName(name) {
  for (const el of document.querySelectorAll("#library-body .collection-head h2, .stack-loupe .loupe-collname, #crumb-coll, .coll-compact .title")) {
    if (!el.querySelector("input")) el.textContent = name;
  }
  setWindowTitle(name, gridViewOpen() ? collectionViewLabel() : undefined);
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
      <div class="coll-title-row"><h2>${esc(c.name)}</h2>${collStatusButtonHtml(c.path)}</div>
      <div class="event-meta">
        <span>${c.start ? esc(dateAndRange(c.start, c.end)) : ""}</span>
        <span>${importingColls.has(c.path) ? `<span id="import-status">${esc(importStatusText(importingColls.get(c.path)))}</span>` : shownCountText()}</span>
        <span>${plural(shown.length, "stack")}</span>
        <span>${fmtBytes(c.total_bytes)}</span>
        ${c.offline ? `<span class="offline-word" title="Its drive is not there. Everything the catalog holds is shown; it comes back when the drive does.">Offline</span>` : ""}
      </div>
      <!-- No "Still grouping" line here (#972, JW 245): a line that goes away when grouping ends moved everything up. Grouping past 5 s is told on the waiting card (#970). -->
      <!-- STYLE.md "Screen layout" (#673): actions | secondary and tertiary actions; the secondary group ends at the
           header's right edge. -->
      <div class="actions actions-split">
        <div class="actions-main">
          ${headerMenuHtml("filter", "Filter", "filter", filterCardHtml(FILTER_LETTERS[flagFilter] || flagFilter, flagCounts()), "frame-only")}
          ${headerMenuHtml("sort", "Sort", "sort", sortCardHtml("collection", sortKeys.collection), "frame-only")}
          ${headerMenuHtml("view-collection", "View", "view", collectionViewCardHtml({ view: "stacks" }), "frame-only")}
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
  wireCollectionTitle(c);
  renameGridTitle(); // (Bento and Grid stay open over a redraw: their header takes the name it brings)
  collStatusWireHeader(); // #922: the status dropdown beside the title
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
  $("export-photos").onclick = () => { closeHeaderMenus(); openExportScreen(); }; // the Export screen (#954)
  // The header's cards (#593): the flag filter (#82), the sort and the rest.
  wireHeaderMenus($("library-body"));
  loadPrivacyRows(c); // the Archived / Sensitive / Locked boxes of the Utilities card (#707)
  $("card-filter").onchange = () => {
    setFlagFilter(filterOfCard($("card-filter")));
  };
  $("card-sort").onchange = (e) => e.target.dataset.sort && setSortKey("collection", e.target.dataset.sort);
  if (openMenu) {
    const card = $(`card-${openMenu}`);
    if (card) {
      card.hidden = false;
      placeHeaderCard(card);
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
  tryRememberedView(); // a collection left in the Grid view opens in it once its stacks and shortlist are here (#839)
}

// Selection lives within the currently open grouping's frame grid.
// `frameSelection` (a Set of file names) and `frameAnchor` (the last plain click's name, for shift-range) are view.library.selection.photos and
// .anchor in the store, as paths (ui/state/page.js).
// `gridAnchor` is an accessor over view.library.selection.stackAnchor (ui/state/page.js): the key of the stack card last clicked plainly (or with Ctrl) in the collection grid, for shift-range (#717)

/// The keys from `anchor` to `key` inclusive, in the order of `keys` (the cards as displayed), either way round; null
/// when either is not among them, so a shift-click with no usable anchor acts as a plain click (#717).
function gridRangeKeys(keys, anchor, key) {
  return rangeBetween(keys, anchor, key);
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
    gridFocus = key;
    return false;
  }
  if (e && (e.ctrlKey || e.metaKey)) {
    if (selectedGroupings.has(key)) selectedGroupings.delete(key);
    else selectedGroupings.add(key);
    gridAnchor = key;
    gridFocus = key;
    return false;
  }
  selectedGroupings.clear();
  selectedGroupings.add(key);
  gridAnchor = key;
  gridFocus = key;
  return true;
}

