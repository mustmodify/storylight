## Dev mode, build tooling and tests (DVT)

This area covers the dev-mode store (`devtools.rs`: todos, claims, build leases, schema claims), `scripts/build.ps1`, `build.rs`, the workspace manifests, the ui-smoke harness, the catalog/pipeline/ingest/library/metrics/vision examples, the model scripts, and the shared test helpers. Nothing here can corrupt a user's photos or catalog. The risks are lost work items, dev tools that report success when they should fail, and build tooling that breaks the house rules on JW's machine. Fix first: **DVT-3** (todos added to the archive after the running exe was built are silently dropped when the store is created); **DVT-7** and **DVT-1** (`build.ps1 -p <pkg>` builds the whole workspace, and every build uses all cores despite the `-j 2` rule); **DVT-6** (`render_smoke` prints OK when a shader fails to compile). The tracked **DVT-2** (`build.ps1` stops other sessions' MCP relays) also needs a decision soon.

### MED

**DVT-1 · scripts/build.ps1 runs cargo build at full parallelism, against CONTRIBUTING's -j 2 rule** — refactor · CONFIRMED · found by S12, U34, R04 (×3)
- **Where:** `scripts/build.ps1:49` (also `.cargo/config.toml:11-12`, `CONTRIBUTING.md:56-63`)
- **What:** CONTRIBUTING §1 asks for `cargo build -j 2` or `CARGO_BUILD_JOBS=2` because full-parallel builds have locked up JW's PC. The repo's own build helper runs `cargo build` with no `-j`, and `.cargo/config.toml` sets no `build.jobs`, so cargo starts one job per logical CPU.
- **Scenario:** A session runs `.\scripts\build.ps1` as its usage text shows, on the 12-thread i5-11600KF. About 12 rustc processes run for the ~13-minute cold build. CONTRIBUTING links this load to JW's lock-ups.
- **Fix (recommendation):** Default the helper to `-j 2` unless the caller passes `-j` or sets `CARGO_BUILD_JOBS`. Alternatively, set `[build] jobs = 2` in `.cargo/config.toml` so every checkout and worktree gets it, and say in CONTRIBUTING that it is enforced there.
- **Verifier:** build.ps1:49 never adds `-j`, and config.toml has only rustc-wrapper. The usage text (build.ps1:17-20) shows calls without `-j`. It stays MED because a caller can still pass `-j 2`.

**DVT-3 · The TODO archive is compiled into the exe, so archive edits made after the running exe was built are silently lost when the store is created** — data-safety · CONFIRMED · found by U15, S12 (×2)
- **Where:** `app/src-tauri/src/devtools.rs:274` (also `devtools.rs:286-292`, `TODO.md:30-38`, `docs/old/TODO-2026-08-29.md:3-8`, `CONTRIBUTING.md:207-209`)
- **What:** `TODO_MD` is `include_str!`. The store imports the copy of the archive compiled into whichever exe opens it first, and never reads the file again. No store exists yet, and the archive is still the live list (edited three times on 08-30, and again since in 53fc4a2). TODO.md calls the archive "frozen; the app imported it", and CONTRIBUTING says the list "is no longer a file". Both statements are false today.
- **Scenario:** JW's running exe was built before 1eef2fc. He turns on Developer mode and a session calls `dev_list_todo`. The store is created without #187-#191 (or more, depending on when that exe was built). From then on the docs say to ignore the file, so those items are lost with no message. The next `dev_add_todo` can then reuse #187 for an unrelated item.
- **Fix (recommendation):** At import time, read `<repo>/docs/old/TODO-2026-08-29.md` from disk, and use the compiled copy only if the file is missing. Record the item count and highest id in meta, and report them in the first `dev_` reply. Correct TODO.md and CONTRIBUTING: the archive stays live until the store exists.
- **Verifier:** Confirmed the one-time import of the compiled text (devtools.rs:274, 286-292), the three 08-30 edits plus 53fc4a2, and that no `storylight-dev.sqlite` exists in main's `.git`. The archive header says "compiles this file in", but nothing warns that the exe must be built after the last edit.

**DVT-4 · build.rs build identity (branch/hash/epoch) goes stale: tauri-build's rerun-if-changed disables cargo's default rescan** — correctness · CONFIRMED · found by U34
- **Where:** `app/src-tauri/build.rs:28` (also `build.rs:18-27`, `app/src-tauri/src/main.rs:1338-1340`)
- **What:** `tauri_build::build()` prints `rerun-if-changed` for `tauri.conf.json` and `capabilities`. Once any rerun line is printed, cargo stops rescanning the package, so build.rs reruns only when those paths, `TAURI_CONFIG`, or the build-script unit's fingerprint change. Ordinary Rust and UI edits recompile the crate but keep the old `SL_BUILD_*` stamp. The comment at build.rs:28-31 says the opposite.
- **Scenario:** Between dependency or Cargo.toml changes, the System-Health stamp shows an older hash and epoch than the exe JW is running. That defeats the CONTRIBUTING §3 check for running the wrong exe.
- **Fix (recommendation):** Add explicit `cargo:rerun-if-changed` lines for `.git/HEAD` and the ref it points to (or `.git/logs/HEAD`), `src/` and `../../ui`. Alternatively, derive the stamp at runtime from the exe's mtime. Rewrite the comment to describe the real behaviour.
- **Verifier:** Mechanism confirmed in tauri-build 2.6.3 and in the `target/debug/build/*/output` files. Correction: a newer output (08-30 16:15, `6d6822c01`) matches the exe, so the stamp is stale between dependency changes, not permanently.

**DVT-5 · migration_rehearsal cannot see a dropped table and false-fails v14's deliberate pile deletions** — correctness · CONFIRMED · found by U36
- **Where:** `crates/catalog/examples/migration_rehearsal.rs:112` (also `:6-8`, `:77-84`, `:133-138`, `crates/catalog/src/schema.rs:775-793`)
- **What:** The loss check loops over the after-migration tables only, so a table the migration drops is never printed or flagged. v14 drops `pile_members`, and the new `entries` table shows only as "(new)", so pile memberships are never compared. v14 also deletes piles that lost every member on purpose, which the tool reports as "ROWS LOST / FAILED". It never prints `v14_dropped_memberships`, which would explain the drop. The doc still describes only v3/v4.
- **Scenario:** A v14 bug that lost every pile membership would print RESULT: ok. A correct v14 run on a catalog with one duplicate-only pile prints "piles 637 -> 636 <-- ROWS LOST / FAILED".
- **Fix (recommendation):** Loop over the union of before and after table names. Add per-version invariants (for v14: count(pile_members) == pile entries + v14_dropped_memberships) and print the meta keys each migration writes. Say in the doc that the app must be closed, or copy the catalog with the SQLite backup API.
- **Verifier:** Confirmed at :112 and schema.rs:781-793. The false-fail only affects pre-v14 catalogs, but the dropped-table blind spot will hide losses in future migrations. The torn-WAL sub-claim was not traced.

**DVT-6 · render_smoke (and thread_probe) print OK/timings even when the GPU reported a shader or validation error** — test-gap · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/render_smoke.rs:110` (also `:58`, `:97-103`, `thread_probe.rs:150`, `:198`, `crates/pipeline/src/lib.rs:1407-1424`, `:1518`)
- **What:** Since 83d23dd, `Viewport::new` sends uncaptured GPU errors, including WGSL compile errors, into the `lost` slot instead of panicking. render_smoke never calls `vp.lost()` and prints the histogram sums without asserting them, so it prints "OK" in exactly the case its header says it exists to catch. thread_probe has the same gap and reports fast timings on a dead device.
- **Scenario:** A builder breaks an expression in `pipeline_common.wgsl` and runs render_smoke. The error is recorded in `lost`, the histogram sums come out as 0 (expected 22,000,000+), and the run prints OK. The broken shader then reaches the app.
- **Fix (recommendation):** After each load, render and histogram call, `if let Some(why) = vp.lost() { bail!(why) }`. Assert that each histogram channel sums to width×height. Add the same check to thread_probe.
- **Verifier:** Traced in code: the errors go to `lost`, and nothing in crates/pipeline calls `.lost()`. The zero-histogram outcome was not observed at runtime.

**DVT-7 · build.ps1 -p <package> is swallowed by PowerShell's -PipelineVariable, so the documented usage builds the whole workspace** — correctness · CONFIRMED · found by S12
- **Where:** `scripts/build.ps1:21` (also `:19`, `:49`)
- **What:** The `[Parameter(ValueFromRemainingArguments)]` attribute turns the script into an advanced script, so `-p` prefix-matches the common parameter `-PipelineVariable`. `$CargoArgs` comes out empty and cargo builds every default member at full parallelism. `-v` binds to `-Verbose`, and `-o` and `-e` are ambiguous.
- **Scenario:** `.\scripts\build.ps1 -p storylight`, as shown at line 19, compiles the whole workspace (vision/ONNX included) instead of one package. That costs minutes and uses every core.
- **Fix (recommendation):** Drop the attribute and forward `$args` (`cargo build @args`), or take one plain `[string[]]` positional parameter. Run the usage example by hand once to confirm it.
- **Verifier:** Tested the same param block in PS 5.1: `-p storylight` gives CargoArgs=[]; `-j 2 --release` passes through; `-o x` fails with an ambiguity error.

**DVT-8 · JW's daily exe compiles all workspace crates at opt-level 1, while perf decisions are measured on --release** — perf · PLAUSIBLE · found by U34
- **Where:** `Cargo.toml:10` (also `Cargo.toml:12-13`, `CONTRIBUTING.md:214`)
- **What:** JW runs `target/debug/storylight.exe`, and `[profile.dev]` builds the workspace's own crates at opt-level 1 (third-party crates at 3). The in-house per-pixel loops in library, pipeline and vision therefore likely run without LLVM's loop and SLP vectorizers, which need opt-level 2 or higher. The size of the slowdown is a hypothesis; it was not measured.
- **Scenario:** Estimated: tight pixel loops often run 1.5-4x slower at -O1 than at -O3, so the in-house analysis part of a cold collection open could be slower by that factor for JW. Third-party decode is unaffected.
- **Fix (recommendation):** Add `[profile.dev.package.<crate>] opt-level = 3` for library, pipeline, vision and ingest, or measure one workload in the dev profile to size the gap.
- **Verifier:** The profile is as described and is not a recorded decision. Corrections: DECISIONS:302-305 is already labelled "release build", and :490 is a threshold study, not a timing. Neither is mislabelled.

### LOW

**DVT-9 · Five test files use fixed %TEMP% directory names, so parallel cargo test runs from different worktrees clobber each other; helpers are duplicated in all seven** — test-gap · CONFIRMED · found by X08, U35, S10 (×3)
- **Where:** `crates/catalog/tests/piles.rs:8` (also `capture_dates.rs:12`, `collection_summary.rs:7`, `prune_collections.rs:11`, `schema_ladder.rs:11`, `app/src-tauri/src/mutations/history.rs:287`, `:703`; `version_of` and the v1 schema duplicated in `schema_ladder.rs` and `timestamps.rs`)
- **What:** These tests use `storylight-<x>-test-<name>` with no process id, ignore `remove_dir_all` errors, and never clean up. Only migration.rs and timestamps.rs add the pid. Worktrees share %TEMP%.
- **Scenario:** Two worktrees run the catalog or history tests at the same time. One run opens or deletes the other's catalog, which gives spurious assertion failures or "database is locked" errors that get misread as regressions.
- **Fix (recommendation):** Add a `tests/common/mod.rs` with one temp-dir helper (pid plus counter, or `tempfile` with cleanup on drop), plus `version_of` and the v1 schema. Use it in all seven files.
- **Verifier:** Confirmed the fixed names in the listed files and the pid in migration.rs and timestamps.rs.

**DVT-11 · checks.js zoom section: stale localStorage excuse, and a renderDevelopNav stub that leaks into later sections** — test-gap · CONFIRMED · found by U34, S12 (×2)
- **Where:** `tools/ui-smoke/checks.js:259` (also `:251-268`, `tools/ui-smoke/stub.js:10-30`)
- **What:** The comment says the Info card's localStorage use "throws in this harness", but stub.js now installs an in-memory localStorage. The fake `developContext` and the no-op `renderDevelopNav` are restored only in `stepped.finally(...)`, which runs after every synchronous section (through about line 644).
- **Scenario:** A regression in `renderDevelopNav` or `renderInfoCard` reached during the "profile", "overlays over Develop" or "hidden really hides" sections goes unnoticed, because the real function is swapped out for the whole synchronous run.
- **Fix (recommendation):** Delete the swap. If it is still needed, restore both values synchronously, or move the check into the async block and await it.
- **Verifier:** Confirmed the in-memory localStorage in stub.js and the microtask ordering (the first await is at 655/662).

**DVT-12 · ui-smoke README, build.js and checks.js narrate history in comments, against the comment rule** — comment-rule · CONFIRMED · found by U34, S12 (×2)
- **Where:** `tools/ui-smoke/checks.js:3` (also `checks.js:246-248`, `:334-340`, `:707-712`, `:766-767`, `:783-784`, `:815-816`, `:836`, `:999`, `:1305-1306`; `README.md:3-8`, `:50-54`; `build.js:4-10`; `scripts/build.ps1:13`; `crates/mcp-proxy/tools.json` dev_add_todo)
- **What:** Many comments tell the story of past bugs ("used to say…", "Seen 2026-08-23…", "shipped that way") instead of stating the current requirement. The file header still says the suite covers "the Develop panel work of 2026-08-23", but it now also covers import, library, bus, Analysis, health and Settings.
- **Scenario:** This breaks the rule that comments describe current behaviour only. The stale header also misleads anyone deciding where a new check belongs.
- **Fix (recommendation):** Restate each comment as the requirement its check guards, move the narrative into commit messages, and update the header's scope.
- **Verifier:** Each quoted comment exists at the cited lines, as does tools.json:517 "what TODO.md used to hold".

**DVT-13 · Tauri-generated gen/schemas are committed but rewritten by every build-script run** — style · CONFIRMED · found by U34
- **Where:** `.gitignore:1` (also `app/src-tauri/gen/schemas/*.json`, `app/src-tauri/capabilities/default.json:2`)
- **What:** Four generated files (313 KB) are tracked, but tauri-build regenerates them on every build-script run. The standard Tauri template ignores `/gen/schemas`. The output is identical today, so the hazard is latent.
- **Scenario:** After a tauri or plugin version bump, each worktree's first build modifies all four files. The checkout goes dirty (build.rs adds '+' to the stamp), and the large JSON diffs conflict when worktrees merge.
- **Fix (recommendation):** Untrack `app/src-tauri/gen/schemas` and add it to .gitignore.
- **Verifier:** The files are tracked and were last touched in cf7ffce (2026-08-08). No .gitignore covers them.

**DVT-14 · Cargo.toml dependency comments describe a graph that no longer exists** — docs-drift · CONFIRMED · found by U34
- **Where:** `app/src-tauri/Cargo.toml:13` (also `:33-35`, `crates/metrics/Cargo.toml:7-9`, `crates/bus/Cargo.toml:7-8`, `crates/pipeline/Cargo.toml:19-21`, `crates/library/Cargo.toml:30-32`)
- **What:** Several manifest comments are wrong. `--mcp` is retired, but the app manifest still describes MCP subprocesses. Tokio is described as used only for sync primitives, but the app also uses oneshot and `time::timeout`. slcli does not depend on metrics. The MCP host is the app, not "later". Priority lowering is also used for decode-ahead. Library drops some pools to `THREAD_PRIORITY_LOWEST`, not below-normal.
- **Scenario:** A builder keeps metrics leaf-only for slcli's sake, or keeps a nonexistent `--mcp` path outside the Tauri builder.
- **Fix (recommendation):** Rewrite each comment to state the current dependents and uses, or delete it.
- **Verifier:** Each point checked against main.rs:1437-1442, :651, :754, render.rs:197, crates/cli/Cargo.toml and library lib.rs:387.

**DVT-15 · devtools.rs (1852 lines of todo/claim/lease store with its own SQLite) and vision's trial-only modules ship inside the app crates** — refactor · CONFIRMED · found by R01
- **Where:** `app/src-tauri/src/devtools.rs:1` (also `devtools.rs:187-274`, `app/src-tauri/src/main.rs:1268-1290`, `crates/vision/src/lib.rs:12-19`, `:30-38`)
- **What:** devtools is a self-contained system (own SQLite file, schema, importer, claims and leases) that links to the shell only through two settings commands and the MCP dispatch. Its 25 tests can only run by building the whole Tauri app. Vision compiles about 1050 lines of masking-trial and YOLO code into the app, although only examples use it.
- **Scenario:** Running devtools' tests means a full shell build. Every app build also compiles the trial-only vision code.
- **Fix (recommendation):** Move devtools into a `storylight-devtools` crate that exposes `call(name, args)`. Gate vision's trial modules behind a `trial` feature, enabled through the examples' `required-features`.
- **Verifier:** Confirmed the line counts and the shell links. This is a maintainability and compile-time issue only.

**DVT-17 · Every `dev_` call starts `git rev-parse` and reopens and re-initialises the store; `dev_list_todo` makes two queries per todo** — perf · CONFIRMED · found by U15
- **Where:** `app/src-tauri/src/devtools.rs:1359` (also `:139`, `:279-294`, `:450-472`, `:537-538`)
- **What:** `call()` resolves paths, which starts a git process, and then reopens the store, re-running the pragma, schema, lease-upgrade and import checks every time. `list_todo` runs two freshly prepared queries per row.
- **Scenario:** Estimated, not measured: about 30-60 ms per call to start git, plus about 5-15 ms per `dev_list_todo` for roughly 190 todos. The cost is small, but tools.json calls `dev_list_todo` "Fast (a local SQLite read)".
- **Fix (recommendation):** Cache the resolved paths for each settings value, and compute todo status in one joined query. Low priority.
- **Verifier:** Confirmed the per-call resolve and open (1350-1360, 279-294) and the per-row `todo_status`.

**DVT-18 · `settings()` turns any meta read or parse failure into defaults, which defeats the UI's guard against overwriting** — error-handling · CONFIRMED · found by U15
- **Where:** `app/src-tauri/src/devtools.rs:63` (also `:1354-1357`, `:1392-1397`, `ui/main.js:1128-1139`, `:1205-1207`)
- **What:** A failed `meta_get` or unparsable JSON comes back as "dev mode off, empty paths". `dev_settings_get` therefore never fails, so the UI's "null means unreadable, don't overwrite" guard can never fire. `call()` also blames a "dev mode is off" setting that was never actually read.
- **Scenario:** The meta read fails once while Settings loads. JW saves an unrelated setting, the default developer form is saved with it, and the stored repo, worktree root and max_builds are wiped. Every session's `dev_` calls are then refused.
- **Fix (recommendation):** Make `settings()` return a `Result` that tells "no row" apart from "read failed". Propagate the error through `view()` and `dev_settings_get`.
- **Verifier:** The code path and the dead guard are real. The trigger is rare (a mutexed writer, and `#[serde(default)]` tolerates most JSON).

**DVT-19 · `update_todo` runs up to three UPDATEs outside a transaction, so a failure leaves a partial edit** — data-safety · CONFIRMED · found by U15
- **Where:** `app/src-tauri/src/devtools.rs:662` (also `:667-685`)
- **What:** The text, section and drop changes are separate autocommit statements. If a later one fails (for example SQLITE_BUSY after the 5 s timeout), the earlier ones stay applied, but the caller is told the call failed. The status line's `drop == Some(true) ||` is redundant.
- **Scenario:** `dev_update_todo {id, text, drop:true}` while another session holds the lock: the text changes, the drop fails, and the agent retries believing nothing changed.
- **Fix (recommendation):** Wrap the changes in `immediate(conn)` and commit once. Pass `is_dropped(...)` alone to the status line.
- **Verifier:** Confirmed: no transaction at 662-684, and the 5 s busy timeout at :281.

**DVT-20 · A huge `minutes` value in `dev_list_status` overflows and panics the MCP connection thread in debug builds** — correctness · CONFIRMED · found by U15
- **Where:** `app/src-tauri/src/devtools.rs:904` (also `:901`, `app/src-tauri/src/mcp.rs:1610-1630`)
- **What:** `minutes` is any i64 the caller sends (only `.max(1)` is applied), and `now() - minutes * 60` is unchecked. JW's debug build has overflow checks on, and `serve_conn` has no `catch_unwind`.
- **Scenario:** `dev_list_status {minutes: i64::MAX}` panics the mcp-conn thread, and that session's pipe drops mid-call.
- **Fix (recommendation):** Clamp `minutes` (for example to one year) or use saturating arithmetic.
- **Verifier:** Confirmed. No lock is held at that point, so no mutex is poisoned.

**DVT-22 · The sync-command scanner silently skips a command whose next line is a multi-line attribute or a blank line** — test-gap · CONFIRMED · found by U12
- **Where:** `app/src-tauri/src/sync_commands.rs:67` (also `:75-78`)
- **What:** After a `#[tauri::command]`, the scanner takes the first line that does not start with `#` or `//`. An attribute continuation line or a blank line contains no `fn `, so the command is dropped without any failure. This leaves a hole in the CONTRIBUTING 6b guard.
- **Scenario:** `#[tauri::command]` followed by a multi-line `#[allow(...)]` and then a sync `fn`: the guard test still passes.
- **Fix (recommendation):** Scan forward to the first line containing `fn `, and fail (not skip) if none is found within a few lines.
- **Verifier:** Latent. No current command hits this case.

**DVT-23 · Shared dependency versions kept in sync by comments instead of [workspace.dependencies]** — refactor · CONFIRMED · found by U34
- **Where:** `Cargo.toml:6` (also `app/src-tauri/Cargo.toml:27-29`, `crates/catalog/Cargo.toml:10`, `crates/cli/Cargo.toml:23`, `crates/library/Cargo.toml:31-32`, `crates/pipeline/Cargo.toml:20-21`, `crates/metrics/Cargo.toml:21`; duplicated priority helper in `crates/library/src/lib.rs:399`, `crates/pipeline/src/lib.rs:20`)
- **What:** Only anyhow is a workspace dependency. rusqlite, windows, image, rawler, serde, chrono and others are repeated across manifests, and "same version as…" comments keep them matched by hand. The thread-priority helper is copy-pasted between library and pipeline.
- **Scenario:** Bumping rusqlite in one crate breaks resolution (two `links="sqlite3"` crates cannot coexist). Bumping windows or image in one crate quietly compiles a second copy.
- **Fix (recommendation):** Move the shared crates to `[workspace.dependencies]` and use `{ workspace = true }` in the members.
- **Verifier:** Confirmed: only anyhow is listed, and the repeated specs and sync comments are present.

**DVT-24 · decode_errors / add_collection open the user's real catalog read-write through open_default (migrate, seed, rename-aside)** — data-safety · CONFIRMED · found by U36
- **Where:** `crates/catalog/examples/decode_errors.rs:3` (also `:6`, `add_collection.rs:21`, `crates/catalog/src/lib.rs:1035`, `:1058`, `schema.rs:32`)
- **What:** decode_errors calls itself a dump but opens the real catalog through `open_default`, which runs quick_check (renaming the catalog aside on failure), the migration ladder and seeding. It also discards the recovery note. It prints only 10 rows although the doc says "every".
- **Scenario:** Run from a worktree whose `CURRENT_VERSION` is newer, it migrates JW's catalog, and main's app then refuses to open it until updated (the `.pre-vN` copy prevents loss). Under a virtualised shell it opens an empty catalog and prints "0 failures".
- **Fix (recommendation):** Open read-only probes with `SQLITE_OPEN_READ_ONLY` and no migrate. Print the recovery note. Print every row, or document the cap.
- **Verifier:** Severity was lowered: migration backs up first and acts only on a version change. add_collection already prints its recovery note, so that part applies to decode_errors only.

**DVT-26 · dng_sweep full-decodes exactly the files thumbnail_jpeg refused, bypassing the looks_like_raw abort guard** — data-safety · CONFIRMED · found by U36
- **Where:** `crates/ingest/examples/dng_sweep.rs:23` (also `crates/library/examples/orient_check.rs:6`, `:11`, `crates/ingest/src/capture.rs:110`, `crates/ingest/src/lib.rs:399-405`)
- **What:** When `thumbnail_jpeg` refuses a file, including through `looks_like_raw`, the sweep passes that same file straight to `rawler::decode_file`, guarded only by `catch_unwind`. That cannot stop the multi-GB allocation abort the ingest code documents. No panic filter is installed. orient_check and `capture_offset` have the same unguarded entry.
- **Scenario:** A zeroed-header .dng (the #127 poison-file shape) in the sweep makes rawler attempt about 48 GiB. The tool aborts, or a RAM-tight machine hangs.
- **Fix (recommendation):** Skip files that fail `looks_like_raw`, install the panic filter, and give `capture_offset` the guard that `raw_metadata` has.
- **Verifier:** Confirmed. Severity was lowered because these are manual dev diagnostics that need a corrupt file.

**DVT-27 · thumb_sweep tries every file in the folder, so every .xmp sidecar is reported FAILED** — correctness · CONFIRMED · found by U36
- **Where:** `crates/ingest/examples/thumb_sweep.rs:12` (also `:1-2`)
- **What:** The loop filters only on `is_file()`, so sidecars fail with "no thumbnail available for .xmp". The panic filter is never installed, so the caught rawler panics print full traces.
- **Scenario:** On a 500-raw Lightroom folder, the run prints 500 xmp FAILED lines, burying the one real failure.
- **Fix (recommendation):** Filter with `is_media_path` and call `install_panic_filter()` first.
- **Verifier:** Confirmed (lib.rs:431, and PanicQuiet works only once the hook is installed).

**DVT-28 · first_pass_bench leaks its temp caches without --csv, and '--steps add' alone uses the app's real caches** — resource · CONFIRMED · found by U36
- **Where:** `crates/library/examples/first_pass_bench.rs:77` (also `:9-10`, `:45-57`, `:128`)
- **What:** Without `--csv`, the bench returns before `remove_dir_all`. A run whose first step is `add` never redirects LOCALAPPDATA, which contradicts the doc's "never the app's" caches.
- **Scenario:** Estimated: about 160 MB+ left in %TEMP% per run on an 1800-frame folder. `--steps add` writes into the real analysis cache and times a warm cache.
- **Fix (recommendation):** Clean up through a drop guard, and call `fresh()` before the first step whatever it is.
- **Verifier:** Confirmed at :77 and :57. The size is an estimate.

**DVT-30 · find_blown advertises --top and ranked output, but neither exists; --trace is undocumented** — docs-drift · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/find_blown.rs:158` (also `:9-13`, `:118-120`, `:126`, `:133`)
- **What:** `--top` is parsed and then discarded, and rows stream out in completion order. `--trace` is not documented. The process-wide silent panic hook (justified by a DNG case that `RAW_EXTS` excludes) also hides the main thread's own panics.
- **Scenario:** `find_blown <overflow root> --top 10` prints every candidate, unsorted.
- **Fix (recommendation):** Implement `--top` or remove it. Document `--trace`. Scope the silent hook to the analysis `catch_unwind`.
- **Verifier:** Confirmed. The live-tests README describes the unsorted rows correctly except for "ranks" at line 18.

**DVT-31 · render_smoke says it exercises 'every slider' but sets 7 of about 30 params and never reaches NR** — test-gap · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/render_smoke.rs:67` (also `:1-6`, `:70-95`, `crates/pipeline/src/lib.rs:49-106`)
- **What:** Only exposure, contrast, texture, clarity, dehaze, dehaze_adaptive and vibrance are set. Tone, curves, white balance, grain, sharpening, noise reduction (a separate GPU path), crop and straighten are never touched.
- **Scenario:** A NaN introduced in the sharpen, NR or crop mapping passes render_smoke.
- **Fix (recommendation):** Correct the comment, or set every field to a non-default and an edge value, together with the `lost()` check from DVT-6.
- **Verifier:** Confirmed against the PipelineParams fields. There is no NaN check.

**DVT-32 · thread_probe reports a crashed render thread as a hang, or spins forever** — error-handling · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/thread_probe.rs:299` (also `:197-251`, `:263-279`, `:305-322`, `CONTRIBUTING.md:414`)
- **What:** Any worker error drops the reply channel. `run_blocking` then counts Disconnected as HUNG, and `run_pumping` and the setup loop spin forever at 100% of a core. The worker's real error appears only at join. A late reply is credited to the next command.
- **Scenario:** A re-run (which CONTRIBUTING 6b asks for) where `Viewport::new` fails prints "HUNG" lines that look like proof of a cross-thread GPU deadlock. If the failure happens in section 2, the probe never exits.
- **Fix (recommendation):** Handle `Disconnected` explicitly, join the worker and print its error, and tag replies with the command index.
- **Verifier:** Confirmed by tracing all three loops.

**DVT-35 · build.ps1 builds in the caller's cwd but stops and sweeps the script's own checkout, and never handles slcli.exe** — correctness · CONFIRMED · found by S12
- **Where:** `scripts/build.ps1:49` (also `:25-26`, `:33-46`, `:55-56`, `crates/cli/Cargo.toml:8`)
- **What:** The target dir and the sweep use the script's own checkout, but `cargo build` runs in the caller's cwd. A running slcli locks its exe, so a full build fails at the final link.
- **Scenario:** A session in a worktree runs main's `build.ps1` by path: JW's app is asked to close, and the worktree is what gets built.
- **Fix (recommendation):** Push-Location to the repo root before building, or refuse when the cwd is outside the script's checkout. Report a running slcli the way the app is reported.
- **Verifier:** Confirmed. There is no data loss: the close is polite, and the script exits with an error if the close fails.

**DVT-36 · ui-smoke's contract scrape checks only names: argument keys are unchecked, and some call shapes are invisible** — test-gap · CONFIRMED · found by S12, P-C3 (×2)
- **Where:** `tools/ui-smoke/build.js:55` (also `build.js:54`, `:89-95`, `checks.js:410-435`, `stub.js:115-134`)
- **What:** The check proves only that each `invoke("name"` and each bus topic exists. A renamed Rust parameter or a snake_case JS key fails at runtime; for an `Option` parameter it silently becomes None. The scrape also misses single-quoted and template-literal names, and topics containing `_`, digits or `-`. No live mismatch was found today.
- **Scenario:** `scan_id` is renamed on the Rust side. The JS still sends `scanId`, Rust gets None, and the listeners drop every progress event. The scenario is illustrative and was not traced end to end. ui-smoke stays green.
- **Fix (recommendation):** Scrape each command's parameter names, check the camelCased keys at each call site, and require every non-Option parameter. Widen the topic regex, and fail on an `invoke(` or `Bus.request(` call whose name the scrape cannot read.
- **Verifier:** Confirmed: names only at :54-56 and :82-88, and the stub accepts any args.
- Also covers DVT-39.

**DVT-37 · ui-smoke canned backend replies are hand-written shapes with no check against the Rust structs or argument names** — test-gap · CONFIRMED · found by X08
- **Where:** `tools/ui-smoke/stub.js:39` (also `stub.js:131`, `build.js:51`, `app/src-tauri/src/main.rs:422`)
- **What:** The canned `open_image` reply hard-codes field names and already lacks `profiles_pending` and `camera_model`. `bus_request` always replies `<topic>/done` with a null payload, so the UI's handling of real reply payloads (such as undo's conflict status) runs only when a check forces a failure.
- **Scenario:** Rust renames `OpenResult.display_aspect`. Develop's crop mapping reads undefined in the app, while ui-smoke stays green.
- **Fix (recommendation):** Have a Rust test serialise sample return values to a shapes file, and assert that the canned keys match it.
- **Verifier:** Confirmed the missing fields and the fixed null reply. This overlaps DVT-36 on argument keys; the reply-shape part is distinct.

**DVT-38 · ui-smoke stub has drifted: a dead `settings_get` key, and `dev_settings_save` passes through its error path** — test-gap · CONFIRMED · found by S12
- **Where:** `tools/ui-smoke/stub.js:82` (also `stub.js:44-56`, `checks.js:696`, `:731`, `:747-748`, `ui/main.js:1048`, `:1205-1210`)
- **What:** The stub cans a reply for `settings_get`, but the app has no such command; the UI calls `ingest_settings`, which gets null, so three checks patch the `settings` global by hand. `dev_settings_save` is not canned, so `paintDevSettings(null)` throws and the UI logs "not saved", while the check passes because it only inspects the arguments sent.
- **Scenario:** A regression in repainting after a save stays green, because the harness always takes the throw-and-log path.
- **Fix (recommendation):** Rename the key to `ingest_settings` and drop the patches. Can a `dev_settings_save` reply in the real shape and assert the repaint. Fail when a canned key is not a registered command.
- **Verifier:** Confirmed at main.js:1048, :1144 and :1209, and checks.js:747-748.

**DVT-41 · Test sets LOCALAPPDATA process-wide and never restores it, while other tests in the binary run in parallel** — test-gap · PLAUSIBLE · found by U14
- **Where:** `app/src-tauri/src/mcp.rs:1706` (also `:1738`, `crates/library/src/analysis.rs:135`)
- **What:** `get_frame_analysis_reports_the_blown_patch_and_the_flag` points LOCALAPPDATA at a temp dir, deletes it at the end, and never restores the variable. Cache code in several crates reads the variable on every call, so concurrent tests likely write to the real cache or to a folder that disappears.
- **Scenario:** If another test in the storylight binary measures a frame at the same time, its records likely land in the real user cache or in temp litter. No specific flaky test was found.
- **Fix (recommendation):** Add a test-only cache-dir override, or serialise these tests behind a lock and restore the variable.
- **Verifier:** Confirmed the set without restore and the per-call readers. The `create_dir_all` calls mean litter rather than hard failures.

**DVT-42 · analysis_bench's 'shared decode' time includes a second decode plus person/face detection when models are present** — correctness · PLAUSIBLE · found by U36
- **Where:** `crates/library/examples/analysis_bench.rs:43` (also `:42`, `:62`, `crates/library/src/lib.rs:1207`, `crates/library/src/analysis.rs:265-273`)
- **What:** The timed block runs `frame_issues` (subjects off) and then `image_stats_under` (subjects on). If the detection models are found, that likely forces a second decode plus RT-DETR and YuNet inside the "shared decode" time, while the "old" side runs no detection. This depends on whether `<repo>/models` is fetched on the machine.
- **Scenario:** Estimated: if models are present, the shared time includes about 2×200 ms of decode plus about 350 ms of detection, which can make it look slower than the three decodes it is meant to beat. The `read_dir().unwrap()` at :62 panics if no record was stored.
- **Fix (recommendation):** Point `STORYLIGHT_MODELS` at an empty folder for the timed section, or time `frame_issues` alone and report detection separately.
- **Verifier:** The code path is confirmed. Whether models are present on this machine was not.

**DVT-43 · find_blown decodes raws on every core at once over a whole drive (estimated several GB peak)** — perf · PLAUSIBLE · found by U37
- **Where:** `crates/pipeline/examples/find_blown.rs:176` (also `crates/pipeline/live-tests/README.md:22-29`, `crates/ingest/src/lib.rs:403-406`)
- **What:** `par_iter` runs one full rawler decode per logical CPU, and the README points the tool at a whole tree.
- **Scenario:** Estimated, not measured: 16 threads × (90 MB plane + 100-200 MB of decoder buffers) is about 3-5 GB resident. On this RAM-tight machine that would likely cause paging alongside other sessions' builds.
- **Fix (recommendation):** Default to a small pool (for example 4 threads) with a `--jobs` flag, and mention `RAYON_NUM_THREADS` in the README.
- **Verifier:** The mechanism is real; the peak was not measured. Dev-only, with no catalog risk.

**DVT-45 · Hypothesis: CloseMainWindow may close the debug exe's console window and skip the exit handler build.ps1 exists to protect** — data-safety · PLAUSIBLE · found by S12
- **Where:** `scripts/build.ps1:36` (also `app/src-tauri/src/main.rs:5`, `:1742-1757`)
- **What:** Debug builds use the console subsystem. If the exe was started from Explorer with legacy conhost, .NET's `MainWindowHandle` might pick the console window. WM_CLOSE to a console likely ends the process without running `RunEvent::Exit` (sidecar drain, backup rotation), and the script would still report success.
- **Scenario:** If that holds: JW double-clicked the debug exe, a build runs, the app dies without draining pending XMP sidecars, and the build proceeds.
- **Fix (recommendation):** Check once with `(Get-Process storylight).MainWindowTitle`. If confirmed, find the "Storylight" window through EnumWindows, or ask the app to quit over its pipe.
- **Verifier:** Untested. On Win11 with Windows Terminal as the default console, the console window is hidden and is skipped, so this likely applies only with legacy conhost.

### NIT

**DVT-46 · `create_schema_claim` reports any INSERT error as "just claimed by someone else"** — error-handling · CONFIRMED · found by U15
- **Where:** `app/src-tauri/src/devtools.rs:1253`
- **What:** A busy timeout or an I/O error gets the same race message as a unique-index conflict.
- **Scenario:** The store is locked for more than 5 s. The agent is told v15 was just claimed, then sees it free in `dev_list_schema_claim`.
- **Fix (recommendation):** Show the race message only for `ConstraintViolation`, and pass other errors through.
- **Verifier:** Confirmed at 1249-1253.

**DVT-47 · `hhmm()` returns a full date and time** — naming-drift · CONFIRMED · found by U15
- **Where:** `app/src-tauri/src/devtools.rs:176`
- **What:** It formats `%Y-%m-%d %H:%M`, and every dev reply timestamp goes through it.
- **Scenario:** A reader expects "14:05" and gets "2026-08-30 13:21".
- **Fix (recommendation):** Rename it to `local_minute` or `stamp`.
- **Verifier:** Confirmed at 176-183.

**DVT-48 · `DevSettings.repo` says "the checkout this exe was built in", but the code uses where the exe is now** — naming-drift · CONFIRMED · found by U15
- **Where:** `app/src-tauri/src/devtools.rs:47` (also `:120-125`, `docs/DECISIONS-TO-REVIEW.md:748-750`)
- **What:** `exe_checkout()` walks up from `current_exe()`, which gives the checkout the exe sits in. For a copied exe, or one built with a shared `CARGO_TARGET_DIR`, that is not the checkout it was built in.
- **Scenario:** A copied exe reports "not inside a git checkout", although the field's doc promised the build checkout.
- **Fix (recommendation):** Change the docs to "the checkout the exe runs from", or fall back to `env!("CARGO_MANIFEST_DIR")`.
- **Verifier:** Confirmed. The same wording appears in DECISIONS and in the UI placeholder.

**DVT-49 · The markdown export header gives the total count but writes only the page** — correctness · CONFIRMED · found by U15
- **Where:** `app/src-tauri/src/devtools.rs:558` (also `:525`, `:554`)
- **What:** With `format:'markdown'`, limit and offset still apply, but the header shows the total and there is no "N more" line.
- **Scenario:** `limit:50` writes 50 items under a header claiming about 190.
- **Fix (recommendation):** Ignore paging for markdown, or print the range and the "more" hint.
- **Verifier:** Confirmed. This only happens when the caller passes limit or offset.

**DVT-50 · Arguments are normalised inconsistently: filters are untrimmed, and `refs/heads/` is stripped only for main** — style · CONFIRMED · found by U15
- **Where:** `app/src-tauri/src/devtools.rs:853` (also `:713`, `:729`, `:749`, `:903`)
- **What:** Agent names are stored trimmed, but the agent filters are not trimmed. `create_claim` strips `refs/heads/` only from main.
- **Scenario:** `dev_list_claim {agent:'x '}` finds nothing. `branch:'refs/heads/wt/gamma'` is refused.
- **Fix (recommendation):** Trim the filters, and strip `refs/heads/` once at the top of `create_claim`.
- **Verifier:** Confirmed at the cited lines.

**DVT-51 · Cargo.toml default-members repeats the members list verbatim** — style · CONFIRMED · found by U34
- **Where:** `Cargo.toml:4` (also `:3`)
- **What:** The list is identical to `members`, so it does nothing except create a second list to keep in step.
- **Scenario:** A new crate added only to `members` is silently left out of root builds and tests.
- **Fix (recommendation):** Delete `default-members`.
- **Verifier:** Confirmed: the same 11 entries.

**DVT-52 · export-seg-models.py: the `dynamic` parameter is dead, so the orientation cross-check the docstring describes never runs** — style · CONFIRMED · found by U31
- **Where:** `crates/vision/export-seg-models.py:36` (also `:20`, `:45`, `:51`, `:124`, `:131`, `docs/design/masking-trial.md:116`)
- **What:** Both call sites pass `dynamic=False`, so the check described in the docstring is unreachable. The docstring also records past experiment numbers, against the comment rule.
- **Scenario:** A reader trusts that the script guards against the orientation bug in the shipped flow; it does not.
- **Fix (recommendation):** Remove the parameter and branch and state the current rule, or say the check covers only the dynamic path.
- **Verifier:** Confirmed. Style and maintainability only.

**DVT-53 · fetch-models.ps1 header says it checks hashes 'against MODELS.md', but they are a hard-coded second copy, and the documented command fails under the default execution policy** — docs-drift · CONFIRMED · found by U31
- **Where:** `crates/vision/fetch-models.ps1:1` (also `:3`, `crates/vision/MODELS.md:3`, `docs/DECISIONS-TO-REVIEW.md:556`)
- **What:** The hashes are inline copies (all 9 match today). The usage line `powershell -File …` is likely refused on a machine still at the default Restricted policy. That a new builder's machine is set this way is a hypothesis.
- **Scenario:** A hash updated only in MODELS.md is never checked by the script. A new builder might get "running scripts is disabled".
- **Fix (recommendation):** Say "kept equal to MODELS.md", and use `-ExecutionPolicy Bypass` in the usage line.
- **Verifier:** The hard-coded copy is confirmed. The execution-policy effect on new machines is untested.

**DVT-54 · checks.js: the 'hidden really hides' header comment sits above a different section** — style · CONFIRMED · found by U34
- **Where:** `tools/ui-smoke/checks.js:333` (also `:338-341`, `:373`)
- **What:** The rationale for the hidden check sits above "scan phase label". The real section at :373 has no header.
- **Scenario:** A reader sees an unrelated rationale above one section and none above the other.
- **Fix (recommendation):** Move lines 333-337 to just above line 373.
- **Verifier:** Confirmed.

**DVT-55 · The bus-log dev panel is drawn under the Develop photo; it doesn't suspend the viewport** — ux · CONFIRMED · found by S15
- **Where:** `ui/bus.js:251` (also `STYLE.md:66`)
- **What:** The fixed 440 px panel overlaps the native viewport by about 140 px in Develop, and it never calls `suspendViewportForOverlay` as STYLE.md requires.
- **Scenario:** In Develop, the topic names in the bus log are hidden behind the photo.
- **Fix (recommendation):** Call `suspendViewportForOverlay(true/false, 'bus-log')` when the panel opens and closes.
- **Verifier:** Confirmed. Only the dev-only debug panel is affected.

### Already tracked, still true

- **DVT-2 · build.ps1 stops every Claude session's MCP relay for good, and the dev_ lease system goes with it** — DECISIONS-TO-REVIEW 2026-08-29 devmode ("build.ps1 stops only the exes built in its own checkout"; relay handling is devfollowup's call) · CONFIRMED (MED). The decision's stated reason ("nothing to corrupt") misses that sessions do not get the relay back. It also contradicts CONTRIBUTING §3, and the relay is stopped even for `-p` builds that don't relink it. Suggested direction: rename the locked exe aside instead of stopping relays. The lease-timeout part is weaker, because sessions can still check in through the one-shot CLI.
- **DVT-10 · The TODO import's "already imported?" check is outside the transaction, so a concurrent first call fails on UNIQUE** — TODO #178 · CONFIRMED (LOW)
- **DVT-16 · The `update_schema_claim` UPDATE has no `state='claimed'` guard** — TODO #178 · CONFIRMED (LOW)
- **DVT-21 · The tick comment says the outcome doesn't depend on when someone calls, but `promote` restarts the estimate from now** — TODO #178 (dead holder holds for its whole estimate) · CONFIRMED (LOW). The contradiction between the doc comment and DECISIONS:720-724 is new and is not covered by #178.
- **DVT-25 · piles_query_bench claims to compare against the batched IN(...) form but only times piles_for; stale pointers** — CODE-REVIEW-FINDINGS #27 (closed per docs/old/TODO-2026-08-29.md:831) · CONFIRMED (LOW). The doc drift, the FRAMES/4398 mismatch and the leaked temp dir remain.
- **DVT-29 · health_check's default working path '.' never matches a disk, so storage always reads Unknown** — TODO #47(a) (harness only; this bug is untracked) · CONFIRMED (LOW)
- **DVT-33 · Mask2Former export loads the weights without the revision pin that MODELS.md documents** — REVIEWS-WANTED: Masking trial LOW (the revision= pin) · CONFIRMED (LOW)
- **DVT-34 · fetch-models.ps1 downloads the whole ~1.5 GB trial set when the app needs ~81 MB** — TODO #190; REVIEWS-WANTED: Subjects LOW · CONFIRMED (LOW)
- **DVT-40 · `max_builds` is read from each catalog's meta, so two exes can apply different limits to the one shared store** — TODO #178 (also REVIEWS-WANTED.md:28) · PLAUSIBLE (LOW). It is unverified whether two exes serve `dev_` calls at the same time.
- **DVT-44 · DirectML, DXCORE, D3D12 and DXGI are load-time imports even though the app defaults to CPU detection** — TODO #189 · PLAUSIBLE (LOW). The ort-sys link lines are confirmed; the load failure on old Windows was not tested.
