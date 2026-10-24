"use strict";
// The cases for every transformation in ui/state/transforms.js, and for reconcile and sequences (run.js runs them).
//
// A transformation case says: from this state, with these args, the result is this. `touches` lists the top-level slices
// the transformation may replace (e.g. "view.library", "data.photos"); every other slice must come back as the very same object.
// Every case runs on deep-frozen input, so a transformation that mutates its input throws.
//
// A registered type with no case here fails the run (run.js), so adding a transformation means adding its case.

const S = require("../../ui/state/transforms.js");
require("../../ui/state/reconcile.js");
require("../../ui/state/state.js");
// reconcile orders the stacks and photos as the screen does (ui/sort.js, a classic script): load its functions as globals
require("vm").runInThisContext(require("fs").readFileSync(require("path").join(__dirname, "../../ui/sort.js"), "utf8"));

// ---- builders ------------------------------------------------------------------------------------------------------
const clone = (x) => JSON.parse(JSON.stringify(x));
/// A state from the initial one with some changes: build(({ view, data }) => { view.library.level = 2; ... }).
const state = (build) => {
  const s = clone(S.initial());
  if (build) build(s);
  return s;
};
const stack = (key, photos, extra) => Object.assign({ key, photos, name: null, cover: null }, extra);
/// Two collections' worth of stacks: a (a1 a2 a3), b (b1 b2), c (c1).
const withStacks = (s) => {
  s.data.stacks = { a: stack("a", ["e:/x/a1.cr3", "e:/x/a2.cr3", "e:/x/a3.cr3"]), b: stack("b", ["e:/x/b1.cr3", "e:/x/b2.cr3"]), c: stack("c", ["e:/x/c1.cr3"]) };
  s.data.stackOf = S.stackOfFrom(s.data.stacks);
  s.data.open = Object.values(s.data.stacks);
  s.view.library.collection = "u1";
  s.data.order = { u1: ["a", "b", "c"] };
};

// frozen-safe fixtures shared by the loading cases (cloned by the runner, so the identity checks compare against what the case holds)
const STACKS_A = [stack("a", ["e:/x/a1.cr3"]), stack("b", ["e:/x/b1.cr3"])];
const GROUPING = { key: "g", frames: [{ filename: "g1.cr3", path: "E:/x/G1.cr3" }, { filename: "g2.cr3", path: "e:/x/g2.cr3" }], name: null };

const eq = (a, b, msg) => {
  const x = JSON.stringify(a);
  const y = JSON.stringify(b);
  if (x !== y) throw new Error(`${msg || "not equal"}: got ${x}, wanted ${y}`);
};
const is = (cond, msg) => {
  if (!cond) throw new Error(msg || "check failed");
};

