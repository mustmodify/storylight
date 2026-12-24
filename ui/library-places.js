// --- where you were last (#112) ------------------------------------------
// Library state lived in memory only, so a restart always dropped you at the
// root — even three thousand frames into a shoot. The last collection is
// remembered in the catalog and restored the FIRST time you open Library in a
// session. Not on app start: Welcome is a designed landing screen and this is
// not the place to override it (that would be JW's call, not this fix's).
//
// Restoring is best-effort by design. A remembered folder can be gone, renamed
// or on an unplugged drive, and the right answer then is the root, silently —
// the same place you would have landed before this existed.
// loose: one restore attempt per session (VS7 replaces it)
let restoredLocation = false;

// loose: the last location blob sent to the catalog, to skip a repeat
let locationSent = "";
// loose: the 1 s debounce of the location save
let locationTimer = null;

/// Save where the user is (the identity only: collection, stack, level, photo, Winnow's page and pass; ui/state/restore.js) to the catalog.
/// Opening or leaving a collection saves at once; any other change of the view saves after a second without another.
function sendLocation() {
  clearTimeout(locationTimer);
  locationTimer = null;
  const json = JSON.stringify(SLState.restore.identity(SL.getState().view, openCollection && openCollection.path));
  if (json === locationSent) return;
  locationSent = json;
  Bus.send("ui.location.set", { json });
}
function rememberLocation() {
  sendLocation();
}
SL.render((next, prev) => {
  if (next.view.library === prev.view.library) return;
  if (!restoredLocation) return; // until the saved location has been read (or the user went somewhere), what is on screen is not where they were
  clearTimeout(locationTimer);
  locationTimer = setTimeout(sendLocation, 1000);
});

/// Put back what a saved location says inside the collection that is now open: the stack, its level, the photo, Winnow's page and pass. A piece
/// that is gone was already dropped by the plan.
function applyRestorePlan(plan) {
  if (!plan.stack) return;
  const g = groupings.find((x) => x.key === plan.stack);
  if (!g) return;
  const frame = g.frames.find((f) => pathKey(f.path) === pathKey(plan.photo));
  expandStack(g, null);
  if (frame) focusFile = frame.filename;
  if (plan.level === 3 && frame) {
    previewViewOpen(frame.path, g);
  } else if (plan.winnow) {
    winnowToggle(true);
    if (plan.winnow.pass === 2) winnowSetPass(2);
    if (plan.winnow.page > 0) winnowMovePage(plan.winnow.page);
  }
}

async function restoreLocationOnce() {
  if (restoredLocation) return false;
  restoredLocation = true; // one attempt per session, success or not
  // The user may go somewhere while the saved location is being read: a collection opened, or
  // another screen. Then the saved location has no claim on the screen (true: nothing to draw).
  const wentElsewhere = () => !!openCollection || !onScreen("library");
  let saved = null;
  try {
    saved = SLState.restore.parse(await invoke("ui_location_get"));
  } catch (_) {
    return false;
  }
  if (wentElsewhere()) return true;
  if (!saved || !saved.path) return false;
  // Ask the backend for the collection rather than trusting the stored blob:
  // its name, count and dates may all have changed since, and a folder that no
  // longer exists must not become a card pointing at nothing.
  try {
    const c = await invoke("library_describe", { path: saved.path });
    if (wentElsewhere()) return true;
    if (!c || !c.path) return false;
    // A folder that is gone (an unplugged drive) lands at the root, not in a
    // collection of dead thumbnails with no message (#325).
    if (!c.present) return false;
    // A Locked collection is not opened by itself at start-up: nobody has typed its password (#707)
    if (await collectionIsShut(c.path)) return false;
    if (wentElsewhere()) return true; // the user moved on while the lock was asked about: the saved place does not pull them back (#851)
    await enterCollection(c);
    slog(`restored last location: ${c.name}`);
    if (onScreen("library") && openCollection && openCollection.path === c.path && !stackOpen()) { // a stack the user opened meanwhile is theirs: the saved one does not toggle it shut or switch it (#851)
      const plan = SLState.restore.plan(saved, SL.getState().data);
      try {
        applyRestorePlan(plan);
        if (plan.stack) slog(`restored the stack and ${plan.level === 3 ? "its preview" : "its drawer"}`);
      } catch (e) {
        slog(`the saved stack could not be opened again: ${e}`, "warn");
      }
    }
    return true;
  } catch (e) {
    slog(`last location no longer available (${saved.path}); showing the library root`);
    return false;
  }
}

