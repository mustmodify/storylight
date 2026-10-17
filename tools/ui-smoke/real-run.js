// Run the smoke page (build.js) in headless Chrome in REAL time, with real animation frames, and print the result. A skip counts as a failure here.
//   node tools/ui-smoke/real-run.js <ui-smoke.html> [chrome.exe]
// The normal run uses virtual time (README), where animation frames may not fire and a few checks skip with a reason: a check that always
// skips tests nothing. This run is where those checks are proven. Run it when a change touches ui/bus.js, ui/state/ or ui/devboard.js, and
// say so in the landing note. Exit code 0 only if every check passed and none skipped.
const { spawn } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");
const page = path.resolve(process.argv[2] || "");
const chromePath = process.argv[3] || "C:/Program Files/Google/Chrome/Application/chrome.exe";
if (!fs.existsSync(page)) {
  console.error("usage: node tools/ui-smoke/real-run.js <ui-smoke.html> [chrome.exe]");
  process.exit(2);
}
const port = 9300 + Math.floor(Math.random() * 500);
const profile = fs.mkdtempSync(path.join(os.tmpdir(), "sl-realrun-"));
const chrome = spawn(chromePath, [`--remote-debugging-port=${port}`, "--headless=new", "--disable-gpu", `--user-data-dir=${profile}`, "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
(async () => {
  let code = 1;
  try {
    let targets;
    for (let i = 0; i < 50; i++) {
      try {
        targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
        if (targets.some((t) => t.type === "page")) break;
      } catch (_) {}
      await sleep(200);
    }
    const ws = new WebSocket(targets.find((x) => x.type === "page").webSocketDebuggerUrl);
    await new Promise((r) => (ws.onopen = r));
    let id = 0;
    const pending = new Map();
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      if (d.id && pending.has(d.id)) pending.get(d.id)(d);
    };
    const call = (method, params = {}) => new Promise((r) => {
      const n = ++id;
      pending.set(n, r);
      ws.send(JSON.stringify({ id: n, method, params }));
    });
    await call("Page.enable");
    await call("Emulation.setDeviceMetricsOverride", { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });
    await call("Page.navigate", { url: "file:///" + page.split(path.sep).join("/") });
    const started = Date.now();
    let out = null;
    while (Date.now() - started < 600000) {
      await sleep(1000);
      const r = await call("Runtime.evaluate", {
        expression: "window.__SL_DONE ? JSON.stringify(window.__SL_RESULTS.map(({ name, pass, skipped, detail }) => ({ name, pass, skipped: !!skipped, detail }))) : null",
        returnByValue: true,
      });
      if (r.result && r.result.result && r.result.result.value) {
        out = JSON.parse(r.result.result.value);
        break;
      }
    }
    if (!out) {
      console.log("FAIL  the smoke page did not finish in 10 minutes");
    } else {
      const failed = out.filter((r) => !r.pass);
      const skipped = out.filter((r) => r.skipped);
      for (const r of failed) console.log(`FAIL  ${r.name}${r.detail ? "\n        " + String(r.detail).slice(0, 400) : ""}`);
      for (const r of skipped) console.log(`SKIP counts as a failure here  ${r.name}${r.detail ? "\n        " + String(r.detail).slice(0, 400) : ""}`);
      console.log(`${out.length - failed.length - skipped.length}/${out.length} passed in real time, ${skipped.length} skipped, ${((Date.now() - started) / 1000).toFixed(0)} s`);
      code = failed.length || skipped.length ? 1 : 0;
    }
  } finally {
    chrome.kill();
    setTimeout(() => process.exit(code), 300);
  }
})();
