// The grid's stack card as a lit template (view-state step VS5). `groupingCardT(g)` draws the same markup as `groupingCardHtml(g)` in
// stack-cards.js (a test holds the two to each other), from the same helpers; what differs is who owns the nodes afterwards: lit does, and it
// updates only the bindings whose values changed (a count, a bar segment, a class), so one flag on one stack is a few attribute and text
// updates on that card's own element and nothing else is touched.
//
// Rules for what lives on a card drawn this way: code does not write into a lit part (no textContent/innerHTML on the count badge, the flag bar,
// the caption, the sheets): it changes the stack and the card is drawn again. Adding a class, an attribute or an extra node at the end of an
// element (the overlays: labels, stand-ins, change dots) does not touch lit's parts and is fine.

const cardLit = () => window.lit;

/// A decode warning badge on a sheet, or nothing.
function decodeBadgeT(path) {
  const { html, nothing } = cardLit();
  if (!isUndecodable(path)) return nothing;
  return html`<button class="decode-warn" data-path=${path} tabindex="-1" title=${decodeExcuse(path).join(" ")}>&#9888;</button>`;
}

/// A "this copy did not match what came off the card" badge on a sheet, or nothing.
function verifyBadgeT(path) {
  const { html, nothing } = cardLit();
  const why = verifyFailedOf(path);
  if (!why) return nothing;
  return html`<button class="verify-warn" data-path=${path} tabindex="-1" title=${`This copy did not match what came off the card (${why}). Click for options.`}>&ne;</button>`;
}

/// The scattered sheets of a stack, kept by path (a re-ranked cover moves a sheet, it does not reload its picture).
function stackSheetsT(paths, seed) {
  const { html, repeat } = cardLit();
  const p = (paths || []).filter(Boolean);
  const angles = scatterAngles(seed, p.length);
  const at = new Map(p.map((path, i) => [path, i]));
  return repeat(
    p,
    (path) => path,
    (path) => {
      const i = at.get(path);
      return html`<div class="sheet" data-a=${angles[i]} style=${`--a:calc(var(--fan, 1) * ${angles[i]}deg);transform:rotate(var(--a));z-index:${i + 1}`}>
           <img class="thumb ph" loading="lazy" decoding="async" src=${thumbSrc(path)} draggable="false" data-path=${path} alt="">${decodeBadgeT(path)}${verifyBadgeT(path)}</div>`;
    }
  );
}

/// The flag bar's segments.
function stackBarT(c) {
  const { html, nothing } = cardLit();
  const total = c.pick + c.keep + c.rej + c.undecided;
  if (!total) return nothing;
  const seg = (cls, n) => (n ? html`<i class=${cls} style=${`width:${((n / total) * 100).toFixed(2)}%`}></i>` : nothing);
  return [seg("pk", c.pick), seg("kp", c.keep), seg("rj", c.rej), seg("uf", c.undecided)];
}

/// The lines the bar's hover shows (see stackStatLines), as a template.
function stackStatsT(g, c, tr) {
  const { html } = cardLit();
  return stackStatLines(g, c, tr).map(([cls, t]) => html`<span class=${cls}>${t}</span>`);
}

/// A single photo's flag mark (see singleFlagMark), or nothing.
function singleFlagMarkT(c) {
  const { html, nothing } = cardLit();
  const m = singleFlagMark(c);
  return m ? html`<span class=${`count ${m.cls}`} data-single="1" title=${m.title}>${m.text}</span>` : nothing;
}

/// A single photo's shortlist mark (see singleShortlistMarkHtml), or nothing.
function singleShortlistMarkT(g) {
  const { html, nothing } = cardLit();
  return g.frames.length === 1 && shortlistedOf(g.frames[0].path) && shortlistMarkShown("stacks") ? html`<span class="shortlist-mark" title=${SHORTLIST_MARK_TITLE}></span>` : nothing;
}

/// The HDR badge on a stack that holds bracketed frames, or nothing.
function stackHdrBadgeT(g) {
  const { html, nothing } = cardLit();
  const b = stackHdrInfo(g);
  return b ? html`<span class=${"bracket-badge tile-hdr" + b.cls} title=${b.title}>${b.text}</span>` : nothing;
}

// ------------------------------------------------------------------------------------------------ the orientation icons (#875)

/// How a photo's shape reads: "portrait", "landscape" or "square" (within 5% of 1:1), from its width / height; null when it is not known.
function orientationOf(ar) {
  if (!(ar > 0) || !isFinite(ar)) return null;
  return Math.abs(ar - 1) <= 0.05 ? "square" : ar < 1 ? "portrait" : "landscape";
}

