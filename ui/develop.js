// Storylight Develop panel — the Basic sliders and friends.
// Loaded after main.js; owns the right-hand panel and the render pump.

// The Develop panel's six groups, in JW's order (2026-08-23), shown as a nav
// directly under the histogram. One group is visible at a time.
//
// Why a nav rather than Lightroom's stack of collapsible panels: at 300 px wide
// the stack means scrolling past three closed headers to reach Blacks, and the
// thing you are actually doing at any moment lives in one group. The cost is
// real and worth naming — you cannot see Light and Color at once, so a change
// in one is judged against the *photo*, not against the other group's sliders.
// If that turns out to be the wrong trade, the sections are unchanged
// underneath and reverting is deleting the filter in `buildDevelopPanel`.
//
// `info` has no sliders: it is the Info card (filename, path back, crop
// diagram), which is why it is a tab rather than something pinned above.
const DEVELOP_TABS = [
  { id: "info", icon: "tabInfo", label: "Info", tip: "Which photo this is" },
  { id: "color", icon: "tabColor", label: "Color", tip: "White balance and how strong the colours are" },
  { id: "shape", icon: "tabShape", label: "Shape", tip: "Crop, rotate, straighten, flip" },
  { id: "light", icon: "tabLight", label: "Light", tip: "Exposure, contrast and the tone curve" },
  { id: "detail", icon: "tabDetail", label: "Detail", tip: "Texture, clarity, haze and sharpening" },
  { id: "masks", icon: "tabMasks", label: "Masks", tip: "Change part of the picture: a selection by brightness, with its own sliders" },
  { id: "remove", icon: "tabRemove", label: "Remove", tip: "Take out dust, a blemish or a wire: click the spot, or brush over it" },
  { id: "other", icon: "tabOther", label: "Other", tip: "Vignette" },
];
const DEV_TAB_KEY = "sl.develop.tab";
// (developTab, where you actually start editing, is view.develop.tab; overridden below)

/// Which group is currently being **held back** from the render, or null.
///
/// JW asked for a button that "makes those changes not visible in the picture
/// so you can see what those changes did" — a per-group before/after. It is a
/// view state, never an edit: the sliders keep their values, nothing is saved,
/// and it makes no undo entry. `effectiveEdit()` is where it actually bites.
///
/// Cleared whenever the group or the photo changes, because a bypass you have
/// forgotten looks exactly like an edit that was lost.
// (bypassTab is view.develop.bypassTab; null when nothing is held back)

/// Lightroom's defaults for a raw: sharpening Amount and colour noise
/// reduction. Must equal DEFAULT_RAW_SHARPEN and DEFAULT_RAW_COLOR_NR in
/// main.rs, which renders with them (`develop_js_raw_sharpening_default_matches`
/// checks). A JPEG/TIFF/PNG gets 0 for both.
const RAW_SHARPEN_DEFAULT = 40;
const RAW_COLOR_NR_DEFAULT = 25;

/// The colour mixer's eight bands and the grading's four wheels: the key part, the name, a swatch colour.
const HSL_BANDS = [["red", "Red", "#e5484d"], ["orange", "Orange", "#f08c3a"], ["yellow", "Yellow", "#e8c93c"], ["green", "Green", "#4caf50"], ["aqua", "Aqua", "#3cc4c4"], ["blue", "Blue", "#4a7bd8"], ["purple", "Purple", "#8e5ad8"], ["magenta", "Magenta", "#d85aa8"]];
const GRADE_WHEELS = [["shadows", "Shadows"], ["midtones", "Midtones"], ["highlights", "Highlights"], ["global", "Global"]];
// (mixerBand, the colour whose sliders show, and gradeWheel, the wheel whose sliders show, are view.prefs.mixerBand and .gradeWheel)

/// Every develop control. `k` is the key sent to the backend; `min/max/def`
/// are UI units; `fmt` renders the readout. Labels favour plain language over
/// Lightroom's jargon (JW: "I never understood Detail"), with the Lightroom
/// name kept as a tooltip so muscle memory still finds it.
const DEVELOP_SECTIONS = [
  {
    tab: "color",
    title: "White balance",
    extras: "wb",
    rows: [
      { k: "temp", label: "Warmth", tip: "Temp — blue ↔ yellow", min: -100, max: 100, def: 0 },
      { k: "tint", label: "Tint", tip: "green ↔ magenta", min: -100, max: 100, def: 0 },
    ],
  },
  {
    // Split out of the old "Presence" section: vibrance and saturation are
    // about colour, while texture/clarity/dehaze are about detail, and the six
    // groups make that split obvious rather than incidental.
    tab: "color",
    title: "Colour strength",
    rows: [
      { k: "vibrance", label: "Vibrance", tip: "boosts the muted colours more than the strong ones", min: -100, max: 100, def: 0 },
      { k: "saturation", label: "Saturation", tip: "all colours equally", min: -100, max: 100, def: 0 },
    ],
  },
  {
    // The colour mixer (#79): eight colour chips, then Hue, Saturation and Luminance for the chosen colour. The 24 rows are all
    // real rows (state, undo, reset, save); only the chosen colour's three are drawn (`shown`). Lightroom's units, -100..100.
    tab: "color",
    title: "Color mixer",
    collapsed: true,
    extras: "mixer",
    shown: (r) => r.band === mixerBand,
    rows: [
      { k: "hsl_hue_red", band: "red", label: "Hue", tip: "shifts every red toward its neighbour", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_sat_red", band: "red", label: "Saturation", tip: "how strong the red is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_lum_red", band: "red", label: "Luminance", tip: "how light the red is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_hue_orange", band: "orange", label: "Hue", tip: "shifts every orange toward its neighbour", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_sat_orange", band: "orange", label: "Saturation", tip: "how strong the orange is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_lum_orange", band: "orange", label: "Luminance", tip: "how light the orange is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_hue_yellow", band: "yellow", label: "Hue", tip: "shifts every yellow toward its neighbour", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_sat_yellow", band: "yellow", label: "Saturation", tip: "how strong the yellow is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_lum_yellow", band: "yellow", label: "Luminance", tip: "how light the yellow is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_hue_green", band: "green", label: "Hue", tip: "shifts every green toward its neighbour", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_sat_green", band: "green", label: "Saturation", tip: "how strong the green is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_lum_green", band: "green", label: "Luminance", tip: "how light the green is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_hue_aqua", band: "aqua", label: "Hue", tip: "shifts every aqua toward its neighbour", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_sat_aqua", band: "aqua", label: "Saturation", tip: "how strong the aqua is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_lum_aqua", band: "aqua", label: "Luminance", tip: "how light the aqua is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_hue_blue", band: "blue", label: "Hue", tip: "shifts every blue toward its neighbour", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_sat_blue", band: "blue", label: "Saturation", tip: "how strong the blue is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_lum_blue", band: "blue", label: "Luminance", tip: "how light the blue is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_hue_purple", band: "purple", label: "Hue", tip: "shifts every purple toward its neighbour", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_sat_purple", band: "purple", label: "Saturation", tip: "how strong the purple is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_lum_purple", band: "purple", label: "Luminance", tip: "how light the purple is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_hue_magenta", band: "magenta", label: "Hue", tip: "shifts every magenta toward its neighbour", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_sat_magenta", band: "magenta", label: "Saturation", tip: "how strong the magenta is", min: -100, max: 100, def: 0, curve: 1 },
      { k: "hsl_lum_magenta", band: "magenta", label: "Luminance", tip: "how light the magenta is", min: -100, max: 100, def: 0, curve: 1 },
    ],
  },
  {
    // Colour grading (#79): a tint for the shadows, the midtones, the highlights, or the whole picture (Global); Blending and Balance shape
    // the ranges. Hue 0..360 on a rainbow track, Saturation 0..100, Luminance -100..100.
    tab: "color",
    title: "Color grading",
    collapsed: true,
    extras: "grading",
    shown: (r) => !r.wheel || r.wheel === gradeWheel,
    rows: [
      { k: "grading_shadows_hue", wheel: "shadows", label: "Hue", tip: "the colour of the shadows tint", min: 0, max: 360, def: 0, curve: 1, ramp: "hue", fmt: (v) => `${Math.round(v)}\u00b0` },
      { k: "grading_shadows_sat", wheel: "shadows", label: "Saturation", tip: "how strong the shadows tint is", min: 0, max: 100, def: 0, curve: 1 },
      { k: "grading_shadows_lum", wheel: "shadows", label: "Luminance", tip: "lighten or darken the shadows", min: -100, max: 100, def: 0, curve: 1 },
      { k: "grading_midtones_hue", wheel: "midtones", label: "Hue", tip: "the colour of the midtones tint", min: 0, max: 360, def: 0, curve: 1, ramp: "hue", fmt: (v) => `${Math.round(v)}\u00b0` },
      { k: "grading_midtones_sat", wheel: "midtones", label: "Saturation", tip: "how strong the midtones tint is", min: 0, max: 100, def: 0, curve: 1 },
      { k: "grading_midtones_lum", wheel: "midtones", label: "Luminance", tip: "lighten or darken the midtones", min: -100, max: 100, def: 0, curve: 1 },
      { k: "grading_highlights_hue", wheel: "highlights", label: "Hue", tip: "the colour of the highlights tint", min: 0, max: 360, def: 0, curve: 1, ramp: "hue", fmt: (v) => `${Math.round(v)}\u00b0` },
      { k: "grading_highlights_sat", wheel: "highlights", label: "Saturation", tip: "how strong the highlights tint is", min: 0, max: 100, def: 0, curve: 1 },
      { k: "grading_highlights_lum", wheel: "highlights", label: "Luminance", tip: "lighten or darken the highlights", min: -100, max: 100, def: 0, curve: 1 },
      { k: "grading_global_hue", wheel: "global", label: "Hue", tip: "the colour of the global tint", min: 0, max: 360, def: 0, curve: 1, ramp: "hue", fmt: (v) => `${Math.round(v)}\u00b0` },
      { k: "grading_global_sat", wheel: "global", label: "Saturation", tip: "how strong the global tint is", min: 0, max: 100, def: 0, curve: 1 },
      { k: "grading_global_lum", wheel: "global", label: "Luminance", tip: "lighten or darken the global", min: -100, max: 100, def: 0, curve: 1 },
      { k: "grading_blending", label: "Blending", tip: "how much the shadows, midtones and highlights overlap", min: 0, max: 100, def: 50, curve: 1 },
      { k: "grading_balance", label: "Balance", tip: "moves the line between shadows and highlights", min: -100, max: 100, def: 0, curve: 1 },
    ],
  },
  {
    tab: "light",
    title: "Light",
    extras: "auto",
    rows: [
      { k: "exposure", label: "Exposure", tip: "overall brightness, in stops", min: -5, max: 5, step: 0.01, def: 0, fmt: (v) => `${v > 0 ? "+" : ""}${v.toFixed(2)}` },
      { k: "contrast", label: "Contrast", min: -100, max: 100, def: 0 },
      { k: "highlights", label: "Highlights", tip: "the brightest areas", min: -100, max: 100, def: 0 },
      { k: "shadows", label: "Shadows", tip: "the darker areas", min: -100, max: 100, def: 0 },
      { k: "whites", label: "Whites", tip: "the white point", min: -100, max: 100, def: 0 },
      { k: "blacks", label: "Blacks", tip: "the black point", min: -100, max: 100, def: 0 },
    ],
  },
  {
    tab: "detail",
    title: "Presence",
    rows: [
      { k: "texture", label: "Texture", tip: "fine detail, edge-level punch; +100 is as strong as Lightroom's +100, above it goes further (to +500)", min: -100, max: 500, def: 0 },
      { k: "clarity", label: "Clarity", tip: "midtone punch", min: -100, max: 100, def: 0 },
      { k: "dehaze", label: "Dehaze", tip: "cut through (or add) haze — one setting for the whole photo", min: -100, max: 100, def: 0 },
      { k: "encrisp", label: "Encrisp", tip: "adaptive dehaze — reads haze density patch by patch instead of applying one setting everywhere", min: -100, max: 100, def: 0 },
    ],
  },
  {
    // Lightroom's Detail panel, in its units. A row with `rawDef` has that
    // default on a raw and 0 on a JPEG, set per photo (setRawDefaults).
    tab: "detail",
    title: "Noise reduction",
    note: "Like sharpening, judge it zoomed in.",
    extrasAfter: "trained",
    // Trained denoise's Amount (#1067) is drawn by trainedExtrasHtml, under its checkbox, and only while the box is ticked; it is a row here so
    // that it is a slider like the others (state, default, saving, undo, reset)
    shown: (r) => r.k !== "trained_denoise_amount",
    rows: [
      { k: "noise_luminance", label: "Luminance", tip: "smooths grain, keeps edges", min: 0, max: 100, def: 0 },
      { k: "noise_color", label: "Color", tip: "evens out coloured speckle, keeps brightness", min: 0, max: 100, def: RAW_COLOR_NR_DEFAULT, rawDef: RAW_COLOR_NR_DEFAULT },
      { k: "trained_denoise_amount", label: "Amount", tip: "how much of the trained model's cleaned picture is mixed in: 0 is the photo as it was, 100 is the cleaned picture alone", min: 0, max: 100, def: 50 },
    ],
  },
  {
    tab: "detail",
    title: "Sharpening",
    note: "Judge sharpening zoomed in — at fit view it barely shows.",
    rows: [
      { k: "sharpen_amount", label: "Amount", tip: "how much edges are crisped", min: 0, max: 150, def: RAW_SHARPEN_DEFAULT, rawDef: RAW_SHARPEN_DEFAULT },
      { k: "sharpen_radius", label: "Radius", tip: "how wide an edge it works on, in pixels", min: 0.5, max: 3, step: 0.1, def: 1, fmt: (v) => v.toFixed(1) },
      { k: "sharpen_masking", label: "Masking", tip: "0 sharpens everything; higher keeps it to edges, off skin, sky and noise", min: 0, max: 100, def: 0 },
    ],
  },
  {
    tab: "light",
    title: "Tone curve",
    collapsed: true,
    rows: [
      { k: "curve_highlights", label: "Highlights", min: -100, max: 100, def: 0 },
      { k: "curve_lights", label: "Lights", min: -100, max: 100, def: 0 },
      { k: "curve_darks", label: "Darks", min: -100, max: 100, def: 0 },
      { k: "curve_shadows", label: "Shadows", min: -100, max: 100, def: 0 },
    ],
  },
  {
    // Geometry. The straighten angle is an ordinary slider; the rest (the crop
    // tool toggle, aspect presets, quarter-turns, flips) are buttons and a
    // select, injected by `renderGeometryExtras` under the `extras` marker
    // because they are not values you scrub.
    tab: "shape",
    title: "Crop & rotate",
    extras: "geometry",
    rows: [
      { k: "straighten", label: "Straighten", tip: "level the horizon — the frame shrinks to stay inside the picture", min: -45, max: 45, step: 0.1, def: 0, fmt: (v) => `${v > 0 ? "+" : ""}${v.toFixed(1)}°` },
    ],
  },
  {
    // "Effects" in Lightroom; a vignette is literally "a story about an
    // instant", and the corner-shading sense shares the root. JW's call.
    tab: "other",
    title: "Vignette",
    rows: [
      { k: "vignette_amount", label: "Shading", tip: "darken (−) or lighten (+) the corners", min: -100, max: 100, def: 0 },
      { k: "vignette_midpoint", label: "Midpoint", tip: "where the shading starts, from the centre outward", min: 0, max: 100, def: 50 },
      { k: "vignette_feather", label: "Softness", min: 0, max: 100, def: 50 },
      { k: "vignette_roundness", label: "Roundness", tip: "boxy ↔ circular", min: -100, max: 100, def: 0 },
    ],
  },
];

// Geometry values that are NOT sliders but still belong to the saved edit, the
// undo history and the reset paths. Kept in `developState` alongside the slider
// keys so every one of those mechanisms picks them up without a special case —
// `DEVELOP_EXTRA_DEFAULTS` is the list `applyDevelop`/`resetDevelop` iterate.
//
// The crop travels as four insets (fraction trimmed off each edge) rather than
// an origin+size rect so that "no crop" is all-zeroes, which is what a stored
// edit written before crop existed deserializes to. See DevelopEdit in main.rs.
const DEVELOP_EXTRA_DEFAULTS = {
  crop_left: 0,
  crop_top: 0,
  crop_right: 0,
  crop_bottom: 0,
  rotate_quarters: 0,
  flip_h: false,
  flip_v: false,
};

/// The sliders whose default depends on the photo (`rawDef`: that on a raw, 0
/// otherwise). Set from the extension as the photo changes (resetDevelop),
/// then from the open reply (noteProfile).
const RAW_DEFAULT_ROWS = DEVELOP_SECTIONS.flatMap((s) => s.rows).filter((r) => r.rawDef != null);

function setRawDefaults(isRaw) {
  RAW_DEFAULT_ROWS.forEach((r) => (r.def = isRaw ? r.rawDef : 0));
}

/// A raw, by its extension — before the open reply can say for sure.
function isRawPath(path) {
  const ext = String(path || "").split(".").pop().toLowerCase();
  return RAW_EXTS.includes(ext);
}

/// The lens profile the open photo's lens has (its name, or null) and whether the correction is on for it now (#688).
/// Set from the open reply; the viewport shows `lensOn`.
// (lensProfile, the photo's lens profile name or null, and lensOn are view.develop.shown: ui/state/page.js)

const developState = SL.editProxy; // data.edit in the store; this is the page's name for it, a view over the store
DEVELOP_SECTIONS.forEach((s) => s.rows.forEach((r) => (developState[r.k] = r.def)));
Object.assign(developState, DEVELOP_EXTRA_DEFAULTS);
// The masks (#147, ui/masks.js): not in DEVELOP_EXTRA_DEFAULTS, which the Shape group's Reset clears. Only
// ever replaced, never edited in place: the undo snapshot is a shallow copy of this object.
developState.masks = [];
// The photo's spots (#913, Remove): the stored edit's `removals`, carried like the masks. Without it the page saved [] over the agent's spots and the
// first slider move told the fills job there were none. Only ever replaced; no slider, no Reset and no Shape group touches it.
developState.removals = [];
// The remembered colour profile (#124). Deliberately NOT in
// DEVELOP_EXTRA_DEFAULTS: everything in there is reset by `applyDevelop` and
// the group Reset, and a profile should survive both — it says which picture
// the sliders are acting on, not what they are set to. Choosing one is one undo
// step (#791, JW's look browser): applyDevelop never touches this key, so the
// undo's `develop.changed` is read by its own handler, which re-decodes with the
// profile the step put back, so the dropdown and the screen agree.
developState.profile = null;
// The photo's own lens-correction choice (#688): null follows the setting "Apply lens corrections to new photos".
// Like the profile it is not in DEVELOP_EXTRA_DEFAULTS: the Shape group's Reset leaves it alone.
developState.lens_correction = null;
// Trained denoise (#933): this photo's raw is cleaned by the trained model, in the background. Not in DEVELOP_EXTRA_DEFAULTS: no group Reset
// switches it off. Off by default; only the checkbox (or a paste of its group) turns it on.
developState.trained_denoise = false;
// What Auto proposed for this photo and the strength it was applied at (#71): `{ proposed: { slider: value }, strength }` or
// null. Not in DEVELOP_EXTRA_DEFAULTS (a group Reset does not run through there); carried back unchanged by every save of
// the edit, replaced by the stored edit on open and on every change to the photo, and cleared by a Reset of a section or
// group that holds one of Auto's sliders.
developState.auto = null;
// The art filter the photo has on (#1144): laid over the sliders where they are drawn; carried back unchanged by every save.
developState.art_filter = null;

// Aspect presets for the crop. `null` = free (drag whatever shape you like);
// "orig" = whatever the photo's own aspect is.
const CROP_ASPECTS = [
  ["Free", ""],
  ["Original", "orig"],
  ["1:1", "1"],
  ["4:5", "0.8"],
  ["5:4", "1.25"],
  ["2:3", "0.6667"],
  ["3:2", "1.5"],
  ["4:3", "1.3333"],
  ["16:9", "1.7778"],
];
// Composition guides drawn inside the crop. Index is what the shader reads
// (bits 3-4 of the geometry flags), so the order here is load-bearing.
const CROP_GUIDES = [["Thirds"], ["Golden"], ["Diagonals"], ["No guide"]];
// (cropGuide is view.develop.cropGuide)

