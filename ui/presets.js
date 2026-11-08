// Presets (#649). A preset is a named look: the values of chosen setting groups (the same groups Copy
// settings works by, ui/paste.js, #647), kept in the catalog. Develop's Utilities menu (ui/develop.js, #681) has
// "Save as preset..." (a card that saves the open photo's settings under a name) and "Apply preset..." (a short list,
// with Delete until that moves to Settings, #674). Applying one
// is ONE develop.preset.run request with every path, so a stack, a selection or a single photo is one step in the
// library history (Ctrl+Z undoes all of it). The palette applies one by name: /preset . warm.
//
// The presets themselves live in Rust (mutations/preset.rs), so Claude (develop_preset_list, develop_preset_set, develop_preset_run) and
// this screen see the same ones. Saving from the screen sends the values the sliders show.

/// The presets, as the backend last said: [{ name, groups, settings }], sorted by name.
// (presetList is data.app.presetList)
/// The apply options of the open card (#685): how much of a matched look (0-100), and one set of values for all.
// (presetStrength is view.prefs.presetStrength)
// (presetPooled is view.prefs.presetPooled)

const PRESET_WORDS = {
  button: "Presets",
  buttonTitle: "Save the settings of this photo as a preset, or apply one",
  title: "Presets",
  none: "No presets yet. Save the settings of this photo below.",
  apply: "Apply",
  applyTitle: (name) => `Apply "${name}" to the photo open or the photos selected`,
  del: "Delete",
  saveHelp: "Save this photo's settings as:",
  namePlaceholder: "Preset name",
  save: "Save",
  close: "Close",
  needName: "Give the preset a name.",
  needGroup: "Tick a group to keep.",
  saved: (name) => `Saved the preset ${name}`,
  strength: "Strength",
  strengthTitle: "How much of the look to apply (presets that match a look)",
  pooled: "Same values for all photos",
  pooledTitle: "Solve each photo, then give all of them the middle values (a burst or stack that must not flicker)",
  matchesLook: "matches the look",
  applying: (name, n) => `Applying ${name} to ${n} photos (see Tasks)`,
  applied: (name, n) => `Applied ${name} to ${n} photo${n === 1 ? "" : "s"}`,
  nowhere: "Open a photo in Develop, or select a stack or some photos, to apply a preset to.",
  openInDevelop: "Open a photo in Develop to save its settings as a preset.",
  deleted: (name) => `Deleted the preset ${name}`,
};

const AUTO_WORDS = {
  name: "Auto fix",
  nowhere: "Open a photo in Develop, or select a stack or some photos, to run Auto fix on.",
  running: (n) => `Auto fix on ${n} photos (see Tasks)`,
  done: (n) => `Auto fix set the sliders on ${n} photo${n === 1 ? "" : "s"}`,
  nothing: "Nothing chosen in Auto",
  strength: "Strength",
  strengthTitle: "How much of what Auto fix proposes goes on the sliders (100% is all of it). Raise or lower it afterwards with Auto fix strength in Develop.",
};

/// How much of its proposal Auto fix puts on the sliders (percent). One value for the stack drawer's Utilities panel and
/// Develop's Utilities row; it is a convenience, so it comes back next time.
// (autoFixStrength is view.prefs.autoFixStrength)
try { autoFixStrength = Math.min(100, Math.max(0, Number(localStorage.getItem("autoFixStrength") ?? 100))); } catch (e) {}
if (!Number.isFinite(autoFixStrength)) autoFixStrength = 100;
function setAutoFixStrength(pct) {
  autoFixStrength = Math.min(100, Math.max(0, Math.round(pct)));
  try { localStorage.setItem("autoFixStrength", String(autoFixStrength)); } catch (e) {}
}

/// Read the presets again from the backend.
async function loadPresets() {
  try {
    const r = await Bus.request("develop.preset.list", {});
    presetList = (r && Array.isArray(r.presets) && r.presets) || [];
  } catch (e) {
    presetList = [];
  }
  paintPresetCard();
  if (typeof renderGroupActions === "function") renderGroupActions(); // Apply preset is off with none saved (#681)
  return presetList;
}

