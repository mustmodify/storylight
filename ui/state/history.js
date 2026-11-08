// The Library's history (#877, JW 2026-11-08: "in library, back should work like a browser does, going back to the previous view"):
// a list of LOCATIONS and a cursor, as a browser's session history. Pure, like the transformations: every function returns a new history
// (the very same one when nothing changed), so the tests read plain values.
//
// A location is where the user was: { screen, path, stack, level, photo, develop, scroll }
//   screen   "home" | "library" | "develop" | "import" | "settings" | "dev" | "analysis" | "hdr"
//   path     the open collection's folder, or null at the collections list
//   stack    the open stack's key (the Shortlist's too), or null at the grid
//   level    1 grid, 2 the open stack, 3 preview-view (as view.library.level)
//   photo    the cursor, or the previewed photo at level 3
//   develop  the photo open in Develop, or null
//   scroll   { grid, column, frames }: where the three scrollers were when the user left it (not part of the location's identity)
//
//   - push: a new location after the cursor; the entries after the cursor are dropped (a navigation after Back); the same place as
//     the one at the cursor (same screen, collection, stack and level: stepping to another photo in preview-view or in Develop does not
//     move) is not pushed twice, the entry only takes the newer photo and scroll;
//   - settle: the cursor's entry becomes what a Back or Forward really put on screen (a stack that was gone lands on the grid);
//   - back / forward: the nearest earlier / later entry that is still alive (`alive(loc)`: its collection and stack still exist), moving the
//     cursor over the dead ones; null when there is none, so the caller falls back to one level out.
(function (root) {
  "use strict";
  const S = root.SLState || (root.SLState = {});
  const MAX = 100;

  const key = (l) => [l.screen, l.path ? String(l.path).toLowerCase() : "", l.stack || "", l.level || 1, l.develop ? 1 : 0].join("|");
  const low = (x) => (x ? String(x).toLowerCase() : "");
  const sameScroll = (a, b) => !!a === !!b && (!a || (a.grid === b.grid && a.column === b.column && a.frames === b.frames));
  const sameLoc = (a, b) => key(a) === key(b) && low(a.photo) === low(b.photo) && low(a.develop) === low(b.develop) && sameScroll(a.scroll, b.scroll);

  const empty = () => ({ list: [], at: -1 });

  /// The location the cursor is on, or null.
  const current = (h) => (h.at >= 0 ? h.list[h.at] : null);

  const push = (h, loc) => {
    const cur = current(h);
    if (cur && key(cur) === key(loc)) {
      const next = Object.assign({}, loc, { scroll: loc.scroll || cur.scroll });
      if (sameLoc(cur, next)) return h;
      const list = h.list.slice();
      list[h.at] = next;
      return { list, at: h.at };
    }
    let list = h.list.slice(0, h.at + 1);
    list.push(loc);
    if (list.length > MAX) list = list.slice(list.length - MAX);
    return { list, at: list.length - 1 };
  };

  /// The cursor's own entry takes the scroll it is being left with.
  const leave = (h, scroll) => {
    const cur = current(h);
    if (!cur || !scroll || sameScroll(cur.scroll, scroll)) return h;
    const list = h.list.slice();
    list[h.at] = Object.assign({}, cur, { scroll });
    return { list, at: h.at };
  };

  /// The cursor's entry is replaced by `loc`: what a Back or Forward really put on screen.
  const settle = (h, loc) => {
    const cur = current(h);
    if (!cur) return push(h, loc);
    if (sameLoc(cur, loc)) return h;
    const list = h.list.slice();
    list[h.at] = loc;
    return { list, at: h.at };
  };

  const step = (h, dir, alive) => {
    for (let i = h.at + dir; i >= 0 && i < h.list.length; i += dir) {
      if (!alive || alive(h.list[i])) return { history: { list: h.list, at: i }, loc: h.list[i] };
    }
    return null;
  };
  const back = (h, alive) => step(h, -1, alive);
  const forward = (h, alive) => step(h, 1, alive);

  S.history = { empty, push, settle, leave, back, forward, current, key, MAX };
  if (typeof module !== "undefined" && module.exports) module.exports = S;
})(typeof window !== "undefined" ? window : globalThis);