/// The crops the cards have read, and the reading of them. Function-held: a cache of backend answers, not view or data.
function orientState() {
  return (orientState.v ||= { crops: new Map(), loadedFor: null, loading: null, epoch: 0, timer: 0, dropTimer: 0 });
}

/// What bumps whenever a crop was read or dropped: a card's drawing depends on it (see memoCardT).
const orientEpoch = () => orientState().epoch;

/// The shape of the photo as it is shown: the cropped one (the edit's crop and quarter turns) when the photo has an edit with a crop,
/// otherwise the catalog's display-oriented dimensions; 0 when the dimensions are not known yet.
function shownAspect(path) {
  const d = dimsMap[pathKey(path)];
  if (!d || !(d[0] > 0) || !(d[1] > 0)) return 0;
  let [w, h] = d;
  const c = orientState().crops.get(pathKey(path));
  if (c) {
    if (c.turned) [w, h] = [h, w];
    w *= c.w;
    h *= c.h;
  }
  return w > 0 && h > 0 ? w / h : 0;
}

/// Read the crops of the open collection, once: ONE catalog read (`library_crops`: the edits that change a shape, #880) instead of one
/// `develop_peek` per photo. Called as the cards are drawn; it does nothing while the collection's crops are read or being read. One redraw of
/// the grid's cards when what was read changes a shape.
function orientAsk() {
  const st = orientState();
  if (!openCollection) return;
  const dir = openCollection.path;
  if (st.loadedFor === dir || st.loading === dir) return;
  st.loading = dir;
  Promise.resolve()
    .then(() => invoke("library_crops", { dir }))
    .then((m) => {
      if (!openCollection || openCollection.path !== dir) return;
      st.loadedFor = dir;
      let changed = false;
      for (const [k, v] of st.crops) if (v.db) { st.crops.delete(k); changed = true; } // what the backend said before; a later read says it afresh
      for (const [p, c] of Object.entries(m || {})) {
        const w = 1 - (c[0] || 0) - (c[2] || 0);
        const h = 1 - (c[1] || 0) - (c[3] || 0);
        if (w > 0 && h > 0) { st.crops.set(pathKey(p), { w, h, turned: (((c[4] || 0) % 2) + 2) % 2 === 1, db: true }); changed = true; }
      }
      if (changed) { orientRepaintSoon(); orientRelay(); shapesChanged(); }
    })
    .catch(() => {})
    .then(() => { if (st.loading === dir) st.loading = null; });
}

/// #925: a crop or turn was read or dropped, so every box sized from a photo's shape takes the new shape: the drawer's tiles (and Winnow's cells
/// and the preview-view's frame column, which read the same `data-ar`), and the preview-view's own photo box.
function orientRelay() {
  document.querySelectorAll(".stack-loupe figure[data-path]").forEach((fig) => {
    const ar = shownAspect(fig.dataset.path || "");
    if (ar > 0) fig.dataset.ar = ar.toFixed(4);
  });
  if (typeof scheduleDrawerLayout === "function") scheduleDrawerLayout();
  if (typeof placePreviewView === "function") placePreviewView();
}

function orientRepaintSoon() {
  const st = orientState();
  clearTimeout(st.timer);
  st.timer = setTimeout(() => {
    st.changed = false;
    st.epoch++;
    const grid = document.querySelector("#library-body .groupings");
    if (!grid || !openCollection || scanActive) return;
    renderGridCards(grid, visibleStacks(groupings, flagFilter));
  }, 120);
}

/// A photo's edit changed: the collection's crops are read again, once the edits have been quiet for half a second (a slider drag says
/// `develop.changed` all the time, and the read is the whole collection's).
function orientDrop() {
  const st = orientState();
  clearTimeout(st.dropTimer);
  st.dropTimer = setTimeout(() => { st.loadedFor = null; orientAsk(); }, 500);
}
if (window.Bus) {
  window.Bus.on("develop.saved", (p) => p && p.path && orientDrop());
  window.Bus.on("develop.changed", (p) => p && p.path && orientDrop());
}

/// The orientations a stack's photos have, in the order portrait, landscape, square; none for a photo whose shape is not known.
function stackOrientations(g) {
  const frames = g.frames || [];
  orientAsk();
  const seen = new Set(frames.map((f) => orientationOf(shownAspect(f.path))));
  return ["portrait", "landscape", "square"].filter((o) => seen.has(o));
}

