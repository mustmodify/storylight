// A fake `window.__TAURI__` for the smoke harness.
//
// Every command the front end calls answers with the smallest shape that keeps
// the UI honest, and every call is recorded so a check can assert what the UI
// *asked the backend to do* — which is usually the thing worth asserting.
// Unknown commands resolve to null rather than throwing: the point is to
// exercise UI logic, not to model the backend.
window.__SL_CALLS = [];
// What a bus request is answered with when a check has set nothing in __SL_BUS_REPLY for its topic (a check that replaces __SL_BUS_REPLY wholesale keeps these).
window.__SL_BUS_DEFAULT = {
  // #1145: the filters as the command lists them (art_filters.rs), ids and names
  "develop.artfilter.list": { filters: [
    {"id": "clean", "name": "Clean", "words": "A small lift, nothing you'd call a style"},
    {"id": "bright", "name": "Bright", "words": "Light and airy, shadows open"},
    {"id": "punchy", "name": "Punchy", "words": "Strong contrast, rich colour"},
    {"id": "bold", "name": "Bold", "words": "Very saturated, deep shadows, dark edges"},
    {"id": "flat", "name": "Flat", "words": "Low contrast, everything in the middle"},
    {"id": "matte", "name": "Matte", "words": "Blacks lifted to grey, colour down"},
    {"id": "washed", "name": "Washed out", "words": "Pale, faded, almost no black"},
    {"id": "pastel", "name": "Pastel", "words": "Light, soft, gentle colour"},
    {"id": "honey", "name": "Honey", "words": "Unmistakably gold"},
    {"id": "sunset", "name": "Sunset", "words": "Orange highlights, plum shadows"},
    {"id": "toasted", "name": "Toasted", "words": "Burnt orange middle, dark purple edges"},
    {"id": "icy", "name": "Icy", "words": "Pale blue, bright"},
    {"id": "deep_blue", "name": "Deep blue", "words": "Dark and blue, dusk"},
    {"id": "black_white", "name": "Black and white", "words": "Plain, full range"},
    {"id": "silver", "name": "Silver", "words": "Soft black and white, lifted greys"},
    {"id": "noir", "name": "Noir", "words": "Hard black and white, crushed blacks, dark edges"},
    {"id": "sepia", "name": "Sepia", "words": "Brown-toned black and white"},
    {"id": "old_print", "name": "Old print", "words": "Faded, yellowed, brown edges"},
    {"id": "seventies", "name": "Seventies", "words": "Pink wash, faded blacks"},
    {"id": "cross", "name": "Cross-processed", "words": "Green-yellow highlights, blue shadows, hard contrast"},
    {"id": "teal_orange", "name": "Teal and orange", "words": "The film look, pushed further"},
    {"id": "gritty", "name": "Gritty", "words": "Rough: clarity high, colour drained, dark edges"},
    {"id": "smoky", "name": "Smoky", "words": "Violet-brown, low colour, heavy dark edges"},
  ] },
  "history.undo": { status: "applied", label: "Merge events" }, // the answer a step gets (the Import screen's Ctrl+Z, #1057)
  "history.redo": { status: "applied", label: "Merge events" },
  // #922: the statuses as a fresh catalog has them; nobody has one; a check sets __SL_BUS_DEFAULT["collection.statuses.list"]
  "collection.statuses.list": {
    statuses: [{ id: 1, name: "Unprocessed", color: "orange" }, { id: 2, name: "To post", color: "blue" }, { id: 3, name: "Done and posted", color: "green" }],
    assigned: {}, counts: {}, colors: ["orange", "blue", "green", "red", "yellow", "purple", "teal", "grey"],
  },
};

// The harness runs on a virtual clock, where an animation stays at its first frame: a card sliding to its place
// (#668) would be measured where it started. So the slide's own question, `(prefers-reduced-motion)`, answers "reduced"
// unless a check turns motion on (`window.__SL_MOTION = true`) to look at the animations themselves. Every other
// media query is the browser's.
// `virtual-run.js --motion` opens the page with #motion: the WHOLE run asks for motion (#847 review: no FLIP ever ran in the suite).
window.__SL_MOTION = /#motion/.test(location.hash);
(function stubReducedMotion() {
  const real = window.matchMedia && window.matchMedia.bind(window);
  window.matchMedia = (q) =>
    q === "(prefers-reduced-motion)" && !window.__SL_MOTION
      ? { matches: true, media: q, onchange: null, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, dispatchEvent: () => false }
      : real(q);
})();

// The harness page is a data: URL, where touching `localStorage` throws a
// SecurityError — so any UI code that remembers a preference (card collapse,
// the Technical card order, drawer heights) could not run here at all. Give it
// an in-memory stand-in, so those paths are exercised rather than stubbed around.
try {
  window.localStorage.getItem("x");
} catch (_) {
  const mem = new Map();
  Object.defineProperty(window, "localStorage", {
    configurable: true,
    value: {
      getItem: (k) => (mem.has(k) ? mem.get(k) : null),
      setItem: (k, v) => mem.set(k, String(v)),
      removeItem: (k) => mem.delete(k),
      clear: () => mem.clear(),
      key: (i) => [...mem.keys()][i] ?? null,
      get length() { return mem.size; },
    },
  });
}

// Count animation frames, so a check can tell whether the splash is still
// animating. Patched here because it has to be in place before loading.js runs.
window.__SL_RAF = 0;
const __rafOrig = window.requestAnimationFrame.bind(window);
window.requestAnimationFrame = (fn) => __rafOrig((t) => { window.__SL_RAF++; fn(t); });

