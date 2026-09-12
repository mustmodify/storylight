// The <dev> tab (#490): a read-only look at the dev store the building sessions
// share — todos (with their history: done and dropped stay), claims, status
// posts, build leases and schema numbers. It exists so JW can come back after a
// stretch of unattended work and review what happened.
//
// Shown only in dev mode (Settings > Advanced). Nothing here writes: the data
// is changed through the dev tools. Every field is written by an agent or
// pasted from markdown, so it is DATA: it reaches the page through esc() or
// textContent, never as markup.
//
// The fetch happens when the tab is shown, on Refresh, and when the filter or
// search changes — never while the tab is hidden. A reply that arrives after a
// newer request was made is dropped, so a slow old read can't overwrite a new one.

const devBoard = {
  status: "active", // the todo filter, in todo_list's words
  priority: "any", // the priority filter: any, critical, high, med, low, unset
  query: "",
  gen: 0, // the newest request; older replies are ignored
  data: null, // the last good reply
  timer: null, // the search box's debounce
};

const DEV_CHIPS = ["active", "open", "claimed", "done", "dropped", "all"];
const DEV_PRIO_CHIPS = ["any", "critical", "high", "med", "low", "unset"];

/// Show the tab in dev mode, hide it otherwise (and leave it if you are on it).
function applyDevMode(on) {
  if (window.Bus && Bus.timing) Bus.timing.on = !!on;
  const tab = $("tab-dev");
  if (tab) tab.hidden = !on;
  if (!on && activeViewName() === "dev") showHome();
}

/// Ask the backend whether dev mode is on, and show or hide the tab. Never
/// fetches the board: that waits until the tab is looked at.
async function refreshDevTab() {
  try {
    const v = await invoke("dev_settings_get");
    applyDevMode(!!(v && v.settings && v.settings.dev_mode));
  } catch (_) {
    // No settings, no tab.
  }
}

function devBoardError(msg) {
  const el = document.querySelector("#view-dev [data-error]");
  if (!el) return;
  el.hidden = !msg;
  el.textContent = msg ? `Could not read the dev store: ${msg}` : "";
}

/// Fetch and draw. Does nothing unless the dev tab is the one showing.
async function devBoardRefresh() {
  if (activeViewName() !== "dev") return;
  const mine = ++devBoard.gen;
  let data;
  try {
    data = await invoke("dev_overview", { status: devBoard.status, query: devBoard.query, priority: devBoard.priority });
  } catch (e) {
    if (mine !== devBoard.gen) return;
    devBoardError(String(e)); // the last good rows stay on screen
    return;
  }
  if (mine !== devBoard.gen) return;
  devBoard.data = data;
  devBoardError(null);
  renderDevBoard();
}

function devChipCount(counts, chip) {
  if (!counts) return null;
  if (chip === "active") return (counts.open || 0) + (counts.claimed || 0);
  if (chip === "all") return (counts.open || 0) + (counts.claimed || 0) + (counts.done || 0) + (counts.dropped || 0);
  return counts[chip] || 0;
}

function renderDevChips() {
  const host = document.querySelector("#view-dev [data-chips]");
  if (!host) return;
  const counts = devBoard.data && devBoard.data.counts;
  host.innerHTML = DEV_CHIPS.map((c) => {
    const n = devChipCount(counts, c);
    return `<button type="button" class="dev-chip${c === devBoard.status ? " on" : ""}" data-chip="${c}">${c}${n == null ? "" : ` <span>${Number(n)}</span>`}</button>`;
  }).join("");
  host.querySelectorAll("[data-chip]").forEach((b) => {
    b.onclick = () => {
      devBoard.status = b.dataset.chip;
      renderDevChips();
      devBoardRefresh();
    };
  });
}

function renderDevPrioChips() {
  const host = document.querySelector("#view-dev [data-prio-chips]");
  if (!host) return;
  const counts = devBoard.data && devBoard.data.priority_counts;
  const total = counts ? Object.values(counts).reduce((a, n) => a + (Number(n) || 0), 0) : null;
  host.innerHTML = DEV_PRIO_CHIPS.map((c) => {
    const n = !counts ? null : c === "any" ? total : counts[c] || 0;
    return `<button type="button" class="dev-chip${c === devBoard.priority ? " on" : ""}" data-prio="${c}">${c}${n == null ? "" : ` <span>${Number(n)}</span>`}</button>`;
  }).join("");
  host.querySelectorAll("[data-prio]").forEach((b) => {
    b.onclick = () => {
      devBoard.priority = b.dataset.prio;
      renderDevPrioChips();
      devBoardRefresh();
    };
  });
}

