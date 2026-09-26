// Masks in Develop (#147, #149; docs/design/masking.md, editing-requirements.md section 3). A mask is a
// selection (here: components that pick a range of the picture's brightness, each added, subtracted or
// intersected, each invertible), an Amount, and local sliders that are ADDED to the global ones, weighted by
// how much each pixel is selected. The masks ride in the photo's edit (`developState.masks`, saved with it,
// one undo step per change), so a render, the histogram and an export all see them.
//
// This file is the Masks tab: the list of masks, each with its range sliders and its local sliders, a
// "Show" button that draws the mask red over the photo while it is being set up (view state, the backend's
// set_mask_overlay), and Add. Claude edits the same field through develop_set (settings: { masks: [...] }).
//
// developState.masks is only ever REPLACED, never edited in place: the undo snapshot is a shallow copy of
// developState, and it must keep the masks as they were.

const MASK_MAX = 8; // the backend's limit (pipeline masks.rs MAX_MASKS)

/// The local sliders a mask carries, in the global sliders' units.
const MASK_LOCALS = [
  { k: "exposure", label: "Exposure", min: -5, max: 5, step: 0.01, fmt: (v) => `${v > 0 ? "+" : ""}${v.toFixed(2)}` },
  { k: "contrast", label: "Contrast", min: -100, max: 100, step: 1 },
  { k: "highlights", label: "Highlights", min: -100, max: 100, step: 1 },
  { k: "shadows", label: "Shadows", min: -100, max: 100, step: 1 },
  { k: "whites", label: "Whites", min: -100, max: 100, step: 1 },
  { k: "blacks", label: "Blacks", min: -100, max: 100, step: 1 },
  { k: "temp", label: "Temp", min: -100, max: 100, step: 1 },
  { k: "tint", label: "Tint", min: -100, max: 100, step: 1 },
  { k: "saturation", label: "Saturation", min: -100, max: 100, step: 1 },
  { k: "vibrance", label: "Vibrance", min: -100, max: 100, step: 1 },
  { k: "texture", label: "Texture", min: -100, max: 100, step: 1 },
  { k: "clarity", label: "Clarity", min: -100, max: 100, step: 1 },
];

/// A luminance component's range sliders, in percent of the brightness range.
const MASK_RANGE = [
  { k: "lo", label: "From", tip: "where the selection starts (percent of the brightness range)" },
  { k: "lo_feather", label: "Soft edge below", tip: "how far below that it eases off" },
  { k: "hi", label: "To", tip: "where the selection ends" },
  { k: "hi_feather", label: "Soft edge above", tip: "how far above that it eases off" },
];

/// What a double click sets a slider back to (the local sliders: 0).
const MASK_DEFS = { amount: 100, lo: 50, lo_feather: 10, hi: 100, hi_feather: 0 };

const MASK_OPS = [
  { id: "add", label: "Add" },
  { id: "subtract", label: "Subtract" },
  { id: "intersect", label: "Intersect" },
];

const MASK_WORDS = {
  add: "Add a brightness range",
  addTip: "A mask that picks the highlights, the shadows or any band of brightness, with its own sliders",
  none: "No masks. Add one to change part of the picture by how bright it is.",
  show: "Show",
  hide: "Hide",
  showTip: "Draw what this mask selects in red over the photo",
  del: "Delete",
  invert: "Invert",
  invertTip: "select everything this does not",
  amount: "Amount",
  full: "Limit reached: a photo has at most 8 masks.",
  range: "Brightness range",
  adjust: "Adjustments",
};

/// The mask drawn red now, counting from 1 (0 = none). View state.
let maskOverlay = 0;
let maskDragSnapshot = null;

