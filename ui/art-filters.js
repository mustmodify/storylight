// Art filters, the screen (#1145): a square per filter, each the open photo with that filter on it, drawn by Develop's own engine (#1144); a click picks
// one, and a panel at the bottom sets its Strength and applies it. The filters themselves live in Rust (art_filters.rs); this screen only shows them.

const ART_WORDS = {
  name: "Art filters",
  tip: "Finished looks for this photo: pick one, set its strength, apply it",
  none: "No filter",
  noneTip: "The photo with no art filter",
  strength: "Strength",
  apply: "Apply",
  double: "Double-click to apply",
  close: "Close (Esc)",
  unknown: "This photo has a filter this version of Storylight does not have, so it is shown without it.",
};

/// The long side of a square's picture (the design's size: squares of about 370 CSS px, cropped from the middle of a 3:2 photo).
const ART_TILE_EDGE = 576;

/// Function-held: the backend's list once asked, a number for each time the screen opens (it is part of every picture's key, so a picture of an earlier
/// opening is not taken), and the open screen's own state (null while closed).
function artFilterState() {
  return (artFilterState.v ||= { list: null, session: 0, open: null });
}

/// Ask for pictures of the squares `wanted`; the run is remembered so closing can stop it. Resolves to the run's id, 0 when it could not start.
function artFilterRun(o, wanted) {
  const run = invoke("art_filter_previews_start", { path: o.path, edit: { ...developState }, wanted, longEdge: ART_TILE_EDGE }).catch((e) => {
    slog(`art filter squares failed: ${e}`, "warn");
    return 0;
  });
  o.runs.push(run);
  return run;
}

/// The picked square at a Strength below 100: one redraw at a time, and the latest value when it ends.
function artFilterStronger() {
  const o = artFilterState().open;
  if (!o || !o.pick || o.strength >= 100) return;
  if (o.busy && o.busy.id === o.pick) return;
  if (o.strong && o.strong.id === o.pick && o.strong.strength === o.strength) return;
  const busy = { id: o.pick, strength: o.strength, key: `${o.session}:s:${o.strength}:${o.pick}`, run: 0 };
  o.busy = busy;
  artFilterRun(o, [{ key: busy.key, id: busy.id, strength: busy.strength }]).then((id) => (busy.run = id));
}

/// What Apply would leave on the photo: null is no filter.
const artFilterPicked = (o) => (o.pick && o.strength > 0 ? { id: o.pick, strength: o.strength } : null);

/// Draw the pick, the pictures and the panel as they are now.
function artFilterPaint() {
  const o = artFilterState().open;
  if (!o || !o.el) return;
  for (const t of o.el.querySelectorAll(".art-tile")) {
    const id = t.dataset.id;
    t.classList.toggle("on", id === o.pick);
    t.setAttribute("aria-pressed", String(id === o.pick));
    const strong = id === o.pick && o.strength < 100 && o.strong && o.strong.id === id ? o.strong.src : null;
    const src = strong || o.base.get(id);
    const img = t.querySelector("img");
    img.classList.toggle("art-wait", !src);
    const show = src || o.still;
    if (show && img.getAttribute("src") !== show) img.src = show;
  }
  const unknown = !!o.on && !o.filters.some((f) => f.id === o.on.id);
  const panel = o.el.querySelector("#art-panel");
  panel.hidden = o.pick === null && !unknown;
  document.body.classList.toggle("art-panel-up", !panel.hidden);
  panel.querySelector(".art-unknown").hidden = !unknown || o.pick !== null;
  panel.querySelector(".art-controls").hidden = o.pick === null;
  const slider = panel.querySelector("#art-strength");
  slider.disabled = !o.pick;
  slider.value = String(o.strength);
  panel.querySelector("#art-strength-val").textContent = o.pick ? `${o.strength}%` : "";
  const next = artFilterPicked(o);
  const now = o.on && o.on.strength > 0 ? o.on : null;
  panel.querySelector("#art-apply").disabled = o.pick === null || (next ? !!now && now.id === next.id && Math.round(now.strength) === next.strength : !now);
}

function artFilterPick(id) {
  const o = artFilterState().open;
  if (!o || o.pick === id) return;
  o.pick = id;
  o.strength = o.on && o.on.id === id ? Math.round(o.on.strength) : 100;
  o.strong = null;
  artFilterPaint();
  artFilterStronger();
}

async function artFilterApply() {
  const o = artFilterState().open;
  if (!o || !o.el || o.el.querySelector("#art-apply").disabled) return;
  const path = o.path;
  const next = artFilterPicked(o);
  closeArtFilters();
  flushDevelopSave(); // a save still waiting holds the filter as it was
  const before = developState.art_filter;
  developState.art_filter = next; // a save from here on carries the new one
  updateTabStates();
  const payload = next ? { paths: [path], id: next.id, strength: next.strength, actor: "user" } : { paths: [path], id: null, actor: "user" };
  try {
    await trackWrite(path, afterAuto(path, () => Bus.request("develop.artfilter.run", payload)));
  } catch (e) {
    if (currentDevelopPath === path) developState.art_filter = before;
    updateTabStates();
    showKeyHint(String((e && e.message) || e));
  }
}

