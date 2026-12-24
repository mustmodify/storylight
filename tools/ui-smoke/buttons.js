// ONE button style (#1072, JW 12-15): every <button> the page builds is `.btn` (with `.primary`, `.small`, `.danger`, `.toggle` as needed) or `.link`, or it is
// one of the components below, each of which is not a text button in the same sense and says why. A bare <button> (no class) fails the build, so does
// document.createElement("button") whose element is never given a class. A new class joins the list only with its reason, in the same sha.
//
// Scanned: ui/*.js and ui/index.html. A class written as `name${...}` counts as `name`.
const fs = require("fs");
const path = require("path");

const STYLE = ["btn", "link"];
const ALLOWED = {
  // icon-only glyphs
  "icon-btn": "an icon-only button (no words to style)",
  "pc-close": "the photo card's close glyph",
  "gantt-close": "the schedule view's close glyph",
  "drag-handle": "a row's drag grip, a glyph",
  "winnow-prev": "the winnow bar's previous-page arrow, a glyph",
  "winnow-next": "the winnow bar's next-page arrow, a glyph",
  "winnow-close": "the winnow bar's close glyph",
  "keymap-x": "the keymap editor's remove glyph",
  "decode-warn": "a warning glyph on a thumbnail",
  "verify-warn": "a warning glyph on a thumbnail",
  // toggle chips, tabs and tiles: they show a selection, not an action
  "nav-tab": "the window's tabs and the dev and settings page lists: navigation, the current one marked",
  crumb: "a breadcrumb step",
  "menu-item": "a row in a popup menu",
  "dev-chip": "a status chip on the dev board",
  "pick-chip": "a choice chip (Mixer band)",
  "pick-tab": "a choice tab (grade wheel)",
  "hdr-tab": "an HDR screen tab",
  "hdr-view": "an HDR view toggle",
  "hdr-source": "an HDR source thumbnail choice",
  "hdr-choice": "an HDR option choice",
  "hdr-prob": "an HDR problem row choice",
  "rm-pick": "a row choice in the remove tool's list",
  "tr-menu-item": "a row in a tool row's popup menu",
  "tr-btn": "a tool row's own button (the toolbar component)",
  "hdr-reg": "an HDR region selector",
  mv: "a mask view mode toggle",
  "keymap-key": "a keymap key cap, pressed to rebind",
  "art-tile": "a square of the Art filters screen (#1145)",
  "mask-tile": "a picture tile (mask and export choices)",
  "export-tile": "a picture tile (export choices)",
  // components with a look of their own
  "geo-btn": "a Develop geometry tool toggle (crop, eyedropper)",
  hbtn: "a header-bar button, glyph and caption",
  "hdr-btn": "a header-bar button on the HDR screen",
  hrow: "a Develop slider row's own button",
  "ctx-sub": "a context menu's submenu opener",
  "pv-flagbtn": "the preview's flag button",
  "pv-edit": "the preview's Edit button",
  "pv-info-btn": "the preview's info glyph",
  "pv-magnify": "the preview's magnifier",
  "mask-ibtn": "an icon button on a mask row",
  "loupe-coll": "the loupe's collection chip",
  "bracket-badge": "the bracket badge on a thumbnail",
  "info-link": "an inline link inside the info card",
  "coll-status-btn": "the collection status picker's opener",
  "auto-go": "the Auto split button's main part",
  "auto-caret": "the Auto split button's caret",
  "btn-secondary": "the group header's Before / After toggle, its state shown by colour",
  "sl-ok": "the splash's OK: the splash draws before the page's stylesheet and has a look of its own",
};

/// The problems in `root`'s ui files: [{ file, line, text }].
function check(root) {
  const dir = path.join(root, "ui");
  const problems = [];
  // the tag's attributes: ${...} groups are read as their words (a class given by an expression still names what it falls back to), and a '>' inside one is not the tag's end
  const classesOf = (attrs) => {
    const flat = attrs.replace(/\$\{([^}]*)\}/g, (m, inner) => ` ${inner.replace(/[>='"]/g, ' ')} `);
    const end = flat.indexOf('>');
    const tag = end < 0 ? flat : flat.slice(0, end);
    const m = /class=(?:"([^"]*)"|'([^']*)')/.exec(tag) || /class=\$?\{?(.{0,80})/.exec(tag);
    if (!m) return null;
    return (m[1] || m[2] || '').split(/[^\w-]+/).filter(Boolean);
  };
  const ok = (cl) => !!cl && cl.some((c) => STYLE.includes(c) || Object.prototype.hasOwnProperty.call(ALLOWED, c));
  for (const f of fs.readdirSync(dir).filter((n) => /\.(js|html)$/.test(n))) {
    const lines = fs.readFileSync(path.join(dir, f), "utf8").split(/\r?\n/);
    lines.forEach((l, i) => {
      for (const m of l.matchAll(/<button\b(.*)$/g)) {
        if (!ok(classesOf(m[1]))) problems.push({ file: `ui/${f}`, line: i + 1, text: l.trim().slice(0, 110) });
      }
      const ce = /(?:const|let|var)?\s*(\w+)\s*=\s*document\.createElement\("button"\)/.exec(l);
      if (ce) {
        const name = ce[1];
        const body = lines.slice(i + 1, i + 8).join("\n");
        const given = new RegExp(`${name}\\.(className\\s*=\\s*["'\`]([^"'\`]*)|classList\\.add\\(["'\`]([^"'\`]*))`).exec(body);
        const cl = given ? (given[2] || given[3] || "").split(/\s+/) : null;
        if (!ok(cl)) problems.push({ file: `ui/${f}`, line: i + 1, text: l.trim().slice(0, 110) });
      }
    });
  }
  return problems;
}

module.exports = { check, ALLOWED, STYLE };
