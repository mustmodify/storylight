// startup-preview.js: the TEMPORARY "Startup" menu in the top nav (#966, #967; docs/design/startup-notices.md). Each item replays the
// splash over the running app with one situation, so JW can judge how the notices look without relaunching. It calls nothing in the
// backend: no splash_done, no log_ui, no health. It ends with the splash's outro, or on Esc or a click. Remove this file, its script tag,
// the nav button and the CSS (#startup-menu) when JW says the notices are right.
//
// The splash it shows is stamped from the same markup as the launch's (index.html's #sl-loading) and drawn by the same field program
// (fieldProgram in loading.js), on this thread; the status card is the launch's own (makeNoticeCard and makeChecklist hand it entries; #1029).
(function () {
  "use strict";
  const btn = document.getElementById("tab-startup");
  if (!btn) return;

  const MARKUP =
    '<canvas id="sl-field"></canvas>' +
    '<div class="sl-splash"><div class="sl-mark">story<span>light</span></div><div class="sl-sub">Elevating Photography</div>' +
    '<div class="sl-status" id="sl-status">Preparing your library</div></div>';

  // One entry per situation: its menu label, how long the splash runs (ms), and what happens when. `at` entries run at their time.
  const SITUATIONS = [
    { id: "normal", label: "Normal launch", ms: 5500, at: [] },
    { id: "busy", label: "Busy machine", ms: 9000, at: [[800, (c) => c.noticeById("busy")], [4800, (c) => c.clear("busy")]] }, // busy fades 2 s after the machine stops being busy
    // Slow step: the checklist fades in at 5 s; "Getting Develop ready" runs to 11 s (the others finish in the first 2.6 s)
    { id: "slow", label: "Slow step", ms: 11500, at: [], steps: (t) => [
      { id: "catalog", state: t < 400 ? "running" : "done", ms: Math.min(t, 400) },
      { id: "home", state: t < 1300 ? "running" : "done", ms: Math.min(t, 1300) },
      { id: "pictures", state: t < 1300 ? "waiting" : t < 2600 ? "running" : "done", ms: t < 1300 ? 0 : Math.min(t - 1300, 1300) },
      { id: "develop", state: t < 11000 ? "running" : "done", ms: Math.min(t, 11000) },
    ] },
    // Choppy machine: the field's frames come 160 ms apart (a fake frame source), so the frame-rate rule trips and it eases to a still
    { id: "choppy", label: "Choppy machine", ms: 7000, choppy: true, at: [] },
    // No worker: the splash drawn on the page's own thread, the way the launch draws it where a worker cannot start (every preview is drawn so; this one says it)
    { id: "no-worker", label: "No worker (drawn on the page)", ms: 5500, at: [] },
    { id: "catalog-rebuilt", label: "Catalog rebuilt", ms: 6500, at: [[500, (c) => c.noticeById("catalog-rebuilt")], [3500, (c) => c.clear("catalog-rebuilt")]] }, // fades 2 s after the rebuild is done
    { id: "drive-offline", label: "Drive offline (needs OK)", ms: 6500, at: [[500, (c) => c.noticeById("drive-offline", { drive: "M" })]] },
    { id: "error", label: "Startup error", error: "Storylight couldn't start: the catalog could not be opened. (This is a preview.)" },
    { id: "reduced-motion", label: "Reduced motion", ms: 5500, still: true, at: [[500, (c) => c.noticeById("busy")]] },
  ];

  let live = null; // the preview on screen: { host, field, timers, onKey }

  function end() {
    if (!live) return;
    const l = live; live = null;
    l.timers.forEach(clearTimeout);
    if (l.list) l.list.close();
    if (l.card) l.card.settle(); // a notice that needs his OK outlives the preview, like the launch's
    StatusCard.place("corner");
    document.removeEventListener("keydown", l.onKey, true);
    try { l.field.stop(); } catch (_) {}
    l.host.remove();
  }

  function outro(l, quiet) {
    if (quiet) { l.host.classList.add("sl-hide"); l.timers.push(setTimeout(() => { if (live === l) end(); }, 420)); return; }
    l.field.phase({ p: "warp" });
    l.timers.push(setTimeout(() => l.host.classList.add("sl-hide"), 320));
    l.timers.push(setTimeout(() => { if (live === l) end(); }, 320 + 780));
  }

  function play(id) {
    const s = SITUATIONS.find((x) => x.id === id);
    if (!s || document.getElementById("sl-loading")) return; // never over the real launch's splash
    end();
    const theme = SL_THEMES[(Math.random() * SL_THEMES.length) | 0];
    const host = document.createElement("div");
    host.id = "sl-loading";
    host.setAttribute("aria-hidden", "true");
    host.dataset.theme = theme;
    host.style.setProperty("--sl-accent", SL_ACCENT[theme]);
    host.innerHTML = MARKUP;
    document.body.appendChild(host);
    const reduce = !!s.still || matchMedia("(prefers-reduced-motion: reduce)").matches;
    // a choppy machine: the field's frame source is a slow one, so its own frames are 160 ms apart
    const slow = { document, setTimeout: (...a) => window.setTimeout(...a), clearTimeout: (h) => window.clearTimeout(h), requestAnimationFrame: (f) => window.setTimeout(() => f(performance.now()), 160), cancelAnimationFrame: (h) => window.clearTimeout(h) };
    const field = fieldProgram(s.choppy ? slow : window, false);
    const mode = ["aurora", "caustics", "waves", "prism"][(Math.random() * 4) | 0];
    field.init({ canvas: host.querySelector("#sl-field"), theme, mode, still: reduce || !!s.error, w: Math.max(1, innerWidth), h: Math.max(1, innerHeight), dpr: 1 });
    StatusCard.place("splash");
    const card = makeNoticeCard();
    const l = { host, field, timers: [], onKey: null };
    l.onKey = (e) => { if (e.key === "Escape") { e.preventDefault(); end(); } };
    document.addEventListener("keydown", l.onKey, true);
    host.addEventListener("click", () => { if (live === l) end(); });
    live = l;
    const api = { noticeById: (nid, args) => card.notice(slNotice(nid, args)), clear: (nid) => card.clearNotice(nid) };
    l.card = card;
    if (s.error) {
      const st = host.querySelector(".sl-status");
      st.textContent = s.error;
      st.classList.add("sl-error");
      const ok = document.createElement("button");
      ok.type = "button"; ok.className = "sl-ok"; ok.textContent = "OK";
      ok.addEventListener("click", (e) => { e.stopPropagation(); end(); }); // here OK closes the preview; at launch it quits
      host.querySelector(".sl-splash").appendChild(ok);
      return;
    }
    l.timers.push(setTimeout(() => { const st = host.querySelector(".sl-status"); if (st) st.textContent = "Reading the catalog"; }, 900));
    if (s.steps) {
      const list = makeChecklist(), t0 = performance.now();
      l.list = list;
      const paint = () => list.update(s.steps(performance.now() - t0));
      paint();
      l.timers.push(setInterval(paint, 250)); // (clearTimeout clears an interval too)
      l.timers.push(setTimeout(() => list.show(true), 5000));
    }
    for (const [at, fn] of s.at) l.timers.push(setTimeout(() => { if (live === l) fn(api); }, at));
    l.timers.push(setTimeout(() => { if (live === l) outro(l, reduce); }, s.ms));
  }

  let menu = null;
  function closeMenu() { if (menu) { menu.remove(); menu = null; document.removeEventListener("pointerdown", outside, true); } }
  function outside(e) { if (menu && !menu.contains(e.target) && e.target !== btn) closeMenu(); }
  btn.addEventListener("click", () => {
    if (btn.hidden) return; // a developer's (#1126)
    if (menu) { closeMenu(); return; }
    menu = document.createElement("div");
    menu.id = "startup-menu";
    menu.setAttribute("role", "menu");
    for (const s of SITUATIONS) {
      const b = document.createElement("button");
      b.type = "button"; b.className = "menu-item"; b.dataset.startup = s.id; b.textContent = s.label; b.setAttribute("role", "menuitem");
      b.addEventListener("click", () => { closeMenu(); play(s.id); });
      menu.appendChild(b);
    }
    document.body.appendChild(menu);
    const r = btn.getBoundingClientRect();
    menu.style.left = `${Math.round(r.left)}px`;
    document.addEventListener("pointerdown", outside, true);
  });

  const off = () => { closeMenu(); end(); }; // dev mode went off

  window.SLStartupPreview = { play, end, off, situations: SITUATIONS.map((s) => s.id), state: () => (live ? live.field.calm() : null) };
})();
