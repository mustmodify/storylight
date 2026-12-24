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
  page: "questions", // the page showing (#759): the first of the sub-menu on entry
};

const DEV_PAGES = ["questions", "todo", "efficiency", "status", "builds", "schema"];

/// Show one page of the dev tab and mark its button.
function showDevPage(name) {
  if (!DEV_PAGES.includes(name)) return;
  devBoard.page = name;
  const view = $("view-dev");
  if (!view) return;
  view.querySelectorAll("[data-page]").forEach((p) => (p.hidden = p.dataset.page !== name));
  view.querySelectorAll("[data-devpage]").forEach((b) => b.classList.toggle("on", b.dataset.devpage === name));
}

const DEV_CHIPS = ["active", "open", "claimed", "done", "dropped", "all"];
const DEV_PRIO_CHIPS = ["any", "critical", "high", "med", "low", "unset"];

/// Show the developer's tabs (<dev> and the temporary Startup menu) in dev mode, hide them otherwise (and leave what is open).
function applyDevMode(on) {
  if (window.Bus && Bus.timing) Bus.timing.on = !!on;
  devModeOn = !!on;
  Diag.set(on); // #1099: the freeze diagnostics run in developer mode only
  refreshWindowTitle(); // the build is part of the title in developer mode
  const tab = $("tab-dev");
  if (tab) tab.hidden = !on;
  const startup = $("tab-startup");
  if (startup) startup.hidden = !on;
  if (!on && window.SLStartupPreview) SLStartupPreview.off();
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
  devEffRefresh();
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
  const page = (name) => document.querySelector(`#view-dev [data-page="${name}"]`);
  const store = document.querySelector("#view-dev [data-store]");
  if (!d || !page("questions")) return;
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

  const questions = (d.questions || [])
    .map(
      (q) => `<details class="dev-todo" data-question="${Number(q.id)}"${q.status === "open" ? " open" : ""}>
        <summary><span class="dev-st">${esc(q.status)}</span> ${Number(q.id)} <small>${esc(q.kind)}${q.todo_id == null ? "" : ` #${Number(q.todo_id)}`}</small> ${esc(q.text)}</summary>
        <pre>${esc(q.text)}${q.recommendation ? `\n\nRecommendation: ${esc(q.recommendation)}` : ""}${q.answer == null ? "" : `\n\nAnswer (${esc(q.answered_by || "-")}, ${esc(q.answered || "-")}): ${esc(q.answer)}`}\n\nAsked by ${esc(q.asked_by)}, ${esc(q.at)}</pre></details>`
    )
    .join("");

  const sections = (d.sections || [])
    .map((x) => `<details class="dev-todo" data-section="${esc(x.name)}"><summary>${esc(x.name)}</summary><pre>${esc(x.note)}</pre></details>`)
    .join("");

  // One page each (#759). Claims and section notes belong with the todos they are about.
  page("questions").innerHTML = devSection("Questions for JW", (d.questions || []).length, questions || `<p class="dev-empty">None.</p>`);
  page("todo").querySelector("[data-todo-body]").innerHTML =
    devSection(`Todos (${devBoard.status})`, (d.todos || []).length, todos || `<p class="dev-empty">None.</p>`) +
    devSection(
      "Claims",
      (d.claims || []).length,
      `<table><tr><th>#</th><th>Todo</th><th>Agent</th><th>State</th><th>Branch</th><th>Since</th></tr>${claims}</table>`
    ) +
    devSection("Section notes", (d.sections || []).length, sections || `<p class="dev-empty">None.</p>`);
  page("status").innerHTML = devSection("Status updates", (d.status || []).length, `<ul class="dev-posts">${posts}</ul>`);
  page("builds").innerHTML = devSection(
    `Build leases (${Number(d.max_builds)} at once; hold cap ${Number((d.hold_caps || {}).warm_min || 0)} min warm, ${Number((d.hold_caps || {}).cold_min || 0)} cold)`,
    (d.leases || []).length,
    `<table><tr><th>#</th><th>Agent</th><th>State</th><th>Since</th><th>Command</th><th>Worktree</th></tr>${leases}</table>`
  );
  page("schema").innerHTML = devSection(
    `Schema numbers (app is at v${Number(d.schema_version)})`,
    (d.schema_claims || []).length,
    `<table><tr><th>Number</th><th>Agent</th><th>Todo</th><th>State</th><th>Claimed</th></tr>${schema}</table>`
  );
  showDevPage(devBoard.page);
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
  view.querySelectorAll("[data-devpage]").forEach((b) => (b.onclick = () => showDevPage(b.dataset.devpage)));
  showDevPage(devBoard.page);
  renderDevChips();
  renderDevPrioChips();
  refreshDevTab();
})();


