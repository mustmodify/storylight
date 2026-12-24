// node tools/dxc/stage.js <folder> [destination]: put Microsoft's DXC (dxcompiler.dll, dxil.dll) beside the release exe, before `bundle` (#1129).
// The installer carries them; they are not in git. <folder> is build\native\bin\x64 of the unpacked NuGet package Microsoft.Direct3D.DXC 1.10.2611.19
// (https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.dxc/1.10.2611.19/microsoft.direct3d.dxc.1.10.2611.19.nupkg). The default
// destination is this checkout's target/release. A file whose SHA-256 is not the pinned one is refused and nothing is copied.
"use strict";
const crypto = require("crypto");
const fs = require("fs");
const path = require("path");

// The same pair as SHIPPED_DXC in crates/pipeline/src/dxc.rs (a test there holds them equal). The licence that goes with them is
// tools/licences/dxc-LICENSE-LLVM.txt, which gen.js puts in NOTICE.
const PINNED = {
  "dxcompiler.dll": "518cca724267f5d89e1ab5610b70cdcb29311ed65bb9f20ce956f451e7245238",
  "dxil.dll": "5f85c590a2580c261c8969d1667b8ffeb9bd4bb4e983e067ec880ae4e7039b85",
};

const [from, to = path.join(__dirname, "..", "..", "target", "release")] = process.argv.slice(2);
if (!from) {
  console.log("usage: node tools/dxc/stage.js <folder with dxcompiler.dll and dxil.dll> [destination]");
  process.exit(2);
}
const wrong = [];
for (const [name, want] of Object.entries(PINNED)) {
  const file = path.join(from, name);
  if (!fs.existsSync(file)) wrong.push(`${name} is not in that folder`);
  else if (crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex") !== want) wrong.push(`${name} is not the pinned file (sha256 differs)`);
}
if (wrong.length) {
  for (const w of wrong) console.log(w);
  process.exit(1);
}
fs.mkdirSync(to, { recursive: true });
for (const name of Object.keys(PINNED)) fs.copyFileSync(path.join(from, name), path.join(to, name));
console.log(`dxcompiler.dll and dxil.dll (1.10.2611.19) copied to ${path.resolve(to)}`);
