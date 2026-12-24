// The import-action-view (#794): "Add to Import" on an event puts it in a basket shown in a panel on the right of the Import screen.
// Everything in the basket is imported as ONE collection, named after the first event added (the name is editable here and on the
// event's own title, one name through the same rename request). The panel shows one step at a time (Images, Options, Confirm; the
// Develop card's icon-and-button mechanism), any step one click away, with Previous / Next / Start Import at the bottom
// (docs/design/import-flow.md section 8). The basket lives in the view-state store (view.import.basket), so it survives
// leaving the Import screen and coming back (docs/design/view-state.md).
//
// Steps so far: what is in the import, the options (delete from the card once the import is confirmed, the target folder, and Rename
// images, Auto WB and Auto color) and the confirm, which ends with "Import and: go to the new collection / stay on the import screen"
// (the default is to go; the choice is not remembered, the next import starts at the default again).

/// The steps of the panel, in order: [id, title].
const BASKET_STEPS = [
  ["images", "Images", "stepPhoto"],
  ["options", "Options", "stepOptions"],
  ["confirm", "Confirm", "stepCheck"],
];

/// The step the card shows. A basket stored before the steps were buttons has no `step`: it starts on Images.
function basketStep() {
  const s = basketState().step;
  return BASKET_STEPS.some(([id]) => id === s) ? s : "images";
}

function basketSetStep(id) {
  SL.dispatch({ type: "import.basket.step.set", id });
  renderBasket();
}

/// Imports that are to delete the card's originals once they are verified (#794 S2), by import key: the shots to delete. An
/// import in here is verified whatever the setting says, and the originals go only when every copy has been read back and
/// matches (`ingest://verified`, below), through the same delete-from-card path as the Delete from card button.
// loose: work waiting on a backend event: bookkeeping, not view state
const deleteAfter = new Map();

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
  // its excluded photos go with it (they are no longer in the import to be left out of)
  const g = groups.find((x) => x.key === key);
  if (g) SL.dispatch({ type: "import.basket.exclude.drop", paths: (g.shots || []).map((s) => s.path) });
  SL.dispatch({ type: "import.basket.remove", key });
  render();
}

function basketClear() {
  SL.dispatch({ type: "import.basket.clear" });
  render();
}

/// Put a basket back as it was (`snap` is a copy of `basketState()`): after an import that could not start.
function basketRestore(snap) {
  SL.dispatch({ type: "import.basket.clear" });
  snap.keys.forEach((key) => SL.dispatch({ type: "import.basket.add", key }));
  if (snap.edited) SL.dispatch({ type: "import.basket.name.set", name: snap.name });
  SL.dispatch({ type: "import.basket.deleteAfter.set", on: snap.deleteAfter });
  SL.dispatch({ type: "import.basket.place.set", root: snap.root || "", sub: snap.sub || "", on: snap.subOn !== false });
  SL.dispatch({ type: "import.basket.target.set", target: snap.target });
  SL.dispatch({ type: "import.basket.renameOn.set", on: snap.renameOn });
  SL.dispatch({ type: "import.basket.renameText.set", text: snap.renameText });
  SL.dispatch({ type: "import.basket.autoWb.set", on: snap.autoWb });
  SL.dispatch({ type: "import.basket.autoColor.set", on: snap.autoColor });
  SL.dispatch({ type: "import.basket.stay.set", on: snap.stay });
  for (const path of snap.excluded || []) SL.dispatch({ type: "import.basket.exclude.set", path, on: true });
}

/// An import that the panel stayed to show has ended: the panel closes (the basket is emptied, so the next import starts at the
/// defaults). An import that failed leaves it open, with the failure on the event's row.
function basketImportEnded(key, failed) {
  const b = basketState();
  if (failed || !b.stay || !b.keys.includes(key)) return;
  SL.dispatch({ type: "import.basket.clear" });
  render();
}

/// The first event was renamed on the left (beginRename): the import's name follows when the user had set one here.
function basketNameFromEvent(key, name) {
  const b = basketState();
  if (b.keys[0] === key && b.edited) SL.dispatch({ type: "import.basket.name.set", name: (name || "").trim() });
}

/// What an event of the import imports: the files `importShots` says, less the photos taken out of this import (R15). Only the card
/// does this; the event's own row on the Import screen keeps showing every photo it has.
function basketShots(g) {
  const out = new Set(basketState().excluded || []);
  return importShots(g).filter((s) => !out.has(s.path));
}

