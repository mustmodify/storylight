// The Library's history of locations (#877): Back and Forward work like a browser's, to the previous VIEW and not one level up.
//
// Pure, like the transformations and `restore`: a history is { entries, cursor }, every function returns a new one and never changes its
// input. A LOCATION is a plain object { screen, set, coll, stack, level, photo, view, scroll }: where the user is, by identity (the
// collection's path, the stack's key, the previewed photo's path), never by a list of frames. `scroll` is the position of the grid or the
// list when the location was left; it is not part of what makes two locations the same.
//
//   push(h, loc)        a navigation: drops what was ahead of the cursor, as a browser does; the same location twice is one; moving to
//                       another photo inside a preview (level 3 of the same stack) replaces the entry, it is not a place of its own
//   setScroll(h, s)     the scroll of the location the cursor is on (what Back finds when it returns here)
//   back(h, ok)         { h, loc } one step back, skipping the locations `ok` says are gone; null when there is none
//   forward(h, ok)      the same forward
//   canBack, canForward whether there is a location to go to
(function (root) {
  "use strict";
  const S = root.SLState || (root.SLState = {});

  const MAX = 100; // the oldest locations fall off the start

  /// What makes two locations the same place (scroll is not part of it).
  const idOf = (l) => JSON.stringify([l.screen || "", l.set || "", l.coll || "", l.stack || "", l.view || "", l.level || 1, l.level === 3 ? l.photo || "" : "", l.screen === "develop" ? l.photo || "" : ""]);
  const same = (a, b) => !!a && !!b && idOf(a) === idOf(b);

  const empty = () => ({ entries: [], cursor: -1 });

  const current = (h) => (h.cursor >= 0 ? h.entries[h.cursor] : null);

  /// Two locations in the same preview-view session: the same stack at level 3, only the photo differs.
  const samePreview = (a, b) => !!a && !!b && a.screen === "library" && b.screen === "library" && a.level === 3 && b.level === 3 && a.coll === b.coll && a.stack === b.stack && a.set === b.set;

  const push = (h, loc) => {
    if (!loc || !loc.screen) return h;
    const cur = current(h);
    if (cur && same(cur, loc)) return h;
    if (samePreview(cur, loc)) {
      const entries = h.entries.slice(0, h.cursor);
      entries.push({ ...loc, scroll: cur.scroll });
      return { entries, cursor: entries.length - 1 }; // what was ahead is gone, as for any other navigation
    }
    let entries = h.entries.slice(0, h.cursor + 1);
    entries.push({ ...loc });
    if (entries.length > MAX) entries = entries.slice(entries.length - MAX);
    return { entries, cursor: entries.length - 1 };
  };

  const setScroll = (h, scroll) => {
    const cur = current(h);
    if (!cur || scroll == null) return h;
    const entries = h.entries.slice();
    entries[h.cursor] = { ...cur, scroll };
    return { entries, cursor: h.cursor };
  };

  /// The location at the cursor, replaced by what it turned out to be: what is ahead stays.
  const replace = (h, loc) => {
    if (!current(h) || !loc || !loc.screen) return h;
    const entries = h.entries.slice();
    entries[h.cursor] = { ...loc, scroll: entries[h.cursor].scroll };
    return { entries, cursor: h.cursor };
  };

  const move = (h, dir, ok) => {
    for (let i = h.cursor + dir; i >= 0 && i < h.entries.length; i += dir) {
      if (!ok || ok(h.entries[i])) return { h: { entries: h.entries, cursor: i }, loc: h.entries[i] };
    }
    return null;
  };
  const back = (h, ok) => move(h, -1, ok);
  const forward = (h, ok) => move(h, 1, ok);

  const canBack = (h, ok) => !!back(h, ok);
  const canForward = (h, ok) => !!forward(h, ok);

  S.history = { empty, push, setScroll, replace, back, forward, canBack, canForward, current, same, MAX };
  if (typeof module !== "undefined" && module.exports) module.exports = S;
})(typeof window !== "undefined" ? window : globalThis);
