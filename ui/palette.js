// The command palette (docs/design/command-palette.md): `/` opens a strip across the top of
// the window, on every screen (Welcome included, #831). Type `command target value`; Enter runs, Esc closes.
//
//   /pick .                      the selection         /caption . misty morning (when #529 lands)
//   /pick 5811                   a photo by filename   /name . golden hour
//   /show pn                     view words: /search /s, /winnow, /show, /back
//
// The strip hovers over the page (fixed, popover tier), so the page under it stays put. In Develop
// it floats the same way, over the photo's native window, which has a hole cut in it where the
// strip is (paletteSyncCutout) because that window paints above every HTML element.
// This file is the component. The word table and the matching are in ui/palette-words.js
// (pure, tested on their own); what is open and selected is answered by hooks in
// ui/library.js (paletteTargets, paletteSelection, paletteStacks, markTarget, paletteGoTo).
//
// A command is sent as a bus request on its registry id, the same request the keyboard
// sends, and is not awaited: the screen repaints from the fact the command publishes, and
// a refusal comes back as a note (section 7).

const PALETTE_SETTINGS_KEY = "storylight.palette.settings";

/// One of the palette's settings (a convenience on this machine, like the recent words: in
/// localStorage, and the default if it is not there).
function paletteSetting(name, dflt) {
  try {
    const v = JSON.parse(localStorage.getItem(PALETTE_SETTINGS_KEY) || "{}")[name];
    return v === undefined ? dflt : v;
  } catch {
    return dflt;
  }
}

function paletteSetSetting(name, value) {
  try {
    localStorage.setItem(PALETTE_SETTINGS_KEY, JSON.stringify({ ...JSON.parse(localStorage.getItem(PALETTE_SETTINGS_KEY) || "{}"), [name]: value }));
  } catch {
    // no storage: the setting lasts until the window closes
  }
}

const palette = {
  lock: null, // { tok, entry }: the command the first token meant when the space was typed
  lastKey: "",
  returnTo: null, // where keyboard focus was, to give back on close
  registry: null, // command_list's reply by id, when it has arrived
  // The "elsewhere" tier (section 3a): the rest of the library, searched once you stop typing.
  // `hits` belong to the text `q`; `timer` is the pause that fetches them.
  // The tags of the photos in view, asked for once per set of photos (#691): `key` says which set, `map` is path key -> tags.
  tags: { key: null, map: new Map() },
  // #1186: the pictures under each collection square (collection path -> photo paths), and whether Left and Right walk the grid or the text
  prints: new Map(),
  inCells: false,
  searchWideAfterMs: paletteSetting("searchWideAfterMs", 150), // the index answers in milliseconds (#697)
  // A word that is no command asks the library after this pause (#695): it is a question, not a wait to be sure.
  searchImplicitAfterMs: paletteSetting("searchImplicitAfterMs", 250),
  else: { q: null, hits: [], timer: 0, seq: 0 },
  // The photos that look like the typed words (#790 step 2): asked for with the library search, only where the image-text model's text side is
  // installed (`avail`: null until asked once, then true or false); nothing of it shows or runs otherwise.
  words: { q: null, hits: [], avail: null },
  // Welcome's own list (#831): every collection of the library, fetched when the palette opens there, led with on an empty line.
  welcome: { tiles: null },
};
// The palette's view state is in the store (view.palette): whether it is open, the highlighted row and the groups opened with "+N more"
// (#757); this object keeps the rest, which is plumbing: the command registry, the search cache, the pause timers. The three are
// properties that read and write the store, so the code that uses them is as it was.
Object.defineProperty(palette, "open", {
  enumerable: true,
  get: () => SL.getState().view.palette.open,
  set: (on) => {
    SL.dispatch({ type: on ? "palette.open" : "palette.close" });
  },
});
Object.defineProperty(palette, "sel", {
  enumerable: true,
  get: () => SL.getState().view.palette.sel,
  set: (sel) => {
    SL.dispatch({ type: "palette.sel.set", sel });
  },
});
const paletteExpandedSet = new SL.StoreSet(
  () => SL.getState().view.palette.expanded,
  (ids) => SL.dispatch({ type: "palette.expanded.set", ids })
);
Object.defineProperty(palette, "expanded", {
  enumerable: true,
  get: () => paletteExpandedSet,
  set: (ids) => {
    SL.dispatch({ type: "palette.expanded.set", ids: [...(ids || [])] });
  },
});
const PALETTE_RECENT_KEY = "storylight.palette.recent";
const PALETTE_ROWS = 8;
/// Most collection tiles a search shows (#754): two rows of the command grid's six across.
const PALETTE_TILES = 12;

/// The words run lately, newest first, as { word: rank } (a convenience on this machine,
/// not data: localStorage, and fine if it is not there).
function paletteRecent() {
  try {
    const list = JSON.parse(localStorage.getItem(PALETTE_RECENT_KEY) || "[]");
    return Object.fromEntries(list.map((w, i) => [w, i]));
  } catch {
    return {};
  }
}

function paletteNoteRun(word) {
  try {
    const list = JSON.parse(localStorage.getItem(PALETTE_RECENT_KEY) || "[]").filter((w) => w !== word);
    list.unshift(word);
    localStorage.setItem(PALETTE_RECENT_KEY, JSON.stringify(list.slice(0, 50)));
  } catch {
    // no storage: the ranking just has no memory
  }
}

/// The words on offer: a word for a registry command is hidden if the registry has come
/// back and does not know the command; a word that needs a collection is hidden on a screen that has none open (#831).
function paletteEntries() {
  const screen = typeof activeViewName === "function" ? activeViewName() : null;
  return PALETTE_WORDS.filter((e) => (!e.devOnly || Diag.on()) && (!e.command || !palette.registry || palette.registry.has(e.command)) && paletteAvailableOn(e, screen));
}

/// Welcome's collections as search hits (#831): what the library list holds, in its order, a Locked one with its name and no cover
/// (the backend already took the cover off), none from the Archived or Sensitive sets (they have their own views).
function paletteWelcomeHits(list) {
  return (Array.isArray(list) ? list : [])
    .filter((c) => c && c.name && c.path && c.present !== false)
    .map((c) => ({ kind: "collection", name: c.name, collection: c.path, locked: !!c.locked, facts: { cover: c.cover || null, first_at: null, photos: c.count || 0, stacks: 0 } }));
}

/// The rows an empty line leads with on Welcome: the collections as tiles, then "+N more" (#831). Nothing off Welcome.
function paletteWelcomeRows() {
  const hits = palette.welcome.tiles;
  if (!hits || !hits.length || (typeof activeViewName === "function" ? activeViewName() : null) !== "home") return [];
  const open = palette.expanded.has("welcome");
  const rows = hits.slice(0, open ? hits.length : PALETTE_TILES).map((h) => ({ kind: "else", cell: "collection", hit: h, label: h.name }));
  if (hits.length > PALETTE_TILES && !open) rows.push({ kind: "more", id: "welcome", label: `+${hits.length - PALETTE_TILES} more collections` });
  return rows;
}

// ------------------------------------------------------------------ reading the line

function paletteParse(text) {
  const t = String(text).replace(/^\s*\/?\s*/, "").replace(/^copy\s+path\b/i, "copypath").replace(/^(remove|forget)\s+collection\b/i, "removecollection").replace(/^problem\s+report\b/i, "problemreport").replace(/^check\s+load\b/i, "checkload").replace(/^clear\s+spots?\b/i, "clearspots").replace(/^remove\s+spots?\b/i, "removespots"); // "copy path" is one word (#916), and so are "remove collection" and "clear spots" (#1049)
  const m = /^(\S*)(\s+)?([\s\S]*)$/.exec(t);
  return { cmdTok: m[1], spaced: !!m[2], rest: m[3] || "" };
}

/// The target token and the value: the value is the rest of the line, verbatim.
function paletteSplit(rest) {
  const m = /^(\S*)\s*([\s\S]*)$/.exec(rest);
  return { targetTok: m[1], value: m[2].trim() };
}

const paletteStem = (name) => String(name).replace(/\.[^.]*$/, "");

// ------------------------------------------------------------------ what to do

/// The frames a "." names, for a command that acts on photos: the selected frames, plus
/// every frame of a selected stack, exactly as P/X/U do on the grid (applyGridFlag).
function paletteSelectedPaths() {
  const sel = paletteSelection();
  const paths = [...sel.frames];
  if (sel.stacks.length) paths.push(...selectedPhotoPaths()); // the picked photos shown now (#1042)
  return [...new Set(paths)];
}

