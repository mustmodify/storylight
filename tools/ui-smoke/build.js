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
//   node tools/ui-smoke/build.js <out.html> --baseline   (the view-state baseline measures instead of the checks)
//   node tools/ui-smoke/build.js <out.html> --boot       (no checks: the page just loads and idles; node realframe-run.js <out.html> --boot lists the errors)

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

// Every field of the Rust `DevelopEdit` (the edit the catalog stores; serde writes each one, none skipped), scraped from main.rs: the page's `develop.set` (`step: false`)
// payload has to carry all of them or a save writes the field's default over what is stored (#913: `removals`, the agent's spots, were wiped that way).
const developEditKeys = (() => {
  const at = mainRs.indexOf("pub(crate) struct DevelopEdit {");
  if (at < 0) { console.error("could not find `struct DevelopEdit` in main.rs: the develop-edit key scrape needs updating"); process.exit(1); }
  const body = mainRs.slice(mainRs.indexOf("{", at) + 1);
  let depth = 1, end = 0;
  for (; end < body.length && depth > 0; end++) { if (body[end] === "{") depth++; else if (body[end] === "}") depth--; }
  return body.slice(0, end - 1).split("\n").map((l) => l.replace(/\/\/.*$/, "")).map((l) => /^\s{4}(?:pub(?:\([a-z]+\))?\s+)?([a-z_][a-z0-9_]*):/.exec(l)).filter(Boolean).map((m) => m[1]);
})();