// -- Efficiency: where a command's time went (docs/design/command-timing.md 3.5) --
//
// Per span and hop: count, median, 95th percentile and worst case, from the
// timings the app writes to the dev store in dev mode. Spans are pairs of log
// events; a hop is the gap between two spans. A negative gap is shown as it is.

const devEff = { command: "", window: "today", focus: "end to end", data: null, gen: 0, filters: [] };
/// The context filters (#762 O3): the word the backend takes, and what it counts.
const DEV_EFF_FILTERS = [
  ["idle10", "First input after 10 s idle"],
  ["unfocused", "Window not focused"],
  ["task", "A background task was running"],
];
const DEV_EFF_WINDOWS = [
  ["hour", "Last hour", 3600],
  ["today", "Today", 0],
  ["week", "7 days", 7 * 86400],
  ["all", "All", -1],
];
const DEV_EFF_COLORS = ["#4f8cff", "#8a8f98", "#e5a13b", "#e5603b", "#3bb273", "#b07cff", "#2aa6a6", "#c9c34a", "#d667a8", "#6a7bd1", "#9a6b3b", "#5fae5f", "#a0a0e0", "#e08a8a"];

function devEffSince() {
  const w = DEV_EFF_WINDOWS.find((x) => x[0] === devEff.window) || DEV_EFF_WINDOWS[1];
  if (w[2] < 0) return 0;
  if (w[0] === "today") {
    const d = new Date();
    d.setHours(0, 0, 0, 0);
    return d.getTime() / 1000;
  }
  return Date.now() / 1000 - w[2];
}

async function devEffRefresh() {
  const host = document.querySelector("#view-dev [data-efficiency]");
  if (!host) return;
  const mine = ++devEff.gen;
  try {
    const data = await invoke("dev_timings", { command: devEff.command, since: devEffSince(), filters: devEff.filters });
    if (mine !== devEff.gen) return;
    devEff.data = data;
    try {
      devEff.queues = await invoke("dev_queues", { since: devEffSince() });
    } catch (e) {
      devEff.queues = null;
    }
    try {
      devEff.frames = await invoke("dev_long_frames", { since: devEffSince(), filters: devEff.filters });
    } catch (e) {
      devEff.frames = null;
    }
    try {
      devEff.inputs = await invoke("dev_inputs", { since: devEffSince(), filters: devEff.filters });
    } catch (e) {
      devEff.inputs = null;
    }
    try {
      devEff.traces = await invoke("flight_traces_list");
    } catch (e) {
      devEff.traces = null;
    }
    if (mine !== devEff.gen) return;
  } catch (e) {
    if (mine !== devEff.gen) return;
    host.innerHTML = `<section class="dev-section"><h3>Efficiency</h3><p class="dev-empty">Could not read the timings: ${esc(String(e))}</p></section>`;
    return;
  }
  renderDevEff();
}

/// "Count only ..." (#762 O3): every number on this page can be narrowed to the measurements taken in a context. They add up.
function renderDevFilters() {
  return `<section class="dev-section" data-eff-filters><h3>Count only <small>every number below, for the measurements taken when ...</small></h3><div class="dev-toolbar">${DEV_EFF_FILTERS.map(
    ([word, label]) => `<label><input type="checkbox" data-eff-filter="${word}"${devEff.filters.includes(word) ? " checked" : ""}> ${esc(label)}</label>`
  ).join(" ")}</div></section>`;
}

