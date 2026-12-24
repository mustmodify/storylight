// Copy and paste Develop settings (#647). "Copy settings" in Develop opens a small card of setting groups; the
// values of the chosen groups, as Develop shows them, are kept. "Paste settings" puts them on the photos of the
// selected stacks, on the selected photos in an open stack, or on the photo open in Develop: ONE develop.set request
// with `paths`, so one paste is one step in the library history (Ctrl+Z undoes all of it).
//
// The groups are the backend's (mutations/develop.rs GROUPS); every Develop setting is in exactly one. Geometry
// (the crop, straighten, turns, flips) is not on unless it is ticked: the same crop on another photo is rarely wanted.
// Claude does the same through the develop_set tool (copy_from, groups, filenames).

const SETTINGS_GROUPS = [
  { id: "light", name: "Light", on: true, keys: ["exposure", "contrast", "highlights", "shadows", "whites", "blacks", "curve_highlights", "curve_lights", "curve_darks", "curve_shadows"] },
  { id: "colour", name: "Color", on: true, keys: ["temp", "tint", "vibrance", "saturation", "profile"] },
  { id: "hsl", name: "Color mixer", on: true, keys: ["hsl_hue_red", "hsl_hue_orange", "hsl_hue_yellow", "hsl_hue_green", "hsl_hue_aqua", "hsl_hue_blue", "hsl_hue_purple", "hsl_hue_magenta", "hsl_sat_red", "hsl_sat_orange", "hsl_sat_yellow", "hsl_sat_green", "hsl_sat_aqua", "hsl_sat_blue", "hsl_sat_purple", "hsl_sat_magenta", "hsl_lum_red", "hsl_lum_orange", "hsl_lum_yellow", "hsl_lum_green", "hsl_lum_aqua", "hsl_lum_blue", "hsl_lum_purple", "hsl_lum_magenta"] },
  { id: "grading", name: "Color grading", on: true, keys: ["grading_shadows_hue", "grading_shadows_sat", "grading_shadows_lum", "grading_midtones_hue", "grading_midtones_sat", "grading_midtones_lum", "grading_highlights_hue", "grading_highlights_sat", "grading_highlights_lum", "grading_global_hue", "grading_global_sat", "grading_global_lum", "grading_blending", "grading_balance"] },
  { id: "detail", name: "Detail", on: true, keys: ["sharpen_amount", "sharpen_radius", "sharpen_masking", "noise_luminance", "noise_color"] },
  { id: "effects", name: "Effects", on: true, keys: ["texture", "clarity", "dehaze", "encrisp", "vignette_amount", "vignette_midpoint", "vignette_feather", "vignette_roundness"] },
  { id: "geometry", name: "Geometry", on: false, keys: ["crop_left", "crop_top", "crop_right", "crop_bottom", "straighten", "rotate_quarters", "flip_h", "flip_v", "lens_correction"] },
  // The masks of the photo (#147): whole, as a list; off unless ticked, like the crop.
  { id: "masks", name: "Masks", on: false, keys: ["masks"] },
  // The art filter laid over the settings (#1144).
  { id: "art_filter", name: "Art filter", on: true, keys: ["art_filter"] },
  // The spots Remove has filled (#913): off unless ticked, like the masks. They carry as fractions of the picture; the fill is made again on each photo. A photo of another
  // shape is given none (the backend says which: skipped_spots). A vibe never carries them (a vibe is a look).
  { id: "remove", name: "Remove spots", on: false, keys: ["removals"] },
  // Trained denoise (#933): off unless ticked, like the crop and the masks.
  { id: "trained_denoise", name: "Trained denoise", on: false, keys: ["trained_denoise", "trained_denoise_amount"] },
];

/// What was copied: the photo, the groups, and their values then.
// (settingsClipboard, the copied Develop settings, is data.app.settingsClipboard)

const PASTE_WORDS = {
  copyTitle: "Copy settings",
  copyHelp: "Which settings to copy from this photo:",
  copy: "Copy",
  cancel: "Cancel",
  copied: (groups, name) => `Copied ${groups} from ${name}`,
  nothing: "Nothing to copy: no setting of those groups is set on this photo.",
  paste: "Paste settings",
  pasteTitle: "Paste the copied settings",
  copyButtonTitle: "Copy this photo's settings by group",
  onStacks: (n, photos) => `Paste ${n === 1 ? "onto 1 stack" : `onto ${n} stacks`} (${photos} photo${photos === 1 ? "" : "s"})`,
  onPhotos: (n) => `Paste onto ${n === 1 ? "1 selected photo" : `${n} selected photos`}`,
  pasted: (groups, n) => `Pasted ${groups} on ${n} photo${n === 1 ? "" : "s"}`,
  none: "Copy settings first (in Develop).",
  copyInDevelop: "Open a photo in Develop to copy its settings.",
  nowhere: "Select a stack or some photos to paste onto, or open a photo in Develop.",
  spots: (n) => (n ? `Remove spots (${n})` : "Remove spots"),
  spotsSkipped: (n) => `${n === 1 ? "1 photo was" : `${n} photos were`} not given the spots: ${n === 1 ? "it is" : "they are"} the other way round, or the size is not known yet`,
};

