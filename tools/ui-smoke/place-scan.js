// The page never splits or joins a location by hand (#1070 A3, JW 12-15: "Files are core"). The backend says what to show: every reply that carries a photo or a folder
// carries `path` (the key, unchanged), `shown` (the platform's own form) and `name` (the leaf). A slash rule in ui/*.js is a second implementation of
// ingest::location, so the build fails on one.
//
// PENDING counts the sites still to convert, per file. It may only go DOWN (a number that is too high fails as well, so the table cannot hide a fix) and is empty when
// A3 is done. A file that is not listed has none allowed. Comment lines are not scanned.
//
// What counts: a regex literal that holds both separators (`[\\/]`), a `.replace(/\\/g` or `.replace(/\//g` that swaps one for the other, `lastIndexOf("/")` and `lastIndexOf("\\")`.
const fs = require("fs");
const path = require("path");

const PENDING = {"main.js": 1};

const RULES = [
  { name: "a regex over both separators", re: /\[\\\\\/\]|\[\/\\\\\]/ },
  { name: "a slash swap", re: /\.replace\(\/\\\\\/g|\.replace\(\/\\\/\/g/ },
  { name: "a last-separator search", re: /lastIndexOf\((["'])(\/|\\\\)\1\)/ },
];

// Lines that split on a separator but are not about a place a person keeps photos in: each is named here with its reason (so PENDING counts only real sites).
const NOT_PLACES = [
  { file: "fullview.js", has: 'EvLog.click("open.fullview"', why: "the usage log's photo label (a name for counting), not a place shown or used" },
  { file: "fullview.js", has: 'EvLog.ask("fullview"', why: "the usage log's photo label (a name for counting), not a place shown or used" },
  { file: "bus.js", has: "const fileOf = (u)", why: "the leaf of a script URL in a bus error text, not a place" },
  { file: "main.js", has: "JS error: ${e.message}", why: "the leaf of the page's own script URL in an error line, not a place" },
  { file: "import_basket.js", has: "const sub = snap.sub.split(", why: "the subfolder text the person typed in the card, tidied (stray separators and spaces) before it is kept for next time: a typed name, not a stored place; the backend resolves and checks it (import_dest_resolve)" },
];

function scan(root) {
  const dir = path.join(root, "ui");
  const found = {};
  for (const f of fs.readdirSync(dir).filter((x) => x.endsWith(".js")).sort()) {
    fs.readFileSync(path.join(dir, f), "utf8").split(/\r?\n/).forEach((line, i) => {
      if (/^\s*(\/\/|\*|\/\*)/.test(line)) return;
      if (NOT_PLACES.some((n) => n.file === f && line.includes(n.has))) return;
      for (const r of RULES) if (r.re.test(line)) (found[f] = found[f] || []).push({ line: i + 1, rule: r.name, text: line.trim().slice(0, 110) });
    });
  }
  return found;
}

// -> [{file, line, text}] problems for build.js
function check(root, pending = PENDING) {
  const found = scan(root);
  const problems = [];
  for (const f of new Set([...Object.keys(found), ...Object.keys(pending)])) {
    const sites = found[f] || [];
    const allowed = pending[f] || 0;
    if (sites.length > allowed) {
      for (const s of sites.slice(allowed)) problems.push({ file: `ui/${f}`, line: s.line, text: `${s.rule} (the backend gives path/shown/name; ${allowed} allowed here, ${sites.length} found): ${s.text}` });
    } else if (sites.length < allowed) {
      problems.push({ file: `ui/${f}`, line: 0, text: `${sites.length} found, ${allowed} still listed in tools/ui-smoke/place-scan.js PENDING: lower it` });
    }
  }
  return problems;
}

module.exports = { check, scan, PENDING, NOT_PLACES };
if (require.main === module) {
  const root = path.resolve(__dirname, "..", "..");
  const counts = {};
  for (const [f, s] of Object.entries(scan(root))) counts[f] = s.length;
  console.log(JSON.stringify(counts, null, 1));
  const p = check(root);
  console.log(p.length ? `${p.length} problem(s)` : "place-scan: ok");
  process.exit(p.length ? 1 : 0);
}
