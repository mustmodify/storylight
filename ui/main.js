// Storylight UI — import + develop.
const { invoke } = window.__TAURI__.core;
const { open } = window.__TAURI__.dialog;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const esc = (s) =>
  String(s).replace(/[&<>"']/g, (c) =>
    ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c])
  );

// ---- diagnostics -------------------------------------------------------
// Forward discrete UI actions (and any error) to the Rust logger, which files
// them under the `ui` bucket. Fire-and-forget: logging must never block or throw
// into the UI. Keep calls to real user actions — never per-pointer-move.
function slog(msg, level = "info") {
  try { invoke("log_ui", { level, msg }); } catch (_) {}
  if (level === "error") console.error(msg);
  else if (level === "warn") console.warn(msg);
}
window.addEventListener("error", (e) => {
  slog(`JS error: ${e.message} @ ${(e.filename || "").split(/[\\/]/).pop()}:${e.lineno}:${e.colno}`, "error");
});
window.addEventListener("unhandledrejection", (e) => {
  const r = e.reason;
  slog(`unhandled rejection: ${r && r.message ? r.message : r}`, "error");
});

// ------------------------------------------------------------------ views

const views = {
  home: $("view-home"),
  import: $("view-import"),
  library: $("view-library"),
  develop: $("view-develop"),
};
const tabs = {
  home: $("tab-home"),
  import: $("tab-import"),
  library: $("tab-library"),
  develop: $("tab-develop"),
};

function showView(name) {
  slog(`view → ${name}`);
  for (const [k, el] of Object.entries(views)) el.classList.toggle("active", k === name);
  for (const [k, el] of Object.entries(tabs)) el.classList.toggle("active", k === name);
  // The GPU viewport is a native window: hide it when we leave Develop,
  // otherwise it floats above the import screen.
  if (name === "develop") syncViewportRect();
  else invoke("set_viewport_rect", { x: 0, y: 0, w: 0, h: 0 }).catch(() => {});
}
tabs.import.onclick = () => showView("import");
tabs.develop.onclick = () => showView("develop");
tabs.home.onclick = () => showHome();

// ------------------------------------------------------------------ helpers

const fmtBytes = (b) => {
  if (b > 1e9) return (b / 1e9).toFixed(1) + " GB";
  if (b > 1e6) return Math.round(b / 1e6) + " MB";
  return Math.round(b / 1e3) + " KB";
};
const MONTHS = ["January","February","March","April","May","June","July","August","September","October","November","December"];
function prettyDate(s) {
  // "2026-08-08 12:27:46"
  const [d, t] = s.split(" ");
  const [y, m, day] = d.split("-").map(Number);
  let [hh, mm] = t.split(":").map(Number);
  const ap = hh >= 12 ? "pm" : "am";
  hh = hh % 12 || 12;
  return `${MONTHS[m - 1]} ${day}, ${y} · ${hh}:${String(mm).padStart(2, "0")}${ap}`;
}
/// "August 29, 2026 · 4:02pm – 5:30pm", or with both dates when a shoot runs
/// past midnight. The date belongs here even when it is also the title, because
/// once an event is named the title no longer says when it happened.
function dateAndRange(a, b) {
  const day = (s) => {
    const [y, m, d] = s.split(" ")[0].split("-").map(Number);
    return `${MONTHS[m - 1]} ${d}, ${y}`;
  };
  const t = (s) => {
    let [hh, mm] = s.split(" ")[1].split(":").map(Number);
    const ap = hh >= 12 ? "pm" : "am";
    hh = hh % 12 || 12;
    return `${hh}:${String(mm).padStart(2, "0")}${ap}`;
  };
  if (day(a) !== day(b)) return `${day(a)} · ${t(a)} – ${day(b)} · ${t(b)}`;
  return t(a) === t(b) ? `${day(a)} · ${t(a)}` : `${day(a)} · ${t(a)} – ${t(b)}`;
}

