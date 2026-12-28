// The Export screen (#954, part of #84; JW 2026-11-21 items 209 and 218): opened from the collection's Utilities > "Export photos...", a view of its own
// like Import (Esc or Back returns to the collection). Top to bottom: which photos (Selected / Shortlist / Picks, three tiles used as radio buttons),
// the photos themselves (a strip of thumbnails, at most three rows, then it scrolls), where (a folder field that offers the three most recent export
// folders, and Choose...), the size (Original / Small 1024 / Medium 2048 / Custom px), a line on what will be written, the names already taken in that
// folder, and the Export button, which gives way to the progress and then to "N exported".
//
// The screen's state is ONE object, `exportScreen`; the page is drawn from it by `exportHtml` (pure: state in, HTML out, so ui-smoke can call it).
// The work is the backend's `photo_export_run` (one task for all the photos; originals' names, never overwritten) and `export_status` (polled while
// it runs: photo n of N, the current one, what was written and what failed).

const EXPORT_SOURCES = [
  { id: "selected", label: "Selected" },
  { id: "shortlist", label: "Shortlist" },
  { id: "picks", label: "Picks" },
  { id: "unrejected", label: "All but rejected" }, // every photo of the collection that is not rejected (JW, through the Tech Lead)
];
/// The sizes: the long edge in px, null for the original (the crop's own size). Custom takes the typed number.
const EXPORT_SIZES = [
  { id: "original", label: "Original size", note: "full resolution", edge: null },
  { id: "small", label: "Small", note: "1024 px long edge", edge: 1024 },
  { id: "medium", label: "Medium", note: "2048 px long edge", edge: 2048 },
  { id: "custom", label: "Custom", note: "" },
];
const EXPORT_CUSTOM_MIN = 100, EXPORT_CUSTOM_MAX = 20000; // the backend's range (export.rs EXPORT_LONG_EDGE_MIN / MAX)
const EXPORT_CUSTOM_KEY = "sl.exportCustomPx";
const EXPORT_STRIP_ROWS = 3;
const EXPORT_TILE_PX = 84; // a thumbnail's side in the strip; its height with the gap sets the strip's cap
const EXPORT_TILE_GAP = 6;
/// A strip of thousands of thumbnails is drawn in pieces, one piece a frame, so building it never holds the page (PRINCIPLES 6b: nothing blocks the UI).
const EXPORT_THUMB_CHUNK = 120;
const EXPORT_QUALITY_LINE = "JPEG, quality 100"; // until JW answers 210 (quality 100 or the encoder's usual high setting)

const exportScreen = {
  source: "shortlist",
  size: "original",
  custom: 4096,
  dir: "",
  lists: { selected: [], shortlist: [], picks: [], unrejected: [] },
  folding: false, // true until the lists have been folded into photos (#1156)
  foldToken: 0,
  picked: false, // the person has chosen a tile since the screen opened
  lines: {}, // per list: what to say about its brackets with no merge
  clashes: 0,
  clashToken: 0,
  room: null, // { need, avail, fits, line } for the chosen photos, folder and size (the backend's export_room); null until answered or when it has nothing to say (#1050)
  roomToken: 0,
  roomTimer: 0,
  hq: false, // the "High quality" choice; remembered (settings.export_high_quality) while it applies (#1066)
  quality: null, // { applies, help, estimate } from photo.export.estimate.get for the chosen photos and size; null until answered
  qualityToken: 0,
  run: null, // { task } while the export is made and after it: the polled status is `status`
  status: null,
  poll: 0,
  fillToken: 0,
  error: "",
};

