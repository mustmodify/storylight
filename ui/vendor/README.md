# ui/vendor

Third-party code the UI loads, committed as it shipped. Nothing here is fetched at run time, and nothing here is edited.

## lit-html 3.3.3

The drawing library of the view-state plan (docs/design/view-state.md 3.2b, 3.3): a renderer writes a template once and lit-html updates only
the parts whose values changed; `repeat` keeps a list's items by key. JW said yes to downloading lit-html, and only lit-html (2026-10-11,
relayed on the dev board, 1214).

| | |
|---|---|
| Package | `lit-html` 3.3.3 (npm, published 2026-05-14), licence BSD-3-Clause |
| Source | https://registry.npmjs.org/lit-html/-/lit-html-3.3.3.tgz |
| Tarball sha256 | `ae004138a6327c362fee8e48db2a8ee9619a6ca3014c802857395e6ac447a0eb` (314,503 bytes) |
| npm integrity | `sha512-el8M6jK2o3RXBnrSHX3ZKrsN8zEV63pSExTO1wYJz7QndGYZ8353e2a5PPX+qHe2aGayfnchQmkAojaWAREOIA==` |
| Integrity check | the tarball's sha512, computed here, equals the registry's `dist.integrity` above (checked 2026-10-11) |
| Fetched | 2026-10-11 with `npm pack lit-html@3.3.3` into an empty folder, unpacked there, and only the files below copied |

The package's own production build, as separate ES modules (they import each other by relative path, so they are four files and not one):

| File here | In the package | sha256 |
|---|---|---|
| `lit-html/lit-html.js` | `lit-html.js` | `b878e7f95dec8a9b6e9b217faca6b6a11bad82ebc44c0caa77419ed83edd81f2` |
| `lit-html/directive.js` | `directive.js` | `3344c4f41c69cd0701d3937e8f9ef90bd845614bf6456d0b8314b7c51d415b9d` |
| `lit-html/directive-helpers.js` | `directive-helpers.js` | `f7fb1154b8f72ed2cc08b05eaeed71c99270e9ad2d48620ed24688a1af4c2b62` |
| `lit-html/directives/repeat.js` | `directives/repeat.js` | `083140026ecd8665fedd15b17769f9d516252a9f1502f1e91e6967686ee82626` |
| `lit-html/LICENSE` | `LICENSE` | `2b66f9390afde29edfe4314daff93f01fb182e1178053e228120178987e5db75` |

To check: `cd ui/vendor/lit-html && sha256sum -c` against the table, or `npm pack lit-html@3.3.3` and compare.

## How the UI loads it

The UI is classic `<script>` tags, and lit-html ships only as ES modules. `lit-shim.js` is the one `<script type="module">`: it imports `html`, `render`, `noChange`, `Directive`, `directive`, `PartType`,
`nothing` and `repeat`, sets `window.lit = { html, render, nothing, noChange, repeat, Directive, directive, PartType }`, and fires a `lit-ready` event on `window`. Module scripts run after
the classic ones, so a renderer that uses `lit` checks `window.lit` and waits for `lit-ready` once. No other file uses `import`.
`.gitattributes` marks this folder `-text` so a checkout is byte-for-byte what is listed above.

## Tabler Icons (licence text only)

A few icons in `ui/header-menus.js` and `ui/masks.js` are Tabler Icons (outline) copied as SVG paths, and a few more are drawn in the same style. The code is not
loaded from here: this folder holds only the MIT licence text that has to travel with a copy (`tabler-icons/LICENSE`, Copyright (c) 2020-2026 Paweł Kuna).
