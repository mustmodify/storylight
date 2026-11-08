// The grid's stack card as a lit template (view-state step VS5). `groupingCardT(g)` draws the same markup as `groupingCardHtml(g)` in
// library.js (a test holds the two to each other), from the same helpers; what differs is who owns the nodes afterwards: lit does, and it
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
      return html`<div class="sheet" data-a=${angles[i]} style=${`--a:${angles[i]}deg;transform:rotate(${angles[i]}deg);z-index:${i + 1}`}>
           <img class="thumb ph" loading="lazy" decoding="async" src=${thumbSrc(path)} draggable="false" data-path=${path} alt="">${decodeBadgeT(path)}${verifyBadgeT(path)}</div>`;
    }
  );
}

/// The flag bar's segments.
function stackBarT(c) {
  const { html, nothing } = cardLit();
  const total = c.pick + c.rej + c.unflagged;
  if (!total) return nothing;
  const seg = (cls, n) => (n ? html`<i class=${cls} style=${`width:${((n / total) * 100).toFixed(2)}%`}></i>` : nothing);
  return [seg("pk", c.pick), seg("rj", c.rej), seg("uf", c.unflagged)];
}

/// The caption's small line: parts joined by a middle dot.
function stackMetaT(g, c, tr, isStack) {
  const { html } = cardLit();
  if (!isStack) return tr;
  const parts = [];
  if (g.name) parts.push(plural(g.count, "photo"));
  if (c.pick) parts.push(html`<span class="pk">${c.pick} picked</span>`);
  if (c.rej) parts.push(html`<span class="rj">${c.rej} rejected</span>`);
  if (c.unflagged) parts.push(html`<span class="uf">${c.unflagged} unflagged</span>`);
  if (g.hidden) parts.push(html`<span class="hd">${g.hidden} hidden</span>`);
  if (tr) parts.push(tr);
  const out = [];
  parts.forEach((p, i) => {
    if (i) out.push(" · ");
    out.push(p);
  });
  return out;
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

/// The inside of a card: the stack of sheets with its badges, the flag bar, the caption.
function groupingInnerT(g) {
  const { html, nothing } = cardLit();
  const sheets = stackCardSheets(g);
  const seed = g.seed;
  const dngCover = isDngPath(sheets[sheets.length - 1]) ? html`<span class="dng-badge" title="Adobe DNG file">DNG</span>` : nothing;
  const label = g.name
    ? html`<span class="grouping-name named">${g.name}</span>`
    : g.count > 1
      ? html`<span class="grouping-name unnamed" title="Draft stack — naming it keeps it">${plural(g.count, "image")}</span>`
      : nothing;
  const tr = timeRange(g.start, g.end);
  const isStack = isStackTile(g);
  const c = stackFlagCounts(g);
  const badge = stackBadge(c);
  return html`
      <div class="stack" data-act="open">
        ${isStack ? html`<span class=${`count ${badge.cls}`} title=${plural(g.count, "photo")}>${badge.text}</span>` : singleFlagMarkT(c)}${isStack ? nothing : singleShortlistMarkT(g)}
        ${dngCover}
        ${isStack ? stackHdrBadgeT(g) : nothing}
        ${stackSheetsT(sheets, seed)}
      </div>
      ${isStack ? html`<div class="flag-bar">${stackBarT(c)}</div>` : nothing}
      <div class="grouping-cap">
        <span data-act="rename">${label}</span>
        <span class="orient">${stackOrientations(g).map((o) => html`<i class=${`oi ${o}`} title=${ORIENT_WORD[o]}></i>`)}</span>
        <small>${stackMetaT(g, c, tr, isStack)}</small>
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

/// The HDR badge (and the Merge button beside it) on the base frame of a bracket, or nothing: bracketBadge as a template.
function bracketBadgeT(f) {
  const { html, nothing } = cardLit();
  const info = bracketBadgeInfo(f);
  if (!info) return nothing;
  const merge = info.mergeable
    ? html`<button class="bracket-badge merge-open" data-merge-open=${info.id} title=${HDR_WORDS.openTitle}>${HDR_WORDS.open}</button>`
    : nothing;
  return html`<button class=${"bracket-badge" + (info.open ? " open" : "")} data-bracket-toggle=${info.id}
            title=${`HDR bracket: ${info.raws} raws${info.extra ? ` + ${info.extra} finished` : ""}. Click to ${info.open ? "tuck away" : "show"} the other frames.`}>HDR ${info.raws}${info.extra ? `+${info.extra}` : ""}</button>${merge}`;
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

/// One frame's tile in the drawer: what the figure in framePanel draws. Its state classes come from figureState (see figClasses).
function figureT(f, i, ctx) {
  const { html, nothing } = cardLit();
  const b = bracketOf(f);
  const st = figureState(f, ctx);
  return html`<figure data-path=${f.path} data-file=${f.filename} data-ar="1.5" data-bracket=${b ? b.id : nothing} class=${figClasses(st.classes)}>
                 ${photoNumberT(i + 1)}${badgeRowT(f)}
                 <img class="thumb ph" loading="lazy" decoding="async" src=${thumbSrc(f.path)} draggable="false" data-path=${f.path} alt="">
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
