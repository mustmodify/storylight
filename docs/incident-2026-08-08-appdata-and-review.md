# Incident note — 2026-08-08: the "emptied catalog" and whether the code review interfered

Written by the reviewing agent (Fable session), at JW's request, to answer one
question honestly: **did the code review interfere with the recovery agent's
diagnostics?** Short answer: the review itself, no — it was read-only and never
touched the database or launched the app. But this session's *earlier working
practices* are a large part of why the incident existed and why it was
confusing to diagnose. Both halves are documented here so the next agent
doesn't repeat them.

## What actually happened (root cause)

Not a data wipe. Processes launched from inside the Claude desktop app's shell
inherit Claude's MSIX package identity, and Windows silently redirects their
`%APPDATA%` / `%LOCALAPPDATA%` file I/O into
`%LOCALAPPDATA%\Packages\Claude_*\LocalCache\{Roaming,Local}`. Storylight had
been launched from agent shells all day, so its catalog, logs, and caches lived
in the **virtualized** AppData. When JW double-clicked the same exe himself,
that instance read the **real** `%APPDATA%\Storylight` — a different universe,
nearly empty — and showed "nothing in the library yet." Two apps side by side,
one full, one empty; nothing was lost. Full landmine description: the warning
block at the top of [app.md](app.md).

## Did the review interfere with the diagnostics?

**Direct interference: no.**

- All ten review agents were instructed read-only and worked from `git diff` /
  file reads in the repo working tree. None launched `storylight.exe`, none
  opened `catalog.slcat` (with sqlite3 or otherwise), none wrote to AppData —
  real or virtual. Their transcripts show code reads and greps only.
- The reviewing session made no app launches, no builds, no `taskkill`, and no
  AppData reads during the diagnostic window. The one thing it wrote was
  `CODE-REVIEW-FINDINGS.md` in the repo — a new untracked file, no collision
  risk with the recovery agent's work.
- The review's lingering background task (the workflow parent, stopped
  afterwards) consumed no resources relevant to the diagnosis.

**Indirect contribution to the confusion: yes, three concrete ways** — all
from earlier in the session, before the incident:

1. **Launching the app from the agent shell all day** is what created the
   two-universes situation in the first place. Every `./target/debug/
   storylight.exe` run from a Claude Bash tool wrote to the virtualized
   AppData. All of JW's in-app work that day (flags, stacks, the migration
   itself) landed in the virtual universe, guaranteeing that his own first
   Start-menu launch would look empty.
2. **Agent-side "verification" reads were also virtualized.** *(Corrected 2026-10-11, #453: the agent's view is a merge. Writes go to the container; a read gets the container's copy if there is one and otherwise the real file. On the incident day the app had written its own catalog into the container, so the agent's reads of that file were the container's. A file the container lacks is read from the real files, so a read can be either universe; check for a container copy and the mtime.)* When the agent
   listed `%APPDATA%\Storylight`, tailed logs, or reported "migration
   complete, catalog.slcat exists, WAL mode confirmed," it was reading the
   virtual universe while presenting the results as the state of the user's
   machine. The observations were internally consistent and *wrong about
   which files they described* — which is precisely what made the "wipe" look
   real. (Same applies to earlier acts like clearing the signature cache:
   virtual, not real.)
3. **`taskkill //F //IM storylight.exe` is global.** The rebuild ritual used
   all session kills every storylight.exe on the machine, including any
   instance the user launched themselves. On incident day this mostly meant
   the user's freshly-opened window could be killed by an unrelated rebuild —
   noise during a diagnosis, and worth changing regardless.

Additionally, the review's initial framing added some narrative noise: three
findings were labeled "wipe suspects" while the incident was live. They were real code weaknesses (re-migration guard,
decorative schema versioning, non-transactional multi-step commands — see CODE-REVIEW-FINDINGS.md), since fixed or
tracked there, but the incident was environmental, not code. The findings file has been corrected to say so.

## Rules going forward (for any agent working on this repo)

- **Never treat an agent-shell launch of Storylight as the user's app.** If
  the user needs to see or produce real data, have *them* launch it, or go
  through an unpackaged intermediary (`explorer.exe <path-to-bat>`) per the
  app.md landmine note.
- **Never assert state of `%APPDATA%`/`%LOCALAPPDATA%` from agent-shell
  reads** without saying which universe you're in. When it matters, verify
  through an unvirtualized exchange path (e.g. the user's home root).
- **Stop killing by image name.** Kill only PIDs this session started (record
  the PID at launch), so a user-launched instance is never collateral.
- **Reviews stay read-only** — that held here and it's the reason the answer
  to "did the review interfere" is no. Keep it that way: diagnostics on live
  user data and code review must never share write access to anything.
- During any live incident on user data: **one agent owns the data**, everyone
  else stands back and hands over leads in files, not actions. That protocol
  was followed here and it worked.