// ---- one case (or more) per transformation ----------------------------------------------------------------------------
const cases = [
  { type: "screen.set", name: "shows another screen", before: state(), args: { screen: "develop" }, touches: ["view.screen"], expect: (o) => { eq(o.view.screen, "develop"); } },
  { type: "screen.set", name: "the screen that is showing changes nothing; an unknown one is refused", before: state(), args: { screen: "home" }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "screen.set", name: "an unknown screen is refused", before: state(), args: { screen: "nowhere" }, touches: [], throws: /not a screen/ },
  { type: "library.stack.open", name: "opens the stack at level 2 with the cursor on its first photo", before: state(withStacks), args: { key: "b" },
    touches: ["view.library"], expect: (o) => { eq([o.view.library.stack, o.view.library.level, o.view.library.photo], ["b", 2, "e:/x/b1.cr3"]); } },
  { type: "library.stack.open", name: "at level 3 it stays 3 (preview-view follows the stack) and lands on the named photo", before: state((s) => { withStacks(s); s.view.library.level = 3; s.view.library.stack = "a"; }),
    args: { key: "b", photo: "e:/x/b2.cr3" }, touches: ["view.library"], expect: (o) => { eq([o.view.library.stack, o.view.library.level, o.view.library.photo], ["b", 3, "e:/x/b2.cr3"]); } },
  { type: "library.stack.set", name: "sets the open stack's key and leaves the cursor alone", before: state((s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = "e:/x/a1.cr3"; }),
    args: { key: "b" }, touches: ["view.library"], expect: (o) => { eq([o.view.library.stack, o.view.library.level, o.view.library.photo], ["b", 2, "e:/x/a1.cr3"]); } },
  { type: "library.stack.set", name: "opening from the grid makes level 2; a level 3 stays 3 when the stack changes", before: state((s) => { withStacks(s); s.view.library.level = 3; s.view.library.stack = "a"; }),
    args: { key: "b" }, touches: ["view.library"], expect: (o) => { eq([o.view.library.stack, o.view.library.level], ["b", 3]); } },
  { type: "library.stack.set", name: "closing (null) is level 1 whatever the level was", before: state((s) => { withStacks(s); s.view.library.level = 3; s.view.library.stack = "a"; }),
    args: { key: null }, touches: ["view.library"], expect: (o) => { eq([o.view.library.stack, o.view.library.level], [null, 1]); } },
  { type: "library.stack.set", name: "null closes it (the old openGrouping = null); the key it already has changes nothing", before: state((s) => { s.view.library.stack = "a"; s.view.library.level = 2; }),
    args: { key: "a" }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "library.stack.close", name: "closing goes back to level 1 and keeps the cursor", before: state((s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = "e:/x/a2.cr3"; }),
    args: {}, touches: ["view.library"], expect: (o) => { eq([o.view.library.stack, o.view.library.level, o.view.library.photo], [null, 1, "e:/x/a2.cr3"]); } },
  { type: "library.stack.close", name: "closing with nothing open changes nothing", before: state(withStacks), args: {}, touches: [], expect: (o, b) => { is(o.view === b.view, "the view object itself comes back"); } },
  { type: "library.level.set", name: "level 1 drops the open stack", before: state((s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; }), args: { level: 1 },
    touches: ["view.library"], expect: (o) => { eq([o.view.library.level, o.view.library.stack], [1, null]); } },
  { type: "library.level.set", name: "level 3 keeps the open stack", before: state((s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; }), args: { level: 3 },
    touches: ["view.library"], expect: (o) => { eq([o.view.library.level, o.view.library.stack], [3, "a"]); } },
  { type: "library.level.set", name: "a level that is not 1, 2 or 3 is refused", before: state(), args: { level: 4 }, touches: [], throws: /level 4/ },
  { type: "library.collection.open", name: "another collection starts at the grid with nothing selected", before: state((s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.selection.stacks = ["a"]; }),
    args: { uuid: "u2" }, touches: ["view.library"], expect: (o) => { eq([o.view.library.collection, o.view.library.level, o.view.library.stack, o.view.library.selection.stacks], ["u2", 1, null, []]); } },
  { type: "library.collection.open", name: "the same collection changes nothing", before: state(withStacks), args: { uuid: "u1" }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "library.photo.move", name: "moves the cursor", before: state(withStacks), args: { path: "e:/x/b2.cr3" }, touches: ["view.library"], expect: (o) => { eq(o.view.library.photo, "e:/x/b2.cr3"); } },
  { type: "library.select", name: "selects stacks and sets the anchor, leaving photos alone", before: state((s) => { withStacks(s); s.view.library.selection.photos = ["e:/x/a1.cr3"]; }),
    args: { stacks: ["a", "b"], anchor: "a" }, touches: ["view.library"],
    expect: (o, b) => { eq([o.view.library.selection.stacks, o.view.library.selection.anchor], [["a", "b"], "a"]); is(o.view.library.selection.photos === b.view.library.selection.photos, "photos keep their identity"); } },
  { type: "library.select", name: "the stacks' anchor is its own and leaves the photos' anchor alone", before: state((s) => { s.view.library.selection.anchor = "e:/x/a1.cr3"; }),
    args: { stackAnchor: "k3" }, touches: ["view.library"], expect: (o) => { eq([o.view.library.selection.stackAnchor, o.view.library.selection.anchor], ["k3", "e:/x/a1.cr3"]); } },
  { type: "library.select", name: "selecting what is already selected changes nothing", before: state((s) => { withStacks(s); s.view.library.selection.stacks = ["a"]; }), args: { stacks: ["a"] }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "library.size.set", name: "sets the size", before: state(), args: { size: "l" }, touches: ["view.library"], expect: (o) => { eq(o.view.library.size, "l"); } },
  { type: "library.flagFilter.set", name: "the filter may be empty: no flag chosen, nothing shown", before: state(), args: { filter: "" }, touches: ["view.library"], expect: (o) => { is(o.view.library.flagFilter === ""); } },
  { type: "library.flagFilter.set", name: "sets the filter", before: state(), args: { filter: "p" }, touches: ["view.library"], expect: (o) => { eq(o.view.library.flagFilter, "p"); } },
  { type: "library.sort.set", name: "sets one sort and keeps the other", before: state(), args: { which: "stack", key: "name" }, touches: ["view.library"], expect: (o) => { eq(o.view.library.sort, { collection: "time", stack: "name" }); } },
  { type: "winnow.state.set", name: "a fresh state for a stack fills in what is missing", before: state(), args: { state: { on: true, id: "u1", title: "T" } }, touches: ["view.library"],
    expect: (o) => { eq(o.view.library.winnow, { on: true, page: 0, pass: 1, id: "u1", title: "T", details: false }); } },
  { type: "winnow.state.patch", name: "changes some keys and keeps the others", before: state((s) => { s.view.library.winnow = { on: true, page: 3, pass: 1, id: "u1", title: "T", details: false }; }),
    args: { patch: { page: 4, details: true } }, touches: ["view.library"], expect: (o) => { eq(o.view.library.winnow, { on: true, page: 4, pass: 1, id: "u1", title: "T", details: true }); } },
  { type: "winnow.state.patch", name: "a patch that changes nothing returns the state as it was", before: state(), args: { patch: { page: 0 } }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "full.open", name: "opens at a photo, zoom level 0, centred", before: state(), args: { stack: "k1", paths: ["a", "b", "c", "d"], index: 3 }, touches: ["view.library"], expect: (o) => { eq(o.view.library.full, { stack: "k1", paths: ["a", "b", "c", "d"], index: 3, level: 0, cx: 0.5, cy: 0.5, fromPreview: false }); } },
  { type: "full.open", name: "remembers that it came from preview-view", before: state(), args: { stack: "k1", paths: ["a"], index: 0, fromPreview: true }, touches: ["view.library"], expect: (o) => { eq(o.view.library.full.fromPreview, true); } },
  { type: "full.patch", name: "moves the centre and keeps the rest", before: state((s) => { s.view.library.full = { stack: "k1", paths: ["a", "b", "c", "d"], index: 3, level: 1, cx: 0.5, cy: 0.5, fromPreview: false }; }),
    args: { patch: { cx: 0.2, cy: 0.9 } }, touches: ["view.library"], expect: (o) => { eq(o.view.library.full, { stack: "k1", paths: ["a", "b", "c", "d"], index: 3, level: 1, cx: 0.2, cy: 0.9, fromPreview: false }); } },
  { type: "full.patch", name: "with full-view closed a patch changes nothing", before: state(), args: { patch: { cx: 0.2 } }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "full.close", name: "closes it; closed already changes nothing", before: state((s) => { s.view.library.full = { stack: "k1", paths: ["a"], index: 0, level: 0, cx: 0.5, cy: 0.5, fromPreview: false }; }),
    args: {}, touches: ["view.library"], expect: (o) => { eq(o.view.library.full, null); const again = S.transforms["full.close"](o.view, state().data, {}); is(again.view === o.view, "closing a closed one is the same view"); } },
  { type: "library.menu.set", name: "opens a menu by id and closes it with null", before: state(), args: { id: "filter" }, touches: ["view.library"], expect: (o) => { eq(o.view.library.menu, "filter"); } },
  { type: "library.menu.set", name: "null closes; closed already changes nothing", before: state(), args: { id: null }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "library.brackets.set", name: "replaces the opened brackets; the same list changes nothing", before: state((s) => { s.view.library.expandedBrackets = ["b1"]; }),
    args: { ids: ["b1"] }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "library.brackets.set", name: "opens another", before: state((s) => { s.view.library.expandedBrackets = ["b1"]; }),
    args: { ids: ["b1", "b2"] }, touches: ["view.library"], expect: (o) => { eq(o.view.library.expandedBrackets, ["b1", "b2"]); } },
  { type: "library.numbers.set", name: "turns the numbers on", before: state(), args: { on: true }, touches: ["view.library"], expect: (o) => { eq(o.view.library.numbers, true); } },
  { type: "library.numbers.set", name: "on when already on changes nothing", before: state((s) => { s.view.library.numbers = true; }), args: { on: true }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "library.justified.set", name: "turns the justified rows on", before: state(), args: { on: true }, touches: ["view.library"], expect: (o) => { eq(o.view.library.justified, true); } },
  { type: "palette.open", name: "opens with an empty line", before: state(), args: {}, touches: ["view.palette"], expect: (o) => { eq([o.view.palette.open, o.view.palette.query], [true, ""]); } },
  { type: "palette.close", name: "closes", before: state((s) => { s.view.palette.open = true; }), args: {}, touches: ["view.palette"], expect: (o) => { eq(o.view.palette.open, false); } },
  { type: "palette.query.set", name: "typing sets the line and leaves the highlight where it is", before: state((s) => { s.view.palette.sel = 3; }), args: { query: "wi" }, touches: ["view.palette"], expect: (o) => { eq([o.view.palette.query, o.view.palette.sel], ["wi", 3]); } },
  { type: "palette.sel.set", name: "moves the highlight", before: state(), args: { sel: 4 }, touches: ["view.palette"], expect: (o) => { eq(o.view.palette.sel, 4); } },
  { type: "palette.expanded.set", name: "replaces the opened groups; the same list changes nothing", before: state((s) => { s.view.palette.expanded = ["commands"]; }),
    args: { ids: ["commands"] }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "palette.expanded.set", name: "closing them all is an empty list", before: state((s) => { s.view.palette.expanded = ["commands", "photos"]; }),
    args: { ids: [] }, touches: ["view.palette"], expect: (o) => { eq(o.view.palette.expanded, []); } },
  { type: "palette.expand", name: "expands a group once", before: state(), args: { id: "commands" }, touches: ["view.palette"], expect: (o) => { eq(o.view.palette.expanded, ["commands"]); } },
  { type: "palette.expand", name: "expanding an expanded group changes nothing", before: state((s) => { s.view.palette.expanded = ["commands"]; }), args: { id: "commands" }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "fact/stacks.loaded", name: "loads the open collection's stacks, their order and the photo index, keeping the very array", before: state(),
    args: { collection: "E:/Shoot", stacks: STACKS_A }, touches: ["data.open", "data.stacks", "data.order", "data.stackOf"],
    expect: (o) => { is(o.data.open === STACKS_A, "the array itself"); eq(Object.keys(o.data.stacks), ["a", "b"]); eq(o.data.order, { "e:/shoot": ["a", "b"] }); eq(o.data.stackOf, { "e:/x/a1.cr3": "a", "e:/x/b1.cr3": "b" }); } },
  { type: "fact/stacks.loaded", name: "a grouping (frames, not photos) is indexed by its frames' paths and kept as the very object", before: state(),
    args: { collection: "E:/Shoot", stacks: [GROUPING] }, touches: ["data.open", "data.stacks", "data.order", "data.stackOf"],
    expect: (o) => { is(o.data.stacks.g === GROUPING, "the same object"); eq(o.data.stackOf, { "e:/x/g1.cr3": "g", "e:/x/g2.cr3": "g" }); } },
  { type: "fact/stacks.loaded", name: "loading again replaces what was held (the store mirrors the open collection)", before: state((s) => { withStacks(s); }),
    args: { collection: "E:/Other", stacks: [stack("z", ["e:/y/z1.cr3"])] }, touches: ["data.open", "data.stacks", "data.order", "data.stackOf"],
    expect: (o) => { eq(Object.keys(o.data.stacks), ["z"]); eq(o.data.order, { "e:/other": ["z"] }); eq(o.data.stackOf, { "e:/y/z1.cr3": "z" }); } },
  { type: "fact/stacks.cached", name: "remembers a collection's last stacks under its key and leaves the open ones alone", before: state(withStacks),
    args: { collection: "E:\\Shoot", stacks: STACKS_A }, touches: ["data.cache"], expect: (o) => { is(o.data.cache["e:/shoot"] === STACKS_A); } },
  { type: "fact/stacks.dropped", name: "forgets a collection's cached stacks", before: state((s) => { s.data.cache["e:/shoot"] = [1]; s.data.cache["e:/other"] = [2]; }),
    args: { collection: "E:/Shoot" }, touches: ["data.cache"], expect: (o) => { eq(o.data.cache, { "e:/other": [2] }); } },
  { type: "fact/stacks.dropped", name: "dropping what is not cached changes nothing", before: state(), args: { collection: "E:/Nope" }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/photo.flag.changed", name: "sets a flag", before: state(), args: { changes: [{ path: "E:/x/A1.cr3", after: 1 }] }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"].flag, 1); } },
  { type: "fact/photo.flag.changed", name: "a change to the flag the mirror already holds is not a change", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { flag: 1 }; }),
    args: { changes: [{ path: "e:/x/a1.cr3", after: 1 }] }, touches: [], expect: (o, b) => { is(o.data === b.data, "the data object itself comes back"); } },
  { type: "fact/flags.loaded", name: "replaces every flag with the loaded ones and keeps other fields", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { flag: 1, label: "red" }; s.data.photos["e:/x/a2.cr3"] = { flag: -1 }; }),
    args: { flags: { "E:/x/A3.cr3": 1 } }, touches: ["data.photos"],
    expect: (o) => { eq(o.data.photos, { "e:/x/a1.cr3": { label: "red" }, "e:/x/a3.cr3": { flag: 1 } }); } },
  { type: "fact/dims.loaded", name: "replaces every held dimension and keeps the flags", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { flag: 1, dims: [1, 1] }; s.data.photos["e:/x/a2.cr3"] = { dims: [2, 2] }; }),
    args: { dims: { "E:/x/A3.cr3": [6000, 4000] } }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos, { "e:/x/a1.cr3": { flag: 1 }, "e:/x/a3.cr3": { dims: [6000, 4000] } }); } },
  { type: "fact/dims.set", name: "sets one photo's dimensions", before: state(), args: { path: "e:/x/a1.cr3", value: [3, 2] }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"].dims, [3, 2]); } },
  { type: "fact/dims.set", name: "clearing the only field removes the entry; clearing nothing changes nothing", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { dims: [3, 2] }; }),
    args: { path: "e:/x/a1.cr3", value: null }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos, {}); } },
  { type: "fact/dims.set", name: "setting the dimensions a photo already has (the same array) changes nothing", before: state(), args: { path: "e:/x/zz.cr3", value: null }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/labels.loaded", name: "replaces the held labels, or with replace: false adds to them; keeps the flags", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { flag: 1, label: "red" }; }),
    args: { labels: { "E:/x/A2.cr3": "blue" } }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos, { "e:/x/a1.cr3": { flag: 1 }, "e:/x/a2.cr3": { label: "blue" } }); } },
  { type: "fact/labels.loaded", name: "replace: false adds a folder's labels to what is held", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { label: "red" }; }),
    args: { labels: { "e:/y/b1.cr3": "green" }, replace: false }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos, { "e:/x/a1.cr3": { label: "red" }, "e:/y/b1.cr3": { label: "green" } }); } },
  { type: "fact/labels.set", name: "sets and clears one photo's label", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { label: "red", flag: -1 }; }),
    args: { path: "e:/x/a1.cr3", value: "blue" }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"], { label: "blue", flag: -1 }); } },
  { type: "fact/labels.set", name: "the label a photo already has changes nothing", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { label: "red" }; }),
    args: { path: "e:/x/a1.cr3", value: "red" }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/brackets.loaded", name: "replaces the held bracket roles and keeps the flags", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { flag: 1, bracket: { id: "o" } }; }), args: { brackets: { "e:/x/b1.cr3": { id: "n", role: "base" } }, replace: true }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"], { flag: 1 }); eq(o.data.photos["e:/x/b1.cr3"].bracket, { id: "n", role: "base" }); } },
  { type: "fact/brackets.set", name: "sets one photo's bracket role", before: state(), args: { path: "e:/x/a1.cr3", value: { id: "n", role: "wing" } }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"].bracket, { id: "n", role: "wing" }); } },
  { type: "fact/undecodables.loaded", name: "replaces the files that cannot be decoded", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { undecodable: "old" }; }), args: { undecodable: { "e:/x/b1.cr3": "panicked" }, replace: true }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"], undefined); eq(o.data.photos["e:/x/b1.cr3"].undecodable, "panicked"); } },
  { type: "fact/undecodables.set", name: "clears one (a restored file)", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { undecodable: "x" }; }), args: { path: "e:/x/a1.cr3", value: null }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"], undefined); } },
  { type: "fact/verifyfails.loaded", name: "replaces the copies that failed the verify", before: state(), args: { verifyFailed: { "e:/x/a1.cr3": "size" }, replace: true }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"].verifyFailed, "size"); } },
  { type: "fact/verifyfails.set", name: "the same reason changes nothing", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { verifyFailed: "size" }; }), args: { path: "e:/x/a1.cr3", value: "size" }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/scores.loaded", name: "replaces the held hand scores", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { score: 2.5 }; }),
    args: { scores: { "e:/x/a2.cr3": 3.1 } }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos, { "e:/x/a2.cr3": { score: 3.1 } }); } },
  { type: "fact/scores.set", name: "sets a score, 0 included, and null clears it", before: state(), args: { path: "e:/x/a1.cr3", value: 0 }, touches: ["data.photos"],
    expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"].score, 0); } },
  { type: "fact/scores.set", name: "clearing a photo with no score changes nothing", before: state(), args: { path: "e:/x/a1.cr3", value: null }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/analysis.overlay.loaded", name: "holds the shown report's boxes", before: state(), args: { overlay: { persons: [] } }, touches: ["data.analysis"], expect: (o) => { eq(o.data.analysis.overlay, { persons: [] }); } },
  { type: "fact/profiles.loaded", name: "holds a camera model's profile names", before: state(), args: { model: "EOS R5", names: ["Adobe Standard", "Camera Standard"] }, touches: ["data.profiles"], expect: (o) => { eq(o.data.profiles["EOS R5"], ["Adobe Standard", "Camera Standard"]); } },
  { type: "fact/profiles.loaded", name: "the same names change nothing", before: state((s) => { s.data.profiles = { m: ["a"] }; }), args: { model: "m", names: ["a"] }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/shape.set", name: "holds a photo's displayed aspect and full size", before: state(), args: { path: "E:/a.cr3", patch: { aspect: 1.5, w: 6000, h: 4000 } }, touches: ["data.photos"], expect: (o) => { eq(Object.values(o.data.photos)[0].shape, { aspect: 1.5, w: 6000, h: 4000 }); } },
  { type: "fact/shape.set", name: "null clears a part; the same value changes nothing", before: state(), args: { path: "E:/a.cr3", patch: { w: null } }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "develop.context.set", name: "holds where Develop was opened from", before: state(), args: { context: { key: "k", frames: [{ path: "a" }], index: 0 } }, touches: ["view.develop"], expect: (o) => { eq(o.view.develop.context.key, "k"); } },
  { type: "develop.context.patch", name: "moves the position and keeps the frames", before: state((s) => { s.view.develop.context = { key: "k", frames: [{ path: "a" }, { path: "b" }], index: 0 }; }), args: { patch: { index: 1 } }, touches: ["view.develop"], expect: (o, b) => { eq(o.view.develop.context.index, 1); is(o.view.develop.context.frames === b.view.develop.context.frames); eq(b.view.develop.context.index, 0); } },
  { type: "develop.context.patch", name: "the same position changes nothing", before: state((s) => { s.view.develop.context = { key: "k", frames: [], index: 0 }; }), args: { patch: { index: 0 } }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "develop.context.patch", name: "with no context open there is nothing to patch", before: state(), args: { patch: { index: 1 } }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "fact/import.set", name: "a verify is kept by its key and the others stay", before: state((s) => { s.data.import.verifies = { a: { done: 1 } }; }), args: { path: ["verifies", "b"], value: { done: 0, total: 3, ended: null } }, touches: ["data.import"], expect: (o, b) => { eq(Object.keys(o.data.import.verifies), ["a", "b"]); eq(Object.keys(b.data.import.verifies), ["a"]); } },
  { type: "fact/import.set", name: "a done card is removed by its key", before: state((s) => { s.data.import.doneCards = { k: { wasCopy: true } }; }), args: { path: ["doneCards", "k"], del: true }, touches: ["data.import"], expect: (o) => { eq(o.data.import.doneCards, {}); } },
  { type: "fact/import.set", name: "the same value changes nothing", before: state((s) => { s.data.import.verifies = { a: null }; }), args: { path: ["verifies", "a"], value: null }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "library.drawerOrder.set", name: "holds the order the drawer shows", before: state(), args: { names: ["b.cr3", "a.cr3"] }, touches: ["view.library"], expect: (o) => { eq(o.view.library.drawerOrder, ["b.cr3", "a.cr3"]); } },
  { type: "library.drawerOrder.set", name: "the same order changes nothing", before: state((s) => { s.view.library.drawerOrder = ["a.cr3"]; }), args: { names: ["a.cr3"] }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "fact/stack.put", name: "puts one stack among the open collection's, indexing its photos", before: state(), args: { stack: { key: "k9", frames: [{ filename: "a.cr3", path: "E:/p/a.cr3" }] } }, touches: ["data.stacks", "data.stackOf"], expect: (o) => { eq(o.data.stacks.k9.key, "k9"); eq(o.data.stackOf["e:/p/a.cr3"], "k9"); } },
  { type: "fact/stack.put", name: "a stack without a key gets the open stack's", before: state(), args: { stack: { frames: [{ filename: "a.cr3", path: "E:/p/a.cr3" }] } }, touches: ["data.stacks", "data.stackOf"], expect: (o) => { eq(o.data.stacks["(open stack)"].key, "(open stack)"); } },
  { type: "fact/library.set", name: "holds the children and the params apart from the listing", before: state(), args: { path: ["params", "max_distance"], value: 20 }, touches: ["data.library"], expect: (o) => { eq(o.data.library.params, { gap_secs: 120, max_distance: 20 }); eq(o.data.library.order, []); } },
  { type: "fact/library.collections.loaded", name: "holds the listing in order, each collection once by its path key", before: state(), args: { list: [{ name: "A", path: "E:/A" }, { name: "B", path: "E:/b" }] }, touches: ["data.library"], expect: (o) => { eq(o.data.library.order, ["e:/a", "e:/b"]); eq(o.data.library.byPath["e:/b"].name, "B"); } },
  { type: "fact/library.collections.loaded", name: "the same listing (the same objects) changes nothing", before: state((s) => { s.data.library.order = ["e:/a"]; s.data.library.byPath = { "e:/a": { name: "A", path: "E:/A" } }; }), args: { list: [{ name: "A", path: "E:/A" }] }, touches: ["data.library"], expect: (o) => { eq(o.data.library.order, ["e:/a"]); } },
  { type: "fact/library.collections.loaded", name: "the open collection is kept when the new listing lacks it (opened from Home before the listing)", before: state((s) => { s.data.library.open = "e:/h"; s.data.library.byPath = { "e:/h": { name: "H", path: "E:/h" } }; }), args: { list: [{ name: "A", path: "E:/A" }] }, touches: ["data.library"], expect: (o) => { eq(o.data.library.order, ["e:/a"]); eq(o.data.library.byPath["e:/h"].name, "H"); } },
  { type: "fact/library.open.set", name: "opening a collection puts its object under its key and names it open", before: state(), args: { collection: { name: "B", path: "E:/b", count: 3 } }, touches: ["data.library"], expect: (o) => { eq(o.data.library.open, "e:/b"); eq(o.data.library.byPath["e:/b"].count, 3); } },
  { type: "fact/library.open.set", name: "closing it names none and keeps the object in the listing", before: state((s) => { s.data.library.open = "e:/b"; s.data.library.byPath = { "e:/b": { path: "E:/b" } }; }), args: { collection: null }, touches: ["data.library"], expect: (o) => { eq(o.data.library.open, null); eq(Object.keys(o.data.library.byPath), ["e:/b"]); } },
  { type: "fact/library.set", name: "a held order is kept by the collection and removed when used", before: state((s) => { s.data.library.held = { "e:/x": [["a.cr3"]] }; }), args: { path: ["held", "e:/x"], del: true }, touches: ["data.library"], expect: (o) => { eq(o.data.library.held, {}); } },
  { type: "fact/library.open.patch", name: "the open collection's count and cover change in the ONE copy and its name stays", before: state((s) => { s.data.library.order = ["e:/n"]; s.data.library.open = "e:/n"; s.data.library.byPath = { "e:/n": { name: "N", path: "E:/n", count: 3, cover: null } }; }), args: { patch: { count: 9, cover: "E:/n/a.cr3" } }, touches: ["data.library"], expect: (o, b) => { eq(o.data.library.byPath["e:/n"], { name: "N", path: "E:/n", count: 9, cover: "E:/n/a.cr3" }); eq(b.data.library.byPath["e:/n"].count, 3); eq(o.data.library.order, ["e:/n"]); } },
  { type: "fact/library.open.patch", name: "the same values change nothing", before: state((s) => { s.data.library.open = "e:/n"; s.data.library.byPath = { "e:/n": { path: "E:/n", count: 3 } }; }), args: { patch: { count: 3 } }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/library.open.patch", name: "no collection open: nothing happens", before: state(), args: { patch: { count: 3 } }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "title.set", name: "holds the title's parts; the same parts change nothing", before: state((s) => { s.view.titleParts = ["Shoot"]; }), args: { parts: ["Shoot"] }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "title.set", name: "a stack in a collection", before: state(), args: { parts: ["Em", "Garden"] }, touches: ["view.titleParts"], expect: (o) => { eq(o.view.titleParts, ["Em", "Garden"]); } },
  { type: "fact/tasks.set", name: "holds the task list and the sync task and the exports apart", before: state(), args: { path: ["sync"], value: "t1" }, touches: ["data.tasks"], expect: (o) => { eq(o.data.tasks.sync, "t1"); eq(o.data.tasks.list, []); } },
  { type: "fact/tasks.set", name: "an export is kept by its task id and removed when it ends", before: state((s) => { s.data.tasks.exports = { a: "E:/x" }; }), args: { path: ["exports", "a"], del: true }, touches: ["data.tasks"], expect: (o) => { eq(o.data.tasks.exports, {}); } },
  { type: "fact/marks.set", name: "marks a photo for change by an operation", before: state(), args: { path: ["change", "e:/x/a.cr3"], value: "HDR merge" }, touches: ["data.marks"], expect: (o) => { eq(o.data.marks.change, { "e:/x/a.cr3": "HDR merge" }); } },
  { type: "fact/marks.set", name: "the same mark changes nothing", before: state((s) => { s.data.marks.stale = { k: false }; }), args: { path: ["stale", "k"], value: false }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/marks.rendered.add", name: "many photos have a render: one change, the old kept", before: state((s) => { s.data.marks.rendered = { a: true }; }), args: { keys: ["a", "b", "c"] }, touches: ["data.marks"], expect: (o) => { eq(o.data.marks.rendered, { a: true, b: true, c: true }); } },
  { type: "fact/marks.rendered.add", name: "photos that already have one change nothing", before: state((s) => { s.data.marks.rendered = { a: true }; }), args: { keys: ["a"] }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/app.set", name: "sets an app fact and keeps the others", before: state(), args: { path: ["devModeOn"], value: true }, touches: ["data.app"], expect: (o) => { eq(o.data.app.devModeOn, true); eq(o.data.app.presetList, []); } },
  { type: "fact/app.set", name: "the same value changes nothing", before: state(), args: { path: ["devModeOn"], value: false }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/app.set", name: "one key override is set under its action and the others kept", before: state((s) => { s.data.app.keymapOverrides = { undo: ["z"] }; }), args: { path: ["keymapOverrides", "redo"], value: ["y"] }, touches: ["data.app"], expect: (o, b) => { eq(o.data.app.keymapOverrides, { undo: ["z"], redo: ["y"] }); eq(b.data.app.keymapOverrides, { undo: ["z"] }); } },
  { type: "prefs.set", name: "sets a per-viewer option", before: state(), args: { path: ["presetStrength"], value: 60 }, touches: ["view.prefs"], expect: (o) => { eq(o.view.prefs.presetStrength, 60); eq(o.view.prefs.presetPooled, false); } },
  { type: "prefs.set", name: "the same value changes nothing", before: state(), args: { path: ["presetStrength"], value: 100 }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "prefs.set", name: "a collapsed section is kept by its index", before: state(), args: { path: ["sectionCollapsed", 3], value: true }, touches: ["view.prefs"], expect: (o) => { eq(o.view.prefs.sectionCollapsed["3"], true); } },
  { type: "develop.set", name: "sets a screen option", before: state(), args: { path: ["cropOn"], value: true }, touches: ["view.develop"], expect: (o) => { eq(o.view.develop.cropOn, true); eq(o.view.develop.tab, "light"); } },
  { type: "develop.set", name: "the same value changes nothing", before: state(), args: { path: ["tab"], value: "light" }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "develop.set", name: "the zoom centres: one level in, and the length cuts it back", before: state((s) => { s.view.develop.zoomCentres = [{ cx: 0.2, cy: 0.3 }, { cx: 0.5, cy: 0.5 }]; }), args: { path: ["zoomCentres", "length"], value: 1 }, touches: ["view.develop"], expect: (o, b) => { eq(o.view.develop.zoomCentres, [{ cx: 0.2, cy: 0.3 }]); eq(b.view.develop.zoomCentres.length, 2); } },
  { type: "hdr.set", name: "sets a value at a path, copying only the path", before: state(), args: { path: ["merge", "status"], value: "running" }, touches: ["view.hdr"], expect: (o, b) => { eq(o.view.hdr.merge.status, "running"); is(o.view.hdr.preview === b.view.hdr.preview); is(b.view.hdr.merge.status === "idle"); } },
  { type: "hdr.set", name: "the same value changes nothing", before: state(), args: { path: ["tab"], value: "auto" }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "hdr.set", name: "makes the parents that are not there", before: state(), args: { path: ["elig", "limits", "clipped"], value: 5 }, touches: ["view.hdr"], expect: (o) => { eq(o.view.hdr.elig.limits.clipped, 5); } },
  { type: "hdr.set", name: "sets an array element and its length", before: state((s) => { s.view.hdr.sources = [{ a: 1 }, { a: 2 }]; }), args: { path: ["sources", 1, "a"], value: 9 }, touches: ["view.hdr"], expect: (o, b) => { eq(o.view.hdr.sources, [{ a: 1 }, { a: 9 }]); eq(b.view.hdr.sources, [{ a: 1 }, { a: 2 }]); } },
  { type: "hdr.set", name: "del removes a key", before: state((s) => { s.view.hdr.merge.problems = { x: 1 }; }), args: { path: ["merge", "problems"], del: true }, touches: ["view.hdr"], expect: (o) => { is(!("problems" in o.view.hdr.merge)); } },
  { type: "analysis.photo.set", name: "names the photo the view shows", before: state(), args: { path: "E:/a.cr3" }, touches: ["view.analysis"], expect: (o) => { eq(o.view.analysis.photo, "E:/a.cr3"); } },
  { type: "analysis.photo.set", name: "the same photo changes nothing", before: state((s) => { s.view.analysis.photo = "E:/a.cr3"; }), args: { path: "E:/a.cr3" }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "analysis.chips.set", name: "the box sets switched on", before: state(), args: { chips: ["person", "face"] }, touches: ["view.analysis"], expect: (o) => { eq(o.view.analysis.chips, ["person", "face"]); } },
  { type: "analysis.subs.set", name: "the same subsections open changes nothing", before: state((s) => { s.view.analysis.subsOpen = ["x"]; }), args: { ids: ["x"] }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "fact/import.devices.loaded", name: "holds the cards found", before: state(), args: { devices: [{ volume_id: "v1" }] }, touches: ["data.import"], expect: (o) => { eq(o.data.import.devices, [{ volume_id: "v1" }]); eq(o.data.import.groups, []); } },
  { type: "fact/import.groups.loaded", name: "holds the events on the card", before: state(), args: { groups: [{ key: "k" }] }, touches: ["data.import"], expect: (o) => { eq(o.data.import.groups, [{ key: "k" }]); } },
  { type: "fact/import.skipped.loaded", name: "holds the files an import leaves behind", before: state(), args: { skipped: [{ name: "a.wav" }] }, touches: ["data.import"], expect: (o) => { eq(o.data.import.skipped, [{ name: "a.wav" }]); } },
  { type: "fact/import.progress.set", name: "marks an event importing, with no progress yet", before: state(), args: { key: "k" }, touches: ["data.import"], expect: (o) => { eq(o.data.import.importing, { k: null }); } },
  { type: "fact/import.progress.set", name: "a later progress replaces the earlier", before: state((s) => { s.data.import.importing = { k: { done: 1 } }; }), args: { key: "k", progress: { done: 2 } }, touches: ["data.import"], expect: (o) => { eq(o.data.import.importing.k, { done: 2 }); } },
  { type: "fact/import.progress.set", name: "importing with no progress again changes nothing", before: state((s) => { s.data.import.importing = { k: null }; }), args: { key: "k" }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/import.progress.clear", name: "an event no longer importing", before: state((s) => { s.data.import.importing = { k: null, j: null }; }), args: { key: "k" }, touches: ["data.import"], expect: (o) => { eq(o.data.import.importing, { j: null }); } },
  { type: "fact/import.progress.clear", name: "clearing one that is not there changes nothing", before: state(), args: { key: "k" }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "import.device.set", name: "names the card showing", before: state(), args: { volumeId: "v2" }, touches: ["view.import"], expect: (o) => { eq(o.view.import.device, "v2"); } },
  { type: "import.expanded.set", name: "the events opened; the same list changes nothing", before: state((s) => { s.view.import.expanded = ["a"]; }), args: { keys: ["a"] }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "import.selected.set", name: "the events ticked", before: state(), args: { keys: ["a", "b"] }, touches: ["view.import"], expect: (o) => { eq(o.view.import.selected, ["a", "b"]); } },
  { type: "fact/settings.loaded", name: "holds the settings in force", before: state(), args: { settings: { gap_secs: 5 } }, touches: ["data.settings"], expect: (o) => { eq(o.data.settings, { gap_secs: 5 }); } },
  { type: "fact/settings.loaded", name: "the same object changes nothing", before: state((s) => { s.data.settings = null; }), args: { settings: null }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "settings.section.set", name: "names the section showing", before: state(), args: { section: "culling" }, touches: ["view.settings"], expect: (o) => { eq(o.view.settings.section, "culling"); } },
  { type: "settings.section.set", name: "the same section changes nothing", before: state(), args: { section: "import" }, touches: [], expect: (o, b) => { is(o.view === b.view); } },
  { type: "fact/home.loaded", name: "holds what home_data answered", before: state(), args: { home: { has_any: true } }, touches: ["data.home"], expect: (o) => { eq(o.data.home.data, { has_any: true }); eq(o.data.home.counts, []); } },
  { type: "fact/home.loaded", name: "the same answer changes nothing", before: state((s) => { s.data.home = { data: null, counts: [] }; }), args: { home: null }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "fact/home.counts.loaded", name: "holds the whole catalog's image counts and leaves the answer", before: state((s) => { s.data.home = { data: { has_any: true }, counts: [] }; }), args: { rows: [["E:/a", 3]] }, touches: ["data.home"], expect: (o) => { eq(o.data.home.counts, [["E:/a", 3]]); eq(o.data.home.data, { has_any: true }); } },
  { type: "fact/quality.loaded", name: "replaces the held scores, or with replace: false adds to them", before: state((s) => { s.data.quality = { "a.cr3": { v: 1 } }; }),
    args: { scores: { "b.cr3": { v: 2 } } }, touches: ["data.quality"], expect: (o) => { eq(o.data.quality, { "b.cr3": { v: 2 } }); } },
  { type: "fact/quality.loaded", name: "replace: false keeps what is held", before: state((s) => { s.data.quality = { "a.cr3": { v: 1 } }; }),
    args: { scores: { "b.cr3": { v: 2 } }, replace: false }, touches: ["data.quality"], expect: (o) => { eq(Object.keys(o.data.quality), ["a.cr3", "b.cr3"]); } },
  { type: "fact/quality.set", name: "sets and clears one record", before: state((s) => { s.data.quality = { "a.cr3": { v: 1 } }; }),
    args: { filename: "a.cr3", value: null }, touches: ["data.quality"], expect: (o) => { eq(o.data.quality, {}); } },
  { type: "fact/quality.set", name: "clearing what is not there changes nothing", before: state(), args: { filename: "a.cr3", value: null }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "develop/edit.set", name: "sets one key and keeps the others", before: state((s) => { s.data.edit = { exposure: 0.5, masks: [] }; }),
    args: { key: "contrast", value: 10 }, touches: ["data.edit"], expect: (o, b) => { eq(o.data.edit, { exposure: 0.5, masks: [], contrast: 10 }); is(o.data.edit.masks === b.data.edit.masks, "an untouched value keeps its identity"); } },
  { type: "develop/edit.set", name: "setting a key to the value it holds changes nothing (NaN included)", before: state((s) => { s.data.edit = { exposure: 0.5, odd: NaN }; }),
    args: { key: "exposure", value: 0.5 }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "develop/edit.set", name: "a null value is a value (auto: null)", before: state(), args: { key: "auto", value: null }, touches: ["data.edit"], expect: (o) => { eq(o.data.edit, { auto: null }); } },
  { type: "develop/edit.loaded", name: "replaces the edit with the photo's own", before: state((s) => { s.data.edit = { exposure: 1 }; }),
    args: { edit: { contrast: 5 } }, touches: ["data.edit"], expect: (o) => { eq(o.data.edit, { contrast: 5 }); } },
  { type: "fact/flags.merged", name: "adds flags from another folder to what is held", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { flag: 1 }; }),
    args: { flags: { "e:/y/b1.cr3": -1 } }, touches: ["data.photos"], expect: (o) => { eq(o.data.photos, { "e:/x/a1.cr3": { flag: 1 }, "e:/y/b1.cr3": { flag: -1 } }); } },
  { type: "fact/photo.flag.changed", name: "a key is the backend's: only ASCII capitals fold (Évora keeps its É)", before: state(), args: { changes: [{ path: "E:\\Photos\\Évora\\IMG.CR3", after: 1 }] },
    touches: ["data.photos"], expect: (o) => { eq(Object.keys(o.data.photos), ["e:/photos/Évora/img.cr3"]); } },
  { type: "request/photo.flag.set", name: "applies the flag at once and remembers what it was", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { flag: -1, label: "red" }; }),
    args: { id: "r1", paths: ["e:/x/a1.cr3", "e:/x/a2.cr3"], flag: 1 }, touches: ["data.photos", "data.pending"],
    expect: (o) => { eq([o.data.photos["e:/x/a1.cr3"].flag, o.data.photos["e:/x/a1.cr3"].label, o.data.photos["e:/x/a2.cr3"].flag], [1, "red", 1]); eq(o.data.pending.r1.before, { "e:/x/a1.cr3": -1, "e:/x/a2.cr3": 0 }); } },
  { type: "request/confirmed", name: "forgets the pending change and keeps the flags", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { flag: 1 }; s.data.pending.r1 = { paths: ["e:/x/a1.cr3"], before: { "e:/x/a1.cr3": 0 } }; }),
    args: { id: "r1" }, touches: ["data.pending"], expect: (o) => { eq(o.data.pending, {}); eq(o.data.photos["e:/x/a1.cr3"].flag, 1); } },
  { type: "request/confirmed", name: "confirming an unknown or confirmed request changes nothing", before: state(), args: { id: "r9" }, touches: [], expect: (o, b) => { is(o.data === b.data); } },
  { type: "request/refused", name: "a path that no longer holds this request's flag is left as it is (P then X fast, the P fails)", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { flag: -1 }; s.data.pending.r1 = { paths: ["e:/x/a1.cr3"], before: { "e:/x/a1.cr3": 0 }, flag: 1 }; }),
    args: { id: "r1" }, touches: ["data.pending"], expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"].flag, -1); eq(o.data.pending, {}); } },
  { type: "request/refused", name: "puts the flags back as they were", before: state((s) => { s.data.photos["e:/x/a1.cr3"] = { flag: 1 }; s.data.pending.r1 = { paths: ["e:/x/a1.cr3"], before: { "e:/x/a1.cr3": -1 }, flag: 1 }; }),
    args: { id: "r1" }, touches: ["data.photos", "data.pending"], expect: (o) => { eq(o.data.photos["e:/x/a1.cr3"].flag, -1); eq(o.data.pending, {}); } },
];