/// What Enter would do for the line as typed: { error } (shown in the strip, nothing is
/// sent), or { run } with the function that does it, and { rows } for the list under it.
function paletteCompute(text) {
  const p = paletteParse(text);
  const entries = paletteEntries();
  const recent = paletteRecent();
  const cands = p.cmdTok
    ? paletteRankCommands(p.cmdTok, entries, recent)
    : entries.slice().sort((a, b) => Math.min(...a.words.map((w) => recent[w] ?? 1e9)) - Math.min(...b.words.map((w) => recent[w] ?? 1e9)) || a.label.localeCompare(b.label));

  // A word that matches no command well is a search (#695): the library's collections first, then stacks and photos,
  // above the weak command matches. A command that matches well still wins, so "/pick ." picks. With a space after it (#1111, "/mud puddle") the whole
  // text is the search, as a phrase and as words; a command that matches well still takes the rest as its argument.
  const strong = cands.some((e) => [...e.words, e.command || ""].some((n) => paletteScore(p.cmdTok, n) >= 2));
  const wholeSearch = p.spaced && p.cmdTok.length >= 2 && !strong;
  if (!p.spaced || wholeSearch) {
    palette.lock = null;
    const q = p.cmdTok && p.cmdTok.length >= 2 && !strong ? (p.spaced ? `${p.cmdTok} ${p.rest}`.trim().replace(/\s+/g, " ") : p.cmdTok) : "";
    if (wholeSearch) (p.spaced = false), (p.rest = ""); // the text is one search now: nothing after it is an argument
    const cmdRows = cands.slice(0, palette.expanded.has("commands") ? cands.length : PALETTE_ROWS).map((entry) => ({ kind: "command", entry, label: entry.view === "border" ? borderSettingsSummary() : entry.view === "background" ? `${backgroundSummary()} (/bg #RRGGBB or reset)` : entry.label, hint: paletteUsage(entry) }));
    if (cands.length > PALETTE_ROWS && !palette.expanded.has("commands")) cmdRows.push({ kind: "more", id: "commands", label: `+${cands.length - PALETTE_ROWS} more` });
    if (q) {
      const here = paletteMatchPhotos(q, paletteTargets(true), paletteTagsOf);
      const search = paletteSearchRows(q, { divider: false, here });
      const rows = [...search.rows, ...cmdRows];
      const at = rows[palette.sel];
      const first = cands[0];
      const plan = at && at.kind === "else"
        ? { run: () => paletteElseRun(at.hit, q), what: "search", word: "search" }
        : at && at.kind === "photo"
        ? { run: () => paletteOpenPhoto(at.frame.path), what: "search", word: "search" }
        : at && at.kind === "command"
        ? paletteStageB(at.entry, "", p).plan
        : first && !search.found
        ? paletteStageB(first, "", p).plan
        : { error: `no command matches "${q}"` };
      return { p, rows, plan, entry: at && at.kind === "command" ? at.entry : first, stage: "command", marks: here.map((f) => f.path), implicitQ: q };
    }
    const lead = p.cmdTok ? [] : paletteWelcomeRows();
    const rows = [...lead, ...cmdRows];
    if (!cands.length) rows.push({ kind: "note", label: `no command matches "${p.cmdTok}"` });
    // Welcome: the highlighted row may be a collection, and Enter opens it
    const at = lead.length ? rows[palette.sel] : null;
    if (at && at.kind === "else") return { p, rows, plan: { run: () => paletteGoElsewhere(at.hit, ""), what: "open", word: "open" }, entry: null, stage: "command", marks: [] };
    const first = lead.length ? (at && at.kind === "command" ? at.entry : cands[0]) : cands[Math.min(palette.sel, cands.length - 1)];
    const plan = first ? paletteStageB(first, "", p).plan : { error: `no command matches "${p.cmdTok}"` };
    return { p, rows, plan, entry: first, stage: "command", marks: [] };
  }

  if (!palette.lock || palette.lock.tok !== p.cmdTok) {
    palette.lock = { tok: p.cmdTok, entry: cands[Math.min(palette.sel, cands.length - 1)] };
  }
  const entry = palette.lock.entry;
  if (!entry) return { p, rows: [{ kind: "note", label: `no command matches "${p.cmdTok}"` }], plan: { error: `no command matches "${p.cmdTok}"` }, stage: "target", marks: [] };
  return paletteStageB(entry, p.rest, p, true);
}

/// "pick <photo | .>", the usage hint shown beside a command.
function paletteUsage(e) {
  const w = e.words[0];
  const target = e.takes === "photos" || e.takes === "photo" ? " <photo | .>" : e.takes === "stack" ? " ." : "";
  const value = e.value === "flag" ? " <pick | keep | reject | clear>" : e.value === "text" ? " <text>" : e.value === "flags" ? " [pick kept undecided reject | pkur]" : "";
  return `/${w}${target}${value}`;
}

function paletteSelectionRow() {
  const sel = paletteSelection();
  const n = sel.frames.length;
  const s = sel.stacks.length;
  const bits = [];
  if (s) bits.push(`${s} stack${s === 1 ? "" : "s"}`);
  if (n) bits.push(`${n} photo${n === 1 ? "" : "s"}`);
  return { kind: "selection", label: bits.length ? `the selection: ${bits.join(" and ")}` : "the selection: nothing selected" };
}

/// Where a photo is, for its row (#929), the first that applies: "this image" (shown now in full-view or the stack's preview-view), "in this stack"
/// (a stack is open and holds it), "in this collection"; "" for a photo of another collection (its row names that one).
function palettePlace(path, collection) {
  const k = pathKey(path);
  const shown = fullViewIsOpen() && fullView && fullView.frames[fullView.index] ? fullView.frames[fullView.index].path : previewViewIsOpen() && previewView ? previewView.path : null;
  if (shown && pathKey(shown) === k) return "this image";
  const open = paletteOpenStack();
  if (open && open.frames.some((f) => pathKey(f.path) === k)) return "in this stack";
  if (openCollection && (collection === undefined || pathKey(collection) === pathKey(openCollection.path)) && groupings.some((g) => g.frames.some((f) => pathKey(f.path) === k))) return "in this collection";
  return "";
}

/// Enter or a click on a photo of this collection: "this image" closes the palette and stays; any other goes to it.
function paletteOpenPhoto(path) {
  if (palettePlace(path) === "this image") return true;
  return paletteGoTo(path);
}

/// What Enter does on an "elsewhere" row: a photo that is in the open collection goes to it where it is; any other opens its collection.
function paletteElseRun(hit, q) {
  if (hit.kind === "photo" && hit.path && palettePlace(hit.path, hit.collection)) return paletteOpenPhoto(hit.path);
  return paletteGoElsewhere(hit, q);
}

function palettePhotoRows(frames, max = PALETTE_ROWS) {
  const open = palette.expanded.has("photos");
  const rows = frames.slice(0, open ? frames.length : max).map((f) => ({ kind: "photo", frame: f, label: `${f.filename} · ${palettePlace(f.path) || "in this collection"}` }));
  if (frames.length > max && !open) rows.push({ kind: "more", id: "photos", label: `+${frames.length - max} more` });
  return rows;
}

