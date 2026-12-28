// The waiting card (#970; docs/design/waiting-and-priority.md section 5): when something the screen needs has been slow for a while (5 s by default),
// a small card in the corner says what it is waiting for, how it stands and for how long, and what the machine is doing. It is an overlay
// (position: fixed), so showing or hiding it moves nothing (#972); it slides in and out. Since #1029 this file only DECIDES (what waits, since when,
// after how long, and what it says) and hands the model (ui/status.js) its entries; the card and its elements are ui/status-card.js's.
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

  // The plain words for what a request is for. A topic not here is "something in the app". (JW approved these words: store 242.)
  const TOPIC_WORDS = {
    "stacking.ensure": "grouping photos",
    "library.sync.run": "synchronizing the library",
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
    "develop.set": "saving your edit",
  "develop.rotate.run": "rotating your photos",
    // the rows the page sends that can be slow (#1048 step 4, Tech Lead 4221)
    "photo.shot.get": "reading the photo's camera details",
    "develop.wb.eyedropper.get": "sampling the white balance",
    "develop.wb.eyedropper.run": "setting the white balance",
    "develop.mask.flatten.run": "flattening the mask",
    "develop.remove.run": "removing spots",
    "ingest.settings.set": "checking the import folders",
    "photo.export.run": "starting the export",
    "problem.report.run": "making the report", // #1089: reads the logs
    "photo.load.check.run": "checking how the photo loads", // #1158
    "collection.lock.set": "locking the collection",
    "collection.lock.remove": "taking the lock off",
    "ingest.event.merge.run": "merging the collections",
    "ingest.event.split.run": "splitting the collection",
    "ingest.event.edits.reset": "forgetting the edits",
    "ingest.event.folder.set": "finding the moved folder",
    "ingest.card.delete.run": "deleting the copied photos from the card",
    "ingest.import.run": "starting the import",
    "hdr.mosaic.render": "drawing the HDR draft", // Tech Lead, #1048 step 6
    "stack.reset": "regrouping the stacks",
    "trace.run": "writing a trace",
  };
  // The requests the page sends that never wait long enough to say what for (#1048 step 6: a ui-smoke check wants every topic here or in TOPIC_WORDS). The reason is one word:
  // read (one small read), write (one small write on the command lane), working (answers at once and shows its own progress).
  const NEVER_SLOW = {
    // read: one small read, answered from the catalog or memory
    "auto.runs.list": "read",
    "camera.profiles.list": "read",
    "collection.statuses.list": "read",
    "crop.hints.get": "read",
    "develop.artfilter.list": "read",
    "develop.artfilter.run": "write",
    "develop.edit.get": "read",
    "develop.hue.get": "read",
    "develop.vibe.list": "read",
    "flight.timeline.get": "read",
    "hdr.merge.get": "read",
    "hdr.mosaic.get": "read",
    "ingest.event.step.get": "read",
    "library.listing.get": "read", // answers at once; the folder arrives as the fact library/listing (#1044)
    "models.list": "read",
    "update.notice.get": "read", // #1090: the notice the backend holds, asked once at start
    "photo.caption.get": "read",
    "photo.export.clashes.get": "read",
    "photo.export.items.get": "read",
    "photo.export.estimate.get": "read",
    "photo.pending.list": "read",
    "photo.removed.list": "read",
    "photo.tags.list": "read",
    "photo.path.shown.get": "read",
    "import.template.example.get": "read",
    "tag.vocabulary.list": "read",
    // write: one small write on the lane
    "app.background.set": "write",
    "app.link.open": "write", // #1064: hands one listed address to the system browser; nothing waits on it
    "auto.runs.remove": "write",
    "catalog.damage.close": "write",
    "collection.name.set": "write",
    "collection.privacy.set": "write",
    "collection.remove": "write",
    "collection.status.set": "write",
    "collection.statuses.set": "write",
    "describe.words.set": "write",
    "dev.settings.set": "write",
    "develop.auto.strength.set": "write",
    "develop.mask.sky.set": "write",
    "develop.vibe.remove": "write",
    "develop.vibe.set": "write",
    "hdr.mosaic.open": "write",
    "hdr.region.set": "write",
    "ingest.name.set": "write",
    "keymap.set": "write",
    "label.name.set": "write",
    "library.verify.remove": "write",
    "photo.caption.set": "write",
    "update.notice.close": "write", // #1090: one small write
    "photo.flag.set": "write",
    "photo.label.set": "write",
    "photo.score.set": "write",
    "photo.shortlist.set": "write",
    "photo.tag.set": "write",
    "recent.collection.add": "write",
    "recent.photo.add": "write",
    "stack.cover.set": "write",
    "stack.name.set": "write",
    "stack.set": "write",
    "task.cancel": "write",
    "ui.location.set": "write",
    "ui.log.add": "write",
    // working: answers {status:working} at once and shows its own progress
    "history.redo": "working",
    "history.undo": "working",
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
    score: (n) => `health score ${n}`,
  };

  let clock = () => Date.now();
  StatusCard.actions([
    { key: "off", label: WORDS.off, onclick: () => dontShow() },
    { key: "more", label: WORDS.more, onclick: () => waitLonger() },
  ]);
  const first = new Map(); // piece key -> when it was first seen waiting (requests carry their own send time)
  const notices = new Map(); // id -> { level, text, ack }
  const OWNER = "waitcard"; // its entries in the status model (ui/status.js); the card and its DOM are ui/status-card.js's (#1029)
  let shown = false;
  let timer = 0;
  let last = []; // the entries it last gave the model, kept for the linger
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

  /// Give the model what is waiting (and the notices); the card draws it. A notice is a warning entry with its OK.
  function paint(rows, now) {
    const list = [];
    for (const [id, n] of notices) list.push({ id: `n:${id}`, kind: "warning", text: n.text, state: "running", ack: n.ack, onAck: n.onAck });
    for (const r of rows) list.push({ id: r.key, kind: "step", text: r.label, state: "running", started: r.since, flag: r.state === WORDS.slow ? "slow" : "" });
    last = list;
    give(list);
    const h = typeof lastHealthTick !== "undefined" ? lastHealthTick : null;
    const line = typeof machineWaitLine === "function" ? machineWaitLine() : "";
    const score = h && typeof h.score === "number" ? WORDS.score(Math.round(h.score)) : "";
    StatusCard.foot([line, score].filter(Boolean).join(" · "));
  }

  /// The list to the model; when nothing in it changed the card is still told to look again, the clock having moved.
  function give(list) {
    if (!StatusModel.sync(OWNER, list)) StatusModel.touch();
  }

  /// The wait is over but the card stays LINGER_MS: its rows as done, its notices as they were.
  function linger(now) {
    give(last.map((e) => (e.kind === "step" ? { ...e, state: "done", done: e.done == null ? idleSince : e.done } : e)));
  }

  function show() {
    if (!shown) shown = true;
    if (!timer) timer = setInterval(() => WaitCard.check(), 1000);
  }

  function hide() {
    if (!shown) return;
    shown = false;
    clearInterval(timer);
    timer = 0;
    last = [];
    StatusModel.sync(OWNER, []);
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
      if (waiting || notices.size || !shown) paint(waiting ? rows : [], now);
      else linger(now);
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
      notices.set(n.id, { level: n.level || "info", text: n.text, ack: !!n.ack, onAck: () => WaitCard.clearNotice(n.id) });
      check();
    },
    clearNotice(id) {
      if (notices.delete(id)) check();
    },
    state: () => ({ shown, extraSecs, notices: notices.size }),
    /// The two lists the ui-smoke check reads: what a topic is called, and the topics that never wait.
    topicWords: () => TOPIC_WORDS,
    neverSlow: () => NEVER_SLOW,
    /// A test's clean slate.
    reset() {
      notices.clear();
      first.clear();
      extraSecs = 0;
      dismissed = false;
      idleSince = 0;
      hide();
      StatusCard.reset();
    },
  };
  /// A test's clock; returns the one it replaces.
  function waitCardClock(fn) {
    const was = clock;
    clock = fn;
    StatusModel.clock(fn); // the model's times run on the same clock
    return was;
  }
  return { WaitCard, waitCardClock };
})();