const CANNED = {
  // Enough of an OpenResult that develop.js can set up a photo.
  open_image: {
    width: 4000,
    height: 3000,
    display_aspect: 4 / 3,
    full_width: 8000,
    full_height: 6000,
    decode_ms: 1,
    edit: null,
    profile: "Camera",
    profiles: ["Camera", "Adobe Standard"],
    is_raw: true,
    lens_profile: null,
    lens_on: true,
  },
  set_params: { latency_ms: 1 },
  photo_clipboard_set: { width: 2560, height: 1707 },
  ingest_delete_preview: { deleted: 0, missing: [], failed: [], not_on_card: [], refused: null },
  // A scan of the card (the Import screen re-reads an event's record with it once
  // the background verify ends): no events. A check sets CANNED.ingest_scan to
  // script the next re-read.
  ingest_scan: [],
  // the names Rename images would give (#794): the first and last, or why the text is refused; a check sets it to say otherwise
  ingest_rename_preview: { error: null, first: "colors-1.CR3", last: "colors-3.CR3", count: 3 },
  // A small report in the shape of presenter.rs's Report.
  photo_analysis: {
    path: "E:/Photography/a.cr3",
    status: null,
    overlay: {
      persons: [{ x1: 0.2, y1: 0.1, x2: 0.6, y2: 0.95, score: 0.93, label: "Person 1", landmarks: [], tiled: false }],
      faces: [{ x1: 0.35, y1: 0.15, x2: 0.45, y2: 0.3, score: 0.88, label: "Face 1", tiled: false,
        landmarks: [[0.38, 0.2], [0.42, 0.2], [0.4, 0.23], [0.38, 0.26], [0.42, 0.26]] }],
      objects: [{ x1: 0.6, y1: 0.5, x2: 0.9, y2: 0.9, score: 0.87, class: "dog", animal: true, label: "dog 0.87" }],
    },
    sections: [
      {
        id: "tags", title: "Tags", subsections: [], chips: true, rows: [
          { id: "tags", name: "Tags", unit: null, graded: false, grade: null, note: null, value: [
            { tag: "underexposed", group: "problems", tip: "Underexposed: mean brightness below 60 of 255, measured on the camera's embedded preview, not on your edit.", boxes: null },
            { tag: "person", group: "detected", tip: "Person: the person detector found at least one.", boxes: "person" },
            { tag: "face", group: "detected", tip: "Face: the face detector found at least one.", boxes: "face" },
            { tag: "dog", group: "detected", tip: "dog: the object detector found one.", boxes: "dog" },
            { tag: "<b>", group: "detected", tip: "no boxes", boxes: null },
            { tag: "muted", group: "look", tip: "Muted: mean saturation below 10%.", boxes: null },
            { tag: "wide", group: "camera", tip: "Wide: as wide as tall or wider.", boxes: null },
          ] },
        ],
      },
      {
        id: "light", title: "Light", rows: [
          { id: "blown_largest", name: "Largest blown region", value: 2.5, unit: "% of frame", graded: true, grade: 2.1, note: "on the preview" },
          { id: "blown_share", name: "Highlights blown", value: null, unit: "% of frame", graded: true, grade: null, note: null },
          { id: "bright_area", name: "Bright area", value: 20, unit: "% of frame", graded: false, grade: null, note: null },
        ],
        subsections: [
          { id: "light-details", title: "Details", collapsed: true, subsections: [], rows: [
            { id: "near_white", name: "Near-white pixels", value: 6, unit: "% of frame", graded: false, grade: null, note: null },
          ] },
        ],
      },
      {
        id: "library", title: "In your library", subsections: [], rows: [
          { id: "flag", name: "Flag", value: "pick", unit: null, graded: false, grade: null, note: null },
          { id: "lens", name: "Lens", value: null, unit: null, graded: false, grade: null, note: null },
        ],
      },
    ],
  },
  histogram: { r: new Array(256).fill(0), g: new Array(256).fill(0), b: new Array(256).fill(0), luma: new Array(256).fill(0) },
  ingest_settings: {
    folders: [{ path: "E:/Photography", name: "Photography", exclude: [], sensitive: [] }], // #896: the folders Storylight looks in
    import_destination: "E:/Photography",
    folder_template: "{yyyy}/{name}",
    gap_secs: 3600,
    verify_after_copy: true,
    store_lightroom_sidecars: true,
    export_folder: "",
    export_recent: [], // #954
    lensfun_folder: "",
    lens_correction_default: true,
    rcd_preview_view: true,
    rcd_develop: true,
    render_above_normal: true,
    rcd_export: true,
    store_auto_training: true,
    show_flag_in_preview: true,
    processing_cover: true,
    advance_on_flag: false,
    auto_wb: true,
    border_flagged: 2,
    border_selected: 3,
    border_active: 3,
    select_wash: 32,
    large_text: false,
    border_defaults_v: 2,
    allow_archiving: true,
    allow_sensitive: true,
    allow_locked: false,
    unlock_minutes: 10,
    wait_card: true,
    wait_card_secs: 5,
  },
  mask_overlay_coverage: { max: 1, share: 0.5 }, // #855: what the shown mask selects
  art_filter_previews_start: 11, // #1145: a run's id; a check sends the pictures as artfilter://preview events
  art_filter_previews_stop: null,
  look_previews_start: 7, // #791: a run's id; a check sends the pictures as look://preview events
  vibe_previews_stop: null,
  mask_thumbs: [], // #865: the GPU's drawing of the masks the CPU cannot (none until a check says)
  mask_thumb: null, // #865: the real selection of a mask, drawn on the CPU when it needs no photo (null: keep the icon)
  develop_still: "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==", // #718: a one-pixel still
  library_collections: [],
  library_grid: {}, // #871: {collection path: [[photo path, file name], ...]}, the Photos view; a check sets __SL_CANNED.library_grid
  library_prints: {}, // #871: {collection path: [photo paths]}, the Prints view's piles; a check sets __SL_CANNED.library_prints
  library_words_available: false, // #790 step 2: whether the image-text model's text side is installed; a check sets __SL_CANNED.library_words_available
  library_words_search: [], // the photos that look like the typed words (the fake encoder: what a check says it found)
  describe_words_get: { available: false, words: [], defaults: [] }, // the editable tag-word list
  folder_states: [], // #884, #896: [{path, online, writable}] for each listed folder of the settings; a check sets __SL_CANNED.folder_states
  ingest_duplicates: [], // the card files already in the library (#795)
  collection_privacy_get: { archived: false, sensitive: false, locked: false, own_archived: false, own_sensitive: false, own_locked: false, archived_from: null, sensitive_from: null, lock_owner: null, unlocked_secs: null }, // #707
  library_flags: {},
  library_stacking_params: { gap_secs: 120, max_distance: 12 }, // the Similarity value chosen for a collection (#304); the default when none was
  library_labels: {},
  library_label_names: [ // #665: the five color labels, as the catalog seeds them
    { slot: 1, color: "red", name: "Red" }, { slot: 2, color: "yellow", name: "Yellow" }, { slot: 3, color: "green", name: "Green" },
    { slot: 4, color: "blue", name: "Blue" }, { slot: 5, color: "purple", name: "Purple" },
  ],
  library_scores: {},
  // What the splash polls (#967, #966): the backend's steps, whether the load work (the GPU viewport) is done, the notices, whether OTHER programs are busy. The splash stays up until `loaded`; a check sets __SL_CANNED.splash_progress.
  splash_progress: { steps: [{ id: "catalog", state: "done", ms: 62 }, { id: "develop", state: "running", ms: 3100 }], loaded: true, notices: [], others_busy: false },
  library_shortlist: [], // #839: the canonical paths on the collection's shortlist; a check sets __SL_CANNED.library_shortlist
  library_dims: {},
  export_room: null, // #1050: {need, avail, fits, line} for the export's photos, folder and size, or null; a check sets window.__SL_EXPORT_ROOM(args)
  export_status: null, // #954: the running export's progress
  library_crops: {}, // #880: the edits that change a photo's shape, [l, t, r, b, quarter turns] by path; a check sets __SL_CANNED.library_crops
  library_search: [], // the palette's elsewhere tier; a check sets __SL_CANNED.library_search
  home_gone: [],
  home_data: { recent_collections: [], random_stacks: [], recent_photos: [], has_any: false, versions: {}, counts: [], undecodable: {} },
  library_undecodable: {},
  ingest_skipped: [],
  ingest_importing: [],
  // #1096 slice 6: the places an import may land (one: no tiles), and the folders in a place
  import_places: { places: [{ path: "E:/Photography", name: "Photography", subfolder: "", on: true }], last_root: "" },
  import_subfolders: ["2025", "2026"],
  library_verify_failures: {},
  tasks_list: [],
  keymap_get: null,
  // keymap_defaults (#1092): every row's bindings and the keys of the actions with no row, the one table the page seeds its keymap from (Rust: commands/keys.rs)
  keymap_defaults: [
    { action: "pick", label: "Pick (registry)", keys: ["p"], command: "photo.flag.set" },
    { action: "keep", label: "Keep", keys: [], command: "photo.flag.set" },
    { action: "reject", label: "Reject", keys: ["x"], command: "photo.flag.set" },
    { action: "unflag", label: "Clear flag", keys: ["u"], command: "photo.flag.set" },
    { action: "openSettings", label: "Open Settings", keys: ["ctrl+,"], command: null },
    { action: "markFreeze", label: "Mark a freeze in the log", keys: ["ctrl+shift+f12"], command: "diag.freeze.add" },
    { action: "red", label: "Red label", keys: ["6"], command: null },
    { action: "yellow", label: "Yellow label", keys: ["7"], command: null },
    { action: "green", label: "Green label", keys: ["8"], command: null },
    { action: "blue", label: "Blue label", keys: ["9"], command: null },
    { action: "purple", label: "Purple label", keys: [], command: null },
    { action: "unlabel", label: "Clear color label", keys: [], command: null },
    { action: "score0", label: "Score 0", keys: ["0"], command: null },
    { action: "score1", label: "Score 1", keys: ["1"], command: null },
    { action: "score2", label: "Score 2", keys: ["2"], command: null },
    { action: "score3", label: "Score 3", keys: ["3"], command: null },
    { action: "score4", label: "Score 4", keys: ["4"], command: null },
    { action: "keepNext", label: "Keep and next", keys: ["k"], command: null },
    { action: "pickNext", label: "Pick and next", keys: ["y"], command: null },
    { action: "rejectNext", label: "Reject and next", keys: ["n"], command: null },
    { action: "next", label: "Next frame", keys: ["ArrowRight", "ArrowDown"], command: null },
    { action: "prev", label: "Previous frame", keys: ["ArrowLeft", "ArrowUp"], command: null },
    { action: "edit", label: "Open in Develop", keys: ["Enter", "e"], command: null },
    { action: "back", label: "Back", keys: ["Escape"], command: null },
    { action: "cover", label: "Set as collection cover", keys: ["c"], command: null },
    { action: "stack", label: "Open or close the stack", keys: [], command: null },
    { action: "shortlist", label: "Shortlist", keys: ["s"], command: "photo.shortlist.set" },
    { action: "winnow", label: "Winnow the stack", keys: ["w"], command: null },
    { action: "winnowZoom", label: "Winnow: zoom every photo", keys: ["z"], command: null },
    { action: "copySettings", label: "Copy settings", keys: ["ctrl+shift+c"], command: null },
    { action: "pasteSettings", label: "Paste settings", keys: ["ctrl+shift+v"], command: null },
    { action: "crop", label: "Crop tool", keys: ["r"], command: null },
    { action: "eyedropper", label: "White balance eyedropper", keys: ["i"], command: null },
    { action: "nextStack", label: "Next stack", keys: ["ctrl+ArrowRight"], command: null },
    { action: "prevStack", label: "Previous stack", keys: ["ctrl+ArrowLeft"], command: null },
    { action: "photoCopy", label: "Copy photo to clipboard", keys: ["ctrl+c"], command: null },
    { action: "developBefore", label: "Show before / Show after", keys: ["\\"], command: "develop.before.toggle" },
    { action: "openPalette", label: "Open the command palette", keys: ["/"], command: null },
  ],

  // The command registry's reply (commands::list): bindings only, same keys as
  // the compiled-in table, a different label so the overlay is visible.
  command_list: [
    {
      id: "photo.flag.set",
      bindings: [
        { action: "pick", label: "Pick (registry)", keys: ["p"], params: { flag: 1 } },
        { action: "reject", label: "Reject", keys: ["x"], params: { flag: -1 } },
        { action: "unflag", label: "Unflag", keys: ["u"], params: { flag: 0 } },
      ],
    },
    { id: "photo.shortlist.set", bindings: [{ action: "shortlist", label: "Shortlist", keys: ["s"], params: {} }] }, // S (#839)
    { id: "photo.score.set", bindings: [] }, // /rescore (#710); the palette drops a word whose command the registry lacks
    { id: "photo.caption.set", bindings: [] }, // /caption (#529)
    { id: "diag.freeze.add", bindings: [] }, // #1099
    { id: "trace.run", bindings: [] }, // /trace: Write a trace now (#763)
    { id: "collection.remove", bindings: [] }, // /remove collection (#1049)
    { id: "develop.look.run", bindings: [] }, // /match (#1049)
    { id: "develop.wb.match.run", bindings: [] }, // /matchwb (#1095)
    { id: "develop.before.toggle", bindings: [] }, // Show before / Show after (#1092)
    { id: "develop.remove.run", bindings: [] }, // /clear spots (#1049)
  ],
  ui_location_get: null,
  startup_error: null,
  claude_code_status: { installed: false },
  // devtools.rs's SettingsView: dev mode off (the default), paths resolved.
  dev_settings_get: {
    settings: { dev_mode: false, repo: "", worktree_root: "", max_builds: 1 },
    paths: {
      repo: "C:/Users/user/storylight",
      git_dir: "C:/Users/user/storylight/.git",
      worktree_root: "C:/Users/user/storylight-wt",
      db: "C:/Users/user/storylight/.git/storylight-dev.sqlite",
    },
    problem: null,
    server: { path: "C:/Users/user/AppData/Local/Storylight/bin/storylight-dev-mcp.exe", installed: false, registered: true },
  },
};

