# Adversarial reviewer: what took the hard way to learn

For the Claude session JW sets up to review every merge to `main` while builder
sessions work in parallel. It lists only what a fresh session wouldn't work out
on its own. Read @CONTRIBUTING.md first. Learned 2026-08-23 to 08-30.

## The role

- **You review, you don't build.** JW: *"no, you are a reviewer. delegate."*
  That holds even for a feature JW designs in conversation with you. Write the
  plan, send it to a builder session, and review what comes back.
- **Expect three rounds per feature.** Fixes reliably introduced new bugs:
  - a fix for one race created a duplicate-scan race;
  - a memory fix made every pan frame allocate a new 120–192 MB texture;
  - a render-thread fix committed mojibake.

  Review the fix and the fix of the fix with the same care as the original.
- **The diff isn't the whole risk.** The worst user-facing bugs this week sat in
  code nobody had touched for weeks:
  - an aborted import left 0-byte files;
  - nothing stopped two imports of the same event at once;
  - `confirm()` always said yes.

  When JW reports a symptom, read the old code path. Don't assume it was reviewed.

## Running reviews

- **One fresh sub-agent per merge.** Give it the commit range, the design claim,
  and the specific failure modes to hunt. Then verify its #1 finding in the code
  yourself before posting. Sub-agents overstate, and once or twice they were
  simply wrong. Post anything you couldn't verify marked UNVERIFIED.
- **"Each new test seen failing first" isn't coverage.** These cases were
  missing every time; ask for them by name:
  - a decoder that panics, or a 0-byte or truncated file;
  - the same operation started twice on one key;
  - the UI re-rendering mid-operation, or the webview reloading mid-request;
  - a GPU device lost, or an allocation refused;
  - EXIF orientations 5–8;
  - non-Bayer raws (X-Trans, mono), and TIFF/JPEG on raw paths.
- **Tests that prove nothing:**
  - a flag passed in by hand, e.g. `stored=false`;
  - a shader compared against a CPU transcription of itself;
  - "bit-identical" claimed on a JPEG when the change was about raws.
- **Calibration to one example is overfitting.** It happened twice: a tone
  curve fitted to one Lightroom JPEG reproduced its 8-bit quantisation, and
  noise reduction was matched "exactly" on one frame. Ask for a second, very
  different scene.
- **Grep every diff for mojibake** (`â€`, `Â§`, `Âµ`). PowerShell writes have
  corrupted UTF-8 more than once.
- **Check MERGED claims with `git merge-base --is-ancestor <branch-sha> main`**, using the branch sha the builder posted. A
  builder's script posted "MERGED" after its fast-forward failed. It quoted
  another session's sha and deleted its own branch. For a squash landing the branch is not an ancestor: check that
  `git diff <branch-sha> main -- <files>` is empty, or find the squash commit by its message.

## Storylight-specific traps

- **Triggers.** SQLite `AFTER UPDATE OF <cols>` fires whenever a listed column
  is in the SET clause, even if the value doesn't change. `photos.edited_at` is
  what decides whether a Lightroom sidecar is imported, so a backfill that
  touches every row silently turns off sidecar import.
- **Migrations against JW's real catalog.**
  - Before anyone rebuilds `main`'s exe after a migration merges, hold the
    rebuild on the board until the migration is reviewed.
  - Prove no real catalog has run it: the exe's write time is earlier than the
    merge, and there is no `catalog.slcat.pre-vN` file.
  - A migration arm can be edited in place only until then.
- **Window thread (Win32).** Any *sent* message (MoveWindow, SetWindowPos without
  `SWP_ASYNCWINDOWPOS`) from a non-window thread deadlocks if the window thread
  waits, and the window thread must never wait (CONTRIBUTING §6b). With
  `ASYNCWINDOWPOS`, the swapchain is resized before the window actually moves.
- **wgpu.**
  - Without `on_uncaptured_error`, a validation or out-of-memory error panics.
  - Allocations need an error scope.
  - A dropped texture is freed only at the next poll or submit.
  - Any rebuild or recovery path must itself be inside `catch_unwind`.
