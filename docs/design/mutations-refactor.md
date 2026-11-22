# The mutations / dataproducts refactor (partly built)

> **Renamed (#979, JW 2026-11-21):** `mutations/` is now `app/src-tauri/src/commands/`, and the command table is `commands/list.rs`. Where this page says mutation, read command.

> **Status (2026-10-11).** Built: `app/src-tauri/src/commands/` (one receiver per
> command: flag, label, caption, name, order, cover, stack, develop, history, the HDR
> merge, presets and the rest), each running inside `cat.transaction`; `CatalogTx`
> (crates/catalog/src/lib.rs, the public handle the closure sees); and step 1 of the
> sequencing below, the three local fixes (#42-#44). The command registry and Ops
> (#526) went further than this page proposed: see commands-and-ops.md. Not built:
> DataProducts, the scheduler and AIMD cap (#45, #46), and the Action/DataProduct split
> pressure test (#54). Read the sections below as the design, not as a plan to start.
>
> The rest of this header is the original note. Not the current job. Kept because the design is settled and what is
> left is still worth doing; its three prerequisite local fixes (#42–#44) already landed.
> Pick it up deliberately, not by default. This was a section of TODO.md
> until the todo list moved to the dev store (2026-08-29); the numbered items
> it mentions are todos there (`todo_list {id}`). Some of it has since
> happened in other forms (the mutation receivers of #161, the bus); check the
> code before acting on it.

The goal (JW): stop scattering operations through the command handlers. Give
every operation **one home**, Rails-style — one kind of file in one place.

### Vocabulary (settled)

Three contracts (design doc §2): **Mutation** (changes user-visible state),
**DataProduct** (read-only analysis — pure function of content), **Reconciliation**
(idempotent but mutating — sidecar seeding, LR interop). The word is
**mutations**, deliberately, not:
- *"actions"* — "action" is already the priority *class* (action vs chore,
  principle 3); reusing it for the work-type re-collides what we untangled.
- *"transformations"* — implies image transforms, which are mostly shader
  uniforms (dehaze/rotate/exposure), not jobs at all.

### The directory system (settled in principle)

```
commands/            # one file = one mutation; ALL of them declared in mod.rs
  mod.rs              #   the registry (Rust has no autoload — this list IS it)
  flag.rs · merge_stack.rs · split_stack.rs · name_stack.rs · set_develop.rs
  import.rs · export.rs · reconcile_sidecars.rs · …
dataproducts/         # one file = one read-only product
  mod.rs
  histogram.rs · sharpness.rs · edge_map.rs · saliency.rs · …
```

A change is a **request topic with one receiver** (messaging.md) that calls into `commands::<name>`; the
logic lives in the mutation file, not the handler. Adding a mutation = drop a
file, list it in `mod.rs`.

### ✔ THE FORK — SETTLED 2026-08-15: **A, via a typed transaction handle**

JW delegated this to "whichever is idiomatic / best practice for Rust." The
answer is **A (catalog owns all SQL), delivered through a typed `CatalogTx`
handle** so a mutation still owns its whole operation in one file. This dissolves
the A-vs-B dichotomy the reverted reference slice exposed.

Why A over B, on Rust merits (who: this session; why: below; what would reverse
it: a measured case where the encapsulation genuinely costs more than the drift
it prevents):

- **Invariants must be enforced by encapsulation.** `set_flag` canonicalizes the
  path, stamps `edited_at`/`xmp_dirty`, clamps the flag; stack writes carry the
  `EDITED_BY`/`updated_at` discipline. Hand-rolling those *already* caused two
  data-loss bugs (see `pathkey.rs`, ARCHITECTURE §crate-rules). B re-opens that
  hazard in every mutation file. A keeps it closed by construction.
- **Raw SQL is the `unsafe` of a data layer** — idiomatic Rust concentrates the
  dangerous primitive behind a safe API and audits it in one place. Spraying SQL
  across `commands/*.rs` is spraying `unsafe`.
- **The codebase already has the drift evidence** — finding #31 / #104:
  `migrate.rs` duplicated SQL and drifted (INSERT OR IGNORE vs UPSERT). B is the
  pattern we already filed a bug against.

**Resolving "one op in two files = scattering":** the refactor's goal is to stop
scattering *orchestration* through command handlers — A meets that fully (each
op's logic is in one `commands/x.rs`). Calling a catalog method is
*composition*, not scattering (JW's Rails analogy argues for A: a model owns
logic in one file and calls ActiveRecord; it does not inline SQL). The reference
slice felt like scattering because `Catalog::set_flags` was a thin 1:1 mirror.
The fix is altitude + composability: **generalize the existing `detach_files_tx`
private helper into a public `CatalogTx` handle**, and let the mutation own the
transaction boundary:

```rust
// catalog: the mutation owns the boundary; SQL + invariants stay inside catalog
cat.transaction(|tx| { for p in &paths { tx.set_flag(p, flag)?; } Ok(()) })
```

The closure sees only `&CatalogTx` (never `&Catalog`), so a re-entrant-mutex
deadlock is unrepresentable, and holding the mutex for the closure *is* the
design's depth-1 catalog-write serialization (§7).

**Settled sub-decisions:** (1) **shell vs crate** — `commands/` can start in the
shell; because the load-bearing SQL stays in the `catalog` crate (reachable by
`slcli`/MCP), finding #36 can't bite and promoting `commands/` to a crate later
moves no SQL. (2) **plain fns**, not a `Mutation` trait (matches design §4); the
tx handle doesn't force a trait.

### Sequencing (recommended — the review's YAGNI dissent, which JW's own §14
note echoes)

1. The three **local fixes** first (#42–#44 below) — they need no scheduler and
   are literally the first files that go in `commands/`.
2. Then **run one real Claude collection cycle** (#52) to learn what the
   scheduler and DataProducts actually need. (A read-only cycle ran on 2026-08-23. The Tech Lead ruled on 2026-10-11 (#457) that the scheduler's hold no
   longer waits for a full cycle: it lifts when the Efficiency tab's "Waiting in line" and slow-inputs headline show
   the need on JW's real dev-mode days.)
3. **Then** build the general machinery (#45–#46).

### Shader vs export (settled modeling)

The image-adjustment math lives **once**, in `pipeline_common.wgsl` (WGSL = a
GPU program run per-pixel). The live preview, the histogram, and — when built —
**export all run that same shader**, just aimed at different targets/resolutions.
So there are **not** two copies of "how to apply brightness"; export is a
`commands/export.rs` that runs the shared shader at full res into a file. The
only legitimate difference is *upstream* (export wants the full-res / better
demosaic, #77–#78), not the adjustment math. Also single-source the params:
`DevelopEdit` currently exists in 3 unlinked copies (#102), so a renamed slider
silently stops exporting — fix that alongside export.