// (cropAspect, the select's current value and not part of the saved edit, is view.develop.cropAspect)
// (cropToolOn is view.develop.cropOn)
// Full-resolution, display-oriented pixel dimensions of the open photo, from
// open_image. The crop readout speaks in output pixels, and the working texture
// is half-res — reporting those would halve the number in each axis.
// (fullDims is data.photos[path].shape: w and h)
// Display aspect (w/h) of the open photo with no user quarter-turn, from
// open_image. Needed to undo the viewport's letterboxing when mapping a pointer
// position into the frame.
// (baseDisplayAspect is data.photos[path].shape.aspect, 1.5 until the open reply says)

// Slider curvature: the DOM <input type="range"> always holds a plain 0..1
// "position" t; posToValue/valueToPos convert to and from the slider's real
// UI-unit value. With gamma>1, position near `def` covers a small slice of
// the value range (fine control for subtle adjustments) and position near
// the ends covers a large slice (coarse -- exact precision out there is
// rarely needed). gamma=1 is the plain linear mapping, unchanged from before
// this existed. A row auto-curves when its default sits at an edge of its
// range (one-sided, e.g. Luminance's 0) or at the centre of a symmetric range
// (e.g. Exposure's 0) -- the two shapes where "fine near the default" makes
// sense. A default anywhere else (Sharpen Amount's 40 of 0..150, Radius's 1 of
// 0.5..3, Color NR's 25 of 0..100) maps linearly across min..max, so the
// default sits at its proportional place and the whole travel reads values.
// `curve: 1` on a row opts out explicitly.
const CURVE_GAMMA = 2.0;
/// The curve of a row centred on its default (Exposure, Contrast and the other
/// +-100 sliders): gentler than a one-sided row's, so the middle half of the
/// travel reaches about +-40 of 100 and the middle three quarters about +-68.
const CENTRED_GAMMA = 1.32;

function clamp01(x) {
  return Math.max(0, Math.min(1, x));
}

/// The default is the middle of the range (Exposure's 0 of -5..5, Spread's 50
/// of 0..100): the slider's own centre is the default.
function isCentred(row) {
  return row.def * 2 === row.min + row.max;
}

function sliderCurve(row) {
  if (row.curve != null) return row.curve;
  if (row.min === -row.max && row.def === 0) return CENTRED_GAMMA;
  return row.def === row.min ? CURVE_GAMMA : 1;
}

function posToValue(row, t) {
  const gamma = sliderCurve(row);
  let raw;
  if (row.def === row.min || row.def === row.max) {
    const dir = row.def === row.min ? 1 : -1;
    raw = row.def + dir * Math.abs(row.max - row.min) * Math.pow(clamp01(t), gamma);
  } else if (isCentred(row)) {
    const s = t * 2 - 1; // -1..1, 0 at `def`
    const half = row.max - row.def;
    raw = row.def + Math.sign(s) * half * Math.pow(Math.abs(s), gamma);
  } else {
    raw = row.min + (row.max - row.min) * clamp01(t);
  }
  const step = row.step || 1;
  return Math.min(row.max, Math.max(row.min, Math.round(raw / step) * step));
}

function valueToPos(row, v) {
  const gamma = sliderCurve(row);
  if (row.def === row.min || row.def === row.max) {
    const dir = row.def === row.min ? 1 : -1;
    const span = Math.abs(row.max - row.min) || 1;
    return Math.pow(clamp01((dir * (v - row.def)) / span), 1 / gamma);
  }
  if (!isCentred(row)) return clamp01((v - row.min) / (row.max - row.min || 1));
  const half = row.max - row.def || 1;
  const s = Math.max(-1, Math.min(1, (v - row.def) / half));
  return (Math.sign(s) * Math.pow(Math.abs(s), 1 / gamma) + 1) / 2;
}

// The colour profile the open photo is rendered with, and what's available for
// its camera. Filled in by every open_image reply.
// (currentProfile is view.develop.shown.profile; availableProfiles is data.profiles[the camera model])

/// Show which profile rendered this photo, and let the user pick another.
///
/// Sits above the sliders because it is not one: it changes the picture the
/// sliders act on, so a slider position means something different under a
/// different profile. Changing it re-decodes — the profile is applied in the
/// demosaic, and the Bayer data is dropped after load — which is why this is a
/// dropdown you commit to rather than something you scrub through.
function renderProfilePicker() {
  const host = $("profile-picker");
  if (!host) return;
  if (!availableProfiles.length) {
    host.innerHTML = "";
    return;
  }
  const opts = availableProfiles
    .map((n) => `<option value="${esc(n)}"${n === currentProfile ? " selected" : ""}>${esc(n)}</option>`)
    .join("");
  host.innerHTML = `
    <label for="profile-select">Colour profile</label>
    <select id="profile-select">${opts}</select>`;
  $("profile-select").onchange = (e) => setProfile(e.target.value);
}

/// Switch the open photo's colour profile to `name` (null: the default). A user's pick is one undo step; `fromHistory` is an undo or redo putting one back,
/// which records nothing.
/// `setProfile.seq` is the last switch asked for: a decode that is not the last is dropped when it lands, so the last one asked wins. Function-held: a request token.
async function setProfile(name, fromHistory = false) {
  if (!currentDevelopPath || (name !== null && name === currentProfile && !fromHistory)) return;
  const path = currentDevelopPath;
  const seq = (setProfile.seq = (setProfile.seq || 0) + 1);
  const before = fromHistory ? null : { ...developState };
  const sel = $("profile-select");
  if (sel) sel.disabled = true;
  try {
    // Re-open with the chosen profile. The stored edit comes back with it and
    // is re-applied, so the sliders keep their positions across the change —
    // only the picture underneath them moves.
    const res = await invoke("open_image", { path, profile: name });
    if (path !== currentDevelopPath || seq !== setProfile.seq) return; // user moved on mid-decode, or asked for another profile since
    noteProfile(res);
    developPictureReady = true; // a first open that failed leaves it false; this one drew
    applyOpenedEdit(res); // this reply carries the whole stored edit
    if (touchedBeforePicture) {
      touchedBeforePicture = false;
      pushDevelop();
    }
    // This open may have overtaken the photo's first one, which then left the
    // stats line on "Decoding…".
    statsEl.textContent =
      `Image: ${res.width}×${res.height} (half-res preview)\nDecode: ${res.decode_ms.toFixed(0)} ms`;
    // Remember the choice (#124). noteProfile has just set this from the
    // STORED edit, which does not know about the pick yet, so it is set after
    // — and saved, or the choice would be lost again on reopen, which is the
    // whole bug. The next open reads it back before decoding.
    developState.profile = name;
    saveDevelop();
    if (before) commitUndoSnapshot(before); // one step: develop.set records the profile as the key that changed
    slog(`colour profile: ${name}`);
    // This open may have overtaken the photo's first one, which then skipped
    // its histogram and the neighbours' edit reads; do them here.
    refreshHistogram("profile");
    if (typeof prefetchNeighbors === "function") prefetchNeighbors();
  } catch (e) {
    if (e === OPEN_SUPERSEDED) return;
    slog(`could not switch profile: ${e}`, "warn");
  } finally {
    const s2 = $("profile-select");
    if (s2) s2.disabled = false;
  }
}

/// Record what an open_image reply says about profiles, and redraw the picker.
// loose: a timer or a request token: bookkeeping for one async job, not state
let profilesAsk = 0; // which noteProfile a late list_profiles answer belongs to

function noteProfile(res) {
  SL.dispatch({ type: "develop.set", path: ["model"], value: res?.camera_model || "" }); // the list below is this camera model's
  currentProfile = res?.profile ?? null;
  availableProfiles = res?.profiles ?? [];
  // The open did not wait for the startup DCP scan (it never should — the
  // default profile's pixels don't need it), so the list may come later. Ask
  // off the open path; a newer photo's open makes the answer stale.
  const ask = ++profilesAsk;
  if (res?.profiles_pending && res.camera_model) {
    Bus.request("camera.profiles.list", { model: res.camera_model })
      .then((r) => r.profiles)
      .then((names) => {
        if (ask !== profilesAsk || !Array.isArray(names)) return;
        availableProfiles = names;
        renderProfilePicker();
      })
      .catch(() => {});
  }
  // The profile REMEMBERED for this photo (#124), which is not the same as the
  // one it just rendered with: `currentProfile` is always set, while this is
  // null until the user has picked one deliberately. Keeping null meaningful
  // is the point — it means "the default profile" (Adobe Standard when it is
  // installed, else the camera's own matrix), so a photo nobody chose a
  // profile for still benefits if that default ever
  // improves. Read from the stored edit on every open so it can never carry
  // the previous photo's choice onto this one.
  developState.profile = res?.edit?.profile ?? null;
  developState.lens_correction = res?.edit?.lens_correction ?? null;
  developState.trained_denoise = res?.edit?.trained_denoise === true;
  changeTrained.on = developState.trained_denoise; // the backend drew this photo with that already
  refreshTrained();
  lensProfile = res?.lens_profile ?? null;
  lensReason = res?.lens_profile_reason ?? null;
  lensKind = res?.lens_profile_kind ?? null;
  lensOn = !!res?.lens_on;
  paintLensRow();
  // The Detail defaults are per photo: Lightroom's for a raw, 0 for a
  // JPEG/TIFF/PNG — the same rule as `per_file` in main.rs, which already
  // rendered with it. resetDevelop guessed from the extension; the reply is
  // the authority. With no stored edit the sliders were reset before the reply
  // arrived, so show the right defaults now.
  setRawDefaults(res?.is_raw !== false);
  if (!res?.edit) {
    RAW_DEFAULT_ROWS.forEach((r) => {
      developState[r.k] = r.def;
      const sl = document.querySelector(`[data-slider="${r.k}"]`);
      if (sl) sl.value = valueToPos(r, r.def);
      const out = document.querySelector(`[data-out="${r.k}"]`);
      if (out) out.textContent = String(r.def);
    });
    updateTabStates();
  }
  if (res?.display_aspect > 0) baseDisplayAspect = res.display_aspect;
  fullDims = res?.full_width > 0 ? { w: res.full_width, h: res.full_height } : null;
  // open_image closes the crop tool on the Rust side (it is view state, not an
  // edit), so mirror it here rather than invoking a redundant set_crop_tool.
  cropToolOn = false;
  cropDrag = null;
  // Likewise zoom: open_image cleared the panes Rust-side.
  resetZoom(false);
  zoomBadgeCheck(); // a new photo is a new percent: the badge shows for its time (#624)
  // A new photo starts with everything in the picture. Carrying a bypass
  // across would silently hide a group of the NEXT photo's stored edit.
  bypassTab = null;
  beforeAll = false; // nor does the next photo open in Before (#1092)
  paintBeforeNote();
  renderGroupActions();
  const cb = $("crop-tool");
  if (cb) cb.classList.remove("on");
  renderProfilePicker();
  // The photo's size arrived: the readout and the Info card's diagram were drawn
  // against the last photo's (#352).
  updateCropReadout();
  updateCropPreview();
}

// ---- geometry -----------------------------------------------------------
// Crop / straighten / quarter-turns / flips. The engine side is documented on
// PipelineParams::effective_crop and display.wgsl; the short version is that the
// crop rect lives in display space (0..1 over the EXIF-oriented photo) and the
// straighten angle rotates the picture *under* it, with Rust shrinking the rect
// so the rotated frame stays inside the image.

function geometryExtrasHtml() {
  const opts = CROP_ASPECTS.map(
    ([label, v]) => `<option value="${v}"${v === cropAspect ? " selected" : ""}>${esc(label)}</option>`
  ).join("");
  return `
    <div class="geo-row">
      <button id="crop-tool" class="geo-btn wide${cropToolOn ? " on" : ""}" title="Show the crop rectangle and drag it on the photo (R)">Crop</button>
      <select id="crop-aspect" title="Lock the crop to a shape">${opts}</select>
    </div>
    <div class="geo-row">
      <select id="crop-guide" title="Composition guide drawn inside the crop">${CROP_GUIDES.map(
        ([label], i) => `<option value="${i}"${i === cropGuide ? " selected" : ""}>${esc(label)}</option>`
      ).join("")}</select>
      <span class="geo-readout" id="crop-readout"></span>
    </div>
    <div class="geo-row">
      <button class="geo-btn" data-geo="ccw" title="Rotate 90° left">⟲</button>
      <button class="geo-btn" data-geo="cw" title="Rotate 90° right">⟳</button>
      <button class="geo-btn" data-geo="fliph" title="Flip left-to-right">⇄</button>
      <button class="geo-btn" data-geo="flipv" title="Flip top-to-bottom">⇅</button>
      <button class="geo-btn" data-geo="reset" title="Undo all cropping and rotation">↺ all</button>
    </div>
    <div class="geo-row lens-row">
      <label title="${esc(lensProfile ? "Correct the distortion, dark corners and colour fringes this lens is known for" : lensLine())}">
        <input type="checkbox" id="lens-correction"${lensOn ? " checked" : ""}${lensBlocked() ? " disabled" : ""}> Lens corrections</label>
      <span class="geo-readout" id="lens-profile">${esc(lensLine())}</span>
    </div>`;
}

/// The crop rect as origin+size in 0..1, from the stored insets.
function cropRect() {
  const l = developState.crop_left, t = developState.crop_top;
  return { x: l, y: t, w: 1 - l - developState.crop_right, h: 1 - t - developState.crop_bottom };
}

function setCropRect(x, y, w, h) {
  // Keep a floor on the size: a zero-extent crop divides by zero downstream,
  // and a crop smaller than this is never what a drag meant.
  w = Math.max(0.03, Math.min(1, w));
  h = Math.max(0.03, Math.min(1, h));
  x = Math.max(0, Math.min(1 - w, x));
  y = Math.max(0, Math.min(1 - h, y));
  developState.crop_left = x;
  developState.crop_top = y;
  developState.crop_right = 1 - x - w;
  developState.crop_bottom = 1 - y - h;
}

/// Display aspect right now — the photo's own, swapped if the user has added an
/// odd number of quarter-turns. Mirrors `Viewport::render`'s rule.
function displayAspect() {
  const odd = ((developState.rotate_quarters % 2) + 2) % 2 === 1;
  return odd ? 1 / baseDisplayAspect : baseDisplayAspect;
}

/// The aspect the crop is locked to, in display-uv terms, or null for free.
/// A preset is a *picture* aspect, so it has to be divided by the display aspect
/// to become a rect in the 0..1-by-0..1 uv square.
function lockedUvAspect() {
  if (!cropAspect) return null;
  const want = cropAspect === "orig" ? displayAspect() : parseFloat(cropAspect);
  if (!isFinite(want) || want <= 0) return null;
  return want / displayAspect();
}

/// Re-fit the crop to the locked aspect, keeping its centre, largest that fits.
function applyCropAspect() {
  const ar = lockedUvAspect();
  if (ar == null) return;
  const r = cropRect();
  const cx = r.x + r.w / 2, cy = r.y + r.h / 2;
  let w = Math.min(1, ar >= 1 ? 1 : ar);
  let h = w / ar;
  if (h > 1) { h = 1; w = h * ar; }
  setCropRect(cx - w / 2, cy - h / 2, w, h);
}

/// A ratio is chosen, and the crop rectangle is not that shape (more than 0.5 % off, in picture units): make it the largest of the ratio that fits,
/// keeping its centre (#1082). Runs wherever the rectangle can disagree with the lock: when the crop tool opens and after a quarter turn with it open
/// (the select's own change does the same through [`applyCropAspect`]). `own` = it is its own undo step; a turn passes false, its step is already open.
/// Nothing happens when the lock is Free or the rectangle already matches, so a drag from a matching rectangle never jumps.
function fitCropToLock(own = true) {
  const ar = lockedUvAspect();
  if (ar == null) return false;
  const r = cropRect();
  if (Math.abs(r.w / r.h / ar - 1) <= 0.005) return false;
  if (own) commitUndoSnapshot({ ...developState });
  applyCropAspect();
  updateCropReadout();
  pushDevelop();
  saveDevelop();
  return true;
}

/// A turn button: the crop, the turns and the flips turn with the picture by the backend's one rule (`develop.rotate.run`, #1164),
/// then it is Develop's own gesture: its undo entry, its render, its save. One turn at a time, so two quick clicks make 180 degrees.
function turnDevelop(way) {
  const path = currentDevelopPath;
  return inTurn(async () => {
    if (path !== currentDevelopPath) return;
    let turned;
    try {
      turned = await window.Bus.request("develop.rotate.run", { edit: { ...developState }, direction: way });
    } catch (e) {
      slog(`rotate: ${e}`, "warn");
      return;
    }
    if (path !== currentDevelopPath) return;
    commitUndoSnapshot({ ...developState });
    Object.assign(developState, turned);
    if (cropToolOn) fitCropToLock(false); // the turned rectangle keeps the ratio (#1082)
    resetZoom();
    pushDevelop();
    saveDevelop();
  });
}

function resetGeometry() {
  Object.assign(developState, DEVELOP_EXTRA_DEFAULTS);
  developState.straighten = 0;
  const sl = document.querySelector('[data-slider="straighten"]');
  const row = DEVELOP_SECTIONS.flatMap((s) => s.rows).find((r) => r.k === "straighten");
  if (sl && row) sl.value = valueToPos(row, 0);
  const out = document.querySelector('[data-out="straighten"]');
  if (out && row) out.textContent = row.fmt(0);
}

// ---- white balance eyedropper (#648) ------------------------------------------
// Click something that should be neutral; the backend reads a small patch there (before any white
// balance, clipped and black pixels left out) and answers the Warmth and Tint that make it grey.
// The click then sets the two sliders as one gesture: one undo step, like moving them.
// (wbEyedropperOn is view.develop.wbOn)

/// Auto's strength (#71): the sliders Auto sets, and the proposal it kept for them.
const AUTO_SLIDERS = ["exposure", "contrast", "highlights", "shadows", "whites", "blacks", "vibrance", "saturation"];
/// Auto WB's two sliders (#739): on a frame the gate took, Temp and Tint belong to Auto too, scaled in mired (so not by `autoApplied`).
const AUTO_WB_SLIDERS = ["temp", "tint"];
const touchesAuto = (rows) => rows.some((r) => AUTO_SLIDERS.includes(r.k) || AUTO_WB_SLIDERS.includes(r.k));

/// One of Auto's sliders from its proposal at `strength` percent: scaled from neutral and rounded as the slider rounds
/// (Exposure to the hundredth, the rest whole, halves away from zero like Rust). `mutations::auto::applied` is its twin;
/// the smoke test checks the two give the same numbers.
function autoApplied(key, proposed, strength) {
  const v = (proposed * strength) / 100;
  const away = (x) => Math.sign(x) * Math.round(Math.abs(x));
  return (key === "exposure" ? away(v * 100) / 100 : away(v)) + 0;
}

/// Has any of Auto's sliders been moved from what the proposal gives at the strength it was applied at?
function autoEdited() {
  const a = developState.auto;
  if (!a || !a.proposed) return false;
  const sliders = Object.entries(a.proposed).filter(([k]) => !AUTO_WB_SLIDERS.includes(k)).some(([k, p]) => autoApplied(k, Number(developState[k]) || 0, 100) !== autoApplied(k, p, a.strength));
  // White balance is compared with the Temp Auto put at its strength (`auto.wb.temp`), and Tint with the 0 it put
  return sliders || (!!a.wb && (Math.abs((Number(developState.temp) || 0) - a.wb.temp) > 0.5 || Math.abs(Number(developState.tint) || 0) > 0.5));
}

function autoExtrasHtml() {
  return `${downloadCardHtml("auto", ["regions"], { name: "Auto Texture", when: "active" })}<div class="dev-auto" id="dev-auto" hidden>
      <div class="dev-auto-note" id="dev-auto-note"></div>
      <div class="dev-auto-shown" id="dev-auto-shown" hidden></div>
    </div>`;
}

/// Show or hide the row and bring it up to date: the strength, and "edited [show auto]" once a slider was moved by hand.
function paintAuto() {
  const row = $("dev-auto");
  if (!row) return;
  const a = developState.auto;
  row.hidden = !a;
  if (!a) return;
  const note = $("dev-auto-note");
  if (autoEdited()) {
    note.innerHTML = `edited <button type="button" class="link" id="dev-auto-show" title="See what Auto proposed (changes nothing)">show auto</button>`;
    $("dev-auto-show").onclick = () => toggleAutoShown();
  } else {
    note.textContent = "";
    $("dev-auto-shown").hidden = true;
  }
}

