// The aurora (#137): a slow two-colour glow behind Welcome and the Library, its colours picked from the photos on screen.
// Off in Develop and full-view (the background stays neutral there), off when the setting says Plain, and still when
// Storylight is not the front window, under reduced motion, or when the machine is struggling (the splash's #136 gate).
// Cost target at 2181x1199 @1.75: GPU 5%, CPU 0.2%. So: a canvas of at most 60,000 pixels scaled up by CSS, 4 redraws a second
// on a timer (never requestAnimationFrame), no backdrop blur anywhere (the panels are plain see-through rgba).
(function () {
  const KEY = "auroraBackground";          // "aurora" (default) | "plain"
  const MAX_PX = 60000, FPS = 4, EASE_MS = 3000, HEALTH_FLOOR = 1.5;
  const reduce = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

  // ---- colour: sRGB -> OKLCH ------------------------------------------------
  function lin(c) { c /= 255; return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4); }
  function oklch(r, g, b) {
    const R = lin(r), G = lin(g), B = lin(b);
    const l = Math.cbrt(0.4122214708 * R + 0.5363325363 * G + 0.0514459929 * B);
    const m = Math.cbrt(0.2119034982 * R + 0.6806995451 * G + 0.1073969566 * B);
    const s = Math.cbrt(0.0883024619 * R + 0.2817188376 * G + 0.6299787005 * B);
    const L = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    const a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    const bb = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    return { L, C: Math.hypot(a, bb), h: ((Math.atan2(bb, a) * 180 / Math.PI) + 360) % 360 };
  }
  function toRgb(L, C, h) {                // OKLCH -> sRGB 0..255 (clamped)
    const a = C * Math.cos(h * Math.PI / 180), b = C * Math.sin(h * Math.PI / 180);
    const l = Math.pow(L + 0.3963377774 * a + 0.2158037573 * b, 3);
    const m = Math.pow(L - 0.1055613458 * a - 0.0638541728 * b, 3);
    const s = Math.pow(L - 0.0894841775 * a - 1.2914855480 * b, 3);
    const R = 4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s;
    const G = -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s;
    const B = -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s;
    const enc = (v) => { v = Math.max(0, Math.min(1, v)); return Math.round(255 * (v <= 0.0031308 ? 12.92 * v : 1.055 * Math.pow(v, 1 / 2.4) - 0.055)); };
    return [enc(R), enc(G), enc(B)];
  }

  // ---- the picker: samples are 48x48 RGBA arrays, one per visible thumbnail ----
  // Leave out blown (all three channels >= 238), near-black (L < 0.25), near-white (L > 0.9) and greys (C < 0.035). Vote into
  // 36 hue bins weighted by C^2, smooth with the neighbours. A is the strongest bin; B the strongest at least 50 degrees from A
  // holding at least 3% of A's weight, else it leans 40 degrees off A. Both are calmed: L 0.62, C capped at 0.12.
  function pick(samples) {
    const bins = new Array(36).fill(0);
    for (const px of samples) {
      for (let i = 0; i + 3 < px.length; i += 4) {
        const r = px[i], g = px[i + 1], b = px[i + 2];
        if (px[i + 3] < 128) continue;
        if (r >= 238 && g >= 238 && b >= 238) continue;
        const o = oklch(r, g, b);
        if (o.L < 0.25 || o.L > 0.9 || o.C < 0.035) continue;
        bins[Math.floor(o.h / 10) % 36] += o.C * o.C;
      }
    }
    const sm = bins.map((v, i) => 0.5 * v + 0.25 * bins[(i + 35) % 36] + 0.25 * bins[(i + 1) % 36]);
    let ai = 0;
    for (let i = 1; i < 36; i++) if (sm[i] > sm[ai]) ai = i;
    if (!(sm[ai] > 0)) return null;        // nothing coloured on screen: keep what we have
    const dist = (x, y) => { const d = Math.abs(x - y) % 360; return d > 180 ? 360 - d : d; };
    let bi = -1;
    for (let i = 0; i < 36; i++) {
      if (dist(i * 10 + 5, ai * 10 + 5) < 50 || sm[i] < 0.03 * sm[ai]) continue;
      if (bi < 0 || sm[i] > sm[bi]) bi = i;
    }
    const hA = ai * 10 + 5, hB = bi >= 0 ? bi * 10 + 5 : (hA + 40) % 360;
    return { hA, hB, L: 0.62, C: 0.12 };
  }

  // ---- state (inside the closure: not module-level) ---------------------------
  let cur = { hA: 40, hB: 220, L: 0.62, C: 0.08 };   // the neutral start: a dim warm/cool pair
  let from = cur, target = cur, easeStart = 0;
  let canvas = null, ctx = null, timer = 0, sigLast = "", pickTimer = 0, healthRed = false, w = 0, h = 0, t0 = 0;
  const motes = [];
  for (let i = 0; i < 22; i++) motes.push({ x: Math.random(), y: Math.random(), r: 0.6 + Math.random() * 1.6, p: Math.random() * 6.28, s: 0.02 + Math.random() * 0.04 });

  function mode() { try { return localStorage.getItem(KEY) === "plain" ? "plain" : "aurora"; } catch (e) { return "aurora"; } }
  function screenOk() {
    try {
      const st = SL.getState();
      const scr = st.view.screen;
      if (scr !== "home" && scr !== "library") return false;
      if (st.view.library && st.view.library.full) return false;   // full-view: neutral
      return true;
    } catch (e) { return false; }
  }
  function wanted() { return mode() === "aurora" && screenOk() && !healthRed; }
  function animating() { return wanted() && !reduce && !document.hidden && document.hasFocus(); }

  function ensureCanvas() {
    if (canvas) return;
    canvas = document.createElement("canvas");
    canvas.id = "aurora-sky";
    canvas.setAttribute("aria-hidden", "true");
    document.body.insertBefore(canvas, document.body.firstChild);
    ctx = canvas.getContext("2d");
    size();
  }
  function size() {
    if (!canvas) return;
    const vw = Math.max(1, innerWidth), vh = Math.max(1, innerHeight);
    const k = Math.min(1, Math.sqrt(MAX_PX / (vw * vh)));
    w = Math.max(8, Math.floor(vw * k)); h = Math.max(8, Math.floor(vh * k));
    canvas.width = w; canvas.height = h;
  }

  function hueLerp(a, b, t) { let d = ((b - a + 540) % 360) - 180; return (a + d * t + 360) % 360; }
  function easeNow(now) {
    const t = Math.max(0, Math.min(1, (now - easeStart) / EASE_MS));
    const e = t * t * (3 - 2 * t);
    cur = { hA: hueLerp(from.hA, target.hA, e), hB: hueLerp(from.hB, target.hB, e), L: from.L + (target.L - from.L) * e, C: from.C + (target.C - from.C) * e };
  }

  function draw(now) {
    if (!ctx) return;
    easeNow(now);
    const t = (now - t0) / 1000;
    ctx.globalCompositeOperation = "source-over";
    ctx.fillStyle = "#121216";
    ctx.fillRect(0, 0, w, h);
    const slow = reduce ? 0 : 1;
    const breathe = 1 + 0.12 * Math.sin(t * 0.21) * slow;
    const dh = 18 * Math.sin(t * 0.13) * slow;                    // +-18 degrees of slow hue change
    const gel = (hue, cx, cy, rad, alpha) => {
      const [r, g, b] = toRgb(cur.L, cur.C, (hue + dh + 360) % 360);
      const gr = ctx.createRadialGradient(cx, cy, 0, cx, cy, rad);
      gr.addColorStop(0, `rgba(${r},${g},${b},${alpha})`);
      gr.addColorStop(1, `rgba(${r},${g},${b},0)`);
      ctx.fillStyle = gr; ctx.fillRect(0, 0, w, h);
    };
    const R = Math.max(w, h) * 0.7 * breathe;
    gel(cur.hA, w * (0.28 + 0.10 * Math.sin(t * 0.09) * slow), h * (0.35 + 0.08 * Math.cos(t * 0.07) * slow), R, 0.62);
    gel(cur.hB, w * (0.74 + 0.10 * Math.cos(t * 0.08) * slow), h * (0.68 + 0.08 * Math.sin(t * 0.06) * slow), R * 0.9, 0.5);
    ctx.fillStyle = "rgba(255,255,255,0.10)";
    for (const m of motes) {
      const x = ((m.x + Math.sin(t * m.s + m.p) * 0.03 * slow) % 1 + 1) % 1, y = ((m.y + Math.cos(t * m.s * 0.8 + m.p) * 0.03 * slow) % 1 + 1) % 1;
      ctx.beginPath(); ctx.arc(x * w, y * h, m.r * (w / 300), 0, 6.283); ctx.fill();
    }
  }

  function tick() { if (animating()) draw(performance.now()); }
  function sync() {
    const on = wanted();
    document.body.classList.toggle("aurora-on", on);
    if (on) { ensureCanvas(); draw(performance.now()); }
    if (canvas) canvas.style.display = on ? "block" : "none";
    const run = animating();
    if (run && !timer) timer = setInterval(tick, 1000 / FPS);
    else if (!run && timer) { clearInterval(timer); timer = 0; }
    if (on) schedulePick();
  }

  // ---- reading the photos on screen ----------------------------------------------
  function visibleImgs() {
    const root = document.querySelector(document.getElementById("view-library") && document.getElementById("view-library").classList.contains("active") ? "#view-library" : "#view-home");
    if (!root) return [];
    const out = [];
    for (const im of root.querySelectorAll("img")) {
      if (!im.complete || !im.naturalWidth) continue;
      const r = im.getBoundingClientRect();
      if (r.width < 24 || r.height < 24 || r.bottom < 0 || r.top > innerHeight || r.right < 0 || r.left > innerWidth) continue;
      out.push(im);
      if (out.length >= 60) break;
    }
    return out;
  }
  let scratch = null, sctx = null;
  function sample(im) {
    if (!scratch) { scratch = document.createElement("canvas"); scratch.width = scratch.height = 48; sctx = scratch.getContext("2d", { willReadFrequently: true }); }
    try { sctx.clearRect(0, 0, 48, 48); sctx.drawImage(im, 0, 0, 48, 48); return sctx.getImageData(0, 0, 48, 48).data; } catch (e) { return null; }
  }
  function repick() {
    pickTimer = 0;
    if (!wanted()) return;
    const imgs = visibleImgs();
    const sig = imgs.map((im) => im.currentSrc || im.src).join("|");
    if (sig === sigLast) return;
    sigLast = sig;
    const p = pick(imgs.map(sample).filter(Boolean));
    if (!p) return;
    from = cur; target = p; easeStart = performance.now();
    if (!animating()) { cur = p; draw(performance.now()); }
  }
  function schedulePick() { if (!pickTimer) pickTimer = setTimeout(repick, 600); }

  // ---- the machine is struggling: stand down on a red health band (the splash's #136 gate) ------
  try {
    const ev = window.__TAURI__ && window.__TAURI__.event;
    if (ev && ev.listen) ev.listen("health://tick", (e) => {
      const p = e && e.payload; let s = p && typeof p.score === "number" ? p.score : null;
      const hh = p && p.health;
      if (hh) { const pts = ["processor", "memory", "gpu"].map((k) => hh[k] && hh[k].score && hh[k].score.points).filter((v) => typeof v === "number"); if (pts.length) s = Math.min(...pts); }
      const red = typeof s === "number" && s < HEALTH_FLOOR;
      if (red !== healthRed) { healthRed = red; sync(); }
    }).catch(() => {});
  } catch (e) {}

  window.addEventListener("resize", () => { size(); if (wanted()) draw(performance.now()); });
  window.addEventListener("focus", sync); window.addEventListener("blur", sync);
  document.addEventListener("visibilitychange", sync);
  if (typeof SL !== "undefined" && SL.render) SL.render((next, prev) => { if (next.view.library !== prev.view.library || next.view.screen !== prev.view.screen) sync(); });
  setInterval(() => { if (wanted()) schedulePick(); }, 2500);   // thumbnails arrive late: look again now and then (cheap: nothing changes, nothing is read)

  // Settings: Background = Aurora | Plain
  function setMode(v) { try { localStorage.setItem("auroraBackground", v === "plain" ? "plain" : "aurora"); } catch (e) {} sigLast = ""; sync(); }
  document.addEventListener("change", (e) => { if (e.target && e.target.id === "aurora-setting") setMode(e.target.value); });
  const sel = document.getElementById("aurora-setting");
  if (sel) sel.value = mode();

  window.slAurora = { pick, oklch, setMode, mode, state: () => ({ cur, target, on: document.body.classList.contains("aurora-on"), running: !!timer, canvasPx: canvas ? canvas.width * canvas.height : 0 }), resync: sync };
  sync();
})();
