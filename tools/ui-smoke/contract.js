// The UI/backend argument contract, scraped (DVT-36).
//
// build.js already checks that every command the UI invokes is registered. This checks the
// arguments too: each `invoke("name", { ... })` call site against the Rust function's
// parameters. A key the function does not take is dropped by Tauri without a word (the call
// then runs with its default, or fails far from the cause), and a missing required one fails at
// runtime, on whichever screen calls it. Tauri turns a Rust `snake_case` parameter into a
// `camelCase` key unless the command says `rename_all = "snake_case"`.
//
// Neither side exports its signatures, so both are scraped, as build.js scrapes the names. A
// call whose arguments are not an object literal (`invoke("x", args)`) cannot be read and is
// not checked; a call that spreads (`{ ...rest }`) is checked for unknown keys only.

const fs = require("fs");
const path = require("path");

function rustFiles(dir) {
  const out = [];
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) out.push(...rustFiles(p));
    else if (e.name.endsWith(".rs")) out.push(p);
  }
  return out;
}

/// The text between the bracket at `open` and its match, and the index just past the match.
function balanced(text, open) {
  const pairs = { "(": ")", "{": "}", "[": "]" };
  let depth = 0;
  let inStr = null;
  for (let i = open; i < text.length; i++) {
    const c = text[i];
    if (inStr) {
      if (c === "\\") i++;
      else if (c === inStr) inStr = null;
      continue;
    }
    if (c === '"' || c === "`" || (c === "'" && /[^\w]/.test(text[i - 1] || " ") && text[i + 2] === "'")) {
      inStr = c;
      continue;
    }
    if (c in pairs) depth++;
    else if (c === ")" || c === "}" || c === "]") {
      depth--;
      if (depth === 0) return { body: text.slice(open + 1, i), end: i + 1 };
    }
  }
  return null;
}

