// Collection statuses (#922). A collection has one status or none: a named, coloured word the user chooses (Unprocessed, To post, Done and posted, to
// start with; Settings > Organize > Collection statuses edits the list). It is a SEPARATE list from the photo colour labels (labels.js) and has no
// hotkey. The collection's page header holds the dropdown (the colour dot, the name and a ▾); the Library's tiles (Covers, Prints, and the Grid's
// headers) show a colour dot with the name on hover; the Library's Filter shows one status or more. The catalog keeps it (`collection.status.set`,
// one undo step, "Set <collection> to <status>"); the list is edited with the `collection.statuses.set` row (read with `collection.statuses.list`). Never in the XMP.

/// The fixed palette's words (the backend's STATUS_COLORS; `colors` of the answer says the same) with the name the picker shows.
const COLL_STATUS_COLOR_NAMES = { orange: "Orange", blue: "Blue", green: "Green", red: "Red", yellow: "Yellow", purple: "Purple", teal: "Teal", grey: "Grey" };

/// What the page knows: `list` (the statuses in order: {id, name, color}), `assigned` (pathKey -> status id), `counts` (status id -> collections having it),
/// `filter` (the Library's Filter: status ids and "none"; empty shows everything).
const collStatus = { list: [], assigned: {}, counts: {}, colors: Object.keys(COLL_STATUS_COLOR_NAMES), filter: collStatusFilterRead(), asking: null };

function collStatusFilterRead() {
  try {
    const v = JSON.parse(localStorage.getItem("sl.collStatusFilter") || "[]");
    return Array.isArray(v) ? v : [];
  } catch (_) {
    return [];
  }
}

function collStatusFilterSave() {
  try {
    localStorage.setItem("sl.collStatusFilter", JSON.stringify(collStatus.filter));
  } catch (_) {}
}

/// Read the list and who has what from the catalog, and paint every place a status shows.
function collStatusLoad() {
  return Bus.request("collection.statuses.list", {})
    .then((s) => {
      collStatus.list = (s && s.statuses) || [];
      collStatus.counts = (s && s.counts) || {};
      if (s && s.colors && s.colors.length) collStatus.colors = s.colors;
      collStatus.assigned = {};
      for (const [p, id] of Object.entries((s && s.assigned) || {})) collStatus.assigned[pathKey(p)] = id;
      collStatusPaintAll();
    })
    .catch(() => {});
}

/// The status a collection has ({id, name, color}), or null.
function collStatusOf(path) {
  const id = collStatus.assigned[pathKey(path)];
  return id == null ? null : collStatus.list.find((s) => s.id === id) || null;
}

/// The colour dot of a tile: always present (so a later change can fill it), empty and hidden when the collection has no status.
function collStatusDotHtml(path) {
  const s = collStatusOf(path);
  return `<span class="coll-status-dot" data-path="${esc(path)}" data-status-color="${s ? esc(s.color) : ""}" title="${s ? esc(s.name) : ""}"></span>`;
}

/// The collection header's dropdown button: the dot, the status's name (or "No status") and a ▾.
function collStatusButtonHtml(path) {
  const s = collStatusOf(path);
  return (
    `<button type="button" class="coll-status-btn" id="coll-status-btn" data-path="${esc(path)}" aria-haspopup="menu" title="This collection's status">` +
    `<span class="coll-status-dot" data-status-color="${s ? esc(s.color) : ""}"></span>` +
    `<span class="coll-status-name">${s ? esc(s.name) : "No status"}</span><span class="coll-status-caret" aria-hidden="true">▾</span></button>`
  );
}

