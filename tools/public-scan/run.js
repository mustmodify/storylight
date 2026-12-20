"use strict";
// node tools/public-scan/run.js: fails when a tracked file holds something the repo must not say once it is public (#1088). No dependencies, about a second.
//
//   drive    a path on a drive letter (E:\x, e:/x) in a file that is not a test or a fixture (those may use fixture drives). A test that is
//            ABOUT measured drives keeps its E:.
//   profile  a Windows user-profile path (C:\Users\<name>) whose name is not a placeholder, EVERYWHERE, tests included.
//   email    an email address outside the licence and credit files, and not a placeholder domain.
//   private  a word from the PRIVATE WORDS file (folder, collection and people names), EVERYWHERE, tests included. The file is NOT in the repo: its
//            path is in the environment variable STORYLIGHT_PRIVATE_WORDS, one word or phrase per line, matched case-insensitively as a whole word or phrase (no letter
//            right before or after it). Unset or absent:
//            this step is skipped and the run says so; with --release (the release check) the run FAILS instead. A finding prints the file, the line and "private word #N", NEVER the word, so logs stay clean.
//
//   image    a JPEG, PNG or WebP embedded as a base64 data URI, anywhere: it may be a photo. Only the files in IMAGE_OK may
//            hold one, and only a tiny one (an icon or a test pixel); a file in IMAGE_ART may hold its one pinned picture. Never written to known.json.
// A finding never prints the text it matched for `profile`, `email` or `private`. `known.json` is a ratchet: the counts of findings that still stand
// in each file while they are being cleaned (#1088). The run fails when a file has MORE than its entry (something new) and when it has FEWER (clean the
// entry up too), so the list only ever shrinks and ends empty.
const fs = require("fs");
const path = require("path");
const crypto = require("crypto");
const { execFileSync } = require("child_process");

const ROOT = path.resolve(__dirname, "../..");
const MAX_BYTES = 2 * 1024 * 1024;

