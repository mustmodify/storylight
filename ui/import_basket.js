// The import-action-view (#794): "Add to Import" on an event puts it in a basket shown in a panel on the right of the Import screen.
// Everything in the basket is imported as ONE collection, named after the first event added (the name is editable here and on the
// event's own title, one name through the same rename request). The panel is an accordion of steps; a step that is done stays one
// click from reopening, and more than one may be open. The basket lives in the view-state store (view.import.basket), so it survives
// leaving the Import screen and coming back (docs/design/view-state.md).
//
// S1: what is in the import, and the confirm. The options (delete after confirming, rename, Auto WB and colour, the target folder)
// and the go/stay choice come in later slices.

/// The steps of the panel, in order: [id, title].
const BASKET_STEPS = [
  ["contents", "What's in the import"],
  ["confirm", "Confirm"],
];

function basketState() {
  return SL.getState().view.import.basket;
}

/// The events in the basket that are on the card now, in the order they were added.
function basketGroups() {
  return basketState()
    .keys.map((k) => groups.find((g) => g.key === k))
    .filter(Boolean);
}

/// The import's name as the panel shows it: what the user typed here, else the first event's own name, else its date.
function basketTitle(gs) {
  const b = basketState();
  if (b.edited && b.name) return b.name;
  const first = gs[0];
  return first ? first.name || prettyDate(first.start) : "";
}

/// Whether the import has a real name (one that becomes its folder): the user's own, or the first event's.
function basketNamed(gs) {
  const b = basketState();
  return !!((b.edited && b.name) || (gs[0] && gs[0].name));
}

function basketAdd(key) {
  SL.dispatch({ type: "import.basket.add", key });
  render();
}

function basketRemove(key) {
  SL.dispatch({ type: "import.basket.remove", key });
  render();
}

function basketClear() {
  SL.dispatch({ type: "import.basket.clear" });
  render();
}

/// The first event was renamed on the left (beginRename): the import's name follows when the user had set one here.
function basketNameFromEvent(key, name) {
  const b = basketState();
  if (b.keys[0] === key && b.edited) SL.dispatch({ type: "import.basket.name.set", name: (name || "").trim() });
}

function basketThumbsHtml(gs) {
  const shots = gs.flatMap((g) => g.shots || []);
  return sampleAcross(shots, 12)
    .map(
      (s) => `<img class="thumb ph" loading="lazy" decoding="async" src="${esc(thumbSrc(s.path))}" data-path="${esc(s.path)}" title="${esc(s.filename)}" alt="">`
    )
    .join("");
}

function basketStatsHtml(gs) {
  const count = gs.reduce((n, g) => n + g.count, 0);
  const bytes = gs.reduce((n, g) => n + g.total_bytes, 0);
  const shots = gs.flatMap((g) => g.shots || []);
  const raws = shots.filter((s) => s.is_raw).length;
  const others = shots.filter((s) => !PHOTO_EXT.test(s.filename || "")).length;
  const start = gs.map((g) => g.start).sort()[0];
  const end = gs.map((g) => g.end).sort().slice(-1)[0];
  return `<span>${esc(dateAndRange(start, end))}</span>
    <span>${count} ${others ? (count === 1 ? "file" : "files") : count === 1 ? "photo" : "photos"}${raws && raws !== count - others ? ` (${raws} raw)` : ""}${
    others ? `, ${others} other file${others === 1 ? "" : "s"}` : ""
  }</span>
    <span>${fmtBytes(bytes)}</span>`;
}

function basketStepBodyHtml(id, gs, title) {
  if (id === "contents") {
    return `<ul class="basket-sets">${gs
      .map(
        (g) => `<li data-key="${esc(g.key)}"><span class="basket-set-name">${esc(g.name || prettyDate(g.start))}</span>
          <span class="basket-set-count">${g.count}</span>
          <button class="link" data-basket-remove="${esc(g.key)}" title="Take this event out of the import">remove</button></li>`
      )
      .join("")}</ul>`;
  }
  const count = gs.reduce((n, g) => n + g.count, 0);
  const into = `${settings.library_root ? settings.library_root.replace(/[\\/]+$/, "") : "your library folder"}`;
  return `<div class="basket-summary">${count} ${count === 1 ? "photo" : "photos"} from ${gs.length} ${gs.length === 1 ? "event" : "events"}
      into one collection, <strong>${esc(title)}</strong>, in ${esc(into)}.</div>
    <button class="btn primary" data-basket-import ${basketNamed(gs) ? "" : 'title="Name the import first: its name is its folder"'}>Import</button>`;
}