/// Every photo of the import, one tile each (R14: the whole import, not a sample; the pictures load lazily). A tile shows an X on hover
/// that takes the photo out; a photo taken out stays here, greyed, with a + on hover that puts it back.
function basketGridHtml(gs) {
  const out = new Set(basketState().excluded || []);
  return gs
    .flatMap((g) => importShots(g))
    .map((s) => {
      const off = out.has(s.path);
      return `<div class="basket-tile${off ? " excluded" : ""}" data-path="${esc(s.path)}"><img class="thumb ph" loading="lazy" decoding="async" src="${esc(thumbSrc(s.path))}" data-path="${esc(s.path)}" title="${esc(s.filename)}" alt="">
        <button type="button" class="icon-btn tile-btn" data-basket-exclude="${esc(s.path)}" data-on="${off ? "0" : "1"}" title="${off ? "Put this photo back in the import" : "Leave this photo out of the import"}" aria-label="${off ? "Put back" : "Leave out"}">${off ? "+" : "×"}</button></div>`;
    })
    .join("");
}

function basketStatsHtml(gs) {
  const shots = gs.flatMap((g) => basketShots(g)); // without the duplicates the import leaves out (#795) and the photos taken out here
  const count = shots.length;
  const bytes = shots.reduce((n, s) => n + (s.size || 0), 0);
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
  const b = basketState();
  if (id === "images") {
    return `<h3 class="basket-sub">What's in this import</h3>
      <ul class="basket-sets">${gs
      .map(
        (g) => `<li data-key="${esc(g.key)}"><span class="basket-set-name">${esc(g.name || prettyDate(g.start))}</span>
          <span class="basket-set-count">${basketShots(g).length}</span>
          <button class="link" data-basket-remove="${esc(g.key)}" title="Take this event out of the import">remove</button></li>`
      )
      .join("")}</ul>
      <div class="event-meta basket-stats">${basketStatsHtml(gs)}</div>
      <div class="basket-thumbs">${basketGridHtml(gs)}</div>`;
  }
  if (id === "options") {
    // R16: the folder question first (slice 6 replaces the Folder row under it), then today's choices
    return `<h3 class="basket-sub" id="basket-where">Where do you want to store these images?</h3>
      ${basketWhereHtml()}
      <h3 class="basket-sub">Options</h3>
      <label class="basket-opt"><input type="checkbox" data-basket-delete ${b.deleteAfter ? "checked" : ""}> Delete from card after the import is confirmed</label>
      <div class="basket-note">The originals go only once every copy has been read back and matches. Cards have no Recycle Bin.</div>
      <label class="basket-opt"><input type="checkbox" data-basket-rename ${b.renameOn ? "checked" : ""}> Rename images</label>
      ${
        b.renameOn
          ? `<div class="sub-setting"><input id="basket-rename-text" class="event-title-input basket-rename-text" value="${esc(b.renameText)}" placeholder="a name, for colors-1.cr3, colors-2.cr3 …" aria-label="The name for the images" spellcheck="false">
             <div id="basket-rename-preview" class="basket-note" role="status"></div></div>`
          : ""
      }
      <label class="basket-opt"><input type="checkbox" data-basket-auto-color ${b.autoColor ? "checked" : ""}> Auto color correction</label>
      <div class="basket-note">Lightroom-like Light and Colour sliders on the photos, after the copy, as one undoable step for the import; a photo you have already edited keeps its edit. The files are never changed.</div>
      <label class="basket-opt"><input type="checkbox" data-basket-auto-wb ${b.autoWb ? "checked" : ""}> Auto white balance</label>
      <div class="basket-note">On dark, high-ISO photos (the stage, indoors) the light is pulled a quarter of the way toward 3200 K; every other photo keeps its white balance. The same undoable step.</div>
      `;
  }
  const busy = gs.some((g) => importing.has(g.key));
  // R20: the same photo grid as Images (its X and + still work); a click on a photo opens it large beside the card (R21)
  return `<h3 class="basket-sub">Confirm</h3>
    <div class="basket-thumbs basket-confirm-thumbs">${basketGridHtml(gs)}</div>
    ${
      busy
        ? `<div class="basket-note" role="status">Importing… its progress is on the left. This panel closes when it is done.</div>`
        : `<h3 class="basket-sub">Import and:</h3>
           <div class="basket-after">
             <button type="button" class="btn choice basket-after-btn${b.stay ? "" : " on"}" data-basket-after="go">Go to the new collection</button>
             <button type="button" class="btn choice basket-after-btn${b.stay ? " on" : ""}" data-basket-after="stay">Stay on the import screen</button>
           </div>
           <h3 class="basket-sub">What will happen</h3>
           <ul class="basket-summary basket-todo">${basketTodoHtml(gs, title)}</ul>
           <p class="basket-closing">Click 'Start Import' below to start.</p>`
    }`;
}