function settingsGroupsOn() {
  let saved = null;
  try {
    saved = JSON.parse(localStorage.getItem("sl.copyGroups") || "null");
  } catch {
    saved = null;
  }
  return SETTINGS_GROUPS.filter((g) => (saved ? saved.includes(g.id) : g.on)).map((g) => g.id);
}

/// The settings of the named groups as Develop shows them now: only the ones that have a value.
function settingsOfGroups(ids, state) {
  const values = {};
  for (const g of SETTINGS_GROUPS.filter((x) => ids.includes(x.id))) {
    for (const k of g.keys) {
      const v = state[k];
      if (v !== undefined && v !== null) values[k] = v;
    }
  }
  return values;
}

function settingsGroupNames(ids) {
  return SETTINGS_GROUPS.filter((g) => ids.includes(g.id)).map((g) => g.name).join(", ");
}

/// The Copy settings and Vibes cards float over Develop, whose photo is a native window that paints above
/// every HTML element, so each holds the photo out of the way while it is open (STYLE.md, "the native viewport")
/// and closes on Esc, on a click away, and when Develop is left (#681). `who` names the overlay for
/// suspendViewportForOverlay; the returned function closes it, whatever closed it.
function cardOverlay(card, who, close) {
  suspendViewportForOverlay(true, who, card);
  const onKey = (e) => {
    // The card takes the Escape that closes it: left to travel on, the window's Back handler would also leave Develop (found when the
    // checks sent their keys at an element, as a real key does, #778).
    if (e.key === "Escape") {
      e.stopPropagation();
      e.preventDefault();
      close();
    }
  };
  const onAway = (e) => {
    if (!card.contains(e.target)) close();
  };
  document.addEventListener("keydown", onKey);
  // (The click that opened the card has already had its pointerdown; it does not close it.)
  document.addEventListener("pointerdown", onAway);
  card._dispose = () => {
    document.removeEventListener("keydown", onKey);
    document.removeEventListener("pointerdown", onAway);
    suspendViewportForOverlay(false, who);
  };
}

/// Remove a card and give the photo back. Safe when it is already gone.
function removeCard(id) {
  const c = document.getElementById(id);
  if (!c) return;
  c.remove();
  if (c._dispose) c._dispose();
}

function closeCopyCard() {
  removeCard("copy-card");
}

/// The card of groups; Copy takes the open photo's values of the ticked ones.
function openCopyCard() {
  closeCopyCard();
  const on = settingsGroupsOn();
  const card = document.createElement("div");
  card.id = "copy-card";
  card.className = "copy-card";
  card.setAttribute("role", "dialog");
  card.innerHTML =
    `<h3>${esc(PASTE_WORDS.copyTitle)}</h3><p>${esc(PASTE_WORDS.copyHelp)}</p>` +
    SETTINGS_GROUPS.map((g) => `<label><input type="checkbox" data-group="${g.id}"${on.includes(g.id) ? " checked" : ""}> ${esc(g.id === "remove" ? PASTE_WORDS.spots((developState.removals || []).length) : g.name)}</label>`).join("") +
    `<div class="copy-actions"><button type="button" class="btn" id="copy-do">${esc(PASTE_WORDS.copy)}</button><button type="button" class="link" id="copy-cancel">${esc(PASTE_WORDS.cancel)}</button></div>`;
  document.body.appendChild(card);
  cardOverlay(card, "copy-card", closeCopyCard);
  document.getElementById("copy-cancel").onclick = closeCopyCard;
  document.getElementById("copy-do").onclick = () => {
    const ids = [...card.querySelectorAll("input[data-group]:checked")].map((i) => i.dataset.group);
    try {
      localStorage.setItem("sl.copyGroups", JSON.stringify(ids));
    } catch {
      /* the choice is just not remembered */
    }
    closeCopyCard();
    copySettings(ids);
  };
}

