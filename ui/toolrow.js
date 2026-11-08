// The tool row (#867, JW 2026-11-08): a set of utility icons, in an order that depends on where they are, that collapse into a three-dots menu when
// the place they are in has no room. The masks' list rows and open card are its first users (ui/masks.js); the next ones are listed in #867.
//
// A pure builder (`toolRowHtml`: tools in, HTML out, and `toolRowFit`: widths in, how many icons out, so ui-smoke can call them with no layout)
// and one wiring function (`toolRowWire`) that measures the container's OWN width with a ResizeObserver, hides the icons that do not fit, and
// opens the menu. Behaviour taken from the masks' menu (2870): the menu is fixed on the page so a scrolling panel never clips it; it closes on
// Esc (and that Esc goes no further), on a click anywhere else, on the dots again, on a redraw (`toolMenuClose`), on a scroll and on a resize;
// the arrow keys, Home and End move inside it.
//
// A tool: { id, icon, label, tip?, pressed?, pressedLabel?, pin?, danger?, attrs?, cls? }
//   id            the tool's name; also the menu item's `act` when it has collapsed into the menu
//   icon          the SVG markup of its button
//   label         what the menu item says when the tool has collapsed (and the button's tooltip when `tip` is not given)
//   pressed       true/false for a toggle (aria-pressed, `.on`); `pressedLabel` is what the menu says while it is pressed ('Hide where')
//   pin           never collapses (the card's X); pinned tools sit last, after the dots
//   attrs, cls    the caller's own attributes and class on the button (its data-attribute handlers keep working whether the button shows or not)
// The caller lists the collapsible tools in CONTEXT ORDER: the first is the last to go.

/// The open menu, if there is one: { el, btn, off }. A property of one const object, so it is not loose state.
const TOOLMENU = { cur: null };

/// How many of `n` collapsible tools show as icons. `avail` is the width the whole row may take, `unit` one button's width, `gap` the space between
/// two, `fixedN` how many buttons are always there (the dots, the pinned tools), `max` a most-icons cap (JW 150 B: two icons, then the dots).
function toolRowFit(avail, unit, gap, fixedN, n, max = Infinity) {
  const width = (c) => (fixedN + c) * unit + Math.max(0, fixedN + c - 1) * gap;
  let k = n;
  while (k > 0 && width(k) > avail) k--;
  return Math.min(k, max);
}

const toolLabel = (t) => (t.pressed && t.pressedLabel ? t.pressedLabel : t.label);

/// The row's HTML: the collapsible tools in order, the dots, then the pinned tools. `opts`: { id (the row's name, `data-toolrow`), rowCls, btnCls,
/// more: { attrs, tip, icon } }.
function toolRowHtml(tools, opts) {
  const btn = (t) =>
    `<button type="button" class="${opts.btnCls || "tr-btn"}${t.cls || ""}${t.pressed ? " on" : ""}" data-tr="${esc(t.id)}" ${t.attrs || ""}` +
    `${t.pressed === undefined ? "" : ` aria-pressed="${t.pressed ? "true" : "false"}"`} title="${esc(t.tip || toolLabel(t))}">${t.icon}</button>`;
  const m = opts.more || {};
  const dots = `<button type="button" class="${opts.btnCls || "tr-btn"}${m.cls || ""}" data-tr-more ${m.attrs || ""} aria-haspopup="menu" aria-expanded="false" title="${esc(m.tip || "More")}">${m.icon || ""}</button>`;
  return `<span class="tr-row ${opts.rowCls || ""}" data-toolrow="${esc(opts.id)}">` +
    tools.filter((t) => !t.pin).map(btn).join("") + dots + tools.filter((t) => t.pin).map(btn).join("") + `</span>`;
}

/// Close the open menu. True when there was one (so an Esc that closed it goes no further).
function toolMenuClose() {
  const cur = TOOLMENU.cur;
  if (!cur) return false;
  TOOLMENU.cur = null;
  cur.off();
  cur.el.remove();
  if (cur.btn && cur.btn.isConnected) cur.btn.setAttribute("aria-expanded", "false");
  return true;
}

