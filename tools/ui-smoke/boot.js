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
    const nc = document.querySelector("#sl-loading .sl-notices");
    ok("the launch splash's notice card shows a notice and fades in", !!nc && nc.classList.contains("on") && /A notice from the launch/.test(nc.textContent), nc && nc.outerHTML.slice(0, 200));
    L.clearNotice("boot-test");
    await wait(400);
    ok("...and clearing it fades the card out", !nc.classList.contains("on") && nc.querySelectorAll(".sl-notice").length === 0);
    // A busy machine stands it down on the SECOND health sample below the floor (#136, #562); the first is the launch spike.
    const decided = () => window.__SL_CALLS.filter((c) => c.cmd === "log_ui" && /^splash: health/.test(c.args.msg)).length;
    window.__SL_EMIT("health://tick", { score: 0.9, band: "orange" });
    ok("the first health sample is not judged", decided() === 0);
    window.__SL_EMIT("health://tick", { score: 0.9, band: "orange" });
    await wait(200);
    const s0 = await count();
    await wait(400);
    const after = (await count()) - s0;
    ok("a second health sample below 1.5 stops the animation, and says so", after === 0 && decided() === 1, `${after} frames after it stopped; ${decided()} decisions logged`);
    ok("...and the splash is still on screen, not removed", !!document.getElementById("sl-loading"));
    // It goes when Home has drawn, 5 s have passed and the load work is done (JW 2026-11-21: "the entire point of the splash screen is
    // to do any work needed to load so that the app will be ready to go when the splash screen is over"): while the backend says the
    // GPU viewport isn't ready, it stays.
    window.__SL_CANNED.splash_loaded = false;
    const since = performance.now();
    while (performance.now() - since < 6000) await wait(250);
    const asked = window.__SL_CALLS.filter((c) => c.cmd === "splash_loaded").length;
    ok("the splash stays up while the load work isn't done, asking the backend", !!document.getElementById("sl-loading") && asked >= 2, `${asked} asks`);
    window.__SL_CANNED.splash_loaded = true;
    for (let i = 0; i < 100 && document.getElementById("sl-loading"); i++) await wait(200);
    ok("the splash goes once Home has drawn", !document.getElementById("sl-loading"));
    await wait(300);
    const calls = window.__SL_CALLS.map((c) => c.cmd);
    const ran = window.__SL_CALLS.find((c) => c.cmd === "log_ui" && /^splash: drawn /.test(c.args.msg));
    ok("the splash logs how it ran: where, its first frame, its frame gaps", ran && /^splash: drawn in a worker; first frame \d+ ms after the page began; \d+ frames in [\d.]+ s; frame gap median [\d.]+ ms, 95th [\d.]+ ms, worst [\d.]+ ms; \d+ gap\(s\) over 50 ms(, at \d\d:\d\d:\d\d\.\d{3} \(\d+ ms\)(, \d\d:\d\d:\d\d\.\d{3} \(\d+ ms\))*)?$/.test(ran.args.msg), ran && ran.args.msg);
    ok("...and then tells the backend it has gone (splash_done), after that log", calls.includes("splash_done") && calls.indexOf("splash_done") > window.__SL_CALLS.indexOf(ran), calls.filter((c) => /splash|log_ui/.test(c)).join(","));
  } catch (e) {
    results.push({ name: "the splash's live checks (threw)", pass: false, detail: String((e && e.stack) || e) });
  }
  requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(() => (window.__SL_DONE = true), 1500)));
})();