function toggleAutoShown() {
  const box = $("dev-auto-shown");
  const a = developState.auto;
  if (!box || !a) return;
  if (!box.hidden) {
    box.hidden = true;
    return;
  }
  const label = { exposure: "Exposure", contrast: "Contrast", highlights: "Highlights", shadows: "Shadows", whites: "Whites", blacks: "Blacks", vibrance: "Vibrance", saturation: "Saturation", temp: "Warmth" };
  box.textContent = "Auto proposed: " + [...AUTO_SLIDERS, "temp"].filter((k) => k in a.proposed).map((k) => `${label[k]} ${k === "temp" ? Math.round(a.proposed[k]) : autoApplied(k, a.proposed[k], 100)}`).join(", ");
  box.hidden = false;
}

function wireAuto(host) {
  paintAuto();
  paintDownloadCards();
}

/// The card's one Strength, released after Auto ran on this photo (#1068): the proposal goes on the sliders at that strength, as one undo step; the answer comes
/// back as the photo's changed edit and fills the panel. The same value is the next run's strength.
async function setAutoStrength(pct) {
  if (!currentDevelopPath || !developEditLoaded || !developState.auto) return false;
  flushDevelopSave(); // what is on screen is saved first, so the answer builds on it
  try {
    await Bus.request("develop.auto.strength.set", { paths: [currentDevelopPath], strength: pct, actor: "user" });
    return true;
  } catch (err) {
    slog(`auto strength failed: ${err}`, "warn");
    // seen, not only logged (JW 12-15: the slider "didn't appear to do anything")
    showKeyHint(`Auto strength was not applied: ${String((err && err.message) || err).replace(/^Error: /, "")}`);
    return false;
  }
}

function wbExtrasHtml() {
  return `<div class="geo-row"><button id="wb-eyedropper" class="geo-btn wide${wbEyedropperOn ? " on" : ""}" title="Click something that should be neutral: a white shirt, a grey card (I)">Eyedropper</button></div><div class="dev-note" id="wb-note"></div>`;
}

function setWbNote(text) {
  const n = $("wb-note");
  if (n) n.textContent = text;
}

function wireWbEyedropper(host) {
  const b = host.querySelector("#wb-eyedropper");
  if (b) b.onclick = () => setWbEyedropper(!wbEyedropperOn);
}

function setWbEyedropper(on) {
  if (on === wbEyedropperOn) return;
  if (on && cropToolOn) setCropTool(false);
  wbEyedropperOn = on;
  const b = $("wb-eyedropper");
  if (b) b.classList.toggle("on", on);
  setWbNote(on ? "Click something that should be neutral." : "");
  setViewportCursor(on ? "cross" : "default");
  if (typeof removeCursor === "function") removeCursor();
}

function onWbPointer(e) {
  if (e.kind !== "down" || !onScreen("develop")) return;
  const hit = zoomHit(e);
  if (hit) wbSample(hit.fx, hit.fy);
}

async function wbSample(x, y) {
  if (!currentDevelopPath || !developEditLoaded) return;
  const path = currentDevelopPath;
  let r;
  try {
    r = await Bus.request("develop.wb.eyedropper.get", { path, x, y });
  } catch (err) {
    setWbNote(String(err)); // the reason the spot cannot be judged, in words
    return;
  }
  if (path !== currentDevelopPath) return;
  wbPick = { path, x, y }; // the reference "Match white balance…" reads (#1095)
  commitUndoSnapshot({ ...developState });
  for (const k of ["temp", "tint"]) {
    developState[k] = r[k];
    const row = DEVELOP_SECTIONS.flatMap((s) => s.rows).find((q) => q.k === k);
    const sl = document.querySelector(`[data-slider="${k}"]`);
    if (sl && row) sl.value = valueToPos(row, r[k]);
    const out = document.querySelector(`[data-out="${k}"]`);
    if (out) out.textContent = `${r[k] > 0 ? "+" : ""}${Math.round(r[k])}`;
  }
  pushDevelop();
  saveDevelop();
  setWbEyedropper(false);
  setWbNote(`Set Warmth ${r.temp.toFixed(1)} and Tint ${r.tint.toFixed(1)} from that spot.`);
}

async function setCropTool(on) {
  // Closing the tool mid-drag (R, Esc) keeps the crop on screen: the "up" that
  // would have committed it is dropped once the tool is off (#357).
  if (!on) finishCropDrag();
  // The crop tool shows the whole image to drag on, so it starts from no zoom.
  if (on) resetZoom();
  if (on) setWbEyedropper(false);
  cropToolOn = on;
  const b = $("crop-tool");
  if (b) b.classList.toggle("on", on);
  paintBeforeButton(); // the crop tool owns the picture: no Before while it is open
  if (on) fitCropToLock(); // a remembered ratio shows as that shape at once, not on the first drag (#1082)
  updateCropReadout();
  try {
    await invoke("set_crop_tool", { active: on, guide: cropGuide });
  } catch (e) {
    if (!String(e).includes("viewport not ready")) slog(`crop tool: ${e}`, "warn");
  }
  if (typeof removeCursor === "function") removeCursor();
}

/// Live size and shape of the crop, in real output pixels. Reports the whole
/// frame when nothing is cropped, so the line is never blank and always says
/// what you would get if you exported now.
function updateCropReadout() {
  const el = $("crop-readout");
  if (!el) return;
  const dims = orientedFullDims(); // the crop is a fraction of the frame as turned (#353)
  if (!dims) {
    el.textContent = "";
    return;
  }
  const r = cropRect();
  const w = Math.max(1, Math.round(dims.w * r.w));
  const h = Math.max(1, Math.round(dims.h * r.h));
  // Reduce the aspect to small whole numbers when it is close to one (3:2,
  // 16:9); otherwise a decimal, which is more honest than a 1000:673.
  const g = (a, b) => (b < 1 ? a : g(b, a % b));
  const d = g(w, h);
  const ar = d > 0 && w / d <= 40 && h / d <= 40 ? `${w / d}:${h / d}` : (w / h).toFixed(2);
  el.textContent = `${w} × ${h} · ${ar}`;
}

/// Original pixel dimensions of the photo as it is turned now — `fullDims` is
/// display-oriented for EXIF only, and a user quarter-turn swaps the axes on top
/// of that. The crop's fractions are of this frame.
function orientedFullDims() {
  if (!fullDims) return null;
  const odd = ((developState.rotate_quarters % 2) + 2) % 2 === 1;
  return odd ? { w: fullDims.h, h: fullDims.w } : fullDims;
}

/// The crop diagram in the Info card: the whole picture faded at thumbnail
/// size with the kept region outlined over it, plus the original and cropped
/// pixel sizes (JW 2026-08-23). Shown only when there is something to show —
/// an uncropped, unrotated frame would just be a box around a box.
function updateCropPreview() {
  const host = $("crop-preview");
  if (!host) return;
  const dims = orientedFullDims();
  const r = cropRect();
  const cropped = r.w < 0.999 || r.h < 0.999;
  const rotated = developState.straighten !== 0 || developState.rotate_quarters !== 0;
  if (!dims || !currentDevelopPath || (!cropped && !rotated)) {
    host.hidden = true;
    return;
  }
  host.hidden = false;

  const A = displayAspect();
  const box = $("cp-box");
  const img = $("cp-img");
  const rect = $("cp-rect");
  if (box) box.style.aspectRatio = `${A}`;

  if (img) {
    const src = thumbSrc(currentDevelopPath); // the grid's own size: already cached, where a 200 px one is a cold decode of the raw (DEV-52)
    if (img.getAttribute("src") !== src) img.setAttribute("src", src);
    // The cached thumbnail is EXIF-rotated but knows nothing about the user's
    // quarter-turns, so turn it here. On an odd turn the image's own aspect is
    // the inverse of the box's, so it is sized to the box's other axis first
    // and then rotated into place.
    const q = ((developState.rotate_quarters % 4) + 4) % 4;
    const odd = q % 2 === 1;
    img.style.width = odd ? `${100 / A}%` : "100%";
    img.style.height = odd ? `${100 * A}%` : "100%";
    img.style.transform = `translate(-50%, -50%) rotate(${q * 90}deg)`;
  }
  if (rect) {
    rect.style.left = `${r.x * 100}%`;
    rect.style.top = `${r.y * 100}%`;
    rect.style.width = `${r.w * 100}%`;
    rect.style.height = `${r.h * 100}%`;
  }
  const o = $("cp-orig");
  const c = $("cp-crop");
  if (o) o.textContent = `${dims.w} × ${dims.h}`;
  if (c) {
    const cw = Math.max(1, Math.round(dims.w * r.w));
    const ch = Math.max(1, Math.round(dims.h * r.h));
    const pct = Math.round(r.w * r.h * 100);
    c.textContent = `${cw} × ${ch}  (${pct}%)`;
  }
}

/// The lens correction the picture should show for the choice in `developState` (#688): the photo's own, else the
/// setting. Tells the viewport when that is not what it shows (an undo, a redo).
function paintLensRow() {
  const box = document.getElementById("lens-correction");
  if (box) {
    box.checked = lensOn;
    box.disabled = lensBlocked();
  }
  const name = document.getElementById("lens-profile");
  if (name) name.textContent = lensLine();
}

/// The Lens corrections line (#1084): the database's name for the lens, else the reason there is none (the backend's words), else the old line (an older reply).
function lensLine() {
  return lensProfile || lensReason || "No profile for this lens";
}

/// The checkbox is off (disabled) when the database was read and has no answer for the camera or lens; while it is missing, unreadable or the camera
/// facts are not read yet, it stays on: the profile will come.
function lensBlocked() {
  if (lensProfile) return false;
  return lensKind == null || lensKind === "unknown_camera" || lensKind === "unknown_lens";
}

/// The photo has no profile because there is no database yet: it is fetched on first use (#1109).
function lensAwaitsDatabase() {
  return !lensProfile && ["no_database", "fetching", "fetch_failed"].includes(lensKind);
}

/// Ask for the open photo's correction again and take the answer: asking with it on starts the database's fetch.
function lensAsk(on) {
  const path = currentDevelopPath;
  lensOn = on;
  invoke("set_lens_correction", { path, on }).then((r) => {
    if (!r || path !== currentDevelopPath) return;
    lensProfile = r.lens_profile ?? null;
    lensReason = r.lens_profile_reason ?? null;
    lensKind = r.lens_profile_kind ?? null;
    paintLensRow();
  }).catch((e) => slog(`set_lens_correction failed: ${e}`, "warn"));
}

/// The photo's own choice, else the setting.
function lensWanted() {
  return developState.lens_correction ?? (typeof settings === "undefined" || !settings ? true : settings.lens_correction_default !== false);
}

if (window.Bus) window.Bus.on("lens.database.changed", () => {
  if (currentDevelopPath && lensAwaitsDatabase()) lensAsk(lensWanted());
});

function syncLens() {
  const want = lensWanted();
  if (lensAwaitsDatabase() && want !== lensOn) { lensAsk(want); paintLensRow(); return; }
  if (!lensProfile || want === lensOn) return;
  lensOn = want;
  invoke("set_lens_correction", { path: currentDevelopPath, on: want }).catch((e) => slog(`set_lens_correction failed: ${e}`, "warn"));
  paintLensRow();
}

// ---- Trained denoise (#933 S7a) ----
// The checkbox under Noise reduction. The backend starts and stops the work by itself when the saved edit says so (deep_worker::watch_edits: a
// tick, a paste, an undo or a tool all arrive the same way); this side saves, shows how it stands, and, when it is switched OFF, loads the photo
// again so the original is on the screen (about a second; a result already made stays in the cache, so switching on again is instant).
// Its state is held on the functions that own it (as `setProfile.seq` is), not in top-level variables: `paintTrained.info` is what the backend last
// said about the open photo (raw? model? how far), `changeTrained.on` what the photo's switch was when the backend was last in step with it (an undo
// is noticed by the difference), `refreshTrained.timer` the poll while it works and `refreshTrained.idle` how many polls found it not started.

function trainedExtrasHtml() {
  const r = DEVELOP_SECTIONS.flatMap((s) => s.rows).find((q) => q.k === "trained_denoise_amount");
  return `<div class="dev-trained">
      <label title="Cleans noise with a trained model. Runs in the background."><input type="checkbox" id="trained-denoise"> Trained denoise</label>
      <div class="dev-note">Cleans noise with a trained model. Runs in the background.</div>
      <div class="dev-note" id="trained-line"></div>
      ${downloadCardHtml("denoise", ["denoise"], { name: "Trained denoise" })}
      ${rowHtml(r)}
    </div>`;
}

function paintTrained() {
  const box = document.getElementById("trained-denoise");
  if (!box) return;
  const on = !!developState.trained_denoise;
  const why = !paintTrained.info.raw ? "Raw photos only" : "";
  box.checked = on;
  box.disabled = (!!why || !paintTrained.info.model) && !on;
  const amount = box.closest(".dev-trained")?.querySelector('[data-k="trained_denoise_amount"]');
  if (amount) amount.hidden = !on; // Amount is for the cleaned picture: nothing to mix while the box is not ticked (#1067)
  // Shown on a raw whether or not its download is here: without it the box is off and the card under it offers the download (#1169).
  const block = box.closest(".dev-trained");
  if (block) block.hidden = !paintTrained.info.raw && !paintTrained.info.model && !on;
  const card = block?.querySelector("[data-dl-card]");
  if (card) card.dataset.dlOff = paintTrained.info.raw && !paintTrained.info.model ? "" : "1";
  paintDownloadCards();
  if (!paintTrained.info.model && paintTrained.info.raw && !maskModels) refreshDownloads();
  const line = document.getElementById("trained-line");
  if (!line) return;
  const states = { working: "Working on it…", waiting: "Waiting its turn…", ready: "Done", idle: why || "Starting…" };
  line.textContent = on ? states[paintTrained.info.state] || "" : why;
}

/// Ask how the open photo's trained denoise stands and, while it works, ask again every couple of seconds (stops when it is done or the photo changes).
async function refreshTrained() {
  clearTimeout(refreshTrained.timer);
  const path = currentDevelopPath;
  if (!path) return;
  try {
    paintTrained.info = (await invoke("trained_denoise_state", { path })) || paintTrained.info;
  } catch {
    return;
  }
  if (path !== currentDevelopPath) return;
  paintTrained();
  if (!developState.trained_denoise || !paintTrained.info.raw || !paintTrained.info.model || paintTrained.info.state === "ready") {
    refreshTrained.idle = 0;
    return;
  }
  refreshTrained.idle = paintTrained.info.state === "idle" ? refreshTrained.idle + 1 : 0;
  if (refreshTrained.idle < 5) refreshTrained.timer = setTimeout(refreshTrained, 2000);
}

/// The person ticked or unticked it: one undo step, saved at once, and shown as it stands.
async function setTrained(on) {
  if (!currentDevelopPath || !developEditLoaded) return;
  commitUndoSnapshot({ ...developState });
  developState.trained_denoise = on;
  await changeTrained(on);
}

/// The switch is now `on` for the open photo (a tick, or an undo or redo or paste putting it there).
async function changeTrained(on) {
  const path = currentDevelopPath;
  if (!path) return;
  changeTrained.on = on;
  paintTrained();
  if (on) {
    saveDevelop();
    refreshTrained();
    return;
  }
  // off: the stored edit says so BEFORE the photo is loaded again (the load reads it), then the original comes back
  clearTimeout(saveTimer);
  saveTimer = null;
  try {
    await trackWrite(path, afterAuto(path, () => saveEdit(path, { ...developState })));
    if (path !== currentDevelopPath) return;
    await setProfile(developState.profile ?? null, true);
  } catch (e) {
    slog(`Trained denoise: could not switch off: ${e}`, "warn");
  }
  refreshTrained();
}

function syncTrained() {
  if (!currentDevelopPath || !!developState.trained_denoise === changeTrained.on) return;
  changeTrained(!!developState.trained_denoise);
}

function wireTrained(host) {
  const box = host.querySelector("#trained-denoise");
  if (!box) return;
  box.onchange = () => setTrained(box.checked);
  paintTrained();
  refreshTrained();
}

paintTrained.info = { raw: true, model: true, state: "idle" };
changeTrained.on = false;
refreshTrained.idle = 0;

function wireGeometry(host) {
  const lens = host.querySelector("#lens-correction");
  if (lens) {
    lens.onchange = () => {
      commitUndoSnapshot({ ...developState });
      developState.lens_correction = lens.checked;
      syncLens();
      saveDevelop();
    };
  }
  const btn = host.querySelector("#crop-tool");
  if (btn) btn.onclick = () => setCropTool(!cropToolOn);
  const sel = host.querySelector("#crop-aspect");
  if (sel) {
    sel.onchange = (e) => {
      cropAspect = e.target.value;
      if (!cropAspect) return;
      commitUndoSnapshot({ ...developState });
      applyCropAspect();
      pushDevelop();
      saveDevelop();
    };
  }
  const guideSel = host.querySelector("#crop-guide");
  if (guideSel) {
    guideSel.onchange = (e) => {
      cropGuide = Number(e.target.value) || 0;
      // A guide is a preference about the tool, not an edit: no undo entry, no
      // save, and the render happens inside set_crop_tool.
      invoke("set_crop_tool", { active: cropToolOn, guide: cropGuide }).catch(() => {});
    };
  }
  updateCropReadout();
  host.querySelectorAll("[data-geo]").forEach((b) => {
    b.onclick = () => {
      const a = b.dataset.geo;
      if (a === "cw" || a === "ccw") return turnDevelop(a === "cw" ? "right" : "left");
      commitUndoSnapshot({ ...developState });
      if (a === "fliph") developState.flip_h = !developState.flip_h;
      else if (a === "flipv") developState.flip_v = !developState.flip_v;
      else if (a === "reset") resetGeometry();
      // A turn or a reset changes the frame's shape, which every zoom window
      // was sized against; start whole rather than show stale panes.
      resetZoom();
      pushDevelop();
      saveDevelop();
    };
  });
}

// ---- crop dragging on the photo ----------------------------------------
// The photo is a native Win32 window, so no DOM pointer event fires over it;
// `viewport_wndproc` forwards left-drags as `viewport://pointer` instead (see
// @README.md "Lessons learned"). These handlers turn one of those into a crop
// edit: grab a corner or edge to resize, the middle to move, outside to draw a
// fresh rectangle.

const CROP_GRAB = 0.035; // how near an edge counts as grabbing it, in frame units
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let cropDrag = null;

/// Client pixels inside the viewport -> position in the frame (0..1 over the
/// whole photo, which is what the viewport shows while the crop tool is open).
/// Undoes the same letterboxing `Viewport::render` applies.
function pointerToFrame(e) {
  const A = displayAspect();
  const vp = e.w / Math.max(1, e.h);
  const sx = A > vp ? 1 : A / vp;
  const sy = A > vp ? vp / A : 1;
  return {
    x: (e.x / Math.max(1, e.w) - 0.5) / sx + 0.5,
    y: (e.y / Math.max(1, e.h) - 0.5) / sy + 0.5,
  };
}

function cropZone(p) {
  const r = cropRect();
  const nearL = Math.abs(p.x - r.x) < CROP_GRAB;
  const nearR = Math.abs(p.x - (r.x + r.w)) < CROP_GRAB;
  const nearT = Math.abs(p.y - r.y) < CROP_GRAB;
  const nearB = Math.abs(p.y - (r.y + r.h)) < CROP_GRAB;
  const inX = p.x > r.x - CROP_GRAB && p.x < r.x + r.w + CROP_GRAB;
  const inY = p.y > r.y - CROP_GRAB && p.y < r.y + r.h + CROP_GRAB;
  if (inX && inY) {
    const h = (nearL ? "l" : nearR ? "r" : "") + (nearT ? "t" : nearB ? "b" : "");
    if (h) return h; // one of the eight handles
    return "move";
  }
  return "new";
}

