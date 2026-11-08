"use strict";
// node tools/state-test/run.js: the tests of every transformation in ui/state/ (docs/design/view-state.md 3.2a). No dependencies.
//
// What fails the run:
//   - a registered type with no case in cases.js;
//   - a transformation that mutates its input (the inputs are deep-frozen);
//   - a slice a case did not list in `touches` that comes back as a different object (an identity break);
//   - a result that is not what the case expects, a reconcile rule that does not hold, a sequence that ends wrong;
//   - the checks themselves not catching a bad transformation (the self-test at the end registers three on purpose).
const { cases, reconcileCases, sequences, clone, state, eq, is, stack } = require("./cases.js");
const S = require("../../ui/state/transforms.js");
require("../../ui/state/restore.js");
require("../../ui/state/history.js");

const failures = [];
let passed = 0;
const record = (name, fn) => {
  try {
    fn();
    passed++;
  } catch (e) {
    failures.push(`${name}: ${e.message}`);
  }
};

const deepFreeze = (x) => {
  if (x && typeof x === "object" && !Object.isFrozen(x)) {
    Object.freeze(x);
    for (const k of Object.keys(x)) deepFreeze(x[k]);
  }
  return x;
};

/// Run one transformation case; throws on the first thing wrong. `table` is where the function is looked up.
function checkCase(c, table) {
  const fn = table[c.type];
  if (!fn) throw new Error(`no transformation called ${c.type}`);
  const before = clone(c.before);
  deepFreeze(before);
  let out;
  try {
    out = fn(before.view, before.data, c.args);
  } catch (e) {
    if (c.throws && c.throws.test(e.message)) return;
    throw e;
  }
  if (c.throws) throw new Error(`should have thrown ${c.throws}`);
  if (!out || !out.view || !out.data) throw new Error("must return { view, data }");
  // every top-level slice the case does not list must be the same object
  for (const root of ["view", "data"]) {
    for (const k of Object.keys(before[root])) {
      if (!(c.touches || []).includes(`${root}.${k}`) && out[root][k] !== before[root][k]) throw new Error(`${root}.${k} changed but the case does not list it (identity broke)`);
    }
  }
  // ...and a slice that is listed and equal in value should still be the very same object when nothing changed in it
  if (c.expect) c.expect(out, before);
}

// ---- 1. every registered type has a case, and every case passes -----------------------------------------------------------
const covered = new Set(cases.map((c) => c.type));
for (const t of S.types()) record(`coverage of ${t}`, () => is(covered.has(t), `the type ${t} is registered but has no case in tools/state-test/cases.js`));
for (const c of cases) record(`${c.type}: ${c.name}`, () => checkCase(c, S.transforms));
for (const c of cases) record(`${c.type} is registered (${c.name})`, () => is(S.transforms[c.type], "a case for a type that is not registered"));

// ---- 2. reconcile, rule by rule -----------------------------------------------------------------------------------------
for (const c of reconcileCases) {
  record(`reconcile: ${c.name}`, () => {
    const before = state(c.build);
    const after = clone(before);
    c.change(after.data);
    after.data.stackOf = S.stackOfFrom(after.data.stacks); // the fact transformations keep it; a hand-made change recomputes it
    deepFreeze(before);
    deepFreeze(after);
    const out = S.reconcile(after.view, after.data, before.data);
    c.expect(out, after);
  });
}