/// R23: what the import will do, in order, from the options and with the real paths; a step that will not happen is not listed.
function basketTodoHtml(gs, title) {
  const b = basketState();
  const count = gs.reduce((n, g) => n + basketShots(g).length, 0); // (#795: the duplicates are not in it; nor the photos taken out here)
  const res = basketResolvedNow(gs);
  const into = (res && res.ok && res.ok.dest) || b.target.trim() || basketDefaultDest.value || (importBase() ? importBase() : "your import folder");
  const there = !!(res && res.ok && res.ok.dest_exists); // R23: the folder is made only when it is not there yet
  const from = (typeof device !== "undefined" && device && device.root) || "the card";
  const dest = `<code class="basket-dest-text">${esc(into)}</code>`;
  const text = b.renameOn ? b.renameText.trim() : "";
  const auto = [b.autoColor && "Auto color correction", b.autoWb && "Auto white balance"].filter(Boolean);
  const lines = [
    there ? "" : `Create the folder ${dest}`,
    `Copy ${count} ${count === 1 ? "file" : "files"} from <code>${esc(from)}</code> to ${dest}${text ? ` (renamed ${esc(text)}-1, ${esc(text)}-2 …, in the order they were shot)` : ""}`,
    "Check that every copy matches its original",
    `Add them to the library as the collection “${esc(title)}”`,
    auto.length ? `Put ${auto.join(" and ")} on the photos, as one undoable step` : "",
    b.deleteAfter ? `Delete the originals from <code>${esc(from)}</code> once every copy is checked` : "",
  ].filter(Boolean);
  return lines.map((l) => `<li>${l}</li>`).join("");
}

/// R21: a photo of the import shown large in a light box over the events (left of the card). The camera's own preview, from the same
/// address the tiles use at a larger size; Esc, a click outside the picture, or the X closes it.
function basketPreviewOpen(path) {
  const el = $("import-preview");
  if (!el) return;
  el.dataset.path = path;
  el.innerHTML = `<div class="import-preview-box">
      <img src="${esc(thumbSrc(path, 1600))}" alt="">
      <span class="import-preview-chit">Camera Preview</span>
      <button type="button" class="icon-btn import-preview-x" aria-label="Close the preview" title="Close">${HEADER_ICONS.closeX}</button>
    </div>`;
  el.hidden = false;
  el.onclick = (e) => {
    if (e.target === el || e.target.closest(".import-preview-x")) basketPreviewClose();
  };
}

function basketPreviewClose() {
  const el = $("import-preview");
  if (!el) return false;
  const was = !el.hidden;
  el.hidden = true;
  el.innerHTML = "";
  delete el.dataset.path;
  return was;
}

// loose: what the backend said about where an import may go (the places, the folders in each, the full path of the choice made): answers of async asks, not view state
const basketPlaces = { places: null, last: "", asking: false, subs: {}, key: null, resolved: null, pending: null };

/// The year of the first event's start: the subfolder a collection starts with when no import has used one there.
function basketYear() {
  const start = basketGroups().map((g) => g.start).sort()[0] || "";
  return start.slice(0, 4);
}

/// Ask once for the places an import may land (R17). When they arrive the card redraws, on the tile of the last import.
function basketPlacesEnsure() {
  if (basketPlaces.places || basketPlaces.asking) return;
  basketPlaces.asking = true;
  invoke("import_places")
    .then((r) => {
      basketPlaces.places = (r && r.places) || [];
      basketPlaces.last = (r && r.last_root) || "";
    })
    .catch(() => (basketPlaces.places = []))
    .finally(() => {
      basketPlaces.asking = false;
      renderBasket();
    });
}

/// Ask where photos are kept (#1123), then ask for the places again, so the card shows the new one.
async function basketChooseFolder() {
  if (!(await chooseLibraryFolder())) return;
  basketPlaces.places = null;
  renderBasket();
}

/// A collection chosen (or the first one the card opens on): its subfolder and box are what the last import into it used (R18).
function basketPlaceDefaults(p) {
  return { type: "import.basket.place.set", root: p.path, sub: p.subfolder || basketYear(), on: p.on !== false };
}