function cropDragUpdate(p) {
  const d = cropDrag;
  if (!d) return;
  const ar = lockedUvAspect();
  if (d.zone === "move") {
    setCropRect(d.start.x + (p.x - d.from.x), d.start.y + (p.y - d.from.y), d.start.w, d.start.h);
    return;
  }
  let { x, y, w, h } = d.start;
  if (d.zone === "new") {
    x = Math.min(d.from.x, p.x);
    y = Math.min(d.from.y, p.y);
    w = Math.abs(p.x - d.from.x);
    h = Math.abs(p.y - d.from.y);
  } else {
    let x2 = x + w, y2 = y + h;
    if (d.zone.includes("l")) x = p.x;
    if (d.zone.includes("r")) x2 = p.x;
    if (d.zone.includes("t")) y = p.y;
    if (d.zone.includes("b")) y2 = p.y;
    if (x2 < x) [x, x2] = [x2, x];
    if (y2 < y) [y, y2] = [y2, y];
    w = x2 - x;
    h = y2 - y;
  }
  if (ar != null) {
    const r = lockedCropRect(d, p, ar);
    setCropRect(r.x, r.y, r.w, r.h);
    return;
  }
  setCropRect(x, y, w, h);
}

/// The crop rectangle for a drag with the aspect locked (`ar`, in frame units): it
/// grows from the pinned corner (the one opposite the handle, or where a new
/// rectangle started) towards the pointer, whichever dimension the drag grew more
/// setting the size and the other following the lock. The rectangle is then scaled
/// down, ratio intact, until it fits the frame from the pinned corner, so dragging
/// past the frame's edge neither breaks the ratio nor moves the pinned corner (#354).
function lockedCropRect(d, p, ar) {
  const s0 = d.start, z = d.zone;
  const clamp01 = (v) => Math.max(0, Math.min(1, v));
  const horiz = z === "new" || z.includes("l") || z.includes("r");
  const vert = z === "new" || z.includes("t") || z.includes("b");
  const px = z === "new" ? clamp01(d.from.x) : z.includes("l") ? s0.x + s0.w : s0.x;
  const py = z === "new" ? clamp01(d.from.y) : z.includes("t") ? s0.y + s0.h : s0.y;
  const sx = horiz && p.x < px ? -1 : 1;
  const sy = vert && p.y < py ? -1 : 1;
  const dx = Math.abs(p.x - px), dy = Math.abs(p.y - py);
  let w, h;
  if (horiz && vert) {
    if (dx / Math.max(1e-6, dy) > ar) { w = dx; h = dx / ar; } else { h = dy; w = dy * ar; }
  } else if (horiz) {
    w = dx; h = dx / ar;
  } else {
    h = dy; w = dy * ar;
  }
  // Not smaller than setCropRect's floor, which would otherwise cut one side only.
  const up = Math.max(1, 0.03 / Math.max(1e-9, w), 0.03 / Math.max(1e-9, h));
  w *= up; h *= up;
  const maxW = sx > 0 ? 1 - px : px, maxH = sy > 0 ? 1 - py : py;
  const k = Math.min(1, maxW / w, maxH / h);
  w *= k; h *= k;
  return { x: sx > 0 ? px : px - w, y: sy > 0 ? py : py - h, w, h };
}

/// The cursor each grab zone should show. The photo is a native window, so CSS
/// cursors never apply there — the name goes to Rust, which serves it on
/// WM_SETCURSOR.
const ZONE_CURSOR = {
  move: "move", lt: "nwse", rb: "nwse", rt: "nesw", lb: "nesw",
  l: "we", r: "we", t: "ns", b: "ns", new: "cross",
};
// loose: the cursor last set on the viewport, to skip a repeat write
let lastCursor = "";
/// `size`: the diameter of a "brush" circle. `follow`: every mouse move over the photo is wanted (Remove's pointer, #1168).
function setViewportCursor(kind, size, follow) {
  const args = { kind, ...(size ? { size } : {}), ...(follow ? { follow } : {}) };
  const key = JSON.stringify(args);
  if (key === lastCursor) return; // one call per zone change, not per mouse move
  lastCursor = key;
  invoke("set_viewport_cursor", args).catch(() => {});
}

function onViewportPointer(e) {
  if (!cropToolOn || !onScreen("develop")) return;
  const p = pointerToFrame(e);
  if (e.kind === "hover") {
    // Hovers only arrive while the crop tool is open (the window procedure
    // only passes them on then), and only change the cursor.
    setViewportCursor(ZONE_CURSOR[cropZone(p)] || "default");
    return;
  }
  // The second press of a double-click arrives as "dblclick" (CS_DBLCLKS); to
  // the crop tool it is just a press.
  if (e.kind === "down" || e.kind === "dblclick") {
    const r = cropRect();
    cropDrag = { zone: cropZone(p), from: p, start: r, before: { ...developState } };
    if (cropDrag.zone === "new") cropDragUpdate(p);
    pushDevelop();
  } else if (e.kind === "move" && cropDrag) {
    cropDragUpdate(p);
    pushDevelop();
  } else if (e.kind === "up" && cropDrag) {
    cropDragUpdate(p);
    finishCropDrag();
  } else if (e.kind === "cancel") {
    finishCropDrag(); // capture lost mid-drag: keep what is on screen
  }
}

/// End the crop drag in progress, if any, keeping the rectangle as it stands: one
/// undo entry per drag, like a slider, and a save.
function finishCropDrag() {
  if (!cropDrag) return;
  commitUndoSnapshot(cropDrag.before);
  cropDrag = null;
  pushDevelop();
  saveDevelop();
}

// ---- zoom trail: the easel and its context ---------------------------------
// Double-click the photo to zoom 2× there. The zoomed-out levels — the
// **context** panes — collect in a strip across the top for a landscape frame,
// down the left for a portrait one (20% of the viewport), each outlining the
// area the next level shows. The rest of the viewport is the **easel**: the
// deepest zoom, the area you are working in right now (JW's word, 2026-08-23 —
// the darkroom easel is where the print is made). Drag the easel to pan
// (context panes follow so their outline always contains it). Click a context
// pane to make it the current one: the deeper panes go and the easel shows what
// it outlines; click the current pane to re-centre the easel there. Mouse Back
// zooms out one level. View state like the crop tool: never an edit.
//
// The layout lives here, not in Rust, because this is also where clicks are
// hit-tested against it; Rust (`set_zoom_panes`) only draws the panes handed
// to it. All rects are origin + size, normalised: pane rects over the
// viewport, windows and outlines over the output frame (the crop).

const ZOOM_STEP = 2;      // magnification per double-click
const ZOOM_MAX_DEPTH = 3; // 2×, 4×, 8× — the working image is half-res (#77)
const ZOOM_STRIP = 0.2;   // the trail's share of the viewport
const ZOOM_GAP_PX = 6;    // between and around context panes, in client px

// (zoomCentres, level 1..n: {cx, cy} in frame space, level 0 being the whole frame, is view.develop.zoomCentres)
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let zoomVp = { w: 0, h: 0 }; // viewport client px, from the last pointer event
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let zoomPan = null;        // an in-progress drag on the easel
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let zoomPoppedAt = -Infinity; // when a strip click last zoomed out (see dblclick)
// loose: a timer or a request token: bookkeeping for one async job, not state
let zoomSendQueued = false;

/// Output-frame aspect (w/h): the crop's shape, in display terms. The
/// straighten shrink in `effective_crop` is uniform, so it keeps this aspect.
function frameAspect() {
  const r = cropRect();
  return (displayAspect() * r.w) / Math.max(1e-6, r.h);
}

function zoomLandscape() {
  return frameAspect() >= 1;
}

/// The easel (where the deepest zoom is drawn), in viewport units.
function zoomEaselRect() {
  if (!zoomCentres.length) return { x: 0, y: 0, w: 1, h: 1 };
  return zoomLandscape()
    ? { x: 0, y: ZOOM_STRIP, w: 1, h: 1 - ZOOM_STRIP }
    : { x: ZOOM_STRIP, y: 0, w: 1 - ZOOM_STRIP, h: 1 };
}

/// The frame window of zoom level `k` (0 = whole frame), sized so it fills the
/// easel at ZOOM_STEP^k times the fitted size, clamped inside the frame.
/// Clamps the stored centre too, so a pan that hits an edge stops there.
function zoomWindow(k) {
  if (k === 0) return { x: 0, y: 0, w: 1, h: 1 };
  const A = frameAspect();
  const m = Math.pow(ZOOM_STEP, k);
  const easel = zoomEaselRect();
  const pw = easel.w * Math.max(1, zoomVp.w);
  const ph = easel.h * Math.max(1, zoomVp.h) - zoomBandPx(); // the picture, not its size label
  const fitW = Math.min(pw, ph * A); // frame width in pane px at level 0
  const w = Math.min(1, pw / (m * fitW));
  const h = Math.min(1, ph / ((m * fitW) / A));
  const c = zoomCentres[k - 1];
  c.cx = Math.max(w / 2, Math.min(1 - w / 2, c.cx));
  c.cy = Math.max(h / 2, Math.min(1 - h / 2, c.cy));
  return { x: c.cx - w / 2, y: c.cy - h / 2, w, h };
}

// Every pane carries a size label in a band under its picture (JW): a 5×7
// pixel font the display shader draws, `zoomLabelPx()` device pixels per font
// pixel, in a band 11 font pixels tall. Under the picture rather than over it,
// so the label never hides any of the photo.
function zoomLabelPx() {
  return Math.max(2, Math.round((window.devicePixelRatio || 1) * 1.25));
}
function zoomBandPx() {
  return 11 * zoomLabelPx();
}

// The zoom percentage over the easel (#624): percent of full resolution, drawn by the display shader (the photo is a native window above
// the page, so no page element can sit over it). It shows for a while after the zoom changes (a zoom, a resize, a new photo; never a pan)
// and while the mouse is in the easel's bottom-right quadrant; ui/zoompct.js has the number and the timer, full-view's badge uses the same.
const zoomBadgeState = { on: false, last: "", ms: ZOOM_PCT_MS };
const zoomBadge = makeZoomBadge({
  setOn: (on) => {
    zoomBadgeState.on = on;
    sendZoomPanes();
  },
  hasText: () => zoomPercentNow() !== "",
  ms: () => zoomBadgeState.ms,
});

/// The easel's zoom as a percent of full resolution: the picture the easel draws (the window of the photo it shows, fitted into it the
/// way the display letterboxes), in device px, over the photosites of the same piece of the photo at full resolution. "" when the photo's
/// size or the viewport's is not known. The same numbers as zoomSizeLabel.
function zoomPercentNow() {
  const F = orientedFullDims();
  if (!F || !(zoomVp.w > 0) || !(zoomVp.h > 0)) return "";
  const r = cropRect();
  const n = zoomCentres.length;
  const win = n ? zoomWindow(n) : { x: 0, y: 0, w: 1, h: 1 };
  const m = zoomEaselRect();
  const pw = m.w * zoomVp.w;
  const ph = m.h * zoomVp.h - (n ? zoomBandPx() : 0);
  const shownW = Math.min(pw, ph * ((frameAspect() * win.w) / Math.max(1e-6, win.h)));
  return zoomPercent(shownW, F.w * r.w * win.w);
}

/// When the percent is not what it was, show the badge for its time. A pan moves the window without changing its size: not a change.
function zoomBadgeCheck() {
  const pct = zoomPercentNow();
  if (pct === zoomBadgeState.last) return;
  zoomBadgeState.last = pct;
  if (pct) zoomBadge.show();
  else zoomBadgeState.on = false;
}

/// Is the mouse in the easel's bottom-right quadrant? `e` is a viewport pointer event (client px of the native window).
function zoomInBadgeQuadrant(e) {
  const m = zoomEaselRect();
  const x = e.x / Math.max(1, e.w), y = e.y / Math.max(1, e.h);
  return x >= m.x + m.w / 2 && x <= m.x + m.w && y >= m.y + m.h / 2 && y <= m.y + m.h;
}

/// What a frame window measures in real output pixels — the same numbers the
/// crop readout uses (full-resolution, oriented, through the crop).
function zoomSizeLabel(win) {
  const F = orientedFullDims();
  if (!F) return null;
  const r = cropRect();
  const w = Math.max(1, Math.round(F.w * r.w * win.w));
  const h = Math.max(1, Math.round(F.h * r.h * win.h));
  return `${w} × ${h}`;
}

/// Every pane, the context strip first then the easel: `rect` is the whole pane, `img`
/// the part of it the picture is drawn in (above the label band), `win` the
/// frame window it shows.
function zoomPanes() {
  const n = zoomCentres.length;
  if (!n) return [];
  const A = frameAspect();
  const wins = [];
  for (let k = 0; k <= n; k++) wins.push(zoomWindow(k));
  const vw = Math.max(1, zoomVp.w), vh = Math.max(1, zoomVp.h);
  const g = ZOOM_GAP_PX;
  const band = zoomBandPx();
  const land = zoomLandscape();
  // Strip panes keep their window's true shape, laid end to end along the
  // strip, shrunk together if a deep trail would overflow it. Sizes here are
  // the picture's; each pane is its picture plus the label band below.
  const along = land ? vw : vh;  // the strip's long side, px
  const across = (land ? vh : vw) * ZOOM_STRIP - 2 * g;
  const sizes = wins.slice(0, n).map((win) => {
    const ar = (A * win.w) / win.h; // window aspect, w/h
    if (land) {
      const h = Math.max(1, across - band);
      return { w: h * ar, h };
    }
    return { w: across, h: across / ar };
  });
  const len = (z) => (land ? z.w : z.h + band);
  const fixed = land ? 0 : n * band; // what shrinking can't take from
  const total = sizes.reduce((s, z) => s + len(z), 0) + g * (n + 1);
  const shrink = total > along ? Math.max(0.05, (along - g * (n + 1) - fixed) / (total - g * (n + 1) - fixed)) : 1;
  const norm = (px, py, w, h) => ({ x: px / vw, y: py / vh, w: w / vw, h: h / vh });
  const panes = [];
  let pos = g;
  sizes.forEach((z, k) => {
    const w = z.w * (land ? shrink : 1), h = z.h * (land ? 1 : shrink);
    const px = land ? pos : g, py = land ? g : pos;
    pos += (land ? w : h + band) + g;
    panes.push({
      level: k,
      rect: norm(px, py, w, h + band),
      img: norm(px, py, w, h),
      win: wins[k],
      outline: wins[k + 1],
      label: zoomSizeLabel(wins[k]),
    });
  });
  const m = zoomEaselRect();
  panes.push({
    level: n,
    rect: m,
    img: { x: m.x, y: m.y, w: m.w, h: Math.max(0, m.h - band / vh) },
    win: wins[n],
    outline: null,
    label: zoomSizeLabel(wins[n]),
  });
  return panes;
}

const asArr = (r) => [r.x, r.y, r.w, r.h];

/// Send the panes to Rust, at most once per frame however fast a pan drags.
/// The panes as Rust is handed them: the zoom trail's, and the badge's text on the easel (the last pane) while the badge is on.
function zoomPanesForRust() {
  const labelPx = zoomLabelPx();
  // The badge's text is drawn over the easel at 7 CSS px a font pixel (the digits are about 48 CSS px tall) (#624).
  const pct = zoomBadgeState.on ? zoomPercentNow() : "";
  const badgePx = Math.max(2, Math.round((window.devicePixelRatio || 1) * 7));
  const list = zoomPanes();
  const panes = list.map((p, i) => ({
    rect: asArr(p.rect),
    window: asArr(p.win),
    outline: p.outline ? asArr(p.outline) : null,
    label: p.label,
    label_px: labelPx,
    badge: i === list.length - 1 && pct ? pct : null,
    badge_px: badgePx,
  }));
  // Unzoomed there are no panes (the whole viewport is one); the badge needs one to sit on.
  if (!panes.length && pct) panes.push({ rect: [0, 0, 1, 1], window: [0, 0, 1, 1], outline: null, label: null, label_px: labelPx, badge: pct, badge_px: badgePx });
  return panes;
}

function sendZoomPanes() {
  zoomBadgeCheck(); // a zoom, a resize or a new photo changed the percent: the badge shows (a pan did not)
  if (typeof removeCursor === "function") removeCursor();
  if (zoomSendQueued) return;
  zoomSendQueued = true;
  requestAnimationFrame(() => {
    zoomSendQueued = false;
    const panes = zoomPanesForRust();
    invoke("set_zoom_panes", { panes }).catch((e) => {
      if (!String(e).includes("viewport not ready")) slog(`zoom: ${e}`, "warn");
    });
  });
}

/// One zoom level out — the mouse's Back button while zoomed (goBack in
/// open-photo.js asks here first). False when there was nothing to zoom out of,
/// so Back carries on to its usual job.
function zoomOutOne() {
  if (!zoomCentres.length || cropToolOn) return false;
  zoomCentres.length -= 1;
  zoomPan = null;
  sendZoomPanes();
  return true;
}

/// Back to the whole photo. `send` false when Rust has already reset (a new
/// photo opening clears its panes on its own).
function resetZoom(send = true) {
  const had = zoomCentres.length > 0;
  zoomCentres = [];
  zoomPan = null;
  if (had && send) sendZoomPanes();
}

/// Which pane a pointer event landed in, and where in the frame that is.
/// Undoes the pane's letterboxing the same way `Viewport::render` applies it.
function zoomHit(e) {
  const nx = e.x / Math.max(1, e.w), ny = e.y / Math.max(1, e.h);
  const whole = { x: 0, y: 0, w: 1, h: 1 };
  const panes = zoomCentres.length ? zoomPanes() : [{ level: 0, rect: whole, img: whole, win: zoomWindow(0) }];
  const A = frameAspect();
  for (const p of panes) {
    // Anywhere on the pane counts (its label included); the picture maths
    // use the picture's own rect, which is what Rust letterboxes into.
    const o = p.rect;
    if (nx < o.x || nx > o.x + o.w || ny < o.y || ny > o.y + o.h) continue;
    const r = p.img;
    const paneAr = (r.w * e.w) / Math.max(1e-6, r.h * e.h);
    const winAr = (A * p.win.w) / p.win.h;
    const sx = winAr > paneAr ? 1 : winAr / paneAr;
    const sy = winAr > paneAr ? paneAr / winAr : 1;
    const tx = ((nx - r.x) / r.w - 0.5) / sx + 0.5;
    const ty = ((ny - r.y) / r.h - 0.5) / sy + 0.5;
    return {
      pane: p,
      easel: p.level === zoomCentres.length, // unzoomed, the whole viewport is the easel
      fx: p.win.x + Math.max(0, Math.min(1, tx)) * p.win.w,
      fy: p.win.y + Math.max(0, Math.min(1, ty)) * p.win.h,
      // Frame units per client pixel across this pane's picture, for panning.
      perPxX: p.win.w / Math.max(1, r.w * e.w * sx),
      perPxY: p.win.h / Math.max(1, r.h * e.h * sy),
    };
  }
  return null;
}

/// After the deepest level moves, pull each parent along just far enough that
/// its window still contains its child's — the outline never points off-pane.
function zoomFollowParents() {
  for (let k = zoomCentres.length - 1; k >= 1; k--) {
    const child = zoomWindow(k + 1);
    const win = zoomWindow(k);
    const c = zoomCentres[k - 1];
    if (child.x < win.x) c.cx -= win.x - child.x;
    if (child.x + child.w > win.x + win.w) c.cx += child.x + child.w - (win.x + win.w);
    if (child.y < win.y) c.cy -= win.y - child.y;
    if (child.y + child.h > win.y + win.h) c.cy += child.y + child.h - (win.y + win.h);
    zoomWindow(k); // re-clamp
  }
}

function onZoomPointer(e) {
  if (wbEyedropperOn || cropToolOn || !onScreen("develop")) return;
  zoomVp = { w: e.w, h: e.h };
  if (e.kind === "hover") {
    zoomBadge.hover(zoomInBadgeQuadrant(e)); // the percent shows again while the mouse is in its quadrant (#624)
    return;
  }
  if (e.kind === "dblclick") {
    // A context click just zoomed out and re-laid the viewport; the second
    // press of that same double-click now lands somewhere else entirely.
    if (performance.now() - zoomPoppedAt < 600) return;
    const hit = zoomHit(e);
    if (!hit || !hit.easel || zoomCentres.length >= ZOOM_MAX_DEPTH) return;
    zoomCentres.push({ cx: hit.fx, cy: hit.fy });
    zoomWindow(zoomCentres.length); // clamp the new centre
    zoomFollowParents();
    sendZoomPanes();
    return;
  }
  if (!zoomCentres.length) return;
  if (e.kind === "down") {
    const hit = zoomHit(e);
    if (!hit) return;
    if (hit.easel) {
      const c = zoomCentres[zoomCentres.length - 1];
      zoomPan = { x: e.x, y: e.y, cx: c.cx, cy: c.cy, perPxX: hit.perPxX, perPxY: hit.perPxY };
    } else {
      // A context pane becomes the current one (JW): the deeper panes go, and
      // the easel shows the area it outlines, where it was. Clicking the
      // current pane re-centres the easel on the point clicked.
      const k = hit.pane.level;
      if (k + 1 === zoomCentres.length) {
        const c = zoomCentres[k];
        c.cx = hit.fx;
        c.cy = hit.fy;
        zoomWindow(k + 1); // clamp the new centre
        zoomFollowParents();
      } else {
        zoomCentres.length = k + 1;
      }
      zoomPoppedAt = performance.now();
      sendZoomPanes();
    }
  } else if (e.kind === "move" && zoomPan) {
    const c = zoomCentres[zoomCentres.length - 1];
    c.cx = zoomPan.cx - (e.x - zoomPan.x) * zoomPan.perPxX;
    c.cy = zoomPan.cy - (e.y - zoomPan.y) * zoomPan.perPxY;
    zoomWindow(zoomCentres.length);
    zoomFollowParents();
    sendZoomPanes();
  } else if (e.kind === "up" || e.kind === "cancel") {
    zoomPan = null; // "cancel": capture lost mid-pan, no "up" will come (#357)
  }
}

