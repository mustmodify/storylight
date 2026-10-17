// Run the baseline page (build.js --baseline) in headless Chrome in real time and print its JSON.
//   node tools/ui-smoke/baseline-run.js <baseline.html> [chrome.exe]
// Chrome is started with a DevTools port, the page is opened, and we wait for window.__baselineDone.
const { spawn } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");
const page = path.resolve(process.argv[2] || "");
const chromePath = process.argv[3] || "C:/Program Files/Google/Chrome/Application/chrome.exe";
if (!fs.existsSync(page)) {
  console.error("usage: node tools/ui-smoke/baseline-run.js <baseline.html> [chrome.exe]");
  process.exit(2);
}
const port = 9300 + Math.floor(Math.random() * 500);
const profile = fs.mkdtempSync(path.join(os.tmpdir(), "sl-baseline-"));
const chrome = spawn(chromePath, [`--remote-debugging-port=${port}`, "--headless=new", "--disable-gpu", `--user-data-dir=${profile}`, "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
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
    let result = null;
    for (let i = 0; i < 300; i++) {
      await sleep(500);
      const r = await call("Runtime.evaluate", { expression: "window.__baselineDone ? document.getElementById('baseline-out').textContent : null", returnByValue: true });
      if (r.result && r.result.result && r.result.result.value) {
        result = r.result.result.value;
        break;
      }
    }
    console.log(result || '{"error":"the baseline did not finish in 150 s"}');
  } finally {
    chrome.kill();
    setTimeout(() => process.exit(0), 300);
  }
})();
