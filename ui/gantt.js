// The live timeline (#817): /gantt docks a Gantt at the bottom of the window that shows the last 30 s of what Storylight is doing, scrolling
// left as it happens. Run /gantt again to close it. The data is the flight recorder's (`flight.timeline.get`, mutations/timeline.rs):
// spans (work with a start and a length) and marks (events with a moment).
//
// Lanes are kinds of work. The colour says what the work means for the person looking: RED blocks the screen (the page's long frames),
// a muted PURPLE is off the screen's thread but the view is waiting on it (a command from a click), GREY is background work, AMBER is
// waiting in line. Events sit on a line under the lanes as light-grey callouts: a small pointer on the callout's top edge sits exactly on
// the event's moment, the box slides to fit (at the left edge it starts at the moment, with a right-angled pointer; the right edge is the
// mirror), a faded dotted line runs up from each event through every lane, labels that collide drop to a second line, and when that is
// not enough they become letters with a key.
//
// Costs nothing while closed: no timer, no frame loop, no request. While open it asks for what is new four times a second and draws one
// canvas a frame; the geometry is `ganttLayout`, pure, so the tests read the same numbers.

const GANTT_WINDOW_S = 30;
const GANTT_POLL_MS = 250;
const GANTT_LANE_H = 18;
const GANTT_LABEL_W = 96;
const GANTT_CALLOUT_H = 18;
const GANTT_POINTER = 6; // half the pointer's base, and its height
const GANTT_CHAR_W = 6.5;

/// The lanes, top to bottom: which categories of the recorder's spans belong to each.
const GANTT_LANES = [
  { id: "screen", label: "Screen", cats: ["ui"] },
  { id: "messages", label: "Messages", cats: ["command", "handler"] },
  { id: "catalog", label: "Catalog", cats: ["catalog"] },
  { id: "decode", label: "Decoding", cats: ["decode"] },
  { id: "measure", label: "Measuring", cats: ["analysis"] },
  { id: "gpu", label: "GPU", cats: ["render"] },
  { id: "copy", label: "Copying", cats: ["copy"] },
  { id: "wait", label: "Waiting", cats: ["wait"] },
  { id: "builds", label: "Builds", cats: ["build"] },
];
const GANTT_BUILDS_EVERY = 8; // the lease store is asked for with every 8th poll (two seconds), never while closed

/// RED blocks the screen; PURPLE (dusty slate violet, not vibrant) is off the screen's thread but the view waits on it; GREY is background;
/// AMBER is waiting in line. (JW 2026-10-31.)
const GANTT_COLOURS = { red: "#d9534f", purple: "#8a84b0", grey: "#7c7c82", amber: "#d9a441" };

/// The lane a span is drawn in; null for a category with none (a test's, a bench's).
function ganttLaneOf(span) {
  const i = GANTT_LANES.findIndex((l) => l.cats.includes(span.c));
  return i < 0 ? null : i;
}

/// What a span means to the person looking.
function ganttColourOf(span) {
  if (span.c === "ui") return "red";
  if (span.c === "command") return "purple";
  if (span.c === "wait") return "amber";
  return "grey";
}

