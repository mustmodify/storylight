// Vibes (#649). A vibe is a named look: the values of chosen setting groups (the same groups Copy
// settings works by, ui/paste.js, #647), kept in the catalog. Develop's Utilities menu (ui/develop.js, #681) has
// "Copy vibe..." (a card that saves the open photo's settings under a name) and "Apply vibe..." (a short list,
// with Delete until that moves to Settings, #674). Applying one
// is ONE develop.vibe.run request with every path, so a stack, a selection or a single photo is one step in the
// library history (Ctrl+Z undoes all of it). The palette applies one by name: /vibe . warm.
//
// The vibes themselves live in Rust (mutations/vibe.rs), so Claude (develop_vibe_list, develop_vibe_set, develop_vibe_run) and
// this screen see the same ones. Saving from the screen sends the values the sliders show.

/// The vibes, as the backend last said: [{ name, groups, settings }], sorted by name.
// (vibeList is data.app.vibeList)
/// The apply options of the open card (#685): how much of a matched look (0-100), and one set of values for all.
// (vibeStrength is view.prefs.vibeStrength)
// (vibePooled is view.prefs.vibePooled)

const VIBE_WORDS = {
  button: "Vibes",
  buttonTitle: "Save the settings of this photo as a vibe, or apply one",
  title: "Vibes",
  none: "None yet. Copy this photo's vibe to keep it.",
  builtIn: "Built in",
  yours: "Yours",
  apply: "Apply",
  applyTitle: (name) => `Apply "${name}" to the photo open or the photos selected`,
  del: "Delete",
  saveHelp: "Save this photo's settings as:",
  namePlaceholder: "Vibe name",
  save: "Save",
  close: "Close",
  needName: "Give the vibe a name.",
  needGroup: "Tick a group to keep.",
  saved: (name) => `Saved the vibe ${name}`,
  strength: "Strength",
  strengthTitle: "How much of the look to apply (vibes that match a look)",
  pooled: "Same values for all photos",
  pooledTitle: "Solve each photo, then give all of them the middle values (a burst or stack that must not flicker)",
  matchesLook: "matches the look",
  applying: (name, n) => `Applying ${name} to ${n} photos (see Tasks)`,
  applied: (name, n) => `Applied ${name} to ${n} photo${n === 1 ? "" : "s"}`,
  nowhere: "Open a photo in Develop, or select a stack or some photos, to apply a vibe to.",
  openInDevelop: "Open a photo in Develop to save its settings as a vibe.",
  deleted: (name) => `Deleted the vibe ${name}`,
};

const AUTO_WORDS = {
  name: "Auto",
  nowhere: "Open a photo in Develop, or select a stack or some photos, to run Auto on.",
  running: (n) => `Auto on ${n} photos (see Tasks)`,
  done: (n) => `Auto set the sliders on ${n} photo${n === 1 ? "" : "s"}`,
  nothing: "Nothing chosen in Auto",
  working: "Auto is working on this photo",
  failed: (why) => `Auto did not finish: ${why}`,
  rawOnly: "Auto is for raw photos. This one is already finished.",
  leftAlone: (n) => `${n} left alone: not raw.`,
  strength: "Strength",
  strengthTitle: "How much of what Auto proposes goes on the sliders (100% is all of it). Raise or lower it afterwards with Auto strength in Develop.",
};

/// How much of its proposal Auto fix puts on the sliders (percent). One value for the stack drawer's Utilities panel and
/// Develop's Utilities row; it is a convenience, so it comes back next time.
// (autoFixStrength is view.prefs.autoFixStrength)
/// The strength a profile starts with: what was stored, and 100 (all of Auto's proposal) when nothing is (JW via Tech Lead 4378, #1068).
function storedAutoFixStrength() {
  let v = 100;
  try { v = Math.min(100, Math.max(0, Number(localStorage.getItem("autoFixStrength") ?? 100))); } catch (e) {}
  return Number.isFinite(v) ? v : 100;
}
autoFixStrength = storedAutoFixStrength();
function setAutoFixStrength(pct) {
  autoFixStrength = Math.min(100, Math.max(0, Math.round(pct)));
  try { localStorage.setItem("autoFixStrength", String(autoFixStrength)); } catch (e) {}
}

