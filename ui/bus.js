// Storylight UI — the frontend end of the message bus (storylight_bus).
//
// The Rust bus carries broadcasts (facts) and requests (work with one receiver and
// a reply); this is the JS half. It
// listens on the single Tauri event the backend bridge emits (`bus://message`,
// carrying every backend-origin message) and fans each one out to JS
// subscribers by topic. It also lets the UI publish onto the bus, both to Rust
// subscribers (over the `bus_publish` command) and to other JS subscribers
// (dispatched locally, so a publisher hears its own message without a round
// trip).
//
// Semantics follow the Rust side, except for matching:
//   - Broadcast: every matching subscriber gets every message.
//   - Alive only: there is no history or replay. `Bus.on` hears what is
//     published after it is called, nothing before.
//   - Topics are `/`-delimited and hierarchical; `Bus.on` matches by prefix
//     only (Rust's `Filter` also has an exact match; this side has none).
//     `Bus.on("scan/", cb)` takes the whole scan family; `Bus.on("", cb)` takes
//     everything; `Bus.on("scan/done", cb)` takes `scan/done` and anything that
//     starts with it, so name the topic whole and check `msg.topic` when only
//     that one is wanted.
//
// Loaded before main.js/the Library's files/develop.js so they can use `window.Bus`.
(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  // { prefix, cb } records. A plain array — the count is tiny (a handful of
  // subsystems), so linear dispatch is free and keeps this readable.
  const subs = [];

  // Requests whose reply hasn't arrived, by request id. Nothing in Rust waits
  // for a reply: the receiver's `<topic>/done` or `<topic>/failed` arrives over
  // the bridge like any message (reply_to = the id) and settles the request
  // here. JW's order of preference, CONTRIBUTING 6b: direct message and
  // forget, nothing waiting or locked.
  const pending = new Map();
  // A reply this late is logged; this late, the request fails visibly.
  const REPLY_SLOW_MS = 10000;
  const REPLY_GIVE_UP_MS = 60000;
  // Requests given up on, by id -> { topic, sent }, so a reply that still
  // arrives is logged rather than dropped unseen. The receiver may well have
  // done the work; the change it announces refreshes the screen as usual.
  const givenUp = new Map();
  const GIVEN_UP_KEEP = 100;

  // A random (v4) UUID. Rust refuses any other id: it becomes the change's
  // message id. randomUUID exists only in a secure context, getRandomValues
  // everywhere.
  function newId() {
    if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
    const b = crypto.getRandomValues(new Uint8Array(16));
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    const h = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
    return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
  }

  function log(level, msg) {
    // A request nobody waits for (`Bus.send`, below, which is not defined yet when
    // the first line is logged). invoke rejects rather than throws; logging must
    // never surface an error.
    invoke("bus_request", { topic: "ui.log.add", payload: { level, msg }, id: newId() }).catch(() => {});
  }

  // -- command timing (dev mode; docs/design/command-timing.md) -------------
  //
  // One stamp format everywhere: unix seconds with fractions, microsecond
  // resolution (Date.now() is milliseconds). Each request this screen sends
  // keeps its own log events until it has painted, then sends them to Rust in
  // one `timing_report`; Rust merges them with the bus's half by id.
  const stampNow = () => (performance.timeOrigin + performance.now()) / 1000;
  const logEvents = new Map(); // request id -> [{ log_event, at }]
  // The last key press or drop, so a request it caused is stamped from the
  // input and not from the moment the handler got round to sending it.
  //
  // The clock starts when the browser made the event (its own timeStamp), not when this listener ran: a page that is
  // busy answers late, and that wait is the first thing a user feels (#762 O2b). `lastHandledAt` is when this listener
  // got it, the same moment Event Timing calls processingStart; it becomes the request's `input_handling` stamp, so the
  // tab shows "input delay" (initiated -> input_handling) apart from "send".
  const INPUT_WINDOW_S = 0.25;
  let lastInputAt = 0;
  let lastHandledAt = 0;
  const recentInput = () => (stampNow() - lastHandledAt <= INPUT_WINDOW_S ? lastInputAt : 0);
  // When the user last did anything (a key, a click, a scroll, a drop): the context of a measurement says how long they had been
  // idle before it (#762 O3). The newest 200, oldest first.
  const inputLog = [];
  const INPUT_LOG_KEEP = 200;
  const bornOf = (e, now) => (e && typeof e.timeStamp === "number" && e.timeStamp > 0 ? Math.min((performance.timeOrigin + e.timeStamp) / 1000, now) : now);
  for (const type of ["keydown", "pointerdown", "wheel", "drop"]) {
    window.addEventListener(
      type,
      (e) => {
        const now = stampNow();
        const born = bornOf(e, now);
        inputLog.push(born);
        if (inputLog.length > INPUT_LOG_KEEP) inputLog.shift();
        if (type === "keydown" || type === "drop") {
          lastInputAt = born;
          lastHandledAt = now;
        }
      },
      { capture: true, passive: true }
    );
  }
  // Seconds since the last input strictly before `at`; with none (the page has just loaded) since the page started.
  function idleBefore(at) {
    for (let i = inputLog.length - 1; i >= 0; i--) if (inputLog[i] < at - 1e-6) return Math.max(0, at - inputLog[i]);
    return Math.max(0, at - performance.timeOrigin / 1000);
  }
  // Where the window and the user were at `at` (unix seconds): focus and visibility are read now, which is within a second of the
  // measurement for everything that is reported.
  function contextAt(at) {
    return { focused: !!document.hasFocus(), visible: document.visibilityState === "visible", idle_s: idleBefore(at) };
  }
  const contexts = new Map(); // request id -> context
  const LOG_EVENTS_KEEP_MS = 10000; // a request nobody paints for is forgotten
  let timingOn = false;
  function logEvent(id, log_event, at = stampNow()) {
    const l = logEvents.get(id);
    if (l) l.push({ log_event, at });
  }

  // Settle the request a reply answers, if this message is one.
  function settle(msg) {
    if (!msg.reply_to) return;
    const late = givenUp.get(msg.reply_to);
    if (late && (msg.topic === `${late.topic}/done` || msg.topic === `${late.topic}/failed`)) {
      givenUp.delete(msg.reply_to);
      const s = Math.round((Date.now() - late.sent) / 1000);
      log("warn", `bus request ${late.topic} (${msg.reply_to}): late reply ${msg.topic} after ${s} s`);
      return;
    }
    const p = pending.get(msg.reply_to);
    if (!p) return;
    logEvent(msg.reply_to, "ui_received");
    if (msg.topic === `${p.topic}/done`) p.finish(true, msg.payload);
    else if (msg.topic === `${p.topic}/failed`) p.finish(false, (msg.payload && msg.payload.error) || "failed");
    // After the promise's own reactions (the caller's .then, queued first) ran;
    // then the next frame is the paint, for every request, so no screen has to
    // remember to ask.
    const id = msg.reply_to;
    queueMicrotask(() => {
      logEvent(id, "ui_synced");
      paintLog(id);
    });
  }

  // Deliver one message to every subscriber whose prefix matches its topic. A
  // throwing subscriber must not stop delivery to the others (mirrors the Rust
  // dispatcher's catch around each callback).
  function dispatch(msg) {
    if (!msg || typeof msg.topic !== "string") return;
    settle(msg);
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
  // The backend sends what is waiting as one array a frame at most (#761), in the order published; a lone message object is understood too.
  // A bucket (#945) is applied as ONE unit: its messages go to their subscribers in order, and whatever a subscriber asked for with
  // `Bus.afterBucket(fn)` (a repaint, a layout) runs once after the last of them, not once per message.
  let inBucket = false;
  const afterBucket = new Set();
  function runBucket(messages) {
    inBucket = true;
    try {
      for (const m of messages) dispatch(m);
    } finally {
      inBucket = false;
      const todo = [...afterBucket];
      afterBucket.clear();
      for (const fn of todo) {
        try {
          fn();
        } catch (e) {
          console.error("Bus afterBucket threw:", e);
        }
      }
    }
  }
  listen("bus://message", (ev) => {
    const p = ev.payload;
    if (Array.isArray(p)) runBucket(p);
    else runBucket([p]);
  });

  window.Bus = {
    /// The requests still waiting for an answer, read only: [{ topic, sent, id, giveUpMs }] (#970, the waiting card).
    pendingSnapshot() {
      return [...pending.entries()].map(([id, p]) => ({ topic: p.topic, sent: p.sent, id, giveUpMs: p.giveUpMs }));
    },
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

    /// Run `fn` once after the bucket being delivered now has reached all its subscribers (the same `fn` asked for by many messages runs once);
    /// outside a bucket, at once. For the repaint a message wants: ask for it here and a bucket of 300 messages paints once.
    afterBucket(fn) {
      if (inBucket) afterBucket.add(fn);
      else fn();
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
      // The UI must never surface an error from a publish.
      invoke("bus_publish", { topic: String(topic), payload }).catch(() => {});
    },

    /// Send a request nobody waits for (a log line, a recent-list entry): handed
    /// over in call order like `request`, but no promise, no timers and no
    /// answer to hear. Nothing is surfaced if the hand-over fails.
    send(topic, payload = null) {
      const id = newId();
      recordOutgoing(String(topic), payload, id);
      invoke("bus_request", { topic: String(topic), payload, id }).catch(() => {});
    },

    /// Send a request — work that must happen, done by the one receiver for
    /// `topic` (e.g. "photo.flag.set"). The request is handed over before this
    /// returns, in call order, so P then X on one frame lands as X. Nothing
    /// waits for the answer: the returned promise settles when the receiver's
    /// reply message arrives, with its payload, or rejects with its error. The
    /// caller may ignore it if it only needs the send to happen. No reply in
    /// 10 s is logged; none in 60 s rejects with "no reply yet" (the work may
    /// still finish, and a reply after that is logged). A row that takes minutes
    /// (the card delete) asks with `opts.giveUpMs`.
    request(topic, payload = null, opts = {}) {
      const t = String(topic);
      const id = newId();
      const sent = Date.now();
      recordOutgoing(t, payload, id);
      // `opts.initiated`: when the command was decided, if the caller knows. Else
      // the key press or drop that just happened (never a drag's start), else now.
      const fromInput = timingOn && !(opts && opts.initiated) ? recentInput() : 0;
      const initiatedAt = timingOn ? (opts && opts.initiated) || fromInput || stampNow() : undefined;
      if (timingOn) {
        logEvents.set(id, fromInput ? [{ log_event: "input_handling", at: lastHandledAt }] : []);
        contexts.set(id, contextAt(initiatedAt));
        setTimeout(() => {
          logEvents.delete(id);
          contexts.delete(id);
        }, LOG_EVENTS_KEEP_MS);
      }
      // Listening before the request exists, so even an instant reply is heard.
      const giveUpMs = (opts && opts.giveUpMs) || REPLY_GIVE_UP_MS;
      const settled = new Promise((resolve, reject) => {
        const slow = setTimeout(
          () => log("warn", `bus request ${t} (${id}): no reply after ${REPLY_SLOW_MS / 1000} s`),
          REPLY_SLOW_MS
        );
        const giveUp = setTimeout(() => {
          pending.delete(id);
          givenUp.set(id, { topic: t, sent });
          if (givenUp.size > GIVEN_UP_KEEP) givenUp.delete(givenUp.keys().next().value);
          log("error", `bus request ${t} (${id}): no reply after ${giveUpMs / 1000} s; giving up`);
          reject(`no reply to ${t} yet after ${giveUpMs / 1000} s; it may still finish`);
        }, giveUpMs);
        pending.set(id, {
          topic: t,
          sent,
          giveUpMs,
          finish(ok, value) {
            clearTimeout(slow);
            clearTimeout(giveUp);
            pending.delete(id);
            if (ok) {
              if (window.Places) window.Places.learn(value);
              resolve(value);
            }
            else reject(value);
          },
        });
      });
      const sentAt = timingOn ? stampNow() : undefined;
      invoke("bus_request", { topic: t, payload, id, initiatedAt, sentAt }).catch((e) => {
        const p = pending.get(id);
        if (p) p.finish(false, e);
      });
      // The message id, so a sender can tell the facts its own request caused
      // (their `by` is this id) from everyone else's.
      settled.id = id;
      return settled;
    },
  };

  // Command timing. `now()` stamps a moment in the one format. After a request's
  // reply is handled, the next frame's start and end are logged for it and its
  // log events go to Rust in one `timing_report`.
  function paintLog(id) {
    const l = logEvents.get(id);
    if (!timingOn || !l) return;
    requestAnimationFrame(() => {
      l.push({ log_event: "ui_paint_started", at: stampNow() });
      requestAnimationFrame(() => {
        l.push({ log_event: "ui_painted", at: stampNow() });
        logEvents.delete(id);
        const ctx = contexts.get(id);
        contexts.delete(id);
        invoke("timing_report", { report: { id, log_events: l, ctx } }).catch(() => {});
      });
    });
  }

  // -- long frames (every build; docs/design/observability.md O2a, #762, #763) ---
  //
  // A frame the page took over 50 ms to produce, from the browser's own long-animation-frame record: how long, how long it
  // blocked input, how much was rendering, and which scripts ran in it. Where that is not offered, a long task (duration
  // only). Watched in EVERY build now (#763: the flight recorder writes a trace when one is long, dev mode or not; the dev store keeps
  // them in dev mode only); batched, one report a second at most, and nothing is sent while no frame was long.
  const LONG_FRAME_FLUSH_MS = 1000;
  const LONG_FRAME_KEEP = 100;
  const SCRIPTS_KEPT = 5;
  let longObserver = null;
  let longFrames = [];
  let longFlush = 0;
  let inputObserver = null;
  let slowInputs = [];
  const fileOf = (u) => String(u || "").split("?")[0].split(/[\\/]/).pop();
  function scriptLabel(s) {
    const fn = s.fn || s.invoker || "(anonymous)";
    return s.source ? `${fn} (${s.source}${s.pos >= 0 ? ":" + s.pos : ""})` : fn;
  }
  function longFrameOf(e) {
    const at = (performance.timeOrigin + e.startTime) / 1000;
    if (e.entryType === "long-animation-frame") {
      const scripts = (e.scripts || [])
        .map((s) => ({
          invoker: s.invoker || "",
          fn: s.sourceFunctionName || "",
          source: fileOf(s.sourceURL),
          pos: typeof s.sourceCharPosition === "number" ? s.sourceCharPosition : -1,
          ms: Math.round(s.duration * 10) / 10,
          forced_ms: Math.round((s.forcedStyleAndLayoutDuration || 0) * 10) / 10,
        }))
        .sort((a, b) => b.ms - a.ms)
        .slice(0, SCRIPTS_KEPT);
      return {
        at,
        duration_ms: e.duration,
        blocking_ms: e.blockingDuration || 0,
        render_ms: e.renderStart > 0 ? Math.max(0, e.startTime + e.duration - e.renderStart) : 0,
        culprit: scripts.length ? scriptLabel(scripts[0]) : "(no script: style, layout or paint)",
        scripts,
        ctx: contextAt(at),
      };
    }
    return { at, duration_ms: e.duration, blocking_ms: Math.max(0, e.duration - 50), render_ms: 0, culprit: "(long task: the browser names no script)", scripts: [], ctx: contextAt(at) };
  }
  function flushLongFrames() {
    longFlush = 0;
    const frames = longFrames;
    longFrames = [];
    if (frames.length) invoke("long_frames_report", { frames }).catch(() => {});
    const inputs = slowInputs;
    slowInputs = [];
    if (inputs.length) invoke("inputs_report", { inputs }).catch(() => {});
  }
  // The interactions the browser says were slow to answer (Event Timing, over 16 ms): the wait before the page's handler began,
  // the handlers, and the whole time to the next paint. A key's down and up share an interactionId; the store keeps the larger
  // of each number, so reporting both is fine.
  function inputOf(e) {
    return {
      page: Math.round(performance.timeOrigin),
      interaction: e.interactionId,
      at: (performance.timeOrigin + e.startTime) / 1000,
      kind: e.name,
      delay_ms: e.processingStart - e.startTime,
      processing_ms: e.processingEnd - e.processingStart,
      duration_ms: e.duration,
      ctx: contextAt((performance.timeOrigin + e.startTime) / 1000),
    };
  }
  function startInputs() {
    if (inputObserver || typeof PerformanceObserver === "undefined") return;
    try {
      const o = new PerformanceObserver((list) => {
        for (const e of list.getEntries()) {
          if (e.interactionId > 0 && slowInputs.length < LONG_FRAME_KEEP) slowInputs.push(inputOf(e));
        }
        if (slowInputs.length && !longFlush) longFlush = setTimeout(flushLongFrames, LONG_FRAME_FLUSH_MS);
      });
      o.observe({ type: "event", durationThreshold: 16, buffered: true });
      inputObserver = o;
    } catch (e) {
      // this browser has no Event Timing
    }
  }
  function startLongFrames() {
    if (longObserver || typeof PerformanceObserver === "undefined") return;
    const take = (list) => {
      for (const e of list.getEntries()) {
        if (longFrames.length < LONG_FRAME_KEEP) longFrames.push(longFrameOf(e));
      }
      if (longFrames.length && !longFlush) longFlush = setTimeout(flushLongFrames, LONG_FRAME_FLUSH_MS);
    };
    for (const type of ["long-animation-frame", "longtask"]) {
      try {
        const o = new PerformanceObserver(take);
        o.observe({ type, buffered: true });
        longObserver = o;
        return;
      } catch (e) {
        // this browser does not offer that type; try the next
      }
    }
  }
  // Dev mode off: the slow inputs stop (they are the dev store's alone); the long frames go on, for the flight recorder.
  function stopInputs() {
    if (inputObserver) inputObserver.disconnect();
    inputObserver = null;
    slowInputs = [];
  }

  window.Bus.timing = {
    now: stampNow,
    // Watch the long frames again from scratch (the check that feeds the observer its own entries needs it; nothing else calls it).
    restartLongFrames() {
      if (longObserver) longObserver.disconnect();
      longObserver = null;
      startLongFrames();
    },
    get on() {
      return timingOn; // dev mode: whether timings are being taken (the store's dev warnings ask)
    },
    set on(v) {
      timingOn = !!v;
      if (timingOn) startInputs();
      else stopInputs();
    },
  };
  startLongFrames(); // every build: a long frame is what the flight recorder's trigger is for (#763)

  // -- the message-review panel (Ctrl+Shift+M) -----------------------------
  //
  // A reviewer for bus traffic. The bus keeps no history (alive only), so this
  // panel keeps its own bounded ring buffer of what it sees while subscribed —
  // which is the whole picture from the UI's seat: every backend message is
  // bridged here, and every frontend message is dispatched here locally. It
  // subscribes at load (so nothing published after startup is missed) but only
  // builds its DOM the first time you open it.
  const CAP = 500;
  // Only the newest KEEP_PAYLOADS records keep their payload, and nothing is turned into text
  // until the panel is open: a stack reply of a 1800-frame collection is 0.4 MB of JSON and
  // 0.5 ms to stringify, and 500 of them held 198 MB (SHL-28, #376). An older record keeps its
  // header (time, origin, topic, id) and loses the payload. A kept payload is a reference, so the
  // panel shows it as it is when it is read, which is what a sender that edits it afterwards left.
  const KEEP_PAYLOADS = 50;
  // A payload's text is cut here when it is shown; the panel is for reading, not for diffing.
  const MAX_TEXT = 20000;
  const buffer = [];
  let panel = null;
  let listEl = null;
  let countEl = null;
  let filterEl = null;
  let isOpen = false;

  // A request the UI sends goes to its receiver over `bus_request`, which the bridge does
  // not echo back, so the panel records it here (its reply comes back as a backend row
  // whose `reply_to` is this id).
  function recordOutgoing(topic, payload, id) {
    addRecord({ t: Date.now(), topic, origin: "frontend", payload, id });
  }

  function payloadText(payload) {
    try {
      return payload == null ? "null" : JSON.stringify(payload);
    } catch (_) {
      return String(payload);
    }
  }

  /// A record's payload as text, made the first time it is needed and kept; "" for one whose
  /// payload was let go.
  function textOf(rec) {
    if (rec.payloadStr === undefined) {
      if (!("payload" in rec)) return "";
      let text = payloadText(rec.payload);
      if (text.length > MAX_TEXT) text = `${text.slice(0, MAX_TEXT)}… (${text.length - MAX_TEXT} more characters)`;
      rec.payloadStr = text;
      delete rec.payload;
    }
    return rec.payloadStr;
  }

  function fmtTime(ms) {
    const d = new Date(ms);
    const p = (n, w = 2) => String(n).padStart(w, "0");
    return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`;
  }

  function matches(rec, q) {
    if (!q) return true;
    q = q.toLowerCase();
    return rec.topic.toLowerCase().includes(q) || rec.origin.includes(q) || textOf(rec).toLowerCase().includes(q);
  }

  // One row element for a record. Built with textContent throughout — a payload
  // can contain arbitrary strings and must never be interpreted as HTML.
  function rowEl(rec) {
    const row = document.createElement("div");
    row.className = "bus-row";
    const time = document.createElement("span");
    time.className = "bus-time";
    time.textContent = fmtTime(rec.t);
    const origin = document.createElement("span");
    origin.className = `bus-origin bus-origin-${rec.origin}`;
    origin.textContent = rec.origin === "backend" ? "◀ be" : "fe ▶";
    const topic = document.createElement("span");
    topic.className = "bus-topic";
    topic.textContent = rec.topic;
    const head = document.createElement("div");
    head.className = "bus-head";
    head.append(time, origin, topic);
    // A request's id, or the id of the request a reply answers.
    const ref = rec.id ? rec.id : rec.replyTo ? `↩ ${rec.replyTo}` : "";
    if (ref) {
      const idEl = document.createElement("span");
      idEl.className = "bus-id";
      idEl.textContent = String(ref).slice(0, rec.id ? 8 : 10);
      idEl.title = String(ref);
      head.append(idEl);
    }
    row.append(head);
    const text = textOf(rec);
    if (text && text !== "null") {
      const body = document.createElement("div");
      body.className = "bus-payload";
      body.textContent = text;
      row.append(body);
    }
    return row;
  }

  function renderAll() {
    if (!listEl) return;
    const q = filterEl ? filterEl.value.trim() : "";
    listEl.textContent = "";
    // Newest first — the latest message is always visible without scrolling.
    for (let i = buffer.length - 1; i >= 0; i--) {
      if (matches(buffer[i], q)) listEl.append(rowEl(buffer[i]));
    }
    if (countEl) countEl.textContent = `${buffer.length}`;
  }

  function addRecord(rec) {
    buffer.push(rec);
    if (buffer.length > CAP) buffer.shift();
    // The record that just fell out of the newest KEEP_PAYLOADS lets its payload go, unless the
    // panel already made its text.
    const old = buffer[buffer.length - 1 - KEEP_PAYLOADS];
    if (old && old.payloadStr === undefined) delete old.payload;
    if (!isOpen || !listEl) return;
    if (countEl) countEl.textContent = `${buffer.length}`;
    const q = filterEl ? filterEl.value.trim() : "";
    if (matches(rec, q)) {
      listEl.prepend(rowEl(rec));
      while (listEl.childElementCount > CAP) listEl.lastElementChild.remove();
    }
  }

  function build() {
    const style = document.createElement("style");
    style.textContent = `
      #bus-log { position: fixed; top: 0; right: 0; width: 440px; max-width: 100vw;
        height: 100vh; z-index: 2147483000; display: flex; flex-direction: column;
        background: #141417; color: #d7d7db; border-left: 1px solid #2a2a2e;
        box-shadow: -8px 0 24px rgba(0,0,0,.45);
        font: 12px/1.5 ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
      /* The id selector's display:flex above outranks the browser's default
         [hidden]{display:none}, so the panel would never hide — the X, Esc and
         the toggle all set .hidden but nothing happened. Restore it at matching
         specificity. */
      #bus-log[hidden] { display: none; }
      #bus-log header { display: flex; align-items: center; gap: 8px; padding: 8px 10px;
        border-bottom: 1px solid #2a2a2e; background: #1b1b1f; flex: 0 0 auto; }
      #bus-log header .bus-title { font-weight: 600; color: #eee; }
      #bus-log header .bus-count { color: #888; }
      #bus-log header input { flex: 1 1 auto; min-width: 0; background: #0f0f11;
        border: 1px solid #2f2f34; color: #ddd; border-radius: 4px; padding: 3px 6px;
        font: inherit; }
      #bus-log header button { background: #2a2a30; border: 1px solid #3a3a42;
        color: #ccc; border-radius: 4px; padding: 3px 8px; cursor: pointer; font: inherit; }
      #bus-log header button:hover { background: #34343c; }
      #bus-log .bus-list { flex: 1 1 auto; overflow-y: auto; padding: 4px 0; }
      #bus-log .bus-row { padding: 3px 10px; border-bottom: 1px solid #202024; }
      #bus-log .bus-head { display: flex; align-items: baseline; gap: 8px; }
      #bus-log .bus-time { color: #6a6a70; flex: 0 0 auto; }
      #bus-log .bus-origin { flex: 0 0 auto; font-size: 10px; letter-spacing: .3px;
        border-radius: 3px; padding: 0 4px; }
      #bus-log .bus-origin-backend { color: #7fd08a; background: #16241a; }
      #bus-log .bus-origin-frontend { color: #e0b45a; background: #241f14; }
      #bus-log .bus-topic { color: #8fbcff; font-weight: 600; word-break: break-all; }
      #bus-log .bus-payload { color: #9a9aa2; white-space: pre-wrap; word-break: break-word;
        margin: 2px 0 0 0; }
      #bus-log .bus-empty { color: #666; padding: 16px 10px; }
    `;
    document.head.append(style);

    panel = document.createElement("div");
    panel.id = "bus-log";
    panel.hidden = true;

    const header = document.createElement("header");
    const title = document.createElement("span");
    title.className = "bus-title";
    title.textContent = "Messages";
    countEl = document.createElement("span");
    countEl.className = "bus-count";
    countEl.textContent = "0";
    filterEl = document.createElement("input");
    filterEl.type = "text";
    filterEl.placeholder = "filter (topic / origin / payload)";
    filterEl.addEventListener("input", renderAll);
    const clearBtn = document.createElement("button");
    clearBtn.className = "btn small";
    clearBtn.textContent = "Clear";
    clearBtn.title = "Clear the buffer";
    clearBtn.addEventListener("click", () => {
      buffer.length = 0;
      renderAll();
    });
    const closeBtn = document.createElement("button");
    closeBtn.className = "btn small";
    closeBtn.textContent = "✕";
    closeBtn.title = "Close (Ctrl+Shift+M)";
    closeBtn.addEventListener("click", closePanel);
    header.append(title, countEl, filterEl, clearBtn, closeBtn);

    listEl = document.createElement("div");
    listEl.className = "bus-list";

    panel.append(header, listEl);
    document.body.append(panel);
  }

  function openPanel() {
    if (!panel) build();
    panel.hidden = false;
    isOpen = true;
    // Over Develop the native photo covers every DOM overlay: move it aside, as the
    // Tasks panel does (ui/main.js).
    if (typeof suspendViewportForOverlay === "function") suspendViewportForOverlay(true, "messages", panel);
    renderAll();
    if (filterEl) filterEl.focus();
  }

  function closePanel() {
    if (panel) panel.hidden = true;
    isOpen = false;
    if (typeof suspendViewportForOverlay === "function") suspendViewportForOverlay(false, "messages");
  }

  function toggle() {
    if (isOpen) closePanel();
    else openPanel();
  }

  // Buffer everything from load; matching the Rust `Filter::All`.
  window.Bus.on("", (payload, msg) => {
    addRecord({ t: Date.now(), topic: msg.topic, origin: msg.origin, payload, replyTo: msg.reply_to || undefined });
  });

  document.addEventListener("keydown", (e) => {
    if (e.ctrlKey && e.shiftKey && e.code === "KeyM") {
      e.preventDefault();
      toggle();
    } else if (e.key === "Escape" && isOpen) {
      // The panel takes this Escape: it must not also leave Develop or close another overlay.
      e.preventDefault();
      e.stopImmediatePropagation();
      closePanel();
    }
  });

  // Expose for console use / a future menu item.
  window.Bus.showMessages = openPanel;

  // The page's pulse (#945): once a second, so the backend knows the page is answering. When it is not for 4 s the bridge holds what it would
  // send (bus_bridge.rs) instead of piling more on a window that cannot take it. A hidden window's timer slows to once a second at worst.
  setInterval(() => { try { window.Bus.publish("ui.heartbeat"); } catch (e) {} }, 1000);

  // A task that kept the page's thread busy for over LONGTASK_MS is a `ui.longtask` event with its length (#945: the next freeze names itself). At most
  // one a second, so a stall does not add to itself.
  const LONGTASK_MS = 200;
  const FREEZE_MS = 2000;
  let lastLongTask = 0;
  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) {
        // A stall of 2 s or more is also a freeze: said to the backend when it ends, for the pill's hover text and the Tasks panel (#960).
        if (e.duration >= FREEZE_MS) { try { window.Bus.publish("ui.freeze", freezeReport(e)); } catch (_) {} } // (freezeReport: dialogs.js, which says if a dialog was open, #1013)
        if (e.duration < LONGTASK_MS || performance.now() - lastLongTask < 1000) continue;
        lastLongTask = performance.now();
        try { if (typeof EvLog !== "undefined") EvLog.event("ui.longtask", { ms: Math.round(e.duration), extra: { start: Math.round(e.startTime), name: e.name, dialog: dialogOverlaps(e.startTime, e.startTime + e.duration) } }); } catch (_) {}
      }
    }).observe({ type: "longtask", buffered: false });
  } catch (e) {
    // this webview has no long-task entries: no event, no harm
  }
})();
