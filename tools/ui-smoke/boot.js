// The boot page (build.js --boot): the app over the stub bus with no checks. It loads, and when the first idle frame has come it says so.
// realframe-run.js --boot loads it in real time and fails on any uncaught ReferenceError or TypeError from the load to then: a timer, an
// observer or an IPC reply that asked a script which had not run yet (the Tech Lead's rule, 2026-10-11).
window.__SL_RESULTS = [];
requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(() => (window.__SL_DONE = true), 1500)));
