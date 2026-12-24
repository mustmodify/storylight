// Masks in Develop (#147, #149; docs/design/masking.md, editing-requirements.md section 3). A mask is a
// selection (components that pick a range of the picture's brightness or colour, each added, subtracted or
// intersected, each invertible), an Amount, and local sliders that are ADDED to the global ones, weighted by
// how much each pixel is selected. The masks ride in the photo's edit (`developState.masks`, saved with it,
// one undo step per change), so a render, the histogram and an export all see them.
//
// This file is the Masks tab: the list of masks, each with its components and its local sliders, a "Show"
// button that draws the mask red over the photo while it is being set up (view state, the backend's
// set_mask_overlay), and Add. Claude edits the same field through develop_set (settings: { masks: [...] }).
//
// developState.masks is only ever REPLACED, never edited in place: the undo snapshot is a shallow copy of
// developState, and it must keep the masks as they were.

const MASK_MAX = 16; // the backend's limit (pipeline masks.rs MAX_MASKS; the command registry refuses past it, #934)
const MASK_COMPONENTS_MAX = 16; // and MAX_COMPONENTS
const MASK_POLYGON_MAX = 256; // and MAX_POLYGON_POINTS (all of a photo's polygons together: 2048)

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
  { k: "hue", label: "Hue", min: -180, max: 180, step: 1, tip: "turn the colour of what the mask selects round the colour wheel, keeping its brightness and richness (degrees)" },
  { k: "texture", label: "Texture", min: -100, max: 500, step: 1 },
  { k: "clarity", label: "Clarity", min: -100, max: 100, step: 1 },
  { k: "smooth", label: "Smooth", min: 0, max: 100, step: 1, tip: "flatten creases and broad ridges in what the mask selects (paper backdrop, floor), keeping the grain, the colour and the light falloff" },
];

/// What a component can select, and the sliders each kind has (all in the units the backend takes: percent of
/// the brightness range, degrees of hue).
const MASK_KINDS = [
  {
    id: "luminance",
    label: "Brightness",
    defaults: { lo: 50, lo_feather: 10, hi: 100, hi_feather: 0 },
    sliders: [
      { k: "lo", label: "From", tip: "where the selection starts (percent of the brightness range)", min: 0, max: 100 },
      { k: "lo_feather", label: "Soft edge below", tip: "how far below that it eases off", min: 0, max: 100 },
      { k: "hi", label: "To", tip: "where the selection ends", min: 0, max: 100 },
      { k: "hi_feather", label: "Soft edge above", tip: "how far above that it eases off", min: 0, max: 100 },
    ],
  },
  {
    id: "hue",
    label: "Colour",
    defaults: { hue: 210, width: 40, feather: 20, min_sat: 20 },
    sliders: [
      { k: "hue", label: "Hue", tip: "the colour to select, around the colour wheel in degrees (210 is sky blue, 120 leaf green)", min: 0, max: 360 },
      { k: "width", label: "Width", tip: "how far either side of that hue is fully selected, in degrees", min: 0, max: 180 },
      { k: "feather", label: "Soft edge", tip: "how much further it eases off, in degrees", min: 0, max: 180 },
      { k: "min_sat", label: "Ignore greys", tip: "colours less saturated than this are left out (percent)", min: 0, max: 100 },
    ],
  },
  {
    id: "linear",
    label: "Linear gradient",
    defaults: { x0: 50, y0: 20, x1: 50, y1: 60 },
    sliders: [
      { k: "x0", label: "Start across", tip: "where the gradient starts, across the picture (percent of its width); fully selected here and before it", min: 0, max: 100 },
      { k: "y0", label: "Start down", tip: "where it starts, down the picture (percent of its height)", min: 0, max: 100 },
      { k: "x1", label: "End across", tip: "where the gradient ends, across the picture; nothing is selected here and beyond it", min: 0, max: 100 },
      { k: "y1", label: "End down", tip: "where it ends, down the picture", min: 0, max: 100 },
    ],
  },
  {
    id: "radial",
    label: "Radial gradient",
    defaults: { cx: 50, cy: 50, rx: 30, ry: 30, radial_feather: 50, angle: 0 },
    sliders: [
      { k: "cx", label: "Centre across", tip: "the centre of the ellipse, across the picture (percent of its width)", min: 0, max: 100 },
      { k: "cy", label: "Centre down", tip: "the centre, down the picture (percent of its height)", min: 0, max: 100 },
      { k: "rx", label: "Radius across", tip: "how far it reaches across, in percent of the picture's HEIGHT (equal radii make a circle)", min: 1, max: 100 },
      { k: "ry", label: "Radius down", tip: "how far it reaches down, in percent of the picture's height", min: 1, max: 100 },
      { k: "radial_feather", label: "Feather", tip: "how much of the radius, from the edge in, eases off", min: 0, max: 100 },
      { k: "angle", label: "Angle", tip: "turns the ellipse clockwise about its centre, in degrees (the round handle above it turns it on the photo)", min: 0, max: 360 },
    ],
  },
  {
    // A closed shape of points (#936), placed by clicking on the photo; the points are edited there (drag, Shift+click to remove,
    // double-click an edge to add one), the soft edge here.
    id: "polygon",
    label: "Polygon",
    defaults: { points: [[50, 30], [65, 60], [35, 60]], polygon_feather: 0 },
    sliders: [
      { k: "polygon_feather", label: "Feather", tip: "how far in from the edge it eases off, in percent of the picture's shorter side", min: 0, max: 50 },
    ],
  },
  {
    // What a model selected (sky, plants, the subject...), stored with the edit (#151). Made by the AI
    // masks, never picked from the list, so it has no sliders and is not offered as a kind to switch to.
    id: "raster",
    label: "AI selection",
    hidden: true,
    defaults: { raster: "" },
    sliders: [],
  },
  {
    // Another mask of the same edit (#150): its selection as the overlay shows it, then this range's invert and join. Stored by the
    // target's id (`mask`); the menu is drawn by componentHtml. Not offered while the photo has no other mask to read.
    id: "mask",
    label: "Another mask",
    defaults: { mask: "" },
    sliders: [],
  },
];

const MASK_OPS = [
  { id: "add", label: "Add" },
  { id: "subtract", label: "Subtract" },
  { id: "intersect", label: "Intersect" },
];

/// What a double click sets a slider back to.
const MASK_DEFS = {
  amount: 100, lo: 50, lo_feather: 10, hi: 100, hi_feather: 0, hue: 210, width: 40, feather: 20, min_sat: 20,
  x0: 50, y0: 20, x1: 50, y1: 60, cx: 50, cy: 50, rx: 30, ry: 30, radial_feather: 50, angle: 0, polygon_feather: 0,
};

const MASK_WORDS = {
  polyDraw: "Click the photo to place the points; double-click or press Enter to close the shape, Esc to keep the one it had",
  polyShort: "A polygon needs at least 3 points",
  polyFull: (n) => `A polygon has at most ${n} points`,
  add: "Add a mask",
  pick: "Pick a colour from the photo",
  picking: "Click a colour on the photo...",
  pickTip: "Click something in the photo to set this range's colour to it (as the mask will see it, after the white balance and Exposure)",
  pickGrey: "That spot has no colour to select by.",
  ai: "Select with AI...",
  aiTip: "Add a mask of what a model sees in this photo: the sky, the plants, a person, the water, a building or the ground. It takes a few seconds, once; the result is kept with the edit",
  aiBusy: "Finding it (see Tasks)...",
  backdropTip: "Smooth the backdrop (the wall and floor behind the subject): adds a mask of it, kept clear of the subject, with Smooth on, which flattens its creases and keeps its grain and cast shadows. A few seconds, once; change Smooth, Amount or Invert on the mask afterwards",
  backdropDone: "Smoothing the backdrop: the mask appears here when it is done",
  aiDownload: (mb) => `Download the subject model (${mb} MB)?\n\nThe subject mask needs a model that is not installed. It is checked after it downloads, and its progress shows in the Tasks panel.`,
  aiDownloading: "Downloading the subject model (see Tasks); choose Subject again when it is done",
  aiSubjectDownload: (mb) => `Subject (download ${mb} MB)`,
  aiDone: "Making the mask: it appears here when it is done",
  addTip: "A mask that picks part of the picture by brightness, colour or place, with its own sliders",
  none: "No masks. Add one to change part of the picture by how bright or what colour it is, or where.",
  showWhere: "Show where",
  hideWhere: "Hide where",
  showWhereTip: "Show where this mask applies: draw what it selects over the photo, the way the view below is set",
  moreTip: "More",
  eyeItemOn: "Turn what it does off",
  eyeItemOff: "Turn what it does on",
  rename: "Rename",
  invertItem: "Invert",
  invertItemTip: "Invert (select everything this does not)",
  delItem: "Delete mask",
  viewTip: "How a shown mask is drawn: a heat map of its strength, one solid colour, or not at all",
  viewHeat: "Heat map",
  viewSolid: "Solid",
  viewOff: "Off",
  viewHeatTip: "Strength as colour: clear where the mask selects nothing, purple where it is weak, yellow where it is full",
  viewSolidTip: "One red, as strong as the mask is: easier to read on a thin selection",
  viewOffTip: "Draw nothing: Show does not mark the photo",
  viewGrey: "Grey photo",
  viewGreyTip: "Show the photo under the heat map greyer and a little darker, so its own colours never hide the map's",
  legendTip: "The heat map's scale: 0 % selected (left) to 100 % (right)",
  skyClear: "Clear sky (clouds weaker)",
  skyClearNote: "The blue sky, with the clouds a little less selected: adjust the blue without the clouds.",
  skyWhole: "Whole sky",
  skyWholeNote: "Everything above the land, clouds and haze at full strength: for a gradient over the whole sky.",
  skyChoice: "What the Sky mask selects",
  skyBusy: "Making that choice (see Tasks)...",
  precise: "Precise edges (slow)",
  preciseNote: "Cleans the sky's edge around trees and twigs, with the fine twigs kept thin. Seconds to tens of seconds the first time.",
  preciseBusy: "Finding the fine edges (see Tasks)...",
  preciseFailed: "Precise edges did not finish (see Tasks).",
  noMatch: "No match: nothing in this photo is selected",
  noMatchBy: { raster: "No match: the model found nothing like this in the photo", luminance: "No match: no part of the photo is in that brightness range", hue: "No match: no part of the photo is that colour", mask: "No match: the mask it reads selects nothing here" },
  del: "Delete",
  invert: "Invert",
  invertTip: "select everything this does not",
  amount: "Amount",
  full: `Limit reached: a photo has at most ${MASK_MAX} masks.`,
  addRange: "Add a range",
  addRangeTip: "Another range (brightness, colour or a gradient), to add to, subtract from or intersect with the others",
  addRangeFull: `Limit reached: a mask has at most ${MASK_COMPONENTS_MAX} ranges. Flatten (in the ... menu) combines them into one.`,
  flatten: "Flatten",
  flattenTip: "Combine this mask's ranges into one stored selection (one undo step). A colour or brightness range cannot be flattened.",
  flattenFailed: (why) => `Not flattened: ${why}`,
  delRange: "Remove range",
  adjust: "Adjustments",
  maskPick: "Which mask this range reads",
  noOther: "There is no other mask to use yet: add one first.",
  gone: "(a mask that is not there)",
  goneTip: "This range refers to a mask that is not in the edit, so it selects nothing. Pick another mask, or remove the range.",
  usedBy: (names) => `Used by ${names}`,
  // worded from the user's side: what they tried, and who stops it (the backend's refusal, for a paste or Claude, describes the edit instead)
  inUse: (name, users, many) => `Can't delete '${name}': ${users} ${many ? "use" : "uses"} it`,
  tree: "Uses",
  // the Masks tab's list and tiles (#853)
  listHead: "Masks",
  tilesHead: "Add a mask",
  tilesAi: "From the photo",
  tilesFace: "Face", // JW approved these words (store 240, #937)
  faceTip: "Makes one mask of this part for each face it finds (see Tasks)",
  tilesHand: "By hand",
  close: "Close",
  closeTip: "Close this mask and go back to the list (Esc)",
  trashTip: "Delete this mask",
  kindAi: "AI \u00b7 found by the model",
  kindRule: (word) => `${word} rule`,
  kindRules: (n) => `${n} rules`,
  scope: (name) => `Changes here apply only where <b>${esc(name)}</b> is selected.`,
  secSelects: "What it selects",
  secChanges: "What it changes",
  amountCap: "Overall: scales everything below",
  adjustCap: "Adjustments",
  secAiSummary: "As the model found it. Open to refine.",
  openTip: "Open this mask's settings",
  needMask: "Needs another mask to combine: make one first",
  tileFull: `Limit reached: a photo has at most ${MASK_MAX} masks.`,
  tileDownload: (mb) => `download ${mb} MB`,
  eyeOn: "Hide what this mask does (its selection stays, for the masks that read it)",
  eyeOff: "Show what this mask does again",
};