const ORIENT_WORDS = { portrait: "Portrait", landscape: "Landscape", square: "Square" };
/// Each icon's rectangle in a 14 x 14 box: 2:3 standing, 3:2 lying, 1:1.
const ORIENT_RECTS = { portrait: [3.5, 1.75, 7, 10.5], landscape: [1.75, 3.5, 10.5, 7], square: [2.5, 2.5, 9, 9] };

/// The icons after a card's title: markup (the string renderer).
function orientIconsHtml(g) {
  const os = stackOrientations(g);
  if (!os.length) return "";
  return `<span class="ori-icons">${os.map((o) => { const [x, y, w, h] = ORIENT_RECTS[o]; return `<svg class="ori ori-${o}" viewBox="0 0 14 14" aria-label="${ORIENT_WORDS[o]}"><title>${ORIENT_WORDS[o]}</title><rect x="${x}" y="${y}" width="${w}" height="${h}" rx="1"></rect></svg>`; }).join("")}</span>`;
}

/// The same icons as a template (the lit renderer).
function orientIconsT(g) {
  const { html, nothing } = cardLit();
  const os = stackOrientations(g);
  if (!os.length) return nothing;
  return html`<span class="ori-icons">${os.map((o) => { const [x, y, w, h] = ORIENT_RECTS[o]; return html`<svg class=${`ori ori-${o}`} viewBox="0 0 14 14" aria-label=${ORIENT_WORDS[o]}><title>${ORIENT_WORDS[o]}</title><rect x=${x} y=${y} width=${w} height=${h} rx="1"></rect></svg>`; })}</span>`;
}