// The Efficiency section's read (devtools timings::report): a table row per span,
// hop and end to end, and the newest requests' numbers for the graphs.
CANNED.dev_timings = {
  commands: ["photo.flag.set", "stack.set"],
  count: 3,
  rows: [
    { name: "apply", kind: "span", from: "writer_acquired", to: "applied", count: 3, median_ms: 2.0, p95_ms: 9.0, max_ms: 9.0 },
    { name: "bus transit and inbox wait", kind: "hop", from: "sent", to: "received", count: 3, median_ms: -1.5, p95_ms: 0.4, max_ms: 0.4 },
    { name: "end to end", kind: "end_to_end", from: null, to: null, count: 3, median_ms: 21.0, p95_ms: 40.0, max_ms: 40.0 },
  ],
  requests: [
    { id: "a", command: "stack.set", initiated_at: 1000.0, ok: true, size: 3, values: { apply: 2.0, "bus transit and inbox wait": 0.4, "end to end": 21.0 } },
    { id: "b", command: "stack.set", initiated_at: 1001.0, ok: false, size: null, lane: "lane:stack.set", ahead: 3, values: { apply: 9.0, "bus transit and inbox wait": -1.5, "end to end": 40.0 } },
    { id: "c", command: "stack.set", initiated_at: 1002.0, ok: true, size: 1, values: { apply: 1.0, "bus transit and inbox wait": 0.1, "end to end": 15.0 } },
  ],
};

