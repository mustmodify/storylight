// How the collection grid and the open stack are ordered (#593). Plain data and pure
// functions: nothing here touches the page or the catalog, so ui-smoke can call every one
// of them. The sort only decides what order a list is drawn in; it never writes: the order
// the catalog keeps is the hand order, and dragging a stack is what changes it.
//
//   time    shoot time: a stack by its earliest frame, a frame by its own.
//   hand    the stored order, as given.
//   rating  stacks: a score, +3 per pick, +1 per unflagged, -1 per reject, best first.
//           frames: the quality ranking the caller passes in (best first).
//   flag    picked, then unflagged, then rejected; shoot time inside each.
//
// A tie is always broken by shoot time, then by the order the list came in.

const SORT_KEYS = [
  { key: "time", label: "Shoot time" },
  { key: "hand", label: "Hand-sorted" },
  { key: "rating", label: "Rating" },
  { key: "flag", label: "Flag" },
];
/// What a screen opens sorted by: the collection by shoot time, a stack picks first.
const SORT_DEFAULTS = { collection: "time", stack: "flag" };

/// 0 for a pick, 1 for a keep, 2 for an undecided frame, 3 for a reject: the order flags sort in (#1073).
const flagRank = (flag) => (flag === 1 ? 0 : flag === 2 ? 1 : flag === -1 ? 3 : 2);
/// What a frame adds to its stack's rating.
const flagScore = (flag) => (flag === 1 ? 3 : flag === 2 ? 2 : flag === -1 ? -1 : 1);

/// Compare two frames' shoot times: the capture stamp, then the file's own time.
function sortCompareTime(a, b) {
  const x = a.captured || "";
  const y = b.captured || "";
  if (x !== y) return x < y ? -1 : 1;
  return (a.epoch || 0) - (b.epoch || 0);
}

/// A stack's shoot time: its earliest frame (null when it has none).
function stackTime(stack) {
  let first = null;
  for (const f of stack.frames || []) if (!first || sortCompareTime(f, first) < 0) first = f;
  return first;
}
const compareStackTime = (a, b) => {
  const x = stackTime(a);
  const y = stackTime(b);
  return x && y ? sortCompareTime(x, y) : x ? -1 : y ? 1 : 0;
};

/// A stack's rating: the sum of its frames' flag scores.
function stackScore(stack, flagOf) {
  return (stack.frames || []).reduce((n, f) => n + flagScore(flagOf(f.path)), 0);
}

/// A stack's best flag, as a rank: any pick -> 0, else any keep -> 1, else any undecided -> 2, else 3.
function stackFlagRank(stack, flagOf) {
  let best = 3;
  for (const f of stack.frames || []) best = Math.min(best, flagRank(flagOf(f.path)));
  return best;
}

/// `items` ordered by `cmp`, ties kept in the order they came in. A new array.
function sortedBy(items, cmp) {
  return items
    .map((item, i) => ({ item, i }))
    .sort((a, b) => cmp(a.item, b.item) || a.i - b.i)
    .map((x) => x.item);
}

/// The collection's stacks in the order `key` asks for. `flagOf(path)` gives a frame's flag
/// (1, -1 or 0). The input is not changed.
function sortStacks(stacks, key, flagOf) {
  if (key === "hand") return stacks.slice();
  if (key === "rating") {
    return sortedBy(stacks, (a, b) => stackScore(b, flagOf) - stackScore(a, flagOf) || compareStackTime(a, b));
  }
  if (key === "flag") {
    return sortedBy(stacks, (a, b) => stackFlagRank(a, flagOf) - stackFlagRank(b, flagOf) || compareStackTime(a, b));
  }
  return sortedBy(stacks, compareStackTime);
}

/// The order a drag starts from when the collection is not shown in hand order (#620): `list` is the stored hand order and `shown` the
/// stacks the screen draws, in the order it draws them (sorted by time, rating or flag, a flag filter possibly hiding some). The stacks
/// on screen are laid into the slots they hold in `list`, in the order they are shown; a stack that is not shown (a filter hid it)
/// keeps its slot. So the order a drop is applied to is the one the user is looking at, and no other stack moves on screen. Pure;
/// `list` is not changed; the result holds the stacks of `list`, never the reduced copies a filter makes.
function adoptDisplayedOrder(list, shown) {
  const byKey = new Map(list.map((g) => [g.key, g]));
  const inOrder = shown.map((g) => byKey.get(g.key)).filter(Boolean);
  const slots = new Set(inOrder.map((g) => g.key));
  let k = 0;
  return list.map((g) => (slots.has(g.key) ? inOrder[k++] : g));
}

/// One stack's frames in the order `key` asks for. `flagOf` as above; `rankFrames(frames)`
/// gives the frames best-first for "rating" (the quality ranking, kept apart because it
/// needs the scores the page has). The input is not changed.
function sortFrames(frames, key, flagOf, rankFrames) {
  if (key === "hand") return frames.slice();
  if (key === "rating") return rankFrames ? rankFrames(frames).frames.slice() : sortedBy(frames, sortCompareTime);
  if (key === "flag") {
    return sortedBy(frames, (a, b) => flagRank(flagOf(a.path)) - flagRank(flagOf(b.path)) || sortCompareTime(a, b));
  }
  return sortedBy(frames, sortCompareTime);
}
