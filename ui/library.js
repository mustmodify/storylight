// Storylight library view — catalog → collection → grouping → image.
// Loaded after main.js and shares its helpers.

let collections = [];
let openCollection = null;
let groupings = [];
let openGrouping = null;
const selectedGroupings = new Set();
/// null means "use the backend default"; the slider fills this in.
let groupingParams = { gap_secs: 120, max_distance: 22 };

function similarityWord(d) {
  if (d <= 12) return "tight";
  if (d <= 19) return "fine";
  if (d <= 24) return "normal";
  if (d <= 28) return "loose";
  return "very loose";
}

/// Deterministic per-stack scatter. Seeded from the grouping so a pile looks
/// identical every render instead of reshuffling as you scroll.
function scatterAngles(seed, n) {
  let s = (seed >>> 0) || 1;
  const rnd = () => {
    s ^= s << 13; s >>>= 0;
    s ^= s >>> 17;
    s ^= s << 5; s >>>= 0;
    return s / 4294967296;
  };
  const out = [];
  for (let i = 0; i < n; i++) {
    // Deeper sheets lean further out.
    const mag = 4 + rnd() * 10;
    out.push((rnd() < 0.5 ? -1 : 1) * mag);
  }
  // The top sheet sits square to the viewer so the picture stays readable.
  out[out.length - 1] = 0;
  return out;
}

async function showLibrary() {
  showView("library");
  if (openCollection) renderCollection();
  else await renderLibraryRoot();
}

async function renderLibraryRoot() {
  openCollection = null;
  $("library-crumbs").innerHTML = "<span>Library</span>";
  $("library-body").innerHTML = '<div class="empty">Reading library…</div>';
  collections = await invoke("library_collections");
  if (!collections.length) {
    $("library-body").innerHTML =
      '<div class="empty">Nothing imported yet.<br><small>Import a card and it will appear here.</small></div>';
    return;
  }
  $("library-body").innerHTML =
    '<div class="collections">' +
    collections
      .map(
        (c, i) =>
          `<div class="coll-card ${c.present ? "" : "missing"}" data-i="${i}">
             <img class="thumb ph" ${c.cover ? `data-path="${esc(c.cover)}"` : ""} alt="">
             <h3>${esc(c.name)}</h3>
             <small>${c.present ? "" : "folder missing · "}${
            c.start ? esc(dateAndRange(c.start, c.end)) : ""
          }</small>
             <small>${c.count} photos · ${fmtBytes(c.total_bytes)}</small>
           </div>`
      )
      .join("") +
    "</div>";
  document.querySelectorAll(".coll-card").forEach((el) => {
    el.onclick = () => {
      const c = collections[Number(el.dataset.i)];
      if (!c.present) {
        alert(`This folder is no longer at:\n${c.path}`);
        return;
      }
      enterCollection(c);
    };
  });
  loadThumbs();
}

async function enterCollection(c) {
  openCollection = c;
  openGrouping = null;
  selectedGroupings.clear();
  $("library-crumbs").innerHTML =
    `<button id="crumb-catalog">Library</button><span>›</span><span>${esc(c.name)}</span>`;
  $("crumb-catalog").onclick = () => renderLibraryRoot();
  $("library-body").innerHTML =
    `<div class="empty">Grouping ${c.count} photos by similarity…</div>`;
  try {
    groupings = await invoke("library_scan", { path: c.path, params: groupingParams });
    renderCollection();
  } catch (e) {
    $("library-body").innerHTML = `<div class="empty">${esc(e)}</div>`;
  }
}

