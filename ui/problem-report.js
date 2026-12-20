// "Save a problem report" (#1089): one card that SHOWS what the report holds before anything is written, then saves it where the person chooses.
// It is the person's face of the row `problem.report.run` (the same row an agent runs): without a path the row only answers with the preview.
// Nothing is sent anywhere; after saving, the card offers to open the repository's new-issue page, but only when the app has an address for it (the row's `issue_url`).
// The words here are placeholders for the Tech Lead's. The names shown come from the logs and are put on the page as text, never as markup.
const PROBLEM_REPORT_WORDS = {
  title: "Save a problem report",
  intro: "This makes one file you can attach to a new issue. Nothing is sent: you choose where it is saved and you attach it yourself. It holds no photos and no catalog.",
  files: "What the file holds",
  names: "Folder and photo names that appear in the logs (you decide whether to share them)",
  none: "No folder or photo names found.",
  more: (n) => `and ${n} more`,
  hidden: (n) => `${n} mention(s) of a Sensitive collection were replaced by <private>.`,
  save: "Save the report…",
  close: "Close",
  saved: (path) => `Saved: ${path}`,
  attach: "Attach this file to a new issue",
  failed: (why) => `Not saved: ${why}`,
  reading: "Reading the logs…",
};

const problemReport = (() => {
  let dlg = null;

  const el = (tag, text, cls) => {
    const n = document.createElement(tag);
    if (text != null) n.textContent = text;
    if (cls) n.className = cls;
    return n;
  };
  const kb = (n) => (n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(0)} KB` : `${(n / 1048576).toFixed(1)} MB`);

  function build() {
    if (dlg && dlg.isConnected) return dlg;
    dlg = document.createElement("dialog");
    dlg.id = "problem-report";
    dlg.className = "hdr-undo";
    dlg.style.maxWidth = "560px";
    document.body.appendChild(dlg);
    dlg.addEventListener("close", () => { dlg.replaceChildren(); });
    return dlg;
  }

  /// The card's body for a preview `p`, with `state` = { saved?, error? }.
  function render(p, state) {
    const W = PROBLEM_REPORT_WORDS;
    const d = build();
    const kids = [el("h2", W.title), el("p", W.intro)];
    kids.push(el("p", W.files));
    const ul = el("ul");
    for (const f of p.files || []) ul.append(el("li", `${f.name} (${kb(f.bytes)})`));
    kids.push(ul);
    kids.push(el("p", W.names));
    const names = p.names || [];
    if (!names.length) kids.push(el("p", W.none));
    else {
      const nl = el("ul");
      nl.style.maxHeight = "180px";
      nl.style.overflow = "auto";
      for (const n of names.slice(0, 50)) nl.append(el("li", `${n.name}${n.count > 1 ? ` × ${n.count}` : ""}`, n.kind));
      if ((p.names_total || names.length) > 50) nl.append(el("li", W.more((p.names_total || names.length) - 50)));
      kids.push(nl);
    }
    if (p.private_replaced) kids.push(el("p", W.hidden(p.private_replaced)));
    if (state.error) kids.push(el("p", W.failed(state.error), "pr-error"));
    if (state.saved) kids.push(el("p", W.saved(state.saved.path), "pr-saved"));
    const row = el("div", null, "row hdr-undo-buttons");
    const close = el("button", W.close, "btn");
    close.type = "button";
    close.id = "pr-close";
    close.onclick = () => d.close();
    row.append(close);
    if (state.saved && p.issue_url) {
      const attach = el("button", W.attach, "btn primary");
      attach.type = "button";
      attach.id = "pr-attach";
      attach.onclick = () => Bus.request("app.link.open", { url: p.issue_url }).catch((e) => slog(`the new-issue page did not open: ${e}`, "warn"));
      row.append(attach);
    } else if (!state.saved) {
      const save = el("button", W.save, "btn primary");
      save.type = "button";
      save.id = "pr-save";
      save.onclick = () => saveIt(p);
      row.append(save);
    }
    kids.push(row);
    d.replaceChildren(...kids);
  }

  async function saveIt(p) {
    let path = null;
    try {
      path = await window.__TAURI__.dialog.save({ title: PROBLEM_REPORT_WORDS.title, defaultPath: p.suggested_name, filters: [{ name: "Zip file", extensions: ["zip"] }] });
    } catch (e) {
      render(p, { error: String((e && e.message) || e) });
      return;
    }
    if (!path) return; // cancelled: the card stays as it was
    try {
      const r = await Bus.request("problem.report.run", { path });
      render({ ...p, issue_url: r.issue_url ?? p.issue_url }, { saved: r.saved });
    } catch (e) {
      render(p, { error: String((e && e.message) || e).replace(/^Error: /, "") });
    }
  }

  /// Open the card: ask the row for the preview (nothing is written), then show it.
  async function open() {
    const d = build();
    d.replaceChildren(el("h2", PROBLEM_REPORT_WORDS.title), el("p", PROBLEM_REPORT_WORDS.reading));
    if (!d.open) d.showModal();
    try {
      render(await Bus.request("problem.report.run", {}), {});
    } catch (e) {
      render({ files: [], names: [] }, { error: String((e && e.message) || e).replace(/^Error: /, "") });
    }
  }

  return { open, render };
})();
