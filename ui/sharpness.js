// Show Sharpness (TODO #164, docs/design/focus-map.md §6a): the sharpness map
// over every photo on screen that can show it, toggled by the `sharpness` key
// (S by default) on any screen.
//
// Each photo gets two layers over its <img data-path>: the shades (one hue,
// opacity = strength: tack sharp strongest, then sharp, then good) and the
// can't-tell cells, which blink. Both are CSS mask-images filled with
// var(--sharp-hue), so a colour change redraws nothing. Maps are measured on
// demand by `sharpness_overlay`, only for photos near the screen, a couple at
// a time. Develop's photo is a native window above the page and is drawn by
// its own shader.

let sharpnessShown = false;
const sharpMaps = new Map(); // path -> Promise<{strength, cantTell} | null> (mask URLs)
const SHARP_SCALE = 4; // mask pixels per cell, so the browser's smoothing stays inside a cell
const SHARP_AT_ONCE = 2; // matches the backend's own limit
let sharpInFlight = 0;
const sharpQueue = []; // paths waiting for a map, nearest-the-screen first

/// The two mask images of one map, upright. A raster is in the frame's stored
/// orientation; thumbnails are upright, so turn it by the EXIF orientation.
function sharpMasks(o) {
  const turned = o.orientation === 6 || o.orientation === 8;
  const w = (turned ? o.rows : o.cols) * SHARP_SCALE;
  const h = (turned ? o.cols : o.rows) * SHARP_SCALE;
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  const toUrl = (values) => {
    const img = ctx.createImageData(w, h);
    for (let y = 0; y < o.rows; y++) {
      for (let x = 0; x < o.cols; x++) {
        const a = values[y * o.cols + x];
        if (!a) continue;
        // Where stored cell (x, y) lands once upright.
        let ux = x, uy = y;
        if (o.orientation === 3) { ux = o.cols - 1 - x; uy = o.rows - 1 - y; }
        else if (o.orientation === 6) { ux = o.rows - 1 - y; uy = x; }
        else if (o.orientation === 8) { ux = y; uy = o.cols - 1 - x; }
        for (let dy = 0; dy < SHARP_SCALE; dy++) {
          let i = ((uy * SHARP_SCALE + dy) * w + ux * SHARP_SCALE) * 4;
          for (let dx = 0; dx < SHARP_SCALE; dx++, i += 4) img.data[i + 3] = a;
        }
      }
    }
    ctx.putImageData(img, 0, 0);
    return canvas.toDataURL();
  };
  return { strength: toUrl(o.strength), cantTell: toUrl(o.cant_tell) };
}

function sharpMapFor(path) {
  if (!sharpMaps.has(path)) {
    sharpMaps.set(
      path,
      new Promise((resolve) => {
        sharpQueue.push({ path, resolve });
        pumpSharpQueue();
      })
    );
  }
  return sharpMaps.get(path);
}

function pumpSharpQueue() {
  while (sharpInFlight < SHARP_AT_ONCE && sharpQueue.length) {
    const { path, resolve } = sharpQueue.shift();
    sharpInFlight++;
    invoke("sharpness_overlay", { path })
      .then((o) => resolve(o ? sharpMasks(o) : null))
      .catch((e) => {
        slog(`sharpness map failed for ${path}: ${e}`, "warn");
        sharpMaps.delete(path); // let a later look try again
        resolve(null);
      })
      .finally(() => {
        sharpInFlight--;
        pumpSharpQueue();
      });
  }
}

/// Put (or keep) the two layers over one photo, sized to its <img>.
async function paintSharpOver(img) {
  const host = img.parentElement;
  if (!host || host.querySelector(":scope > .sharp-layer")) return;
  const path = img.dataset.path;
  const masks = await sharpMapFor(path);
  if (!masks || !sharpnessShown || !img.isConnected || host.querySelector(":scope > .sharp-layer")) return;
  if (getComputedStyle(host).position === "static") host.style.position = "relative";
  const fit = getComputedStyle(img).objectFit;
  const size = fit === "cover" || fit === "contain" ? fit : "100% 100%";
  for (const [cls, url] of [["sharp-shades", masks.strength], ["sharp-cant", masks.cantTell]]) {
    const d = document.createElement("div");
    d.className = `sharp-layer ${cls}`;
    d.style.maskImage = d.style.webkitMaskImage = `url(${url})`;
    d.style.maskSize = d.style.webkitMaskSize = size;
    host.appendChild(d);
  }
  placeSharpLayers(img);
  sharpResize.observe(img);
}