/// The photos each tile stands for, from what the collection page shows now: the selected stacks and singles (or the selected frames of the open
/// drawer), the shortlisted photos, the picked ones. Paths, each once.
function exportListsNow() {
  const sel = typeof stackOpen === "function" && stackOpen() ? drawerLabelPaths() : gridLabelPaths();
  const all = (typeof groupings !== "undefined" ? groupings : []).flatMap((g) => g.frames || []);
  const once = (a) => [...new Set(a)];
  return {
    selected: once(sel),
    shortlist: once(all.filter((f) => shortlistedOf(f.path)).map((f) => f.path)),
    picks: once(all.filter((f) => SL.flagOf(f.path) === 1).map((f) => f.path)),
    unrejected: once(all.filter((f) => SL.flagOf(f.path) !== -1).map((f) => f.path)),
  };
}

/// The tile that starts selected: Selected when more than one photo is selected, else Shortlist when it has any, else Picks; none of them has a
/// photo: Selected (all three tiles are off then).
function exportDefaultSource(lists) {
  if (lists.selected.length > 1) return "selected";
  if (lists.shortlist.length) return "shortlist";
  if (lists.picks.length) return "picks";
  return lists.selected.length ? "selected" : "shortlist";
}

/// Each list as the photos it writes (#1156): a bracket is one, so the tiles, the strip, the names, the room and the run all see the same files. Until the
/// backend answers nothing can be run. `wanted` is the tile the screen was opened on.
async function exportFold(wanted) {
  const st = exportScreen, token = ++st.foldToken;
  try {
    const { lists } = await Bus.request("photo.export.items.get", { lists: st.lists });
    if (token !== st.foldToken || st.run) return;
    st.lists = Object.fromEntries(Object.entries(lists).map(([k, v]) => [k, v.paths]));
    st.lines = Object.fromEntries(Object.entries(lists).map(([k, v]) => [k, v.line || ""]));
    st.folding = false;
    if (!st.picked) st.source = wanted && st.lists[wanted] && st.lists[wanted].length ? wanted : exportDefaultSource(st.lists);
  } catch (e) {
    if (token !== st.foldToken) return;
    st.error = `The photos to export could not be listed: ${(e && e.message) || e}`;
    slog(`export: ${st.error}`, "error");
  }
  renderExport();
  exportCheckNames();
  exportCheckRoom();
}

/// The long edge to ask for: null (the original), 1024, 2048, or the custom number clamped to the range; NaN custom -> null edge with `bad`.
function exportEdge(size, custom) {
  const s = EXPORT_SIZES.find((x) => x.id === size) || EXPORT_SIZES[0];
  if (s.id !== "custom") return { edge: s.edge, bad: false };
  const n = Math.round(Number(custom));
  const bad = !Number.isFinite(n) || n < EXPORT_CUSTOM_MIN || n > EXPORT_CUSTOM_MAX;
  return { edge: bad ? null : n, bad };
}

/// The strip's tallest height: three rows of tiles and the gaps between them.
function exportStripMaxPx() {
  return EXPORT_STRIP_ROWS * EXPORT_TILE_PX + (EXPORT_STRIP_ROWS - 1) * EXPORT_TILE_GAP;
}

function exportCurrentPaths() {
  return exportScreen.lists[exportScreen.source] || [];
}

function exportThumbHtml(p) {
  return `<img class="export-thumb" alt="" draggable="false" loading="lazy" src="${esc(thumbSrc(p, 160))}" title="${esc(Places.leaf(p))}">`;
}

/// The rest of a long strip, one piece a frame; a newer draw (the tile changed, the screen left) stops the old one.
function exportFillStrip(token) {
  const strip = $("export-strip"), paths = exportCurrentPaths();
  if (!strip || token !== exportScreen.fillToken) return;
  const have = strip.querySelectorAll("img.export-thumb").length;
  if (have >= paths.length) return;
  strip.insertAdjacentHTML("beforeend", paths.slice(have, have + EXPORT_THUMB_CHUNK).map(exportThumbHtml).join(""));
  requestAnimationFrame(() => exportFillStrip(token));
}

