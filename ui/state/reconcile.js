// Reconcile (docs/design/view-state.md 3.2): after every data change, one rule set fixes the view so it never points at something
// that is gone. It replaces the case-by-case "keep the drawer open" code, and is what makes an undo, a merge, a drag and a scan
// land on the right level, stack and photo.
//
//   - the cursor's photo is gone, or (at level 2 or 3, while its stack is still open) no longer in the open stack, because it was
//     dragged into another one: it moves to its neighbour in the open stack, or to the grid if that stack is now empty;
//   - the open stack is gone: open the stack that now holds the cursor's photo; with no cursor, the stack (of two photos or more) that holds
//     the MOST of the open stack's photos, a tie going to the earliest in order; else go back to the grid;
//   - the selection loses members that are gone.
//
// Pure, like the transformations: (view, data, prevData) -> view, the very same object when nothing needed fixing. Every lookup is
// O(1) through data.stackOf (photo -> stack key), so a structural change with all 1,797 photos selected costs microseconds.
(function (root) {
  "use strict";
  const S = root.SLState || (root.SLState = {});

  S.reconcile = (view, data, prev) => {
    // Nothing structural changed: nothing can have gone. (An identity test, so it is free on the many data changes that are only
    // flags.)
    if (prev && prev.stacks === data.stacks && prev.order === data.order) return view;
    const lib0 = view.library;
    if (!lib0.stack && !lib0.photo && !lib0.selection.stacks.length && !lib0.selection.photos.length) return view;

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

    const keptStacks = selection.stacks.filter((k) => data.stacks[k]);
    const keptPhotos = selection.photos.filter((p) => stackOf[k(p)]);
    if (keptStacks.length !== selection.stacks.length || keptPhotos.length !== selection.photos.length) {
      selection = Object.assign({}, selection, { stacks: keptStacks, photos: keptPhotos });
    }

    if (stack === lib0.stack && level === lib0.level && photo === lib0.photo && selection === lib0.selection) return view;
    return Object.assign({}, view, { library: Object.assign({}, lib0, { stack, level, photo, selection }) });
  };

  if (typeof module !== "undefined" && module.exports) module.exports = S;
})(typeof window !== "undefined" ? window : globalThis);
