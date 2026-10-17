// The store (docs/design/view-state.md 3.1, 3.3): the two objects, `dispatch`, and a frame scheduler that draws once per frame.
//
//   const store = SLState.createStore({ schedule, now, onLog });
//   store.dispatch({ type: "library.stack.open", key: "s3" });  // the ONLY way to change view or data
//   store.render(function (next, prev) { if (next.view.library === prev.view.library) return; ... });
//
// `dispatch` applies the type's transformation (ui/state/transforms.js), then reconcile (reconcile.js), and marks the frame dirty;
// however many dispatches arrive in a frame, the renderers run once, with the state of the end of it and the state they last drew.
// `schedule(fn)` is requestAnimationFrame in the page and a stub in the tests; `onLog(row)` receives { type, ms, frame } for every
// dispatch, which is how the dev action log reaches the timing store. No DOM, no bus in this file: it is plumbing only.
(function (root) {
  "use strict";
  const S = root.SLState || (root.SLState = {});

  S.createStore = function createStore(opts) {
    const o = opts || {};
    const schedule = o.schedule || ((fn) => setTimeout(fn, 16));
    const now = o.now || (() => Date.now());
    let state = S.initial();
    let drawn = state; // what the renderers last drew
    let queued = false;
    let frame = 0;
    const renderers = [];

    const draw = () => {
      queued = false;
      if (state === drawn) return; // flushed already: nothing is waiting
      frame++;
      const next = state;
      const prev = drawn;
      drawn = next; // set first: a dispatch from inside a renderer lands in the next frame
      for (const r of renderers) r(next, prev, frame);
    };

    return {
      getState: () => state,
      /// The state the renderers last drew (for tests and the dev log).
      drawn: () => drawn,
      frame: () => frame,
      /// `opts.silent`: apply the change without drawing it (the renderers never hear of it): for fixtures and checks that set a state
      /// up, as the old loose variables could be written without anything repainting.
      dispatch(action, dopts) {
        const fn = action && S.transforms[action.type];
        if (!fn) throw new Error(`no transformation called ${action && action.type}`);
        const t0 = now();
        const out = fn(state.view, state.data, action);
        // A silent dispatch is the old way of writing a loose variable: it changes what it says and nothing else, so reconcile (which
        // moves the view to follow the data) does not run for it.
        const view = dopts && dopts.silent ? out.view : S.reconcile(out.view, out.data, state.data);
        if (view !== state.view || out.data !== state.data) state = { view, data: out.data };
        if (o.onLog) o.onLog({ type: action.type, ms: now() - t0, frame });
        if (dopts && dopts.silent) {
          drawn = state;
          return state;
        }
        if (state !== drawn && !queued) {
          queued = true;
          schedule(draw);
        }
        return state;
      },
      /// Draw now what is waiting, instead of at the next frame: for code that must read the screen right after it changed it
      /// (showing a view and then measuring it). The scheduled frame then finds nothing to do.
      flush() {
        if (state !== drawn) draw();
      },
      /// Register a renderer: called with (next, prev, frame) once per frame in which anything changed.
      render(fn) {
        renderers.push(fn);
        return () => renderers.splice(renderers.indexOf(fn), 1);
      },
    };
  };

  if (typeof module !== "undefined" && module.exports) module.exports = S;
})(typeof window !== "undefined" ? window : globalThis);
