// Long hover texts wrap (#957). The browser's own tooltip (the `title` attribute) shows a long text on one line as wide as the screen; here it
// is broken into lines of about 60 characters, in this one place, so no caller wraps its own. It is done when the pointer reaches the element,
// just before the tooltip can show (the browser reads the title when it opens the tooltip), so no render pays for it and a title set later is
// wrapped too. Line breaks the text already has are kept.
(function () {
  "use strict";
  const WIDTH = 60;

  /// `text` broken at spaces into lines of at most `width` characters (a single longer word keeps its own line). Existing line breaks stay.
  function wrapTooltip(text, width = WIDTH) {
    if (typeof text !== "string" || text.length <= width) return text;
    return text
      .split("\n")
      .map((para) => {
        if (para.length <= width) return para;
        const lines = [];
        let line = "";
        for (const word of para.split(" ")) {
          if (line && line.length + 1 + word.length > width) {
            lines.push(line);
            line = word;
          } else {
            line = line ? line + " " + word : word;
          }
        }
        if (line) lines.push(line);
        return lines.join("\n");
      })
      .join("\n");
  }

  /// Wrap the title of the element the pointer is over (or of its nearest ancestor with one).
  function wrapTitleAt(target) {
    const el = target && target.closest ? target.closest("[title]") : null;
    if (!el) return;
    const t = el.getAttribute("title");
    const w = wrapTooltip(t);
    if (w !== t) el.setAttribute("title", w);
  }

  window.wrapTooltip = wrapTooltip;
  window.wrapTitleAt = wrapTitleAt;
  document.addEventListener("mouseover", (e) => wrapTitleAt(e.target), true);
})();
