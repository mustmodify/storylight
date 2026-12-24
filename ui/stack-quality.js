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

/// How long the raw check's `quality/stale` rounds are gathered before one request is made for them (#994): its rounds end a few seconds apart,
/// and each used to start a pass of its own over the stacks of its frames.
const QUALITY_STALE_GATHER_MS = 1500;

// The frames waiting to be asked for, per collection ({ frames: Set, all: bool, timer }), are private to this closure (bookkeeping of one message
// stream, not page state), so they are not a top-level variable; the two functions are the whole surface.
const { noteQualityStale, flushQualityStale } = (() => {
  const pending = new Map();

  /// Ask for what was gathered for `path`, as one request over the union. While a pass for the collection runs it is not asked (ensureQuality would
  /// drop it): it waits, and `qualityDone` flushes it. Returns whether a request was sent.
  function flushQualityStale(path) {
    const e = pending.get(path);
    if (!e) return false;
    if (e.timer) clearTimeout(e.timer);
    e.timer = null;
    if (qualityRunning.has(path)) return false;
    pending.delete(path);
    ensureQuality(path, e.all ? undefined : [...e.frames]);
    return true;
  }

  /// `quality/stale` for `frames` (all of the collection when empty): gather them, and ask once the burst is over.
  function noteQualityStale(path, frames) {
    const e = pending.get(path) || { frames: new Set(), all: false, timer: null };
    if (Array.isArray(frames) && frames.length) for (const f of frames) e.frames.add(f);
    else e.all = true;
    pending.set(path, e);
    if (!e.timer) e.timer = setTimeout(() => flushQualityStale(path), QUALITY_STALE_GATHER_MS);
  }

  return { noteQualityStale, flushQualityStale };
})();

/// Kick off (or reuse) the sharpness pass for the open collection. The backend
/// queues it and answers at once (#45 Phase B); the scores come back as
/// `quality/ranked` messages, a stack's frames at a time (`qualityPartial`), and a
/// last one saying the pass is done (`qualityDone`). The first pass on a big
/// collection decodes every preview, so it can take a bit; scores cache after that.
async function ensureQuality(path, only) {
  if (qualityRunning.has(path)) return;
  qualityRunning.add(path);
  try {
    await invoke("library_quality", { path, only: only || null });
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
  // what the raw check marked stale while the pass ran goes out now (#994); its own end comes back here, and the missing-scores check follows then
  if (flushQualityStale(path)) return;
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
  if (which === "collection") graceDrop();
  slog(`sort ${which}: ${key}`);
  if (which === "stack") {
    reorderOpenDrawer();
  } else {
    renderCollectionLive(stackOpen());
    if (gridViewOpen()) reorderOpenDrawer(); // the Grid view is sorted by the collection's Sort (#839)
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
  // The Grid view's frames come in the collection's Sort order already (the derived stack is sorted by it), and every shortlisted photo shows: no stack
  // sort, no bracket tucked behind its base (#839)
  if (gridViewOpen()) return frames;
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
/// Every frame of the open stack in the same unit as one of `files` (filenames), so a flag or a label
/// on a bracket's picture lands on all of it (#1113: the raws and our merges, not the camera's JPG).
function withBracketMates(files) {
  const all = openLoupeG ? openLoupeG.frames : loupeFrames;
  const units = new Set();
  for (const f of all) {
    const b = bracketOf(f);
    if (b && b.unit && files.includes(f.filename)) units.add(b.unit);
  }
  const out = new Set(files);
  for (const f of all) {
    const b = bracketOf(f);
    if (b && units.has(b.unit)) out.add(f.filename);
  }
  return [...out];
}

/// How many photos `files` (filenames) are, as the person counts them: a bracket's unit is one.
function photoCount(files) {
  const all = openLoupeG ? openLoupeG.frames : loupeFrames;
  return new Set(files.map((name) => {
    const f = all.find((x) => x.filename === name);
    return f ? unitKeyOf(f.path) : name;
  })).size;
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
  // the badge opens the HDR screen (ui/hdr.js, #1033): only when two or more of the bracket's frames are
  // raws that can be merged; otherwise it keeps the toggle.
  const mergeable = mates.filter((x) => ["base", "wing"].includes(bracketOf(x).role)).length >= 2;
  return { id: b.id, raws, extra, open: expandedBrackets.has(b.id), mergeable };
}
function bracketBadge(f) {
  const info = bracketBadgeInfo(f);
  if (!info) return "";
  const { id, raws, extra, open, mergeable } = info;
  // ONE badge (#1033): a bracket that can be merged opens the HDR screen on a click; one that cannot keeps the toggle (show / tuck away the other frames)
  if (mergeable) {
    return `<button class="bracket-badge merge-open" data-merge-open="${esc(id)}" title="${esc(HDR_WORDS.badgeOpenTitle(raws, extra))}">${esc(HDR_WORDS.badge(raws, extra))}</button>`;
  }
  return `<button class="bracket-badge${open ? " open" : ""}" data-bracket-toggle="${esc(id)}"
            title="HDR bracket: ${raws} raws${extra ? ` + ${extra} finished` : ""}. Click to ${open ? "tuck away" : "show"} the other frames.">${esc(HDR_WORDS.badge(raws, extra))}</button>`;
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
  root.classList.toggle("selected", stackLooksSelected(g));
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
        for (const n of rangeBetween(order, frameAnchor, file) || []) frameSelection.add(n);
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
      // another frame shows that photo in it. The Grid view (#839) always worked this way: now a stack does too.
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
  if (lb) lb.classList.toggle("multi", stackKeysSelectedNow().size >= 2);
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