/// `body` split at its top-level commas (not inside brackets, angle brackets or strings).
function splitTop(body) {
  const parts = [];
  let depth = 0;
  let angle = 0;
  let inStr = null;
  let start = 0;
  for (let i = 0; i < body.length; i++) {
    const c = body[i];
    if (inStr) {
      if (c === "\\") i++;
      else if (c === inStr) inStr = null;
      continue;
    }
    if (c === '"' || c === "`") inStr = c;
    else if ("({[".includes(c)) depth++;
    else if (")}]".includes(c)) depth--;
    else if (c === "<") angle++;
    else if (c === ">" && body[i - 1] !== "-" && body[i - 1] !== "=") angle = Math.max(0, angle - 1);
    else if (c === "," && depth === 0 && angle === 0) {
      parts.push(body.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(body.slice(start));
  return parts.map((p) => p.trim()).filter(Boolean);
}

const camel = (s) => s.replace(/_([a-z0-9])/g, (_m, c) => c.toUpperCase());

/// Types the framework fills in: not arguments from the UI.
const INJECTED = /\b(State|AppHandle|Window|WebviewWindow|Webview|Request|Response)\b/;

/// For each name in `names`: { params: [{ key, required }] } from its Rust `fn`, or null when
/// the function is not found. `files` is [{ file, text }].
function commandParams(files, names) {
  const found = {};
  for (const name of names) {
    const re = new RegExp(`\\bfn\\s+${name}\\s*(?:<[^>]*>)?\\s*\\(`);
    for (const { file, text } of files) {
      const m = re.exec(text);
      if (!m) continue;
      const open = text.indexOf("(", m.index + m[0].length - 1);
      const args = balanced(text, open);
      if (!args) continue;
      const before = text.slice(Math.max(0, m.index - 400), m.index);
      const attr = before.slice(before.lastIndexOf("#[tauri::command"));
      const snake = /rename_all\s*=\s*"snake_case"/.test(attr);
      const params = [];
      for (const p of splitTop(args.body)) {
        const pm = /^(?:mut\s+)?([a-z_][a-z0-9_]*)\s*:\s*([\s\S]+)$/.exec(p);
        if (!pm) continue; // `self`, or a pattern: not an argument
        const [, pname, type] = pm;
        if (INJECTED.test(type)) continue;
        params.push({ key: snake ? pname : camel(pname), required: !/^Option\s*</.test(type.trim()) });
      }
      found[name] = { params, file };
      break;
    }
    if (!found[name]) found[name] = null;
  }
  return found;
}

/// Every `invoke("name", ...)` in `source`: { name, keys, spread, readable, line }. `readable`
/// is false when the second argument is not an object literal.
function callSites(source) {
  const sites = [];
  const re = /\binvoke\(\s*"([a-z_][a-z0-9_]*)"\s*([,)])/g;
  let m;
  while ((m = re.exec(source))) {
    const line = source.slice(0, m.index).split("\n").length;
    if (m[2] === ")") {
      sites.push({ name: m[1], keys: [], spread: false, readable: true, line });
      continue;
    }
    const rest = source.slice(re.lastIndex).replace(/^\s*/, "");
    const at = re.lastIndex + (source.slice(re.lastIndex).length - rest.length);
    if (rest[0] !== "{") {
      sites.push({ name: m[1], keys: [], spread: false, readable: false, line });
      continue;
    }
    const obj = balanced(source, at);
    if (!obj) continue;
    const keys = [];
    let spread = false;
    for (const item of splitTop(obj.body)) {
      if (item.startsWith("...")) spread = true;
      else {
        const k = /^([A-Za-z_$][\w$]*)\s*(?::|$)/.exec(item) || /^"([^"]+)"\s*:/.exec(item);
        if (k) keys.push(k[1]);
      }
    }
    sites.push({ name: m[1], keys, spread, readable: true, line });
  }
  return sites;
}

/// Call sites that do not fit their command: the messages, one per problem.
function violations(sitesByFile, params) {
  const out = [];
  for (const [file, sites] of Object.entries(sitesByFile)) {
    for (const s of sites) {
      const cmd = params[s.name];
      if (!cmd || !s.readable) continue;
      const known = new Set(cmd.params.map((p) => p.key));
      for (const k of s.keys) {
        if (!known.has(k)) out.push(`${file}:${s.line} invoke("${s.name}") passes "${k}", which ${s.name} does not take (it takes: ${[...known].join(", ") || "nothing"})`);
      }
      if (!s.spread) {
        for (const p of cmd.params) {
          if (p.required && !s.keys.includes(p.key)) out.push(`${file}:${s.line} invoke("${s.name}") leaves out "${p.key}", which ${s.name} requires`);
        }
      }
    }
  }
  return out;
}

/// The whole check for a checkout: [] when every readable call fits its command.
function check(root, registered) {
  const files = rustFiles(path.join(root, "app/src-tauri/src")).map((file) => ({ file, text: fs.readFileSync(file, "utf8") }));
  const params = commandParams(files, registered);
  const sitesByFile = {};
  for (const f of fs.readdirSync(path.join(root, "ui")).filter((f) => f.endsWith(".js"))) {
    sitesByFile[`ui/${f}`] = callSites(fs.readFileSync(path.join(root, "ui", f), "utf8"));
  }
  return { params, problems: violations(sitesByFile, params), unreadable: registered.filter((n) => !params[n]) };
}

/// The command names the stub has canned replies for: the keys of `const CANNED = { ... }` and
/// every `CANNED.name =` assignment in `stubSource` (DVT-38).
function cannedKeys(stubSource) {
  const keys = new Set();
  const decl = /const CANNED = \{/.exec(stubSource);
  if (decl) {
    const obj = balanced(stubSource, decl.index + decl[0].length - 1);
    if (obj) {
      for (const item of splitTop(obj.body)) {
        const k = /^([A-Za-z_$][\w$]*)\s*:/.exec(item) || /^"([^"]+)"\s*:/.exec(item);
        if (k) keys.add(k[1]);
      }
    }
  }
  for (const m of stubSource.matchAll(/CANNED\.([A-Za-z_$][\w$]*)\s*=/g)) keys.add(m[1]);
  return [...keys];
}

module.exports = { cannedKeys, balanced, splitTop, camel, commandParams, callSites, violations, check };
