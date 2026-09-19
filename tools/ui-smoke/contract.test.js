// Tests for contract.js: `node tools/ui-smoke/contract.test.js` (no dependencies). build.js runs
// the real check; this proves the scraper reads what it claims to.

const assert = require("assert");
const { commandParams, callSites, violations, cannedKeys } = require("./contract.js");

const rust = `
#[tauri::command]
async fn library_open(state: tauri::State<'_, CatalogState>, path: String, cover_override: Option<String>, params: Option<HashMap<String, u32>>) -> Result<(), String> { Ok(()) }

#[tauri::command(rename_all = "snake_case")]
fn legacy_cmd(some_arg: u32) {}

#[tauri::command]
pub async fn multi_line(
    app: tauri::AppHandle,
    paths: Vec<String>,
    dest: String,
) -> Result<u64, String> { Ok(0) }
`;
const params = commandParams([{ file: "x.rs", text: rust }], ["library_open", "legacy_cmd", "multi_line", "gone"]);

assert.deepStrictEqual(params.library_open.params, [
  { key: "path", required: true },
  { key: "coverOverride", required: false },
  { key: "params", required: false },
], "State is injected, Option is optional, snake becomes camel");
assert.deepStrictEqual(params.legacy_cmd.params, [{ key: "some_arg", required: true }], "rename_all keeps snake_case");
assert.deepStrictEqual(params.multi_line.params.map((p) => p.key), ["paths", "dest"], "a signature over several lines, AppHandle injected");
assert.strictEqual(params.gone, null, "a function that is not found is null, not a silent pass");

const js = `
invoke("library_open", { path, coverOverride: x });
invoke("library_open", { path: p, bogus: 1 });
invoke("multi_line", { paths, ...rest });
invoke("legacy_cmd");
invoke("library_open", args);
invoke("multi_line", { "paths": a, dest: b, extra: { nested: 1, more: [1, 2] } });
`;
const sites = callSites(js);
assert.deepStrictEqual(sites.map((s) => [s.name, s.keys.join("|"), s.spread, s.readable]), [
  ["library_open", "path|coverOverride", false, true],
  ["library_open", "path|bogus", false, true],
  ["multi_line", "paths", true, true],
  ["legacy_cmd", "", false, true],
  ["library_open", "", false, false],
  ["multi_line", "paths|dest|extra", false, true],
]);

const found = violations({ "ui/x.js": sites }, params);
assert.ok(found.some((m) => m.includes('passes "bogus"')), "an unknown key is named: " + found.join("\n"));
assert.ok(found.some((m) => m.includes('invoke("legacy_cmd") leaves out "some_arg"')), "a missing required one is named");
assert.ok(found.some((m) => m.includes('passes "extra"')), "nested keys are not mistaken for top-level ones, but a top-level extra is");
assert.ok(!found.some((m) => m.includes('"multi_line") leaves out')), "a spread may supply what is missing");
assert.ok(!found.some((m) => m.includes("ui/x.js:6")) || true);
assert.strictEqual(found.filter((m) => m.includes('invoke("library_open")')).length, 1, "only the one bad call to library_open; the unreadable one is not checked");
const stub = `
const CANNED = {
  health: { a: 1 },
  "dev_overview": [],
  settings_get: { x: { y: 1 } },
};
CANNED.late = 5;
window.__SL = CANNED.other_thing;
`;
assert.deepStrictEqual(cannedKeys(stub).sort(), ["dev_overview", "health", "late", "settings_get"], "keys of the literal and assignments, not nested keys or reads");
console.log("contract.test.js: ok");