/// "Slow inputs" (#762 O2b): the headline is how many key presses and clicks took over 200 ms to reach the next paint (web.dev's
/// INP: good up to 200, poor over 500), then the slowest few with where the time went. The browser reports interactions over 16 ms.
function renderDevInputs() {
  const n = devEff.inputs;
  if (!n) return "";
  const perHour = n.per_hour_over_200 == null ? "" : `, ${devMs(n.per_hour_over_200)} an hour`;
  const head = `<p data-inputs-headline><strong>${Number(n.over_200_ms)}</strong> key presses or clicks took over 200 ms to reach the next paint${perHour}; <strong>${Number(n.over_500_ms)}</strong> took over 500 ms (poor). Worst ${devMs(n.worst_ms)} ms.</p>`;
  const when = (at) => new Date(at * 1000).toLocaleTimeString();
  const list = n.count
    ? `<table data-inputs-list><tr><th>Slowest inputs</th><th>Input</th><th>Waited before the handler (ms)</th><th>Handlers (ms)</th><th>To the next paint (ms)</th></tr>${(n.rows || [])
        .slice(0, 5)
        .map((x) => `<tr data-input><td>${esc(when(x.at))}</td><td>${esc(x.kind)}</td><td>${devMs(x.delay_ms)}</td><td>${devMs(x.processing_ms)}</td><td>${devMs(x.duration_ms)}</td></tr>`)
        .join("")}</table>`
    : `<p class="dev-empty" data-inputs-empty>No input was slow to answer in this window.</p>`;
  return `<section class="dev-section" data-inputs-section><h3>Slow inputs <small>how long a key press or click took to show</small></h3>${head}${list}</section>`;
}

/// "Long frames" (#762): the frames the page took over 50 ms to produce, by the script that held them up, then the worst few with
/// the browser's own list of scripts.
function renderDevLongFrames() {
  const f = devEff.frames;
  if (!f) return "";
  const when = (at) => new Date(at * 1000).toLocaleTimeString();
  const body = f.count
    ? `<table data-frame-culprits><tr><th>Held up most by</th><th>Frames</th><th>Total (ms)</th><th>Worst (ms)</th></tr>${(f.by_culprit || [])
        .slice(0, 8)
        .map((c) => `<tr data-culprit="${esc(c.culprit)}"><td>${esc(c.culprit)}</td><td>${Number(c.count)}</td><td>${devMs(c.total_ms)}</td><td>${devMs(c.worst_ms)}</td></tr>`)
        .join("")}</table>
      <table data-frame-list><tr><th>Worst frames</th><th>Took (ms)</th><th>Blocked input (ms)</th><th>Rendering (ms)</th><th>Scripts, longest first</th></tr>${(f.frames || [])
        .slice(0, 10)
        .map(
          (x) => `<tr data-frame><td>${esc(when(x.at))}</td><td>${devMs(x.duration_ms)}</td><td>${devMs(x.blocking_ms)}</td><td>${devMs(x.render_ms)}</td><td>${esc(
            (x.scripts || []).map((s) => `${s.fn || s.invoker || "(anonymous)"} ${devMs(s.ms)} ms${s.forced_ms > 0 ? ` (forced layout ${devMs(s.forced_ms)} ms)` : ""}`).join("; ") || x.culprit
          )}</td></tr>`
        )
        .join("")}</table>`
    : `<p class="dev-empty" data-frames-empty>No frame took over 50 ms in this window.</p>`;
  return `<section class="dev-section" data-frames-section><h3>Long frames <small>${Number(f.count)} over 50 ms, worst ${devMs(f.worst_ms)} ms: the page was busy and could not draw</small></h3>${body}</section>`;
}

