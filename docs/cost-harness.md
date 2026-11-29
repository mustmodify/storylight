# The cost harness (#980)

How much does a thousand of a kind of background work slow the machine, with and without a build running? And so which kind is
FREE, LIGHT or HEAVY? A permanent tool: JW wants to re-measure whenever something big changes (JW 211, 2026-11-21).

It is a headless program (`crates/costharness`, binary `cost_harness`). It never launches Storylight and never opens AppData, the
catalog or the settings. Its results go to `E:\research\980\<date>`, never into the repo.

## Run it

```
scripts\build.ps1 run --release -p storylight-costharness -- --photos <a folder of photos> --build-cmd "<the build>" --out E:\research\980
```

Hold a **cold build lease** first (build.ps1 expects its caller to hold one): the run loads the whole machine for an hour or more and
nothing else should run beside it. `--quick` is a smoke run (2 runs of 100 items) for after a change; `--selftest` runs the harness on
its own fake kind, no photos. `--help` lists every option and `--list` the kinds.

`--build-cmd` is the load for the "during a build" condition: a command the harness loops in PowerShell while those steps run, for
example the build script rebuilding a scratch worktree (`scripts\build.ps1 test --no-run --workspace` after touching a crate everything
depends on). It starts it once per run, waits 15 s for it to get going, and stops it (that process and its children, nothing else) when the
idle steps resume or the run ends. Without `--build-cmd` only the idle condition is measured.

## What it does

**Run it on a quiet machine**: the numbers are small differences of milliseconds, and another build or test run beside it is noise (the unit tests of this crate flake under load for the same reason). Nobody should be building, and the app should not be in use.

