// The load check (#1158): loads the current photo many times and shows what came out wrong. The row is `photo.load.check.run`; it runs
// off the window thread and only when asked for. The lines shown are the lines the log holds: counts and block positions.
const LOAD_CHECK_WORDS = {
  title: "Check how this photo loads",
  intro: "Loads the photo many times, the current way and the old way, and counts wrong pixels. It also copies made-up noise in several ways; the lines “without storage usage” and “control” can fail on a faulty graphics card. The result is also written to the log.",
  running: "Checking… this can take a minute.",
  close: "Close",
  failed: (why) => `Not checked: ${why}`,
};

const loadCheck = (() => {
  let dlg = null;

  const el = (tag, text) => {
    const n = document.createElement(tag);
    if (text != null) n.textContent = text;
    return n;
  };

  function build() {
    if (dlg && dlg.isConnected) return dlg;
    dlg = document.createElement("dialog");
    dlg.id = "load-check";
    dlg.className = "hdr-undo";
    dlg.style.maxWidth = "640px";
    document.body.appendChild(dlg);
    dlg.addEventListener("close", () => { dlg.replaceChildren(); });
    return dlg;
  }

  function render(said) {
    const W = LOAD_CHECK_WORDS;
    const d = build();
    const close = el("button", W.close);
    close.type = "button";
    close.className = "btn";
    close.onclick = () => d.close();
    const row = el("div");
    row.className = "row hdr-undo-buttons";
    row.append(close);
    d.replaceChildren(el("h2", W.title), el("p", W.intro), ...said.map((line) => el("p", line)), row);
  }

  /// Open the card on `path` and run the check.
  async function open(path) {
    const d = build();
    render([LOAD_CHECK_WORDS.running]);
    if (!d.open) d.showModal();
    try {
      const r = await Bus.request("photo.load.check.run", { path });
      render(r.lines || []);
    } catch (e) {
      render([LOAD_CHECK_WORDS.failed(String((e && e.message) || e).replace(/^Error: /, ""))]);
    }
  }

  return { open };
})();
