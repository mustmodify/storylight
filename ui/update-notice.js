// The update notice (#1090): when the backend finds a newer Storylight (the fact `update.available`, at most once a day, only with Settings > Advanced >
// "Check for new versions" on), the notice bar says so with two buttons. "See what's new" opens the release page (`app.link.open` opens exactly the address
// the check found); "Not now" asks the row `update.notice.close`, which hides that version until a newer one is out. No auto-install.
// The words are placeholders for the Tech Lead's.
const UPDATE_NOTICE_WORDS = {
  text: (v) => `Storylight ${v} is out`,
  see: "See what's new",
  later: "Not now",
};

function updateNoticeShow(p) {
  const v = p && typeof p.version === "string" ? p.version : "";
  const url = p && typeof p.url === "string" ? p.url : "";
  if (!v || !url) {
    setNotice("update", false);
    return;
  }
  setNotice("update", true, UPDATE_NOTICE_WORDS.text(v), [
    { label: UPDATE_NOTICE_WORDS.see, onclick: () => Bus.request("app.link.open", { url }).catch((e) => slog(`the release page did not open: ${e}`, "warn")) },
    {
      label: UPDATE_NOTICE_WORDS.later,
      onclick: () => {
        setNotice("update", false);
        Bus.request("update.notice.close", { version: v }).catch((e) => slog(`the update notice was not closed: ${e}`, "warn"));
      },
    },
  ], { version: v });
}
if (window.Bus) window.Bus.on("update.available", updateNoticeShow);

/// A page that starts (or reloads) after the backend found a version asks for the notice it holds, so it does not wait for tomorrow's check. Null: none.
function updateNoticeStart() {
  return Bus.request("update.notice.get", {}).then(updateNoticeShow, (e) => slog(`the update notice was not read: ${e}`, "warn"));
}
window.addEventListener("DOMContentLoaded", () => { if (window.Bus) updateNoticeStart(); });
