// The boot page (build.js --boot): the app over the stub bus with no checks. It loads, and when the first idle frame has come it says so.
// realframe-run.js --boot loads it in real time and fails on any uncaught ReferenceError or TypeError from load to then: a timer, an
// observer or an IPC reply that asked a script which had not run yet (the Tech Lead's rule, 2026-10-11).
//
// It is also where the splash's live checks run, because here the splash is still up when they do (in the full suite the checks' own
// work outlasts it). JW 2026-11-21: "I want an image to appear immediately and for the animation to start immediately and for it to work
// well." The splash draws in a worker, so a busy page thread can't make it skip; a busy MACHINE still stands it down (#136); and when it
// goes it tells the backend (`splash_done`, which releases the held GPU and chores) and logs how it ran.
window.__SL_RESULTS = [];
(async () => {
  const results = window.__SL_RESULTS;
  const ok = (name, pass, detail) => results.push({ name, pass: !!pass, detail: detail == null ? "" : String(detail) });
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  // When `cond` first holds, seen as the page changes: a sleep and one look misses it on a busy machine (#1192).
  const splashUp = () => !!document.getElementById("sl-loading");
  const firstTime = (cond) => {
    const seen = { at: null };
    const look = () => { if (seen.at === null && cond()) seen.at = performance.now(); };
    const watch = new MutationObserver(look);
    watch.observe(document.documentElement, { subtree: true, childList: true, characterData: true, attributes: true });
    seen.wait = async (ms) => {
      for (const end = performance.now() + ms; seen.at === null && splashUp() && performance.now() < end; ) { await wait(50); look(); }
      watch.disconnect();
      return seen.at;
    };
    return seen;
  };
  try {
    await wait(600);
    const L = window.SLLoading;
    ok("the splash draws in a worker", L && L.where() === "in a worker", L && L.where());
    const count = async () => ((await L.stats()) || { frames: 0 }).frames;
    const f0 = await count();
    await wait(1000);
    const free = (await count()) - f0;
    ok("the splash animates from the start", free >= 10, `${free} frames in a second`);
    // The page's thread is busy at launch (Home's render took 410 ms in one go at JW's 12-11 launch). Block it for a second: drawn in
    // a worker, the splash draws through it.
    const b0 = await count();
    const until = performance.now() + 1000;
    while (performance.now() < until) { /* the page's thread is busy */ }
    const blocked = (await count()) - b0;
    ok("the splash keeps drawing while the page's thread is blocked for a second", blocked >= Math.max(10, free * 0.6), `${blocked} frames while blocked, ${free} in a free second`);
    // The notice card under the status line (#966): any part of the launch can say something that is less than ideal.
    L.notice({ id: "boot-test", text: "A notice from the launch", level: "warn" });
    await wait(400);
    const nc = document.getElementById("wait-card"); // #1029 S2: the status card, centred on the splash
    ok("the launch splash's notice card shows a notice and fades in", !!nc && nc.classList.contains("on") && nc.classList.contains("in-splash") && /A notice from the launch/.test(nc.textContent), nc && nc.outerHTML.slice(0, 200));
    L.clearNotice("boot-test", 0);
    await wait(400);
    ok("...and clearing it fades the card out", !nc.classList.contains("on") && nc.querySelectorAll(".wc-warn").length === 0);
    // A health sample no longer stops the animation (#136's second-sample stand-down is replaced by the frame-rate rule, #966): the
    // field eases to a still when ITS OWN frames are slow, whatever the machine's score says.
    const stoodDown = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "ui.log.add" && /^splash: health/.test(c.args.payload.msg)).length;
    window.__SL_EMIT("health://tick", { score: 0.9, band: "orange" });
    window.__SL_EMIT("health://tick", { score: 0.9, band: "orange" });
    await wait(200);
    const s0 = await count();
    await wait(400);
    const after = (await count()) - s0;
    ok("two health samples below 1.5 no longer stop the animation: the frame-rate rule does", after > 5 && stoodDown() === 0, `${after} frames after; ${stoodDown()} health decisions logged`);
    ok("...and the splash is still on screen", !!document.getElementById("sl-loading"));
    // The checklist (#967): not before the splash has been up 5 s; then it fades in, one line per load step, from the backend's progress poll.
    const stepsEl = document.getElementById("wait-card");
    const stepRows = () => StatusModel.list("card").filter((e) => e.kind === "step").map((e) => `${e.id.split(":").pop()}:${e.state}`);
    // watched from before the 5 s it waits for: it is up only until the splash leaves (#1192)
    const listUp = firstTime(() => {
      const card = document.getElementById("wait-card"), rows = stepRows();
      return !!card && card.classList.contains("on") && rows.some((r) => r.startsWith("catalog:")) && rows.includes("develop:running") && rows.some((r) => r.startsWith("home:")) && rows.some((r) => r.startsWith("pictures:"));
    });
    ok("the checklist is not up before the splash has been up 5 s", !!stepsEl && !stepsEl.classList.contains("on") && stepsEl.querySelectorAll(".wc-row").length === 0, stepsEl && stepsEl.className);
    // The notices follow the backend's progress poll (#966), all three at once (the splash is only up about 6 s): busy while others are busy,
    // the catalog's while it is rebuilding, an offline drive until he says OK. JW 2026-11-21 (236): the first two fade 2 s after they finish.
    const prog = (o) => (window.__SL_CANNED.splash_progress = Object.assign({}, window.__SL_CANNED.splash_progress, o));
    prog({ loaded: false, others_busy: true, notices: [{ id: "catalog-rebuilt" }, { id: "drive-offline", arg: "M" }], steps: [{ id: "catalog", state: "running", ms: 3000 }, { id: "develop", state: "running", ms: 3100 }] });
    await wait(700);
    const nc2 = document.getElementById("wait-card");
    const shown2 = () => nc2.textContent;
    ok("other programs being busy puts the busy notice in the card", nc2.classList.contains("on") && /Your computer is busy/.test(shown2()), shown2());
    ok("the catalog-rebuilt notice shows while the rebuild is running", /set it aside and is rebuilding it/.test(shown2()), shown2());
    ok("an offline drive shows with its drive letter and an OK", /Drive M: isn't connected/.test(shown2()) && !!nc2.querySelector(".wc-ok"), shown2());
    const nb2 = () => (document.getElementById("notice-bar") || {}).textContent || "";
    const busyUp = () => /Your computer is busy/.test(shown2() + nb2()), rebuildUp = () => /rebuilding it/.test(shown2() + nb2());
    prog({ others_busy: false, steps: [{ id: "catalog", state: "done", ms: 3300 }, { id: "develop", state: "running", ms: 3800 }] });
    // What they look like just after the page has read that: still there (they fade 2 s later; #966's own card pins the 2 s). No clock: the splash
    // takes them with it when it leaves (at 5 s or so), which on a busy machine comes before the fade (#1192).
    let atRead = null;
    const done = window.__SL_CANNED.splash_progress;
    Object.defineProperty(window.__SL_CANNED, "splash_progress", { configurable: true, enumerable: true, get: () => {
      setTimeout(() => { atRead = atRead || { busy: busyUp(), rebuild: rebuildUp(), splash: !!document.getElementById("sl-loading") }; }, 20);
      return done;
    } });
    // It goes once Home has drawn and 5 s have passed: it does NOT wait for the load work (JW 2026-11-21, 24c: 14.4 s behind a 6.9 s viewport start).
    // The load work is shown as not done for the whole run; the checklist still lists it, running.
    while (performance.now() < 5100) await wait(100); // past the 5 s the checklist waits for (the splash is up until about 6.1 s)
    const asked = window.__SL_CALLS.filter((c) => c.cmd === "splash_progress").length;
    ok("the page polls splash_progress for the checklist and notices, and never asks splash_loaded", asked >= 2 && !window.__SL_CALLS.some((c) => c.cmd === "splash_loaded"), `${asked} asks`);
    const listAt = await listUp.wait(8000);
    ok("past 5 s the checklist is up with a line for each step: the backend's catalog and develop (running), Home's own", listAt !== null, stepRows().join(","));
    for (let i = 0; i < 200 && !atRead && document.getElementById("sl-loading"); i++) await wait(100);
    ok("the poll that sees the machine free and the rebuild done does not drop their notices at once", atRead ? (atRead.busy && atRead.rebuild) || !atRead.splash : !document.getElementById("sl-loading"), atRead ? JSON.stringify(atRead) : "the splash left before the poll read it");
    Object.defineProperty(window.__SL_CANNED, "splash_progress", { configurable: true, enumerable: true, writable: true, value: done });
    for (let i = 0; i < 100 && (busyUp() || rebuildUp()); i++) await wait(100);
    await wait(700);
    ok("...then both are gone and the poll does not bring them back", !busyUp() && !rebuildUp(), shown2() + "|" + nb2());
    ok("the offline drive is still there: it needs his OK (in the card on the splash, in the notice bar once the splash is gone, #1072)", /Drive M: isn't connected/.test(shown2() + nb2()), shown2() + "|" + nb2());
    const gone0 = performance.now();
    for (let i = 0; i < 100 && document.getElementById("sl-loading"); i++) await wait(200);
    ok("the splash goes once Home has drawn and 5 s have passed, with the load work still not done (it does not wait for it)", !document.getElementById("sl-loading") && performance.now() < 11000, `gone at ${Math.round(performance.now())} ms`);
    await wait(300);
    const calls = window.__SL_CALLS.map((c) => c.cmd);
    const ran = window.__SL_CALLS.find((c) => c.cmd === "bus_request" && c.args.topic === "ui.log.add" && /^splash: drawn /.test(c.args.payload.msg));
    ok("the splash logs how it ran: where, its first frame, its frame gaps", ran && /^splash: drawn in a worker; first frame \d+ ms after the page began; \d+ frames in [\d.]+ s; frame gap median [\d.]+ ms, 95th [\d.]+ ms, worst [\d.]+ ms; \d+ gap\(s\) over 50 ms(, at \d\d:\d\d:\d\d\.\d{3} \(\d+ ms\)(, \d\d:\d\d:\d\d\.\d{3} \(\d+ ms\))*)?$/.test(ran.args.payload.msg), ran && ran.args.payload.msg);
    ok("...and then tells the backend it has gone (splash_done), after that log", calls.includes("splash_done") && calls.indexOf("splash_done") > window.__SL_CALLS.indexOf(ran), calls.filter((c) => /splash|log_ui/.test(c)).join(","));
  } catch (e) {
    results.push({ name: "the splash's live checks (threw)", pass: false, detail: String((e && e.stack) || e) });
  }
  requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(() => (window.__SL_DONE = true), 1500)));
})();
