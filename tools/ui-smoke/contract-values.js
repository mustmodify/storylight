// The UI/Rust contracts that are about VALUES and TEXT rather than call signatures, read from both sides (#779, the Tech Lead's ruling of
// 2026-10-18): a test that reads ui/ belongs here, where it runs on every UI change, not in the Rust app tests that nobody runs for a UI-only sha.
//
// The UI side is read as text, as contract.js does. The Rust side is read from two places: plain files (tauri.conf.json,
// capabilities/default.json) directly, and anything only the compiled program knows (the keymap registry, DevelopEdit's serde field names, the
// sidecar's crs keys, range_of, the setting groups, constants) from tools/ui-smoke/rust-facts.json, which the Rust test `ui_facts_are_current`
// (app/src-tauri/src/main.rs) writes with SL_WRITE_UI_FACTS=1 and fails on when it is out of date. A Rust change that moves a fact fails
// there until the file is regenerated, and the regenerated file then fails HERE if the UI no longer agrees.

const fs = require("fs");
const path = require("path");

const read = (root, ...p) => fs.readFileSync(path.join(root, ...p), "utf8");

/// The UI's own top-level scripts (not ui/state), as [file, text].
function uiScripts(root) {
  const dir = path.join(root, "ui");
  return fs.readdirSync(dir).filter((f) => f.endsWith(".js")).sort().map((f) => [f, read(root, "ui", f)]);
}

/// The text between `start` and the first `end` after it, or null.
function between(text, start, end) {
  const at = text.indexOf(start);
  if (at < 0) return null;
  const from = at + start.length;
  const to = text.indexOf(end, from);
  return to < 0 ? null : text.slice(from, to);
}

/// The names a destructure of the dialog API takes: `const { open, save } = window.__TAURI__.dialog` gives `open` and `save` (a rename,
/// `open: pick`, still names `open`). (SHL-56)
function destructuredDialogNames(text) {
  const names = [];
  let rest = text;
  for (;;) {
    const at = rest.indexOf("= window.__TAURI__.dialog");
    if (at < 0) break;
    const head = rest.slice(0, at);
    const open = head.lastIndexOf("{");
    const close = head.lastIndexOf("}");
    if (open >= 0 && close >= 0 && open < close && head.slice(close).trim() === "}") {
      for (const part of head.slice(open + 1, close).split(",")) {
        const name = part.split(":")[0].trim();
        if (name) names.push(name);
      }
    }
    rest = rest.slice(at + 1);
  }
  return names;
}

/// Whether `line` calls a bare `confirm(`: one not preceded by a letter, digit, `_` or `.`.
function callsBareConfirm(line) {
  for (let at = line.indexOf("confirm("); at >= 0; at = line.indexOf("confirm(", at + 1)) {
    const before = at === 0 ? "" : line[at - 1];
    if (!/[A-Za-z0-9_.]/.test(before)) return true;
  }
  return false;
}

/// The develop fields ui/develop.js names: every slider row's `k:` and the keys of DEVELOP_EXTRA_DEFAULTS.
function developJsKeys(js) {
  const keys = new Set();
  for (let at = js.indexOf('k: "'); at >= 0; at = js.indexOf('k: "', at + 1)) {
    const end = js.indexOf('"', at + 4);
    if (end > 0) keys.add(js.slice(at + 4, end));
  }
  const start = js.indexOf("const DEVELOP_EXTRA_DEFAULTS = {");
  if (start < 0) throw new Error("DEVELOP_EXTRA_DEFAULTS is where develop.js keeps its non-slider fields");
  const block = js.slice(start);
  const end = block.indexOf("};");
  if (end < 0) throw new Error("DEVELOP_EXTRA_DEFAULTS is not closed");
  for (const line of block.slice(0, end).split("\n").slice(1)) {
    const name = line.trim().split(":")[0].trim();
    if (name && /^[a-z0-9_]+$/.test(name)) keys.add(name);
  }
  if (keys.size <= 20) throw new Error(`the scan found only ${keys.size} keys: develop.js changed shape and this check is now blind`);
  return [...keys].sort();
}