/// The geometry of one frame, in pixels of a canvas `width` wide whose right edge is `nowUs` and whose left edge is `windowS` earlier.
/// Bars: { lane, x, w, colour, name }, a run of spans too short to see joined into one bar a pixel wide at least. Events: each mark's moment
/// `x` and its callout { x, boxX, boxW, row, label, shape: "left" | "right" | "mid", letter? }; `key` lists the letters.
function ganttLayout(spans, marks, nowUs, width, windowS = GANTT_WINDOW_S) {
  const fromUs = nowUs - windowS * 1e6;
  const px = (us) => ((us - fromUs) / (windowS * 1e6)) * width;
  const bars = [];
  const last = new Map(); // lane + colour -> the open run
  for (const s of spans) {
    const lane = ganttLaneOf(s);
    if (lane === null) continue;
    const x0 = Math.max(0, px(s.s));
    const x1 = Math.min(width, px(s.s + s.d));
    if (x1 < 0 || x0 > width) continue;
    const colour = ganttColourOf(s);
    const key = `${lane}:${colour}`;
    const run = last.get(key);
    if (run && x0 <= run.x + run.w + 1) {
      run.w = Math.max(run.w, x1 - run.x, 1);
      run.n++;
      if (x1 - x0 > run.longest) { run.longest = x1 - x0; run.name = s.n; }
    } else {
      const bar = { lane, x: x0, w: Math.max(x1 - x0, 1), colour, name: s.n, n: 1, longest: x1 - x0 };
      last.set(key, bar);
      bars.push(bar);
    }
  }
  // events: each at its moment, a callout slid to fit, a second row when two collide, letters when that is not enough
  const events = marks
    .map((m) => ({ x: px(m.at), label: m.n, ms: m.ms }))
    .filter((e) => e.x >= 0 && e.x <= width)
    .sort((a, b) => a.x - b.x);
  const place = (e, label) => {
    const boxW = Math.min(width, label.length * GANTT_CHAR_W + 12);
    let boxX = e.x - boxW / 2;
    let shape = "mid";
    if (e.x <= GANTT_POINTER) {
      shape = "left";
      boxX = e.x; // the box starts at the moment
    } else if (e.x >= width - GANTT_POINTER) {
      shape = "right";
      boxX = e.x - boxW;
    } else {
      boxX = Math.max(0, Math.min(width - boxW, boxX)); // slides to fit; the pointer stays on the moment
      boxX = Math.min(Math.max(boxX, e.x - boxW + GANTT_POINTER), e.x - GANTT_POINTER); // ...and stays under the box
    }
    return { x: e.x, boxX, boxW, shape, label };
  };
  const rows = [[], []];
  const fits = (row, c) => rows[row].every((o) => c.boxX >= o.boxX + o.boxW + 2 || c.boxX + c.boxW + 2 <= o.boxX);
  const callouts = [];
  const key = [];
  let spare = 0;
  for (const e of events) {
    let c = place(e, e.label);
    let row = fits(0, c) ? 0 : fits(1, c) ? 1 : -1;
    if (row < 0) {
      const letter = String.fromCharCode(65 + (spare++ % 26));
      key.push({ letter, label: e.label });
      c = place(e, letter);
      c.letter = letter;
      row = fits(0, c) ? 0 : 1;
    }
    c.row = row;
    rows[row].push(c);
    callouts.push(c);
  }
  return { bars, callouts, key, width, fromUs, nowUs };
}

// ---- the panel -------------------------------------------------------------------------------------------------------------------

/// The live state of the panel. Function-held: a cache of what the backend sent, not view or data.
function ganttState() {
  return (ganttState.v ||= { spans: [], marks: [], builds: [], polls: 0, last: 0, now: 0, on: true, poll: 0, frame: 0, busy: false, canvas: null, drawMs: 0, truncated: false });
}

const ganttIsOpen = () => !!SL.getState().view.gantt.open;

function ganttPanel() {
  let el = document.getElementById("gantt");
  if (el) return el;
  el = document.createElement("div");
  el.id = "gantt";
  el.className = "gantt";
  el.innerHTML = `<div class="gantt-head"><b>Timeline</b><span class="gantt-legend"><i style="background:${GANTT_COLOURS.red}"></i>blocks the screen <i style="background:${GANTT_COLOURS.purple}"></i>waiting on it <i style="background:${GANTT_COLOURS.grey}"></i>background <i style="background:${GANTT_COLOURS.amber}"></i>in line</span><span class="gantt-note" id="gantt-note"></span><button class="gantt-close" title="Close (/gantt)">✕</button></div>
    <div class="gantt-body"><div class="gantt-lanes">${GANTT_LANES.map((l) => `<div style="height:${GANTT_LANE_H}px">${l.label}</div>`).join("")}<div class="gantt-events-label">Events</div></div><canvas id="gantt-canvas"></canvas></div>
    <div class="gantt-key" id="gantt-key"></div>`;
  document.body.appendChild(el);
  el.querySelector(".gantt-close").onclick = () => SL.dispatch({ type: "gantt.open.set", on: false });
  return el;
}

