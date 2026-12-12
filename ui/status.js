// The status model (#1029; JW 2026-11-29: "an interface where the code has a list of actions in progress / status messages and then it can be rendered
// different ways"). ONE list of what the app is doing or has to say, in the page. Producers (the waiting card's pending requests, the toast's callers,
// and in the later slices the startup, the banners, the agent's photo edits) only add, update and drop entries here; they never touch the DOM.
// Renderers (the status card and the toast, ui/status-card.js) subscribe and draw what the routing table sends them; a status bar added later is one more
// renderer and one more row of the table, with no producer changed.
//
// An entry: { id, kind: "task" | "step" | "warning" | "news", text, state: "waiting" | "running" | "done" | "failed", started, done, owner, photo, ack,
// flag }. `started` and `done` are times (ms) set by the code that owns the work: a row's time is `time(entry)` = (done, or now while it runs) - started,
// and an entry with no `started` has no time, so a label never carries a time that belongs to other work (the 18:13 splash showed "Opening the catalog
// 5.5 s" for a catalog that opened in 44 ms; the rest was the startup worker).
//
// All state is private to this closure; the tests drive it through the same functions.
const StatusModel = (() => {
  /// Where each kind goes. An entry with a `photo` goes to that photo's card instead (the agent cover, a later slice). One table, so moving some
  /// messages to a status bar later is a row.
  const ROUTES = { task: "card", step: "card", warning: "notice", news: "toast" };
  const STATES = ["waiting", "running", "done", "failed"];
  let clock = () => Date.now();
  const entries = new Map(); // id -> entry, in the order first added
  const subs = new Set();
  let seq = 0;

  const route = (e) => (e.photo ? "photo" : ROUTES[e.kind]);
  const notify = () => {
    for (const f of [...subs]) {
      try { f(); } catch (e) { console.error("status renderer failed", e); }
    }
  };
  const same = (a, b) => {
    const ka = Object.keys(a), kb = Object.keys(b);
    return ka.length === kb.length && ka.every((k) => a[k] === b[k]);
  };
  /// Make an entry from what a producer gave (checked: a mistyped kind or state is an error, never a message nobody sees).
  function made(p, was) {
    if (!p || typeof p.id !== "string" || !p.id) throw new Error("a status entry needs an id");
    const base = was || {};
    const e = { ...base, ...p };
    if (!(e.kind in ROUTES)) throw new Error(`status entry ${p.id}: kind "${e.kind}" is not one of ${Object.keys(ROUTES).join(", ")}`);
    e.state = e.state || "running";
    if (!STATES.includes(e.state)) throw new Error(`status entry ${p.id}: state "${e.state}" is not one of ${STATES.join(", ")}`);
    e.text = String(e.text == null ? "" : e.text);
    e.started = e.started == null ? null : e.started;
    e.done = e.done == null ? null : e.done;
    e.owner = e.owner || "";
    e.seq = base.seq || ++seq;
    return e;
  }
  function upsert(p) {
    const was = entries.get(p.id);
    const e = made(p, was);
    if (was && same(was, e)) return false;
    entries.set(e.id, e);
    return true;
  }

  const Model = {
    /// Add an entry, or change the one with this id (only the fields given change). Subscribers hear of it when something changed.
    put(p) {
      if (upsert(p)) notify();
      return p.id;
    },
    /// Take an entry away. Returns whether there was one.
    drop(id) {
      const had = entries.delete(id);
      if (had) notify();
      return had;
    },
    /// An owner's whole list at once: these entries are put, and the owner's others are dropped, with one notification.
    sync(owner, list) {
      let changed = false;
      const keep = new Set();
      for (const p of list) {
        keep.add(p.id);
        if (upsert({ ...p, owner })) changed = true;
      }
      for (const [id, e] of [...entries]) {
        if (e.owner === owner && !keep.has(id)) {
          entries.delete(id);
          changed = true;
        }
      }
      if (changed) notify();
      return changed;
    },
    /// Say a step has finished: done now (or `at`), state done (failed with ok = false).
    finish(id, ok = true, at) {
      const e = entries.get(id);
      if (!e) return false;
      return Model.put({ id, state: ok ? "done" : "failed", done: at == null ? clock() : at });
    },
    /// A one-off message (the toast's): returns its id. The toast renderer takes it off the list when it is done with it.
    news(text, owner = "news") {
      return Model.put({ id: `news:${++seq}`, kind: "news", text, state: "done", started: clock(), done: clock(), owner });
    },
    /// The entries a renderer draws, in the order they were first added.
    list(renderer) {
      return [...entries.values()].filter((e) => route(e) === renderer).sort((a, b) => a.seq - b.seq);
    },
    get: (id) => entries.get(id) || null,
    owned: (owner) => [...entries.values()].filter((e) => e.owner === owner),
    /// The routing table, a copy.
    routes: () => ({ ...ROUTES }),
    route,
    /// How long an entry's own work took (or has taken so far), in ms; null when its owner never said when it started.
    time(e) {
      if (!e || e.started == null) return null;
      const end = e.done != null ? e.done : clock();
      return Math.max(0, end - e.started);
    },
    now: () => clock(),
    /// A test's clock (the waiting card's tests set theirs through `waitCardClock`); returns the one it replaces.
    clock(fn) {
      const was = clock;
      clock = fn;
      return was;
    },
    subscribe(fn) {
      subs.add(fn);
      return () => subs.delete(fn);
    },
    /// Tell the renderers to look again (a clock moved; nothing in the list changed).
    touch: notify,
    /// A test's clean slate.
    reset() {
      entries.clear();
      notify();
    },
  };
  return Model;
})();