For each kind it runs `--items` (1,000) items, `--runs` (5) times idle and 5 times during a build, on the kind's usual number of
workers. Each run reads its own slice of the photos (nobody reads another run's page cache) and the runs rotate which kind goes
first. Between them are probe-only **baseline** runs, so the probes' own cost is in the baseline and subtracted.

Beside the items it measures, at the same time:

- **the frame stand-in** (`probe.rs`): a thread that does 2 ms of fixed work every 16.7 ms like a render thread; its time per tick
  (lateness plus work) is what JW feels. Its p50/p90/p99 are in the table.
- **the resources** (`sampler.rs`, the #975 counters in `storylight-metrics`): machine CPU and this process's share, free memory, the
  busiest disk's busy time and queue, and the GPU's busy time.
- the item's own time (p50/p90/p99/max), its throughput and failures.

## The classes

A kind's class is how far the probe's p99 moves with it running, less the baseline's in the same condition, each the median over
the runs: under 2 ms is **FREE** (runs at red), under 10 ms **LIGHT** (runs paced at red), more is **HEAVY** (waits at red unless on
screen). **The Tech Lead owns these numbers**: they are the one table `THRESHOLDS` in `crates/costharness/src/class.rs`, and
`run.json` records the ones a run used. The harness proposes; the gates and the Tech Lead decide
(`docs/design/work-scheduling.md` section 11).

## What it writes

In `<out>\<yyyy-mm-dd-hhmm>\`: `results.csv` (kind, condition, run, metric, value; a step's rows are appended as it ends, so an
interrupted run keeps them), `tables.md` (one table per kind: each condition's medians and class), `run.json` (the settings and the
classes).

## It stays off JW's data

- Before anything runs it refuses (exit 2) if the output folder or its scratch folder is, is under, or holds the real
  `Storylight` folders in AppData (the real catalog lives in one). Paths are resolved first, including links.
- It points `APPDATA` and `LOCALAPPDATA` at its own scratch folder for the whole process, so code that asks the environment lands there.
- Photos are only read. Nothing is written beside them.
- Caches and any catalog a kind needs are throwaway ones in the scratch folder.

## How many thumbnails at once (#983 D0)

`--kinds thumb-scale` runs the thumbnail item on 1, 2, 4, 6, 8 and 12 workers (`thumb-w1` ... `thumb-w12`, also nameable one by one; they
are not in the default kinds). Run it with `--priority normal` (the app's thumbnails decode at normal priority) and once per drive the
photos are on: point `--photos` at a folder on each drive, one run each, and read each result with the drive's per-disk rows beside it.
Every kind's rows also carry `first_48_s`: seconds until the 48th item finished (JW's "first thumbnails within one or two seconds" is about a
screenful). What to read: where `items_per_s` stops rising with workers (the disk or the processor is the limit there), how `first_48_s`
moves, and how far `frame_p99_ms` and the processor share move at each count, idle and during a build. What it does not measure: cache misses
on photos already seen (that is the app's cache, not the harness's; the 2 GB cap question waits for a counter in the app).

## A long measurement in chunks

A cold build lease holds the machine for 40 minutes at most (the lease-run wrapper stops the command at the cap), and a full run is about
75 minutes. So run it in chunks of 40 minutes or less, each its own cold lease: `--runs 2 --run-offset 3` is a chunk of runs 3 and 4. Chunks
that do not share run numbers read different slices of the photos (no chunk reads the page cache another warmed) and the kinds' rotation
carries on. Every chunk writes when it started into its tables.md and run.json, so mixed times are visible. A chunk that was stopped early
keeps the rows it wrote; its folder name is its start. Then `--merge folder1,folder2,folder3 --out E:\research\980` reads their results.csv
and writes one `<stamp>-merged` folder with the rows together, one tables.md that lists each chunk, and the classes of the whole.

## A red condition (#1002)

`--red-burners N` (N CPU burner threads in a child process of the harness, normal priority) or `--red-cmd "<command>"` (looped like `--build-cmd`) add a third
condition, `red`, after idle and build. Every step prints the machine's busy % and the processor band; a run's red steps are labelled `red` only when its
probe-only baseline read red (the health score's own processor term, `storylight_metrics::processor_band`, red from about 76% busy); otherwise they are
labelled `notred` and must never be read as red. tables.md has machine-busy % and own-CPU % columns. Items at red are slow (the kinds are starved at the lowest
priority): use `--items 60` or fewer for the slow kinds. Each run folder also has `process-state.txt` (the harness's priority class and Windows power-throttling
state before and after it opts out of Efficiency mode, and the count of powershell.exe processes) and every step has a `storylight_running` row (1 when JW's
own storylight.exe ran during it: rerun that chunk).

## Adding a kind, and when to re-run

A kind is a type that implements `Kind` (`runner.rs`): its name, how many workers it runs with in the app, and `run_item(i)`, which does
item `i` of the whole photo list. Register it in `main.rs`. Re-run (full, not `--quick`) when a kind's code changes a lot, when worker
counts or priorities change, when a new kind of background work is added, after a big change to the build or the machine, and before
the Tech Lead changes a gate's thresholds.

## The kinds

Each is a call into the crate that does the work in the app, over photos read from `--photos` (all its photo files, recursively; a run past the end of them wraps round, so a small folder still feeds ten slices, at the price of warmer file caches):

| kind | what an item is |
|---|---|
| thumb | a 320 px JPEG thumbnail of one photo (`storylight_ingest::thumbnail_jpeg`) |
| preview | the embedded preview of one raw, decoded (`preview_rgba8`) |
| exif | one file's EXIF read (`capture::read_exif`) |
| sharpness | one photo's sharpness assessment (`assess_sharpness`; its cache goes to the scratch folder) |
| stackscore | six frames ranked as one stack (`rank_stack`) |
| fingerprint | one frame's grouping signature (`fingerprint_frame`) |
| embed | one photo's image embedding on the CPU (`describe::embed_of_decoded`); needs the models: set `STORYLIGHT_MODELS` to the folder that holds them (read only) or the kind is skipped |
| develop-decode | one raw decoded as Develop opens it (`Viewport::decode_raw`); needs a raw among the photos |
| render-fill | one raw drawn as the render fill draws a photo: decode, a GPU device of its own, load, read back at 2560 px (`export_fit_rgb8`); needs a raw and a GPU. It takes seconds an item, so a run is capped at 30 items |

The catalog kinds write to a throwaway catalog the harness makes in its scratch folder (never the real one; 2,000 synthetic rows), one transaction per item as a click in the app is, on the one writer the catalog has: `flag-write`, `score-write`, `label-write`, `caption-write`. Beside every step a **catalog read probe** (`catprobe.rs`) reads the catalog through the read pool every 5 ms and records how long each read took (`catalog_p50_ms`, `catalog_p99_ms`, `catalog_max_ms` in results.csv): what the page feels of the catalog while the work writes.

The other probes beside every step: the **reference Develop frame** (`gpuprobe.rs`: one raw loaded on its own GPU device, a frame with the heavy sliders moved, timed until the GPU is done, at 60 a second; rows `gpu_frame_*`; needs a raw and a GPU, else the run goes on without those rows) and the **per-disk small read** (`diskprobe.rs`: 4 KiB read straight from the disk, no OS cache, at a random place in a sample of the photos and in a file of the harness's own in its scratch folder, every 40 ms; rows `disk_read_*[e:]` per drive). The resource rows are per disk too: `disk_busy_max_pct[1 e:]`, `disk_queue_max[1 e:]` (from `storylight-metrics`, `read_load_by_disk`).

**Priority.** The kinds' workers run at the lowest thread priority, as the app's chore pool does (`--priority normal` turns it off). The probes run at normal priority, as the UI does.

## Status

Slices 1 to 4 of #980: the core, the file-only kinds, the catalog kinds and probe, the GPU fill and frame probe, per-disk readings; the
the real run and its write-up are slice 5. The unit test of the GPU probe runs only when `COSTHARNESS_TEST_RAW` names a raw (read only).
