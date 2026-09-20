// Usage: node tools/probes/bus_mem_probe.mjs
// SHL-28: what bus.js's always-on subscriber and the never-shrinking maps cost, in V8 (WebView2's engine).
import { spawn } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const CHROME = "C:/Program Files/Google/Chrome/Application/chrome.exe";
const port = 9800 + Math.floor(Math.random() * 100);
const dir = mkdtempSync(join(tmpdir(), "busmem-"));
const chrome = spawn(CHROME, [`--remote-debugging-port=${port}`, "--headless=new", `--user-data-dir=${dir}`, "--enable-precise-memory-info", "--js-flags=--expose-gc", "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let targets;
for (let i = 0; i < 50; i++) { try { targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json(); if (targets.length) break; } catch {} await sleep(200); }
const ws = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0; const pending = new Map();
ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { pending.get(d.id)(d.result); pending.delete(d.id); } };
const send = (method, params = {}) => new Promise((r) => { const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); });

const code = `(async () => {
  const heap = () => { gc(); gc(); return performance.memory.usedJSHeapSize; };
  // A Frame as the backend sends it (crates/library Frame: path, filename, captured, epoch, mtime, size, phash, raw).
  const frame = (c, i) => ({
    path: "E:/Photos/2026/2026-10-" + String(1 + (c % 28)).padStart(2, "0") + "/BH1A" + String(1000 + i).padStart(4, "0") + ".CR3",
    filename: "BH1A" + String(1000 + i).padStart(4, "0") + ".CR3",
    captured: "2026-10-12 14:03:" + String(i % 60).padStart(2, "0"),
    epoch: 1760000000 + i * 3, mtime: 1760000000 + i * 3, size: 28000000 + i, phash: (i * 2654435761 >>> 0).toString(16).padStart(8, "0") + "deadbeef", raw: true,
  });
  const groupings = (c, n) => { const g = []; for (let i = 0; i < n; i += 6) g.push({ key: "k" + c + "-" + i, anchor_file: "BH1A" + i + ".CR3", start: "2026-10-12 14:03", end: "2026-10-12 14:05", count: 6, name: null, seed: i, is_stack: false, uuid: null, frames: Array.from({ length: Math.min(6, n - i) }, (_, j) => frame(c, i + j)) }); return g; };
  const out = {};
  let h0, h1;
  // thumbVersions: one entry per frame seen.
  await new Promise(r=>setTimeout(r,300)); h0 = heap(); const tv = new Map(); for (let i = 0; i < 180000; i++) tv.set("E:/Photos/2026/2026-10-01/BH1A" + i + ".CR3", 1760000000 + i); await new Promise(r=>setTimeout(r,300)); h1 = heap();
  out.heapMB_thumbVersions_180000 = +((h1 - h0) / 1048576).toFixed(1);
  const g1800 = groupings(0, 1800);
  const text = JSON.stringify({ groupings: g1800 });
  out.payloadBytes1800 = text.length;
  const times = []; for (let k = 0; k < 30; k++) { const t = performance.now(); JSON.stringify({ groupings: g1800 }); times.push(performance.now() - t); }
  times.sort((a, b) => a - b); out.stringifyMs1800 = { p50: +times[15].toFixed(2), max: +times[29].toFixed(2) };
  const g400 = groupings(0, 400); const t400 = []; for (let k = 0; k < 30; k++) { const t = performance.now(); JSON.stringify({ groupings: g400 }); t400.push(performance.now() - t); }
  t400.sort((a, b) => a - b); out.stringifyMs400 = { p50: +t400[15].toFixed(2), bytes: JSON.stringify({ groupings: g400 }).length };
  // 500 retained payload strings of that size (the CAP) vs 500 small ones.
  h0 = heap(); let keep = []; for (let k = 0; k < 500; k++) keep.push(JSON.stringify({ groupings: groupings(k, 1800) }) + k); h1 = heap();
  out.heapMB_500_big_payloads = +((h1 - h0) / 1048576).toFixed(1); keep = null;
  h0 = heap(); keep = []; for (let k = 0; k < 500; k++) keep.push(JSON.stringify({ path: "E:/Photos/2026/x/BH1A" + k + ".CR3", flag: "pick", n: k })); h1 = heap();
  out.heapMB_500_small_payloads = +((h1 - h0) / 1048576).toFixed(2); keep = null;
  // groupingsCache: 100 collections of 1800 frames each.
  h0 = heap(); const cache = new Map(); for (let c = 0; c < 100; c++) cache.set("e:/photos/c" + c, groupings(c, 1800)); h1 = heap();
  out.heapMB_groupingsCache_100x1800 = +((h1 - h0) / 1048576).toFixed(1);
  const cache10 = new Map(); h0 = heap(); for (let c = 0; c < 10; c++) cache10.set("e:/photos/c" + c, groupings(c, 1800)); h1 = heap();
  out.heapMB_groupingsCache_10x1800 = +((h1 - h0) / 1048576).toFixed(1);
  return JSON.stringify(out, null, 1);
})()`;
const r = await send("Runtime.evaluate", { expression: code, awaitPromise: true, returnByValue: true });
console.log(r.result.value ?? JSON.stringify(r));
ws.close(); chrome.kill(); process.exit(0);
