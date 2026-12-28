// The download card (#1169, STYLE.md "A tool that needs a download"): one piece, used by every tool that cannot work until something has been
// downloaded. It says what it is and how big BEFORE the press, one press starts it with no second question, it shows the progress with Cancel,
// and a failure or refusal with Try again. When the files land the card goes and the tool is ready.
//
// A tool places `downloadCardHtml(key, ids, opts)` in its panel; `paintDownloadCards` draws every card on the page from `maskModels`
// (models.list), which carries each download's running task, bytes done and last failure, so the card is right whoever started it.
// opts.when "missing" (default): shown whenever one of `ids` is missing. "active": only while one is downloading or has failed. "page": a
// row of Settings > Downloads (#1194): no title, and "Installed" once it is here.

const DL_WORDS = {
  need: (name) => `${name} needs a one-time download`,
  button: (mb) => `Download (${mb} MB)`,
  progress: (done, mb) => `${done} of ${mb} MB`,
  cancel: "Cancel",
  retry: "Try again",
  get: "Download", // a row of Settings > Downloads shows the size beside it
  installed: "Installed",
  all: (mb) => `Download all (${mb} MB)`,
  ran: (got, failed) => `${got} downloaded, ${failed} failed.`,
};
/// Settings > Downloads: each model's name and what it does, in the page's words. One not listed shows its id and the registry's `what`.
const DL_ROWS = {
  face: ["Faces", "Finds faces; needed for the eyes-open check."],
  person: ["People and objects", "Subject tags."],
  regions: ["Sky, plants and ground", "AI masks and Auto Texture."],
  subject: ["Subject", "The mask of the main thing in the photo."],
  describe: ["Words", "Tags like waterfall and sunset, and search by any words."],
  remove: ["Remove", "Paints out a spot, a wire or a stray mark."],
  denoise: ["Trained denoise", "Cleans the noise of a raw photo."],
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
  if (card.dataset.dlWhen === "page" && maskModels[ids[0]] && maskModels[ids[0]].installed) return { installed: true };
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
      : s.installed
        ? `<div class="dl-done">${DL_WORDS.installed}</div>`
        : (card.dataset.dlWhen === "page" ? "" : `<div class="dl-title">${esc(DL_WORDS.need(s.name))}</div>`) +
        (s.running.length
          ? `<progress max="${s.mb}" value="${s.done}"></progress><div class="dl-line"><span>${DL_WORDS.progress(s.done, s.mb)}</span><button class="btn small dl-cancel">${DL_WORDS.cancel}</button></div>`
          : (s.why ? `<div class="dl-why">${esc(s.why)}</div>` : "") +
            `<button class="btn primary dl-go">${s.why ? DL_WORDS.retry : card.dataset.dlWhen === "page" ? DL_WORDS.get : DL_WORDS.button(s.mb)}</button>`);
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
  if (!s || !s.running) return;
  downloadAll.on = false; // a Cancel also ends a Download all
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
  paintDownloadsPage();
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

// ------------------------------------------------------------------ Settings > Downloads (#1194)
// One row per entry of models.list, each row a download card, so a download started by a tool shows here and the other way round.

/// The rows (made again only when the list of models changes) and the Download all button.
function paintDownloadsPage() {
  const list = $("downloads-list");
  if (!list || !maskModels) return;
  const models = Object.values(maskModels);
  const key = models.map((m) => m.id).join();
  if (list.dataset.models !== key) {
    list.dataset.models = key;
    list.innerHTML = models
      .map((m) => {
        const [name, line] = DL_ROWS[m.id] || [m.id, m.what || ""];
        return `<div class="dl-row"><div class="dl-about"><div class="dl-title">${esc(name)}</div><small>${esc(line)}</small></div><span class="dl-size">${dlMb(m.bytes)} MB</span>` +
          `${downloadCardHtml(`page-${m.id}`, [m.id], { name, when: "page" })}</div>`;
      })
      .join("");
  }
  const missing = models.filter((m) => !m.installed);
  const all = $("dl-all");
  all.hidden = !missing.length;
  all.disabled = !!downloadAll.on;
  all.textContent = DL_WORDS.all(dlMb(missing.reduce((n, m) => n + m.bytes, 0)));
}

/// Download all: what is missing, one after the other, carrying on past a failure (each row says its own). The line under the button then says how
/// many came in and how many failed. A Cancel on the running row ends it.
async function downloadAll() {
  if (downloadAll.on || !maskModels) return;
  downloadAll.on = true;
  $("dl-ran").textContent = "";
  let got = 0, failed = 0;
  try {
    for (const id of Object.values(maskModels).filter((m) => !m.installed).map((m) => m.id)) {
      if (!downloadAll.on) break;
      if (!maskModels[id] || maskModels[id].installed) continue;
      delete downloadState.refused[`page-${id}`];
      try {
        if (maskModels[id].task == null) await Bus.request("models.download.run", { id });
      } catch (err) {
        downloadState.refused[`page-${id}`] = String((err && err.message) || err);
        failed++;
        await refreshDownloads();
        continue;
      }
      await refreshDownloads();
      while (maskModels[id] && maskModels[id].task != null) await new Promise((r) => setTimeout(r, DL_POLL_MS)); // (refreshDownloads keeps reading)
      if (maskModels[id] && maskModels[id].installed) got++;
      else if (maskModels[id] && maskModels[id].error) failed++;
    }
  } finally {
    downloadAll.on = false;
    $("dl-ran").textContent = got || failed ? DL_WORDS.ran(got, failed) : "";
    paintDownloadsPage();
  }
}

$("dl-all").onclick = () => downloadAll();
// the list is read when the page is shown: what was downloaded or removed outside this page shows
SL.render((next, prev) => {
  if ((next.view.settings !== prev.view.settings || next.view.screen !== prev.view.screen) && next.view.screen === "settings" && next.view.settings.section === "downloads") refreshDownloads();
});