/// The card has no collection yet: start on the one the last import used, else the first.
function basketPlacesPick() {
  const b = basketState();
  const ps = basketPlaces.places;
  if (b.root || !ps || !ps.length) return;
  const same = (a, c) => a.toLowerCase() === c.toLowerCase(); // both are the backend's stored text, which has no trailing separator
  SL.dispatch(basketPlaceDefaults(ps.find((p) => same(p.path, basketPlaces.last)) || ps[0]));
}

/// The folders already in a collection, for the box's suggestions: asked once per collection, bounded in the backend.
function basketSubsEnsure(root) {
  if (!root || basketPlaces.subs[root] !== undefined) return;
  basketPlaces.subs[root] = [];
  invoke("import_subfolders", { root })
    .then((l) => {
      basketPlaces.subs[root] = l || [];
      const dl = $("basket-sub-list");
      if (dl && basketState().root === root) dl.innerHTML = basketPlaces.subs[root].map((x) => `<option value="${esc(x)}"></option>`).join("");
    })
    .catch(() => {});
}

/// The Options step's destination controls (R17 to R19): a tile per collection (only when there is more than one), "Into subfolder" with
/// its one box, and the full path the import will go to.
function basketWhereHtml() {
  const b = basketState();
  const ps = basketPlaces.places;
  if (!ps) return `<div class="basket-note" role="status">Looking for your folders…</div>`;
  if (!ps.length) return `<div class="basket-note">No folder for your photos yet. <button type="button" class="btn" data-basket-folder>Choose a folder</button></div>`;
  const tiles =
    ps.length > 1
      ? `<div class="mask-tiles basket-places" role="radiogroup" aria-label="Which folder">${ps
          .map(
            (p) =>
              `<button type="button" class="mask-tile choice${p.path === b.root ? " on" : ""}" data-basket-place="${esc(p.path)}" role="radio" aria-checked="${p.path === b.root}" title="${esc(p.path)}">${HEADER_ICONS.folder}<span class="mask-tile-word">${esc(p.name)}</span><span class="mask-tile-note">${esc(p.path)}</span></button>`
          )
          .join("")}</div>`
      : "";
  return `${tiles}
    <div class="basket-sub-row">
      <label class="basket-opt"><input type="checkbox" data-basket-sub-on ${b.subOn ? "checked" : ""}> Into subfolder</label>
      <input id="basket-sub" class="event-title-input basket-sub-input" list="basket-sub-list" value="${esc(b.sub)}" ${b.subOn ? "" : "disabled"} placeholder="2026 or 2025/Africa" aria-label="The subfolder, levels split with /" spellcheck="false" autocomplete="off">
      <span id="basket-sub-note" class="basket-sub-note" role="status"></span>
      <datalist id="basket-sub-list">${(basketPlaces.subs[b.root] || []).map((x) => `<option value="${esc(x)}"></option>`).join("")}</datalist>
    </div>
    <div class="basket-fullpath" id="basket-fullpath" title="The folder the import is copied into">${esc(b.target)}</div>`;
}

/// Where the import goes, asked of the backend (which checks the subfolder and says what exists): asked again only when the collection,
/// the subfolder, the box or the import's name change. The answer is kept in the view (`target`) and shown wherever the path is.
function basketResolve(gs, quiet) {
  const b = basketState();
  if (!b.root) return Promise.resolve(null);
  const name = basketTitle(gs).trim();
  const key = JSON.stringify([b.root, b.subOn, b.sub, name]);
  if (basketPlaces.key === key) return basketPlaces.pending || Promise.resolve(basketPlaces.resolved);
  basketPlaces.key = key;
  basketPlaces.resolved = null;
  const p = invoke("import_dest_resolve", { root: b.root, subOn: b.subOn, sub: b.sub, name })
    .then(
      (ok) => ({ ok }),
      (e) => ({ error: String(e) })
    )
    .then((res) => {
      if (basketPlaces.key !== key) return res; // a newer question has been asked since
      basketPlaces.resolved = res;
      basketPlaces.pending = null;
      const dest = res.ok ? res.ok.dest : "";
      const changed = basketState().target !== dest;
      if (changed) SL.dispatch({ type: "import.basket.target.set", target: dest });
      if (dest) document.querySelectorAll("#import-basket .basket-dest-text").forEach((x) => (x.textContent = dest));
      const wrap = $("basket-dest-wrap");
      if (wrap && dest) wrap.hidden = false;
      const fp = $("basket-fullpath");
      if (fp) {
        fp.textContent = dest;
        fp.classList.toggle("bad", !!res.error);
      }
      const note = $("basket-sub-note");
      if (note) {
        const fresh = res.ok && basketState().subOn && basketState().sub.trim() && !res.ok.sub_exists;
        note.textContent = res.error ? res.error : fresh ? "new folder" : "";
        note.classList.toggle("bad", !!res.error);
      }
      if (!quiet && basketState().step === "confirm") renderBasket(); // the list says whether the folder is made
      return res;
    });
  basketPlaces.pending = p;
  return p;
}