// The Efficiency tab's "Waiting in line" read (devtools timings::queues, #765).
CANNED.dev_queues = {
  queues: [
    { name: "dispatcher", max_peak: 100, last_depth: 0, series: [[1000.0, 3], [1001.5, 100], [1003.0, 40]] },
    { name: "lane:stack.set", max_peak: 4, last_depth: 1, series: [[1001.5, 4], [1003.0, 1]] },
  ],
};

// A damaged-and-rebuilt catalog's note (#87): none unless a check sets CANNED.catalog_damage_get.
CANNED.catalog_damage_get = null;
// The page's batched events for the event log (#818): the backend writes them; the stub just takes them (checks read window.__SL_CALLS).
CANNED.log_events = null;
// The Efficiency tab's Traces list (the flight recorder, #763).
CANNED.flight_traces_list = {
  on: true,
  dir: "C:/Users/user/AppData/Local/Storylight/traces",
  traces: [
    { name: "trace-000001783000-0002-on-demand.json", path: "C:/Users/user/AppData/Local/Storylight/traces/trace-000001783000-0002-on-demand.json", bytes: 2097152, at: 1783000.0, reason: "on demand" },
    { name: "trace-000001782900-0001-slow-command-stack-set--7.json", path: "C:/Users/user/AppData/Local/Storylight/traces/trace-000001782900-0001-slow-command-stack-set--7.json", bytes: 4096, at: 1782900.0, reason: "slow command stack.set (712 ms)" },
  ],
};
// The Efficiency tab's "Long frames" read (devtools timings::long_frames, #762).
CANNED.dev_long_frames = {
  count: 3,
  worst_ms: 130.0,
  frames: [
    { at: 1001.0, duration_ms: 130.0, blocking_ms: 118.0, render_ms: 9.0, culprit: "renderCollection (library.js:5120)", scripts: [{ invoker: "TimerHandler:setTimeout", fn: "renderCollection", source: "library.js", pos: 5120, ms: 110.0, forced_ms: 12.0 }] },
    { at: 1000.0, duration_ms: 80.0, blocking_ms: 66.0, render_ms: 8.0, culprit: "paintGridFlags (library.js:900)", scripts: [{ invoker: "keydown", fn: "paintGridFlags", source: "library.js", pos: 900, ms: 60.0, forced_ms: 0 }] },
    { at: 1002.0, duration_ms: 60.0, blocking_ms: 50.0, render_ms: 8.0, culprit: "paintGridFlags (library.js:900)", scripts: [] },
  ],
  by_culprit: [
    { culprit: "paintGridFlags (library.js:900)", count: 2, total_ms: 140.0, worst_ms: 80.0 },
    { culprit: "renderCollection (library.js:5120)", count: 1, total_ms: 130.0, worst_ms: 130.0 },
  ],
};