// A press on the photo while the command palette is open closes the palette and does nothing else (#698): the photo is
// a native window above the page, so the page's own press-away listener never hears it. The rest of that press (its
// moves and its release) is dropped too.
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let paletteClickAway = false;

listen("viewport://pointer", (ev) => {
  const kind = ev.payload && ev.payload.kind;
  if (paletteClickAway) {
    if (kind === "up" || kind === "cancel") paletteClickAway = false;
    return;
  }
  if ((kind === "down" || kind === "dblclick") && typeof palette !== "undefined" && palette.open) {
    paletteClickAway = true;
    paletteClose();
    return;
  }
  if (typeof removeActive === "function" && (removeActive() || removeTool.drag)) return; // the Remove tool has the photo (ui/remove.js listens for the same event)
  if (wbEyedropperOn) {
    onWbPointer(ev.payload);
    return;
  }
  if (typeof huePick !== "undefined" && huePick) {
    onHuePointer(ev.payload);
    return;
  }
  // a double-click on a polygon's edge adds a point there, not a zoom (#936)
  if (kind === "dblclick" && typeof polyInsertAt === "function" && maskHandlesActive() && polyInsertAt(ev.payload)) return;
  if (typeof renderMasksPanel !== "undefined" && renderMasksPanel.poly) {
    onPolyPointer(ev.payload);
    return;
  }
  onViewportPointer(ev.payload);
  onZoomPointer(ev.payload);
});

// The strip and the zoom windows are sized in viewport pixels, so a window
// resize re-lays them. The element's CSS size × devicePixelRatio is the native
// window's client size (set_viewport_rect sizes it from exactly that).
{
  const el = $("viewport");
  if (el) {
    new ResizeObserver(() => {
      const r = el.getBoundingClientRect();
      zoomVp = { w: Math.round(r.width * devicePixelRatio), h: Math.round(r.height * devicePixelRatio) };
      if (zoomCentres.length) sendZoomPanes();
      else zoomBadgeCheck(); // unzoomed, a resize still changes the percent (#624)
    }).observe(el);
    // The mouse leaving the photo for the panel is leaving the quadrant (the native window sends no event for it).
    document.querySelector("#view-develop aside")?.addEventListener("pointerenter", () => zoomBadge.hover(false));
  }
}

// The crop tool (R by default: Lightroom's binding, SPEC C-9.1) and the white balance eyedropper (I) are
// commands with keys from the keymap (Settings > Keyboard rebinds them); the palette reaches the same code
// through the facts the commands publish (develop.crop.toggle, develop.eyedropper.toggle). Escape closes the
// innermost tool first.
function developCropToggle() {
  if (onScreen("develop")) setCropTool(!cropToolOn);
}
function developEyedropperToggle() {
  if (onScreen("develop")) setWbEyedropper(!wbEyedropperOn);
}
window.addEventListener("keydown", (e) => {
  if (!onScreen("develop")) return;
  if (e.altKey || e.metaKey) return;
  const isTextEntry = e.target.tagName === "TEXTAREA" || (e.target.tagName === "INPUT" && e.target.type !== "range");
  if (isTextEntry) return;
  const act = keyAction(e);
  if (act === "crop") {
    e.preventDefault();
    developCropToggle();
  } else if (act === "eyedropper") {
    e.preventDefault();
    developEyedropperToggle();
  } else if (act === "developBefore") {
    e.preventDefault();
    developBeforeToggle();
  } else if (act === "back" && wbEyedropperOn) {
    e.preventDefault();
    setWbEyedropper(false);
  } else if (act === "back" && cropToolOn) {
    e.preventDefault();
    setCropTool(false);
  }
});
if (window.Bus) {
  window.Bus.on("develop.crop.requested", () => developCropToggle());
  window.Bus.on("develop.eyedropper.requested", () => developEyedropperToggle());
  window.Bus.on("develop.before.requested", () => developBeforeToggle());
}

// ---- info card ----------------------------------------------------------
// Which photo this is, and the way back to it. It used to be a breadcrumb in
// the header, which was the wrong home twice over: it is information, not a
// control, and as header text it was the widest thing in the app — three names
// that could not ellipsize forced the whole window wider than the slider panel
// could fit beside (JW 2026-08-23, "that should be in a card … by default an
// info card under the histogram").
//
// "Configurable" is honoured as far as the panel machinery goes today: it is a
// real `.dev-section`, so it collapses and remembers that in localStorage. Being
// *reorderable and hideable* like the rest of the panels is SPEC C-9.5 and does
// not exist for any section yet — when it lands, this card is one of its rows.
const INFO_CARD_KEY = "sl.infoCard.collapsed";

function renderInfoCard(ctx) {
  const el = $("info-card");
  if (!el) return;
  if (!ctx) {
    el.hidden = true;
    el.innerHTML = "";
    renderTechCard(null);
    return;
  }
  const { collection, title, frames, index } = ctx;
  const frame = frames[index] || {};
  const collName = (collection && collection.name) || "Library";
  const stackName = title || "Stack";
  const fname = frame.filename || (frame.path ? Places.leaf(frame.path) : "");
  const row = (label, value, attrs = "") =>
    `<div class="info-row"><span class="info-k">${esc(label)}</span>` +
    `<span class="info-v" ${attrs}>${value}</span></div>`;

  // Built whenever the photo changes, but only *shown* on the Info tab — the
  // content has to stay current either way so switching to Info is instant.
  el.hidden = developTab !== "info";
  el.innerHTML = `
    <div class="dev-section-head" data-info-toggle>
      <span>Info</span><span class="chev">▾</span>
    </div>
    <div class="dev-section-body">
      <div class="info-file" title="${esc(fname)}">${esc(fname)}</div>
      ${row("Collection", `<button class="info-link" id="info-coll" title="Back to ${esc(collName)}">${esc(collName)}</button>`)}
      ${row("Stack", `<button class="info-link" id="info-stack" title="Back to this stack">${esc(stackName)}</button>`)}
      ${row(
        "Frame",
        `<span class="info-step">` +
          `<button class="icon-btn" id="info-prev" title="Previous (Left arrow)" ${index <= 0 ? "disabled" : ""}>&lsaquo;</button>` +
          `<span class="pos">${index + 1} of ${frames.length}</span>` +
          `<button class="icon-btn" id="info-next" title="Next (Right arrow)" ${index >= frames.length - 1 ? "disabled" : ""}>&rsaquo;</button>` +
        `</span>`
      )}
      ${row("Flag", `<span id="info-flag">${esc(flagWord(frame.path))}</span>`)}
      <div class="info-row" id="info-quality-row"><span class="info-k">Quality</span><span class="info-v" id="info-quality">–</span></div>
      ${row("Color label", `<span id="info-label">${esc(labelOf(frame.path) || "none")}</span>`)}
      ${verifyFailedOf(frame.path) ? row("Copy check", `<span class="info-warn" title="The copy made at import did not match what came off the card. It is still the file you have; Copy again is on the Import screen.">Did not match the card (${esc(verifyFailedOf(frame.path))})</span>`) : ""}
      ${row("Caption", `<textarea id="info-caption" class="info-caption" rows="2" maxlength="2000" placeholder="Add a caption" title="A line about this photo: kept in the catalog, searchable, and written to the sidecar for Lightroom"></textarea>`)}
      ${row("File", `<button class="info-link" id="info-export" title="Save this photo with its edits as a full-size JPEG">Export...</button> <button class="info-link" id="info-export-folder" title="Choose the folder exports go to, then export this photo there">Change folder...</button>`)}
      ${frame.captured ? row("Captured", esc(frame.captured)) : ""}
      <!-- Crop diagram: the whole picture faded, with the kept region outlined.
           Filled in by updateCropPreview and hidden while nothing is cropped. -->
      <div class="crop-preview" id="crop-preview" hidden>
        <div class="cp-box" id="cp-box"><img id="cp-img" alt=""><div class="cp-rect" id="cp-rect"></div></div>
        ${row("Original", `<span id="cp-orig"></span>`)}
        ${row("Cropped", `<span id="cp-crop"></span>`)}
      </div>
    </div>`;

  let infoCollapsed = false;
  try { infoCollapsed = localStorage.getItem(INFO_CARD_KEY) === "1"; } catch (_) {}
  if (infoCollapsed) el.classList.add("collapsed");
  el.querySelector("[data-info-toggle]").onclick = () => {
    const now = el.classList.toggle("collapsed");
    try { localStorage.setItem(INFO_CARD_KEY, now ? "1" : "0"); } catch (_) {}
  };
  // The two crumbs kept their jobs, they just moved. `backToCollection` and
  // `backToGrouping` live in open-photo.js, which loads before this file.
  const exportBtn = el.querySelector("#info-export");
  if (exportBtn) exportBtn.onclick = () => exportPhotos(frame.path ? [frame.path] : []);
  const exportFolderBtn = el.querySelector("#info-export-folder");
  if (exportFolderBtn) exportFolderBtn.onclick = () => exportPhotos(frame.path ? [frame.path] : [], { change: true });
  const coll = el.querySelector("#info-coll");
  const stack = el.querySelector("#info-stack");
  if (coll) coll.onclick = () => backToCollection();
  if (stack) stack.onclick = () => backToGrouping();
  wireCaption(el, frame.path || null);
  updateCropPreview();
  const prev = el.querySelector("#info-prev");
  const next = el.querySelector("#info-next");
  if (prev) prev.onclick = () => stepDevelop(-1);
  if (next) next.onclick = () => stepDevelop(1);
  paintInfoQuality();
  renderTechCard(frame.path || null);
}

/// The Info card's Quality row: the score and what pulled it below a clean 4 ("slightly soft", "3.1% of the frame is blown ..."), the
/// same words as the quality badge's tooltip. Hidden when the photo is clean or not measured. Ranks arrive after the card is built, so
/// paintQualityBadges calls this again.
function paintInfoQuality() {
  const row = $("info-quality-row");
  if (!row) return;
  const frame = developContext && developContext.frames[developContext.index];
  const q = frame && typeof qualityOf === "function" ? qualityOf(frame) : null;
  const issues = ((q && q.issues) || []).filter((i) => i && i.detail);
  const v = $("info-quality");
  v.classList.toggle("info-warn", issues.length > 0);
  if (!issues.length) {
    v.textContent = "–"; // the row keeps its line when there is nothing to say (#973)
    return;
  }
  const s = q.score;
  const shown = typeof s === "number" ? `${Number.isInteger(s) ? s : s.toFixed(1)}/4 — ` : "";
  $("info-quality").textContent = shown + issues.map((i) => i.detail).join("; ");
}

// ---- caption (#529) ---------------------------------------------------------
// The Info card's caption field: loaded from the catalog when the card is built, saved on blur through
// `photo.caption.set` (one undo step, the same command Claude uses), and kept current when the caption
// changes any other way (an undo, Claude, a sidecar reseed) through `photo.caption.changed`.
// (captionPath, the photo whose caption the Info card's field shows, and captionSaved, what the catalog holds for it, to tell an edit from a
// blur with nothing new, are view.develop.caption)

// The caption's catalog side, one function each for every place that shows or edits it (the Info card here, preview-view's
// caption in ui/previewview.js): read it, write it (one undo step), and hear when it changed any other way.
const captionFetch = (path) => Bus.request("photo.caption.get", { path }).then((r) => r.caption || "");
function captionWrite(path, text) {
  return Bus.request("photo.caption.set", { paths: [path], caption: text || null }).catch((e) => slog(`caption: ${e}`, "warn"));
}
// loose: listeners registered by other cards: a subscription list
const captionListeners = new Set();
const onCaptionChanged = (fn) => captionListeners.add(fn);

function wireCaption(el, path) {
  const box = el.querySelector("#info-caption");
  captionPath = path;
  captionSaved = "";
  if (!box || !path) {
    if (box) box.disabled = true;
    return;
  }
  captionFetch(path)
    .then((c) => {
      if (captionPath !== path) return; // the photo changed while this was asked
      captionSaved = c;
      if (document.activeElement !== box) box.value = captionSaved;
    })
    .catch(() => {});
  const save = () => {
    const text = box.value.trim();
    if (text === captionSaved) return;
    captionSaved = text;
    captionWrite(path, text);
  };
  box.addEventListener("blur", save);
  // Enter saves (a caption is a line or two); Shift+Enter is a newline.
  box.addEventListener("keydown", (e) => {
    e.stopPropagation(); // typing here is not a Develop or Library key
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      box.blur();
    } else if (e.key === "Escape") {
      box.value = captionSaved;
      box.blur();
    }
  });
}

if (window.Bus) {
  window.Bus.on("photo.caption.changed", (p) => {
    if (!p) return;
    captionListeners.forEach((fn) => fn(p));
  });
}
onCaptionChanged((p) => {
  if (!captionPath || pathKey(p.path) !== pathKey(captionPath)) return;
  captionSaved = p.caption || "";
  const box = $("info-caption");
  if (box && document.activeElement !== box) box.value = captionSaved;
});

// ---- technical card ------------------------------------------------------
// How the shot was taken — aperture, shutter, ISO, lens, metering, flash… — on
// the Info tab under the Info card (JW 2026-08-23). The rows come from Rust
// (`read_shot_info`, read live from the raw's header) already formatted and
// only for what the file carries, so this lays them out in the user's order
// (Settings → Develop). Same collapse memory as the Info card.
const TECH_CARD_KEY = "sl.techCard.collapsed";
// loose: a timer or a request token: bookkeeping for one async job, not state
let techAsk = 0; // which photo a late answer belongs to
// (techRows, the open photo's rows as Rust sent them, for re-sorting, is view.develop.techRows)

// Every row the card can show, by the label Rust gives it (`read_shot_info`),
// in JW's default order (2026-08-23): "iso, aperture, shutter, focal length,
// lens, size, exp comp, white bal, other". "Other" is the rest, in the order
// Rust reads them. A label missing here (one added to Rust later) still shows,
// after everything listed.
const TECH_FIELDS_DEFAULT = [
  "ISO", "Aperture", "Shutter", "Focal length", "Lens", "Size", "Exp. comp.", "White bal.",
  "Camera", "Mode", "Metering", "Flash", "Distance", "File", "Serial", "Location", "Artist", "Copyright",
];
// The order is a display preference of this app on this machine, like the
// cards' collapsed state, so it lives in localStorage beside them rather than
// in the catalog. Moving it to catalog `meta` (as the keymap is) would make it
// travel with the library; that needs two Rust commands and nothing else.
const TECH_ORDER_KEY = "sl.techCard.order";

/// The current order: the saved one, with any field it does not mention
/// (new since it was saved) slotted in at the end, and anything unknown dropped.
function techOrder() {
  let saved = null;
  try { saved = JSON.parse(localStorage.getItem(TECH_ORDER_KEY) || "null"); } catch (_) {}
  if (!Array.isArray(saved)) return TECH_FIELDS_DEFAULT.slice();
  const known = saved.filter((k) => TECH_FIELDS_DEFAULT.includes(k));
  return [...new Set([...known, ...TECH_FIELDS_DEFAULT])];
}

function setTechOrder(order) {
  try {
    if (order) localStorage.setItem(TECH_ORDER_KEY, JSON.stringify(order));
    else localStorage.removeItem(TECH_ORDER_KEY);
  } catch (_) {}
  paintTechCard();
  renderTechOrderEditor();
}

/// Rows sorted by the user's order; labels it doesn't know keep Rust's order
/// and go last.
function sortTechRows(rows) {
  const order = techOrder();
  const rank = (k) => (order.includes(k) ? order.indexOf(k) : order.length);
  return rows.map((r, i) => [r, i]).sort((a, b) => rank(a[0][0]) - rank(b[0][0]) || a[1] - b[1]).map(([r]) => r);
}

/// Returns the fetch's promise (resolved either way) so a caller can wait on it.
function renderTechCard(path) {
  const el = $("tech-card");
  if (!el) return Promise.resolve();
  const ask = ++techAsk;
  if (!path) {
    techRows = [];
    paintTechCard();
    return Promise.resolve();
  }
  return Bus.request("photo.shot.get", { path })
    .then((r) => r.rows)
    .then((rows) => {
      if (ask !== techAsk) return; // the photo changed while this was reading
      techRows = Array.isArray(rows) ? rows : [];
      paintTechCard();
    })
    .catch(() => {
      if (ask === techAsk) {
        techRows = [];
        paintTechCard();
      }
    });
}

/// Draw the card from `techRows` in the current order — on a new photo, and
/// again whenever the order changes in Settings.
function paintTechCard() {
  const el = $("tech-card");
  if (!el) return;
  if (!techRows.length) {
    el.hidden = true; // a JPEG, or nothing readable: no empty card
    el.innerHTML = "";
    return;
  }
  el.innerHTML = `
    <div class="dev-section-head" data-tech-toggle>
      <span>Technical</span><span class="chev">▾</span>
    </div>
    <div class="dev-section-body">
      ${sortTechRows(techRows)
        .map(([k, v]) => `<div class="info-row"><span class="info-k">${esc(k)}</span><span class="info-v">${esc(v)}</span></div>`)
        .join("")}
    </div>`;
  el.hidden = developTab !== "info";
  let collapsed = false;
  try { collapsed = localStorage.getItem(TECH_CARD_KEY) === "1"; } catch (_) {}
  el.classList.toggle("collapsed", collapsed);
  el.querySelector("[data-tech-toggle]").onclick = () => {
    const now = el.classList.toggle("collapsed");
    try { localStorage.setItem(TECH_CARD_KEY, now ? "1" : "0"); } catch (_) {}
  };
}

/// Settings → Develop: the Technical card's order, one row per field with a
/// drag handle (reorder-list.js; Alt+Up / Alt+Down from the keyboard). Like the keyboard shortcuts above it, a change applies and
/// saves at once rather than waiting for Save.
function renderTechOrderEditor() {
  const host = $("tech-order-editor");
  if (!host) return;
  const order = techOrder();
  host.innerHTML = order
    .map(
      (k, i) => `<div class="order-row">
        ${reorderHandleHtml(k, i, order.length)}
        <span class="order-pos">${i + 1}</span>
        <span class="order-name">${esc(k)}</span>
      </div>`
    )
    .join("");
  wireReorder(host, {
    onMove: (from, to) => {
      const next = techOrder();
      const [it] = next.splice(from, 1);
      next.splice(to, 0, it);
      setTechOrder(next); // draws the editor and the open card again; the helper puts the focus back on the moved row's handle
    },
  });
  const reset = $("tech-order-reset");
  if (reset) reset.onclick = () => setTechOrder(null);
}

/// Paint the nav and switch groups. Keeps the choice in localStorage, because
/// which group you work in is a habit, not a per-photo decision — and unlike
/// the flag filter it cannot hide anything from you: the photo is unaffected
/// and the other five groups are one click away.
function setDevelopTab(id) {
  if (id === "remove" && developTab !== "remove") removeTool.from = developTab; // Esc in the Remove tab goes back to where you were
  developTab = DEVELOP_TABS.some((t) => t.id === id) ? id : "light";
  try { localStorage.setItem(DEV_TAB_KEY, developTab); } catch (_) {}
  // A bypass belongs to the group you were looking at. Leaving it armed while
  // you move to another group would hold back edits you can no longer see the
  // button for, which reads as work that vanished.
  const wasBypassed = bypassTab !== null;
  bypassTab = null;
  buildDevelopPanel();
  paintBeforeNote(); // a hidden group's note goes with the group
  removeGuides(); // the spots' outlines are on the photo while the Remove tab is open, and only then (#913)
  if (wasBypassed) pushDevelop(); // put the held-back group back in the picture
}