function renderCollection() {
  const c = openCollection;
  const head = `
    <div class="collection-head">
      <h2>${esc(c.name)}</h2>
      <div class="event-meta">
        <span>${c.start ? esc(dateAndRange(c.start, c.end)) : ""}</span>
        <span>${c.count} photos</span>
        <span>${groupings.length} groupings</span>
        <span>${fmtBytes(c.total_bytes)}</span>
      </div>
      <div class="actions">
        <label style="display:flex;gap:8px;align-items:center;color:var(--dim)">
          Grouping
          <input type="range" id="similarity" min="8" max="32" step="1"
                 value="${groupingParams.max_distance}" style="width:150px">
          <span id="similarity-label" style="color:var(--text);min-width:52px">${
            similarityWord(groupingParams.max_distance)
          }</span>
        </label>
        <button class="btn" id="reset-groupings">Reset grouping</button>
        <button class="btn" id="reveal-collection">Show in Explorer</button>
      </div>
    </div>`;

  const body = groupings
    .map((g) => {
      const expanded = openGrouping === g.key;
      const sheets = sampleAcross(g.frames, Math.min(4, g.count));
      const angles = scatterAngles(g.seed, sheets.length);
      const pile = sheets
        .map(
          (f, i) =>
            `<div class="sheet" style="--a:${angles[i]}deg;transform:rotate(${angles[i]}deg);z-index:${i + 1}">
               <img class="thumb ph" data-path="${esc(f.path)}" alt="">
             </div>`
        )
        .join("");
      const label = g.name
        ? `<span class="grouping-name named">${esc(g.name)}</span>`
        : '<span class="grouping-name unnamed">Name this grouping</span>';
      return `
        <div class="grouping" data-key="${esc(g.key)}">
          <div class="stack" data-act="open">
            ${g.count > 1 ? `<span class="count">${g.count}</span>` : ""}
            ${pile}
          </div>
          <div class="grouping-cap">
            <span data-act="rename">${label}</span>
            <small>${esc(timeRange(g.start, g.end))} · ${g.count} photo${
        g.count === 1 ? "" : "s"
      }</small>
            <label style="display:flex;gap:5px;align-items:center;color:var(--faint);margin-top:4px">
              <input type="checkbox" data-act="select" ${
                selectedGroupings.has(g.key) ? "checked" : ""
              }> merge</label>
          </div>
        </div>
        ${expanded ? framePanel(g) : ""}`;
    })
    .join("");

  $("library-body").innerHTML = head + `<div class="groupings">${body}</div>`;
  $("reset-groupings").onclick = async () => {
    groupings = await invoke("library_reset_groupings", { path: c.path, params: groupingParams });
    selectedGroupings.clear();
    renderCollection();
  };
  const sim = $("similarity");
  sim.oninput = () => {
    $("similarity-label").textContent = similarityWord(Number(sim.value));
  };
  sim.onchange = async () => {
    groupingParams = { ...groupingParams, max_distance: Number(sim.value) };
    $("library-body").innerHTML = `<div class="empty">Regrouping ${c.count} photos…</div>`;
    groupings = await invoke("library_scan", { path: c.path, params: groupingParams });
    openGrouping = null;
    selectedGroupings.clear();
    renderCollection();
  };
  $("reveal-collection").onclick = () => invoke("ingest_reveal", { path: c.path });
  groupings.forEach(wireGrouping);
  loadThumbs();
  updateGroupingMergeBar();
}

function framePanel(g) {
  return `
    <div class="frame-panel" data-panel="${esc(g.key)}">
      <header>
        <b>${esc(g.name || timeRange(g.start, g.end))}</b>
        <span style="color:var(--dim)">${g.count} photos</span>
        <span style="flex:1"></span>
        <button class="link" data-act="close">Close</button>
      </header>
      <div class="frame-grid">
        ${g.frames
          .map(
            (f) =>
              `<figure data-path="${esc(f.path)}" data-file="${esc(f.filename)}">
                 <img class="thumb ph" data-path="${esc(f.path)}" alt="">
                 <figcaption>${esc(f.filename)}</figcaption>
               </figure>`
          )
          .join("")}
      </div>
      <div style="color:var(--dim);margin-top:8px;font-size:12px">
        Click a photo to open it in Develop · shift-click to split the grouping there
      </div>
    </div>`;
}

function wireGrouping(g) {
  const root = document.querySelector(`.grouping[data-key="${CSS.escape(g.key)}"]`);
  if (!root) return;
  // Opening a pile is handled by the pointer-drag code below, which can tell a
  // click from a drag; a separate onclick would fire on both.
  root.querySelector('[data-act="rename"]').onclick = () => beginGroupingRename(g, root);
  wireStackDrag(g, root.querySelector(".stack"));
  const sel = root.querySelector('[data-act="select"]');
  sel.onchange = () => {
    if (sel.checked) selectedGroupings.add(g.key);
    else selectedGroupings.delete(g.key);
    updateGroupingMergeBar();
  };

  const panel = document.querySelector(`.frame-panel[data-panel="${CSS.escape(g.key)}"]`);
  if (!panel) return;
  panel.querySelector('[data-act="close"]').onclick = () => {
    openGrouping = null;
    renderCollection();
  };
  panel.querySelectorAll("figure").forEach((fig) => {
    fig.onclick = async (ev) => {
      if (ev.shiftKey) {
        groupings = await invoke("library_split_grouping", {
          path: openCollection.path,
          key: g.key,
          filename: fig.dataset.file,
          params: groupingParams,
        });
        openGrouping = null;
        renderCollection();
        return;
      }
      openInDevelop(fig.dataset.path, g);
    };
  });
}

