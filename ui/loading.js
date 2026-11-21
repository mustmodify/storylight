// ---------------------------------------------------------------------------
// This is the page's first script file, ahead of startup-gate.js: read window.__TAURI__.core.invoke at each call,
// never keep it from load, or the startup gate (installed after this file) is bypassed.
// loading.js — the startup light-field: decoration on the launch's load work (#968 names that work). It only runs while the app is loading,
// yields to reduced-motion, and eases to a still when its own frames are slow. On the first Home render the app calls SLLoading.finish(), which
// plays a short resolve and fades the overlay away to reveal the app.
//
// One launch picks a random mode (aurora / caustics / waves / prism) and a
// random dark theme (the theme is picked by the inline script inside
// #sl-loading, so the very first paint is already in it; see index.html).
//
// JW 2026-11-21: "I want an image to appear immediately and for the animation to
// start immediately and for it to work well. If we have to slow down loading so
// that the animation isn't jerky, do that." So:
//   - the first paint is a still of the field in CSS (#sl-loading[data-theme]),
//     there before any script has run;
//   - the field is drawn in a worker on an OffscreenCanvas (fieldProgram below),
//     so the page's own start-up work (Home's render, its thumbnails, the bus)
//     cannot make it skip a frame: the worker's frames go to the compositor
//     without the page's thread. Where a worker can't be made, the same program
//     runs on the page's thread, as before;
//   - the backend holds the GPU viewport and every chore until the page says the
//     splash has gone (`splash_done`, app/src-tauri/src/splash.rs);
//   - each launch logs how the splash ran (first frame, frame gaps), so JW's own
//     launches measure it.
// ---------------------------------------------------------------------------

