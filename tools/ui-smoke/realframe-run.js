// The real-frame run (Tech Lead, 2026-10-11): the normal ui-smoke run is in virtual time, where animation frames do not fire, so the
// checks that need real frames (the store's next-frame batching, the long-frame and input-timing observers) skip there. This runs the
// same page in headless Chrome in real time over the DevTools port and counts a SKIP as a FAILURE: a check that always skips tests
// nothing. Part of landing any change to ui/bus.js, ui/state/ or the devboard.
//
//   node tools/ui-smoke/build.js out.html && node tools/ui-smoke/realframe-run.js out.html [chrome.exe]
const { spawn } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");
const bootMode = process.argv.includes("--boot"); // the boot page: also fail on an uncaught ReferenceError or TypeError from load to the first idle frame
const page = path.resolve(process.argv[2] || "");
const chromePath = process.argv.slice(3).find((a) => !a.startsWith("--")) || "C:/Program Files/Google/Chrome/Application/chrome.exe";
if (!fs.existsSync(page)) {
  console.error("usage: node tools/ui-smoke/realframe-run.js <ui-smoke.html> [chrome.exe]");
  process.exit(2);
}
const port = 9300 + Math.floor(Math.random() * 500);
const profile = fs.mkdtempSync(path.join(os.tmpdir(), "sl-realframe-"));
const chrome = spawn(chromePath, [`--remote-debugging-port=${port}`, "--headless=new", "--disable-gpu", `--user-data-dir=${profile}`, "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let code = 1;
(async () => {
  try {
    let targets;
    for (let i = 0; i < 50; i++) {
      try {
        targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
        if (targets.some((t) => t.type === "page")) break;
      } catch (_) {}
      await sleep(200);
    }
    const t = targets.find((x) => x.type === "page");
    const ws = new WebSocket(t.webSocketDebuggerUrl);
    await new Promise((r) => (ws.onopen = r));
    let id = 0;
    const pending = new Map();
    const scriptErrors = []; // an uncaught ReferenceError or TypeError from load on: a call into a script that had not run yet, or into nothing
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      if (d.id && pending.has(d.id)) pending.get(d.id)(d);
      if (d.method === "Runtime.exceptionThrown") {
        const x = d.params.exceptionDetails || {};
        const text = String((x.exception && (x.exception.description || x.exception.className)) || x.text || "");
        if (/(ReferenceError|TypeError)/.test(text)) scriptErrors.push(text.split("\n")[0].slice(0, 240));
      }
    };
    const call = (method, params = {}) => new Promise((r) => {
      const n = ++id;
      pending.set(n, r);
      ws.send(JSON.stringify({ id: n, method, params }));
    });
    await call("Runtime.enable");
    await call("Page.enable");
    // JW's window, 2194 x 1234, unless SL_WINDOW=WxH says otherwise (the checks that measure layout depend on the size)
    const win = /^(\d+)x(\d+)$/.exec(process.env.SL_WINDOW || "2194x1234");
    if (win) await call("Emulation.setDeviceMetricsOverride", { width: +win[1], height: +win[2], deviceScaleFactor: 1, mobile: false });
    // this run draws real frames: the checks that need one run here and skip in the normal (virtual-time) run (#775)
    await call("Page.addScriptToEvaluateOnNewDocument", { source: "window.__SL_REAL_FRAMES = true;" });
    // SL_SLOW_IMAGES=<ms>[:<part of the address>]: every <img> (only those whose address has that part, if given) starts loading that much late, as on a starved machine (a test run is at Idle priority, #1007): a check that
    // lets the page load images it did not mark known, and then reads the DOM after a moment, fails here at once, not once in six runs (#1052).
    const [slowMs, slowPart = ""] = String(process.env.SL_SLOW_IMAGES || "").split(":");
    const slowImages = Number(slowMs) || 0;
    if (slowImages > 0) {
      await call("Page.addScriptToEvaluateOnNewDocument", {
        source: `(() => { const d = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, "src"); Object.defineProperty(HTMLImageElement.prototype, "src", { get() { return d.get.call(this); }, set(v) { if (String(v).includes(${JSON.stringify(slowPart)})) setTimeout(() => d.set.call(this, v), ${slowImages}); else d.set.call(this, v); }, configurable: true }); })();`,
      });
    }
    await call("Page.navigate", { url: "file:///" + page.split(path.sep).join("/") });
    let results = null;
    let endMark;
    for (let i = 0; i < 600; i++) {
      await sleep(500);
      const r = await call("Runtime.evaluate", { expression: "window.__SL_DONE ? JSON.stringify({ results: window.__SL_RESULTS, end: window.__SL_END, stopped: window.__SL_STOPPED }) : null", returnByValue: true });
      if (r.result && r.result.result && r.result.result.value) {
        const got = JSON.parse(r.result.result.value);
        results = got.results || [];
        endMark = got.end;
        break;
      }
    }
    if (!results) {
      console.log("the suite did not finish in 300 s");
      code = 1;
      return;
    }
    const failed = results.filter((x) => !x.pass);
    const skipped = results.filter((x) => x.skipped);
    console.log(`real-frame run: ${results.length - failed.length - skipped.length}/${results.length - skipped.length} passed, ${skipped.length} skipped (each counts as a failure here)`);
    for (const x of failed) console.log(`FAIL  ${x.name}${x.detail ? "\n        " + x.detail : ""}`);
    for (const x of skipped) console.log(`SKIP  ${x.name}${x.detail ? "\n        " + x.detail : ""}`);
    const bad = bootMode ? scriptErrors : [];
    for (const e of bad) console.log(`ERROR  uncaught ${e}`);
    // The suite's last statement records an end mark (window.__SL_END = the number of checks): without it the run stopped part-way (a throw in the
    // async part), whatever the count printed above says.
    const stopped = !bootMode && typeof endMark !== "number";
    if (stopped) console.log(`FAIL  the suite stopped after ${results.length} checks: its end mark is missing`);
    code = failed.length || skipped.length || bad.length || stopped ? 1 : 0;
  } finally {
    chrome.kill();
    setTimeout(() => process.exit(code), 300);
  }
})();
