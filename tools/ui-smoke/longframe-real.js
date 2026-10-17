// Shows that Chrome (the engine WebView2 is built on) produces the long-animation-frame entries ui/bus.js reads, with the script
// attribution it relies on (#762). The smoke run's clock is virtual, so a real busy loop is timed here, in real time.
//   node tools/ui-smoke/longframe-real.js [chrome.exe]
// A page with a timer callback and a click handler that each busy-loop for 120 ms is served over http (a page loaded from file:// hides
// the attribution: its scripts are cross-origin to the browser), clicked, and the long-animation-frame entries printed. Expect two frames of
// about 120 ms, one naming busyForTheLongFrameCheck from a timer and one naming clickBusy from the click, each with file and position.
const http = require("http");
const { spawn } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");
const chromePath = process.argv[2] || "C:/Program Files/Google/Chrome/Application/chrome.exe";
const SCRIPT = `window.__seen = [];
new PerformanceObserver((l) => window.__seen.push(...l.getEntries())).observe({ type: "long-animation-frame", buffered: true });
function busyForTheLongFrameCheck() { const t0 = performance.now(); while (performance.now() - t0 < 120) {} }
setTimeout(busyForTheLongFrameCheck, 0);
document.addEventListener("click", function clickBusy() { busyForTheLongFrameCheck(); });`;
const server = http.createServer((req, res) => {
  if (req.url === "/p.js") {
    res.setHeader("content-type", "text/javascript");
    res.end(SCRIPT);
  } else {
    res.setHeader("content-type", "text/html");
    res.end('<html><body><script src="p.js"></script></body></html>');
  }
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
(async () => {
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const web = server.address().port;
  const port = 9300 + Math.floor(Math.random() * 500);
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "sl-longframe-"));
  const chrome = spawn(chromePath, [`--remote-debugging-port=${port}`, "--headless=new", "--disable-gpu", `--user-data-dir=${profile}`, `http://127.0.0.1:${web}/`], { stdio: "ignore" });
  try {
    let t;
    for (let i = 0; i < 50 && !t; i++) {
      try {
        t = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((x) => x.type === "page");
      } catch (_) {}
      if (!t) await sleep(200);
    }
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
    await sleep(1500);
    await call("Input.dispatchMouseEvent", { type: "mousePressed", x: 10, y: 10, button: "left", clickCount: 1 });
    await call("Input.dispatchMouseEvent", { type: "mouseReleased", x: 10, y: 10, button: "left", clickCount: 1 });
    await sleep(800);
    const r = await call("Runtime.evaluate", {
      expression: `JSON.stringify(window.__seen.filter((e) => e.duration >= 100 && e.scripts.length).map((e) => ({ duration: e.duration, blockingDuration: e.blockingDuration, renderStart: e.renderStart,
        scripts: e.scripts.map((s) => ({ invoker: s.invoker, sourceFunctionName: s.sourceFunctionName, sourceURL: s.sourceURL.split("/").pop(), sourceCharPosition: s.sourceCharPosition, duration: s.duration })) })))`,
      returnByValue: true,
    });
    console.log(r.result.result.value);
  } finally {
    chrome.kill();
    server.close();
    setTimeout(() => process.exit(0), 300);
  }
})();