/// The Masks tab's order: the list of masks above the tile grid, or (flip this) the tiles above the list (JW: "we'll have to experiment").
const MASKS_LIST_FIRST = true;

/// Tabler-style outline icons (24x24, stroke 2, round caps and joins, currentColor), the style the app's other icons use.
const maskIcon = (body) => `<svg class="mask-ico" viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${body}</svg>`;
const MASK_ICONS = {
  sky: maskIcon('<path d="M6.657 18c-2.572 0 -4.657 -2.007 -4.657 -4.483c0 -2.475 2.085 -4.482 4.657 -4.482c.393 -1.762 1.794 -3.2 3.675 -3.773c1.88 -.572 3.956 -.193 5.444 1c1.488 1.19 2.162 3.007 1.77 4.769h.99c1.913 0 3.464 1.56 3.464 3.486c0 1.927 -1.551 3.487 -3.465 3.487h-11.878"/>'),
  subject: maskIcon('<path d="M4 8v-2a2 2 0 0 1 2 -2h2"/><path d="M4 16v2a2 2 0 0 0 2 2h2"/><path d="M16 4h2a2 2 0 0 1 2 2v2"/><path d="M16 20h2a2 2 0 0 0 2 -2v-2"/><circle cx="12" cy="12" r="3"/>'),
  person: maskIcon('<circle cx="12" cy="7" r="4"/><path d="M6 21v-2a4 4 0 0 1 4 -4h4a4 4 0 0 1 4 4v2"/>'),
  plants: maskIcon('<path d="M12 21v-9"/><path d="M12 12c0 -4 -3 -6 -7 -6c0 4 3 6 7 6"/><path d="M12 14c0 -3 2.5 -5 6 -5c0 3.500 -2.500 5 -6 5"/><path d="M8 21h8"/>'),
  water: maskIcon('<path d="M12 3.500c-3 4 -6 7 -6 10.500a6 6 0 0 0 12 0c0 -3.500 -3 -6.500 -6 -10.500"/>'),
  building: maskIcon('<path d="M3 21h18"/><path d="M5 21v-14l8 -4v18"/><path d="M19 21v-10l-6 -4"/><path d="M9 9v.01"/><path d="M9 12v.01"/><path d="M9 15v.01"/><path d="M9 18v.01"/>'),
  ground: maskIcon('<path d="M3 20l5 -9l4 6l3 -4l6 7z"/>'),
  luminance: maskIcon('<circle cx="12" cy="12" r="3"/><path d="M12 5v-2M12 21v-2M5 12h-2M21 12h-2M7.050 7.050l-1.400 -1.400M18.350 18.350l-1.400 -1.400M7.050 16.950l-1.400 1.400M18.350 5.650l-1.400 1.400"/>'),
  hue: maskIcon('<path d="M12 21a9 9 0 0 1 0 -18c4.970 0 9 3.582 9 8c0 1.060 -.474 2.078 -1.318 2.828c-.844 .750 -1.989 1.172 -3.182 1.172h-2.500a2 2 0 0 0 -1 3.750a1.300 1.300 0 0 1 -1 2.250"/><circle cx="8.500" cy="10.500" r=".5"/><circle cx="12.500" cy="7.500" r=".5"/><circle cx="16.500" cy="10.500" r=".5"/>'),
  linear: maskIcon('<rect x="4" y="4" width="16" height="16" rx="2"/><path d="M4 8h16" opacity=".7"/><path d="M4 12h16" opacity=".5"/><path d="M4 16h16" opacity=".3"/>'),
  polygon: maskIcon('<path d="M5 18 L9 5 L19 8 L17 19 Z"/><circle cx="5" cy="18" r="1.200"/><circle cx="9" cy="5" r="1.200"/><circle cx="19" cy="8" r="1.200"/><circle cx="17" cy="19" r="1.200"/>'),
  radial: maskIcon('<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="5" opacity=".6"/><circle cx="12" cy="12" r="1.500"/>'),
  mask: maskIcon('<path d="M12 4l8 4l-8 4l-8 -4l8 -4"/><path d="M4 12l8 4l8 -4"/><path d="M4 16l8 4l8 -4"/>'),
  eye: maskIcon('<circle cx="12" cy="12" r="2"/><path d="M22 12c-2.667 4.667 -6 7 -10 7s-7.333 -2.333 -10 -7c2.667 -4.667 6 -7 10 -7s7.333 2.333 10 7"/>'),
  eyeOff: maskIcon('<path d="M10.585 10.587a2 2 0 0 0 2.829 2.828"/><path d="M16.681 16.673a8.717 8.717 0 0 1 -4.681 1.327c-3.600 0 -6.600 -2 -9 -6c1.272 -2.120 2.712 -3.678 4.320 -4.674m2.860 -1.146a9.055 9.055 0 0 1 1.820 -.180c3.600 0 6.600 2 9 6c-.666 1.110 -1.379 2.067 -2.138 2.870"/><path d="M3 3l18 18"/>'),
  trash: maskIcon('<path d="M4 7h16"/><path d="M10 11v6"/><path d="M14 11v6"/><path d="M5 7l1 12a2 2 0 0 0 2 2h8a2 2 0 0 0 2 -2l1 -12"/><path d="M9 7v-3a1 1 0 0 1 1 -1h4a1 1 0 0 1 1 1v3"/>'),
  close: maskIcon('<path d="M18 6l-12 12"/><path d="M6 6l12 12"/>'),
  where: maskIcon('<circle cx="12" cy="12" r="1"/><circle cx="12" cy="12" r="5"/><path d="M12 3v2"/><path d="M12 19v2"/><path d="M3 12h2"/><path d="M19 12h2"/>'),
  more: maskIcon('<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>'),
  rename: maskIcon('<path d="M4 20h4l10.500 -10.500a2.828 2.828 0 1 0 -4 -4l-10.500 10.500v4"/><path d="M13.500 6.500l4 4"/>'),
  invert: maskIcon('<circle cx="12" cy="12" r="9"/><path d="M12 3v18"/><path d="M12 3a9 9 0 0 1 0 18z" fill="currentColor"/>'),
  backdrop: maskIcon('<path d="M3 6h18"/><path d="M3 12q3 -3 6 0t6 0t6 0"/><path d="M3 18h18"/>'),
  lips: maskIcon('<path d="M3 12q4 -5 9 -2q5 -3 9 2q-4 6 -9 6q-5 0 -9 -6z"/><path d="M3 12h18"/>'),
  teeth: maskIcon('<path d="M4 8h16v4a2 2 0 0 1 -2 2h-12a2 2 0 0 1 -2 -2z"/><path d="M9 8v6"/><path d="M12 8v6"/><path d="M15 8v6"/>'),
  eyes: maskIcon('<path d="M2 12q10 -9 20 0q-10 9 -20 0z"/><circle cx="12" cy="12" r="2.500"/>'),
  irises: maskIcon('<circle cx="12" cy="12" r="8"/><circle cx="12" cy="12" r="3"/>'),
  face_skin: maskIcon('<ellipse cx="12" cy="12" rx="7" ry="9"/><path d="M9 10h.01"/><path d="M15 10h.01"/><path d="M9.500 16q2.500 1.500 5 0"/>'),
  raster: maskIcon('<circle cx="12" cy="12" r="3"/><path d="M4 8v-2a2 2 0 0 1 2 -2h2"/><path d="M16 4h2a2 2 0 0 1 2 2v2"/>'),
};

/// The tiles, 3 across: what a click makes. AI ones ask the model (the existing develop.mask.add path); the hand-made ones start a rule.
/// The face parts (#937), in the order of the tiles: `id` is the develop.mask.add group, `label` the word on the tile. JW approved these words (store 240):
/// the words live here and in MASK_WORDS.tilesFace / faceTip, nowhere else.
const MASK_FACE_PARTS = [
  { id: "lips", label: "Lips" },
  { id: "teeth", label: "Teeth" },
  { id: "eyes", label: "Eyes" },
  { id: "irises", label: "Iris and pupil" },
  { id: "face_skin", label: "Face skin" },
];

const MASK_TILES = [
  { id: "sky", label: "Sky", ai: true },
  { id: "subject", label: "Subject", ai: true },
  { id: "person", label: "Person", ai: true },
  { id: "plants", label: "Plants", ai: true },
  { id: "water", label: "Water", ai: true },
  { id: "building", label: "Building", ai: true },
  { id: "ground", label: "Ground", ai: true },
  { id: "backdrop", label: SMOOTH_BACKDROP_LABEL, tile: "Smooth bg", ai: true }, // not a group of the model: one command makes the mask and puts Smooth on it (#908)
  ...MASK_FACE_PARTS.map((f) => ({ id: f.id, label: f.label, ai: true, face: true })), // one mask per face, from the face mesh (#937)
  { id: "luminance", label: "Brightness", tile: "Light" },
  { id: "hue", label: "Colour" },
  { id: "linear", label: "Linear gradient" },
  { id: "radial", label: "Radial gradient" },
  { id: "polygon", label: "Polygon" },
  { id: "mask", label: "Combine masks", tile: "Adv." },
];
// `tile` is the short word on the Add-a-mask tile (JW 12-17: "Light", "Smooth bg", "Adv."), chosen for room: `label` stays the full name (tooltips, the palette, the
// mask's default name).

/// How long the drill-in and the way back take, in ms: 280 x 1.25 (JW: "maybe 25% slower"), one constant so a later tweak is one line (#853).
const MASK_MOTION_MS = 440; // 25% slower than 350 (JW 210, #903); 350 was 25% over the mockup's 280
const MASK_MOTION_EASE = "cubic-bezier(.2,.8,.2,1)";

/// The mask drawn over the photo now, counting from 1 (0 = none). View state.
// loose: a framework handle (observer, directive, animation frame): not state
let maskOverlay = 0;

/// How a shown mask is drawn (#855), one choice for every photo and session (localStorage, like the Develop cards' collapsed state):
/// the heat map (default), one solid colour (the red it always was) or off; and whether the photo under the heat map goes grey.
const MASK_VIEW_KEY = "sl.maskview";
const MASK_VIEW_MODES = ["heat", "solid", "off"];
// The choice is `renderMasksPanel.view`; what the shown mask selects is `renderMasksPanel.coverage`, its timer `renderMasksPanel.coverageTimer`
// (properties of the panel, set below the function: no loose lets, like `drill`).

function maskViewLoad() {
  try {
    const v = JSON.parse(localStorage.getItem(MASK_VIEW_KEY) || "null");
    if (v && MASK_VIEW_MODES.includes(v.mode)) return { mode: v.mode, grey: v.grey !== false };
  } catch (_) {}
  return { mode: "heat", grey: true };
}

/// The style the backend draws with: bit 1 the heat map, bit 2 the photo under it greyer (pipeline masks.rs OVERLAY_*). 0 = plain red.
const maskViewBits = (v = renderMasksPanel.view) => (v.mode === "heat" ? 1 | (v.grey ? 2 : 0) : 0);
// loose: gesture buffer for undo: undo's bookkeeping, not state
let maskDragSnapshot = null;