async function showLibrary() {
  showView("library");
  if (openCollection) renderCollection();
  else if (await restoreLocationOnce()) return;
  else await renderLibraryRoot();
}

// ------------------------------------------------------------------ the Library's View button (#871)
// Three ways to show the collections: Covers (a card with one cover, today's), Prints (each collection drawn as a fanned stack of a few of its photos,
// the way a stack is drawn) and Grid (every photo, under a header per collection: ui/libgrid.js). The choice is remembered
// per collection set (Library, Archived, Sensitive) and Covers is the default.

const LIBRARY_VIEWS = [
  { id: "covers", label: "Covers", tip: "One cover for each collection" },
  { id: "prints", label: "Prints", tip: "Each collection as a stack of a few of its photos" },
  { id: "grid", label: "Grid", tip: "Every photo, a header for each collection" },
];

/// The Library view the set `set` is shown in: the remembered one, Covers when there is none or it is one that cannot be chosen.
function libraryViewOf(set) {
  let v = "";
  try {
    v = localStorage.getItem(`sl.libraryView.${set}`) || "";
  } catch (_) {}
  if (v === "photos") v = "grid"; // #902: the view was called Photos before it was Grid (a stored choice reads as the new name)
  const ok = LIBRARY_VIEWS.find((x) => x.id === v && !x.disabled);
  return ok ? ok.id : "covers";
}

function libraryViewSet(set, view) {
  try {
    localStorage.setItem(`sl.libraryView.${set}`, view);
  } catch (_) {}
}

/// The View card of the Library's header: one radio per view; a view with `disabled: true` is shown and cannot be chosen.
function libraryViewCardHtml(view) {
  return LIBRARY_VIEWS.map(
    (v) =>
      `<label class="hrow" title="${esc(v.tip)}"><input type="radio" name="view-library" data-library-view="${v.id}"${v.id === view ? " checked" : ""}${v.disabled ? " disabled" : ""}> ${v.label}${v.disabled ? ' <span class="hcount">not yet</span>' : ""}</label>`
  ).join("");
}

/// One Prints card's stack: the photos the backend picked (`photos`), drawn as the stack tile draws its sheets (stackSheets, the shared scatter).
/// Until they have come the cover stands in as a single sheet.
function printStackHtml(c, photos, sensitive) {
  const list = photos && photos.length ? photos : c.cover ? [c.cover] : [];
  const sheets = stackSheets(list, c.path)
    // a Sensitive collection in the Sensitive set is blurred as its cover is (#707)
    .replace(/src="([^"]*)"/g, (m, src) => (sensitive ? `src="${src}&amp;blur=1"` : m));
  return sheets;
}

/// Ask for the stacks of the Prints cards on screen, a few collections at a time, and draw each as it comes.
async function fillPrints(body, list, from = 0, to = list.length) {
  const need = list.map((c, i) => ({ c, i })).slice(from, to).filter(({ c }) => !isClosedTile(c) && c.present);
  const showing = currentCollectionSet();
  for (let at = 0; at < need.length; at += 16) {
    const chunk = need.slice(at, at + 16);
    let got = {};
    try {
      got = await invoke("library_prints", { paths: chunk.map(({ c }) => c.path) });
    } catch (e) {
      slog(`library_prints failed: ${e}`, "error");
      return;
    }
    if (!body.isConnected || openCollection || libraryViewOf(currentCollectionSet()) !== "prints") return; // the user went on while it was read
    for (const { c, i } of chunk) {
      const tile = body.querySelector(`.coll-card[data-i="${i}"] .print`);
      const photos = got[c.path];
      if (tile && photos && photos.length) tile.innerHTML = printStackHtml(c, photos, showing === "sensitive" && c.sensitive);
    }
  }
}