const maskId = () => `m${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
const cloneMask = (m) => JSON.parse(JSON.stringify(m));

/// A new mask: the highlights (the top half of the brightness range, with a soft edge), nothing adjusted yet.
function newLuminanceMask(n) {
  return {
    id: maskId(),
    name: `Mask ${n}`,
    invert: false,
    amount: 100,
    components: [{ op: "add", invert: false, kind: "luminance", lo: 50, lo_feather: 10, hi: 100, hi_feather: 0 }],
    local: Object.fromEntries(MASK_LOCALS.map((r) => [r.k, 0])),
  };
}

/// Draw mask `which` (1-based; 0 = none) red over the photo.
function setMaskOverlay(which) {
  maskOverlay = which;
  invoke("set_mask_overlay", { which }).catch(() => {});
  document.querySelectorAll("[data-mask-show]").forEach((b) => {
    const on = +b.dataset.maskShow + 1 === maskOverlay;
    b.classList.toggle("on", on);
    b.textContent = on ? MASK_WORDS.hide : MASK_WORDS.show;
  });
}

/// The overlay is for setting a mask up: it goes when the tab or the photo does.
function maskOverlayOff() {
  if (maskOverlay) setMaskOverlay(0);
}

/// Replace the masks (one undo step, saved, drawn). `before` is the state to undo to.
function replaceMasks(next, before) {
  commitUndoSnapshot(before || { ...developState });
  developState.masks = next;
  pushDevelop();
  saveDevelop();
}

/// Change one mask by `edit` (a function from the mask to its replacement) without an undo step of its own:
/// the caller commits the gesture (a slider drag is one step, however many `input` events).
function editMask(index, edit) {
  developState.masks = developState.masks.map((m, i) => (i === index ? edit(m) : m));
  pushDevelop();
}

const maskFmt = (row, v) => (row.fmt ? row.fmt(v) : `${v > 0 && row.min < 0 ? "+" : ""}${Math.round(v)}`);

function maskSliderHtml(attr, key, label, tip, value, min, max, step, fmt) {
  return `<div class="control" title="${esc(tip || label)}"><label><span>${esc(label)}</span><output data-mout="${attr}:${key}">${esc(fmt(value))}</output></label>` +
    `<input type="range" data-${attr}="${key}" min="${min}" max="${max}" step="${step}" value="${value}" data-def="${MASK_DEFS[key] != null ? MASK_DEFS[key] : 0}"></div>`;
}

function maskHtml(m, i) {
  const comp = m.components[0] || { op: "add", invert: false, lo: 0, lo_feather: 0, hi: 100, hi_feather: 0 };
  const range = MASK_RANGE.map((r) => maskSliderHtml("ck", r.k, r.label, r.tip, comp[r.k], 0, 100, 1, (v) => `${Math.round(v)}`)).join("");
  const locals = MASK_LOCALS.map((r) => maskSliderHtml("lk", r.k, r.label, r.label, m.local[r.k] || 0, r.min, r.max, r.step, (v) => maskFmt(r, v))).join("");
  const on = i + 1 === maskOverlay;
  return `<section class="dev-section mask-card" data-mask="${i}">
    <div class="dev-section-head mask-head">
      <input type="text" class="mask-name" data-mk="name" value="${esc(m.name)}" maxlength="40" aria-label="Mask name">
      <button type="button" class="link mask-show${on ? " on" : ""}" data-mask-show="${i}" title="${esc(MASK_WORDS.showTip)}">${on ? MASK_WORDS.hide : MASK_WORDS.show}</button>
      <button type="button" class="link" data-mask-del="${i}">${MASK_WORDS.del}</button>
    </div>
    <div class="dev-section-body">
      <div class="mask-line">
        <label title="${esc(MASK_WORDS.invertTip)}"><input type="checkbox" data-mk="invert"${m.invert ? " checked" : ""}> ${MASK_WORDS.invert}</label>
      </div>
      ${maskSliderHtml("mk", "amount", MASK_WORDS.amount, "how strongly the mask applies", m.amount, 0, 100, 1, (v) => `${Math.round(v)}`)}
      <div class="dev-note">${MASK_WORDS.range}</div>
      <div class="mask-line">
        <select data-ck="op" aria-label="How this joins the mask">${MASK_OPS.map((o) => `<option value="${o.id}"${comp.op === o.id ? " selected" : ""}>${o.label}</option>`).join("")}</select>
        <label title="${esc(MASK_WORDS.invertTip)}"><input type="checkbox" data-ck="invert"${comp.invert ? " checked" : ""}> ${MASK_WORDS.invert}</label>
      </div>
      ${range}
      <div class="dev-note">${MASK_WORDS.adjust}</div>
      ${locals}
    </div>
  </section>`;
}

/// Draw the Masks tab into `host`.
function renderMasksPanel(host) {
  const masks = developState.masks || [];
  host.innerHTML =
    `<div class="mask-bar"><button type="button" class="btn" id="mask-add" title="${esc(MASK_WORDS.addTip)}"${masks.length >= MASK_MAX ? " disabled" : ""}>${MASK_WORDS.add}</button></div>` +
    (masks.length ? masks.map(maskHtml).join("") : `<div class="dev-note">${MASK_WORDS.none}</div>`);
  wireMasksPanel(host);
}

function wireMasksPanel(host) {
  const add = host.querySelector("#mask-add");
  if (add) {
    add.onclick = () => {
      const masks = developState.masks || [];
      if (masks.length >= MASK_MAX) return showKeyHint(MASK_WORDS.full);
      replaceMasks([...masks, newLuminanceMask(masks.length + 1)]);
      renderMasksPanel(host);
    };
  }
  host.querySelectorAll("[data-mask-show]").forEach((b) => {
    b.onclick = () => setMaskOverlay(+b.dataset.maskShow + 1 === maskOverlay ? 0 : +b.dataset.maskShow + 1);
  });
  host.querySelectorAll("[data-mask-del]").forEach((b) => {
    b.onclick = () => {
      const i = +b.dataset.maskDel;
      if (maskOverlay === i + 1) setMaskOverlay(0);
      else if (maskOverlay > i + 1) setMaskOverlay(maskOverlay - 1);
      replaceMasks(developState.masks.filter((_, k) => k !== i));
      renderMasksPanel(host);
    };
  });
  host.querySelectorAll(".mask-card").forEach((card) => {
    const i = +card.dataset.mask;
    // Sliders: live while dragging, one undo step per drag.
    card.querySelectorAll("input[type=range]").forEach((sl) => {
      const set = (v) => {
        if (sl.dataset.mk) return (m) => ({ ...m, [sl.dataset.mk]: v });
        if (sl.dataset.ck) return (m) => ({ ...m, components: m.components.map((c, k) => (k === 0 ? { ...c, [sl.dataset.ck]: v } : c)) });
        return (m) => ({ ...m, local: { ...m.local, [sl.dataset.lk]: v } });
      };
      sl.addEventListener("input", () => {
        if (maskDragSnapshot === null) maskDragSnapshot = { ...developState };
        const v = parseFloat(sl.value);
        editMask(i, set(v));
        const key = sl.dataset.mk ? `mk:${sl.dataset.mk}` : sl.dataset.ck ? `ck:${sl.dataset.ck}` : `lk:${sl.dataset.lk}`;
        const out = card.querySelector(`[data-mout="${key}"]`);
        const row = MASK_LOCALS.find((r) => r.k === sl.dataset.lk);
        if (out) out.textContent = row ? maskFmt(row, v) : `${Math.round(v)}`;
      });
      sl.addEventListener("change", () => {
        commitUndoSnapshot(maskDragSnapshot);
        maskDragSnapshot = null;
        saveDevelop();
      });
      sl.addEventListener("dblclick", () => {
        const v = parseFloat(sl.dataset.def);
        commitUndoSnapshot({ ...developState });
        sl.value = v;
        editMask(i, set(v));
        const key = sl.dataset.mk ? `mk:${sl.dataset.mk}` : sl.dataset.ck ? `ck:${sl.dataset.ck}` : `lk:${sl.dataset.lk}`;
        const out = card.querySelector(`[data-mout="${key}"]`);
        const row = MASK_LOCALS.find((r) => r.k === sl.dataset.lk);
        if (out) out.textContent = row ? maskFmt(row, v) : `${Math.round(v)}`;
        saveDevelop();
      });
    });
    // The name, the invert boxes and the join are single changes.
    card.querySelectorAll("[data-mk=name], [data-mk=invert], input[data-ck=invert], select[data-ck=op]").forEach((el) => {
      el.addEventListener("change", () => {
        const before = { ...developState };
        if (el.dataset.mk === "name") editMask(i, (m) => ({ ...m, name: el.value.trim() || m.name }));
        else if (el.dataset.mk === "invert") editMask(i, (m) => ({ ...m, invert: el.checked }));
        else if (el.dataset.ck === "invert") editMask(i, (m) => ({ ...m, components: m.components.map((c, k) => (k === 0 ? { ...c, invert: el.checked } : c)) }));
        else editMask(i, (m) => ({ ...m, components: m.components.map((c, k) => (k === 0 ? { ...c, op: el.value } : c)) }));
        commitUndoSnapshot(before);
        saveDevelop();
      });
      if (el.dataset.mk === "name") el.addEventListener("keydown", (e) => e.stopPropagation()); // typing a name is not a shortcut
    });
  });
}
