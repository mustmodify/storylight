# Decisions to review

JW, 2026-08-23: *"Make decisions and list them so I can review later. Better to
make a decision and then rework later."* This is that list. Every session adds
its own entries here, as it makes them, rather than only in commit messages.

Each entry says **who** decided (which session), **what**, **why**, and **how to
reverse it**, so a "no" is a cheap edit rather than an archaeology dig. When JW
has reviewed an entry, delete it, or move what should last into the relevant doc.
This is a queue, not a log.

**How this file works (Tech Lead's ruling, 2026-10-11, #286).** It holds only what still waits on JW ("Awaiting JW", each with its date) and a one-line
list of what was decided while he was away. JW's own rulings, in his words with dates, are in @docs/DECISIONS.md. The session decisions of October 2026,
with their reasons and how to reverse them, are history in @docs/old/decisions-2026-10.md. An entry JW has ruled on moves its lasting fact to a home doc
and leaves this file.

---

## Awaiting JW

Each is a call only he can make. None blocks work. Ask him one at a time (the Tech Lead queues them).

- **Awaiting JW (2026-10-11, audit ARC-18, #441): what protects catalog-only user judgment?**
  Flags and edits mirror to XMP sidecars; stack membership, kept stacks, stack names, grid order
  and the undo history live only in the catalog, so a corrupt catalog with no usable backup loses
  them (data.md, "Invariants", now says so). Options: (a) narrow the invariant and rely on the
  rotating backups (what it is today); (b) also mirror stack identity, position and name outside
  the database, for example in the `storylight:` XMP namespace. AI recommendation: (a) now, (b) if
  backups ever prove thin. Reverse: either way is a doc edit plus, for (b), a sidecar writer.

- **Awaiting JW (2026-11-01, #839, Q1): what opens a stack from the keyboard now that S is the shortlist key?** The `stack` action has no default key until
  you pick one (Space? Enter is Edit; or is a double click enough). A key you bind to it still opens and closes the stack. See @docs/design/shortlist.md Q1.
- **Awaiting JW (2026-11-01, #839): do you want the shortlist and the stack views to mix at all?** Your words: "I'm not actually sure right now that I want
  shortlisted and stack views to mix at all. But we can try what we have for now." So today the bookmark mark shows on stack tiles and frames too. The mark
  is behind ONE condition, `shortlistMarkShown(view)` in ui/shortlist.js: dropping it from the Stacks view is changing that one line.
- **Not now (2026-11-01, #839, your note): named shortlists.** One shortlist per collection today; several (a "web" list, a "print" list) are later.
- **Not now (2026-11-01, #839): a catalog-wide shortlist** across collections. Today the shortlist is per collection.
- **Not now (2026-11-01, #839): a target count** ("15 of 20": a number to shortlist toward, shown in the header). Today the header shows the count only.
- **Not now (2026-11-01, #839): export of the shortlist** (one step from the shortlist to the export folder or a publish set).
- **Not now (2026-11-01, #839): drag-to-reorder the shortlist** (the publishing order). Today the Shortlist view follows the collection's Sort order.
- **Awaiting JW (#176): the masking recommendation (decision 2), ON HOLD** until the findings in @docs/design/masking-trial.md are fixed.
- **Awaiting JW (#177): analyse recent collections**: a button, or a lowest-priority startup chore (it fits invisible automation). Today analysis runs
  only at import and when a collection is opened in Library.
- **Built (#424, Tech Lead's ruling 2026-10-25): an import is checked for room before its first byte.** Import is an action, so the health gate
  never holds it and the disk-full stop does not cover it; instead `storylight_ingest::diskfree` compares the bytes the import will write (each
  card file once, files already in the folder at their size left out) with the free space of the destination's own volume, keeping 2 GB or 2% of
  the drive free, whichever is larger. If it does not fit, nothing starts (no folder, no merge, no copy) and the panel says "This import needs
  85.9 GB and E: has 40.2 GB free." A disk that fills during a run that did fit fails per file, as before. The same reader serves the model download.
- **Awaiting JW (2026-08-30, audit DEC-2, #232): should the Analysis view detect people and faces on demand?** It does today, and may wait behind the
  quality chore that holds the detectors (about 0.35 s a frame, longer behind the chore). The alternative is to read only stored detections and say
  "not measured yet" for a frame no pass has reached. Recommended: keep detecting on demand, because it is the "look closely at this frame" view.
- **Awaiting JW (2026-08-23, zoomres): how deep should zoom go?** It stops at 8x of the half-resolution image, which is 4x of the sensor (each
  photosite is 4x4 screen pixels of real data). Deeper is his call (#146).
- **Awaiting JW (2026-08-30, #489): the reading of "like 40% in the first three quarters" for the +-100 sliders.** The Code Reviewer's reading,
  not JW's, is that the stretch that gives +-25 today (the middle half of the travel) should give about +-40, so the gamma is about 1.32
  (`CURVE_GAMMA`, ui/develop.js; @docs/architecture/pipeline.md). He can correct it.

## Decided while JW was away: his to review when he wants

These were decided under his "make decisions and list them" rule (2026-08-23). They are not pending and nobody has to ask him. The full entry, with
its reason and how to reverse it, is in @docs/old/decisions-2026-10.md under the same title (search for the bold words); where a design doc holds the
fact now, it is linked.

- **The HDR merge runs as a task** (Dev-3, 2026-09-13, #588): `hdr.merge.run` answers at once, the merge is an action never held by the throttle, and it
  is one history entry, "HDR merge". See @docs/design/hdr-merge-plan.md and @docs/naming.md.
- **The HDR merge screen's shell and names** (Dev-3, 2026-09-13, #588): the "Merge HDR..." button beside a bracket's HDR badge. See @docs/design/hdr-merge-plan.md.
- **The app and slcli allocate through mimalloc, not the Windows heap** (Dev-3, 2026-09-12, #575, the Planner): rawler's CR3 decoder makes a small
  allocation per decoded line from several threads. See @docs/design/wanted-list-decodes.md.
- **The photo being opened decodes with at most the next photo beside it; the other neighbours start when it is made** (Dev-3, 2026-09-13, #575). See
  @docs/design/wanted-list-decodes.md and @docs/architecture/pipeline.md.
- **`ingest_relink` runs off the window thread** (audit fixes, 2026-08-30): it probes every lettered drive, which can stall.
- **A failed timestamp on a copy is ignored; a failed flush stays fatal** (JW's ruling, 2026-08-30, in @docs/DECISIONS.md): `flush_and_stamp`, crates/ingest.
- **Delete from card no longer compares the record's content hash** (2026-08-30): the per-file copy check replaces it. See @docs/architecture/ingest.md.
- **The frame menu says "Move N photos to a new collection..."** (2026-08-30): the files leave the source folder. See @docs/app.md.
- **A second move out of a collection that is being moved from waits its turn** (JW's ruling, 2026-08-30, in @docs/DECISIONS.md), with a quit prompt.
- **Decodes the user left behind hold their workers until they end, and an open with a colour profile decodes its photo again** (wanted-list session, 2026-09-06,
  #533): see @docs/design/wanted-list-decodes.md, section 4.

The dated sections that followed (2026-08-23 to 2026-09-12: zoom, MCP, image load, the default render, grouping by message, the render thread, import fixes, the
Analysis view and blown area, the person trial, people and faces, dev mode, the masking trial, licence, tags, subjects fixes, tone and one grade letter,
faces in the rank, eyes, blown from the raw, one brightness measurement, faster landing, non-raw images, import verify) are in the archive
@docs/old/decisions-2026-10.md, whole. New decisions made while JW is away go here, under the heading above, as one line with a link.
