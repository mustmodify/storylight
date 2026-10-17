// Reconcile (docs/design/view-state.md 3.2): after every data change, one rule set fixes the view so it never points at something
// that is gone. It replaces the case-by-case "keep the drawer open" code, and is what makes an undo, a merge, a drag and a scan
// land on the right level, stack and photo.
//
//   - the cursor's photo is gone: it moves to its neighbour (the next photo of the stack it was in, else the previous one);
//   - the open stack is gone: open the stack that now holds the cursor's photo, else go back to the grid;
//   - the selection loses members that are gone.
//
// Pure, like the transformations: (view, data, prevData) -> view, the very same object when nothing needed fixing.
(function (root) {
  "use strict";
  const S = root.SLState || (root.SLState = {});

  const ownerOf = (stacks, path) => {
    for (const k of Object.keys(stacks)) if (stacks[k].photos.includes(path)) return stacks[k];
    return null;
  };

  S.reconcile = (view, data, prev) => {
    // Nothing structural changed: nothing can have gone. (An identity test, so it is free on the many data changes that are only
    // flags.)
    if (prev && prev.stacks === data.stacks && prev.order === data.order) return view;
    const lib0 = view.library;
    if (!lib0.stack && !lib0.photo && !lib0.selection.stacks.length && !lib0.selection.photos.length) return view;

    let { stack, level, photo } = lib0;
    let selection = lib0.selection;

    // The cursor's photo is gone.
    if (photo && !ownerOf(data.stacks, photo)) {
      const was = prev && (prev.stacks[stack] || ownerOf(prev.stacks, photo));
      let next = null;
      if (was) {
        const i = was.photos.indexOf(photo);
        for (let j = i + 1; j < was.photos.length && !next; j++) if (ownerOf(data.stacks, was.photos[j])) next = was.photos[j];
        for (let j = i - 1; j >= 0 && !next; j--) if (ownerOf(data.stacks, was.photos[j])) next = was.photos[j];
      }
      photo = next;
    }

    // The open stack is gone.
    if (stack && !data.stacks[stack]) {
      const owner = photo ? ownerOf(data.stacks, photo) : null;
      if (owner) stack = owner.key;
      else {
        stack = null;
        level = 1;
      }
    }

    // The selection keeps only what is still there.
    const keptStacks = selection.stacks.filter((k) => data.stacks[k]);
    const keptPhotos = selection.photos.filter((p) => ownerOf(data.stacks, p));
    if (keptStacks.length !== selection.stacks.length || keptPhotos.length !== selection.photos.length) {
      selection = Object.assign({}, selection, { stacks: keptStacks, photos: keptPhotos });
    }

    if (stack === lib0.stack && level === lib0.level && photo === lib0.photo && selection === lib0.selection) return view;
    return Object.assign({}, view, { library: Object.assign({}, lib0, { stack, level, photo, selection }) });
  };

  if (typeof module !== "undefined" && module.exports) module.exports = S;
})(typeof window !== "undefined" ? window : globalThis);