/// Read the vibes again from the backend.
async function loadVibes() {
  try {
    const r = await Bus.request("develop.vibe.list", {});
    vibeList = (r && Array.isArray(r.vibes) && r.vibes) || [];
  } catch (e) {
    vibeList = [];
  }
  paintVibeCard();
  if (typeof renderGroupActions === "function") renderGroupActions(); // Apply vibe is off with none saved (#681)
  return vibeList;
}

/// Where a vibe would go now: the photo open in Develop, else the selected photos or stacks.
function vibeTargetPaths() {
  if (onScreen("develop") && currentDevelopPath) return [currentDevelopPath];
  const t = typeof pasteTargets === "function" ? pasteTargets() : null;
  return t ? t.paths : [];
}

/// Auto fix (#71): Lightroom-like Light, Vibrance and Saturation values for the open photo, the selected photos, or
/// the selected stack (one set of values for all its frames, so a burst does not flicker). One request, one step
/// in the history; white balance is left alone.
async function autoTone(source = "utilities") {
  let paths = [];
  let pooled = false;
  if (onScreen("develop") && currentDevelopPath) {
    paths = [currentDevelopPath];
  } else {
    const t = typeof pasteTargets === "function" ? pasteTargets() : null;
    if (t) {
      paths = t.paths;
      pooled = t.kind === "stacks" && t.stacks === 1 && paths.length > 1;
    }
  }
  return autoRun(paths, pooled, source);
}

/// Which parts of Auto fix run (#864): Exposure, Tone, Colour and Texture. ONE choice for every way into Auto: Develop's Auto button and its card, the
/// stack drawer's Auto fix and the Utilities rows all read it here. It is a convenience, so it comes back next time (browser storage, like the
/// strength). Texture starts OFF: Auto Texture lands dark until JW has seen it (#749); when its default flips, flip it here too.
// (autoParts is view.prefs.autoParts)
const AUTO_PARTS_DEFAULT = { exposure: true, tone: true, colour: true, texture: true }; // white balance is a setting now (#1069), not a part
try {
  const saved = JSON.parse(localStorage.getItem("autoParts") || "null");
  if (saved && typeof saved === "object") autoParts = Object.fromEntries(Object.entries(AUTO_PARTS_DEFAULT).map(([k, d]) => [k, typeof saved[k] === "boolean" ? saved[k] : d]));
} catch (e) {}
function setAutoParts(patch) {
  autoParts = { ...autoParts, ...patch };
  try { localStorage.setItem("autoParts", JSON.stringify(autoParts)); } catch (e) {}
  if (typeof paintAutoBar === "function") paintAutoBar();
}
const autoPartsAny = () => Object.values(autoParts).some(Boolean);

/// The `parts` of an Auto request: the parts left out keep their sliders; White balance (#739) is off unless a request says it is on. The look browser's Auto tiles ask the same.
const autoPartsRequest = () => ({ exposure: autoParts.exposure, tone: autoParts.tone, colour: autoParts.colour });

/// What Auto's hint says: running or done, and that the region model is on its way when it is (#1132; with nothing else to do, only that).
function autoSaid(r, n) {
  const getting = r && r.getting;
  // #1143: photos that are not raws are left alone, and said
  if (r && r.not_raw && r.not_raw.length) return [r.task ? `${AUTO_WORDS.running(r.photos)}. ${AUTO_WORDS.leftAlone(r.not_raw.length)}` : r.line, getting].filter(Boolean).join(" ");
  const did = r && r.task ? AUTO_WORDS.running(r.photos || n) : getting && !(r && r.results) ? "" : AUTO_WORDS.done(n);
  return [did, getting].filter(Boolean).join(" ");
}