/// Draw the panel (and make room for it): called whenever the screen is drawn.
function renderBasket() {
  const view = $("view-import");
  const aside = $("import-basket");
  if (!view || !aside) return;
  const gs = basketGroups();
  view.classList.toggle("has-basket", gs.length > 0);
  aside.hidden = gs.length === 0;
  if (!gs.length) {
    aside.innerHTML = "";
    return;
  }
  const b = basketState();
  const title = basketTitle(gs);
  // A title being typed must not be redrawn from under the caret.
  const typing = document.activeElement && document.activeElement.id === "basket-title";
  const typed = typing ? document.activeElement.value : null;
  aside.innerHTML = `
    <div class="basket-head">
      <input id="basket-title" class="event-title-input" value="${esc(title)}" placeholder="Name this import" aria-label="The import's name">
      <button class="link" id="basket-clear">Clear import</button>
    </div>
    <div class="event-meta basket-stats">${basketStatsHtml(gs)}</div>
    <div class="thumbs basket-thumbs">${basketThumbsHtml(gs)}</div>
    ${BASKET_STEPS.map(
      ([id, label], i) => `<section class="basket-step${b.open.includes(id) ? " open" : ""}" data-step="${id}">
        <div class="basket-step-head" data-basket-step="${id}" role="button" tabindex="0" aria-expanded="${b.open.includes(id)}"><span>${i + 1}. ${esc(label)}</span><span class="chev">▾</span></div>
        <div class="basket-step-body">${b.open.includes(id) ? basketStepBodyHtml(id, gs, title) : ""}</div>
      </section>`
    ).join("")}`;
  const input = $("basket-title");
  if (typed !== null) {
    input.value = typed;
    input.focus();
  }
  input.onkeydown = (e) => {
    if (e.key === "Enter") input.blur();
    if (e.key === "Escape") {
      input.value = basketTitle(basketGroups());
      input.blur();
    }
  };
  input.onchange = () => basketRename(input.value);
  $("basket-clear").onclick = basketClear;
  aside.querySelectorAll("[data-basket-step]").forEach((h) => {
    const toggle = () => {
      SL.dispatch({ type: "import.basket.step.toggle", id: h.dataset.basketStep });
      renderBasket();
    };
    h.onclick = toggle;
    h.onkeydown = (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        toggle();
      }
    };
  });
  aside.querySelectorAll("[data-basket-remove]").forEach((x) => (x.onclick = () => basketRemove(x.dataset.basketRemove)));
  const go = aside.querySelector("[data-basket-import]");
  if (go) go.onclick = importBasket;
}

/// The name was edited in the panel: it is the import's name from now on (it stays when the first event is taken out), and it is
/// the first event's name too, through the same request as a rename on the left, so the left shows it.
async function basketRename(value) {
  const name = value.trim();
  const gs = basketGroups();
  if (!gs.length) return;
  SL.dispatch({ type: "import.basket.name.set", name });
  try {
    await Bus.request("ingest.name.set", { key: gs[0].key, name });
    gs[0].name = name || null;
  } catch (e) {
    alert(`Could not rename this import: ${e}`);
  }
  render();
}

/// Import everything in the basket as one collection: several events are merged into one (the merge the old per-row checkbox
/// made), the merged event gets the import's name, and it is imported as one event, one folder, one collection.
async function importBasket() {
  const gs = basketGroups();
  if (!gs.length) return;
  if (!settings.library_root.trim()) {
    alert("Choose a library folder first (Settings, Import).");
    return openSettings("import");
  }
  if (!basketNamed(gs)) {
    alert("Name this import first — type its name at the top of the panel. The name becomes its folder.");
    const t = $("basket-title");
    if (t) t.focus();
    return;
  }
  const name = basketTitle(gs).trim();
  const keys = gs.map((g) => g.key);
  let target = gs[0];
  if (gs.length > 1) {
    try {
      groups = await invoke("ingest_merge", { root: device.root, volumeId: device.volume_id, keys });
    } catch (e) {
      alert(`Could not merge these events: ${e}`);
      return;
    }
    // The merged event keeps the earliest member's key.
    target = groups.find((g) => keys.includes(g.key));
    if (!target) {
      alert("Could not find the merged event on the card.");
      return;
    }
  }
  try {
    await Bus.request("ingest.name.set", { key: target.key, name });
    target.name = name;
  } catch (e) {
    alert(`Could not name this import: ${e}`);
    return;
  }
  SL.dispatch({ type: "import.basket.clear" });
  render();
  const root = document.querySelector(`.event[data-key="${CSS.escape(target.key)}"]`);
  if (root) await runImport(target, root, false);
}