/// "Traces" (#763): the timeline files the flight recorder wrote when something was slow, newest first, each opening in the file
/// manager (drop it on ui.perfetto.dev to see what ran in those seconds), and a button to write one now.
function renderDevTraces() {
  const t = devEff.traces;
  if (!t) return "";
  const when = (at) => new Date(at * 1000).toLocaleTimeString();
  const kb = (b) => (b >= 1048576 ? `${(b / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(b / 1024))} KB`);
  const rows = (t.traces || [])
    .map((x) => `<tr data-trace="${esc(x.name)}"><td>${esc(when(x.at))}</td><td>${esc(x.reason || "")}</td><td>${kb(x.bytes)}</td><td><button type="button" class="icon-btn" data-trace-show="${esc(x.path)}">Show file</button></td></tr>`)
    .join("");
  const body = (t.traces || []).length
    ? `<table data-trace-list><tr><th>When</th><th>Why</th><th>Size</th><th></th></tr>${rows}</table>`
    : `<p class="dev-empty" data-traces-empty>${t.on ? "Nothing was slow enough to write a trace yet." : "The flight recorder is off."}</p>`;
  return `<section class="dev-section" data-traces-section><h3>Traces <small>what ran around a slow moment: a command over 500 ms or a frame over 250 ms writes one; open a file at ui.perfetto.dev</small></h3>
    <div class="dev-toolbar"><button type="button" class="icon-btn" data-trace-now>Write a trace now</button><span data-trace-note class="dev-store">${esc(devEff.traceNote || "")}</span></div>${body}</section>`;
}

/// A queue's name for people: the bus's own line, or one request lane's (#765).
function devQueueLabel(name) {
  if (name === "dispatcher") return "Announcements waiting to be delivered (the bus)";
  if (name === "window bridge") return "Messages waiting to be sent to the window";
  if (name === "catalog writer") return "Commands waiting for the catalog's one writer";
  if (name.startsWith("throttle:")) return `Background jobs held back at red (${name.slice(9)})`;
  if (name.startsWith("lane:")) return `Requests waiting for ${name.slice(5)}`;
  return name;
}

/// "Waiting in line": for each queue, how many messages were waiting at the worst moment of each health tick. A bar is one tick,
/// its height the most waiting then; no bar means nothing was waiting.
function renderDevQueues() {
  const q = devEff.queues;
  if (!q) return "";
  const list = q.queues || [];
  const body = list.length
    ? `<table data-queue-table><tr><th>Queue</th><th>Waiting now</th><th>Most at once</th></tr>${list
        .map((x) => {
          // Work held back at red is held by the machine: say what it is now, in the shared words (#802). Nothing when it is healthy.
          const now = x.name.startsWith("throttle:") && Number(x.last_depth) > 0 && typeof machineWaitLine === "function" ? machineWaitLine() : "";
          const machine = now ? `<br><small data-role="queue-wait">${esc(now)}</small>` : "";
          return `<tr data-queue="${esc(x.name)}"><td>${esc(devQueueLabel(x.name))}${machine}</td><td>${Number(x.last_depth)}</td><td>${Number(x.max_peak)}</td></tr>`;
        })
        .join("")}</table>
      <div class="dev-eff-graphs">${list
        .slice(0, 6)
        .map(
          (x, i) =>
            `<figure><canvas data-queue-graph="${i}" width="560" height="70" aria-label="${esc(devQueueLabel(x.name))}"></canvas>
            <figcaption>Each bar is one check (every second and a half): its height is the most messages waiting at any moment since the last check. No bar means nothing was waiting.</figcaption></figure>`
        )
        .join("")}</div>`
    : `<p class="dev-empty" data-queue-empty>Nothing has had to wait in line in this window.</p>`;
  return `<section class="dev-section" data-queue-section><h3>Waiting in line <small>how many messages were queued up, at the worst moment of each second and a half</small></h3>${body}</section>`;
}

function drawDevQueues(host) {
  const list = (devEff.queues && devEff.queues.queues) || [];
  list.slice(0, 6).forEach((x, i) => {
    const cv = host.querySelector(`[data-queue-graph="${i}"]`);
    if (!cv) return;
    const ctx = cv.getContext("2d");
    const fg = devEffAxes(ctx, cv.width, cv.height, `${devQueueLabel(x.name)}: most waiting at once ${x.max_peak}`);
    const t0 = x.series[0][0];
    const t1 = x.series[x.series.length - 1][0];
    const X = (t) => 8 + ((t - t0) / Math.max(t1 - t0, 1e-6)) * (cv.width - 16);
    ctx.fillStyle = "#e5a13b";
    for (const [t, peak] of x.series) {
      const h = (peak / Math.max(x.max_peak, 1)) * (cv.height - 24);
      ctx.fillRect(X(t) - 1, cv.height - 4 - h, 2, h);
    }
    ctx.fillStyle = fg;
  });
}

