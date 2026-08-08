# Storylight

A configurable raw photo editor and library manager for Windows, built for the amateur photographer: fast, easy basics, with fine-grained control one drill-down away.

- Full specification: [docs/SPEC.md](docs/SPEC.md)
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
  cli/        slcli headless tools (built)
app/          Tauri 2 shell
ui/           Svelte front end
docs/         specification and design notes
```

## Status

Phase 0 (walking skeleton) — in progress. See SPEC.md §15 for the roadmap.