function devSection(title, count, body) {
  return `<section class="dev-block"><h3>${esc(title)} <span>${Number(count)}</span></h3>${body}</section>`;
}

function renderDevBoard() {
  renderDevChips();
  renderDevPrioChips();
  const d = devBoard.data;
  const body = document.querySelector("#view-dev [data-body]");
  const store = document.querySelector("#view-dev [data-store]");
  if (!d || !body) return;
  if (store) store.textContent = d.store ? `Store: ${d.store}` : "";

  const posts = (d.status || [])
    .map((p) => `<li data-post><span class="dev-agent">${esc(p.agent)}</span> <small>${esc(p.at)}</small><div>${esc(p.text)}</div></li>`)
    .join("");
  const todos = (d.todos || [])
    .map(
      (t) => `<details class="dev-todo" data-todo="${Number(t.id)}">
        <summary><span class="dev-st">${esc(t.status)}</span>${t.priority ? `<span class="dev-prio dev-prio-${esc(t.priority)}">${esc(t.priority)}</span>` : ""} #${Number(t.id)} ${esc(t.title)}
          <small>${esc(t.section)}</small></summary>
        <pre>${esc(t.text)}</pre></details>`
    )
    .join("");
  const leases = (d.leases || [])
    .map(
      (l) => `<tr data-lease="${Number(l.id)}"><td>${Number(l.id)}</td><td>${esc(l.agent)}</td>
        <td>${esc(l.state)}${l.lapsed ? " <em>(lapsed: past its estimate)</em>" : ""}</td>
        <td>${esc(l.at)}</td><td>${esc(l.command)}</td><td>${esc(l.worktree)}</td></tr>`
    )
    .join("");
  const claims = (d.claims || [])
    .map(
      (c) => `<tr data-claim="${Number(c.id)}"><td>${Number(c.id)}</td><td>#${Number(c.todo_id)} ${esc(c.title)}</td>
        <td>${esc(c.agent)}</td><td>${esc(c.state)}</td><td>${esc(c.branch)}</td><td>${esc(c.at)}</td></tr>`
    )
    .join("");
  const schema = (d.schema_claims || [])
    .map(
      (s) => `<tr data-schema="${Number(s.number)}"><td>v${Number(s.number)}</td><td>${esc(s.agent)}</td>
        <td>${s.todo_id == null ? "-" : `#${Number(s.todo_id)}`}</td><td>${esc(s.state)}</td><td>${esc(s.at)}</td></tr>`
    )
    .join("");

  const sections = (d.sections || [])
    .map((x) => `<details class="dev-todo" data-section="${esc(x.name)}"><summary>${esc(x.name)}</summary><pre>${esc(x.note)}</pre></details>`)
    .join("");

  body.innerHTML =
    devSection("Status updates", (d.status || []).length, `<ul class="dev-posts">${posts}</ul>`) +
    devSection(`Todos (${devBoard.status})`, (d.todos || []).length, todos || `<p class="dev-empty">None.</p>`) +
    devSection(
      `Build leases (${Number(d.max_builds)} at once)`,
      (d.leases || []).length,
      `<table><tr><th>#</th><th>Agent</th><th>State</th><th>Since</th><th>Command</th><th>Worktree</th></tr>${leases}</table>`
    ) +
    devSection(
      "Claims",
      (d.claims || []).length,
      `<table><tr><th>#</th><th>Todo</th><th>Agent</th><th>State</th><th>Branch</th><th>Since</th></tr>${claims}</table>`
    ) +
    devSection("Section notes", (d.sections || []).length, sections || `<p class="dev-empty">None.</p>`) +
    devSection(
      `Schema numbers (app is at v${Number(d.schema_version)})`,
      (d.schema_claims || []).length,
      `<table><tr><th>Number</th><th>Agent</th><th>Todo</th><th>State</th><th>Claimed</th></tr>${schema}</table>`
    );
}

(function wireDevBoard() {
  const view = $("view-dev");
  if (!view) return;
  const q = view.querySelector("[data-q]");
  if (q) {
    q.addEventListener("input", () => {
      clearTimeout(devBoard.timer);
      devBoard.timer = setTimeout(() => {
        devBoard.query = q.value.trim();
        devBoardRefresh();
      }, 250);
    });
  }
  const refresh = view.querySelector("[data-refresh]");
  if (refresh) refresh.onclick = () => devBoardRefresh();
  renderDevChips();
  renderDevPrioChips();
  refreshDevTab();
})();