const maskId = () => `m${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
const maskKind = (id) => MASK_KINDS.find((k) => k.id === id) || MASK_KINDS[0];

/// A component of kind `kind`, joined by `op`, at that kind's defaults.
function newComponent(kind = "luminance", op = "add") {
  return { op, invert: false, kind, ...maskKind(kind).defaults };
}

/// A new mask: the highlights (the top half of the brightness range, with a soft edge), nothing adjusted yet.
function newLuminanceMask(n) {
  return {
    id: maskId(),
    name: `Mask ${n}`,
    invert: false,
    amount: 100,
    enabled: true,
    components: [newComponent("luminance")],
    local: Object.fromEntries(MASK_LOCALS.map((r) => [r.k, 0])),
  };
}

/// A new mask whose one rule is of kind `kind`, named for it. A reference rule ("Combine masks") reads the first mask there is.
function newMaskOfKind(kind, masks) {
  const base = newLuminanceMask(masks.length + 1);
  const label = (MASK_TILES.find((t) => t.id === kind) || {}).label || maskKind(kind).label;
  const comp = newComponent(kind);
  if (kind === "mask") comp.mask = (masks[0] && masks[0].id) || "";
  return { ...base, name: label, components: [comp] };
}

/// Draw mask `which` (1-based; 0 = none) over the photo, as the view choice says (Off draws nothing).
function setMaskOverlay(which) {
  maskOverlay = which;
  maskGrab.cancel(); // any change of what is shown ends the wait (Show where pressed, the tab or the photo left): the real value goes out below
  renderMasksPanel.coverage = null;
  invoke("set_mask_overlay_style", { style: maskViewBits() }).catch(() => {});
  invoke("set_mask_overlay", { which: renderMasksPanel.view.mode === "off" ? 0 : which }).catch(() => {});
  maskCoverageSoon(0);
  paintMaskNotes();
  document.querySelectorAll("[data-mask-where]").forEach((b) => {
    const on = +b.dataset.maskWhere + 1 === maskOverlay;
    b.classList.toggle("on", on);
    b.setAttribute("aria-pressed", on ? "true" : "false");
  });
  document.querySelectorAll(".mask-row[data-mask-row]").forEach((r) => r.classList.toggle("shown", +r.dataset.maskRow + 1 === maskOverlay));
}

const MASK_BACK_MS = 7000; // how long after the last slider change the shown mask comes back (JW 2026-11-29, store 235)

/// A slider grabbed in the Masks tab hides the shown mask at once, without un-pressing Show where, and it comes back MASK_BACK_MS after the change is
/// applied (the slider let go, or the value committed); another change inside the wait keeps it hidden and restarts the wait. Pressing Show where, or
/// leaving the tab or the photo, ends the wait (setMaskOverlay does: it sends the real value). The wait is private to this closure; nothing is stored.
/// Only the Masks tab's own sliders: the other tabs' have no overlay showing, as it goes off when the tab is left (develop.js).
const maskGrab = (() => {
  let timer = 0;
  let hidden = false;
  let held = false; // the pointer is down on a slider: no wait runs until it is let go
  const sendBack = () => invoke("set_mask_overlay", { which: renderMasksPanel.view.mode === "off" ? 0 : maskOverlay }).catch(() => {});
  const mine = (e) => {
    const el = e.target;
    return el && el.matches && el.matches("input[type=range], input[type=number]") && !!el.closest("#develop-controls") && developTab === "masks";
  };
  const stop = () => { clearTimeout(timer); timer = 0; };
  const arm = () => {
    stop();
    timer = setTimeout(() => { timer = 0; if (hidden) { hidden = false; if (maskOverlay) sendBack(); } }, MASK_BACK_MS);
  };
  const grab = () => {
    stop();
    if (!maskOverlay) return;
    if (!hidden) { hidden = true; invoke("set_mask_overlay", { which: 0 }).catch(() => {}); }
  };
  document.addEventListener("pointerdown", (e) => { if (mine(e)) { held = true; grab(); } }, true);
  document.addEventListener("input", (e) => { if (mine(e)) { grab(); if (!held) arm(); } }, true);
  document.addEventListener("change", (e) => { if (mine(e) && hidden && !held) arm(); }, true);
  document.addEventListener("pointerup", () => { if (held) { held = false; if (hidden) arm(); } }, true);
  return { cancel() { stop(); hidden = false; held = false; }, waiting: () => hidden };
})();

/// Hovering a row of the list shows that mask's overlay while the pointer is on it (JW 150 B); `which` is 1-based, 0 = the pointer left, back to
/// the one pinned by Show where (or none). Nothing is stored: `maskOverlay` is the pinned one only.
function maskHover(which) {
  if (renderMasksPanel.hover === which) return;
  renderMasksPanel.hover = which;
  if (renderMasksPanel.view.mode === "off") return;
  invoke("set_mask_overlay_style", { style: maskViewBits() }).catch(() => {});
  invoke("set_mask_overlay", { which: which || maskOverlay }).catch(() => {});
}

/// Ask the backend what the shown mask selects, `ms` from now (an edit asks again after it settles). The answer paints the panel's
/// 'No match' words.
function maskCoverageSoon(ms = 350) {
  clearTimeout(renderMasksPanel.coverageTimer);
  if (!maskOverlay || renderMasksPanel.view.mode === "off") return;
  const which = maskOverlay;
  renderMasksPanel.coverageTimer = setTimeout(() => {
    invoke("mask_overlay_coverage")
      .then((c) => {
        if (maskOverlay !== which || !c) return;
        renderMasksPanel.coverage = { which, max: +c.max || 0, share: +c.share || 0 };
        paintMaskNotes();
      })
      .catch(() => {});
  }, ms);
}

/// The mask's real selection in its card's thumbnail place (#865), white = selected on black: drawn by the backend on the CPU from the
/// stored raster or the gradient (`mask_thumb`), and kept by the settings that decide the selection, so a card that comes back, or is
/// copied for the open and close motion, is painted at once. The backend answers null for a rule that reads the photo's colours, and
/// then the kind's icon stays until the GPU has drawn it from the open photo (`mask_thumbs`, below).
function maskThumbCache() {
  // maskThumbKey -> { w, h, alpha } | null; `asked` holds the keys in flight, `gpu` the ones the GPU was asked for
  return (maskThumbCache.v ||= { done: new Map(), asked: new Set(), gpu: new Set(), timer: 0 });
}
function maskThumbKey(masks, i) {
  return JSON.stringify([i, displayAspect().toFixed(3), currentDevelopPath || "", masks.map((m) => [m.id, m.invert, m.components])]);
}
const maskThumbFrom = (t) => (t && t.alpha ? { w: t.w, h: t.h, alpha: Uint8Array.from(atob(t.alpha), (c) => c.charCodeAt(0)) } : null);

/// The masks whose thumbnail the CPU could not draw (a brightness or colour rule reads the photo's own pixels) are drawn by the GPU from the
/// photo open in Develop, all in one request after the settings have been still for a moment, and kept by the settings and the photo (#865).
function maskThumbGpuSoon() {
  const st = maskThumbCache();
  clearTimeout(st.timer);
  st.timer = setTimeout(async () => {
    if (!onScreen("develop")) return;
    const masks = developState.masks || [];
    const want = [];
    masks.forEach((m, i) => {
      const key = maskThumbKey(masks, i);
      if (st.done.has(key) && st.done.get(key) === null && !st.gpu.has(key)) want.push([i, key]);
    });
    if (!want.length) return;
    want.forEach(([, key]) => st.gpu.add(key));
    try {
      const got = (await invoke("mask_thumbs", { indices: want.map(([i]) => i) })) || [];
      for (const t of got) {
        const w = want.find(([i]) => i === t.index);
        const thumb = maskThumbFrom(t);
        if (w && thumb) st.done.set(w[1], thumb);
      }
      maskThumbsInto(document);
    } catch (_) {
      want.forEach(([, key]) => st.gpu.delete(key)); // no photo yet: asked again with the next edit
    }
  }, 250);
}
function maskThumbsInto(root) {
  const masks = developState.masks || [];
  const { done: maskThumbs, asked: maskThumbAsked } = maskThumbCache();
  root.querySelectorAll(".mask-thumb[data-thumb]").forEach((el) => {
    const i = +el.dataset.thumb;
    if (!masks[i]) return;
    const key = maskThumbKey(masks, i);
    if (maskThumbs.has(key)) return paintMaskThumb(el, maskThumbs.get(key));
    if (maskThumbAsked.has(key)) return;
    maskThumbAsked.add(key);
    invoke("mask_thumb", { masks, index: i, aspect: displayAspect() })
      .then((t) => {
        if (maskThumbs.size > 200) maskThumbs.clear();
        maskThumbs.set(key, maskThumbFrom(t));
        maskThumbAsked.delete(key);
        if (!t || !t.alpha) maskThumbGpuSoon();
        maskThumbsInto(document);
      })
      .catch(() => maskThumbAsked.delete(key));
  });
}
function paintMaskThumb(el, t) {
  if (!t || !t.w || t.alpha.length < t.w * t.h) return; // no thumbnail: the icon stays
  let c = el.querySelector("canvas");
  if (!c) {
    c = document.createElement("canvas");
    el.textContent = "";
    el.appendChild(c);
  }
  c.width = t.w;
  c.height = t.h;
  const ctx = c.getContext("2d");
  if (!ctx) return;
  const img = ctx.createImageData(t.w, t.h);
  for (let k = 0; k < t.w * t.h; k++) {
    const v = t.alpha[k];
    img.data[4 * k] = img.data[4 * k + 1] = img.data[4 * k + 2] = v;
    img.data[4 * k + 3] = 255;
  }
  ctx.putImageData(img, 0, 0);
}

/// Why the shown mask selects nothing, in words (what kind of mask it is decides them).
function maskNoMatchWords(m) {
  const kind = m && m.components && m.components[0] ? m.components[0].kind : "";
  return MASK_WORDS.noMatchBy[kind] || MASK_WORDS.noMatch;
}

/// The words 'No match' on the shown mask's list row and under the drill-in's header, when the backend measured nothing selected.
function paintMaskNotes() {
  const masks = developState.masks || [];
  const empty = !!renderMasksPanel.coverage && renderMasksPanel.coverage.which === maskOverlay && renderMasksPanel.coverage.max < 0.01 && maskOverlay > 0 && renderMasksPanel.view.mode !== "off";
  document.querySelectorAll("[data-mask-note]").forEach((el) => {
    const on = empty && +el.dataset.maskNote + 1 === maskOverlay;
    el.hidden = !on;
    el.textContent = on ? (el.dataset.short ? "No match" : maskNoMatchWords(masks[+el.dataset.maskNote])) : "";
  });
}

/// The view switch (heat / solid / off, the grey-photo tick, the legend): in the list's header and the drill-in's.
function maskViewBarHtml() {
  const b = (id, word, tip) => `<button type="button" class="mv${renderMasksPanel.view.mode === id ? " on" : ""}" data-mv="${id}" title="${esc(tip)}">${esc(word)}</button>`;
  const heat = renderMasksPanel.view.mode === "heat";
  return `<div class="mask-view" role="group" aria-label="${esc(MASK_WORDS.viewTip)}" title="${esc(MASK_WORDS.viewTip)}">` +
    b("heat", MASK_WORDS.viewHeat, MASK_WORDS.viewHeatTip) + b("solid", MASK_WORDS.viewSolid, MASK_WORDS.viewSolidTip) + b("off", MASK_WORDS.viewOff, MASK_WORDS.viewOffTip) +
    (heat ? `<label title="${esc(MASK_WORDS.viewGreyTip)}"><input type="checkbox" data-mv-grey${renderMasksPanel.view.grey ? " checked" : ""}> ${esc(MASK_WORDS.viewGrey)}</label>` +
      `<span class="mask-legend" title="${esc(MASK_WORDS.legendTip)}"><i>0%</i><b></b><i>100%</i></span>` : "") +
    `</div>`;
}

/// Choose how a shown mask is drawn: remembered, applied to the photo at once. `patch` is { mode } and/or { grey }.
function setMaskView(patch) {
  const next = { ...renderMasksPanel.view, ...patch };
  if (!MASK_VIEW_MODES.includes(next.mode)) return false;
  renderMasksPanel.view = next;
  try { localStorage.setItem(MASK_VIEW_KEY, JSON.stringify(renderMasksPanel.view)); } catch (_) {}
  document.querySelectorAll(".mask-view").forEach((el) => { el.outerHTML = maskViewBarHtml(); });
  document.querySelectorAll(".mask-view [data-mv]").forEach((x) => (x.onclick = () => setMaskView({ mode: x.dataset.mv })));
  document.querySelectorAll(".mask-view [data-mv-grey]").forEach((x) => (x.onchange = () => setMaskView({ grey: x.checked })));
  invoke("set_mask_overlay_style", { style: maskViewBits() }).catch(() => {});
  if (maskOverlay) {
    invoke("set_mask_overlay", { which: renderMasksPanel.view.mode === "off" ? 0 : maskOverlay }).catch(() => {});
    maskCoverageSoon(0);
  }
  paintMaskNotes();
  return true;
}

/// The overlay is for setting a mask up: it goes when the tab or the photo does.
function maskOverlayOff() {
  toolMenuClose();
  maskHover(0);
  if (maskOverlay) setMaskOverlay(0);
  renderMasksPanel.coverage = null;
  renderMasksPanel.drill = -1; // a photo or a tab left: the next visit starts at the list (#853)
  renderMasksPanel.shown = -1;
  if (renderMasksPanel.motion) renderMasksPanel.motion.finish();
  maskScopeOff();
}

/// The right panel's other parts (histogram, tabs) are out of the way while one mask's settings are open (#853); this puts them back.
function maskScopeOff() {
  const aside = document.querySelector("#view-develop > aside");
  if (aside) aside.classList.remove("mask-scoped");
}

/// Esc / Back from one mask's settings to the list. True when it was open (goBack asks first).
function maskDrillBack() {
  if (!(renderMasksPanel.drill >= 0) || typeof developTab === "undefined" || developTab !== "masks") return false;
  renderMasksPanel.drill = -1;
  renderMasksPanel.go = { back: true };
  const host = document.getElementById("develop-controls");
  if (host) renderMasksPanel(host);
  return true;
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

/// The same for one component of a mask.
function editComponent(index, ci, edit) {
  editMask(index, (m) => ({ ...m, components: m.components.map((c, k) => (k === ci ? edit(c) : c)) }));
}

const maskFmt = (row, v) => (row.fmt ? row.fmt(v) : `${v > 0 && row.min < 0 ? "+" : ""}${Math.round(v)}`);

/// One slider row. `out` names its readout.
function maskSliderHtml(attrs, out, label, tip, value, min, max, step, text, def) {
  return `<div class="control" title="${esc(tip || label)}"><label><span>${esc(label)}</span><output data-mout="${out}">${esc(text)}</output></label>` +
    `<input type="range" ${attrs} min="${min}" max="${max}" step="${step}" value="${value}" data-def="${def}"></div>`;
}

/// The hue range being set from the photo (the Pick button), or null: { mi, ci }. View state.
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let huePick = null;

// ---- masks that use other masks (#150, docs/design/mask-reference.md) ----------------------------------

/// Mask `i`'s mask-reference components, each with the place of the mask it names (-1: it names none, or one that is not there).
const maskReads = (masks, i) => masks[i].components.filter((c) => c.kind === "mask").map((c) => ({ c, t: c.mask ? masks.findIndex((o) => o.id === c.mask) : -1 }));

/// Does mask `from` read mask `to`, directly or through others? (A visited set ends a loop a stored file may hold.)
function maskReaches(masks, from, to, seen = new Set()) {
  if (seen.has(from)) return false;
  seen.add(from);
  return maskReads(masks, from).some(({ t }) => t >= 0 && (t === to || maskReaches(masks, t, to, seen)));
}

/// The masks mask `mi` may read: not itself, not one that already reads it (that would be a loop, which the edit refuses), and only
/// ones that have an id to be named by.
const maskTargets = (masks, mi) => masks.map((m, i) => ({ m, i })).filter(({ m, i }) => i !== mi && m.id && !maskReaches(masks, i, mi));

/// A mask's name for a menu or a line: its own, or "Mask N"; two with one name are told apart by (2), (3).
function maskLabel(masks, i) {
  const name = (masks[i].name || "").trim() || `Mask ${i + 1}`;
  const same = masks.slice(0, i).filter((o, k) => ((o.name || "").trim() || `Mask ${k + 1}`) === name).length;
  return same ? `${name} (${same + 1})` : name;
}

/// The names of the masks that read mask `i`.
const maskUsers = (masks, i) => (masks[i].id ? masks.map((o, k) => ({ o, k })).filter(({ o, k }) => k !== i && o.components.some((c) => c.kind === "mask" && c.mask === masks[i].id)).map(({ k }) => maskLabel(masks, k)) : []);

const maskJoin = (names) => (names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}` : names[0] || "");