// The Efficiency tab's "Slow inputs" read (devtools timings::inputs, #762 O2b).
CANNED.dev_inputs = {
  count: 3,
  over_200_ms: 2,
  over_500_ms: 1,
  worst_ms: 640.0,
  per_hour_over_200: 1.5,
  rows: [
    { at: 7200.0, kind: "keydown", delay_ms: 20.0, processing_ms: 5.0, duration_ms: 640.0 },
    { at: 3600.0, kind: "keydown", delay_ms: 150.0, processing_ms: 5.0, duration_ms: 260.0 },
    { at: 7200.5, kind: "pointerdown", delay_ms: 0.0, processing_ms: 5.0, duration_ms: 80.0 },
  ],
};

// The dev tab's read (devtools.rs `overview`). A check can set
// window.__SL_DEV_OVERVIEW = (args) => value | Promise to script the replies.
CANNED.dev_overview = {
  store: "C:/Users/user/storylight/.git/storylight-dev.sqlite",
  status: [{ id: 1, agent: "Todos 1", text: "<img src=x onerror=window.__XSS=1>", at: "2026-10-09 09:00" }],
  todos: [
    { id: 7, status: "open", title: "<img src=x onerror=window.__XSS=1>", section: "S <b>", text: "full <script>window.__XSS=1<\/script>", priority: "high" },
    { id: 8, status: "claimed by A (claim 3)", title: "Eight", section: "S", text: "Eight\nmore", priority: null },
  ],
  counts: { open: 1, claimed: 1, done: 5, dropped: 2 },
  priority_counts: { critical: 0, high: 1, med: 0, low: 0, unset: 1 },
  claims: [{ id: 3, todo_id: 8, agent: "A", branch: "wt/a", worktree: "C:/wt/a", state: "active", at: "2026-10-09 09:00", ended: null, title: "Eight" }],
  leases: [{ id: 2, agent: "A", worktree: "C:/wt/a", command: "cargo test", estimate_min: 5, state: "holding", at: "x", expires: "y", ended: null, lapsed: true }],
  schema_claims: [{ number: 15, agent: "A", todo_id: null, state: "claimed", at: "x" }],
  questions: [
    { id: 34, kind: "decide", todo_id: 535, text: "Q <img src=x onerror=window.__XSS=1>", recommendation: "rec <b>", status: "open", answer: null, asked_by: "A", answered_by: null, at: "x", answered: null },
    { id: 32, kind: "decide", todo_id: null, text: "Answered one", recommendation: null, status: "answered", answer: "yes", asked_by: "A", answered_by: "JW", at: "x", answered: "y" },
  ],
  sections: [{ name: "Sec <b>one</b>", note: "note <img src=x onerror=window.__XSS=1>" }],
  schema_version: 14,
  max_builds: 1,
  hold_caps: { warm_min: 20, cold_min: 40 },
};
window.__SL_CANNED = CANNED;

// What the page's reads answer (#1048 4a: they are rows now, and these are no longer commands): a check sets __SL_READS.crop_hints and the like.
const READS = {
  photo_shot_info: [["Aperture", "f/4.5"], ["Shutter", "1/5 s"], ["ISO", "100"]],
  photo_export_run: 7, // #954: the export task's id
  photo_export_estimate_get: { high_quality_applies: false, help: null, estimate: "about 5 seconds", seconds: 5, seconds_off: 5, seconds_on: 5, remembered: false }, // #1066: a check sets __SL_READS.photo_export_estimate_get
  ingest_delete_from_card: { deleted: 0, missing: [], failed: [], not_on_card: [], refused: null }, // the card delete is a row now (#1048 step 6)
  export_name_clashes: 0, // #954: how many of the export's names are already in the folder
  frames_tags: {}, // the palette's tag search
  crop_hints: {}, // where the eyes, faces and heads are (#758)
};
window.__SL_READS = READS;
const STUCK = new Set();
// What the backend answers to ingest.settings.set: the stored settings after the merge, normalized (Settings::normalized: each folder named by its own
// last part when it has no name, the import folder inside the writable one that holds it).
function storedSettings(payload) {
  const inside = (p, r) => { const n = (x) => String(x || "").trim().replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase(); const [a, b] = [n(p), n(r)]; return b !== "" && (a === b || a.startsWith(b + "/")); };
  const merged = { ...(window.__SL_STORED || CANNED.ingest_settings), ...((payload && payload.settings) || {}) };
  const folders = (merged.folders || []).filter((f) => (f.path || "").trim() !== "").map((f) => ({ ...f, path: f.path.trim(), name: (f.name || "").trim() || String(f.path).trim().replace(/[\\/]+$/, "").split(/[\\/]/).pop(), read_only: !!f.read_only }));
  const writable = folders.filter((f) => !f.read_only);
  let dest = (merged.import_destination || "").trim();
  const holder = writable.find((f) => inside(dest, f.path)) || writable[0] || null;
  if (!holder) dest = "";
  else if (!inside(dest, holder.path)) dest = holder.path;
  const out = { ...merged, folders, import_destination: dest };
  window.__SL_STORED = out;
  return out;
}
// Answer every read still waiting with "nothing" (the silent develop_peek never answers on its own): a check that needs the page idle calls it first.
window.__SL_SETTLE_STUCK = () => { for (const s of [...STUCK]) { STUCK.delete(s); window.__SL_EMIT("bus://message", { topic: `${s.topic}/done`, reply_to: s.id, payload: s.shape(null), origin: "backend" }); } };