/// The five slowest requests in the window, with the line each waited in and how many were ahead of it (#765).
function devSlowest(d) {
  const e2e = (r) => r.values["end to end"];
  const top = d.requests.filter((r) => e2e(r) != null).sort((a, b) => e2e(b) - e2e(a)).slice(0, 5);
  if (!top.length) return `<tr><td colspan="3" class="dev-empty">None yet.</td></tr>`;
  return top
    .map((r) => {
      const place = r.lane == null || r.ahead == null ? "-" : `${esc(devQueueLabel(r.lane))}: ${r.ahead === 0 ? "first in line" : `${r.ahead + 1}${["th", "st", "nd", "rd"][(r.ahead + 1) % 100 > 10 && (r.ahead + 1) % 100 < 14 ? 0 : (r.ahead + 1) % 10 < 4 ? (r.ahead + 1) % 10 : 0]} in line`}`;
      // ...and, when the machine was what held it up while it ran, the same words as everywhere else (#802).
      const why = typeof machineWaitHistory !== "undefined" && r.initiated_at != null ? machineWaitHistory.during(r.initiated_at, r.initiated_at + e2e(r) / 1000) : "";
      const machine = why ? `<br><small data-role="slow-wait">${esc(why)}</small>` : "";
      return `<tr data-slow="${esc(r.id)}"><td>${esc(r.command)}</td><td>${devMs(e2e(r))}</td><td>${place}${machine}</td></tr>`;
    })
    .join("");
}

const devMs = (v) => (v == null ? "-" : Math.abs(v) >= 100 ? v.toFixed(0) : v.toFixed(1));