/// Where a preset would go now: the photo open in Develop, else the selected photos or stacks.
function presetTargetPaths() {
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
const AUTO_PARTS_DEFAULT = { exposure: true, tone: true, colour: true, wb: true, texture: true };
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

/// Auto fix on `paths`: with `pooled` one set of values for all of them (a stack), at `autoFixStrength` percent of the
/// proposal. The stack drawer's Auto fix buttons and the Utilities menu both end here.
async function autoRun(paths, pooled = false, source = "button") {
  paths = [...new Set(paths)].filter(Boolean);
  if (!paths.length) {
    showKeyHint(AUTO_WORDS.nowhere);
    return false;
  }
  if (!autoPartsAny()) {
    showKeyHint(AUTO_WORDS.nothing);
    return false;
  }
  // every photo it will change shows the "marked for change" dot until its edit lands (#747): each unmarks as its develop.changed
  // fact arrives (marks.js), and all of them on any ending, so none stays marked after an error, a cancel or an unchanged photo
  markForChange(paths, AUTO_WORDS.name);
  try {
    const req = pooled ? { paths, pooled, source } : { paths, source }; // `source`: where Auto was asked from, for the record (#864)
    if (autoFixStrength < 100) req.strength = autoFixStrength;
    req.parts = { exposure: autoParts.exposure, tone: autoParts.tone, colour: autoParts.colour, wb: autoParts.wb }; // the parts left out keep their sliders; White balance (#739) is off unless a request says it is on
    req.texture = !!autoParts.texture; // Auto Texture is on by default in the backend (2883): an unticked box has to say so
    const r = await Bus.request("develop.auto.run", req);
    if (r && r.task) {
      autoTasks.set(r.task, paths); // a task: the dots go on its task/done or task/error
      showKeyHint(AUTO_WORDS.running(r.photos || paths.length));
      return true;
    }
    unmarkForChange(paths);
    showKeyHint(AUTO_WORDS.done(paths.length));
    return true;
  } catch (err) {
    unmarkForChange(paths);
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
    unmarkForChange(autoTasks.get(payload.id));
    autoTasks.delete(payload.id);
  });
}

/// Apply the preset `name` to `paths`: one request, one step in the history.
async function applyPreset(name, paths) {
  const targets = [...new Set(paths)].filter(Boolean);
  if (!targets.length) {
    showKeyHint(PRESET_WORDS.nowhere);
    return false;
  }
  try {
    const req = { name, paths: targets };
    if (presetStrength !== 100) req.strength = presetStrength;
    if (presetPooled && targets.length > 1) req.pooled = true;
    const r = await Bus.request("develop.preset.run", req);
    if (r && r.task) {
      // A preset that matches a look on many photos solves in the background; the Tasks panel shows it, and its end says the result.
      showKeyHint(PRESET_WORDS.applying(name, r.photos || targets.length));
      return true;
    }
    // A preset that carries a look says how each photo went (#685): "matched 18, copied the values on 6 (different light)".
    showKeyHint(PRESET_WORDS.applied(name, targets.length) + (r && r.line ? `: ${r.line}` : ""));
    return true;
  } catch (err) {
    showKeyHint(String((err && err.message) || err));
    return false;
  }
}

/// Save the open photo's values of the groups `ids`, as the sliders show them, under `name`.
async function savePreset(name, ids) {
  const clean = String(name || "").trim();
  if (!clean) {
    showKeyHint(PRESET_WORDS.needName);
    return false;
  }
  if (!ids.length) {
    showKeyHint(PRESET_WORDS.needGroup);
    return false;
  }
  try {
    // look_from: the photo whose look (colour cast, brightness spread, colour strength) the preset will match (#685).
    await Bus.request("develop.preset.set", { name: clean, groups: ids, settings: settingsOfGroups(ids, developState), look_from: currentDevelopPath || undefined });
    showKeyHint(PRESET_WORDS.saved(clean));
    await loadPresets();
    return true;
  } catch (err) {
    showKeyHint(String((err && err.message) || err));
    return false;
  }
}

async function deletePreset(name) {
  try {
    await Bus.request("develop.preset.remove", { name });
    showKeyHint(PRESET_WORDS.deleted(name));
    await loadPresets();
  } catch (err) {
    showKeyHint(String((err && err.message) || err));
  }
}

function closePresetCard() {
  removeCard("preset-card");
}

