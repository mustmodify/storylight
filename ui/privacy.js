// Collection privacy in the page (#707 S3b): the collection-set-views, the Utilities checkboxes and the password box.
//
// Archived and Sensitive are the bus request `collection.privacy.set` (an undo step, like a flag). Locked is never a bus request: its
// password goes to a Tauri command (`collection_lock_prepare`, `collection_lock_remove_prepare`, `collection_unlock`) so it is in no message, log or history:
// those answer a one-use token, and the rows `collection.lock.set` / `collection.lock.remove` (#1048 3b) carry only the token and the path. The page holds a typed password only inside the box below, and clears the fields the moment the
// command has answered. Whether a lock is open is the backend's (its unlock window lives in the app's memory); the page asks.

/// Whether Locked is offered: "Allow Locked" in Settings and the Locked box on the Utilities card. It was off between S3 and S4 (board 1887: a green
/// build then would have let a locked collection's pictures through the protocols); S4 covers them and turns it on.
const LOCKED_AVAILABLE = true; // (the page gate for opening a locked collection and the MCP rules are in: S5 and S6, with S4's refusals)
(() => {
  const row = document.getElementById("allow-locked-row");
  if (row) row.hidden = !LOCKED_AVAILABLE;
  const unlock = document.getElementById("unlock-row"); // "Unlock for [ 15 ] minutes" belongs to Allow Locked: it shows only while that does (#1061)
  if (unlock) unlock.hidden = !LOCKED_AVAILABLE;
})();

/// The generic picture a Locked collection shows wherever it would show a cover (#707): a padlock, never a photo.
const LOCK_ART_HTML = `<div class="thumb lock-art" role="img" aria-label="Locked"><svg viewBox="0 0 24 24" width="40%" height="40%" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/></svg></div>`;

/// Is this collection (a root tile or a child tile) locked and not open: a name and an icon, nothing of what is inside.
function isClosedTile(c) {
  return !!c && c.locked === true && (c.closed === true || (c.closed === undefined && !c.unlocked_secs));
}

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
function privacyRowsHostHtml(id = "privacy-rows") {
  return `<div${id ? ` id="${id}"` : ""} class="privacy-rows"></div>`;
}

/// The last component of a path, for "from <parent>".
function displayNameOf(path) {
  return Places.leaf(String(path || ""));
}

/// The checkboxes for one collection, from `info` (the backend's `collection_privacy_get`). Only features switched on in Settings get a
/// box, plus any box whose flag is already set. An inherited flag is ticked and disabled, saying where it comes from.
function privacyRowsHtml(info) {
  const s = typeof settings === "object" && settings ? settings : {};
  const rows = [];
  const from = (p, leaf) => (p ? ` <span class="hcount">from ${esc(leaf || Places.leaf(p))}</span>` : "");
  if (s.allow_archiving !== false || info.own_archived) {
    const inherited = info.archived && !info.own_archived;
    rows.push(
      `<label class="hrow"><input type="checkbox" data-privacy="archived"${info.archived ? " checked" : ""}${inherited || info.sensitive ? " disabled" : ""}> Archived${from(inherited ? info.archived_from : null, info.archived_from_leaf)}</label>`
    );
  }
  if (s.allow_sensitive !== false || info.own_sensitive) {
    const inherited = info.sensitive && !info.own_sensitive;
    rows.push(
      `<label class="hrow"><input type="checkbox" data-privacy="sensitive"${info.sensitive ? " checked" : ""}${inherited ? " disabled" : ""}> Sensitive${from(inherited ? info.sensitive_from : null, info.sensitive_from_leaf)}</label>`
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
  if (!document.querySelector("#privacy-rows, .privacy-rows")) return;
  let info;
  try {
    info = await invoke("collection_privacy_get", { path: c.path });
  } catch (e) {
    slog(`collection_privacy_get failed: ${e}`, "error");
    return;
  }
  const hosts = document.querySelectorAll("#privacy-rows, .privacy-rows"); // the headers may have been drawn again meanwhile
  if (!hosts.length || !openCollection || openCollection.path !== c.path) return;
  hosts.forEach((host) => paintPrivacyHost(c, host, info));
}

/// One card's privacy rows: the collection header's, or the Grid view's.
function paintPrivacyHost(c, host, info) {
  host.innerHTML = privacyRowsHtml(info);
  host.querySelectorAll("input[data-privacy]").forEach((box) => {
    box.onchange = () => onPrivacyBox(c, box);
  });
  const relock = host.querySelector("#relock-collection");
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
      submit: async (pw, again) => Bus.request("collection.lock.set", { path: c.path, token: await invoke("collection_lock_prepare", { path: c.path, password: pw, again }) }),
    });
    if (!ok) box.checked = false;
  } else {
    const ok = await askPassword({
      title: "Remove the lock",
      text: "Type this collection's password to take the lock off.",
      twice: false,
      okLabel: "Remove lock",
      submit: async (pw) => Bus.request("collection.lock.remove", { path: c.path, token: await invoke("collection_lock_remove_prepare", { path: c.path, password: pw }) }),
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

/// The gate every way into a collection passes (enterCollection): a Locked collection that is not open asks its password first, whether it
/// was reached from the list, a child tile, a search hit or anything else. Resolves true when it may be shown. A privacy read that fails
/// lets the page go on: the pictures are refused by the backend regardless.
async function collectionGate(c) {
  if (!c || !c.path) return true;
  let info;
  try {
    info = await invoke("collection_privacy_get", { path: c.path });
  } catch (e) {
    slog(`collection_privacy_get failed: ${e}`, "error");
    return true;
  }
  if (!info || !info.locked || info.unlocked_secs) return true;
  return unlockCollectionIfNeeded({ ...c, locked: true, unlocked_secs: null });
}

/// Is this collection Locked and shut now: true when a restored location must not be opened by itself at start-up (nobody typed a password).
async function collectionIsShut(path) {
  try {
    const info = await invoke("collection_privacy_get", { path });
    return !!(info && info.locked && !info.unlocked_secs);
  } catch (_) {
    return false;
  }
}

/// The palette's "Other Results" (#707): hits inside Sensitive collections, hidden behind one banner row. `hits` are library_search rows.
/// Returns { sensitive, plain }: the Sensitive hits and the rest.
function splitSensitiveHits(hits) {
  const sensitive = [];
  const plain = [];
  for (const h of hits) (h.sensitive ? sensitive : plain).push(h);
  return { sensitive, plain };
}

/// The rows for the Sensitive hits: the banner while closed; opened, the warning and one "Go to collection" row per collection. No filename,
/// stack name or picture of a Sensitive collection is in these rows.
function sensitiveResultRows(sensitiveHits, open) {
  if (!sensitiveHits.length) return [];
  const rows = [{ kind: "more", id: "sensitive-results", label: `Other Results (${sensitiveHits.length})` }];
  if (!open) return rows;
  rows.length = 0;
  rows.push({ kind: "note", label: `Other Results (${sensitiveHits.length}): This content is marked sensitive.` });
  const seen = new Map();
  for (const h of sensitiveHits) if (!seen.has(h.collection)) seen.set(h.collection, h);
  for (const [collection, h] of seen) {
    const name = h.collection_leaf || Places.leaf(collection);
    rows.push({ kind: "else", hit: { kind: "collection", name, path: collection, collection, member: null, fuzzy: false, facts: null }, label: `Go to collection: ${name}${h.locked ? " (locked)" : ""}` });
  }
  return rows;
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