/// Open the menu of `root`'s dots: the tools that have collapsed (in the caller's order), then the caller's own items (`opts.items()`, read now so
/// a state that changed since the row was drawn is current), a rule before the danger ones. An item is { act, label, icon, tip?, checked?, danger?,
/// run(e) }. A collapsed tool runs as its (hidden) button's own click.
function toolRowMenuOpen(root, btn, tools, opts) {
  const was = TOOLMENU.cur && TOOLMENU.cur.btn === btn;
  toolMenuClose();
  if (was) return; // the dots again close it
  const actAttr = opts.actAttr || "data-tr-act";
  const collapsed = tools.filter((t) => !t.pin).filter((t) => { const b = root.querySelector(`[data-tr="${t.id}"]`); return b && b.hidden; });
  const entries = [
    ...collapsed.map((t) => ({ act: t.id, label: toolLabel(t), icon: t.icon, tip: t.tip || "", danger: !!t.danger, run: () => root.querySelector(`[data-tr="${t.id}"]`).click() })),
    ...(opts.items ? opts.items() : []),
  ];
  if (!entries.length) return;
  const el = document.createElement("div");
  el.className = `tr-menu ${opts.menuCls || ""}`;
  el.setAttribute("role", "menu");
  let ruled = false;
  el.innerHTML = entries.map((e, k) => {
    const rule = e.danger && k > 0 && !ruled ? ((ruled = true), `<hr class="tr-menu-rule">`) : "";
    const check = e.checked !== undefined;
    return `${rule}<button type="button" role="${check ? "menuitemcheckbox" : "menuitem"}"${check ? ` aria-checked="${e.checked ? "true" : "false"}"` : ""} class="tr-menu-item${e.danger ? " danger" : ""}${e.checked ? " checked" : ""}" ${actAttr}="${esc(e.act)}" title="${esc(e.tip || "")}">${e.icon || ""}<span>${esc(e.label)}</span>${e.checked ? `<i aria-hidden="true">✓</i>` : ""}</button>`;
  }).join("");
  document.body.appendChild(el);
  const r = btn.getBoundingClientRect();
  const w = el.offsetWidth;
  el.style.left = `${Math.max(8, Math.min(window.innerWidth - w - 8, r.right - w))}px`;
  el.style.top = `${Math.min(window.innerHeight - el.offsetHeight - 8, r.bottom + 4)}px`;
  btn.setAttribute("aria-expanded", "true");
  const away = (e) => { if (!el.contains(e.target) && !btn.contains(e.target)) toolMenuClose(); };
  const gone = () => toolMenuClose();
  const key = (e) => {
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); toolMenuClose(); btn.focus(); return; }
    const items = [...el.querySelectorAll(".tr-menu-item")];
    const at = items.indexOf(document.activeElement);
    const to = e.key === "ArrowDown" ? (at + 1) % items.length : e.key === "ArrowUp" ? (at <= 0 ? items.length - 1 : at - 1) : e.key === "Home" ? 0 : e.key === "End" ? items.length - 1 : -1;
    if (to >= 0 && el.contains(document.activeElement)) { e.preventDefault(); e.stopPropagation(); items[to].focus(); }
  };
  document.addEventListener("pointerdown", away, true);
  document.addEventListener("keydown", key, true);
  window.addEventListener("resize", gone);
  document.addEventListener("scroll", gone, true);
  TOOLMENU.cur = { el, btn, off: () => { document.removeEventListener("pointerdown", away, true); document.removeEventListener("keydown", key, true); window.removeEventListener("resize", gone); document.removeEventListener("scroll", gone, true); } };
  el.querySelectorAll(`[${actAttr}]`).forEach((b, k) => {
    b.onclick = (ev) => {
      ev.stopPropagation();
      toolMenuClose();
      entries[k].run(ev);
    };
  });
  const first = el.querySelector(".tr-menu-item");
  if (first) first.focus();
}

/// Wire the row `root` (made by `toolRowHtml` from `tools`): the dots open the menu, and the icons that do not fit their container hide. `opts`:
///   fit       a selector: the ancestor whose own width the row is fitted into (default: the row's parent)
///   flex      a selector: the sibling that takes the rest of that width (the name), kept at least `minFlex` px
///   max       the most icons to show (the rest wait in the menu whatever the room)
///   items()   the menu's own items, after the collapsed tools
///   menuCls, actAttr   the menu's extra class and the attribute each item carries (the caller's own tests and styles)
/// A container that has no layout (not shown) shows every icon.
function toolRowWire(root, tools, opts) {
  const cont = (opts.fit && root.closest(opts.fit)) || root.parentElement;
  const dots = root.querySelector("[data-tr-more]");
  const buttons = tools.filter((t) => !t.pin).map((t) => root.querySelector(`[data-tr="${t.id}"]`)).filter(Boolean);
  const pinned = tools.filter((t) => t.pin).length;
  const hasItems = () => !!(opts.items && opts.items().length);
  dots.onclick = (e) => { e.stopPropagation(); toolRowMenuOpen(root, dots, tools, opts); };
  const apply = () => {
    const show = (k) => { buttons.forEach((b, i) => { b.hidden = i >= k; }); };
    const alwaysDots = hasItems();
    dots.hidden = false;
    if (!cont || !cont.clientWidth || !dots.offsetWidth) return show(buttons.length); // not laid out: everything shows
    const cs = getComputedStyle(cont);
    const inner = cont.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
    let fixed = 0, kids = 0;
    for (const c of cont.children) {
      if (c === root) { kids++; continue; }
      if (c.hidden || getComputedStyle(c).display === "none") continue;
      kids++;
      if (!(opts.flex && c.matches(opts.flex))) fixed += c.offsetWidth;
    }
    const avail = inner - fixed - (opts.minFlex || 0) - (parseFloat(cs.columnGap) || 0) * (kids - 1);
    // what a button was when everything showed: the dots' own width; the space between them is the row's gap
    const unit = dots.offsetWidth, gap = parseFloat(getComputedStyle(root).columnGap) || 0;
    const max = opts.max == null ? Infinity : opts.max;
    let k = toolRowFit(avail, unit, gap, pinned, buttons.length, max);
    // every icon fits and the dots hold nothing: no dots
    const needDots = alwaysDots || k < buttons.length;
    if (!needDots) { dots.hidden = true; return show(k); }
    k = toolRowFit(avail, unit, gap, pinned + 1, buttons.length, max);
    show(k);
  };
  if (typeof ResizeObserver === "function" && cont) {
    const ro = new ResizeObserver(() => { if (!root.isConnected) return ro.disconnect(); apply(); });
    ro.observe(cont);
  }
  apply();
}