/// The import is starting: what it used becomes its collection's default (R18), stored with the settings through the one settings write (a merge: only these
/// two fields change). The other collections keep the defaults the places answer gave. The next card asks for the places again.
function basketRemember(snap) {
  if (!snap.root) return;
  const same = (a, c) => a.toLowerCase() === c.toLowerCase(); // both are the backend's stored text, which has no trailing separator
  const sub = snap.sub.split(/[\\/]/).map((x) => x.trim()).filter(Boolean).join("/");
  const others = (basketPlaces.places || []).filter((p) => !same(p.path, snap.root) && (p.subfolder || !p.on)).map((p) => ({ root: p.path, subfolder: p.subfolder, on: p.on }));
  Bus.request("ingest.settings.set", { settings: { import_last: [{ root: snap.root, subfolder: sub, on: snap.subOn }, ...others], import_last_root: snap.root } }).catch((e) => slog(`could not keep the import's subfolder for next time: ${e}`, "error"));
  basketPlaces.places = null;
}

/// The answer to `basketResolve` for what the card says now, or null while it is not in (or the choice changed since).
function basketResolvedNow(gs) {
  const b = basketState();
  const key = JSON.stringify([b.root, b.subOn, b.sub, basketTitle(gs).trim()]);
  return basketPlaces.key === key ? basketPlaces.resolved : null;
}

// loose: a cache of the last answer of ingest_destination (name and start asked, and what came back): bookkeeping, not view state
const basketDefaultDest = { asked: null, value: null };

/// The folder the import would go to if the user does not choose one, shown in the folder field as its placeholder.
function basketFillDefaultFolder(gs, title) {
  const el = $("basket-target");
  const named = basketNamed(gs);
  if (el && !named) el.placeholder = "Name this import to choose its folder";
  if (!named) return;
  const start = gs.map((g) => g.start).sort()[0];
  const show = (d) => {
    const now = $("basket-target");
    if (now) now.placeholder = d;
    if (!basketState().target.trim()) {
      document.querySelectorAll("#import-basket .basket-dest-text").forEach((x) => (x.textContent = d));
      const wrap = $("basket-dest-wrap");
      if (wrap) wrap.hidden = !d;
    }
  };
  // Asked of the backend only when the name or the start changes; every other redraw reuses the answer.
  const asked = JSON.stringify([title, start]);
  if (basketDefaultDest.asked === asked) return basketDefaultDest.value == null ? undefined : show(basketDefaultDest.value);
  basketDefaultDest.asked = asked;
  basketDefaultDest.value = null;
  invoke("ingest_destination", { name: title, start })
    .then((d) => {
      if (basketDefaultDest.asked !== asked) return; // a newer name has been asked since
      basketDefaultDest.value = d;
      show(d);
    })
    .catch(() => {
      if (basketDefaultDest.asked === asked) basketDefaultDest.asked = null;
    });
}