/// Auto fix on `paths`: with `pooled` one set of values for all of them (a stack), at `autoFixStrength` percent of the
/// proposal. The stack drawer's Auto fix buttons and the Utilities menu both end here.
async function autoRun(paths, pooled = false, source = "button", strength = autoFixStrength) {
  paths = [...new Set(paths)].filter(Boolean);
  if (!paths.length) {
    showKeyHint(AUTO_WORDS.nowhere);
    return false;
  }
  if (!autoPartsAny()) {
    showKeyHint(AUTO_WORDS.nothing);
    return false;
  }
  // a photo that Auto is already working on is not asked again (#1009): a stack that is one set of values waits as a whole
  if (pooled ? paths.some(autoBusyHas) : false) return false;
  paths = paths.filter((p) => !autoBusyHas(p));
  if (!paths.length) return false;
  autoBusyAdd(paths);
  // every photo it will change shows the "marked for change" dot until its edit lands (#747): each unmarks as its develop.changed
  // fact arrives (marks.js), and all of them on any ending, so none stays marked after an error, a cancel or an unchanged photo
  markForChange(paths, AUTO_WORDS.name);
  try {
    const req = pooled ? { paths, pooled, source } : { paths, source }; // `source`: where Auto was asked from, for the record (#864)
    if (strength < 100) req.strength = strength;
    req.parts = autoPartsRequest();
    req.texture = !!autoParts.texture; // Auto Texture is on by default in the backend (2883): an unticked box has to say so
    const r = await Bus.request("develop.auto.run", req);
    if (r && r.task) {
      // the photos left alone are not waiting for anything
      const left = paths.filter((p) => (r.not_raw || []).includes(p));
      unmarkForChange(left);
      autoBusyDrop(left);
      paths = paths.filter((p) => !left.includes(p));
      autoTasks.set(r.task, paths); // a task: the dots go, and the button's busy state, on its task/done or task/error
      showKeyHint(autoSaid(r, paths.length));
      return true;
    }
    unmarkForChange(paths);
    autoBusyDrop(paths);
    showKeyHint(autoSaid(r, paths.length));
    return true;
  } catch (err) {
    unmarkForChange(paths);
    autoBusyDrop(paths);
    autoFailedSet(paths, String((err && err.message) || err));
    showKeyHint(String((err && err.message) || err));
    return false;
  }
}

/// The photos of each running Auto fix task, by task id: the dots go when the task ends, whichever way (#747).
// loose: a queue or set of work in flight: bookkeeping, not state
const autoTasks = new Map();
if (window.Bus) {
  window.Bus.on("task/", (payload, msg) => {
    if (!payload || !autoTasks.has(payload.id)) return;
    if (msg.topic !== "task/done" && msg.topic !== "task/error") return;
    const paths = autoTasks.get(payload.id);
    unmarkForChange(paths);
    autoTasks.delete(payload.id);
    autoBusyDrop(paths);
    if (msg.topic === "task/error" && payload.detail !== "cancelled") autoFailedSet(paths, String(payload.detail || "unknown reason"));
  });
}

