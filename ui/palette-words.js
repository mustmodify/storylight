// The command palette's word table and its matching (docs/design/command-palette.md
// sections 5 and 6). Plain data and pure functions: nothing here touches the page, so
// ui-smoke can call every one of them. ui/palette.js is the component that uses them.
//
// A word is the palette's own alias for a registry command, with the value baked in
// (`pick` is `photo.flag.set` with flag "pick"). The commands know nothing of the
// words. A view word (`search`, `winnow`, `show`) has no registry command: it changes
// what the screen shows, which stays in the UI (commands-and-ops.md 3.3a).
//
//   takes: what the second token names. "photos" = `.` or a photo token and the command
//   may act on several; "photo" = exactly one photo; "stack" = `.` only (the open stack,
//   else the one selected stack); "none" = no target, the rest of the line is the value.
//   value: "flag" (pick | reject | clear, matched by prefix), "text" (the rest of the
//   line, verbatim, no quotes), or absent.
//   generic: the entry a command-id match should land on first (`poflse`).
//   needs: where the word makes sense (#831). "collection" = a collection is open (Library or Develop: it acts on its photos, its
//   stacks or its screen); "develop" = Develop only; absent = anywhere, Welcome included. A word that needs more than the screen has
//   is not offered: on Welcome nothing is open, and a word must never act on the collection that was open last.

/// What the backdrop smoothing is called (#908): the masks card's tile (ui/masks.js), the palette word's label below, and the mask it makes (Rust,
/// mutations/backdrop.rs `MASK_NAME`: a test holds the two together).
const SMOOTH_BACKDROP_LABEL = "Smooth backdrop";

