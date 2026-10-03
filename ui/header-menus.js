// The collection header's buttons (#593): Filter, Sort, Stack and Utilities, each an icon and a
// label that opens a card. Each control in a card sets one setting. The markup builders are pure
// (state in, HTML out) so ui-smoke can call them; the wiring at the bottom opens and closes the
// cards. What a control does is up to the caller (ui/library.js passes handlers in).
//
// The Sort button is also the open stack's: the drawer carries its own, with the same icon and
// the same four options, sorting the stack's frames instead of the collection's stacks.

const _svg = (body) =>
  `<svg class="hicon" viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${body}</svg>`;

/// 24x24 outline icons, stroke 2, round caps and joins, currentColor (JW picked them).
const HEADER_ICONS = {
  // a 3x3 grid of circles; the 3rd, 6th and 8th are greyed (filtered out)
  filter: _svg(
    [[5, 5], [12, 5], [19, 5, 1], [5, 12], [12, 12], [19, 12, 1], [5, 19], [12, 19, 1], [19, 19]]
      .map(([x, y, off]) => `<circle cx="${x}" cy="${y}" r="2.2"${off ? ' opacity=".3"' : ""}/>`)
      .join("")
  ),
  // three chevrons pointing down, beside a triangle over a rounded square
  sort: _svg(
    '<polyline points="2.5,4.5 6,8 9.5,4.5"/><polyline points="2.5,10.5 6,14 9.5,10.5"/><polyline points="2.5,16.5 6,20 9.5,16.5"/>' +
      '<path d="M16.5 3.5 L20 9.5 H13 Z"/><rect x="13" y="14" width="7" height="7" rx="1"/>'
  ),
  // three rounded squares, turned a little each way: the back one striped, the front one bolder
  stack: _svg(
    '<rect x="5" y="3" width="12" height="12" rx="2" stroke-dasharray="2.5 2" transform="rotate(-12 11 9)"/>' +
      '<rect x="7" y="6" width="12" height="12" rx="2" transform="rotate(10 13 12)"/>' +
      '<rect x="6" y="9" width="12" height="12" rx="2" stroke-width="2.8"/>'
  ),
  // Tabler's ti-tool
  utilities: _svg('<path d="M7 10h3v-3l-3.5 -3.5a6 6 0 0 1 8 8l6 6a2 2 0 0 1 -3 3l-6 -6a6 6 0 0 1 -8 -8l3.5 3.5"/>'),
};

/// One header button and the card it opens. `cls` goes on the wrapper (`frame-only` hides it
/// from a folder with no photos).
function headerMenuHtml(id, label, icon, cardHtml, cls = "") {
  return `<div class="hmenu ${cls}" data-menu="${id}">
    <button type="button" class="hbtn" id="menu-${id}" aria-haspopup="true" aria-expanded="false">${HEADER_ICONS[icon]}<span>${label}</span></button>
    <div class="hcard" id="card-${id}" role="group" aria-label="${label}" hidden>${cardHtml}</div>
  </div>`;
}

/// The Filter card: a checkbox per flag, any number at once. `letters` is the filter ("pur" =
/// everything). The last box left checked cannot be cleared: showing nothing is not a filter.
function filterCardHtml(letters) {
  const on = (c) => String(letters).includes(c);
  const only = ["p", "u", "r"].filter(on).length === 1;
  return [["p", "Pick", "P"], ["u", "Unflagged", "U"], ["r", "Rejected", "X"]]
    .map(
      ([c, name, key]) =>
        `<label class="hrow"><input type="checkbox" data-flag="${c}"${on(c) ? " checked" : ""}${only && on(c) ? " disabled" : ""}> ${name} <kbd>${key}</kbd></label>`
    )
    .join("");
}

/// The Sort card: one radio per order. `which` says which list it sorts ("collection" or "stack").
function sortCardHtml(which, key) {
  return SORT_KEYS.map(
    ({ key: k, label }) =>
      `<label class="hrow"><input type="radio" name="sort-${which}" data-sort="${k}"${k === key ? " checked" : ""}> ${label}</label>`
  ).join("");
}

/// The Stack card: the similarity slider, Reset to drafts, and the count of stacks by kind.
function stackCardHtml({ distance, word, total, drafts, kept }) {
  return `<label class="hrow hrow-col" title="How alike frames must look to land in the same draft stack">
      <span>Similarity <b id="similarity-label">${word}</b></span>
      <input type="range" id="similarity" min="8" max="32" step="1" value="${distance}">
    </label>
    <button type="button" class="btn hrow-btn" id="reset-groupings" title="Forget merges, splits and kept stacks — back to fresh drafts">Reset to drafts</button>
    <div class="hstatus" id="stack-status">${stackStatusText(total, drafts, kept)}</div>`;
}

/// "215 stacks: 190 drafts (automatic), 25 kept (yours)".
function stackStatusText(total, drafts, kept) {
  return `${total} ${total === 1 ? "stack" : "stacks"}: ${drafts} ${drafts === 1 ? "draft" : "drafts"} (automatic), ${kept} kept (yours)`;
}

function utilitiesCardHtml() {
  return `<button type="button" class="btn hrow-btn" id="reveal-collection">Show in Explorer</button>`;
}

/// The Import screen's Utilities card (#675): look for camera cards again.
function importUtilitiesCardHtml() {
  return `<button type="button" class="btn hrow-btn" id="rescan-cards">Rescan cards</button>`;
}

// ------------------------------------------------------------------ wiring

/// Close every open card.
function closeHeaderMenus() {
  document.querySelectorAll(".hmenu .hcard:not([hidden])").forEach((c) => {
    c.hidden = true;
    c.parentElement.querySelector(".hbtn")?.setAttribute("aria-expanded", "false");
  });
}

/// Is a card open? (Esc closes it before it goes back a level.)
const headerMenuOpen = () => !!document.querySelector(".hmenu .hcard:not([hidden])");

/// Make the buttons under `root` open their cards: one at a time, closed by a click outside.
function wireHeaderMenus(root) {
  root.querySelectorAll(".hmenu .hbtn").forEach((btn) => {
    btn.onclick = (e) => {
      e.stopPropagation();
      const card = btn.parentElement.querySelector(".hcard");
      const wasOpen = !card.hidden;
      closeHeaderMenus();
      if (!wasOpen) {
        card.hidden = false;
        btn.setAttribute("aria-expanded", "true");
      }
    };
  });
}
// Escape closes an open card and nothing else: it goes in before the handlers that go back a level.
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && headerMenuOpen()) {
    closeHeaderMenus();
    e.preventDefault();
    e.stopPropagation();
  }
}, true);
document.addEventListener("click", (e) => {
  if (headerMenuOpen() && !e.target.closest(".hmenu")) closeHeaderMenus();
});
