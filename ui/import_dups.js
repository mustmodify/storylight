// Never import the same photo twice (#795): the Import screen greys out the card files that are already in the library.
//
// The backend answers `ingest_duplicates` (by CONTENT: size plus a hash of the first and last 256 KB, so a renamed copy or a copy in another
// collection matches); the page asks after the events are drawn, so the card scan itself is no slower. The answer is kept in the store
// (data.import.dups, card path -> where), and "Import duplicates anyway" is a per-event choice (view.import.anyway).
//
// A file that is a duplicate is shown dimmed with "Already in your library: <collection>" (just "(in a locked collection)" when the copy lies
// in a Locked collection that is shut), is not counted in the import, is not sent to it, and is not deleted from the card on trust: Delete
// from card still compares each file with a copy in the import's own folder, and a duplicate has none there, so its original stays.

/// What the library says about a card file: `{ collection, in_locked }`, or null when it is new (or not known yet).
function dupOf(path) {
  return SL.getState().data.import.dups[pathKey(path)] || null;
}

/// Has the user said "Import duplicates anyway" for this event?
function dupAnyway(key) {
  return SL.getState().view.import.anyway.includes(key);
}

/// Is this file left out of the import: a duplicate, in an event that did not ask for duplicates.
function dupSkipped(key, shot) {
  return !!dupOf(shot.path) && !dupAnyway(key);
}

/// The files of the event that an import of it copies: its shots minus the duplicates, unless it said "anyway".
function importShots(g) {
  return (g.shots || []).filter((s) => !dupSkipped(g.key, s));
}

/// How many of the event's files are duplicates (whether or not they are being left out).
function dupCount(g) {
  return (g.shots || []).filter((s) => dupOf(s.path)).length;
}

/// How many files an import of the event leaves out as duplicates.
function dupSkippedCount(g) {
  return dupAnyway(g.key) ? 0 : dupCount(g);
}

/// Is there nothing left to import: every file of the event is a duplicate that is being left out.
function dupAllSkipped(g) {
  return !!g.count && dupSkippedCount(g) >= g.count;
}

/// The words for one duplicate (the thumbnail's title).
function dupTitle(d) {
  return d.in_locked ? "Already in your library (in a locked collection)" : `Already in your library: ${d.collection}`;
}

/// The part of an event's meta line about its duplicates: "12 already in your library".
function dupNoteHtml(g) {
  const n = dupCount(g);
  if (!n) return "";
  return `<span class="dup-note">${n} already in your library${dupAnyway(g.key) ? " (importing them anyway)" : ""}</span>`;
}

/// The duplicate controls in an un-imported event's actions: the notice when nothing is left to import, and the per-set choice.
function dupActionsHtml(g) {
  const n = dupCount(g);
  if (!n) return "";
  const note = dupAllSkipped(g) ? `<span class="dup-note" data-role="dup-all">Every photo here is already in your library</span>` : "";
  const link = dupAnyway(g.key)
    ? `<button class="link" data-act="dup-skip" title="Leave the photos that are already in your library out of the import again">Skip duplicates</button>`
    : `<button class="link" data-act="dup-anyway" title="Copy these ${n} photo${n === 1 ? "" : "s"} again although the library has them (Lightroom's checkbox, per set)">Import duplicates anyway</button>`;
  return note + link;
}

/// Ask the library which of the card's files it has already, once the events are drawn. Fire and forget: nothing waits on it, a failure
/// leaves every file shown as new (the screen says nothing it does not know).
async function loadDuplicates() {
  const shots = (typeof groups !== "undefined" ? groups : []).filter((g) => !g.imported).flatMap((g) => g.shots || []);
  if (!shots.length) return;
  let found;
  try {
    found = await invoke("ingest_duplicates", { shots });
  } catch (e) {
    slog(`ingest_duplicates failed: ${e}`, "warn");
    return;
  }
  const dups = {};
  for (const d of found || []) dups[pathKey(d.path)] = { collection: d.collection || "", in_locked: !!d.in_locked };
  SL.dispatch({ type: "fact/import.dups.loaded", dups });
  render(); // (the Import screen's events: cheap, and harmless while another tab is showing)
}