/// The light field: its state, its four modes and its frame loop, written so it runs unchanged in a worker (`inWorker`,
/// driven by messages; `scope` is the worker's global) or on the page's thread (`scope` is the window). It uses nothing
/// from the page: its source is sent to the worker as text.
function fieldProgram(scope, inWorker) {
  "use strict";
  const PALS = {
    darkroom: { bg: "#080610", accent: "#b98cff", gelA: "#ff2f6e", gelB: "#3b6bff", ray: "#c9b3ff", mote: "#ffd9a8" },
    bluehour: { bg: "#050c16", accent: "#5fd0c4", gelA: "#13b8a6", gelB: "#4657d8", ray: "#a9d8ff", mote: "#dff3ff" },
    ember:    { bg: "#0f0a0d", accent: "#f0916b", gelA: "#ff5a3c", gelB: "#a52c66", ray: "#ffcba8", mote: "#ffe0c2" },
  };
  let cfg = Object.assign({ amount: 1.0, speed: 1.0 }, PALS.darkroom);
  let mode = "aurora";
  let canvas = null, ctx = null;

  function hex(h) { h = h.replace("#", ""); if (h.length === 3) h = h.split("").map((x) => x + x).join(""); return [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16)]; }
  function rgba(c, a) { const [r, g, b] = hex(c); return `rgba(${r},${g},${b},${a})`; }
  function mkCanvas() { return typeof OffscreenCanvas === "function" ? new OffscreenCanvas(1, 1) : scope.document.createElement("canvas"); }

  let W = 800, H = 600, DPR = 1;
  const lo = mkCanvas(), loctx = lo.getContext("2d");
  let LW, LH, loData;
  function resize(w, h, dpr) {
    W = w; H = h; DPR = dpr;
    canvas.width = Math.max(1, Math.round(W * DPR)); canvas.height = Math.max(1, Math.round(H * DPR)); ctx.setTransform(DPR, 0, 0, DPR, 0, 0);
    buildMote();
    LW = 200; LH = Math.max(60, Math.min(400, Math.round(LW * H / W) || 120)); lo.width = LW; lo.height = LH; loData = loctx.createImageData(LW, LH);
    // Setting the canvas size cleared it. A field that is animating redraws on its next frame; one that is still (stood
    // down, reduced motion) has none, so draw it again now or it stays black (SHL-34).
    if (!raf && ctx) drawMode();
  }

  // ---- envelope / phases ----------------------------------------------
  const REST = { motion: 0.32 };
  const env = { motion: 0, presence: 0, target: { motion: 0, presence: 0 } };
  let phase = "idle", warp = 0;
  function setPhase(p) {
    phase = p;
    if (p === "intro" || p === "sustain" || p === "warp") { env.target.motion = 1; env.target.presence = 1; }
    else if (p === "done") { env.target.motion = REST.motion; env.target.presence = 0; }
    else { env.target.motion = 0; env.target.presence = 0; }
  }

  // ---- motes -----------------------------------------------------------
  let motes = [], moteSprite = null, tintKey = "", tintC = null;
  function seedMotes() { motes = []; for (let i = 0; i < 100; i++) motes.push({ x: Math.random(), y: Math.random(), r: 0.4 + Math.random() * 1.6, spd: 0.2 + Math.random() * 0.9, wob: Math.random() * 6.28, tw: 0.5 + Math.random() * 2, ph: Math.random() * 6.28, wd: Math.random() * 0.42 }); }
  function buildMote() { const s = 64, c = mkCanvas(); c.width = c.height = s; const g = c.getContext("2d"); const gr = g.createRadialGradient(s / 2, s / 2, 0, s / 2, s / 2, s / 2); gr.addColorStop(0, "rgba(255,255,255,1)"); gr.addColorStop(0.25, "rgba(255,255,255,.7)"); gr.addColorStop(1, "rgba(255,255,255,0)"); g.fillStyle = gr; g.fillRect(0, 0, s, s); moteSprite = c; tintKey = ""; }
  function tint(c) { if (c === tintKey && tintC) return tintC; const [r, g, b] = hex(c); const s = 64, cv = mkCanvas(); cv.width = cv.height = s; const x = cv.getContext("2d"); x.drawImage(moteSprite, 0, 0); x.globalCompositeOperation = "source-in"; x.fillStyle = `rgb(${r},${g},${b})`; x.fillRect(0, 0, s, s); tintKey = c; tintC = cv; return cv; }
  seedMotes();

  // ---- shared ----------------------------------------------------------
  let t = 0, last = performance.now();
  function gelPos(seed) { return { x: W * (0.5 + 0.28 * Math.sin(t * 0.08 + seed)), y: H * (0.5 + 0.24 * Math.cos(t * 0.065 + seed * 1.7)) }; }
  function fillBase(lift) {
    ctx.globalCompositeOperation = "source-over"; ctx.fillStyle = cfg.bg; ctx.fillRect(0, 0, W, H);
    if (lift) { const [br, bg, bb] = hex(cfg.bg); const rad = Math.max(W, H) * (0.5 + 0.06 * Math.sin(t * 0.4)); const cx = W * 0.5, cy = H * 0.46; const g = ctx.createRadialGradient(cx, cy, 0, cx, cy, rad); g.addColorStop(0, `rgba(${Math.min(255, br + 24)},${Math.min(255, bg + 20)},${Math.min(255, bb + 36)},${0.09 + 0.05 * env.presence})`); g.addColorStop(1, "rgba(0,0,0,0)"); ctx.fillStyle = g; ctx.fillRect(0, 0, W, H); }
  }
  function topWash(str) {
    ctx.globalCompositeOperation = "lighter"; const c = cfg.ray;
    let cx = W * 0.5, cy = -H * 0.42, rad = Math.max(W, H) * 1.5; let g = ctx.createRadialGradient(cx, cy, 0, cx, cy, rad);
    g.addColorStop(0, rgba(c, 0.2 * str)); g.addColorStop(0.45, rgba(c, 0.07 * str)); g.addColorStop(1, rgba(c, 0)); ctx.fillStyle = g; ctx.fillRect(0, 0, W, H);
  }
  function vignette() { ctx.globalCompositeOperation = "source-over"; const g = ctx.createRadialGradient(W / 2, H * 0.46, Math.min(W, H) * 0.4, W / 2, H * 0.5, Math.max(W, H) * 0.78); g.addColorStop(0, rgba(cfg.bg, 0)); g.addColorStop(1, rgba(cfg.bg, 0.55)); ctx.fillStyle = g; ctx.fillRect(0, 0, W, H); }

  // ---- MODE: aurora ----------------------------------------------------
  function drawAurora() {
    const warping = (phase === "warp" || phase === "done");
    fillBase(true); ctx.globalCompositeOperation = "lighter"; const a = 0.4 * env.presence;
    for (const [c, seed] of [[cfg.gelA, 0], [cfg.gelB, 2.3]]) { const p = gelPos(seed), rr = Math.max(W, H) * 0.62; const g = ctx.createRadialGradient(p.x, p.y, 0, p.x, p.y, rr); g.addColorStop(0, rgba(c, a)); g.addColorStop(0.5, rgba(c, a * 0.28)); g.addColorStop(1, rgba(c, 0)); ctx.fillStyle = g; ctx.fillRect(0, 0, W, H); }
    topWash(env.presence);
    const count = Math.round(20 + cfg.amount * 76), sp = tint(cfg.mote), cx = W * 0.5, cy = H * 0.46; ctx.lineCap = "round";
    for (let i = 0; i < count; i++) {
      const m = motes[i]; if (!m) break; const drift = t * 0.02 * m.spd * env.motion;
      let x = (((m.x + 0.06 * Math.sin(t * 0.3 * m.spd + m.wob)) % 1 + 1) % 1) * W, y = (((m.y - drift) % 1 + 1) % 1) * H;
      const tw = 0.35 + 0.65 * (0.5 + 0.5 * Math.sin(t * m.tw + m.ph));
      let drew = false;
      if (warping && warp > 0.002) {
        const lw = Math.max(0, Math.min(1, (warp - m.wd) / (1 - m.wd)));
        if (lw > 0.001) { const dx = x - cx, dy = y - cy, acc = lw * lw * (6 + m.spd * 6), head = 1 + acc, tail = 1 + acc * 0.6; ctx.strokeStyle = rgba(cfg.mote, tw * 0.9 * (1 - lw * 0.12)); ctx.lineWidth = 1.3 + m.r * 1.7; ctx.beginPath(); ctx.moveTo(cx + dx * tail, cy + dy * tail); ctx.lineTo(cx + dx * head, cy + dy * head); ctx.stroke(); drew = true; }
      }
      if (!drew) { ctx.globalAlpha = tw * 0.8 * env.presence; const sz = 2.2 + m.r * 4.5; ctx.drawImage(sp, x - sz / 2, y - sz / 2, sz, sz); }
    }
    ctx.globalAlpha = 1;
    if (warping) { const fl = Math.sin(Math.min(1, warp) * Math.PI); const g = ctx.createRadialGradient(cx, cy, 0, cx, cy, Math.max(W, H) * 0.55); g.addColorStop(0, rgba(cfg.ray, 0.55 * fl)); g.addColorStop(0.5, rgba(cfg.ray, 0.12 * fl)); g.addColorStop(1, rgba(cfg.ray, 0)); ctx.fillStyle = g; ctx.fillRect(0, 0, W, H); }
    ctx.globalCompositeOperation = "source-over";
  }

  // ---- MODE: caustics --------------------------------------------------
  // The only mode with a real per-pixel CPU cost: ~22k pixels x 6 transcendentals,
  // measured at 3.0 ms of main-thread JS per frame — 18% of a 60 Hz budget, taken
  // from the same thread that is rendering Home behind the splash. The field
  // drifts slowly enough that rebuilding it on alternate frames is invisible, so
  // do that and blit the cached one in between; the gels and wash still move
  // every frame.
  let causticTick = 0;
  function drawCaustics() {
    const [br, bg, bb] = hex(cfg.bg), [rr, rg, rb] = hex(cfg.ray), [, , xb] = hex(cfg.gelB);
    const pres = env.presence;
    if (causticTick++ % 2 === 0) {
      const S = 5.5 + cfg.amount * 9, tt = t, d = loData.data; let i = 0;
      for (let y = 0; y < LH; y++) { const ny = y / LH; for (let x = 0; x < LW; x++) { const nx = x / LW;
        let v = Math.sin(nx * S + tt * 0.7) + Math.sin(ny * S * 1.12 - tt * 0.55) + Math.sin((nx + ny) * S * 0.8 + tt * 0.9) + Math.sin((nx - ny) * S * 1.3 - tt * 0.6);
        let c = 0.5 + 0.5 * Math.sin(v * 1.5); c = c * c * c;
        let glow = 0.5 + 0.5 * Math.sin(v * 0.55 + 1.2); glow = glow * glow;
        const fk = pres * 1.0, gk = pres * 0.2;
        d[i] = Math.min(255, br + c * rr * fk + glow * rr * gk); d[i + 1] = Math.min(255, bg + c * rg * fk + glow * rg * gk); d[i + 2] = Math.min(255, bb + c * rb * fk + glow * rb * gk + glow * xb * gk * 0.5); d[i + 3] = 255; i += 4;
      } }
      loctx.putImageData(loData, 0, 0);
    }
    ctx.globalCompositeOperation = "source-over"; ctx.imageSmoothingEnabled = true; ctx.imageSmoothingQuality = "high"; ctx.drawImage(lo, 0, 0, LW, LH, 0, 0, W, H);
    ctx.globalCompositeOperation = "lighter"; const p = gelPos(1.0), rad = Math.max(W, H) * 0.7; const g = ctx.createRadialGradient(p.x, p.y * 0.7, 0, p.x, p.y * 0.7, rad); g.addColorStop(0, rgba(cfg.gelB, 0.07 * pres)); g.addColorStop(1, rgba(cfg.gelB, 0)); ctx.fillStyle = g; ctx.fillRect(0, 0, W, H);
    topWash(pres * 0.4);
    ctx.globalCompositeOperation = "source-over"; const vg = ctx.createRadialGradient(W / 2, H * 0.46, Math.min(W, H) * 0.4, W / 2, H * 0.5, Math.max(W, H) * 0.78); vg.addColorStop(0, rgba(cfg.bg, 0)); vg.addColorStop(1, rgba(cfg.bg, 0.55)); ctx.fillStyle = vg; ctx.fillRect(0, 0, W, H);
  }

  // ---- MODE: waves (a histogram, as silk, being adjusted) --------------
  function drawWaves() {
    const res = warp; fillBase(true);
    ctx.globalCompositeOperation = "lighter"; ctx.lineJoin = "round"; ctx.lineCap = "round";
    const N = Math.round(20 + cfg.amount * 28), baseY = H * 0.62, K = 6, spd = 0.5, dPhase = (Math.PI * 2.4) / N;
    const c1 = 0.34 + 0.05 * Math.sin(t * 0.19), c2 = 0.66 + 0.05 * Math.sin(t * 0.23 + 1);
    const h1 = 0.6 + 0.4 * Math.sin(t * 0.17), h2 = 0.6 + 0.4 * Math.cos(t * 0.21), wid = 0.15 + 0.05 * Math.sin(t * 0.13);
    const histEnv = (nx) => 0.22 + h1 * Math.exp(-Math.pow((nx - c1) / wid, 2)) + h2 * Math.exp(-Math.pow((nx - c2) / wid, 2));
    const baseAmp = H * 0.11 * (1 + res * 1.4), col = cfg.ray;
    for (let l = 0; l < N; l++) {
      const ph = l * dPhase, fade = 1 - Math.abs(l / (N - 1) - 0.5) * 1.2;
      ctx.strokeStyle = rgba(col, 0.11 * Math.max(0.16, fade) * env.presence); ctx.lineWidth = 1; ctx.beginPath();
      for (let s = 0; s <= 140; s++) { const nx = s / 140, A = baseAmp * histEnv(nx); const y = baseY + A * (Math.sin(nx * K * 6.28 + t * spd + ph) + 0.4 * Math.sin(nx * K * 2.1 * 6.28 - t * spd * 0.7 + ph)) * 0.5; const x = nx * W; s ? ctx.lineTo(x, y) : ctx.moveTo(x, y); }
      ctx.stroke();
    }
    ctx.globalCompositeOperation = "source-over";
  }

  // ---- MODE: prism (curved sweep of light + chromatic dispersion) ------
  function drawPrism() {
    const res = warp;
    ctx.globalCompositeOperation = "source-over"; ctx.fillStyle = cfg.bg; ctx.fillRect(0, 0, W, H);
    ctx.globalCompositeOperation = "lighter"; ctx.lineCap = "round"; ctx.lineJoin = "round";
    const cy = H * (0.66 + 0.05 * Math.sin(t * 0.16)), curv = 0.9 + 0.18 * Math.sin(t * 0.12), tilt = (-0.4 + 0.5 * Math.sin(t * 0.1));
    const arcY = (nx) => { const u = nx - 0.5; return cy + curv * H * 0.85 * u * u + tilt * H * 0.26 * u; };
    const spread = (14 + 5 * Math.sin(t * 0.3)) * (0.7 + cfg.amount * 0.6) * (1 + res * 1.3), glow = (0.9 + res * 2.2) * Math.max(env.presence, 0.15);
    const pts = []; for (let s = 0; s <= 160; s++) { const nx = s / 160; pts.push([nx * W, arcY(nx)]); }
    function band(off, col, w, a) { ctx.strokeStyle = rgba(col, a * glow); ctx.lineWidth = w; ctx.beginPath(); for (let i = 0; i < pts.length; i++) { const yy = pts[i][1] + off * spread; i ? ctx.lineTo(pts[i][0], yy) : ctx.moveTo(pts[i][0], yy); } ctx.stroke(); }
    band(1.0, "#ff4a3d", 20, 0.05); band(0.55, "#ffb14d", 16, 0.05);
    band(-0.7, "#4aa8ff", 20, 0.05); band(-0.35, "#7fe0ff", 16, 0.05);
    band(0, "#ffffff", 34, 0.05); band(0, "#ffffff", 13, 0.12); band(0, "#ffffff", 3.5, 0.5);
    const hx = 0.5 + 0.62 * Math.sin(t * 0.22), hxpx = hx * W, hypx = arcY(hx);
    const hs = ctx.createRadialGradient(hxpx, hypx, 0, hxpx, hypx, Math.max(W, H) * (0.16 + res * 0.55));
    hs.addColorStop(0, rgba("#ffffff", 0.5 * glow)); hs.addColorStop(0.4, rgba(cfg.ray, 0.12 * glow)); hs.addColorStop(1, rgba("#ffffff", 0));
    ctx.fillStyle = hs; ctx.fillRect(0, 0, W, H);
    ctx.globalCompositeOperation = "source-over";
  }

  function drawMode() { if (mode === "aurora") drawAurora(); else if (mode === "caustics") drawCaustics(); else if (mode === "waves") drawWaves(); else drawPrism(); }



  // ---- loop, and how well it ran ----------------------------------------
  // A worker's requestAnimationFrame follows the display like the page's; setTimeout is the fallback where it has none.
  const nextFrame = (f) => (typeof scope.requestAnimationFrame === "function" ? scope.requestAnimationFrame(f) : scope.setTimeout(() => f(performance.now()), 16));
  const stopFrame = (h) => (typeof scope.cancelAnimationFrame === "function" ? scope.cancelAnimationFrame(h) : scope.clearTimeout(h));
  let raf = 0, frames = 0, firstAt = 0, prevAt = 0;

  // ---- the ease to a still (#966; replaces #136's second-health-sample stand-down) -------------------------------------------
  // The field watches its OWN frames. If the median gap over the last 2 s is over 100 ms (at least 8 frames) it eases to its still over 0.6 s and
  // stops drawing (an empty frame goes on measuring); it resumes when the median is under 40 ms over 2 s. Between the two it stays as it is.
  // A slow machine is slow however its score reads, and what it costs shows up where it matters: in the frames.
  function makeCalm() {
    const w = [];
    let still = false, eases = 0, resumes = 0;
    const median = () => { const g = w.map((x) => x[1]).sort((a, b) => a - b); return g[g.length >> 1]; };
    return {
      push(at, gap) {
        w.push([at, gap]);
        while (w.length && at - w[0][0] > 2000) w.shift();
        if (!still) { if (w.length >= 8 && median() > 100) { still = true; eases++; w.length = 0; } }
        else if (at - w[0][0] >= 1800 && median() < 40) { still = false; resumes++; w.length = 0; }
        return still;
      },
      state() { return { still, eases, resumes }; },
    };
  }
  const calm = makeCalm();
  let ease = 1;                                        // 1 moving, 0 still: moves by 0.6 s
  const gaps = [], hitches = [];                        // hitches: [when, gap ms] of each gap over 50 ms, the first 40
  function frame(now) {
    const at = performance.timeOrigin + now;           // the same clock in a worker and on the page
    let wantStill = calm.state().still;
    if (!firstAt) firstAt = at;
    else {
      const gap = at - prevAt;
      if (gaps.length < 4000) gaps.push(gap);
      if (gap > 50 && hitches.length < 40) hitches.push([prevAt, gap]);
      wantStill = calm.push(at, gap);
    }
    prevAt = at; frames++;
    const real = (now - last) / 1000, dt = Math.min(0.05, real); last = now;
    ease = Math.max(0, Math.min(1, ease + (wantStill ? -real : real) / 0.6)); const k = 1 - Math.pow(0.0015, dt);
    env.motion += (env.target.motion - env.motion) * k; env.presence += (env.target.presence - env.presence) * k;
    if (phase === "intro" && env.motion > 0.98) setPhase("sustain");
    if (phase === "warp") { warp = Math.min(1, warp + dt / 0.85); if (warp >= 1) setPhase("done"); }
    const boost = (phase === "warp") ? (mode === "aurora" ? 6 : mode === "prism" ? 3 : mode === "waves" ? 2 : 0) : 0;
    t += (dt * cfg.speed * (0.25 + 0.75 * env.motion) + dt * warp * boost) * ease;
    if (ease > 0) drawMode();                            // eased to a still: no drawing, the frames go on being timed
    raf = nextFrame(frame);
  }
  function stats() {
    const s = gaps.slice().sort((a, b) => a - b), q = (p) => (s.length ? s[Math.min(s.length - 1, Math.floor(p * s.length))] : 0);
    return { frames, firstAt, lastAt: prevAt, median: q(0.5), p95: q(0.95), worst: s.length ? s[s.length - 1] : 0, over50: s.filter((g) => g > 50).length, hitches: hitches.slice(), calm: calm.state() };
  }

  const api = {
    init(o) {
      canvas = o.canvas; ctx = canvas.getContext("2d", { alpha: false });
      cfg = Object.assign({ amount: 1.0, speed: 1.0 }, PALS[o.theme] || PALS.darkroom); mode = o.mode;
      resize(o.w, o.h, o.dpr);
      if (o.still) { setPhase("sustain"); env.motion = 1; env.presence = 1; drawMode(); return; }
      // Alive and fully visible from frame one: no motion ramp, no fade-in.
      setPhase("intro"); env.motion = 1; env.presence = 1;
      last = performance.now(); raf = nextFrame(frame);
    },
    resize(o) { resize(o.w, o.h, o.dpr); },
    phase(o) { if (o.p === "warp") warp = 0; setPhase(o.p); },
    still() { stopFrame(raf); raf = 0; drawMode(); },          // one static frame: a still light field, not a blank hole
    stop() { stopFrame(raf); raf = 0; },
    frames() { return frames; },
    calm() { return calm.state(); },
    newCalm: makeCalm,                                   // (for the checks)
    stats,
  };
  if (inWorker) {
    // The page asks; the worker answers with what it was asked for. Its frame count goes to the page every 250 ms.
    scope.onmessage = (e) => {
      const m = e.data || {};
      if (m.type === "stats") scope.postMessage({ type: "stats", stats: stats() });
      else if (api[m.type]) api[m.type](m);
    };
    scope.setInterval(() => scope.postMessage({ type: "frames", frames }), 250);
  }
  return api;
}