/// The references of mask `i` as an indented tree of names: "+ Sky", "− Plants", "× Subject", "(inverted)", and under each the references of
/// that mask in turn. A name that is already on the way down is not walked again.
function maskTreeLines(masks, i, depth = 0, path = [i]) {
  const glyph = { add: "+", subtract: "\u2212", intersect: "\u00d7" };
  const out = [];
  for (const { c, t } of maskReads(masks, i)) {
    const g = glyph[c.op] || "+";
    if (t < 0) {
      out.push({ depth, text: `${g} ${MASK_WORDS.gone}`, gone: true });
      continue;
    }
    out.push({ depth, text: `${g} ${maskLabel(masks, t)}${c.invert ? " (inverted)" : ""}` });
    if (!path.includes(t)) out.push(...maskTreeLines(masks, t, depth + 1, [...path, t]));
  }
  return out;
}

/// The tree and the "used by" line of mask `i`, or "".
function maskTreeHtml(masks, i) {
  const lines = maskTreeLines(masks, i);
  const users = maskUsers(masks, i);
  if (!lines.length && !users.length) return "";
  return `<div class="mask-tree">` +
    (lines.length ? `<div class="mask-tree-head">${MASK_WORDS.tree}</div>` + lines.map((l) => `<div class="mask-tree-line${l.gone ? " gone" : ""}" style="padding-left:${l.depth * 14}px">${esc(l.text)}</div>`).join("") : "") +
    (users.length ? `<div class="mask-tree-used">${esc(MASK_WORDS.usedBy(maskJoin(users)))}</div>` : "") +
    `</div>`;
}

/// The menu of a mask-reference component: the other masks by name, the one it reads selected; a target that is gone is shown as such.
function maskTargetHtml(c, ci, mi) {
  const masks = developState.masks || [];
  const targets = maskTargets(masks, mi);
  const at = c.mask ? masks.findIndex((o) => o.id === c.mask) : -1;
  const opts = targets.map(({ i }) => `<option value="${esc(masks[i].id)}"${at === i ? " selected" : ""}>${esc(maskLabel(masks, i))}</option>`);
  if (at >= 0 && !targets.some(({ i }) => i === at)) opts.unshift(`<option value="${esc(masks[at].id)}" selected>${esc(maskLabel(masks, at))}</option>`);
  if (at < 0) opts.unshift(`<option value="${esc(c.mask || "")}" selected disabled>${esc(MASK_WORDS.gone)}</option>`);
  return `<select data-ck="mask" data-ci="${ci}" aria-label="${esc(MASK_WORDS.maskPick)}"${at < 0 ? ` title="${esc(MASK_WORDS.goneTip)}"` : ""}>${opts.join("")}</select>`;
}

function componentHtml(c, ci, count, mi) {
  const kind = maskKind(c.kind);
  const picking = !!huePick && huePick.mi === mi && huePick.ci === ci;
  const pick = c.kind === "hue" ? `<div class="mask-line"><button type="button" class="link${picking ? " on" : ""}" data-hue-pick="${ci}" title="${esc(MASK_WORDS.pickTip)}">${picking ? MASK_WORDS.picking : MASK_WORDS.pick}</button></div>` : "";
  const sliders = kind.sliders
    .map((r) => maskSliderHtml(`data-ck="${r.k}" data-ci="${ci}"`, `ck:${ci}:${r.k}`, r.label, r.tip, c[r.k], r.min, r.max, 1, `${Math.round(c[r.k])}`, MASK_DEFS[r.k] != null ? MASK_DEFS[r.k] : 0))
    .join("");
  return `<div class="mask-comp" data-ci="${ci}">
    <div class="mask-line">
      <select data-ck="kind" data-ci="${ci}" aria-label="What this range selects">${MASK_KINDS.filter((k) => !k.hidden || c.kind === k.id).map((k) => `<option value="${k.id}"${c.kind === k.id ? " selected" : ""}>${k.label}</option>`).join("")}</select>
      <select data-ck="op" data-ci="${ci}" aria-label="How this joins the mask">${MASK_OPS.map((o) => `<option value="${o.id}"${c.op === o.id ? " selected" : ""}>${o.label}</option>`).join("")}</select>
      <label title="${esc(MASK_WORDS.invertTip)}"><input type="checkbox" data-ck="invert" data-ci="${ci}"${c.invert ? " checked" : ""}> ${MASK_WORDS.invert}</label>
      ${count > 1 ? `<button type="button" class="link" data-comp-del="${ci}" title="${esc(MASK_WORDS.delRange)}">✕</button>` : ""}
    </div>
    ${c.kind === "mask" ? `<div class="mask-line">${maskTargetHtml(c, ci, mi)}</div>` : ""}${pick}${sliders}
  </div>`;
}

/// What a mask is, in a line under its name: 'AI · found by the model', 'Brightness rule', '3 rules', 'Linear gradient'.
function maskKindLine(m) {
  if (m.group) return MASK_WORDS.kindAi;
  const comps = m.components.length ? m.components : [newComponent("luminance")];
  if (comps.length > 1) return MASK_WORDS.kindRules(comps.length);
  const k = MASK_KINDS.find((x) => x.id === comps[0].kind);
  const word = k ? k.label : "Mask";
  return comps[0].kind === "luminance" || comps[0].kind === "hue" ? MASK_WORDS.kindRule(word) : word;
}

/// The inside of a mask's card, the same in the list's row and in the open mask's header (#853: "this row is now the thing"): the thumbnail
/// place (the kind's icon for now), the name and what kind it is, then its controls. `head` is the header: its name is the mask's own box,
/// it has the X, and the row's short 'no match' note is not there.
function maskCardInner(m, i, head) {
  const kind = m.components[0] ? m.components[0].kind : "luminance";
  const name = head
    ? `<input type="text" class="mask-name mask-card-name" data-mk="name" value="${esc(m.name)}" maxlength="40" aria-label="Mask name">`
    : `<input type="text" class="mask-row-name mask-card-name" data-row-name="${i}" value="${esc(m.name)}" maxlength="40" aria-label="Mask name">`;
  // the controls are a tool row (ui/toolrow.js, #867): the icons this place wants first, the rest under the three dots, as many icons as fit the
  // card's own width (JW 150 B: the list manages masks, the open card shapes one)
  return `<span class="mask-thumb" data-thumb="${i}">${MASK_ICONS[kind] || ""}</span>` +
    `<span class="mask-card-text">${name}<span class="mask-card-kind">${esc(maskKindLine(m))}</span></span>` +
    (head ? "" : `<span class="mask-row-note" data-mask-note="${i}" data-short="1" hidden></span>`) +
    toolRowHtml(maskTools(m, i, head), maskToolRowOpts(i));
}

/// The tools of a mask's card, in this place's order (the first is the last to collapse, so with room for one icon it is Show where, #1010): Show where
/// (the overlay), the eye (the mask's effect on/off) and the trash, in the list's rows and in the open card's header alike; the header's X never collapses
/// (JW 210, #903: the trash is in the header too, as in the list). The eye keeps its meaning (JW 2026-11-29, store 234).
function maskTools(m, i, head) {
  const live = m.enabled !== false;
  return [
    { id: "where", icon: MASK_ICONS.where, label: MASK_WORDS.showWhere, pressedLabel: MASK_WORDS.hideWhere, tip: MASK_WORDS.showWhereTip, pressed: i + 1 === maskOverlay, attrs: `data-mask-where="${i}"`, cls: " mask-where" },
    { id: "eye", icon: live ? MASK_ICONS.eye : MASK_ICONS.eyeOff, label: live ? MASK_WORDS.eyeItemOn : MASK_WORDS.eyeItemOff, tip: live ? MASK_WORDS.eyeOn : MASK_WORDS.eyeOff, pressed: live, attrs: `data-mask-eye="${i}"`, cls: live ? " mask-eye" : " mask-eye off" },
    { id: "del", icon: MASK_ICONS.trash, label: MASK_WORDS.delItem, tip: MASK_WORDS.trashTip, danger: true, attrs: `data-mask-del="${i}"` },
    ...(head ? [{ id: "close", icon: MASK_ICONS.close, label: MASK_WORDS.close, tip: MASK_WORDS.closeTip, pin: true, attrs: `id="mask-back"`, cls: " mask-close" }] : []),
  ];
}

const maskToolRowOpts = (i) => ({ id: String(i), rowCls: "mask-card-ctl", btnCls: "mask-ibtn", more: { attrs: `data-mask-more="${i}"`, cls: " mask-more", tip: MASK_WORDS.moreTip, icon: MASK_ICONS.more } });

