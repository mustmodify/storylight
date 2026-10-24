// Collection privacy in the page (#707 S3b): the collection-set-views, the Utilities checkboxes and the password box.
//
// Archived and Sensitive are the bus request `collection.privacy.set` (an undo step, like a flag). Locked is never a bus request: its
// password goes to a Tauri command (`collection_lock_set`, `collection_unlock`, `collection_lock_clear`, `collection_relock`) so it is
// in no message, log or history. The page holds a typed password only inside the box below, and clears the fields the moment the
// command has answered. Whether a lock is open is the backend's (its unlock window lives in the app's memory); the page asks.

/// Locked is not offered until its pictures are covered (S4): no "Allow Locked" in Settings and no Locked box on the Utilities card. S4 turns
/// this on. (Board 1887: a green build between S3 and S4 would let a locked collection's pictures through the protocols.)
const LOCKED_AVAILABLE = false;
(() => {
  const row = document.getElementById("allow-locked-row");
  if (row) row.hidden = !LOCKED_AVAILABLE;
})();

const COLLECTION_SETS = [
  { id: "library", label: "Library", hint: "Every collection that is neither Archived nor Sensitive" },
  { id: "archived", label: "Archived", hint: "Collections kept off Welcome and the Library" },
  { id: "sensitive", label: "Sensitive", hint: "Collections shown with blurred pictures" },
];

/// The words the screen uses for each set; the Library is the default.
function collectionSetLabel(set) {
  return (COLLECTION_SETS.find((s) => s.id === set) || COLLECTION_SETS[0]).label;
}

/// The collection-set-view showing now.
function currentCollectionSet() {
  return SL.getState().view.library.set || "library";
}

/// Which sets the user can reach: the Library always; Archived and Sensitive while their feature is on in Settings, or while the set is the
/// one showing (switching a feature off does not strand the user on a page with no way back).
function availableCollectionSets() {
  const s = typeof settings === "object" && settings ? settings : {};
  const cur = currentCollectionSet();
  return COLLECTION_SETS.filter((x) => x.id === "library" || x.id === cur || (x.id === "archived" ? s.allow_archiving !== false : s.allow_sensitive !== false));
}

/// Utilities > View Collections on the Library root: one button per collection-set-view, the showing one pressed.
function viewCollectionsCardHtml() {
  const cur = currentCollectionSet();
  return (
    `<div class="hrow-title">View Collections</div>` +
    availableCollectionSets()
      .map(
        (x) =>
          `<button type="button" class="btn hrow-btn" data-collection-set="${x.id}" aria-pressed="${x.id === cur}" title="${esc(x.hint)}">${esc(x.label)}</button>`
      )
      .join("")
  );
}

/// Wire the View Collections buttons inside `root`.
function wireViewCollections(root) {
  root.querySelectorAll("[data-collection-set]").forEach((b) => {
    b.onclick = () => {
      SL.dispatch({ type: "library.collectionSet.set", set: b.dataset.collectionSet });
      closeHeaderMenus();
      renderLibraryRoot();
    };
  });
}

// ------------------------------------------------------------------ the collection's Utilities card

/// The place in a collection's Utilities card where the privacy rows go (filled by [`loadPrivacyRows`] once the backend has answered).
function privacyRowsHostHtml() {
  return `<div id="privacy-rows"></div>`;
}

/// The last component of a path, for "from <parent>".
function displayNameOf(path) {
  return String(path || "").replace(/[\\/]+$/, "").split(/[\\/]/).pop() || String(path || "");
}

/// The checkboxes for one collection, from `info` (the backend's `collection_privacy_get`). Only features switched on in Settings get a
/// box, plus any box whose flag is already set. An inherited flag is ticked and disabled, saying where it comes from.
function privacyRowsHtml(info) {
  const s = typeof settings === "object" && settings ? settings : {};
  const rows = [];
  const from = (p) => (p ? ` <span class="hcount">from ${esc(displayNameOf(p))}</span>` : "");
  if (s.allow_archiving !== false || info.own_archived) {
    const inherited = info.archived && !info.own_archived;
    rows.push(
      `<label class="hrow"><input type="checkbox" data-privacy="archived"${info.archived ? " checked" : ""}${inherited || info.sensitive ? " disabled" : ""}> Archived${from(inherited ? info.archived_from : null)}</label>`
    );
  }
  if (s.allow_sensitive !== false || info.own_sensitive) {
    const inherited = info.sensitive && !info.own_sensitive;
    rows.push(
      `<label class="hrow"><input type="checkbox" data-privacy="sensitive"${info.sensitive ? " checked" : ""}${inherited ? " disabled" : ""}> Sensitive${from(inherited ? info.sensitive_from : null)}</label>`
    );
  }
  if (LOCKED_AVAILABLE && (s.allow_locked === true || info.own_locked)) {
    const inherited = info.locked && !info.own_locked;
    rows.push(
      `<label class="hrow"><input type="checkbox" data-privacy="locked"${info.locked ? " checked" : ""}${inherited ? " disabled" : ""}> Locked${from(inherited ? info.lock_owner : null)}</label>`
    );
    if (info.locked && info.unlocked_secs) rows.push(`<button type="button" class="btn hrow-btn" id="relock-collection">Lock now</button>`);
  }
  return rows.length ? `<div class="hrow-title">Privacy</div>` + rows.join("") : "";
}