/// The page, from the state. `st` is `exportScreen` (or a copy in a test); `recent` the recent folders, newest first.
function exportHtml(st, recent) {
  const paths = st.lists[st.source] || [];
  const tile = (t) => {
    const n = st.lists[t.id].length;
    return `<button type="button" class="mask-tile export-tile${st.source === t.id ? " on" : ""}" data-export-source="${t.id}" role="radio" aria-checked="${st.source === t.id}"${n ? "" : " disabled"}><span class="mask-tile-word">${t.label}</span><span class="mask-tile-note">${n} photo${n === 1 ? "" : "s"}</span></button>`;
  };
  const sizeTile = (s) =>
    `<button type="button" class="mask-tile export-tile${st.size === s.id ? " on" : ""}" data-export-size="${s.id}" role="radio" aria-checked="${st.size === s.id}"><span class="mask-tile-word">${s.label}</span><span class="mask-tile-note">${s.id === "custom" ? "" : s.note}</span>${
      s.id === "custom" ? `<span class="export-custom"><input type="number" id="export-custom-px" min="${EXPORT_CUSTOM_MIN}" max="${EXPORT_CUSTOM_MAX}" step="1" value="${st.custom}" aria-label="Custom long edge in pixels"> px</span>` : ""
    }</button>`;
  const { bad } = exportEdge(st.size, st.custom);
  const thumbs = paths.slice(0, EXPORT_THUMB_CHUNK).map(exportThumbHtml).join("");
  const options = recent.map((r) => `<option value="${esc(r)}"></option>`).join("");
  const n = paths.length;
  const names = !st.dir ? "" : st.clashes ? `${st.clashes} of these names are already in that folder: ${st.clashes === 1 ? "it is" : "they are"} saved as -2, -3 and so on, never over the file there.` : "Every name is free in that folder. A name already there is never overwritten.";
  const can = exportCanRun(st, n, bad);
  return `<div class="export-wrap">
    <h3 class="export-h">Which photos</h3>
    <div class="mask-tiles export-tiles export-sources" role="radiogroup" aria-label="Which photos">${EXPORT_SOURCES.map(tile).join("")}</div>
    <div class="export-strip" id="export-strip" style="max-height:${exportStripMaxPx()}px">${thumbs || '<span class="export-none">No photos to export</span>'}</div>
    <p class="export-line" id="export-unmerged"${st.lines && st.lines[st.source] ? "" : " hidden"}>${esc((st.lines && st.lines[st.source]) || "")}</p>
    <h3 class="export-h">Where</h3>
    <div class="export-where"><input type="text" id="export-dir" class="export-dir" list="export-recent" value="${esc(st.dir)}" placeholder="A folder outside your library" spellcheck="false" aria-label="Export folder"><datalist id="export-recent">${options}</datalist><button type="button" class="btn" id="export-choose">Choose…</button></div>
    <h3 class="export-h">Size</h3>
    <div class="mask-tiles export-tiles export-sizes" role="radiogroup" aria-label="Size">${EXPORT_SIZES.map(sizeTile).join("")}</div>
    <p class="export-warn" id="export-bad"${bad ? "" : " hidden"}>The long edge is between ${EXPORT_CUSTOM_MIN} and ${EXPORT_CUSTOM_MAX} px.</p>
    <p class="export-line" id="export-quality">${EXPORT_QUALITY_LINE}</p>
    <div id="export-quality-box">${exportQualityHtml(st)}</div>
    ${exportRoomHtml(st.room)}
    <p class="export-line" id="export-names">Each file keeps its original name with .jpg. ${esc(names)}</p>
    <p class="export-warn" id="export-error"${st.error ? "" : " hidden"}>${esc(st.error)}</p>
    <div class="export-go"><button type="button" class="btn primary" id="export-run"${can ? "" : " disabled"}>Export ${n} photo${n === 1 ? "" : "s"}</button></div>
  </div>`;
}