/// Drag one stack onto another to gather them into a single grouping.
///
/// Driven by pointer events rather than HTML5 drag-and-drop: the webview hosts
/// a native file-drop target that swallows dragstart/drop, and pointer events
/// also give us a ghost that actually follows the cursor.
let dragState = null;

function wireStackDrag(g, stack) {
  if (!stack) return;

  stack.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    dragState = {
      key: g.key,
      stack,
      startX: e.clientX,
      startY: e.clientY,
      moved: false,
      ghost: null,
      target: null,
      pointerId: e.pointerId,
    };
    stack.setPointerCapture(e.pointerId);
  });

  stack.addEventListener("pointermove", (e) => {
    if (!dragState || dragState.key !== g.key) return;
    const dx = e.clientX - dragState.startX;
    const dy = e.clientY - dragState.startY;
    if (!dragState.moved && Math.hypot(dx, dy) < 6) return;

    if (!dragState.moved) {
      dragState.moved = true;
      stack.classList.add("dragging");
      const ghost = stack.cloneNode(true);
      ghost.className = "stack drag-ghost";
      const r = stack.getBoundingClientRect();
      ghost.style.width = `${r.width}px`;
      ghost.style.height = `${r.height}px`;
      document.body.appendChild(ghost);
      dragState.ghost = ghost;
      dragState.offX = dragState.startX - r.left;
      dragState.offY = dragState.startY - r.top;
    }

    dragState.ghost.style.left = `${e.clientX - dragState.offX}px`;
    dragState.ghost.style.top = `${e.clientY - dragState.offY}px`;

    // The ghost sits under the cursor, so hide it while hit-testing.
    dragState.ghost.style.display = "none";
    const under = document.elementFromPoint(e.clientX, e.clientY);
    dragState.ghost.style.display = "";
    const targetStack = under && under.closest ? under.closest(".stack") : null;

    if (dragState.target && dragState.target !== targetStack) {
      dragState.target.classList.remove("drop-target");
      dragState.target = null;
    }
    if (targetStack && targetStack !== stack) {
      targetStack.classList.add("drop-target");
      dragState.target = targetStack;
    }
  });

  const finish = async (e) => {
    if (!dragState || dragState.key !== g.key) return;
    const state = dragState;
    dragState = null;
    try {
      stack.releasePointerCapture(state.pointerId);
    } catch {}
    stack.classList.remove("dragging");
    if (state.ghost) state.ghost.remove();
    if (state.target) state.target.classList.remove("drop-target");

    if (!state.moved) {
      // A click, not a drag: open the pile.
      openGrouping = openGrouping === g.key ? null : g.key;
      renderCollection();
      return;
    }
    if (!state.target) return;

    const targetKey = state.target.closest(".grouping")?.dataset.key;
    if (!targetKey || targetKey === g.key) return;

    const keys = new Set([g.key, targetKey]);
    // A dragged member of a selection brings the rest of the selection along.
    if (selectedGroupings.has(g.key)) selectedGroupings.forEach((k) => keys.add(k));

    groupings = await invoke("library_merge_groupings", {
      path: openCollection.path,
      keys: [...keys],
      params: groupingParams,
    });
    selectedGroupings.clear();
    openGrouping = null;
    renderCollection();
  };

  stack.addEventListener("pointerup", finish);
  stack.addEventListener("pointercancel", finish);
}

function beginGroupingRename(g, root) {
  const holder = root.querySelector('[data-act="rename"]');
  const input = document.createElement("input");
  input.className = "grouping-name-input";
  input.value = g.name || "";
  input.placeholder = timeRange(g.start, g.end);
  holder.replaceWith(input);
  input.focus();
  input.select();
  const commit = async (save) => {
    if (save) {
      await invoke("library_name_grouping", { key: g.key, name: input.value });
      g.name = input.value.trim() || null;
    }
    renderCollection();
  };
  input.onkeydown = (e) => {
    if (e.key === "Enter") commit(true);
    if (e.key === "Escape") commit(false);
  };
  input.onblur = () => commit(true);
}