/// Every non-slider value belongs to Shape — the crop rect, the quarter-turns
/// and the flips are all geometry. If a later group grows extras of its own
/// this becomes a per-key map; today one constant is honest.
const EXTRA_TAB = "shape";

/// Has anything in this group been changed from its default? Drives the dot on
/// the nav (JW 2026-08-23), so you can see at a glance which groups you have
/// touched without opening all six.
///
/// "Changed" means *differs from the default*, not "was edited": undoing a
/// slider back to where it started empties the dot again, which is the honest
/// reading — the group no longer affects the photo.
function tabDirty(tabId) {
  if (tabId === "masks") return (developState.masks || []).length > 0;
  if (tabId === "remove") return (developState.removals || []).length > 0;
  const slider = DEVELOP_SECTIONS.some(
    (s) => s.tab === tabId && s.rows.some((r) => developState[r.k] !== r.def)
  );
  if (slider) return true;
  if (tabId !== EXTRA_TAB) return false;
  return Object.keys(DEVELOP_EXTRA_DEFAULTS).some(
    (k) => developState[k] !== DEVELOP_EXTRA_DEFAULTS[k]
  );
}

/// The develop state as the RENDERER should see it: the real values, except
/// for a group being held back, whose values read as their defaults.
///
/// Only the render goes through this. `saveDevelop` still writes the real
/// `developState`, so a bypass can never be persisted, and the crop readout and
/// diagram still read the real values, so they keep telling the truth about the
/// crop while you are looking at the picture without it.
function effectiveEdit() {
  if (beforeAll) return {}; // the whole-photo Before (#1092): an EMPTY edit, what an agent's `original: true` renders; the sliders and the saved edit are untouched
  if (!bypassTab) return developState;
  const e = { ...developState };
  DEVELOP_SECTIONS.filter((s) => s.tab === bypassTab).forEach((s) =>
    s.rows.forEach((r) => (e[r.k] = r.def))
  );
  if (bypassTab === EXTRA_TAB) Object.assign(e, DEVELOP_EXTRA_DEFAULTS);
  return e;
}

/// Hide the current group's changes from the picture, or show them again (Utilities' "Hide Light changes").
function toggleBypass() {
  bypassTab = bypassTab === developTab ? null : developTab;
  paintBeforeNote();
  pushDevelop();
}

/// Reset the whole visible group to its defaults — one undo entry, saved.
/// Distinct from each section's own "reset" link: a group can hold more than
/// one section (Light holds Light and Tone curve), and this clears all of them.
function resetGroup() {
  commitUndoSnapshot({ ...developState });
  DEVELOP_SECTIONS.filter((s) => s.tab === developTab).forEach((s) =>
    s.rows.forEach((r) => {
      developState[r.k] = r.def;
      const sl = document.querySelector(`[data-slider="${r.k}"]`);
      if (sl) sl.value = valueToPos(r, r.def);
      const out = document.querySelector(`[data-out="${r.k}"]`);
      const fmt = r.fmt || ((x) => `${x > 0 && r.min < 0 ? "+" : ""}${Math.round(x)}`);
      if (out) out.textContent = fmt(r.def);
    })
  );
  if (developTab === EXTRA_TAB) Object.assign(developState, DEVELOP_EXTRA_DEFAULTS);
  if (DEVELOP_SECTIONS.some((s) => s.tab === developTab && touchesAuto(s.rows))) developState.auto = null;
  pushDevelop();
  saveDevelop();
}

/// Refresh just the groups' "changed" bars (#1083). Called from the render pump, so it runs on every
/// drag tick — hence toggling a class on eight nodes rather than re-rendering
/// the nav.
function updateTabStates() {
  paintNeedsFirst();
  paintBeforeButton(); // dimmed until there is an edit to compare with (#1142)
  // the colour mixer's chips and the grading's wheel tabs carry a dot while their values are set (#79)
  document.querySelectorAll("[data-mixer-band]").forEach((c) => c.classList.toggle("set", ["hue", "sat", "lum"].some((p) => !!developState[`hsl_${p}_${c.dataset.mixerBand}`])));
  document.querySelectorAll("[data-grade-wheel]").forEach((c) => c.classList.toggle("set", ["hue", "sat", "lum"].some((p) => !!developState[`grading_${c.dataset.gradeWheel}_${p}`])));
  const nav = $("dev-tabs");
  if (!nav) return;
  nav.querySelectorAll("[data-tab]").forEach((b) => b.classList.toggle("changed", tabDirty(b.dataset.tab)));
  const art = $("art-filters-open");
  if (art) art.classList.toggle("changed", !!developState.art_filter);
}

/// The ninth button, with the groups but not one of them (#1145): it opens a screen, and the group shown stays.
function artFiltersButtonHtml() {
  return `<button type="button" class="nav-tab choice" id="art-filters-open" title="Finished looks for this photo: pick one, set its strength, apply it">${HEADER_ICONS.tabArt}<span>Art filters</span></button>`;
}

function renderDevelopTabs() {
  const nav = $("dev-tabs");
  if (!nav) return;
  // An icon above the label; the current group is .on, a group with changes .changed (the choice convention, #1083). Info has nothing to change, so it never has the bar.
  nav.innerHTML = DEVELOP_TABS.map(
    (t) =>
      `<button type="button" class="nav-tab choice${t.id === developTab ? " on" : ""}" role="tab" data-tab="${t.id}" title="${esc(t.tip)}"
               aria-selected="${t.id === developTab}">${HEADER_ICONS[t.icon]}<span>${esc(t.label)}</span></button>`
  ).join("") + artFiltersButtonHtml();
  nav.onclick = (e) => {
    if (e.target.closest("#art-filters-open")) return openArtFilters();
    const b = e.target.closest("[data-tab]");
    if (b) setDevelopTab(b.dataset.tab);
  };
  updateTabStates();
  renderGroupActions();
}

/// The row under the nav, acting on whichever group is shown (#681): a Utilities menu (Reset, Copy settings, Paste
/// settings, Copy vibe, Apply vibe) and the Before / After button. Per STYLE.md's screen layout this is the
/// actions row. The menu's card is an overlay over Develop, so while it is open the photo's native window is held
/// out of the way (`develop-utilities`), like the Tasks panel.
///
/// **"Before"** rather than JW's working name "Applied": the button says what
/// you will SEE when you press it, which is how every other toggle in a photo
/// app is labelled, and "applied" describes the state you are leaving rather
/// than the one you are going to. It flips to "After" while held back, so the
/// label always names the thing one press away. (One string if you prefer
/// Bypass / Off / Mute — the mechanism does not care.)
///
/// Hidden on Info, which has nothing to reset and nothing to hold back.
function renderGroupActions() {
  const host = $("group-actions");
  if (!host) return;
  host.hidden = false;
  // Info has nothing to hold back, so no Before / After there; the menu stays (Copy settings and the vibes work from it).
  // Before / After on the left, Utilities alone at the right end of the row (#804, STYLE.md).
  host.innerHTML = (developTab === "info" ? "" : bypassButtonHtml()) + headerMenuHtml("develop-utilities", "Utilities", "utilities", developUtilitiesCardHtml());
  wireHeaderMenus(host);
  const menu = host.querySelector(".hmenu");
  const card = menu.querySelector(".hcard");
  // The rows read the clipboard and the vibes as they are now, each time the menu opens.
  menu.querySelector(".hbtn").addEventListener("click", () => {
    card.innerHTML = developUtilitiesCardHtml();
    wireDevelopUtilities(card);
  }, true);
  wireDevelopUtilities(card);
  new MutationObserver(() => suspendViewportForOverlay(!card.hidden, "develop-utilities", card)).observe(card, { attributes: true, attributeFilter: ["hidden"] });
  if ($("group-bypass")) $("group-bypass").onclick = developBeforeToggle;
  paintBeforeButton();
  renderAutoBar();
}

/// The Auto button and its card (#864), above the first slider group on every tab that has sliders (not Info, and not Masks, which has its own scope). A click
/// on Auto runs it on this photo with the saved options (`autoParts`, the same ones the stack drawer's Auto buttons read); the arrow opens the
/// card: a box for Exposure, Tone, Colour and Texture, and the Strength of the run (white balance is Settings > Develop's "Auto corrects white balance", #1069). An option that is off leaves its sliders or its mask exactly as they are; with
/// every box off the button is off, and says so.
const AUTO_PART_ROWS = [
  ["exposure", "Exposure", "How bright the photo is"],
  ["tone", "Tone", "Contrast, Highlights, Shadows, Whites, Blacks"],
  ["colour", "Colour", "Vibrance, Saturation"],
  ["texture", "Texture", "A mask that adds Texture where the photo wants it"],
];

function autoBarHtml() {
  const rows = AUTO_PART_ROWS.map(([k, name, note]) => `<label class="hrow auto-part"><input type="checkbox" data-auto-part="${k}"> <span>${esc(name)}<small>${esc(note)}</small></span></label>`).join("");
  return `<div class="auto-split">
      <button type="button" class="hbtn auto-go" id="dev-auto-go"><span class="auto-icon">${HEADER_ICONS.wand}</span><span>Auto</span></button>
      <div class="hmenu" data-menu="develop-auto">
        <button type="button" class="hbtn auto-caret" id="menu-develop-auto" aria-haspopup="true" aria-expanded="false" title="What Auto changes">${HEADER_ICONS.caret || "\u25be"}</button>
        <div class="hcard" id="card-develop-auto" role="group" aria-label="What Auto changes" hidden>
          ${rows}
          <div class="hsep"></div>
          <label class="auto-card-strength" title="${esc(AUTO_WORDS.strengthTitle)}"><span>${esc(AUTO_WORDS.strength)}<output id="dev-auto-card-out"></output></span><input type="range" id="dev-auto-card-strength" min="0" max="100" step="1" value="100"></label>
        </div>
      </div>
    </div>`;
}

/// Draw the bar for the tab showing (or hide it), and wire it. The boxes and the button are brought up to date by [`paintAutoBar`] (which does not rebuild:
/// the card stays open while a box is ticked).
function renderAutoBar() {
  const host = $("dev-autobar");
  if (!host) return;
  const show = developTab !== "info" && developTab !== "masks" && developTab !== "remove";
  host.hidden = !show;
  if (!show) {
    host.innerHTML = "";
    return;
  }
  host.innerHTML = autoBarHtml();
  wireHeaderMenus(host);
  $("dev-auto-go").onclick = () => {
    closeHeaderMenus();
    autoTone("button");
  };
  host.querySelectorAll("[data-auto-part]").forEach((box) => {
    box.onchange = () => setAutoParts({ [box.dataset.autoPart]: box.checked });
  });
  const slider = $("dev-auto-card-strength");
  slider.oninput = () => {
    setAutoFixStrength(Number(slider.value));
    $("dev-auto-card-out").textContent = `${autoFixStrength}%`;
  };
  slider.onchange = () => {
    if (developState.auto) setAutoStrength(autoFixStrength);
  };
  paintAutoBar();
}

/// Bring the Auto bar up to date with the saved options: the boxes, the Strength, and the button (off, with its reason, when nothing is chosen).
function paintAutoBar() {
  const host = $("dev-autobar");
  if (!host || host.hidden || !$("dev-auto-go")) return;
  host.querySelectorAll("[data-auto-part]").forEach((box) => (box.checked = !!autoParts[box.dataset.autoPart]));
  const go = $("dev-auto-go");
  const any = autoPartsAny();
  const finished = !!currentDevelopPath && !isRawPath(currentDevelopPath); // #1143: Auto is for raw photos
  go.disabled = !any || finished;
  // working or failed (#1009): the wand's own slot shows it (CSS on these two attributes), so nothing on the page moves
  const busy = autoBusyHas(currentDevelopPath);
  const why = busy ? null : autoFailedWhy(currentDevelopPath);
  if (go.getAttribute("aria-busy") !== String(busy)) go.setAttribute("aria-busy", String(busy));
  if (go.getAttribute("data-failed") !== String(!!why)) go.setAttribute("data-failed", String(!!why));
  const tip = finished ? AUTO_WORDS.rawOnly : !any ? AUTO_WORDS.nothing : busy ? AUTO_WORDS.working : why ? AUTO_WORDS.failed(why) : "Run Auto on this photo with the parts ticked in its card (the arrow)";
  if (go.title !== tip) go.title = tip;
  const slider = $("dev-auto-card-strength");
  if (slider && document.activeElement !== slider) slider.value = String(autoFixStrength);
  $("dev-auto-card-out").textContent = `${autoFixStrength}%`;
}

/// The Before / After button: the whole photo without any edit (#1142), the same state as the \ key. Painted by [`paintBeforeButton`].
function bypassButtonHtml() {
  return `<button type="button" class="btn-secondary" id="group-bypass"></button>`;
}

/// An eye and "Before", or a struck-through eye and "After" while the unedited photo shows. Dimmed when there is no edit to compare with, and while the
/// crop tool owns the picture. The words are written only when they change (this runs on every drag tick).
function paintBeforeButton() {
  const b = $("group-bypass");
  if (!b) return;
  const edited = DEVELOP_TABS.some((t) => tabDirty(t.id));
  const off = !beforeAll && (!edited || cropToolOn);
  const title = beforeAll ? "Show your edit again" : cropToolOn ? "Close the crop tool to compare" : edited ? "See the photo without any of your edits" : "There are no edits to compare with";
  if (b.disabled !== off) b.disabled = off;
  if (b.title !== title) b.title = title;
  if (b.dataset.before === String(beforeAll)) return;
  b.dataset.before = String(beforeAll);
  b.classList.toggle("on", beforeAll);
  b.innerHTML = `${HEADER_ICONS[beforeAll ? "eyeOff" : "eye"]}<span>${beforeAll ? "After" : "Before"}</span>`;
}

/// The Utilities card's rows. Reset names the group it resets, and is off on Info; Paste is off until something is
/// copied; Apply vibe is off with no vibes saved.
function developUtilitiesCardHtml() {
  const tab = DEVELOP_TABS.find((t) => t.id === developTab) || DEVELOP_TABS[0];
  const key = (name) => {
    try {
      return keyLabel((KEYMAP[name] || [""])[0]);
    } catch {
      return "";
    }
  };
  const row = (id, icon, label, { off = false, title = "", kbd = "" } = {}) =>
    `<button type="button" class="hrow hrow-act" id="${id}"${off ? " disabled" : ""} title="${esc(title)}">${HEADER_ICONS[icon]}<span>${esc(label)}</span>${kbd ? `<kbd>${esc(kbd)}</kbd>` : ""}</button>`;
  const copied = typeof settingsClipboard !== "undefined" && !!settingsClipboard;
  const anyVibe = typeof vibeList !== "undefined" && vibeList.length > 0;
  return (
    row("util-reset", "restore", `Reset ${tab.label}`, { off: developTab === "info", title: `Put every control in ${tab.label} back to its default` }) +
    row("util-hide-group", bypassTab ? "eyeOff" : "eye", `${bypassTab ? "Show" : "Hide"} ${tab.label} changes`, {
      off: developTab === "info" || (!bypassTab && !tabDirty(developTab)),
      title: bypassTab ? `Put the ${tab.label} changes back in the picture` : `See the photo without the ${tab.label} changes, keeping the rest`,
    }) +
    row("settings-copy", "copy", "Copy settings", { title: PASTE_WORDS.copyButtonTitle, kbd: key("copySettings") }) +
    row("settings-paste", "clipboard", "Paste settings", { off: !copied, title: copied ? PASTE_WORDS.pasteTitle : "Copy settings first", kbd: key("pasteSettings") }) +
    row("util-save-vibe", "bookmarkPlus", "Copy vibe\u2026", { title: "Keep this photo's settings under a name" }) +
    row("util-apply-vibe", "bookmark", "Apply vibe\u2026", { off: !anyVibe, title: anyVibe ? "Apply a saved vibe to this photo" : "No vibes saved yet" })
  );
}

/// The card's acts. Each closes the menu first, so a card it opens is the only thing over the photo.
function wireDevelopUtilities(card) {
  const on = (id, fn) => {
    const b = card.querySelector(`#${id}`);
    if (b) b.onclick = () => {
      closeHeaderMenus();
      fn();
    };
  };
  on("util-reset", resetGroup);
  on("util-hide-group", toggleBypass);
  on("settings-copy", () => openCopyCard());
  on("settings-paste", () => pasteSettings(currentDevelopPath ? [currentDevelopPath] : []));
  on("util-save-vibe", () => openVibeCard("save"));
  on("util-apply-vibe", () => openVibeCard("apply"));
}

/// Sections the user has opened or closed, by index into DEVELOP_SECTIONS. The
/// panel is rebuilt on every group switch, so the choice lives here rather than
/// on the DOM; a section never toggled falls back to its own default.
// (sectionCollapsed, section index -> collapsed, is view.prefs.sectionCollapsed)

/// How much of each colour the photo has (#1081): the eight band shares (0 to 1) of the last histogram read that asked for them, in HSL_BANDS' order;
/// null until one has come. The pies are drawn from these.
// loose: the last measurement of the open photo, a cache the next histogram read replaces: never saved, in no edit and no undo step
let bandShares = null;
/// Under this share of every colour the photo has no colour to speak of (a grey photo): every dot shows empty.
const PIE_FLOOR = 0.005;

/// A band's pie: the dot filled, from 12 o'clock clockwise, by its share over the largest share (the most present colour fills its dot); the rest is
/// the same colour muted.
function pieBackground(rgb, share, most) {
  const fill = bandShares && most >= PIE_FLOOR ? Math.max(0, Math.min(1, share / most)) * 100 : 0;
  return `conic-gradient(${rgb} 0 ${fill.toFixed(1)}%, color-mix(in srgb, ${rgb} 35%, var(--raised)) ${fill.toFixed(1)}% 100%)`;
}

/// The chip's title: the name, the true share of the photo when known, and whether it is changed.
function mixerChipTitle(name, i, set) {
  const s = bandShares ? bandShares[i] : null;
  const share = s == null ? "" : s < 0.01 ? ": under 1% of the photo" : `: ${Math.round(s * 100)}% of the photo`;
  return `${name}${share}${set ? " (changed)" : ""}`;
}

/// The colour mixer's chips: one per colour, a dot on the ones that are set; the chosen one's three sliders are drawn below (#79). Each colour's dot is
/// a pie of how much of it the photo has (#1081).
function mixerExtrasHtml() {
  const most = bandShares ? Math.max(...bandShares) : 0;
  return `<div class="pick-chips" role="tablist" aria-label="Colour">${HSL_BANDS.map(([band, name, rgb], i) => {
    const set = ["hue", "sat", "lum"].some((p) => developState[`hsl_${p}_${band}`] != null && developState[`hsl_${p}_${band}`] !== 0);
    return `<button type="button" role="tab" class="pick-chip${band === mixerBand ? " on" : ""}${set ? " set" : ""}" data-mixer-band="${band}" aria-selected="${band === mixerBand}" title="${mixerChipTitle(name, i, set)}"><span class="swatch" style="background:${pieBackground(rgb, bandShares ? bandShares[i] : 0, most)}"></span></button>`;
  }).join("")}</div>`;
}

/// Is the Color Mixer on screen (its chips are in the panel)? The shares are asked for only then.
function mixerOpen() {
  return onScreen("develop") && !!document.querySelector("[data-mixer-band]");
}

/// Redraw the eight pies and titles from `bandShares` without rebuilding the panel (a read came back).
function paintMixerPies() {
  const most = bandShares ? Math.max(...bandShares) : 0;
  document.querySelectorAll("[data-mixer-band]").forEach((c) => {
    const i = HSL_BANDS.findIndex((b) => b[0] === c.dataset.mixerBand);
    if (i < 0) return;
    const sw = c.querySelector(".swatch");
    if (sw) sw.style.background = pieBackground(HSL_BANDS[i][2], bandShares ? bandShares[i] : 0, most);
    c.title = mixerChipTitle(HSL_BANDS[i][1], i, c.classList.contains("set"));
  });
}

/// Which band the photo is showing the place of (0 = none): sent to the render thread only when it changes (#1081, view state like the mask overlay).
// loose: the cursor last set on the viewport, to skip a repeat write
let bandOverlayShown = 0;
function showBandOverlay(band) {
  if (band === bandOverlayShown) return;
  bandOverlayShown = band;
  invoke("set_band_overlay", { band }).catch(() => {});
}

