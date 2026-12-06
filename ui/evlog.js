// The page's events for the event log (#818): the click, the grid drawn, the photo visible, timed here and sent to Rust in batches.
//
// `EvLog.click(name, fields)` marks a click or keypress and gives it an id; the events that follow it (the stacks shown, the grid drawn,
// a photo visible) carry that id while the click is still the latest one (CLICK_KEEP_MS), so "open stack" ties to what it caused.
// Nothing here waits: an event is a push to a queue, the queue goes to the `log_events` command a quarter second later, and a queue that
// has grown past MAX_QUEUE drops its oldest events and says how many in the next batch. Names are bare ("open.stack"); Rust writes them
// as `ui.open.stack`. A collection goes as its folder (Rust turns it into the collection's id and never writes the folder); a photo goes
// as its file name (Rust leaves it out for a Locked collection while it is shut).

const EvLog = (() => {
  const FLUSH_MS = 250;
  const LAZY_FLUSH_MS = 10000;
  const MAX_QUEUE = 400;
  const CLICK_KEEP_MS = 30000;
  let queue = [];
  let dropped = 0;
  let timer = 0;
  let lazyTimer = false; // the pending flush timer is the slow one of a lazy event (#1018)
  let seq = 0;
  let current = null; // the latest click: { id, t0 (performance.now), at (unix ms) }
  const seen = new Set(); // "click id|where|photo": a photo is visible once per click and place
  const asked = new Map(); // where -> the photo last asked for there: { photo, id (the view's click), t (performance.now), n, run }
  let askSeq = 0;

  const unixAt = (perfMs) => Date.now() - (performance.now() - perfMs);
  const clean = (o) => {
    const out = {};
    for (const [k, v] of Object.entries(o)) if (v !== undefined && v !== null) out[k] = v;
    return out;
  };
  const live = () => (current && performance.now() - current.t0 < CLICK_KEEP_MS ? current : null);

  function flush() {
    clearTimeout(timer);
    timer = 0;
    lazyTimer = false;
    if (!queue.length && !dropped) return;
    const events = queue;
    queue = [];
    if (dropped) {
      events.push({ ev: "evlog.dropped", at: Date.now(), n: dropped });
      dropped = 0;
    }
    try {
      window.__TAURI__.core.invoke("log_events", { events }).catch(() => {});
    } catch (_) {
      // no backend (a test page without one): the events are gone, which is all the page can do
    }
  }

  function push(e, lazy) {
    if (queue.length >= MAX_QUEUE) {
      queue.shift();
      dropped++;
    }
    queue.push(e);
    if (lazy) {
      // a lazy event (the page's frame rollup, #1018) never starts the quick flush: it rides the next one an ordinary event starts, or goes by
      // itself after LAZY_FLUSH_MS, so measuring a busy page does not add a backend call a second to it
      if (!timer) {
        timer = setTimeout(flush, LAZY_FLUSH_MS);
        lazyTimer = true;
      }
      return;
    }
    if (timer && lazyTimer) {
      clearTimeout(timer); // an ordinary event brings the flush forward: the lazy ones go with it
      timer = 0;
      lazyTimer = false;
    }
    if (!timer) timer = setTimeout(flush, FLUSH_MS);
  }

  /// An event now (or at `at`, performance.now time). The latest live click's id is on it unless `id` is given. `lazy: true` leaves it to ride the next
  /// flush (see `push`), for measurements that must not add backend calls of their own.
  function event(ev, f = {}) {
    const c = live();
    push(clean({ ev, at: f.at !== undefined ? unixAt(f.at) : Date.now(), ms: f.ms, id: f.id || (c && c.id), path: f.path, n: f.n, photo: f.photo, extra: f.extra }), f.lazy === true);
  }

  /// A click or keypress: its own event, and the id the events after it carry. Returns the id.
  function click(ev, f = {}) {
    const id = `c${++seq}`;
    current = { id, t0: performance.now(), at: Date.now() };
    push(clean({ ev, at: current.at, id, click: true, path: f.path, n: f.n, photo: f.photo, extra: f.extra }));
    return id;
  }

  /// An event that says how long after the latest click it happened (the `ms`). Nothing is written when there is no live click.
  function since(ev, f = {}) {
    const c = live();
    if (!c) return false;
    event(ev, { ...f, ms: performance.now() - c.t0 });
    return true;
  }

  /// [`since`], but only the first time for the latest click (the stacks are shown once per click, however often the grid is drawn again).
  function sinceOnce(ev, f = {}) {
    const c = live();
    if (!c) return false;
    const key = `${c.id}|once|${ev}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return since(ev, f);
  }

  /// A photo is asked for in `where` ("fullview", "preview"): a view opening on it, an arrow, a click on another frame (#959). Its
  /// `visible` figure counts from here, not from the click that opened the view, so a photo arrowed to after a long look at the one
  /// before is not reported as slow. The photo the view opened on counts from the click itself (its figure is the click-to-picture time);
  /// every later one from its own ask. The events keep the view's click id. `f.at` is a performance.now time (a test's clock).
  function ask(where, f = {}) {
    const c = live();
    const prev = asked.get(where);
    const first = !!c && (!prev || prev.id !== c.id);
    const id = first ? c.id : prev ? prev.id : c ? c.id : undefined;
    const t = f.at !== undefined ? f.at : first ? c.t0 : performance.now();
    asked.set(where, { photo: f.photo || f.path || "", id, t, n: ++askSeq, run: first ? 1 : prev ? prev.run + 1 : 1 });
  }

  /// A photo's picture is on screen: how long after it was asked for (see [`ask`]; else after the click), once per ask, place and photo.
  /// `where` is "fullview", "preview" or "develop"; `src` says which picture it was (the thumbnail, the rendered one, the sharp one).
  function visible(where, f = {}) {
    const c = live();
    const photo = f.photo || f.path || "";
    const a = asked.get(where);
    const mine = a && a.photo === photo ? a : null;
    if (!c && !mine) return false;
    const key = `${mine ? mine.id : c.id}|${where}|${photo}|${(f.extra && f.extra.src) || ""}|${mine ? mine.n : 0}`;
    if (seen.has(key)) return false;
    seen.add(key);
    if (seen.size > 500) seen.delete(seen.values().next().value);
    const extra = { ...(f.extra || {}), where };
    if (mine) extra.run = mine.run;
    event("photo.visible", { ...f, id: mine ? mine.id : undefined, ms: performance.now() - (mine ? mine.t : c.t0), extra });
    return true;
  }

  return { click, event, since, sinceOnce, ask, visible, flush, get queued() { return queue.length; }, get current() { return live(); } };
})();