/// Not written as a `crs:` property: stored only in our own `storylight:Params` blob, which carries the whole edit.
const NOT_IN_CRS = {
  temp: "crs holds absolute Kelvin, ours is relative -100..100: writing one as the other corrupts Lightroom's white balance",
  tint: "same as temp",
  texture: "no Lightroom unit match measured",
  clarity: "no Lightroom unit match measured",
  dehaze: "no Lightroom unit match measured",
  encrisp: "ours alone",
  hsl_hue_red: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_hue_orange: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_hue_yellow: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_hue_green: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_hue_aqua: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_hue_blue: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_hue_purple: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_hue_magenta: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_sat_red: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_sat_orange: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_sat_yellow: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_sat_green: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_sat_aqua: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_sat_blue: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_sat_purple: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_sat_magenta: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_lum_red: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_lum_orange: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_lum_yellow: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_lum_green: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_lum_aqua: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_lum_blue: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_lum_purple: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  hsl_lum_magenta: "the colour mixer is not mapped to crs yet (#79 slice 3)",
  grading_shadows_hue: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_shadows_sat: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_shadows_lum: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_midtones_hue: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_midtones_sat: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_midtones_lum: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_highlights_hue: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_highlights_sat: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_highlights_lum: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_global_hue: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_global_sat: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_global_lum: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_blending: "colour grading is not mapped to crs yet (#79 slice 3)",
  grading_balance: "colour grading is not mapped to crs yet (#79 slice 3)",
  curve_highlights: "the parametric curve is not mapped",
  curve_lights: "the parametric curve is not mapped",
  curve_darks: "the parametric curve is not mapped",
  curve_shadows: "the parametric curve is not mapped",
  vignette_amount: "not mapped",
  vignette_midpoint: "not mapped",
  vignette_feather: "not mapped",
  vignette_roundness: "not mapped",
  flip_h: "the orientation is written as tiff:Orientation with the crop (#332), not as a key",
  flip_v: "same as flip_h",
  rotate_quarters: "same as flip_h",
  profile: "a profile is applied inside the demosaic; it rides in the blob",
  lens_correction: "a lens profile is given to the viewport on load; it rides in the blob",
  masks: "local adjustments ride in the blob",
  auto: "Auto's proposal rides in the blob; the sidecar has no key for it",
};
/// Not a control on the page's sliders or its extra-defaults block: set by other code.
const NOT_ON_PAGE = {
  auto: "written by Auto in the same change as the sliders",
  profile: "set by the profile picker through its own command, not a slider",
  lens_correction: "set by the lens-correction toggle through its own command",
  masks: "edited by the mask panel (mask commands), not a slider row",  hsl_hue_red: "its card comes with #79 slice 4",
  hsl_hue_orange: "its card comes with #79 slice 4",
  hsl_hue_yellow: "its card comes with #79 slice 4",
  hsl_hue_green: "its card comes with #79 slice 4",
  hsl_hue_aqua: "its card comes with #79 slice 4",
  hsl_hue_blue: "its card comes with #79 slice 4",
  hsl_hue_purple: "its card comes with #79 slice 4",
  hsl_hue_magenta: "its card comes with #79 slice 4",
  hsl_sat_red: "its card comes with #79 slice 4",
  hsl_sat_orange: "its card comes with #79 slice 4",
  hsl_sat_yellow: "its card comes with #79 slice 4",
  hsl_sat_green: "its card comes with #79 slice 4",
  hsl_sat_aqua: "its card comes with #79 slice 4",
  hsl_sat_blue: "its card comes with #79 slice 4",
  hsl_sat_purple: "its card comes with #79 slice 4",
  hsl_sat_magenta: "its card comes with #79 slice 4",
  hsl_lum_red: "its card comes with #79 slice 4",
  hsl_lum_orange: "its card comes with #79 slice 4",
  hsl_lum_yellow: "its card comes with #79 slice 4",
  hsl_lum_green: "its card comes with #79 slice 4",
  hsl_lum_aqua: "its card comes with #79 slice 4",
  hsl_lum_blue: "its card comes with #79 slice 4",
  hsl_lum_purple: "its card comes with #79 slice 4",
  hsl_lum_magenta: "its card comes with #79 slice 4",
  grading_shadows_hue: "its card comes with #79 slice 4",
  grading_shadows_sat: "its card comes with #79 slice 4",
  grading_shadows_lum: "its card comes with #79 slice 4",
  grading_midtones_hue: "its card comes with #79 slice 4",
  grading_midtones_sat: "its card comes with #79 slice 4",
  grading_midtones_lum: "its card comes with #79 slice 4",
  grading_highlights_hue: "its card comes with #79 slice 4",
  grading_highlights_sat: "its card comes with #79 slice 4",
  grading_highlights_lum: "its card comes with #79 slice 4",
  grading_global_hue: "its card comes with #79 slice 4",
  grading_global_sat: "its card comes with #79 slice 4",
  grading_global_lum: "its card comes with #79 slice 4",
  grading_blending: "its card comes with #79 slice 4",
  grading_balance: "its card comes with #79 slice 4",
};