function timeRange(a, b) {
  const t = (s) => {
    let [hh, mm] = s.split(" ")[1].split(":").map(Number);
    const ap = hh >= 12 ? "pm" : "am";
    hh = hh % 12 || 12;
    return `${hh}:${String(mm).padStart(2, "0")}${ap}`;
  };
  return t(a) === t(b) ? t(a) : `${t(a)} – ${t(b)}`;
}

/// Pick `k` frames spread across the event's *duration*, not its first few
/// seconds. Spacing by time rather than by index matters because a shoot is
/// mostly bursts: index-spacing would return six frames of one burst.
function sampleAcross(shots, k) {
  if (shots.length <= k) return shots;
  const t0 = shots[0].epoch;
  const span = shots[shots.length - 1].epoch - t0;
  if (span <= 0) {
    // All one instant: fall back to even index spacing.
    return Array.from({ length: k }, (_, i) =>
      shots[Math.round((i * (shots.length - 1)) / (k - 1))]
    );
  }
  const picked = [];
  const used = new Set();
  for (let i = 0; i < k; i++) {
    const target = t0 + (span * i) / (k - 1);
    // Nearest unused frame to this moment.
    let best = -1;
    let bestD = Infinity;
    for (let j = 0; j < shots.length; j++) {
      if (used.has(j)) continue;
      const d = Math.abs(shots[j].epoch - target);
      if (d < bestD) {
        bestD = d;
        best = j;
      }
    }
    if (best >= 0) {
      used.add(best);
      picked.push(best);
    }
  }
  return picked.sort((a, b) => a - b).map((i) => shots[i]);
}

// ------------------------------------------------------------------ state

let devices = [];
let device = null;
let groups = [];
let settings = null;
let expanded = new Set();
let selected = new Set();
// Thumbnail data-URIs, capped as an LRU so a long culling session can't grow
// the webview heap without bound (~45KB per entry × cap ≈ 35MB worst case).
// Map iteration order is insertion order, so eviction is just "delete oldest".
const thumbCache = new Map();
const THUMB_CACHE_MAX = 800;
function thumbCachePut(path, uri) {
  if (thumbCache.has(path)) thumbCache.delete(path);
  thumbCache.set(path, uri);
  while (thumbCache.size > THUMB_CACHE_MAX) {
    thumbCache.delete(thumbCache.keys().next().value);
  }
}

// ------------------------------------------------------------------ devices

async function loadDevices() {
  $("groups").innerHTML = `<div class="empty">Looking for cards…</div>`;
  devices = await invoke("ingest_devices");
  const el = $("devices");
  if (!devices.length) {
    el.innerHTML = "";
    $("groups").innerHTML =
      `<div class="empty">No camera card found.<br><small>Insert a card with a DCIM folder and press Rescan.</small></div>`;
    return;
  }
  if (!device || !devices.find((d) => d.volume_id === device.volume_id)) device = devices[0];
  el.innerHTML = devices
    .map(
      (d) => `<div class="device-chip ${d.volume_id === device.volume_id ? "active" : ""}"
                   data-vol="${esc(d.volume_id)}">
        <b>${esc(d.label)}</b>
        <small>${esc(d.root)} · ${d.file_count} files · ${fmtBytes(d.total_bytes)}</small>
      </div>`
    )
    .join("");
  el.querySelectorAll(".device-chip").forEach((c) => {
    c.onclick = () => {
      device = devices.find((d) => d.volume_id === c.dataset.vol);
      loadDevices().then(scan);
    };
  });
  await scan();
}

async function scan() {
  if (!device) return;
  $("groups").innerHTML = `<div class="empty">Reading ${esc(device.label)}…</div>`;
  try {
    groups = await invoke("ingest_scan", { root: device.root, volumeId: device.volume_id });
    render();
  } catch (e) {
    $("groups").innerHTML = `<div class="empty">Could not read the card: ${esc(e)}</div>`;
  }
}

// ------------------------------------------------------------------ render

function render() {
  if (!groups.length) {
    $("groups").innerHTML = `<div class="empty">No photos on this card.</div>`;
    return;
  }
  $("groups").innerHTML = groups.map(groupHtml).join("");
  groups.forEach(wireGroup);
  loadThumbs();
}