/// The photos Auto fix is working on (the request is out, or its task runs) and the photos whose last Auto did not finish, with why (#1009). Develop's Auto
/// button shows both for the photo it has open, in place (paintAutoBar): a busy button takes no second press, a failed one says so in its tip until the next press.
/// The two maps are private to this closure (bookkeeping of what is in flight, not page state); the functions are its whole surface.
const { autoBusyHas, autoFailedWhy, autoBusyAdd, autoBusyDrop, autoFailedSet, afterAuto } = (() => {
  const busy = new Map(); // path key -> runs in flight
  const failed = new Map(); // path key -> why the last one did not finish
  const waiting = new Map(); // path key -> the resolvers of the edits held until its Auto lands (#1025)
  const repaint = () => {
    if (typeof paintAutoBar === "function") paintAutoBar();
  };
  return {
    autoBusyHas: (path) => !!path && busy.has(pathKey(path)),
    autoFailedWhy: (path) => (path && failed.get(pathKey(path))) || null,
    /// #1025: send an edit of `path` (a slider save, a history step, an undo) once an Auto running on that photo has landed, so an undo pressed during Auto undoes
    /// Auto's step and an edit never lands under it. Nothing is held when no Auto runs on the photo: `send()` goes out at once, in the same tick. A held send waits
    /// as a promise only (the page keeps drawing and every other message keeps flowing); a flag press or another photo's edit never comes through here.
    afterAuto(path, send) {
      const k = path && pathKey(path);
      if (!k || !busy.has(k)) return send();
      return new Promise((resolve) => (waiting.get(k) || waiting.set(k, []).get(k)).push(resolve)).then(send);
    },
    autoBusyAdd(paths) {
      for (const p of paths) {
        const k = pathKey(p);
        busy.set(k, (busy.get(k) || 0) + 1);
        failed.delete(k);
      }
      repaint();
    },
    autoBusyDrop(paths) {
      for (const p of paths || []) {
        const k = pathKey(p);
        const n = (busy.get(k) || 0) - 1;
        if (n > 0) busy.set(k, n);
        else {
          busy.delete(k);
          for (const go of waiting.get(k) || []) go();
          waiting.delete(k);
        }
      }
      repaint();
    },
    autoFailedSet(paths, why) {
      for (const p of paths || []) failed.set(pathKey(p), why);
      repaint();
    },
  };
})();

/// Apply the vibe `name` to `paths`: one request, one step in the history.
async function applyVibe(name, paths) {
  const targets = [...new Set(paths)].filter(Boolean);
  if (!targets.length) {
    showKeyHint(VIBE_WORDS.nowhere);
    return false;
  }
  // the vibe's solve runs off the command lane (#1025): the photos count as busy until its reply, so an edit or undo of them waits for it (afterAuto) and Auto is not
  // started on them meanwhile
  autoBusyAdd(targets);
  try {
    const req = { name, paths: targets };
    if (vibeStrength !== 100) req.strength = vibeStrength;
    if (vibePooled && targets.length > 1) req.pooled = true;
    const r = await Bus.request("develop.vibe.run", req);
    autoBusyDrop(targets);
    if (r && r.task) {
      // A vibe that matches a look on many photos solves in the background; the Tasks panel shows it, and its end says the result.
      showKeyHint(VIBE_WORDS.applying(name, r.photos || targets.length));
      return true;
    }
    // A vibe that carries a look says how each photo went (#685): "matched 18, copied the values on 6 (different light)".
    showKeyHint(VIBE_WORDS.applied(name, targets.length) + (r && r.line ? `: ${r.line}` : ""));
    return true;
  } catch (err) {
    autoBusyDrop(targets);
    showKeyHint(String((err && err.message) || err));
    return false;
  }
}

/// Save the open photo's values of the groups `ids`, as the sliders show them, under `name`.
async function saveVibe(name, ids) {
  const clean = String(name || "").trim();
  if (!clean) {
    showKeyHint(VIBE_WORDS.needName);
    return false;
  }
  if (!ids.length) {
    showKeyHint(VIBE_WORDS.needGroup);
    return false;
  }
  try {
    // look_from: the photo whose look (colour cast, brightness spread, colour strength) the vibe will match (#685).
    await Bus.request("develop.vibe.set", { name: clean, groups: ids, settings: settingsOfGroups(ids, developState), look_from: currentDevelopPath || undefined });
    showKeyHint(VIBE_WORDS.saved(clean));
    await loadVibes();
    return true;
  } catch (err) {
    showKeyHint(String((err && err.message) || err));
    return false;
  }
}

async function deleteVibe(name) {
  try {
    await Bus.request("develop.vibe.remove", { name });
    showKeyHint(VIBE_WORDS.deleted(name));
    await loadVibes();
  } catch (err) {
    showKeyHint(String((err && err.message) || err));
  }
}

function closeVibeCard() {
  vibePreviewsStop(); // nothing is made for a card that is not there (#828 1b)
  removeCard("vibe-card");
}

