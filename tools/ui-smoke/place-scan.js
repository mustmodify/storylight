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

const PENDING = {"analysis.js": 1, "bus.js": 1, "collection-open.js": 1, "collection-scan.js": 1, "develop.js": 1, "export.js": 2, "frame-actions.js": 1, "frame-flags.js": 2, "fullview.js": 8, "hdr.js": 1, "home.js": 2, "import_basket.js": 1, "library-base.js": 3, "main.js": 6, "open-photo.js": 5, "palette.js": 4, "paste.js": 1, "previewview.js": 2, "privacy.js": 2, "renderfill.js": 1};

const RULES = [
  { name: "a regex over both separators", re: /\[\\\\\/\]|\[\/\\\\\]/ },
  { name: "a slash swap", re: /\.replace\(\/\\\\\/g|\.replace\(\/\\\/\/g/ },
  { name: "a last-separator search", re: /lastIndexOf\((["'])(\/|\\\\)\1\)/ },
];

function scan(root) {
  const dir = path.join(root, "ui");
  const found = {};
  for (const f of fs.readdirSync(dir).filter((x) => x.endsWith(".js")).sort()) {
    fs.readFileSync(path.join(dir, f), "utf8").split(/\r?\n/).forEach((line, i) => {
      if (/^\s*(\/\/|\*|\/\*)/.test(line)) return;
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

module.exports = { check, scan, PENDING };
if (require.main === module) {
  const root = path.resolve(__dirname, "..", "..");
  const counts = {};
  for (const [f, s] of Object.entries(scan(root))) counts[f] = s.length;
  console.log(JSON.stringify(counts, null, 1));
  const p = check(root);
  console.log(p.length ? `${p.length} problem(s)` : "place-scan: ok");
  process.exit(p.length ? 1 : 0);
}