/// Under the Rename images field: the first and last names the files would get, or why the text is refused (the same check the
/// import makes). Asked of the backend, which orders the files by capture time and keeps a RAW+JPEG pair on one number.
function basketRenamePreview(gs, text) {
  const el = $("basket-rename-preview");
  if (!el) return;
  if (!text.trim()) {
    el.textContent = "";
    el.classList.remove("bad");
    return;
  }
  // The latest question wins: a slow answer to an earlier text is dropped (the token rides on the element).
  const ask = String((Number(el.dataset.ask) || 0) + 1);
  el.dataset.ask = ask;
  invoke("ingest_rename_preview", { base: text, shots: gs.flatMap((g) => basketShots(g)) })
    .then((p) => {
      const now = $("basket-rename-preview");
      if (!now || now.dataset.ask !== ask) return;
      now.classList.toggle("bad", !!p.error);
      now.textContent = p.error ? p.error : `${p.first} … ${p.last} (${p.count} ${p.count === 1 ? "file" : "files"})`;
    })
    .catch(() => {});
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
    basketPreviewClose();
    return;
  }
  basketPlacesEnsure();
  basketPlacesPick(); // before the card is drawn from the state
  const b = basketState();
  const title = basketTitle(gs);
  // A field being typed in must not be redrawn from under the caret.
  const active = document.activeElement && aside.contains(document.activeElement) ? document.activeElement : null;
  const typing = active && ["basket-title", "basket-sub", "basket-rename-text"].includes(active.id) ? { id: active.id, value: active.value } : null;
  const step = basketStep();
  const idx = BASKET_STEPS.findIndex(([id]) => id === step);
  const shots = gs.flatMap((g) => basketShots(g));
  const bytes = shots.reduce((n, s) => n + (s.size || 0), 0);
  const where = b.target.trim() || (importBase() ? importBase() : "");
  const busy = gs.some((g) => importing.has(g.key));
  // The heading (X, title, summary) is on every step; the step buttons, the step's body and the footer follow.
  aside.innerHTML = `
    <div class="basket-head">
      <button type="button" class="icon-btn basket-x" id="basket-clear" title="Clear this import" aria-label="Clear this import">${HEADER_ICONS.closeX}</button>
      <input id="basket-title" class="basket-title-input" value="${esc(title)}" placeholder="Name this import" aria-label="The import's name" spellcheck="false">
      <div class="basket-heading-summary" id="basket-heading-summary">Importing ${shots.length} ${shots.length === 1 ? "photo" : "photos"} · ${esc(fmtBytes(bytes))} <span id="basket-dest-wrap"${where ? "" : " hidden"}>· <span id="basket-dest" class="basket-dest-text">${esc(where)}</span></span></div>
    </div>
    <nav class="basket-tabs" role="tablist">${BASKET_STEPS.map(
      ([id, label, icon]) =>
        `<button type="button" class="nav-tab choice${id === step ? " on" : ""}" role="tab" data-basket-step="${id}" aria-selected="${id === step}">${HEADER_ICONS[icon]}<span>${esc(label)}</span></button>`
    ).join("")}</nav>
    <section class="basket-step open" data-step="${step}">
      <div class="basket-step-body">${basketStepBodyHtml(step, gs, title)}</div>
    </section>
    <div class="basket-foot">
      ${idx > 0 ? `<button type="button" class="btn" data-basket-prev>${HEADER_ICONS.arrowLeft}<span>Previous</span></button>` : "<span></span>"}
      ${
        idx < BASKET_STEPS.length - 1
          ? `<button type="button" class="btn" data-basket-next><span>Next</span>${HEADER_ICONS.arrowRight}</button>`
          : busy
          ? "<span></span>"
          : `<button type="button" class="btn primary" data-basket-import ${basketNamed(gs) ? "" : 'title="Name the import first: its name is its folder"'}>${HEADER_ICONS.importDown}<span>Start Import</span></button>`
      }
    </div>`;
  if (typing) {
    const el = $(typing.id);
    if (el) {
      el.value = typing.value;
      el.focus();
    }
  }
  const input = $("basket-title");
  input.onkeydown = (e) => {
    if (e.key === "Enter") input.blur();
    if (e.key === "Escape") {
      input.value = basketTitle(basketGroups());
      input.blur();
    }
  };
  input.onchange = () => basketRename(input.value);
  $("basket-clear").onclick = basketClear;
  aside.querySelectorAll("[data-basket-step]").forEach((h) => (h.onclick = () => basketSetStep(h.dataset.basketStep)));
  const prev = aside.querySelector("[data-basket-prev]");
  if (prev) prev.onclick = () => basketSetStep(BASKET_STEPS[idx - 1][0]);
  const next = aside.querySelector("[data-basket-next]");
  if (next) next.onclick = () => basketSetStep(BASKET_STEPS[idx + 1][0]);
  basketFillDefaultFolder(gs, title);
  aside.querySelectorAll(".basket-confirm-thumbs .basket-tile img").forEach((im) => (im.onclick = () => basketPreviewOpen(im.dataset.path)));
  aside.querySelectorAll("[data-basket-exclude]").forEach(
    (x) =>
      (x.onclick = () => {
        SL.dispatch({ type: "import.basket.exclude.set", path: x.dataset.basketExclude, on: x.dataset.on === "1" });
        renderBasket();
      })
  );
  aside.querySelectorAll("[data-basket-remove]").forEach((x) => (x.onclick = () => basketRemove(x.dataset.basketRemove)));
  const del = aside.querySelector("[data-basket-delete]");
  if (del)
    del.onchange = () => {
      SL.dispatch({ type: "import.basket.deleteAfter.set", on: del.checked });
      renderBasket();
    };
  for (const [sel, type] of [["[data-basket-auto-wb]", "import.basket.autoWb.set"], ["[data-basket-auto-color]", "import.basket.autoColor.set"]]) {
    const box = aside.querySelector(sel);
    if (box)
      box.onchange = () => {
        SL.dispatch({ type, on: box.checked });
        renderBasket();
      };
  }
  aside.querySelectorAll("[data-basket-after]").forEach((r) => {
    r.onclick = () => {
      SL.dispatch({ type: "import.basket.stay.set", on: r.dataset.basketAfter === "stay" });
      renderBasket();
    };
  });
  const rn = aside.querySelector("[data-basket-rename]");
  if (rn)
    rn.onchange = () => {
      SL.dispatch({ type: "import.basket.renameOn.set", on: rn.checked });
      renderBasket();
    };
  const rnText = $("basket-rename-text");
  if (rnText) {
    rnText.oninput = () => basketRenamePreview(gs, rnText.value); // the preview follows the typing; the store takes the text on change
    rnText.onchange = () => {
      SL.dispatch({ type: "import.basket.renameText.set", text: rnText.value.trim() });
      renderBasket();
    };
    basketRenamePreview(gs, rnText.value);
  }
  // R17 to R19: a collection tile, the "Into subfolder" box and its one text box
  aside.querySelectorAll("[data-basket-folder]").forEach((x) => (x.onclick = basketChooseFolder));
  aside.querySelectorAll("[data-basket-place]").forEach(
    (t) =>
      (t.onclick = () => {
        const p = (basketPlaces.places || []).find((x) => x.path === t.dataset.basketPlace);
        if (p) SL.dispatch(basketPlaceDefaults(p));
        renderBasket();
      })
  );
  const subOn = aside.querySelector("[data-basket-sub-on]");
  if (subOn)
    subOn.onchange = () => {
      SL.dispatch({ type: "import.basket.subOn.set", on: subOn.checked });
      renderBasket();
    };
  const sub = $("basket-sub");
  if (sub) {
    sub.oninput = () => {
      SL.dispatch({ type: "import.basket.sub.set", sub: sub.value });
      basketResolve(gs, true); // the path under it follows the typing; the card is not redrawn from under the caret
    };
    sub.onchange = () => renderBasket();
  }
  basketSubsEnsure(b.root);
  basketResolve(gs);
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
    importNotice(`Could not rename this import: ${e}`);
  }
  render();
}