/// Wire the tool rows under `scope` (the list's rows, or the open card's header): the dots, and the icons that do not fit going into them. The
/// menu's own items are Rename and Invert (Show where is an icon in both places, and goes under the dots with the others when there is no room).
function maskToolRows(scope, host) {
  scope.querySelectorAll("[data-toolrow]").forEach((root) => {
    const i = +root.dataset.toolrow;
    const m = (developState.masks || [])[i];
    if (!m) return;
    const head = !!root.closest(".mask-drill");
    toolRowWire(root, maskTools(m, i, head), {
      fit: ".mask-card-bar",
      flex: ".mask-card-text",
      minFlex: 92, // 'Bright rocks' in full
      max: head ? undefined : 3, // the list: Show where, the eye and the trash, as many as fit, then the dots (JW 150 B, #1010)
      menuCls: "mask-menu",
      actAttr: "data-mask-act",
      items: () => maskMenuItems((developState.masks || [])[i] || m, i, head, host),
    });
  });
}

/// The menu's own items for mask `m` (the tools that have collapsed come before them, from the tool row).
function maskMenuItems(m, i, head, host) {
  const run = (act) => () => maskMenuAct(act, i, head, host);
  return [
    { act: "rename", label: MASK_WORDS.rename, icon: MASK_ICONS.rename, run: run("rename") },
    { act: "invert", label: MASK_WORDS.invertItem, icon: MASK_ICONS.invert, tip: MASK_WORDS.invertItemTip, checked: !!m.invert, run: run("invert") },
    ...(m.components.length > 1 ? [{ act: "flatten", label: MASK_WORDS.flatten, icon: MASK_ICONS.rename, tip: MASK_WORDS.flattenTip, run: run("flatten") }] : []),
  ];
}

function maskMenuAct(act, i, head, host) {
  const masks = developState.masks || [];
  if (!masks[i]) return;
  if (act === "rename") {
    const input = host.querySelector(head ? ".mask-card-name[data-mk=name]" : `.mask-row-name[data-row-name="${i}"]`);
    if (input) { input.focus(); input.select(); }
    return;
  }
  if (act === "invert") {
    const before = { ...developState };
    editMask(i, (m) => ({ ...m, invert: !m.invert }));
    commitUndoSnapshot(before);
    saveDevelop();
    renderMasksPanel(host);
    return;
  }
  if (act === "flatten") {
    const before = { ...developState };
    Bus.request("develop.mask.flatten.run", { path: currentDevelopPath, masks: masks, id: masks[i].id, aspect: baseDisplayAspect })
      .then((next) => { replaceMasks(next, before); renderMasksPanel(host); })
      .catch((why) => showKeyHint(MASK_WORDS.flattenFailed(String(why).replace(/^Not flattened: /, ""))));
    return;
  }
  if (act === "delete") deleteMask(i, host);
}

/// Delete mask `i` (one undo step); refused, in words, while another mask reads it. From inside the open mask it goes back to the list.
function deleteMask(i, host) {
  const users = maskUsers(developState.masks, i);
  if (users.length) return showKeyHint(MASK_WORDS.inUse(maskLabel(developState.masks, i), maskJoin(users.map((u) => `'${u}'`)), users.length > 1));
  if (maskOverlay === i + 1) setMaskOverlay(0);
  else if (maskOverlay > i + 1) setMaskOverlay(maskOverlay - 1);
  maskHover(0);
  replaceMasks(developState.masks.filter((_, k) => k !== i));
  if (host.querySelector(".mask-drill")) renderMasksPanel.drill = -1; // deleted from inside it: back to the list
  renderMasksPanel(host);
}

function maskHtml(m, i) {
  const comps = m.components.length ? m.components : [newComponent("luminance")];
  const locals = MASK_LOCALS.map((r) =>
    maskSliderHtml(`data-lk="${r.k}"`, `lk:${r.k}`, r.label, r.label, m.local[r.k] || 0, r.min, r.max, r.step, maskFmt(r, m.local[r.k] || 0), 0)
  ).join("");
  const fold = renderMasksPanel.fold;
  const folded = (sec) => { const k = `${m.id ?? i}:${sec}`; return k in fold ? fold[k] : sec === "sel" && !!m.group; };
  const sec = (id, title, summary, body) => `<div class="mask-sec${folded(id) ? " folded" : ""}" data-sec="${id}">` +
    `<div class="mask-sec-head" data-mask-fold="${id}" role="button" tabindex="0" aria-expanded="${folded(id) ? "false" : "true"}"><b>${esc(title)}</b><i aria-hidden="true">▾</i></div>` +
    `${summary ? `<div class="mask-sec-sum">${esc(summary)}</div>` : ""}<div class="mask-sec-body">${body}</div></div>`;
  const selects = `${maskTreeHtml(developState.masks || [], i)}
      ${maskSkyHtml(m)}
      ${comps.map((c, ci) => componentHtml(c, ci, comps.length, i)).join("")}
      <div class="mask-line"><button type="button" class="link" data-comp-add="${i}" title="${esc(comps.length >= MASK_COMPONENTS_MAX ? MASK_WORDS.addRangeFull : MASK_WORDS.addRangeTip)}"${comps.length >= MASK_COMPONENTS_MAX ? " disabled" : ""}>+ ${MASK_WORDS.addRange}</button></div>
      <div class="mask-line">
        <label title="${esc(MASK_WORDS.invertTip)}"><input type="checkbox" data-mk="invert"${m.invert ? " checked" : ""}> ${MASK_WORDS.invert}</label>
      </div>`;
  // Amount scales the whole mask, every slider below it (JW 2851): its own block with its own caption, a rule under it, a heavier track
  const changes = `<div class="mask-amount"><div class="mask-amount-cap">${MASK_WORDS.amountCap}</div>${maskSliderHtml('data-mk="amount"', "mk:amount", MASK_WORDS.amount, "how strongly the mask applies", m.amount, 0, 100, 1, `${Math.round(m.amount)}`, 100)}</div>
      <div class="mask-amount-cap mask-adjust-cap">${MASK_WORDS.adjustCap}</div>
      ${locals}`;
  return `<section class="mask-card" data-mask="${i}">
    <div class="mask-drill-head mask-card-bar">${maskCardInner(m, i, true)}</div>
    ${maskViewBarHtml()}<div class="mask-nomatch" data-mask-note="${i}" hidden></div>
    <div class="mask-scope">${MASK_WORDS.scope(m.name)}</div>
    ${sec("sel", MASK_WORDS.secSelects, m.group ? MASK_WORDS.secAiSummary : "", selects)}
    ${sec("chg", MASK_WORDS.secChanges, "", changes)}
  </section>`;
}

/// The Sky mask's choices (#862, #860), on a SKY mask only: Clear sky (clouds weaker, today's, the default) or Whole sky (clouds at full
/// strength), and Precise edges (slow), off unless asked. A choice already made is a stored swap, instant; one not made yet is made in a
/// task (a few seconds for the whole sky; seconds to tens of seconds for the precise edges), and while it is the controls are held and say
/// so. The requests in flight are `renderMasksPanel.skyPending` (mask id -> { mode, precise } asked for): a render that finds the mask
/// already so clears the entry.
function maskSkyHtml(m) {
  if (m.group !== "sky") return "";
  const mode = m.sky_mode === "whole" ? "whole" : "clear";
  const want = renderMasksPanel.skyPending[m.id];
  if (want && want.mode === mode && want.precise === !!m.precise) delete renderMasksPanel.skyPending[m.id];
  const busy = !!renderMasksPanel.skyPending[m.id];
  const dis = busy ? " disabled" : "";
  const radio = (v, word, note) => `<label class="mask-radio" title="${esc(note)}"><input type="radio" name="sky-mode-${esc(m.id)}" data-mk-skymode="${v}"${mode === v ? " checked" : ""}${dis}> ${esc(word)}<span class="mask-radio-note">${esc(note)}</span></label>`;
  return `<div class="mask-sky" data-sky="${esc(m.id)}" role="radiogroup" aria-label="${esc(MASK_WORDS.skyChoice)}">
    ${radio("clear", MASK_WORDS.skyClear, MASK_WORDS.skyClearNote)}
    ${radio("whole", MASK_WORDS.skyWhole, MASK_WORDS.skyWholeNote)}
    <div class="mask-line mask-precise" data-precise="${esc(m.id)}">
      <label title="${esc(MASK_WORDS.preciseNote)}"><input type="checkbox" data-mk-precise${m.precise ? " checked" : ""}${dis}> ${MASK_WORDS.precise}</label>
      <span class="mask-precise-note"><span${busy ? " class=\"off\" aria-hidden=\"true\"" : ""}>${esc(MASK_WORDS.preciseNote)}</span><span${busy ? "" : " class=\"off\" aria-hidden=\"true\""}>${esc(MASK_WORDS.skyBusy)}</span></span>
    </div>
  </div>`;
}

/// Change sky mask `m`'s choice on the open photo: `patch` is { mode } and/or { precise }. The backend does it as one task and one change of
/// the edit; the panel shows the new state when the edit changes.
async function setMaskSky(m, patch) {
  if (!currentDevelopPath || m.group !== "sky") return false;
  const was = { mode: m.sky_mode === "whole" ? "whole" : "clear", precise: !!m.precise };
  renderMasksPanel.skyPending[m.id] = { ...was, ...patch };
  try {
    const r = await Bus.request("develop.mask.sky.set", { path: currentDevelopPath, mask: m.id, ...patch });
    if (r && r.getting) {
      // not made yet: the choice is not held as pending, in case the download fails
      delete renderMasksPanel.skyPending[m.id];
      showKeyHint(r.getting);
    }
    if (renderMasksPanel.lastHost) renderMasksPanel(renderMasksPanel.lastHost);
    return true;
  } catch (err) {
    delete renderMasksPanel.skyPending[m.id];
    showKeyHint(String((err && err.message) || err) || MASK_WORDS.preciseFailed);
    if (renderMasksPanel.lastHost) renderMasksPanel(renderMasksPanel.lastHost);
    return false;
  }
}

/// The open mask's settings, drawn: the frame is the `.mask-drill`, the header is the mask's own row.
function maskDrillHtml(masks, drill) {
  return `<div class="mask-drill" data-drill="${drill}">${maskHtml(masks[drill], drill)}</div>`;
}

const maskReducedMotion = () => !!(window.matchMedia && window.matchMedia("(prefers-reduced-motion)").matches);

/// Draw the Masks tab into `host`. Going into a mask or back out of it is one continuous motion when a click asked for it (`renderMasksPanel.go`,
/// set by the click that opens, the X and Esc): see maskMotionIn and maskMotionOut. A render that finds one running finishes it first.
function renderMasksPanel(host) {
  if (renderMasksPanel.motion) renderMasksPanel.motion.finish();
  renderMasksPanel.lastHost = host;
  const masks = developState.masks || [];
  // a mask the AI made while the panel was open: it was asked for by a tile, so the panel opens it (#853)
  if (renderMasksPanel.pendingFrom != null && masks.length > renderMasksPanel.pendingFrom) {
    renderMasksPanel.drill = masks.length - 1;
    setMaskOverlay(masks.length); // an opened mask shows where by default (#1010)
    renderMasksPanel.pendingFrom = null;
    renderMasksPanel.go = { from: null };
  }
  if (!(renderMasksPanel.drill >= 0 && renderMasksPanel.drill < masks.length)) renderMasksPanel.drill = -1;
  const drill = renderMasksPanel.drill;
  const go = renderMasksPanel.go;
  renderMasksPanel.go = null;
  const was = renderMasksPanel.shown;
  renderMasksPanel.shown = drill;
  const moving = !!go && host.childElementCount > 0 && ((was < 0 && drill >= 0) || (was >= 0 && drill < 0));
  if (moving && !maskReducedMotion()) return drill >= 0 ? maskMotionIn(host, drill, go.from) : maskMotionOut(host, was);
  paintMasksPanel(host, masks, drill);
  if (moving) host.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 120 }); // reduced motion: a cross-fade, no movement
}

/// The tile ids the photo already has a mask of (#1085): an AI group or face part by the mask's group, Smooth backdrop by the mask it makes, a hand-made kind by
/// its rules. "Combine masks" is never one: it only combines the others.
function maskKindsPresent(masks) {
  const out = new Set();
  for (const m of masks) {
    if (m.group) out.add(m.group);
    if (m.name === SMOOTH_BACKDROP_LABEL) out.add("backdrop");
    for (const c of m.components || []) if (c.kind !== "mask") out.add(c.kind);
  }
  return out;
}