/// The inside of a card: the stack of sheets with its badges, the flag bar, the caption.
function groupingInnerT(g) {
  const { html, nothing } = cardLit();
  const sheets = stackCardSheets(g);
  const seed = g.seed;
  const dngCover = isDngPath(sheets[sheets.length - 1]) ? html`<span class="dng-badge" title="Adobe DNG file">DNG</span>` : nothing;
  const isStack = isStackTile(g);
  const tr = timeRange(g.start, g.end);
  // One caption line (#1162), as groupingInnerHtml draws it.
  const label = g.name
    ? html`<span class="grouping-name named">${g.name}</span>`
    : isStack
      ? html`<span class="grouping-name unnamed" title="Draft stack — naming it keeps it">${plural(unitCount(g.frames), "image")}</span>`
      : tr
        ? html`<span class="grouping-name unnamed">${tr}</span>`
        : nothing;
  const why = isStack ? "" : cantDevelopWhy(g);
  const c = stackFlagCounts(g);
  const badge = stackBadge(c);
  return html`
      <div class="stack" data-act="open">
        ${isStack ? html`<span class=${`count ${badge.cls}`} title=${plural(unitCount(g.frames), "photo")}>${badge.text}</span>` : singleFlagMarkT(c)}${isStack ? nothing : singleShortlistMarkT(g)}
        ${dngCover}
        ${isStack ? stackHdrBadgeT(g) : nothing}
        ${isStack ? html`<div class="card-stats" aria-hidden="true">${stackStatsT(g, c, tr)}</div>` : nothing}
        ${stackSheetsT(sheets, seed)}
      </div>
      ${isStack ? html`<div class="flag-bar">${stackBarT(c)}</div>` : nothing}
      <div class="grouping-cap">
        <div class="grouping-title"><span data-act="rename">${label}</span>${isStack && g.name ? html`<span class="grouping-count">(${plural(unitCount(g.frames), "photo")})</span>` : nothing}${why ? html`<span class="cant-develop" title=${why}>Can't develop this camera yet</span>` : nothing}${orientIconsT(g)}</div>
      </div>`;
}

/// A whole card: what groupingCardHtml(g) draws, as a template.
function groupingCardT(g) {
  const { html } = cardLit();
  return html`<div class="grouping" data-key=${g.key} data-sig=${stackSig(g)}>${groupingInnerT(g)}</div>`;
}

// ------------------------------------------------------------------------------------------------ the drawer's frame panel

/// The number over a photo (see photoNumberHtml): a template.
function photoNumberT(n) {
  const { html } = cardLit();
  return html`<svg class="photo-num" viewBox="0 0 100 100" preserveAspectRatio="xMidYMid meet" aria-hidden="true"><text x="50" y="50" text-anchor="middle" dominant-baseline="central" font-size="40">${n}</text></svg>`;
}

/// The HDR badge on the base frame of a bracket, or nothing: bracketBadge as a template. ONE badge (#1033): where the bracket can be merged a click opens the
/// HDR screen; where it cannot (a split bracket, fewer than two raws) it keeps the toggle that shows and tucks away the bracket's other frames.
function bracketBadgeT(f) {
  const { html, nothing } = cardLit();
  const info = bracketBadgeInfo(f);
  if (!info) return nothing;
  if (info.mergeable) {
    return html`<button class="bracket-badge merge-open" data-merge-open=${info.id} title=${HDR_WORDS.badgeOpenTitle(info.raws, info.extra)}>${HDR_WORDS.badge(info.raws, info.extra)}</button>`;
  }
  return html`<button class=${"bracket-badge" + (info.open ? " open" : "")} data-bracket-toggle=${info.id}
            title=${`HDR bracket: ${info.raws} raws${info.extra ? ` + ${info.extra} finished` : ""}. Click to ${info.open ? "tuck away" : "show"} the other frames.`}>${HDR_WORDS.badge(info.raws, info.extra)}</button>`;
}

/// The labels on a frame's tile: DNG and the bracket badge side by side, or nothing.
function badgeRowT(f) {
  const { html, nothing } = cardLit();
  const dng = isDngPath(f.filename || f.path) ? html`<span class="dng-badge" title="Adobe DNG file">DNG</span>` : nothing;
  const hdr = bracketBadgeT(f);
  return dng === nothing && hdr === nothing ? nothing : html`<span class="badge-row">${dng}${hdr}</span>`;
}

/// The state classes of a figure, set by the store and only those: the directive toggles the classes it is given and leaves every other
/// class on the element alone (winnow's, the flag filter's, the stand-in dot's, which are still added by hand until their state is in the store).
// loose: a framework handle (observer, directive, animation frame): not state
let figClassDirective = null;
function figClasses(map) {
  const lit = cardLit();
  if (!figClassDirective) {
    class FigClasses extends lit.Directive {
      constructor(part) {
        super(part);
        if (part.type !== lit.PartType.ATTRIBUTE || part.name !== "class") throw new Error("figClasses is for a class attribute");
      }
      render() {
        return lit.nothing;
      }
      update(part, [classes]) {
        for (const [name, on] of Object.entries(classes)) part.element.classList.toggle(name, !!on);
        return lit.noChange;
      }
    }
    figClassDirective = lit.directive(FigClasses);
  }
  return figClassDirective(map);
}

/// A drawer tile's picture address: the tile has none until it comes near the screen (fitDrawerTiles gives it one, #1177); one that has
/// its picture takes the new address when the photo's changes.
// loose: a framework handle (observer, directive, animation frame): not state
let tilePictureDirective = null;
function tilePicture(url) {
  const lit = cardLit();
  if (!tilePictureDirective) {
    class TilePicture extends lit.Directive {
      render() {
        return lit.nothing;
      }
      update(part, [next]) {
        if (this.url !== undefined && next !== this.url && part.element.hasAttribute("src")) part.element.src = next;
        this.url = next;
        return lit.noChange;
      }
    }
    tilePictureDirective = lit.directive(TilePicture);
  }
  return tilePictureDirective(url);
}

/// One frame's tile in the drawer: what the figure in framePanel draws. Its state classes come from figureState (see figClasses).
function figureT(f, i, ctx) {
  const { html, nothing } = cardLit();
  const b = bracketOf(f);
  const st = figureState(f, ctx);
  return html`<figure data-path=${f.path} data-file=${f.filename} data-ar="1.5" data-bracket=${b ? b.id : nothing} class=${figClasses(st.classes)}>
                 ${photoNumberT(i + 1)}${badgeRowT(f)}
                 <img class="thumb ph" loading="lazy" decoding="async" ${tilePicture(thumbSrc(f.path))} draggable="false" data-path=${f.path} alt="">
                 ${decodeBadgeT(f.path)}${verifyBadgeT(f.path)}
                 <div class="tile-line"><span class="tl-name">${f.filename}</span><span class="tl-mark">${st.trophy ? html`<span class="trophy-badge" title=${st.trophyTitle}>🏆</span>` : nothing}<span class="shortlist-mark" title=${SHORTLIST_MARK_TITLE} aria-hidden="true"></span><span class="flag-badge" aria-hidden="true">${st.mark}</span></span></div>
               </figure>`;
}

/// The drawer's frame panel as a template, its figures kept by file name.
function framePanelT(g) {
  const { html, repeat } = cardLit();
  const ctx = figureCtx(g);
  return html`
    <div class="frame-panel" data-panel=${g.key}>
      <div class="frame-grid" data-grid=${g.key}>${repeat(g.frames, (f) => f.filename, (f, i) => figureT(f, i, ctx))}</div>
    </div>`;
}

// ------------------------------------------------------------------------------------------------ the grace period (#1105)

/// JW's two waits (2026-12-20, items 432 and 433), one length: a stack whose last photo was just rejected keeps its full look this long before it
/// mutes, and a grid sorted by rating keeps a stack whose rating changed in its place this long before it moves.
const GRACE = { ms: 5000 }; // a test shortens it (the real-frame run waits in real time)

/// The waits in progress: `muting` = stack key -> the timer that will mute it; `order` = the grid's stack keys as held for the stacks in `held`
/// (null: nothing is held), of the collection `dir`. Function-held: timers, not view or data.
function graceState() {
  return (graceState.v ||= { muting: new Map(), order: null, held: new Set(), timer: 0, dir: null });
}

/// Is every photo of this stack rejected? Read from the whole stack, not the copy a filter made of it.
const stackAllRejected = (g) => !!g && isStackTile(g) && g.frames.every((f) => flagOf(f.path) === -1);

/// The muted look of the grid's cards (`.all-rejected`): every fully rejected stack's, but for those still in their grace. A stack that was
/// already rejected when it was drawn has none: only a flag made here starts one.
function paintMuted() {
  const st = graceState();
  const byKey = new Map(groupings.map((g) => [g.key, g]));
  for (const n of document.querySelectorAll("#library-body .grouping")) {
    n.classList.toggle("all-rejected", !st.muting.has(n.dataset.key) && stackAllRejected(byKey.get(n.dataset.key)));
  }
}

/// Call BEFORE the user's flag `flag` on `paths` is applied; call what it returns after. It starts or cancels the stacks' mute waits and, with the
/// grid sorted by rating, holds the order the grid has. All of it is set up first, from what the flags WILL be: applying them redraws the grid.
function graceBeforeFlag(paths, flag) {
  const st = graceState();
  if (!openCollection) return () => {};
  const want = new Set(paths.map((p) => pathKey(p)));
  const touched = groupings.filter((g) => g.frames.some((f) => want.has(pathKey(f.path))));
  if (!touched.length) return () => {};
  const will = (p) => (want.has(pathKey(p)) ? flag : flagOf(p));
  graceActedOn(touched.map((g) => g.key)); // another stack than the held one: it moves now, before this change
  for (const g of touched) {
    const now = isStackTile(g) && g.frames.every((f) => will(f.path) === -1);
    if (now && !stackAllRejected(g)) {
      st.muting.set(g.key, setTimeout(() => { st.muting.delete(g.key); paintMuted(); }, GRACE.ms));
    } else if (!now && st.muting.has(g.key)) {
      clearTimeout(st.muting.get(g.key));
      st.muting.delete(g.key);
    }
  }
  if (sortKeys.collection === "rating" && touched.some((g) => stackScore(g, will) !== stackScore(g, flagOf))) {
    if (!st.order) {
      st.order = visibleStacks(groupings, flagFilter).map((g) => g.key);
      st.dir = openCollection.path;
    }
    for (const g of touched) st.held.add(g.key);
    clearTimeout(st.timer);
    st.timer = setTimeout(graceRelease, GRACE.ms);
  }
  return paintMuted;
}

/// The user acted on the stacks `keys` (opened, flagged or scored one): a held order of OTHER stacks is let go.
function graceActedOn(keys) {
  const st = graceState();
  if (st.order && keys.some((k) => !st.held.has(k))) graceRelease();
}

/// The held stacks fly to where the sort puts them.
function graceRelease() {
  const st = graceState();
  if (!st.order) return;
  const stale = !openCollection || openCollection.path !== st.dir;
  graceDrop();
  if (!stale) renderCollectionLive(stackOpen());
}

/// Forget a held order (the sort changed, or it was let go).
function graceDrop() {
  const st = graceState();
  clearTimeout(st.timer);
  st.order = null;
  st.held = new Set();
}

/// `sorted` in the held order while one is held: stacks it does not name keep their sorted place after the named ones.
function graceOrder(sorted) {
  const st = graceState();
  if (!st.order || !openCollection || openCollection.path !== st.dir) return sorted;
  const at = new Map(st.order.map((k, i) => [k, i]));
  const rank = (g) => (at.has(g.key) ? at.get(g.key) : st.order.length);
  return sorted.slice().sort((a, b) => rank(a) - rank(b));
}

// Opening another stack is acting on it. The move waits until the drawer's own motion has started (#1103), so the cards fly over a settled screen.
SL.render((next, prev) => {
  const key = next.view.library.stack;
  if (key && key !== prev.view.library.stack && graceState().order) setTimeout(() => graceActedOn([key]), ENTRY_HOLD_MS);
});