/// Import everything in the basket as one collection: several events are merged into one (the merge the old per-row checkbox
/// made), the merged event gets the import's name, and it is imported as one event, one folder, one collection. If the import
/// cannot start, the merge is undone and the basket is as it was, so nothing is left half done on the left.
async function importBasket() {
  const gs = basketGroups();
  if (!gs.length) return;
  // No library folder yet: the same question Welcome asks first (#1123). The card then shows where it goes, and the next press starts it.
  if (!importBase()) return basketChooseFolder();
  if (!basketNamed(gs)) {
    await alert("Name this import first — type its name at the top of the panel. The name becomes its folder.");
    const t = $("basket-title");
    if (t) t.focus();
    return;
  }
  if (!gs.some((g) => basketShots(g).length)) {
    await alert("Every photo is left out of this import. Put some back with the + on a greyed photo, or clear the import.");
    return;
  }
  // Where it goes, as the backend says (R19): a subfolder it refuses stops the import here, with its reason.
  const where = await basketResolve(gs);
  if (where && where.error) {
    await alert(where.error);
    const t = $("basket-sub");
    if (t) t.focus();
    return;
  }
  const snap = JSON.parse(JSON.stringify(basketState()));
  const rename = snap.renameOn ? snap.renameText.trim() : "";
  if (snap.renameOn) {
    // The same check the import makes, before anything is merged: a name Windows refuses is refused with its reason, here.
    const p = rename ? await invoke("ingest_rename_preview", { base: rename, shots: gs.flatMap((g) => basketShots(g)) }).catch(() => null) : null;
    if (!rename || (p && p.error)) {
      await alert(!rename ? "Type a name for the images, or untick Rename images." : p.error);
      const t = $("basket-rename-text");
      if (t) t.focus();
      return;
    }
  }
  const name = basketTitle(gs).trim();
  const keys = gs.map((g) => g.key);
  let target = gs[0];
  let merged = false;
  let mergeStep = null; // the history step the merge recorded: what an import that cannot start undoes (null: the merge changed nothing)
  if (gs.length > 1) {
    try {
      const reply = await Bus.request("ingest.event.merge.run", { root: device.root, volume_id: device.volume_id, keys });
      groups = reply.groups;
      mergeStep = reply.step == null ? null : reply.step;
    } catch (e) {
      importNotice(`Could not merge these events: ${e}`);
      return;
    }
    merged = true;
    // The merged event keeps the earliest member's key.
    target = groups.find((g) => keys.includes(g.key));
    if (!target) {
      importNotice("Could not find the merged event on the card.");
      return;
    }
  }
  const ownName = (gs.find((g) => g.key === target.key) || {}).name || "";
  try {
    await Bus.request("ingest.name.set", { key: target.key, name });
    target.name = name;
  } catch (e) {
    importNotice(`Could not name this import: ${e}`);
    if (merged) await basketUndoMerge(target.key, ownName, snap, mergeStep);
    return;
  }
  // the duplicates are decided per ORIGINAL event, before they merge: what each asked for (#795)
  const imported = new Set(gs.flatMap((g) => basketShots(g).map((s) => s.path)));
  const shots = target.shots.filter((s) => imported.has(s.path));
  const opts = { dest: snap.target.trim() || null, forceVerify: snap.deleteAfter, rename: rename || null, autoColor: snap.autoColor, autoWb: snap.autoWb, stay: snap.stay, shots };
  basketRemember(snap);
  if (snap.deleteAfter) deleteAfter.set(target.key, shots);
  // Going to the new collection leaves the screen, so the basket is emptied now; staying keeps the panel up until the import ends.
  if (!snap.stay) {
    SL.dispatch({ type: "import.basket.clear" });
    render();
  }
  const root = document.querySelector(`.event[data-key="${CSS.escape(target.key)}"]`);
  if (!root) return;
  const r = await runImport(target, root, false, null, opts);
  if (snap.stay) renderBasket(); // now busy: the panel says so
  // It did not start (the folder could not be made, the backend refused): nothing was copied and no record was made.
  if (r && !r.started && r.failed && !importing.has(target.key)) {
    deleteAfter.delete(target.key);
    if (merged) await basketUndoMerge(target.key, ownName, snap, mergeStep);
    else if (!snap.stay) basketRestore(snap);
    render();
    importNotice(`The import could not start: ${r.failed}`);
  }
}