/// The panel at rest: the list and the tiles, or one mask's settings (and then the histogram and the tabs step aside).
function paintMasksPanel(host, masks, drill) {
  toolMenuClose();
  maskHover(0);
  const aside = host.parentElement;
  if (aside) aside.classList.toggle("mask-scoped", drill >= 0);
  if (drill >= 0) {
    host.innerHTML = maskDrillHtml(masks, drill);
    wireMasksPanel(host);
    maskThumbsInto(host);
    maskCoverageSoon();
    return;
  }
  const rows = masks
    .map((m, i) => `<div class="mask-row mask-card-bar${m.enabled !== false ? "" : " off"}${i + 1 === maskOverlay ? " shown" : ""}" data-mask-row="${i}" title="${esc(MASK_WORDS.openTip)}">${maskCardInner(m, i, false)}</div>`)
    .join("");
  const list = `<div class="mask-list"><div class="mask-section-head">${MASK_WORDS.listHead}</div>${masks.length ? maskViewBarHtml() : ""}${rows || `<div class="dev-note">${MASK_WORDS.none}</div>`}</div>`;
  const full = masks.length >= MASK_MAX;
  const kinds = maskKindsPresent(masks);
  const tile = (t) => {
    const noOther = t.id === "mask" && !masks.length;
    const tip = full ? MASK_WORDS.tileFull : noOther ? MASK_WORDS.needMask : t.id === "backdrop" ? MASK_WORDS.backdropTip : t.face ? MASK_WORDS.faceTip : t.ai ? MASK_WORDS.aiTip : MASK_WORDS.addTip;
    const title = t.tile ? `${t.label}: ${tip}` : tip; // a short tile word's tooltip names it in full
    return `<button type="button" class="mask-tile choice${kinds.has(t.id) ? " changed" : ""}" data-mask-${t.ai ? "ai" : "new"}="${t.id}" data-tile="${t.id}"${full || noOther ? " disabled" : ""} title="${esc(title)}">${MASK_ICONS[t.id] || ""}<span class="mask-tile-word">${esc(t.tile || t.label)}</span><span class="mask-tile-note"></span></button>`;
  };
  const tiles = `<div class="mask-tiles-wrap"><div class="mask-section-head">${MASK_WORDS.tilesHead}</div>` +
    `<div class="mask-tiles-sub">${MASK_WORDS.tilesAi}</div><div class="mask-tiles mask-add">${MASK_TILES.filter((t) => t.ai && !t.face).map(tile).join("")}</div>` +
    `<div class="mask-tiles-sub">${MASK_WORDS.tilesFace}</div><div class="mask-tiles mask-add">${MASK_TILES.filter((t) => t.face).map(tile).join("")}</div>` +
    `<div class="mask-tiles-sub">${MASK_WORDS.tilesHand}</div><div class="mask-tiles mask-add">${MASK_TILES.filter((t) => !t.ai).map(tile).join("")}</div></div>`;
  host.innerHTML = MASKS_LIST_FIRST ? list + tiles : tiles + list;
  wireMasksPanel(host);
  maskThumbsInto(host);
  maskCoverageSoon();
}

/// A copy of `el` that flies on its own above the panel (a fixed box at `rect`): the row that becomes the header, and back.
function maskGhost(el, rect) {
  const g = el.cloneNode(true);
  g.removeAttribute("id");
  g.querySelectorAll("[id]").forEach((x) => x.removeAttribute("id"));
  g.classList.add("mask-ghost");
  Object.assign(g.style, maskBox(rect));
  document.body.appendChild(g);
  maskThumbsInto(g); // a copied canvas is blank: paint the copy from what is kept
  return g;
}
const maskBox = (r) => ({ left: `${r.left}px`, top: `${r.top}px`, width: `${r.width}px`, height: `${r.height}px` });

/// Into mask `drill`: the clicked row (or tile) grows into the header while the panel slides away to the left and the mask's own panel slides
/// in from the right. Every rect is a LAYOUT rect measured before anything moves, never one mid-animation. `fromEl` is the row or tile (null: the
/// AI made the mask later, nothing to grow from). One transition at a time: the next render (or click) finishes this one first.
function maskMotionIn(host, drill, fromEl) {
  const aside = host.parentElement;
  const masks = developState.masks || [];
  const from = fromEl && fromEl.isConnected ? fromEl.getBoundingClientRect() : null;
  const sibs = [...aside.children];
  const inc = document.createElement("div");
  inc.className = "mask-incoming";
  inc.innerHTML = maskDrillHtml(masks, drill);
  aside.classList.add("mask-motion");
  inc.style.top = `${aside.scrollTop + (parseFloat(getComputedStyle(aside).paddingTop) || 0)}px`;
  aside.appendChild(inc);
  const head = inc.querySelector(".mask-drill-head");
  const to = head.getBoundingClientRect();
  const ghost = from ? maskGhost(fromEl, from) : null;
  if (ghost) head.style.visibility = "hidden";
  const o = { duration: MASK_MOTION_MS, easing: MASK_MOTION_EASE };
  const anims = [
    ...sibs.map((x) => x.animate([{ transform: "translateX(0)", opacity: 1 }, { transform: "translateX(-35%)", opacity: 0 }], { ...o, fill: "forwards" })),
    inc.animate([{ transform: "translateX(100%)" }, { transform: "translateX(0)" }], o),
  ];
  if (ghost) anims.push(ghost.animate([maskBox(from), maskBox(to)], { ...o, fill: "forwards" }));
  let done = false;
  const finish = () => {
    if (done) return;
    done = true;
    anims.forEach((a) => { a.onfinish = null; a.cancel(); });
    if (ghost) ghost.remove();
    inc.remove();
    aside.classList.remove("mask-motion");
    renderMasksPanel.motion = null;
    paintMasksPanel(host, developState.masks || [], renderMasksPanel.drill);
  };
  renderMasksPanel.motion = { finish };
  anims[sibs.length].onfinish = finish;
  setTimeout(finish, MASK_MOTION_MS + 100); // a hidden pane or page may never run the animation to its end: the panel must not be left half-way
}

/// Back from mask `was` to the list: the header shrinks into its row, the open mask slides away to the right and the list slides back in.
function maskMotionOut(host, was) {
  const aside = host.parentElement;
  const drillEl = host.querySelector(".mask-drill");
  if (!drillEl) return paintMasksPanel(host, developState.masks || [], -1);
  aside.scrollTop = 0;
  const head = drillEl.querySelector(".mask-drill-head");
  const from = head.getBoundingClientRect();
  const box = drillEl.getBoundingClientRect(), ar = aside.getBoundingClientRect();
  const out = drillEl.cloneNode(true);
  out.classList.add("mask-outgoing");
  Object.assign(out.style, { left: `${box.left - ar.left - aside.clientLeft}px`, top: `${box.top - ar.top - aside.clientTop}px`, width: `${box.width}px` });
  out.querySelectorAll("[id]").forEach((x) => x.removeAttribute("id"));
  aside.classList.add("mask-motion");
  aside.appendChild(out);
  const sibs = [...aside.children].filter((x) => x !== out);
  paintMasksPanel(host, developState.masks || [], -1); // the list at rest: the target is measured where it will be
  const row = host.querySelector(`.mask-row[data-mask-row="${was}"]`);
  const to = row ? row.getBoundingClientRect() : null;
  const ghost = to ? maskGhost(head, from) : null;
  out.querySelector(".mask-drill-head").style.visibility = ghost ? "hidden" : "";
  if (row && ghost) row.style.visibility = "hidden";
  const o = { duration: MASK_MOTION_MS, easing: MASK_MOTION_EASE };
  const anims = [
    ...sibs.map((x) => x.animate([{ transform: "translateX(-35%)", opacity: 0 }, { transform: "translateX(0)", opacity: 1 }], o)),
    out.animate([{ transform: "translateX(0)" }, { transform: "translateX(100%)" }], { ...o, fill: "forwards" }),
  ];
  if (ghost) anims.push(ghost.animate([maskBox(from), maskBox(to)], { ...o, fill: "forwards" }));
  let done = false;
  const finish = () => {
    if (done) return;
    done = true;
    anims.forEach((a) => { a.onfinish = null; a.cancel(); });
    if (ghost) ghost.remove();
    out.remove();
    if (row) row.style.visibility = "";
    aside.classList.remove("mask-motion");
    renderMasksPanel.motion = null;
  };
  renderMasksPanel.motion = { finish };
  anims[sibs.length].onfinish = finish;
  setTimeout(finish, MASK_MOTION_MS + 100); // a hidden pane or page may never run the animation to its end: the panel must not be left half-way
}
renderMasksPanel.shown = -1; // what is drawn now: -1 the list, else the open mask's place
renderMasksPanel.go = null; // set by the click that asks for a motion (the row or tile it grows from), read by the next render
renderMasksPanel.motion = null; // the transition running now: { finish }
renderMasksPanel.fold = {}; // an open mask's card folded or open (`${mask id}:${sel|chg}` -> folded)
renderMasksPanel.drill = -1;
renderMasksPanel.hover = 0; // the row the pointer is on in the list (1-based, 0 none): its overlay shows while it is (maskHover)
renderMasksPanel.pendingFrom = null;
renderMasksPanel.view = maskViewLoad();
renderMasksPanel.coverage = null;
renderMasksPanel.coverageTimer = null;
renderMasksPanel.skyPending = {};
renderMasksPanel.lastHost = null;

/// What a model can select (develop.mask.add `group`).
const MASK_AI_GROUPS = [
  { id: "sky", label: "Sky" },
  { id: "plants", label: "Plants" },
  { id: "person", label: "Person" },
  { id: "water", label: "Water" },
  { id: "building", label: "Building" },
  { id: "ground", label: "Ground" },
  { id: "subject", label: "Subject" },
];

/// Which AI models are installed, from `models.list` (null until it has been read). A region group
/// (sky...) needs the model that ships with the app; the subject needs the download.
// loose: a cache of backend answers, rebuilt when asked: not view or data
let maskModels = null;
const MASK_REGION_GROUPS = ["sky", "plants", "person", "water", "building", "ground"];

async function loadMaskModels() {
  try {
    const r = await Bus.request("models.list", {});
    if (r && Array.isArray(r.models)) maskModels = Object.fromEntries(r.models.map((m) => [m.id, m]));
  } catch (err) {
    // keep what was known: the list is a hint, the command says it in words when it refuses
  }
  return maskModels;
}

/// Say in the list what a choice would download first: the region model (fetched by itself on the first use, #1132), the subject's (asked for).
function paintAiList(host) {
  if (!maskModels) return;
  const regions = maskModels.regions, subject = maskModels.subject;
  for (const t of host.querySelectorAll(".mask-tile[data-mask-ai]")) {
    const id = t.dataset.maskAi;
    const note = t.querySelector(".mask-tile-note");
    if ((MASK_REGION_GROUPS.includes(id) || id === "backdrop") && regions && !regions.installed) {
      if (note) note.textContent = MASK_WORDS.tileDownload(Math.round(regions.bytes / 1e6));
    } else if ((id === "subject" || id === "backdrop") && subject && !subject.installed) {
      if (note) note.textContent = MASK_WORDS.tileDownload(Math.round(subject.bytes / 1e6));
    }
  }
}

/// A press on Subject when its model is not installed: say how big it is and ask, then start the download.
async function offerSubjectDownload() {
  const m = maskModels && maskModels.subject;
  if (!m) return false;
  if (!(await askUser(MASK_WORDS.aiDownload(Math.round(m.bytes / 1e6)), { title: "Download the subject model", kind: "info", okLabel: "Download", cancelLabel: "Not now" }))) return false;
  try {
    await Bus.request("models.download.run", { id: "subject" });
    showKeyHint(MASK_WORDS.aiDownloading);
    return true;
  } catch (err) {
    showKeyHint(String((err && err.message) || err));
    return false;
  }
}

/// Ask for an AI mask of the photo open in Develop: the model runs once, on the Rust side, and the mask is
/// added to the stored edit as one step; the panel then shows what the edit holds now.
async function addAiMask(group) {
  if (!currentDevelopPath) return false;
  showKeyHint(MASK_WORDS.aiBusy);
  try {
    const r = await Bus.request("develop.mask.add", { path: currentDevelopPath, group });
    showKeyHint((r && r.getting) || MASK_WORDS.aiDone);
    return true;
  } catch (err) {
    showKeyHint(String((err && err.message) || err));
    return false;
  }
}

/// Smooth the backdrop of the photo open in Develop (#908): one command makes the mask (the wall and floor, less the subject and a margin around it) and
/// puts Smooth on it, as one step; the mask is added to the stored edit when its task ends, and the panel then shows what the edit holds.
async function addBackdropMask() {
  if (!currentDevelopPath) return false;
  showKeyHint(MASK_WORDS.aiBusy);
  try {
    const r = await Bus.request("develop.backdrop.smooth.run", { paths: [currentDevelopPath] });
    showKeyHint((r && r.getting) || MASK_WORDS.backdropDone);
    return true;
  } catch (err) {
    showKeyHint(String((err && err.message) || err));
    return false;
  }
}