function groupHtml(g) {
  const title = g.name || prettyDate(g.start);
  const imported = g.imported;
  const isOpen = expanded.has(g.key);
  const shown = isOpen ? g.shots : sampleAcross(g.shots, 6);
  const raws = g.shots.filter((s) => s.is_raw).length;

  let badges = "";
  if (imported) {
    badges += imported.verified
      ? `<span class="badge ok">Imported &amp; verified</span>`
      : `<span class="badge err">Imported, NOT verified</span>`;
    if (g.changed_since_import)
      badges += `<span class="badge warn">Card changed since import</span>`;
    if (imported.copies.length)
      badges += `<span class="badge">${imported.copies.length} extra cop${
        imported.copies.length === 1 ? "y" : "ies"
      }</span>`;
  }

  const meta = `
    <div class="event-meta">
      <span>${esc(dateAndRange(g.start, g.end))}</span>
      <span>${g.count} photo${g.count === 1 ? "" : "s"}${
    raws && raws !== g.count ? ` (${raws} raw)` : ""
  }</span>
      <span>${fmtBytes(g.total_bytes)}</span>
      ${badges}
    </div>`;

  const thumbs = `
    <div class="thumbs ${isOpen ? "all" : ""}" data-key="${esc(g.key)}">
      ${shown
        .map(
          (s) =>
            `<img class="thumb ph" data-path="${esc(s.path)}" data-file="${esc(s.filename)}"
                  title="${esc(s.filename)}${isOpen ? " — shift-click to split the event here" : ""}" alt="">`
        )
        .join("")}
    </div>`;

  const splitHint =
    isOpen && !imported
      ? `<div class="dest" style="margin-top:6px">Shift-click a photo to split the event there</div>`
      : "";
  const more =
    g.count > 6
      ? `<button class="link" data-act="expand">${
          isOpen ? "Show fewer" : `See all ${g.count} images`
        }</button>`
      : "";

  const mergeBox = `<label style="display:flex;gap:6px;align-items:center;color:var(--dim)">
      <input type="checkbox" data-act="select" ${selected.has(g.key) ? "checked" : ""}> merge</label>`;

  let actions;
  if (imported) {
    actions = `
      <button class="btn" data-act="open">Open collection</button>
      <button class="btn" data-act="copy">Make another copy</button>
      <button class="btn danger" data-act="delete">Delete from card</button>
      ${more} ${mergeBox}
      <span class="dest">${esc(imported.destination)}</span>`;
  } else {
    actions = `
      <button class="btn primary" data-act="import">Import ${g.count} photos</button>
      ${more} ${mergeBox}
      <button class="link" data-act="forget" title="Undo merges and splits for this event">reset</button>
      <span class="dest" data-role="dest"></span>`;
  }

  return `
    <div class="event ${imported && !g.changed_since_import ? "imported" : ""}" data-key="${esc(g.key)}">
      <div class="event-title ${g.name ? "named" : ""}" data-act="rename"
           title="Click to name this event">${esc(title)}</div>
      ${meta}
      ${thumbs}
      ${splitHint}
      <div class="actions">${actions}</div>
      <div class="progress-block" style="display:none">
        <div class="bar-label">Copying</div>
        <div class="progress" data-bar="copy"><div></div></div>
        <div class="bar-label">Verifying</div>
        <div class="progress verify" data-bar="verify"><div></div></div>
      </div>
      <div class="progress-note" style="display:none"></div>
      <div class="done-slot"></div>
    </div>`;
}

