// The page's store (docs/design/view-state.md 3.1): the one place the page makes the store from ui/state/state.js and hands it
// to the rest of the UI as `SL`. This is the only file in ui/state/ that touches the page (requestAnimationFrame, performance);
// the others run in Node as well, and tools/state-test/run.js does not load this one.
//
//   SL.dispatch({ type, ... })      the only way to change view or data
//   SL.render(fn)                   fn(next, prev) runs once per frame in which something changed
//   SL.flagOf(path)                 1 pick, -1 reject, 0 none
//   SL.actionLog                    the dev action log: the last 500 dispatches { type, ms, frame }
//   SL.flagProxy                    the old `flagMap` object as a view over the store, kept so existing code and checks that read
//                                   or write flags by key keep working until the loose variable is deleted (step VS8)
(function () {
  "use strict";
  // ui-smoke runs a draw at the end of each dispatch (its checks read the screen right after a key press); the app waits for the
  // frame.
  const sync = !!window.__SL_SYNC_DRAW;
  const actionLog = [];
  const SL = SLState.createStore({
    schedule: sync ? (fn) => fn() : (fn) => requestAnimationFrame(fn),
    now: () => performance.now(),
    onLog: (row) => {
      actionLog.push(row);
      if (actionLog.length > 500) actionLog.shift();
    },
  });
  SL.actionLog = actionLog;
  SL.sync = sync;

  const photos = () => SL.getState().data.photos;
  SL.flagOf = (path) => (photos()[SLState.keyOf(path)] || {}).flag || 0;

  const flagAt = (k) => (typeof k === "string" ? (photos()[k] || {}).flag || undefined : undefined);
  const setFlag = (k, v) => {
    SL.dispatch({ type: "fact/photo.flag.changed", changes: [{ path: k, after: v || 0 }] }, { silent: true }); // a write through the old object paints nothing, as before
    return true;
  };
  SL.flagProxy = new Proxy(
    {},
    {
      get: (_, k) => flagAt(k),
      set: (_, k, v) => setFlag(k, v),
      deleteProperty: (_, k) => setFlag(k, 0),
      has: (_, k) => flagAt(k) !== undefined,
      ownKeys: () => Object.keys(photos()).filter((k) => photos()[k].flag),
      getOwnPropertyDescriptor: (_, k) => (flagAt(k) === undefined ? undefined : { value: flagAt(k), enumerable: true, configurable: true, writable: true }),
    }
  );

  window.SL = SL;
})();
