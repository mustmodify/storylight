// Build a self-contained page that actually RUNS ui/*.js, so the front end can
// be exercised without the app.
//
// Why this exists: the UI is plain scripts embedded in the binary at compile
// time, so the only way to execute a line of it was to build the app and click.
// A whole day's front-end work could therefore reach main having never run —
// and did: `open_image` kept writing to a `#filename` element that had been
// removed, which would have thrown on every photo open and was caught by
// reading, not by testing.
//
// The page inlines index.html's own markup and scripts (no external <script
// src>, because the preview surfaces this is viewed in do not fetch them) and
// injects a `window.__TAURI__` stub ahead of them. Assertions live in
// checks.js. Output goes to the scratchpad, not the repo.
//
//   node tools/ui-smoke/build.js <out.html>

const fs = require("fs");
const path = require("path");

const root = path.resolve(__dirname, "../..");
const out = process.argv[2];
if (!out) {
  console.error("usage: node tools/ui-smoke/build.js <out.html>");
  process.exit(2);
}

const html = fs.readFileSync(path.join(root, "ui/index.html"), "utf8");
const stub = fs.readFileSync(path.join(__dirname, "stub.js"), "utf8");
const checks = fs.readFileSync(path.join(__dirname, "checks.js"), "utf8");

// Replace each `<script src="./x.js"></script>` with the file inlined. Order is
// load-bearing (main.js defines helpers library.js and develop.js use), and
// reading them in the order the page lists them preserves it.
let inlined = html.replace(/<script src="\.\/([^"]+)"><\/script>/g, (_m, file) => {
  const src = fs.readFileSync(path.join(root, "ui", file), "utf8");
  return `<script data-from="${file}">\n${src}\n</script>`;
});

// The stub has to be defined before the first ui script runs — loading.js
// reaches for window.__TAURI__ as soon as it executes.
inlined = inlined.replace("<script data-from=", `<script>\n${stub}\n</script>\n<script data-from=`);

// Checks run last, after every script has defined its globals.
inlined += `\n<script>\n${checks}\n</script>\n`;

fs.mkdirSync(path.dirname(out), { recursive: true });
fs.writeFileSync(out, inlined);
console.log(`wrote ${out} (${(inlined.length / 1024).toFixed(0)} KB)`);