/// The card of vibes. `mode` "save" is the form that keeps the open photo's settings under a name; "apply" is the
/// short list (a click applies one to the photo and closes the card; Delete stays here until it moves to Settings,
/// #674); "both" is the whole card.
function openVibeCard(mode = "both") {
  closeVibeCard();
  vibePreviewsSync();
  const on = settingsGroupsOn();
  const card = document.createElement("div");
  card.id = "vibe-card";
  card.className = `copy-card vibe-card vibe-${mode}`;
  card.setAttribute("role", "dialog");
  const title = mode === "save" ? "Copy vibe" : mode === "apply" ? "Apply vibe" : VIBE_WORDS.title;
  card.innerHTML =
    `<h3>${esc(title)}</h3>` +
    (mode === "save" ? "" : `<div class="vibe-options"><label title="${esc(VIBE_WORDS.strengthTitle)}">${esc(VIBE_WORDS.strength)} <input type="range" id="vibe-strength" min="0" max="100" step="5" value="${vibeStrength}"> <span id="vibe-strength-val">${vibeStrength}%</span></label>` +
      `<label title="${esc(VIBE_WORDS.pooledTitle)}"><input type="checkbox" id="vibe-pooled"${vibePooled ? " checked" : ""}> ${esc(VIBE_WORDS.pooled)}</label></div><div class="vibe-list" id="vibe-list"></div>`) +
    (mode === "apply" ? "" : `<p>${esc(VIBE_WORDS.saveHelp)}</p>` +
    `<input type="text" id="vibe-name" maxlength="60" placeholder="${esc(VIBE_WORDS.namePlaceholder)}" autocomplete="off">` +
    SETTINGS_GROUPS.filter((g) => g.id !== "remove").map((g) => `<label><input type="checkbox" data-group="${g.id}"${on.includes(g.id) ? " checked" : ""}> ${esc(g.name)}</label>`).join("")) +
    `<div class="copy-actions">${mode === "apply" ? "" : `<button type="button" class="btn" id="vibe-save">${esc(VIBE_WORDS.save)}</button>`}<button type="button" class="link" id="vibe-close">${esc(VIBE_WORDS.close)}</button></div>`;
  document.body.appendChild(card);
  cardOverlay(card, "vibe-card", closeVibeCard);
  document.getElementById("vibe-close").onclick = closeVibeCard;
  const strength = document.getElementById("vibe-strength");
  if (strength) {
    strength.oninput = () => {
      vibeStrength = +strength.value;
      document.getElementById("vibe-strength-val").textContent = `${vibeStrength}%`;
    };
    document.getElementById("vibe-pooled").onchange = (e) => {
      vibePooled = e.target.checked;
    };
  }
  if (mode === "apply") {
    paintVibeCard();
    vibePreviewsStart();
    return;
  }
  const save = async () => {
    const ids = [...card.querySelectorAll("input[data-group]:checked")].map((i) => i.dataset.group);
    try {
      localStorage.setItem("sl.copyGroups", JSON.stringify(ids));
    } catch {
      /* the choice is just not remembered */
    }
    if (await saveVibe(document.getElementById("vibe-name").value, ids)) {
      const n = document.getElementById("vibe-name");
      if (n) n.value = "";
      if (mode === "save") closeVibeCard();
    }
  };
  document.getElementById("vibe-save").onclick = save;
  document.getElementById("vibe-name").addEventListener("keydown", (e) => {
    e.stopPropagation(); // typing a name is not a shortcut
    if (e.key === "Enter") save();
    else if (e.key === "Escape") closeVibeCard();
  });
  paintVibeCard();
  vibePreviewsStart();
}

/// The look browser (#791, from #828 1b): a small picture per look on its tile, of the photo the look would go on, made lazily by the backend, one at a time,
/// only while the card is open; stopped when the card closes. Tiles: Auto at 50 and 100, the camera's profiles, the built-in vibes, the user's own. Kept
/// for the life of the card, by photo and tile key, so the list drawn again does not ask again. Function-held: a cache of backend answers.
function vibePreviewState() {
  return (vibePreviewState.v ||= { id: 0, path: "", cache: new Map() });
}
const vibePreviewHtml = (key) => {
  const src = vibePreviewState().cache.get(key);
  return `<span class="vibe-prev" data-prev="${esc(key)}">${src ? `<img alt="" src="${esc(src)}">` : ""}</span>`;
};