/// An import that could not start leaves its events merged: undo the merge (its step is popped from the Import screen's own history, #1057, so a
/// refused import leaves no step), give the first one back its own name, and put the basket back as it was.
async function basketUndoMerge(key, ownName, snap, step) {
  try {
    // Only the step the merge recorded, and only while it is still the newest ('expected', #379): a merge that recorded nothing, or an edit made since, is not ours to reverse.
    // The card reads again from the fact the undo publishes (ingest.event.edits.changed), so this does not scan a second time.
    if (step != null) await Bus.request("history.undo", { scope: "import", expected: step });
    await Bus.request("ingest.name.set", { key, name: ownName });
  } catch (e) {
    slog(`could not undo the merge of ${key}: ${e}`, "error");
  }
  basketRestore(snap);
  render();
}

// The copies of an import that is to delete from the card have been checked: the originals go only if every copy was read back
// and matched, through the same path as the Delete from card button (it compares each file with its copy again and refuses a
// card that is the same drive as the copy).
listen("ingest://verified", async (e) => {
  const ev = e.payload;
  const shots = deleteAfter.get(ev.key);
  if (!shots) return;
  deleteAfter.delete(ev.key);
  if (!ev.ok || !ev.checked || (ev.bad || []).length) {
    importNotice("The copies were not all verified, so nothing was deleted from the card.");
    return;
  }
  try {
    sayDeleted(await Bus.request("ingest.card.delete.run", { key: ev.key, shots }, { giveUpMs: CARD_DELETE_WAIT_MS }));
    await loadDevices();
  } catch (err) {
    importNotice(cardDeleteNotDone(err));
  }
});
