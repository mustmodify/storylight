// The status renderers (#1029): the CARD and the TOAST draw what ui/status.js (the model) routes to them. The only code that builds these elements;
// a producer adds an entry to the model and never touches this DOM (a ui-smoke check scans the sources for it).
//
// THE CARD (the corner card of #970, its DOM unchanged where it can be): from the top, the WARNING section (only while there is a warning; no icon and
// no bullet, its text at the card's left edge, with the OK button of an entry that needs acknowledging), the TITLE (the task entry's text, else "Still
// waiting on:"), the CHECKLIST (a row per step in three columns: icon, label wrapping in its own column, time), and the owner's buttons. It is anchored
// at the bottom-right of the window, so a warning arriving or going grows or shrinks the card UPWARD and the title and rows do not move (JW: "To avoid
// text from jittering"). Overlay (position: fixed): showing it moves nothing in the page (#972); it slides in and out on transform and opacity only.
// It is shown while the model holds any card entry, and slides out OUT_MS after the last goes.
//
// THE TOAST (frame-flags.js's showKeyHint is a producer of news now): the same look and the same 2.5 s as before, one at a time; a new one replaces the
// one on screen.
//
// A time on a row is the model's `time(entry)`: the owner's start to the owner's end (or to now, while it runs), and nothing at all for an entry
// whose owner gave no start.
const StatusCard = (() => {
  const OUT_MS = 260; // the slide-out, after which the card is taken out of the page
  const TOAST_MS = 2500;
  const TITLE = "Still waiting on:"; // (JW approved: store 242)
  let el = null;
  let shown = false;
  let outTimer = 0;
  let buttons = []; // the owner's buttons: [{ key, label, onclick }]
  let where = "corner"; // "corner" (bottom-right, the warning on top) or "splash" (centred under the wordmark, top-anchored, the warning at the bottom)

  /// A step's time: milliseconds under a second (the catalog opened in 44 ms), whole seconds after.
  const seconds = (ms) => (ms < 1000 ? `${Math.round(ms)} ms` : `${Math.floor(ms / 1000)} s`);
  /// Set a text node's text only when it differs: nothing in the card is touched on a repaint that changes nothing.
  const put = (node, text) => {
    if (node.textContent !== text) node.textContent = text;
  };

  /// The card's markup: the one component, drawn in the corner (the waiting card) and beside a tile's dot (the photo card, #1032).
  function cardElement(id, extraClass) {
    const c = document.createElement("div");
    c.id = id;
    c.className = "wait-card" + (extraClass ? " " + extraClass : "");
    c.setAttribute("role", "status");
    c.setAttribute("aria-live", "polite");
    c.hidden = true;
    c.innerHTML = `<div class="wc-warning" hidden></div><strong class="wc-title"></strong><div class="wc-rows"></div><div class="wc-health"></div><div class="wc-actions"></div>`;
    return c;
  }

  function build() {
    if (el && el.isConnected) return el;
    if (!document.body) return null;
    el = cardElement("wait-card");
    el.classList.toggle("in-splash", where === "splash");
    document.body.appendChild(el);
    drawButtons();
    return el;
  }

  function drawButtons() {
    if (!el) return;
    const host = el.querySelector(".wc-actions");
    host.textContent = "";
    for (const b of buttons) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "btn small";
      btn.dataset.wc = b.key;
      btn.textContent = b.label;
      btn.onclick = b.onclick;
      host.appendChild(btn);
    }
  }

  /// Keep the rows of `host` in step with `want` ([{ key, make(li), patch(li) }]): a row stays (and is patched) while its key stays.
  function keepRows(host, want, cls) {
    const have = new Map([...host.children].map((c) => [c.dataset.key, c]));
    for (const [k, c] of have) if (!want.some((w) => w.key === k)) c.remove();
    want.forEach((w, i) => {
      let li = have.get(w.key);
      if (!li) {
        li = document.createElement("div");
        li.className = cls;
        li.dataset.key = w.key;
        w.make(li);
        host.appendChild(li);
      }
      if (host.children[i] !== li) host.insertBefore(li, host.children[i] || null);
      w.patch(li);
    });
  }

  function paintCard() {
    // the splash is the one place a warning stays in the card (under the wordmark, there is no bar); everywhere else warnings are the notice bar's
    const list = StatusModel.list("card").concat(where === "splash" ? StatusModel.list("notice") : []);
    if (!list.length) return hideCard();
    const card = build();
    if (!card) return;
    drawInto(card, list);
    revealCard(card);
  }

  /// The warnings' rows in `host` (the notice bar's, or the splash card's warning section): the text, the entry's own buttons, and an OK when it needs one.
  function drawWarnings(into, warns) {
    keepRows(into, warns.map((e) => ({
      key: e.id,
      make(li) {
        li.innerHTML = `<span class="wc-warn-text"></span>`;
      },
      patch(li) {
        put(li.querySelector(".wc-warn-text"), e.text);
        if (li.title !== (e.hint || "")) li.title = e.hint || "";
        // the entry's own buttons ([{ label, title?, onclick }]): rebuilt only when the labels change, their handlers refreshed every time
        const acts = e.actions || [];
        const sig = acts.map((a) => a.label).join("\u0001");
        let host = li.querySelector(".wc-acts");
        if (!acts.length && host) { host.remove(); host = null; }
        if (acts.length && (!host || host.dataset.sig !== sig)) {
          if (host) host.remove();
          host = document.createElement("span");
          host.className = "wc-acts";
          host.dataset.sig = sig;
          for (const a of acts) {
            const b = document.createElement("button");
            b.type = "button";
            b.className = "btn small";
            b.textContent = a.label;
            host.appendChild(b);
          }
          li.appendChild(host);
        }
        if (host) [...host.children].forEach((b, i) => { b.onclick = acts[i].onclick; b.title = acts[i].title || ""; });
        let ok = li.querySelector(".wc-ok");
        if (e.ack && !ok) {
          ok = document.createElement("button");
          ok.type = "button";
          ok.className = "btn small wc-ok";
          ok.textContent = "OK";
          ok.onclick = () => {
            const cur = StatusModel.get(e.id);
            StatusModel.drop(e.id);
            if (cur && cur.onAck) cur.onAck(); // its owner is told, so it does not put it back
          };
          li.appendChild(ok);
        }
      },
    })), "wc-warn");
  }

  /// Draw `list` (the model's entries for this card) into `card`: the warning section, the title, the rows. The same for every placement.
  function drawInto(card, list) {
    const task = list.find((e) => e.kind === "task");
    put(card.querySelector(".wc-title"), task ? task.text : TITLE);
    // a card of notices only (Lightroom is open, a damaged catalog) has nothing it is "waiting on": no title over them
    const titleEl = card.querySelector(".wc-title");
    const noTitle = !task && !list.some((e) => e.kind === "step") && card === el && where !== "splash"; // (the splash card and the photo card keep theirs)
    if (titleEl.hidden !== noTitle) titleEl.hidden = noTitle;
    // the owner's buttons ("Don't show this", "Wait longer") belong to a waiting list: a card of warnings alone has none (#1072)
    const actHost = card.querySelector(".wc-actions");
    const waiting = list.some((e) => e.kind === "task" || e.kind === "step");
    if (actHost && actHost.hidden === waiting) actHost.hidden = !waiting;
    // a warning in the card is the splash's only (the notice bar draws every other: ui/status-card.js, #1072)
    const warns = list.filter((e) => e.kind === "warning");
    const wHost = card.querySelector(".wc-warning");
    if (wHost.hidden !== (warns.length === 0)) wHost.hidden = warns.length === 0; // (setting the same value is still a mutation)
    drawWarnings(wHost, warns);
    keepRows(card.querySelector(".wc-rows"), list.filter((e) => e.kind === "step").map((e) => ({
      key: e.id,
      make(li) {
        li.innerHTML = `<span class="wc-icon"></span><span class="wc-what"></span><span class="wc-time"></span>`;
      },
      patch(li) {
        li.classList.toggle("done", e.state === "done");
        li.classList.toggle("failed", e.state === "failed");
        li.classList.toggle("slow", e.flag === "slow");
        li.classList.toggle("running", e.state === "running");
        put(li.querySelector(".wc-icon"), e.state === "done" ? "✓" : e.state === "failed" ? "!" : e.photo && e.state === "running" ? "●" : "○");
        put(li.querySelector(".wc-what"), e.text);
        if (li.title !== (e.hint || "")) li.title = e.hint || ""; // what the step is doing and why it can be slow
        const ms = StatusModel.time(e);
        put(li.querySelector(".wc-time"), ms == null ? "" : seconds(ms));
      },
    })), "wc-row");
  }

  // ---- the photo card (#1032): the same card, drawn beside a tile's dot while the pointer is on it ----
  let photoEl = null;
  let photoPath = ""; // the photo whose card is up ("" = none)
  let photoAnchor = null;

  /// Beside the dot: above it, its right edge on the dot's, kept inside the window.
  function placePhotoCard() {
    if (!photoEl || !photoAnchor || !photoAnchor.isConnected) return;
    const a = photoAnchor.getBoundingClientRect();
    const w = photoEl.offsetWidth || 280, h = photoEl.offsetHeight || 80;
    const left = Math.max(8, Math.min(window.innerWidth - w - 8, a.right - w));
    const top = a.top - h - 8 >= 8 ? a.top - h - 8 : Math.min(window.innerHeight - h - 8, a.bottom + 8);
    photoEl.style.left = `${Math.round(left)}px`;
    photoEl.style.top = `${Math.round(top)}px`;
  }

  function paintPhoto() {
    if (!photoPath) return hidePhoto();
    const list = StatusModel.list("photo").filter((e) => e.photo === photoPath && e.owner !== "cover"); // (the agent cover draws its own entries on its own card)
    if (!photoEl || !photoEl.isConnected) {
      if (!document.body) return;
      photoEl = cardElement("photo-card", "photo-card");
      document.body.appendChild(photoEl);
    }
    drawInto(photoEl, list);
    photoEl.hidden = false;
    photoEl.classList.add("on");
    placePhotoCard();
  }

  function hidePhoto() {
    if (photoEl) {
      photoEl.hidden = true;
      photoEl.classList.remove("on");
      photoEl.querySelector(".wc-rows").textContent = "";
      photoEl.querySelector(".wc-warning").textContent = "";
      photoEl.querySelector(".wc-warning").hidden = true;
    }
  }

  function revealCard(card) {
    clearTimeout(outTimer);
    card.hidden = false;
    if (!shown) {
      shown = true;
      void card.offsetWidth; // the slide starts from where it is
      card.classList.add("on");
    }
  }

  function hideCard() {
    if (!shown) return;
    shown = false;
    if (el) {
      el.classList.remove("on");
      const gone = el;
      outTimer = setTimeout(() => {
        if (shown) return;
        gone.hidden = true;
        gone.querySelector(".wc-warning").textContent = ""; // what it held goes with it
        gone.querySelector(".wc-warning").hidden = true;
        gone.querySelector(".wc-rows").textContent = "";
      }, OUT_MS);
    }
  }

  // ---- the notice bar (#1072): the warnings, centred at the bottom of the window in a colour of their own ----
  let barEl = null;
  let barShown = false;
  let barOut = 0;

  /// Centred in the window, 40% wide (360 to 640 px): but never over Develop's right panel. Where that does not fit, the bar is centred over the picture area
  /// instead, and narrower if it must be (the panel's left edge less a margin). Set as two variables the stylesheet reads; the bar itself stays fixed.
  let sideWatch = null;
  /// The bar's width and its shift from the window's centre, for a window `W` wide whose right panel starts at `sideLeft` (0 or less: no panel).
  function noticeBox(W, sideLeft) {
    let w = Math.min(640, Math.max(360, 0.4 * W));
    let shift = 0;
    if (sideLeft > 0 && W / 2 + w / 2 + 16 > sideLeft) {
      w = Math.max(240, Math.min(w, sideLeft - 32));
      shift = (sideLeft - W) / 2;
    }
    return { w, shift };
  }
  function placeNotice() {
    if (!barEl) return;
    const side = document.getElementById("develop-controls") && document.getElementById("develop-controls").closest("aside");
    if (side && !sideWatch && typeof ResizeObserver === "function") {
      sideWatch = new ResizeObserver(() => placeNotice());
      sideWatch.observe(side); // the panel appearing or changing width moves the bar
    }
    const r = side ? side.getBoundingClientRect() : null;
    const { w, shift } = noticeBox(window.innerWidth, r && r.width > 0 ? r.left : 0);
    barEl.style.setProperty("--nb-w", `${Math.round(w)}px`);
    barEl.style.setProperty("--nb-shift", `${Math.round(shift)}px`);
  }
  window.addEventListener("resize", () => placeNotice());

  function paintNotice() {
    const warns = where === "splash" ? [] : StatusModel.list("notice");
    if (!warns.length) return hideNotice();
    if (!barEl || !barEl.isConnected) {
      if (!document.body) return;
      barEl = document.createElement("div");
      barEl.id = "notice-bar";
      barEl.className = "notice-bar";
      barEl.setAttribute("role", "status");
      barEl.setAttribute("aria-live", "polite");
      barEl.hidden = true;
      document.body.appendChild(barEl);
    }
    drawWarnings(barEl, warns);
    placeNotice();
    clearTimeout(barOut);
    barEl.hidden = false;
    if (!barShown) {
      barShown = true;
      void barEl.offsetWidth; // the slide starts from where it is
      barEl.classList.add("on");
    }
  }

  function hideNotice() {
    if (!barShown) return;
    barShown = false;
    if (!barEl) return;
    barEl.classList.remove("on");
    const gone = barEl;
    barOut = setTimeout(() => {
      if (barShown) return;
      gone.hidden = true;
      gone.textContent = ""; // what it held goes with it
    }, OUT_MS);
  }

  // ---- the agent cover's card (#1029 S4): the same card, drawn inside the cover over the photo ----
  let coverCardEl = null;
  function paintCover() {
    if (coverCardEl && coverCardEl.isConnected) {
      drawInto(coverCardEl, StatusModel.list("photo").filter((e) => e.owner === "cover"));
    }
  }

  // ---- the toast ----
  const toasted = new Set(); // news ids already drawn
  function paintToast() {
    const news = StatusModel.list("toast").filter((e) => !toasted.has(e.id));
    if (!news.length) return;
    const e = news[news.length - 1]; // a new message replaces the one on screen; older unseen ones are not worth showing late
    for (const n of news) toasted.add(n.id);
    if (!document.body) return;
    document.querySelectorAll(".key-hint").forEach((n) => n.remove());
    const t = document.createElement("div");
    t.className = "key-hint";
    t.textContent = e.text;
    document.body.appendChild(t);
    setTimeout(() => {
      t.remove();
      for (const n of news) { StatusModel.drop(n.id); toasted.delete(n.id); }
    }, TOAST_MS);
  }

  const Card = {
    /// The owner's buttons under the checklist, e.g. the waiting card's "Don't show this" and "Wait longer".
    actions(list) {
      buttons = list;
      drawButtons();
    },
    /// The owner's one line of context under the checklist (the waiting card's: what the computer is doing).
    foot(text) {
      if (el) put(el.querySelector(".wc-health"), text);
      else if (text) { build(); put(el.querySelector(".wc-health"), text); }
    },
    /// Where the card is drawn: "splash" while the splash is up, "corner" otherwise.
    place(mode) {
      where = mode === "splash" ? "splash" : "corner";
      if (el) el.classList.toggle("in-splash", where === "splash");
      paintCard();
      paintNotice();
    },
    where: () => where,
    noticeBox,
    state: () => ({ shown }),
    /// The photo card up beside `anchor` (a tile's dot) for `path`: it draws what the model holds for that photo, now and as it changes.
    hover(path, anchor) {
      photoPath = path;
      photoAnchor = anchor;
      paintPhoto();
    },
    /// The pointer left the dot: the photo card goes.
    hoverEnd() {
      photoPath = "";
      photoAnchor = null;
      hidePhoto();
    },
    /// The card inside the agent cover: made once in `parent`, drawn from the entries owned by "cover" now and as they change.
    coverCard(parent) {
      if (!coverCardEl || coverCardEl.parentNode !== parent) {
        coverCardEl = cardElement("cover-card", "cover-card");
        coverCardEl.hidden = false;
        coverCardEl.classList.add("on");
        parent.appendChild(coverCardEl);
      }
      paintCover();
      return coverCardEl;
    },
    /// The photo card as a test sees it: { path, shown }.
    photoState: () => ({ path: photoPath, shown: !!(photoEl && !photoEl.hidden) }),
    /// A test's clean slate for the card element.
    reset() {
      clearTimeout(outTimer);
      shown = false;
      if (el) {
        el.classList.remove("on");
        el.hidden = true;
      }
      clearTimeout(barOut);
      barShown = false;
      if (barEl) {
        barEl.classList.remove("on");
        barEl.hidden = true;
        barEl.textContent = "";
      }
    },
  };
  StatusModel.subscribe(() => {
    paintCard();
    paintNotice();
    paintToast();
    if (photoPath) paintPhoto();
    paintCover();
  });
  return Card;
})();