const PALETTE_WORDS = [
  { words: ["pick"], command: "photo.flag.set", params: { flag: "pick" }, label: "Pick", takes: "photos" , needs: "collection" },
  { words: ["keep"], command: "photo.flag.set", params: { flag: "keep" }, label: "Keep", takes: "photos" , needs: "collection" },
  { words: ["reject"], command: "photo.flag.set", params: { flag: "reject" }, label: "Reject", takes: "photos" , needs: "collection" },
  { words: ["unflag", "clear"], command: "photo.flag.set", params: { flag: null }, label: "Clear the flag", takes: "photos" , needs: "collection" },
  { words: ["flag"], command: "photo.flag.set", params: {}, label: "Flag", takes: "photos", value: "flag", generic: true , needs: "collection" },
  { words: ["name"], command: "stack.name.set", params: {}, label: "Name the stack", takes: "stack", value: "text", generic: true , needs: "collection" },
  { words: ["cover"], command: "stack.cover.set", params: {}, label: "Set the collection's cover", takes: "photo", generic: true , needs: "collection" },
  { words: ["copy"], command: "develop.copy.open", params: {}, label: "Copy settings", takes: "none", generic: true , needs: "develop" },
  { words: ["paste"], command: "develop.paste.run", params: {}, label: "Paste settings", takes: "none", generic: true , needs: "collection" },
  { words: ["crop"], command: "develop.crop.toggle", params: {}, label: "Crop tool", takes: "none", generic: true , needs: "develop" },
  { words: ["eyedropper", "wb"], command: "develop.eyedropper.toggle", params: {}, label: "White balance eyedropper", takes: "none", generic: true , needs: "develop" },
  { words: ["tag"], command: "photo.tag.set", params: {}, mode: "add", label: "Add a tag", takes: "photos", value: "text", generic: true , needs: "collection" },
  { words: ["rescore"], command: "photo.score.set", params: {}, label: "Score by hand", takes: "photos", value: "text", generic: true , needs: "collection" },
  { words: ["shortlist", "sl"], command: "photo.shortlist.set", params: {}, label: "Shortlist", takes: "photos", generic: true , needs: "collection" },
  { words: ["caption"], command: "photo.caption.set", params: {}, label: "Caption photos", takes: "photos", value: "text", generic: true , needs: "collection" },
  // Remove / delete (#859): a UI word, not a registry command: both ask in the confirmation dialog first (ui/removal.js), so a typed line never removes by itself.
  // Copy file path (#916): "copy path" typed with its space reads as this word (ui/palette.js)
  { words: ["copypath"], view: "copyPath", label: "Copy the file path of the photo or selection (one per line)", takes: "photos", needs: "collection" },
  { words: ["remove"], view: "removeFiles", label: "Remove from Storylight (the files stay on disk)", takes: "photos", needs: "collection" },
  { words: ["delete"], view: "deleteFiles", label: "Delete from disk (held 30 minutes, then the Recycle Bin)", takes: "photos", needs: "collection" },
  { words: ["untag"], command: "photo.tag.set", params: {}, mode: "remove", label: "Remove a tag", takes: "photos", value: "text" , needs: "collection" },
  { words: ["vibe"], command: "develop.vibe.run", params: {}, label: "Apply a vibe", takes: "photos", value: "text", generic: true , needs: "collection" },
  { words: ["smooth", "backdrop", "smoothbackdrop"], command: "develop.backdrop.smooth.run", params: {}, label: SMOOTH_BACKDROP_LABEL, takes: "photos", value: "text", generic: true, needs: "collection" },
  { words: ["undo"], command: "history.undo", params: { scope: "library" }, label: "Undo", takes: "none", generic: true },
  { words: ["redo"], command: "history.redo", params: { scope: "library" }, label: "Redo", takes: "none", generic: true },
  { words: ["synchronize", "sync"], command: "library.sync.run", params: {}, label: "Synchronize", takes: "none", generic: true },
  // The agent's collection.remove and develop.look.run, for the person too (#1049, JW 248: what the agent can press the person can press). Each sends the
  // same row; "remove collection" typed with its space reads as the first word (ui/palette.js), so `remove` stays the photos' word.
  { words: ["removecollection", "forgetcollection"], command: "collection.remove", params: {}, label: "Remove collection…", takes: "none", generic: true, needs: "collection" },
  { words: ["removespots", "spots"], view: "removeSpotsTool", label: "Remove spots…", takes: "none", needs: "develop" },
  { words: ["clearspots", "clearspot"], command: "develop.remove.run", params: {}, label: "Clear spots", takes: "none", generic: true, needs: "develop" },
  { words: ["match", "matchlook"], command: "develop.look.run", params: {}, label: "Match look…", takes: "photo", value: "text", generic: true, needs: "develop" },
  // #1095: the spot picked with the eyedropper on the open photo is the reference; the named photo or the selection takes its colour at the same place
  { words: ["matchwb", "matchwhitebalance"], command: "develop.wb.match.run", params: {}, label: "Match white balance…", takes: "photos", generic: true, needs: "develop" },
  { words: ["search", "s"], view: "search", label: "Search this stack or collection", takes: "none", value: "text" , needs: "collection" },
  { words: ["downloads"], view: "downloadsPage", label: "Downloads: the optional extras (Settings)", takes: "none" },
  { words: ["winnow", "survey"], view: "winnow", label: "Winnow the open stack", takes: "none" , needs: "collection" },
  { words: ["preview", "prev"], view: "previewView", label: "Preview-view of the focused photo", takes: "none" , needs: "collection" },
  { words: ["closepreview", "unpreview"], view: "previewClose", label: "Close preview-view (Esc)", takes: "none" , needs: "collection" },
  { words: ["full"], view: "full", label: "Full-view of the focused photo", takes: "none" , needs: "collection" },
  { words: ["back"], view: "back", label: "Back one level (Esc, the side button)", takes: "none" , needs: "collection" },
  { words: ["numbers", "number"], view: "numbers", label: "Numbers over the photos", takes: "none" , needs: "collection" },
  { words: ["info"], view: "info", label: "The info drawer (the photo's details) in preview-view: open / shut", takes: "none" , needs: "collection" },
  { words: ["show"], view: "show", label: "Show only some flags", takes: "none", value: "flags" , needs: "collection" },
  { words: ["maskview"], view: "maskView", label: "How a shown mask is drawn: heat, solid or off", takes: "none", value: "text", needs: "develop" },
  { words: ["background", "bg"], view: "background", label: "Background colour: #RRGGBB, or reset", takes: "none", value: "text" },
  { words: ["border"], view: "border", label: "Photo border widths and the selection wash", takes: "none", value: "text" },
  // Save a problem report (#1089): opens the card that shows what the report holds before it is saved (ui/problem-report.js). The row is `problem.report.run`.
  { words: ["problemreport", "report", "bug"], view: "problemReport", label: "Save a problem report…", takes: "none" },
  // #1158: the repeat load check of the current photo (ui/load-check.js), for the PC that speckles. The row is `photo.load.check.run`.
  { words: ["checkload", "loadcheck"], view: "loadCheck", label: "Check how this photo loads…", takes: "none" },
  { words: ["gantt"], view: "gantt", label: "Live timeline of what Storylight is doing: on / off", takes: "none" },
  { words: ["freeze", "stuck"], command: "diag.freeze.add", params: {}, label: "Mark a freeze in the log", takes: "none", generic: true, devOnly: true },
  { words: ["trace", "traces"], command: "trace.run", params: {}, label: "Write a trace now", takes: "none", generic: true },
];