// ------------------------------------------------------------------ the Library's folders (#884, #896, #1136)
// The Library lists the collections of every folder Storylight looks in (Settings > Organize > Folders) together. With two or more folders the Filter card
// has a box for each, all ticked; what is unticked is remembered per collection set, so a folder added later starts ticked. A collection shows with the
// folder that holds it (one in none, with the folder imports go into). (The sets are Library, Archived and Sensitive: a folder is not a set.)

/// The listed folders: [{ id: the folder as the settings spell it, label: its name, tip }], in the list's order.
function libraryPlaces() {
  const s = typeof settings === "object" && settings ? settings : {};
  return (s.folders || [])
    .filter((f) => (f.path || "").trim() !== "")
    .map((f) => ({ id: f.path, label: (f.name || "").trim() || f.path, tip: `Collections in ${f.path}` }));
}

const folderKey = (p) => String(p || "").trim().toLowerCase();

/// `path` is `folder` or below it, in either slash and any case.
function folderHolds(folder, path) {
  const f = pathKey(folder), p = pathKey(path);
  return f !== "" && (p === f || p.startsWith(f.endsWith("/") ? f : `${f}/`));
}

/// The folder imports go into by default: the writable listed folder that holds the import destination, else the first writable one (the backend's
/// `default_import`, #1137). Null when there is none.
function defaultFolder(s) {
  const writable = ((s && s.folders) || []).filter((f) => !f.read_only && (f.path || "").trim() !== "");
  return writable.find((f) => folderHolds(f.path, s.import_destination)) || writable[0] || null;
}

/// The folder a collection tile belongs to: the one that holds it, else the one imports go into.
function libraryPlaceOfTile(c) {
  const s = typeof settings === "object" && settings ? settings : {};
  return c.place && c.place.trim() !== "" ? c.place : (defaultFolder(s) || {}).path || "";
}

/// The folders unticked in `set`, as `folderKey`s.
function libraryFoldersOff(set) {
  try {
    const v = JSON.parse(localStorage.getItem(`sl.libraryFoldersOff.${set}`) || "[]");
    return Array.isArray(v) ? v : [];
  } catch (_) {
    return [];
  }
}

function libraryFolderTick(set, folder, on) {
  const off = libraryFoldersOff(set).filter((k) => k !== folderKey(folder));
  if (!on) off.push(folderKey(folder));
  try {
    localStorage.setItem(`sl.libraryFoldersOff.${set}`, JSON.stringify(off));
  } catch (_) {}
}

/// `list` without the collections of unticked folders; all of it with fewer than two folders (there is no box to tick it back with).
function libraryFolderApply(set, list) {
  if (libraryPlaces().length < 2) return list;
  const off = libraryFoldersOff(set);
  return list.filter((c) => !off.includes(folderKey(libraryPlaceOfTile(c))));
}

/// `list` with `shown` on every collection: its name, and with several folders its folder's name too when another collection has the same name.
function libraryNamed(list) {
  const places = libraryPlaces();
  const times = new Map();
  for (const c of list) times.set(folderKey(c.name), (times.get(folderKey(c.name)) || 0) + 1);
  return list.map((c) => {
    const place = places.length > 1 && times.get(folderKey(c.name)) > 1 && places.find((p) => folderKey(p.id) === folderKey(libraryPlaceOfTile(c)));
    return { ...c, shown: place ? `${c.name} (${place.label})` : c.name };
  });
}

