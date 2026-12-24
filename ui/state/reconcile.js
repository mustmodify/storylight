// Reconcile (docs/design/view-state.md 3.2): after every data change, one rule set fixes the view so it never points at something
// that is gone. It replaces the case-by-case "keep the drawer open" code, and is what makes an undo, a merge, a drag and a scan
// land on the right level, stack and photo.
//
//   - the cursor's photo is gone, or (at level 2 or 3, while its stack is still open) no longer in the open stack, because it was
//     dragged into another one: it moves to its neighbour in the open stack, or to the grid if that stack is now empty;
//   - the open stack is gone: open the stack that now holds the cursor's photo; with no cursor, the stack (of two photos or more) that holds
//     the MOST of the open stack's photos, a tie going to the earliest in order; else go back to the grid;
//   - the selection loses members that are gone;
//   - under a flag filter (#783): when a flag takes the cursor's photo out of the filter, the NEXT photo of the open stack that still passes
//     (else the previous one) inherits the cursor, the selection of one, the full-view picture and, at level 3, the preview; when no photo of the
//     open stack passes, the next stack in the grid's order that has a passing photo opens (else the previous one, else the grid), at the same
//     level, on its first passing photo, selected alone. Undo brings the photo back but does not move the view back (view moves are not undo steps).
//
// Pure, like the transformations: (view, data, prevData) -> view, the very same object when nothing needed fixing. Every lookup is
// O(1) through data.stackOf (photo -> stack key), so a structural change with all 1,797 photos selected costs microseconds.
(function (root) {
  "use strict";
  const S = root.SLState || (root.SLState = {});

  /// The letters of the flags a filter shows ("all" = "pkur", "picks" = "p", "" = none; else the letters themselves).
  const FILTER_LETTERS = { all: "pkur", picks: "p" };
  S.filterLetters = (filter) => (FILTER_LETTERS[filter] !== undefined ? FILTER_LETTERS[filter] : String(filter));

  S.reconcile = (view, data, prev, prevView) => {
    // An EMPTY filter ("": nothing ticked) never moves the view (#784): it lasts a few seconds and then resets, and the open stack, the level
    // and the cursor are where they were when it ends.
    const filtering = view.library.flagFilter !== "all" && !/^s?(\||$)|\|$/.test(view.library.flagFilter); // no flag ticked ("", "s") or no shape ("…|") is empty too
    // A flag or the filter changed under a filter: the open stack's photos may have left it (#783).
    const filterMoved = filtering && !!prev && (prev.photos !== data.photos || (!!prevView && prevView.library.flagFilter !== view.library.flagFilter));
    // Nothing structural changed: nothing can have gone. (An identity test, so it is free on the many data changes that are only
    // flags.)
    if (prev && prev.stacks === data.stacks && prev.order === data.order && !filterMoved) return view;
    const lib0 = view.library;
    // The Grid view's synthetic stack (#839) is derived from the photos, never one of data.stacks: there is nothing here to follow or to
    // lose (the screen moves the cursor when a photo leaves it).
    if (lib0.stack === S.GRID_KEY) return view;
    if (!lib0.stack && !lib0.photo && !lib0.selection.stacks.length && !lib0.selection.photos.length && !lib0.selection.picked.length) return view;

    const stackOf = data.stackOf;
    let { stack, level, photo } = lib0;
    let selection = lib0.selection;
    const openIsThere = !!(stack && data.stacks[stack]);
    // A photo is in the view when it exists and, with a stack open at level 2 or 3, is in that stack.
    const k = S.keyOf;
    const inView = (p) => !!stackOf[k(p)] && (!openIsThere || level === 1 || stackOf[k(p)] === stack);

    if (photo && !inView(photo)) {
      // its neighbour: the next photo of the stack it was in that is in the view, else the previous one
      const wasStack = prev && (prev.stacks[stack] || prev.stacks[prev.stackOf[k(photo)]]);
      const was = wasStack ? S.stackPhotos(wasStack) : null;
      let next = null;
      if (was) {
        const i = was.findIndex((p) => k(p) === k(photo));
        for (let j = i + 1; j < was.length && !next; j++) if (inView(was[j])) next = was[j];
        for (let j = i - 1; j >= 0 && !next; j--) if (inView(was[j])) next = was[j];
      }
      // still none (the open stack is all new photos): its first
      const now = openIsThere ? S.stackPhotos(data.stacks[stack]) : [];
      if (!next && now.length) next = now[0];
      photo = next;
      if (!photo && openIsThere) {
        stack = null; // the open stack is empty: back to the grid
        level = 1;
      }
    }

    if (stack && !data.stacks[stack]) {
      let owner = photo ? stackOf[k(photo)] : null;
      if (!owner && prev && prev.stacks[stack]) {
        // no cursor: a merge or a re-cluster moved the open stack's photos; land on the stack that holds most of them
        const count = {};
        for (const p of S.stackPhotos(prev.stacks[stack])) {
          const o = stackOf[k(p)];
          if (o) count[o] = (count[o] || 0) + 1;
        }
        const position = {};
        let n = 0;
        for (const keys of Object.values(data.order)) for (const key of keys) position[key] = n++;
        let best = null;
        for (const o of Object.keys(count)) {
          if (S.stackPhotos(data.stacks[o]).length < 2) continue;
          if (!best || count[o] > count[best] || (count[o] === count[best] && position[o] < position[best])) best = o;
        }
        owner = best;
      }
      if (owner) stack = owner;
      else {
        stack = null;
        level = 1;
      }
    }

    // ---- under a flag filter: a photo left it, or the whole open stack did (#783) ----
    let drawerOrder = lib0.drawerOrder;
    let full = lib0.full;
    if (filtering && stack && data.stacks[stack] && level >= 2) {
      const [letters, shapes] = S.filterLetters(lib0.flagFilter).split("|");
      const flagOf = (p) => (data.photos[k(p)] || {}).flag || 0;
      const onList = letters.includes("s"); // the Shortlisted box narrows the flags (#839)
      // the shape (#1101) is the page's `shownShape`; a photo with no size yet passes under any choice
      const shapeOk = (p) => {
        if (shapes === undefined) return true;
        const shape = root.shownShape ? root.shownShape(p) : null;
        return shape ? shapes.includes(shape) : !!shapes;
      };
      const passes = (p) => (!onList || !!(data.photos[k(p)] || {}).shortlisted) && letters.includes({ 1: "p", 2: "k", "-1": "r" }[flagOf(p)] || "u") && shapeOk(p);
      const frames = (s) => (s.frames || (s.photos || []).map((p) => ({ path: p, filename: String(p).split(/[\\/]/).pop() })));
      // the open stack's photos in the order the drawer shows them (settled when it was built; a flag does not reorder it)
      const here = frames(data.stacks[stack]);
      const byName = new Map(here.map((f) => [f.filename, f.path]));
      const shown = lib0.drawerOrder.map((n) => byName.get(n)).filter(Boolean);
      for (const f of here) if (!shown.includes(f.path)) shown.push(f.path);
      const passing = shown.filter(passes);
      if (passing.length && photo && stackOf[k(photo)] === stack && !passes(photo)) {
        // A: the cursor's photo left the filter and the stack has others: the next (else the previous) takes its place
        const at = shown.indexOf(photo);
        const next = passing.find((p) => shown.indexOf(p) > at) || passing.filter((p) => shown.indexOf(p) < at).pop();
        if (next) {
          const held = selection.photos.some((p) => k(p) === k(photo));
          if (held) {
            const rest = selection.photos.filter((p) => k(p) !== k(photo));
            selection = Object.assign({}, selection, { photos: rest.length ? rest : [next], anchor: rest.length ? selection.anchor : next });
          }
          if (full && full.stack === stack) {
            const i = full.paths.findIndex((p) => k(p) === k(next));
            if (i >= 0) full = Object.assign({}, full, { index: i, level: 0, cx: 0.5, cy: 0.5 });
          }
          photo = next;
        }
      } else if (!passing.length) {
        // B: nothing of the open stack passes: the next stack in the grid's order that has a passing photo opens (else the previous one)
        const order = data.open && data.open.length ? data.open.map((s) => s.key) : Object.values(data.order).flat();
        const at = order.indexOf(stack);
        const sortedAll = root.sortStacks ? root.sortStacks(order.map((key) => data.stacks[key]).filter(Boolean).map((s) => Object.assign({}, s, { frames: frames(s) })), lib0.sort.collection, flagOf) : order.map((key) => data.stacks[key]).filter(Boolean);
        const candidates = sortedAll.filter((s) => frames(s).length >= 2 && frames(s).some((f) => passes(f.path)));
        const idx = (s) => order.indexOf(s.key);
        const after = candidates.filter((s) => idx(s) > at);
        const before = candidates.filter((s) => idx(s) < at);
        const target = after[0] || before[before.length - 1] || null;
        if (target) {
          const fs = frames(target);
          const ordered = root.sortFrames ? root.sortFrames(fs, "flag", flagOf) : fs; // a stack opens picks first (SORT_DEFAULTS.stack)
          const names = ordered.filter((f) => passes(f.path)).map((f) => f.filename);
          const first = ordered.find((f) => passes(f.path));
          stack = target.key;
          photo = first.path;
          drawerOrder = names;
          selection = Object.assign({}, selection, { photos: [first.path], anchor: first.path });
          if (full) {
            const paths = ordered.filter((f) => passes(f.path)).map((f) => f.path);
            full = Object.assign({}, full, { stack: target.key, paths, index: 0, level: 0, cx: 0.5, cy: 0.5 });
          }
        } else {
          stack = null;
          level = 1;
          photo = null;
          selection = Object.assign({}, selection, { photos: [] });
          full = null;
        }
      }
    }

    const keptStacks = selection.stacks.filter((k) => data.stacks[k]);
    const keptPhotos = selection.photos.filter((p) => stackOf[k(p)]);
    // #1042: the grid's picked photos go with a stack that went; a photo that left a stack that stayed is only ever read through the shown
    // photos, so it lingers harmlessly (an undo brings it back picked)
    const keptSet = new Set(keptStacks);
    const keptPicked = keptStacks.length === selection.stacks.length ? selection.picked : selection.picked.filter((p) => keptSet.has(stackOf[k(p)]));
    if (keptStacks.length !== selection.stacks.length || keptPhotos.length !== selection.photos.length) {
      selection = Object.assign({}, selection, { stacks: keptStacks, photos: keptPhotos, picked: keptPicked });
    }

    if (stack === lib0.stack && level === lib0.level && photo === lib0.photo && selection === lib0.selection && drawerOrder === lib0.drawerOrder && full === lib0.full) return view;
    return Object.assign({}, view, { library: Object.assign({}, lib0, { stack, level, photo, selection, drawerOrder, full }) });
  };

  if (typeof module !== "undefined" && module.exports) module.exports = S;
})(typeof window !== "undefined" ? window : globalThis);
