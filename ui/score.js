// The one place a 0–4 score becomes a colour. The 0–4 report-card score is a
// core idea across Storylight (frame quality, system health), so its colour
// mapping lives here, once, and everything that paints a score imports it rather
// than re-deriving a ramp — the same anti-drift discipline the rest of the code
// follows.
//
// The mapping is a continuous hue ramp at constant saturation/brightness:
//   0.0 = red (worst) … 3.0 ≈ green … 4.3 = cyan/teal (best).
// The real maximum is 4.3, though values over 4 are rare. This implements the
// ramp JW outlined (HSV, hue 0–175°, s 0.95, v 0.85); tune the constants here if
// the palette wants adjusting. Rounding is `round` (the outline's inline example
// hex used `floor`, ~1/255 different per channel — imperceptible).
(() => {
  /**
   * Convert a 0.0–4.3 score into an uppercase hex colour ("#0AD812").
   * @param {number} score
   * @returns {string}
   */
  function scoreColor(score) {
    // Clamp to the score domain, then map linearly onto a 0–175° hue window
    // (0 = red, 175 = cyan) at fixed saturation 0.95 / value 0.85.
    const clamped = Math.max(0.0, Math.min(4.3, Number(score)));
    const h = (clamped / 4.3) * 175;
    const s = 0.95;
    const v = 0.85;

    const c = v * s;
    const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
    const m = v - c;

    let r = 0, g = 0, b = 0;
    if (h < 60) [r, g, b] = [c, x, 0];
    else if (h < 120) [r, g, b] = [x, c, 0];
    else [r, g, b] = [0, c, x]; // h is clamped to ≤175, so this is the top segment

    const toHex = (val) => Math.round((val + m) * 255).toString(16).padStart(2, "0").toUpperCase();
    return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
  }

  /**
   * A readable text colour (near-black or near-white) for text sitting on a
   * `scoreColor` background — the saturated reds want light text, the bright
   * greens/teals want dark. Chosen by perceived luminance.
   * @param {string} hex - a "#RRGGBB" colour
   * @returns {string}
   */
  function scoreTextColor(hex) {
    const n = parseInt(hex.slice(1), 16);
    const r = (n >> 16) & 255, g = (n >> 8) & 255, b = n & 255;
    return 0.299 * r + 0.587 * g + 0.114 * b > 140 ? "#141410" : "#f5f5f2";
  }

  window.SLScore = { color: scoreColor, textColor: scoreTextColor };
})();