/// The Library's Filter: the folders (two or more) and the collection statuses (#922, when there are any). "" when there is neither.
function libraryFilterMenuHtml() {
  const set = currentCollectionSet();
  const places = libraryPlaces();
  const off = libraryFoldersOff(set);
  const folders =
    places.length < 2
      ? ""
      : places.map((p) => `<label class="hrow" title="${esc(p.tip)}"><input type="checkbox" data-folder-filter="${esc(p.id)}"${off.includes(folderKey(p.id)) ? "" : " checked"}> ${esc(p.label)}</label>`).join("");
  const card = [folders, collStatusFilterCardHtml()].filter(Boolean).join(`<div class="hsep"></div>`);
  return card ? headerMenuHtml("library-status", "Filter", "filter", card) : "";
}

/// Draw the list again after a Filter box, leaving the card open for the next one.
function libraryFilterRedraw() {
  return renderLibraryRoot().then(() => {
    const card = document.getElementById("card-library-status");
    if (!card) return;
    card.hidden = false;
    document.getElementById("menu-library-status").setAttribute("aria-expanded", "true");
  });
}

/// The Library list's head (STYLE.md "Screen layout", #673): the name, then the actions.
function libraryRootHeadHtml() {
  // The name is the collection-set-view showing (#707): Library, Archived or Sensitive; Utilities > View Collections switches it.
  return (
    `<div class="screen-head" id="library-root-head"><h2 class="screen-name">${esc(collectionSetLabel(currentCollectionSet()))}</h2>` +
    // The everyday actions on the left, Utilities alone at the right end of the row, as on every screen (#804, STYLE.md).
    `<div class="actions actions-split"><div class="actions-main">` +
    libraryFilterMenuHtml() +
    headerMenuHtml("library-view", "View", "view", libraryViewCardHtml(libraryViewOf(currentCollectionSet()))) +
    `</div>` +
    `<div class="actions-more">${headerMenuHtml("library-utilities", "Utilities", "utilities", libraryUtilitiesCardHtml())}</div>` +
    `</div></div>`
  );
}

/// The Library root's Utilities card (JW 336, #1035): Add collection and Synchronize, which are not everyday actions, then View Collections.
/// The buttons keep their ids (`add-collection`, `sync-library`); the root itself is marked by `library-root-head`, not by them.
function libraryUtilitiesCardHtml() {
  return (
    `<button type="button" class="btn hrow-btn" id="add-collection">Add collection…</button>` +
    `<button type="button" class="btn hrow-btn" id="sync-library">Synchronize</button>` +
    viewCollectionsCardHtml()
  );
}

/// The root's header is drawn more than once while it reads: wire what it holds each time.
function wireLibraryRootHead() {
  wireAddCollection();
  wireHeaderMenus($("library-body"));
  wireViewCollections($("library-body"));
  collStatusWireFilter($("library-body")); // #922
  $("library-body").querySelectorAll("[data-library-view]").forEach((r) => {
    r.onchange = () => {
      if (!r.checked) return;
      libraryViewSet(currentCollectionSet(), r.dataset.libraryView);
      closeHeaderMenus();
      renderLibraryRoot();
    };
  });
  $("library-body").querySelectorAll("[data-folder-filter]").forEach((b) => {
    b.onchange = () => {
      libraryFolderTick(currentCollectionSet(), b.dataset.folderFilter, b.checked);
      libraryFilterRedraw();
    };
  });
}

/// What a collection the catalog has no photo of yet says in place of its count and size (#59): the tile is answered from the catalog alone, so 0 means "not known".
const NOT_READ_YET = "Not read yet: open it to read its photos";

