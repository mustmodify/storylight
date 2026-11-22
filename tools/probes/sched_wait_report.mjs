// Reads JW's event files and counts what background work waited on, per kind (#976, docs/design/work-scheduling.md §6.2 step 0 / §11.2).
//
//   node tools/probes/sched_wait_report.mjs <events-YYYY-MM-DD.jsonl[.gz]> [...]    (a launch's lines are the files' lines)
//   node tools/probes/sched_wait_report.mjs --selftest
//
// It reads three things, newest first: `sched.wait.rollup` (every wait of every kind, by kind and "on screen when requested"), `sched.wait`
// (one line per wait over 100 ms for the kinds that write their own), and, for logs older than #976, the `health.pause.start` / `.end` pairs
// (kind only, no subject: "on screen" is unknown there), so step 0 can be rerun from old logs.
// Prints per kind: waits, waits over 100 ms, how many of those began on screen, how many left the screen while waiting, p50/p90/max (from the
// roll-up's own buckets: quarter-octave, within 19%), the total waited, and a warning for any kind that wrote over 10 `sched.wait` lines in a
// second (it belongs on the rolled-up-only list in sched_wait.rs).
import fs from "node:fs";
import zlib from "node:zlib";

export function* lines(path) {
  const raw = fs.readFileSync(path);
  const text = (path.endsWith(".gz") ? zlib.gunzipSync(raw) : raw).toString("utf8");
  for (const l of text.split("\n")) {
    if (!l.trim()) continue;
    try { yield JSON.parse(l); } catch { /* a torn last line */ }
  }
}

const blank = () => ({ waits: 0, over100: 0, onScreenOver100: 0, left: 0, p50: [], p90: [], max: 0, sum: 0, lined: 0, legacyPauses: 0, legacyMs: 0, perSecond: new Map() });

export function summarise(events) {
  const kinds = new Map();
  const k = (name) => { if (!kinds.has(name)) kinds.set(name, blank()); return kinds.get(name); };
  const openPauses = new Map(); // task -> start ts, from before #976
  let sawNew = false;
  for (const e of events) {
    const ev = e.ev;
    if (ev === "sched.wait.rollup") {
      sawNew = true;
      const s = k(e.kind);
      s.waits += e.count; s.over100 += e.over_100ms; s.left += e.left_screen || 0; s.sum += e.sum_ms; s.max = Math.max(s.max, e.max_ms);
      if (e.on_screen) s.onScreenOver100 += e.over_100ms;
      // weight each second's quantile by its count: a rough overall p50/p90 (the exact one needs the buckets)
      s.p50.push([e.p50_ms, e.count]); s.p90.push([e.p90_ms, e.count]);
    } else if (ev === "sched.wait") {
      sawNew = true;
      const s = k(e.kind);
      s.lined += 1;
      const sec = Math.floor(Date.parse(e.t || 0) / 1000) || 0;
      s.perSecond.set(sec, (s.perSecond.get(sec) || 0) + 1);
    } else if (ev === "health.pause.start") {
      openPauses.set(e.task, Date.parse(e.t || 0));
      k(e.kind).legacyPauses += 1;
    } else if (ev === "health.pause.end") {
      const t0 = openPauses.get(e.task);
      if (t0 !== undefined) { k(e.kind).legacyMs += Date.parse(e.t || 0) - t0; openPauses.delete(e.task); }
    }
  }
  return { kinds, sawNew };
}

const weighted = (pairs, q) => {
  const total = pairs.reduce((a, [, c]) => a + c, 0);
  if (!total) return 0;
  const sorted = [...pairs].sort((a, b) => a[0] - b[0]);
  let seen = 0;
  for (const [v, c] of sorted) { seen += c; if (seen >= q * total) return v; }
  return sorted[sorted.length - 1][0];
};

export function report({ kinds, sawNew }) {
  const out = [];
  out.push(sawNew ? "kind | waits | over 100 ms | began on screen (over 100 ms) | left screen | p50 | p90 | max | total waited s | own lines" : "no sched.wait in these files: old logs, health pauses only");
  for (const [name, s] of [...kinds].sort()) {
    if (sawNew && s.waits + s.lined + s.legacyPauses === 0) continue;
    out.push(`${name} | ${s.waits} | ${s.over100} | ${s.onScreenOver100} | ${s.left} | ${Math.round(weighted(s.p50, 0.5))} | ${Math.round(weighted(s.p90, 0.9))} | ${s.max} | ${(s.sum / 1000).toFixed(1)} | ${s.lined}` + (s.legacyPauses ? ` | health.pause pairs: ${s.legacyPauses}, ${(s.legacyMs / 1000).toFixed(1)} s` : ""));
    const hot = [...s.perSecond.values()].filter((n) => n > 10).length;
    if (hot) out.push(`  WARNING: ${name} wrote over 10 sched.wait lines in ${hot} second(s): add it to ROLLED_ONLY in app/src-tauri/src/sched_wait.rs`);
  }
  return out.join("\n");
}

function selftest() {
  const ev = [
    { ev: "sched.wait.rollup", kind: "thumb", on_screen: true, count: 90, over_100ms: 12, left_screen: 3, p50_ms: 20, p90_ms: 900, max_ms: 2500, sum_ms: 9000 },
    { ev: "sched.wait.rollup", kind: "thumb", on_screen: false, count: 10, over_100ms: 5, left_screen: 0, p50_ms: 300, p90_ms: 1500, max_ms: 3000, sum_ms: 4000 },
    { ev: "sched.wait", kind: "stats", t: "2026-12-11T10:00:00.100Z" },
    { ev: "health.pause.start", kind: "exif", task: 7, t: "2026-12-11T10:00:00.000Z" },
    { ev: "health.pause.end", kind: "exif", task: 7, t: "2026-12-11T10:00:02.000Z" },
  ];
  for (let i = 0; i < 12; i++) ev.push({ ev: "sched.wait", kind: "sharpness", t: "2026-12-11T10:00:01.500Z" });
  const text = report(summarise(ev));
  const must = ["thumb | 100 | 17 | 12 | 3 |", "WARNING: sharpness", "exif | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0.0 | 0 | health.pause pairs: 1, 2.0 s"];
  for (const m of must) if (!text.includes(m)) { console.error(`selftest failed: missing "${m}" in\n${text}`); process.exit(1); }
  console.log("selftest ok");
}

if (process.argv[1]?.endsWith("sched_wait_report.mjs")) {
  if (process.argv[2] === "--selftest") selftest();
  else {
    const files = process.argv.slice(2);
    if (!files.length) { console.error("usage: sched_wait_report.mjs <events file>... | --selftest"); process.exit(2); }
    const all = [];
    for (const f of files) for (const e of lines(f)) all.push(e);
    console.log(report(summarise(all)));
  }
}