// ---- 2a. the Shortlist view's derived stack (#839) --------------------------------------------------------------------------------------
{
  const fr = (n, captured) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3`, captured });
  const mkState = (marks, sort) => {
    const s = state((st) => {
      st.data.open = [{ key: "k1", frames: [fr("a", "10:03"), fr("b", "10:01")] }, { key: "k2", frames: [fr("c", "10:02"), fr("d", "10:00")] }];
      st.data.stacks = { k1: st.data.open[0], k2: st.data.open[1] };
      st.data.stackOf = S.stackOfFrom(st.data.stacks);
      st.data.photos = marks;
      if (sort) st.view.library.sort.collection = sort;
    });
    return s;
  };
  const names = (g) => g.frames.map((f) => f.filename).join("");
  record("shortlistStack: the shortlisted photos of every stack, flat, in the collection's Sort order (shoot time)", () => {
    const s = mkState({ "e:/x/a.cr3": { shortlisted: true }, "e:/x/c.cr3": { shortlisted: true }, "e:/x/d.cr3": { shortlisted: true } });
    const g = S.shortlistStack(s.view, s.data);
    eq([g.key, g.name, names(g)], [S.SHORTLIST_KEY, "Shortlist", "d.cr3c.cr3a.cr3"]);
  });
  record("shortlistStack: the frames are the real frame objects, and a Flag sort puts picks first", () => {
    const s = mkState({ "e:/x/a.cr3": { shortlisted: true, flag: 1 }, "e:/x/c.cr3": { shortlisted: true }, "e:/x/d.cr3": { shortlisted: true, flag: -1 } }, "flag");
    const g = S.shortlistStack(s.view, s.data);
    is(g.frames[0] === s.data.open[0].frames[0], "a is the same object as the stack's frame");
    eq(names(g), "a.cr3c.cr3d.cr3");
  });
  record("shortlistStack: the same object while the photos on it are the same (a flag elsewhere does not make a new one)", () => {
    const s = mkState({ "e:/x/a.cr3": { shortlisted: true } });
    const g1 = S.shortlistStack(s.view, s.data);
    const d2 = Object.assign({}, s.data, { photos: Object.assign({}, s.data.photos, { "e:/x/b.cr3": { flag: 1 } }) });
    is(S.shortlistStack(s.view, d2) === g1, "unchanged");
    const d3 = Object.assign({}, s.data, { photos: Object.assign({}, s.data.photos, { "e:/x/b.cr3": { shortlisted: true } }) });
    is(S.shortlistStack(s.view, d3) !== g1 && names(S.shortlistStack(s.view, d3)) === "b.cr3a.cr3", "another photo on it is another stack");
  });
  record("stackByKey: a real stack by its key, the Shortlist's by its key, nothing for no key; data.stacks never holds the synthetic one", () => {
    const s = mkState({ "e:/x/a.cr3": { shortlisted: true } });
    is(S.stackByKey(s.view, s.data, "k1") === s.data.stacks.k1 && S.stackByKey(s.view, s.data, S.SHORTLIST_KEY).synthetic === true && S.stackByKey(s.view, s.data, null) === null);
    is(!(S.SHORTLIST_KEY in s.data.stacks));
  });
}

// ---- 2b. cost: a structural change with every photo selected stays under 1 ms (Tech Lead, 2026-10-11) ----------------------------------
record("reconcile with 1,797 selected photos after a merge takes under 1 ms", () => {
  const paths = Array.from({ length: 1797 }, (_, i) => `e:/x/p${i}.cr3`);
  const mk = (n, from, to) => paths.slice(from, to).map((p) => p) && { key: `s${n}`, photos: paths.slice(from, to), name: null, cover: null };
  const stacksA = {};
  for (let i = 0; i < 156; i++) stacksA[`s${i}`] = mk(i, Math.floor((i * 1797) / 156), Math.floor(((i + 1) * 1797) / 156));
  const before = state((s) => {
    s.data.stacks = stacksA;
    s.data.stackOf = S.stackOfFrom(stacksA);
    s.view.library.selection = { stacks: Object.keys(stacksA), photos: paths.slice(), anchor: "s0" };
    s.view.library.level = 2;
    s.view.library.stack = "s5";
    s.view.library.photo = stacksA.s5.photos[0];
  });
  // merge s5 into s6: s5 disappears
  const stacksB = Object.assign({}, stacksA);
  stacksB.s6 = { key: "s6", photos: stacksA.s5.photos.concat(stacksA.s6.photos), name: null, cover: null };
  delete stacksB.s5;
  const after = clone(before);
  after.data.stacks = stacksB;
  after.data.stackOf = S.stackOfFrom(stacksB);
  const times = [];
  let out;
  for (let i = 0; i < 7; i++) {
    const t0 = process.hrtime.bigint();
    out = S.reconcile(after.view, after.data, before.data);
    times.push(Number(process.hrtime.bigint() - t0) / 1e6);
  }
  const best = Math.min(...times);
  eq([out.library.stack, out.library.selection.stacks.length, out.library.selection.photos.length], ["s6", 155, 1797]);
  is(best < 1, `best of 7 was ${best.toFixed(3)} ms`);
});

// ---- 3. sequences through a real store (a stub scheduler: nothing waits) -------------------------------------------------
for (const q of sequences) {
  record(`sequence: ${q.name}`, () => {
    const store = S.createStore({ schedule: () => {}, now: () => 0 });
    for (const a of q.steps()) store.dispatch(a);
    q.expect(store.getState());
  });
}

// ---- 4. one draw per frame, however many dispatches ----------------------------------------------------------------------
record("twenty dispatches in one frame make one draw, with the state of the end of it", () => {
  let queued = null;
  const store = S.createStore({ schedule: (fn) => (queued = fn), now: () => 0 });
  const draws = [];
  store.render((next, prev) => draws.push([next.view.library.size, prev.view.library.size]));
  for (let i = 0; i < 20; i++) store.dispatch({ type: "library.size.set", size: i % 2 ? "s" : "l" });
  eq(draws, []);
  queued();
  eq(draws, [["s", "m"]]); // drawn once: the last size, against what was drawn before
  store.dispatch({ type: "library.size.set", size: "s" }); // the same value: nothing to draw
  is(queued !== null);
});
record("flush draws what is waiting at once and the scheduled frame then finds nothing to do", () => {
  let queued = null;
  const store = S.createStore({ schedule: (fn) => (queued = fn), now: () => 0 });
  const draws = [];
  store.render((next) => draws.push(next.view.library.size));
  store.dispatch({ type: "library.size.set", size: "l" });
  store.flush();
  eq(draws, ["l"]);
  queued();
  eq(draws, ["l"]);
  store.flush();
  eq(draws, ["l"]);
});
record("every dispatch is drawn at the next frame: there is no unseen change", () => {
  let queued = null;
  const store = S.createStore({ schedule: (fn) => (queued = fn), now: () => 0 });
  const draws = [];
  store.render((next) => draws.push(next.view.library.size));
  store.dispatch({ type: "library.size.set", size: "l" });
  eq(store.getState().view.library.size, "l");
  is(queued !== null, "a frame was scheduled");
  queued();
  eq(draws, ["l"]);
  eq(store.drawn().view.library.size, "l");
});
record("every dispatch runs reconcile (the view is moved to follow the data)", () => {
  const store = S.createStore({ schedule: () => {}, now: () => 0 });
  store.dispatch({ type: "library.stack.set", key: "gone" });
  store.dispatch({ type: "fact/stacks.loaded", collection: "c", stacks: [stack("a", ["e:/x/a1.cr3"])] });
  eq(store.getState().view.library.stack, null); // that stack is not in the list: reconcile closed it
  store.dispatch({ type: "library.stack.set", key: "a" });
  store.dispatch({ type: "fact/stacks.loaded", collection: "c", stacks: [stack("b", ["e:/x/b1.cr3"])] });
  eq(store.getState().view.library.stack, null); // a stack that left the data is closed by the dispatch that removed it
});
record("a dispatch of an unknown type throws", () => {
  const store = S.createStore({ schedule: () => {}, now: () => 0 });
  let threw = false;
  try {
    store.dispatch({ type: "no.such.type" });
  } catch (_) {
    threw = true;
  }
  is(threw);
});
record("the dev action log gets the type, the time and the frame of every dispatch", () => {
  const rows = [];
  let t = 0;
  const store = S.createStore({ schedule: () => {}, now: () => (t += 0.5), onLog: (r) => rows.push(r) });
  store.dispatch({ type: "library.size.set", size: "l" });
  eq(rows, [{ type: "library.size.set", ms: 0.5, frame: 0 }]);
});

// ---- 5. the checks catch what they are for (three bad transformations, on purpose) ----------------------------------------
{
  const bad = {
    mutates: (v, d) => {
      v.library.size = "x"; // writes into its frozen input
      return { view: v, data: d };
    },
    copiesTooMuch: (v, d) => ({ view: Object.assign({}, v, { library: Object.assign({}, v.library) }), data: Object.assign({}, d, { photos: Object.assign({}, d.photos) }) }),
    noCase: () => ({}),
  };
  const mk = (type, touches) => ({ type, before: state(), args: {}, touches });
  const caught = (c) => {
    try {
      checkCase(c, bad);
    } catch (_) {
      return true;
    }
    return false;
  };
  record("the checks catch a transformation that mutates its input", () => is(caught(mk("mutates", ["view.library"])), "not caught"));
  record("the checks catch an unlisted slice that was copied (identity break)", () => is(caught(mk("copiesTooMuch", ["view.library"])), "not caught"));
  record("the checks catch a result that is not { view, data }", () => is(caught(mk("noCase", [])), "not caught"));
}

// ---- "where was I": what is saved and how it is put back (ui/state/restore.js) -------------------------------------------------------------
{
  const R = S.restore;
  const stacks = {
    s1: { key: "s1", frames: [{ filename: "a.cr3", path: "E:/c/a.cr3" }, { filename: "b.cr3", path: "E:/c/b.cr3" }, { filename: "c.cr3", path: "E:/c/c.cr3" }] },
    s2: { key: "s2", photos: ["E:/c/d.cr3"] },
  };
  const stackOf = {};
  for (const g of Object.values(stacks)) for (const f of g.frames || (g.photos || []).map((p) => ({ path: p }))) stackOf[S.keyOf(f.path)] = g.key;
  const data = { stacks, stackOf };
  const view = (patch) => {
    const v = clone(state().view);
    Object.assign(v.library, patch);
    return v;
  };
  record("restore: the Shortlist view's synthetic stack is not saved: a restore lands on the grid (#839)", () => eq(R.identity(view({ stack: S.SHORTLIST_KEY, view: "shortlist", level: 3, photo: "E:/c/b.cr3" }), "E:/c"), { v: 1, path: "E:/c" }));
  record("restore: the root saves nothing but the version", () => eq(R.identity(view({}), null), { v: 1 }));
  record("restore: a collection at the grid saves its path only", () => eq(R.identity(view({ collection: "u" }), "E:/c"), { v: 1, path: "E:/c" }));
  record("restore: an open stack saves the stack, level and photo", () => eq(R.identity(view({ stack: "s1", level: 3, photo: "E:/c/b.cr3" }), "E:/c"), { v: 1, path: "E:/c", stack: "s1", level: 3, photo: "E:/c/b.cr3" }));
  record("restore: Winnow's page and pass are saved only while it is on", () => {
    const on = R.identity(view({ stack: "s1", level: 2, photo: "E:/c/a.cr3", winnow: { on: true, page: 2, pass: 2, id: null, title: "", details: false } }), "E:/c");
    eq(on.winnow, { page: 2, pass: 2 });
    is(!("winnow" in R.identity(view({ stack: "s1", level: 2, winnow: { on: false, page: 2, pass: 2 } }), "E:/c")));
  });
  record("restore: selection, scroll and frames are never in the blob", () => {
    const b = R.identity(view({ stack: "s1", level: 2, photo: "E:/c/a.cr3", selection: { stacks: ["s1"], photos: ["E:/c/a.cr3"], anchor: "x", stackAnchor: "y" }, scroll: 99 }), "E:/c");
    is(JSON.stringify(Object.keys(b).sort()) === JSON.stringify(["level", "path", "photo", "stack", "v"]), "extra keys: " + Object.keys(b));
  });
  record("restore: parse takes a string, an object, an old {path} blob and garbage", () => {
    eq(R.parse('{"path":"E:/c"}'), { path: "E:/c" });
    eq(R.parse({ path: "E:/c", stack: "s1", level: 3, photo: "p" }), { path: "E:/c", stack: "s1", level: 3, photo: "p" });
    eq(R.parse("not json"), {});
    eq(R.parse(null), {});
    eq(R.parse("[1,2]"), {});
    eq(R.parse('{"path":5,"stack":{},"level":9,"winnow":{"page":-3,"pass":7}}'), { winnow: { page: 0, pass: 1 } });
  });
  record("restore: a stack, level 2 and a photo that are all there come back as saved", () =>
    eq(R.plan({ path: "E:/c", stack: "s1", level: 2, photo: "E:/c/b.cr3" }, data), { stack: "s1", level: 2, photo: "E:/c/b.cr3", winnow: null }));
  record("restore: level 3 with its photo comes back at level 3", () =>
    eq(R.plan({ path: "E:/c", stack: "s1", level: 3, photo: "E:/c/c.cr3" }, data), { stack: "s1", level: 3, photo: "E:/c/c.cr3", winnow: null }));
  record("restore: a stack that is gone, with its photo gone too, is the grid", () => eq(R.plan({ path: "E:/c", stack: "gone", level: 3, photo: "E:/c/zz.cr3" }, data), { stack: null, level: 1, photo: null, winnow: null }));
  record("restore: a photo that is gone is the stack's first; level 3 falls back to 2", () => {
    eq(R.plan({ path: "E:/c", stack: "s1", level: 2, photo: "E:/c/zz.cr3" }, data), { stack: "s1", level: 2, photo: "E:/c/a.cr3", winnow: null });
    eq(R.plan({ path: "E:/c", stack: "s1", level: 3, photo: "E:/c/zz.cr3" }, data), { stack: "s1", level: 2, photo: "E:/c/a.cr3", winnow: null });
  });
  record("restore: a stack with no photo saved opens at level 2 on its first", () => eq(R.plan({ path: "E:/c", stack: "s1" }, data), { stack: "s1", level: 2, photo: "E:/c/a.cr3", winnow: null }));
  record("restore: Winnow comes back only at level 2", () => {
    eq(R.plan({ path: "E:/c", stack: "s1", level: 2, photo: "E:/c/a.cr3", winnow: { page: 1, pass: 2 } }, data).winnow, { page: 1, pass: 2 });
    eq(R.plan({ path: "E:/c", stack: "s1", level: 3, photo: "E:/c/a.cr3", winnow: { page: 1, pass: 2 } }, data).winnow, null);
  });
  record("restore: a stack held as a list of paths works too", () => eq(R.plan({ path: "E:/c", stack: "s2", level: 2, photo: "E:/c/d.cr3" }, data), { stack: "s2", level: 2, photo: "E:/c/d.cr3", winnow: null }));
  record("restore: the photo is found whatever the case and slashes of its path", () =>
    eq(R.plan({ path: "E:/c", stack: "s1", level: 3, photo: "e:\\C\\B.CR3" }, data).photo, "E:/c/b.cr3"));
  record("restore: garbage and an empty stack table plan to the grid", () => {
    eq(R.plan("garbage", data), { stack: null, level: 1, photo: null, winnow: null });
    eq(R.plan({ path: "E:/c", stack: "s1" }, { stacks: {}, stackOf: {} }), { stack: null, level: 1, photo: null, winnow: null });
    eq(R.plan({ path: "E:/c", stack: "s1" }, null), { stack: null, level: 1, photo: null, winnow: null });
  });
  record("restore: the saved key no longer exists but the photo is in another stack: that stack opens, with the cursor on the photo", () => {
    // a rescan re-keyed the stack (s1 became s9) or a merge moved the photo; the photo's path is what survives
    const moved = { stacks: { s9: { key: "s9", frames: stacks.s1.frames.slice() }, s2: stacks.s2 }, stackOf: Object.assign({}, stackOf) };
    for (const f of moved.stacks.s9.frames) moved.stackOf[S.keyOf(f.path)] = "s9";
    eq(R.plan({ path: "E:/c", stack: "s1", level: 3, photo: "E:/c/c.cr3" }, moved), { stack: "s9", level: 3, photo: "E:/c/c.cr3", winnow: null });
    eq(R.plan({ path: "E:/c", stack: "s1", level: 2, photo: "E:/c/b.cr3" }, moved), { stack: "s9", level: 2, photo: "E:/c/b.cr3", winnow: null });
  });
  record("restore: the photo wins over the key when they disagree (the key now names another stack)", () => {
    eq(R.plan({ path: "E:/c", stack: "s2", level: 2, photo: "E:/c/b.cr3" }, data), { stack: "s1", level: 2, photo: "E:/c/b.cr3", winnow: null });
  });
  record("restore: with no photo saved the key is used; with the photo gone the key is the fallback; both gone is the grid", () => {
    eq(R.plan({ path: "E:/c", stack: "s2" }, data), { stack: "s2", level: 2, photo: "E:/c/d.cr3", winnow: null });
    eq(R.plan({ path: "E:/c", stack: "s1", level: 3, photo: "E:/c/zz.cr3" }, data), { stack: "s1", level: 2, photo: "E:/c/a.cr3", winnow: null });
    eq(R.plan({ path: "E:/c", stack: "gone", level: 3, photo: "E:/c/zz.cr3" }, data), { stack: null, level: 1, photo: null, winnow: null });
  });
}

// ---- 5. the Library's history (#877) --------------------------------------------------------------------------------------------------
{
  const H = S.history;
  const L = (screen, path, stack, extra) => Object.assign({ screen, path, stack, level: stack ? 2 : 1 }, extra);
  const grid = L("library", "E:/c", null), stk = L("library", "E:/c", "s1"), prev = L("library", "E:/c", "s1", { level: 3, photo: "E:/c/a.cr3" }), list = L("library", null, null);
  const walk = (...locs) => locs.reduce((h, l) => H.push(h, l), H.empty());
  record("history: push adds after the cursor and moves it to the end", () => {
    const h = walk(list, grid, stk);
    eq([h.list.length, h.at], [3, 2]);
    eq(H.current(h), stk);
  });
  record("history: the same location is not pushed twice (case of the path does not matter); a newer scroll replaces the old", () => {
    const h = walk(grid, stk);
    is(H.push(h, Object.assign({}, stk, { path: "e:/C" })) === h, "same history object");
    const h2 = H.push(h, Object.assign({}, stk, { scroll: { grid: 0, column: 40, frames: 0 } }));
    eq([h2.list.length, H.current(h2).scroll.column], [2, 40]);
  });
  record("history: JW's case: the stack, then the grid, then Back reopens the stack", () => {
    const h = walk(list, stk, grid);
    const r = H.back(h);
    eq(r.loc, stk);
    eq(r.history.at, 1);
  });
  record("history: Back twice and Forward once", () => {
    let h = walk(list, grid, stk, prev);
    h = H.back(h).history;
    h = H.back(h).history;
    eq(H.current(h), grid);
    const f = H.forward(h);
    eq(f.loc, stk);
  });
  record("history: a navigation after Back drops what was forward", () => {
    let h = walk(list, grid, stk);
    h = H.back(h).history;
    h = H.push(h, L("library", "E:/other", null));
    eq(h.list.map((l) => l.path), [null, "E:/c", "E:/other"]);
    is(H.forward(h) === null, "nothing ahead");
  });
  record("history: no earlier entry: Back is null, so the caller goes one level out; no later entry: Forward is null", () => {
    const h = walk(grid);
    is(H.back(h) === null && H.forward(h) === null);
    is(H.back(H.empty()) === null);
  });
  record("history: a location that is gone is skipped, in both directions", () => {
    const h = walk(list, stk, grid, prev);
    const alive = (l) => l.stack !== "s1";
    const b = H.back(h, alive);
    eq(b.loc, grid);
    const b2 = H.back(b.history, alive);
    eq(b2.loc, list);
    const f = H.forward(b2.history, alive);
    eq(f.loc, grid);
    is(H.forward(f.history, alive) === null, "the last entry is dead too");
  });
  record("history: stepping to another photo in preview-view or Develop is the same place: the entry takes the newer photo", () => {
    let h = walk(grid, prev);
    h = H.push(h, Object.assign({}, prev, { photo: "E:/c/b.cr3" }));
    eq([h.list.length, H.current(h).photo], [2, "E:/c/b.cr3"]);
    const d = L("develop", "E:/c", "s1", { develop: "E:/c/a.cr3" });
    h = H.push(H.push(h, d), Object.assign({}, d, { develop: "E:/c/z.cr3" }));
    eq([h.list.length, H.current(h).develop], [3, "E:/c/z.cr3"]);
  });
  record("history: settle replaces the cursor's entry with what was really shown", () => {
    let h = walk(list, stk, grid);
    h = H.back(h).history;
    h = H.settle(h, grid); // the stack was gone: the grid is what showed
    eq([h.list.length, h.at, H.current(h)], [3, 1, grid]);
  });
  record("history: leaving takes the scroll onto the cursor's entry only", () => {
    let h = walk(list, grid);
    h = H.leave(h, { grid: 300, column: 0, frames: 0 });
    eq([h.list[0].scroll, h.list[1].scroll.grid], [undefined, 300]);
    is(H.leave(h, { grid: 300, column: 0, frames: 0 }) === h);
  });
  record("history: it keeps at most MAX entries, the newest", () => {
    let h = H.empty();
    for (let i = 0; i < H.MAX + 20; i++) h = H.push(h, L("library", "E:/c" + i, null));
    eq([h.list.length, h.at, h.list[0].path], [H.MAX, H.MAX - 1, "E:/c20"]);
  });
}

if (failures.length) {
  console.error(`${failures.length} failed, ${passed} passed:\n  ` + failures.join("\n  "));
  process.exit(1);
}
console.log(`state-test: ${passed} passed, ${S.types().length} transformations, each with a case`);