/// Start or stop picking the colour of hue range `ci` of mask `mi` off the photo.
function setHuePick(target) {
  huePick = target;
  setViewportCursor(target ? "cross" : "default");
  if (target) showKeyHint(MASK_WORDS.picking);
}

/// A press on the photo while picking: ask for the hue there and put it on the range.
async function onHuePointer(e) {
  if (e.kind !== "down" || !onScreen("develop") || !huePick) return;
  const hit = zoomHit(e);
  if (!hit || !currentDevelopPath) return;
  const { mi, ci } = huePick;
  const path = currentDevelopPath;
  let r;
  try {
    r = await Bus.request("develop.hue.get", { path, x: hit.fx, y: hit.fy });
  } catch (err) {
    showKeyHint(String((err && err.message) || err)); // the reason the spot has no hue, in words
    return;
  }
  if (path !== currentDevelopPath) return;
  applyPickedHue(mi, ci, r);
}

/// Set the hue of range `ci` of mask `mi` to the hue `r.hue` (degrees), as one undo step, and stop picking.
function applyPickedHue(mi, ci, r) {
  const before = { ...developState };
  editComponent(mi, ci, (c) => ({ ...c, hue: r.hue }));
  pushDevelop();
  commitUndoSnapshot(before);
  saveDevelop();
  setHuePick(null);
  const host = document.getElementById("develop-controls");
  if (host && developTab === "masks") renderMasksPanel(host);
}

function wireMasksPanel(host) {
  host.querySelectorAll("[data-mk-precise]").forEach((c) => {
    c.onchange = () => {
      const m = (developState.masks || [])[+c.closest("[data-mask]").dataset.mask];
      if (m) setMaskSky(m, { precise: c.checked });
    };
  });
  host.querySelectorAll("[data-mk-skymode]").forEach((r) => {
    r.onchange = () => {
      const m = (developState.masks || [])[+r.closest("[data-mask]").dataset.mask];
      if (m && r.checked) setMaskSky(m, { mode: r.dataset.mkSkymode });
    };
  });
  host.querySelectorAll("[data-mv]").forEach((b) => (b.onclick = () => setMaskView({ mode: b.dataset.mv })));
  host.querySelectorAll("[data-mv-grey]").forEach((c) => (c.onchange = () => setMaskView({ grey: c.checked })));
  paintMaskNotes();
  host.querySelectorAll("[data-hue-pick]").forEach((b) => {
    b.onclick = () => {
      const mi = +b.closest("[data-mask]").dataset.mask, ci = +b.dataset.huePick;
      setHuePick(huePick && huePick.mi === mi && huePick.ci === ci ? null : { mi, ci });
      renderMasksPanel(host);
    };
  });
  // the tiles (#853): a click makes that kind of mask and opens it
  host.querySelectorAll(".mask-tile[data-mask-ai]").forEach((t) => {
    t.onclick = () => {
      const group = t.dataset.maskAi;
      const masks = developState.masks || [];
      if (masks.length >= MASK_MAX) return showKeyHint(MASK_WORDS.full);
      if ((group === "subject" || group === "backdrop") && maskModels && maskModels.subject && !maskModels.subject.installed) {
        offerSubjectDownload().then(() => loadMaskModels());
        return;
      }
      renderMasksPanel.pendingFrom = masks.length; // when the mask arrives, the panel opens it
      (group === "backdrop" ? addBackdropMask() : addAiMask(group)).then((ok) => { if (!ok) renderMasksPanel.pendingFrom = null; });
    };
  });
  if (host.querySelector(".mask-tile[data-mask-ai]")) {
    paintAiList(host);
    loadMaskModels().then(() => paintAiList(host));
  }
  host.querySelectorAll(".mask-tile[data-mask-new]").forEach((t) => {
    t.onclick = () => {
      const masks = developState.masks || [];
      if (masks.length >= MASK_MAX) return showKeyHint(MASK_WORDS.full);
      if (t.dataset.maskNew === "mask" && !masks.length) return showKeyHint(MASK_WORDS.needMask);
      replaceMasks([...masks, newMaskOfKind(t.dataset.maskNew, masks)]);
      if (t.dataset.maskNew === "polygon") polyStart(developState.masks.length - 1, 0);
      renderMasksPanel.drill = developState.masks.length - 1;
      setMaskOverlay(developState.masks.length); // a new mask shows where by default (#1010)
      renderMasksPanel.go = { from: t };
      renderMasksPanel(host);
    };
  });
  // the list: a click on a row opens that mask; its name is edited in place; the Show and delete buttons are the rows' own
  host.querySelectorAll(".mask-row").forEach((row) => {
    const i = +row.dataset.maskRow;
    row.addEventListener("mouseenter", () => maskHover(i + 1));
    row.addEventListener("mouseleave", () => maskHover(0));
    row.addEventListener("click", (e) => {
      if (e.target.closest("button, input")) return;
      maskHover(0);
      renderMasksPanel.drill = i;
      setMaskOverlay(i + 1); // a picked mask shows where by default; Show where hides it (#1010)
      renderMasksPanel.go = { from: row };
      renderMasksPanel(host);
    });
    const name = row.querySelector(".mask-row-name");
    name.addEventListener("keydown", (e) => e.stopPropagation()); // typing a name is not a shortcut
    name.addEventListener("change", () => {
      const before = { ...developState };
      editMask(i, (m) => ({ ...m, name: name.value.trim() || m.name }));
      commitUndoSnapshot(before);
      saveDevelop();
    });
  });
  // the eye: one undo step; the mask's adjustments stop applying (its selection is unchanged); the list redraws struck through
  host.querySelectorAll("[data-mask-eye]").forEach((b) => {
    b.onclick = (e) => {
      e.stopPropagation();
      const i = +b.dataset.maskEye;
      replaceMasks(developState.masks.map((m, k) => (k === i ? { ...m, enabled: m.enabled === false } : m)));
      renderMasksPanel(host);
    };
  });
  host.querySelectorAll("[data-mask-fold]").forEach((h) => {
    const toggle = () => {
      const card = h.closest("[data-mask]");
      const m = card && (developState.masks || [])[+card.dataset.mask];
      if (!m) return;
      const now = h.closest(".mask-sec").classList.toggle("folded");
      renderMasksPanel.fold[`${m.id ?? card.dataset.mask}:${h.dataset.maskFold}`] = now;
      h.setAttribute("aria-expanded", now ? "false" : "true");
    };
    h.onclick = toggle;
    h.onkeydown = (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); e.stopPropagation(); toggle(); } };
  });
  const back = host.querySelector("#mask-back");
  if (back) back.onclick = () => maskDrillBack();
  host.querySelectorAll("[data-mask-where]").forEach((b) => {
    b.onclick = (e) => {
      e.stopPropagation();
      setMaskOverlay(+b.dataset.maskWhere + 1 === maskOverlay ? 0 : +b.dataset.maskWhere + 1);
    };
  });
  maskToolRows(host, host);
  host.querySelectorAll("[data-mask-del]").forEach((b) => {
    b.onclick = (e) => {
      e.stopPropagation();
      deleteMask(+b.dataset.maskDel, host);
    };
  });
  host.querySelectorAll("[data-comp-add]").forEach((b) => {
    b.onclick = () => {
      const i = +b.dataset.compAdd;
      if (developState.masks[i].components.length >= MASK_COMPONENTS_MAX) return;
      replaceMasks(developState.masks.map((m, k) => (k === i ? { ...m, components: [...m.components, newComponent("luminance", "subtract")] } : m)));
      renderMasksPanel(host);
    };
  });
  host.querySelectorAll("[data-comp-del]").forEach((b) => {
    b.onclick = () => {
      const i = +b.closest(".mask-card").dataset.mask;
      const ci = +b.dataset.compDel;
      replaceMasks(developState.masks.map((m, k) => (k === i ? { ...m, components: m.components.filter((_, c) => c !== ci) } : m)));
      renderMasksPanel(host);
    };
  });
  host.querySelectorAll(".mask-card").forEach((card) => {
    const i = +card.dataset.mask;
    // What a control edits: the mask, one of its components, or one of its local sliders.
    const setter = (el, v) => {
      if (el.dataset.mk) return (m) => ({ ...m, [el.dataset.mk]: v });
      if (el.dataset.lk) return (m) => ({ ...m, local: { ...m.local, [el.dataset.lk]: v } });
      const ci = +el.dataset.ci;
      return (m) => ({ ...m, components: m.components.map((c, k) => (k === ci ? { ...c, [el.dataset.ck]: v } : c)) });
    };
    const readout = (el, v) => {
      const key = el.dataset.mk ? `mk:${el.dataset.mk}` : el.dataset.lk ? `lk:${el.dataset.lk}` : `ck:${el.dataset.ci}:${el.dataset.ck}`;
      const out = card.querySelector(`[data-mout="${key}"]`);
      const row = MASK_LOCALS.find((r) => r.k === el.dataset.lk);
      if (out) out.textContent = row ? maskFmt(row, v) : `${Math.round(v)}`;
    };
    // Sliders: live while dragging, one undo step per drag.
    card.querySelectorAll("input[type=range]").forEach((sl) => {
      sl.addEventListener("input", () => {
        if (maskDragSnapshot === null) maskDragSnapshot = { ...developState };
        const v = parseFloat(sl.value);
        editMask(i, setter(sl, v));
        readout(sl, v);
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
        editMask(i, setter(sl, v));
        readout(sl, v);
        saveDevelop();
      });
    });
    // The name, the invert boxes, the kind and the join are single changes.
    card.querySelectorAll("[data-mk=name], [data-mk=invert], input[data-ck=invert], select[data-ck]").forEach((el) => {
      el.addEventListener("change", () => {
        const before = { ...developState };
        if (el.dataset.mk === "name") {
          editMask(i, (m) => ({ ...m, name: el.value.trim() || m.name }));
          // the other cards name this mask in their menus and trees: redraw them when any mask reads another
          if (developState.masks.some((m) => m.components.some((c) => c.kind === "mask"))) {
            commitUndoSnapshot(before);
            saveDevelop();
            renderMasksPanel(host);
            return;
          }
        }
        else if (el.dataset.mk === "invert") editMask(i, (m) => ({ ...m, invert: el.checked }));
        else if (el.dataset.ck === "kind") {
          // a different kind starts at that kind's defaults; the join and the invert stay
          if (el.value === "mask") {
            // a reference needs a mask to read: the first one that can be (none: say so and leave the range as it was)
            const first = maskTargets(developState.masks, i)[0];
            if (!first) {
              showKeyHint(MASK_WORDS.noOther);
              renderMasksPanel(host);
              return;
            }
            editComponent(i, +el.dataset.ci, (c) => ({ ...newComponent("mask", c.op), mask: first.m.id, invert: c.invert }));
            commitUndoSnapshot(before);
            saveDevelop();
            renderMasksPanel(host);
            return;
          }
          editComponent(i, +el.dataset.ci, (c) => ({ ...newComponent(el.value, c.op), invert: c.invert }));
          commitUndoSnapshot(before);
          saveDevelop();
          renderMasksPanel(host);
          return;
        } else if (el.dataset.ck === "mask") {
          editComponent(i, +el.dataset.ci, (c) => ({ ...c, mask: el.value }));
          commitUndoSnapshot(before);
          saveDevelop();
          renderMasksPanel(host);
          return;
        } else if (el.dataset.ck === "invert") editComponent(i, +el.dataset.ci, (c) => ({ ...c, invert: el.checked }));
        else editComponent(i, +el.dataset.ci, (c) => ({ ...c, op: el.value }));
        commitUndoSnapshot(before);
        saveDevelop();
      });
      if (el.dataset.mk === "name") el.addEventListener("keydown", (e) => e.stopPropagation()); // typing a name is not a shortcut
    });
  });
}

// ---- the gradient's handles on the photo ----------------------------------------------------------
// While a mask with a gradient range is shown (the "Show" button), the display draws the gradient's handles
// over the photo (pipeline_common.wgsl, `gradient_handles`: the viewport is a native window, so they are
// drawn in the wgpu layer, like the crop tool's) and a drag on one moves it here. A linear gradient has its
// start and its end; a radial one its centre and the ends of its two radii. Only on the whole, unstraightened
// frame: zoomed in or straightened, the sliders still do it.

