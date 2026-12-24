"use strict";
// node tools/licences/gen.js           check: THIRD-PARTY.md lists every third-party crate in Cargo.lock at its version, every licence is one a GPLv3-or-later
//                                      program may ship, and every item of inventory.json is accounted for. Needs no network and no unpacked crates (#1088).
// node tools/licences/gen.js --write   regenerate NOTICE and THIRD-PARTY.md from Cargo.lock, the unpacked crates in the user's cargo registry (their Cargo.toml
//                                      says the licence) and inventory.json (everything that is not a crate: models, fonts, icons, vendored JS).
// A licence this program may not ship (or an unknown one) is never written over: it goes under FINDINGS at the top of THIRD-PARTY.md for the people who decide.
const fs = require("fs");
const os = require("os");
const path = require("path");

const ROOT = path.resolve(__dirname, "../..");
const THIRD = path.join(ROOT, "THIRD-PARTY.md");
const NOTICE = path.join(ROOT, "NOTICE");

// SPDX ids that may ship inside a GPL-3.0-or-later program (permissive, weak-copyleft by section 3, or the GPL family itself).
const ALLOWED = new Set([
  "MIT", "MIT-0", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unlicense", "CC0-1.0", "0BSD", "BSL-1.0", "MPL-2.0", "Unicode-3.0",
  "Unicode-DFS-2016", "OFL-1.1", "CDLA-Permissive-2.0", "Libpng", "bzip2-1.0.6", "NCSA", "GPL-3.0-or-later", "GPL-3.0-only", "GPL-3.0", "LGPL-2.1-or-later",
  "LGPL-2.1-only", "LGPL-3.0-or-later", "LGPL-3.0-only", "AGPL-3.0-or-later", "AGPL-3.0-only", "BSD-1-Clause", "OpenSSL-standalone",
]);

// Does the SPDX expression offer a way to ship it? `A OR B`: either; `A AND B`: both; `X WITH exception`: X.
function shippable(expr) {
  const norm = expr.replace(/\//g, " OR ").replace(/[()]/g, " ").trim();
  return norm.split(/\s+OR\s+/i).some((alt) => alt.split(/\s+AND\s+/i).every((term) => ALLOWED.has(term.replace(/\s+WITH\s+.*$/i, "").trim())));
}

// A crate in Cargo.lock that was never unpacked on this machine is one this machine's build does not use (another platform's: Android, Linux, macOS,
// WebAssembly). Its licence is not read here; it is counted, not listed one by one as a finding.
const NOT_UNPACKED = "not read (not built on this machine)";

function lockPackages() {
  const text = fs.readFileSync(path.join(ROOT, "Cargo.lock"), "utf8");
  const out = [];
  for (const block of text.split(/\r?\n\r?\n/)) {
    if (!block.includes("[[package]]")) continue;
    const name = /^name = "(.*)"/m.exec(block)?.[1];
    const version = /^version = "(.*)"/m.exec(block)?.[1];
    const source = /^source = "(.*)"/m.exec(block)?.[1];
    if (name && version && source) out.push({ name, version, source });
  }
  return out.sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
}

function registryDirs() {
  const home = process.env["CARGO_" + "HOME"] || path.join(os.homedir(), ".cargo");
  const base = path.join(home, "registry", "src");
  try {
    return fs.readdirSync(base).map((d) => path.join(base, d));
  } catch {
    return [];
  }
}

function crateInfo(pkg, dirs) {
  for (const d of dirs) {
    const p = path.join(d, `${pkg.name}-${pkg.version}`, "Cargo.toml");
    if (!fs.existsSync(p)) continue;
    const t = fs.readFileSync(p, "utf8");
    const pkgSection = t.split(/^\[(?!package\])/m)[0]; // up to the next table: the [package] one
    const lic = /^license\s*=\s*"([^"]*)"/m.exec(pkgSection)?.[1];
    const repo = /^repository\s*=\s*"([^"]*)"/m.exec(pkgSection)?.[1] || /^homepage\s*=\s*"([^"]*)"/m.exec(pkgSection)?.[1] || "";
    const licFile = /^license-file\s*=\s*"([^"]*)"/m.exec(pkgSection)?.[1];
    return { license: lic || (licFile ? `see ${licFile}` : "unknown"), repo };
  }
  return { license: NOT_UNPACKED, repo: "" };
}

function inventory() {
  return JSON.parse(fs.readFileSync(path.join(__dirname, "inventory.json"), "utf8"));
}

