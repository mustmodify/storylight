// The aurora (#137): a slow two-colour glow behind Welcome and the Library, in the splash's own colours (ui/loading.js: darkroom,
// bluehour, ember), over the app's unchanged background. Off in Develop and full-view (neutral there), off when the setting says
// Plain, and still when Storylight is not the front window, under reduced motion, or when the machine is struggling (#136's gate).
// Cost target at 2181x1199 @1.75: GPU 5%, CPU 0.2%. So: a canvas of at most 60,000 pixels scaled up by CSS, 4 redraws a second
// on a timer (never requestAnimationFrame), no backdrop blur anywhere (the panels are plain see-through rgba).
(function () {
  const MAX_PX = 60000, FPS = 4, HEALTH_FLOOR = 1.5;
  const THEMES = {   // the same gel pairs as the splash
    darkroom: { gelA: [255, 47, 110], gelB: [59, 107, 255] },
    bluehour: { gelA: [19, 184, 166], gelB: [70, 87, 216] },
    ember:    { gelA: [255, 90, 60],  gelB: [165, 44, 102] },
  };
  const BASE = "#1c1c1f";   // the app's own background: unchanged
  const reduce = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

  let canvas = null, ctx = null, timer = 0, healthRed = false, drawn = false, w = 0, h = 0;
  const t0 = performance.now();
  const motes = [];
  for (let i = 0; i < 22; i++) motes.push({ x: Math.random(), y: Math.random(), r: 0.6 + Math.random() * 1.6, p: Math.random() * 6.28, s: 0.02 + Math.random() * 0.04 });

  function mode() { try { return localStorage.getItem("auroraBackground") === "plain" ? "plain" : "aurora"; } catch (e) { return "aurora"; } }
  // the choice: "splash" (default: this launch's splash pick), or one fixed theme for the app only
  function choice() { try { const t = localStorage.getItem("auroraTheme"); return THEMES[t] ? t : "splash"; } catch (e) { return "splash"; } }
  function theme() { const c = choice(); return c !== "splash" ? c : (THEMES[window.slSplashTheme] ? window.slSplashTheme : "darkroom"); }
  function screenOk() {
    try {
      const st = SL.getState(), scr = st.view.screen;
      if (scr !== "home" && scr !== "library") return false;
      if (st.view.library && st.view.library.full) return false;   // full-view: neutral
      return true;
    } catch (e) { return false; }
  }
  // A red health band does not turn the aurora off (the panels would go back to opaque grey as the machine comes and goes): it stands still, the last
  // frame stays up and the timer stops, so a busy machine pays nothing for it (#948, JW 217). Green runs it again.
  function wanted() { return mode() === "aurora" && screenOk(); }
  function animating() { return wanted() && !healthRed && !reduce && !document.hidden && document.hasFocus(); }

  function size() {
    if (!canvas) return;
    const vw = Math.max(1, innerWidth), vh = Math.max(1, innerHeight);
    const k = Math.min(1, Math.sqrt(MAX_PX / (vw * vh)));
    w = Math.max(8, Math.floor(vw * k)); h = Math.max(8, Math.floor(vh * k));
    canvas.width = w; canvas.height = h;
  }
  function ensureCanvas() {
    if (canvas) return;
    canvas = document.createElement("canvas");
    canvas.id = "aurora-sky";
    canvas.setAttribute("aria-hidden", "true");
    document.body.insertBefore(canvas, document.body.firstChild);
    ctx = canvas.getContext("2d");
    size();
  }

  function draw(now) {
    if (!ctx) return;
    const th = THEMES[theme()];
    const t = (now - t0) / 1000, slow = reduce ? 0 : 1;
    ctx.fillStyle = BASE;
    ctx.fillRect(0, 0, w, h);
    const breathe = 1 + 0.12 * Math.sin(t * 0.21) * slow;          // slow change in size
    const dh = 18 * Math.sin(t * 0.13) * slow;                      // and in hue, +-18 degrees
    const gel = (rgb, cx, cy, rad, alpha) => {
      const c = shift(rgb, dh);
      const gr = ctx.createRadialGradient(cx, cy, 0, cx, cy, rad);
      gr.addColorStop(0, `rgba(${c[0]},${c[1]},${c[2]},${alpha})`);
      gr.addColorStop(1, `rgba(${c[0]},${c[1]},${c[2]},0)`);
      ctx.fillStyle = gr; ctx.fillRect(0, 0, w, h);
    };
    const R = Math.max(w, h) * 0.7 * breathe;
    gel(th.gelA, w * (0.28 + 0.10 * Math.sin(t * 0.09) * slow), h * (0.35 + 0.08 * Math.cos(t * 0.07) * slow), R, 0.36);   // glow strength 0.6
    gel(th.gelB, w * (0.74 + 0.10 * Math.cos(t * 0.08) * slow), h * (0.68 + 0.08 * Math.sin(t * 0.06) * slow), R * 0.9, 0.30);
    ctx.fillStyle = "rgba(255,255,255,0.10)";
    for (const m of motes) {
      const x = ((m.x + Math.sin(t * m.s + m.p) * 0.03 * slow) % 1 + 1) % 1, y = ((m.y + Math.cos(t * m.s * 0.8 + m.p) * 0.03 * slow) % 1 + 1) % 1;
      ctx.beginPath(); ctx.arc(x * w, y * h, m.r * (w / 300), 0, 6.283); ctx.fill();
    }
  }
  // a hue turn of the gel: rotate the RGB about the grey axis by deg degrees
  function shift(rgb, deg) {
    const a = deg * Math.PI / 180, c = Math.cos(a), s = Math.sin(a), k = 1 / 3, q = Math.sqrt(k);
    const m = [c + (1 - c) * k, k * (1 - c) - q * s, k * (1 - c) + q * s, k * (1 - c) + q * s, c + k * (1 - c), k * (1 - c) - q * s, k * (1 - c) - q * s, k * (1 - c) + q * s, c + k * (1 - c)];
    const cl = (v) => Math.max(0, Math.min(255, Math.round(v)));
    return [cl(rgb[0] * m[0] + rgb[1] * m[1] + rgb[2] * m[2]), cl(rgb[0] * m[3] + rgb[1] * m[4] + rgb[2] * m[5]), cl(rgb[0] * m[6] + rgb[1] * m[7] + rgb[2] * m[8])];
  }

  // The cost, from JW's own sessions (#137's 5% target): every COST_EVERY timed redraws one `aurora.cost` event: the draw time's median and
  // p95 in ms, the canvas pixels, the theme, and how many seconds the redraws were stopped since the last event, by reason (off: Plain or a
  // screen without it; red: the health band; focus: unfocused or hidden). The GPU share cannot be seen from the page: that is a counter read.
  const COST_EVERY = 60;
  const costMs = [];
  const stoppedMs = { off: 0, red: 0, focus: 0 };
  let stoppedAt = 0, stoppedWhy = "";
  function costSummary(list) {
    const v = [...list].sort((a, b) => a - b);
    const at = (p) => v[Math.min(v.length - 1, Math.round((v.length - 1) * p))];
    return { median: at(0.5), p95: at(0.95), n: v.length };
  }
  function costNote(ms) {
    costMs.push(ms);
    if (costMs.length < COST_EVERY) return;
    const c = costSummary(costMs); costMs.length = 0;
    const r = (x) => Math.round(x * 100) / 100;
    const sec = (k) => Math.round(stoppedMs[k] / 100) / 10;
    const extra = { p95: r(c.p95), canvas_px: canvas ? canvas.width * canvas.height : 0, theme: theme(), stopped_off_s: sec("off"), stopped_red_s: sec("red"), stopped_focus_s: sec("focus"), reduced_motion: reduce };
    stoppedMs.off = stoppedMs.red = stoppedMs.focus = 0;
    try { if (typeof EvLog !== "undefined") EvLog.event("aurora.cost", { ms: r(c.median), n: c.n, extra }); } catch (e) {}
  }
  function stopReason() { return mode() !== "aurora" || !screenOk() ? "off" : healthRed ? "red" : "focus"; }
  function tick() {
    if (!animating()) return;
    const t = performance.now();
    draw(t);
    costNote(performance.now() - t);
  }
  function sync() {
    const on = wanted();
    document.body.classList.toggle("aurora-on", on);
    if (on) { ensureCanvas(); if (!healthRed || !drawn) { draw(performance.now()); drawn = true; } } // a red band keeps the frame already up: no redraw (#948)
    else drawn = false;
    if (canvas) canvas.style.display = on ? "block" : "none";
    const run = animating();
    if (!run && !reduce && !stoppedAt) { stoppedAt = performance.now(); stoppedWhy = stopReason(); }
    else if (run && stoppedAt) { stoppedMs[stoppedWhy] += performance.now() - stoppedAt; stoppedAt = 0; }
    if (run && !timer) timer = setInterval(tick, 1000 / FPS);
    else if (!run && timer) { clearInterval(timer); timer = 0; }
  }

  // the machine is struggling: stand down on a red health band (the splash's #136 gate)
  try {
    const ev = window.__TAURI__ && window.__TAURI__.event;
    if (ev && ev.listen) ev.listen("health://tick", (e) => {
      const p = e && e.payload; let s = p && typeof p.score === "number" ? p.score : null;
      const hh = p && p.health;
      if (hh) { const pts = ["processor", "memory", "vram_pressure"].map((k) => hh[k] && hh[k].score && hh[k].score.points).filter((v) => typeof v === "number"); if (pts.length) s = Math.min(...pts); }
      // #962: the backend says whether the machine is strained, after the state has held for three samples in a row; one raw tick no longer flips it
      const red = p && typeof p.strained === "boolean" ? p.strained : typeof s === "number" && s < HEALTH_FLOOR;
      if (red !== healthRed) { healthRed = red; sync(); }
    }).catch(() => {});
  } catch (e) {}

  window.addEventListener("resize", () => { size(); if (wanted()) draw(performance.now()); });
  window.addEventListener("focus", sync); window.addEventListener("blur", sync);
  document.addEventListener("visibilitychange", sync);
  if (typeof SL !== "undefined" && SL.render) SL.render((next, prev) => { if (next.view.library !== prev.view.library || next.view.screen !== prev.view.screen) sync(); });

  // Settings: Background = Aurora | Plain, and with Aurora its theme
  function setMode(v) { try { localStorage.setItem("auroraBackground", v === "plain" ? "plain" : "aurora"); } catch (e) {} sync(); }
  function setTheme(v) { try { localStorage.setItem("auroraTheme", THEMES[v] ? v : "splash"); } catch (e) {} sync(); }
  document.addEventListener("change", (e) => {
    const id = e.target && e.target.id;
    if (id === "aurora-setting") setMode(e.target.value);
    else if (id === "aurora-theme") setTheme(e.target.value);
  });
  const sel = document.getElementById("aurora-setting"); if (sel) sel.value = mode();
  const tsel = document.getElementById("aurora-theme"); if (tsel) tsel.value = choice();

  window.slAurora = { themes: Object.keys(THEMES), setMode, setTheme, mode, theme, choice, resync: sync, costNote, costSummary, costReset: () => { costMs.length = 0; }, state: () => ({ on: document.body.classList.contains("aurora-on"), running: !!timer, red: healthRed, shown: !!canvas && canvas.style.display === "block", canvasPx: canvas ? canvas.width * canvas.height : 0 }) };
  sync();
})();