/// The number after `label` in `line` (`min: -100`), if there is one.
function numberAfter(line, label) {
  const at = line.indexOf(label);
  if (at < 0) return null;
  const m = /^-?[0-9.]+/.exec(line.slice(at + label.length));
  return m ? Number(m[0]) : null;
}

/// Every problem between the UI and the Rust side, as strings (none: the contracts hold).
function check(root, facts) {
  const problems = [];
  const scripts = uiScripts(root);
  const html = read(root, "ui", "index.html");
  const developJs = read(root, "ui", "develop.js");
  const libraryJs = read(root, "ui", "library-base.js");

  // One word for the concept (#590): the UI says "stack", never the old word. (Words that merely contain it, like "compile", are fine.)
  const old = ["pi", "le"].join("");
  const saysIt = (text) => {
    const lower = text.toLowerCase();
    for (let i = lower.indexOf(old); i >= 0; i = lower.indexOf(old, i + 1)) {
      if (!lower.slice(0, i).endsWith("com")) return true;
    }
    return false;
  };
  for (const [file, text] of [...scripts, ["index.html", html]]) {
    if (saysIt(text)) problems.push(`ui/${file} says the old word for a stack`);
  }

  // The window starts in the splash colour (#407): the white flash before the page paints.
  try {
    const conf = JSON.parse(read(root, "app", "src-tauri", "tauri.conf.json"));
    const colour = conf.app.windows[0].backgroundColor;
    const at = html.indexOf("#sl-loading {");
    const rule = at < 0 ? "" : html.slice(at, html.indexOf("}", at));
    if (!colour) problems.push("tauri.conf.json: the main window sets no backgroundColor");
    else if (!rule.toLowerCase().includes(`background: ${colour.toLowerCase()}`)) problems.push(`tauri.conf.json backgroundColor ${colour} is not the splash background in ui/index.html: ${rule}`);
  } catch (e) {
    problems.push(`the splash colour could not be compared: ${e.message}`);
  }

  // Develop shows the same defaults the backend renders with.
  const developConst = (name) => {
    const m = new RegExp(`const ${name} = ([0-9.]+);`).exec(developJs);
    return m ? Number(m[1]) : null;
  };
  if (developConst("RAW_SHARPEN_DEFAULT") !== facts.raw_sharpen_default) problems.push(`ui/develop.js RAW_SHARPEN_DEFAULT is ${developConst("RAW_SHARPEN_DEFAULT")}, the backend's DEFAULT_RAW_SHARPEN ${facts.raw_sharpen_default}`);
  if (developConst("RAW_COLOR_NR_DEFAULT") !== facts.raw_color_nr_default) problems.push(`ui/develop.js RAW_COLOR_NR_DEFAULT is ${developConst("RAW_COLOR_NR_DEFAULT")}, the backend's DEFAULT_RAW_COLOR_NR ${facts.raw_color_nr_default}`);

  // The UI's copy of the raw extensions lists exactly ingest's RAW_EXTS.
  const rawList = between(libraryJs, "const RAW_EXTS = [", "]");
  if (rawList === null) problems.push("ui/library-base.js does not declare RAW_EXTS");
  else {
    const js = rawList.split(",").map((s) => s.trim().replace(/^"|"$/g, "")).filter(Boolean);
    if (JSON.stringify(js) !== JSON.stringify(facts.raw_exts)) problems.push(`ui/library-base.js RAW_EXTS ${JSON.stringify(js)} is not ingest's RAW_EXTS ${JSON.stringify(facts.raw_exts)}`);
  }

  // The UI sends its own grouping parameters with every scan and reset (the store's default, the Similarity slider's start), so the library's
  // default only matters when it equals them (#580 changed the default and the app kept grouping at the old one).
  const transforms = read(root, "ui", "state", "transforms.js");
  const params = between(transforms, "params: {", "}");
  if (params === null) problems.push("ui/state/transforms.js does not declare the grouping params default (data.library.params)");
  else {
    const field = (name) => {
      const m = new RegExp(`${name}:\\s*(-?[0-9]+)`).exec(params);
      return m ? Number(m[1]) : null;
    };
    for (const name of ["gap_secs", "max_distance"]) {
      if (field(name) !== facts.stacking_params[name]) problems.push(`the UI's grouping params default has ${name} ${field(name)}, the library's StackingParams::default() ${facts.stacking_params[name]}`);
    }
  }

  // The keymap the UI ships so keys work from the first frame is a copy of the registry's default bindings (#258).
  const block = (start) => {
    const body = between(libraryJs, start, "};");
    if (body === null) {
      problems.push(`${start} not found in ui/library-base.js`);
      return new Map();
    }
    return new Map(body.split("\n").map((l) => l.trim()).filter((l) => l.includes(": ")).map((l) => {
      const i = l.indexOf(": ");
      return [l.slice(0, i), l.slice(i + 2).replace(/,$/, "")];
    }));
  };
  const keymap = block("const KEYMAP = {");
  const labels = block("const KEYMAP_LABELS = {");
  for (const b of facts.bindings) {
    const want = `[${b.keys.map((k) => `"${k}"`).join(", ")}]`;
    if (!keymap.has(b.action)) problems.push(`${b.action} is not in the UI KEYMAP`);
    else if (keymap.get(b.action) !== want) problems.push(`default keys for ${b.action}: the UI has ${keymap.get(b.action)}, the registry ${want}`);
    if (!labels.has(b.action)) problems.push(`${b.action} has no UI label`);
    else if (labels.get(b.action) !== `"${b.label}"`) problems.push(`label for ${b.action}: the UI has ${labels.get(b.action)}, the registry "${b.label}"`);
  }

  // #102: the front end names the DevelopEdit fields too. DevelopEdit is #[serde(default)], so a key the UI sends that the struct does not have
  // is silently dropped: the slider just stops doing anything.
  let page = [];
  try {
    page = developJsKeys(developJs);
  } catch (e) {
    problems.push(e.message);
  }
  const fields = facts.develop_fields;
  for (const key of page) {
    if (!fields.includes(key)) problems.push(`ui/develop.js sends \`${key}\`, but DevelopEdit has no such field: serde(default) drops it silently, so that control would just stop working`);
  }
  // ...and the other direction: the three lists (the struct, the sidecar's crs keys, the page's controls) cannot drift apart unnoticed. Every
  // field must appear in both lists or be named above as deliberately absent from it; a stale exemption fails too.
  const crs = [...facts.crs_keys, "exposure", "crop_left", "crop_top", "crop_right", "crop_bottom", "straighten"];
  for (const f of fields) {
    const exemptCrs = f in NOT_IN_CRS;
    const exemptPage = f in NOT_ON_PAGE;
    if (!crs.includes(f) && !exemptCrs) problems.push(`\`${f}\` is a DevelopEdit field the sidecar writer has no key for: map it in xmp.rs (CRS_MAPPED / CRS_IMPORT_ONLY) or name it in NOT_IN_CRS (tools/ui-smoke/contract-values.js) with the reason`);
    if (crs.includes(f) && exemptCrs) problems.push(`\`${f}\` is now written to the sidecar: remove it from NOT_IN_CRS`);
    if (!page.includes(f) && !exemptPage) problems.push(`\`${f}\` is a DevelopEdit field ui/develop.js never names: add its control or default, or name it in NOT_ON_PAGE (tools/ui-smoke/contract-values.js) with the reason`);
    if (page.includes(f) && exemptPage) problems.push(`\`${f}\` is now on the page: remove it from NOT_ON_PAGE`);
  }
  for (const k of new Set([...Object.keys(NOT_IN_CRS), ...Object.keys(NOT_ON_PAGE)])) {
    if (!fields.includes(k)) problems.push(`\`${k}\` is in an exemption list but DevelopEdit has no such field any more`);
  }

  // #637: range_of is a Rust copy of the slider ranges in ui/develop.js's table, so develop_set's add mode clamps where the slider stops.
  const sliders = [];
  for (const line of developJs.split("\n")) {
    const at = line.indexOf('{ k: "');
    if (at < 0) continue;
    const key = line.slice(at + 6).split('"')[0];
    const lo = numberAfter(line, "min: ");
    const hi = numberAfter(line, "max: ");
    if (lo !== null && hi !== null) sliders.push([key, lo, hi]);
  }
  if (sliders.length < 25) problems.push(`found only ${sliders.length} sliders in ui/develop.js: did its table's shape change?`);
  for (const [key, lo, hi] of sliders) {
    const r = facts.slider_ranges[key];
    if (!r) problems.push(`${key}: a slider in develop.js (${lo}..${hi}) with no range_of`);
    else if (r[0] !== lo || r[1] !== hi) problems.push(`${key}: develop.js ${lo}..${hi}, range_of ${r[0]}..${r[1]}`);
  }
  for (const key of Object.keys(facts.slider_ranges)) {
    if (!sliders.some(([k]) => k === key) && !(key in NOT_ON_PAGE)) problems.push(`${key}: in range_of but no slider of that name in develop.js`);
  }

  // #102: ui/paste.js keeps its own list of the setting groups (the card Copy opens); it must say what GROUPS says, and tick by default the
  // groups DEFAULT_GROUPS names.
  const groupsBlock = between(read(root, "ui", "paste.js"), "const SETTINGS_GROUPS = [", "\n];");
  if (groupsBlock === null) problems.push("ui/paste.js does not declare SETTINGS_GROUPS");
  else {
    const quoted = (s) => [...s.matchAll(/"([^"]*)"/g)].map((m) => m[1]);
    const js = groupsBlock.split("\n").filter((l) => l.trim().startsWith("{ id: ")).map((line) => {
      const after = (label) => line.slice(line.indexOf(label) + label.length);
      return { id: quoted(after("id: "))[0], name: quoted(after("name: "))[0], on: after("on: ").startsWith("true"), keys: quoted(line.slice(line.indexOf("keys: [") + 6)) };
    });
    if (js.length !== facts.setting_groups.length) problems.push(`paste.js lists ${js.length} groups, GROUPS ${facts.setting_groups.length}`);
    js.forEach((g, i) => {
      const r = facts.setting_groups[i];
      if (!r) return;
      if (g.id !== r.id) problems.push(`paste.js group ${i}: id ${g.id}, GROUPS ${r.id}`);
      if (g.name !== r.name) problems.push(`paste.js ${g.id}: label ${g.name}, GROUPS ${r.name}`);
      if (g.on !== r.on) problems.push(`paste.js ${g.id}: ticked by default ${g.on}, DEFAULT_GROUPS ${r.on}`);
      if (JSON.stringify(g.keys) !== JSON.stringify(r.keys)) problems.push(`paste.js ${g.id}: settings ${JSON.stringify(g.keys)}, GROUPS ${JSON.stringify(r.keys)}`);
    });
  }

  // The dialog plugin only runs a command its capability allows, and window.confirm is not a real dialog here: the UI asks through askUser.
  const cap = JSON.parse(read(root, "app", "src-tauri", "capabilities", "default.json"));
  const DEFAULT = ["dialog:allow-message", "dialog:allow-save", "dialog:allow-open"];
  const granted = cap.permissions.filter((p) => typeof p === "string").flatMap((p) => (p === "dialog:default" ? DEFAULT : [p]));
  const API = [["open", "dialog:allow-open"], ["save", "dialog:allow-save"], ["message", "dialog:allow-message"], ["ask", "dialog:allow-message"], ["confirm", "dialog:allow-message"]];
  for (const [file, text] of scripts) {
    const destructured = destructuredDialogNames(text);
    for (const [api, perm] of API) {
      const used = text.includes(`__TAURI__.dialog.${api}(`) || destructured.includes(api);
      if (used && !granted.includes(perm)) problems.push(`${file} uses dialog.${api}, which needs ${perm}: add it to capabilities/default.json`);
    }
    text.split("\n").forEach((line, i) => {
      const t = line.trimStart();
      if (t.startsWith("//") || t.startsWith("window.confirm =")) return;
      if (callsBareConfirm(line)) problems.push(`${file}:${i + 1}: window.confirm doesn't ask here (it answers yes); use askUser: ${t}`);
    });
  }
  return problems;
}

module.exports = { check, destructuredDialogNames, callsBareConfirm, developJsKeys, NOT_IN_CRS, NOT_ON_PAGE };
