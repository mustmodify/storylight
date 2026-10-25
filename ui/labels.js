// Color labels (#111). Red, yellow, green, blue and purple, as in Lightroom: keys 6 to 9 on the first four (the keymap's
// `red` ... `blue`; Settings > Keyboard rebinds them), purple and "clear" from the palette. A key acts on what P / X / U act
// on, in the drawer, on the grid, in Develop and in full-view; the same key again clears the label. A label shows as a
// coloured edge on the photo's tile. The catalog keeps them (`photo.label.set`, undoable like a flag) and the sidecar
// carries them as `xmp:Label`.

/// pathKey -> "red" | "yellow" | "green" | "blue" | "purple" (no entry: no label).
const labelMap = SL.labelProxy; // data.photos[key].label in the store; this is the old object as a view over it

const LABEL_WORDS = ["red", "yellow", "green", "blue", "purple"];

/// The colour word a keymap action stands for, or null for any other action.
function labelWordOf(act) {
  return LABEL_WORDS.includes(act) ? act : null;
}

const labelOf = (path) => labelMap[pathKey(path)] || null;

/// Read a folder's labels once (when a collection opens, or for a photo outside the open one).
function loadLabels(dir, here) {
  return invoke("library_labels", { dir })
    .then((m) => {
      if (here && !here()) return;
      SL.dispatch({ type: "fact/labels.loaded", labels: m || {}, replace: !!here });
      paintLabels();
    })
    .catch(() => {});
}

/// What pressing `word` does on these photos: clear the label when they all carry it already, else set it.
function labelToggled(paths, word) {
  return paths.length && paths.every((p) => labelOf(p) === word) ? null : word;
}

function labelSnapshot(paths) {
  return new Map(paths.map((p) => [pathKey(p), labelMap[pathKey(p)]]));
}

/// Set (or clear, with null) the label on these photos: painted at once, sent as one request, put back if it fails.
function sendLabel(paths, word, what = "label set") {
  if (!paths.length) return;
  const was = labelSnapshot(paths);
  for (const p of paths) {
    if (word) labelMap[pathKey(p)] = word;
    else delete labelMap[pathKey(p)];
  }
  paintLabels();
  slog(`color label ${word || "clear"}: ${paths.length} photo${paths.length === 1 ? "" : "s"}`);
  Bus.request("photo.label.set", { paths, label: word }).catch((e) => {
    for (const [k, v] of was) {
      if (labelMap[k] !== (word || undefined)) continue; // a later press owns it now
      if (v === undefined) delete labelMap[k];
      else labelMap[k] = v;
    }
    paintLabels();
    slog(`${what} failed, labels put back: ${e}`, "error");
  });
}

/// The drawer's targets: the frame selection, else the focused frame (what applyFlag acts on).
function drawerLabelPaths() {
  const files = frameSelection.size ? [...frameSelection] : focusFile ? [focusFile] : [];
  if (!files.length) return [];
  const everyFrame = openLoupeG ? openLoupeG.frames : loupeFrames;
  const byFile = new Map(everyFrame.map((f) => [f.filename, f.path]));
  return withBracketMates(files).map((f) => byFile.get(f)).filter(Boolean);
}

function applyLabel(word) {
  const paths = drawerLabelPaths();
  sendLabel(paths, labelToggled(paths, word), "label set");
}

/// The grid's targets: every frame of the selected stacks and singles.
function gridLabelPaths() {
  const byKey = new Map(groupings.map((g) => [g.key, g]));
  const paths = [];
  for (const k of selectedGroupings) {
    const g = byKey.get(k);
    if (g) for (const f of g.frames) paths.push(f.path);
  }
  return paths;
}

function applyGridLabel(word) {
  const paths = gridLabelPaths();
  sendLabel(paths, labelToggled(paths, word), "grid label set");
}