/// What a search shows for `q` (#1186): the pictures first, one grid of squares (collections, stacks, then photos: the ones of this collection found
/// by name, `here`, then those elsewhere, then the look-alikes; a photo found two ways is one square), then what has no picture (the notes, hits in
/// Locked collections, the Sensitive banner). `found` = something from the library is among them.
function paletteSearchRows(q, { divider = true, here = [] } = {}) {
  const taken = new Set(here.map((f) => pathKey(f.path)));
  const elseHits = palette.else.hits.filter((h) => !(h.kind === "photo" && h.path && taken.has(pathKey(h.path))));
  const arrived = palette.else.q === q;
  const hits = arrived ? elseHits : [];
  // one with its facts has a picture (#754, #943); one in a Sensitive or Locked collection is text (#707)
  const pictured = (h) => !!h.facts && !h.sensitive && !h.locked;
  // exact hits before loose (typo) ones, then collections, stacks, photos
  const order = { collection: 0, stack: 1, photo: 2 };
  const split = splitSensitiveHits(hits); // hits in Sensitive collections wait behind "Other Results" (#707)
  const sorted = split.plain.slice().sort((a, b) => (a.fuzzy ? 1 : 0) - (b.fuzzy ? 1 : 0) || (order[a.kind] ?? 3) - (order[b.kind] ?? 3));
  const cell = (h) => ({ kind: "else", cell: h.kind, hit: h, label: h.name });
  const found = sorted.filter(pictured);
  for (const h of found) if (h.kind === "photo" && h.path) taken.add(pathKey(h.path));
  const cells = [
    ...found.filter((h) => h.kind !== "photo").map(cell),
    ...here.map((f) => ({ kind: "photo", cell: "photo", frame: f, label: `${f.filename} \u00b7 ${palettePlace(f.path) || "in this collection"}` })),
    ...found.filter((h) => h.kind === "photo").map(cell),
    ...paletteLookHits(q).filter((h) => !h.path || !taken.has(pathKey(h.path))).map((h) => ({ kind: "else", cell: "photo", look: true, hit: h, label: h.name })),
  ];
  const open = palette.expanded.has("cells");
  const rows = cells.slice(0, open ? cells.length : PALETTE_TILES);
  if (cells.length > PALETTE_TILES && !open) rows.push({ kind: "more", id: "cells", label: `+${cells.length - PALETTE_TILES} more results` });
  const out = { rows, found: cells.some((r) => r.kind === "else") };
  // Still waiting for the library: say so, instead of letting a quiet list read as "nothing found" (#696).
  if (!arrived) {
    if (q && !here.length) rows.push({ kind: "note", label: `Nothing in this collection; searching the rest of your library\u2026`, spin: true });
    return out;
  }
  out.found = true;
  const heading = divider && !cells.length ? [{ kind: "divider", label: "elsewhere in the library" }] : [];
  if (!hits.length) {
    if (!cells.some((r) => r.look)) rows.push(...heading, { kind: "note", label: here.length ? "nothing elsewhere" : `Nothing in your library matches "${q}"` });
    return out;
  }
  if (!hits.some((h) => !h.sensitive)) {
    rows.push(...heading, ...sensitiveResultRows(hits.filter((h) => h.sensitive), palette.expanded.has("sensitive-results")));
    return out;
  }
  const groups = new Map();
  for (const h of sorted) {
    if (pictured(h)) continue;
    if (!groups.has(h.collection)) groups.set(h.collection, []);
    groups.get(h.collection).push(h);
  }
  const where = (h) => h.collection_leaf || Places.leaf(h.collection);
  const plain = (h) => (h.kind === "photo" ? `${h.name} \u00b7 ${(h.path && palettePlace(h.path, h.collection)) || where(h)}` : h.kind === "stack" ? `${h.name} (stack \u00b7 ${where(h)})` : `${h.name} (collection)`);
  const label = (h) => (h.fuzzy ? "~ " : "") + plain(h); // a loose match says so
  const shown = [];
  for (const group of groups.values()) {
    const id = `else:${group[0].collection}`;
    const all = palette.expanded.has(id);
    for (const h of group.slice(0, all ? group.length : 3)) shown.push({ kind: "else", hit: h, label: label(h) });
    if (group.length > 3 && !all) shown.push({ kind: "more", id, label: `+${group.length - 3} more in ${where(group[0])}` });
  }
  const sens = sensitiveResultRows(split.sensitive, palette.expanded.has("sensitive-results"));
  rows.push(...(shown.length ? heading : []), ...(palette.expanded.size ? shown : shown.slice(0, PALETTE_ROWS)), ...sens);
  return out;
}

/// The photos that look like `q` (#790 step 2): up to six, best first. Nothing when the model is not installed, the answer is not for this text,
/// or it found none; a photo in a Sensitive or Locked collection is left out (it has its banner).
function paletteLookHits(q) {
  const w = palette.words;
  if (!w.avail || !q || w.q !== q) return [];
  return w.hits.filter((h) => !h.sensitive && !h.locked).slice(0, 6);
}

/// Stop the word search that was asked for (#1196): a blank phrase asks for nothing and ends the older job.
function paletteWordsStop() {
  if (!palette.words.running) return;
  palette.words.running = false;
  invoke("library_words_search", { text: "", scope: null, limit: 1 }).catch(() => {});
}

/// Ask for the photos that look like `q` once the library search is asked (`seq` is that search's number: an answer for an older one is dropped).
function paletteWordsAsk(q, seq) {
  const go = () =>
    ((palette.words.running = true), invoke("library_words_search", { text: q, scope: null, limit: 12 }))
      .then((hits) => {
        if (!palette.open || palette.else.seq !== seq) return;
        palette.words = { ...palette.words, q, hits: Array.isArray(hits) ? hits : [] };
        paletteDraw();
      })
      .catch(() => {})
      .finally(() => {
        if (palette.else.seq === seq) palette.words.running = false;
      });
  if (palette.words.avail === null) {
    invoke("library_words_available")
      .then((on) => {
        palette.words.avail = !!on;
        if (on) go();
      })
      .catch(() => {
        palette.words.avail = false;
      });
  } else if (palette.words.avail) go();
}

/// "1,797" and "1 photo": a count with its word.
const paletteCount = (n, word) => `${Number(n).toLocaleString("en-US")} ${word}${Number(n) === 1 ? "" : "s"}`;