async function renderLibraryRoot() {
  const showing = currentCollectionSet();
  setWindowTitle(collectionSetLabel(showing));
  unmountCompactHeader(); // the collection's docked bar and its open menu go with the collection (#803)
  openCollection = null;
  scanActive = false; // no open collection: no scan of one is showing (a late partial for the one left is dropped by its guards)
  visibleKeys.clear();
  publishOpenStack(null); // no collection now: nothing is held behind another
  // After the clear, not before: this records "the root", and going up is an
  // explicit choice that should survive a restart like any other.
  rememberLocation();
  undecodable = {};
  verifyFailed = {};
  // STYLE.md "Screen layout" (#673): no breadcrumbs at the top level; the name row, then the actions row.
  $("library-crumbs").innerHTML = "";
  const statusLoad = collStatusLoad(); // #922: the statuses the tiles and the Filter show, read while the list is
  let rootHead = libraryRootHeadHtml();
  $("library-body").innerHTML = rootHead + '<div class="empty">Reading library…</div>';
  wireLibraryRootHead();
  let listed;
  try {
    listed = await invoke("library_collections", { set: showing });
  } catch (e) {
    slog(`library_collections failed: ${e}`, "error");
    if (!openCollection) {
      $("library-body").innerHTML = rootHead + `<div class="empty">Couldn’t read the library.<br><small>${esc(String(e))}</small></div>`;
      wireLibraryRootHead();
    }
    return;
  }
  await statusLoad;
  // The user opened a collection while this was reading: its screen is not for the list to draw over.
  if (openCollection) return;
  // Every folder's collections together (#1136), less those of the folders unticked in Filter, then by status (#922)
  rootHead = libraryRootHeadHtml();
  const inFolders = libraryFolderApply(showing, libraryNamed(listed));
  collections = collStatusFilterApply(inFolders);
  if (!collections.length) {
    const none = esc(collectionSetLabel(showing));
    $("library-body").innerHTML =
      rootHead +
      (inFolders.length
        ? `<div class="empty">No collections have the status chosen in Filter.<br><small>Untick it in Filter to see them all.</small></div>`
        : listed.length
        ? `<div class="empty">No collections in the folders ticked in Filter.<br><small>Tick another folder in Filter.${showing === "library" ? " For a folder not read yet: Settings &rsaquo; Organize &rsaquo; Folders, “Read now”." : ""}</small></div>`
        : showing === "library"
        ? '<div class="empty">No collections yet.<br><small>Import a card, or “+ Add collection” to point at an existing folder.</small></div>'
        : `<div class="empty">No ${none} collections.<br><small>Tick ${none} in a collection's Utilities card to put it here.</small></div>`);
    wireLibraryRootHead();
    return;
  }
  const prints = libraryViewOf(showing) === "prints";
  libraryGridStop();
  if (libraryViewOf(showing) === "grid") {
    $("library-body").innerHTML = rootHead + '<div id="library-grid"></div>';
    wireLibraryRootHead();
    libraryGridView = libraryGridMount({ wrap: $("library-grid"), scroller: views.library, list: collections, showing, open: libraryOpenCollection });
    if (renderLibraryRoot.keep != null) { views.library.scrollTop = renderLibraryRoot.keep; renderLibraryRoot.keep = null; libraryGridView.update(); }
    return;
  }
  await libraryDrawCards(rootHead, showing, collections, prints);
}

// The cards are drawn a slice a frame (#1136, AGENTS.md: the page is never held): with every folder together a library can have thousands.
const LIBRARY_SLICE_MS = 8; // a frame's share of drawing, the layout of what was added included
const LIBRARY_SLICE_MAX = 120; // and never more cards than this in one, whatever the clock says
const LIBRARY_BATCH = 12; // cards added between two looks at the clock
const LIBRARY_BLOCK = 60; // about this many cards to a block, always whole rows

/// How many cards a row of `block` holds, and so how many a block takes.
function libraryBlockSize(block) {
  const tracks = getComputedStyle(block).gridTemplateColumns.split(" ").filter((t) => /px$/.test(t)).length;
  const cols = tracks || Math.max(1, Math.floor((block.clientWidth + 18) / 248));
  return { cols, size: cols * Math.ceil(LIBRARY_BLOCK / cols) };
}

/// A new empty block at the end of the grid.
function libraryNewBlock(grid) {
  grid.insertAdjacentHTML("beforeend", '<div class="coll-block"></div>');
  return grid.lastElementChild;
}

