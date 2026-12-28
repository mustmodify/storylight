// Run the ui-smoke page headless in VIRTUAL time (Chrome or Edge) and fail unless the suite reached its end mark.
//   node tools/ui-smoke/virtual-run.js <ui-smoke.html> [browser.exe] [--budget <ms>]
//
// A page that stops part-way (a check awaits a frame that virtual time never draws, a throw outside a check) used to print its passes so
// far and look green: "1117/1117 passed" of ~2,560 (2026-10-24). The suite's last statement sets `data-sl-end` on <html> (the number of
// checks); a throw outside any check sets `data-sl-stopped`. This runner reads the page's DOM dump and exits 0 only when the end mark is
// there, its count is what the overlay counted, and nothing failed or is skipped without a declaration. realframe-run.js has the same
// guard for the real-time run.
const { spawnSync } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

const args = process.argv.slice(2);
const motionAt = args.indexOf("--motion"); // the whole run with motion on (stub.js): the real FLIP path, at its first frame under virtual time
const motion = motionAt >= 0 && args.splice(motionAt, 1).length === 1;
const budgetAt = args.indexOf("--budget");
const budget = budgetAt >= 0 ? Number(args.splice(budgetAt, 2)[1]) : 340000; // 320000 until the Back checks (#1180) stepped through places; 280000 until the frame meter (#1018) added 17 s of event-flush waits; 200000 until the startup previews' timed checks (#966, #967) needed more
const page = path.resolve(args[0] || "");
const browser = args[1] || "C:/Program Files/Google/Chrome/Application/chrome.exe";
if (!args[0] || !fs.existsSync(page)) {
  console.error("usage: node tools/ui-smoke/virtual-run.js <ui-smoke.html> [browser.exe] [--budget <ms>]");
  process.exit(2);
}
const profile = fs.mkdtempSync(path.join(os.tmpdir(), "sl-virtual-"));
const url = "file:///" + page.split(path.sep).join("/") + (motion ? "#motion" : "");
const run = spawnSync(browser, ["--headless=new", "--disable-gpu", `--user-data-dir=${profile}`, `--virtual-time-budget=${budget}`, "--dump-dom", url], {
  encoding: "utf8",
  maxBuffer: 256 * 1024 * 1024,
  timeout: 15 * 60 * 1000,
});
try { fs.rmSync(profile, { recursive: true, force: true }); } catch (_) {}
const dom = run.stdout || "";
if (!dom) {
  console.log(`FAIL  the browser gave no page (exit ${run.status}${run.error ? ", " + run.error.message : ""})`);
  process.exit(1);
}

const counts = [...dom.matchAll(/(\d+)\/(\d+) passed/g)].map((m) => [Number(m[1]), Number(m[2])]);
const last = counts[counts.length - 1];
const end = (dom.match(/data-sl-end="(\d+)"/) || [])[1];
const stopped = (dom.match(/data-sl-stopped="(\d+)"/) || [])[1];
const failed = [...dom.matchAll(/^FAIL  (.*)$/gm)].map((m) => m[1].replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&").trim());
let bad = false;
if (stopped) {
  console.log(`FAIL  the suite stopped after ${stopped} checks`);
  bad = true;
} else if (end === undefined) {
  console.log(`FAIL  the suite did not reach its end mark: it stopped part-way (${last ? last[0] + "/" + last[1] + " passed so far" : "no count"}); a check probably waits on a frame or a timer that virtual time never fires`);
  bad = true;
} else if (last && Number(end) < last[1]) {
  console.log(`FAIL  the end mark says ${end} checks but the overlay counted ${last[1]}`);
  bad = true;
}
if (/passed[^\n]*\(async checks still running/.test(dom)) { // (the overlay's first line; the phrase is also in the page's own script text)
  console.log("FAIL  the dump was taken while async checks were still running: raise --budget");
  bad = true;
}
for (const f of failed) {
  console.log(`FAIL  ${f.slice(0, 300)}`);
  bad = true;
}
if (last && last[0] !== last[1]) bad = true;
console.log(`virtual-time run: ${last ? last[0] + "/" + last[1] + " passed" : "no count"}, end mark ${end === undefined ? "MISSING" : end}`);
process.exit(bad ? 1 : 0);