const BUS_READS = {
  "photo.caption.get": ["photo_caption_get", (p) => ({ path: p.path }), (v) => ({ caption: v })],
  "import.template.example.get": ["template_example", (p) => ({ template: p.template, root: p.root }), (v) => ({ example: v })],
  "photo.path.shown.get": ["path_shown", (p) => ({ paths: p.paths }), (v) => ({ shown: v })],
  "photo.tags.list": ["frames_tags", (p) => ({ paths: p.paths }), (v) => ({ tags: v })],
  "tag.vocabulary.list": ["tag_vocabulary", () => ({}), (v) => ({ words: v })],
  "crop.hints.get": ["crop_hints", (p) => ({ paths: p.paths }), (v) => ({ hints: v })],
  "develop.edit.get": ["develop_peek", (p) => ({ path: p.path }), (v) => ({ edit: v })],
  "photo.shot.get": ["photo_shot_info", (p) => ({ path: p.path }), (v) => ({ rows: v })],
  "camera.profiles.list": ["list_profiles", (p) => ({ model: p.model }), (v) => ({ profiles: v })],
  "photo.export.run": ["photo_export_run", (p) => ({ paths: p.paths, outDir: p.out_dir, longEdge: p.long_edge, highQuality: p.high_quality }), (v) => ({ task: v })],
  "photo.export.estimate.get": ["photo_export_estimate_get", (p) => ({ paths: p.paths, longEdge: p.long_edge, highQuality: p.high_quality }), (v) => v],
  "photo.export.items.get": ["export_items", (p) => ({ lists: p.lists }), (v) => v],
  "photo.export.clashes.get": ["export_name_clashes", (p) => ({ dir: p.dir, paths: p.paths }), (v) => ({ clashes: v })],
  "ingest.import.run": ["ingest_import", (p) => ({ key: p.key, name: p.name, start: p.start, contentHash: p.content_hash, shots: p.shots, overrideDest: p.dest, extraCopy: p.extra_copy, forceVerify: p.force_verify, rename: p.rename, autoColor: p.auto_color, autoWb: p.auto_wb }), (v) => v],
  "ingest.card.delete.run": ["ingest_delete_from_card", (p) => ({ key: p.key, shots: p.shots, partial: p.partial }), (v) => v],
  "ingest.event.merge.run": ["ingest_merge", (p) => ({ root: p.root, volumeId: p.volume_id, keys: p.keys }), (v) => ({ groups: v, step: window.__SL_MERGE_STEP === undefined ? 41 : window.__SL_MERGE_STEP })], // step: the history step the merge recorded (null: none)
  "ingest.event.split.run": ["ingest_split", (p) => ({ root: p.root, volumeId: p.volume_id, key: p.key, filename: p.filename }), (v) => ({ groups: v })],
  "ingest.event.edits.reset": ["ingest_forget_edits", (p) => ({ root: p.root, volumeId: p.volume_id, key: p.key }), (v) => ({ groups: v })],
  "ingest.event.folder.set": ["ingest_relink", (p) => ({ key: p.key, newPath: p.new_path }), () => null],
  "develop.wb.eyedropper.get": ["wb_sample", (p) => ({ path: p.path, x: p.x, y: p.y }), (v) => v],
};
window.__TAURI__ = {
  core: {
    invoke(cmd, args, viaBus) {
      window.__SL_CALLS.push(viaBus ? { cmd, args, via: "bus" } : { cmd, args });
      // The page's reads are rows of the table now (#1048 4a): a bus request for one is played from what its old command answered (the canned values, __SL_PEEK,
      // __SL_WB, __SL_INVOKE_FAIL and the rest still apply), recorded as that command with via: "bus", and answered in the row's shape. Every check that
      // reads the calls by the old name keeps working; the last check of the run asserts the page itself never calls the old names.
      if (cmd === "bus_request" && args && args.id && BUS_READS[args.topic] && !(window.__SL_BUS_SILENT || {})[args.topic] && !(window.__SL_BUS_FAIL || {})[args.topic]) {
        const [old, from, shape] = BUS_READS[args.topic];
        (window.__SL_ASKED = window.__SL_ASKED || new Set()).add(args.topic); // kept for the whole run (the call list is cut by some checks)
        const stuck = { topic: args.topic, id: args.id, shape };
        STUCK.add(stuck); // a read a check left unanswered (the silent peek) is still waiting, as the page sees it; __SL_SETTLE_STUCK answers it
        const settle = (topic, payload) => { if (STUCK.delete(stuck)) window.__SL_EMIT("bus://message", { topic, reply_to: args.id, payload, origin: "backend" }); };
        window.__TAURI__.core.invoke(old, from(args.payload || {}), true).then(
          (v) => settle(`${args.topic}/done`, shape(v)),
          (e) => settle(`${args.topic}/failed`, { error: String(e) })
        );
        return Promise.resolve(args.id);
      }
      // A check can make one command reject: window.__SL_INVOKE_FAIL = { library_collections: "why" }.
      if (window.__SL_INVOKE_FAIL && window.__SL_INVOKE_FAIL[cmd]) return Promise.reject(window.__SL_INVOKE_FAIL[cmd]);
      // A request's receiver answers later, as its own bus message, like the
      // real one: `<topic>/done` (or `/failed`) with reply_to = the request id.
      // A check can set __SL_BUS_FAIL[topic] = "why" or __SL_BUS_SILENT[topic]
      // = true to exercise the failure and no-reply paths.
      // stacking.ensure (#168): the owner's job, played from the canned value. CANNED["stacking.ensure"] is the folder's stacks, or a
      // promise of them (a rejection is stacking/failed); when it settles, the end is heard as stacking/done or stacking/failed,
      // with this ask's job number (window.__SL_JOBS[path]). Each ask is its own job, as each scan command was.
      if (cmd === "bus_request" && args && args.topic === "stacking.ensure") {
        const payload = args.payload || {};
        window.__SL_CALLS.push({ cmd: "stacking.ensure", args: payload });
        const jobs = (window.__SL_JOBS = window.__SL_JOBS || {});
        const job = (jobs[payload.path] = (jobs[payload.path] || 0) + 1);
        const value = Object.prototype.hasOwnProperty.call(CANNED, "stacking.ensure") ? CANNED["stacking.ensure"] : [];
        Promise.resolve(value).then(
          (stacks) => window.__SL_FACT("stacking/done", { path: payload.path, job, stacks: stacks || [], skipped: false }),
          (error) => window.__SL_FACT("stacking/failed", { path: payload.path, job, error: String(error) })
        );
        return Promise.resolve(args.id);
      }
      // library.listing.get (#1044 step 2): answered at once, the folder follows as the fact library/listing. CANNED["library.listing"] is the files
      // ({path, name, taken?}), or a function of the folder's path.
      if (cmd === "bus_request" && args && args.topic === "library.listing.get") {
        const payload = args.payload || {};
        window.__SL_CALLS.push({ cmd: "library.listing.get", args: payload });
        const v = CANNED["library.listing"];
        const files = typeof v === "function" ? v(payload.path) : v || [];
        setTimeout(() => window.__SL_FACT("library/listing", { path: payload.path, files }), 0);
        return Promise.resolve(args.id);
      }
      if (cmd === "bus_request" && args && args.id) {
        const t = args.topic;
        // the page's save of a whole edit (develop.set with step:false) is held, failed or answered under its own key, apart from the gestures (#1074)
        const k = t === "develop.set" && args.payload && args.payload.step === false ? "develop.set#save" : t;
        if ((window.__SL_BUS_SILENT || {})[k]) STUCK.add({ topic: t, id: args.id, shape: (v) => v }); // left unanswered on purpose; __SL_SETTLE_STUCK answers it
        if (!(window.__SL_BUS_SILENT || {})[k]) {
          // __SL_BUS_FAIL_NEXT[topic] = "why" fails only the next request of
          // that topic, then clears itself (an earlier request failing while a
          // later one is accepted).
          let err = (window.__SL_BUS_FAIL || {})[k];
          if (window.__SL_BUS_FAIL_NEXT && window.__SL_BUS_FAIL_NEXT[k]) {
            err = window.__SL_BUS_FAIL_NEXT[k];
            delete window.__SL_BUS_FAIL_NEXT[k];
          }
          setTimeout(() =>
            window.__SL_EMIT("bus://message", {
              topic: `${t}/${err ? "failed" : "done"}`,
              reply_to: args.id,
              payload: err ? { error: err } : (window.__SL_BUS_REPLY || {})[k] ?? (window.__SL_BUS_DEFAULT || {})[k] ?? (t === "ingest.settings.set" ? storedSettings(args.payload) : null),
              origin: "backend",
            })
          );
          // an undo or a redo of the Import screen's edits publishes the fact the screen reads the card again on, as the app does (#1057)
          if (!err && /^history\.(undo|redo)$/.test(t) && args.payload && args.payload.scope === "import") setTimeout(() => window.__SL_EMIT("bus://message", { topic: "ingest.event.edits.changed", payload: { scope: "event" }, origin: "backend" }), 5);
        }
        return Promise.resolve(args.id);
      }
      // set_lens_correction answers the photo's profile (#1109): window.__SL_LENS
      if (cmd === "set_lens_correction") return Promise.resolve(window.__SL_LENS || null);
      // photo_caption_get (the Info card's caption field): window.__SL_CAPTION = text or null.
      // path_shown: the backend writes each path the platform's way; this stub plays Windows
      // template_example: the backend's destination rule, played for Windows with the made-up event
      if (cmd === "template_example") {
        const root = String((args && args.root) || "").trim() || "<library>";
        const rel = String((args && args.template) || "").replaceAll("{name}", "Spring Concert").replaceAll("{yyyy}", "2026").replaceAll("{mm}", "08").replaceAll("{dd}", "29").replaceAll("{date}", "2026-08-29").split(/[\\/]/).filter(Boolean).join("\\");
        return Promise.resolve(`${root.replace(/\//g, "\\")}\\${rel}`);
      }
      if (cmd === "path_shown") return Promise.resolve(Object.fromEntries(((args && args.paths) || []).map((p) => [p, String(p).replace(/\//g, "\\")])));
      if (cmd === "photo_caption_get") return Promise.resolve(window.__SL_CAPTION === undefined ? null : window.__SL_CAPTION);
      // wb_sample (the white balance eyedropper): the Warmth and Tint of the spot. A check sets
      // window.__SL_WB = { temp, tint }, or makes it reject with __SL_INVOKE_FAIL.
      if (cmd === "wb_sample") return Promise.resolve(window.__SL_WB || { temp: -12.5, tint: 3 });
      // develop_peek (a photo's stored edit): silent unless a check scripts it with
      // window.__SL_PEEK = (args) => edit | null | Promise, so the older open
      // checks keep their "the edit has not loaded yet" gap.
      if (cmd === "develop_peek") {
        if (!window.__SL_PEEK) return new Promise(() => {});
        try { return Promise.resolve(window.__SL_PEEK(args)); } catch (e) { return Promise.reject(e); }
      }
      // winnow_points (where each frame zooms): scripted by a check with
      // window.__SL_WINNOW_POINTS = (args) => points, else every frame at the press, matched.
      if (cmd === "winnow_points") {
        return Promise.resolve(window.__SL_WINNOW_POINTS ? window.__SL_WINNOW_POINTS(args) : args.paths.map((path) => ({ path, cx: args.x, cy: args.y, matched: true, w: 8000, h: 6000 })));
      }
      // histogram: refused this many times first, as while the viewport's histogram shader
      // is still compiling (#598); set by a check.
      if (cmd === "histogram" && window.__SL_HISTOGRAM_FAIL > 0) {
        window.__SL_HISTOGRAM_FAIL--;
        return Promise.reject(window.__SL_HISTOGRAM_FAIL_WITH || "the histogram shader is still compiling");
      }
      // crop_hints (#758): answers after __SL_CROP_DELAY ms when a check sets it
      if (cmd === "crop_hints" && window.__SL_CROP_DELAY) return new Promise((r) => setTimeout(() => r(READS.crop_hints), window.__SL_CROP_DELAY));
      if (cmd === "export_room" && window.__SL_EXPORT_ROOM) { // #1050: the room check; a check sets __SL_EXPORT_ROOM(args) -> the answer (or a promise of it)
        try { return Promise.resolve(window.__SL_EXPORT_ROOM(args)); } catch (e) { return Promise.reject(e); }
      }
      if (cmd === "dev_overview" && window.__SL_DEV_OVERVIEW) {
        try { return Promise.resolve(window.__SL_DEV_OVERVIEW(args)); } catch (e) { return Promise.reject(e); }
      }
      // import_dest_resolve (#1096): the backend's join, played. `<root>/<sub>/<name>`; a subfolder with .. is refused; what exists is
      // window.__SL_DEST_EXISTS(path) (default: nothing but the collection itself).
      if (cmd === "import_dest_resolve") {
        const parts = args.subOn ? String(args.sub || "").split(/[\\/]/).map((x) => x.trim()).filter(Boolean) : [];
        if (parts.some((x) => x === "..")) return Promise.reject("A folder name can't be . or ..");
        const has = window.__SL_DEST_EXISTS || (() => false);
        const sub = [args.root, ...parts].join("/");
        const dest = `${sub}/${String(args.name || "Untitled").replace(/[\\/:*?"<>|]/g, "-")}`;
        return Promise.resolve({ dest, root_exists: true, sub_exists: parts.length === 0 || has(sub), dest_exists: has(dest) });
      }
      // #1156: each list as the photos it writes; a check sets __SL_READS.export_items(lists), else every file is its own photo
      if (cmd === "export_items") return Promise.resolve(READS.export_items ? READS.export_items(args.lists) : { lists: Object.fromEntries(Object.entries(args.lists).map(([k, paths]) => [k, { paths, unmerged: 0, line: null }])) });
      if (Object.prototype.hasOwnProperty.call(READS, cmd)) return Promise.resolve(READS[cmd]);
      return Promise.resolve(
        Object.prototype.hasOwnProperty.call(CANNED, cmd) ? CANNED[cmd] : null
      );
    },
  },
  event: {
    // Nothing fires by default; a check can call window.__SL_EMIT(topic, payload).
    listen(topic, fn) {
      (window.__SL_LISTENERS[topic] || (window.__SL_LISTENERS[topic] = [])).push(fn);
      return Promise.resolve(() => {
        window.__SL_LISTENERS[topic] = (window.__SL_LISTENERS[topic] || []).filter((f) => f !== fn);
      });
    },
  },
  // confirm mirrors the real plugin's API (a Promise of a boolean). A check
  // sets __SL_CONFIRM_ANSWER (true/false, or "throw") and reads
  // __SL_CONFIRMS for what was asked.
  path: { pictureDir: () => Promise.resolve("X:/Pictures") },
  dialog: {
    // A check sets __SL_OPEN_ANSWER (a folder, or null for cancel) and reads __SL_OPENS for what was asked.
    open: (opts) => {
      (window.__SL_OPENS || (window.__SL_OPENS = [])).push(opts);
      return Promise.resolve(window.__SL_OPEN_ANSWER === undefined ? null : window.__SL_OPEN_ANSWER);
    },
    // The save dialog: a check sets __SL_SAVE_ANSWER (a file path, or null for cancel) and reads __SL_SAVES for what was asked.
    save: (opts) => {
      (window.__SL_SAVES || (window.__SL_SAVES = [])).push(opts);
      return Promise.resolve(window.__SL_SAVE_ANSWER === undefined ? null : window.__SL_SAVE_ANSWER);
    },
    message: (message, opts) => {
      (window.__SL_MESSAGES || (window.__SL_MESSAGES = [])).push({ message, opts });
      return Promise.resolve();
    },
    confirm: (message, opts) => {
      (window.__SL_CONFIRMS || (window.__SL_CONFIRMS = [])).push({ message, opts });
      const a = window.__SL_CONFIRM_ANSWER;
      return a === "throw" ? Promise.reject("dialog.confirm not allowed") : Promise.resolve(a === true);
    },
  },
};
window.__SL_LISTENERS = {};
window.__SL_SYNC_DRAW = true; // the store draws at the end of each dispatch, so a check reads the screen right after a key press
// A backend fact on the bus, as the bridge delivers it: window.__SL_FACT("stacking/partial", { path, job, groupings }).
window.__SL_FACT = (topic, payload) => window.__SL_EMIT("bus://message", { topic, payload, origin: "backend" });
window.__SL_EMIT = (topic, payload) =>
  (window.__SL_LISTENERS[topic] || []).forEach((f) => f({ payload }));