const MASK_GRAB_PX = 16; // how near a handle counts as grabbing it, in client pixels
// loose: an in-progress pointer gesture: it lives only between pointerdown and pointerup
let maskDrag = null;

/// The mask range the handles belong to: the first gradient range of the mask being shown.
function maskHandleTarget() {
  const m = maskOverlay ? (developState.masks || [])[maskOverlay - 1] : null;
  if (!m) return null;
  const ci = m.components.findIndex((c) => c.kind === "linear" || c.kind === "radial" || c.kind === "polygon");
  return ci < 0 ? null : { mi: maskOverlay - 1, ci, c: m.components[ci] };
}

function maskHandlesActive() {
  return (
    onScreen("develop") &&
    !cropToolOn &&
    zoomCentres.length === 0 &&
    Math.abs(developState.straighten || 0) < 1e-6 &&
    !!maskHandleTarget()
  );
}

/// How the whole output frame sits in the viewport (letterboxed), and the crop that frame is.
function maskFrameFit(e) {
  const A = frameAspect();
  const vp = e.w / Math.max(1, e.h);
  return { sx: A > vp ? 1 : A / vp, sy: A > vp ? vp / A : 1, crop: cropRect() };
}

/// The picture's own space is the EXIF-oriented picture; the user's quarter-turns (clockwise) turn it on
/// screen. A turn takes (x, y) to (1 - y, x).
const maskQuarters = () => (((developState.rotate_quarters || 0) % 4) + 4) % 4;
function maskToScreenSpace(p) {
  let q = { x: p.x, y: p.y };
  for (let i = 0; i < maskQuarters(); i++) q = { x: 1 - q.y, y: q.x };
  return q;
}
function maskFromScreenSpace(p) {
  let q = { x: p.x, y: p.y };
  for (let i = 0; i < maskQuarters(); i++) q = { x: q.y, y: 1 - q.x };
  return q;
}
/// The picture's aspect (w/h) in its own space: without the quarter-turns.
const maskAspect = () => (maskQuarters() % 2 === 1 ? 1 / displayAspect() : displayAspect());

/// A place in the picture's own space (0..1, EXIF-oriented, uncropped) -> a client pixel of the viewport.
function maskUvToClient(uv, e) {
  const { sx, sy, crop } = maskFrameFit(e);
  const u = maskToScreenSpace(uv);
  if (developState.flip_h) u.x = 1 - u.x;
  if (developState.flip_v) u.y = 1 - u.y;
  const t = { x: (u.x - crop.x) / crop.w, y: (u.y - crop.y) / crop.h };
  return { x: ((t.x - 0.5) * sx + 0.5) * e.w, y: ((t.y - 0.5) * sy + 0.5) * e.h };
}

/// A client pixel of the viewport -> a place in the picture's own space.
function maskClientToUv(p, e) {
  const { sx, sy, crop } = maskFrameFit(e);
  const t = { x: (p.x / e.w - 0.5) / sx + 0.5, y: (p.y / e.h - 0.5) / sy + 0.5 };
  const u = { x: crop.x + t.x * crop.w, y: crop.y + t.y * crop.h };
  if (developState.flip_h) u.x = 1 - u.x;
  if (developState.flip_v) u.y = 1 - u.y;
  return maskFromScreenSpace(u);
}

/// The handles of a gradient range, each with its place in the picture's space.
function maskHandles(c) {
  const A = maskAspect();
  if (c.kind === "linear") return [{ id: "start", uv: { x: c.x0 / 100, y: c.y0 / 100 } }, { id: "end", uv: { x: c.x1 / 100, y: c.y1 / 100 } }];
  if (c.kind === "polygon") return (c.points || []).map((p, i) => ({ id: "p" + i, uv: { x: p[0] / 100, y: p[1] / 100 } }));
  // a radial turned clockwise by its angle (#936): its two axes and the rotate handle turn with it (square space, then back by the aspect)
  const th = ((c.angle || 0) * Math.PI) / 180, sn = Math.sin(th), cs = Math.cos(th);
  return [
    { id: "centre", uv: { x: c.cx / 100, y: c.cy / 100 } },
    { id: "rx", uv: { x: c.cx / 100 + (c.rx / 100) * cs / A, y: c.cy / 100 + (c.rx / 100) * sn } },
    { id: "ry", uv: { x: c.cx / 100 - (c.ry / 100) * sn / A, y: c.cy / 100 + (c.ry / 100) * cs } },
    // 22 screen pixels past the top of the ellipse, as the display draws it: placed by maskHandleClient
    { id: "rot", uv: { x: c.cx / 100, y: c.cy / 100 }, past: { dir: { x: sn, y: -cs }, up: c.ry / 100, px: 22 } },
  ];
}

const maskClampPct = (v, lo = 0, hi = 100) => Math.max(lo, Math.min(hi, v));

/// Move handle `drag.id` of the gradient range to the picture-space place `u`.
function maskMoveHandle(drag, u) {
  const A = maskAspect();
  const x = maskClampPct(u.x * 100), y = maskClampPct(u.y * 100);
  editComponent(drag.mi, drag.ci, (c) => {
    if (drag.id === "start") return { ...c, x0: x, y0: y };
    if (drag.id === "end") return { ...c, x1: x, y1: y };
    if (drag.id === "centre") return { ...c, cx: x, cy: y };
    if (drag.id[0] === "p" && c.kind === "polygon") return { ...c, points: c.points.map((p, i) => (i === +drag.id.slice(1) ? [x, y] : p)) };
    // the pointer in the ellipse's own axes (square space, undone by its angle)
    const th = ((c.angle || 0) * Math.PI) / 180, sn = Math.sin(th), cs = Math.cos(th);
    const v = { x: (u.x - c.cx / 100) * A, y: u.y - c.cy / 100 };
    if (drag.id === "rot") return { ...c, angle: ((Math.round((Math.atan2(v.x, -v.y) * 180) / Math.PI * 10) / 10) % 360 + 360) % 360 };
    if (drag.id === "rx") return { ...c, rx: maskClampPct((v.x * cs + v.y * sn) * 100, 1) };
    return { ...c, ry: maskClampPct((-v.x * sn + v.y * cs) * 100, 1) };
  });
}

function onMaskPointer(e) {
  if (!maskHandlesActive() && !maskDrag) return;
  if (e.kind === "down") {
    const target = maskHandleTarget();
    if (!target) return;
    let best = null;
    for (const h of maskHandles(target.c)) {
      const p = maskUvToClient(h.uv, e);
      if (h.past) {
        // the rotate handle sits `past.px` screen pixels beyond the ellipse's top, along its own up
        const edge = maskUvToClient({ x: h.uv.x + (h.past.dir.x * h.past.up) / maskAspect(), y: h.uv.y + h.past.dir.y * h.past.up }, e);
        const len = Math.hypot(edge.x - p.x, edge.y - p.y) || 1;
        p.x = edge.x + ((edge.x - p.x) / len) * h.past.px;
        p.y = edge.y + ((edge.y - p.y) / len) * h.past.px;
      }
      const d = Math.hypot(p.x - e.x, p.y - e.y);
      if (d <= MASK_GRAB_PX && (!best || d < best.d)) best = { id: h.id, d };
    }
    if (best && target.c.kind === "polygon" && e.buttons & 4) {
      // Shift+click removes a point (not below three)
      if (target.c.points.length > 3) {
        const before = { ...developState };
        editComponent(target.mi, target.ci, (c) => ({ ...c, points: c.points.filter((_, i) => i !== +best.id.slice(1)) }));
        pushDevelop();
        commitUndoSnapshot(before);
        saveDevelop();
      } else {
        showKeyHint(MASK_WORDS.polyShort);
      }
      return;
    }
    if (best) maskDrag = { mi: target.mi, ci: target.ci, id: best.id, before: { ...developState } };
  } else if (e.kind === "move" && maskDrag) {
    maskMoveHandle(maskDrag, maskClientToUv(e, e));
    pushDevelop();
  } else if ((e.kind === "up" || e.kind === "cancel") && maskDrag) {
    if (e.kind === "up") maskMoveHandle(maskDrag, maskClientToUv(e, e));
    commitUndoSnapshot(maskDrag.before);
    maskDrag = null;
    saveDevelop();
    const host = document.getElementById("develop-controls");
    if (host && developTab === "masks") renderMasksPanel(host);
  }
}

// ---- drawing a polygon by clicking its points (#936) ------------------------------------------------------------
// The Polygon tile adds a mask with a small triangle (so it is a valid edit at once) and starts drawing: the points are cleared on screen,
// each click on the photo adds one, a double-click or Enter closes the shape, Esc keeps the shape it had. With 3 points or more a drag moves
// a point (the handles above), Shift+click removes one, and a double-click on an edge adds one there.
// (the drawing in progress lives on renderMasksPanel.poly: { mi, ci, kept: the points it had, before: the undo snapshot }, null when none)

function polyStart(mi, ci) {
  const c = developState.masks[mi].components[ci];
  renderMasksPanel.poly = { mi, ci, kept: c.points, before: { ...developState } };
  editComponent(mi, ci, (k) => ({ ...k, points: [] }));
  setMaskOverlay(mi + 1);
  showKeyHint(MASK_WORDS.polyDraw);
  pushDevelop();
}

function polyEnd(close) {
  if (!renderMasksPanel.poly) return;
  const { mi, ci, kept, before } = renderMasksPanel.poly;
  renderMasksPanel.poly = null;
  const have = (developState.masks[mi] && developState.masks[mi].components[ci].points) || [];
  if (!close || have.length < 3) {
    if (close) showKeyHint(MASK_WORDS.polyShort);
    editComponent(mi, ci, (k) => ({ ...k, points: kept }));
  } else {
    commitUndoSnapshot(before);
  }
  pushDevelop();
  saveDevelop();
  const host = document.getElementById("develop-controls");
  if (host && developTab === "masks") renderMasksPanel(host);
}

function onPolyPointer(e) {
  if (!renderMasksPanel.poly) return;
  if (e.kind === "dblclick") return polyEnd(true);
  if (e.kind !== "down") return;
  const uv = maskClientToUv(e, e);
  const x = maskClampPct(uv.x * 100), y = maskClampPct(uv.y * 100);
  const c = developState.masks[renderMasksPanel.poly.mi].components[renderMasksPanel.poly.ci];
  if ((c.points || []).length >= MASK_POLYGON_MAX) return showKeyHint(MASK_WORDS.polyFull(MASK_POLYGON_MAX));
  editComponent(renderMasksPanel.poly.mi, renderMasksPanel.poly.ci, (k) => ({ ...k, points: [...(k.points || []), [x, y]] }));
  pushDevelop();
}

window.addEventListener("keydown", (e) => {
  if (!renderMasksPanel.poly) return;
  if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); polyEnd(false); }
  else if (e.key === "Enter") { e.preventDefault(); e.stopPropagation(); polyEnd(true); }
}, true);

/// A double-click on a polygon's edge (shapes already drawn) adds a point there: the nearest edge within the grab distance.
function polyInsertAt(e) {
  const target = maskHandleTarget();
  if (!target || target.c.kind !== "polygon" || renderMasksPanel.poly) return false;
  const pts = target.c.points.map((p) => maskUvToClient({ x: p[0] / 100, y: p[1] / 100 }, e));
  let best = null;
  for (let i = 0; i < pts.length; i++) {
    const a = pts[i], b = pts[(i + 1) % pts.length];
    const ab = { x: b.x - a.x, y: b.y - a.y };
    const len2 = ab.x * ab.x + ab.y * ab.y || 1;
    const t = Math.max(0, Math.min(1, ((e.x - a.x) * ab.x + (e.y - a.y) * ab.y) / len2));
    const d = Math.hypot(a.x + ab.x * t - e.x, a.y + ab.y * t - e.y);
    if (d <= MASK_GRAB_PX && (!best || d < best.d)) best = { i, d };
  }
  if (!best || target.c.points.length >= MASK_POLYGON_MAX) return false;
  const uv = maskClientToUv(e, e);
  const before = { ...developState };
  editComponent(target.mi, target.ci, (c) => ({ ...c, points: [...c.points.slice(0, best.i + 1), [maskClampPct(uv.x * 100), maskClampPct(uv.y * 100)], ...c.points.slice(best.i + 1)] }));
  pushDevelop();
  commitUndoSnapshot(before);
  saveDevelop();
  return true;
}

listen("viewport://pointer", (ev) => onMaskPointer(ev.payload));