/// Keep the open photo's values of the groups (Develop's state is what the sliders show).
function copySettings(ids) {
  const values = settingsOfGroups(ids, developState);
  if (!ids.length || !Object.keys(values).length) {
    showKeyHint(PASTE_WORDS.nothing);
    return null;
  }
  const name = currentDevelopPath ? Places.leaf(currentDevelopPath) : "this photo";
  settingsClipboard = { path: currentDevelopPath, name, groups: ids, values };
  showKeyHint(PASTE_WORDS.copied(settingsGroupNames(ids), name));
  updatePasteBar();
  return settingsClipboard;
}

/// One request for all the paths: one paste, one step in the history.
async function pasteSettings(paths) {
  if (!settingsClipboard) {
    showKeyHint(PASTE_WORDS.none);
    return false;
  }
  const targets = [...new Set(paths)].filter(Boolean);
  if (!targets.length) return false;
  try {
    // spots go only to photos of the shape of the one they were made on: the backend needs to know which photo that was (#913)
    const payload = { paths: targets, settings: settingsClipboard.values };
    if (settingsClipboard.values.removals !== undefined && settingsClipboard.path) payload.spots_from = settingsClipboard.path;
    const reply = await Bus.request("develop.set", payload);
    const left = reply && Array.isArray(reply.skipped_spots) ? reply.skipped_spots.length : 0;
    showKeyHint(PASTE_WORDS.pasted(settingsGroupNames(settingsClipboard.groups), targets.length) + (left ? `. ${PASTE_WORDS.spotsSkipped(left)}` : ""));
    return true;
  } catch (err) {
    showKeyHint(String((err && err.message) || err));
    return false;
  }
}

/// Where a paste would go now: the selected photos of the open stack, else the photos of the selected stacks.
function pasteTargets() {
  const drawer = document.querySelector(".stack-loupe:not(.leaving)");
  if (drawer && frameSelection.size) return { kind: "photos", paths: selectedFramePaths() }; // paths, not the Set's file names
  if (selectedGroupings.size) {
    return { kind: "stacks", stacks: stackKeysSelectedNow().size, paths: selectedPhotoPaths() }; // the picked photos shown now (#1042)
  }
  return null;
}

/// The bar at the bottom: shown while something is copied and something is selected.
function updatePasteBar() {
  // Develop's Utilities menu reads the clipboard: Paste settings is off until something is copied (#681).
  if (typeof renderGroupActions === "function") renderGroupActions();
  let bar = document.getElementById("paste-bar");
  const target = settingsClipboard ? pasteTargets() : null;
  if (!target) {
    if (bar) bar.remove();
    return;
  }
  if (!bar) {
    bar = document.createElement("div");
    bar.id = "paste-bar";
    bar.className = "paste-bar";
    document.body.appendChild(bar);
  }
  const text = target.kind === "stacks" ? PASTE_WORDS.onStacks(target.stacks, target.paths.length) : PASTE_WORDS.onPhotos(target.paths.length);
  bar.innerHTML = `<span>${esc(settingsGroupNames(settingsClipboard.groups))} from ${esc(settingsClipboard.name)}</span><button type="button" class="btn" id="paste-do" title="${esc(PASTE_WORDS.pasteTitle)}">${esc(text)}</button>`;
  document.getElementById("paste-do").onclick = () => pasteSettings(target.paths);
}

/// Copy settings: in Develop, the open photo's card.
function copySettingsAction() {
  if (onScreen("develop")) openCopyCard();
  else showKeyHint(PASTE_WORDS.copyInDevelop);
}

/// Paste settings: onto the open photo in Develop, else onto the selected photos or stacks.
function pasteSettingsAction() {
  if (onScreen("develop")) return pasteSettings(currentDevelopPath ? [currentDevelopPath] : []);
  const target = pasteTargets();
  if (target) return pasteSettings(target.paths);
  showKeyHint(settingsClipboard ? PASTE_WORDS.nowhere : PASTE_WORDS.none);
  return false;
}

// The keys are the keymap's (Settings > Keyboard rebinds them); the palette reaches the same code through the
// commands' facts (develop.copy.open, develop.paste.run publish them).
window.addEventListener("keydown", (e) => {
  if (e.target.tagName === "TEXTAREA" || (e.target.tagName === "INPUT" && e.target.type !== "range")) return;
  const act = keyAction(e);
  if (act === "copySettings") {
    e.preventDefault();
    copySettingsAction();
  } else if (act === "pasteSettings") {
    e.preventDefault();
    pasteSettingsAction();
  }
});
if (window.Bus) {
  window.Bus.on("develop.copy.requested", () => copySettingsAction());
  window.Bus.on("develop.paste.requested", () => pasteSettingsAction());
}