async function openArtFilters() {
  const st = artFilterState();
  if (st.open || !onScreen("develop") || !currentDevelopPath || !developEditLoaded) return;
  const on = developState.art_filter ? { ...developState.art_filter } : null;
  const o = { session: ++st.session, path: currentDevelopPath, on, filters: [], pick: null, strength: 100, base: new Map(), strong: null, busy: null, still: "", runs: [], el: null };
  st.open = o;
  try {
    st.list ||= (await Bus.request("develop.artfilter.list", {})).filters;
  } catch (e) {
    st.open = null;
    showKeyHint(String((e && e.message) || e));
    return;
  }
  if (st.open !== o) return; // closed meanwhile
  o.filters = st.list;
  if (on && o.filters.some((f) => f.id === on.id)) {
    o.pick = on.id;
    o.strength = Math.round(on.strength);
  }
  const tiles = [{ id: "", name: ART_WORDS.none, words: ART_WORDS.noneTip }, ...o.filters];
  const el = document.createElement("div");
  el.id = "art-filters";
  el.className = "art-filters";
  el.setAttribute("role", "dialog");
  el.setAttribute("aria-label", ART_WORDS.name);
  el.innerHTML =
    `<div class="art-grid">` +
    tiles.map((f) => `<button type="button" class="art-tile" data-id="${esc(f.id)}" title="${esc(`${f.words.replace(/\.$/, "")}. ${ART_WORDS.double}`)}"><img alt="" class="art-wait"><span class="art-name">${esc(f.name)}</span></button>`).join("") +
    `</div><button type="button" class="btn art-close" title="${esc(ART_WORDS.close)}" aria-label="${esc(ART_WORDS.close)}">\u00d7</button>` +
    `<div class="art-panel" id="art-panel" hidden><span class="art-unknown" hidden>${esc(ART_WORDS.unknown)}</span>` +
    `<span class="art-controls"><label>${esc(ART_WORDS.strength)} <input type="range" id="art-strength" min="0" max="100" step="1"></label><span id="art-strength-val"></span>` +
    `<button type="button" class="btn primary" id="art-apply">${esc(ART_WORDS.apply)}</button></span></div>`;
  document.body.appendChild(el);
  o.el = el;
  document.body.classList.add("art-open");
  suspendViewportForOverlay(true, "art-filters", el);
  el.querySelector(".art-close").onclick = closeArtFilters;
  // A double click on one square is that square and Apply (#1167); what the photo already has, it only closes.
  let clicked = null, sameSquare = false;
  const grid = el.querySelector(".art-grid");
  grid.onclick = (e) => {
    const t = e.target.closest(".art-tile");
    if (!t) return;
    sameSquare = clicked === t.dataset.id;
    clicked = t.dataset.id;
    artFilterPick(t.dataset.id);
  };
  grid.ondblclick = (e) => {
    if (!e.target.closest(".art-tile") || !sameSquare) return;
    if (el.querySelector("#art-apply").disabled) closeArtFilters();
    else artFilterApply();
  };
  el.querySelector("#art-strength").oninput = (e) => {
    o.strength = +e.target.value;
    artFilterPaint();
    artFilterStronger();
  };
  el.querySelector("#art-apply").onclick = artFilterApply;
  artFilterPaint();
  invoke("develop_still", { longEdge: ART_TILE_EDGE })
    .then((url) => {
      if (st.open !== o || !url) return;
      o.still = url;
      artFilterPaint();
    })
    .catch(() => {});
  artFilterRun(o, tiles.map((f) => ({ key: `${o.session}:b:${f.id}`, id: f.id || null, strength: 100 })));
  artFilterStronger();
}

function closeArtFilters() {
  const st = artFilterState();
  const o = st.open;
  if (!o) return;
  st.open = null;
  for (const run of o.runs) run.then((id) => id && invoke("art_filter_previews_stop", { id }).catch(() => {}));
  if (!o.el) return;
  o.el.remove();
  document.body.classList.remove("art-open", "art-panel-up");
  suspendViewportForOverlay(false, "art-filters");
}

listen("artfilter://preview", (e) => {
  const p = e && e.payload;
  const o = artFilterState().open;
  if (!p || !o || !p.src) return;
  const [session, kind, ...rest] = String(p.key).split(":");
  if (+session !== o.session) return;
  if (kind === "b") o.base.set(rest.join(":"), p.src);
  else if (o.busy && o.busy.key === p.key) {
    if (o.busy.id === o.pick) o.strong = { id: o.busy.id, strength: o.busy.strength, src: p.src };
    o.busy = null;
    artFilterStronger();
  }
  artFilterPaint();
});
listen("artfilter://preview-done", (e) => {
  const o = artFilterState().open;
  // a redraw that ended without its picture: the next Strength move asks again
  if (o && o.busy && e && e.payload && e.payload.id === o.busy.run) o.busy = null;
});

// While the screen is up the keys are its own: nothing under it hears them. (Esc is closeTopOverlay's, ui/main.js.)
window.addEventListener("keydown", (e) => {
  const o = artFilterState().open;
  if (!o || e.key === "Escape" || e.key === "Tab") return;
  e.stopImmediatePropagation();
  if (!o.el || e.ctrlKey || e.metaKey || e.altKey) return;
  const at = e.target;
  if (e.key === "Enter") {
    if (at && at.classList && at.classList.contains("art-close")) return; // Enter on the × is a click on it
    e.preventDefault();
    artFilterApply();
    return;
  }
  if (!e.key.startsWith("Arrow") || (at && at.id === "art-strength")) return; // the slider moves by its own arrows
  e.preventDefault();
  const tiles = [...o.el.querySelectorAll(".art-tile")];
  const across = tiles.filter((t) => t.offsetTop === tiles[0].offsetTop).length || 1;
  const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -across, ArrowDown: across }[e.key];
  const i = tiles.findIndex((t) => t.dataset.id === o.pick);
  const to = i < 0 ? 0 : Math.max(0, Math.min(tiles.length - 1, i + step));
  artFilterPick(tiles[to].dataset.id);
  tiles[to].focus();
}, true);