/// The grid's width changed how many cards a row holds (the window, or the scrollbar appearing): deal the cards out again, so no block ends in a part row.
function libraryReflowCards() {
  const d = libraryDrawCards;
  const first = d.grid && d.grid.isConnected && d.grid.firstElementChild;
  if (!first || d.grid.clientWidth === d.width) return; // it also grows taller with every slice
  d.width = d.grid.clientWidth;
  const { cols, size } = libraryBlockSize(first);
  if (cols === d.cols) return;
  d.cols = cols;
  d.size = size;
  const cards = [...d.grid.querySelectorAll(".coll-card")];
  d.grid.replaceChildren();
  for (let at = 0; at < cards.length; at += size) libraryNewBlock(d.grid).append(...cards.slice(at, at + size));
  librarySizeBlocks(d.grid);
}

/// Tell the blocks not yet seen how tall one is: the first one, measured, so the scrollbar is right from the start.
function librarySizeBlocks(grid) {
  const h = grid.firstElementChild && grid.firstElementChild.offsetHeight;
  if (h) grid.style.setProperty("--coll-block-h", `${h}px`);
}
// a frame later: dealing the cards out changes the grid's height, which an observer must not do from inside its own call
libraryReflowCards.watch = new ResizeObserver(() => requestAnimationFrame(libraryReflowCards));


function libraryCardHtml(c, i, showing, prints) {
  return `<div class="coll-card ${c.present ? "" : "missing"}${isClosedTile(c) ? " locked" : ""}" data-i="${i}">
     ${isClosedTile(c) ? LOCK_ART_HTML : prints ? `<div class="stack print">${printStackHtml(c, null, showing === "sensitive" && c.sensitive)}</div>` : `<img class="thumb${c.cover ? " ph" : ""}" loading="lazy" decoding="async" ${c.cover ? `src="${esc(thumbSrc(c.cover, undefined, showing === "sensitive" && c.sensitive))}"` : ""} alt="">`}
     <h3>${collStatusDotHtml(c.path)}${c.locked ? `<span class="lock-mark" title="${c.unlocked_secs ? "Locked; open for now" : "Locked"}">🔒</span> ` : ""}${esc(c.shown)}</h3>
     <small>${c.present ? "" : "Not found on disk · "}${c.offline ? `<span class="offline-word">Offline</span>${c.start ? " · " : ""}` : ""}${c.start ? esc(dateAndRange(c.start, c.end)) : ""}</small>
     <small>${c.unread ? esc(NOT_READ_YET) : `${plural(c.count, "photo")} · ${fmtBytes(c.total_bytes)}`}</small>
   </div>`;
}

/// The next frame; a timer stands in when none comes (a hidden window draws no frames).
const libraryNextFrame = () =>
  new Promise((done) => {
    const timer = setTimeout(done, 100);
    requestAnimationFrame(() => {
      clearTimeout(timer);
      setTimeout(done, 0); // after that frame's paint, so each slice has a frame of its own
    });
  });