function parseThird() {
  const text = fs.readFileSync(THIRD, "utf8");
  const rows = new Map();
  for (const line of text.split(/\r?\n/)) {
    const m = /^\| `([^`]+)` \| ([^|]+?) \| ([^|]+?) \| ([^|]*) \|$/.exec(line);
    if (m) rows.set(`${m[1]} ${m[2]}`, m[3]);
  }
  return rows;
}

function render(pkgs, infos, inv) {
  const findings = [];
  const rows = pkgs.map((p, i) => {
    const info = infos[i];
    if (info.license !== NOT_UNPACKED && (info.license === "unknown" || info.license.startsWith("see ") || !shippable(info.license))) {
      findings.push(`crate \`${p.name}\` ${p.version}: licence "${info.license}" is not on the list of licences that may ship`);
    }
    return `| \`${p.name}\` | ${p.version} | ${info.license} | ${info.repo} |`;
  });
  for (const it of inv.items) {
    if (it.finding) findings.push(`${it.name}: ${it.finding}`);
    else if (it.shipped !== false && !shippable(it.license)) findings.push(`${it.name}: licence "${it.license}" is not on the list of licences that may ship`);
  }
  const lines = [];
  lines.push("# Third-party software and data", "");
  lines.push("<!-- Generated by tools/licences/gen.js --write from Cargo.lock, the crates' own Cargo.toml and tools/licences/inventory.json. Do not edit by hand. -->", "");
  lines.push("Storylight is licensed GPL-3.0-or-later (see LICENSE). It includes, links, or downloads the following.", "");
  lines.push("## Findings (for the people who decide)", "");
  const unread = infos.filter((i) => i.license === NOT_UNPACKED).length;
  if (unread) findings.push(`${unread} crates in Cargo.lock were not unpacked on the machine that wrote this file (other platforms' crates), so their licences were not read: write this file again on a machine that has fetched every platform before a release`);
  lines.push(findings.length ? findings.map((f) => `- ${f}`).join("\n") : "None.", "");
  lines.push("## Models, fonts, icons, vendored code and data", "");
  lines.push("| Item | Kind | Version | Licence | How it reaches the user | Redistribution | Source |", "|---|---|---|---|---|---|---|");
  for (const it of inv.items) {
    lines.push(`| ${it.name} | ${it.kind} | ${it.version || ""} | ${it.license} | ${it.reaches} | ${it.redistribute} | ${it.source || ""} |`);
  }
  lines.push("", "Notes:", "");
  for (const it of inv.items.filter((x) => x.note)) lines.push(`- ${it.name}: ${it.note}`);
  lines.push("", "## Rust crates (from Cargo.lock)", "");
  lines.push(`${pkgs.length} crates from crates.io or git.`, "");
  lines.push("| Crate | Version | Licence | Repository |", "|---|---|---|---|", ...rows, "");
  return lines.join("\n");
}

function renderNotice() {
  return [
    "Storylight",
    "Copyright (C) Storylight contributors",
    "",
    "Storylight is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published by the Free",
    "Software Foundation, either version 3 of the License, or (at your option) any later version. It is distributed in the hope that it will be useful,",
    "but WITHOUT ANY WARRANTY. The full text is in LICENSE.",
    "",
    "Storylight includes and downloads third-party software, models, fonts and icons under their own licences. They are listed with their licences and",
    "sources in THIRD-PARTY.md, which is generated by tools/licences/gen.js. The licence texts that ask to travel with a copy are kept next to the",
    "thing they cover (ui/vendor/lit-html/LICENSE, ui/vendor/tabler-icons/LICENSE, ui/fonts/*-OFL.txt, crates/vision/licenses/).",
    "",
    "Notices that ask to be kept:",
    "",
    "- Tabler Icons, MIT, Copyright (c) 2020-2026 Paweł Kuna: a few icons in the app are copied from it as SVG paths (the licence text is",
    "  ui/vendor/tabler-icons/LICENSE).",
    "- SCUNet, Apache License 2.0, Copyright 2022 Kai Zhang: the Trained denoise model is an ONNX conversion of its pretrained weights; the licence text",
    "  and the notice of the conversion are in crates/vision/licenses/ (scunet-APACHE-2.0.txt, scunet-NOTICE.txt).",
    "- EfficientViT-Seg, Apache License 2.0: the two segmentation models are ONNX conversions of its weights (crates/vision/licenses/).",
    "- lensfun lens database, CC BY-SA 3.0, by the lensfun project (https://lensfun.github.io/): not shipped; the app downloads it unchanged when",
    "  lens corrections first need it, with its licence text (COPYING.CC_BY-SA_3.0) beside it.",
    "- DirectX Shader Compiler (dxcompiler.dll and dxil.dll, version 1.10.2611.19, by Microsoft, from the NuGet package Microsoft.Direct3D.DXC),",
    "  shipped unmodified beside the app. Its licence text follows.",
    "",
    fs.readFileSync(path.join(__dirname, "dxc-LICENSE-LLVM.txt"), "utf8").replace(/\r\n/g, "\n").trimEnd(),
    "",
  ].join("\n");
}