const uiFiles = [...fs.readdirSync(path.join(root, "ui")), ...fs.readdirSync(path.join(root, "ui/state")).map((f) => `state/${f}`)].filter((f) => f.endsWith(".js"));
const uiSource = uiFiles.map((f) => fs.readFileSync(path.join(root, "ui", f), "utf8")).join("\n");
// (`inv(...)` too: loading.js reads the page's invoke into `inv`, and a `log_ui` that was no longer a command slipped past this scrape, 2026-11-21)
const invoked = [
  ...new Set([...uiSource.matchAll(/\b(?:invoke|inv)\(\s*"([a-z_][a-z0-9_]*)"/g)].map((m) => m[1])),
].sort();

// --- the arguments too (DVT-36) and the stub's canned replies (DVT-38) ------
// Each readable `invoke("name", { ... })` must pass only keys the Rust function takes and every
// one it requires (tools/ui-smoke/contract.js); each canned reply must be for a registered command.
const contract = require("./contract.js");
const checked = contract.check(root, registered);
const canned = contract.cannedKeys(fs.readFileSync(path.join(__dirname, "stub.js"), "utf8"));
// Values and text that both sides state (the keymap, DevelopEdit's fields, the raw extensions, the setting groups, the dialog permissions, ...):
// tools/ui-smoke/contract-values.js, against tools/ui-smoke/rust-facts.json (written by the Rust test ui_facts_are_current). They live here, not in
// the Rust app tests, so a UI-only change runs them (#779).
const valueProblems = require("./contract-values.js").check(root, JSON.parse(fs.readFileSync(path.join(__dirname, "rust-facts.json"), "utf8")));
const contractProblems = [
  ...valueProblems,
  ...checked.unreadable.map((n) => `the signature of registered command ${n} was not found under app/src-tauri/src (the scrape needs updating)`),
  ...checked.problems,
  ...canned.filter((k) => !registered.includes(k)).map((k) => `tools/ui-smoke/stub.js has a canned reply for "${k}", which is not a registered command`),
];
// one button style (#1072): tools/ui-smoke/buttons.js
for (const p of require("./buttons.js").check(root)) contractProblems.push(`${p.file}:${p.line}: a <button> with no .btn / .link class and none of the allowed components (tools/ui-smoke/buttons.js): ${p.text}`);
// no slash rule in the page (#1070 A3): tools/ui-smoke/place-scan.js
for (const p of require("./place-scan.js").check(root)) contractProblems.push(`${p.file}:${p.line}: ${p.text}`);
if (contractProblems.length) {
  console.error("the UI/backend contract does not hold:\n  " + contractProblems.join("\n  "));
  process.exit(1);
}

// --- the same check for bus REQUESTS -------------------------------------
// Changes to the user's data are request messages now (photo.flag.set, stack.set,
// history.undo, …), each handled by exactly one receiver registered from the
// command registry (app/src-tauri/src/commands/list.rs, one `id:` per row). A
// request with no receiver fails at runtime exactly like a missing command
// ("nothing receives 'x' requests"), so the same two lists are scraped: the
// registry's ids, and every quoted topic in the first argument of
// `Bus.request(` or `Bus.send(` across ui/*.js (which catches both arms of a
// `redo ? "history.redo" : "history.undo"`).
const registryRs = fs.readFileSync(path.join(root, "app/src-tauri/src/commands/list.rs"), "utf8");
// The receivers outside the registry (ui_writes.rs: ui.log.add, keymap.set, ...; stacking.rs: stacking.ensure) are found by ONE rule,
// which the Rust test every_ui_request_topic_is_a_command applies too: a file directly under app/src-tauri/src that registers a
// receiver (`.receive(` or `receive_lane(`) names its request topics as `pub const NAME: &str = "a.b";`. A new such module needs
// no edit here, so a UI that sends its topic cannot pass one check and fail the other.
const srcDir = path.join(root, "app/src-tauri/src");
const writeTopics = fs
  .readdirSync(srcDir)
  .filter((f) => f.endsWith(".rs"))
  .map((f) => fs.readFileSync(path.join(srcDir, f), "utf8"))
  .filter((text) => /\.receive\(|receive_lane\(/.test(text))
  .flatMap((text) => [...text.matchAll(/^pub const [A-Z_]+: &str = "([a-z]+(?:\.[a-z]+)+)";/gm)].map((m) => m[1]));
const receivers = [
  ...new Set([...registryRs.matchAll(/^\s+id: "([a-z.]+)",/gm)].map((m) => m[1]).concat(writeTopics)),
].sort();
const requested = [
  ...new Set(
    [...uiSource.matchAll(/Bus\.(?:request|send)\(\s*([^,]+),/g)].flatMap(([, arg]) =>
      [...arg.matchAll(/"([a-z]+(?:\.[a-z]+)+)"/g)].map((m) => m[1])
    )
  ),
].sort();
if (receivers.length < 3) {
  console.error(`only ${receivers.length} receivers scraped from commands/list.rs — fix the scrape`);
  process.exit(1);
}

if (registered.length < 10) {
  console.error(`only ${registered.length} commands scraped from main.rs — that cannot be right; fix the scrape`);
  process.exit(1);
}

// --- assemble --------------------------------------------------------------
const html = fs.readFileSync(path.join(root, "ui/index.html"), "utf8");
const stub = fs.readFileSync(path.join(__dirname, "stub.js"), "utf8");
const checks = fs.readFileSync(path.join(__dirname, process.argv.includes("--baseline") ? "baseline.js" : process.argv.includes("--boot") ? "boot.js" : "checks.js"), "utf8");

// Replace each `<script src="./x.js"></script>` with the file inlined. Order is
// load-bearing (main.js defines helpers the others use), and reading them in
// the order the page lists them preserves it.
let inlined = html.replace(/<script src="\.\/([^"]+)"><\/script>/g, (_m, file) => {
  const src = fs.readFileSync(path.join(root, "ui", file), "utf8");
  return `<script data-from="${file}">\n${src}\n</script>`;
});

// The vendored lit-html is ES modules (ui/vendor/lit-shim.js imports four files); this page is one file opened from file://, where a module
// cannot import its neighbours. So the module tag becomes an inline classic script that makes a blob URL of each vendored module (their
// relative imports pointed at each other's blobs, dependencies first) and imports the shim's two entry points: the same end state as the
// shim, window.lit and the lit-ready event.
{
  const vend = (f) => fs.readFileSync(path.join(root, "ui/vendor/lit-html", f), "utf8");
  const mods = [
    ["lit-html.js", vend("lit-html.js")],
    ["directive.js", vend("directive.js")],
    ["directive-helpers.js", vend("directive-helpers.js")],
    ["directives/repeat.js", vend("directives/repeat.js")],
  ];
  const loader = `(async () => {
    const src = ${JSON.stringify(Object.fromEntries(mods))};
    const urls = {};
    const make = (name) => {
      if (urls[name]) return urls[name];
      const dir = name.includes("/") ? name.slice(0, name.lastIndexOf("/") + 1) : "";
      const code = src[name].replace(/from"(\\.\\.?\\/[^"]+)"/g, (_m, rel) => {
        const parts = (dir + rel).split("/");
        const out = [];
        for (const p of parts) { if (p === "..") out.pop(); else if (p !== ".") out.push(p); }
        return 'from"' + make(out.join("/")) + '"';
      });
      return (urls[name] = URL.createObjectURL(new Blob([code], { type: "text/javascript" })));
    };
    const lh = await import(make("lit-html.js"));
    const rp = await import(make("directives/repeat.js"));
    const dr = await import(make("directive.js"));
    window.lit = { html: lh.html, render: lh.render, nothing: lh.nothing, noChange: lh.noChange, repeat: rp.repeat, Directive: dr.Directive, directive: dr.directive, PartType: dr.PartType };
    window.dispatchEvent(new Event("lit-ready"));
  })();`;
  inlined = inlined.replace('<script type="module" src="./vendor/lit-shim.js"></script>', () => `<script>
${loader}
</script>`);
}

// A script in ui/ that index.html never loads has not run: a new file (ui/winnow.js) can
// reach main with its tag forgotten, and the page then fails at the first call into it.
// Fail the build rather than let a file sit unloaded (CONTRIBUTING section 5).
const listed = new Set([...html.matchAll(/<script src="\.\/([^"]+)"><\/script>/g)].map((m) => m[1]));
const unloaded = uiFiles.filter((f) => !listed.has(f));
if (unloaded.length) {
  console.error(`ui/${unloaded.join(", ui/")} is not loaded by ui/index.html (add its <script> tag)`);
  process.exit(1);
}

// The stub and the scraped lists have to exist before the first UI script runs: the splash's inline script (it shows the hidden
// window) and loading.js reach for window.__TAURI__ at once. In the app Tauri injects it before the page; here it goes just ahead of
// the splash's markup, the first place the page runs a script.
const preamble =
  `<script>\n${stub}\n` +
  // the baseline measures the app's own scheduling: a draw on the next frame, not at the end of the dispatch
  (process.argv.includes("--baseline") ? "window.__SL_SYNC_DRAW = false;\n" : "") +
  `window.__SL_REGISTERED = ${JSON.stringify(registered)};\n` +
  `window.__SL_INVOKED = ${JSON.stringify(invoked)};\n` +
  `window.__SL_RECEIVERS = ${JSON.stringify(receivers)};\n` +
  `window.__SL_REQUESTED = ${JSON.stringify(requested)};\n` +
  // the Filter card's rule as the tools state it (#1091): crates/library/filter_cases.json, which storylight_library::filter's tests run too
  `window.__SL_FILTER_CASES = ${fs.readFileSync(path.join(root, "crates/library/filter_cases.json"), "utf8")};\n` +
  `window.__SL_DEVELOP_EDIT_KEYS = ${JSON.stringify(developEditKeys)};\n</script>\n`;
const splashAt = inlined.indexOf('<div id="sl-loading"');
inlined = splashAt >= 0 && splashAt < inlined.indexOf("<script data-from=")
  ? inlined.slice(0, splashAt) + preamble + inlined.slice(splashAt)
  : inlined.replace("<script data-from=", `${preamble}<script data-from=`);

// Checks run last, once every script has defined its globals.
// They run when the page has loaded, as the app's own start does (startMain in main.js, registered first, runs before them): not in the
// middle of loading, where the panels that startMain builds are not there yet.
inlined += `\n<script>\ndocument.addEventListener("DOMContentLoaded", () => {\n${checks}\n});\n</script>\n`;

fs.mkdirSync(path.dirname(out), { recursive: true });
fs.writeFileSync(out, inlined);
console.log(
  `wrote ${out} (${(inlined.length / 1024).toFixed(0)} KB) — ` +
    `${registered.length} registered commands, ${invoked.length} invoked by the UI; ` +
    `${receivers.length} request receivers, ${requested.length} request topics sent by the UI`
);