/// Auto is for raw photos (#1143): false only when there are photos the look would go on and none of them is a raw. (The command decides; this is what is shown.)
const autoOffered = () => {
  const paths = vibeTargetPaths();
  return !paths.length || paths.some(isRawPath);
};

/// The tiles the card shows, each with the key its picture goes under: [{ key, kind, name?, share? }] in the order they are drawn.
function lookTiles() {
  const tiles = autoOffered()
    ? [50, 100].map((share) => ({ key: `a:${share}`, kind: "auto", share, parts: autoPartsRequest(), texture: !!autoParts.texture }))
    : [];
  for (const n of availableProfiles || []) tiles.push({ key: `p:${n}`, kind: "profile", name: n });
  for (const p of vibeList) tiles.push({ key: `${p.built_in ? "b" : "v"}:${p.name}`, kind: p.built_in ? "builtin" : "vibe", name: p.name });
  return tiles;
}

/// The pictures kept are of one photo: another photo (or none) starts them over. Before the card is drawn, so it is drawn with the right ones.
function vibePreviewsSync() {
  const st = vibePreviewState();
  const path = vibeTargetPaths()[0] || "";
  if (st.path !== path) {
    vibePreviewsStop();
    st.cache.clear();
    st.path = path;
  }
  for (const k of [...st.cache.keys()]) if (k.startsWith("a:")) st.cache.delete(k); // Auto's parts may have changed since the card was last open
}

/// Ask for the pictures the card has not got, of the first photo the look would go on; nothing when there is no such photo.
async function vibePreviewsStart() {
  const st = vibePreviewState();
  const path = st.path;
  if (!path) return;
  const tiles = lookTiles().filter((t) => !st.cache.has(t.key));
  if (!tiles.length || st.id) return;
  try {
    st.id = await invoke("look_previews_start", { path, tiles });
  } catch (_) {
    st.id = 0; // no pictures: the tiles stay as they are
  }
}

function vibePreviewsStop() {
  const st = vibePreviewState();
  if (st.id) invoke("look_previews_stop", { id: st.id }).catch(() => {});
  st.id = 0;
}

listen("look://preview", (e) => {
  const p = e && e.payload;
  const st = vibePreviewState();
  if (!p || !st.id || p.id !== st.id || !p.src) return;
  st.cache.set(p.key, p.src);
  document.querySelectorAll(`#vibe-list .vibe-prev[data-prev="${CSS.escape(p.key)}"]`).forEach((el) => {
    el.innerHTML = `<img alt="" src="${esc(p.src)}">`;
  });
});
listen("look://preview-done", (e) => {
  const st = vibePreviewState();
  if (e && e.payload && e.payload.id === st.id) st.id = 0;
});