// A file where fixture drives are fine: tests, fixtures, the UI's stub data, the scan's own samples.
// Docs whose subject IS drive-letter path handling use generic drive examples (`E:/Shoot`); they are allowed drives by file. The private-words step
// and the profile and email steps still read them.
const DRIVE_DOC = [/^docs\/reviews\//, /^docs\/old\//, /^docs\/design\/(overflow-single-root-survey|files-and-folders)\.md$/];
const TEST_FILE = [/(^|\/)tests?\//, /(^|\/)fixtures?\//, /_tests?\.rs$/, /(^|\/)tests?\.rs$/, /^tools\/(ui-smoke|state-test|public-scan|probes)\//, /^crates\/[^/]+\/examples\//];
// In a .rs file, everything after the first test module marker is test code.
const RS_TEST_MARK = /^\s*#\[cfg\(test\)\]/;

// a system folder every Windows machine has is not a personal path
const DRIVE = /(?<![A-Za-z0-9_])([A-Za-z]):[\\/]+(?!(?:ProgramData|Windows|Program Files|Temp)\b)[A-Za-z0-9_$.\-]/g;
const PROFILE = /[A-Za-z]:[\\/]+Users[\\/]+([^\\/\s"'`<>|*?]+)/gi;
const PROFILE_OK = new Set(["you", "user", "username", "<user>", "%username%", "public", "default", "all users", "name", "me", "x", "{user}", "$user", "<name>"]);
const EMAIL = /[A-Za-z0-9._%+-]+@([A-Za-z0-9.-]+\.[A-Za-z]{2,})/g;
const EMAIL_FILE = [/^tools\/public-scan\//, /^LICENSE/, /^NOTICE/, /^THIRD-PARTY/, /(^|\/)licenses?\//, /-OFL\.txt$/, /^crates\/vision\/MODELS\.md$/];
const EMAIL_OK_DOMAIN = new Set(["example.com", "example.org", "anthropic.com"]);

function isTestFile(file) {
  return TEST_FILE.some((r) => r.test(file)) || DRIVE_DOC.some((r) => r.test(file));
}

// Is `w` in `low` with no letter right before or after it? (A substring of a longer word is not the word.)
const LETTER = /\p{L}/u;
function hasWord(low, w) {
  for (let i = low.indexOf(w); i >= 0; i = low.indexOf(w, i + 1)) {
    if (!LETTER.test(low[i - 1] || "") && !LETTER.test(low[i + w.length] || "")) return true;
  }
  return false;
}

const IMAGE = /data:image\/(?:jpe?g|png|webp);base64,([A-Za-z0-9+/=]+)/gi;
const IMAGE_OK = new Set(["tools/ui-smoke/checks.js"]); // checked 2026-12-20: test pixels and stub bytes
const IMAGE_TINY = 4096; // base64 characters, about 3 KB of picture
// Art checked by hand and pinned by the sha256 of its base64 text: any other picture in these files, or a changed one, is found.
// The logo's "light" is filled with a crop of NASA/ESA/CSA/STScI's Webb "Cosmic Cliffs" (THIRD-PARTY.md), checked 2026-12-20.
const LOGO_NEBULA = "ac9388931accb500479ecbb9b1cc3974429e67483810e26e6984e5f2547a26c1";
const IMAGE_ART = new Map([
  ["docs/brand/storylight-wordmark.svg", LOGO_NEBULA],
  ["docs/brand/storylight-wordmark-dark.svg", LOGO_NEBULA],
]);
const sha = (s) => crypto.createHash("sha256").update(s).digest("hex");

// Findings of one file's text: [{ line, kind, n? }]. `words` are the private words, lower case.
function scanText(file, text, words, art = IMAGE_ART) {
  const out = [];
  const lines = text.split("\n");
  const testFile = isTestFile(file);
  let inTestModule = false;
  lines.forEach((line, i) => {
    if (file.endsWith(".rs") && RS_TEST_MARK.test(line)) inTestModule = true;
    const lineNo = i + 1;
    if (!testFile && !inTestModule && !file.startsWith("tools/public-scan/")) {
      for (const m of line.matchAll(DRIVE)) {
        if (m[0]) out.push({ line: lineNo, kind: "drive" });
      }
    }
    for (const m of line.matchAll(PROFILE)) {
      if (!PROFILE_OK.has(m[1].toLowerCase())) out.push({ line: lineNo, kind: "profile" });
    }
    if (!EMAIL_FILE.some((r) => r.test(file))) {
      for (const m of line.matchAll(EMAIL)) {
        if (!EMAIL_OK_DOMAIN.has(m[1].toLowerCase())) out.push({ line: lineNo, kind: "email" });
      }
    }
    for (const m of line.matchAll(IMAGE)) {
      if (art.has(file) && art.get(file) === sha(m[1])) continue;
      if (!IMAGE_OK.has(file) || m[1].length > IMAGE_TINY) out.push({ line: lineNo, kind: "image" });
    }
    const low = line.toLowerCase();
    words.forEach((w, n) => {
      if (w && hasWord(low, w)) out.push({ line: lineNo, kind: "private", n: n + 1 });
    });
  });
  return out;
}

function trackedFiles() {
  return execFileSync("git", ["ls-files", "-z"], { cwd: ROOT, maxBuffer: 1 << 28 }).toString("utf8").split("\0").filter(Boolean);
}

function readText(file) {
  const full = path.join(ROOT, file);
  let st;
  try {
    st = fs.statSync(full);
  } catch {
    return null; // listed but not on disk (a deleted file in the working tree)
  }
  if (!st.isFile() || st.size > MAX_BYTES) return null;
  const buf = fs.readFileSync(full);
  if (buf.subarray(0, 8192).includes(0)) return null; // binary
  return buf.toString("utf8");
}

function loadWords() {
  const p = process.env.STORYLIGHT_PRIVATE_WORDS;
  if (!p) return { words: [], note: "private words: STORYLIGHT_PRIVATE_WORDS is not set, step skipped" };
  let text;
  try {
    text = fs.readFileSync(p, "utf8");
  } catch {
    return { words: [], note: "private words: the file named by STORYLIGHT_PRIVATE_WORDS is absent, step skipped" };
  }
  const words = text.split(/\r?\n/).map((s) => s.trim().toLowerCase()).filter((s) => s && !s.startsWith("#"));
  return { words, note: `private words: ${words.length} read from the file outside the repo` };
}

// The release check (`--release`) may not pass without the word list: a skipped step reads like a passed one (#1118).
function releaseProblem(release, words) {
  if (!release || words.length) return null;
  return "FAILED: the private-words step did not run. A release check needs STORYLIGHT_PRIVATE_WORDS to name the word file (outside the repo, one word per line).";
}

// The ratchet. Counts per "file kind" -> number; the file is tools/public-scan/known.json.
function compare(found, known) {
  const problems = [];
  const keys = new Set([...Object.keys(found), ...Object.keys(known)]);
  for (const k of [...keys].sort()) {
    const f = found[k] || 0;
    const n = known[k] || 0;
    if (f > n) problems.push(`${k}: ${f} found, ${n} allowed: ${n === 0 ? "new" : "more than the known list"}`);
    else if (f < n) problems.push(`${k}: ${f} found but ${n} listed in known.json: clean the entry up`);
  }
  return problems;
}

function run() {
  const { words, note } = loadWords();
  const found = {};
  const where = {};
  for (const file of trackedFiles()) {
    if (file === "tools/public-scan/known.json") continue;
    const text = readText(file);
    if (text === null) continue;
    for (const f of scanText(file, text, words)) {
      const key = `${file} ${f.kind}`;
      found[key] = (found[key] || 0) + 1;
      (where[key] = where[key] || []).push(f.kind === "private" ? `${f.line} (private word #${f.n})` : `${f.line}`);
    }
  }
  let known = {};
  try {
    known = JSON.parse(fs.readFileSync(path.join(__dirname, "known.json"), "utf8"));
  } catch {}
  const problems = compare(found, known);
  console.log(note);
  const total = Object.values(found).reduce((a, b) => a + b, 0);
  console.log(`public-scan: ${total} findings in ${Object.keys(found).length} file/kind pairs; ${Object.keys(known).length} listed in known.json`);
  for (const p of problems) {
    const key = p.split(": ")[0];
    console.log(`  ${p}${where[key] ? ` (lines ${where[key].slice(0, 8).join(", ")})` : ""}`);
  }
  const unrun = releaseProblem(process.argv.includes("--release"), words);
  if (unrun) console.log(`public-scan: ${unrun}`);
  if (process.argv.includes("--write-known")) {
    fs.writeFileSync(path.join(__dirname, "known.json"), JSON.stringify(Object.fromEntries(Object.entries(found).filter(([k]) => !/ (private|image)$/.test(k)).sort()), null, 1) + "\n");
    console.log("known.json written (private-word findings are never written down)");
    return 0;
  }
  return problems.length || unrun ? 1 : 0;
}

// ------------------------------------------------------------------ the scan checks itself
function selfTest() {
  const kinds = (file, text, words = []) => scanText(file, text, words).map((f) => f.kind);
  const t = [];
  const ok = (name, cond) => t.push([name, cond]);
  const D = (p) => p; // a drive path built here so this file holds none itself
  const drv = (l, rest) => `${l}:${String.fromCharCode(92)}${rest}`;
  ok("a drive path in a non-test file is found", kinds("app/src/a.rs", D(`let p = "${drv("E", "photos\\a.arw")}";`)).includes("drive"));
  ok("a forward-slash drive path is found", kinds("docs/a.md", "see e:/photos/a.arw").includes("drive"));
  ok("a test file may use fixture drives", kinds("crates/x/src/tests.rs", `p = "${drv("E", "a")}b"`).length === 0);
  ok("a .rs test module may", kinds("crates/x/src/lib.rs", `fn f(){}\n#[cfg(test)]\nmod tests { const P: &str = "${drv("E", "a")}b"; }`).length === 0);
  ok("code before the test module may not", kinds("crates/x/src/lib.rs", `const P: &str = "${drv("E", "a")}b";\n#[cfg(test)]\nmod tests {}`).includes("drive"));
  ok("a Windows system folder is not personal", kinds("docs/a.md", `see ${drv("C", "ProgramData")}\\x and ${drv("C", "Windows")}\\y`).length === 0);
  ok("a time or a ratio is not a drive", kinds("docs/a.md", "at 10:30 and 3:1 and http://x.y").length === 0);
  ok("a real profile name is found everywhere, tests too", kinds("crates/x/src/tests.rs", `${drv("C", "Users")}\\somebody\\x`).includes("profile"));
  ok("a placeholder profile name is fine", kinds("docs/a.md", `${drv("C", "Users")}\\you\\x and ${drv("C", "Users")}\\<user>\\y`).filter((k) => k === "profile").length === 0);
  ok("an email is found outside the credit files", kinds("docs/a.md", "write to a@b.org").includes("email"));
  ok("an email in a licence file is a credit", kinds("crates/vision/licenses/x.txt", "by a@b.org").length === 0);
  ok("a placeholder email domain is fine", kinds("docs/a.md", "a@example.com").length === 0);
  ok("a private word is found everywhere, case-insensitively, with its number", scanText("crates/x/src/tests.rs", "see the Zebra folder", ["apple", "zebra"]).some((f) => f.kind === "private" && f.n === 2));
  ok("a private word inside a longer word is not a hit", kinds("docs/a.md", "zebrafish and azebra", ["zebra"]).length === 0 && kinds("docs/a.md", "a red foxglove", ["red fox"]).length === 0);
  ok("a whole word or phrase is, between punctuation, _ or digits", ["a Zebra.", "my_zebra_2", "zebra1.cr3", "(ZEBRA)"].every((l) => kinds("docs/a.md", l, ["zebra"]).length === 1) && kinds("docs/a.md", "saw a Red Fox, then", ["red fox"]).length === 1);
  const uri = (type, chars) => `src="data:image/` + `${type};base64,${"A".repeat(chars)}"`;
  ok("an embedded photo type is found in any file, tests too", ["jpeg", "png", "webp"].every((x) => kinds("docs/a.html", uri(x, 400)).includes("image") && kinds("crates/x/src/tests.rs", uri(x, 8)).includes("image")));
  ok("an empty template is not an image", kinds("app/src/a.rs", uri("jpeg", 0)).length === 0);
  ok("a listed file may hold a tiny UI image, never a large one", kinds("tools/ui-smoke/checks.js", uri("png", 100)).length === 0 && kinds("tools/ui-smoke/checks.js", uri("png", 20000)).includes("image"));
  ok("pinned art passes only with its own bytes", (() => {
    const art = "A".repeat(9000), pin = new Map([["docs/brand/x.svg", sha(art)]]);
    const k = (f, b) => scanText(f, `href="data:image/jpeg;base64,${b}"`, [], pin).map((x) => x.kind);
    return k("docs/brand/x.svg", art).length === 0 && k("docs/brand/x.svg", art + "B").includes("image") && k("docs/a.svg", art).includes("image");
  })());
  ok("with no words nothing private is found", kinds("docs/a.md", "see the Zebra folder", []).length === 0);
  ok("the ratchet fails on more, on fewer, passes on equal", compare({ "a drive": 2 }, { "a drive": 1 }).length === 1 && compare({ "a drive": 1 }, { "a drive": 2 }).length === 1 && compare({ "a drive": 1 }, { "a drive": 1 }).length === 0);
  ok("a release run with no private words fails, and says why", /STORYLIGHT_PRIVATE_WORDS/.test(releaseProblem(true, []) || ""));
  ok("an ordinary run may skip the private words", releaseProblem(false, []) === null);
  ok("a release run with words is fine", releaseProblem(true, ["zebra"]) === null);
  const bad = t.filter(([, c]) => !c);
  for (const [n] of bad) console.log(`SELFTEST FAILED: ${n}`);
  console.log(`public-scan selftest: ${t.length - bad.length}/${t.length}`);
  return bad.length ? 1 : 0;
}

if (process.argv.includes("--selftest")) process.exit(selfTest());
if (require.main === module) process.exit(selfTest() || run());
module.exports = { scanText, compare, isTestFile };
