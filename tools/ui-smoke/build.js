// Build a self-contained page that actually RUNS ui/*.js, so the front end can
// be exercised without the app.
//
// Why this exists: the UI is plain scripts embedded in the binary at compile
// time, so the only way to execute a line of it was to `cargo build` and click.
// A whole day's front-end work could therefore reach main having never run —
// and did: `open_image` kept writing to a `#filename` element that had been
// removed, which would have thrown on every photo open, and was caught by
// reading rather than by running.
//
// The page inlines index.html's own markup and scripts (no external <script
// src>, because the preview surfaces this is viewed in serve from a data: URL
// and never fetch relative files) and injects a `window.__TAURI__` stub ahead
// of them. Assertions live in checks.js. Output goes wherever you ask; keep it
// out of the repo.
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

// --- the two command lists, scraped ---------------------------------------
// The cheapest strong check this harness can make: every command the UI
// invokes must be one main.rs registered. A command renamed or removed on the
// Rust side fails at RUNTIME, once, on whichever screen happens to call it —
// which is how a UI keeps "working" right until someone clicks the one button
// nobody clicked in testing. Neither side exports a list, so both are scraped.
const mainRs = fs.readFileSync(path.join(root, "app/src-tauri/src/main.rs"), "utf8");
const handlerStart = mainRs.indexOf("tauri::generate_handler![");
const handlerEnd = mainRs.indexOf("])", handlerStart);
if (handlerStart < 0 || handlerEnd < 0) {
  console.error("could not find tauri::generate_handler![...] in main.rs — the scrape needs updating");
  process.exit(1);
}
const registered = [
  ...new Set(
    mainRs
      .slice(handlerStart + "tauri::generate_handler![".length, handlerEnd)
      .split(",")
      .map((s) => s.trim().split("::").pop())
      .filter((s) => /^[a-z_][a-z0-9_]*$/.test(s))
  ),
].sort();

const uiFiles = fs.readdirSync(path.join(root, "ui")).filter((f) => f.endsWith(".js"));
const uiSource = uiFiles.map((f) => fs.readFileSync(path.join(root, "ui", f), "utf8")).join("\n");
const invoked = [
  ...new Set([...uiSource.matchAll(/invoke\(\s*"([a-z_][a-z0-9_]*)"/g)].map((m) => m[1])),
].sort();

// --- the same check for bus REQUESTS -------------------------------------
// Changes to the user's data are request messages now (flag/set, pile/update,
// history/undo, …), each handled by exactly one receiver registered in
// mutations/mod.rs. A request with no receiver fails at runtime exactly like a
// missing command ("nothing receives 'x' requests"), so the same two lists are
// scraped: `bus().receive(module::CONST` resolved through that module's
// `pub const CONST: &str = "topic"`, and every quoted topic in the first
// argument of `Bus.request(` across ui/*.js (which catches both arms of a
// `redo ? "history/redo" : "history/undo"`).
const mutDir = path.join(root, "app/src-tauri/src/mutations");
const modRs = fs.readFileSync(path.join(mutDir, "mod.rs"), "utf8");
const receivers = [
  ...new Set(
    [...modRs.matchAll(/receive\(\s*([a-z_]+)::([A-Z_]+)/g)].map(([, mod, name]) => {
      const src = fs.readFileSync(path.join(mutDir, `${mod}.rs`), "utf8");
      const m = src.match(new RegExp(`pub const ${name}: &str = "([^"]+)"`));
      if (!m) {
        console.error(`receive(${mod}::${name}) in mutations/mod.rs: no such const in ${mod}.rs — fix the scrape`);
        process.exit(1);
      }
      return m[1];
    })
  ),
].sort();
const requested = [
  ...new Set(
    [...uiSource.matchAll(/Bus\.request\(\s*([^,]+),/g)].flatMap(([, arg]) =>
      [...arg.matchAll(/"([a-z]+\/[a-z]+)"/g)].map((m) => m[1])
    )
  ),
].sort();
if (receivers.length < 3) {
  console.error(`only ${receivers.length} receivers scraped from mutations/mod.rs — fix the scrape`);
  process.exit(1);
}

if (registered.length < 10) {
  console.error(`only ${registered.length} commands scraped from main.rs — that cannot be right; fix the scrape`);
  process.exit(1);
}

// --- assemble --------------------------------------------------------------
const html = fs.readFileSync(path.join(root, "ui/index.html"), "utf8");
const stub = fs.readFileSync(path.join(__dirname, "stub.js"), "utf8");
const checks = fs.readFileSync(path.join(__dirname, "checks.js"), "utf8");

// Replace each `<script src="./x.js"></script>` with the file inlined. Order is
// load-bearing (main.js defines helpers the others use), and reading them in
// the order the page lists them preserves it.
let inlined = html.replace(/<script src="\.\/([^"]+)"><\/script>/g, (_m, file) => {
  const src = fs.readFileSync(path.join(root, "ui", file), "utf8");
  return `<script data-from="${file}">\n${src}\n</script>`;
});

// The stub and the scraped lists have to exist before the first UI script runs
// (loading.js reaches for window.__TAURI__ immediately).
const preamble =
  `<script>\n${stub}\n` +
  `window.__SL_REGISTERED = ${JSON.stringify(registered)};\n` +
  `window.__SL_INVOKED = ${JSON.stringify(invoked)};\n` +
  `window.__SL_RECEIVERS = ${JSON.stringify(receivers)};\n` +
  `window.__SL_REQUESTED = ${JSON.stringify(requested)};\n</script>\n`;
inlined = inlined.replace("<script data-from=", `${preamble}<script data-from=`);

// Checks run last, once every script has defined its globals.
inlined += `\n<script>\n${checks}\n</script>\n`;

fs.mkdirSync(path.dirname(out), { recursive: true });
fs.writeFileSync(out, inlined);
console.log(
  `wrote ${out} (${(inlined.length / 1024).toFixed(0)} KB) — ` +
    `${registered.length} registered commands, ${invoked.length} invoked by the UI; ` +
    `${receivers.length} request receivers, ${requested.length} request topics sent by the UI`
);