/// Draw the labels: a coloured edge on each drawer frame, and on each grid tile whose frames all carry the same one.
function paintLabels() {
  document.querySelectorAll(".stack-loupe .frame-grid figure[data-path]").forEach((fig) => {
    const w = labelOf(fig.dataset.path);
    if (w) fig.dataset.label = w;
    else delete fig.dataset.label;
  });
  const byKey = new Map(groupings.map((g) => [g.key, g]));
  document.querySelectorAll("#library-body .grouping").forEach((n) => {
    const g = byKey.get(n.dataset.key);
    const stack = n.querySelector(".stack");
    if (!g || !stack) return;
    const words = new Set(g.frames.map((f) => labelOf(f.path)));
    const only = words.size === 1 ? [...words][0] : null;
    if (only) stack.dataset.label = only;
    else delete stack.dataset.label;
  });
  paintDevelopLabel();
  if (typeof fullViewPaintLabel === "function") fullViewPaintLabel();
}

/// The Info card's Color label row in Develop.
function paintDevelopLabel() {
  const el = document.getElementById("info-label");
  if (el && typeof currentDevelopPath === "string" && currentDevelopPath) el.textContent = labelOf(currentDevelopPath) || "none";
}

// The names of the five labels (#665), in Settings > Culling. The colours are fixed (they are Lightroom's words); the name is the
// user's, and goes to each labelled photo's sidecar as xmp:Label. One label.name.set request per change, one undo step; a refusal
// (empty, another label's name, too long) is shown in words and the field goes back to the name the label has.
function labelNameRows() {
  return Array.from(document.querySelectorAll("#label-names .label-name-row"));
}

function showLabelNameError(text) {
  const el = document.getElementById("label-names-error");
  if (!el) return;
  el.textContent = text || "";
  el.hidden = !text;
}

/// Draw the five rows from what the catalog has (read once, and again after each rename fact).
function renderLabelNames() {
  const host = document.getElementById("label-names");
  if (!host) return Promise.resolve();
  return invoke("library_label_names")
    .then((labels) => {
      host.textContent = "";
      for (const l of labels || []) {
        const row = document.createElement("div");
        row.className = "label-name-row";
        row.dataset.label = l.color;
        const swatch = document.createElement("span");
        swatch.className = "label-swatch";
        const input = document.createElement("input");
        input.type = "text";
        input.maxLength = 40;
        input.value = l.name;
        input.dataset.color = l.color;
        input.dataset.was = l.name;
        input.setAttribute("aria-label", `Name of the ${l.color} label`);
        input.addEventListener("change", () => renameLabel(input));
        input.addEventListener("keydown", (e) => {
          if (e.key === "Enter") input.blur();
          e.stopPropagation(); // typing a name is not a label key
        });
        row.append(swatch, input);
        host.append(row);
      }
    })
    .catch(() => {});
}

function renameLabel(input) {
  const color = input.dataset.color;
  const name = input.value.trim();
  if (name === input.dataset.was) {
    input.value = input.dataset.was;
    return Promise.resolve();
  }
  showLabelNameError("");
  return Bus.request("label.name.set", { color, name })
    .then((r) => {
      input.dataset.was = (r && r.name) || name;
      input.value = input.dataset.was;
    })
    .catch((e) => {
      input.value = input.dataset.was;
      showLabelNameError(String((e && e.message) || e).replace(/^Error:\s*/, ""));
    });
}

// A rename made by anything else (Claude, an undo, a redo) arrives as a fact and shows at once.
if (window.Bus) window.Bus.on("label.name.changed", (p) => {
  if (!p || !p.color) return;
  const input = document.querySelector(`#label-names input[data-color="${p.color}"]`);
  if (!input) return;
  input.dataset.was = p.name;
  input.value = p.name;
});

// Every label change, whoever made it (this screen, Claude, an undo, a redo) arrives as one photo.label.changed fact.
if (window.Bus) window.Bus.on("photo.label.changed", (p) => {
  if (!p || !p.path) return;
  if (p.label) labelMap[pathKey(p.path)] = p.label;
  else delete labelMap[pathKey(p.path)];
  paintLabels();
});

// Develop: the keys act on the photo that is open.
window.addEventListener("keydown", (e) => {
  if (!onScreen("develop") || !currentDevelopPath) return;
  if (e.target.matches("input, textarea") || e.ctrlKey || e.metaKey || e.altKey) return;
  const word = labelWordOf(keyAction(e));
  if (!word) return;
  e.preventDefault();
  sendLabel([currentDevelopPath], labelToggled([currentDevelopPath], word), "label set in Develop");
});
