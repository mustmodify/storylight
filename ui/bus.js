// Storylight UI — the frontend end of the message bus (storylight_bus).
//
// The Rust bus is a broadcast/subscribe transport; this is the JS half. It
// listens on the single Tauri event the backend bridge emits (`bus://message`,
// carrying every backend-origin message) and fans each one out to JS
// subscribers by topic. It also lets the UI publish onto the bus, both to Rust
// subscribers (over the `bus_publish` command) and to other JS subscribers
// (dispatched locally, so a publisher hears its own message without a round
// trip).
//
// Semantics mirror the Rust side exactly:
//   - Broadcast: every matching subscriber gets every message.
//   - Alive only: there is no history or replay. `Bus.on` hears what is
//     published after it is called, nothing before.
//   - Topics are `/`-delimited and hierarchical; a subscriber matches by
//     prefix. `Bus.on("scan/", cb)` takes the whole scan family; `Bus.on("",
//     cb)` takes everything; `Bus.on("scan/done", cb)` takes just that topic.
//
// Loaded before main.js/library.js/develop.js so they can use `window.Bus`.
(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  // { prefix, cb } records. A plain array — the count is tiny (a handful of
  // subsystems), so linear dispatch is free and keeps this readable.
  const subs = [];

  // Deliver one message to every subscriber whose prefix matches its topic. A
  // throwing subscriber must not stop delivery to the others (mirrors the Rust
  // dispatcher's catch around each callback).
  function dispatch(msg) {
    if (!msg || typeof msg.topic !== "string") return;
    for (const s of subs.slice()) {
      if (msg.topic.startsWith(s.prefix)) {
        try {
          s.cb(msg.payload, msg);
        } catch (e) {
          console.error(`Bus subscriber for "${s.prefix}" threw:`, e);
        }
      }
    }
  }

  // The one listener for the whole bus: every backend-origin message arrives
  // here as a `bus://message` event and is dispatched to JS subscribers.
  listen("bus://message", (ev) => dispatch(ev.payload));

  window.Bus = {
    /// Subscribe to every message whose topic starts with `prefix`. `cb` is
    /// called `(payload, message)`. Returns an unsubscribe function.
    on(prefix, cb) {
      const rec = { prefix: String(prefix), cb };
      subs.push(rec);
      return () => {
        const i = subs.indexOf(rec);
        if (i >= 0) subs.splice(i, 1);
      };
    },

    /// Publish a message onto the bus. It reaches Rust subscribers (over the
    /// `bus_publish` command) and, immediately and locally, other JS
    /// subscribers. Fire-and-forget: publishing never blocks the UI and a
    /// failed command is swallowed (the bus is a live signal, not a request).
    publish(topic, payload = null) {
      // Local JS subscribers first, synchronously — the frontend hears its own
      // message without waiting on the round trip, and the backend bridge will
      // not echo a frontend-origin message back to us.
      dispatch({ topic: String(topic), payload, origin: "frontend" });
      try {
        invoke("bus_publish", { topic: String(topic), payload });
      } catch (_) {
        /* the UI must never throw on a publish */
      }
    },
  };
})();