/// Ask for what is new, and keep the window: spans that ended before it are dropped.
async function ganttPoll() {
  const st = ganttState();
  if (st.busy || !ganttIsOpen()) return;
  st.busy = true;
  try {
    const withBuilds = st.polls++ % GANTT_BUILDS_EVERY === 0;
    const r = await Bus.request("flight.timeline.get", { seconds: GANTT_WINDOW_S, ...(st.last ? { after_us: st.last } : {}), ...(withBuilds ? { builds: true } : {}) });
    if (!ganttIsOpen() || !r) return;
    st.on = r.on !== false;
    st.truncated = !!r.truncated;
    st.now = r.now_us;
    st.last = r.now_us;
    st.spans = st.spans.concat(r.spans || []);
    st.marks = st.marks.concat(r.marks || []);
    if (r.builds) st.builds = r.builds.map((b) => ({ n: b.who, c: "build", t: 0, s: b.s, d: Math.max(0, b.e - b.s) })); // the whole window's runs each time: replaced, not added
    const from = r.now_us - GANTT_WINDOW_S * 1e6;
    st.spans = st.spans.filter((s) => s.s + s.d >= from);
    st.marks = st.marks.filter((m) => m.at >= from);
    const note = document.getElementById("gantt-note");
    if (note) note.textContent = st.on ? (st.truncated ? "(showing the newest)" : "") : "The flight recorder is off";
  } catch (_) {
    // nothing to show this time: asked again
  } finally {
    st.busy = false;
  }
}