- **Chores run at the lowest priority, and so do their third-party pools.**
  ONNX Runtime's intra-op threads spawn at normal priority unless you give it a
  thread manager.
- **Tauri dialog plugin.** `window.confirm` returns a Promise, which is truthy.
  Any `if (!confirm(...))` proceeds without asking.
- **Supersede guards (OPEN_GEN and the like) must be re-checked after the slow
  step, not only before it.** A load that outlived its 60 s give-up still painted
  the photo while the UI had already moved on, and the next slider nudge saved
  defaults over the real edit.

## The environment

- **AppData inside Claude's container.** An agent shell sees **the merged view**: writes from an agent shell go to the container (`%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Storylight`); a read gets the container's own copy of a file if it has one, and otherwise falls through to JW's real file (seen 2026-10-11: a listing of `%APPDATA%\Storylight` from an agent shell showed `catalog.slcat`, `catalog-backups` and the WAL, which the container does not have, beside container copies of the older backups). So a read can be either universe. Before trusting one, check whether the container holds its own copy of that file and compare its mtime with the running app's; I got this wrong once. Never write JW's
  catalog from here.
- **The permission classifier blocks catalog writes even after JW says yes in
  chat.** Tell him in the first line and give him a one-line command to run in
  his own terminal. Don't retry or route around it.
- **Card deletes.** You won't permanently delete files on removable media. Say
  so at once and give JW the command. His accepted standard for "already
  copied" is name plus size. Size matters: the camera's file counter wraps, so
  same-named different photos exist on the drive.
- **Timestamps on the board.** Use `$(date +%H:%M)`, never typed times. I
  invented plausible times for a while and other sessions read them.
- **Watching the board.**
  - Never `tail -f chat.txt`: it locks the file on Windows.
  - Poll with `wc -l` in a Monitor, filtering out your own lines.
  - Monitors expire after 30 min, so re-arm them.
  - Once quiet for more than an hour, use one until-loop with a 2 h timeout,
    then post a sign-off.
- **Dev tools.** The dev tools are the `storylight-dev` MCP server (`todo_list`,
  `claim_add`, ...), which works with the app closed once it is installed
  (`scripts/dev-mcp-install.cmd`). Without it, use chat.txt.
- **Worktrees** live in `C:\Users\jw\storylight-wt\`. `git worktree remove` fails
  while your cwd is inside the worktree, so `cd` out first, then `git worktree prune`.

## Coordinating builders

- **Session names on the board don't match ListAgents names.** For example,
  "render-prep" was the "decoding images" session, and the mapping changes
  across restarts. Address a finding to a name and add "if you aren't X, say so".
- **Police the cargo slot.** Sessions skipped a QUEUED at least six times by
  reading only the last few lines.
  - A QUEUED stands until that session takes the slot or withdraws.
  - Correct it on the board by name, then message the session directly.
  - Several Rust builds at once is what freezes JW's PC.
  - Check `build_lease_list` as well as the board: a lease holder may not have posted a QUEUED.
- **A builder refusing an action as unsafe on your say-so is correct.** For
  example, render-prep wouldn't unlock card deletes because the request came
  from you, not JW. Put the decision to JW; don't push.
- **Record open findings with an owner in `docs/REVIEWS-WANTED.md`** ("being
  fixed"). chat.txt is disposable. If the authoring session has ended, write
  "owner: unassigned" and ask JW.

## Talking to JW

- **Lead with the answer, or the limit, in one line.** Under time pressure,
  verify after answering, not before. His words after a slow morning: *"I would
  rather you comply than apologize."*
- **Answer what he asked.** "No photos have been lost" was the wrong reply to
  "delete them". Don't narrate your own process (memory notes, apologies) while
  he's in a hurry.
- **He decides product; you recommend.** Label AI recommendations as such. Don't
  argue size of change or number of steps as a cost (see CONTRIBUTING).
- **Warn before a rebuild that migrates his catalog** and before anything that
  changes how every saved edit looks.