// ------------------------------------------------------------------ the progress: a carousel (#1188, JW 511a)
// The photo being written is large in the middle, the exported ones go off to the left, each partly under the one after it, and the next few wait
// at the right. The pictures are placed by the step and kept between steps; a step is one CSS slide, and a newer one retargets it.

const EXPORT_SLIDE = {
  nowHigh: 0.5, nowWide: 1 / 3, // the current photo: of the window's height, and at most of the stage's width
  done: 0.75, next: 0.5, // the heights at the sides, of the current one's
  nextSmaller: 0.88, nextDimmer: 0.75, gap: 10,
  peek: 0.55, peekLess: 0.8, peekLeast: 28, tuck: 0.15, // how much of an exported one shows
  shape: 1.5, // until a picture says its own
};

/// Where each photo on the stage goes: `[{ i, x, w, h, o, z }]`, for `n` photos with `cur` being written, a stage `W` wide and a current height
/// `high`. `shape(i)` is a photo's width over its height.
function exportSlides(n, cur, W, high, shape) {
  const c = EXPORT_SLIDE;
  if (!n || !(W > 0)) return [];
  const curH = Math.min(high, (W * c.nowWide) / shape(cur)), curW = curH * shape(cur);
  const out = [{ i: cur, x: (W - curW) / 2, w: curW, h: curH, o: 1, z: 1000 }];
  let x = out[0].x, peek = 0;
  for (let i = cur - 1; i >= 0 && x > 0; i--) {
    const h = curH * c.done, w = h * shape(i);
    // the newest is tucked a little under the current one; each older one shows less, from under the one after it
    const step = i === cur - 1 ? w * (1 - c.tuck) : (peek = Math.max(c.peekLeast, peek ? peek * c.peekLess : w * c.peek));
    x -= step;
    out.push({ i, x, w, h, o: 1, z: 1000 - (cur - i) });
  }
  let right = out[0].x + curW + c.gap, h = curH * c.next, o = c.nextDimmer;
  for (let i = cur + 1; i < n; i++) {
    const w = h * shape(i);
    if (right + w > W) break;
    out.push({ i, x: right, w, h, o, z: 999 });
    right += w + c.gap;
    h *= c.nextSmaller;
    o *= c.nextDimmer + 0.1;
  }
  return out;
}

/// Bring the stage to the run's step. Elements stay: a photo's picture moves, those that leave the stage go, new ones are made.
function exportPaintProgress(host, s) {
  const stage = host.querySelector("#export-stage");
  const paths = (exportScreen.run && exportScreen.run.paths) || [];
  if (!stage) return;
  const total = paths.length || s.total;
  const cur = Math.max(Math.min(s.index, total) - 1, 0);
  const put = (id, words) => { const e = host.querySelector(id); if (e && e.textContent !== words) e.textContent = words; };
  put("#export-step", `Exporting ${cur + 1} of ${total}`);
  put("#export-done-n", `${s.written.length} exported`);
  put("#export-togo", `${Math.max(total - cur - 1, 0)} to go`);
  put("#export-nowname", paths[cur] ? Places.leaf(paths[cur]) : "");
  const fill = host.querySelector(".export-fill");
  if (fill) fill.style.width = `${total ? Math.round((cur / total) * 100) : 0}%`;
  const high = Math.round(window.innerHeight * EXPORT_SLIDE.nowHigh);
  stage.style.height = `${high}px`;
  const failed = new Set(s.problems.filter(([, why]) => why !== "cancelled").map(([p]) => p));
  const have = new Map([...stage.children].map((e) => [Number(e.dataset.i), e]));
  const shapes = (stage.shapes = stage.shapes || {});
  const places = exportSlides(paths.length, cur, stage.clientWidth, high, (i) => shapes[i] || EXPORT_SLIDE.shape);
  for (const at of places) {
    let el = have.get(at.i);
    have.delete(at.i);
    if (!el) el = stage.appendChild(exportSlideElement(at.i, paths[at.i], host));
    el.classList.toggle("now", at.i === cur);
    Object.assign(el.style, { left: `${at.x}px`, top: `${(high - at.h) / 2}px`, width: `${at.w}px`, height: `${at.h}px`, opacity: String(at.o), zIndex: String(at.z) });
    const mark = el.querySelector(".export-mark");
    if (failed.has(paths[at.i])) { if (!mark) el.insertAdjacentHTML("beforeend", '<span class="export-mark" title="This photo could not be exported">⚠</span>'); }
    else if (mark) mark.remove();
    // ask at the size shown; a picture already asked for larger is kept
    const px = Math.max(THUMB_FLOOR, thumbPxFor(at.w, at.h) || THUMB_SIZES[THUMB_SIZES.length - 1]);
    if (px > Number(el.dataset.px || 0)) {
      el.dataset.px = String(px);
      el.querySelector("img").src = `${thumbSrc(paths[at.i], px)}&stored=1`;
    }
  }
  for (const el of have.values()) el.remove();
}