// ---- reconcile: each rule on its own ------------------------------------------------------------------------------------
const reconcileCases = [
  { name: "nothing structural changed: the view comes back as it is", build: (s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = "e:/x/a1.cr3"; },
    change: () => {}, expect: (o, b) => { is(o === b.view); } },
  { name: "the open stack is removed: the stack that now holds the cursor's photo opens", build: (s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = "e:/x/a2.cr3"; },
    change: (d) => { // a merged into b: a is gone and b holds a2
      d.stacks = { b: stack("b", ["e:/x/b1.cr3", "e:/x/a2.cr3", "e:/x/b2.cr3"]), c: d.stacks.c, }; d.order = { u1: ["b", "c"] }; },
    expect: (o) => { eq([o.library.stack, o.library.level, o.library.photo], ["b", 2, "e:/x/a2.cr3"]); } },
  { name: "no cursor, the open stack is merged into another: the survivor opens (Tech Lead 1630)", build: (s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = null; },
    change: (d) => { d.stacks = { b: stack("b", ["e:/x/b1.cr3", "e:/x/a1.cr3", "e:/x/a2.cr3", "e:/x/a3.cr3", "e:/x/b2.cr3"]), c: d.stacks.c }; d.order = { u1: ["b", "c"] }; },
    expect: (o) => { eq([o.library.stack, o.library.level, o.library.photo], ["b", 2, null]); } },
  { name: "no cursor, the open stack is re-keyed: the new key opens", build: (s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = null; },
    change: (d) => { d.stacks = { a2: stack("a2", ["e:/x/a1.cr3", "e:/x/a2.cr3", "e:/x/a3.cr3"]), b: d.stacks.b, c: d.stacks.c }; d.order = { u1: ["a2", "b", "c"] }; },
    expect: (o) => { eq([o.library.stack, o.library.level], ["a2", 2]); } },
  { name: "no cursor, the open stack splits in two: the one holding most opens, a tie goes to the earlier", build: (s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = null; },
    change: (d) => { d.stacks = { x: stack("x", ["e:/x/a1.cr3", "e:/x/a2.cr3"]), y: stack("y", ["e:/x/a3.cr3"]), b: d.stacks.b, c: d.stacks.c }; d.order = { u1: ["y", "x", "b", "c"] }; },
    expect: (o) => { eq(o.library.stack, "x"); } },
  { name: "no cursor, the open stack's photos end up one each in three stacks: the earliest in order opens", build: (s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = null; },
    change: (d) => { d.stacks = { x: stack("x", ["e:/x/a1.cr3", "e:/x/z1.cr3"]), y: stack("y", ["e:/x/a2.cr3", "e:/x/z2.cr3"]), w: stack("w", ["e:/x/a3.cr3", "e:/x/z3.cr3"]), b: d.stacks.b, c: d.stacks.c }; d.order = { u1: ["y", "x", "w", "b", "c"] }; },
    expect: (o) => { eq(o.library.stack, "y"); } },
  { name: "no cursor, none of the open stack's photos survive: back to the grid", build: (s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = null; },
    change: (d) => { d.stacks = { b: d.stacks.b, c: d.stacks.c }; d.order = { u1: ["b", "c"] }; },
    expect: (o) => { eq([o.library.stack, o.library.level], [null, 1]); } },
  { name: "the open stack and its photos are all gone: back to the grid", build: (s) => { withStacks(s); s.view.library.level = 3; s.view.library.stack = "c"; s.view.library.photo = "e:/x/c1.cr3"; },
    change: (d) => { d.stacks = { a: d.stacks.a, b: d.stacks.b }; d.order = { u1: ["a", "b"] }; },
    expect: (o) => { eq([o.library.stack, o.library.level, o.library.photo], [null, 1, null]); } },
  { name: "the cursor's photo is removed: it moves to the next photo of its stack", build: (s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = "e:/x/a2.cr3"; },
    change: (d) => { d.stacks = Object.assign({}, d.stacks, { a: stack("a", ["e:/x/a1.cr3", "e:/x/a3.cr3"]) }); },
    expect: (o) => { eq([o.library.stack, o.library.photo], ["a", "e:/x/a3.cr3"]); } },
  { name: "the last photo is removed: the cursor goes to the previous one", build: (s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = "e:/x/a3.cr3"; },
    change: (d) => { d.stacks = Object.assign({}, d.stacks, { a: stack("a", ["e:/x/a1.cr3", "e:/x/a2.cr3"]) }); },
    expect: (o) => { eq(o.library.photo, "e:/x/a2.cr3"); } },
  // ---- under a flag filter (#783) ----
  // Unflagged only ("u"); a (a1 a2 a3) is open at level 2, a2 under the cursor and selected alone. The drawer shows a1 a2 a3 in that order.
  { name: "filter: a flag takes the cursor's photo out and the NEXT photo inherits the cursor and the selection of one", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 2; l.stack = "a"; l.photo = "e:/x/a2.cr3"; l.drawerOrder = ["a1.cr3", "a2.cr3", "a3.cr3"]; l.selection.photos = ["e:/x/a2.cr3"]; l.selection.anchor = "e:/x/a2.cr3"; },
    change: (d) => { d.photos = { "e:/x/a2.cr3": { flag: 1 } }; },
    expect: (o) => { eq([o.library.stack, o.library.level, o.library.photo, o.library.selection.photos], ["a", 2, "e:/x/a3.cr3", ["e:/x/a3.cr3"]]); } },
  { name: "filter: the flagged photo was the last one: the previous photo inherits", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 2; l.stack = "a"; l.photo = "e:/x/a3.cr3"; l.drawerOrder = ["a1.cr3", "a2.cr3", "a3.cr3"]; l.selection.photos = ["e:/x/a3.cr3"]; },
    change: (d) => { d.photos = { "e:/x/a3.cr3": { flag: -1 } }; },
    expect: (o) => { eq([o.library.photo, o.library.selection.photos], ["e:/x/a2.cr3", ["e:/x/a2.cr3"]]); } },
  { name: "filter: the next photo that PASSES inherits (a flagged one between is skipped)", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 3; l.stack = "a"; l.photo = "e:/x/a1.cr3"; l.drawerOrder = ["a1.cr3", "a2.cr3", "a3.cr3"]; },
    change: (d) => { d.photos = { "e:/x/a1.cr3": { flag: 1 }, "e:/x/a2.cr3": { flag: 1 } }; },
    expect: (o) => { eq([o.library.stack, o.library.level, o.library.photo], ["a", 3, "e:/x/a3.cr3"]); } },
  { name: "filter: in a multi-selection the flagged photo leaves it and the others stay selected", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 2; l.stack = "a"; l.photo = "e:/x/a2.cr3"; l.drawerOrder = ["a1.cr3", "a2.cr3", "a3.cr3"]; l.selection.photos = ["e:/x/a1.cr3", "e:/x/a2.cr3"]; l.selection.anchor = "e:/x/a1.cr3"; },
    change: (d) => { d.photos = { "e:/x/a2.cr3": { flag: 1 } }; },
    expect: (o) => { eq([o.library.photo, o.library.selection.photos, o.library.selection.anchor], ["e:/x/a3.cr3", ["e:/x/a1.cr3"], "e:/x/a1.cr3"]); } },
  { name: "filter: undo brings the flagged photo back (it passes again) and the view stays where it is (view moves are not undo steps)", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 2; l.stack = "a"; l.photo = "e:/x/a3.cr3"; l.drawerOrder = ["a1.cr3", "a2.cr3", "a3.cr3"]; l.selection.photos = ["e:/x/a3.cr3"]; s.data.photos = { "e:/x/a1.cr3": { flag: 1 } }; },
    change: (d) => { d.photos = {}; },
    expect: (o, b) => { is(o === b.view); } },
  { name: "filter: with no filter a flag moves nothing", build: (s) => { withStacks(s); const l = s.view.library; l.level = 2; l.stack = "a"; l.photo = "e:/x/a2.cr3"; l.drawerOrder = ["a1.cr3", "a2.cr3", "a3.cr3"]; l.selection.photos = ["e:/x/a2.cr3"]; },
    change: (d) => { d.photos = { "e:/x/a2.cr3": { flag: 1 } }; },
    expect: (o, b) => { is(o === b.view); } },
  { name: "filter: a flag that leaves the cursor's photo in the filter moves nothing", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 2; l.stack = "a"; l.photo = "e:/x/a2.cr3"; l.drawerOrder = ["a1.cr3", "a2.cr3", "a3.cr3"]; },
    change: (d) => { d.photos = { "e:/x/a3.cr3": { flag: 1 } }; },
    expect: (o, b) => { is(o === b.view); } },
  { name: "filter: the stack empties: the NEXT stack opens at the same level on its first photo, selected alone", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 3; l.stack = "a"; l.photo = "e:/x/a1.cr3"; l.drawerOrder = ["a1.cr3", "a2.cr3", "a3.cr3"]; l.selection.photos = ["e:/x/a1.cr3"]; },
    change: (d) => { d.photos = { "e:/x/a1.cr3": { flag: 1 }, "e:/x/a2.cr3": { flag: 1 }, "e:/x/a3.cr3": { flag: 1 } }; },
    expect: (o) => { eq([o.library.stack, o.library.level, o.library.photo, o.library.selection.photos, o.library.drawerOrder], ["b", 3, "e:/x/b1.cr3", ["e:/x/b1.cr3"], ["b1.cr3", "b2.cr3"]]); } },
  { name: "filter: the stack empties and there is no next stack with a passing photo: the previous one opens (a single is not a stack)", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 2; l.stack = "b"; l.photo = "e:/x/b1.cr3"; l.drawerOrder = ["b1.cr3", "b2.cr3"]; l.selection.photos = ["e:/x/b1.cr3"]; },
    change: (d) => { d.photos = { "e:/x/b1.cr3": { flag: 1 }, "e:/x/b2.cr3": { flag: 1 } }; },
    expect: (o) => { eq([o.library.stack, o.library.level, o.library.photo], ["a", 2, "e:/x/a1.cr3"]); } },
  { name: "filter: the stack empties and no stack has a passing photo: the grid", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 2; l.stack = "b"; l.photo = "e:/x/b1.cr3"; l.drawerOrder = ["b1.cr3", "b2.cr3"]; l.selection.photos = ["e:/x/b1.cr3"]; },
    change: (d) => { d.photos = { "e:/x/b1.cr3": { flag: 1 }, "e:/x/b2.cr3": { flag: 1 }, "e:/x/a1.cr3": { flag: 1 }, "e:/x/a2.cr3": { flag: 1 }, "e:/x/a3.cr3": { flag: 1 } }; },
    expect: (o) => { eq([o.library.stack, o.library.level, o.library.photo, o.library.selection.photos], [null, 1, null, []]); } },
  { name: "filter: full-view follows: the next photo's place in its list, or the next stack's photos", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 2; l.stack = "a"; l.photo = "e:/x/a1.cr3"; l.drawerOrder = ["a1.cr3", "a2.cr3", "a3.cr3"]; l.full = { stack: "a", paths: ["e:/x/a1.cr3", "e:/x/a2.cr3", "e:/x/a3.cr3"], index: 0, level: 2, cx: 0.2, cy: 0.9, fromPreview: false }; },
    change: (d) => { d.photos = { "e:/x/a1.cr3": { flag: 1 } }; },
    expect: (o) => { eq([o.library.photo, o.library.full.index, o.library.full.level, o.library.full.cx], ["e:/x/a2.cr3", 1, 0, 0.5]); } },
  { name: "filter: full-view on a stack that empties shows the next stack's first photo", build: (s) => { withStacks(s); const l = s.view.library; l.flagFilter = "u"; l.level = 2; l.stack = "a"; l.photo = "e:/x/a1.cr3"; l.drawerOrder = ["a1.cr3", "a2.cr3", "a3.cr3"]; l.full = { stack: "a", paths: ["e:/x/a1.cr3", "e:/x/a2.cr3", "e:/x/a3.cr3"], index: 0, level: 1, cx: 0.2, cy: 0.9, fromPreview: true }; },
    change: (d) => { d.photos = { "e:/x/a1.cr3": { flag: 1 }, "e:/x/a2.cr3": { flag: 1 }, "e:/x/a3.cr3": { flag: 1 } }; },
    expect: (o) => { eq([o.library.stack, o.library.full.stack, o.library.full.paths, o.library.full.index, o.library.full.fromPreview], ["b", "b", ["e:/x/b1.cr3", "e:/x/b2.cr3"], 0, true]); } },
  { name: "selection members that are gone are dropped, the rest kept", build: (s) => { withStacks(s); s.view.library.selection = { stacks: ["a", "c"], photos: ["e:/x/b1.cr3", "e:/x/a1.cr3"], anchor: "a" }; },
    change: (d) => { d.stacks = { a: d.stacks.a, b: stack("b", ["e:/x/b2.cr3"]) }; d.order = { u1: ["a", "b"] }; },
    expect: (o) => { eq([o.library.selection.stacks, o.library.selection.photos], [["a"], ["e:/x/a1.cr3"]]); } },
  { name: "a photo dragged out of the open stack into another: the cursor moves to its neighbour in the open stack (Tech Lead's rule)", build: (s) => { withStacks(s); s.view.library.level = 2; s.view.library.stack = "a"; s.view.library.photo = "e:/x/a2.cr3"; },
    change: (d) => { d.stacks = Object.assign({}, d.stacks, { a: stack("a", ["e:/x/a1.cr3", "e:/x/a3.cr3"]), b: stack("b", ["e:/x/b1.cr3", "e:/x/b2.cr3", "e:/x/a2.cr3"]) }); },
    expect: (o) => { eq([o.library.stack, o.library.level, o.library.photo], ["a", 2, "e:/x/a3.cr3"]); } },
  { name: "the last photo dragged out of the open stack: the stack is empty, so the grid", build: (s) => { withStacks(s); s.view.library.level = 3; s.view.library.stack = "c"; s.view.library.photo = "e:/x/c1.cr3"; },
    change: (d) => { d.stacks = Object.assign({}, d.stacks, { c: stack("c", []), b: stack("b", ["e:/x/b1.cr3", "e:/x/b2.cr3", "e:/x/c1.cr3"]) }); },
    expect: (o) => { eq([o.library.stack, o.library.level, o.library.photo], [null, 1, null]); } },
  { name: "at level 1 a photo that moved to another stack is still fine: the cursor stays", build: (s) => { withStacks(s); s.view.library.photo = "e:/x/a2.cr3"; },
    change: (d) => { d.stacks = Object.assign({}, d.stacks, { a: stack("a", ["e:/x/a1.cr3", "e:/x/a3.cr3"]), b: stack("b", ["e:/x/b1.cr3", "e:/x/b2.cr3", "e:/x/a2.cr3"]) }); },
    expect: (o) => { eq([o.library.level, o.library.photo], [1, "e:/x/a2.cr3"]); } },
  { name: "an undo that brings a stack back: the view that was fixed up stays valid, and a stack that is back is not forced open", build: (s) => { withStacks(s); s.view.library.level = 1; s.view.library.stack = null; },
    change: (d) => { d.stacks = Object.assign({}, d.stacks, { z: stack("z", ["e:/x/z1.cr3"]) }); }, expect: (o, b) => { is(o === b.view, "nothing to fix"); } },
];

