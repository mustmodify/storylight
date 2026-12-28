// The Bento's plan (#1182, JW 500, 503 and 510): every photo keeps its own shape, 4 px gutters, no holes, no cropping, in three
// sizes that are a number of units across.
//
// The photos, in the order shown, are cut into BANDS that fill the width. A band is a row of BLOCKS; a block is one photo, or
// up to BENTO_BLOCK photos divided into columns and rows, nested (a "tree" below). With the shapes fixed, a block's width follows
// linearly from its height (gutters included), so a band laid to the full width has one height and its tiles fill it exactly.
// A unit is a 4:3 cell, `units` of them across; a band aims at two units tall, an ordinary tile at one unit, a big one at about
// two by two, a pick at a big one. The blocks are the ones with the lowest total cost.
//
// Numbers in, numbers out: nothing here reads the page (drawer-layout.js places the tiles).
const BENTO_GAP = 4;
const BENTO_ACROSS = Object.freeze({ s: 8, m: 6, l: 4 }); // units across at Small, Medium and Large; half as many beside an open photo
const BENTO_UNIT_MIN = 110; // px: fewer units across rather than a narrower one
const BENTO_BLOCK = 5;
// A list is planned in chunks of this many photos, cut by the photo's place in it, so that any chunk can be planned by itself (the one on
// the screen first). No band crosses a cut.
const BENTO_CHUNK = 96;

/// Every way to divide 2..BENTO_BLOCK photos, in order, into columns and rows with columns outermost (stacked, one above the
/// next): ALL[n] is a list of { row, kids, sizes }, a kid being null (one photo) or a tree of the other direction.
const BENTO_TREES = Object.freeze((() => {
  const made = {};
  const trees = (n, row) => {
    if (n === 1) return [null];
    const key = `${n}${row}`;
    if (made[key]) return made[key];
    const out = [];
    const build = (sizes, i, kids) => {
      if (i === sizes.length) return void out.push({ row, kids, sizes });
      for (const t of trees(sizes[i], !row)) build(sizes, i + 1, [...kids, t]);
    };
    const parts = (left, sizes) => {
      if (!left) return void (sizes.length > 1 && build(sizes, 0, []));
      for (let k = 1; k <= left; k++) parts(left - k, [...sizes, k]);
    };
    parts(n, []);
    return (made[key] = out);
  };
  const all = [[], [null]];
  for (let n = 2; n <= BENTO_BLOCK; n++) all[n] = trees(n, false);
  return all;
})());

/// [a, b] of the subtree starting at photo `i`: its width is a * height + b.
function bentoSize(t, ars, i) {
  if (!t) return [ars[i], 0];
  let x = 0, y = 0;
  for (let k = 0; k < t.kids.length; i += t.sizes[k], k++) {
    const [a, b] = bentoSize(t.kids[k], ars, i);
    if (t.row) { x += a; y += b; }
    else { x += 1 / a; y += b / a; }
  }
  const gaps = BENTO_GAP * (t.kids.length - 1);
  return t.row ? [x, y + gaps] : [1 / x, (y - gaps) / x];
}

/// Put the subtree's tiles into out[i..] at (x, y), w by h.
function bentoPlace(t, ars, i, x, y, w, h, out) {
  if (!t) return void (out[i] = { x, y, w, h });
  for (let k = 0; k < t.kids.length; i += t.sizes[k], k++) {
    const [a, b] = bentoSize(t.kids[k], ars, i);
    if (t.row) {
      const cw = a * h + b;
      bentoPlace(t.kids[k], ars, i, x, y, cw, h, out);
      x += cw + BENTO_GAP;
    } else {
      const ch = (w - b) / a;
      bentoPlace(t.kids[k], ars, i, x, y, w, ch, out);
      y += ch + BENTO_GAP;
    }
  }
}

/// The unit's width and the band's height aimed at, for `units` across a width W in a window H.
function bentoAim(W, H, units) {
  const u = W / units;
  return { u, h0: Math.min(1.5 * u, H) }; // two 4:3 units tall
}

/// The blocks that can start at photo i, the cheapest of each count and width: [{ k, t, w, a, b, c }].
function bentoBlocks(ars, picks, mixed, i, to, W, aim, tmp) {
  const { u, h0 } = aim, unit = u * u * 0.75, found = new Map();
  for (let k = 1; k <= BENTO_BLOCK && i + k <= to; k++) {
    for (const t of BENTO_TREES[k]) {
      const [a, b] = bentoSize(t, ars, i), w = a * h0 + b;
      if (!(w > 0) || (t && w > 1.25 * W)) continue;
      bentoPlace(t, ars, i, 0, 0, w, h0, tmp);
      let c = 0, small = false;
      for (let j = i; j < i + k; j++) {
        const r = tmp[j], units = (r.w * r.h) / unit;
        if (t && Math.min(r.w, r.h) < 0.42 * u) { small = true; break; }
        c += mixed && picks[j] ? 0.8 * Math.abs(Math.log(units / 3)) : Math.min(Math.abs(Math.log(units)), Math.abs(Math.log(units / 3.2)) + 1.1);
      }
      if (small) continue;
      const key = `${k} ${Math.round((2 * w) / u)}`, old = found.get(key);
      if (!old || c < old.c) found.set(key, { k, t, w, a, b, c });
    }
  }
  return [...found.values()];
}

