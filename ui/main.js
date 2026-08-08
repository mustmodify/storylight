// Storylight Phase 0 UI.
const { invoke } = window.__TAURI__.core;
const { open } = window.__TAURI__.dialog;

const viewportEl = document.getElementById("viewport");
const statsEl = document.getElementById("stats");
const filenameEl = document.getElementById("filename");
const exposureEl = document.getElementById("exposure");
const contrastEl = document.getElementById("contrast");
const exposureOut = document.getElementById("exposure-out");
const contrastOut = document.getElementById("contrast-out");

// Keep the native viewport window glued to the #viewport div.
function syncViewportRect() {
  const r = viewportEl.getBoundingClientRect();
  invoke("set_viewport_rect", { x: r.x, y: r.y, w: r.width, h: r.height }).catch(
    (e) => (statsEl.textContent = `viewport error: ${e}`)
  );
}
new ResizeObserver(syncViewportRect).observe(viewportEl);
window.addEventListener("DOMContentLoaded", syncViewportRect);

document.getElementById("open").addEventListener("click", async () => {
  const path = await open({
    multiple: false,
    filters: [
      {
        name: "Raw / image files",
        extensions: ["cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "dng", "pef", "srw"],
      },
    ],
  });
  if (!path) return;
  statsEl.textContent = "Decoding…";
  try {
    const res = await invoke("open_image", { path });
    filenameEl.textContent = path.split(/[\\/]/).pop();
    statsEl.textContent = `Image: ${res.width}×${res.height} (half-res preview)\nDecode: ${res.decode_ms.toFixed(0)} ms`;
  } catch (e) {
    statsEl.textContent = `Open failed: ${e}`;
  }
});

// Slider → render, with latency readout. Coalesce while a render is in flight
// so a fast slider drag doesn't queue stale frames.
let rendering = false;
let pending = null;

async function pushParams() {
  const params = {
    exposure: parseFloat(exposureEl.value),
    contrast: parseFloat(contrastEl.value) / 100,
  };
  exposureOut.textContent = `${params.exposure.toFixed(2)} EV`;
  contrastOut.textContent = `${Math.round(params.contrast * 100)}`;

  if (rendering) {
    pending = params;
    return;
  }
  rendering = true;
  try {
    const t0 = performance.now();
    const res = await invoke("set_params", params);
    const roundtrip = performance.now() - t0;
    statsEl.textContent = `Render: ${res.latency_ms.toFixed(1)} ms core\nRound-trip: ${roundtrip.toFixed(1)} ms`;
  } catch (e) {
    if (!String(e).includes("viewport not ready"))
      statsEl.textContent = `Render failed: ${e}`;
  } finally {
    rendering = false;
    if (pending) {
      pending = null;
      pushParams();
    }
  }
}

exposureEl.addEventListener("input", pushParams);
contrastEl.addEventListener("input", pushParams);