function updateGroupingMergeBar() {
  let bar = $("gmerge-bar");
  if (selectedGroupings.size < 2) {
    if (bar) bar.remove();
    return;
  }
  if (!bar) {
    bar = document.createElement("div");
    bar.id = "gmerge-bar";
    bar.style.cssText =
      "position:fixed;left:50%;transform:translateX(-50%);bottom:22px;background:var(--raised);" +
      "border:1px solid var(--accent);border-radius:8px;padding:10px 14px;display:flex;" +
      "gap:10px;align-items:center;z-index:50";
    document.body.appendChild(bar);
  }
  bar.innerHTML =
    `<span>${selectedGroupings.size} groupings selected</span>` +
    '<button class="btn" id="do-gmerge">Merge</button>' +
    '<button class="link" id="clear-gmerge">Cancel</button>';
  $("do-gmerge").onclick = async () => {
    groupings = await invoke("library_merge_groupings", {
      path: openCollection.path,
      keys: [...selectedGroupings],
      params: groupingParams,
    });
    selectedGroupings.clear();
    renderCollection();
  };
  $("clear-gmerge").onclick = () => {
    selectedGroupings.clear();
    renderCollection();
  };
}


// --- opening an image, with a way back to its grouping -----------------
// Where Develop was opened from, so there is a back-link and prev/next through
// the pile without returning to the grid each time.
let developContext = null;

async function openInDevelop(path, grouping) {
  if (grouping) {
    developContext = {
      collection: openCollection,
      key: grouping.key,
      title: grouping.name || timeRange(grouping.start, grouping.end),
      frames: grouping.frames,
      index: Math.max(0, grouping.frames.findIndex((f) => f.path === path)),
    };
  }
  showView("develop");
  renderDevelopNav();
  if (typeof resetDevelop === "function") resetDevelop();
  statsEl.textContent = "Decoding…";
  try {
    const res = await invoke("open_image", { path });
    $("filename").textContent = path.split(/[\/]/).pop();
    statsEl.textContent =
      `Image: ${res.width}×${res.height} (half-res preview)\nDecode: ${res.decode_ms.toFixed(0)} ms`;
  } catch (e) {
    statsEl.textContent = `Open failed: ${e}`;
  }
}

function renderDevelopNav() {
  const el = $("develop-nav");
  if (!el) return;
  if (!developContext) {
    el.innerHTML = "";
    return;
  }
  const { title, frames, index } = developContext;
  el.innerHTML =
    `<button id="dev-back" title="Back to the grouping (Esc)">&larr; ${esc(title)}</button>` +
    `<button id="dev-prev" title="Previous (Left arrow)" ${index <= 0 ? "disabled" : ""}>&lsaquo;</button>` +
    `<span class="pos">${index + 1} of ${frames.length}</span>` +
    `<button id="dev-next" title="Next (Right arrow)" ${
      index >= frames.length - 1 ? "disabled" : ""
    }>&rsaquo;</button>`;
  $("dev-back").onclick = () => backToGrouping();
  $("dev-prev").onclick = () => stepDevelop(-1);
  $("dev-next").onclick = () => stepDevelop(1);
}

function backToGrouping() {
  if (!developContext) return;
  openCollection = developContext.collection;
  openGrouping = developContext.key;
  showLibrary();
}

async function stepDevelop(delta) {
  if (!developContext) return;
  const next = developContext.index + delta;
  if (next < 0 || next >= developContext.frames.length) return;
  developContext.index = next;
  const frame = developContext.frames[next];
  renderDevelopNav();
  if (typeof resetDevelop === "function") resetDevelop();
  try {
    const res = await invoke("open_image", { path: frame.path });
    $("filename").textContent = frame.filename;
    statsEl.textContent =
      `Image: ${res.width}×${res.height} (half-res preview)\nDecode: ${res.decode_ms.toFixed(0)} ms`;
  } catch (e) {
    statsEl.textContent = `Open failed: ${e}`;
  }
}

// Keyboard: flip through the pile, Esc goes back to it.
window.addEventListener("keydown", (e) => {
  if (!views.develop.classList.contains("active") || !developContext) return;
  if (e.target.matches("input, textarea")) return;
  if (e.key === "ArrowLeft") { e.preventDefault(); stepDevelop(-1); }
  else if (e.key === "ArrowRight") { e.preventDefault(); stepDevelop(1); }
  else if (e.key === "Escape") { e.preventDefault(); backToGrouping(); }
});

tabs.library.onclick = () => showLibrary();