function wireGroup(g) {
  const root = document.querySelector(`.event[data-key="${CSS.escape(g.key)}"]`);
  if (!root) return;
  const act = (name) => root.querySelector(`[data-act="${name}"]`);

  act("rename").onclick = () => beginRename(g, root);

  const exp = act("expand");
  if (exp)
    exp.onclick = () => {
      expanded.has(g.key) ? expanded.delete(g.key) : expanded.add(g.key);
      render();
    };

  const sel = act("select");
  if (sel)
    sel.onchange = () => {
      sel.checked ? selected.add(g.key) : selected.delete(g.key);
      updateMergeBar();
    };

  const imp = act("import");
  if (imp) imp.onclick = () => runImport(g, root, false);

  const forget = act("forget");
  if (forget)
    forget.onclick = async () => {
      groups = await invoke("ingest_forget_edits", {
        root: device.root,
        volumeId: device.volume_id,
        key: g.key,
      });
      render();
    };

  const cp = act("copy");
  if (cp) cp.onclick = () => runImport(g, root, true);

  const op = act("open");
  if (op)
    op.onclick = async () => {
      try {
        const c = await invoke("library_describe", { path: g.imported.destination });
        if (!c.present) throw new Error(`Folder is missing:
${g.imported.destination}`);
        await enterCollection(c);
        showView("library");
      } catch (e) {
        // A moved or renamed folder is recoverable — offer to relink it.
        const relink = confirm(
          `${e}

Has this collection moved? Choose its new folder to relink it.`
        );
        if (!relink) return;
        const dir = await open({ directory: true, title: "Locate this collection" });
        if (!dir) return;
        try {
          await invoke("ingest_relink", { key: g.key, newPath: dir });
          await scan();
        } catch (e2) {
          alert(e2);
        }
      }
    };

  const del = act("delete");
  if (del) del.onclick = () => confirmDelete(g);

  // Show where an un-imported group would land.
  // Shift-click inside the expanded grid splits the event at that frame.
  if (expanded.has(g.key) && !g.imported) {
    root.querySelectorAll(".thumbs.all img.thumb").forEach((img) => {
      img.onclick = async (ev) => {
        if (!ev.shiftKey) return;
        groups = await invoke("ingest_split", {
          root: device.root,
          volumeId: device.volume_id,
          key: g.key,
          filename: img.dataset.file,
        });
        expanded.delete(g.key);
        render();
      };
    });
  }

  const destEl = root.querySelector('[data-role="dest"]');
  if (destEl) {
    invoke("ingest_destination", { name: g.name || "", start: g.start })
      .then((d) => {
        destEl.textContent = g.name ? `→ ${d}` : "Name this event to choose its folder";
      })
      .catch(() => {});
  }
}

function beginRename(g, root) {
  const el = root.querySelector(".event-title");
  const input = document.createElement("input");
  input.className = "event-title-input";
  input.value = g.name || "";
  input.placeholder = prettyDate(g.start);
  el.replaceWith(input);
  input.focus();
  input.select();
  const commit = async (save) => {
    if (save) {
      await invoke("ingest_set_name", { key: g.key, name: input.value });
      g.name = input.value.trim() || null;
    }
    render();
  };
  input.onkeydown = (e) => {
    if (e.key === "Enter") commit(true);
    if (e.key === "Escape") commit(false);
  };
  input.onblur = () => commit(true);
}

// ------------------------------------------------------------------ merge

function updateMergeBar() {
  let bar = $("merge-bar");
  if (selected.size < 2) {
    if (bar) bar.remove();
    return;
  }
  if (!bar) {
    bar = document.createElement("div");
    bar.id = "merge-bar";
    bar.style.cssText =
      "position:fixed;left:50%;transform:translateX(-50%);bottom:22px;background:var(--raised);" +
      "border:1px solid var(--accent);border-radius:8px;padding:10px 14px;display:flex;gap:10px;align-items:center";
    document.body.appendChild(bar);
  }
  bar.innerHTML = `<span>${selected.size} events selected</span>
    <button class="btn" id="do-merge">Merge into one</button>
    <button class="link" id="clear-merge">Cancel</button>`;
  $("do-merge").onclick = async () => {
    groups = await invoke("ingest_merge", {
      root: device.root,
      volumeId: device.volume_id,
      keys: [...selected],
    });
    selected.clear();
    updateMergeBar();
    render();
  };
  $("clear-merge").onclick = () => {
    selected.clear();
    updateMergeBar();
    render();
  };
}

// ------------------------------------------------------------------ thumbs

let thumbObserver = null;
const thumbQueue = [];
let thumbPumping = false;