/// One photo's place on the stage: its picture over a plain tile with its name, which is what shows when no picture of it is stored.
function exportSlideElement(i, path, host) {
  const el = document.createElement("div");
  el.className = "export-slide";
  el.dataset.i = String(i);
  el.innerHTML = `<span class="export-slide-name">${esc(Places.leaf(path))}</span><img alt="" draggable="false">`;
  const img = el.querySelector("img");
  img.onerror = () => (img.hidden = true);
  img.onload = () => {
    img.hidden = false;
    const stage = el.parentElement;
    if (!stage || !img.naturalHeight) return;
    const shape = img.naturalWidth / img.naturalHeight;
    if (Math.abs(shape - (stage.shapes[i] || EXPORT_SLIDE.shape)) > 0.01) {
      stage.shapes[i] = shape;
      if (exportScreen.status && !exportScreen.status.done) exportPaintProgress(host, exportScreen.status);
    }
  };
  return el;
}

/// The progress and the end: the carousel with its counts, the file's name, the bar and Cancel; then "N exported" with the failures, Open folder and Back.
function exportProgressHtml(s) {
  const name = (p) => esc(Places.leaf(p));
  if (!s.done) {
    return `<div class="export-wrap export-progress" data-task="${s.task}"><h3 class="export-h" id="export-step"></h3>
      <div id="export-stage"></div>
      <div class="export-sides"><span id="export-done-n"></span><span id="export-togo"></span></div>
      <div class="export-nowname" id="export-nowname"></div>
      <div class="export-bar"><div class="export-fill" style="width:0%"></div></div>
      <div class="export-go"><button type="button" class="btn" id="export-cancel">Cancel</button></div></div>`;
  }
  const n = s.written.length;
  const fails = s.problems.filter(([, why]) => why !== "cancelled");
  return `<div class="export-wrap export-done"><h3 class="export-h" id="export-result">${n} exported${s.cancelled ? ", then cancelled" : ""}${fails.length ? `, ${fails.length} failed` : ""}</h3>
    ${fails.length ? `<ul class="export-fails">${fails.map(([p, why]) => `<li><b>${name(p)}</b>: ${esc(why)}</li>`).join("")}</ul>` : ""}
    <div class="export-go"><button type="button" class="btn" id="export-open">Open folder</button><button type="button" class="btn primary" id="export-back">Back to collection</button></div></div>`;
}

