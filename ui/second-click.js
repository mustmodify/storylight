// A press only acts on a screen that was there when its click sequence began (#1171; JW 2026-12-24: a double click on a collection
// opened a stack in it, because the second click landed on the new screen). If an earlier click of a sequence changed the screen, the
// rest of the sequence does nothing: one rule here, no guard per card. The sequence is the browser's own count (mousedown's `detail`,
// the system's double-click time and distance), so a later separate click works at once.
(() => {
  /// What counts as "the screen": the view, the collection, the open stack, the level, full-view and the Cull view. Not the photo
  /// showing, so that quick clicks on Next, or through a stack column, keep working.
  const screenNow = () => {
    const v = SL.getState().view;
    return JSON.stringify([v.screen, v.library.set, openCollection ? openCollection.path : null, openGrouping, v.library.level,
      typeof fullViewIsOpen === "function" && fullViewIsOpen(), typeof winnowState !== "undefined" && winnowState.on]);
  };
  let began = null; // the screen the sequence began on
  let ignoring = false; // this press is one of a sequence that changed the screen
  let pointer = 0;

  const swallow = (e) => {
    e.stopImmediatePropagation();
    e.preventDefault();
  };
  window.addEventListener("pointerdown", (e) => {
    ignoring = false;
    pointer = e.pointerId;
  }, true);
  window.addEventListener("mousedown", (e) => {
    if (e.button !== 0) return;
    if (e.detail <= 1) {
      began = screenNow();
      return;
    }
    if (began === null || screenNow() === began) return;
    ignoring = true;
    swallow(e);
    // what the press's own pointerdown started is called off, the way a cancelled drag is (#1153)
    e.target.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true, pointerId: pointer }));
    slog(`click ${e.detail} of a sequence ignored: the screen changed since its first`);
  }, true);
  for (const type of ["pointermove", "pointerup", "mouseup"]) {
    window.addEventListener(type, (e) => {
      if (!ignoring) return;
      swallow(e);
      // the press is over: its click and dblclick follow in this same turn, and then the pointer is free again
      if (type === "mouseup") setTimeout(() => { ignoring = false; });
    }, true);
  }
  // (a click from the keyboard or from code has detail 0 or 1 and is never held back)
  for (const type of ["click", "dblclick"]) window.addEventListener(type, (e) => { if (ignoring && e.detail >= 2) swallow(e); }, true);
})();
