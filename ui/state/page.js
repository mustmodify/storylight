// The page's store (docs/design/view-state.md 3.1): the one place the page makes the store from ui/state/state.js and hands it
// to the rest of the UI as `SL`. This is the only file in ui/state/ that touches the page (requestAnimationFrame, performance);
// the others run in Node as well, and tools/state-test/run.js does not load this one.
//
//   SL.dispatch({ type, ... })      the only way to change view or data
//   SL.render(fn)                   fn(next, prev) runs once per frame in which something changed
//   SL.flagOf(path)                 1 pick, -1 reject, 0 none
//   SL.actionLog                    the dev action log: the last 500 dispatches { type, ms, frame }
//   SL.flagProxy                    the page's `flagMap`: a view over the store that reads and writes flags by key
(function () {
  "use strict";
  // ui-smoke runs a draw at the end of each dispatch (its checks read the screen right after a key press); the app waits for the
  // frame.
  const sync = !!window.__SL_SYNC_DRAW;
  const actionLog = [];
  const SL = SLState.createStore({
    schedule: sync ? (fn) => fn() : (fn) => requestAnimationFrame(fn),
    now: () => performance.now(),
    onLog: (row) => {
      actionLog.push(row);
      if (actionLog.length > 500) actionLog.shift();
    },
  });
  SL.actionLog = actionLog;
  SL.sync = sync;

  const photos = () => SL.getState().data.photos;
  SL.flagOf = (path) => (photos()[SLState.keyOf(path)] || {}).flag || 0;

  const flagAt = (k) => (typeof k === "string" ? (photos()[k] || {}).flag || undefined : undefined);
  const setFlag = (k, v) => {
    SL.dispatch({ type: "fact/photo.flag.changed", changes: [{ path: k, after: v || 0 }] }); // a write through the old object paints nothing, as before
    return true;
  };
  SL.flagProxy = new Proxy(
    {},
    {
      get: (_, k) => flagAt(k),
      set: (_, k, v) => setFlag(k, v),
      deleteProperty: (_, k) => setFlag(k, 0),
      has: (_, k) => flagAt(k) !== undefined,
      ownKeys: () => Object.keys(photos()).filter((k) => photos()[k].flag),
      getOwnPropertyDescriptor: (_, k) => (flagAt(k) === undefined ? undefined : { value: flagAt(k), enumerable: true, configurable: true, writable: true }),
    }
  );

  // A deep proxy over a tree in the store: a read gives the value (an object or array comes back as a proxy over its path, so aliases such as
  // `const m = state.merge; m.status = ...` still write through), a write goes to `write(path, value, del)`. For the old module objects whose
  // code changes them in place (hdrState). Plain objects and arrays only; anything else (a typed array, a Map) is stored and returned as it is.
  SL.deepProxy = (read, write, path = [], cache = new Map()) => {
    // The same path gives the same proxy until a value is ASSIGNED at that path or above it, so the identity checks the old code makes
    // (`if (state.elig !== mine) return` after an await) still tell "replaced" from "changed in place".
    const key = path.join("\u0000");
    const hit = cache.get(key);
    if (hit) return hit;
    const here = () => path.reduce((o, k) => (o == null ? undefined : o[k]), read());
    const plain = (v) => v !== null && typeof v === "object" && (Array.isArray(v) || Object.getPrototypeOf(v) === Object.prototype);
    const raw = (v) => {
      if (v && v.__slDeepPath) return v.__slDeepPath.reduce((o, k) => (o == null ? undefined : o[k]), read());
      if (Array.isArray(v)) return v.some((x) => x && typeof x === "object") ? v.map(raw) : v;
      if (plain(v)) {
        let out = null;
        for (const k of Object.keys(v)) {
          const r = v[k] && typeof v[k] === "object" ? raw(v[k]) : v[k];
          if (r !== v[k]) (out ||= Object.assign({}, v))[k] = r;
        }
        return out || v;
      }
      return v;
    };
    const evict = (p) => {
      const prefix = p.join("\u0000");
      for (const k of [...cache.keys()]) if (k === prefix || k.startsWith(prefix + "\u0000")) cache.delete(k);
    };
    const start = here();
    const proxy = new Proxy(Array.isArray(start) ? [] : {}, {
      get: (_, k) => {
        if (k === "__slDeepPath") return path;
        const o = here();
        if (o == null) return undefined;
        const v = o[k];
        return plain(v) ? SL.deepProxy(read, write, path.concat([k]), cache) : v;
      },
      set: (_, k, v) => {
        evict(path.concat([k]));
        write(path.concat([k]), raw(v), false);
        return true;
      },
      deleteProperty: (_, k) => {
        evict(path.concat([k]));
        write(path.concat([k]), undefined, true);
        return true;
      },
      has: (_, k) => (here() != null && k in here()),
      ownKeys: () => (here() == null ? [] : Reflect.ownKeys(here())),
      getOwnPropertyDescriptor: (_, k) => {
        const o = here();
        if (o == null || !(k in Object(o))) return undefined;
        const d = Object.getOwnPropertyDescriptor(o, k);
        if (!d) return undefined;
        return Array.isArray(o) && k === "length" ? { value: o.length, writable: true, enumerable: false, configurable: false } : { value: o[k], writable: true, enumerable: d.enumerable, configurable: true };
      },
    });
    cache.set(key, proxy);
    return proxy;
  };
  // Develop's screen options (developTab, bypassTab, cropToolOn, cropGuide, cropAspect, wbEyedropperOn) as accessors over view.develop; the zoom
  // centres as a deep proxy over its array (an assignment gives a fresh one, so the identity rule of deepProxy holds). Writes draw.
  const devOpt = (name, field) =>
    Object.defineProperty(window, name, {
      configurable: true,
      get: () => SL.getState().view.develop[field],
      set: (value) => SL.dispatch({ type: "develop.set", path: [field], value }),
    });
  devOpt("developTab", "tab");
  devOpt("bypassTab", "bypassTab");
  devOpt("cropToolOn", "cropOn");
  devOpt("cropGuide", "cropGuide");
  devOpt("cropAspect", "cropAspect");
  devOpt("wbEyedropperOn", "wbOn");
  devOpt("wbPick", "wbPick"); // the last spot the eyedropper read, { path, x, y }: the reference "Match white balance…" matches to (#1095)
  devOpt("beforeAll", "beforeAll"); // the whole-photo Before is showing (#1092)
  // What the open photo's reply reported (D2): the profile the viewport rendered with, the lens profile and whether the correction is on are
  // view.develop.shown (the viewport's report, not edit values: the edit's own choices are developState.profile and .lens_correction); the
  // colour profiles of the camera model are data.profiles[model]; the photo's displayed aspect and full size are data.photos[path].shape.
  const shownOpt = (name, field) =>
    Object.defineProperty(window, name, {
      configurable: true,
      get: () => SL.getState().view.develop.shown[field],
      set: (value) => SL.dispatch({ type: "develop.set", path: ["shown", field], value }),
    });
  shownOpt("currentProfile", "profile");
  shownOpt("lensProfile", "lensProfile");
  shownOpt("lensOn", "lensOn");
  shownOpt("lensReason", "lensReason"); // why there is no profile (#1084): the line to show, and which case it is
  shownOpt("lensKind", "lensKind");
  Object.defineProperty(window, "availableProfiles", {
    configurable: true,
    get: () => SL.getState().data.profiles[SL.getState().view.develop.model] || [],
    set: (names) => SL.dispatch({ type: "fact/profiles.loaded", model: SL.getState().view.develop.model, names }),
  });
  const shapeOf = () => {
    // (before any photo is open the facts live under a placeholder name, so a write is never lost)
    const p = (typeof currentDevelopPath === "undefined" ? null : currentDevelopPath) || "(no photo)";
    const e = SL.getState().data.photos[SLState.keyOf(p)];
    return { path: p, shape: (e && e.shape) || {} };
  };
  Object.defineProperty(window, "fullDims", {
    configurable: true,
    get: () => {
      const { shape } = shapeOf();
      return shape.w > 0 ? { w: shape.w, h: shape.h } : null;
    },
    set: (v) => {
      SL.dispatch({ type: "fact/shape.set", path: shapeOf().path, patch: v ? { w: v.w, h: v.h } : { w: null, h: null } });
    },
  });
  Object.defineProperty(window, "baseDisplayAspect", {
    configurable: true,
    get: () => shapeOf().shape.aspect || 1.5,
    set: (a) => {
      SL.dispatch({ type: "fact/shape.set", path: shapeOf().path, patch: { aspect: a } });
    },
  });
  // Develop's context and the open photo's edit-life (D3), as accessors over view.develop: the context (one snapshot value; its fields change
  // through patchDevelopContext, a static check bans property writes), the open photo's path, and the four flags/slot of the edit's life.
  Object.defineProperty(window, "developContext", {
    configurable: true,
    get: () => SL.getState().view.develop.context,
    set: (context) => SL.dispatch({ type: "develop.context.set", context }),
  });
  window.patchDevelopContext = (patch) => SL.dispatch({ type: "develop.context.patch", patch });
  Object.defineProperty(window, "currentDevelopPath", {
    configurable: true,
    get: () => SL.getState().view.develop.photo,
    set: (path) => SL.dispatch({ type: "develop.set", path: ["photo"], value: path || null }),
  });
  const lifeProp = (name, field) =>
    Object.defineProperty(window, name, {
      configurable: true,
      get: () => SL.getState().view.develop.life[field],
      set: (value) => SL.dispatch({ type: "develop.set", path: ["life", field], value }),
    });
  lifeProp("developEditLoaded", "editLoaded");
  lifeProp("developPictureReady", "pictureReady");
  lifeProp("touchedBeforePicture", "touched");
  lifeProp("pendingDevelopEdit", "pending");

  // The Info and Tech cards (D4): the caption's photo and saved text, and the tech rows, as accessors over view.develop.
  Object.defineProperty(window, "captionPath", {
    configurable: true,
    get: () => SL.getState().view.develop.caption.path,
    set: (path) => SL.dispatch({ type: "develop.set", path: ["caption", "path"], value: path || null }),
  });
  Object.defineProperty(window, "captionSaved", {
    configurable: true,
    get: () => SL.getState().view.develop.caption.saved,
    set: (text) => SL.dispatch({ type: "develop.set", path: ["caption", "saved"], value: text == null ? "" : text }),
  });
  Object.defineProperty(window, "techRows", {
    configurable: true,
    get: () => SL.getState().view.develop.techRows,
    set: (rows) => SL.dispatch({ type: "develop.set", path: ["techRows"], value: Array.isArray(rows) ? rows : [] }),
  });

  // Tasks and work-in-progress marks (VS8 batch 3), as accessors over data.tasks and data.marks. The Map- and Set-like ones answer the calls the old
  // objects did (has, get, set, delete, add, size); a whole list is replaced at once.
  const tasks = () => SL.getState().data.tasks;
  const marks = () => SL.getState().data.marks;
  Object.defineProperty(window, "tasksList", {
    configurable: true,
    get: () => tasks().list,
    set: (list) => SL.dispatch({ type: "fact/tasks.set", path: ["list"], value: Array.isArray(list) ? list : [] }),
  });
  Object.defineProperty(window, "syncTask", {
    configurable: true,
    get: () => tasks().sync,
    set: (id) => SL.dispatch({ type: "fact/tasks.set", path: ["sync"], value: id === undefined ? null : id }),
  });
  const mapOver = (read, fact, slot) => {
    const m = {
      has: (k) => String(k) in read(),
      get: (k) => read()[String(k)],
      set(k, v) {
        SL.dispatch({ type: fact, path: [slot, String(k)], value: v });
        return m;
      },
      delete: (k) => (String(k) in read() ? (SL.dispatch({ type: fact, path: [slot, String(k)], del: true }), true) : false),
      get size() {
        return Object.keys(read()).length;
      },
      clear: () => (Object.keys(read()).length ? SL.dispatch({ type: fact, path: [slot], value: {} }) : undefined),
      keys: () => Object.keys(read())[Symbol.iterator](),
      entries: () => Object.entries(read())[Symbol.iterator](),
      forEach: (fn) => Object.entries(read()).forEach(([k, v]) => fn(v, k, m)),
      [Symbol.iterator]: () => Object.entries(read())[Symbol.iterator](),
    };
    return m;
  };
  const exportsMap = mapOver(() => tasks().exports, "fact/tasks.set", "exports");
  const changeMap = mapOver(() => marks().change, "fact/marks.set", "change");
  const staleMap = mapOver(() => marks().stale, "fact/marks.set", "stale");
  Object.defineProperty(window, "exportsRunning", { configurable: true, get: () => exportsMap });
  // The Import screen's keyed records (VS8 batch 4): each import's background verify and the finished-import cards, Map-like over data.import.
  const verifiesMap = mapOver(() => SL.getState().data.import.verifies, "fact/import.set", "verifies");
  const doneCardsMap = mapOver(() => SL.getState().data.import.doneCards, "fact/import.set", "doneCards");
  // The open stack (VS8 batch 6a), DERIVED from the store and not kept: the stack is data.stacks[view.library.stack], the drawer's stack is that stack
  // with its frames in the order shown, and the frames of the open stack are those. The setters are for code that builds a stack outside the scan
  // (the checks): they put the stack among the open collection's stacks and name it open.
  Object.defineProperty(window, "openLoupeG", {
    configurable: true,
    get: () => {
      const st = SL.getState();
      const k = st.view.library.stack;
      return k ? SLState.stackByKey(st.view, st.data, k) : null; // the Grid view's synthetic stack is derived, not one of data.stacks (#839)
    },
    set: (g) => {
      if (!g) {
        SL.dispatch({ type: "library.stack.set", key: null });
        return;
      }
      SL.dispatch({ type: "fact/stack.put", stack: g });
      SL.dispatch({ type: "library.stack.set", key: g.key || "(open stack)" });
      SL.dispatch({ type: "library.drawerOrder.set", names: (g.frames || []).map((f) => f.filename) }); // the order a check hands it is the order shown
    },
  });
  // previewView, { g, path } while preview-view shows: level 3 of the open stack, on the photo the cursor is on. Derived and live (a merge that moves the
  // open stack leaves it on the same photo, in the survivor, by reconcile). The object is kept while g and path are the same.
  let pvCache = { g: null, path: null, obj: null };
  Object.defineProperty(window, "previewView", {
    configurable: true,
    get: () => {
      const st = SL.getState();
      const lib = st.view.library;
      const g = lib.level === 3 && lib.stack ? SLState.stackByKey(st.view, st.data, lib.stack) : null;
      if (!g || !lib.photo) return null;
      if (pvCache.g !== g || pvCache.path !== lib.photo) pvCache = { g, path: lib.photo, obj: { g, path: lib.photo } };
      return pvCache.obj;
    },
    set: () => {},
  });
  Object.defineProperty(window, "openDrawerGd", {
    configurable: true,
    get: () => (typeof displayedStack === "function" ? displayedStack() : null),
    set: () => {},
  });
  // loupeFrames, the open stack's frames in the order shown: the same selector. Its setter is for the checks, which hand the drawer a list: it puts the
  // list as the open stack's frames (a stack is made if none is open).
  Object.defineProperty(window, "loupeFrames", {
    configurable: true,
    get: () => (typeof displayedStack === "function" && displayedStack() ? displayedStack().frames : []),
    set: (list) => {
      const g = window.openLoupeG;
      const frames = Array.isArray(list) ? list : [];
      if (!g && !frames.length) return;
      if (g && !frames.length) {
        SL.dispatch({ type: "library.stack.set", key: null }); // no frames open = no stack open
        return;
      }
      window.openLoupeG = Object.assign({}, g || {}, { key: g ? g.key : "(open stack)", frames });
    },
  });
  Object.defineProperty(window, "openStackFrames", {
    configurable: true,
    get: () => (typeof displayedStack === "function" && displayedStack() ? displayedStack().frames : []),
    set: () => {},
  });

  // The library (VS8 batch 5): the listing, the open collection, its sub-collections, the grouping parameters, the hand orders held during a scan,
  // and the window title's parts. The stored objects come back as they are; the open collection's fields change through patchOpenCollection.
  const lib = () => SL.getState().data.library;
  const libProp = (name, field, empty) =>
    Object.defineProperty(window, name, {
      configurable: true,
      get: () => lib()[field],
      set: (value) => SL.dispatch({ type: "fact/library.set", path: [field], value: value === undefined ? empty : value }),
    });
  // `collections` is the listing as a list of the collections, built from the one copy of each (byPath) in the listing's order, once per change of either
  let listingCache = { order: null, byPath: null, list: [] };
  Object.defineProperty(window, "collections", {
    configurable: true,
    get: () => {
      const l = lib();
      if (listingCache.order !== l.order || listingCache.byPath !== l.byPath) listingCache = { order: l.order, byPath: l.byPath, list: l.order.map((k) => l.byPath[k]) };
      return listingCache.list;
    },
    set: (list) => SL.dispatch({ type: "fact/library.collections.loaded", list: Array.isArray(list) ? list : [] }),
  });
  Object.defineProperty(window, "openCollection", {
    configurable: true,
    get: () => {
      const l = lib();
      return l.open ? l.byPath[l.open] || null : null;
    },
    set: (c) => SL.dispatch({ type: "fact/library.open.set", collection: c || null }),
  });
  libProp("scanActive", "scanning", false); // a scan of the open collection is running (the folder's grouping job)
  libProp("childCollections", "children", []);
  libProp("stackingParams", "params", { gap_secs: 120, max_distance: 12 });
  const heldMap = mapOver(() => lib().held, "fact/library.set", "held");
  Object.defineProperty(window, "heldOrders", { configurable: true, get: () => heldMap });
  window.patchOpenCollection = (patch) => SL.dispatch({ type: "fact/library.open.patch", patch });
  Object.defineProperty(window, "titleParts", {
    configurable: true,
    get: () => SL.getState().view.titleParts,
    set: (parts) => SL.dispatch({ type: "title.set", parts }),
  });
  Object.defineProperty(window, "verifies", { configurable: true, get: () => verifiesMap });
  Object.defineProperty(window, "doneCards", { configurable: true, get: () => doneCardsMap });
  Object.defineProperty(window, "changeMarks", { configurable: true, get: () => changeMap });
  Object.defineProperty(window, "renderStale", { configurable: true, get: () => staleMap });
  const renderedSetLike = {
    has: (k) => String(k) in marks().rendered,
    add(k) {
      SL.dispatch({ type: "fact/marks.rendered.add", keys: [String(k)] });
      return renderedSetLike;
    },
    addMany: (keys) => SL.dispatch({ type: "fact/marks.rendered.add", keys: Array.from(keys, String) }),
    delete: (k) => (String(k) in marks().rendered ? (SL.dispatch({ type: "fact/marks.set", path: ["rendered", String(k)], del: true }), true) : false),
    clear: () => SL.dispatch({ type: "fact/marks.set", path: ["rendered"], value: {} }),
    get size() {
      return Object.keys(marks().rendered).length;
    },
    keys: () => Object.keys(marks().rendered)[Symbol.iterator](),
    [Symbol.iterator]: () => Object.keys(marks().rendered)[Symbol.iterator](),
  };
  Object.defineProperty(window, "renderedSet", { configurable: true, get: () => renderedSetLike });

  // The app's own facts (VS8 batch 2) as accessors over data.app: the stored object comes back as it is (they are replaced, not changed in
  // place); keymapOverrides is a deep proxy, because the keymap editor writes one action at a time.
  const appOpt = (name) =>
    Object.defineProperty(window, name, {
      configurable: true,
      get: () => SL.getState().data.app[name],
      set: (value) => SL.dispatch({ type: "fact/app.set", path: [name], value }),
    });
  for (const name of ["registryBindings", "devSettings", "devServer", "devModeOn", "buildInfo", "settingsClipboard", "vibeList"]) appOpt(name);
  const keymapProxy = () => SL.deepProxy(() => SL.getState().data.app, (path, value, del) => SL.dispatch({ type: "fact/app.set", path, value, del }), ["keymapOverrides"]);
  let keymapOverridesProxy = keymapProxy();
  Object.defineProperty(window, "keymapOverrides", {
    configurable: true,
    get: () => keymapOverridesProxy,
    set: (o) => {
      SL.dispatch({ type: "fact/app.set", path: ["keymapOverrides"], value: o && typeof o === "object" ? o : {} });
      keymapOverridesProxy = keymapProxy();
    },
  });

  // Per-viewer options (VS8 batch 1) as accessors over view.prefs: the old names keep working, writes draw.
  const prefOpt = (name, field) =>
    Object.defineProperty(window, name, {
      configurable: true,
      get: () => SL.getState().view.prefs[field],
      set: (value) => SL.dispatch({ type: "prefs.set", path: [field], value }),
    });
  prefOpt("redNoticeDismissed", "redNoticeDismissed");
  prefOpt("sidecarNoticeDismissed", "sidecarNoticeDismissed");
  prefOpt("lrWarningDismissed", "lrWarningDismissed");
  prefOpt("vibeStrength", "vibeStrength");
  prefOpt("vibePooled", "vibePooled");
  prefOpt("autoFixStrength", "autoFixStrength");
  prefOpt("autoParts", "autoParts");
  prefOpt("mixerBand", "mixerBand");
  prefOpt("gradeWheel", "gradeWheel");
  // sectionCollapsed was a Map of section index -> collapsed: the same calls over the store
  const secs = () => SL.getState().view.prefs.sectionCollapsed;
  const sectionMap = {
    has: (i) => String(i) in secs(),
    get: (i) => secs()[String(i)],
    set(i, v) {
      SL.dispatch({ type: "prefs.set", path: ["sectionCollapsed", String(i)], value: !!v });
      return sectionMap;
    },
    delete: (i) => (String(i) in secs() ? (SL.dispatch({ type: "prefs.set", path: ["sectionCollapsed", String(i)], del: true }), true) : false),
  };
  Object.defineProperty(window, "sectionCollapsed", { configurable: true, get: () => sectionMap });

  const zoomProxy = () => SL.deepProxy(() => SL.getState().view.develop, (path, value, del) => SL.dispatch({ type: "develop.set", path, value, del }), ["zoomCentres"]);
  let zoomCentresProxy = zoomProxy();
  Object.defineProperty(window, "zoomCentres", {
    configurable: true,
    get: () => zoomCentresProxy,
    set: (list) => {
      SL.dispatch({ type: "develop.set", path: ["zoomCentres"], value: Array.isArray(list) ? Array.from(list, (c) => ({ cx: c.cx, cy: c.cy })) : [] });
      zoomCentresProxy = zoomProxy();
    },
  });

  SL.hdrProxy = SL.deepProxy(
    () => SL.getState().view.hdr,
    (path, value, del) => SL.dispatch({ type: "hdr.set", path, value, del })
  );

  // The Analysis view's loose variables, as accessors over the store: the photo it shows, the shown report's boxes, the
  // subsections opened (a Set over a view array, made on first use as StoreSet is defined further down). Writes draw.
  Object.defineProperty(window, "analysisPath", {
    configurable: true,
    get: () => SL.getState().view.analysis.photo,
    set: (p) => SL.dispatch({ type: "analysis.photo.set", path: p }),
  });
  Object.defineProperty(window, "analysisOverlay", {
    configurable: true,
    get: () => SL.getState().data.analysis.overlay,
    set: (o) => SL.dispatch({ type: "fact/analysis.overlay.loaded", overlay: o }),
  });
  let anSubs = null;
  Object.defineProperty(window, "analysisSubsOpen", {
    configurable: true,
    get: () => (anSubs ||= new SL.StoreSet(() => SL.getState().view.analysis.subsOpen, (ids) => SL.dispatch({ type: "analysis.subs.set", ids }))),
  });

  // The Import screen's loose variables, as accessors over the store: the cards found (devices), the card showing (device, by its
  // volume id in the view), the events on it (groups), the files an import leaves behind (cardSkipped), the events opened and ticked
  // (expanded, selected: Sets over view arrays) and the events importing (importing: a Map over data.import.importing). Writes draw.
  const imp = () => SL.getState().data.import;
  const impView = () => SL.getState().view.import;
  const factProp = (name, type, arg, field) =>
    Object.defineProperty(window, name, {
      configurable: true,
      get: () => imp()[field],
      set: (v) => SL.dispatch({ type, [arg]: v }),
    });
  factProp("devices", "fact/import.devices.loaded", "devices", "devices");
  factProp("groups", "fact/import.groups.loaded", "groups", "groups");
  factProp("cardSkipped", "fact/import.skipped.loaded", "skipped", "skipped");
  Object.defineProperty(window, "device", {
    configurable: true,
    get: () => imp().devices.find((d) => d.volume_id === impView().device) || null,
    set: (d) => SL.dispatch({ type: "import.device.set", volumeId: d ? d.volume_id : null }),
  });
  let impExpanded = null;
  let impSelected = null; // made on first use: StoreSet is defined further down this file
  Object.defineProperty(window, "expanded", {
    configurable: true,
    get: () => (impExpanded ||= new SL.StoreSet(() => impView().expanded, (keys) => SL.dispatch({ type: "import.expanded.set", keys }))),
  });
  Object.defineProperty(window, "selected", {
    configurable: true,
    get: () => (impSelected ||= new SL.StoreSet(() => impView().selected, (keys) => SL.dispatch({ type: "import.selected.set", keys }))),
  });
  const impMap = {
    has: (k) => k in imp().importing,
    get: (k) => (k in imp().importing ? imp().importing[k] : undefined),
    set(k, progress) {
      SL.dispatch({ type: "fact/import.progress.set", key: k, progress: progress === undefined ? null : progress });
      return impMap;
    },
    delete(k) {
      const had = k in imp().importing;
      if (had) SL.dispatch({ type: "fact/import.progress.clear", key: k });
      return had;
    },
    get size() {
      return Object.keys(imp().importing).length;
    },
    keys: () => Object.keys(imp().importing)[Symbol.iterator](),
  };
  Object.defineProperty(window, "importing", { configurable: true, get: () => impMap });

  // settings: the ingest settings in force, as an accessor over data.settings (null until loaded). Written by a fact; the setter is only for a
  // write that was missed, and it is a dispatch like any other.
  Object.defineProperty(window, "settings", {
    configurable: true,
    get: () => SL.getState().data.settings,
    set: (s) => SL.dispatch({ type: "fact/settings.loaded", settings: s }),
  });

  // openGrouping: the open stack's key, as an accessor over view.library.stack (the old loose variable).
  Object.defineProperty(window, "openGrouping", {
    configurable: true,
    get: () => SL.getState().view.library.stack,
    set: (key) => {
      SL.dispatch({ type: "library.stack.set", key: key || null });
    },
  });

  // focusFile: the cursor's file name, as an accessor over view.library.photo (the old loose variable). The view always holds the
  // photo's PATH (reconcile and data.stackOf look photos up by path, so a bare name would read as gone). The setter finds the frame of
  // that name in the open stack, else anywhere in the open collection; a name nobody has is stored as null, and in dev mode that is a
  // warning naming the caller, so a case that passes a name we do not know shows up instead of hiding.
  const frameNamed = (file) => {
    try {
      const f = (loupeFrames || []).find((x) => x.filename === file);
      if (f) return f;
    } catch (_) {
      // before library.js has declared loupeFrames
    }
    for (const st of SL.getState().data.open) for (const f of st.frames || []) if (f.filename === file) return f;
    return null;
  };
  const frameAtPath = (path) => {
    try {
      const f = (loupeFrames || []).find((x) => x.path === path);
      if (f) return f;
    } catch (_) {
      // before library.js has declared loupeFrames
    }
    const d = SL.getState().data;
    const st = d.stacks[d.stackOf[SLState.keyOf(path)]];
    return st ? (st.frames || []).find((x) => x.path === path) || null : null;
  };
  SL.collectionOfPath = (path) => SL.getState().data.library.byPath[SLState.keyOf(path)] || null; // the collection row the page holds (its leaf is the folder's own name)
  SL.frameOfPath = frameAtPath; // the row the page holds for a photo (ui/places.js reads its name)
  Object.defineProperty(window, "focusFile", {
    configurable: true,
    get: () => {
      const p = SL.getState().view.library.photo;
      if (p == null) return null;
      const f = frameAtPath(p);
      return f ? f.filename : String(p).split(/[\\/]/).pop(); // a real file name is the path's last part; a fixture's need not be
    },
    set: (file) => {
      let path = null;
      if (file != null) {
        const f = frameNamed(file);
        if (f) path = f.path;
        else if (window.Bus && window.Bus.timing && window.Bus.timing.on) {
          const caller = String(new Error().stack || "").split("\n")[2] || "";
          slog(`focusFile = "${file}": no frame of the open collection has that name, so the cursor is cleared (${caller.trim()})`, "warn");
        }
      }
      SL.dispatch({ type: "library.photo.move", path });
    },
  });

  // A Set whose members live in the store: the old selectedGroupings (a `const ... = new Set()` the code adds to and deletes from in
  // place) keeps its Set calls, and each one is a dispatch of the whole new list.
  class StoreSet extends Set {
    constructor(get, put) {
      super();
      this._get = get;
      this._put = put;
    }
    get size() {
      return this._get().length;
    }
    has(x) {
      return this._get().includes(x);
    }
    add(x) {
      const a = this._get();
      if (!a.includes(x)) this._put(a.concat([x]));
      return this;
    }
    delete(x) {
      const a = this._get();
      const i = a.indexOf(x);
      if (i < 0) return false;
      this._put(a.filter((_, j) => j !== i));
      return true;
    }
    clear() {
      if (this._get().length) this._put([]);
    }
    forEach(fn, thisArg) {
      for (const x of this._get()) fn.call(thisArg, x, x, this);
    }
    values() {
      return this._get()[Symbol.iterator]();
    }
    keys() {
      return this.values();
    }
    entries() {
      return this._get().map((x) => [x, x])[Symbol.iterator]();
    }
    [Symbol.iterator]() {
      return this.values();
    }
  }
  SL.StoreSet = StoreSet;
  SL.selectedStacks = new StoreSet(
    () => SL.getState().view.library.selection.stacks,
    (stacks) => SL.dispatch({ type: "library.select", stacks, picked: pickedAfter(stacks) }) // #1042: the photos picked follow the cards (ui/library-base.js)
  );
  // gridAnchor: the card a shift-click range starts from.
  Object.defineProperty(window, "gridAnchor", {
    configurable: true,
    get: () => SL.getState().view.library.selection.stackAnchor,
    set: (key) => {
      SL.dispatch({ type: "library.select", stackAnchor: key ?? null });
    },
  });

  // gridFocus: the card the arrow keys are on in the collection view (#1011); a Shift+arrow range runs from gridAnchor to it.
  Object.defineProperty(window, "gridFocus", {
    configurable: true,
    get: () => SL.getState().view.library.selection.stackFocus,
    set: (key) => {
      SL.dispatch({ type: "library.select", stackFocus: key ?? null });
    },
  });

  // frameSelection and frameAnchor: the selected photos of the open stack. The code holds FILE NAMES (a Set of them, and the anchor's); the
  // store holds PATHS (view.library.selection.photos and .anchor), as the Tech Lead ruled for the cursor. A name that no frame of the
  // open collection has is dropped, with the same dev-mode warning as the cursor's.
  const warnUnknown = (what, file) => {
    if (window.Bus && window.Bus.timing && window.Bus.timing.on) {
      const caller = String(new Error().stack || "").split("\n")[3] || "";
      slog(`${what} "${file}": no frame of the open collection has that name, so it is left out (${caller.trim()})`, "warn");
    }
  };
  const pathOfName = (what, file) => {
    const f = frameNamed(file) || frameAtPath(file); // a fixture may hand over a frame's path where the code hands a name
    if (!f) warnUnknown(what, file);
    return f ? f.path : null;
  };
  class FrameSet extends Set {
    // the names, kept for as long as the store's list is the same array
    names() {
      const photos = SL.getState().view.library.selection.photos;
      if (this._for !== photos) {
        this._for = photos;
        this._names = photos.map((p) => {
          const f = frameAtPath(p);
          return f ? f.filename : String(p).split(/[\\/]/).pop();
        });
        this._set = new Set(this._names);
      }
      return this._names;
    }
    get size() {
      return this.names().length;
    }
    has(x) {
      this.names();
      return this._set.has(x);
    }
    add(x) {
      if (this.has(x)) return this;
      const path = pathOfName("frameSelection.add", x);
      if (path) SL.dispatch({ type: "library.select", photos: SL.getState().view.library.selection.photos.concat([path]) });
      return this;
    }
    delete(x) {
      if (!this.has(x)) return false;
      const i = this.names().indexOf(x);
      SL.dispatch({ type: "library.select", photos: SL.getState().view.library.selection.photos.filter((_, j) => j !== i) });
      return true;
    }
    clear() {
      if (SL.getState().view.library.selection.photos.length) SL.dispatch({ type: "library.select", photos: [] });
    }
    forEach(fn, thisArg) {
      for (const x of this.names().slice()) fn.call(thisArg, x, x, this);
    }
    values() {
      return this.names().slice()[Symbol.iterator]();
    }
    keys() {
      return this.values();
    }
    entries() {
      return this.names().map((x) => [x, x])[Symbol.iterator]();
    }
    [Symbol.iterator]() {
      return this.values();
    }
  }
  const frameSet = new FrameSet();
  Object.defineProperty(window, "frameSelection", {
    configurable: true,
    get: () => frameSet,
    set: (names) => {
      const paths = [];
      for (const n of names || []) {
        const p = pathOfName("frameSelection =", n);
        if (p && !paths.includes(p)) paths.push(p);
      }
      SL.dispatch({ type: "library.select", photos: paths });
    },
  });
  Object.defineProperty(window, "frameAnchor", {
    configurable: true,
    get: () => {
      const p = SL.getState().view.library.selection.anchor;
      if (p == null) return null;
      const f = frameAtPath(p);
      return f ? f.filename : String(p).split(/[\\/]/).pop();
    },
    set: (file) => {
      SL.dispatch({ type: "library.select", anchor: file == null ? null : pathOfName("frameAnchor =", file) });
    },
  });

  // The view options (VS4), each an accessor over the store for the loose variable it replaces: loupeSize, flagFilter,
  // drawerJustified and sortKeys.
  const optionAccessor = (name, read, type, arg) => {
    Object.defineProperty(window, name, {
      configurable: true,
      get: () => read(SL.getState().view.library),
      set: (v) => {
        SL.dispatch({ type, [arg]: v });
      },
    });
  };
  optionAccessor("loupeSize", (l) => l.size, "library.size.set", "size");
  optionAccessor("flagFilter", (l) => l.flagFilter, "library.flagFilter.set", "filter");
  optionAccessor("drawerJustified", (l) => l.justified, "library.justified.set", "on");
  // sortKeys.collection / sortKeys.stack: an object over view.library.sort
  const sortAt = (k) => SL.getState().view.library.sort[k];
  SL.sortProxy = new Proxy(
    {},
    {
      get: (_, k) => sortAt(k),
      set: (_, k, v) => (SL.dispatch({ type: "library.sort.set", which: k, key: v }), true),
      has: (_, k) => k in SL.getState().view.library.sort,
      ownKeys: () => Object.keys(SL.getState().view.library.sort),
      getOwnPropertyDescriptor: (_, k) => (k in SL.getState().view.library.sort ? { value: sortAt(k), enumerable: true, configurable: true, writable: true } : undefined),
    }
  );

  // winnowState: winnow-view's state, as an object over view.library.winnow (a write to a key is a patch, an assignment replaces it); the
  // old loose variable.
  const wAt = (k) => SL.getState().view.library.winnow[k];
  const winnowProxy = new Proxy(
    {},
    {
      get: (_, k) => wAt(k),
      set: (_, k, v) => (SL.dispatch({ type: "winnow.state.patch", patch: { [k]: v } }), true),
      has: (_, k) => k in SL.getState().view.library.winnow,
      ownKeys: () => Object.keys(SL.getState().view.library.winnow),
      getOwnPropertyDescriptor: (_, k) => (k in SL.getState().view.library.winnow ? { value: wAt(k), enumerable: true, configurable: true, writable: true } : undefined),
    }
  );
  Object.defineProperty(window, "winnowState", {
    configurable: true,
    get: () => winnowProxy,
    set: (state) => {
      SL.dispatch({ type: "winnow.state.set", state });
    },
  });

  // The stored dimensions, the colour labels and the hand scores, the same way: dimsMap, labelMap and handScores are the old objects as
  // views over data.photos[key].dims|label|score. A write through them paints nothing, as before.
  const fieldProxy = (plural, field) => {
    const at = (k) => (typeof k === "string" ? (photos()[k] || {})[field] : undefined);
    const put = (k, value) => (SL.dispatch({ type: `fact/${plural}.set`, path: k, value }), true);
    return new Proxy(
      {},
      {
        get: (_, k) => at(k),
        set: (_, k, v) => put(k, v),
        deleteProperty: (_, k) => put(k, null),
        has: (_, k) => at(k) !== undefined,
        ownKeys: () => Object.keys(photos()).filter((k) => photos()[k][field] !== undefined),
        getOwnPropertyDescriptor: (_, k) => (at(k) === undefined ? undefined : { value: at(k), enumerable: true, configurable: true, writable: true }),
      }
    );
  };
  SL.dimsProxy = fieldProxy("dims", "dims");
  // The card's other inputs (bracket roles, files that cannot be decoded, copies that failed the verify): the same photo fields, as the old objects.
  // Assigning a whole map replaces the field everywhere; a write to one key sets that photo's. Each is a dispatch.
  const loadedProxy = (name, plural, field, argName) => {
    const at = (k) => (typeof k === "string" ? (photos()[k] || {})[field] : undefined);
    const proxy = new Proxy(
      {},
      {
        get: (_, k) => at(k),
        set: (_, k, v) => (SL.dispatch({ type: `fact/${plural}.set`, path: k, value: v }), true),
        deleteProperty: (_, k) => (SL.dispatch({ type: `fact/${plural}.set`, path: k, value: null }), true),
        has: (_, k) => at(k) !== undefined,
        ownKeys: () => Object.keys(photos()).filter((k) => photos()[k][field] !== undefined),
        getOwnPropertyDescriptor: (_, k) => (at(k) === undefined ? undefined : { value: at(k), enumerable: true, configurable: true, writable: true }),
      }
    );
    Object.defineProperty(window, name, {
      configurable: true,
      get: () => proxy,
      set: (m) => SL.dispatch({ type: `fact/${plural}.loaded`, [argName]: m || {}, replace: true }),
    });
  };
  loadedProxy("bracketMap", "brackets", "bracket", "brackets");
  loadedProxy("undecodable", "undecodables", "undecodable", "undecodable");
  loadedProxy("verifyFailed", "verifyfails", "verifyFailed", "verifyFailed");
  SL.labelProxy = fieldProxy("labels", "label");
  SL.scoreProxy = fieldProxy("scores", "score");
  SL.shortlistProxy = fieldProxy("shortlists", "shortlisted");
  // developState: the Develop edit of the photo on the bench, as a view over data.edit. A write is a dispatch (the slider code
  // still paints and renders itself; the dispatch draws what the store holds).
  const eAt = (k) => (typeof k === "string" ? SL.getState().data.edit[k] : undefined);
  const ePut = (k, value) => (SL.dispatch({ type: "develop/edit.set", key: k, value }), true);
  SL.editProxy = new Proxy(
    {},
    {
      get: (_, k) => eAt(k),
      set: (_, k, v) => ePut(k, v),
      deleteProperty: (_, k) => ((k in SL.getState().data.edit && ePut(k, undefined)), true),
      has: (_, k) => k in SL.getState().data.edit,
      ownKeys: () => Object.keys(SL.getState().data.edit),
      getOwnPropertyDescriptor: (_, k) => (k in SL.getState().data.edit ? { value: SL.getState().data.edit[k], enumerable: true, configurable: true, writable: true } : undefined),
    }
  );
  // qualityScores: filename -> record, for the open collection.
  const qAt = (k) => (typeof k === "string" ? SL.getState().data.quality[k] : undefined);
  const qPut = (k, value) => (SL.dispatch({ type: "fact/quality.set", filename: k, value }), true);
  SL.qualityProxy = new Proxy(
    {},
    {
      get: (_, k) => qAt(k),
      set: (_, k, v) => qPut(k, v),
      deleteProperty: (_, k) => qPut(k, null),
      has: (_, k) => qAt(k) !== undefined,
      ownKeys: () => Object.keys(SL.getState().data.quality),
      getOwnPropertyDescriptor: (_, k) => (qAt(k) === undefined ? undefined : { value: qAt(k), enumerable: true, configurable: true, writable: true }),
    }
  );

  // The open collection's stacks. `groupings` is the old loose variable as an accessor over the store: reading it gives the array that
  // was last set (the same object), writing it loads the store (a dispatch like any other).
  const openPath = () => {
    try {
      return (openCollection && openCollection.path) || "";
    } catch (_) {
      return ""; // before library.js has declared it
    }
  };
  Object.defineProperty(window, "groupings", {
    configurable: true,
    get: () => SL.getState().data.open,
    set: (list) => {
      SL.dispatch({ type: "fact/stacks.loaded", collection: openPath(), stacks: Array.isArray(list) ? list : [] });
    },
  });
  // The stacks last seen per collection (groupingsCache): the same Map-like calls over data.cache.
  const cache = () => SL.getState().data.cache;
  SL.stackCache = {
    get: (p) => cache()[SLState.keyOf(p)],
    has: (p) => SLState.keyOf(p) in cache(),
    set(p, stacks) {
      SL.dispatch({ type: "fact/stacks.cached", collection: p, stacks });
      return this;
    },
    delete(p) {
      const had = SLState.keyOf(p) in cache();
      SL.dispatch({ type: "fact/stacks.dropped", collection: p });
      return had;
    },
  };

  // lit-html comes in through ui/vendor/lit-shim.js, a module script, which runs after the classic ones: `SL.litReady` resolves with window.lit
  // once it is there (at once if it already is). A renderer that draws with lit waits for it once.
  SL.litReady = window.lit ? Promise.resolve(window.lit) : new Promise((res) => window.addEventListener("lit-ready", () => res(window.lit), { once: true }));

  window.SL = SL;
})();