/// Fetch thumbnails only for images near the viewport. Eagerly decoding a
/// 678-frame event meant ~600 raw header reads plus 10 MB of base64 in the DOM,
/// which is what made scrolling stutter.
function loadThumbs() {
  if (thumbObserver) thumbObserver.disconnect();
  thumbQueue.length = 0;
  thumbObserver = new IntersectionObserver(
    (entries) => {
      for (const e of entries) {
        if (!e.isIntersecting) continue;
        const img = e.target;
        thumbObserver.unobserve(img);
        const cached = thumbCache.get(img.dataset.path);
        if (cached) {
          img.src = cached;
          img.classList.remove("ph");
        } else {
          thumbQueue.push(img);
        }
      }
      pumpThumbs();
    },
    { rootMargin: "600px 0px" }
  );
  document.querySelectorAll("img.thumb").forEach((img) => thumbObserver.observe(img));
}

async function pumpThumbs() {
  if (thumbPumping) return;
  thumbPumping = true;
  try {
    while (thumbQueue.length) {
      // Small batches keep the UI thread responsive and let newly scrolled-to
      // images jump the queue on the next pass.
      const slice = thumbQueue.splice(0, 8).filter((img) => img.isConnected);
      if (!slice.length) continue;
      const uris = await invoke("ingest_thumbs", {
        paths: slice.map((e) => e.dataset.path),
        maxPx: 320,
      });
      slice.forEach((img, j) => {
        if (!uris[j]) return;
        thumbCachePut(img.dataset.path, uris[j]);
        img.src = uris[j];
        img.classList.remove("ph");
      });
    }
  } finally {
    thumbPumping = false;
  }
}

// ------------------------------------------------------------------ import

listen("ingest://progress", (e) => {
  const p = e.payload;
  const root = document.querySelector(`.event[data-key="${CSS.escape(p.key)}"]`);
  if (!root) return;
  const copyBar = root.querySelector('[data-bar="copy"] > div');
  const verifyBar = root.querySelector('[data-bar="verify"] > div');
  const note = root.querySelector(".progress-note");
  root.querySelectorAll(".progress-block").forEach((b) => (b.style.display = "block"));
  note.style.display = "block";

  const pct = (n) => `${(n / Math.max(p.bytes_total, 1)) * 100}%`;
  copyBar.style.width = pct(p.bytes_done);
  verifyBar.style.width = pct(p.bytes_verified);

  if (p.phase === "done") {
    note.textContent = `${p.total} of ${p.total} — finishing…`;
  } else {
    const verb = p.phase === "verify" ? "Verifying" : "Copying";
    note.textContent = `${verb} ${p.done + 1} of ${p.total} — ${p.current} · copied ${fmtBytes(
      p.bytes_done
    )} / verified ${fmtBytes(p.bytes_verified)} of ${fmtBytes(p.bytes_total)}`;
  }
});

async function runImport(g, root, extraCopy) {
  let dest = null;
  if (extraCopy) {
    dest = await open({ directory: true, title: "Choose a folder for the extra copy" });
    if (!dest) return;
  } else {
    if (!settings.library_root.trim()) {
      alert("Choose a library folder first (the cog, top right).");
      return openSettings();
    }
    if (!g.name) {
      alert("Name this event first — click the date heading. The name becomes its folder.");
      return;
    }
  }

  root.querySelectorAll("button").forEach((b) => (b.disabled = true));
  try {
    const res = await invoke("ingest_import", {
      key: g.key,
      name: g.name || "",
      start: g.start,
      contentHash: g.content_hash,
      shots: g.shots,
      overrideDest: dest,
      extraCopy,
    });
    g.imported = res.record;
    g.changed_since_import = false;
    showDone(g, root, res.outcome, extraCopy);
  } catch (e) {
    root.querySelector(".progress-note").textContent = `Import failed: ${e}`;
    root.querySelectorAll("button").forEach((b) => (b.disabled = false));
  }
}