/// Draw the head and the cards of `list`, the first screen at once and the rest a slice a frame. Resolves when the first slice is up.
function libraryDrawCards(rootHead, showing, list, prints) {
  // on the function itself: the draw under way (a later one makes it stop) and its figures (ui-smoke's budget check reads them)
  const run = (libraryDrawCards.run = (libraryDrawCards.run || 0) + 1);
  const stats = (libraryDrawCards.stats = { slices: 0, worstMs: 0, over: 0, done: false });
  const body = $("library-body");
  body.innerHTML = rootHead + `<div class="collections${prints ? " prints" : ""}"></div>`;
  wireLibraryRootHead();
  const grid = body.querySelector(":scope > .collections");
  libraryDrawCards.grid = grid;
  libraryDrawCards.width = grid.clientWidth;
  libraryReflowCards.watch.disconnect();
  libraryReflowCards.watch.observe(grid);
  if (list.length) {
    const { cols, size } = libraryBlockSize(libraryNewBlock(grid));
    libraryDrawCards.cols = cols;
    libraryDrawCards.size = size;
  }
  grid.onclick = (ev) => {
    const el = ev.target.closest(".coll-card");
    if (el) libraryOpenCollection(list[Number(el.dataset.i)]);
  };
  // right-click a card: Copy folder path (#916)
  grid.oncontextmenu = (ev) => {
    const el = ev.target.closest(".coll-card");
    if (!el) return;
    ev.preventDefault();
    const c = list[Number(el.dataset.i)];
    showPathMenu(ev.clientX, ev.clientY, { paths: [c.path], folder: true, offline: !!c.offline });
  };
  const keep = renderLibraryRoot.keep;
  renderLibraryRoot.keep = null;
  let at = 0;
  let restored = keep == null;
  const slice = () => {
    const t = performance.now();
    const from = at;
    do {
      let block = grid.lastElementChild;
      if (!block || block.childElementCount >= libraryDrawCards.size) {
        librarySizeBlocks(grid); // the one just filled says how tall a block is
        block = libraryNewBlock(grid);
      }
      // going back to a place: the blocks above it are laid out for real, so the place is exact (#850)
      if (!restored) block.style.contentVisibility = "visible";
      const to = Math.min(at + LIBRARY_BATCH, at + libraryDrawCards.size - block.childElementCount, list.length);
      let html = "";
      for (; at < to; at++) html += libraryCardHtml(list[at], at, showing, prints);
      block.insertAdjacentHTML("beforeend", html);
      void grid.offsetHeight; // lay it out now, so the time read includes it
    } while (at < list.length && at - from < LIBRARY_SLICE_MAX && performance.now() - t < LIBRARY_SLICE_MS);
    // Back from a collection: to where the list was, as soon as it is that long (#850)
    if (!restored && (at >= list.length || views.library.scrollHeight >= keep + views.library.clientHeight)) {
      views.library.scrollTop = keep;
      restored = true;
      // once drawn, each remembers its own height and can be skipped again
      requestAnimationFrame(() => requestAnimationFrame(() => { for (const b of grid.children) b.style.contentVisibility = ""; }));
    }
    if (prints) fillPrints(body, list, from, at);
    stats.slices++;
    const took = performance.now() - t;
    stats.worstMs = Math.max(stats.worstMs, took);
    if (took > 16) stats.over++;
    stats.done = at >= list.length;
  };
  slice();
  (async () => {
    while (at < list.length) {
      await libraryNextFrame();
      if (run !== libraryDrawCards.run || !grid.isConnected || openCollection) return; // drawn again, or the user went on
      slice();
    }
  })();
  return Promise.resolve();
}

// loose: the Grid view showing on the Library root (ui/libgrid.js), so a redraw of the root can take its scroll listener off
let libraryGridView = null;
function libraryGridStop() {
  if (libraryGridView) libraryGridView.stop();
  libraryGridView = null;
}

/// A click on a collection of the Library root (a card, a Grid header) or on one of its photos (`fileName`): the collection opens, at that photo.
async function libraryOpenCollection(c, fileName) {
  if (!c.present) {
    alert(`This folder is no longer at:\n${c.path}`);
    return;
  }
  // A locked collection asks its password first (the backend keeps the unlock window; the page only asks)
  if (!(await unlockCollectionIfNeeded(c))) return;
  renderLibraryRoot.keep = views.library.scrollTop; // Back from the collection finds the list where it was left (#850)
  enterCollection(c, fileName);
}

// ------------------------------------------------------------------ Synchronize (#686)
// The Library's Synchronize button asks `library.sync.run` (the palette's "Synchronize" is the same command): the catalog
// takes in every folder of photos under the library folder. It runs as a task; while it does the button shows "folder N of
// M" and is Cancel. The report is a toast when the task ends.

/// The running Synchronize's task id, or null.
// (syncTask, the running library sync task, is data.tasks.sync)
const SYNC_LAST_KEY = "sl.sync.last";

function syncLastRun() {
  try {
    return localStorage.getItem(SYNC_LAST_KEY) || "";
  } catch (_) {
    return "";
  }
}

