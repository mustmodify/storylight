// One reorder helper for every reorderable list in Settings (#1063; docs/design/settings-pass.md rule 6): a grip handle on each row,
// dragged with the pointer or moved with Alt+Up / Alt+Down from the keyboard. The list draws its rows with `reorderHandleHtml(name)` first
// in each, then calls `wireReorder(host, { onMove })` after drawing. Nothing but the dragged row's own look changes while dragging: the gap
// is a line drawn inside the row it will land before (an inset shadow), so no element moves (#973's rule).

/// The grip for one row: six dots, a grab cursor, and its position said in words for a screen reader.
function reorderHandleHtml(name, i, n) {
  const label = `${name}, position ${i + 1} of ${n}. Drag to reorder, or press Alt and Up or Down.`;
  return `<button type="button" class="drag-handle" title="Drag to reorder" aria-label="${String(label).replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;")}">⠿</button>`;
}

/// Make the handles inside `host` work. `rows` says which children are the rows (default: those that hold a handle); `onMove(from, to)` is
/// the list's own save of the new order (it may answer a promise); afterwards the moved row's handle gets the focus back, so Alt+Up repeats.
function wireReorder(host, { onMove, rows = () => [...host.children].filter((r) => r.querySelector(".drag-handle")) }) {
  const move = (from, to) => Promise.resolve(onMove(from, to)).then(() => {
    const hs = host.querySelectorAll(".drag-handle");
    if (hs[to]) hs[to].focus();
  });
  host.querySelectorAll(".drag-handle").forEach((h) => {
    const row = h.closest(".order-row, .coll-status-row, [data-reorder-row]") || h.parentElement;
    h.onkeydown = (e) => {
      if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
      e.preventDefault();
      e.stopPropagation();
      const list = rows(), from = list.indexOf(row), to = from + (e.key === "ArrowUp" ? -1 : 1);
      if (from < 0 || to < 0 || to >= list.length) return;
      move(from, to);
    };
    h.onpointerdown = (e) => {
      if (e.button !== undefined && e.button !== 0) return;
      e.preventDefault();
      const list = rows(), from = list.indexOf(row);
      if (from < 0) return;
      let at = from; // the place the row would be dropped in: 0..n, before that row
      row.classList.add("reorder-lifted");
      const clear = () => list.forEach((r) => r.classList.remove("reorder-drop-before", "reorder-drop-end"));
      const where = (y) => { let p = list.length; for (let i = 0; i < list.length; i++) { const b = list[i].getBoundingClientRect(); if (y < b.top + b.height / 2) { p = i; break; } } return p; };
      const onMoveEv = (ev) => {
        at = where(ev.clientY);
        clear();
        if (at < list.length) list[at].classList.add("reorder-drop-before"); else list[list.length - 1].classList.add("reorder-drop-end");
      };
      const done = (ev) => {
        document.removeEventListener("pointermove", onMoveEv);
        document.removeEventListener("pointerup", done);
        document.removeEventListener("pointercancel", cancel);
        if (ev && ev.clientY !== undefined) at = where(ev.clientY);
        clear();
        row.classList.remove("reorder-lifted");
        const to = at > from ? at - 1 : at;
        if (to !== from) move(from, to);
      };
      const cancel = () => { at = from; done(null); };
      document.addEventListener("pointermove", onMoveEv);
      document.addEventListener("pointerup", done);
      document.addEventListener("pointercancel", cancel);
    };
  });
}
