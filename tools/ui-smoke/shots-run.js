// Screenshots of the processing cover (#939) from the ui-smoke page, for judging it as UI. Nothing of JW's: the page is the stub's, and the
// picture is a stand-in drawn here (a made-up landscape on a canvas). No app is launched.
//
//   node tools/ui-smoke/build.js <out.html> --boot && node tools/ui-smoke/shots-run.js <out.html> <outdir> [chrome.exe]
// Writes <outdir>/full-view-before.png, full-view-cover.png, full-view-cover-no-thumbnail.png.
const { spawn } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");
const page = path.resolve(process.argv[2] || "");
const outDir = path.resolve(process.argv[3] || ".");
const chromePath = process.argv[4] || "C:/Program Files/Google/Chrome/Application/chrome.exe";
if (!fs.existsSync(page)) {
  console.error("usage: node tools/ui-smoke/shots-run.js <ui-smoke.html> <outdir> [chrome.exe]");
  process.exit(2);
}
fs.mkdirSync(outDir, { recursive: true });
const port = 9800 + Math.floor(Math.random() * 150);
const profile = fs.mkdtempSync(path.join(os.tmpdir(), "sl-shots-"));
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
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      if (d.id && pending.has(d.id)) pending.get(d.id)(d);
    };
    const call = (method, params = {}) => new Promise((r) => {
      const n = ++id;
      pending.set(n, r);
      ws.send(JSON.stringify({ id: n, method, params }));
    });
    const run = async (expression) => {
      const r = await call("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
      if (r.result && r.result.exceptionDetails) throw new Error(JSON.stringify(r.result.exceptionDetails.exception || r.result.exceptionDetails.text).slice(0, 400));
      return r.result && r.result.result && r.result.result.value;
    };
    const shot = async (name) => {
      await sleep(700); // the page's 400 ms follow tick and the images settle
      const r = await call("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(path.join(outDir, name), Buffer.from(r.result.data, "base64"));
      console.log("wrote", path.join(outDir, name));
    };
    await call("Runtime.enable");
    await call("Page.enable");
    await call("Emulation.setDeviceMetricsOverride", { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });
    await call("Page.navigate", { url: "file:///" + page.split(path.sep).join("/") });
    await sleep(9000); // the splash has to finish
    // the stand-in picture: a made-up landscape (sky, sun, hills, water), sharp and blurred, as data URLs
    await run(`(() => {
      const draw = (blur) => {
        const c = document.createElement("canvas"); c.width = 1536; c.height = 1024;
        const x = c.getContext("2d");
        if (blur) x.filter = "blur(18px)";
        const sky = x.createLinearGradient(0, 0, 0, 640); sky.addColorStop(0, "#2b4a7a"); sky.addColorStop(0.6, "#e9a56a"); sky.addColorStop(1, "#f6d48c");
        x.fillStyle = sky; x.fillRect(-40, -40, 1620, 700);
        x.fillStyle = "#fff3c4"; x.beginPath(); x.arc(1080, 470, 70, 0, 7); x.fill();
        x.fillStyle = "#5a4a58"; x.beginPath(); x.moveTo(-40, 640); for (let i = 0; i <= 16; i++) x.lineTo(i * 100 - 40, 520 + 70 * Math.sin(i * 0.9) + 30 * Math.sin(i * 2.3)); x.lineTo(1640, 700); x.lineTo(-40, 700); x.fill();
        x.fillStyle = "#22384f"; x.fillRect(-40, 640, 1620, 420);
        for (let i = 0; i < 40; i++) { x.fillStyle = "rgba(246,212,140," + (0.12 + 0.2 * Math.random()) + ")"; x.fillRect(1000 + Math.random() * 160 - 80, 650 + i * 9, 40 + Math.random() * 120, 3); }
        return c.toDataURL("image/jpeg", 0.9);
      };
      window.__standSharp = draw(false); window.__standBlur = draw(true); return true;
    })()`);
    await run(`(() => {
      showView("library");
      if (typeof openCollection === "undefined" || !openCollection) openCollection = { name: "Stand-in shoot", path: "E:/x" };
      const frames = ["a", "b", "c"].map((n) => ({ filename: n + ".cr3", path: "E:/x/" + n + ".cr3", captured: "10:0" + n }));
      const g = { key: "fv", uuid: "u-fv", is_stack: true, count: 3, start: 0, end: 0, frames, name: "Stand-in" };
      expandStack(g, null);
      fullViewOpen("E:/x/b.cr3", g);
      const pic = document.querySelector("#fullview .fv-pic"); pic.src = window.__standSharp; pic.hidden = false;
      for (const im of document.querySelectorAll("#fullview img")) { if (im !== pic) im.src = window.__standSharp; }
      return true;
    })()`);
    await run(`(() => { const b = [...document.querySelectorAll("button")].find((x) => x.textContent.trim() === "OK" && x.offsetParent); if (b) b.click(); return true; })()`); // the stub's own "drive not connected" toast
    await shot("full-view-before.png");
    await run(`(() => {
      window.__SL_EMIT("bus://message", { topic: "processing.changed", payload: { path: "E:/x/b.cr3", label: null, gen: 1, ttl_ms: 120000 }, origin: "backend" });
      paintProcessing();
      const im = document.querySelector("#processing-cover-layer .pc-img"); im.onerror = null; im.src = window.__standBlur; im.hidden = false;
      return processingShown();
    })()`);
    await shot("full-view-cover.png");
    await run(`(() => { const im = document.querySelector("#processing-cover-layer .pc-img"); im.removeAttribute("src"); im.hidden = true; return true; })()`);
    await shot("full-view-cover-no-thumbnail.png");
    code = 0;
  } catch (e) {
    console.log("failed:", String((e && e.stack) || e));
  } finally {
    chrome.kill();
    setTimeout(() => process.exit(code), 300);
  }
})();
