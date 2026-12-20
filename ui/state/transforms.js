// The one table of transformations (docs/design/view-state.md 3.2 and 3.2a).
//
// A transformation is a pure function (view, data, args) -> { view, data }. It copies only what it changes, so a slice it does
// not touch keeps its identity, and it never reads the DOM, the bus or a timer: this file runs in the page (a classic script,
// adding to window.SLState) and in Node (tools/state-test/run.js requires the same file).
//
// Nothing else changes `view` or `data`. A new type is added here (or in a file next to it that calls SLState.define) and gets a
// case in tools/state-test/cases.js; the test run fails a type that has none.
(function (root) {
  "use strict";
  const S = root.SLState || (root.SLState = {});

  // ---- the shape of the two objects ------------------------------------------------------------------------------
  // view: what the screen should show. data: mirrors of the catalog, changed only by facts and their replies.
  S.initial = () => ({
    view: {
      from: "", // the screen that showed before this one (Back from Analysis, Settings, Import or Dev goes there, #850)
      screen: "home", // home | import | library | develop | analysis | hdr | settings | dev; "" when none is showing (a check can ask for that)
      library: {
        collection: null, // the open collection's uuid; null at the library root
        set: "library", // the collection-set-view the library root lists: library | archived | sensitive (#707)
        level: 1, // 1 grid, 2 stack column + drawer, 3 + preview
        stack: null, // the open stack's key
        view: "stacks", // "stacks" (the collection as stacks), "grid" or "bento" (#900: the drawer on the synthetic Grid stack, every photo the Filter lets through, laid out as a grid or a bento); kept in step with `stack` by lib() below
        photo: null, // the cursor (focusFile today); the previewed photo at level 3
        selection: { stacks: [], photos: [], picked: [], anchor: null, stackAnchor: null, stackFocus: null }, // anchor: the photo a range starts from; stackAnchor: the card a range of cards starts from; stackFocus: the card the arrow keys are on (#1011)
        size: "m",
        sort: { collection: "time", stack: "time" },
        flagFilter: "all",
        filters: {}, // each collection's own last filter (its path key -> letters), for the session; "all" is not stored (#1044)
        winnow: { on: false, page: 0, pass: 1, id: null, title: "", details: false }, // winnow-view: on while it is open; page and pass are where it is
        full: null,
        menu: null, // the open header menu's id (filter, sort, stack, utilities, develop-utilities), or null
        drawerOrder: [], // the file names of the open stack's drawer in the order it SHOWS them: set when the drawer is built or sorted again, not on every flag (a photo does not jump while it is being flagged)
        buildUp: { gen: 0, path: null, files: null, shown: 0 }, // a never-opened folder building itself up on screen (#1044): gen counts the starts; path its folder (null: none); files the listing once it has come (null before); shown how many of them are drawn
        expandedBrackets: [], // the bracket ids the user opened in the grid (each shows its frames instead of its base)
        numbers: false, // a big faded number over each photo: its place in the stack's order (the palette word /numbers)
        justified: false, // the drawer's photos in justified rows instead of one size of cell (a switch for trying it)
        scroll: { grid: 0, column: 0, frames: 0 },
        columnScroll: {}, // the stack column's last scroll position in each collection (its path key -> pixels), for the session: kept when the column closes and when another stack opens (#879)
      },
      // Develop's screen options: the group of sliders showing, the group held back from the picture (before/after), the crop tool and its guide and
      // aspect, the white-balance eyedropper, and the zoom: the centres of the nested zoom windows, {cx, cy} in frame space, level 0 being the whole frame.
      develop: { photo: null, from: null, tab: "light", bypassTab: null, cropOn: false, cropGuide: 0, cropAspect: "", wbOn: false, wbPick: null, beforeAll: false, zoomCentres: [],
        // Where Develop was opened from, as it was when it opened: { collection, key, title, frames, index, from*, home, shown }. One value; the arrows
        // walk its frames (the stack as it was), so it is not derived from live data. `photo` (above) is the photo open; `life` is its edit's life.
        context: null,
        life: { editLoaded: false, pictureReady: true, touched: false, pending: null },
        // The Info card: the photo whose caption its field shows and what the catalog holds for it (to tell an edit from a blur with nothing new), and
        // the Tech card's rows for the open photo, as the backend sent them (re-sorted on screen)
        caption: { path: null, saved: "" },
        techRows: [],
        // what the open photo's reply reported: the camera model (whose colour profiles the picker lists), and what the viewport shows now: the
        // profile it rendered with, the photo's lens profile (a name, or null) and whether the correction is on
        model: "", shown: { profile: null, lensProfile: null, lensOn: false, lensReason: null, lensKind: null } },
      palette: { open: false, query: "", sel: 0, expanded: [] },
      gantt: { open: false }, // the live timeline docked at the bottom (#817, the palette word /gantt)
      // The HDR merge screen's session (ui/hdr.js): the bracket, its sources, the tab and layout, the merge and its preview, the Eligibility tab's state.
      // `running` is the merge that is running, { bracket, task, by, title, done, total } or null, written by the task facts matched by task id (#848). It is one tree, changed by hdr.set at a path; the old object `hdrState` is a deep proxy over it (ui/state/page.js).
      hdr: { bracketId: null, sources: [], shown: null, tab: "auto", layout: "left", watching: false, view: "photo", camera: null, elig: null, running: null,
        merge: { status: "idle", task: null, by: null, done: 0, total: 0, message: "", result: null, problems: null },
        preview: { status: "idle", task: null, image: null } },
      analysis: { photo: null, chips: [], subsOpen: [] }, // the Analysis view: the photo it shows (a path), the box sets switched on (remembered in browser storage), the subsections opened
      // the Import screen: the card showing (its volume id), the events opened, the events ticked to merge, and the import-action-view's
      // basket (#794): the events added, in order (their keys), the import's name when the user typed one (`edited`), the steps open
      import: { device: null, expanded: [], selected: [], anyway: [], basket: { keys: [], name: "", edited: false, step: "images", excluded: [], root: "", sub: "", subOn: true, deleteAfter: false, target: "", renameOn: false, renameText: "", autoWb: false, autoColor: false, stay: false } },
      settings: { section: "import" },
      // Per-viewer options that are not a screen's own state: which notices the user dismissed (the red notice's reason, the count of unwritable
      // sidecars, whether the Lightroom warning), which Develop sections are collapsed (section index -> bool), and the controls of the Vibes
      // menu and of Auto fix (strength in percent; pooled = one set of values for a whole stack)
      titleParts: [], // the window title's parts, outermost last: what the callers of setWindowTitle said is where the user is
      prefs: { redNoticeDismissed: null, sidecarNoticeDismissed: 0, lrWarningDismissed: false, sectionCollapsed: {}, mixerBand: "red", gradeWheel: "shadows", vibeStrength: 100, vibePooled: false, autoFixStrength: 100, autoParts: { exposure: true, tone: true, colour: true, texture: true } }, // the Settings tab: the section showing (remembered in browser storage, read into the store at start)
    },
    data: {
      collections: {}, // uuid -> collection
      open: [], // the open collection's stacks exactly as the screen holds them (the array `groupings` is today); the next three are its index
      stacks: {}, // key -> the stack (a grouping: { key, frames: [{ filename, path }], name, cover, ... } or { key, photos: [paths], ... })
      order: {}, // collection key -> [stack keys], for the open collection
      edit: {}, // the Develop edit of the photo being edited: slider key -> value (masks, auto, crop, ... included); what developState is today
      quality: {}, // filename -> the quality record of the open collection
      cache: {}, // collection key -> the stacks last seen for it, so re-entering a collection shows them at once
      stackOf: {}, // photo path -> the key of the stack that holds it; kept by the fact/* transformations so every lookup is O(1)
      photos: {}, // path -> { flag, label, score, ... }; a photo with no entry has no flag
      pending: {}, // request id -> { paths, before: { path: flag } }: optimistic changes not yet confirmed
      // The app's own facts and settings that are not a collection's: the key overrides the user set, the registry's key bindings, the developer settings
      // and server status, whether developer mode is on, the build's version info, the copied Develop settings (the clipboard) and the vibes list
      app: { keymapOverrides: {}, registryBindings: [], devSettings: null, devServer: null, devModeOn: false, buildInfo: null, settingsClipboard: null, vibeList: [] },
      // The library. ONE copy of each collection: byPath holds the objects ({ name, path, count, cover, ... }) by path key, `order` is the listing as a
      // list of keys, and `open` is the key of the open collection (it may be a collection the listing does not hold, opened from Home before the
      // listing loaded: it is kept in byPath all the same). Also its sub-collections, the grouping parameters in force (the Stack menu's slider), and
      // the hand orders held during a scan (collection path key -> a list of filename lists)
      library: { order: [], byPath: {}, open: null, children: [], params: { gap_secs: 120, max_distance: 12 }, held: {}, scanning: false },
      // The task registry's list as the backend last sent it, the library sync task's id (null when none runs), and task id -> the folder an export writes to
      tasks: { list: [], sync: null, exports: {} },
      // Per-photo marks that are about work in progress, keyed by the photo's path key: marked for change by an operation (key -> its name, for the dot's
      // title), has a render of the photo as it is now (key -> true), and whose render is out of date (key -> false while the redraw is waited for, true
      // once a render was asked)
      marks: { change: {}, rendered: {}, stale: {} },
      profiles: {}, // camera model -> the names of the colour profiles for it (every photo from that camera shares the list)
      analysis: { overlay: null }, // the shown report's detected boxes (fractions of the upright frame), or null
      import: { devices: [], groups: [], skipped: [], dups: {}, importing: {}, verifies: {}, doneCards: {} }, // the cards found, the events (groups) on the card showing, the files an import leaves behind, and event key -> its latest copy progress (null before the first) while its import runs
      settings: null, // the ingest settings in force (what ingest_settings answered, or the last save that succeeded); null until loaded
      home: { data: null, counts: [] }, // Home: what home_data answered (null until it has), and [[collection path, image count], ...] for the whole catalog
    },
  });

  // ---- helpers: copy-on-write -------------------------------------------------------------------------------------
  // `with_` returns `obj` itself when every given key already holds the given value (===), so "set to what it already is" is not
  // a change and an unchanged slice keeps its identity.
  const with_ = (obj, patch) => {
    let next = null;
    for (const k of Object.keys(patch)) {
      if (obj[k] !== patch[k]) {
        if (!next) next = Object.assign({}, obj);
        next[k] = patch[k];
      }
    }
    return next || obj;
  };
  const sameList = (a, b) => a === b || (a.length === b.length && a.every((x, i) => x === b[i]));
  const list = (a) => (Array.isArray(a) ? a : []);
  // A photo's key: exactly main.js's pathKey, the backend's `pathkey::canon` (slashes forward, no trailing slash, ASCII capitals
  // lowercased and nothing else), so a key made here matches the catalog's even for a folder like "Évora" (#266).
  const keyOf = (path) => {
    const trimmed = String(path || "").replace(/\\/g, "/").replace(/\/+$/, "");
    const key = /^[A-Za-z]:$/.test(trimmed) ? trimmed + "/" : trimmed;
    return key.replace(/[A-Z]/g, (c) => c.toLowerCase());
  };
  S.keyOf = keyOf;
  /// The photo -> stack map for a stacks table (the same thing fact/stacks.loaded keeps up to date); for tests and fixtures.
  S.stackOfFrom = (stacks) => {
    const m = {};
    for (const k of Object.keys(stacks)) for (const p of S.stackPhotos(stacks[k])) m[keyOf(p)] = k;
    return m;
  };
  /// The paths of a stack's photos, whichever shape it has (a grouping has `frames`, a plain stack `photos`).
  S.stackPhotos = (s) => s.photos || (s.frames || []).map((f) => f.path);

  // The Grid view (#839) is the stack drawer opened on a SYNTHETIC stack, which has this key. It is DERIVED (S.gridStack below), never put
  // among data.stacks and never in data.stackOf: those are the real stacks and the photo-to-stack index that reconcile and merges read.
  S.GRID_KEY = "(grid)";
  /// Every photo's frame object (the real ones, from the open collection's stacks), in the collection's sort order: each photo sorts as a
  /// stack of one, the way the grid sorts singles. The Filter narrows what the drawer shows of them, nothing here does (#900). `root.sortStacks` is ui/sort.js (absent in Node: the stored order then).
  S.gridFrames = (data, sortKey) => {
    const out = [];
    const seen = new Set();
    for (const s of data.open || []) {
      for (const f of s.frames || []) {
        const k = keyOf(f.path);
        if (seen.has(k)) continue;
        seen.add(k);
        out.push(f);
      }
    }
    if (typeof root.sortStacks !== "function" || out.length < 2) return out;
    const flagOf = (p) => (data.photos[keyOf(p)] || {}).flag || 0;
    return root.sortStacks(out.map((f) => ({ frames: [f] })), sortKey, flagOf).map((s) => s.frames[0]);
  };
  // loose: a memo of the derived stack, so reading it costs nothing until the photos, the collection's stacks or the sort change
  let slMemo = { open: null, photos: null, sort: null, stack: null };
  /// The synthetic stack the Grid and Bento views show: { key, name, frames }, derived from the store. The same object while its frames are the same.
  S.gridStack = (view, data) => {
    const sort = view.library.sort.collection;
    if (slMemo.open === data.open && slMemo.photos === data.photos && slMemo.sort === sort && slMemo.stack) return slMemo.stack;
    const frames = S.gridFrames(data, sort);
    const prev = slMemo.stack;
    const stack = prev && prev.frames.length === frames.length && prev.frames.every((f, i) => f === frames[i])
      ? prev
      : { key: S.GRID_KEY, name: "Grid", synthetic: true, is_stack: false, count: frames.length, frames };
    slMemo = { open: data.open, photos: data.photos, sort, stack };
    return stack;
  };
  /// The stack under a key: the real one from data.stacks, or the derived Grid stack.
  S.stackByKey = (view, data, key) => (key === S.GRID_KEY ? S.gridStack(view, data) : key ? data.stacks[key] || null : null);

  const lib = (view, patch) => {
    // view.library.view follows the open stack: "grid" or "bento" exactly while the synthetic stack is the open one
    if ("stack" in patch && !("view" in patch)) {
      const was = view.library.view;
      const want = patch.stack === S.GRID_KEY ? (was === "bento" ? "bento" : "grid") : "stacks";
      if (view.library.view !== want) patch = Object.assign({}, patch, { view: want });
    }
    const library = with_(view.library, patch);
    return library === view.library ? view : Object.assign({}, view, { library });
  };
  const same = (view, data) => ({ view, data });

  // ---- the table ----------------------------------------------------------------------------------------------------
  const table = Object.create(null);
  S.transforms = table;
  /// Register one transformation. A second registration of the same type is a bug, not an override.
  S.define = (type, fn) => {
    if (table[type]) throw new Error(`the transformation ${type} is already registered`);
    if (typeof fn !== "function") throw new Error(`the transformation ${type} is not a function`);
    table[type] = fn;
  };
  const def = S.define;

  // --- view: which screen is showing ---
  const SCREENS = ["home", "import", "library", "develop", "analysis", "hdr", "export", "settings", "dev", ""];
  def("screen.set", (v, d, { screen }) => {
    if (!SCREENS.includes(screen)) throw new Error(`${screen} is not a screen`);
    // the whole-photo Before is a look at the picture, not a setting: leaving Develop ends it (#1092)
    return same(v.screen === screen ? v : Object.assign({}, v, { screen, from: v.screen || v.from }, v.develop.beforeAll ? { develop: Object.assign({}, v.develop, { beforeAll: false }) } : null), d);
  });

  // --- view: the library ---
  def("library.stack.open", (v, d, { key, photo }) => {
    // Opening a stack puts you at level 2 (level 3 stays 3: preview-view follows the stack, #705), the cursor on `photo` or the
    // stack's first.
    const st = d.stacks[key];
    const first = photo || (st && st.photos.length ? st.photos[0] : null);
    return same(lib(v, { stack: key, level: v.library.level === 3 ? 3 : 2, photo: first }), d);
  });
  /// The open stack's key (null closes it): the old assignment `openGrouping = key`, kept for the code that still writes it. The level
  /// follows the key, as it always did in the screen: no stack is level 1, a stack opened from the grid is level 2 (a level 3 stays 3: the
  /// preview follows the stack). library.stack.open / .close also say the cursor.
  def("library.stack.set", (v, d, { key }) => {
    const level = key ? (v.library.level === 1 ? 2 : v.library.level) : 1;
    return same(lib(v, { stack: key || null, level }), d);
  });
  def("library.stack.close", (v, d) => same(lib(v, { stack: null, level: 1 }), d));
  /// The collection's view (#839, #900): "grid" and "bento" open the synthetic Grid stack at level 2 (the cursor and the selection start empty; with it
  /// already open they only change how it is laid out), "stacks" closes it (the stack cards; with a real stack open it changes nothing but the name).
  def("library.view.set", (v, d, { view }) => {
    if (view !== "stacks" && view !== "grid" && view !== "bento") throw new Error(`${view} is not a collection view`);
    if (view === "grid" || view === "bento") {
      if (v.library.stack === S.GRID_KEY) return same(lib(v, { view }), d);
      return same(lib(lib(v, { view }), { stack: S.GRID_KEY, level: 2, photo: null }), d);
    }
    return same(v.library.stack === S.GRID_KEY ? lib(v, { stack: null, level: 1, photo: null }) : lib(v, { view: "stacks" }), d);
  });
  def("library.level.set", (v, d, { level }) => {
    if (![1, 2, 3].includes(level)) throw new Error(`level ${level} is not 1, 2 or 3`);
    return same(lib(v, { level, stack: level === 1 ? null : v.library.stack }), d);
  });
  def("library.collection.open", (v, d, { uuid }) =>
    // a different collection starts at the grid with nothing selected; the same one changes nothing
    v.library.collection === uuid
      ? same(v, d)
      : same(lib(v, { collection: uuid, level: 1, stack: null, photo: null, selection: { stacks: [], photos: [], picked: [], anchor: null, stackAnchor: null, stackFocus: null } }), d)
  );
  def("library.photo.move", (v, d, { path }) => same(lib(v, { photo: path }), d));
  def("library.select", (v, d, { stacks, photos, picked, anchor, stackAnchor, stackFocus }) => {
    const cur = v.library.selection;
    const next = with_(cur, {
      stacks: stacks === undefined || sameList(cur.stacks, stacks) ? cur.stacks : stacks.slice(),
      photos: photos === undefined || sameList(cur.photos, photos) ? cur.photos : photos.slice(),
      picked: picked === undefined || sameList(cur.picked, picked) ? cur.picked : picked.slice(),
      anchor: anchor === undefined ? cur.anchor : anchor,
      stackAnchor: stackAnchor === undefined ? cur.stackAnchor : stackAnchor,
      stackFocus: stackFocus === undefined ? cur.stackFocus : stackFocus,
    });
    return same(lib(v, { selection: next }), d);
  });
  def("library.columnScroll.set", (v, d, { path, top }) => {
    const k = String(path || "").toLowerCase();
    const t = Math.max(0, Math.round(Number(top) || 0));
    return same(v.library.columnScroll[k] === t || !k ? v : lib(v, { columnScroll: Object.assign({}, v.library.columnScroll, { [k]: t }) }), d);
  });
  def("library.size.set", (v, d, { size }) => same(lib(v, { size }), d));
  def("library.flagFilter.set", (v, d, { filter }) => same(lib(v, { flagFilter: filter }), d));
  def("library.filterOf.set", (v, d, { key, filter }) => {
    // remember `filter` as the collection's own (#1044); "all" forgets it
    const cur = v.library.filters;
    if (!key || (cur[key] || "all") === filter) return same(v, d);
    const next = Object.assign({}, cur);
    if (filter === "all") delete next[key]; else next[key] = filter;
    return same(lib(v, { filters: next }), d);
  });
  def("library.collectionSet.set", (v, d, { set }) => same(lib(v, { set: set === "archived" || set === "sensitive" ? set : "library" }), d));
  def("library.menu.set", (v, d, { id }) => same(lib(v, { menu: id || null }), d));
  def("library.drawerOrder.set", (v, d, { names }) => same(lib(v, { drawerOrder: sameList(v.library.drawerOrder, names) ? v.library.drawerOrder : names.slice() }), d));
  def("library.brackets.set", (v, d, { ids }) => same(lib(v, { expandedBrackets: sameList(v.library.expandedBrackets, ids) ? v.library.expandedBrackets : ids.slice() }), d));
  // The build-up of a never-opened folder (#1044): started for a folder, given its listing, told how many are shown, stopped. Each is the same state when it changes nothing.
  def("library.buildUp.start", (v, d, { path }) => same(lib(v, { buildUp: { gen: v.library.buildUp.gen + 1, path: keyOf(path), files: null, shown: 0 } }), d));
  def("library.buildUp.listed", (v, d, { path, files }) => {
    const b = v.library.buildUp;
    if (b.path === null || b.path !== keyOf(path) || b.files !== null || !Array.isArray(files)) return same(v, d);
    return same(lib(v, { buildUp: with_(b, { files: files.slice() }) }), d);
  });
  def("library.buildUp.shown", (v, d, { n }) => {
    const b = v.library.buildUp;
    return same(b.path === null || !(n > b.shown) ? v : lib(v, { buildUp: with_(b, { shown: n }) }), d);
  });
  def("library.buildUp.stop", (v, d) => {
    const b = v.library.buildUp;
    return same(b.path === null ? v : lib(v, { buildUp: with_(b, { path: null, files: null, shown: 0 }) }), d);
  });
  def("library.numbers.set", (v, d, { on }) => same(lib(v, { numbers: !!on }), d));
  def("library.justified.set", (v, d, { on }) => same(lib(v, { justified: !!on }), d));
  def("library.sort.set", (v, d, { which, key }) => same(lib(v, { sort: with_(v.library.sort, { [which]: key }) }), d));

  // --- view: winnow-view ---
  /// The whole winnow state replaced (opening it for a stack makes a fresh one), or a few of its keys changed.
  def("winnow.state.set", (v, d, { state }) => same(lib(v, { winnow: Object.assign({ on: false, page: 0, pass: 1, id: null, title: "", details: false }, state) }), d));
  def("winnow.state.patch", (v, d, { patch }) => same(lib(v, { winnow: with_(v.library.winnow, patch) }), d));

  // --- view: full-view (the whole photo at one-to-one): the photo's place in the stack and where the picture is zoomed to ---
  // full-view: the stack it steps through (a key in data.stacks), the photos it steps through (paths, in the order it was opened with), where it is and whether Back returns to preview-view
  def("full.open", (v, d, { stack, paths, index, level, cx, cy, fromPreview }) => same(lib(v, { full: { stack, paths, index, level: level || 0, cx: cx ?? 0.5, cy: cy ?? 0.5, fromPreview: !!fromPreview } }), d));
  def("full.patch", (v, d, { patch }) => (v.library.full ? same(lib(v, { full: with_(v.library.full, patch) }), d) : same(v, d)));
  def("full.close", (v, d) => same(v.library.full === null ? v : lib(v, { full: null }), d));

  // --- view: the live timeline (#817) ---
  def("gantt.open.set", (v, d, { on }) => same(with_(v, { gantt: with_(v.gantt, { open: !!on }) }), d));

  // --- view: the palette ---
  def("palette.open", (v, d) => same(with_(v, { palette: with_(v.palette, { open: true, query: "", sel: 0, expanded: [] }) }), d));
  def("palette.close", (v, d) => same(with_(v, { palette: with_(v.palette, { open: false }) }), d));
  def("palette.query.set", (v, d, { query }) => same(with_(v, { palette: with_(v.palette, { query }) }), d)); // the highlight starts over when the first word or the target changes, not on every letter: palette.sel.set says so
  def("palette.sel.set", (v, d, { sel }) => same(with_(v, { palette: with_(v.palette, { sel }) }), d));
  def("palette.expanded.set", (v, d, { ids }) => same(with_(v, { palette: with_(v.palette, { expanded: sameList(v.palette.expanded, ids) ? v.palette.expanded : ids.slice() }) }), d));
  def("palette.expand", (v, d, { id }) => {
    const p = v.palette;
    return p.expanded.includes(id) ? same(v, d) : same(with_(v, { palette: with_(p, { expanded: p.expanded.concat(id) }) }), d);
  });

  // --- data: the catalog's facts ---
  /// The open collection's stacks, as the screen holds them, in order: they replace the ones held (the store mirrors the open
  /// collection; another collection's last stacks are in `cache`). The array itself is kept as `open` so the old `groupings` is the very
  /// array that was set.
  def("fact/stacks.loaded", (v, d, { collection, stacks }) => {
    const byKey = {};
    const stackOf = {};
    for (const s of stacks) {
      byKey[s.key] = s;
      for (const p of S.stackPhotos(s)) stackOf[keyOf(p)] = s.key;
    }
    return same(v, with_(d, { open: stacks, stacks: byKey, stackOf, order: { [keyOf(collection)]: stacks.map((s) => s.key) } }));
  });
  /// One stack put among the open collection's stacks (replacing the one with its key): for a stack that was built outside the scan (a test's, a lone
  /// photo's). A stack without a key is given "(open stack)". The open collection's order and list are not touched.
  def("fact/stack.put", (v, d, { stack }) => {
    if (stack.key === S.GRID_KEY) return same(v, d); // the Grid view's synthetic stack is derived, never one of the stacks (#839)
    const key = stack.key || "(open stack)";
    const g = stack.key ? stack : Object.assign({}, stack, { key });
    const stackOf = Object.assign({}, d.stackOf);
    for (const p of S.stackPhotos(g)) stackOf[keyOf(p)] = key;
    return same(v, with_(d, { stacks: Object.assign({}, d.stacks, { [key]: g }), stackOf }));
  });
  /// The stacks last seen for a collection (not the open one), kept so re-entering it shows them at once.
  const imp = (d, patch) => with_(d, { import: with_(d.import, patch) });
  def("fact/analysis.overlay.loaded", (v, d, { overlay }) => same(v, with_(d, { analysis: with_(d.analysis, { overlay: overlay || null }) })));
  /// A value in the HDR session set (or, with del, removed) at a path, copying only what lies along the path; the same value changes nothing.
  const setIn = (obj, path, value, del) => {
    if (!path.length) return value;
    const [k, ...rest] = path;
    const child = obj == null ? undefined : obj[k];
    if (rest.length === 0 && del) {
      if (obj == null || !(k in obj)) return obj;
      const copy = Array.isArray(obj) ? obj.slice() : Object.assign({}, obj);
      delete copy[k];
      return copy;
    }
    const next = setIn(child, rest, value, del);
    if (obj != null && obj[k] === next && k in obj) return obj;
    const copy = obj == null ? {} : Array.isArray(obj) ? obj.slice() : Object.assign({}, obj);
    copy[k] = next;
    return copy;
  };
  /// A Develop screen option set at a path of view.develop (the same copy-on-write as hdr.set).
  def("fact/app.set", (v, d, { path, value, del }) => {
    const app = setIn(d.app, path, value, !!del);
    return same(v, app === d.app ? d : with_(d, { app }));
  });
  def("fact/library.set", (v, d, { path, value, del }) => {
    const library = setIn(d.library, path, value, !!del);
    return same(v, library === d.library ? d : with_(d, { library }));
  });
  /// The listing of collections, in its order: each is kept by its path key (the one copy); the open collection stays even if the listing lacks it.
  def("fact/library.collections.loaded", (v, d, { list }) => {
    const lib = d.library;
    const items = Array.isArray(list) ? list : [];
    const order = items.map((c) => keyOf(c.path));
    const byPath = {};
    items.forEach((c, i) => (byPath[order[i]] = lib.byPath[order[i]] === c ? lib.byPath[order[i]] : c));
    if (lib.open && lib.byPath[lib.open] && !(lib.open in byPath)) byPath[lib.open] = lib.byPath[lib.open];
    const sameOrder = sameList(lib.order, order);
    const sameMap = Object.keys(byPath).length === Object.keys(lib.byPath).length && Object.keys(byPath).every((k) => lib.byPath[k] === byPath[k]);
    return sameOrder && sameMap ? same(v, d) : same(v, with_(d, { library: with_(lib, { order: sameOrder ? lib.order : order, byPath: sameMap ? lib.byPath : byPath }) }));
  });
  /// A collection is opened (null: none is). Its object replaces the one held under its key, so the listing's tile and the open one are the same copy.
  def("fact/library.open.set", (v, d, { collection }) => {
    const lib = d.library;
    if (!collection) return same(v, lib.open === null ? d : with_(d, { library: with_(lib, { open: null }) }));
    const k = keyOf(collection.path);
    const byPath = lib.byPath[k] === collection ? lib.byPath : Object.assign({}, lib.byPath, { [k]: collection });
    return same(v, with_(d, { library: with_(lib, { open: k, byPath }) }));
  });
  /// A few fields of the open collection changed (its count after a scan, its cover): the one copy changes, so the listing sees it too; the same values
  /// change nothing, and no collection open = nothing.
  def("fact/library.open.patch", (v, d, { patch }) => {
    const lib = d.library;
    const o = lib.open && lib.byPath[lib.open];
    if (!o) return same(v, d);
    const next = with_(o, patch);
    return same(v, next === o ? d : with_(d, { library: with_(lib, { byPath: Object.assign({}, lib.byPath, { [lib.open]: next }) }) }));
  });
  def("title.set", (v, d, { parts }) => {
    const list = Array.isArray(parts) ? parts : [];
    return same(sameList(v.titleParts, list) ? v : with_(v, { titleParts: list.slice() }), d);
  });
  def("fact/tasks.set", (v, d, { path, value, del }) => {
    const tasks = setIn(d.tasks, path, value, !!del);
    return same(v, tasks === d.tasks ? d : with_(d, { tasks }));
  });
  def("fact/marks.set", (v, d, { path, value, del }) => {
    const marks = setIn(d.marks, path, value, !!del);
    return same(v, marks === d.marks ? d : with_(d, { marks }));
  });
  /// Many photos marked as having a render at once (the backend's answer for a whole collection): one change, not one per photo.
  def("fact/marks.rendered.add", (v, d, { keys }) => {
    const cur = d.marks.rendered;
    let next = null;
    for (const k of keys || []) if (!cur[k]) (next ||= Object.assign({}, cur))[k] = true;
    return next ? same(v, with_(d, { marks: with_(d.marks, { rendered: next }) })) : same(v, d);
  });
  def("fact/profiles.loaded", (v, d, { model, names }) => {
    const list = Array.isArray(names) ? names : [];
    const had = d.profiles[model];
    return had && sameList(had, list) ? same(v, d) : same(v, with_(d, { profiles: Object.assign({}, d.profiles, { [model]: list.slice() }) }));
  });
  /// What the open reply said about a photo's shape: the displayed aspect (width / height, EXIF orientation applied, before a user quarter-turn) and
  /// the full sensor size, display-oriented. `patch` has any of aspect, w, h (null clears it).
  def("fact/shape.set", (v, d, { path, patch }) => {
    const k = keyOf(path);
    const cur = d.photos[k] || {};
    const shape = Object.assign({}, cur.shape);
    let changed = false;
    for (const f of Object.keys(patch || {})) {
      const want = patch[f] === null ? undefined : patch[f];
      if (shape[f] === want) continue;
      changed = true;
      if (want === undefined) delete shape[f];
      else shape[f] = want;
    }
    if (!changed) return same(v, d);
    const next = Object.assign({}, cur);
    if (Object.keys(shape).length) next.shape = shape;
    else delete next.shape;
    const photos = Object.assign({}, d.photos);
    if (Object.keys(next).length) photos[k] = next;
    else delete photos[k];
    return same(v, with_(d, { photos }));
  });
  def("develop.context.set", (v, d, { context }) => same(v.develop.context === (context || null) ? v : with_(v, { develop: with_(v.develop, { context: context || null }) }), d));
  /// A few fields of the open context changed (the position, the shown position); the same values change nothing.
  def("develop.context.patch", (v, d, { patch }) => {
    const c = v.develop.context;
    if (!c) return same(v, d);
    const next = with_(c, patch);
    return same(next === c ? v : with_(v, { develop: with_(v.develop, { context: next }) }), d);
  });
  def("develop.set", (v, d, { path, value, del }) => {
    const dev = setIn(v.develop, path, value, !!del);
    return same(dev === v.develop ? v : with_(v, { develop: dev }), d);
  });
  def("prefs.set", (v, d, { path, value, del }) => {
    const prefs = setIn(v.prefs, path, value, !!del);
    return same(prefs === v.prefs ? v : with_(v, { prefs }), d);
  });
  def("hdr.set", (v, d, { path, value, del }) => {
    const hdr = setIn(v.hdr, path, value, !!del);
    return same(hdr === v.hdr ? v : with_(v, { hdr }), d);
  });
  def("analysis.photo.set", (v, d, { path }) => same(with_(v, { analysis: with_(v.analysis, { photo: path || null }) }), d));
  def("analysis.chips.set", (v, d, { chips }) => same(with_(v, { analysis: with_(v.analysis, { chips: sameList(v.analysis.chips, chips) ? v.analysis.chips : chips.slice() }) }), d));
  def("analysis.subs.set", (v, d, { ids }) => same(with_(v, { analysis: with_(v.analysis, { subsOpen: sameList(v.analysis.subsOpen, ids) ? v.analysis.subsOpen : ids.slice() }) }), d));
  /// The Import screen's keyed records (the background verify of each import, the finished-import cards) set or removed at a path.
  def("fact/import.set", (v, d, { path, value, del }) => {
    const next = setIn(d.import, path, value, !!del);
    return same(v, next === d.import ? d : with_(d, { import: next }));
  });
  def("fact/import.devices.loaded", (v, d, { devices }) => same(v, imp(d, { devices: devices || [] })));
  def("fact/import.groups.loaded", (v, d, { groups }) => same(v, imp(d, { groups: groups || [] })));
  // The card files already in the library (#795): card path (canonical) -> { collection, in_locked }.
  def("fact/import.dups.loaded", (v, d, { dups }) => {
    const next = dups || {};
    const cur = d.import.dups;
    const a = Object.keys(next);
    const same_ = a.length === Object.keys(cur).length && a.every((k) => cur[k] && cur[k].collection === next[k].collection && cur[k].in_locked === next[k].in_locked);
    return same_ ? same(v, d) : same(v, imp(d, { dups: next }));
  });
  def("fact/import.skipped.loaded", (v, d, { skipped }) => same(v, imp(d, { skipped: skipped || [] })));
  def("fact/import.progress.set", (v, d, { key, progress }) => {
    const p = progress === undefined ? null : progress;
    return d.import.importing[key] === p && key in d.import.importing ? same(v, d) : same(v, imp(d, { importing: Object.assign({}, d.import.importing, { [key]: p }) }));
  });
  def("fact/import.progress.clear", (v, d, { key }) => {
    if (!(key in d.import.importing)) return same(v, d);
    const next = Object.assign({}, d.import.importing);
    delete next[key];
    return same(v, imp(d, { importing: next }));
  });
  def("import.device.set", (v, d, { volumeId }) => same(with_(v, { import: with_(v.import, { device: volumeId || null }) }), d));
  def("import.expanded.set", (v, d, { keys }) => same(with_(v, { import: with_(v.import, { expanded: sameList(v.import.expanded, keys) ? v.import.expanded : keys.slice() }) }), d));
  // The import-action-view's basket (#794).
  const emptyBasket = { keys: [], name: "", edited: false, step: "images", excluded: [], root: "", sub: "", subOn: true, deleteAfter: false, target: "", renameOn: false, renameText: "", autoWb: false, autoColor: false, stay: false };
  const bsk = (v, patch) => with_(v, { import: with_(v.import, { basket: with_(v.import.basket, patch) }) });
  def("import.basket.add", (v, d, { key }) => same(v.import.basket.keys.includes(key) ? v : bsk(v, { keys: v.import.basket.keys.concat([key]) }), d));
  def("import.basket.remove", (v, d, { key }) => {
    const b = v.import.basket;
    if (!b.keys.includes(key)) return same(v, d);
    const keys = b.keys.filter((k) => k !== key);
    return same(keys.length ? bsk(v, { keys }) : with_(v, { import: with_(v.import, { basket: emptyBasket }) }), d);
  });
  def("import.basket.clear", (v, d) => same(v.import.basket.keys.length || v.import.basket.edited ? with_(v, { import: with_(v.import, { basket: emptyBasket }) }) : v, d));
  def("import.basket.name.set", (v, d, { name }) => {
    const b = v.import.basket;
    const edited = !!name;
    return same(b.name === (name || "") && b.edited === edited ? v : bsk(v, { name: name || "", edited }), d);
  });
  def("import.basket.deleteAfter.set", (v, d, { on }) => same(v.import.basket.deleteAfter === !!on ? v : bsk(v, { deleteAfter: !!on }), d));
  def("import.basket.renameOn.set", (v, d, { on }) => same(v.import.basket.renameOn === !!on ? v : bsk(v, { renameOn: !!on }), d));
  def("import.basket.renameText.set", (v, d, { text }) => same(v.import.basket.renameText === (text || "") ? v : bsk(v, { renameText: text || "" }), d));
  def("import.basket.autoWb.set", (v, d, { on }) => same(v.import.basket.autoWb === !!on ? v : bsk(v, { autoWb: !!on }), d));
  def("import.basket.autoColor.set", (v, d, { on }) => same(v.import.basket.autoColor === !!on ? v : bsk(v, { autoColor: !!on }), d));
  def("import.basket.stay.set", (v, d, { on }) => same(v.import.basket.stay === !!on ? v : bsk(v, { stay: !!on }), d));
  def("import.basket.target.set", (v, d, { target }) => same(v.import.basket.target === (target || "") ? v : bsk(v, { target: target || "" }), d));
  // A photo taken out of the import (R15): its path joins `excluded` (on: true) or leaves it. The event's own list never reads this.
  def("import.basket.exclude.set", (v, d, { path, on }) => {
    const cur = v.import.basket.excluded || [];
    if (cur.includes(path) === !!on) return same(v, d);
    return same(bsk(v, { excluded: on ? cur.concat([path]) : cur.filter((p) => p !== path) }), d);
  });
  // Where the import goes (R17 to R19): the collection (`root`), the subfolder text (`sub`, levels split on /) and whether the box is on. `target` is the
  // full path they make, written by the card when the backend has resolved it.
  def("import.basket.place.set", (v, d, { root, sub, on }) => {
    const b = v.import.basket;
    return same(b.root === root && b.sub === (sub || "") && b.subOn === !!on ? v : bsk(v, { root, sub: sub || "", subOn: !!on }), d);
  });
  def("import.basket.sub.set", (v, d, { sub }) => same(v.import.basket.sub === (sub || "") ? v : bsk(v, { sub: sub || "" }), d));
  def("import.basket.subOn.set", (v, d, { on }) => same(v.import.basket.subOn === !!on ? v : bsk(v, { subOn: !!on }), d));
  // An event leaves the import: its photos stop being "left out" in one step (`paths`: all the event's files).
  def("import.basket.exclude.drop", (v, d, { paths }) => {
    const cur = v.import.basket.excluded || [];
    const drop = new Set(paths);
    const keep = cur.filter((p) => !drop.has(p));
    return same(keep.length === cur.length ? v : bsk(v, { excluded: keep }), d);
  });
  // The card shows one step at a time (R7): "images" | "options" | "confirm". A basket stored before this had `open` and no `step`: it reads as "images".
  def("import.basket.step.set", (v, d, { id }) => {
    if (!["images", "options", "confirm"].includes(id)) return same(v, d);
    return same(v.import.basket.step === id ? v : bsk(v, { step: id }), d);
  });
  // "Import duplicates anyway" for an event (#795): toggled by the event's key.
  def("import.anyway.toggle", (v, d, { key }) => {
    const cur = v.import.anyway;
    return same(with_(v, { import: with_(v.import, { anyway: cur.includes(key) ? cur.filter((k) => k !== key) : cur.concat([key]) }) }), d);
  });
  def("import.selected.set", (v, d, { keys }) => same(with_(v, { import: with_(v.import, { selected: sameList(v.import.selected, keys) ? v.import.selected : keys.slice() }) }), d));
  def("fact/settings.loaded", (v, d, { settings }) => same(v, with_(d, { settings: settings || null })));
  def("settings.section.set", (v, d, { section }) => same(with_(v, { settings: with_(v.settings, { section }) }), d));
  // the plan carries the image counts of every collection (#1059): plan and counts are one fact, so Home is drawn once, with its sizes
  def("fact/home.loaded", (v, d, { home }) => same(v, with_(d, { home: with_(d.home, { data: home || null, counts: home && home.counts ? home.counts : d.home.counts }) })));
  def("fact/stacks.cached", (v, d, { collection, stacks }) => same(v, with_(d, { cache: with_(d.cache, { [keyOf(collection)]: stacks }) })));
  def("fact/stacks.dropped", (v, d, { collection }) => {
    const k = keyOf(collection);
    if (!(k in d.cache)) return same(v, d);
    const cache = Object.assign({}, d.cache);
    delete cache[k];
    return same(v, with_(d, { cache }));
  });
  // A decode refused this photo's camera (#1087): the engine's sentence rides on the photo, for its tile. The same sentence again changes nothing.
  def("fact/photo.undevelopable", (v, d, { path, why }) => {
    const k = keyOf(path);
    const cur = d.photos[k];
    if (!k || !why || (cur && cur.undevelopable === why)) return same(v, d);
    return same(v, with_(d, { photos: Object.assign({}, d.photos, { [k]: Object.assign({}, cur, { undevelopable: why }) }) }));
  });
  def("fact/photo.flag.changed", (v, d, { changes }) => {
    // each change is { path, after }: 0 clears the flag. Idempotent: a change to what the mirror holds is not a change.
    let photos = d.photos;
    for (const c of changes) {
      const k = keyOf(c.path);
      const cur = photos[k];
      const flag = c.after || 0;
      if ((cur ? cur.flag || 0 : 0) === flag) continue;
      if (photos === d.photos) photos = Object.assign({}, photos);
      photos[k] = Object.assign({}, cur, { flag });
    }
    return same(v, with_(d, { photos }));
  });

  /// A collection's flags as library_flags returns them (path -> 1 or -1): every flag is replaced by these.
  def("fact/flags.loaded", (v, d, { flags }) => {
    const photos = {};
    for (const k of Object.keys(d.photos)) {
      const rest = Object.assign({}, d.photos[k]);
      delete rest.flag;
      if (Object.keys(rest).length) photos[k] = rest;
    }
    for (const p of Object.keys(flags || {})) if (flags[p]) photos[keyOf(p)] = Object.assign({}, photos[keyOf(p)], { flag: flags[p] });
    return same(v, with_(d, { photos }));
  });
  // The per-photo fields that are not the flag (stored dimensions, colour label, hand score) are held the same way: `fact/<plural>.loaded`
  // replaces the whole set (or, with replace: false, adds to it), `fact/<plural>.set` sets or clears one photo's value. One factory,
  // one type name each, and each type has its own cases.
  const defField = (plural, field, argName) => {
    const strip = (photos) => {
      const out = {};
      for (const k of Object.keys(photos)) {
        const rest = Object.assign({}, photos[k]);
        delete rest[field];
        if (Object.keys(rest).length) out[k] = rest;
      }
      return out;
    };
    def(`fact/${plural}.loaded`, (v, d, args) => {
      const map = args[argName] || {};
      const photos = args.replace === false ? Object.assign({}, d.photos) : strip(d.photos);
      for (const p of Object.keys(map)) if (map[p] !== undefined && map[p] !== null) photos[keyOf(p)] = Object.assign({}, photos[keyOf(p)], { [field]: map[p] });
      return same(v, with_(d, { photos }));
    });
    def(`fact/${plural}.set`, (v, d, { path, value }) => {
      const k = keyOf(path);
      const cur = d.photos[k];
      const had = cur ? cur[field] : undefined;
      const want = value === null ? undefined : value;
      if (had === want) return same(v, d);
      const photos = Object.assign({}, d.photos);
      const next = Object.assign({}, cur);
      if (want === undefined) delete next[field];
      else next[field] = want;
      if (Object.keys(next).length) photos[k] = next;
      else delete photos[k];
      return same(v, with_(d, { photos }));
    });
  };
  defField("dims", "dims", "dims");
  defField("labels", "label", "labels");
  // What the grid card's cover and marks depend on besides the flags and scores: a photo's bracket role (the map of Lightroom's HDR sets; an
  // "ignored" role hides a file Storylight cannot read), a file that cannot be decoded (the reason), and a copy that failed the verify (the reason)
  defField("brackets", "bracket", "brackets");
  defField("undecodables", "undecodable", "undecodable");
  defField("verifyfails", "verifyFailed", "verifyFailed");
  defField("scores", "score", "scores");
  // The collection shortlist (#839): the photo's `shortlisted`, true or absent; `fact/shortlists.set` takes value true, or null to take it off.
  defField("shortlists", "shortlisted", "shortlist");
  // The quality scores of the open collection, keyed by filename (not path: a collection's files are unique by name): filename -> the
  // record the scorer returned. `replace` as for the fields above.
  def("fact/quality.loaded", (v, d, { scores, replace }) => same(v, with_(d, { quality: replace === false ? Object.assign({}, d.quality, scores || {}) : Object.assign({}, scores || {}) })));
  def("fact/quality.set", (v, d, { filename, value }) => {
    const want = value === null ? undefined : value;
    if (d.quality[filename] === want) return same(v, d);
    const quality = Object.assign({}, d.quality);
    if (want === undefined) delete quality[filename];
    else quality[filename] = want;
    return same(v, with_(d, { quality }));
  });
  // The Develop edit of the photo on the bench. A value is replaced, never edited in place (a mask list or an auto proposal is a new
  // array/object each time), so an unchanged key keeps its identity and a snapshot is a shallow copy.
  def("develop/edit.set", (v, d, { key, value }) => (Object.is(d.edit[key], value) && key in d.edit ? same(v, d) : same(v, with_(d, { edit: Object.assign({}, d.edit, { [key]: value }) }))));
  def("develop/edit.loaded", (v, d, { edit }) => same(v, with_(d, { edit: Object.assign({}, edit || {}) })));
  /// Flags of photos outside the open collection (a Home filler's folder), added to what is held.
  def("fact/flags.merged", (v, d, { flags }) => table["fact/photo.flag.changed"](v, d, { changes: Object.keys(flags || {}).map((p) => ({ path: p, after: flags[p] })) }));

  // --- data: a request that changes the catalog (3.2): optimistic change, then confirm or roll back ---
  def("request/photo.flag.set", (v, d, { id, paths, flag }) => {
    const before = {};
    const photos = Object.assign({}, d.photos);
    for (const p of paths) {
      const k = keyOf(p);
      before[k] = d.photos[k] ? d.photos[k].flag || 0 : 0;
      photos[k] = Object.assign({}, d.photos[k], { flag: flag || 0 });
    }
    return same(v, with_(d, { photos, pending: Object.assign({}, d.pending, { [id]: { paths: paths.map(keyOf), before, flag: flag || 0 } }) }));
  });
  def("request/confirmed", (v, d, { id }) => {
    if (!d.pending[id]) return same(v, d); // confirmed twice, or by the fact first: nothing to do
    const pending = Object.assign({}, d.pending);
    delete pending[id];
    return same(v, with_(d, { pending }));
  });
  def("request/refused", (v, d, { id }) => {
    const p = d.pending[id];
    if (!p) return same(v, d);
    let photos = d.photos;
    // a path is put back only if it still holds the flag this request set: press P then X fast and let the P fail, and the photo
    // keeps the X
    for (const k of p.paths) {
      if (((photos[k] || {}).flag || 0) !== p.flag) continue;
      if (photos === d.photos) photos = Object.assign({}, photos);
      photos[k] = Object.assign({}, photos[k], { flag: p.before[k] });
    }
    const pending = Object.assign({}, d.pending);
    delete pending[id];
    return same(v, with_(d, { photos, pending }));
  });

  // The names of the types, for the test run and the dev log.
  S.types = () => Object.keys(table);

  if (typeof module !== "undefined" && module.exports) module.exports = S;
})(typeof window !== "undefined" ? window : globalThis);
