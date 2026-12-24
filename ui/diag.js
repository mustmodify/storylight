// Dev-mode diagnostics (#1099; JW 2026-12-19: "can we get some logs in the future that will help you troubleshoot similar issues? Only in dev of course").
// After a "locked up" report the event log should say: did the input arrive, what did it hit, was a screen change asked for, did it happen or what was it
// waiting for. With developer mode off NOTHING here runs: no listener is attached, no function is wrapped, nothing is sampled (`Diag.set(false)`).
//
// What reaches the log (JW shares his logs): never a text, a title, a label, an href, a data-* other than data-act, a path, a file name or a collection
// name. An element is its id, its data-act, or its tag and classes; a request is its topic and age; a key typed into a text field is "char".

const Diag = (() => {
  const RATE_MS = 1000;
  const PER_SECOND = 10; // input lines a second; a wheel is one a second
  const KEPT = 50;
  const NAME = /^[A-Za-z][A-Za-z0-9_-]{0,40}$/; // a plain id, data-act or class: anything else is not written
  // The functions that change the screen: each asks, and `showView` (wrapped too) says it happened.
  const OPENERS = { showHome: "home", showLibrary: "library", enterCollection: "library", libraryOpenCollection: "library", openInDevelop: "develop",
    openSettings: "settings", openExportScreen: "export", hdrOpen: "hdr", navGoto: null };

  let on = false;
  let stuckMs = 3000; // a screen change still not made after this long is written with what it waits on
  let undo = []; // what `set(false)` takes back
  let ring = []; // the last KEPT lines: what a mark writes
  let stamps = []; // when the input lines of the last second were written
  let wheelAt = -Infinity;
  let skipped = 0;
  let lastInput = "";
  let health = null;
  const asks = new Set(); // screen changes asked for and not yet settled

  const now = () => performance.now();

  function line(ev, extra, ms) {
    ring.push({ t: Date.now(), ev, ...extra, ...(ms === undefined ? {} : { ms: Math.round(ms) }) });
    if (ring.length > KEPT) ring.shift();
    EvLog.event(ev, { ms, extra });
  }

  /// An element as the log may name it.
  function describe(el) {
    if (!el || !el.tagName) return "window";
    if (el.id && NAME.test(el.id)) return `#${el.id}`;
    const act = el.getAttribute && el.getAttribute("data-act");
    const tag = el.tagName.toLowerCase();
    if (act && NAME.test(act)) return `${tag}[data-act=${act}]`;
    return [tag, ...[...(el.classList || [])].filter((c) => NAME.test(c)).slice(0, 4)].join(".");
  }
  /// The element, and the nearest one around it that has a name of its own.
  function place(el) {
    const own = describe(el);
    const near = el && el.parentElement && el.parentElement.closest("[id], [data-act]");
    return near && !own.startsWith("#") && !own.includes("[data-act=") ? { el: own, in: describe(near) } : { el: own };
  }
  const typing = (el) => !!el && (el.isContentEditable || el.tagName === "TEXTAREA" || (el.tagName === "INPUT" && !["checkbox", "radio", "range", "button"].includes(el.type)));
  function keyName(e) {
    if (e.key.length === 1 && typing(e.target) && !e.ctrlKey && !e.metaKey) return "char"; // what is typed stays the user's
    const mods = (e.ctrlKey || e.metaKey ? "ctrl+" : "") + (e.altKey ? "alt+" : "") + (e.shiftKey ? "shift+" : "");
    return mods + (e.key === " " ? "Space" : e.key);
  }

  /// Whether one more input line may be written now.
  function allowed(type, t) {
    if (type === "wheel") {
      if (t - wheelAt < RATE_MS) return false;
      wheelAt = t;
    }
    stamps = stamps.filter((s) => t - s < RATE_MS);
    if (stamps.length >= PER_SECOND) return false;
    stamps.push(t);
    return true;
  }

  function input(e) {
    const t = now();
    const what = { type: e.type, ...place(e.target) };
    if (e.type === "keydown") what.key = keyName(e);
    lastInput = `${what.type} ${what.key || what.el}`;
    if (!allowed(e.type, t)) {
      skipped++;
      return;
    }
    if (skipped) {
      what.skipped = skipped;
      skipped = 0;
    }
    // `ms` is the time until a timer of no delay runs: that is after the whole dispatch, so it covers every handler of this input, the bubbling ones
    // included (and one that stopped it half way). Unlike a frame it also runs when the window is not being drawn.
    setTimeout(() => line("diag.input", what, now() - t), 0);
  }

  /// The requests still waiting, as topic and age: never what they carry.
  const pending = () => (window.Bus && Bus.pendingSnapshot ? Bus.pendingSnapshot().map((p) => ({ topic: p.topic, age_ms: Date.now() - p.sent })) : []);

  function asked(to) {
    const a = { from: activeViewName(), to, by: lastInput, t: now() };
    a.timer = setTimeout(() => line("diag.nav.waiting", { from: a.from, to: a.to, by: a.by, pending: pending() }, now() - a.t), stuckMs);
    asks.add(a);
    return a;
  }
  function settle(a, outcome, why) {
    if (!asks.delete(a)) return;
    clearTimeout(a.timer);
    line(`diag.nav.${outcome}`, { from: a.from, to: a.to, by: a.by, ...(why ? { why } : {}) }, now() - a.t);
  }
  /// The screen changed: every ask for it has happened; an ask for another screen is still out.
  function shown(name, from) {
    const mine = [...asks].filter((a) => a.to === name || a.to === null);
    if (!mine.length) line("diag.nav.done", { from, to: name, by: lastInput }, 0);
    for (const a of mine) {
      a.to = name;
      settle(a, "done");
    }
  }

  /// Wrap a function of the page (a top-level `function` is a property of window, so every call goes through the wrapper); `undo` puts it back.
  function wrap(name, make) {
    const real = window[name];
    if (typeof real !== "function") return;
    const wrapped = make(real);
    window[name] = wrapped;
    undo.push(() => {
      if (window[name] === wrapped) window[name] = real;
    });
  }
  function opener(to) {
    return (real) =>
      function (...args) {
        const a = asked(to === null ? (args[0] && args[0].screen) || null : to);
        let r;
        try {
          r = real.apply(this, args);
        } catch (e) {
          settle(a, "refused", "error");
          throw e;
        }
        // one that comes back without the screen having changed was refused (why is not written: an error's words can hold a path)
        Promise.resolve(r).then(
          () => settle(a, activeViewName() === a.to ? "done" : "refused", activeViewName() === a.to ? "" : "returned without changing screen"),
          () => settle(a, "refused", "error"),
        );
        return r;
      };
  }

  /// Is something lying over the screen: the open dialogs, and what is under the middle of the window.
  function overlays() {
    const open = [...document.querySelectorAll('dialog[open], [role="dialog"], [aria-modal="true"]')].filter((el) => el.getClientRects().length);
    return { open: open.slice(0, 8).map(describe), middle: place(document.elementFromPoint(window.innerWidth / 2, window.innerHeight / 2)) };
  }

  /// "Mark a freeze in the log" (the key or the command): one line with what is on screen and what is out.
  function mark(by) {
    if (!on) return false;
    const events = ring.slice();
    const what = {
      by,
      screen: activeViewName(),
      photo_open: !!currentDevelopPath && activeViewName() === "develop",
      ...overlays(),
      pending: pending(),
      asked: [...asks].map((a) => ({ from: a.from, to: a.to, age_ms: Math.round(now() - a.t) })),
      health,
      events,
    };
    const t = now();
    // the page's lag: how long a timer of no delay takes to run
    setTimeout(() => {
      EvLog.event("diag.freeze.mark", { ms: now() - t, extra: what });
      StatusModel.news("Marked in the log");
    }, 0);
    return true;
  }

  function markKey(e) {
    if (e.repeat || keyAction(e) !== "markFreeze") return;
    e.preventDefault();
    mark("key");
  }

  function listen(type, f) {
    const opts = { capture: true, passive: type !== "keydown" };
    window.addEventListener(type, f, opts);
    undo.push(() => window.removeEventListener(type, f, opts));
  }

  function set(want) {
    want = !!want;
    if (want === on) return;
    on = want;
    if (!on) {
      for (const u of undo.splice(0).reverse()) u();
      for (const a of asks) clearTimeout(a.timer);
      asks.clear();
      ring = [];
      stamps = [];
      wheelAt = -Infinity;
      skipped = 0;
      lastInput = "";
      health = null;
      return;
    }
    for (const type of ["pointerdown", "click", "keydown", "wheel"]) listen(type, input);
    listen("keydown", markKey);
    wrap("showView", (real) =>
      function (name, ...rest) {
        const from = activeViewName();
        const r = real.call(this, name, ...rest);
        shown(name, from);
        return r;
      });
    for (const [name, to] of Object.entries(OPENERS)) wrap(name, opener(to));
    undo.push(Bus.on("diag.freeze.requested", () => mark("command")));
  }

  return {
    set,
    mark,
    describe,
    /// The last health report, kept for a mark while dev mode is on (numbers and yes/no only).
    health(h) {
      if (on && h) health = Object.fromEntries(Object.entries(h).filter(([, v]) => typeof v === "number" || typeof v === "boolean"));
    },
    on: () => on,
    /// For the tests, which cannot spend seconds: the wait before a change counts as stuck (returns the one it replaces), and the rate limit's
    /// count started over.
    stuckAfter(ms) {
      const was = stuckMs;
      if (ms !== undefined) stuckMs = ms;
      return was;
    },
    fresh() {
      stamps = [];
      wheelAt = -Infinity;
      skipped = 0;
    },
  };
})();
