# ui-smoke — run the front end without the app

The UI is plain scripts embedded in the binary at compile time, so for most of
this project's life the only way to execute a line of `ui/*.js` was to
`cargo build` and click. That means front-end work can reach `main` having
**never run**. It has: on 2026-08-23 `open_image` kept writing to a `#filename`
element that had been deleted, which would have thrown on every photo open, and
it was caught by reading the code rather than by running it.

This builds a single self-contained page that really executes `ui/*.js` against
a fake backend, then asserts behaviour.

## Run it

```bash
node tools/ui-smoke/build.js /path/to/ui-smoke.html
```

Open that file in any browser and read the overlay: `N/M passed`, with every
failure named. The results are also on `window.__SL_RESULTS` if you would
rather query them:

```js
window.__SL_RESULTS.filter(r => !r.pass)
```

Headless, from a script (Chrome or Edge; each wants its own `--user-data-dir`, and the timed stack-view checks need the
150 s of virtual time):

```
chrome.exe --headless=new --disable-gpu --user-data-dir=<dir> --virtual-time-budget=150000 --dump-dom file:///<path>/ui-smoke.html
```

`node tools/ui-smoke/virtual-run.js <ui-smoke.html> [browser.exe] [--budget <ms>] [--motion]` does that run and FAILS unless the suite reached its end
mark (`data-sl-end` on `<html>`, set by the suite's last statement): a page that stops part-way (a check that never resolves) prints its
passes so far and used to look green ("1117/1117 passed" of ~2,570, 2026-10-24). Drop the mark from a copy of the page, or add
`await new Promise(() => {})` before it, and the runner exits 1 and says so; `realframe-run.js` has the same guard for the real-time run.

The page's size is the runner's (headless Chrome's page is about 1576 x 901, Edge's smaller). Checks must not assume it:
set up what they need (enough stacks to run past the first screen, a one-card stack column, a scrollbar that is always there)
instead of reading it off the window. Seven that did (#733) now do. The page passes at 800 x 600, 1000 x 600, 2194 x 1234 (JW's
window) and 2200 x 1300, in Chrome and in Edge.

## How it works

- `build.js` inlines `ui/index.html`'s markup **and** its scripts. Nothing is
  loaded with `<script src>`, because the preview surfaces this gets viewed in
  serve the page from a `data:` URL and never fetch relative files — inlining is
  what makes it work anywhere.
- `stub.js` defines `window.__TAURI__` before any UI script runs (`loading.js`
  reaches for it immediately). Commands answer with the smallest shape that
  keeps the UI honest, unknown ones resolve to `null` rather than throwing, and
  **every call is recorded on `window.__SL_CALLS`** — usually the thing worth
  asserting is what the UI asked the backend to do.
  `window.__SL_EMIT(topic, payload)` fires a Tauri event at whatever subscribed.
- `checks.js` holds the assertions.

## The check that pays for the whole thing

`build.js` scrapes two lists — the commands `main.rs` registers in
`tauri::generate_handler![...]`, and the commands the UI invokes across
`ui/*.js` — and `checks.js` asserts the second is a subset of the first.

A command renamed or removed on the Rust side does not fail the build. It fails
at **runtime, once, on whichever screen happens to call it**, which is how a UI
keeps "working" right up until someone clicks the one button nobody clicked in
testing. This is exactly the shape of the `library_set_flag` hazard of
2026-08-23, when flags became bus requests and the command went away.

Verified by reintroducing that call: the run goes red with
`not registered: library_set_flag`.

The same pair of lists exists for **bus requests** (changes to the user's data
are request messages, each with one receiver — docs/design/messaging.md):
`build.js` resolves every `bus().receive(module::CONST` in
`app/src-tauri/src/mutations/mod.rs` to its topic string, scrapes every quoted
topic in the first argument of `Bus.request(` across `ui/*.js`, and a check
asserts every sent topic has a receiver. Verified by misspelling one: red with
`no receiver: stack/resett`.

## What it does and does not cover

It covers **behaviour**: what the panel computes, what it sends, what it shows.
It does not cover the native viewport (a Win32 child window — no DOM, no
pixels here), the Rust side of any command, or how anything *looks*. A green
run means the logic holds together, not that the app is right.

Keep assertions about behaviour rather than markup, or this becomes a test that
fails every time someone renames a class.

## When you add a check

Make it fail first. A check that has never been seen to fail is not a check —
the suite here was verified by breaking `effectiveEdit` and confirming that
exactly one assertion, the right one, went red.

Two shapes of check. A synchronous one goes in a `section("name", () => { ... })`.
A check that has to `await` (a command's reply, a timer) goes in a `try { ... }`
block in the awaited part of `checks.js`, where `await wait(...)` works. Do not
pass `section()` an `async` body: it does not await one, so checks after its
first `await` are not counted before the results are reported, and an error
there is an unhandled rejection rather than a FAIL. `section()` reports a FAIL
for an async body.

The awaited checks spend page time: about 9 s in total (2026-08-30), mostly
`wait()`s for debounces and timers. A headless run that cuts the page off sooner
(Chrome's `--virtual-time-budget`; 15000 ms was close to the edge at 11.5 s and
flaked) prints "async checks still running…" next to the count. That means the
budget ran out, not that a check hung: raise the budget (30000 is comfortable),
and keep new `wait()`s short. Do not shorten a product timeout to fit: the
open path's `WRITE_SETTLE_MS` (2 s, for a slow drive) is lowered by `checks.js`
for its own run and restored at the end.

`--motion` opens the page with `#motion`: stub.js then answers "no reduced motion" for the whole run, so the real FLIP animations are created (at their first frame, under virtual time). The suite is reduced-motion by default, which is how a halving on every Develop -> Back passed 3000 checks (#844); the Develop -> Back x5 check turns motion on for itself, and a full `--motion` run is green too.
