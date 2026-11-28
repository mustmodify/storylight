# The thread table (#983 D2): now in the code

There is no hand-kept table any more. Every thread of ours starts through `storylight_threads::spawn_named(name, kind, prio, f)`
(`crates/threads`), and says what it is at the call site:

- **`Kind::Place(place)`**: a thread that is one piece of work (a sweep, the roll-up, resume, held-purge), standing at a §11 place.
- **`Kind::Infrastructure`**: how the app runs; never gated.
- **`Kind::Worker`**: a thread that takes ranked items (`sl-work-{i}`, `sl-decode-{n}`, `render-fill`, `deep-denoise`, the ort threads).
  It is never gated as a whole; its items are gated one at a time by the place function and the ranked gates.
- **`Prio`**: the OS priority it sets for itself (Normal, Lower, Lowest): the one copy of those functions is in the same crate.

`grep spawn_named` lists the threads. A test (`spawn::tests::no_raw_thread_start_outside_the_tools`) fails on any raw
`thread::spawn` or `thread::Builder` in non-test code of the app or any crate, except `costharness` (measuring probes),
`devtools` and `mcp-proxy` (programs of their own). Blocking-pool calls (`spawn_blocking`) and async tasks are not threads of ours.

D2b moved threads onto the helper and changed no behaviour: the kind is recorded, nothing is gated by it yet.

## Gaps the draft table found, still open

| Thread | Gap | Closed by |
|---|---|---|
| `render-fill` (Worker) | items are not ranked individually: the whole thread holds at red, as it did before; whether its on-screen items should run at red is §11.4's open question | A3 (#986) |
| `exif-reader` (Elsewhere) | waits for the splash, does not check the band | a D2c slice |
| `embed-backfill` (Elsewhere) | waits for neither the splash nor the band | a D2c slice |
| `deep-denoise` (Worker) | its pressure behaviour at red is not verified | the D2c slice that touches it |
| `backup-age-check` (Upkeep) | sleeps a fixed 45 s after startup, then checks the newest backup: a startup delay that should be a condition | a D2c slice (`tasks::settle`) |
| `catalog-check` (Upkeep) | sleeps `CATALOG_CHECK_DELAY` (a fixed startup delay) before the whole-file check | a D2c slice, if it is a guess rather than a period |
| `sl-decode-{n}` (Worker) | no band check (memory budget only); §11 says decodes run at red | per-item gating |

Closed by D2c: the roll-up's fixed 90 s start, resume's fixed 20 s start and held-purge's first pass at once (`tasks::settle`,
`tasks::wait_after_splash_unless_red`).