/// The tiles as the card draws them: Auto at 50 and 100, then the camera's profiles, then the built-in vibes (#828) grouped by what they are for, each
/// with its line, then the user's own, which are the only ones that can be deleted. A vibe's tile names its place in `vibeList` (the apply and delete
/// buttons read it); an Auto tile its percent (`data-auto`); a profile tile its name (`data-profile`).
function vibeRows() {
  const row = (p, i) => {
    const tip = p.built_in ? p.about : `${settingsGroupNames(p.groups.map((g) => g.toLowerCase()))}${p.matches_look ? " \u00b7 " + VIBE_WORDS.matchesLook : ""}`;
    return (
      `<div class="vibe-row vibe-tile${p.built_in ? " vibe-builtin" : ""}">${vibePreviewHtml(`${p.built_in ? "b" : "v"}:${p.name}`)}<span class="vibe-name" title="${esc(tip)}">${esc(p.name)}${p.matches_look && !p.built_in ? ' <span class="vibe-tag">\u2248</span>' : ""}${p.built_in ? `<small class="vibe-about">${esc(p.about)}</small>` : ""}</span>` +
      `<button type="button" class="btn" data-apply="${i}" title="${esc(VIBE_WORDS.applyTitle(p.name))}">${esc(VIBE_WORDS.apply)}</button>` +
      (p.built_in ? "" : `<button type="button" class="link" data-del="${i}">${esc(VIBE_WORDS.del)}</button>`) +
      `</div>`
    );
  };
  const built = vibeList.map((p, i) => [p, i]).filter(([p]) => p.built_in);
  const own = vibeList.map((p, i) => [p, i]).filter(([p]) => !p.built_in);
  let html = `<h4 class="vibe-head">${esc(AUTO_WORDS.name)}</h4><div class="vibe-tiles">`;
  for (const share of [50, 100]) {
    html += `<div class="vibe-row vibe-tile">${vibePreviewHtml(`a:${share}`)}<span class="vibe-name">${esc(AUTO_WORDS.name)} ${share}%</span><button type="button" class="btn" data-auto="${share}"${autoOffered() ? "" : ` disabled title="${esc(AUTO_WORDS.rawOnly)}"`}>${esc(VIBE_WORDS.apply)}</button></div>`;
  }
  html += `</div>`;
  if ((availableProfiles || []).length) {
    html += `<h4 class="vibe-head">Colour profiles</h4><div class="vibe-tiles">`;
    for (const n of availableProfiles) {
      html += `<div class="vibe-row vibe-tile${n === currentProfile ? " vibe-current" : ""}">${vibePreviewHtml(`p:${n}`)}<span class="vibe-name">${esc(n)}</span><button type="button" class="btn" data-profile="${esc(n)}">${esc(VIBE_WORDS.apply)}</button></div>`;
    }
    html += `</div>`;
  }
  if (built.length) {
    html += `<h4 class="vibe-head">${esc(VIBE_WORDS.builtIn)}</h4>`;
    let group = null;
    for (const [p, i] of built) {
      if (p.group !== group) {
        if (group !== null) html += `</div>`;
        group = p.group;
        html += `<div class="vibe-group">${esc(group)}</div><div class="vibe-tiles">`;
      }
      html += row(p, i);
    }
    html += `</div>`;
  }
  html += `<h4 class="vibe-head">${esc(VIBE_WORDS.yours)}</h4>`;
  html += own.length ? `<div class="vibe-tiles">${own.map(([p, i]) => row(p, i)).join("")}</div>` : `<p>${esc(VIBE_WORDS.none)}</p>`;
  return html;
}

/// Draw the list in the open card.
function paintVibeCard() {
  const host = document.getElementById("vibe-list");
  if (!host) return;
  host.innerHTML = vibeRows();
  host.querySelectorAll("[data-apply]").forEach((b) => {
    b.onclick = async () => {
      const done = await applyVibe(vibeList[+b.dataset.apply].name, vibeTargetPaths());
      if (done && host.closest(".vibe-apply")) closeVibeCard();
    };
  });
  host.querySelectorAll("[data-auto]").forEach((b) => {
    b.onclick = async () => {
      const done = await autoRun(vibeTargetPaths(), vibePooled, "look-browser", +b.dataset.auto);
      if (done && host.closest(".vibe-apply")) closeVibeCard();
    };
  });
  host.querySelectorAll("[data-profile]").forEach((b) => {
    b.onclick = async () => {
      await setProfile(b.dataset.profile);
      if (host.closest(".vibe-apply")) closeVibeCard();
    };
  });
  // a click on the picture or the name is a click on the button
  host.querySelectorAll(".vibe-tile .vibe-prev, .vibe-tile .vibe-name").forEach((el) => {
    el.onclick = () => el.closest(".vibe-tile").querySelector("button.btn").click();
  });
  host.querySelectorAll("[data-del]").forEach((b) => {
    b.onclick = () => deleteVibe(vibeList[+b.dataset.del].name);
  });
}

if (window.Bus) {
  window.Bus.on("develop.vibes.changed", () => loadVibes());
}
loadVibes();
