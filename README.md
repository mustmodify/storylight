# Storylight

A configurable raw photo editor and library manager for Windows, built for the amateur photographer: fast, easy basics, with fine-grained control one drill-down away.

- Full specification: [docs/SPEC.md](docs/SPEC.md)
- What is built today: [docs/app.md](docs/app.md)
- Command-line tools: [docs/slcli.md](docs/slcli.md) — scene grouping + contact sheets for AI-assisted culling
- Architecture: Tauri 2 shell, Rust core, wgpu GPU pipeline, native HDR viewport
- License: GPLv3 (see SPEC.md §14)

## Repository layout (planned)

```
crates/
  core/       shared types, command registry
  pipeline/   wgpu image pipeline (decode → demosaic → tone → display)
  catalog/    SQLite library, import, XMP sidecars
  merge/      HDR merge engines
  ai/         ONNX masks, chat tool bridge
  export/     export pipeline + destinations
  ingest/     card scanning, event grouping, verified import (built)
  library/    collections and similarity groupings (built)
  cli/        slcli headless tools (built)
app/          Tauri 2 shell
ui/           Svelte front end
docs/         specification and design notes
```

## Status

Phase 0 (walking skeleton) **complete** — 0.5 ms core render, 2.4 ms round-trip
against a 50 ms target, native GPU viewport proven inside the Tauri shell.

Phase 2 in progress: the Import and Library views work end to end (verified
card import, similarity groupings). The catalog itself is not built, so Develop
edits do not yet persist. See [docs/app.md](docs/app.md) for detail and
SPEC.md §15 for the roadmap.