/// Fill the open collection's privacy rows and wire them.
async function loadPrivacyRows(c) {
  if (!document.getElementById("privacy-rows")) return;
  let info;
  try {
    info = await invoke("collection_privacy_get", { path: c.path });
  } catch (e) {
    slog(`collection_privacy_get failed: ${e}`, "error");
    return;
  }
  const host = document.getElementById("privacy-rows"); // the header may have been drawn again meanwhile
  if (!host || !openCollection || openCollection.path !== c.path) return;
  host.innerHTML = privacyRowsHtml(info);
  host.querySelectorAll("input[data-privacy]").forEach((box) => {
    box.onchange = () => onPrivacyBox(c, box);
  });
  const relock = document.getElementById("relock-collection");
  if (relock) {
    relock.onclick = async () => {
      try {
        await invoke("collection_relock", { path: c.path });
      } catch (e) {
        showKeyHint(String(e).replace(/^Error: /, ""));
        return;
      }
      closeHeaderMenus();
      renderLibraryRoot(); // a collection that is locked again is not shown: back to the list
    };
  }
}

/// The warning Settings shows under Allow Locked, word for word (JW, 2026-10-24).
const PRIVACY_LOCK_WARNING = "Locking only restricts access within Storylight. It doesn't stop anyone opening the files on disk.";

/// A box was ticked or unticked.
async function onPrivacyBox(c, box) {
  const which = box.dataset.privacy;
  const on = box.checked;
  if (which === "archived" || which === "sensitive") {
    const payload = { path: c.path, [which]: on };
    try {
      await Bus.request("collection.privacy.set", payload);
    } catch (e) {
      box.checked = !on;
      showKeyHint(String(e).replace(/^Error: /, ""));
      return;
    }
    loadPrivacyRows(c);
    return;
  }
  // Locked: the password twice to set it, once to take it off
  if (on) {
    const ok = await askPassword({
      title: "Lock this collection",
      text: "Choose a password for this collection. There is no way to recover it.",
      warning: PRIVACY_LOCK_WARNING,
      twice: true,
      okLabel: "Lock",
      submit: (pw, again) => invoke("collection_lock_set", { path: c.path, password: pw, again }),
    });
    if (!ok) box.checked = false;
  } else {
    const ok = await askPassword({
      title: "Remove the lock",
      text: "Type this collection's password to take the lock off.",
      twice: false,
      okLabel: "Remove lock",
      submit: (pw) => invoke("collection_lock_clear", { path: c.path, password: pw }),
    });
    if (!ok) box.checked = true;
  }
  loadPrivacyRows(c);
}

// ------------------------------------------------------------------ the password box

/// Ask for a password. `submit(password, again)` is the command; it resolves when it worked and rejects with the reason, which the box
/// shows (a wrong password stays in the box, nothing else happens). Resolves true when `submit` worked, false when cancelled.
/// The fields are cleared as soon as the command has answered.
function askPassword({ title, text, warning = "", twice = false, okLabel = "OK", submit }) {
  const dlg = document.getElementById("privacy-dialog");
  const pw = document.getElementById("privacy-password");
  const again = document.getElementById("privacy-password-again");
  const err = document.getElementById("privacy-error");
  const ok = document.getElementById("privacy-ok");
  const cancel = document.getElementById("privacy-cancel");
  document.getElementById("privacy-title").textContent = title;
  document.getElementById("privacy-text").textContent = text;
  const warn = document.getElementById("privacy-warning");
  warn.textContent = warning;
  warn.hidden = !warning;
  again.hidden = !twice;
  document.getElementById("privacy-again-label").hidden = !twice;
  err.textContent = "";
  ok.textContent = okLabel;
  const clear = () => {
    pw.value = "";
    again.value = "";
  };
  clear();
  return new Promise((resolve) => {
    let busy = false;
    const done = (yes) => {
      clear();
      ok.onclick = cancel.onclick = pw.onkeydown = again.onkeydown = null;
      dlg.onclose = null;
      if (dlg.open) dlg.close();
      resolve(yes);
    };
    const go = async () => {
      if (busy) return;
      busy = true;
      ok.disabled = true;
      err.textContent = "";
      const a = pw.value;
      const b = again.value;
      try {
        await submit(a, twice ? b : undefined);
        done(true);
      } catch (e) {
        err.textContent = String(e).replace(/^Error: /, "");
        clear();
        pw.focus();
      } finally {
        busy = false;
        ok.disabled = false;
      }
    };
    ok.onclick = go;
    cancel.onclick = () => done(false);
    const key = (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        go();
      }
    };
    pw.onkeydown = again.onkeydown = key;
    // Esc closes it. A close event queued by an earlier question can arrive after this one has opened: the dialog is open then.
    dlg.onclose = () => {
      if (!dlg.open) done(false);
    };
    try {
      dlg.showModal();
    } catch (_) {
      dlg.setAttribute("open", "");
    }
    pw.focus();
  });
}

/// Open a locked collection: ask for its password unless it is open. Resolves true when it can be shown.
async function unlockCollectionIfNeeded(c) {
  if (!c.locked || c.unlocked_secs) return true;
  return askPassword({
    title: "Unlock " + c.name,
    text: "This collection is locked. Type its password to open it.",
    twice: false,
    okLabel: "Unlock",
    submit: (pw) => invoke("collection_unlock", { path: c.path, password: pw }),
  });
}

// A privacy change anywhere (a tick, an undo, a redo, a lock) redraws what shows it.
if (window.Bus) {
  window.Bus.on("collection.privacy.changed", () => {
    if (openCollection) loadPrivacyRows(openCollection);
    else if (typeof onScreen === "function" && onScreen("library")) renderLibraryRoot();
  });
}
