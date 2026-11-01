// "Where was I" (docs/design/view-state.md 3.4, view-state step VS7): what of the view is saved to the catalog and how it is put back.
//
// Only IDENTITY is saved: the collection (its path), the stack (its key), the level, the photo (its path) and Winnow's page and pass. Never
// the selection, the scroll position or a list of frames (Tech Lead 1523): on restore the lists come from the data as it is then.
//
// Pure, like the transformations: `identity` makes the blob from the view; `parse` reads one back (anything unreadable is an empty blob); `plan`
// says what to put back, given the stacks loaded for the collection, and drops each piece that is gone (a stack that was dissolved, a photo that
// was deleted) by falling back one step: no stack = the grid; no photo = the stack's first; level 3 without a photo = level 2.
//
// The stack is found through the PHOTO first: stack keys can change across a rescan (a draft re-keyed, a tie-break on equal capture times, a
// merge), a photo's path does not. If the saved photo is still in the collection, the stack that holds it NOW is the one to open, whatever its
// key; the saved key is used only when the photo is gone, and the grid when both are.
(function (root) {
  "use strict";
  const S = root.SLState || (root.SLState = {});

  const VERSION = 1;

  /// The blob to save for `view`, with the open collection's path (the view holds its uuid; the path is what restore needs).
  const identity = (view, collectionPath) => {
    const lib = view.library;
    if (!collectionPath) return { v: VERSION };
    const out = { v: VERSION, path: collectionPath };
    if (lib.stack && lib.stack !== S.SHORTLIST_KEY) { // the Shortlist view's synthetic stack (#839) is not one to find again: a restore lands on the grid
      out.stack = lib.stack;
      out.level = lib.level;
      if (lib.photo) out.photo = lib.photo;
      const w = lib.winnow;
      if (w && w.on) out.winnow = { page: w.page, pass: w.pass };
    }
    return out;
  };

  /// A saved blob read back. An old blob ({ path } only) and a garbled one are both fine: whatever is not recognised is left out.
  const parse = (raw) => {
    let b = null;
    try {
      b = typeof raw === "string" ? JSON.parse(raw || "{}") : raw;
    } catch (_) {
      return {};
    }
    if (!b || typeof b !== "object" || Array.isArray(b)) return {};
    const out = {};
    if (typeof b.path === "string" && b.path) out.path = b.path;
    if (typeof b.stack === "string" && b.stack) out.stack = b.stack;
    if (b.level === 2 || b.level === 3) out.level = b.level;
    if (typeof b.photo === "string" && b.photo) out.photo = b.photo;
    if (b.winnow && typeof b.winnow === "object") {
      const page = Number.isInteger(b.winnow.page) && b.winnow.page >= 0 ? b.winnow.page : 0;
      out.winnow = { page, pass: b.winnow.pass === 2 ? 2 : 1 };
    }
    return out;
  };

  const framesOf = (stack) => (stack ? (stack.frames || (stack.photos || []).map((p) => ({ path: p }))) : []);

  /// What to put back inside the collection: { stack, level, photo, winnow } with level 1 and the rest null when nothing of it survives.
  /// `data` is { stacks: key -> stack, stackOf: photo key -> stack key } (data.stacks and data.stackOf).
  const plan = (blob, data) => {
    const none = { stack: null, level: 1, photo: null, winnow: null };
    const b = parse(blob);
    const stacks = (data && data.stacks) || {};
    const stackOf = (data && data.stackOf) || {};
    const k = S.keyOf || ((p) => String(p).toLowerCase());
    const byPhoto = b.photo ? stackOf[k(b.photo)] : null;
    const g = (byPhoto && stacks[byPhoto]) || (b.stack ? stacks[b.stack] : null);
    if (!g) return none;
    const frames = framesOf(g);
    if (!frames.length) return none;
    const have = b.photo ? frames.find((f) => k(f.path) === k(b.photo)) : null;
    let level = b.level || 2;
    let photo = have ? have.path : frames[0].path;
    if (level === 3 && !have) level = 2; // the photo preview-view showed is gone: the drawer, not a preview of some other photo
    const winnow = level === 2 && b.winnow ? b.winnow : null;
    return { stack: g.key, level, photo, winnow };
  };

  S.restore = { identity, parse, plan, VERSION };
  if (typeof module !== "undefined" && module.exports) module.exports = S;
})(typeof window !== "undefined" ? window : globalThis);
