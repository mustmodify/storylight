// The gold dot's hover (#1032; JW 331-332: "when I hover over a dot, it should list what's outstanding for that image"). The dot says Storylight has not
// drawn its own picture of a photo yet; hovering it shows the status card (ui/status-card.js, #1029) for THAT photo: one row per piece of background work
// queued or running for it, and the warning section saying why work is held. Asked on hover only: one read-only request (`photo.pending.list`) per hover,
// no polling, and the answer goes through the status model as entries with a `photo`, which the card's photo renderer draws. This file is the producer:
// it never builds card DOM (the renderer does).
const PhotoPending = (() => {
  const OWNER = "photo-pending";
  /// The row words (the Tech Lead's), one per kind the queue reports.
  const LABELS = {
    picture: "Storylight's own picture",
    sharp: "Sharpness",
    stats: "Brightness and colour levels",
    clipping: "Clipping check",
    exif: "Camera details",
    subjects: "Faces, people and eyes",
    signature: "Look, for stacking",
    embedding: "Search by description",
    auto: "Auto settings",
  };
  const TITLE = "Still to do for this photo";
  const TITLE_NONE = "Nothing left to do for this photo";
  /// Why work is held, in the card's warning section.
  const WHY = { health: "Waiting: the computer is busy", place: "Waiting: photos on screen go first", timeout: "Drawing timed out" };

  let token = 0; // the hover in force: an answer that comes back after the pointer moved on is dropped

  /// The model entries for an answer `{ items: [{ kind, state }], held }` about `path`.
  function entriesFor(path, answer) {
    const items = (answer && answer.items) || [];
    const late = !!answer && answer.held === "timeout"; // its draw was given up on (#1165): said with or without other work left
    const out = [{ id: `pp:${path}:title`, kind: "task", text: items.length || late ? TITLE : TITLE_NONE, state: "running", photo: path }];
    for (const it of items) {
      out.push({ id: `pp:${path}:${it.kind}`, kind: "step", text: LABELS[it.kind] || it.kind, state: it.state === "running" ? "running" : "waiting", photo: path });
    }
    if ((items.length || late) && answer && WHY[answer.held]) out.push({ id: `pp:${path}:held`, kind: "warning", text: WHY[answer.held], state: "running", photo: path });
    return out;
  }

  async function enter(hit) {
    const path = hit.dataset.path;
    if (!path) return;
    const mine = ++token;
    StatusModel.sync(OWNER, entriesFor(path, null)); // the title at once; the rows when the answer is here
    StatusCard.hover(path, hit);
    let answer = null;
    try {
      answer = await Bus.request("photo.pending.list", { path });
    } catch (e) {
      answer = null; // it could not be asked: the card says nothing is left rather than guess
    }
    if (mine !== token) return;
    StatusModel.sync(OWNER, entriesFor(path, answer));
  }

  function leave() {
    token++;
    StatusModel.sync(OWNER, []);
    StatusCard.hoverEnd();
  }

  /// A tile that carries the dot carries its hover target too (a small transparent element over the dot); a tile that does not, has none.
  function syncHit(host, path) {
    const on = host.classList.contains("standin");
    let hit = host.querySelector(":scope > .standin-hit");
    if (on && !hit) {
      hit = document.createElement("span");
      hit.className = "standin-hit";
      host.appendChild(hit);
    } else if (!on && hit) {
      if (StatusCard.photoState().path === hit.dataset.path) leave();
      hit.remove();
      hit = null;
    }
    if (hit && path) hit.dataset.path = path;
  }

  document.addEventListener("mouseover", (e) => {
    const hit = e.target && e.target.closest ? e.target.closest(".standin-hit") : null;
    if (hit && StatusCard.photoState().path !== hit.dataset.path) enter(hit);
  });
  document.addEventListener("mouseout", (e) => {
    const hit = e.target && e.target.closest ? e.target.closest(".standin-hit") : null;
    if (hit && !(e.relatedTarget && hit.contains(e.relatedTarget))) leave();
  });

  return { syncHit, enter, leave, entriesFor, labels: () => ({ ...LABELS }), OWNER };
})();