/// The splash's three dark themes and their accent colours (the first paint's CSS in index.html has the same three).
const SL_THEMES = ["darkroom", "bluehour", "ember"];
const SL_ACCENT = { darkroom: "#b98cff", bluehour: "#5fd0c4", ember: "#f0916b" };

/// The words of the startup notices, keyed by id, in one table (#966; docs/design/startup-notices.md). A backend source sends an id
/// and any argument (the drive letter); the words live here. EVERY WORD IS A DRAFT FOR JW: they change here and nowhere else.
const SL_NOTICE_WORDS = {
  busy: { level: "warn", text: () => "Your computer is busy, so this may take a while. Closing other programs will help: Storylight is slowing down so it doesn't make things worse." },
  "catalog-rebuilt": { level: "warn", text: () => "Last time the catalog failed its check, so Storylight set it aside and is rebuilding it. Your photos are not touched." },
  "drive-offline": { level: "warn", ack: true, text: (a) => `Drive ${(a && a.drive) || "?"}: isn't connected. Its collections will show when it is.` },
};
/// A notice for the card from its id: { id, text, level } (an id with no words is not a notice).
function slNotice(id, args) {
  const w = SL_NOTICE_WORDS[id];
  return w ? { id, level: w.level, text: w.text(args || {}), ack: !!w.ack } : null;
}