/// The cheapest bands for photos from..to (not including `to`): [{ i, n, blocks: [{ i, t }], short }]. `end` says `to` is the last photo.
/// One pass from the top: a state is a band being filled, kept once per (next photo, width so far).
function bentoBands(ars, picks, mixed, from, to, W, H, units) {
  const aim = bentoAim(W, H, units), { u, h0 } = aim, tallest = Math.min(H, 1.3 * h0), tmp = [];
  const states = Array.from({ length: to - from + 1 }, () => new Map());
  const closed = new Array(to - from + 1).fill(null); // the cheapest way to have whole bands up to a photo
  closed[0] = { c: 0 };
  for (let i = from; i < to; i++) {
    const here = [...states[i - from].values()];
    if (closed[i - from]) here.push({ start: i, w: 0, A: 0, B: 0, nb: 0, big: 0, stacked: 0, c: closed[i - from].c });
    states[i - from] = null;
    const blocks = bentoBlocks(ars, picks, mixed, i, to, W, aim, tmp);
    for (const s of here) {
      for (const block of blocks) {
        const at = i + block.k, nb = s.nb + 1;
        const w = s.w + block.w + (s.nb ? BENTO_GAP : 0), A = s.A + block.a, B = s.B + block.b, c = s.c + block.c;
        const big = s.big | (block.k === 1), stacked = s.stacked | (block.k > 1);
        // most of these lead nowhere cheaper: the state is made only when one does
        let made = null;
        const state = () => made || (made = { start: s.start, w, A, B, nb, big, stacked, c, prev: s, i, t: block.t });
        const h = (W - B - BENTO_GAP * (nb - 1)) / A;
        const mix = big && stacked ? 0 : 1.2; // a clear big and small
        let cost = Infinity, short = false;
        if (h > tallest) { cost = c + mix + (at === ars.length ? 6 : 100); short = true; } // stops short of the edge: the last band only, if anything else will do
        else if (h > 0 && (h >= 0.72 * h0 || nb === 1)) cost = c + mix + 4 * Math.abs(Math.log(h / h0)) * Math.sqrt(at - s.start);
        if (cost < Infinity && (!closed[at - from] || cost < closed[at - from].c)) closed[at - from] = { c: cost, state: state(), short };
        if (at < to && w < 1.25 * W) {
          const key = Math.round((2 * w) / u) * 4 + big * 2 + stacked, map = states[at - from], old = map.get(key);
          if (!old || c < old.c) map.set(key, state());
        }
      }
    }
  }
  const out = [];
  for (let at = to; at > from; ) {
    const { state, short } = closed[at - from], blocks = [];
    for (let s = state; s.prev; s = s.prev) blocks.unshift({ i: s.i, t: s.t });
    out.unshift({ i: state.start, n: at - state.start, blocks, short });
    at = state.start;
  }
  return out;
}

/// The bands of chunk `c`.
function bentoChunk(ars, picks, c, W, H, units) {
  const from = c * BENTO_CHUNK, to = Math.min(ars.length, from + BENTO_CHUNK);
  const picked = picks.reduce((k, p) => k + (p ? 1 : 0), 0);
  return bentoBands(ars, picks, picked > 0 && picked < picks.length, from, to, W, H, units);
}

/// Put a band's tiles into out[band.i..], its top at `y`; returns its height.
function bentoBandTiles(ars, band, y, W, H, units, out) {
  const sizes = band.blocks.map((b) => bentoSize(b.t, ars, b.i));
  const A = sizes.reduce((s, x) => s + x[0], 0), B = sizes.reduce((s, x) => s + x[1], 0);
  let h = (W - B - BENTO_GAP * (band.blocks.length - 1)) / A;
  h = Math.min(h, H, band.short ? bentoAim(W, H, units).h0 : h);
  let x = 0;
  band.blocks.forEach((b, k) => {
    const w = sizes[k][0] * h + sizes[k][1];
    bentoPlace(b.t, ars, b.i, x, y, w, h, out);
    x += w + BENTO_GAP;
  });
  return h;
}

/// The whole plan at once: { tiles: [{ x, y, w, h }], bands, height }.
function bentoLayout(ars, picks, W, H, units) {
  const tiles = new Array(ars.length), bands = [];
  let y = 0;
  for (let c = 0; c * BENTO_CHUNK < ars.length; c++) {
    for (const band of bentoChunk(ars, picks, c, W, H, units)) {
      y += bentoBandTiles(ars, band, y, W, H, units, tiles) + BENTO_GAP;
      bands.push(band);
    }
  }
  return { tiles, bands, height: Math.max(0, y - BENTO_GAP) };
}