/// The card of presets. `mode` "save" is the form that keeps the open photo's settings under a name; "apply" is the
/// short list (a click applies one to the photo and closes the card; Delete stays here until it moves to Settings,
/// #674); "both" is the whole card.
function openPresetCard(mode = "both") {
  closePresetCard();
  const on = settingsGroupsOn();
  const card = document.createElement("div");
  card.id = "preset-card";
  card.className = `copy-card preset-card preset-${mode}`;
  card.setAttribute("role", "dialog");
  const title = mode === "save" ? "Save as preset" : mode === "apply" ? "Apply preset" : PRESET_WORDS.title;
  card.innerHTML =
    `<h3>${esc(title)}</h3>` +
    (mode === "save" ? "" : `<div class="preset-options"><label title="${esc(PRESET_WORDS.strengthTitle)}">${esc(PRESET_WORDS.strength)} <input type="range" id="preset-strength" min="0" max="100" step="5" value="${presetStrength}"> <span id="preset-strength-val">${presetStrength}%</span></label>` +
      `<label title="${esc(PRESET_WORDS.pooledTitle)}"><input type="checkbox" id="preset-pooled"${presetPooled ? " checked" : ""}> ${esc(PRESET_WORDS.pooled)}</label></div><div class="preset-list" id="preset-list"></div>`) +
    (mode === "apply" ? "" : `<p>${esc(PRESET_WORDS.saveHelp)}</p>` +
    `<input type="text" id="preset-name" maxlength="60" placeholder="${esc(PRESET_WORDS.namePlaceholder)}" autocomplete="off">` +
    SETTINGS_GROUPS.map((g) => `<label><input type="checkbox" data-group="${g.id}"${on.includes(g.id) ? " checked" : ""}> ${esc(g.name)}</label>`).join("")) +
    `<div class="copy-actions">${mode === "apply" ? "" : `<button type="button" class="btn" id="preset-save">${esc(PRESET_WORDS.save)}</button>`}<button type="button" class="link" id="preset-close">${esc(PRESET_WORDS.close)}</button></div>`;
  document.body.appendChild(card);
  cardOverlay(card, "preset-card", closePresetCard);
  document.getElementById("preset-close").onclick = closePresetCard;
  const strength = document.getElementById("preset-strength");
  if (strength) {
    strength.oninput = () => {
      presetStrength = +strength.value;
      document.getElementById("preset-strength-val").textContent = `${presetStrength}%`;
    };
    document.getElementById("preset-pooled").onchange = (e) => {
      presetPooled = e.target.checked;
    };
  }
  if (mode === "apply") {
    paintPresetCard();
    return;
  }
  const save = async () => {
    const ids = [...card.querySelectorAll("input[data-group]:checked")].map((i) => i.dataset.group);
    try {
      localStorage.setItem("sl.copyGroups", JSON.stringify(ids));
    } catch {
      /* the choice is just not remembered */
    }
    if (await savePreset(document.getElementById("preset-name").value, ids)) {
      const n = document.getElementById("preset-name");
      if (n) n.value = "";
      if (mode === "save") closePresetCard();
    }
  };
  document.getElementById("preset-save").onclick = save;
  document.getElementById("preset-name").addEventListener("keydown", (e) => {
    e.stopPropagation(); // typing a name is not a shortcut
    if (e.key === "Enter") save();
    else if (e.key === "Escape") closePresetCard();
  });
  paintPresetCard();
}

/// Draw the list in the open card.
function paintPresetCard() {
  const host = document.getElementById("preset-list");
  if (!host) return;
  if (!presetList.length) {
    host.innerHTML = `<p>${esc(PRESET_WORDS.none)}</p>`;
    return;
  }
  host.innerHTML = presetList
    .map(
      (p, i) =>
        `<div class="preset-row"><span class="preset-name" title="${esc(settingsGroupNames(p.groups.map((g) => g.toLowerCase())))}${p.matches_look ? esc(" \u00b7 " + PRESET_WORDS.matchesLook) : ""}">${esc(p.name)}${p.matches_look ? ' <span class="preset-tag">\u2248</span>' : ""}</span>` +
        `<button type="button" class="btn" data-apply="${i}" title="${esc(PRESET_WORDS.applyTitle(p.name))}">${esc(PRESET_WORDS.apply)}</button>` +
        `<button type="button" class="link" data-del="${i}">${esc(PRESET_WORDS.del)}</button></div>`
    )
    .join("");
  host.querySelectorAll("[data-apply]").forEach((b) => {
    b.onclick = async () => {
      const done = await applyPreset(presetList[+b.dataset.apply].name, presetTargetPaths());
      if (done && host.closest(".preset-apply")) closePresetCard();
    };
  });
  host.querySelectorAll("[data-del]").forEach((b) => {
    b.onclick = () => deletePreset(presetList[+b.dataset.del].name);
  });
}

if (window.Bus) {
  window.Bus.on("develop.presets.changed", () => loadPresets());
}
loadPresets();