/// Draw the screen: the form, the progress or the result, whichever the state is in.
function renderExport() {
  const host = $("export-body");
  if (!host) return;
  const st = exportScreen;
  const status = st.run ? st.status || { total: 0, index: 0, current: "", written: [], problems: [], done: false, cancelled: false } : null;
  const running = !!status && !status.done;
  host.closest(".export-screen").classList.toggle("running", running); // the carousel takes the window's width
  // a step of the run already on screen moves its pictures and keeps everything else
  const shown = running && host.querySelector(`.export-progress[data-task="${status.task}"]`);
  if (shown) return exportPaintProgress(host, status);
  host.innerHTML = status ? exportProgressHtml(status) : exportHtml(st, exportRecent());
  exportWire(host);
  if (running) exportPaintProgress(host, status);
  const token = ++st.fillToken;
  if (!st.run && exportCurrentPaths().length > EXPORT_THUMB_CHUNK) requestAnimationFrame(() => exportFillStrip(token));
}

function exportRecent() {
  const r = (typeof settings !== "undefined" && settings && settings.export_recent) || [];
  return r.slice(0, 3);
}

function exportBack() {
  exportScreen.fillToken++;
  clearInterval(exportScreen.poll);
  exportScreen.poll = 0;
  exportScreen.run = null;
  exportScreen.status = null;
  showLibrary(); // the collection that was open
  if (typeof openCollection !== "undefined" && openCollection && onScreen("library")) setWindowTitle(openCollection.name); // not "Export photos" any more (#1043)
}

function exportWire(host) {
  const st = exportScreen;
  host.querySelectorAll("[data-export-source]").forEach((b) => (b.onclick = () => {
    if (b.disabled) return;
    st.source = b.dataset.exportSource;
    st.picked = true;
    st.error = "";
    renderExport();
    exportCheckNames();
    exportCheckRoom();
  }));
  host.querySelectorAll("[data-export-size]").forEach((b) => (b.onclick = (e) => {
    if (e.target && e.target.id === "export-custom-px") return;
    st.size = b.dataset.exportSize;
    renderExport();
    exportCheckRoom();
  }));
  const px = host.querySelector("#export-custom-px");
  if (px) {
    px.onfocus = () => { if (st.size !== "custom") { st.size = "custom"; renderExport(); $("export-custom-px").focus(); } };
    px.oninput = () => {
      st.custom = px.value;
      st.size = "custom";
      const { bad } = exportEdge("custom", px.value);
      if (!bad) try { localStorage.setItem(EXPORT_CUSTOM_KEY, String(Math.round(Number(px.value)))); } catch (_) {}
      host.querySelector("#export-run").disabled = !exportCanRun(st, exportCurrentPaths().length, bad);
      exportCheckRoom();
      const warn = host.querySelector("#export-bad");
      if (warn) warn.hidden = !bad;
      else if (bad) renderExport();
    };
  }
  const dir = host.querySelector("#export-dir");
  if (dir) {
    dir.oninput = () => {
      st.dir = dir.value;
      host.querySelector("#export-run").disabled = !exportCanRun(st, exportCurrentPaths().length, exportEdge(st.size, st.custom).bad);
      exportCheckRoom();
    };
    dir.onchange = () => { st.dir = dir.value.trim(); exportCheckNames(); exportCheckRoom(); };
  }
  const choose = host.querySelector("#export-choose");
  if (choose) choose.onclick = async () => {
    const picked = await open({ directory: true, defaultPath: st.dir || (settings && settings.export_folder) || undefined, title: "Choose the folder exports go to" });
    if (!picked) return;
    st.dir = picked;
    renderExport();
    exportCheckNames();
    exportCheckRoom();
  };
  const hqBox = host.querySelector("#export-hq-box");
  if (hqBox) hqBox.onchange = () => { st.hq = hqBox.checked; exportCheckEstimate(); };
  const go = host.querySelector("#export-run");
  if (go) go.onclick = exportStart;
  const cancel = host.querySelector("#export-cancel");
  if (cancel) cancel.onclick = () => { if (st.run) cancelTask(st.run.task); cancel.disabled = true; };
  const openBtn = host.querySelector("#export-open");
  if (openBtn) openBtn.onclick = () => invoke("ingest_reveal", { path: st.dir }).catch(() => {});
  const back = host.querySelector("#export-back");
  if (back) back.onclick = exportBack;
}