/// The colour grading's wheel chooser: Shadows, Midtones, Highlights, Global, a dot on the ones that are set (#79).
function gradingExtrasHtml() {
  return `<div class="pick-tabs" role="tablist" aria-label="Wheel">${GRADE_WHEELS.map(([wheel, name]) => {
    const set = ["hue", "sat", "lum"].some((p) => developState[`grading_${wheel}_${p}`]);
    return `<button type="button" role="tab" class="pick-tab${wheel === gradeWheel ? " on" : ""}${set ? " set" : ""}" data-grade-wheel="${wheel}" aria-selected="${wheel === gradeWheel}">${name}</button>`;
  }).join("")}</div>`;
}

/// Choosing a colour or a wheel only changes which sliders show: no edit, no undo step.
function wireColourPickers(host) {
  // the panel was rebuilt: a chip that had the pointer may be gone, and its leave never comes
  showBandOverlay(0);
  host.querySelectorAll("[data-mixer-band]").forEach((b) => {
    b.addEventListener("click", () => {
      mixerBand = b.dataset.mixerBand;
      buildDevelopPanel();
    });
    // hovering (or focusing) a colour shows where it is in the photo (#1081)
    const band = () => HSL_BANDS.findIndex((x) => x[0] === b.dataset.mixerBand) + 1;
    b.addEventListener("mouseenter", () => showBandOverlay(band()));
    b.addEventListener("mouseleave", () => showBandOverlay(0));
    b.addEventListener("focus", () => showBandOverlay(band()));
    b.addEventListener("blur", () => showBandOverlay(0));
  });
  // the panel shows the mixer: ask for the shares now (the next reads carry them while it stays)
  if (host.querySelector("[data-mixer-band]")) refreshHistogram("mixer");
  host.querySelectorAll("[data-grade-wheel]").forEach((b) =>
    b.addEventListener("click", () => {
      gradeWheel = b.dataset.gradeWheel;
      buildDevelopPanel();
    })
  );
}


/// #1079: sliders that do nothing until another is set (the shader multiplies by the parent): the hint to show while the parent is at its start, else null.
/// The row stays usable (a value can be set ahead); it is dimmed and says what to set first.
function needsFirst(k) {
  const zero = (p) => !(Math.abs(developState[p] || 0) > 0);
  if (k === "vignette_midpoint" || k === "vignette_feather" || k === "vignette_roundness") return zero("vignette_amount") ? "Set Shading first" : null;
  if (k === "sharpen_radius" || k === "sharpen_masking") return zero("sharpen_amount") ? "Set Amount first" : null;
  const wheel = /^grading_(shadows|midtones|highlights|global)_hue$/.exec(k);
  if (wheel) return zero(`grading_${wheel[1]}_sat`) ? "Set Saturation first" : null;
  if (k === "grading_blending" || k === "grading_balance") {
    return ["shadows", "midtones", "highlights", "global"].every((w) => zero(`grading_${w}_sat`)) ? "Set a wheel's Saturation first" : null;
  }
  return null;
}

/// Dim the rows that wait on another slider and say which, from the values now in developState. Cheap: called with every dot refresh.
/// While the camera's preview is still up (the picture not ready) a moved slider is dimmed too and says it applies when the photo opens: its value is kept
/// and drawn then (touchedBeforePicture), but the preview shows no grading, so the move would otherwise seem to do nothing (#1079).
function paintNeedsFirst(root = document.getElementById("develop-controls")) {
  const waiting = !developPictureReady && touchedBeforePicture;
  const rows = waiting ? DEVELOP_SECTIONS.flatMap((s) => s.rows || []) : [];
  if (!root) return;
  root.querySelectorAll(".control[data-k]").forEach((c) => {
    const row = waiting ? rows.find((r) => r.k === c.dataset.k) : null;
    const why = needsFirst(c.dataset.k) || (row && developState[row.k] != null && developState[row.k] !== row.def ? "Applies once the photo finishes loading" : null);
    c.classList.toggle("needs-first", !!why);
    const hint = c.querySelector(".needs-hint");
    if (hint) hint.textContent = why || "";
  });
}

/// One slider row's markup: its label, its value as the photo has it, and the range input (wired by the panel's renderer).
function rowHtml(r) {
  const fmt = r.fmt || ((v) => `${v > 0 && r.min < 0 ? "+" : ""}${Math.round(v)}`);
  // The photo's value, not the default: the panel is rebuilt on every group
  // switch and the picture is already rendered with developState.
  const cur = developState[r.k] != null ? developState[r.k] : r.def;
  return `
          <div class="control ${r.soon ? "soon" : ""}${needsFirst(r.k) ? " needs-first" : ""}" data-k="${r.k}" title="${esc(r.tip || r.label)}">
            <label>
              <span>${esc(r.label)}</span>
              <output data-out="${r.k}">${fmt(cur)}</output>
            </label>
            <input type="range" data-slider="${r.k}"${r.ramp ? ` data-ramp="${r.ramp}"` : ""}
                   min="0" max="1" step="0.0002" value="${valueToPos(r, cur)}">
            <small class="needs-hint">${esc(needsFirst(r.k) || "")}</small>
          </div>`;
}

function buildDevelopPanel() {
  const host = $("develop-controls");
  if (!host) return;
  renderDevelopTabs();
  // The colour-profile picker belongs to Color: it changes the picture the
  // sliders act on, so it sits with them rather than floating above every group.
  const picker = $("profile-picker");
  if (picker) picker.hidden = developTab !== "color";
  renderProfilePicker();
  // Info is the card, not sliders — show one or the other, never both.
  const card = $("info-card");
  if (card) card.hidden = developTab !== "info" || !card.innerHTML;
  const tech = $("tech-card");
  if (tech) tech.hidden = developTab !== "info" || !tech.innerHTML;
  if (developTab !== "masks" && typeof maskScopeOff === "function") maskScopeOff(); // one mask's settings hid the histogram and the tabs (#853)
  if (developTab === "info") {
    host.innerHTML = "";
    return;
  }
  if (developTab === "masks") {
    renderMasksPanel(host); // ui/masks.js: the masks are not slider rows
    return;
  }
  if (developTab === "remove") {
    renderRemovePanel(host); // ui/remove.js: the spots are not slider rows
    if (typeof maskModels !== "undefined" && !maskModels) loadMaskModels().then(() => developTab === "remove" && renderRemovePanel(host)); // the Remove model's state, for the download line
    return;
  }
  if (typeof maskOverlayOff === "function") maskOverlayOff(); // leaving the Masks tab takes the red overlay off
  // `si` must stay the index into DEVELOP_SECTIONS, not into the filtered list:
  // the reset buttons and the collapse toggles address sections by it.
  host.innerHTML = DEVELOP_SECTIONS.map((s, si) => [s, si])
    .filter(([s]) => s.tab === developTab)
    .map(([s, si]) => {
    const rows = s.rows
      .filter((r) => !s.shown || s.shown(r))
      .map(rowHtml)
      .join("");
    return `
      <section class="dev-section ${(sectionCollapsed.has(si) ? sectionCollapsed.get(si) : s.collapsed) ? "collapsed" : ""}" data-si="${si}">
        <div class="dev-section-head" data-toggle="${si}">
          <span>${esc(s.title)}</span>
          <button class="btn small dev-reset" data-reset="${si}" title="Reset this section">reset</button>
          <span class="chev">▾</span>
        </div>
        <div class="dev-section-body">
          ${s.note ? `<div class="dev-note">${esc(s.note)}</div>` : ""}
          ${s.extras === "geometry" ? geometryExtrasHtml() : ""}
          ${s.extras === "wb" ? wbExtrasHtml() : ""}
          ${s.extras === "auto" ? autoExtrasHtml() : ""}
          ${s.extras === "mixer" ? mixerExtrasHtml() : ""}
          ${s.extras === "grading" ? gradingExtrasHtml() : ""}
          ${rows}
          ${s.extrasAfter === "trained" ? trainedExtrasHtml() : ""}
        </div>
      </section>`;
    })
    .join("");

  host.querySelectorAll("input[data-slider]").forEach((sl) => {
    sl.addEventListener("input", () => {
      // One undo entry per drag (or per arrow-key nudge), not per drag-pixel
      // tick: snapshot only on the first "input" since the last commit.
      if (dragUndoSnapshot === null) dragUndoSnapshot = { ...developState };
      const k = sl.dataset.slider;
      const row = DEVELOP_SECTIONS.flatMap((s) => s.rows).find((r) => r.k === k);
      const v = posToValue(row, parseFloat(sl.value));
      developState[k] = v;
      const fmt = row.fmt || ((x) => `${x > 0 && row.min < 0 ? "+" : ""}${Math.round(x)}`);
      host.querySelector(`[data-out="${k}"]`).textContent = fmt(v);
      if (!devSpan.at) {
        devSpan.at = performance.now(); // #920: when, and which control, the next frame is for
        devSpan.key = k;
      }
      devSpan.last = performance.now(); // #1170: the newest move, and how many the next send stands for
      devSpan.moves++;
      pushDevelop();
    });
    // #1170: only a held pointer is a drag (a key or the wheel is not): a slow card may draw those frames smaller.
    sl.addEventListener("pointerdown", () => { devSpan.held = true; });
    for (const over of ["pointerup", "pointercancel", "lostpointercapture", "change", "blur"]) sl.addEventListener(over, () => { devSpan.held = false; });
    // Persist on release only — input fires per drag pixel, change once.
    sl.addEventListener("change", () => {
      commitUndoSnapshot(dragUndoSnapshot);
      dragUndoSnapshot = null;
      saveDevelop();
    });
    // Double-click a slider to reset that one control.
    sl.addEventListener("dblclick", () => {
      const row = DEVELOP_SECTIONS.flatMap((s) => s.rows).find((r) => r.k === sl.dataset.slider);
      commitUndoSnapshot({ ...developState });
      developState[row.k] = row.def;
      sl.value = valueToPos(row, row.def);
      const out = host.querySelector(`[data-out="${row.k}"]`);
      const fmt = row.fmt || ((x) => `${x > 0 && row.min < 0 ? "+" : ""}${Math.round(x)}`);
      if (out) out.textContent = fmt(row.def);
      pushDevelop();
      saveDevelop();
    });
  });

  wireGeometry(host);
  wireWbEyedropper(host);
  wireAuto(host);
  wireTrained(host);
  wireColourPickers(host);

  host.querySelectorAll("[data-toggle]").forEach((h) => {
    h.addEventListener("click", (e) => {
      if (e.target.matches("[data-reset]")) return;
      const sec = h.closest(".dev-section");
      sectionCollapsed.set(Number(sec.dataset.si), sec.classList.toggle("collapsed"));
    });
  });
  host.querySelectorAll("[data-reset]").forEach((b) => {
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      const sec = DEVELOP_SECTIONS[Number(b.dataset.reset)];
      commitUndoSnapshot({ ...developState });
      // A section's non-slider values (the crop rect, quarter-turns, flips) are
      // part of that section and have to reset with it.
      if (sec.extras === "geometry") Object.assign(developState, DEVELOP_EXTRA_DEFAULTS);
      sec.rows.forEach((r) => {
        developState[r.k] = r.def;
        const sl = host.querySelector(`[data-slider="${r.k}"]`);
        if (sl) sl.value = valueToPos(r, r.def);
        const out = host.querySelector(`[data-out="${r.k}"]`);
        const fmt = r.fmt || ((x) => `${x > 0 && r.min < 0 ? "+" : ""}${Math.round(x)}`);
        if (out) out.textContent = fmt(r.def);
      });
      if (touchesAuto(sec.rows)) developState.auto = null;
      pushDevelop();
      saveDevelop();
    });
  });
}

// ---- persistence -------------------------------------------------------
// Edits save per photo into the catalog: debounced ~400 ms after a slider
// release (never per drag pixel), flushed before switching photos.

// (currentDevelopPath, the photo open, is view.develop.photo; the four below are view.develop.life)
// loose: a timer or a request token: bookkeeping for one async job, not state
let saveTimer = null;
/// True once the current photo's stored edit has been applied to the panel.
/// Opening a photo puts the sliders at defaults until open_image replies with
/// its edit; a save or history entry made in that gap would store "defaults +
/// that one change" as the photo's whole edit, wiping its crop and white
/// balance (audit DEV-1). While false, no develop_save and no develop.set is
/// made for the photo, and undo/redo are refused.
/// A change to the photo that arrived (develop.changed) before its edit loaded.
/// It is newer than what the open reply read, so it wins over the reply's edit.

// ---- the edit before the picture (#251) ----------------------------------
// JW: "Start loading the photo settings on mouseover or for items in develop that
// are one or two right or left arrows away ... Freeze the sliders instead of
// greying anything out." A photo's stored edit is one cheap catalog read
// (develop_peek); its picture is a decode. So the edit is read ahead and kept
// briefly, the sliders take it as soon as it is known, and the picture catches up.

/// Whether the open photo's picture is on screen. Until it is, a change to the
/// panel is kept and shown but not rendered (there is nothing to render it on,
/// or the previous photo is still up); the open reply renders it.
/// A change was made (or arrived) while the picture was not ready: the reply
/// must render the panel as it stands rather than replace it with the stored edit.

const PEEK_TTL_MS = 20000; // a cached edit is trusted this long...
const PEEK_MAX = 12; // ...and only this many are kept
const peekKey = (p) => pathKey(p);
// loose: a cache of backend answers, rebuilt when asked: not view or data
const peekCache = new Map(); // key -> { edit, at }
// loose: a queue or set of work in flight: bookkeeping, not state
const peekInflight = new Map(); // key -> Promise
// loose: a timer or a request token: bookkeeping for one async job, not state
let peekEpoch = 0; // bumped by every drop, so a read begun before it is not cached

/// Writes of a photo's edit that have been sent and not yet answered, by key. A
/// read of that photo in the gap would see the OLD edit, so none is made or kept.
// loose: a queue or set of work in flight: bookkeeping, not state
const writesInFlight = new Map();
// loose: a queue or set of work in flight: bookkeeping, not state
const writePromises = new Map(); // key -> the writes' promises, for writesSettled

/// Note a write of `path`'s edit until it settles; its answer drops anything
/// read meanwhile. Returns the promise, so callers keep their own handling.
function trackWrite(path, promise) {
  const k = peekKey(path);
  writesInFlight.set(k, (writesInFlight.get(k) || 0) + 1);
  const settled = promise.then(() => {}, () => {});
  (writePromises.get(k) || writePromises.set(k, new Set()).get(k)).add(settled);
  const done = () => {
    const n = (writesInFlight.get(k) || 1) - 1;
    if (n > 0) writesInFlight.set(k, n);
    else writesInFlight.delete(k);
    const set = writePromises.get(k);
    if (set) {
      set.delete(settled);
      if (!set.size) writePromises.delete(k);
    }
    dropPeek(path);
  };
  settled.then(done);
  return promise;
}

/// Resolves when every write of `path`'s edit sent so far has settled.
/// How long an open waits for a save of its photo, and for the re-read after it,
/// before using the reply as it is. Long enough for a slow drive; ui-smoke sets
/// it low for its run so fixtures that never answer don't eat its time budget.
// loose: a tuning constant that a test shortens
let WRITE_SETTLE_MS = 2000;

/// Bounded: a write that never answers must not hold an open for ever.
function writesSettled(path, ms = WRITE_SETTLE_MS) {
  const all = Promise.all([...(writePromises.get(peekKey(path)) || [])]);
  return Promise.race([all, new Promise((r) => setTimeout(r, ms))]);
}

const writePending = (path) => writesInFlight.has(peekKey(path));

/// Forget what is known of a photo's edit (it was just saved, undone or redone).
function dropPeek(path) {
  peekEpoch++;
  const k = peekKey(path);
  peekCache.delete(k);
  peekInflight.delete(k);
}

/// Take every spot off the open photo (#1049, the palette's "clear spots"): the agent's develop.remove.run with an empty list, one undo step. Says how many
/// went, or that there were none.
async function clearOpenSpots() {
  const path = currentDevelopPath;
  if (!path) return false;
  const edit = await peekEdit(path);
  const n = edit && Array.isArray(edit.removals) ? edit.removals.length : 0;
  if (!n) {
    showKeyHint("This photo has no spots removed");
    return false;
  }
  try {
    await Bus.request("develop.remove.run", { path, spots: [], mode: "set", actor: "user" });
  } catch (e) {
    showKeyHint(`Couldn't clear the spots: ${String(e).replace(/^Error: /, "")}`);
    return false;
  }
  dropPeek(path);
  showKeyHint(`Cleared ${n} spot${n === 1 ? "" : "s"} (Ctrl+Z brings ${n === 1 ? "it" : "them"} back)`);
  return true;
}

/// The photo's stored edit (null: none), from the cache when it is fresh.
function peekEdit(path) {
  const k = peekKey(path);
  const hit = peekCache.get(k);
  if (hit && Date.now() - hit.at < PEEK_TTL_MS) return Promise.resolve(hit.edit);
  if (peekInflight.has(k)) return peekInflight.get(k);
  const epoch = peekEpoch;
  const p = Bus.request("develop.edit.get", { path })
    .then((r) => r.edit)
    .then((edit) => {
      const e = edit == null ? null : edit;
      if (epoch === peekEpoch && !writePending(path)) {
        peekCache.delete(k);
        peekCache.set(k, { edit: e, at: Date.now() });
        while (peekCache.size > PEEK_MAX) peekCache.delete(peekCache.keys().next().value);
      }
      return e;
    })
    .finally(() => {
      if (peekInflight.get(k) === p) peekInflight.delete(k);
    });
  peekInflight.set(k, p);
  return p;
}

/// Read these photos' edits ahead of need (hover, or the frames an arrow or two
/// away). Edits only: no decode.
function prefetchEdits(paths) {
  for (const path of paths) if (!writePending(path)) peekEdit(path).catch(() => {});
}

if (window.Bus) {
  window.Bus.on("develop.saved", (p) => p && p.path && dropPeek(p.path));
  window.Bus.on("develop.changed", (p) => p && p.path && dropPeek(p.path));
}

/// The stored edit was read before the picture was: put it on the panel.
function applyPeekedEdit(edit) {
  const heldBack = pendingDevelopEdit != null;
  const e = pendingDevelopEdit ?? edit;
  pendingDevelopEdit = null;
  applyDevelop(e); // null = every slider at its default
  markEditLoaded();
  if (heldBack) touchedBeforePicture = true; // newer than the read: the picture must show it
}

/// The open reply arrived: the picture is on screen.
function applyOpenReply(res) {
  developPictureReady = true;
  if (!developEditLoaded) {
    applyOpenedEdit(res); // the early read did not answer: the reply carries the edit
  } else if (touchedBeforePicture) {
    touchedBeforePicture = false;
    pushDevelop(); // changed meanwhile: render the panel as it stands
  } else {
    applyDevelop(res.edit); // untouched: the reply's edit is the truth (the read may have been stale)
  }
}

// Frozen, not greyed: while the photo's edit is not known yet, the sliders take
// no pointer and no key, and look like themselves.
(function freezeSlidersUntilEditKnown() {
  const frozen = (e) =>
    currentDevelopPath && !developEditLoaded && e.target && e.target.closest && e.target.closest("[data-slider]");
  for (const type of ["pointerdown", "mousedown", "touchstart", "keydown"]) {
    document.addEventListener(
      type,
      (e) => {
        if (!frozen(e)) return;
        e.preventDefault();
        e.stopImmediatePropagation();
      },
      true
    );
  }
})();

/// The open reply's edit is on screen: from here the photo may be saved.
/// A gesture or drag begun before this recorded the DEFAULTS as its "before",
/// so one Ctrl+Z would clear the photo's real settings: drop the gesture, and
/// re-take a drag's snapshot from the loaded edit.
function markEditLoaded() {
  if (!developEditLoaded) {
    clearTimeout(gestureTimer);
    gestureTimer = null;
    gestureBefore = null;
    if (dragUndoSnapshot) dragUndoSnapshot = { ...developState };
  }
  developEditLoaded = true;
  if (typeof removeCursor === "function") removeCursor(); // Remove's pointer waits for the edit (#1168)
}