function renderDevEff() {
  const host = document.querySelector("#view-dev [data-efficiency]");
  const d = devEff.data;
  if (!host || !d) return;
  const opts = (items, cur) => items.map(([v, l]) => `<option value="${esc(v)}"${v === cur ? " selected" : ""}>${esc(l)}</option>`).join("");
  const rows = d.rows
    .map(
      (r) => `<tr data-row="${esc(r.name)}" class="dev-eff-${esc(r.kind)}"><td>${r.kind === "hop" ? "&nbsp;&nbsp;hop: " : ""}${esc(r.name)}</td>
        <td>${Number(r.count)}</td><td>${devMs(r.median_ms)}</td><td>${devMs(r.p95_ms)}</td><td>${devMs(r.max_ms)}</td></tr>`
    )
    .join("");
  host.innerHTML = `${renderDevFilters()}${renderDevTraces()}${renderDevInputs()}${renderDevLongFrames()}${renderDevQueues()}<section class="dev-section" data-eff-section><h3>Efficiency <small>${Number(d.count)} requests</small></h3>
    <div class="dev-toolbar">
      <select data-eff-command aria-label="Command">${opts([["", "All commands"], ...d.commands.map((c) => [c, c])], devEff.command)}</select>
      <select data-eff-window aria-label="Window">${opts(DEV_EFF_WINDOWS.map((w) => [w[0], w[1]]), devEff.window)}</select>
      <select data-eff-focus aria-label="Span, hop or end to end">${opts(d.rows.map((r) => [r.name, r.name]), devEff.focus)}</select>
      <button type="button" class="icon-btn" data-eff-export>Export CSV</button>
      <button type="button" class="icon-btn" data-eff-clear>Clear timings</button>
      <span data-eff-note class="dev-store"></span>
    </div>
    <table data-eff-slow><tr><th>Slowest requests</th><th>End to end (ms)</th><th>Waited in line</th></tr>${devSlowest(d)}</table>
    <table data-eff-table><tr><th>Span or hop (ms)</th><th>Count</th><th>Median</th><th>95th</th><th>Worst</th></tr>${rows}</table>
    <p class="dev-empty" data-eff-empty ${d.count ? "hidden" : ""}>No timings yet. Turn on dev mode, use the app, then Refresh.</p>
    <div class="dev-eff-graphs">
      <figure><canvas data-eff-timeline width="560" height="160" aria-label="Timeline"></canvas>
        <figcaption data-eff-caption="timeline">Each dot is one request. Left to right is when it began; height is how long the chosen step took (higher means slower). Red dots are requests that failed.</figcaption></figure>
      <figure><canvas data-eff-dist width="560" height="160" aria-label="Distribution"></canvas>
        <figcaption data-eff-caption="dist">How the requests spread over time taken. Each bar counts the requests that fell in one bucket (labelled in ms or s along the bottom); a taller bar means more of them. Green line: the median, a typical request. Orange: the 95th, which 1 request in 20 is slower than. Red: the worst.</figcaption></figure>
      <figure><canvas data-eff-stack width="560" height="220" aria-label="Where the time went, newest requests"></canvas>
        <figcaption data-eff-caption="stack">Each bar is one of the newest 24 requests, newest at the bottom. Its coloured pieces are the steps the time went in, in order, left to right; a longer bar is a slower request. The key names every colour.</figcaption>
        <ul class="dev-key" data-eff-key>${devEffKey(d)}</ul></figure>
    </div></section>`;
  const q = (s) => host.querySelector(s);
  host.querySelectorAll("[data-eff-filter]").forEach((box) => {
    box.onchange = () => {
      const word = box.dataset.effFilter;
      devEff.filters = box.checked ? [...devEff.filters.filter((w) => w !== word), word] : devEff.filters.filter((w) => w !== word);
      devEffRefresh();
    };
  });
  host.querySelectorAll("[data-trace-show]").forEach((b) => {
    b.onclick = () => invoke("ingest_reveal", { path: b.dataset.traceShow }).catch(() => {});
  });
  const traceNow = q("[data-trace-now]");
  if (traceNow) {
    traceNow.onclick = async () => {
      try {
        const r = await Bus.request("trace.run", { reveal: false }); // the command row; this tab has its own Show file
        devEff.traceNote = `Wrote ${r.name}`; // kept across the redraw the refresh makes
        devEffRefresh();
      } catch (e) {
        devEff.traceNote = String(e);
        q("[data-trace-note]").textContent = devEff.traceNote;
      }
    };
  }
  q("[data-eff-command]").onchange = (e) => ((devEff.command = e.target.value), devEffRefresh());
  q("[data-eff-window]").onchange = (e) => ((devEff.window = e.target.value), devEffRefresh());
  q("[data-eff-focus]").onchange = (e) => ((devEff.focus = e.target.value), renderDevEff());
  q("[data-eff-export]").onclick = async () => {
    try {
      q("[data-eff-note]").textContent = `Wrote ${await invoke("dev_timings_export", { command: devEff.command, since: devEffSince() })}`;
    } catch (e) {
      q("[data-eff-note]").textContent = String(e);
    }
  };
  q("[data-eff-clear]").onclick = async () => {
    try {
      await invoke("dev_timings_clear");
    } catch (e) {
      q("[data-eff-note]").textContent = String(e);
      return;
    }
    devEffRefresh();
  };
  drawDevQueues(host);
  drawDevEffTimeline(q("[data-eff-timeline]"), d);
  drawDevEffDistribution(q("[data-eff-dist]"), d);
  drawDevEffStack(q("[data-eff-stack]"), d);
}

/// The colour of each step in the "where the time went" chart, in the order it draws them (spans, and hops between them).
function devEffKey(d) {
  return d.rows
    .filter((r) => r.kind !== "end_to_end")
    .map((r, k) => `<li data-key="${esc(r.name)}"><i style="background:${DEV_EFF_COLORS[k % DEV_EFF_COLORS.length]}"></i>${r.kind === "hop" ? "hop: " : ""}${esc(r.name)}</li>`)
    .join("");
}

function devEffAxes(ctx, w, h, title) {
  const fg = getComputedStyle(document.documentElement).getPropertyValue("--fg").trim() || "#ccc";
  ctx.clearRect(0, 0, w, h);
  ctx.fillStyle = fg;
  ctx.globalAlpha = 0.6;
  ctx.font = "11px sans-serif";
  ctx.fillText(title, 6, 12);
  ctx.globalAlpha = 1;
  return fg;
}