/// The button's face: its word, the progress while it runs.
function paintSyncButton() {
  const b = document.getElementById("sync-library");
  if (!b) return;
  if (syncTask === null) {
    b.textContent = "Synchronize";
    const last = syncLastRun();
    b.title = last ? `Take in every folder of photos under the library folder. Last run ${last}.` : "Take in every folder of photos under the library folder.";
    return;
  }
  const t = (typeof tasksList !== "undefined" ? tasksList : []).find((x) => x.id === syncTask);
  b.textContent = t && t.total ? `Cancel · folder ${Math.min(t.done + 1, t.total)} of ${t.total}` : "Cancel · reading folders…";
  b.title = "Stop Synchronize. What it has taken in stays; run it again to finish.";
}

/// Start Synchronize, or cancel it when it is running.
async function syncLibrary() {
  if (syncTask !== null) {
    cancelTask(syncTask);
    return;
  }
  try {
    const r = await Bus.request("library.sync.run", {});
    syncTask = r.task;
    paintSyncButton();
  } catch (e) {
    showKeyHint(`Couldn't synchronize: ${String(e).replace(/^Error: /, "")}`);
  }
}

Bus.on("task/", (payload, msg) => {
  if (syncTask === null || !payload || payload.id !== syncTask) return;
  if (msg.topic === "task/progress") return void paintSyncButton();
  if (msg.topic !== "task/done" && msg.topic !== "task/error") return;
  syncTask = null;
  if (msg.topic === "task/done") {
    try {
      localStorage.setItem(SYNC_LAST_KEY, new Date().toLocaleString());
    } catch (_) {}
    showKeyHint(`Synchronize: ${payload.detail}`);
    slog(`synchronize: ${payload.detail}`);
  } else if (payload.detail === "cancelled") {
    showKeyHint("Synchronize stopped. Run it again to finish.");
  } else {
    showKeyHint(`Synchronize: ${payload.detail}`);
  }
  paintSyncButton();
  if (!openCollection && onScreen("library")) renderLibraryRoot();
});

/// Remove the open collection from Storylight's list (#1049, the palette's "remove collection"): ask first; the files stay on disk and Ctrl+Z brings it
/// back. Then the Library list shows, as the Library tab does.
async function removeOpenCollection() {
  if (!openCollection) return false;
  const { path, name } = openCollection;
  if (!(await askUser(`Remove the collection "${name}" from Storylight?\n\nIts photos stay on disk, and Ctrl+Z brings it back.`, { title: "Remove collection", okLabel: "Remove", cancelLabel: "Cancel" }))) return false;
  try {
    await Bus.request("collection.remove", { path, actor: "user" });
  } catch (e) {
    alert(`Could not remove the collection: ${e}`);
    return false;
  }
  if (openCollection && samePath(openCollection.path, path)) {
    if (typeof closeLoupe === "function") closeLoupe();
    if (tabs && tabs.library && tabs.library.onclick) tabs.library.onclick();
  }
  return true;
}

function wireAddCollection() {
  const sync = $("sync-library");
  if (sync) {
    sync.onclick = () => {
      closeHeaderMenus();
      syncLibrary();
    };
    paintSyncButton();
  }
  const b = $("add-collection");
  if (!b) return;
  b.onclick = () => addCollectionFromFolder().then((added) => added && renderLibraryRoot());
}

/// Ask for a folder of photos and add it as a collection: the Library's Add collection button and Welcome's first-start button (#1087) are
/// this one flow. Resolves true when a collection was added.
async function addCollectionFromFolder() {
  closeHeaderMenus();
  const dir = await open({ directory: true, title: "Choose a folder of photos to add as a collection" });
  if (!dir) return false;
  try {
    // the same request Claude's collection_add sends: one undoable step in the library history (#55)
    await Bus.request("collection.add", { path: dir, actor: "user" });
    return true;
  } catch (e) {
    alert(`Could not add collection: ${e}`);
    return false;
  }
}