/// Is `entry` on offer on `screen` (the store's view.screen: home, import, library, develop, analysis, hdr, settings, dev)? (#831)
function paletteAvailableOn(entry, screen) {
  const needs = entry.needs || "";
  if (needs === "develop") return screen === "develop";
  if (needs === "collection") return screen === "library" || screen === "develop";
  return true;
}

// -------------------------------------------------------------- /border (#773)

/// `/border <flagged|selected|active> <1-4>` sets that photo border's width, `/border wash <0-60>` the selection wash, `/border` alone
/// shows the four values. The same settings as Settings > Culling. `rest` is what follows the word. Answers `{ show: true }`,
/// `{ key, value, label }` (the setting's field name, the integer and a line for the palette) or `{ error }` (the range in the message).
function paletteParseBorder(rest) {
  const toks = String(rest || "").trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (!toks.length) return { show: true };
  const kinds = { flagged: "border_flagged", selected: "border_selected", active: "border_active" };
  const usage = "border takes flagged, selected or active and 1-4, or wash and 0-60";
  const [kind, num, ...extra] = toks;
  if (kind !== "wash" && !kinds[kind]) return { error: usage };
  if (num === undefined) return { error: kind === "wash" ? "wash needs a number, 0-60" : `${kind} needs a width, 1-4` };
  if (extra.length) return { error: usage };
  if (!/^-?\d+$/.test(num)) return { error: kind === "wash" ? "the wash is a whole number, 0-60" : `${kind} is a whole number of pixels, 1-4` };
  const value = Number(num);
  if (kind === "wash") {
    if (value < 0 || value > 60) return { error: "the wash is 0-60" };
    return { key: "select_wash", value, label: `selection wash ${value}%` };
  }
  if (value < 1 || value > 4) return { error: `${kind} is 1-4` };
  return { key: kinds[kind], value, label: `${kind} border ${value} px` };
}

/// `maskview` takes heat, solid or off (a shown mask drawn as a heat map of its strength, one solid colour, or not at all) and optionally
/// `grey` / `nogrey` for the photo under the heat map (#855). Nothing after it shows the choice.
function paletteParseMaskView(rest) {
  const toks = String(rest || "").trim().toLowerCase().split(/\s+/).filter(Boolean);
  const usage = "maskview takes heat, solid or off, and grey or nogrey";
  if (!toks.length) return { show: true };
  if (toks.length > 1) return { error: usage };
  const [t] = toks;
  if (["heat", "solid", "off"].includes(t)) return { patch: { mode: t }, label: `shown masks: ${t}` };
  if (t === "grey" || t === "nogrey") return { patch: { grey: t === "grey" }, label: t === "grey" ? "grey photo under the heat map" : "photo in colour under the heat map" };
  return { error: usage };
}

// -------------------------------------------------------------- matching (section 6)

/// How well `query` matches `text`, 0 = not at all: exact 4 > prefix 3 > the start of a
/// word or dotted segment 2 > letters in order 1. For an id "word" means a dotted
/// segment, so `fs` finds `photo.flag.set` (f starts flag, s starts set). Both lowercased.
function paletteScore(query, text) {
  const q = String(query || "").toLowerCase();
  const t = String(text || "").toLowerCase();
  if (!q || !t) return 0;
  if (t === q) return 4;
  if (t.startsWith(q)) return 3;
  const segs = t.split(/[.\s_-]+/).filter(Boolean);
  // q is the start of a segment, or is built from the starts of successive segments
  // (each taking one or more of q's letters from its own front).
  const built = (qi, si) => {
    if (qi === q.length) return true;
    for (let s = si; s < segs.length; s++) {
      const seg = segs[s];
      for (let k = 1; k <= seg.length && qi + k <= q.length; k++) {
        if (seg.slice(0, k) !== q.slice(qi, qi + k)) break;
        if (built(qi + k, s + 1)) return true;
      }
    }
    return false;
  };
  if (built(0, 0)) return 2;
  let qi = 0;
  for (const c of t) if (c === q[qi]) qi++;
  return qi === q.length ? 1 : 0;
}

/// The words that match the first token, best first. Each entry is matched on its words
/// and on its registry id; `recent` (word -> last-run rank, 0 = latest) breaks ties,
/// then the generic entry of a command, then the label.
function paletteRankCommands(token, entries = PALETTE_WORDS, recent = {}) {
  const out = [];
  for (const e of entries) {
    const names = e.command ? [...e.words, e.command] : e.words;
    let best = 0;
    for (const n of names) best = Math.max(best, paletteScore(token, n));
    if (best > 0) out.push({ entry: e, score: best });
  }
  const rec = (e) => Math.min(...e.words.map((w) => (w in recent ? recent[w] : 1e9)));
  out.sort(
    (a, b) =>
      b.score - a.score ||
      rec(a.entry) - rec(b.entry) ||
      (b.entry.generic ? 1 : 0) - (a.entry.generic ? 1 : 0) ||
      a.entry.label.localeCompare(b.entry.label)
  );
  return out.map((o) => o.entry);
}