/// Line the layers up with the image box (the img need not fill its parent).
function placeSharpLayers(img) {
  const host = img.parentElement;
  if (!host) return;
  for (const d of host.querySelectorAll(":scope > .sharp-layer")) {
    d.style.left = `${img.offsetLeft}px`;
    d.style.top = `${img.offsetTop}px`;
    d.style.width = `${img.offsetWidth}px`;
    d.style.height = `${img.offsetHeight}px`;
  }
}
const sharpResize = new ResizeObserver((entries) => entries.forEach((e) => placeSharpLayers(e.target)));

// Only photos near the screen are measured; the rest wait until scrolled to.
const sharpNear = new IntersectionObserver(
  (entries) => {
    for (const e of entries) {
      if (e.isIntersecting && sharpnessShown) {
        sharpNear.unobserve(e.target);
        paintSharpOver(e.target);
      }
    }
  },
  { rootMargin: "100% 0px" }
);

const SHARP_TARGETS = "img.thumb[data-path], #analysis-photo img[data-path]";

function watchSharpTargets() {
  document.querySelectorAll(SHARP_TARGETS).forEach((img) => {
    if (!img.dataset.path || img.parentElement?.querySelector(":scope > .sharp-layer")) return;
    // A pile on the grid is a stack of sheets; only the top one shows.
    const sheet = img.closest(".sheet");
    if (sheet && sheet.nextElementSibling?.classList.contains("sheet")) return;
    sharpNear.observe(img);
  });
}

// Screens re-render their grids; pick up new photos while shown.
let sharpRescan = 0;
const sharpDom = new MutationObserver(() => {
  if (!sharpnessShown || sharpRescan) return;
  sharpRescan = requestAnimationFrame(() => {
    sharpRescan = 0;
    watchSharpTargets();
  });
});

function setSharpnessShown(on) {
  sharpnessShown = on;
  document.body.classList.toggle("show-sharpness", on);
  if (on) {
    watchSharpTargets();
    sharpDom.observe(document.body, { childList: true, subtree: true });
  } else {
    sharpDom.disconnect();
    sharpNear.disconnect();
    sharpResize.disconnect();
    // Requests not yet sent are dropped; finished maps stay for the next toggle.
    for (const q of sharpQueue.splice(0)) {
      sharpMaps.delete(q.path);
      q.resolve(null);
    }
    document.querySelectorAll(".sharp-layer").forEach((d) => d.remove());
  }
  if (typeof developSharpness === "function") developSharpness(on);
  slog(`sharpness ${on ? "shown" : "hidden"}`);
}

function toggleSharpness() {
  setSharpnessShown(!sharpnessShown);
}

document.addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey || e.repeat) return;
  const t = e.target;
  if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
  if (document.querySelector("dialog[open]") || keymapCapture) return;
  const keys = (KEYMAP.sharpness || []).map((k) => k.toLowerCase());
  if (!keys.includes(e.key.toLowerCase())) return;
  e.preventDefault();
  toggleSharpness();
});

// Develop: the photo is a native window above the page, so its overlay is
// drawn by the display shader (`develop_sharpness`). The render thread has no
// timer, so the page drives the blink.
const SHARP_BLINK_MS = 600; // half of .sharp-cant's 1.2 s cycle
let sharpBlinkTimer = 0;
let sharpBlinkVisible = true;

function developSharpness(on) {
  clearInterval(sharpBlinkTimer);
  sharpBlinkTimer = 0;
  sharpBlinkVisible = true;
  const here = activeViewName() === "develop";
  const path = on && here ? currentDevelopPath : null;
  invoke("develop_sharpness", { path, shown: on, blink: true }).catch((e) => slog(`sharpness in Develop failed: ${e}`, "warn"));
  if (!on) return;
  sharpBlinkTimer = setInterval(() => {
    if (activeViewName() !== "develop") return;
    sharpBlinkVisible = !sharpBlinkVisible;
    invoke("develop_sharpness", { path: null, shown: true, blink: sharpBlinkVisible }).catch(() => {});
  }, SHARP_BLINK_MS);
}

/// A photo has opened in Develop (or Develop was shown): its map, if shown.
function developSharpnessRefresh() {
  if (sharpnessShown) developSharpness(true);
}
