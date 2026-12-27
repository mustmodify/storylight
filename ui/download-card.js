// The download card (#1169, STYLE.md "A tool that needs a download"): one piece, used by every tool that cannot work until something has been
// downloaded. It says what it is and how big BEFORE the press, one press starts it with no second question, it shows the progress with Cancel,
// and a failure or refusal with Try again. When the files land the card goes and the tool is ready.
//
// A tool places `downloadCardHtml(key, ids, opts)` in its panel; `paintDownloadCards` draws every card on the page from `maskModels`
// (models.list), which carries each download's running task, bytes done and last failure, so the card is right whoever started it.
// opts.when "missing" (default): shown whenever one of `ids` is missing. "active": only while one is downloading or has failed.

const DL_WORDS = {
  need: (name) => `${name} needs a one-time download`,
  button: (mb) => `Download (${mb} MB)`,
  progress: (done, mb) => `${done} of ${mb} MB`,
  cancel: "Cancel",
  retry: "Try again",
};
const DL_POLL_MS = 500; // while something is downloading

const dlMb = (bytes) => Math.round(bytes / 1e6);

/// What the person asked for on each card, so Try again can ask again, and why a press was refused. Held on the function that reads it.
downloadState.asked = {}; // key -> { name, ids, again }
downloadState.refused = {}; // key -> words

function downloadCardHtml(key, ids, opts) {
  const o = opts || {};
  return `<div class="dl-card" data-dl-card="${key}" data-dl-ids="${ids.join(" ")}" data-dl-name="${esc(o.name || "")}" data-dl-when="${o.when || "missing"}" hidden></div>`;
}

/// What a card shows now, or null for nothing.
function downloadState(card) {
  if (typeof maskModels === "undefined" || !maskModels || card.dataset.dlOff) return null;
  const key = card.dataset.dlCard;
  const asked = downloadState.asked[key];
  const ids = card.dataset.dlIds.split(" ");
  let missing = ids.map((id) => maskModels[id]).filter((m) => m && !m.installed);
  if (card.dataset.dlWhen === "active") missing = missing.filter((m) => m.task != null || m.error || (asked && asked.ids.includes(m.id)));
  if (!missing.length) return null;
  const running = missing.filter((m) => m.task != null);
  const why = downloadState.refused[key] || (running.length ? "" : (missing.find((m) => m.error) || {}).error || "");
  if (card.dataset.dlWhen === "active" && !running.length && !why) return null;
  return {
    name: (asked && asked.name) || card.dataset.dlName,
    missing,
    running,
    why,
    mb: dlMb(missing.reduce((n, m) => n + m.bytes, 0)),
    done: dlMb(running.reduce((n, m) => n + (m.done || 0), 0)),
  };
}

function paintDownloadCards() {
  for (const card of document.querySelectorAll("[data-dl-card]")) {
    const s = downloadState(card);
    const html = !s
      ? ""
      : `<div class="dl-title">${esc(DL_WORDS.need(s.name))}</div>` +
        (s.running.length
          ? `<progress max="${s.mb}" value="${s.done}"></progress><div class="dl-line"><span>${DL_WORDS.progress(s.done, s.mb)}</span><button class="btn small dl-cancel">${DL_WORDS.cancel}</button></div>`
          : (s.why ? `<div class="dl-why">${esc(s.why)}</div>` : "") +
            `<button class="btn primary dl-go">${s.why ? DL_WORDS.retry : DL_WORDS.button(s.mb)}</button>`);
    card.hidden = !s;
    if (card.dataset.dlDrawn === html) continue;
    card.dataset.dlDrawn = html;
    card.innerHTML = html;
    const go = card.querySelector(".dl-go");
    if (go) go.onclick = () => startDownload(card);
    const stop = card.querySelector(".dl-cancel");
    if (stop) stop.onclick = () => cancelDownload(card);
  }
}

/// The press, and Try again: what was asked for is asked again (the backend downloads what it needs and carries on); else the download alone.
async function startDownload(card) {
  const key = card.dataset.dlCard;
  delete downloadState.refused[key];
  const asked = downloadState.asked[key];
  if (asked && asked.again) {
    await asked.again();
  } else {
    for (const id of card.dataset.dlIds.split(" ")) {
      const m = maskModels && maskModels[id];
      if (!m || m.installed) continue;
      try {
        await Bus.request("models.download.run", { id });
      } catch (err) {
        downloadState.refused[key] = String((err && err.message) || err);
      }
    }
  }
  await refreshDownloads();
}

async function cancelDownload(card) {
  const s = downloadState(card);
  if (!s) return;
  delete downloadState.asked[card.dataset.dlCard];
  for (const m of s.running) {
    try {
      await Bus.request("task.cancel", { task: m.task });
    } catch (err) {
      slog(`cancel download: ${err}`, "warn");
    }
  }
  await refreshDownloads();
}

/// Read the list again, draw what depends on it, and keep reading while something is downloading.
async function refreshDownloads() {
  clearTimeout(refreshDownloads.timer);
  const was = typeof maskModels !== "undefined" && maskModels ? maskModels : {};
  await loadMaskModels();
  if (!maskModels) return;
  const landed = Object.values(maskModels).filter((m) => m.installed && was[m.id] && !was[m.id].installed);
  for (const [key, a] of Object.entries(downloadState.asked)) {
    if (a.ids.every((id) => maskModels[id] && maskModels[id].installed)) delete downloadState.asked[key];
  }
  if (landed.length) downloadLanded(landed.map((m) => m.id));
  paintDownloadCards();
  const host = $("develop-controls");
  if (host) paintAiList(host);
  if (Object.values(maskModels).some((m) => m.task != null)) refreshDownloads.timer = setTimeout(refreshDownloads, DL_POLL_MS);
}

/// The tools that were waiting are ready with no other press.
function downloadLanded(ids) {
  if (ids.includes("remove") && developTab === "remove") {
    renderRemovePanel($("develop-controls"));
    pushDevelop(); // spots already in the edit are filled now
  }
  if (ids.includes("denoise")) refreshTrained();
}

if (window.Bus) window.Bus.on("models.changed", () => refreshDownloads());
