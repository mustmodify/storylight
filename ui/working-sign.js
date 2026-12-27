// The working sign (#1170): while an edit is not yet on screen full size, a light runs along the slider that made it (after 0.15 s) and
// "Working…" stands on the photo (after 0.5 s, for 0.3 s at least). The photo is a native window over the page, so the words sit in a
// hole cut in it. A fast PC sees neither.
const workSign = { seq: 0, key: "", timers: [], light: null, words: null, shownAt: 0 };
const WORKING_WORDS = { working: "Working…", failed: "The photo couldn't be drawn" };

/// An edit is on its way, from the control `key` ("" for none).
function workSignStart(key) {
  workSign.seq++;
  if (key && key !== workSign.key) {
    workSign.key = key;
    if (workSign.light) workSignLight();
  }
  if (!workSign.timers.length) workSignArm();
}

function workSignArm() {
  workSign.timers.forEach(clearTimeout);
  workSign.timers = [setTimeout(workSignLight, 150), setTimeout(() => workSignWords(WORKING_WORDS.working), 500), setTimeout(workSignFailed, 30000)];
}

/// A reply is in: hear from the render thread when that edit is on screen sharp. With a newer one already on its way and nothing showing
/// yet, the wait is counted afresh, so a long drag on a fast PC never shows the sign.
function workSignSent() {
  const seq = workSign.seq;
  invoke("develop_settled").then(
    (drawn) => {
      if (seq === workSign.seq) (drawn === false ? workSignFailed : workSignDone)();
      else if (drawn !== false && !workSign.light && !workSign.words && workSign.timers.length) workSignArm();
    },
    () => { if (seq === workSign.seq) workSignDone(); }
  );
}

function workSignLight() {
  if (workSign.light) workSign.light.remove();
  workSign.light = null;
  const input = workSign.key && document.querySelector(`input[data-slider="${workSign.key}"]`);
  if (!input) return;
  const light = document.createElement("span");
  light.className = "work-light";
  light.appendChild(document.createElement("i"));
  Object.assign(light.style, { left: `${input.offsetLeft}px`, top: `${input.offsetTop + input.offsetHeight / 2 - 1}px`, width: `${input.offsetWidth}px` });
  input.parentElement.appendChild(light);
  workSign.light = light;
}

function workSignWords(text) {
  const photo = $("viewport");
  if (!onScreen("develop") || !photo) return;
  let el = workSign.words;
  if (!el) {
    el = workSign.words = document.createElement("div");
    el.id = "working-words";
    el.setAttribute("role", "status");
    document.body.appendChild(el);
    workSign.shownAt = performance.now();
  }
  el.textContent = text;
  const r = photo.getBoundingClientRect();
  el.style.left = `${r.x + r.width / 2}px`;
  el.style.top = `${r.y + r.height / 2}px`;
  workSignCut(el.getBoundingClientRect());
}

/// The one hole in the photo window is the palette's while it is open.
function workSignCut(r) {
  if (typeof palette !== "undefined" && palette.open) return;
  invoke("set_viewport_cutout", r ? { x: r.x, y: r.y, w: r.width, h: r.height } : { x: null, y: null, w: null, h: null }).catch(() => {});
}

function workSignDone() {
  workSign.timers.forEach(clearTimeout);
  workSign.timers = [];
  if (workSign.light) workSign.light.remove();
  workSign.light = null;
  const el = workSign.words;
  if (!el) return;
  const seq = workSign.seq;
  setTimeout(() => {
    if (seq !== workSign.seq || workSign.words !== el) return;
    el.remove();
    workSign.words = null;
    workSignCut(null);
  }, Math.max(0, 300 - (performance.now() - workSign.shownAt)));
}

function workSignFailed() {
  workSignWords(WORKING_WORDS.failed);
  const el = workSign.words;
  const seq = workSign.seq;
  setTimeout(() => { if (seq === workSign.seq && workSign.words === el) workSignDone(); }, 4000);
  workSign.shownAt = performance.now() + 3700; // the words stay long enough to read
}
