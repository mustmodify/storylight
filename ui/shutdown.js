// The exit overlay (#965 C): the page's half of "Shutting down...". The ordinary quit hides the window at once and shows nothing; the backend brings
// the window back and says which line (app://shutting-down) only when there is real work to protect: the catalog still opening ("long" at
// once), or the drain still running past 400 ms ("shutting"), then JW's line past 3 s ("long"). Loaded right after the splash's script so it is
// there on the splash too. No state of its own beyond the one element.
(function () {
  const ev = window.__TAURI__ && window.__TAURI__.event;
  if (!ev) return;
  // JW's words (2026-11-21, 210): the ellipsis is a character, and the wording stays.
  const TEXT = { shutting: "Shutting down\u2026", long: "Inconvenient timing, it'll be just a bit\u2026" };
  function overlay() {
    let el = document.getElementById("sl-shutdown");
    if (!el) {
      el = document.createElement("div");
      el.id = "sl-shutdown";
      el.setAttribute("role", "status");
      el.style.cssText = "position:fixed;inset:0;z-index:2147483647;display:flex;align-items:center;justify-content:center;background:rgba(10,10,12,.9);color:#e8e8ea;font:500 calc(20px * var(--text-scale)) system-ui,sans-serif;letter-spacing:.2px";
      document.body.appendChild(el);
    }
    return el;
  }
  ev.listen("app://shutting-down", (e) => {
    const line = e && e.payload && e.payload.line;
    if (Object.prototype.hasOwnProperty.call(TEXT, line)) overlay().textContent = TEXT[line];
  });
})();