function check() {
  const inv = inventory();
  const rows = parseThird();
  const problems = [];
  const pkgs = lockPackages();
  for (const p of pkgs) {
    if (rows.get(`${p.name} ${p.version}`) === undefined) problems.push(`crate ${p.name} ${p.version} is in Cargo.lock but not in THIRD-PARTY.md: run node tools/licences/gen.js --write`);
  }
  const lock = new Set(pkgs.map((p) => `${p.name} ${p.version}`));
  for (const k of rows.keys()) if (!lock.has(k)) problems.push(`THIRD-PARTY.md lists ${k}, which Cargo.lock no longer has: run node tools/licences/gen.js --write`);
  const thirdText = fs.readFileSync(THIRD, "utf8");
  for (const [k, lic] of rows) {
    if (lic !== NOT_UNPACKED && (lic === "unknown" || lic.startsWith("see ") || !shippable(lic)) && !thirdText.includes(`crate \`${k.split(" ")[0]}\``)) problems.push(`${k} (${lic}): a licence that may not ship, and not under FINDINGS`);
  }
  for (const it of inv.items) {
    for (const f of ["name", "kind", "license", "reaches", "redistribute"]) if (!it[f]) problems.push(`inventory item ${it.name || "?"} has no ${f}`);
    if (it.shipped !== false && (it.redistribute !== "yes" || !shippable(it.license || "")) && !it.finding) problems.push(`inventory item ${it.name}: redistribution "${it.redistribute}" or licence "${it.license}" needs a "finding" text`);
    if (!thirdText.includes(`| ${it.name} |`)) problems.push(`inventory item ${it.name} is not in THIRD-PARTY.md: run node tools/licences/gen.js --write`);
  }
  if (!fs.existsSync(NOTICE)) problems.push("NOTICE is missing");
  else if (fs.readFileSync(NOTICE, "utf8").replace(/\r\n/g, "\n") !== renderNotice()) problems.push("NOTICE differs from what gen.js writes: run node tools/licences/gen.js --write");
  const findings = (thirdText.split("## Findings (for the people who decide)")[1] || "").split("\n## ")[0].split("\n").filter((l) => l.startsWith("- "));
  console.log(`licences: ${pkgs.length} crates, ${inv.items.length} other items, ${findings.length} findings listed for the people who decide`);
  for (const p of problems) console.log(`  ${p}`);
  return problems.length ? 1 : 0;
}

function write() {
  const dirs = registryDirs();
  if (!dirs.length) {
    console.log("no unpacked crates under the cargo registry: build once first");
    return 1;
  }
  const pkgs = lockPackages();
  const infos = pkgs.map((p) => crateInfo(p, dirs));
  fs.writeFileSync(THIRD, render(pkgs, infos, inventory()));
  fs.writeFileSync(NOTICE, renderNotice());
  console.log(`THIRD-PARTY.md and NOTICE written: ${pkgs.length} crates, ${infos.filter((i) => i.license === "unknown").length} with an unknown licence`);
  return 0;
}

function selfTest() {
  const t = [];
  const ok = (n, c) => t.push([n, c]);
  ok("MIT ships", shippable("MIT"));
  ok("MIT OR Apache-2.0 ships", shippable("MIT OR Apache-2.0"));
  ok("legacy MIT/Apache-2.0 ships", shippable("MIT/Apache-2.0"));
  ok("Apache-2.0 WITH LLVM-exception ships", shippable("Apache-2.0 WITH LLVM-exception"));
  ok("(MIT OR Apache-2.0) AND Unicode-3.0 ships", shippable("(MIT OR Apache-2.0) AND Unicode-3.0"));
  ok("CC-BY-NC-4.0 does not", !shippable("CC-BY-NC-4.0"));
  ok("MIT AND SSPL-1.0 does not (every AND term must)", !shippable("MIT AND SSPL-1.0"));
  ok("unknown does not", !shippable("unknown"));
  const bad = t.filter(([, c]) => !c);
  for (const [n] of bad) console.log(`SELFTEST FAILED: ${n}`);
  console.log(`licences selftest: ${t.length - bad.length}/${t.length}`);
  return bad.length ? 1 : 0;
}

if (process.argv.includes("--selftest")) process.exit(selfTest());
if (process.argv.includes("--write")) process.exit(selfTest() || write());
if (require.main === module) process.exit(selfTest() || check());
module.exports = { shippable };