/// Photos whose filename (or stem) matches a typed token, best first. A token is matched
/// as typed, in a row, never as scattered letters: a photo is the target of a command, so
/// the match has to be one you can check by eye. exact 4 > prefix 3 > inside 2.
function paletteMatchPhotos(token, frames, tagsOf = null) {
  const t = String(token || "").toLowerCase();
  if (!t) return [];
  const out = [];
  for (const f of frames) {
    const name = String(f.filename || "").toLowerCase();
    const stem = name.replace(/\.[^.]*$/, "");
    let score = name === t || stem === t ? 4 : name.startsWith(t) || stem.startsWith(t) ? 3 : name.includes(t) ? 2 : 0;
    // A tag the photo has (the analysis's or the user's, #691) matches after the name does: the whole word first.
    if (!score && tagsOf) {
      const tags = tagsOf(f);
      score = tags.includes(t) ? 1.5 : tags.some((x) => x.includes(t)) ? 1 : 0;
    }
    if (score) out.push({ frame: f, score });
  }
  out.sort((a, b) => b.score - a.score || String(a.frame.filename).localeCompare(String(b.frame.filename)));
  return out.map((o) => o.frame);
}

/// The one photo a token names, or why it does not: an exact filename or stem wins over
/// longer names that merely contain it.
function paletteOnePhoto(token, frames) {
  const hits = paletteMatchPhotos(token, frames);
  if (!hits.length) return { error: `no photo here matches "${token}"` };
  const name = (f) => String(f.filename || "").toLowerCase();
  const t = String(token).toLowerCase();
  const exact = hits.filter((f) => name(f) === t || name(f).replace(/\.[^.]*$/, "") === t);
  if (exact.length === 1) return { frame: exact[0] };
  if (hits.length === 1) return { frame: hits[0] };
  const names = hits.slice(0, 3).map((f) => f.filename).join(", ");
  return { error: `${hits.length} photos match: ${names}${hits.length > 3 ? ", …" : ""}` };
}

// ------------------------------------------------------------------ the values

/// `pick`, `reject`, `clear` by prefix: `pi` is pick. null = no such value.
function paletteFlagValue(text) {
  const t = String(text || "").trim().toLowerCase();
  if (!t) return null;
  const words = [["pick", "pick"], ["keep", "keep"], ["reject", "reject"], ["clear", null], ["unflag", null], ["undecided", null], ["none", null]];
  const hit = words.find(([w]) => w.startsWith(t));
  return hit ? { flag: hit[1] } : null;
}

const PALETTE_SHOW_HELP = "words: picked, kept, undecided, rejected, all, none; letters: p, k, u, r (or x), e.g. pu";

/// `/show` arguments: any of pick/picked, keep/kept, undecided (or unflagged), reject/rejected, all, or letters p k u r x
/// (x is the reject key), in any order, several letters in one token. "normal" and the letter n
/// stay as silent aliases of unflagged and u (#642). A whole word is read
/// first, so a word is never taken for letters. Returns { letters } = the canonical
/// string of the flags to show ("pkur" = everything, "" = nothing: `/show none`, or `/show` alone), or { error }.
function paletteParseShow(text) {
  const tokens = String(text || "").toLowerCase().split(/[\s,]+/).filter(Boolean);
  const words = { pick: "p", picked: "p", keep: "k", kept: "k", undecided: "u", unflagged: "u", normal: "u", reject: "r", rejected: "r" };
  const got = new Set();
  for (const tok of tokens) {
    if (tok === "all") return { letters: "pkur" };
    if (tok === "none") return { letters: "" };
    if (tok in words) got.add(words[tok]);
    else if (/^[pkunrx]+$/.test(tok)) for (const c of tok) got.add(c === "x" ? "r" : c === "n" ? "u" : c);
    else return { error: `"${tok}" is not a flag (${PALETTE_SHOW_HELP})` };
  }
  if (!got.size) return { letters: "" };
  return { letters: ["p", "k", "u", "r"].filter((c) => got.has(c)).join("") };
}

/// Do these word-table params fit the command's schema (the `params` of command_list's
/// reply)? Every key must be a property, and an enumerated one must hold the value.
function paletteParamsFit(params, schema) {
  const props = (schema && schema.properties) || {};
  for (const [k, v] of Object.entries(params || {})) {
    if (!(k in props)) return false;
    if (Array.isArray(props[k].enum) && !props[k].enum.includes(v)) return false;
  }
  return true;
}