function showDone(g, root, outcome, wasCopy) {
  root.querySelectorAll(".progress-block").forEach((b) => (b.style.display = "none"));
  root.querySelector(".progress-note").style.display = "none";
  const ok = outcome.verified;
  const slot = root.querySelector(".done-slot");
  slot.innerHTML = `
    <div class="done-card">
      <div class="msg">
        <b>${ok ? "Imported and verified" : "Imported with problems"}</b>
        <small>${outcome.copied} copied${
    outcome.skipped ? `, ${outcome.skipped} already there` : ""
  } → ${esc(outcome.destination)}</small>
        ${
          outcome.failures.length
            ? `<small style="color:var(--bad)">${esc(outcome.failures.slice(0, 3).join("; "))}</small>`
            : ""
        }
      </div>
      ${
        ok && !wasCopy
          ? `<button class="btn danger" data-done="delete">Delete from card</button>`
          : ""
      }
      <button class="btn" data-done="copy">Make another copy</button>
      <button class="btn primary" data-done="done">Done</button>
    </div>`;
  const q = (n) => slot.querySelector(`[data-done="${n}"]`);
  if (q("delete")) q("delete").onclick = () => confirmDelete(g);
  q("copy").onclick = () => runImport(g, root, true);
  q("done").onclick = () => render();
}

async function confirmDelete(g) {
  if (!g.imported?.verified) {
    alert("Storylight only deletes originals after a verified import.");
    return;
  }
  const ok = confirm(
    `Permanently delete ${g.count} photos from the card?\n\n` +
      `They are copied and verified at:\n${g.imported.destination}\n\n` +
      `Cards have no Recycle Bin — this cannot be undone.`
  );
  if (!ok) return;
  try {
    const n = await invoke("ingest_delete_from_card", {
      key: g.key,
      contentHash: g.content_hash,
      shots: g.shots,
    });
    alert(`Deleted ${n} files from the card.`);
    await loadDevices();
  } catch (e) {
    alert(`Not deleted: ${e}`);
  }
}

// ------------------------------------------------------------------ settings

async function loadSettings() {
  settings = await invoke("ingest_settings");
}
function openSettings() {
  $("lib-root").value = settings.library_root;
  $("tmpl").value = settings.folder_template;
  $("gap").value = settings.gap_secs;
  syncGapPreset();
  $("verify").checked = settings.verify_after_copy;
  updateTmplPreview();
  $("settings").showModal();
}
function updateTmplPreview() {
  const root = $("lib-root").value || "<library>";
  const rel = $("tmpl")
    .value.replace("{name}", "Oak Chorus Prom")
    .replace("{yyyy}", "2026")
    .replace("{mm}", "08")
    .replace("{dd}", "29")
    .replace("{date}", "2026-08-29");
  $("tmpl-preview").textContent = `Example: ${root}\\${rel.replace(/\//g, "\\")}`;
}
function syncGapPreset() {
  const v = String($("gap").value);
  const sel = $("gap-preset");
  sel.value = [...sel.options].some((o) => o.value === v) ? v : "";
}
$("gap-preset").onchange = () => {
  if ($("gap-preset").value) $("gap").value = $("gap-preset").value;
};
$("gap").oninput = syncGapPreset;
$("tmpl").oninput = updateTmplPreview;
$("lib-root").oninput = updateTmplPreview;
$("open-settings").onclick = openSettings;
$("settings-cancel").onclick = () => $("settings").close();
$("browse-root").onclick = async () => {
  const d = await open({ directory: true, title: "Choose your library folder" });
  if (d) {
    $("lib-root").value = d;
    updateTmplPreview();
  }
};
$("settings-save").onclick = async () => {
  const prevGap = settings.gap_secs;
  settings = {
    library_root: $("lib-root").value,
    folder_template: $("tmpl").value,
    gap_secs: Number($("gap").value),
    verify_after_copy: $("verify").checked,
  };
  await invoke("ingest_save_settings", { settings });
  $("settings").close();
  if (settings.gap_secs !== prevGap) await scan();
  else render();
};
$("rescan").onclick = () => loadDevices();

// ------------------------------------------------------------------ develop

const viewportEl = $("viewport");
const statsEl = $("stats");