/// The checklist's lines (#967): what the launch is waiting on. Past 5 s the splash fades the list in so the user can see whether progress is being
/// made or the app is stuck, and ask about the slow step. Each line's hover text says what the step is doing and why it can be slow. EVERY WORD IS A
/// DRAFT FOR JW. "develop" is listed only while the backend reports it (the GPU viewport loads during the splash: store question 204, 24a).
const SL_STEPS = [
  { id: "catalog", label: "Opening the catalog", hint: "Checking the catalog is intact and bringing it up to date; slow after a crash or on the first launch of a new version." },
  { id: "home", label: "Reading Home", hint: "Asking the catalog for Home's collections and counts; slow while the catalog is busy." },
  { id: "pictures", label: "Drawing Home's first pictures", hint: "Loading the pictures on Home's visible tiles; slow the first time, after the picture cache was cleared, or from a slow drive." },
  { id: "develop", label: "Getting Develop ready", hint: "Starting the graphics that Develop draws with; slow the first time on this computer." },
];

/// The checklist on the splash: one line per step with its state (waiting, running, done, failed) and its time. `update` takes the steps
/// as { id, state, ms }; a step it is not given is shown waiting, except "develop", which is listed only when given. `show(true)` fades it in.
function makeChecklist(holder) {
  const rows = new Map();
  const seconds = (ms) => (ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(1)} s`);
  function row(def) {
    let r = rows.get(def.id);
    if (!r) {
      const el = document.createElement("div");
      el.className = "sl-step";
      el.dataset.id = def.id;
      el.title = def.hint;
      el.innerHTML = '<span class="sl-step-mark"></span><span class="sl-step-label"></span><span class="sl-step-ms"></span>';
      el.querySelector(".sl-step-label").textContent = def.label;
      r = { el, mark: el.querySelector(".sl-step-mark"), ms: el.querySelector(".sl-step-ms") };
      rows.set(def.id, r);
    }
    return r;
  }
  return {
    update(steps) {
      const by = new Map((steps || []).map((s) => [s.id, s]));
      holder.textContent = "";
      for (const def of SL_STEPS) {
        const s = by.get(def.id);
        if (!s && def.id === "develop") continue;
        const r = row(def), state = s ? s.state : "waiting";
        r.el.dataset.state = state;
        r.mark.textContent = state === "done" ? "\u2713" : state === "failed" ? "!" : "";
        r.ms.textContent = s && state !== "waiting" ? seconds(s.ms) : "";
        holder.appendChild(r.el);
      }
    },
    show(on) { holder.classList.toggle("on", !!on); },
  };
}

/// The startup notice card (#966): one card on the splash that holds what is less than ideal about this launch, from any part of it.
/// A notice is { id, text, detail, level } ("info" or "warn", the amber mark); a source updates or clears its own by id. At most three show: a
/// fourth replaces the oldest info one (the oldest of all if none is info). The card fades in (300 ms) with its first notice and out when it
/// has none; its background is solid, so the field behind it does not show through (the CSS in index.html).
/// JW 2026-11-21 (236): a notice that is no longer true (the machine is not busy, the catalog is rebuilt) FADES OUT `linger` ms (2 s) after its source clears
/// it, and comes back at once if the source says it again; one that `ack` (a drive that is offline) stays until the user acknowledges it with OK,
/// whatever its source says. `pending()` lists the unacknowledged ones, which outlive the splash (slCarryOverHome).
function makeNoticeCard(holder, linger = 2000) {
  const list = [];
  const leaving = new Map();
  let clearTimer = 0;
  function drop(id) {
    clearTimeout(leaving.get(id)); leaving.delete(id);
    const at = list.findIndex((x) => x.id === id);
    if (at >= 0) { list.splice(at, 1); paint(); }
  }
  function paint() {
    clearTimeout(clearTimer);
    if (list.length) {
      holder.textContent = "";
      for (const n of list) {
        const el = document.createElement("div");
        el.className = `sl-notice ${n.level}`;
        el.dataset.id = n.id;
        el.textContent = n.text;
        if (n.detail) el.title = n.detail;
        if (n.ack) {
          const ok = document.createElement("button");
          ok.type = "button"; ok.className = "sl-notice-ok"; ok.textContent = "OK"; ok.title = "Got it";
          ok.addEventListener("click", (e) => { e.stopPropagation(); drop(n.id); });
          el.appendChild(ok);
        }
        holder.appendChild(el);
      }
      holder.classList.add("on");
    } else {
      holder.classList.remove("on");
      clearTimer = setTimeout(() => { if (!list.length) holder.textContent = ""; }, 320); // after the fade
    }
  }
  return {
    notice(n) {
      if (!n || !n.id) return;
      const rec = { id: String(n.id), text: String(n.text || ""), detail: n.detail ? String(n.detail) : "", level: n.level === "warn" ? "warn" : "info", ack: !!n.ack };
      clearTimeout(leaving.get(rec.id)); leaving.delete(rec.id); // said again: it stays
      const at = list.findIndex((x) => x.id === rec.id);
      if (at >= 0) list[at] = rec;
      else {
        if (list.length >= 3) { const old = list.findIndex((x) => x.level === "info"); list.splice(old >= 0 ? old : 0, 1); }
        list.push(rec);
      }
      paint();
    },
    /// Its source says it is over: it fades `after` ms (default: the card's linger, 2 s) later. An acknowledge-notice ignores this.
    clearNotice(id, after = linger) {
      id = String(id);
      const rec = list.find((x) => x.id === id);
      if (!rec || rec.ack || leaving.has(id)) return;
      if (after <= 0) drop(id); else leaving.set(id, setTimeout(() => drop(id), after));
    },
    pending() { return list.filter((x) => x.ack).map((x) => Object.assign({}, x)); },
  };
}

/// The notices that still need the user (an offline drive) outlive the splash: a small card over the app, with the same OK. One card, kept
/// by id, so a second splash (a preview) adds to it rather than stacking another.
function slCarryOverHome(recs) {
  if (!recs || !recs.length) return null;
  let holder = document.getElementById("sl-notices-home");
  if (!holder) {
    holder = document.createElement("div");
    holder.id = "sl-notices-home";
    holder.className = "sl-notices sl-over-home";
    document.body.appendChild(holder);
    holder._card = makeNoticeCard(holder);
  }
  for (const r of recs) holder._card.notice(r);
  return holder._card;
}

(function () {
  "use strict";
  const host = document.getElementById("sl-loading");
  if (!host) return;
  let canvas = document.getElementById("sl-field");
  const statusEl = document.getElementById("sl-status");
  const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;

  // ---- theme + mode (random per launch) --------------------------------
  // The theme was picked by the inline script in #sl-loading, before the first paint (its CSS still is in that theme).
  const THEMES = SL_THEMES, ACCENT = SL_ACCENT;
  const palKey = THEMES.includes(host.dataset.theme) ? host.dataset.theme : THEMES[(Math.random() * 3) | 0];
  host.dataset.theme = palKey;
  window.slSplashTheme = palKey;   // this launch's pick: the app's aurora follows it (#137)
  const MODES = ["aurora", "caustics", "waves", "prism"];
  const mode = MODES[(Math.random() * MODES.length) | 0];
  host.style.setProperty("--sl-accent", ACCENT[palKey]);

  // Budget the backing store by AREA, not by the display's pixel ratio. Every
  // mode here fills the whole canvas several times per frame (gradients in
  // aurora/prism, ~48 additive full-width strokes in waves), so cost scales with
  // the backing store and nothing else. On a 4K panel at 175% that store is
  // 3839x2159 = 8.3 MP, and `waves` measured **23 fps** there against 60 fps at
  // 2.7 MP — a third of the refresh rate, on an idle machine, before the app's
  // own startup work competes for the same GPU. Nothing in a soft light field
  // needs device pixels (the wordmark is DOM text, which stays crisp either
  // way), so cap the area and let CSS scale the canvas up.
  const MAX_PX = 2.6e6;
  function size() {
    let dpr = Math.min(2, devicePixelRatio || 1);
    const w = Math.max(1, innerWidth || 800), h = Math.max(1, innerHeight || 600);
    const over = Math.sqrt(MAX_PX / (w * h * dpr * dpr));
    if (over < 1) dpr = Math.max(0.6, dpr * over);
    return { w, h, dpr };
  }

  // ---- the field: in a worker where one can be made, else on this thread ----
  let worker = null, field = null, frames = 0, statsWaiter = null;
  const where = () => (worker ? "in a worker" : "on the page's thread");
  function send(type, extra) {
    const m = Object.assign({ type }, extra || {});
    if (worker) worker.postMessage(m); else if (field && field[type]) field[type](m);
  }
  function startOnPage(still) {
    field = fieldProgram(window, false);
    field.init(Object.assign({ canvas, theme: palKey, mode, still }, size()));
  }
  function startInWorker() {
    const url = URL.createObjectURL(new Blob([`(${fieldProgram.toString()})(self, true);`], { type: "text/javascript" }));
    const w = new Worker(url);
    URL.revokeObjectURL(url);
    const off = canvas.transferControlToOffscreen();
    w.onmessage = (e) => {
      const m = e.data || {};
      if (m.type === "frames") frames = m.frames;
      else if (m.type === "stats" && statsWaiter) { const f = statsWaiter; statsWaiter = null; f(m.stats); }
    };
    w.onerror = () => {
      // The worker could not run the program: put a fresh canvas in the transferred one's place and draw on this thread.
      try { w.terminate(); } catch (_) {}
      worker = null;
      const fresh = document.createElement("canvas");
      fresh.id = "sl-field";
      canvas.replaceWith(fresh);
      canvas = fresh;
      if (!done) startOnPage(reduce);
    };
    w.postMessage(Object.assign({ type: "init", canvas: off, theme: palKey, mode, still: false }, size()), [off]);
    worker = w;
  }
  function start() {
    if (!reduce && typeof Worker === "function" && typeof OffscreenCanvas === "function" && canvas.transferControlToOffscreen) {
      try { startInWorker(); return; } catch (_) { worker = null; }
    }
    startOnPage(reduce);
  }
  addEventListener("resize", onResize);
  function onResize() { send("resize", size()); }
  function frameCount() { return worker ? frames : field ? field.frames() : 0; }
  function stats() {
    if (!worker) return Promise.resolve(field ? field.stats() : null);
    return new Promise((resolve) => { statsWaiter = resolve; worker.postMessage({ type: "stats" }); setTimeout(() => { if (statsWaiter === resolve) { statsWaiter = null; resolve(null); } }, 500); });
  }
  // The log line goes the way the page's own lines do (bus.js): a bus request on "ui.log.add". (`log_ui` is no longer a backend command, so the
  // splash's lines never reached the log until this was fixed, 2026-11-21.) An id the backend accepts is a v4 UUID.
  function logId() {
    if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
    const b = crypto.getRandomValues(new Uint8Array(16));
    b[6] = (b[6] & 0x0f) | 0x40; b[8] = (b[8] & 0x3f) | 0x80;
    const h = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
    return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
  }
  function log(msg) {
    try {
      const inv = tauriInvoke();
      if (inv) Promise.resolve(inv("bus_request", { topic: "ui.log.add", payload: { level: "info", msg }, id: logId() })).catch(() => {});
    } catch (_) {}
  }
  /// How the splash ran, in the log, so JW's own launches measure it: when its first frame came (after the page began),
  /// how many frames it drew, and its frame gaps (a smooth 60 Hz is ~16.7 ms; a gap over 50 ms is a visible hitch). Each hitch
  /// is listed with its time of day on the log's own clock, so it lines up with what the backend was doing then.
  function hitchList(hs) {
    if (!hs || !hs.length) return "";
    const two = (n) => String(n).padStart(2, "0");
    const clock = (ms) => { const d = new Date(ms); return `${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}.${String(d.getMilliseconds()).padStart(3, "0")}`; };
    return ", at " + hs.map(([at, g]) => `${clock(at)} (${Math.round(g)} ms)`).join(", ");
  }
  function logHowItRan() {
    return stats().then((s) => {
      if (!s || !s.frames) { log(`splash: drawn ${where()}; no animated frames (${reduce ? "reduced motion" : "none came"})`); return; }
      const first = Math.round(s.firstAt - performance.timeOrigin), secs = ((s.lastAt - s.firstAt) / 1000).toFixed(1), r = (v) => v.toFixed(1);
      log(`splash: drawn ${where()}; first frame ${first} ms after the page began; ${s.frames} frames in ${secs} s; frame gap median ${r(s.median)} ms${s.calm && s.calm.eases ? `, eased to a still ${s.calm.eases}x (resumed ${s.calm.resumes}x)` : ""}, 95th ${r(s.p95)} ms, worst ${r(s.worst)} ms; ${s.over50} gap(s) over 50 ms${hitchList(s.hitches)}`);
    }).catch(() => {});
  }
  function backendMayGoOn() {
    try {
      const inv = window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke;
      if (inv) Promise.resolve(inv("splash_done")).catch(() => {});
    } catch (_) {}
  }

  // ---- what the backend says about the launch (#966, #967) -----------------------------------------------------------
  // One poll, every 250 ms from the start (`splash_progress`: lock-free, no catalog, so the page's startup gate lets it through at once): the
  // backend's load steps with their times, whether the load work is done, its notices, and whether OTHER programs are busy.
  const card = makeNoticeCard(document.getElementById("sl-notices") || document.createElement("div"));
  const checklist = makeChecklist(document.getElementById("sl-steps") || document.createElement("div"));
  let backend = { steps: [], loaded: false, notices: [], others_busy: false };
  // Home's own two steps belong to the page: reading Home ends when Home has drawn (finish()), then its first pictures load.
  const pageSteps = { home: { state: "running", t0: performance.now(), t1: 0 }, pictures: { state: "waiting", t0: 0, t1: 0 } };
  const finished = new Set(); // notices whose source is done with them: the poll does not bring them back
  let pollTimer = 0, checklistTimer = 0, picTimer = 0;
  function tauriInvoke() { try { return window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke; } catch (_) { return null; } }
  function pageStep(id) {
    const s = pageSteps[id];
    return { id, state: s.state, ms: s.state === "waiting" ? 0 : Math.round((s.t1 || performance.now()) - s.t0) };
  }
  function paintChecklist() {
    checklist.update((backend.steps || []).concat([pageStep("home"), pageStep("pictures")]));
  }
  function applyProgress() {
    if (backend.others_busy) card.notice(slNotice("busy")); else card.clearNotice("busy"); // fades 2 s after the machine stops being busy
    const catalogDone = (backend.steps || []).some((s) => s.id === "catalog" && s.state !== "running");
    for (const n of backend.notices || []) {
      if (finished.has(n.id)) continue;
      const rec = slNotice(n.id, { drive: n.arg });
      if (!rec) continue;
      if (n.id === "catalog-rebuilt" && catalogDone) { card.notice(rec); card.clearNotice(n.id); finished.add(n.id); } // the rebuild is done: it fades 2 s later
      else card.notice(rec);
    }
    paintChecklist();
  }
  function poll() {
    const inv = tauriInvoke();
    if (!inv || done) return;
    Promise.resolve(inv("splash_progress")).then((p) => { if (p && !done) { backend = p; applyProgress(); } }, () => {});
  }
  /// Home's first pictures: done when the pictures on the tiles have loaded (or failed to).
  function watchPictures() {
    const s = pageSteps.pictures;
    s.state = "running"; s.t0 = performance.now();
    const check = () => {
      if (!Array.from(document.querySelectorAll("#home-body img")).every((i) => i.complete)) return;
      s.state = "done"; s.t1 = performance.now();
      clearInterval(picTimer);
      paintChecklist();
    };
    picTimer = setInterval(check, 200);
    check();
  }

  // ---- lifecycle -------------------------------------------------------
  // The timer cycles these whatever the app is doing, so each must be true while it waits: it opens the window and then reads the catalog's
  // Home data (home_data), and nothing else (no thumbnail is warmed). "Ready" is not here: only finish() says that, when Home has drawn.
  const STATUS = ["Preparing your library", "Reading the catalog"];
  let statusI = 0, statusTimer = 0;
  function cycleStatus() { if (statusEl && statusI < STATUS.length - 1) { statusEl.textContent = STATUS[++statusI]; } }

  const started = performance.now();
  const MIN_MS = 5000;       // guaranteed reading beat — the splash holds >= 5s even if the app is ready sooner
  const MAX_MS = 14000;      // safety: never hang the app behind the splash (room for a slow first open)
  let finishing = false, done = false, safetyTimer = 0;

  // Drop the resize listener too: without it, every window resize for the rest of
  // the session re-allocated a multi-megapixel backing store on a canvas that is
  // no longer in the document. The backend's held work (the GPU viewport, the chores) goes on once the splash has gone.
  function cleanup() {
    if (done) return; done = true;
    clearInterval(statusTimer); clearTimeout(safetyTimer); clearInterval(pollTimer); clearTimeout(checklistTimer); clearInterval(picTimer); removeEventListener("resize", onResize);
    slCarryOverHome(card.pending()); // an offline drive waits for his OK, over Home
    logHowItRan().then(() => {
      if (worker) { try { worker.terminate(); } catch (_) {} worker = null; } else if (field) field.stop();
      if (host && host.parentNode) host.parentNode.removeChild(host);
      backendMayGoOn();
    });
  }

  function playOut() {
    if (statusEl) statusEl.textContent = "Ready";
    // Nothing to resolve INTO when the field is not moving (reduced motion): the quiet exit. A field eased to a still (#966) keeps its phase: the
    // warp advances with no drawing, and the overlay fades over the frozen frame.
    if (reduce) { host.classList.add("sl-hide"); setTimeout(cleanup, 420); return; }
    send("phase", { p: "warp" });               // short resolve (streaks / bloom / swell)
    setTimeout(() => host.classList.add("sl-hide"), 320);   // fade the overlay to reveal the app
    setTimeout(cleanup, 320 + 780);
  }

  // Home has drawn: the splash goes once 5 s have passed (MIN_MS). It does NOT wait for the load work (JW 2026-11-21, 24c: a launch held 14.4 s behind a
  // 6.9 s GPU viewport start while Home was ready at 5.5 s): the viewport keeps starting at low priority and finishes behind the splash. The
  // backend's `loaded` only feeds the checklist's "Getting Develop ready" line. MAX_MS is the safety if Home never draws.
  function finish() {
    if (finishing) return; finishing = true;
    pageSteps.home.state = "done"; pageSteps.home.t1 = performance.now();
    watchPictures();
    const wait = Math.max(0, MIN_MS - (performance.now() - started));
    setTimeout(() => { log(`splash: ends ${((performance.now() - started) / 1000).toFixed(1)} s after it began: Home has drawn and ${MIN_MS / 1000} s have passed`); playOut(); }, wait);
  }

  // Fatal startup: hold the intro up (no outro), replace the status line with the
  // error message, and offer an OK button that quits. main.js calls this when the
  // backend reports a startup_error, so the app explains itself in place instead
  // of flashing through the outro to a broken screen.
  function showError(msg, onAck) {
    finishing = true;              // block finish() AND the safety-net outro below
    clearTimeout(safetyTimer);
    clearInterval(statusTimer);    // stop the "Preparing… / Ready" cycling
    send("still");                 // nothing to animate while the message waits for OK (SHL-46)
    if (statusEl) {
      statusEl.textContent = msg || "Storylight couldn't start.";
      statusEl.classList.add("sl-error");
    }
    if (onAck) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "sl-ok";
      btn.textContent = "OK";
      btn.addEventListener("click", onAck);
      (host.querySelector(".sl-splash") || host).appendChild(btn);
      btn.focus();
    }
  }

  window.SLLoading = { finish: finish, error: showError, frames: frameCount, where, stats, notice: card.notice, clearNotice: card.clearNotice, noticeById: (id, args) => card.notice(slNotice(id, args)) };

  // ---- boot ------------------------------------------------------------
  start();
  statusTimer = setInterval(cycleStatus, 900);
  paintChecklist();
  pollTimer = setInterval(poll, 250); poll();
  checklistTimer = setTimeout(() => { if (!done) { paintChecklist(); checklist.show(true); } }, Math.max(0, 5000 - (performance.now() - started)));   // still up after 5 s: the checklist fades in
  safetyTimer = setTimeout(() => { if (!finishing) finish(); }, MAX_MS);  // safety net
})();