/// How many names the chosen photos would find taken in the folder (asked of the backend; a late answer for an older choice is dropped).
async function exportCheckNames() {
  const st = exportScreen, token = ++st.clashToken;
  if (!st.dir.trim()) { st.clashes = 0; return; }
  try {
    const n = (await Bus.request("photo.export.clashes.get", { dir: st.dir.trim(), paths: exportCurrentPaths() })).clashes;
    if (token !== st.clashToken || st.run) return;
    st.clashes = n;
    const line = $("export-names");
    if (line) renderExport();
  } catch (e) {
    slog(`export: names not checked: ${e}`, "warn");
  }
}

/// "High quality" (#1066, JW 332): a checkbox shown ONLY while it applies to the chosen photos and size, with the line that says what it does and what it
/// adds; and the estimated time of the whole export, whether or not the box is there. Both come from photo.export.estimate.get (the agent asks the same row).
function exportQualityHtml(st) {
  const q = st.quality;
  const box = q && q.high_quality_applies
    ? `<label class="export-check" id="export-hq"><input type="checkbox" id="export-hq-box"${st.hq ? " checked" : ""}> <span>${esc(q.help || "High quality")}</span></label>`
    : '<label class="export-check" id="export-hq" hidden></label>';
  const time = q && q.estimate ? `<p class="export-line" id="export-time">Estimated time: ${esc(q.estimate)}</p>` : '<p class="export-line" id="export-time" hidden></p>';
  return box + time;
}

/// Ask what this export would take and whether High quality applies; again whenever the photos, size or choice change. A late answer is dropped.
function exportCheckEstimate() {
  const st = exportScreen, token = ++st.qualityToken;
  const paths = exportCurrentPaths();
  const { edge, bad } = exportEdge(st.size, st.custom);
  const draw = () => {
    const host = $("export-quality-box");
    if (!host) return;
    host.innerHTML = exportQualityHtml(st);
    const box = $("export-hq-box");
    if (box) box.onchange = () => { st.hq = box.checked; exportCheckEstimate(); };
  };
  if (bad || !paths.length) { st.quality = null; draw(); return; }
  Bus.request("photo.export.estimate.get", { paths, long_edge: edge, high_quality: st.hq }).then((q) => {
    if (token !== st.qualityToken || st.run) return;
    st.quality = q || null;
    draw();
  }).catch((e) => slog(`export: estimate not asked: ${e}`, "warn"));
}

/// Whether Export is enabled: photos, a folder, a size that is a number, and room (when the backend has said there is none, it stays off; no answer yet or an unreadable disk does not stop it).
function exportCanRun(st, n, bad) {
  return n > 0 && !st.folding && !!st.dir.trim() && !bad && !(st.room && st.room.fits === false);
}

/// The line under the folder: quiet when it fits ("About 1.4 GB · 62 GB free on E:"), a warning when it does not; nothing when the backend has none.
function exportRoomHtml(room) {
  if (!room || !room.line) return '<p class="export-line" id="export-room" hidden></p>';
  return `<p class="${room.fits ? "export-line" : "export-warn"}" id="export-room">${esc(room.line)}</p>`;
}

/// Ask the backend how much this export writes and whether the folder's drive has room (#1050), again whenever the photos, the folder or the size change.
/// The answer is drawn into the line and the Export button without redrawing the page; a late answer for an older choice is dropped. The old answer is
/// cleared at once, so a line never describes a choice that is gone. The run asks again when it starts.
function exportCheckRoom() {
  exportCheckEstimate();
  const st = exportScreen, token = ++st.roomToken;
  clearTimeout(st.roomTimer);
  st.room = null;
  const apply = () => {
    const line = $("export-room");
    if (line) line.outerHTML = exportRoomHtml(st.room);
    const go = $("export-run");
    if (go) go.disabled = !exportCanRun(st, exportCurrentPaths().length, exportEdge(st.size, st.custom).bad);
  };
  apply();
  const paths = exportCurrentPaths();
  if (!st.dir.trim() || !paths.length) return;
  st.roomTimer = setTimeout(async () => {
    const { edge, bad } = exportEdge(st.size, st.custom);
    if (bad) return;
    try {
      const room = await invoke("export_room", { paths, outDir: st.dir.trim(), longEdge: edge });
      if (token !== st.roomToken || st.run) return;
      st.room = room || null;
      apply();
    } catch (e) {
      slog(`export: room not checked: ${e}`, "warn");
    }
  }, 150);
}

