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
record("a silent dispatch changes the state and draws nothing", () => {
  let queued = null;
  const store = S.createStore({ schedule: (fn) => (queued = fn), now: () => 0 });
  const draws = [];
  store.render((next) => draws.push(next.view.library.size));
  store.dispatch({ type: "library.size.set", size: "l" }, { silent: true });
  eq(store.getState().view.library.size, "l");
  is(queued === null, "nothing was scheduled");
  eq(store.drawn().view.library.size, "l");
  eq(draws, []);
});
record("a silent dispatch does not run reconcile (the view is not moved to follow the data)", () => {
  const store = S.createStore({ schedule: () => {}, now: () => 0 });
  store.dispatch({ type: "library.stack.set", key: "gone" }, { silent: true });
  store.dispatch({ type: "fact/stacks.loaded", collection: "c", stacks: [stack("a", ["e:/x/a1.cr3"])] }, { silent: true });
  eq(store.getState().view.library.stack, "gone"); // reconcile would have closed it: that stack is not in the list
  store.dispatch({ type: "fact/stacks.loaded", collection: "c", stacks: [stack("a", ["e:/x/a1.cr3"]), stack("b", ["e:/x/b1.cr3"])] });
  eq(store.getState().view.library.stack, null); // a normal dispatch does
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

if (failures.length) {
  console.error(`${failures.length} failed, ${passed} passed:\n  ` + failures.join("\n  "));
  process.exit(1);
}
console.log(`state-test: ${passed} passed, ${S.types().length} transformations, each with a case`);