/// x = when the command began, y = the chosen span's ms, one dot per request, failures red.
function drawDevEffTimeline(cv, d) {
  const ctx = cv.getContext("2d");
  const fg = devEffAxes(ctx, cv.width, cv.height, `${devEff.focus} over time (ms)`);
  const pts = d.requests.filter((r) => r.values[devEff.focus] != null);
  if (!pts.length) return;
  const t0 = pts[0].initiated_at;
  const t1 = pts[pts.length - 1].initiated_at;
  const ys = pts.map((r) => r.values[devEff.focus]);
  const lo = Math.min(0, ...ys);
  const hi = Math.max(...ys, lo + 1);
  const X = (t) => 36 + ((t - t0) / Math.max(t1 - t0, 1e-6)) * (cv.width - 46);
  const Y = (v) => cv.height - 14 - ((v - lo) / (hi - lo)) * (cv.height - 30);
  ctx.globalAlpha = 0.5;
  ctx.fillText(devMs(hi), 2, 24);
  ctx.fillText(devMs(lo), 2, cv.height - 12);
  ctx.globalAlpha = 1;
  for (const r of pts) {
    ctx.fillStyle = r.ok ? "#4f8cff" : "#e5453b";
    ctx.fillRect(X(r.initiated_at) - 1, Y(r.values[devEff.focus]) - 1, 3, 3);
  }
  ctx.fillStyle = fg;
}

/// A histogram of the chosen span on log-spaced buckets, with the median, 95th and worst marked.
function drawDevEffDistribution(cv, d) {
  const ctx = cv.getContext("2d");
  devEffAxes(ctx, cv.width, cv.height, `${devEff.focus}: distribution`);
  const row = d.rows.find((r) => r.name === devEff.focus);
  const vals = d.requests.map((r) => r.values[devEff.focus]).filter((v) => v != null && v > 0);
  if (!vals.length || !row) return;
  const edges = [0.1, 0.2, 0.5, 1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000, 1e9];
  const counts = edges.map(() => 0);
  for (const v of vals) counts[edges.findIndex((e) => v <= e)]++;
  const max = Math.max(...counts);
  const bw = (cv.width - 20) / edges.length;
  edges.forEach((e, i) => {
    const h = (counts[i] / max) * (cv.height - 44);
    ctx.fillStyle = "#4f8cff";
    ctx.fillRect(10 + i * bw + 1, cv.height - 22 - h, bw - 2, h);
    ctx.fillStyle = "#999";
    ctx.fillText(e >= 1e9 ? ">5s" : e >= 1000 ? `${e / 1000}s` : String(e), 10 + i * bw + 1, cv.height - 8);
  });
  const mark = (v, label, color, row_) => {
    if (v == null || v <= 0) return;
    const i = Math.max(0, edges.findIndex((e) => v <= e));
    const x = 10 + i * bw + bw / 2;
    ctx.fillStyle = color;
    ctx.fillRect(x - 1, 18, 2, cv.height - 40);
    ctx.fillText(label, x + 3, 24 + row_ * 12);
  };
  mark(row.median_ms, "median", "#3bb273", 0);
  mark(row.p95_ms, "95th", "#e5a13b", 1);
  mark(row.max_ms, "worst", "#e5453b", 2);
}

/// The newest requests, one bar each, segments coloured by span and hop in order.
function drawDevEffStack(cv, d) {
  const ctx = cv.getContext("2d");
  devEffAxes(ctx, cv.width, cv.height, "newest requests: where the time went (spans and hops in order)");
  const names = d.rows.filter((r) => r.kind !== "end_to_end").map((r) => r.name);
  const reqs = d.requests.slice(-24);
  if (!reqs.length) return;
  const totals = reqs.map((r) => names.reduce((a, n) => a + Math.max(r.values[n] || 0, 0), 0));
  const maxT = Math.max(...totals, 1e-6);
  const barH = Math.max(4, Math.floor((cv.height - 24) / reqs.length) - 2);
  reqs.forEach((r, i) => {
    let x = 6;
    const y = 20 + i * (barH + 2);
    names.forEach((n, k) => {
      const w = (Math.max(r.values[n] || 0, 0) / maxT) * (cv.width - 12);
      ctx.fillStyle = DEV_EFF_COLORS[k % DEV_EFF_COLORS.length];
      ctx.fillRect(x, y, w, barH);
      x += w;
    });
  });
}