/// Paint the dots on the tiles, the header's button and the Settings rows from what the page knows.
function collStatusPaintAll() {
  collStatus.counts = {};
  for (const id of Object.values(collStatus.assigned)) collStatus.counts[id] = (collStatus.counts[id] || 0) + 1;
  for (const el of document.querySelectorAll(".coll-status-dot[data-path]")) {
    const s = collStatusOf(el.dataset.path);
    el.dataset.statusColor = s ? s.color : "";
    el.title = s ? s.name : "";
  }
  const btn = document.getElementById("coll-status-btn");
  if (btn) btn.outerHTML = collStatusButtonHtml(btn.dataset.path);
  collStatusWireHeader();
  if (document.getElementById("coll-status-list") && !collStatus.asking) collStatusRenderSettings();
}

/// Wire the header's dropdown (after the header is drawn).
function collStatusWireHeader() {
  const btn = document.getElementById("coll-status-btn");
  if (!btn) return;
  btn.onclick = (e) => {
    e.stopPropagation();
    const open = document.getElementById("frame-menu");
    const mine = open && open.dataset.for === "status";
    hideFrameMenu();
    if (!mine) collStatusMenu(btn);
  };
}

/// The dropdown: every status with its colour, then "No status"; the one the collection has is ticked.
function collStatusMenu(btn) {
  const path = btn.dataset.path;
  const now = collStatusOf(path);
  const menu = document.createElement("div");
  menu.id = "frame-menu";
  menu.className = "ctx-menu coll-status-menu";
  menu.dataset.for = "status";
  const item = (id, color, name) =>
    `<button type="button" class="menu-item" data-status-id="${id}" role="menuitemradio" aria-checked="${(now ? now.id : "") === id}">` +
    `<span class="coll-status-dot" data-status-color="${esc(color)}"></span>${esc(name)}</button>`;
  menu.innerHTML = collStatus.list.map((s) => item(s.id, s.color, s.name)).join("") + (collStatus.list.length ? `<div class="ctx-sep"></div>` : "") + item("", "", "No status") +
    `<div class="ctx-sep"></div><button type="button" class="menu-item" data-status-edit role="menuitem">Edit statuses…</button>`;
  document.body.appendChild(menu);
  const b = btn.getBoundingClientRect();
  const r = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(8, Math.min(b.left, window.innerWidth - r.width - 8))}px`;
  menu.style.top = `${Math.min(b.bottom + 4, window.innerHeight - r.height - 8)}px`;
  menu.onclick = (e) => {
    if (e.target.closest("button[data-status-edit]")) {
      hideFrameMenu();
      openSettings("organize");
      document.getElementById("coll-status-heading").scrollIntoView({ block: "start" });
      return;
    }
    const it = e.target.closest("button[data-status-id]");
    if (!it) return;
    hideFrameMenu();
    collStatusSet(path, it.dataset.statusId === "" ? null : Number(it.dataset.statusId));
  };
}

/// Give the collection this status (null: none): shown at once, sent as one request (one undo step), put back if it is refused.
function collStatusSet(path, id) {
  const key = pathKey(path);
  const was = collStatus.assigned[key];
  if ((was == null ? null : was) === id) return Promise.resolve();
  if (id == null) delete collStatus.assigned[key];
  else collStatus.assigned[key] = id;
  collStatusPaintAll();
  return Bus.request("collection.status.set", { path, status: id, actor: "user" }).catch((e) => {
    if (was == null) delete collStatus.assigned[key];
    else collStatus.assigned[key] = was;
    collStatusPaintAll();
    slog(`status change failed, put back: ${e}`, "error");
  });
}

// A change made by anything else (Claude, an undo, a redo) arrives as a fact and shows at once; so does an edit of the list.
if (window.Bus) {
  window.Bus.on("collection.status.changed", (p) => {
    if (!p || !p.path) return;
    if (p.status == null) delete collStatus.assigned[pathKey(p.path)];
    else collStatus.assigned[pathKey(p.path)] = p.status;
    collStatusPaintAll();
  });
  window.Bus.on("collection.statuses.changed", () => {
    collStatusLoad();
  });
}

// ------------------------------------------------------------------ the Library's Filter

/// The ids of the filter that still mean something (a removed status is dropped), with "none" for the collections that have no status.
function collStatusFilterActive() {
  return collStatus.filter.filter((x) => x === "none" || collStatus.list.some((s) => s.id === x));
}

/// The Library's Filter button and its card, or "" when there are no statuses to filter by.
function collStatusFilterMenuHtml() {
  if (!collStatus.list.length) return "";
  const on = collStatusFilterActive();
  const row = (val, color, name, count) =>
    `<label class="hrow"><input type="checkbox" data-status-filter="${val}"${on.includes(val) ? " checked" : ""}> <span class="coll-status-dot" data-status-color="${esc(color)}"></span> ${esc(name)}${count == null ? "" : ` <span class="hcount">${count || ""}</span>`}</label>`;
  const card = collStatus.list.map((s) => row(s.id, s.color, s.name, collStatus.counts[s.id] || 0)).join("") + `<div class="hsep"></div>` + row("none", "", "No status", null);
  return headerMenuHtml("library-status", "Filter", "filter", card);
}

/// `list` (the Library's collections) narrowed to the statuses ticked in the Filter; all of it when none is ticked.
function collStatusFilterApply(list) {
  const on = collStatusFilterActive();
  if (!on.length) return list;
  return list.filter((c) => {
    const s = collStatusOf(c.path);
    return s ? on.includes(s.id) : on.includes("none");
  });
}

/// Wire the Filter card of the Library's header: a ticked box narrows the list and the card stays open for the next one.
function collStatusWireFilter(root) {
  for (const cb of root.querySelectorAll("[data-status-filter]")) {
    cb.onchange = () => {
      const boxes = [...root.querySelectorAll("[data-status-filter]")].filter((b) => b.checked);
      collStatus.filter = boxes.map((b) => (b.dataset.statusFilter === "none" ? "none" : Number(b.dataset.statusFilter)));
      collStatusFilterSave();
      renderLibraryRoot().then(() => {
        const card = document.getElementById("card-library-status");
        if (!card) return;
        card.hidden = false;
        document.getElementById("menu-library-status").setAttribute("aria-expanded", "true");
      });
    };
  }
}

// ------------------------------------------------------------------ Settings > Organize > Collection statuses

function collStatusSettingsError(text) {
  const el = document.getElementById("coll-status-error");
  if (!el) return;
  el.textContent = text || "";
  el.hidden = !text;
}

/// The list as it stands, as the edit the backend takes.
function collStatusEdits() {
  return collStatus.list.map((s) => ({ id: s.id, name: s.name, color: s.color }));
}

/// Send the whole list (and where the collections of a removed status go). The backend answers with the list fact, which draws everything again; a
/// refusal is shown in words and the rows go back to what the catalog has.
function collStatusSave(edits, onRemoved = null) {
  collStatusSettingsError("");
  return Bus.request("collection.statuses.set", { edits, on_removed: onRemoved })
    .then(() => collStatusLoad())
    .catch((e) => {
      collStatusSettingsError(String((e && e.message) || e).replace(/^Error:\s*/, ""));
      return collStatusLoad();
    });
}

function collStatusColorSelectHtml(color) {
  return collStatus.colors.map((c) => `<option value="${esc(c)}"${c === color ? " selected" : ""}>${esc(COLL_STATUS_COLOR_NAMES[c] || c)}</option>`).join("");
}

/// Draw the rows: a drag handle (reorder-list.js), a colour (a dot and a picker), the name, remove; and under them Add.
function collStatusRenderSettings() {
  const host = document.getElementById("coll-status-list");
  if (!host) return;
  host.textContent = "";
  collStatus.list.forEach((s, i) => {
    const row = document.createElement("div");
    row.className = "coll-status-row";
    row.dataset.id = String(s.id);
    row.innerHTML =
      reorderHandleHtml(s.name, i, collStatus.list.length) +
      `<span class="coll-status-dot" data-status-color="${esc(s.color)}"></span>` +
      `<select class="coll-status-color" aria-label="Colour of ${esc(s.name)}">${collStatusColorSelectHtml(s.color)}</select>` +
      `<input type="text" class="coll-status-input" maxlength="40" value="${esc(s.name)}" aria-label="Name of the status ${esc(s.name)}">` +
      `<button type="button" class="btn coll-status-remove" aria-label="Remove ${esc(s.name)}">Remove</button>` +
      `<span class="coll-status-count">${collStatus.counts[s.id] ? plural(collStatus.counts[s.id], "collection") : ""}</span>`;
    const input = row.querySelector("input");
    input.onkeydown = (e) => {
      if (e.key === "Enter") input.blur();
      e.stopPropagation(); // typing a name is not a key of the app
    };
    input.onchange = () => {
      const edits = collStatusEdits();
      edits[i].name = input.value.trim();
      collStatusSave(edits);
    };
    row.querySelector("select").onchange = (e) => {
      const edits = collStatusEdits();
      edits[i].color = e.target.value;
      collStatusSave(edits);
    };
    row.querySelector(".coll-status-remove").onclick = () => collStatusRemove(i);
    host.append(row);
  });
  if (!collStatus.list.length) host.innerHTML = `<div class="dest">No statuses. A collection can have none; Add makes one.</div>`;
  else wireReorder(host, { onMove: (from, to) => collStatusMove(from, to - from) });
}

function collStatusMove(i, by) {
  const edits = collStatusEdits();
  const [it] = edits.splice(i, 1);
  edits.splice(i + by, 0, it);
  return collStatusSave(edits);
}

/// Add a status: a new one at the end, with the first colour no status has yet and a name that is free.
function collStatusAdd() {
  const taken = new Set(collStatus.list.map((s) => s.name.toLowerCase()));
  let n = collStatus.list.length + 1;
  while (taken.has(`status ${n}`)) n++;
  const color = collStatus.colors.find((c) => !collStatus.list.some((s) => s.color === c)) || collStatus.colors[0];
  return collStatusSave([...collStatusEdits(), { id: null, name: `Status ${n}`, color }]);
}

/// Remove a status. When collections have it, ask what they become (none, or another status) before anything is removed.
function collStatusRemove(i) {
  const gone = collStatus.list[i];
  const n = collStatus.counts[gone.id] || 0;
  const rest = collStatusEdits().filter((_, k) => k !== i);
  if (!n) return collStatusSave(rest);
  const row = document.querySelector(`#coll-status-list .coll-status-row[data-id="${gone.id}"]`);
  if (!row) return Promise.resolve();
  collStatus.asking = gone.id;
  const options = [`<option value="">No status</option>`, ...collStatus.list.filter((s) => s.id !== gone.id).map((s) => `<option value="${s.id}">${esc(s.name)}</option>`)].join("");
  row.innerHTML =
    `<span class="coll-status-ask">${esc(plural(n, "collection"))} ${n === 1 ? "has" : "have"} “${esc(gone.name)}”. What ${n === 1 ? "does it" : "do they"} become?</span>` +
    `<select class="coll-status-becomes" aria-label="What the collections become">${options}</select>` +
    `<button type="button" class="btn coll-status-confirm">Remove ${esc(gone.name)}</button>` +
    `<button type="button" class="btn coll-status-keep">Keep it</button>`;
  row.querySelector(".coll-status-keep").onclick = () => {
    collStatus.asking = null;
    collStatusRenderSettings();
  };
  row.querySelector(".coll-status-confirm").onclick = () => {
    const v = row.querySelector(".coll-status-becomes").value;
    collStatus.asking = null;
    collStatusSave(rest, v === "" ? null : Number(v));
  };
  return Promise.resolve();
}

/// Draw the Settings section (Settings opens it with the others).
function renderCollectionStatusSettings() {
  const add = document.getElementById("coll-status-add");
  if (add && !add.onclick) add.onclick = () => collStatusAdd();
  collStatus.asking = null;
  return collStatusLoad().then(() => collStatusRenderSettings());
}

collStatusLoad();