/// The two lines on a square and its tooltip (#1186). A collection says its count; a stack its count and collection; a photo found by name its
/// file name and where it is (#929), a look-alike its collection.
function paletteCellText(row) {
  const day = (at) => (at ? new Date(at * 1000).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" }) : "");
  if (row.frame) {
    const at = palettePlace(row.frame.path) || "in this collection";
    const coll = openCollection ? openCollection.name || Places.leaf(openCollection.path) : "";
    return { title: row.frame.filename, line: at, tip: [row.frame.filename, coll].filter(Boolean).join(" \u00b7 ") };
  }
  const h = row.hit;
  const f = h.facts || {};
  const coll = h.collection_leaf || Places.leaf(h.collection);
  const loose = h.fuzzy ? "~ " : "";
  if (h.kind === "collection") return { title: loose + h.name, line: f.photos ? paletteCount(f.photos, "photo") : "not opened yet", tip: [h.name, day(f.first_at)].filter(Boolean).join(" \u00b7 ") };
  if (h.kind === "stack") return { title: loose + h.name, line: `${paletteCount(f.photos || 0, "photo")} \u00b7 ${coll}`, tip: [h.name, coll, day(f.first_at)].filter(Boolean).join(" \u00b7 ") };
  const tip = [h.name, coll, day(f.first_at)].filter(Boolean).join(" \u00b7 ");
  if (row.look) return { title: coll, line: "", tip };
  return { title: loose + h.name, line: (h.path && palettePlace(h.path, h.collection)) || coll, tip };
}

/// A square's pictures, the top one first: a collection's cover and up to three more (asked for by paletteFillPrints), a stack's first members,
/// a photo itself. All are stored thumbnails; a face crop, where one is stored, is put on by main.js's watch of the palette.
function paletteCellPictures(row) {
  if (row.frame) return [row.frame.path];
  const h = row.hit;
  const cover = h.facts && h.facts.cover;
  if (h.kind === "stack" && h.member_paths && h.member_paths.length) return h.member_paths.slice(0, 4);
  if (h.kind === "photo") return [h.path || cover].filter(Boolean);
  if (h.kind === "stack") return [h.member_path || cover].filter(Boolean);
  const under = h.facts && h.facts.photos > 1 ? (palette.prints.get(h.collection) || []).filter((p) => pathKey(p) !== pathKey(cover || "")) : [];
  return [cover, ...under].filter(Boolean).slice(0, 4);
}

function paletteCellHtml(row) {
  const t = paletteCellText(row);
  const pictures = paletteCellPictures(row);
  const n = Math.max(1, pictures.length);
  // the top sheet sits square; a stack's others lean as its cards do in a collection (scatterAngles)
  const angles = row.cell === "stack" ? scatterAngles(strHash(`${row.hit.collection}/${row.hit.name}`), n).reverse() : [];
  const text = `<span class="pc-text"><b>${esc(t.title)}</b>${t.line ? `<i>${esc(t.line)}</i>` : ""}</span>`;
  let sheets = "";
  for (let k = n - 1; k >= 0; k--) {
    const img = pictures[k] ? `<img alt="" draggable="false" src="${esc(thumbSrc(pictures[k]))}">` : "";
    const lean = angles[k] ? `;transform:rotate(${angles[k].toFixed(1)}deg)` : "";
    sheets += `<span class="pc-sheet" style="--k:${k}${lean}">${img}${k === 0 ? text : ""}</span>`;
  }
  return `<span class="pc-box" style="--n:${n}">${sheets}</span>`;
}

/// Ask once for the pictures under the collection squares on screen; the answer redraws the list.
function paletteFillPrints(rows) {
  const paths = rows.filter((r) => r.cell === "collection" && !r.hit.locked && r.hit.facts && r.hit.facts.photos > 1 && !palette.prints.has(r.hit.collection)).map((r) => r.hit.collection);
  if (!paths.length) return;
  const prints = palette.prints;
  for (const p of paths) prints.set(p, []); // asked: the cover stands alone until the answer
  invoke("library_prints", { paths })
    .then((got) => {
      for (const p of paths) prints.set(p, (got && got[p]) || []);
      if (palette.open && palette.prints === prints) paletteDraw();
    })
    .catch((e) => slog(`palette: library_prints failed: ${e}`, "warn"));
}

/// The tags of a photo in view, lower case; none until the lookup has answered.
function paletteTagsOf(f) {
  return palette.tags.map.get(pathKey(f.path)) || [];
}

/// Ask for the tags of the photos in view when a search starts, once for the same set of photos (#691). The answer
/// redraws the list, so a search for "bird" finds a photo tagged bird, by the analysis or by hand.
function paletteEnsureTags() {
  const paths = paletteTargets(true).map((f) => f.path);
  const key = `${paths.length}|${paths[0] || ""}|${paths[paths.length - 1] || ""}`;
  if (palette.tags.key === key || !paths.length) return;
  palette.tags = { key, map: new Map() };
  Bus.request("photo.tags.list", { paths })
    .then((r) => r.tags)
    .then((m) => {
      if (palette.tags.key !== key) return;
      palette.tags.map = new Map(Object.entries(m || {}).map(([p, t]) => [pathKey(p), t]));
      if (palette.open) paletteDraw();
    })
    .catch(() => {});
}

if (window.Bus) {
  // A correction (the card, /tag, Claude, an undo) changes what a photo is tagged: ask again next time.
  window.Bus.on("photo.tag.changed", () => {
    palette.tags = { key: null, map: new Map() };
  });
}

/// Restart the pause when the search text changes; when it is over, ask the catalog. Called as
/// you type, never on a redraw, so moving the highlight does not restart it.
function paletteWatch() {
  const c = palette.view;
  const q = c && c.implicitQ ? c.implicitQ : c && c.entry && c.entry.view === "search" ? c.p.rest.trim() : "";
  const wait = c && c.implicitQ ? palette.searchImplicitAfterMs : palette.searchWideAfterMs;
  if (q) paletteEnsureTags();
  if (palette.else.q === q || (palette.else.pending === q && q)) return;
  clearTimeout(palette.else.timer);
  palette.else = { q: null, hits: [], timer: 0, seq: palette.else.seq + 1, pending: q };
  paletteWordsStop();
  palette.words = { ...palette.words, q: null, hits: [] };
  if (!q || !palette.open) return;
  const seq = palette.else.seq;
  palette.else.timer = setTimeout(() => {
    invoke("library_search", { text: q, limit: 40 })
      .then((hits) => {
        if (!palette.open || palette.else.seq !== seq) return;
        palette.else = { q, hits: Array.isArray(hits) ? hits : [], timer: 0, seq, pending: q };
        paletteDraw();
      })
      .catch(() => {});
    paletteWordsAsk(q, seq);
  }, wait);
}

/// The second stage: a command is chosen and `rest` is the target and the value.
function paletteStageB(entry, rest, p, spaced = false) {
  const need = (msg) => ({ error: msg });
  const word = entry.words[0];

  // ---- view words: no target, the rest of the line is the value ----------
  if (entry.view === "search") {
    const q = rest.trim();
    const hits = q ? paletteMatchPhotos(q, paletteTargets(true), paletteTagsOf) : [];
    const marks = hits.map((f) => f.path);
    // Nothing here: wait for the library before saying so (#696), and once its results show, the line is gone.
    const rows = q ? paletteSearchRows(q, { here: hits }).rows : [{ kind: "note", label: "type part of a filename or a tag" }];
    const at = rows[palette.sel];
    const plan = at && at.kind === "else"
      ? { run: () => paletteElseRun(at.hit, q), what: "search", word }
      : !q
      ? need("type part of a filename")
      : !hits.length
      ? need(`no photo here matches "${q}"`)
      : { run: () => paletteOpenPhoto((at && at.frame ? at.frame : hits[0]).path), what: "search", word };
    return { p, rows, plan, entry, stage: "target", marks };
  }
  if (entry.view === "back") {
    const extra = rest.trim();
    return {
      p,
      rows: [{ kind: "note", label: "go back one level, as Esc and the mouse's side button do" }],
      plan: extra ? need("back takes nothing after it") : { run: () => goBack(), what: "back", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "removeSpotsTool") {
    // /remove spots (#1049, #913): the Remove tool on the open photo: a view word, it sends no row
    const ok = onScreen("develop") && !!currentDevelopPath;
    return {
      p,
      rows: [{ kind: "note", label: ok ? "open the Remove tool on this photo" : "open a photo in Develop first" }],
      plan: ok ? { run: () => openRemoveTool(), what: "Remove spots", word } : need("open a photo in Develop first"),
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "downloadsPage") {
    // /downloads (#1194): Settings at the Downloads page
    return {
      p,
      rows: [{ kind: "note", label: "open Settings > Downloads" }],
      plan: rest.trim() ? need("downloads takes nothing after it") : { run: () => openSettings("downloads"), what: "Downloads", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "previewView") {
    const g = paletteOpenStack();
    const ok = onScreen("library") && !!g;
    return {
      p,
      rows: [{ kind: "note", label: ok ? "show the focused photo beside the stack" : "open a stack first" }],
      plan: ok ? { run: () => previewViewOpen(paletteFullTarget(g), g), what: "preview-view", word } : need("open a stack first"),
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "previewClose") {
    const ok = onScreen("library") && previewViewIsOpen();
    return {
      p,
      rows: [{ kind: "note", label: ok ? "close preview-view, the drawer stays" : "open preview-view first" }],
      plan: ok ? { run: () => previewViewClose(), what: "close preview-view", word } : need("open preview-view first"),
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "full") {
    const g = paletteOpenStack();
    const ok = onScreen("library") && !!g;
    return {
      p,
      rows: [{ kind: "note", label: ok ? "the focused photo of the open stack, at full size" : "open a stack first" }],
      plan: ok ? { run: () => fullViewOpen(paletteFullTarget(g), g), what: "full-view", word } : need("open a stack first"),
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "gantt") {
    const extra = rest.trim();
    const on = SL.getState().view.gantt.open;
    return {
      p,
      rows: [{ kind: "note", label: on ? "close the live timeline" : "dock the live timeline at the bottom: the last 30 seconds of what Storylight is doing" }],
      plan: extra ? need("gantt takes nothing after it") : { run: () => SL.dispatch({ type: "gantt.open.set", on: !on }), what: on ? "close the timeline" : "open the timeline", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "problemReport") {
    // /problem report (#1089): the card that shows what the report would hold, then saves it where the person chooses
    const extra = rest.trim();
    return {
      p,
      rows: [{ kind: "note", label: "show what a problem report would hold, then save it as a file you attach to an issue (nothing is sent)" }],
      plan: extra ? need("problem report takes nothing after it") : { run: () => problemReport.open(), what: "problem report", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "loadCheck") {
    // /check load (#1158): the repeat load check of the open photo, else the selected or focused one
    const extra = rest.trim();
    const path = onScreen("develop") && currentDevelopPath ? currentDevelopPath : copyPathTargets()[0];
    return {
      p,
      rows: [{ kind: "note", label: path ? "load this photo many times and count wrong pixels" : "open or select a photo first" }],
      plan: extra ? need("check load takes nothing after it") : !path ? need("open or select a photo first") : { run: () => loadCheck.open(path), what: "load check", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "copyPath") {
    // /copy path (#916): the selection's file paths, else the current photo's, one per line
    const extra = rest.trim();
    const paths = copyPathTargets();
    return {
      p,
      rows: [{ kind: "note", label: paths.length ? `copy ${paths.length === 1 ? "the file path" : `${paths.length} file paths`} to the clipboard` : "select a photo first" }],
      plan: extra ? need("copy path takes nothing after it") : !paths.length ? need("select a photo first") : { run: () => copyPathsToClipboard(paths), what: paths.length === 1 ? "copy the file path" : `copy ${paths.length} file paths`, word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "numbers") {
    const extra = rest.trim();
    const on = SL.getState().view.library.numbers;
    return {
      p,
      rows: [{ kind: "note", label: on ? "hide the numbers over the photos" : "show each photo's place in its stack, big and faded, over the photo" }],
      plan: extra ? need("numbers takes nothing after it") : { run: () => SL.dispatch({ type: "library.numbers.set", on: !on }), what: on ? "hide numbers" : "show numbers", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "info") {
    const extra = rest.trim();
    const shown = pvInfoShown();
    const now = pvInfoMode();
    const next = shown || now === "on" ? "off" : "on";
    return {
      p,
      rows: [{ kind: "note", label: next === "off" ? "shut the info drawer in preview-view (kept for next time)" : "open the info drawer over the photo in preview-view (kept for next time)" }],
      plan: extra ? need("info takes nothing after it") : { run: () => pvInfoModeSet(next), what: next === "off" ? "hide details" : "show details", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "winnow") {
    const ok = onScreen("library") && !!paletteOpenStack();
    return {
      p,
      rows: [{ kind: "note", label: ok ? "turn Winnow on or off for the open stack" : "open a stack first" }],
      plan: ok ? { run: () => winnowToggle(), what: "winnow", word } : need("open a stack first"),
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "maskView") {
    const parsed = paletteParseMaskView(rest);
    const here = onScreen("develop");
    const summary = `shown masks: ${renderMasksPanel.view.mode}${renderMasksPanel.view.mode === "heat" ? (renderMasksPanel.view.grey ? ", grey photo" : ", photo in colour") : ""}`;
    return {
      p,
      rows: [{ kind: parsed.error ? "note" : "selection", label: parsed.error ? parsed.error : parsed.show ? summary : parsed.label }],
      plan: parsed.error ? need(parsed.error) : parsed.show ? need("add heat, solid or off") : !here ? need("open a photo in Develop first") : { run: () => setMaskView(parsed.patch), what: "maskview", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "background") {
    const parsed = paletteParseBackground(rest);
    return {
      p,
      rows: [{ kind: parsed.error || parsed.show ? "note" : "selection", label: parsed.error ? parsed.error : parsed.show ? backgroundSummary() : parsed.label }],
      plan: parsed.error ? need(parsed.error) : parsed.show ? need(`${backgroundSummary()}: add a colour (#RRGGBB) or reset`) : { run: () => setBackground(parsed.color), what: "background", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "border") {
    const parsed = paletteParseBorder(rest);
    return {
      p,
      rows: [{ kind: parsed.error ? "note" : "selection", label: parsed.error ? parsed.error : parsed.show ? borderSettingsSummary() : parsed.label }],
      plan: parsed.error
        ? need(parsed.error)
        : parsed.show
        ? need("add flagged, selected or active and 1-4, or wash and 0-60")
        : { run: () => setBorderSetting(parsed.key, parsed.value), what: "border", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.view === "show") {
    const parsed = paletteParseShow(rest);
    const inLibrary = onScreen("library");
    const names = { p: "picked", k: "kept", u: "undecided", r: "rejected" };
    const label = parsed.error ? parsed.error : parsed.letters === "pkur" ? "show everything" : parsed.letters === "" ? "show nothing" : `show only: ${[...parsed.letters].map((c) => names[c]).join(", ")}`;
    return {
      p,
      rows: [{ kind: parsed.error ? "note" : "selection", label }],
      plan: parsed.error ? need(parsed.error) : !inLibrary ? need("open a collection first") : { run: () => setFlagFilter(filterForLetters(parsed.letters)), what: "show", word },
      entry,
      stage: "target",
      marks: [],
    };
  }

  if (entry.command === "develop.remove.run") {
    // /clear spots (#1049): takes every spot off the open photo, the row the agent runs with an empty list (one undo step). With none (as far as the
    // page has read the photo's edit) the word says so and sends nothing.
    const extra = rest.trim();
    const open = typeof currentDevelopPath === "string" ? currentDevelopPath : "";
    const known = open ? peekCache.get(peekKey(open)) : null;
    const none = !!known && known.edit != null && Array.isArray(known.edit.removals) && known.edit.removals.length === 0;
    const err = extra ? "clear spots takes nothing after it" : !open ? "open a photo in Develop first" : none ? "This photo has no spots removed" : "";
    return {
      p,
      rows: [{ kind: "note", label: err || "take every spot off the open photo (one undo step)" }],
      plan: err ? need(err) : { run: () => clearOpenSpots(), what: "Clear spots", word },
      entry,
      stage: "target",
      marks: [],
    };
  }
  if (entry.command === "collection.remove") {
    // /remove collection (#1049): the open collection leaves Storylight's list. It asks first, as the agent's tool does; its photos stay on disk and
    // Ctrl+Z brings it back (one step in the library history).
    const extra = rest.trim();
    const name = openCollection ? openCollection.name : "";
    return {
      p,
      rows: [{ kind: "note", label: openCollection ? `remove "${name}" from Storylight: asks first, its photos stay on disk` : "open a collection first" }],
      plan: extra ? need("remove collection takes nothing after it") : !openCollection ? need("open a collection first") : { run: () => removeOpenCollection(), what: `Remove collection ${name}: asks first`, word },
      entry,
      stage: "target",
      marks: [],
    };
  }

  // ---- registry words ----------------------------------------------------
  if (entry.takes === "none") {
    const extra = rest.trim();
    return {
      p,
      rows: [{ kind: "note", label: entry.label }],
      plan: extra ? need(`${word} takes nothing after it`) : { topic: entry.command, payload: { ...entry.params }, what: entry.label, word },
      entry,
      stage: "target",
      marks: [],
    };
  }

  // /rescore 1.24 scores what the selection or the focused photo is; /rescore . 1.24 says so with the dot (#710).
  if (entry.command === "photo.score.set" && rest.trim().split(/\s+/).filter(Boolean).length === 1) rest = ". " + rest.trim();
  // /smooth backdrop <photo | .> [strength] is the same word as /backdrop <photo | .> [strength] (#908)
  if (entry.command === "develop.backdrop.smooth.run" && p && String(p.cmdTok || "").toLowerCase() === "smooth") rest = rest.replace(/^\s*backdrop\b\s*/i, "");
  const { targetTok, value } = paletteSplit(rest);
  if ((!targetTok || targetTok === ".") && entry.command === "develop.look.run") {
    // /match with no photo named (or ".", which names nothing): the pick step, the collection's photos to choose from (#1049)
    const pool = groupings.flatMap((g) => g.frames.map((f) => ({ filename: f.filename, path: f.path }))).slice(0, 8);
    return { p, rows: [{ kind: "note", label: "Pick the photo to match" }, ...palettePhotoRows(pool)], plan: need("Pick the photo to match"), entry, stage: "target", marks: [] };
  }
  if (!targetTok) {
    const hint = entry.command === "photo.score.set" ? `${word} what? ${word} 1.24 scores the selection 0 to 4.3, ${word} auto clears it` : entry.takes === "stack" ? `${word} what? "." names the open or selected stack` : `${word} what? Name a photo, or "." for the selection`;
    return { p, rows: [{ kind: "note", label: hint }, ...(entry.takes === "stack" ? [] : [paletteSelectionRow()])], plan: need(hint), entry, stage: "target", marks: [] };
  }

  if (entry.command === "develop.look.run") {
    // /match <photo> [0-100] (#1049): the open photo takes the look of <photo> (the same row the agent runs: the Light and Colour sliders, one undo
    // step), at the strength given (all of it when none). In Develop the palette's photos are the open one only, so the photo to look like is
    // named from the whole open collection. It must be named: there is no "." to match.
    const pool = groupings.flatMap((g) => g.frames.map((f) => ({ filename: f.filename, path: f.path })));
    const one = paletteOnePhoto(targetTok, pool);
    const open = typeof currentDevelopPath === "string" ? currentDevelopPath : "";
    let plan;
    if (one.error) plan = need(one.error);
    else if (!open) plan = need("open a photo in Develop first");
    else if (pathKey(open) === pathKey(one.frame.path)) plan = need("that is the open photo: name another one");
    else {
      // after the photo: "light" or "colour" (only that group, #1095) and/or how much, 0 to 100, in either order
      const parts = String(value || "").trim().split(/\s+/).filter(Boolean);
      const wordOnly = parts.filter((x) => /^(light|colou?r)$/i.test(x));
      const nums = parts.filter((x) => !/^(light|colou?r)$/i.test(x));
      const given = nums.join(" ");
      const strength = given === "" ? null : Number(given);
      const only = wordOnly.length ? (/^light$/i.test(wordOnly[0]) ? "light" : "colour") : null;
      if (wordOnly.length > 1 || (given !== "" && !(Number.isFinite(strength) && strength >= 0 && strength <= 100))) plan = need(`${word} takes a photo, then optionally light or colour, then how much, 0 to 100`);
      else plan = { topic: "develop.look.run", payload: { from: one.frame.path, paths: [open], ...(strength === null ? {} : { strength }), ...(only ? { only } : {}), actor: "user" }, what: `Match the ${only ? only + " " : ""}look of ${one.frame.filename}`, word };
    }
    return { p, rows: palettePhotoRows(paletteMatchPhotos(targetTok, pool)), plan, entry, stage: "target", marks: one.frame ? [one.frame.path] : [] };
  }

  if (entry.command === "develop.wb.match.run") {
    // /matchwb <photo | .> (#1095): the open photo's last eyedropper spot is the reference; the named photo (from the whole open collection, like /match) or
    // the selection takes its colour at the same place: Temp and Tint only, one undo step. Without a pick on this photo it says to pick one.
    const pool = groupings.flatMap((g) => g.frames.map((f) => ({ filename: f.filename, path: f.path })));
    const dot = targetTok === ".";
    const one = dot ? null : paletteOnePhoto(targetTok, pool);
    let paths = [];
    let plan;
    if (dot) {
      paths = paletteSelectedPaths();
      if (!paths.length) plan = need("nothing is selected");
    } else if (one.error) plan = need(one.error);
    else paths = [one.frame.path];
    if (!plan) {
      const open = typeof currentDevelopPath === "string" ? currentDevelopPath : "";
      const pick = wbPick && open && pathKey(wbPick.path) === pathKey(open) ? wbPick : null;
      paths = paths.filter((q) => pathKey(q) !== pathKey(open));
      if (!pick) plan = need("pick the spot on this photo with the eyedropper first");
      else if (!paths.length) plan = need("name another photo: that one is the open photo");
      else if (value) plan = need(`${word} takes a photo or ".", nothing after it`);
      else plan = { topic: "develop.wb.match.run", payload: { from: pick.path, x: pick.x, y: pick.y, paths, actor: "user" }, what: `Match white balance of ${paths.length} photo${paths.length === 1 ? "" : "s"} to the spot`, word };
    }
    return { p, rows: dot ? [paletteSelectionRow()] : palettePhotoRows(paletteMatchPhotos(targetTok, pool)), plan, entry, stage: "target", marks: one && one.frame ? [one.frame.path] : [] };
  }

  const frames = paletteTargets();
  const dot = targetTok === ".";
  const matches = dot ? [] : paletteMatchPhotos(targetTok, frames);
  const rows = dot ? [paletteSelectionRow()] : palettePhotoRows(matches);
  if (!dot && !matches.length) rows.push({ kind: "note", label: `no photo here matches "${targetTok}"` });
  const one = dot ? null : paletteOnePhoto(targetTok, frames);
  const marks = dot ? [] : one && one.frame ? [one.frame.path] : [];

  let plan;
  if (entry.command === "photo.flag.set") {
    // The target first: a line that names no photo is refused for that, whatever follows it.
    let paths;
    if (dot) {
      paths = paletteSelectedPaths();
      if (!paths.length) plan = need("nothing is selected");
    } else if (one.error) plan = need(one.error);
    else paths = [one.frame.path];
    if (!plan) {
      let flag;
      if (entry.params.flag !== undefined) {
        flag = entry.params.flag;
        if (value) plan = need(`${word} takes a photo or ".", nothing after it`);
      } else {
        const v = paletteFlagValue(value);
        if (!v) {
          plan = need(`${word} what? pick, keep, reject or clear`);
          rows.push(...[["pick", "pick"], ["keep", "keep"], ["reject", "reject"], ["clear", "clear the flag"]].map(([w, l]) => ({ kind: "note", label: `${word} ${dot ? "." : targetTok} ${w}: ${l}` })));
        } else flag = v.flag;
      }
      if (!plan) {
        const verb = flag === "pick" ? "Pick" : flag === "keep" ? "Keep" : flag === "reject" ? "Reject" : "Clear the flag on";
        const n = unitCount(paths.map((path) => ({ path })));
        plan = { topic: "photo.flag.set", payload: { paths, flag }, what: `${verb} ${n} photo${n === 1 ? "" : "s"}`, word };
      }
    }
  } else if (entry.command === "develop.backdrop.smooth.run") {
    // /backdrop <photo | .> [0-100]: the Smooth backdrop mask (#908) on that photo or the selection, Smooth at the number (60 when none), as one step.
    let paths;
    if (dot) {
      paths = paletteSelectedPaths();
      if (!paths.length) plan = need("nothing is selected");
    } else if (one.error) plan = need(one.error);
    else paths = [one.frame.path];
    if (!plan) {
      const given = String(value || "").trim();
      const strength = given === "" ? null : Number(given);
      if (given !== "" && !(Number.isFinite(strength) && strength >= 0 && strength <= 100)) plan = need(`${word} takes a photo or ".", then optionally Smooth's strength, 0 to 100`);
      else plan = { topic: "develop.backdrop.smooth.run", payload: { paths, ...(strength === null ? {} : { strength }), actor: "user" }, what: `${SMOOTH_BACKDROP_LABEL} on ${paths.length} photo${paths.length === 1 ? "" : "s"}`, word };
    }
  } else if (entry.command === "develop.vibe.run") {
    // /vibe <photo | .> <name>: a saved look (#649) on that photo or the selection, as one step.
    let paths;
    if (dot) {
      paths = paletteSelectedPaths();
      if (!paths.length) plan = need("nothing is selected");
    } else if (one.error) plan = need(one.error);
    else paths = [one.frame.path];
    if (!plan) {
      const names = vibeList.map((p) => p.name);
      const hit = value ? vibeList.find((p) => p.name.toLowerCase() === value.toLowerCase()) : null;
      if (!value) {
        plan = need(`${word} what? ${names.length ? names.join(", ") : "no vibes are saved yet (Develop > Vibes)"}`);
        rows.push(...names.map((n) => ({ kind: "note", label: `${word} ${dot ? "." : targetTok} ${n}` })));
      } else if (!hit) plan = need(`no vibe called "${value}"${names.length ? `: ${names.join(", ")}` : ""}`);
      else plan = { topic: "develop.vibe.run", payload: { name: hit.name, paths, actor: "user" }, what: `Apply the vibe ${hit.name} to ${paths.length} photo${paths.length === 1 ? "" : "s"}`, word };
    }
  } else if (entry.command === "photo.score.set") {
    // /rescore <n>, /rescore <photo | .> <n>, /rescore auto: score by hand (#710), one undo step. A value outside 0 to 4.3, or
    // not a number, is refused here, with the range, and nothing changes.
    let paths;
    if (dot) {
      paths = paletteSelectedPaths();
      if (!paths.length) plan = need("nothing is selected");
    } else if (one.error) plan = need(one.error);
    else paths = [one.frame.path];
    if (!plan) {
      const r = parseScoreWord(value);
      if (r.error) plan = need(`${word}: ${r.error}`);
      else {
        const n = paths.length;
        plan = {
          topic: "photo.score.set",
          payload: { paths, score: r.score, actor: "user" },
          what: r.score == null ? `Clear the score of ${n} photo${n === 1 ? "" : "s"}` : `Score ${n} photo${n === 1 ? "" : "s"} ${scoreText(r.score)}`,
          word,
        };
      }
    }
  } else if (entry.command === "photo.shortlist.set") {
    // /shortlist <photo | .>: the rule of the S key (#839): take them off when every one is on the shortlist, else put them on. One undo step.
    let paths;
    if (dot) {
      paths = paletteSelectedPaths();
      if (!paths.length) plan = need("nothing is selected");
    } else if (one.error) plan = need(one.error);
    else paths = [one.frame.path];
    if (!plan && value) plan = need(`${word} takes a photo or ".", nothing after it`);
    if (!plan) {
      const on = shortlistToggled(paths);
      const n = paths.length;
      plan = { topic: "photo.shortlist.set", payload: { paths, on, actor: "user" }, what: `${on ? "Add" : "Remove"} ${n} photo${n === 1 ? "" : "s"} ${on ? "to" : "from"} the shortlist`, word };
    }
  } else if (entry.command === "photo.caption.set") {
    // /caption <photo | .> <text>: a line about the photo (#529), one undo step; no text clears the caption.
    let paths;
    if (dot) {
      paths = paletteSelectedPaths();
      if (!paths.length) plan = need("nothing is selected");
    } else if (one.error) plan = need(one.error);
    else paths = [one.frame.path];
    if (!plan) {
      const n = paths.length;
      const photos = `${n} photo${n === 1 ? "" : "s"}`;
      plan = {
        topic: "photo.caption.set",
        payload: { paths, caption: value || null, actor: "user" },
        what: value ? `Caption ${photos} "${value}"` : `Clear the caption of ${photos}`,
        word,
      };
    }
  } else if (entry.command === "photo.tag.set") {
    // /tag <photo | .> <word>, /untag <photo | .> <word>: a hand correction of the tags (#691), one undo step. Several
    // words may be given, separated by commas.
    let paths;
    if (dot) {
      paths = paletteSelectedPaths();
      if (!paths.length) plan = need("nothing is selected");
    } else if (one.error) plan = need(one.error);
    else paths = [one.frame.path];
    if (!plan) {
      const words = (value || "").split(",").map((w) => w.trim()).filter(Boolean);
      const adding = entry.mode !== "remove";
      if (!words.length) plan = need(`${word} what? ${word} ${dot ? "." : targetTok} bird`);
      else {
        const n = paths.length;
        plan = {
          topic: "photo.tag.set",
          payload: { paths, [adding ? "add" : "remove"]: words, actor: "user" },
          what: `${adding ? "Tagged" : "Untagged"} ${n} photo${n === 1 ? "" : "s"} ${words.join(", ")}`,
          word,
        };
      }
    }
  } else if (entry.view === "removeFiles" || entry.view === "deleteFiles") {
    // /remove <photo | .>, /delete <photo | .> (#859): the same flow as the menus: the confirmation dialog asks first, and nothing is sent until yes.
    let paths;
    if (dot) {
      paths = paletteSelectedPaths();
      if (!paths.length) plan = need("nothing is selected");
    } else if (one.error) plan = need(one.error);
    else paths = [one.frame.path];
    if (!plan && value) plan = need(`${word} takes a photo or ".", nothing after it`);
    if (!plan && !openCollection) plan = need("open a collection first");
    if (!plan) {
      const names = paths.map((p) => (frames.find((f) => f.path === p) || { filename: p.split("/").pop() }).filename);
      const del = entry.view === "deleteFiles";
      const n = names.length;
      plan = {
        run: () => (del ? deleteFromDisk : removeFromStorylight)(names, () => {
          selectedGroupings.clear();
          gridAnchor = null;
          if (typeof clearFrameSelection === "function") clearFrameSelection();
        }),
        what: `${del ? "Delete" : "Remove"} ${n} photo${n === 1 ? "" : "s"} ${del ? "from disk" : "from Storylight"}: asks first`,
        word,
      };
    }
  } else if (entry.command === "stack.name.set") {
    const stacks = paletteStacks();
    if (!dot) plan = need(`${word} takes "." (the open or selected stack)`);
    else if (!stacks.length) plan = need("open a stack, or select one, first");
    else if (stacks.length > 1) plan = need(`${stacks.length} stacks are selected: name one at a time`);
    else plan = { topic: "stack.name.set", payload: { key: stacks[0].key, name: value || null, actor: "user" }, what: value ? `Name the stack "${value}"` : "Clear the stack's name", word };
  } else if (entry.command === "stack.cover.set") {
    let frame;
    let err;
    if (dot && value) {
      const r = paletteOnePhoto(value.split(/\s+/)[0], frames);
      if (r.error) err = r.error;
      else frame = r.frame;
    } else if (dot) {
      const sel = paletteSelectedPaths();
      if (sel.length === 1) frame = frames.find((f) => f.path === sel[0]);
      else err = `${word} what? Name the photo: /${word} 5813`;
    } else if (one.error) err = one.error;
    else frame = one.frame;
    if (!err && !openCollection) err = "open a collection first";
    plan = err ? need(err) : { topic: "stack.cover.set", payload: { collection: openCollection.path, cover: frame.path, actor: "user" }, what: `Make ${frame.filename} the cover`, word };
  } else {
    plan = need(`${word} is not wired yet`);
  }
  return { p, rows, plan, entry, stage: "target", marks: dot ? [] : marks };
}

// ------------------------------------------------------------------ drawing

/// The hole in Develop's photo window (#683): the native photo paints above every HTML element, so
/// the strip's rectangle (the line, the status and the list, as they are now) is cut out of it and
/// the page shows through. Sent only when it changed; nothing, or null, when the strip is closed or
/// Develop is not showing.
// loose: the text cut from the palette line, for paste
let paletteCut = "";
function paletteSyncCutout() {
  const el = $("palette");
  const on = palette.open && onScreen("develop") && !el.hidden;
  const r = on ? el.getBoundingClientRect() : null;
  const key = r ? `${r.x},${r.y},${r.width},${r.height}` : "";
  if (key === paletteCut) return;
  paletteCut = key;
  invoke("set_viewport_cutout", r ? { x: r.x, y: r.y, w: r.width, h: r.height } : { x: null, y: null, w: null, h: null }).catch(() => {});
}

function paletteDraw() {
  const input = $("palette-input");
  SL.dispatch({ type: "palette.query.set", query: input.value }); // the line as typed is the store's too
  let c = paletteCompute(input.value);
  // A new first token or target starts the highlight over. The first compute may need the
  // old highlight (it is how the command is chosen when the space is typed), so the line
  // is read again after the reset.
  const key = `${c.p.spaced}|${c.p.cmdTok}|${c.p.spaced ? paletteSplit(c.p.rest).targetTok : ""}`;
  if (key !== palette.lastKey) {
    palette.lastKey = key;
    palette.sel = 0;
    c = paletteCompute(input.value);
  }
  palette.view = c;
  const list = $("palette-list");
  // The squares of a search (#1186) are their own grid, first; the rows without a picture and the commands follow.
  list.classList.toggle("grid", input.value === "");
  list.classList.toggle("pictures", c.rows.some((r) => r.cell));
  list.classList.toggle("expanded", palette.expanded.size > 0);
  let cells = "";
  let lines = "";
  c.rows.forEach((r, i) => {
    const cls = `palette-row ${r.kind}${r.spin ? " spin" : ""}${i === palette.sel && (r.kind === "command" || r.kind === "photo" || r.kind === "else" || r.kind === "more") ? " sel" : ""}`;
    if (r.cell) {
      cells += `<div class="${cls} cell cell-${r.cell}" data-i="${i}" title="${esc(paletteCellText(r).tip)}">${paletteCellHtml(r)}</div>`;
      return;
    }
    const thumb = r.kind === "photo" ? `<img class="palette-thumb" alt="" src="${esc(thumbSrc(r.frame.path))}">` : "";
    const hint = r.hint ? `<span class="palette-hint">${esc(r.hint)}</span>` : "";
    lines += `<div class="${cls}" data-i="${i}">${thumb}<span class="palette-label">${esc(r.label)}</span>${hint}</div>`;
  });
  list.innerHTML = (cells ? `<div class="palette-cells">${cells}</div>` : "") + lines;
  paletteFillPrints(c.rows);
  $("palette-status").textContent = "";
  $("palette-status").classList.remove("error");
  list.querySelector(".palette-row.sel")?.scrollIntoView({ block: "nearest" });
  markTarget(c.marks);
  paletteSyncCutout();
}

/// A "+N more" row opens its group in place (#757): the rows appear where it was, the highlight stays on the first new one,
/// and the input keeps the keyboard.
function paletteExpand(row) {
  if (!row || !row.id) return;
  palette.expanded.add(row.id);
  paletteDraw();
  $("palette-input").focus();
}

function paletteSay(text, isError = true) {
  const el = $("palette-status");
  el.textContent = text;
  el.classList.toggle("error", isError);
  paletteSyncCutout();
}

// ------------------------------------------------------------------ doing

function paletteEnter(keepOpen) {
  const input = $("palette-input");
  const c = paletteCompute(input.value);
  const plan = c.plan;
  if (plan.error) return paletteSay(plan.error);
  if (plan.topic) {
    Bus.request(plan.topic, plan.payload).then(
      () => slog(`palette: ${plan.what}`),
      (e) => {
        slog(`palette: ${plan.what} failed: ${e}`, "error");
        if (typeof showKeyHint === "function") showKeyHint(`${plan.what} failed: ${e}`);
      }
    );
  } else {
    plan.run();
  }
  paletteNoteRun(plan.word);
  if (keepOpen) {
    input.value = "";
    palette.lock = null;
    palette.sel = 0;
    paletteDraw();
    input.focus();
  } else {
    paletteClose();
  }
}

/// Tab: take the highlighted row into the line. A command becomes its word and a space; a
/// photo becomes its name, and the stack it is in opens (only now, never as you type).
function paletteAccept() {
  const input = $("palette-input");
  const c = palette.view || paletteCompute(input.value);
  const row = c.rows[palette.sel];
  if (!row) return;
  if (row.kind === "command") {
    input.value = `${row.entry.words[0]} `;
  } else if (row.kind === "photo") {
    if (c.p.spaced) {
      const { value } = c.entry.view === "search" ? { value: "" } : paletteSplit(c.p.rest);
      const word = c.p.cmdTok;
      input.value = c.entry.view === "search" ? `${word} ${paletteStem(row.frame.filename)}` : `${word} ${paletteStem(row.frame.filename)} ${value}`;
      if (!onScreen("develop") && !paletteOpenStack()) {
        const g = groupings.find((x) => x.frames.some((f) => f.path === row.frame.path));
        if (g && g.frames.length > 1) expandStack(g, document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"] .stack`));
      }
    }
  }
  palette.sel = 0;
  palette.lock = null;
  paletteDraw();
}

/// Top or bottom (section 2): the strip is one element, moved to the edge and given its class.
/// At the bottom the list grows upward from the line, so the best match is nearest it.
function paletteApplyEdge() {
  const el = $("palette");
  const bottom = paletteSetting("edge", "top") === "bottom";
  el.classList.toggle("bottom", bottom);
  el.classList.toggle("top", !bottom);
  if (bottom) {
    if (el.parentElement !== document.body) document.body.appendChild(el);
  } else if (el.parentElement !== $("banners")) {
    $("banners").prepend(el);
  }
}

function paletteOpen() {
  if (palette.open) return $("palette-input").focus();
  paletteApplyEdge();
  palette.open = true;
  palette.returnTo = document.activeElement;
  palette.sel = 0;
  palette.lock = null;
  palette.lastKey = "";
  palette.expanded = new Set();
  palette.prints = new Map();
  palette.inCells = false;
  $("palette").hidden = false;
  $("palette-input").value = "";
  paletteDraw();
  $("palette-input").focus();
  paletteFetchWelcome();
  if (!palette.registry) {
    invoke("command_list")
      .then((list) => {
        if (!Array.isArray(list) || !list.length) return;
        palette.registry = new Map(list.map((c) => [c.id, c]));
        if (palette.open) paletteDraw();
      })
      .catch(() => {});
  }
}

/// On Welcome, ask for the library's collections once per opening of the palette (#831); the answer redraws the list.
function paletteFetchWelcome() {
  palette.welcome = { tiles: null };
  if ((typeof activeViewName === "function" ? activeViewName() : null) !== "home") return;
  invoke("library_collections", { set: "library" })
    .then((list) => {
      if (!palette.open) return;
      palette.welcome = { tiles: paletteWelcomeHits(list) };
      paletteDraw();
    })
    .catch(() => {});
}

/// Open the palette with `text` already typed, as if the user had typed it (a tag chip in Analysis searches by its tag, #182).
function paletteOpenWith(text) {
  paletteOpen();
  const input = $("palette-input");
  input.value = text;
  paletteDraw();
  paletteWatch();
  input.focus();
}

function paletteClose() {
  if (!palette.open) return;
  palette.open = false;
  clearTimeout(palette.else.timer);
  palette.else = { q: null, hits: [], timer: 0, seq: palette.else.seq + 1 };
  paletteWordsStop();
  palette.words = { ...palette.words, q: null, hits: [] };
  $("palette").hidden = true;
  // #1186: a closed palette asks for no more pictures: what is still on its way is dropped, so it holds no place in front of the grid's
  for (const img of $("palette-list").querySelectorAll("img")) img.removeAttribute("src");
  $("palette-list").innerHTML = "";
  paletteSyncCutout();
  markTarget([]);
  const back = palette.returnTo;
  palette.returnTo = null;
  if (back && document.contains(back) && typeof back.focus === "function") back.focus();
  else if (document.activeElement && document.activeElement.blur) document.activeElement.blur();
}

// ------------------------------------------------------------------ keys

window.addEventListener("keydown", (e) => {
  // the palette opens on its keymap key (openPalette, "/" by default; Settings > Keyboard rebinds it, #1092)
  if (e.altKey || e.metaKey || palette.open || keyAction(e) !== "openPalette") return;
  const t = e.target;
  if (t && t.nodeType === 1 && (t.matches("input, textarea, select") || t.isContentEditable)) return;
  if (document.querySelector("dialog[open]")) return;
  // every screen has the palette (#831): Welcome is where you start and want to find something, and the commands that live only
  // here (Write a trace now) must be reachable from anywhere. What a screen has no use for is left out of its list, not of the key.
  const view = typeof activeViewName === "function" ? activeViewName() : null;
  if (!view) return;
  e.preventDefault();
  paletteOpen();
});

// Esc closes the palette wherever focus is, text typed or not, and the screen behind it (Develop's Back, #613) does not
// also hear it (#698). Capture phase, so nothing underneath sees the key first.
window.addEventListener(
  "keydown",
  (e) => {
    if (e.key !== "Escape" || !palette.open || e.isComposing) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    paletteClose();
  },
  true,
);

// A press anywhere outside the strip closes it without running anything, and the click that follows does not reach what
// is under it (a tile select, a stack open): the other overlays do the same (#698).
window.addEventListener(
  "pointerdown",
  (e) => {
    if (!palette.open || (e.target.closest && e.target.closest("#palette"))) return;
    paletteClose();
    e.preventDefault();
    e.stopPropagation();
    const eat = (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      window.removeEventListener("click", eat, true);
    };
    window.addEventListener("click", eat, true);
    setTimeout(() => window.removeEventListener("click", eat, true), 500);
  },
  true,
);

$("palette-input").addEventListener("keydown", (e) => {
  const rows = (palette.view && palette.view.rows) || [];
  const pickable = rows.map((r, i) => (r.kind === "command" || r.kind === "photo" || r.kind === "else" || r.kind === "more" ? i : -1)).filter((i) => i >= 0);
  const list = $("palette-list");
  const pictures = list.classList.contains("pictures");
  const grid = pictures || list.classList.contains("grid");
  const across = list.classList.contains("grid") ? getComputedStyle(list).gridTemplateColumns.split(" ").length : 1;
  const input = e.currentTarget;
  const move = (d) => {
    if (!pickable.length) return;
    const at = pickable.indexOf(palette.sel);
    palette.sel = at < 0 ? pickable[d > 0 ? 0 : pickable.length - 1] : pickable[Math.max(0, Math.min(pickable.length - 1, at + d))];
    paletteDraw();
  };
  // Up and down among squares, lines and commands go to the nearest one above or below, as the eye sees them: a step of `across`
  // places in the list is not a step on the screen (#754).
  const moveVertical = (dir) => {
    const cur = list.querySelector(`.palette-row[data-i="${palette.sel}"]`);
    if (!cur) return move(dir * across);
    // The column you came from is kept while you go up and down (as a text editor keeps its column): down onto a full-width line and
    // up again comes back to the same tile, not to whichever is nearest the middle of the line.
    const cr = cur.getBoundingClientRect();
    if (palette.goalX == null) palette.goalX = (cr.left + cr.right) / 2;
    const cx = palette.goalX;
    let best = null;
    for (const i of pickable) {
      if (i === palette.sel) continue;
      const r = list.querySelector(`.palette-row[data-i="${i}"]`)?.getBoundingClientRect();
      if (!r) continue;
      const gap = dir > 0 ? r.top - cr.bottom : cr.top - r.bottom;
      if (gap < -1) continue;
      const score = [Math.max(0, gap), Math.abs((r.left + r.right) / 2 - cx)];
      if (!best || score[0] < best.score[0] - 1 || (Math.abs(score[0] - best.score[0]) <= 1 && score[1] < best.score[1])) best = { i, score };
    }
    if (best) {
      palette.sel = best.i;
      paletteDraw();
    }
  };
  if (e.key !== "ArrowDown" && e.key !== "ArrowUp") palette.goalX = null; // any other key starts a new column
  switch (e.key) {
    case "Escape":
      e.preventDefault();
      e.stopPropagation();
      return paletteClose();
    case "ArrowDown":
    case "ArrowUp": {
      e.stopPropagation();
      // with Shift or Ctrl every arrow is the text's (#1186, ruled 5166)
      if (e.shiftKey || e.ctrlKey) return void (palette.inCells = false);
      e.preventDefault();
      palette.inCells = true;
      const dir = e.key === "ArrowDown" ? 1 : -1;
      return pictures ? moveVertical(dir) : move(dir * across);
    }
    case "ArrowRight":
    case "ArrowLeft": {
      e.stopPropagation();
      // they move the caret until Up, Down or a Right at the end of the text has gone into the grid (#1186); a list of lines has no sideways
      if (!grid || e.shiftKey || e.ctrlKey) return void (palette.inCells = false);
      const right = e.key === "ArrowRight";
      if (!palette.inCells && !(right && input.selectionStart === input.value.length && input.selectionEnd === input.value.length)) return;
      e.preventDefault();
      // Left on the first one goes back to the text, the caret where it was and the square still highlighted
      if (!right && pickable.indexOf(palette.sel) <= 0) return void (palette.inCells = false);
      palette.inCells = true;
      return move(right ? 1 : -1);
    }
    case "Tab":
      e.preventDefault();
      e.stopPropagation();
      return paletteAccept();
    case "Enter":
      e.preventDefault();
      e.stopPropagation();
      if (rows[palette.sel] && rows[palette.sel].kind === "more") return paletteExpand(rows[palette.sel]);
      return paletteEnter(e.shiftKey);
    default:
      e.stopPropagation(); // the single-letter hotkeys are off while you type here
      if (e.key !== "Shift" && e.key !== "Control") palette.inCells = false; // typing, deleting, Home, End
  }
});

$("palette-input").addEventListener("pointerdown", () => (palette.inCells = false));

$("palette-input").addEventListener("input", () => {
  palette.inCells = false; // a changed line starts in the text
  paletteDraw();
  paletteWatch();
});

$("palette-list").addEventListener("click", (e) => {
  const row = e.target.closest(".palette-row");
  if (!row) return;
  const i = Number(row.dataset.i);
  const r = palette.view && palette.view.rows[i];
  if (r && r.kind === "more") {
    paletteExpand(r);
    return $("palette-input").focus();
  }
  if (!r || (r.kind !== "command" && r.kind !== "photo" && r.kind !== "else")) return;
  palette.sel = i;
  if (r.kind === "else") return paletteEnter(false);
  // a photo in a plain search (no command typed) and in /search goes to it; with a command typed it fills the line (#929: that click did nothing)
  if (r.kind === "photo" && ((palette.view.entry && palette.view.entry.view === "search") || !(palette.view.p && palette.view.p.spaced))) return paletteEnter(false);
  paletteAccept();
  $("palette-input").focus();
});

// The Settings choice (a select in the Settings dialog): applies at once, even while open.
// The strip's size changes with fonts, wrapping and the window; the explicit syncs above cover the rest.
if (typeof ResizeObserver === "function") new ResizeObserver(paletteSyncCutout).observe($("palette"));

const paletteEdgeSelect = $("palette-edge");
if (paletteEdgeSelect) {
  paletteEdgeSelect.value = paletteSetting("edge", "top");
  paletteEdgeSelect.addEventListener("change", () => {
    paletteSetSetting("edge", paletteEdgeSelect.value === "bottom" ? "bottom" : "top");
    paletteApplyEdge();
  });
}
paletteApplyEdge();
