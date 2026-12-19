// The name to show for a photo, read from what the backend said (#1070 A3, Tech Lead 4596). The page never splits, joins or restyles a path. A row the page already
// holds (a frame in the stacks table of the page state: `path` + `filename`, the photo row's leaf; a collection row's `leaf`) is read first; a key nobody described answers with the key itself, never a guess from its
// slashes, and is recorded in `missed()` so the smoke run can fail on a screen that shows one. Nothing is cached here and nothing is walked: the page state is the cache,
// keyed by the stored key. tools/ui-smoke/place-scan.js keeps every slash rule out of the page, this file included.
(function () {
  const missed = new Set();
  window.Places = {
    /// The leaf to show for a key.
    leaf(key) {
      const k = String(key == null ? "" : key);
      const row = window.SL && SL.frameOfPath ? SL.frameOfPath(k) : null;
      if (row && row.filename) return row.filename;
      const coll = window.SL && SL.collectionOfPath ? SL.collectionOfPath(k) : null;
      if (coll && coll.leaf) return coll.leaf;
      if (k) missed.add(k);
      return k;
    },
    /// The keys that were asked for and nobody described.
    missed: () => [...missed],
    _clear: () => missed.clear(),
  };
})();