/// Draw one frame. Returns the time it took (ms), which the test reads.
function ganttDraw() {
  const st = ganttState();
  const el = document.getElementById("gantt");
  const cv = document.getElementById("gantt-canvas");
  if (!el || !cv || el.hidden) return 0;
  const t0 = performance.now();
  const w = cv.clientWidth || 600;
  const h = GANTT_LANES.length * GANTT_LANE_H + 2 * GANTT_CALLOUT_H + 12;
  const dpr = window.devicePixelRatio || 1;
  if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) {
    cv.width = Math.round(w * dpr);
    cv.height = Math.round(h * dpr);
    cv.style.height = `${h}px`;
  }
  const ctx = cv.getContext("2d");
  if (!ctx) return 0;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  const css = getComputedStyle(document.documentElement);
  const grey = css.getPropertyValue("--gantt-grey").trim() || "#cccccc";
  // the clock: the last answer's, carried on by the page's own time since it came
  const now = st.now ? st.now + (performance.now() - (st.at || performance.now())) * 1000 : 0;
  if (now) {
    const lay = ganttLayout(st.builds.length ? st.spans.concat(st.builds) : st.spans, st.marks, now, w);
    ctx.fillStyle = "rgba(255,255,255,.04)";
    for (let i = 0; i < GANTT_LANES.length; i += 2) ctx.fillRect(0, i * GANTT_LANE_H, w, GANTT_LANE_H);
    ctx.font = "10px Segoe UI, system-ui, sans-serif";
    ctx.textBaseline = "middle";
    for (const b of lay.bars) {
      ctx.fillStyle = GANTT_COLOURS[b.colour];
      ctx.fillRect(b.x, b.lane * GANTT_LANE_H + 3, b.w, GANTT_LANE_H - 6);
      if (GANTT_LANES[b.lane].id === "builds" && b.w > b.name.length * 5.5 + 8) { // a build is named by its holder
        ctx.fillStyle = "#16130d";
        ctx.fillText(b.name, b.x + 4, b.lane * GANTT_LANE_H + GANTT_LANE_H / 2 + 1);
      }
    }
    const lanesH = GANTT_LANES.length * GANTT_LANE_H;
    ctx.strokeStyle = grey;
    ctx.fillStyle = grey;
    ctx.lineWidth = 1;
    ctx.globalAlpha = 0.28;
    ctx.setLineDash([2, 3]);
    ctx.beginPath();
    for (const c of lay.callouts) {
      ctx.moveTo(Math.round(c.x) + 0.5, 4);
      ctx.lineTo(Math.round(c.x) + 0.5, lanesH + 8);
    }
    ctx.stroke();
    ctx.setLineDash([]);
    ctx.globalAlpha = 1;
    ctx.font = "11px Segoe UI, system-ui, sans-serif";
    ctx.textBaseline = "middle";
    for (const c of lay.callouts) {
      const top = lanesH + 8 + c.row * (GANTT_CALLOUT_H + 2) + GANTT_POINTER;
      ctx.beginPath(); // the pointer, on the moment: right-angled at an edge, centred elsewhere
      if (c.shape === "left") {
        ctx.moveTo(c.x, top - GANTT_POINTER);
        ctx.lineTo(c.x, top);
        ctx.lineTo(c.x + GANTT_POINTER, top);
      } else if (c.shape === "right") {
        ctx.moveTo(c.x, top - GANTT_POINTER);
        ctx.lineTo(c.x, top);
        ctx.lineTo(c.x - GANTT_POINTER, top);
      } else {
        ctx.moveTo(c.x - GANTT_POINTER, top);
        ctx.lineTo(c.x, top - GANTT_POINTER);
        ctx.lineTo(c.x + GANTT_POINTER, top);
      }
      ctx.stroke();
      ctx.strokeRect(c.boxX + 0.5, top + 0.5, c.boxW, GANTT_CALLOUT_H - GANTT_POINTER);
      ctx.fillText(c.label, c.boxX + 6, top + (GANTT_CALLOUT_H - GANTT_POINTER) / 2 + 1);
    }
    const key = document.getElementById("gantt-key");
    const keyText = lay.key.map((k) => `${k.letter} ${k.label}`).join("   ");
    if (key && key.textContent !== keyText) key.textContent = keyText;
  }
  st.drawMs = performance.now() - t0;
  return st.drawMs;
}

function ganttLoop() {
  const st = ganttState();
  st.frame = 0;
  if (!ganttIsOpen()) return;
  ganttDraw();
  st.frame = requestAnimationFrame(ganttLoop);
}

/// Open or close the panel to match the store: the timer and the frame loop exist only while it is open.
function ganttSync() {
  const st = ganttState();
  const open = ganttIsOpen();
  if (open && !st.poll) {
    const el = ganttPanel();
    el.hidden = false;
    document.body.classList.add("gantt-open");
    st.spans = [];
    st.marks = [];
    st.builds = [];
    st.polls = 0;
    st.last = 0;
    st.at = performance.now();
    ganttPoll().then(() => { st.at = performance.now(); });
    st.poll = setInterval(() => ganttPoll().then(() => { st.at = performance.now(); }), GANTT_POLL_MS);
    if (!st.frame) st.frame = requestAnimationFrame(ganttLoop);
  } else if (!open && st.poll) {
    clearInterval(st.poll);
    st.poll = 0;
    if (st.frame) cancelAnimationFrame(st.frame);
    st.frame = 0;
    const el = document.getElementById("gantt");
    if (el) el.hidden = true;
    document.body.classList.remove("gantt-open");
    st.spans = [];
    st.marks = [];
    st.builds = [];
  }
}

SL.render((next, prev) => {
  if (next.view.gantt === prev.view.gantt) return;
  ganttSync();
});