// ---- sequences: a list of actions, the final state checked --------------------------------------------------------------
const sequences = [
  { name: "20 picks, then 10 undo facts: the flags end as the undone state and nothing else moves",
    steps: () => {
      const paths = Array.from({ length: 20 }, (_, i) => `e:/x/p${i}.cr3`);
      const steps = [{ type: "fact/stacks.loaded", collection: "u1", stacks: [stack("a", paths)] }, { type: "library.stack.open", key: "a" }];
      paths.forEach((p, i) => steps.push({ type: "request/photo.flag.set", id: `r${i}`, paths: [p], flag: 1 }));
      paths.forEach((p, i) => steps.push({ type: "request/confirmed", id: `r${i}` }));
      // an undo comes back as facts, the last pick first
      for (let i = 19; i >= 10; i--) steps.push({ type: "fact/photo.flag.changed", changes: [{ path: paths[i], after: 0 }] });
      return steps;
    },
    expect: (s) => {
      const flags = Array.from({ length: 20 }, (_, i) => (s.data.photos[`e:/x/p${i}.cr3`] || {}).flag || 0);
      eq(flags, [1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
      eq(s.data.pending, {});
      eq([s.view.library.stack, s.view.library.level], ["a", 2]);
    } },
  { name: "a refused pick among confirmed ones rolls back only itself",
    steps: () => [
      { type: "request/photo.flag.set", id: "r1", paths: ["e:/x/a1.cr3"], flag: 1 },
      { type: "request/photo.flag.set", id: "r2", paths: ["e:/x/a2.cr3"], flag: 1 },
      { type: "request/confirmed", id: "r1" },
      { type: "request/refused", id: "r2" },
    ],
    expect: (s) => { eq([s.data.photos["e:/x/a1.cr3"].flag, s.data.photos["e:/x/a2.cr3"].flag], [1, 0]); eq(s.data.pending, {}); } },
  { name: "the fact that arrives before the confirmation leaves a confirmed request idempotent",
    steps: () => [
      { type: "request/photo.flag.set", id: "r1", paths: ["e:/x/a1.cr3"], flag: 1 },
      { type: "fact/photo.flag.changed", changes: [{ path: "e:/x/a1.cr3", after: 1 }] },
      { type: "request/confirmed", id: "r1" },
      { type: "request/confirmed", id: "r1" },
    ],
    expect: (s) => { eq(s.data.photos["e:/x/a1.cr3"].flag, 1); eq(s.data.pending, {}); } },
  { name: "a merge while a stack is open lands on the stack that holds the cursor (reconcile through dispatch)",
    steps: () => [
      { type: "fact/stacks.loaded", collection: "u1", stacks: [stack("a", ["e:/x/a1.cr3", "e:/x/a2.cr3"]), stack("b", ["e:/x/b1.cr3"])] },
      { type: "library.stack.open", key: "a", photo: "e:/x/a2.cr3" },
      { type: "fact/stacks.loaded", collection: "u1", stacks: [stack("b", ["e:/x/b1.cr3", "e:/x/a1.cr3", "e:/x/a2.cr3"])] },
    ],
    expect: (s) => { eq([s.view.library.stack, s.view.library.level, s.view.library.photo], ["b", 2, "e:/x/a2.cr3"]); } },
];

module.exports = { cases, reconcileCases, sequences, clone, state, eq, is, stack, withStacks };