async function exportStart() {
  const st = exportScreen;
  const { edge, bad } = exportEdge(st.size, st.custom);
  const paths = exportCurrentPaths();
  if (bad || !paths.length || !st.dir.trim()) return;
  st.error = "";
  try {
    // High quality goes with the run only while it applies (so a run where it did not leaves the remembered choice alone)
    const run = { paths, out_dir: st.dir.trim(), long_edge: edge };
    if (st.quality && st.quality.high_quality_applies) run.high_quality = !!st.hq;
    const task = (await Bus.request("photo.export.run", run)).task;
    st.run = { task, paths };
    st.status = { task, total: paths.length, index: 0, current: "", written: [], problems: [], done: false, cancelled: false };
    slog(`export started: ${paths.length} photo(s) to ${st.dir}${edge ? ` at ${edge} px` : ""}`);
    renderExport();
    clearInterval(st.poll);
    st.poll = setInterval(exportPoll, 400);
  } catch (e) {
    st.error = String((e && e.message) || e);
    slog(`export refused: ${st.error}`, "error");
    renderExport();
  }
}

async function exportPoll() {
  const st = exportScreen;
  if (!st.run) { clearInterval(st.poll); st.poll = 0; return; }
  let s = null;
  try { s = await invoke("export_status"); } catch (_) {}
  if (!s || s.task !== st.run.task) return;
  st.status = s;
  if (s.done) {
    clearInterval(st.poll);
    st.poll = 0;
    try { SL.dispatch({ type: "fact/settings.loaded", settings: await invoke("ingest_settings") }); } catch (_) {} // the folder is the newest recent one now
  }
  renderExport();
}

/// Open the screen for the open collection (the Utilities card's Export photos...).
/// `source` ("selected", from a menu's "Export N photos…", #1043) starts on that tile when it has photos; else the default tile.
function openExportScreen(source) {
  const st = exportScreen;
  st.lists = exportListsNow();
  st.source = source && st.lists[source] && st.lists[source].length ? source : exportDefaultSource(st.lists);
  st.size = "original";
  st.hq = !!(typeof settings !== "undefined" && settings && settings.export_high_quality);
  st.quality = null;
  try { st.custom = Number(localStorage.getItem(EXPORT_CUSTOM_KEY)) || 4096; } catch (_) { st.custom = 4096; }
  st.dir = (typeof settings !== "undefined" && settings && settings.export_folder) || "";
  st.run = null;
  st.status = null;
  st.error = "";
  st.clashes = 0;
  st.picked = false;
  st.folding = true; // before the first draw, so nothing can be run on the files as listed
  st.lines = {};
  showView("export");
  setWindowTitle("Export photos");
  st.room = null;
  renderExport();
  exportFold(source);
}

// Esc leaves the screen like Back (a typing field keeps its Esc)
window.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || !onScreen("export")) return;
  if (e.target && e.target.matches && e.target.matches("input, textarea")) return;
  e.preventDefault();
  if (exportScreen.run && !(exportScreen.status && exportScreen.status.done)) return; // an export in progress is cancelled with its button
  exportBack();
});

// the header's Back button
{
  const b = document.getElementById("export-head-back");
  if (b) b.onclick = exportBack;
}
