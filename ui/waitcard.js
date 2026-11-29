// The waiting card (#970; docs/design/waiting-and-priority.md section 5): when something the screen needs has been slow for a while (5 s by default),
// a small card in the corner says what it is waiting for, how it stands and for how long, and what the machine is doing. It is an overlay
// (position: fixed), so showing or hiding it moves nothing (#972); it slides in and out.
//
// What it knows is only what the page already knows, read, never asked: the requests the bus is still waiting on (Bus.pendingSnapshot), the
// thumbnails on screen that have no picture yet, the open photo's level of detail (#958, fullViewChipState), a collection's grouping n of N, and
// the health tick (score and the computer's own wait line). It makes no request to the backend and has no timer of its own while idle: it is
// looked at on the health tick the page already receives every 1.5 s; while it shows, a 1 s timer keeps the times moving.
//
// Sources and notices: the pieces are collected here (collect); a NOTICE (WaitCard.notice) is a message that shows at once, with its own
// OK when it needs acknowledging: the #banners notices (Lightroom open, background work on hold, a damaged catalog, sidecars not written)
// can later register as notices instead of taking a row of the layout (store 241 a). Version 1 moves none of them.
//
// Settings (Settings > Advanced; settings.json): `wait_card` (may it show) and `wait_card_secs` (after how many seconds, 1..=60, default 5).
// "Don't show this" unticks the first through the Settings form, which saves it. "Wait longer" adds 10 s to the delay for this wait only: page
// state, not saved. All state is private to this closure.
const { WaitCard, waitCardClock } = (() => {
  const DEFAULT_SECS = 5;
  const MAX_SECS = 60;
  const MORE_SECS = 10; // each "Wait longer"
  const LINGER_MS = 2000; // it stays this long after the last wait ends (as the startup notice card does)
  const SLOW_MS = 10000; // a request that has waited this long is "slow"
  const OUT_MS = 260; // the slide-out, after which the card is taken out of the page

  // The plain words for what a request is for. A topic not here is "something in the app". (The words are JW's to approve: store question for #970.)
  const TOPIC_WORDS = {
    "stacking.ensure": "grouping photos",
    "library.sync.run": "synchronizing the library",
    "library.overflow.run": "reading the extra folders",
    "develop.auto.run": "Auto color",
    "develop.vibe.run": "applying a look",
    "develop.backdrop.smooth.run": "smoothing the backdrop",
    "develop.mask.add": "adding a mask",
    "hdr.merge.run": "merging the HDR photos",
    "hdr.preview.run": "previewing the HDR merge",
    "hdr.output.render": "rendering the HDR merge",
    "photo.collection.set": "moving photos",
    "photo.delete.run": "deleting photos",
    "photo.remove.run": "removing photos",
    "photo.restore.run": "bringing photos back",
    "models.download.run": "downloading a model",
    "collection.add": "adding the collection",
    "develop.edit.set": "saving your edit",
    "develop.set": "saving your edit",
  };
  const WORDS = {
    title: "Still waiting on:",
    other: "something in the app",
    tiles: (n) => `Pictures for ${n} photo${n === 1 ? "" : "s"} on screen`,
    preview: "Sharper picture for this photo",
    grouping: (n, total) => `Grouping ${n} of ${total}`,
    working: "working",
    slow: "slow",
    queued: "waiting its turn",
    off: "Don't show this",
    more: "Wait longer",
    ok: "OK",
    score: (n) => `score ${n}`,
  };

  let clock = () => Date.now();
  const first = new Map(); // piece key -> when it was first seen waiting (requests carry their own send time)
  const notices = new Map(); // id -> { level, text, ack }
  let el = null;
  let shown = false;
  let timer = 0;
  let outTimer = 0;
  let idleSince = 0; // when the last wait ended (0 while something waits)
  let extraSecs = 0; // "Wait longer", for this wait
  let dismissed = false; // "Don't show this" was pressed and the saved setting has not caught up yet

  const cfg = () => (typeof settings !== "undefined" && settings ? settings : {});
  const secs = () => {
    const s = Number(cfg().wait_card_secs);
    return Number.isFinite(s) && s >= 1 ? Math.min(s, MAX_SECS) : DEFAULT_SECS;
  };
  const enabled = () => {
    const on = cfg().wait_card !== false;
    if (!on) dismissed = false; // the saved setting says off now
    return on && !dismissed;
  };
  const fmt = (ms) => `${Math.max(0, Math.floor(ms / 1000))} s`;

  /// The pieces now waiting: [{ key, label, state, since }], oldest first.
  function collect(now) {
    const out = [];
    const seen = new Set();
    const note = (key, label, state, since) => {
      seen.add(key);
      if (!first.has(key)) first.set(key, now);
      out.push({ key, label, state, since: since == null ? first.get(key) : since });
    };
    // requests the bus has not had an answer to, one row per kind of request
    const byTopic = new Map();
    for (const p of typeof Bus !== "undefined" && Bus.pendingSnapshot ? Bus.pendingSnapshot() : []) {
      const g = byTopic.get(p.topic) || { n: 0, since: Infinity };
      g.n++;
      g.since = Math.min(g.since, p.sent);
      byTopic.set(p.topic, g);
    }
    for (const [topic, g] of byTopic) {
      const what = TOPIC_WORDS[topic] || WORDS.other;
      note(`req:${topic}`, g.n > 1 ? `${what} (${g.n})` : what, now - g.since >= SLOW_MS ? WORDS.slow : WORDS.working, g.since);
    }
    // tiles on screen that have no picture yet
    let blank = 0;
    const vh = window.innerHeight || 0;
    for (const img of document.querySelectorAll("img.thumb.ph")) {
      const r = img.getBoundingClientRect();
      if (r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < vh) blank++;
    }
    if (blank) note("tiles", WORDS.tiles(blank), WORDS.queued);
    // the open photo's level of detail, while a finer one is on its way
    const chip = typeof fullViewChipState === "function" ? fullViewChipState() : null;
    if (chip && chip.target && !chip.failed) note("preview", WORDS.preview, WORDS.working);
    // a collection's grouping
    const label = typeof scanActive !== "undefined" && scanActive ? document.getElementById("scan-label") : null;
    const num = label && document.getElementById("scan-num");
    if (label && num) note("grouping", WORDS.grouping(num.textContent.trim() || "0", label.dataset.count || "?"), WORDS.working);
    for (const k of [...first.keys()]) if (!seen.has(k)) first.delete(k);
    return out.sort((a, b) => a.since - b.since);
  }

  function build() {
    if (el && el.isConnected) return el;
    if (!document.body) return null;
    el = document.createElement("div");
    el.id = "wait-card";
    el.className = "wait-card";
    el.setAttribute("role", "status");
    el.setAttribute("aria-live", "polite");
    el.hidden = true;
    el.innerHTML =
      `<strong class="wc-title"></strong><div class="wc-rows"></div><div class="wc-health"></div>` +
      `<div class="wc-actions"><button type="button" data-wc="off"></button><button type="button" data-wc="more"></button></div>`;
    el.querySelector(".wc-title").textContent = WORDS.title;
    el.querySelector('[data-wc="off"]').textContent = WORDS.off;
    el.querySelector('[data-wc="more"]').textContent = WORDS.more;
    el.querySelector('[data-wc="off"]').onclick = dontShow;
    el.querySelector('[data-wc="more"]').onclick = waitLonger;
    document.body.appendChild(el);
    return el;
  }

  /// Set a text node's text only when it differs: nothing else in the page or the card is touched on a tick that changes nothing.
  const put = (node, text) => {
    if (node.textContent !== text) node.textContent = text;
  };

  function paint(rows, now) {
    const card = build();
    if (!card) return;
    const host = card.querySelector(".wc-rows");
    // notices first, then the waiting pieces; a row is kept (and patched) while its key stays
    const want = [
      ...[...notices].map(([id, n]) => ({ key: `n:${id}`, notice: n, id })),
      ...rows.map((r) => ({ key: r.key, row: r })),
    ];
    const have = new Map([...host.children].map((c) => [c.dataset.key, c]));
    for (const [k, c] of have) if (!want.some((w) => w.key === k)) c.remove();
    want.forEach((w, i) => {
      let li = have.get(w.key);
      if (!li) {
        li = document.createElement("div");
        li.className = "wc-row";
        li.dataset.key = w.key;
        li.innerHTML = `<span class="wc-what"></span><span class="wc-state"></span><span class="wc-time"></span>`;
        host.appendChild(li);
      }
      if (host.children[i] !== li) host.insertBefore(li, host.children[i] || null);
      if (w.notice) {
        li.classList.add("notice");
        li.classList.toggle("warn", w.notice.level === "warn");
        put(li.querySelector(".wc-what"), w.notice.text);
        put(li.querySelector(".wc-state"), "");
        put(li.querySelector(".wc-time"), "");
        let ok = li.querySelector(".wc-ok");
        if (w.notice.ack && !ok) {
          ok = document.createElement("button");
          ok.type = "button";
          ok.className = "wc-ok";
          ok.textContent = WORDS.ok;
          ok.onclick = () => WaitCard.clearNotice(w.id);
          li.appendChild(ok);
        }
      } else {
        put(li.querySelector(".wc-what"), w.row.label);
        put(li.querySelector(".wc-state"), w.row.state);
        put(li.querySelector(".wc-time"), fmt(now - w.row.since));
      }
    });
    const h = typeof lastHealthTick !== "undefined" ? lastHealthTick : null;
    const line = typeof machineWaitLine === "function" ? machineWaitLine() : "";
    const score = h && typeof h.score === "number" ? WORDS.score(Math.round(h.score)) : "";
    put(card.querySelector(".wc-health"), [line, score].filter(Boolean).join(" · "));
  }

  function show() {
    const card = build();
    if (!card) return;
    clearTimeout(outTimer);
    card.hidden = false;
    if (!shown) {
      shown = true;
      void card.offsetWidth; // the slide starts from where it is
      card.classList.add("on");
    }
    if (!timer) timer = setInterval(() => WaitCard.check(), 1000);
  }

  function hide() {
    if (!shown) return;
    shown = false;
    clearInterval(timer);
    timer = 0;
    if (el) {
      el.classList.remove("on");
      const gone = el;
      outTimer = setTimeout(() => { if (!shown) gone.hidden = true; }, OUT_MS);
    }
  }

  /// Look at what is waiting now, and show, update or hide the card. Cheap: reads, and patches only what changed.
  function check() {
    const now = clock();
    const rows = collect(now);
    const waiting = rows.length > 0;
    if (waiting) {
      idleSince = 0;
    } else {
      if (!idleSince) idleSince = now;
      if (!shown || now - idleSince >= LINGER_MS) extraSecs = 0; // this wait is over
    }
    if (!enabled()) {
      // the setting is for the waiting rows; a notice (a message that must be seen) still shows
      if (!notices.size) hide();
      else {
        paint([], now);
        show();
      }
      return;
    }
    const due = waiting && now - rows[0].since >= (Math.min(secs() + extraSecs, 2 * MAX_SECS)) * 1000;
    const keep = shown && (waiting || now - idleSince < LINGER_MS);
    if (notices.size || due || keep) {
      paint(waiting ? rows : [], now);
      show();
    } else {
      hide();
    }
  }

  function dontShow() {
    dismissed = true;
    hide();
    const box = document.getElementById("wait-card-on");
    if (box) {
      box.checked = false;
      box.dispatchEvent(new Event("change", { bubbles: true })); // the Settings form saves it
    }
  }

  function waitLonger() {
    extraSecs = Math.min(extraSecs + MORE_SECS, MAX_SECS);
    hide();
  }

  // looked at on the health tick the page already gets (updateHealthPill calls check); nothing else wakes it while idle

  const WaitCard = {
    check,
    /// A message that shows at once (a banner's later home); `ack` gives it an OK that takes it away.
    notice(n) {
      notices.set(n.id, { level: n.level || "info", text: n.text, ack: !!n.ack });
      check();
    },
    clearNotice(id) {
      if (notices.delete(id)) check();
    },
    state: () => ({ shown, extraSecs, notices: notices.size }),
    /// A test's clean slate.
    reset() {
      notices.clear();
      first.clear();
      extraSecs = 0;
      dismissed = false;
      idleSince = 0;
      clearTimeout(outTimer);
      hide();
      if (el) el.hidden = true;
    },
  };
  /// A test's clock; returns the one it replaces.
  function waitCardClock(fn) {
    const was = clock;
    clock = fn;
    return was;
  }
  return { WaitCard, waitCardClock };
})();
