// Usage: node tools/probes/shimmer_probe.mjs [tiles=100] [seconds=6]
// SHL-51: main-thread cost of N pending-thumbnail placeholders under three animations.
// Launches headless Chrome with a DevTools port, loads a page with N `.thumb.ph` tiles
// using the real CSS from ui/index.html, and reads Performance metrics + a trace summary.
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const CHROME = "C:/Program Files/Google/Chrome/Application/chrome.exe";
const N = Number(process.argv[2] || 100);
const SECS = Number(process.argv[3] || 6);
const html = readFileSync(new URL("../../ui/index.html", import.meta.url), "utf8");
const grab = (re) => { const m = html.match(re); if (!m) throw new Error("css not found " + re); return m[0]; };
const thumb = grab(/\.thumb \{[^}]*\}/);
const ph = grab(/\.thumb\.ph \{[\s\S]*?\n    \}/);
const kf = grab(/@keyframes thumb-wait \{[^\n]*\}/);

const variants = {
  "background-position (today)": `${thumb}\n${ph}\n${kf}`,
  "opacity pulse": `${thumb}\n.thumb.ph{background:#202024;box-shadow:inset 0 0 0 1px #34343a;animation:pulse 1.4s ease-in-out infinite}\n@keyframes pulse{0%,100%{opacity:.55}50%{opacity:1}}`,
  "no animation": `${thumb}\n.thumb.ph{background:#202024;box-shadow:inset 0 0 0 1px #34343a}`,
};

const port = 9400 + Math.floor(Math.random() * 400);
const dir = mkdtempSync(join(tmpdir(), "shimmer-"));
const chrome = spawn(CHROME, [`--remote-debugging-port=${port}`, "--headless=new", `--user-data-dir=${dir}`, "--window-size=1400,900", "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let targets;
for (let i = 0; i < 50; i++) { try { targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json(); if (targets.length) break; } catch {} await sleep(200); }
const page = targets.find((t) => t.type === "page");
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0; const pending = new Map(); const events = [];
ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { pending.get(d.id)(d.result); pending.delete(d.id); } else if (d.method) events.push(d); };
const send = (method, params = {}) => new Promise((r) => { const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); });

await send("Performance.enable");
await send("Page.enable");
const metric = (ms, n) => ms.metrics.find((m) => m.name === n).value;
const rows = [];
for (const [name, css] of Object.entries(variants)) {
  const tiles = Array.from({ length: N }, () => `<img class="thumb ph">`).join("");
  const doc = `<!doctype html><meta charset=utf-8><style>body{margin:0;background:#1c1c1f}#g{display:grid;grid-template-columns:repeat(auto-fill,168px);gap:8px;padding:10px}${css}</style><div id=g>${tiles}</div>`;
  const f = join(dir, "p.html"); writeFileSync(f, doc);
  await send("Page.navigate", { url: "file:///" + f.replace(/\\/g, "/") });
  await sleep(1500);
  events.length = 0;
  await send("Tracing.start", { categories: "devtools.timeline,cc,viz,gpu", transferMode: "ReturnAsStream" });
  const a = await send("Performance.getMetrics");
  await sleep(SECS * 1000);
  const b = await send("Performance.getMetrics");
  const done = new Promise((r) => { const iv = setInterval(() => { const e = events.find((x) => x.method === "Tracing.tracingComplete"); if (e) { clearInterval(iv); r(e); } }, 50); });
  await send("Tracing.end");
  const end = await done;
  let text = "";
  for (;;) { const r = await send("IO.read", { handle: end.params.stream }); text += r.data; if (r.eof) break; }
  const trace = JSON.parse(text);
  const evs = (trace.traceEvents || trace);
  const sum = (n) => { const x = evs.filter((e) => e.name === n && e.ph === "X"); return { n: x.length, ms: x.reduce((s, e) => s + (e.dur || 0), 0) / 1000 }; };
  const d = (n) => (metric(b, n) - metric(a, n));
  rows.push({
    variant: name,
    "main thread busy ms/s": +(d("TaskDuration") * 1000 / SECS).toFixed(2),
    "script ms/s": +(d("ScriptDuration") * 1000 / SECS).toFixed(2),
    "style ms/s": +(d("RecalcStyleDuration") * 1000 / SECS).toFixed(2),
    "layout ms/s": +(d("LayoutDuration") * 1000 / SECS).toFixed(2),
    "Paint events/s": +(sum("Paint").n / SECS).toFixed(1),
    "Paint ms/s": +(sum("Paint").ms / SECS).toFixed(2),
    "UpdateLayerTree/s": +(sum("UpdateLayerTree").n / SECS).toFixed(1),
    "Commit/s": +(sum("Commit").n / SECS).toFixed(1),
  });
}
console.log(`N=${N} placeholders, ${SECS} s each, Chrome ${(await send("Browser.getVersion")).product}`);
console.table(rows);
ws.close(); chrome.kill();
process.exit(0);
