// Removing photos (#859): the confirmation every removal goes through. "Remove from Storylight" (the files stay) and, later, "Delete from disk"
// both ask here, in words that say exactly what will happen, with the photos' own thumbnails so a person sees WHICH photos before saying yes.
// The safe choice is the default: Esc and Enter both cancel; the action button names the count ("Remove 3 photos") and has to be clicked
// (or reached with Tab and pressed). The builders are pure (frames in, HTML out) so ui-smoke can call them; confirmRemoval opens the dialog and
// answers true or false. What is removed is library.js's removeFromStorylight.

/// The most thumbnails the dialog shows: all of them up to this many, otherwise this many and "+N more".
const REMOVAL_THUMBS_MAX = 12;

const REMOVAL_WORDS = {
  removeTitle: (n) => `Remove ${plural(n, fileWord())} from Storylight?`,
  removeBody: (folder) => `The files stay on disk in ${folder}. Undo (Ctrl+Z) puts them back in Storylight.`,
  removeAction: (n) => `Remove ${plural(n, fileWord())}`,
  deleteTitle: (n) => `Delete ${plural(n, fileWord())} from disk?`,
  deleteBody: (folder) => `The files, and their .xmp sidecars, leave ${folder} now and go out of Storylight. They are held for 30 minutes, or until Storylight closes: Undo (Ctrl+Z) brings them back. After that they are in the Windows Recycle Bin, and only the Recycle Bin can bring them back.`,
  deleteAction: (n) => `Delete ${plural(n, fileWord())}`,
  cancel: "Cancel",
  more: (n) => `+${n} more`,
  merges: (n) => (n === 1 ? "includes 1 HDR merge" : `includes ${n} HDR merges`),
  pairs: (n) => (n === 1 ? "includes 1 RAW+JPEG pair: both files are listed" : `includes ${n} RAW+JPEG pairs: both files of each are listed`),
};

/// What in the selection is worth saying before a yes: HDR merges (a file Storylight made) and RAW+JPEG pairs (two files of one shot).
function removalCallouts(frames) {
  const out = [];
  const merges = frames.filter((f) => /-SL-HDR\.dng$/i.test(f.filename || "")).length;
  if (merges) out.push(REMOVAL_WORDS.merges(merges));
  const byStem = new Map();
  for (const f of frames) {
    const m = String(f.filename || "").match(/^(.*)\.([^.]+)$/);
    if (!m || /-SL-HDR$/i.test(m[1])) continue;
    const set = byStem.get(m[1].toLowerCase()) || new Set();
    set.add(m[2].toLowerCase());
    byStem.set(m[1].toLowerCase(), set);
  }
  const pairs = [...byStem.values()].filter((s) => s.size > 1).length;
  if (pairs) out.push(REMOVAL_WORDS.pairs(pairs));
  return out;
}

/// The dialog's markup for removing `frames` (frames of the open collection, { filename, path }) from the collection at `folder`.
function removalDialogHtml(frames, folder, kind) {
  const n = frames.length;
  const del = kind === "delete";
  const shown = frames.slice(0, REMOVAL_THUMBS_MAX);
  const thumbs = shown.map((f) => `<img class="rm-thumb" alt="" title="${esc(f.filename)}" src="${esc(thumbSrc(f.path))}">`).join("") +
    (n > shown.length ? `<span class="rm-more">${esc(REMOVAL_WORDS.more(n - shown.length))}</span>` : "");
  const notes = removalCallouts(frames).map((t) => `<li>${esc(t)}</li>`).join("");
  return `<div class="rm-card" role="alertdialog" aria-modal="true" aria-labelledby="rm-title" aria-describedby="rm-body">` +
    `<h2 id="rm-title">${esc(del ? REMOVAL_WORDS.deleteTitle(n) : REMOVAL_WORDS.removeTitle(n))}</h2>` +
    `<p id="rm-body">${esc(del ? REMOVAL_WORDS.deleteBody(folder) : REMOVAL_WORDS.removeBody(folder))}</p>` +
    `<div class="rm-thumbs">${thumbs}</div>` +
    (notes ? `<ul class="rm-notes">${notes}</ul>` : "") +
    `<div class="rm-actions"><button type="button" class="btn rm-cancel" data-rm="cancel">${esc(REMOVAL_WORDS.cancel)}</button>` +
    `<button type="button" class="btn rm-go" data-rm="go">${esc(del ? REMOVAL_WORDS.deleteAction(n) : REMOVAL_WORDS.removeAction(n))}</button></div></div>`;
}

/// Ask. True only when the person pressed the action button; Esc, Enter on the default, Cancel and a click outside the card answer false.
function confirmRemoval(frames, folder, kind) {
  return new Promise((resolve) => {
    const prior = document.activeElement;
    const root = document.createElement("div");
    root.id = "removal-dialog";
    root.className = "rm-overlay";
    root.innerHTML = removalDialogHtml(frames, folder, kind);
    document.body.appendChild(root);
    const done = (yes) => {
      window.removeEventListener("keydown", onKey, true);
      root.remove();
      if (prior && prior.focus) { try { prior.focus(); } catch (e) {} }
      resolve(yes);
    };
    const onKey = (e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopImmediatePropagation();
        done(false);
        return;
      }
      // while the dialog is up no other screen's key does anything; Tab, Enter and Space stay with the buttons
      if (e.key === "Tab") {
        const [a, b] = [root.querySelector('[data-rm="cancel"]'), root.querySelector('[data-rm="go"]')];
        e.preventDefault();
        e.stopPropagation();
        (document.activeElement === a ? b : a).focus();
        return;
      }
      if (!root.contains(e.target)) {
        e.preventDefault();
        e.stopPropagation();
      } else {
        e.stopPropagation();
      }
    };
    window.addEventListener("keydown", onKey, true);
    root.addEventListener("pointerdown", (e) => { if (e.target === root) done(false); });
    root.querySelector('[data-rm="cancel"]').onclick = () => done(false);
    root.querySelector('[data-rm="go"]').onclick = () => done(true);
    root.querySelector('[data-rm="cancel"]').focus(); // the safe choice is the default
  });
}