/// Put an open reply's stored edit (or one that arrived while it was in
/// flight) on screen and mark the photo loaded.
function applyOpenedEdit(res) {
  const heldBack = pendingDevelopEdit != null;
  const edit = pendingDevelopEdit ?? res.edit;
  pendingDevelopEdit = null;
  if (edit) applyDevelop(edit);
  markEditLoaded();
  // The backend drew res.edit. A held-back edit is newer, so the picture is
  // out of date until it is rendered.
  if (heldBack) pushDevelop();
}

function saveDevelop() {
  if (!currentDevelopPath || !developEditLoaded) return;
  clearTimeout(saveTimer);
  const path = currentDevelopPath;
  saveTimer = setTimeout(() => {
    saveTimer = null;
    if (!developEditLoaded || path !== currentDevelopPath) return;
    trackWrite(path, afterAuto(path, () => saveEdit(path, { ...developState }))).catch((e) =>
      slog(`develop.set (save) failed: ${e}`, "warn")
    );
  }, 400);
}

/// Send any pending save NOW (with the state as it stands), then clear the
/// timer. Callers switch photos right after, so this must run before
/// resetDevelop/applyDevelop touch developState.
function flushDevelopSave() {
  // Drop any render queued for the photo we are leaving. Without this the
  // in-flight set_params for the OLD photo can land after open_image has
  // already drawn the new one, flashing the wrong image until the re-fire
  // corrects it (CODE-REVIEW-FINDINGS.md #16).
  devPending = false;
  sendGesture(); // a gesture still waiting for its tick belongs to this photo
  if (!saveTimer) return;
  clearTimeout(saveTimer);
  saveTimer = null;
  if (currentDevelopPath && developEditLoaded) {
    {
      const at = currentDevelopPath;
      const edit = { ...developState };
      trackWrite(at, afterAuto(at, () => saveEdit(at, edit))).catch(() => {});
    }
  }
}

// A slider moved and the window closed inside the 400 ms debounce used to
// lose that adjustment: it was rendered but never saved. `pagehide` fires on
// window close in WebView2 where `unload` is unreliable, and the flush is
// synchronous-enough for a fire-and-forget invoke.
window.addEventListener("pagehide", flushDevelopSave);
window.addEventListener("beforeunload", flushDevelopSave);

// That fire-and-forget flush is what is left when the page is already going away, and the shell (a command serviced on
// the thread that is tearing the webview down) can lose it. So the shell holds the window's close, asks for this first
// (`app://closing`, #411), and closes when the page answers: the pending save is sent, the writes in flight are waited
// for (their answer comes after the catalog has committed), and a wait of its own (the shell also gives up and closes
// after its own, so a stuck write cannot keep the window open).
const EXIT_FLUSH_WAIT_MS = 2500;

async function flushForExit() {
  flushDevelopSave();
  const writes = [...writePromises.values()].flatMap((set) => [...set]);
  if (!writes.length) return;
  await Promise.race([Promise.all(writes), new Promise((resolve) => setTimeout(resolve, EXIT_FLUSH_WAIT_MS))]);
}

listen("app://closing", async () => {
  try {
    await flushForExit();
  } finally {
    invoke("close_ready").catch(() => {});
  }
});

/// Set sliders + readouts + state from a stored edit WITHOUT invoking
/// set_params — the backend already rendered with it in open_image.
function applyDevelop(edit) {
  // The non-slider keys first — nothing draws them, but the state has to be
  // right before pushDevelop/render reads it.
  Object.keys(DEVELOP_EXTRA_DEFAULTS).forEach((k) => {
    developState[k] = edit && edit[k] != null ? edit[k] : DEVELOP_EXTRA_DEFAULTS[k];
  });
  developState.lens_correction = edit && edit.lens_correction != null ? edit.lens_correction : null;
  developState.trained_denoise = !!(edit && edit.trained_denoise === true);
  syncTrained(); // an undo, a redo or a paste may have switched it
  developState.auto = edit && edit.auto && typeof edit.auto === "object" ? edit.auto : null;
  developState.art_filter = edit && edit.art_filter ? { ...edit.art_filter } : null;
  syncLens();
  developState.masks = edit && Array.isArray(edit.masks) ? edit.masks.map((m) => JSON.parse(JSON.stringify(m))) : [];
  developState.removals = edit && Array.isArray(edit.removals) ? edit.removals.map((m) => JSON.parse(JSON.stringify(m))) : [];
  if (typeof removeSpotsChanged === "function") removeSpotsChanged(); // an open, an undo or the agent's spots: the outlines follow the list (#913)
  if (typeof maskOverlayOff === "function") maskOverlayOff(); // the red overlay is for setting a mask up on this photo
  if (developTab === "masks" && document.getElementById("develop-controls")) buildDevelopPanel();
  DEVELOP_SECTIONS.forEach((s) =>
    s.rows.forEach((r) => {
      const v = edit && edit[r.k] != null ? edit[r.k] : r.def;
      developState[r.k] = v;
      const sl = document.querySelector(`[data-slider="${r.k}"]`);
      if (sl) sl.value = valueToPos(r, v);
      const out = document.querySelector(`[data-out="${r.k}"]`);
      if (out) {
        const fmt = r.fmt || ((x) => `${x > 0 && r.min < 0 ? "+" : ""}${Math.round(x)}`);
        out.textContent = fmt(v);
      }
    })
  );
  // This path deliberately does NOT call pushDevelop (the backend has already
  // rendered with these values), so the dots have to be refreshed here or a
  // photo opened with a stored edit would show every group as untouched.
  updateTabStates();
  paintAuto();
  // Nor do they redraw the crop's size and diagram (#352).
  updateCropReadout();
  updateCropPreview();
}

// ---- undo/redo -----------------------------------------------------------
// One history per photo, kept in the catalog across restarts (JW, 2026-08-23;
// this was TODO #81). Every gesture already calls commitUndoSnapshot(before) —
// a slider drag at its end, a click or Reset just before it changes the state.
// Once that gesture's synchronous change has run, a develop.set request carries
// the before and after state to the Develop receiver, which saves it and
// records only the settings that gesture changed. Ctrl+Z is a history.undo
// request for this photo; the result comes back as a develop.changed fact.

// loose: gesture buffer for undo: undo's bookkeeping, not state
let dragUndoSnapshot = null; // captured at drag-start, committed at drag-end
// loose: gesture buffer for undo: undo's bookkeeping, not state
let historyPath = null; // the photo whose gesture is being recorded
// loose: gesture buffer for undo: undo's bookkeeping, not state
let gestureBefore = null; // the state before the gesture not yet sent
// loose: a timer or a request token: bookkeeping for one async job, not state
let gestureTimer = null;

/// The page's save of the whole edit while the sliders move (#1074): the ONE develop.set command, `step: false` (no undo step; the gesture's own develop.set,
/// at the drag's end, is the step). `develop.saved` comes back as the fact that it was stored.
function saveEdit(path, edit) {
  return Bus.request("develop.set", { path, after: edit, step: false, actor: "user" });
}

/// Send the pending gesture, if any, as a develop.set request — now. The after
/// state is the state as it stands, so this must run before anything replaces
/// developState with another photo's.
function sendGesture() {
  clearTimeout(gestureTimer);
  gestureTimer = null;
  if (!gestureBefore || !historyPath || !developEditLoaded) {
    gestureBefore = null; // a change made before the photo's edit loaded is dropped
    return;
  }
  const payload = { path: historyPath, before: gestureBefore, after: { ...developState }, actor: "user" };
  gestureBefore = null;
  trackWrite(historyPath, afterAuto(historyPath, () => Bus.request("develop.set", payload))).catch((e) => slog(`develop history failed: ${e}`, "warn"));
}

/// Called from resetDevelop when a photo opens: the outgoing photo's pending
/// gesture is sent first, then new gestures belong to the new photo.
function switchDevelopHistory(newPath) {
  sendGesture();
  if (newPath !== historyPath && typeof closeArtFilters === "function") closeArtFilters(); // its squares are of the other photo
  historyPath = newPath;
  dragUndoSnapshot = null;
}

function commitUndoSnapshot(before) {
  if (!before) return;
  // Several commits in one tick are one gesture: keep the earliest "before".
  if (!gestureBefore) gestureBefore = before;
  clearTimeout(gestureTimer);
  gestureTimer = setTimeout(sendGesture, 0);
}

async function stepDevelopHistory(redo) {
  if (!currentDevelopPath) return;
  if (!developEditLoaded) {
    slog("still opening this photo; try again in a moment");
    return;
  }
  sendGesture(); // a gesture still in this tick is part of the history first
  flushDevelopSave(); // so the catalog holds exactly what is on screen
  const verb = redo ? "redo" : "undo";
  try {
    const at = currentDevelopPath;
    const r = await afterAuto(at, () => Bus.request(redo ? "history.redo" : "history.undo", { image: at, actor: "user" }));
    if (r.status === "applied") slog(`${verb}: ${r.label}`);
    else if (r.status === "conflict") slog(`can't ${verb} "${r.label}": changed since, so it was dropped`, "warn");
    else slog(`nothing to ${verb} on this photo`);
  } catch (e) {
    slog(`${verb} failed: ${e}`, "error");
  }
}

function undoDevelop() {
  stepDevelopHistory(false);
}

function redoDevelop() {
  stepDevelopHistory(true);
}

// An undo or redo of this photo (from Ctrl+Z or from Claude) arrives as the
// photo's whole edit: show it and render it. It is already saved.
const sameDevPath = (a, b) =>
  pathKey(a) === pathKey(b);
if (window.Bus) window.Bus.on("develop.changed", (p) => {
  if (!p || !p.edit || !sameDevPath(p.path, currentDevelopPath)) return;
  if (!developEditLoaded) {
    pendingDevelopEdit = p.edit; // applied when the open replies
    return;
  }
  applyDevelop(p.edit);
  // an undo or redo of a colour pick (#791): the picture has to be decoded with the profile the step put back
  const want = p.edit.profile ?? null;
  if (want !== (developState.profile ?? null)) {
    setProfile(want, true);
    return;
  }
  pushDevelop();
});

// Ctrl+Z / Ctrl+Shift+Z (or Ctrl+Y). Deliberately not skipped for
// "e.target.matches('input, textarea')" the way other Develop shortcuts are —
// a slider (an <input>) typically HAS focus right after you drag it, and
// that's exactly when undo is most likely to be reached for.
window.addEventListener("keydown", (e) => {
  if (!onScreen("develop")) return;
  if (!(e.ctrlKey || e.metaKey)) return;
  const isTextEntry = e.target.tagName === "TEXTAREA" || (e.target.tagName === "INPUT" && e.target.type !== "range");
  if (isTextEntry) return;
  const k = e.key.toLowerCase();
  if (k === "z" && e.shiftKey) { e.preventDefault(); redoDevelop(); }
  else if (k === "z") { e.preventDefault(); undoDevelop(); }
  else if (k === "y") { e.preventDefault(); redoDevelop(); }
});

/// Reset every control — used when a new image opens with no stored edit, so
/// edits do not bleed across photos.
/// Back to defaults for the current photo. `applyDevelop(null)` already means
/// "every slider at its default" — this was a second copy of that loop
/// (CODE-REVIEW-FINDINGS.md #34), which is one more place a newly added slider
/// could be forgotten.
function resetDevelop() {
  switchDevelopHistory(currentDevelopPath);
  // The new photo's Detail defaults, before anything can save: a slider moved
  // during the decode would otherwise store the previous photo's defaults (a
  // JPEG's 0) onto this one. From the extension here; the open reply confirms
  // them (noteProfile).
  setRawDefaults(isRawPath(currentDevelopPath));
  applyDevelop(null);
  // Every photo starts on a full easel (JW). Reset HERE, as the photo changes,
  // not only when its decode replies: in between, anything that re-sends the
  // panes (a resize, a pointer event) sent the OLD zoom, and if that landed
  // after open_image's own reset the stale zoom stuck — "sometimes it
  // remembers zooms and sometimes it doesn't".
  resetZoom();
  paintAutoBar(); // the button is for raw photos (#1143)
}

// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let devRendering = false;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let devPending = false;
// The frame spans (#920): when and which control first moved since the last frame was sent, and the last frame's own times, which go with the next set_params.
const devSpan = { at: 0, key: "", prev: null, last: 0, moves: 0, held: false };
const BEFORE_WORDS = {
  note: "Before: the photo without any edit. Move a slider to see your edit again.",
  hidden: (tab) => `${tab} changes are hidden. Utilities > Show ${tab} changes puts them back.`,
};
/// Show or end the whole-photo Before (#1092). View state, not an edit: nothing is saved and no history step is made.
function setBeforeAll(on) {
  if (on === beforeAll) return;
  beforeAll = on;
  paintBeforeNote();
  pushDevelop({ keep: true });
}
function paintBeforeNote() {
  paintBeforeButton();
  const n = $("before-note");
  if (!n) return;
  const hidden = bypassTab && DEVELOP_TABS.find((t) => t.id === bypassTab);
  const words = beforeAll ? BEFORE_WORDS.note : hidden ? BEFORE_WORDS.hidden(hidden.label) : "";
  n.hidden = !words;
  n.textContent = words;
}
/// The key (and the palette's "Show before / Show after") flips it. The crop tool shows its own whole frame and owns the picture while it is open.
function developBeforeToggle() {
  if (onScreen("develop") && developEditLoaded && !cropToolOn) setBeforeAll(!beforeAll);
}
async function pushDevelop(opts) {
  if (typeof removeCursor === "function") removeCursor(); // a crop, a straighten or a turn changes the brush's size on screen (#1168)
  // an edit made while Before shows turns it off first, so the picture it makes is never made blind (#1092); a re-send of a frame already decided (keep) leaves it
  if (beforeAll && !(opts && opts.keep)) {
    beforeAll = false;
    paintBeforeNote();
  }
  const enteredAt = performance.now();
  // Every way a value can move — a drag, an aspect preset, a quarter-turn, a
  // reset, an undo — ends up here, so the crop readout, the crop diagram and
  // the nav dots all refresh from one place rather than from each call site.
  updateCropReadout();
  updateCropPreview();
  updateTabStates();
  paintAuto();
  if (!developPictureReady) {
    touchedBeforePicture = true; // the open reply renders it
    return;
  }
  if (devRendering) {
    devPending = true;
    return;
  }
  devRendering = true;
  try {
    const t0 = performance.now();
    // the frame spans (#920): from the control moving to this call, and the last frame's numbers with it
    const inputAt = devSpan.at || enteredAt;
    const slider = devSpan.key;
    devSpan.at = 0;
    devSpan.key = "";
    const spans = devSpan.prev;
    devSpan.prev = null;
    // effectiveEdit(), not developState: a group being held back renders at its
    // defaults while the sliders keep showing what they are set to.
    const moved = devSpan.moves ? { age_ms: t0 - devSpan.last, skipped: devSpan.moves - 1, held: devSpan.held } : null; // #1170
    devSpan.moves = 0;
    workSignStart(slider);
    const res = await invoke("set_params", { edit: effectiveEdit(), slider, spans, moved });
    const roundTrip = performance.now() - t0;
    const handlerMs = Number(res.handler_ms);
    if (Number.isFinite(handlerMs)) devSpan.prev = { input_ms: t0 - inputAt, rt_ms: roundTrip, handler_ms: handlerMs };
    statsEl.textContent = `Render: ${res.latency_ms.toFixed(1)} ms core\nRound-trip: ${roundTrip.toFixed(1)} ms`;
  } catch (e) {
    if (!String(e).includes("viewport not ready")) statsEl.textContent = `Render failed: ${e}`;
  } finally {
    devRendering = false;
    workSignSent();
    if (devPending) {
      devPending = false;
      pushDevelop({ keep: true });
    }
  }
  scheduleHistogram();
}

// ---- histogram ----------------------------------------------------------
// A GPU compute readback (crates/pipeline's histogram()). It costs about 4 ms and a drag frame
// with it stays under 6.3 ms (docs/design/unmeasured.md #8, JW "ok, do that"), so during a
// drag it is read on every third render; the 150 ms after the last one is the trailing update.

// loose: a timer or a request token: bookkeeping for one async job, not state
let histogramTimer = null;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let histogramRetries = 0;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let histogramBusy = false;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let histogramFrames = 0;
// loose: a counter or flag that guards one sequence in this file: bookkeeping, not state
let histogramAgain = false;
function scheduleHistogram() {
  clearTimeout(histogramTimer);
  histogramRetries = 0;
  if (++histogramFrames % 3 === 0 && !histogramBusy) refreshHistogram("third", true); // a drag's frames read a sample (1/16 of the GPU work); the trailing read below is exact (#1024)
  histogramTimer = setTimeout(() => refreshHistogram("trailing"), 150);
}

// `why` says which of the page's own triggers asked (third, trailing, again, retry, ready, open, profile): it goes to the app with the
// read and is counted there (#1024), so the log says who asks for the reads that hold the render thread.
async function refreshHistogram(why = "other", sampled = false) {
  const canvas = $("histogram");
  if (!canvas || !currentDevelopPath) return;
  if (histogramBusy) {
    histogramAgain = true; // a readback is out: the latest picture is read when it lands
    return;
  }
  histogramFrames = 0;
  histogramBusy = true;
  let h;
  let refused = false;
  let superseded = false;
  try {
    h = await invoke("histogram", { why, sampled, bands: mixerOpen() });
  } catch (e) {
    refused = true;
    // The app dropped a read that was overtaken (the photo changed under it): not a failure, and nothing to retry on a timer: the
    // trailing read after the next frame, or the open's own, follows (#1024).
    superseded = String(e) === "superseded";
  } finally {
    histogramBusy = false;
  }
  if (refused) {
    // The viewport is not ready, or the histogram shader is still compiling (the first Develop open of a run). The app says
    // `histogram.ready` the moment the shader lands (#627) and the listener below asks again: nothing polls. If that fact came while
    // this request was out, it asked for another read: do it now. One slow retry covers a viewport that was not there at all.
    if (histogramAgain) {
      histogramAgain = false;
      refreshHistogram("again");
    } else if (!superseded && histogramRetries++ < 1) {
      histogramTimer = setTimeout(() => refreshHistogram("retry"), 5000);
    }
    return;
  }
  drawHistogram(canvas, h);
  if (h.bands && h.bands.length === 8) {
    bandShares = h.bands;
    paintMixerPies();
  }
  if (histogramAgain) {
    histogramAgain = false;
    refreshHistogram("again");
  }
}

/// The histogram's shader finished compiling (#627, `histogram.ready`: the pipeline crate's compile thread, published by the app): read
/// the picture on screen now. Before it, a refused read was asked again every 500 ms.
if (window.Bus) {
  window.Bus.on("histogram.ready", () => {
    if (!currentDevelopPath) return;
    clearTimeout(histogramTimer);
    histogramRetries = 0;
    refreshHistogram("ready");
  });
}

function drawHistogram(canvas, h) {
  const ctx = canvas.getContext("2d");
  const w = canvas.width;
  const ht = canvas.height;
  ctx.clearRect(0, 0, w, ht);
  const peak = Math.max(1, ...h.r, ...h.g, ...h.b);
  // Log scale: a single saturated spike (e.g. pure-white sky) would otherwise
  // flatten every other bucket to invisible.
  const barH = (v) => (Math.log1p(v) / Math.log1p(peak)) * ht;
  const barW = w / 256;

  const fillChannel = (buckets, color) => {
    ctx.beginPath();
    ctx.moveTo(0, ht);
    for (let i = 0; i < 256; i++) ctx.lineTo(i * barW, ht - barH(buckets[i]));
    ctx.lineTo(w, ht);
    ctx.closePath();
    ctx.fillStyle = color;
    ctx.fill();
  };
  // Additive blending: channel overlap reads as the mixed colour (yellow,
  // cyan, magenta, white), the familiar look from other photo apps.
  ctx.globalCompositeOperation = "lighter";
  fillChannel(h.r, "rgba(255,90,90,0.7)");
  fillChannel(h.g, "rgba(90,255,130,0.7)");
  fillChannel(h.b, "rgba(90,150,255,0.7)");
  ctx.globalCompositeOperation = "source-over";
}

// Restore the group you were last working in before the first paint, so the
// panel does not flash Light and then jump.
try {
  const saved = localStorage.getItem(DEV_TAB_KEY);
  if (saved && DEVELOP_TABS.some((t) => t.id === saved)) developTab = saved;
} catch (_) {
  /* private window / blocked storage — the default stands */
}
// buildDevelopPanel() is called from startMain() (ui/main.js), once every script has run: it draws the Utilities card, which asks paste.js and
// vibes.js for words and values that are defined after this file.