function syncViewportRect() {
  if (!views.develop.classList.contains("active")) return;
  const r = viewportEl.getBoundingClientRect();
  invoke("set_viewport_rect", { x: r.x, y: r.y, w: r.width, h: r.height }).catch(
    (e) => (statsEl.textContent = `viewport error: ${e}`)
  );
}
new ResizeObserver(syncViewportRect).observe(viewportEl);

$("open").onclick = async () => {
  const path = await open({
    multiple: false,
    filters: [
      {
        name: "Raw / image files",
        extensions: ["cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "dng", "pef", "srw"],
      },
    ],
  });
  if (!path) return;
  // A hand-picked file is not part of a grouping, so drop any back-link.
  if (typeof developContext !== "undefined") {
    developContext = null;
    renderDevelopNav();
  }
  if (typeof resetDevelop === "function") resetDevelop();
  statsEl.textContent = "Decoding…";
  try {
    const res = await invoke("open_image", { path });
    $("filename").textContent = path.split(/[\\/]/).pop();
    statsEl.textContent = `Image: ${res.width}×${res.height} (half-res preview)\nDecode: ${res.decode_ms.toFixed(
      0
    )} ms`;
  } catch (e) {
    statsEl.textContent = `Open failed: ${e}`;
  }
};

// Develop sliders now live in develop.js (buildDevelopPanel / pushDevelop).

// ------------------------------------------------------------- background tasks
// The tasks button mirrors the backend task registry: a spinner + count while
// anything runs, and a dropdown panel listing every queued/running/finished
// task with live progress. Everything here is fed by `tasks://changed` events.

let tasksList = [];

function renderTasksButton() {
  const btn = $("tasks-btn");
  if (!btn) return;
  const running = tasksList.filter((t) => t.state === "running").length;
  btn.classList.toggle("busy", running > 0);
  btn.innerHTML = running ? `<span class="spin"></span>${running} task${running === 1 ? "" : "s"}` : "Tasks";
  const panel = $("tasks-panel");
  if (panel && !panel.hidden) renderTasksPanel();
}

function renderTasksPanel() {
  const panel = $("tasks-panel");
  if (!panel) return;
  const rows = [...tasksList]
    .sort((a, b) => b.started_ms - a.started_ms)
    .map((t) => {
      const pct = t.total ? Math.round((t.done / t.total) * 100) : 0;
      const secs = (((t.finished_ms || Date.now()) - t.started_ms) / 1000).toFixed(1);
      const state =
        t.state === "running" ? `${t.done} / ${t.total}` : t.state === "done" ? "✓ done" : "✗ failed";
      const body =
        t.state === "running"
          ? `<div class="scan-track"><div class="scan-fill" style="width:${pct}%"></div></div>`
          : `<div class="task-detail">${esc(t.detail || "")} · ${secs}s</div>`;
      return `<div class="task-row ${t.state}">
        <div class="task-top"><span class="task-label">${esc(t.label)}</span><span class="task-state">${state}</span></div>
        ${body}</div>`;
    })
    .join("");
  panel.innerHTML = rows || `<div class="task-empty">No background tasks yet this session.</div>`;
}

listen("tasks://changed", (ev) => {
  tasksList = ev.payload || [];
  renderTasksButton();
});

$("tasks-btn").onclick = async () => {
  const panel = $("tasks-panel");
  if (panel.hidden) {
    try {
      tasksList = await invoke("tasks_list");
    } catch {}
    renderTasksPanel();
    panel.hidden = false;
  } else {
    panel.hidden = true;
  }
};

// Click-away closes the panel.
window.addEventListener("pointerdown", (e) => {
  const panel = $("tasks-panel");
  const btn = $("tasks-btn");
  if (panel && !panel.hidden && !panel.contains(e.target) && !(btn && btn.contains(e.target))) {
    panel.hidden = true;
  }
});

// ------------------------------------------------------------------ boot

(async () => {
  await loadSettings();
  // Land on Home; scan for cards in the background so the Import tab is ready.
  showHome();
  loadDevices();
})();
