// The app's background colour (#1185): `/background` and `/bg` send `app.background.set`; the backend checks the colour, works out every surface from it
// (app/src-tauri/src/background.rs) and says so; this puts them on the page and sends Develop's photo window its surround. No colour = the stylesheet's own.
const BG_SURFACES = ["bg", "panel", "raised", "line", "choice-quiet-bg", "choice-quiet-line", "behind-photo"];
function paintBackground(reply) {
  const color = (reply && reply.color) || null;
  if (color) document.documentElement.dataset.background = color;
  else delete document.documentElement.dataset.background;
  const s = color ? reply.surfaces : null;
  for (const name of BG_SURFACES) {
    if (s && s[name]) document.documentElement.style.setProperty(`--${name}`, s[name]);
    else document.documentElement.style.removeProperty(`--${name}`);
  }
  invoke("set_viewport_surround", { color: s ? s.develop : null }).catch((e) => slog(`the photo window kept its colour: ${e}`, "warn"));
}

/// What `/bg` alone says.
function backgroundSummary() {
  const color = document.documentElement.dataset.background;
  return color ? `background ${color}` : "the app's own background colours";
}

/// The palette's line: `{ show }`, `{ color, label }` (null = the app's own) or `{ error }`.
function paletteParseBackground(rest) {
  const t = String(rest || "").trim().toLowerCase();
  if (!t) return { show: true };
  if (t === "reset") return { color: null, label: "back to the app's own colours" };
  const m = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/.exec(t);
  return m ? { color: `#${m[1]}`, label: `background #${m[1]}` } : { error: "background takes #RRGGBB, #RGB or reset" };
}

function setBackground(color) {
  Bus.request("app.background.set", { color }).then(paintBackground, (e) => {
    slog(`background not changed: ${e}`, "warn");
    showKeyHint(String(e));
  });
}

window.Bus.on("app.background.changed", paintBackground);
invoke("background_get").then(paintBackground).catch((e) => slog(`the background colour was not read: ${e}`, "warn"));
